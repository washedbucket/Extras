//! VP8L, WebP's lossless format: the full decoder (transforms, colour cache, meta prefix codes, backward
//! references) and a simple encoder (literal pixels with per-channel prefix codes).

use crate::{ImageError, ImageResult};

fn err(what: &str) -> ImageError {
    ImageError::decoding(format!("WebP lossless: {what}"))
}

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    acc: u64,
    count: u32,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Bits { data, pos: 0, acc: 0, count: 0 }
    }

    fn read(&mut self, n: u32) -> ImageResult<u32> {
        if n == 0 {
            return Ok(0);
        }
        while self.count < n {
            if self.pos >= self.data.len() {
                // Reading a little past the end is allowed by the format's padding; far past means corruption.
                if self.count == 0 && self.pos > self.data.len() + 8 {
                    return Err(err("unexpected end of data"));
                }
                self.pos += 1;
                self.count += 8;
                continue;
            }
            self.acc |= (self.data[self.pos] as u64) << self.count;
            self.pos += 1;
            self.count += 8;
        }
        let v = (self.acc & ((1u64 << n) - 1)) as u32;
        self.acc >>= n;
        self.count -= n;
        if self.pos > self.data.len() + 8 {
            return Err(err("unexpected end of data"));
        }
        Ok(v)
    }
}

/// A canonical prefix code; a single symbol needs no bits.
struct Code {
    counts: [u16; 16],
    symbols: Vec<u16>,
    single: Option<u16>,
}

impl Code {
    fn from_lengths(lengths: &[u8]) -> ImageResult<Code> {
        let used: Vec<usize> = (0..lengths.len()).filter(|&i| lengths[i] > 0).collect();
        if used.len() <= 1 {
            return Ok(Code {
                counts: [0; 16],
                symbols: Vec::new(),
                single: Some(used.first().copied().unwrap_or(0) as u16),
            });
        }
        let mut counts = [0u16; 16];
        for &l in lengths {
            counts[l as usize] += 1;
        }
        counts[0] = 0;
        let mut offsets = [0u16; 16];
        for len in 1..15 {
            offsets[len + 1] = offsets[len] + counts[len];
        }
        let mut symbols = vec![0u16; used.len()];
        for (sym, &l) in lengths.iter().enumerate() {
            if l > 0 {
                symbols[offsets[l as usize] as usize] = sym as u16;
                offsets[l as usize] += 1;
            }
        }
        Ok(Code { counts, symbols, single: None })
    }

    fn read(&self, bits: &mut Bits<'_>) -> ImageResult<u16> {
        if let Some(s) = self.single {
            return Ok(s);
        }
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= bits.read(1)? as i32;
            let count = self.counts[len] as i32;
            if code - count < first {
                return self
                    .symbols
                    .get((index + code - first) as usize)
                    .copied()
                    .ok_or_else(|| err("bad prefix code"));
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(err("bad prefix code"))
    }
}

const CODE_LENGTH_ORDER: [usize; 19] = [17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

fn read_code(bits: &mut Bits<'_>, alphabet: usize) -> ImageResult<Code> {
    let mut lengths = vec![0u8; alphabet];
    if bits.read(1)? == 1 {
        let n = bits.read(1)? + 1;
        let first_bits = if bits.read(1)? == 1 { 8 } else { 1 };
        let s0 = bits.read(first_bits)? as usize;
        lengths[s0.min(alphabet - 1)] = 1;
        if n == 2 {
            let s1 = bits.read(8)? as usize;
            lengths[s1.min(alphabet - 1)] = 1;
        }
        return Code::from_lengths(&lengths);
    }
    let n = bits.read(4)? as usize + 4;
    let mut cl = [0u8; 19];
    for &i in CODE_LENGTH_ORDER.iter().take(n.min(19)) {
        cl[i] = bits.read(3)? as u8;
    }
    let clc = Code::from_lengths(&cl)?;
    let mut max_symbol = alphabet;
    if bits.read(1)? == 1 {
        let nbits = 2 + 2 * bits.read(3)?;
        max_symbol = 2 + bits.read(nbits)? as usize;
        if max_symbol > alphabet {
            return Err(err("too many code lengths"));
        }
    }
    let mut prev = 8u8;
    let mut i = 0;
    while i < alphabet && max_symbol > 0 {
        max_symbol -= 1;
        let c = clc.read(bits)?;
        match c {
            0..=15 => {
                lengths[i] = c as u8;
                if c != 0 {
                    prev = c as u8;
                }
                i += 1;
            }
            16..=18 => {
                let (extra, base, value) = match c {
                    16 => (2, 3, prev),
                    17 => (3, 3, 0),
                    _ => (7, 11, 0),
                };
                let n = base + bits.read(extra)? as usize;
                if i + n > alphabet {
                    return Err(err("code lengths overflow"));
                }
                lengths[i..i + n].fill(value);
                i += n;
            }
            _ => return Err(err("bad code length symbol")),
        }
    }
    Code::from_lengths(&lengths)
}

fn prefix_value(bits: &mut Bits<'_>, symbol: u32) -> ImageResult<u32> {
    if symbol < 4 {
        return Ok(symbol + 1);
    }
    let extra = (symbol - 2) >> 1;
    let offset = (2 + (symbol & 1)) << extra;
    Ok(offset + bits.read(extra)? + 1)
}

const DISTANCE_MAP: [(i8, i8); 120] = [
    (0, 1),
    (1, 0),
    (1, 1),
    (-1, 1),
    (0, 2),
    (2, 0),
    (1, 2),
    (-1, 2),
    (2, 1),
    (-2, 1),
    (2, 2),
    (-2, 2),
    (0, 3),
    (3, 0),
    (1, 3),
    (-1, 3),
    (3, 1),
    (-3, 1),
    (2, 3),
    (-2, 3),
    (3, 2),
    (-3, 2),
    (0, 4),
    (4, 0),
    (1, 4),
    (-1, 4),
    (4, 1),
    (-4, 1),
    (3, 3),
    (-3, 3),
    (2, 4),
    (-2, 4),
    (4, 2),
    (-4, 2),
    (0, 5),
    (3, 4),
    (-3, 4),
    (4, 3),
    (-4, 3),
    (5, 0),
    (1, 5),
    (-1, 5),
    (5, 1),
    (-5, 1),
    (2, 5),
    (-2, 5),
    (5, 2),
    (-5, 2),
    (4, 4),
    (-4, 4),
    (3, 5),
    (-3, 5),
    (5, 3),
    (-5, 3),
    (0, 6),
    (6, 0),
    (1, 6),
    (-1, 6),
    (6, 1),
    (-6, 1),
    (2, 6),
    (-2, 6),
    (6, 2),
    (-6, 2),
    (4, 5),
    (-4, 5),
    (5, 4),
    (-5, 4),
    (3, 6),
    (-3, 6),
    (6, 3),
    (-6, 3),
    (0, 7),
    (7, 0),
    (1, 7),
    (-1, 7),
    (5, 5),
    (-5, 5),
    (7, 1),
    (-7, 1),
    (4, 6),
    (-4, 6),
    (6, 4),
    (-6, 4),
    (2, 7),
    (-2, 7),
    (7, 2),
    (-7, 2),
    (3, 7),
    (-3, 7),
    (7, 3),
    (-7, 3),
    (5, 6),
    (-5, 6),
    (6, 5),
    (-6, 5),
    (8, 0),
    (4, 7),
    (-4, 7),
    (7, 4),
    (-7, 4),
    (8, 1),
    (8, 2),
    (6, 6),
    (-6, 6),
    (8, 3),
    (5, 7),
    (-5, 7),
    (7, 5),
    (-7, 5),
    (8, 4),
    (6, 7),
    (-6, 7),
    (7, 6),
    (-7, 6),
    (8, 5),
    (7, 7),
    (-7, 7),
    (8, 6),
    (8, 7),
];

struct Group {
    codes: [Code; 5],
}

/// Decodes an entropy-coded image of `w` x `h` ARGB pixels. Only the main image (`level0`) has meta codes.
fn entropy_image(bits: &mut Bits<'_>, w: usize, h: usize, level0: bool) -> ImageResult<Vec<u32>> {
    let cache_bits = if bits.read(1)? == 1 {
        let b = bits.read(4)?;
        if !(1..=11).contains(&b) {
            return Err(err("bad colour cache size"));
        }
        b
    } else {
        0
    };
    let cache_size = if cache_bits > 0 { 1usize << cache_bits } else { 0 };
    let (meta, meta_bits, meta_w) = if level0 && bits.read(1)? == 1 {
        let b = bits.read(3)? + 2;
        let mw = w.div_ceil(1 << b);
        let mh = h.div_ceil(1 << b);
        (entropy_image(bits, mw, mh, false)?, b, mw)
    } else {
        (Vec::new(), 0, 0)
    };
    let groups_n = meta.iter().map(|p| ((p >> 8) & 0xffff) as usize + 1).max().unwrap_or(1);
    let mut groups = Vec::with_capacity(groups_n);
    for _ in 0..groups_n {
        let green = read_code(bits, 256 + 24 + cache_size)?;
        let red = read_code(bits, 256)?;
        let blue = read_code(bits, 256)?;
        let alpha = read_code(bits, 256)?;
        let dist = read_code(bits, 40)?;
        groups.push(Group { codes: [green, red, blue, alpha, dist] });
    }
    let total = w.checked_mul(h).ok_or_else(|| err("image too large"))?;
    let mut px = vec![0u32; total];
    let mut cache = vec![0u32; cache_size];
    let hash = |argb: u32| (0x1e35a7bd_u32.wrapping_mul(argb) >> (32 - cache_bits)) as usize;
    let mut pos = 0usize;
    // The cache follows every pixel produced, literals and copies alike.
    let mut cached = 0usize;
    while pos < total {
        let (x, y) = (pos % w, pos / w);
        let g = if meta.is_empty() {
            0
        } else {
            ((meta[(y >> meta_bits) * meta_w + (x >> meta_bits)] >> 8) & 0xffff) as usize
        };
        let group = groups.get(g).ok_or_else(|| err("meta code out of range"))?;
        let s = group.codes[0].read(bits)? as u32;
        if s < 256 {
            let r = group.codes[1].read(bits)? as u32;
            let b = group.codes[2].read(bits)? as u32;
            let a = group.codes[3].read(bits)? as u32;
            px[pos] = (a << 24) | (r << 16) | (s << 8) | b;
            pos += 1;
        } else if s < 256 + 24 {
            let len = prefix_value(bits, s - 256)? as usize;
            let dsym = group.codes[4].read(bits)? as u32;
            let dcode = prefix_value(bits, dsym)? as usize;
            let dist = if dcode > 120 {
                dcode - 120
            } else {
                let (dx, dy) = DISTANCE_MAP[dcode - 1];
                let d = dx as i64 + dy as i64 * w as i64;
                d.max(1) as usize
            };
            if dist > pos || pos + len > total {
                return Err(err("backward reference out of range"));
            }
            for k in 0..len {
                px[pos + k] = px[pos + k - dist];
            }
            pos += len;
        } else {
            let idx = (s - 280) as usize;
            px[pos] = *cache.get(idx).ok_or_else(|| err("colour cache index out of range"))?;
            pos += 1;
        }
        if cache_size > 0 {
            while cached < pos {
                cache[hash(px[cached])] = px[cached];
                cached += 1;
            }
        }
    }
    Ok(px)
}

enum Transform {
    Predictor { bits: u32, data: Vec<u32> },
    Color { bits: u32, data: Vec<u32> },
    SubtractGreen,
    Indexing { bits: u32, table: Vec<u32>, width: usize },
}

fn add(a: u32, b: u32) -> u32 {
    let mut out = 0;
    for s in [0, 8, 16, 24] {
        out |= ((((a >> s) & 0xff) + ((b >> s) & 0xff)) & 0xff) << s;
    }
    out
}

fn avg2(a: u32, b: u32) -> u32 {
    (((a ^ b) & 0xfefe_fefe) >> 1) + (a & b)
}

fn channel(p: u32, s: u32) -> i32 {
    ((p >> s) & 0xff) as i32
}

fn select(l: u32, t: u32, tl: u32) -> u32 {
    let mut pl = 0;
    let mut pt = 0;
    for s in [24, 16, 8, 0] {
        let p = channel(l, s) + channel(t, s) - channel(tl, s);
        pl += (p - channel(l, s)).abs();
        pt += (p - channel(t, s)).abs();
    }
    if pl < pt { l } else { t }
}

fn clamp_add_sub_full(a: u32, b: u32, c: u32) -> u32 {
    let mut out = 0;
    for s in [0, 8, 16, 24] {
        out |= ((channel(a, s) + channel(b, s) - channel(c, s)).clamp(0, 255) as u32) << s;
    }
    out
}

fn clamp_add_sub_half(a: u32, b: u32) -> u32 {
    let mut out = 0;
    for s in [0, 8, 16, 24] {
        let (x, y) = (channel(a, s), channel(b, s));
        out |= ((x + (x - y) / 2).clamp(0, 255) as u32) << s;
    }
    out
}

fn color_delta(t: u8, c: u8) -> i32 {
    ((t as i8 as i32) * (c as i8 as i32)) >> 5
}

fn apply(px: &mut Vec<u32>, w: usize, h: usize, t: &Transform) -> ImageResult<()> {
    match t {
        Transform::SubtractGreen => {
            for p in px.iter_mut() {
                let g = (*p >> 8) & 0xff;
                *p = (*p & 0xff00_ff00) | ((((*p >> 16) & 0xff) + g) & 0xff) << 16 | ((*p & 0xff) + g) & 0xff;
            }
        }
        Transform::Predictor { bits, data } => {
            let bw = w.div_ceil(1 << bits);
            for y in 0..h {
                for x in 0..w {
                    let i = y * w + x;
                    let pred = if y == 0 && x == 0 {
                        0xff00_0000
                    } else if y == 0 {
                        px[i - 1]
                    } else if x == 0 {
                        px[i - w]
                    } else {
                        let mode = (data[(y >> bits) * bw + (x >> bits)] >> 8) & 0xf;
                        let (l, t, tl, tr) = (px[i - 1], px[i - w], px[i - w - 1], px[i - w + 1]);
                        match mode {
                            0 => 0xff00_0000,
                            1 => l,
                            2 => t,
                            3 => tr,
                            4 => tl,
                            5 => avg2(avg2(l, tr), t),
                            6 => avg2(l, tl),
                            7 => avg2(l, t),
                            8 => avg2(tl, t),
                            9 => avg2(t, tr),
                            10 => avg2(avg2(l, tl), avg2(t, tr)),
                            11 => select(l, t, tl),
                            12 => clamp_add_sub_full(l, t, tl),
                            _ => clamp_add_sub_half(avg2(l, t), tl),
                        }
                    };
                    px[i] = add(px[i], pred);
                }
            }
        }
        Transform::Color { bits, data } => {
            let bw = w.div_ceil(1 << bits);
            for y in 0..h {
                for x in 0..w {
                    let m = data[(y >> bits) * bw + (x >> bits)];
                    let (g2r, g2b, r2b) = (m as u8, (m >> 8) as u8, (m >> 16) as u8);
                    let p = px[y * w + x];
                    let g = (p >> 8) as u8;
                    let r = (((p >> 16) & 0xff) as i32 + color_delta(g2r, g)) as u8;
                    let b = ((p & 0xff) as i32 + color_delta(g2b, g) + color_delta(r2b, r)) as u8;
                    px[y * w + x] = (p & 0xff00_ff00) | (r as u32) << 16 | b as u32;
                }
            }
        }
        Transform::Indexing { bits, table, width } => {
            let per = 1usize << bits;
            let mask = (1u32 << (8 >> bits)) - 1;
            let packed_w = width.div_ceil(per);
            let mut out = vec![0u32; width * h];
            for y in 0..h {
                for x in 0..*width {
                    let packed = (px[y * packed_w + x / per] >> 8) & 0xff;
                    let idx = (packed >> ((x % per) as u32 * (8 >> bits))) & mask;
                    out[y * width + x] = table.get(idx as usize).copied().unwrap_or(0);
                }
            }
            *px = out;
        }
    }
    Ok(())
}

/// Decodes a VP8L image stream of known size (the alpha plane of lossy WebP has no header).
pub(crate) fn decode_stream(data: &[u8], w: usize, h: usize) -> ImageResult<Vec<u32>> {
    let mut bits = Bits::new(data);
    decode_body(&mut bits, w, h)
}

fn decode_body(bits: &mut Bits<'_>, w: usize, h: usize) -> ImageResult<Vec<u32>> {
    let mut transforms = Vec::new();
    let mut width = w;
    let mut seen = [false; 4];
    while bits.read(1)? == 1 {
        let kind = bits.read(2)? as usize;
        if seen[kind] {
            return Err(err("a transform appears twice"));
        }
        seen[kind] = true;
        let t = match kind {
            0 | 1 => {
                let b = bits.read(3)? + 2;
                let data = entropy_image(bits, width.div_ceil(1 << b), h.div_ceil(1 << b), false)?;
                if kind == 0 { Transform::Predictor { bits: b, data } } else { Transform::Color { bits: b, data } }
            }
            2 => Transform::SubtractGreen,
            _ => {
                let size = bits.read(8)? as usize + 1;
                let mut table = entropy_image(bits, size, 1, false)?;
                for i in 1..table.len() {
                    table[i] = add(table[i], table[i - 1]);
                }
                let b = match size {
                    0..=2 => 3,
                    3..=4 => 2,
                    5..=16 => 1,
                    _ => 0,
                };
                let t = Transform::Indexing { bits: b, table, width };
                width = width.div_ceil(1 << b);
                t
            }
        };
        transforms.push((t, width));
    }
    let mut px = entropy_image(bits, width, h, true)?;
    // Undo in reverse order; each transform works at the width it was read at (indexing widens back itself).
    for (t, coded_w) in transforms.iter().rev() {
        apply(&mut px, *coded_w, h, t)?;
    }
    Ok(px)
}

/// Decodes a complete VP8L bitstream (with its 5-byte header); returns width, height and ARGB pixels.
pub(crate) fn decode(data: &[u8]) -> ImageResult<(usize, usize, Vec<u32>)> {
    let (w, h) = dimensions(data)?;
    let mut bits = Bits::new(&data[5..]);
    let px = decode_body(&mut bits, w, h)?;
    Ok((w, h, px))
}

pub(crate) fn dimensions(data: &[u8]) -> ImageResult<(usize, usize)> {
    if data.len() < 5 || data[0] != 0x2f {
        return Err(err("bad signature"));
    }
    let v = u32::from_le_bytes([data[1], data[2], data[3], data[4]]);
    if v >> 29 != 0 {
        return Err(err("unknown version"));
    }
    Ok(((v & 0x3fff) as usize + 1, ((v >> 14) & 0x3fff) as usize + 1))
}

/// ---- encoding ----
struct BitWriter {
    out: Vec<u8>,
    acc: u64,
    count: u32,
}

impl BitWriter {
    fn put(&mut self, v: u32, n: u32) {
        self.acc |= (v as u64) << self.count;
        self.count += n;
        while self.count >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.count -= 8;
        }
    }

    fn code(&mut self, code: u32, len: u8) {
        // Prefix codes go out most significant bit first.
        for i in (0..len).rev() {
            self.put((code >> i) & 1, 1);
        }
    }
}

/// Code lengths of at most `limit` bits for these frequencies.
fn lengths(freqs: &[u32], limit: u8) -> Vec<u8> {
    let mut f: Vec<u64> = freqs.iter().map(|&x| x as u64).collect();
    loop {
        let used: Vec<usize> = (0..f.len()).filter(|&i| f[i] > 0).collect();
        let mut out = vec![0u8; f.len()];
        if used.len() <= 1 {
            if let Some(&u) = used.first() {
                out[u] = 1;
            }
            return out;
        }
        let mut weight: Vec<u64> = used.iter().map(|&i| f[i]).collect();
        let mut parent = vec![usize::MAX; used.len()];
        let mut heap: std::collections::BinaryHeap<std::cmp::Reverse<(u64, usize)>> =
            weight.iter().enumerate().map(|(i, &w)| std::cmp::Reverse((w, i))).collect();
        while heap.len() > 1 {
            let std::cmp::Reverse((wa, a)) = heap.pop().unwrap();
            let std::cmp::Reverse((wb, b)) = heap.pop().unwrap();
            let n = weight.len();
            weight.push(wa + wb);
            parent.push(usize::MAX);
            parent[a] = n;
            parent[b] = n;
            heap.push(std::cmp::Reverse((wa + wb, n)));
        }
        let mut ok = true;
        for (leaf, &sym) in used.iter().enumerate() {
            let mut d = 0u8;
            let mut n = leaf;
            while parent[n] != usize::MAX {
                n = parent[n];
                d += 1;
            }
            out[sym] = d;
            ok &= d <= limit;
        }
        if ok {
            return out;
        }
        for x in f.iter_mut().filter(|x| **x > 0) {
            *x = (*x >> 1) | 1;
        }
    }
}

fn canonical(lengths: &[u8]) -> Vec<u32> {
    let mut count = [0u32; 16];
    for &l in lengths {
        count[l as usize] += 1;
    }
    count[0] = 0;
    let mut next = [0u32; 16];
    let mut code = 0;
    for b in 1..16 {
        code = (code + count[b - 1]) << 1;
        next[b] = code;
    }
    lengths
        .iter()
        .map(|&l| {
            if l == 0 {
                0
            } else {
                let c = next[l as usize];
                next[l as usize] += 1;
                c
            }
        })
        .collect()
}

/// Writes one prefix code's lengths (normal form, no repeat codes) and returns its codes.
fn write_code(w: &mut BitWriter, freqs: &[u32]) -> (Vec<u8>, Vec<u32>) {
    let lens = lengths(freqs, 15);
    let used = lens.iter().filter(|&&l| l > 0).count();
    if used <= 1 {
        // Simple code with one symbol: it takes no bits per use.
        let s = lens.iter().position(|&l| l > 0).unwrap_or(0) as u32;
        w.put(1, 1);
        // max_symbol = alphabet size
        // A code-length code with one symbol takes no bits per length, as decoders read it.
        w.put(0, 1);
        if s < 2 {
            w.put(0, 1);
            w.put(s, 1);
        } else {
            w.put(1, 1);
            w.put(s, 8);
        }
        return (vec![0; lens.len()], vec![0; lens.len()]);
    }
    w.put(0, 1);
    let mut cl_freq = [0u32; 19];
    for &l in &lens {
        cl_freq[l as usize] += 1;
    }
    let cl_lens = lengths(&cl_freq, 7);
    let cl_codes = canonical(&cl_lens);
    let n = CODE_LENGTH_ORDER.iter().rposition(|&i| cl_lens[i] > 0).map_or(4, |p| (p + 1).max(4));
    w.put((n - 4) as u32, 4);
    for &i in CODE_LENGTH_ORDER.iter().take(n) {
        w.put(cl_lens[i] as u32, 3);
    }
    w.put(0, 1);
    let cl_single = cl_lens.iter().filter(|&&l| l > 0).count() == 1;
    if !cl_single {
        for &l in &lens {
            w.code(cl_codes[l as usize], cl_lens[l as usize]);
        }
    }
    let codes = canonical(&lens);
    (lens, codes)
}

const PREDICT_BITS: u32 = 4;
/// Left, above, their average, select and clamped gradient: the modes that win on nearly every block.
const MODES: [u32; 5] = [1, 2, 7, 11, 12];
const MAX_MATCH: usize = 4096;
const MAX_DISTANCE: usize = (1 << 20) - 120;
const CHAIN: usize = 24;

fn sub(a: u32, b: u32) -> u32 {
    let ag = (0x00ff_00ffu32 + (a & 0xff00_ff00)).wrapping_sub(b & 0xff00_ff00) & 0xff00_ff00;
    let rb = (0xff00_ff00 + (a & 0x00ff_00ff) - (b & 0x00ff_00ff)) & 0x00ff_00ff;
    ag | rb
}

fn predict(px: &[u32], w: usize, x: usize, y: usize, mode: u32) -> u32 {
    let i = y * w + x;
    match (x, y) {
        (0, 0) => 0xff00_0000,
        (_, 0) => px[i - 1],
        (0, _) => px[i - w],
        _ => {
            let (l, t, tl) = (px[i - 1], px[i - w], px[i - w - 1]);
            match mode {
                1 => l,
                2 => t,
                7 => avg2(l, t),
                11 => select(l, t, tl),
                _ => clamp_add_sub_full(l, t, tl),
            }
        }
    }
}

/// The mode of every block, and the pixels with their predictions taken off.
fn predictor(px: &[u32], w: usize, h: usize) -> (Vec<u32>, Vec<u32>) {
    let size = 1usize << PREDICT_BITS;
    let mut modes = Vec::new();
    let mut residual = vec![0u32; px.len()];
    for by in (0..h).step_by(size) {
        for bx in (0..w).step_by(size) {
            let block = || (by..(by + size).min(h)).flat_map(move |y| (bx..(bx + size).min(w)).map(move |x| (x, y)));
            let cost = |mode: u32| -> u64 {
                block()
                    .map(|(x, y)| {
                        let d = sub(px[y * w + x], predict(px, w, x, y, mode));
                        d.to_le_bytes().iter().map(|&b| (b as i8).unsigned_abs() as u64).sum::<u64>()
                    })
                    .sum()
            };
            let mode = MODES.into_iter().min_by_key(|&m| cost(m)).expect("there are modes");
            for (x, y) in block() {
                residual[y * w + x] = sub(px[y * w + x], predict(px, w, x, y, mode));
            }
            modes.push(0xff00_0000 | (mode << 8));
        }
    }
    (modes, residual)
}

enum Token {
    Literal(u32),
    Copy { length: u32, distance: u32 },
}

/// Back references found through hash chains of pixel pairs, plus the pixel to the left and the one above.
fn tokens(px: &[u32], w: usize) -> Vec<Token> {
    let n = px.len();
    let hash = |i: usize| ((px[i].wrapping_mul(0x9e37_79b1) ^ px[i + 1].wrapping_mul(0x85eb_ca6b)) >> 16) as usize;
    let mut head = vec![usize::MAX; 1 << 16];
    let mut chain = vec![usize::MAX; n];
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        let limit = (n - i).min(MAX_MATCH);
        let (mut best, mut distance) = (0usize, 0usize);
        let mut consider = |from: usize, best: &mut usize, distance: &mut usize| {
            if *best < limit && px[from + *best] == px[i + *best] {
                let length = px[from..].iter().zip(&px[i..i + limit]).take_while(|(a, b)| a == b).count();
                if length > *best {
                    (*best, *distance) = (length, i - from);
                }
            }
        };
        for near in [1, w] {
            if i >= near {
                consider(i - near, &mut best, &mut distance);
            }
        }
        if i + 1 < n {
            let mut from = head[hash(i)];
            for _ in 0..CHAIN {
                if from == usize::MAX || i - from > MAX_DISTANCE || best >= 256 {
                    break;
                }
                consider(from, &mut best, &mut distance);
                from = chain[from];
            }
        }
        let step = if best >= 3 {
            out.push(Token::Copy { length: best as u32, distance: distance as u32 });
            best
        } else {
            out.push(Token::Literal(px[i]));
            1
        };
        for k in i..(i + step).min(n - 1) {
            let slot = hash(k);
            chain[k] = head[slot];
            head[slot] = k;
        }
        i += step;
    }
    out
}

/// The prefix symbol of a length or distance, with its extra bits.
fn prefix(value: u32) -> (usize, u32, u32) {
    if value <= 4 {
        return (value as usize - 1, 0, 0);
    }
    let d = value - 1;
    let high = 31 - d.leading_zeros();
    let extra = high - 1;
    ((2 * high + ((d >> extra) & 1)) as usize, extra, d & ((1 << extra) - 1))
}

/// One entropy coded picture: its five prefix codes, then its tokens.
fn write_image(w: &mut BitWriter, tokens: &[Token], width: usize) {
    let plane = |distance: u32| match distance as usize {
        d if d == width => 1,
        1 => 2,
        _ => distance + 120,
    };
    let mut freq = [vec![0u32; 256 + 24], vec![0u32; 256], vec![0u32; 256], vec![0u32; 256], vec![0u32; 40]];
    for token in tokens {
        match *token {
            Token::Literal(p) => {
                let [b, g, r, a] = p.to_le_bytes();
                freq[0][g as usize] += 1;
                freq[1][r as usize] += 1;
                freq[2][b as usize] += 1;
                freq[3][a as usize] += 1;
            }
            Token::Copy { length, distance } => {
                freq[0][256 + prefix(length).0] += 1;
                freq[4][prefix(plane(distance)).0] += 1;
            }
        }
    }
    let tables: Vec<(Vec<u8>, Vec<u32>)> = freq.iter().map(|f| write_code(w, f)).collect();
    let symbol = |w: &mut BitWriter, t: usize, v: usize| w.code(tables[t].1[v], tables[t].0[v]);
    for token in tokens {
        match *token {
            Token::Literal(p) => {
                let [b, g, r, a] = p.to_le_bytes();
                for (t, v) in [(0, g), (1, r), (2, b), (3, a)] {
                    symbol(w, t, v as usize);
                }
            }
            Token::Copy { length, distance } => {
                let (code, bits, extra) = prefix(length);
                symbol(w, 0, 256 + code);
                w.put(extra, bits);
                let (code, bits, extra) = prefix(plane(distance));
                symbol(w, 4, code);
                w.put(extra, bits);
            }
        }
    }
}

/// A VP8L bitstream of RGBA pixels: green taken off red and blue, spatial prediction, then back references.
pub(crate) fn encode(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
    let mut w = BitWriter { out: vec![0x2f], acc: 0, count: 0 };
    let alpha = rgba.as_chunks::<4>().0.iter().any(|p| p[3] != 255);
    w.put(width - 1, 14);
    w.put(height - 1, 14);
    w.put(alpha as u32, 1);
    w.put(0, 3);
    let (width, height) = (width as usize, height as usize);
    let green: Vec<u32> = rgba.as_chunks::<4>().0[..width * height]
        .iter()
        .map(|&[r, g, b, a]| u32::from_le_bytes([b.wrapping_sub(g), g, r.wrapping_sub(g), a]))
        .collect();
    let (modes, residual) = predictor(&green, width, height);
    // subtract green
    w.put(1, 1);
    w.put(2, 2);
    // predictor, with its picture of modes
    w.put(1, 1);
    w.put(0, 2);
    w.put(PREDICT_BITS - 2, 3);
    w.put(0, 1);
    let columns = width.div_ceil(1 << PREDICT_BITS);
    write_image(&mut w, &tokens(&modes, columns), columns);
    // no more transforms, no colour cache, one group of codes
    w.put(0, 1);
    w.put(0, 1);
    w.put(0, 1);
    write_image(&mut w, &tokens(&residual, width), width);
    if w.count > 0 {
        w.out.push(w.acc as u8);
    }
    w.out
}

#[cfg(test)]
mod tests {
    #[test]
    fn encoded_pictures_come_back_unchanged() {
        let mut seed = 1u32;
        let mut noise = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        };
        for (w, h) in [(1u32, 1u32), (1, 40), (40, 1), (17, 33), (300, 70), (5000, 3)] {
            let n = (w * h * 4) as usize;
            let flat = vec![200u8; n];
            let random: Vec<u8> = (0..n).map(|_| noise()).collect();
            let smooth: Vec<u8> = (0..n).map(|i| (i / 4 % 251 + i % 4 * 9) as u8).collect();
            let repeats: Vec<u8> = (0..n).map(|i| ((i / 4 % 13) * (i % 4 + 3)) as u8).collect();
            for (name, rgba) in [("flat", flat), ("random", random), ("smooth", smooth), ("repeats", repeats)] {
                let (dw, dh, px) =
                    super::decode(&super::encode(&rgba, w, h)).unwrap_or_else(|e| panic!("{name} {w}x{h}: {e}"));
                let back: Vec<u8> =
                    px.iter().flat_map(|&p| [(p >> 16) as u8, (p >> 8) as u8, p as u8, (p >> 24) as u8]).collect();
                assert!((dw, dh) == (w as usize, h as usize) && back == rgba, "{name} {w}x{h} came back different");
            }
        }
    }
}
