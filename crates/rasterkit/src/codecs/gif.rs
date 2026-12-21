//! GIF: decoding (with animation, disposal and transparency) and encoding (exact palettes when the frame has at
//! most 256 colours, median-cut quantisation otherwise).

use super::read_all;
use crate::{AnimationDecoder, Delay, DynamicImage, Frame, Frames, ImageError, ImageResult, Rgba, RgbaImage};
use std::collections::HashMap;
use std::io::Write;

fn err(what: &str) -> ImageError {
    ImageError::decoding(format!("GIF: {what}"))
}

pub(crate) fn dimensions(data: &[u8]) -> ImageResult<(u32, u32)> {
    if data.len() < 10 || !(data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a")) {
        return Err(err("not a GIF file"));
    }
    Ok((u16::from_le_bytes([data[6], data[7]]) as u32, u16::from_le_bytes([data[8], data[9]]) as u32))
}

/// Concatenates data sub-blocks starting at `p`; returns the data and the position after the terminator.
fn sub_blocks(data: &[u8], mut p: usize) -> (Vec<u8>, usize) {
    let mut out = Vec::new();
    while p < data.len() {
        let n = data[p] as usize;
        p += 1;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&data[p..(p + n).min(data.len())]);
        p += n;
    }
    (out, p)
}

fn lzw_decode(data: &[u8], min_size: u8, max: usize) -> Vec<u8> {
    let min_size = min_size.clamp(1, 11) as u32;
    let clear = 1u32 << min_size;
    let end = clear + 1;
    let mut prefix: Vec<u16> = vec![0; 4096];
    let mut suffix: Vec<u8> = vec![0; 4096];
    let mut length: Vec<u16> = vec![0; 4096];
    for i in 0..clear {
        suffix[i as usize] = i as u8;
        length[i as usize] = 1;
    }
    let mut next = end + 1;
    let mut size = min_size + 1;
    let mut prev: Option<u32> = None;
    let mut out = Vec::with_capacity(max);
    let (mut acc, mut bits) = (0u32, 0u32);
    let mut stack = Vec::with_capacity(4096);
    for &b in data {
        acc |= (b as u32) << bits;
        bits += 8;
        while bits >= size {
            let code = acc & ((1 << size) - 1);
            acc >>= size;
            bits -= size;
            if code == clear {
                next = end + 1;
                size = min_size + 1;
                prev = None;
                continue;
            }
            if code == end || out.len() >= max {
                return out;
            }
            let emit = |c: u32, stack: &mut Vec<u8>, out: &mut Vec<u8>| {
                stack.clear();
                let mut c = c;
                loop {
                    stack.push(suffix[c as usize]);
                    if length[c as usize] <= 1 {
                        break;
                    }
                    c = prefix[c as usize] as u32;
                }
                out.extend(stack.iter().rev());
            };
            match prev {
                None => {
                    if code >= next {
                        return out;
                    }
                    emit(code, &mut stack, &mut out);
                }
                Some(p) => {
                    let first;
                    if code < next {
                        emit(code, &mut stack, &mut out);
                        first = *stack.last().unwrap_or(&0);
                    } else if code == next {
                        emit(p, &mut stack, &mut out);
                        first = *stack.last().unwrap_or(&0);
                        out.push(first);
                    } else {
                        return out;
                    }
                    if next < 4096 {
                        prefix[next as usize] = p as u16;
                        suffix[next as usize] = first;
                        length[next as usize] = length[p as usize] + 1;
                        next += 1;
                        if next == (1 << size) && size < 12 {
                            size += 1;
                        }
                    }
                }
            }
            prev = Some(code);
        }
    }
    out
}

/// Every frame, composed onto the canvas, with its delay.
fn frames(data: &[u8]) -> ImageResult<Vec<Frame>> {
    let (cw, ch) = dimensions(data)?;
    let flags = data[10];
    let mut p = 13;
    let global: Vec<[u8; 3]> = if flags & 0x80 != 0 {
        let n = 3 << ((flags & 7) + 1);
        let t = data.get(13..13 + n).ok_or_else(|| err("global colour table cut short"))?;
        p += n;
        t.as_chunks::<3>().0.iter().map(|c| [c[0], c[1], c[2]]).collect()
    } else {
        Vec::new()
    };
    let mut canvas = RgbaImage::new(cw, ch);
    let mut out = Vec::new();
    let (mut delay, mut transparent, mut disposal) = (0u16, None::<u8>, 0u8);
    while p < data.len() {
        match data[p] {
            0x21 => {
                let label = *data.get(p + 1).unwrap_or(&0);
                if label == 0xf9 && p + 7 < data.len() {
                    let packed = data[p + 3];
                    disposal = (packed >> 2) & 7;
                    delay = u16::from_le_bytes([data[p + 4], data[p + 5]]);
                    transparent = (packed & 1 != 0).then_some(data[p + 6]);
                }
                let (_, next) = sub_blocks(data, p + 2);
                p = next;
            }
            0x2c => {
                let d = data.get(p + 1..p + 10).ok_or_else(|| err("image descriptor cut short"))?;
                let (fx, fy) = (u16::from_le_bytes([d[0], d[1]]) as u32, u16::from_le_bytes([d[2], d[3]]) as u32);
                let (fw, fh) = (u16::from_le_bytes([d[4], d[5]]) as u32, u16::from_le_bytes([d[6], d[7]]) as u32);
                let packed = d[8];
                p += 10;
                let local: Option<Vec<[u8; 3]>> = if packed & 0x80 != 0 {
                    let n = 3 << ((packed & 7) + 1);
                    let t = data.get(p..p + n).ok_or_else(|| err("local colour table cut short"))?;
                    p += n;
                    Some(t.as_chunks::<3>().0.iter().map(|c| [c[0], c[1], c[2]]).collect())
                } else {
                    None
                };
                let palette = local.as_ref().unwrap_or(&global);
                let min_size = *data.get(p).ok_or_else(|| err("image data missing"))?;
                let (lzw, next) = sub_blocks(data, p + 1);
                p = next;
                let indices = lzw_decode(&lzw, min_size, fw as usize * fh as usize);
                let interlaced = packed & 0x40 != 0;
                let rows: Vec<u32> = if interlaced {
                    let mut r = Vec::new();
                    for (start, step) in [(0, 8), (4, 8), (2, 4), (1, 2)] {
                        r.extend((start..fh).step_by(step));
                    }
                    r
                } else {
                    (0..fh).collect()
                };
                let previous = canvas.clone();
                for (i, &y) in rows.iter().enumerate() {
                    for x in 0..fw {
                        let Some(&idx) = indices.get(i * fw as usize + x as usize) else { break };
                        if Some(idx) == transparent {
                            continue;
                        }
                        let (cx, cy) = (fx + x, fy + y);
                        if cx < cw && cy < ch {
                            let c = palette.get(idx as usize).copied().unwrap_or([0, 0, 0]);
                            canvas.put_pixel(cx, cy, Rgba([c[0], c[1], c[2], 255]));
                        }
                    }
                }
                // Browsers treat delays under 20 ms as 100 ms; keep the stored value, like the image crate.
                out.push(Frame::from_parts(canvas.clone(), 0, 0, Delay::from_numer_denom_ms(delay as u32 * 10, 1)));
                match disposal {
                    2 => {
                        for y in fy..(fy + fh).min(ch) {
                            for x in fx..(fx + fw).min(cw) {
                                canvas.put_pixel(x, y, Rgba([0, 0, 0, 0]));
                            }
                        }
                    }
                    3 => canvas = previous,
                    _ => {}
                }
                transparent = None;
                delay = 0;
                disposal = 0;
            }
            0x3b => break,
            _ => p += 1,
        }
    }
    if out.is_empty() {
        return Err(err("no image data"));
    }
    Ok(out)
}

pub(crate) fn decode_first(data: &[u8]) -> ImageResult<DynamicImage> {
    let first = frames(data)?.into_iter().next().ok_or_else(|| err("no image data"))?;
    Ok(DynamicImage::ImageRgba8(first.into_buffer()))
}

/// The GIF decoder: the first frame as the image, every frame through `into_frames`.
pub struct GifDecoder<R> {
    image: DynamicImage,
    data: Vec<u8>,
    _r: std::marker::PhantomData<R>,
}

impl<R: std::io::Read> GifDecoder<R> {
    pub fn new(r: R) -> ImageResult<GifDecoder<R>> {
        let data = read_all(r)?;
        Ok(GifDecoder { image: decode_first(&data)?, data, _r: std::marker::PhantomData })
    }
}

impl<R> crate::ImageDecoder for GifDecoder<R> {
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

impl<'a, R: 'a> AnimationDecoder<'a> for GifDecoder<R> {
    fn into_frames(self) -> Frames<'a> {
        let list: Vec<ImageResult<Frame>> = match frames(&self.data) {
            Ok(f) => f.into_iter().map(Ok).collect(),
            Err(e) => vec![Err(e)],
        };
        Frames::new(Box::new(list.into_iter()))
    }
}

/// How often an animation plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repeat {
    Finite(u16),
    Infinite,
}

/// Writes GIF files. The trailer is written when the encoder drops.
pub struct GifEncoder<W: Write> {
    w: Option<W>,
    speed: i32,
    repeat: Option<Repeat>,
    started: bool,
    error: Option<std::io::Error>,
}

impl<W: Write> GifEncoder<W> {
    pub fn new(w: W) -> GifEncoder<W> {
        GifEncoder::new_with_speed(w, 1)
    }

    /// `speed` 1 to 30 trades palette quality for time (only the quantiser's sampling depends on it).
    pub fn new_with_speed(w: W, speed: i32) -> GifEncoder<W> {
        GifEncoder { w: Some(w), speed: speed.clamp(1, 30), repeat: None, started: false, error: None }
    }

    pub fn set_repeat(&mut self, repeat: Repeat) -> ImageResult<()> {
        if self.started {
            return Err(ImageError::Parameter("set the repeat before the first frame".into()));
        }
        self.repeat = Some(repeat);
        Ok(())
    }

    pub fn encode_frames<F: IntoIterator<Item = Frame>>(&mut self, frames: F) -> ImageResult<()> {
        for f in frames {
            self.encode_frame(f)?;
        }
        Ok(())
    }

    pub fn try_encode_frames<F: IntoIterator<Item = ImageResult<Frame>>>(&mut self, frames: F) -> ImageResult<()> {
        for f in frames {
            self.encode_frame(f?)?;
        }
        Ok(())
    }

    pub fn encode(&mut self, buf: &[u8], width: u32, height: u32, color: crate::ColorType) -> ImageResult<()> {
        let img = match color {
            crate::ColorType::Rgba8 => RgbaImage::from_raw(width, height, buf.to_vec()),
            crate::ColorType::Rgb8 => RgbaImage::from_raw(width, height, crate::buffer::rgb8_to_rgba8(buf)),
            _ => None,
        }
        .ok_or_else(|| ImageError::Parameter("unsupported layout or short buffer".into()))?;
        self.encode_frame(Frame::new(img))
    }

    pub fn encode_frame(&mut self, frame: Frame) -> ImageResult<()> {
        let (left, top, delay) = (frame.left(), frame.top(), frame.delay());
        let img = frame.into_buffer();
        let (fw, fh) = img.dimensions();
        if fw > 65535 || fh > 65535 || left + fw > 65535 || top + fh > 65535 {
            return Err(ImageError::Parameter("GIF frames are at most 65535 pixels on a side".into()));
        }
        let mut bytes = Vec::new();
        if !self.started {
            bytes.extend_from_slice(b"GIF89a");
            bytes.extend_from_slice(&((left + fw) as u16).to_le_bytes());
            bytes.extend_from_slice(&((top + fh) as u16).to_le_bytes());
            bytes.extend_from_slice(&[0, 0, 0]);
            if let Some(r) = self.repeat {
                let n = match r {
                    Repeat::Infinite => 0,
                    Repeat::Finite(n) => n,
                };
                bytes.extend_from_slice(b"\x21\xff\x0bNETSCAPE2.0\x03\x01");
                bytes.extend_from_slice(&n.to_le_bytes());
                bytes.push(0);
            }
            self.started = true;
        }
        let (palette, indices, transparent) = quantize(&img, self.speed);
        let bits = (palette.len().max(2) as f32).log2().ceil().max(1.0) as u8;
        let table_len = 1usize << bits;
        let delay_cs = (delay.as_ms() / 10.0).round().clamp(0.0, 65535.0) as u16;
        bytes.extend_from_slice(&[0x21, 0xf9, 4, if transparent.is_some() { 0x09 } else { 0x08 }]);
        bytes.extend_from_slice(&delay_cs.to_le_bytes());
        bytes.extend_from_slice(&[transparent.unwrap_or(0), 0]);
        bytes.push(0x2c);
        for v in [left as u16, top as u16, fw as u16, fh as u16] {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        bytes.push(0x80 | (bits - 1));
        for i in 0..table_len {
            bytes.extend_from_slice(&palette.get(i).copied().unwrap_or([0, 0, 0]));
        }
        let min_size = bits.max(2);
        bytes.push(min_size);
        let lzw = lzw_encode(&indices, min_size);
        for chunk in lzw.chunks(255) {
            bytes.push(chunk.len() as u8);
            bytes.extend_from_slice(chunk);
        }
        bytes.push(0);
        let w = self.w.as_mut().ok_or_else(|| ImageError::Parameter("the encoder is finished".into()))?;
        w.write_all(&bytes)?;
        Ok(())
    }
}

impl<W: Write> Drop for GifEncoder<W> {
    fn drop(&mut self) {
        if let Some(mut w) = self.w.take()
            && self.started
            && let Err(e) = w.write_all(&[0x3b])
        {
            self.error = Some(e);
        }
    }
}

/// A multiplicative hash: colour keys are three bytes, and the default hasher costs more than the look-up.
#[derive(Default)]
struct ColorHasher(u64);

impl std::hash::Hasher for ColorHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
    }
}

type Colors<V> = HashMap<[u8; 3], V, std::hash::BuildHasherDefault<ColorHasher>>;

/// A palette (at most 256 entries), each pixel's index, and the transparent index if any pixel is transparent.
fn quantize(img: &RgbaImage, speed: i32) -> (Vec<[u8; 3]>, Vec<u8>, Option<u8>) {
    let has_alpha = img.pixels().any(|p| p[3] < 128);
    let limit = if has_alpha { 255 } else { 256 };
    let mut counts: Colors<u32> = Colors::default();
    // Neighbouring pixels often repeat, so each run is counted with one look-up.
    let (mut last, mut run) = ([0u8; 3], 0u32);
    for p in img.pixels().filter(|p| p[3] >= 128) {
        let c = [p[0], p[1], p[2]];
        if c != last && run > 0 {
            *counts.entry(last).or_insert(0) += run;
            run = 0;
        }
        last = c;
        run += 1;
    }
    if run > 0 {
        *counts.entry(last).or_insert(0) += run;
    }
    let mut palette: Vec<[u8; 3]> =
        if counts.len() <= limit { counts.keys().copied().collect() } else { median_cut(&counts, limit, speed) };
    if palette.is_empty() {
        palette.push([0, 0, 0]);
    }
    let transparent = has_alpha.then(|| {
        palette.push([0, 0, 0]);
        (palette.len() - 1) as u8
    });
    let mut cache: Colors<u8> = Colors::default();
    let opaque = if has_alpha { palette.len() - 1 } else { palette.len() };
    let indices = img
        .pixels()
        .map(|p| {
            if p[3] < 128 {
                return transparent.unwrap_or(0);
            }
            let c = [p[0], p[1], p[2]];
            *cache.entry(c).or_insert_with(|| {
                let mut best = (u32::MAX, 0usize);
                for (i, q) in palette[..opaque].iter().enumerate() {
                    let d = (c[0] as i32 - q[0] as i32).pow(2) as u32
                        + (c[1] as i32 - q[1] as i32).pow(2) as u32
                        + (c[2] as i32 - q[2] as i32).pow(2) as u32;
                    if d < best.0 {
                        best = (d, i);
                    }
                }
                best.1 as u8
            })
        })
        .collect();
    (palette, indices, transparent)
}

/// Splits the colour box with the widest channel range at its weighted median until there are `n` boxes.
fn median_cut(counts: &Colors<u32>, n: usize, speed: i32) -> Vec<[u8; 3]> {
    // Higher speeds sample fewer colours.
    let step = speed.max(1) as usize;
    let colors: Vec<([u8; 3], u32)> =
        counts.iter().enumerate().filter(|(i, _)| i % step == 0).map(|(_, (c, w))| (*c, *w)).collect();
    let mut boxes: Vec<Vec<([u8; 3], u32)>> = vec![colors];
    while boxes.len() < n {
        let (bi, ch, range) = boxes
            .iter()
            .enumerate()
            .filter(|(_, b)| b.len() > 1)
            .map(|(i, b)| {
                let (c, r) = (0..3)
                    .map(|c| (c, b.iter().map(|x| x.0[c]).max().unwrap() - b.iter().map(|x| x.0[c]).min().unwrap()))
                    .max_by_key(|x| x.1)
                    .unwrap();
                (i, c, r)
            })
            .max_by_key(|x| x.2)
            .unwrap_or((0, 0, 0));
        if range == 0 {
            break;
        }
        let mut b = boxes.swap_remove(bi);
        b.sort_by_key(|x| x.0[ch]);
        let total: u64 = b.iter().map(|x| x.1 as u64).sum();
        let mut acc = 0u64;
        let mut cut = 1;
        for (i, x) in b.iter().enumerate() {
            acc += x.1 as u64;
            if acc * 2 >= total {
                cut = (i + 1).clamp(1, b.len() - 1);
                break;
            }
        }
        let rest = b.split_off(cut);
        boxes.push(b);
        boxes.push(rest);
    }
    boxes
        .iter()
        .filter(|b| !b.is_empty())
        .map(|b| {
            let total: u64 = b.iter().map(|x| x.1 as u64).sum::<u64>().max(1);
            let avg = |c: usize| (b.iter().map(|x| x.0[c] as u64 * x.1 as u64).sum::<u64>() / total) as u8;
            [avg(0), avg(1), avg(2)]
        })
        .collect()
}

fn lzw_encode(indices: &[u8], min_size: u8) -> Vec<u8> {
    let clear = 1u32 << min_size;
    let end = clear + 1;
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    let mut size = min_size as u32 + 1;
    let put = |code: u32, size: u32, out: &mut Vec<u8>, acc: &mut u32, bits: &mut u32| {
        *acc |= code << *bits;
        *bits += size;
        while *bits >= 8 {
            out.push(*acc as u8);
            *acc >>= 8;
            *bits -= 8;
        }
    };
    // Open addressing over twice the 4096 codes: a slot holds the key plus one above its code, zero when free.
    let mut dict = vec![0u64; 8192];
    let find = |dict: &[u64], key: u32| {
        let mut at = (key.wrapping_mul(0x9e37_79b1) >> 19) as usize;
        while dict[at] != 0 && (dict[at] >> 16) as u32 != key + 1 {
            at = (at + 1) & 8191;
        }
        at
    };
    let mut next = end + 1;
    put(clear, size, &mut out, &mut acc, &mut bits);
    let mut it = indices.iter();
    let Some(&first) = it.next() else {
        put(end, size, &mut out, &mut acc, &mut bits);
        if bits > 0 {
            out.push(acc as u8);
        }
        return out;
    };
    let mut cur = first as u32;
    for &k in it {
        let key = cur << 8 | u32::from(k);
        let at = find(&dict, key);
        if dict[at] != 0 {
            cur = u32::from(dict[at] as u16);
            continue;
        }
        put(cur, size, &mut out, &mut acc, &mut bits);
        if next < 4096 {
            dict[at] = u64::from(key + 1) << 16 | u64::from(next);
            next += 1;
            if next > (1 << size) && size < 12 {
                size += 1;
            }
        } else {
            put(clear, size, &mut out, &mut acc, &mut bits);
            dict.fill(0);
            next = end + 1;
            size = min_size as u32 + 1;
        }
        cur = k as u32;
    }
    put(cur, size, &mut out, &mut acc, &mut bits);
    put(end, size, &mut out, &mut acc, &mut bits);
    if bits > 0 {
        out.push(acc as u8);
    }
    out
}
