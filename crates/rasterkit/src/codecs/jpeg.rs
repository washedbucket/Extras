//! JPEG: baseline and progressive decoding (any sampling factors, restart intervals, grayscale, YCbCr, RGB, CMYK
//! and YCCK), and baseline encoding with 4:2:0 subsampling and the standard Huffman tables.

use super::read_all;
use crate::{DynamicImage, GenericImageView, ImageBuffer, ImageError, ImageResult, Pixel, RgbImage};

const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21,
    28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54,
    47, 55, 62, 63,
];

fn err(what: &str) -> ImageError {
    ImageError::decoding(format!("JPEG: {what}"))
}

#[derive(Clone, Default)]
struct Huffman {
    /// (code length, code) -> symbol, as canonical tables: max code per length and value offsets.
    maxcode: [i32; 18],
    valptr: [i32; 17],
    mincode: [i32; 17],
    values: Vec<u8>,
    /// Fast path: the next 9 bits -> (length, symbol).
    fast: Vec<(u8, u8)>,
    quick: Vec<i32>,
}

impl Huffman {
    fn new(counts: &[u8; 16], values: Vec<u8>) -> Huffman {
        let mut h = Huffman { values, fast: vec![(0, 0); 512], ..Huffman::default() };
        let mut code = 0i32;
        let mut k = 0i32;
        for len in 1..=16 {
            let n = counts[len - 1] as i32;
            h.valptr[len] = k;
            h.mincode[len] = code;
            code += n;
            k += n;
            h.maxcode[len] = if n > 0 { code - 1 } else { -1 };
            code <<= 1;
        }
        h.maxcode[17] = i32::MAX;
        // Fill the fast table for codes of up to 9 bits.
        let mut code = 0u32;
        let mut k = 0usize;
        for len in 1..=9u32 {
            for _ in 0..counts[len as usize - 1] {
                let shift = 9 - len;
                for fill in 0..(1u32 << shift) {
                    let idx = ((code << shift) | fill) as usize;
                    if idx < 512 && k < h.values.len() {
                        h.fast[idx] = (len as u8, h.values[k]);
                    }
                }
                code += 1;
                k += 1;
            }
            code <<= 1;
        }
        h.quick = h
            .fast
            .iter()
            .enumerate()
            .map(|(index, &(length, symbol))| {
                let (run, size) = (i32::from(symbol >> 4), u32::from(symbol & 15));
                let total = u32::from(length) + size;
                if length == 0 || size == 0 || total > 9 {
                    return 0;
                }
                let raw = (index as i32 >> (9 - total)) & ((1 << size) - 1);
                let value = if raw < 1 << (size - 1) { raw - (1 << size) + 1 } else { raw };
                (value << 8) | (run << 4) | total as i32
            })
            .collect();
        h
    }
}

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    acc: u64,
    count: u32,
    /// A marker was reached; only zero bits follow.
    marker: bool,
}

impl<'a> Bits<'a> {
    fn fill(&mut self) {
        if self.count >= 32 {
            return;
        }
        if !self.marker
            && let Some(chunk) = self.data.get(self.pos..).and_then(|rest| rest.first_chunk::<8>())
        {
            let word = u64::from_be_bytes(*chunk);
            let inverted = !word;
            if inverted.wrapping_sub(0x0101_0101_0101_0101) & word & 0x8080_8080_8080_8080 == 0 {
                let take = (64 - self.count) / 8;
                self.acc |= (word >> (64 - 8 * take)) << (64 - self.count - 8 * take);
                self.pos += take as usize;
                self.count += 8 * take;
                return;
            }
        }
        while self.count <= 56 {
            let mut byte = 0u8;
            if !self.marker && self.pos < self.data.len() {
                byte = self.data[self.pos];
                if byte == 0xff {
                    let next = self.data.get(self.pos + 1).copied().unwrap_or(0);
                    if next == 0 {
                        self.pos += 2;
                    } else {
                        self.marker = true;
                        byte = 0;
                    }
                } else {
                    self.pos += 1;
                }
            }
            self.acc |= (byte as u64) << (56 - self.count);
            self.count += 8;
        }
    }

    fn peek(&mut self, n: u32) -> u32 {
        self.fill();
        (self.acc >> (64 - n)) as u32
    }

    fn skip(&mut self, n: u32) {
        self.acc <<= n;
        self.count -= n;
    }

    fn bits(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        let v = self.peek(n);
        self.skip(n);
        v
    }

    fn bit(&mut self) -> u32 {
        self.bits(1)
    }

    fn decode(&mut self, h: &Huffman) -> ImageResult<u8> {
        let (len, sym) = h.fast[self.peek(9) as usize];
        if len > 0 {
            self.skip(len as u32);
            return Ok(sym);
        }
        let mut code = 0i32;
        for len in 1..=16 {
            code = (code << 1) | self.bit() as i32;
            if code <= h.maxcode[len] && h.maxcode[len] >= 0 {
                let i = h.valptr[len] + code - h.mincode[len];
                return h.values.get(i as usize).copied().ok_or_else(|| err("bad Huffman code"));
            }
        }
        Err(err("bad Huffman code"))
    }

    /// A signed value of `n` bits (the JPEG "receive and extend").
    fn receive(&mut self, n: u32) -> i32 {
        if n == 0 {
            return 0;
        }
        let v = self.bits(n) as i32;
        if v < (1 << (n - 1)) { v - (1 << n) + 1 } else { v }
    }

    /// Skips to the next restart marker and resets.
    fn restart(&mut self) {
        self.acc = 0;
        self.count = 0;
        self.marker = false;
        while self.pos + 1 < self.data.len() {
            if self.data[self.pos] == 0xff && (0xd0..=0xd7).contains(&self.data[self.pos + 1]) {
                self.pos += 2;
                return;
            }
            self.pos += 1;
        }
    }
}

#[derive(Clone, Default)]
struct Component {
    id: u8,
    h: usize,
    v: usize,
    tq: usize,
    /// Blocks per line and per column, padded to whole MCUs.
    bw: usize,
    bh: usize,
    coefs: Vec<[i16; 64]>,
    dc_table: usize,
    ac_table: usize,
    pred: i32,
}

struct Decoder {
    width: usize,
    height: usize,
    comps: Vec<Component>,
    qt: [[u16; 64]; 4],
    dc: [Huffman; 4],
    ac: [Huffman; 4],
    restart: usize,
    progressive: bool,
    hmax: usize,
    vmax: usize,
    adobe: Option<u8>,
    eobrun: u32,
}

pub(crate) fn dimensions(data: &[u8]) -> ImageResult<(u32, u32)> {
    let mut p = 2;
    if !data.starts_with(&[0xff, 0xd8]) {
        return Err(err("not a JPEG file"));
    }
    while p + 4 <= data.len() {
        if data[p] != 0xff {
            p += 1;
            continue;
        }
        let m = data[p + 1];
        if m == 0xff || m == 0x01 || (0xd0..=0xd8).contains(&m) {
            p += 1 + usize::from(m != 0xff);
            continue;
        }
        let len = u16::from_be_bytes([data[p + 2], data[p + 3]]) as usize;
        if matches!(m, 0xc0..=0xcf) && !matches!(m, 0xc4 | 0xc8 | 0xcc) && p + 9 <= data.len() {
            let h = u16::from_be_bytes([data[p + 5], data[p + 6]]) as u32;
            let w = u16::from_be_bytes([data[p + 7], data[p + 8]]) as u32;
            return Ok((w, h));
        }
        p += 2 + len;
    }
    Err(err("no frame header"))
}

impl Decoder {
    fn frame(&mut self, b: &[u8], progressive: bool) -> ImageResult<()> {
        if b.len() < 6 || b[0] != 8 {
            return Err(err("only 8-bit samples are supported"));
        }
        self.progressive = progressive;
        self.height = u16::from_be_bytes([b[1], b[2]]) as usize;
        self.width = u16::from_be_bytes([b[3], b[4]]) as usize;
        let n = b[5] as usize;
        if self.width == 0 || self.height == 0 || !(1..=4).contains(&n) || b.len() < 6 + 3 * n {
            return Err(err("bad frame header"));
        }
        self.comps = (0..n)
            .map(|i| {
                let c = &b[6 + 3 * i..9 + 3 * i];
                Component {
                    id: c[0],
                    h: ((c[1] >> 4) as usize).clamp(1, 4),
                    v: ((c[1] & 15) as usize).clamp(1, 4),
                    tq: (c[2] & 3) as usize,
                    ..Component::default()
                }
            })
            .collect();
        self.hmax = self.comps.iter().map(|c| c.h).max().unwrap_or(1);
        self.vmax = self.comps.iter().map(|c| c.v).max().unwrap_or(1);
        let mcux = self.width.div_ceil(8 * self.hmax);
        let mcuy = self.height.div_ceil(8 * self.vmax);
        for c in &mut self.comps {
            c.bw = mcux * c.h;
            c.bh = mcuy * c.v;
            c.coefs = vec![[0; 64]; c.bw * c.bh];
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn decode_block(
        &mut self,
        bits: &mut Bits<'_>,
        ci: usize,
        bx: usize,
        by: usize,
        ss: usize,
        se: usize,
        ah: u32,
        al: u32,
    ) -> ImageResult<()> {
        let (dc_t, ac_t) = (self.comps[ci].dc_table, self.comps[ci].ac_table);
        let idx = by * self.comps[ci].bw + bx;
        if idx >= self.comps[ci].coefs.len() {
            return Ok(());
        }
        if !self.progressive {
            let t = bits.decode(&self.dc[dc_t])? as u32;
            let diff = bits.receive(t);
            self.comps[ci].pred += diff;
            let mut block = [0i16; 64];
            block[0] = self.comps[ci].pred as i16;
            let mut k = 1;
            while k < 64 {
                let peeked = bits.peek(9) as usize;
                let known = self.ac[ac_t].quick.get(peeked).copied().unwrap_or(0);
                if known != 0 {
                    bits.skip(known as u32 & 15);
                    k += (known >> 4) as usize & 15;
                    if k > 63 {
                        break;
                    }
                    block[ZIGZAG[k]] = (known >> 8) as i16;
                    k += 1;
                    continue;
                }
                let rs = bits.decode(&self.ac[ac_t])?;
                let (r, s) = ((rs >> 4) as usize, (rs & 15) as u32);
                if s == 0 {
                    if r == 15 {
                        k += 16;
                        continue;
                    }
                    break;
                }
                k += r;
                if k > 63 {
                    break;
                }
                block[ZIGZAG[k]] = bits.receive(s) as i16;
                k += 1;
            }
            self.comps[ci].coefs[idx] = block;
            return Ok(());
        }
        if ss == 0 {
            // DC scans.
            if ah == 0 {
                let t = bits.decode(&self.dc[dc_t])? as u32;
                let diff = bits.receive(t);
                self.comps[ci].pred += diff;
                self.comps[ci].coefs[idx][0] = (self.comps[ci].pred << al) as i16;
            } else if bits.bit() == 1 {
                self.comps[ci].coefs[idx][0] |= 1i16 << al;
            }
            return Ok(());
        }
        let block = &mut self.comps[ci].coefs[idx];
        if ah == 0 {
            // AC first pass.
            if self.eobrun > 0 {
                self.eobrun -= 1;
                return Ok(());
            }
            let mut k = ss;
            while k <= se {
                let rs = bits.decode(&self.ac[ac_t])?;
                let (r, s) = ((rs >> 4) as u32, (rs & 15) as u32);
                if s == 0 {
                    if r < 15 {
                        self.eobrun = (1 << r) - 1 + bits.bits(r);
                        break;
                    }
                    k += 16;
                    continue;
                }
                k += r as usize;
                if k > 63 {
                    break;
                }
                block[ZIGZAG[k]] = (bits.receive(s) * (1 << al)) as i16;
                k += 1;
            }
            return Ok(());
        }
        // AC refinement.
        let p1 = 1i16 << al;
        let m1 = -1i16 << al;
        let mut k = ss;
        if self.eobrun == 0 {
            while k <= se {
                let rs = bits.decode(&self.ac[ac_t])?;
                let (mut r, s) = ((rs >> 4) as i32, (rs & 15) as u32);
                let mut value = 0;
                if s == 0 {
                    if r < 15 {
                        self.eobrun = (1 << r) + bits.bits(r as u32);
                        break;
                    }
                } else {
                    value = if bits.bit() == 1 { p1 } else { m1 };
                }
                while k <= se {
                    let z = ZIGZAG[k];
                    if block[z] != 0 {
                        if bits.bit() == 1 && block[z] & p1 == 0 {
                            block[z] += if block[z] >= 0 { p1 } else { m1 };
                        }
                    } else {
                        if r == 0 {
                            if value != 0 {
                                block[z] = value;
                            }
                            k += 1;
                            break;
                        }
                        r -= 1;
                    }
                    k += 1;
                }
            }
        }
        if self.eobrun > 0 {
            while k <= se {
                let z = ZIGZAG[k];
                if block[z] != 0 && bits.bit() == 1 && block[z] & p1 == 0 {
                    block[z] += if block[z] >= 0 { p1 } else { m1 };
                }
                k += 1;
            }
            self.eobrun -= 1;
        }
        Ok(())
    }

    fn scan(&mut self, header: &[u8], data: &[u8]) -> ImageResult<usize> {
        let n = header[0] as usize;
        if header.len() < 1 + 2 * n + 3 {
            return Err(err("bad scan header"));
        }
        let mut members = Vec::with_capacity(n);
        for i in 0..n {
            let id = header[1 + 2 * i];
            let t = header[2 + 2 * i];
            let ci =
                self.comps.iter().position(|c| c.id == id).ok_or_else(|| err("scan names an unknown component"))?;
            self.comps[ci].dc_table = (t >> 4) as usize & 3;
            self.comps[ci].ac_table = (t & 15) as usize & 3;
            members.push(ci);
        }
        let (ss, se) = (header[1 + 2 * n] as usize, (header[2 + 2 * n] as usize).min(63));
        let (ah, al) = ((header[3 + 2 * n] >> 4) as u32, (header[3 + 2 * n] & 15) as u32);
        for c in &mut self.comps {
            c.pred = 0;
        }
        self.eobrun = 0;
        let mut bits = Bits { data, pos: 0, acc: 0, count: 0, marker: false };
        let mcux = self.width.div_ceil(8 * self.hmax);
        let mcuy = self.height.div_ceil(8 * self.vmax);
        let mut done = 0usize;
        let restart = self.restart;
        let mut on_restart = |s: &mut Decoder, bits: &mut Bits<'_>| {
            done += 1;
            if restart > 0 && done.is_multiple_of(restart) {
                bits.restart();
                for c in &mut s.comps {
                    c.pred = 0;
                }
                s.eobrun = 0;
            }
        };
        if members.len() == 1 {
            // Non-interleaved: the component's own block grid, without MCU padding.
            let ci = members[0];
            let c = &self.comps[ci];
            let bw = (self.width * c.h).div_ceil(8 * self.hmax);
            let bh = (self.height * c.v).div_ceil(8 * self.vmax);
            for by in 0..bh {
                for bx in 0..bw {
                    self.decode_block(&mut bits, ci, bx, by, ss, se, ah, al)?;
                    on_restart(self, &mut bits);
                }
            }
        } else {
            for my in 0..mcuy {
                for mx in 0..mcux {
                    for &ci in &members {
                        let (h, v) = (self.comps[ci].h, self.comps[ci].v);
                        for y in 0..v {
                            for x in 0..h {
                                self.decode_block(&mut bits, ci, mx * h + x, my * v + y, ss, se, ah, al)?;
                            }
                        }
                    }
                    on_restart(self, &mut bits);
                }
            }
        }
        // Find where the entropy-coded data ends: the next marker that is not a restart.
        let mut p = 0;
        while p + 1 < data.len() {
            if data[p] == 0xff && data[p + 1] != 0 && !(0xd0..=0xd7).contains(&data[p + 1]) && data[p + 1] != 0xff {
                return Ok(p);
            }
            p += 1;
        }
        Ok(data.len())
    }

    fn output(&self) -> DynamicImage {
        let (w, h) = (self.width, self.height);
        // Dequantise and inverse-transform every block of every component into a plane.
        let planes: Vec<(Vec<u8>, usize)> = self
            .comps
            .iter()
            .map(|c| {
                let pw = c.bw * 8;
                let mut plane = vec![0u8; pw * c.bh * 8];
                let q = &self.qt[c.tq];
                let scales = inverse_scales(&std::array::from_fn(|k| q[k] as u16));
                let rows = |first: usize, band: &mut [u8]| {
                    for (by, lines) in (first..).zip(band.chunks_mut(pw * 8)) {
                        for bx in 0..c.bw {
                            let block = &c.coefs[by * c.bw + bx];
                            if block.iter().skip(1).all(|&value| value == 0) {
                                let level = (f32::from(block[0]) * f32::from(q[0]) / 8.0 + 128.0).round();
                                for y in 0..8 {
                                    lines[y * pw + bx * 8..][..8].fill(level.clamp(0.0, 255.0) as u8);
                                }
                                continue;
                            }
                            let mut deq = [0f32; 64];
                            for k in 0..64 {
                                let z = ZIGZAG[k];
                                deq[z] = f32::from(block[z]) * scales[k];
                            }
                            for (y, row) in idct(&deq).chunks_exact(8).enumerate() {
                                lines[y * pw + bx * 8..][..8].copy_from_slice(row);
                            }
                        }
                    }
                };
                banded(&mut plane, pw * 8, c.bh, &rows);
                (plane, pw)
            })
            .collect();
        // Current limit: chroma is upsampled by replication, not the smoother "fancy" upsampling libjpeg uses; add it if
        // colour edges look blocky next to other decoders.
        let sample = |ci: usize, x: usize, y: usize| -> f32 {
            let c = &self.comps[ci];
            let sx = x * c.h / self.hmax;
            let sy = y * c.v / self.vmax;
            planes[ci].0[sy * planes[ci].1 + sx] as f32
        };
        let clamp = |v: f32| v.round().clamp(0.0, 255.0) as u8;
        match self.comps.len() {
            1 => {
                let mut out = Vec::with_capacity(w * h);
                for y in 0..h {
                    for x in 0..w {
                        out.push(sample(0, x, y) as u8);
                    }
                }
                DynamicImage::ImageLuma8(ImageBuffer::from_raw(w as u32, h as u32, out).expect("sizes match"))
            }
            3 => {
                let rgb = self.adobe == Some(0) || (self.comps[0].id == b'R' && self.comps[1].id == b'G');
                let mut out = vec![0u8; w * h * 3];
                let [sx, sy, sz] = [0, 1, 2].map(|i| (self.comps[i].h, self.comps[i].v));
                let convert = |first: usize, band: &mut [u8]| {
                    let mut spread: [Vec<u8>; 3] = std::array::from_fn(|_| vec![0; w]);
                    for (y, line) in (first..).zip(band.chunks_mut(w * 3)) {
                        for (i, (to, v)) in spread.iter_mut().zip([sx.1, sy.1, sz.1]).enumerate() {
                            let from = &planes[i].0[y * v / self.vmax * planes[i].1..];
                            let h = self.comps[i].h;
                            if h == self.hmax {
                                to.copy_from_slice(&from[..w]);
                            } else if h * 2 == self.hmax {
                                for (pair, &value) in to.chunks_mut(2).zip(from) {
                                    pair.fill(value);
                                }
                            } else {
                                for (x, value) in to.iter_mut().enumerate() {
                                    *value = from[x * h / self.hmax];
                                }
                            }
                        }
                        let [a, b, c] = &spread;
                        if rgb {
                            for (x, pixel) in line.chunks_exact_mut(3).enumerate() {
                                pixel.copy_from_slice(&[a[x], b[x], c[x]]);
                            }
                        } else {
                            ycc_row(a, b, c, line);
                        }
                    }
                };
                banded(&mut out, w * 3, h, &convert);
                DynamicImage::ImageRgb8(ImageBuffer::from_raw(w as u32, h as u32, out).expect("sizes match"))
            }
            _ => {
                // Adobe CMYK is stored inverted; YCCK converts its first three channels like YCbCr first.
                let ycck = self.adobe == Some(2);
                let mut out = Vec::with_capacity(w * h * 3);
                for y in 0..h {
                    for x in 0..w {
                        let (mut c, mut m, mut ye, k) =
                            (sample(0, x, y), sample(1, x, y), sample(2, x, y), sample(3, x, y));
                        if ycck {
                            let (cb, cr) = (m - 128.0, ye - 128.0);
                            let (r, g, b) = (c + 1.402 * cr, c - 0.344136 * cb - 0.714136 * cr, c + 1.772 * cb);
                            c = 255.0 - r;
                            m = 255.0 - g;
                            ye = 255.0 - b;
                        }
                        let kk = k / 255.0;
                        let conv =
                            |v: f32| if self.adobe.is_some() { clamp(v * kk) } else { clamp((255.0 - v) * (1.0 - kk)) };
                        if ycck {
                            out.extend_from_slice(&[
                                clamp((255.0 - c) * kk),
                                clamp((255.0 - m) * kk),
                                clamp((255.0 - ye) * kk),
                            ]);
                        } else {
                            out.extend_from_slice(&[conv(c), conv(m), conv(ye)]);
                        }
                    }
                }
                DynamicImage::ImageRgb8(ImageBuffer::from_raw(w as u32, h as u32, out).expect("sizes match"))
            }
        }
    }
}

fn banded(data: &mut [u8], row: usize, rows: usize, work: &(impl Fn(usize, &mut [u8]) + Sync)) {
    // Past eight threads, starting them costs more than they save.
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
    if threads == 1 || data.len() < 1 << 18 {
        return work(0, data);
    }
    let band = rows.div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        for (index, part) in data.chunks_mut(row * band).enumerate() {
            scope.spawn(move || work(index * band, part));
        }
    });
}

const AAN: [f32; 8] = [1.0, 1.387_039_8, 1.306_563, 1.175_875_6, 1.0, 0.785_694_96, 0.541_196_1, 0.275_899_38];

#[cfg(target_arch = "x86_64")]
mod simd {
    use std::arch::x86_64::*;

    #[derive(Clone, Copy)]
    pub struct Lanes(__m128, __m128);

    impl std::ops::Add for Lanes {
        type Output = Lanes;
        #[inline(always)]
        fn add(self, o: Lanes) -> Lanes {
            unsafe { Lanes(_mm_add_ps(self.0, o.0), _mm_add_ps(self.1, o.1)) }
        }
    }

    impl std::ops::Sub for Lanes {
        type Output = Lanes;
        #[inline(always)]
        fn sub(self, o: Lanes) -> Lanes {
            unsafe { Lanes(_mm_sub_ps(self.0, o.0), _mm_sub_ps(self.1, o.1)) }
        }
    }

    impl std::ops::Mul<f32> for Lanes {
        type Output = Lanes;
        #[inline(always)]
        fn mul(self, k: f32) -> Lanes {
            unsafe { Lanes(_mm_mul_ps(self.0, _mm_set1_ps(k)), _mm_mul_ps(self.1, _mm_set1_ps(k))) }
        }
    }

    #[inline(always)]
    fn quad(mut a: __m128, mut b: __m128, mut c: __m128, mut d: __m128) -> [__m128; 4] {
        unsafe { _MM_TRANSPOSE4_PS(&mut a, &mut b, &mut c, &mut d) };
        [a, b, c, d]
    }

    #[inline(always)]
    pub fn transpose(r: [Lanes; 8]) -> [Lanes; 8] {
        let a = quad(r[0].0, r[1].0, r[2].0, r[3].0);
        let b = quad(r[0].1, r[1].1, r[2].1, r[3].1);
        let c = quad(r[4].0, r[5].0, r[6].0, r[7].0);
        let d = quad(r[4].1, r[5].1, r[6].1, r[7].1);
        std::array::from_fn(|i| if i < 4 { Lanes(a[i], c[i]) } else { Lanes(b[i - 4], d[i - 4]) })
    }

    #[inline(always)]
    pub fn lanes(block: &[f32; 64]) -> [Lanes; 8] {
        let p = block.as_ptr();
        std::array::from_fn(|y| unsafe { Lanes(_mm_loadu_ps(p.add(y * 8)), _mm_loadu_ps(p.add(y * 8 + 4))) })
    }

    #[inline(always)]
    pub fn floats(row: Lanes) -> [f32; 8] {
        let mut out = [0f32; 8];
        unsafe {
            _mm_storeu_ps(out.as_mut_ptr(), row.0);
            _mm_storeu_ps(out.as_mut_ptr().add(4), row.1);
        }
        out
    }

    #[inline(always)]
    pub fn samples(row: Lanes, out: &mut [u8; 8]) {
        unsafe {
            let half = _mm_set1_ps(128.5);
            let low = _mm_cvttps_epi32(_mm_add_ps(row.0, half));
            let high = _mm_cvttps_epi32(_mm_add_ps(row.1, half));
            let words = _mm_packs_epi32(low, high);
            _mm_storel_epi64(out.as_mut_ptr().cast(), _mm_packus_epi16(words, words));
        }
    }
}

#[cfg(not(target_arch = "x86_64"))]
mod simd {
    #[derive(Clone, Copy)]
    pub struct Lanes([f32; 8]);

    impl std::ops::Add for Lanes {
        type Output = Lanes;
        #[inline(always)]
        fn add(self, other: Lanes) -> Lanes {
            Lanes(std::array::from_fn(|i| self.0[i] + other.0[i]))
        }
    }

    impl std::ops::Sub for Lanes {
        type Output = Lanes;
        #[inline(always)]
        fn sub(self, other: Lanes) -> Lanes {
            Lanes(std::array::from_fn(|i| self.0[i] - other.0[i]))
        }
    }

    impl std::ops::Mul<f32> for Lanes {
        type Output = Lanes;
        #[inline(always)]
        fn mul(self, k: f32) -> Lanes {
            Lanes(self.0.map(|v| v * k))
        }
    }

    #[inline(always)]
    pub fn transpose(rows: [Lanes; 8]) -> [Lanes; 8] {
        std::array::from_fn(|x| Lanes(std::array::from_fn(|y| rows[y].0[x])))
    }

    #[inline(always)]
    pub fn lanes(block: &[f32; 64]) -> [Lanes; 8] {
        std::array::from_fn(|y| Lanes(std::array::from_fn(|x| block[y * 8 + x])))
    }

    #[inline(always)]
    pub fn floats(row: Lanes) -> [f32; 8] {
        row.0
    }

    #[inline(always)]
    pub fn samples(row: Lanes, out: &mut [u8; 8]) {
        *out = row.0.map(|v| (v + 128.5) as u8);
    }
}

use simd::{Lanes, floats, lanes, samples, transpose};

#[inline(always)]
fn inverse_pass(d: [Lanes; 8]) -> [Lanes; 8] {
    let (a, b, c) = (d[0] + d[4], d[0] - d[4], d[2] + d[6]);
    let e = (d[2] - d[6]) * std::f32::consts::SQRT_2 - c;
    let (t0, t3, t1, t2) = (a + c, a - c, b + e, b - e);
    let (z13, z10, z11, z12) = (d[5] + d[3], d[5] - d[3], d[1] + d[7], d[1] - d[7]);
    let t7 = z11 + z13;
    let z5 = (z10 + z12) * 1.847_759_1;
    let t6 = z5 - z10 * 2.613_126 - t7;
    let t5 = (z11 - z13) * std::f32::consts::SQRT_2 - t6;
    let t4 = z5 - z12 * 1.082_392_2 - t5;
    [t0 + t7, t1 + t6, t2 + t5, t3 + t4, t3 - t4, t2 - t5, t1 - t6, t0 - t7]
}

#[inline(always)]
fn forward_pass(d: [Lanes; 8]) -> [Lanes; 8] {
    let (s0, s7) = (d[0] + d[7], d[0] - d[7]);
    let (s1, s6) = (d[1] + d[6], d[1] - d[6]);
    let (s2, s5) = (d[2] + d[5], d[2] - d[5]);
    let (s3, s4) = (d[3] + d[4], d[3] - d[4]);
    let (a, b, c, e) = (s0 + s3, s0 - s3, s1 + s2, s1 - s2);
    let z1 = (e + b) * std::f32::consts::FRAC_1_SQRT_2;
    let (p, q, r) = (s4 + s5, s5 + s6, s6 + s7);
    let z5 = (p - r) * 0.382_683_43;
    let z2 = p * 0.541_196_1 + z5;
    let z4 = r * 1.306_563 + z5;
    let z3 = q * std::f32::consts::FRAC_1_SQRT_2;
    let (z11, z13) = (s7 + z3, s7 - z3);
    [a + c, z11 + z4, b + z1, z13 - z2, a - c, z13 + z2, b - z1, z11 - z4]
}

fn inverse_scales(q: &[u16; 64]) -> [f32; 64] {
    std::array::from_fn(|k| {
        let z = ZIGZAG[k];
        f32::from(q[k]) * AAN[z / 8] * AAN[z % 8] / 8.0
    })
}

/// Inverse DCT of one scaled block, level-shifted back to 0..255.
#[inline]
fn idct(coef: &[f32; 64]) -> [u8; 64] {
    let rows = transpose(inverse_pass(transpose(inverse_pass(lanes(coef)))));
    let mut out = [0u8; 64];
    for (line, row) in out.as_chunks_mut::<8>().0.iter_mut().zip(rows) {
        samples(row, line);
    }
    out
}

pub(crate) fn decode(data: &[u8]) -> ImageResult<DynamicImage> {
    if !data.starts_with(&[0xff, 0xd8]) {
        return Err(err("not a JPEG file"));
    }
    let mut d = Decoder {
        width: 0,
        height: 0,
        comps: Vec::new(),
        qt: [[1; 64]; 4],
        dc: Default::default(),
        ac: Default::default(),
        restart: 0,
        progressive: false,
        hmax: 1,
        vmax: 1,
        adobe: None,
        eobrun: 0,
    };
    let mut p = 2;
    let mut frame_seen = false;
    while p + 4 <= data.len() {
        if data[p] != 0xff {
            p += 1;
            continue;
        }
        let m = data[p + 1];
        if m == 0xff {
            p += 1;
            continue;
        }
        if m == 0xd9 {
            break;
        }
        if (0xd0..=0xd7).contains(&m) || m == 0x01 {
            p += 2;
            continue;
        }
        let len = u16::from_be_bytes([data[p + 2], data[p + 3]]) as usize;
        let body = data.get(p + 4..p + 2 + len).ok_or_else(|| err("a segment runs past the end"))?;
        match m {
            0xc0 | 0xc1 => {
                d.frame(body, false)?;
                frame_seen = true;
            }
            0xc2 => {
                d.frame(body, true)?;
                frame_seen = true;
            }
            0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                return Err(ImageError::Unsupported("lossless, hierarchical and arithmetic-coded JPEG".into()));
            }
            0xc4 => {
                let mut q = 0;
                while q + 17 <= body.len() {
                    let (class, id) = (body[q] >> 4, (body[q] & 3) as usize);
                    let counts: [u8; 16] = body[q + 1..q + 17].try_into().unwrap();
                    let total: usize = counts.iter().map(|&c| c as usize).sum();
                    let values = body.get(q + 17..q + 17 + total).ok_or_else(|| err("bad Huffman table"))?.to_vec();
                    let table = Huffman::new(&counts, values);
                    if class == 0 {
                        d.dc[id] = table;
                    } else {
                        d.ac[id] = table;
                    }
                    q += 17 + total;
                }
            }
            0xdb => {
                let mut q = 0;
                while q < body.len() {
                    let (precision, id) = (body[q] >> 4, (body[q] & 3) as usize);
                    q += 1;
                    for k in 0..64 {
                        d.qt[id][k] = if precision == 0 {
                            *body.get(q + k).unwrap_or(&1) as u16
                        } else {
                            u16::from_be_bytes([
                                *body.get(q + 2 * k).unwrap_or(&0),
                                *body.get(q + 2 * k + 1).unwrap_or(&1),
                            ])
                        };
                    }
                    q += if precision == 0 { 64 } else { 128 };
                }
            }
            0xdd if body.len() >= 2 => d.restart = u16::from_be_bytes([body[0], body[1]]) as usize,
            0xee if body.starts_with(b"Adobe") && body.len() >= 12 => d.adobe = Some(body[11]),
            0xda => {
                if !frame_seen {
                    return Err(err("scan before frame header"));
                }
                let start = p + 2 + len;
                let used = d.scan(body, &data[start..])?;
                p = start + used;
                continue;
            }
            _ => {}
        }
        p += 2 + len;
    }
    if !frame_seen {
        return Err(err("no frame header"));
    }
    Ok(d.output())
}

fn ycc_row(luma: &[u8], blue: &[u8], red: &[u8], line: &mut [u8]) {
    const RUN: usize = 16;
    for (((out, y), cb), cr) in
        line.chunks_mut(RUN * 3).zip(luma.chunks(RUN)).zip(blue.chunks(RUN)).zip(red.chunks(RUN))
    {
        let mut planes = [[0u8; RUN]; 3];
        for i in 0..y.len() {
            let (cb, cr) = (i32::from(cb[i]) - 128, i32::from(cr[i]) - 128);
            let base = (i32::from(y[i]) << 16) + 32768;
            planes[0][i] = ((base + 91881 * cr) >> 16).clamp(0, 255) as u8;
            planes[1][i] = ((base - 22554 * cb - 46802 * cr) >> 16).clamp(0, 255) as u8;
            planes[2][i] = ((base + 116130 * cb) >> 16).clamp(0, 255) as u8;
        }
        for (i, pixel) in out.chunks_exact_mut(3).enumerate() {
            pixel.copy_from_slice(&[planes[0][i], planes[1][i], planes[2][i]]);
        }
    }
}

/// The JPEG decoder; decodes on construction.
pub struct JpegDecoder<R> {
    image: DynamicImage,
    _r: std::marker::PhantomData<R>,
}

impl<R: std::io::Read> JpegDecoder<R> {
    pub fn new(r: R) -> ImageResult<JpegDecoder<R>> {
        Ok(JpegDecoder { image: decode(&read_all(r)?)?, _r: std::marker::PhantomData })
    }
}

impl<R> crate::ImageDecoder for JpegDecoder<R> {
    fn dimensions(&self) -> (u32, u32) {
        self.image.dimensions()
    }
    fn color_type(&self) -> crate::ColorType {
        self.image.color()
    }
    fn read_image(self, buf: &mut [u8]) -> ImageResult<()> {
        let bytes = self.image.as_bytes();
        buf.get_mut(..bytes.len())
            .ok_or_else(|| ImageError::Parameter("the buffer is too small".into()))?
            .copy_from_slice(bytes);
        Ok(())
    }
    fn into_dynamic(self) -> ImageResult<DynamicImage> {
        Ok(self.image)
    }
}

/// ---- encoding ----
const LUMA_Q: [u8; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56, 14, 17, 22, 29, 51,
    87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113, 92, 49, 64, 78, 87, 103, 121, 120, 101,
    72, 92, 95, 98, 112, 100, 103, 99,
];
const CHROMA_Q: [u8; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99, 47, 66, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99,
];
const DC_LUMA_COUNTS: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
const DC_CHROMA_COUNTS: [u8; 16] = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
const DC_VALUES: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const AC_LUMA_COUNTS: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7d];
const AC_CHROMA_COUNTS: [u8; 16] = [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77];
const AC_LUMA_VALUES: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07, 0x22, 0x71, 0x14,
    0x32, 0x81, 0x91, 0xa1, 0x08, 0x23, 0x42, 0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0, 0x24, 0x33, 0x62, 0x72, 0x82, 0x09,
    0x0a, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a,
    0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65,
    0x66, 0x67, 0x68, 0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88,
    0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9,
    0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca,
    0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea,
    0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa,
];
const AC_CHROMA_VALUES: [u8; 162] = [
    0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71, 0x13, 0x22, 0x32,
    0x81, 0x08, 0x14, 0x42, 0x91, 0xa1, 0xb1, 0xc1, 0x09, 0x23, 0x33, 0x52, 0xf0, 0x15, 0x62, 0x72, 0xd1, 0x0a, 0x16,
    0x24, 0x34, 0xe1, 0x25, 0xf1, 0x17, 0x18, 0x19, 0x1a, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x35, 0x36, 0x37, 0x38, 0x39,
    0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64,
    0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x82, 0x83, 0x84, 0x85, 0x86,
    0x87, 0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7,
    0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8,
    0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9,
    0xea, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa,
];

/// (code, length) for each symbol of a table.
fn codes(counts: &[u8; 16], values: &[u8]) -> [(u16, u8); 256] {
    let mut out = [(0u16, 0u8); 256];
    let mut code = 0u16;
    let mut k = 0;
    for len in 1..=16u8 {
        for _ in 0..counts[len as usize - 1] {
            out[values[k] as usize] = (code, len);
            code += 1;
            k += 1;
        }
        code <<= 1;
    }
    out
}

struct BitWriter {
    out: Vec<u8>,
    acc: u32,
    count: u32,
}

impl BitWriter {
    fn put(&mut self, value: u32, n: u32) {
        if n == 0 {
            return;
        }
        self.acc = (self.acc << n) | (value & ((1 << n) - 1));
        self.count += n;
        while self.count >= 8 {
            let b = (self.acc >> (self.count - 8)) as u8;
            self.out.push(b);
            if b == 0xff {
                self.out.push(0);
            }
            self.count -= 8;
        }
    }

    fn flush(&mut self) {
        if self.count > 0 {
            let pad = 8 - self.count;
            self.put((1 << pad) - 1, pad);
        }
    }
}

fn scaled_table(base: &[u8; 64], quality: u8) -> [u8; 64] {
    let q = quality.clamp(1, 100) as u32;
    let scale = if q < 50 { 5000 / q } else { 200 - 2 * q };
    let mut t = [0u8; 64];
    for (i, v) in t.iter_mut().enumerate() {
        *v = ((base[i] as u32 * scale + 50) / 100).clamp(1, 255) as u8;
    }
    t
}

fn forward_scales(q: &[u8; 64]) -> [f32; 64] {
    std::array::from_fn(|k| {
        let z = ZIGZAG[k];
        1.0 / (f32::from(q[k]) * AAN[z / 8] * AAN[z % 8] * 8.0)
    })
}

#[inline]
fn fdct(block: &[f32; 64]) -> [f32; 64] {
    let rows = forward_pass(transpose(forward_pass(transpose(lanes(block)))));
    let mut out = [0f32; 64];
    for (line, row) in out.as_chunks_mut::<8>().0.iter_mut().zip(rows) {
        *line = floats(row);
    }
    out
}

fn magnitude(v: i32) -> (u32, u32) {
    let a = v.unsigned_abs();
    let n = 32 - a.leading_zeros();
    let bits = if v < 0 { (v - 1) as u32 } else { v as u32 };
    (n, bits & ((1u32 << n) - 1))
}

fn encode_block(
    w: &mut BitWriter,
    block: &[f32; 64],
    scales: &[f32; 64],
    pred: &mut i32,
    dc: &[(u16, u8); 256],
    ac: &[(u16, u8); 256],
) {
    let coef = fdct(block);
    let mut z = [0i32; 64];
    for k in 0..64 {
        z[k] = (coef[ZIGZAG[k]] * scales[k] + 16384.5) as i32 - 16384;
    }
    let diff = z[0] - *pred;
    *pred = z[0];
    let (n, bits) = magnitude(diff);
    let (code, len) = dc[n as usize];
    w.put(code as u32, len as u32);
    w.put(bits, n);
    let mut run = 0;
    for &v in &z[1..] {
        if v == 0 {
            run += 1;
            continue;
        }
        while run > 15 {
            let (c, l) = ac[0xf0];
            w.put(c as u32, l as u32);
            run -= 16;
        }
        let (n, bits) = magnitude(v);
        let (c, l) = ac[(run << 4 | n) as usize];
        w.put(c as u32, l as u32);
        w.put(bits, n);
        run = 0;
    }
    if run > 0 {
        let (c, l) = ac[0];
        w.put(c as u32, l as u32);
    }
}

fn segment(out: &mut Vec<u8>, marker: u8, body: &[u8]) {
    out.extend_from_slice(&[0xff, marker]);
    out.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(body);
}

/// Baseline JPEG of an RGB image with 4:2:0 chroma.
pub(crate) fn encode(image: &RgbImage, quality: u8) -> Vec<u8> {
    let (w, h) = (image.width() as usize, image.height() as usize);
    let lq = scaled_table(&LUMA_Q, quality);
    let cq = scaled_table(&CHROMA_Q, quality);
    let mut out = vec![0xff, 0xd8];
    segment(&mut out, 0xe0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
    let mut dqt = vec![0u8];
    dqt.extend_from_slice(&lq);
    dqt.push(1);
    dqt.extend_from_slice(&cq);
    segment(&mut out, 0xdb, &dqt);
    let mut sof = vec![8];
    sof.extend_from_slice(&(h as u16).to_be_bytes());
    sof.extend_from_slice(&(w as u16).to_be_bytes());
    sof.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
    segment(&mut out, 0xc0, &sof);
    let mut dht = Vec::new();
    for (class_id, counts, values) in [
        (0x00u8, &DC_LUMA_COUNTS, &DC_VALUES[..]),
        (0x10, &AC_LUMA_COUNTS, &AC_LUMA_VALUES[..]),
        (0x01, &DC_CHROMA_COUNTS, &DC_VALUES[..]),
        (0x11, &AC_CHROMA_COUNTS, &AC_CHROMA_VALUES[..]),
    ] {
        dht.push(class_id);
        dht.extend_from_slice(counts);
        dht.extend_from_slice(values);
    }
    segment(&mut out, 0xc4, &dht);
    segment(&mut out, 0xda, &[3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0]);
    let (dcl, acl) = (codes(&DC_LUMA_COUNTS, &DC_VALUES), codes(&AC_LUMA_COUNTS, &AC_LUMA_VALUES));
    let (dcc, acc) = (codes(&DC_CHROMA_COUNTS, &DC_VALUES), codes(&AC_CHROMA_COUNTS, &AC_CHROMA_VALUES));
    let raw = image.as_raw();
    let mut bw = BitWriter { out: Vec::new(), acc: 0, count: 0 };
    let mut preds = [0i32; 3];
    let (lf, cf) = (forward_scales(&lq), forward_scales(&cq));
    if w > 0 && h > 0 {
        for my in (0..h).step_by(16) {
            for mx in (0..w).step_by(16) {
                let mut luma = [0f32; 256];
                let mut chroma = [[0f32; 256]; 2];
                for y in 0..16 {
                    let line = (my + y).min(h - 1) * w;
                    for x in 0..16 {
                        let at = (line + (mx + x).min(w - 1)) * 3;
                        let (r, g, b) = (f32::from(raw[at]), f32::from(raw[at + 1]), f32::from(raw[at + 2]));
                        luma[y * 16 + x] = 0.299 * r + 0.587 * g + 0.114 * b - 128.0;
                        chroma[0][y * 16 + x] = -0.168_736 * r - 0.331_264 * g + 0.5 * b;
                        chroma[1][y * 16 + x] = 0.5 * r - 0.418_688 * g - 0.081_312 * b;
                    }
                }
                for (by, bx) in [(0, 0), (0, 8), (8, 0), (8, 8)] {
                    let block = std::array::from_fn(|i| luma[(by + i / 8) * 16 + bx + i % 8]);
                    encode_block(&mut bw, &block, &lf, &mut preds[0], &dcl, &acl);
                }
                for (plane, pred) in chroma.iter().zip(&mut preds[1..]) {
                    let block = std::array::from_fn(|i| {
                        let at = i / 8 * 32 + i % 8 * 2;
                        (plane[at] + plane[at + 1] + plane[at + 16] + plane[at + 17]) * 0.25
                    });
                    encode_block(&mut bw, &block, &cf, pred, &dcc, &acc);
                }
            }
        }
    }
    bw.flush();
    out.extend_from_slice(&bw.out);
    out.extend_from_slice(&[0xff, 0xd9]);
    out
}

/// Writes baseline JPEG files.
pub struct JpegEncoder<W: std::io::Write> {
    w: W,
    quality: u8,
}

impl<W: std::io::Write> JpegEncoder<W> {
    pub fn new(w: W) -> JpegEncoder<W> {
        JpegEncoder { w, quality: 75 }
    }

    pub fn new_with_quality(w: W, quality: u8) -> JpegEncoder<W> {
        JpegEncoder { w, quality: quality.clamp(1, 100) }
    }

    /// Encodes any image; alpha is dropped.
    pub fn encode_image<I: GenericImageView>(&mut self, image: &I) -> ImageResult<()> {
        let (w, h) = image.dimensions();
        if w > 65535 || h > 65535 {
            return Err(ImageError::Parameter("JPEG images are at most 65535 pixels on a side".into()));
        }
        let rgb = RgbImage::from_fn(w, h, |x, y| {
            let c = image.get_pixel(x, y).to_unit_rgba();
            crate::Rgb([(c[0] * 255.0).round() as u8, (c[1] * 255.0).round() as u8, (c[2] * 255.0).round() as u8])
        });
        self.w.write_all(&encode(&rgb, self.quality))?;
        Ok(())
    }

    pub fn encode(&mut self, buf: &[u8], width: u32, height: u32, color: crate::ColorType) -> ImageResult<()> {
        let img: RgbImage = match color {
            crate::ColorType::Rgb8 => RgbImage::from_raw(width, height, buf.to_vec()),
            crate::ColorType::Rgba8 => RgbImage::from_raw(width, height, crate::buffer::rgba8_to_rgb8(buf)),
            crate::ColorType::L8 => RgbImage::from_raw(width, height, buf.iter().flat_map(|&v| [v, v, v]).collect()),
            _ => None,
        }
        .ok_or_else(|| ImageError::Parameter("unsupported layout or short buffer".into()))?;
        self.w.write_all(&encode(&img, self.quality))?;
        Ok(())
    }
}

impl<W: std::io::Write> crate::ImageEncoder for JpegEncoder<W> {
    fn write_image(mut self, buf: &[u8], width: u32, height: u32, color: crate::ColorType) -> ImageResult<()> {
        self.encode(buf, width, height, color)
    }
}
