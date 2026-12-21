//! A DEFLATE (RFC 1951) decoder: stored, fixed and dynamic Huffman blocks, with every length and distance checked.

use std::io;

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("corrupt deflate stream: {what}"))
}

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    bit: u64,
    count: u32,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Bits { data, pos: 0, bit: 0, count: 0 }
    }

    #[inline]
    fn refill(&mut self) {
        if let Some(chunk) = self.data.get(self.pos..).and_then(|tail| tail.first_chunk::<8>()) {
            self.bit |= u64::from_le_bytes(*chunk) << self.count;
            self.pos += ((63 - self.count) >> 3) as usize;
            self.count |= 56;
            return;
        }
        while self.count <= 56 {
            let Some(&b) = self.data.get(self.pos) else { return };
            self.pos += 1;
            self.bit |= (b as u64) << self.count;
            self.count += 8;
        }
    }

    fn need(&mut self, n: u32) -> io::Result<()> {
        while self.count < n {
            let Some(&b) = self.data.get(self.pos) else { return Err(bad("unexpected end of input")) };
            self.pos += 1;
            self.bit |= (b as u64) << self.count;
            self.count += 8;
        }
        Ok(())
    }

    fn take(&mut self, n: u32) -> io::Result<u32> {
        if n == 0 {
            return Ok(0);
        }
        self.need(n)?;
        let v = (self.bit & ((1u64 << n) - 1)) as u32;
        self.bit >>= n;
        self.count -= n;
        Ok(v)
    }

    fn align(&mut self) {
        let drop = self.count % 8;
        self.bit >>= drop;
        self.count -= drop;
    }
}

/// A canonical Huffman decoding table: symbols by code length, decoded bit by bit (codes are at most 15 bits).
struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
    fast: [u16; 1 << FAST],
}

const FAST: usize = 12;

impl Huffman {
    fn new(lengths: &[u8]) -> io::Result<Huffman> {
        let mut counts = [0u16; 16];
        for &l in lengths {
            counts[l as usize] += 1;
        }
        counts[0] = 0;
        // Reject over-subscribed codes; incomplete codes are allowed (a single distance code is legal).
        let mut left: i32 = 1;
        #[allow(clippy::needless_range_loop)]
        for len in 1..16 {
            left <<= 1;
            left -= counts[len] as i32;
            if left < 0 {
                return Err(bad("over-subscribed code lengths"));
            }
        }
        let mut offsets = [0u16; 16];
        for len in 1..15 {
            offsets[len + 1] = offsets[len] + counts[len];
        }
        let mut symbols = vec![0u16; lengths.len()];
        for (sym, &l) in lengths.iter().enumerate() {
            if l != 0 {
                symbols[offsets[l as usize] as usize] = sym as u16;
                offsets[l as usize] += 1;
            }
        }
        let mut next = [0u32; 16];
        for len in 1..16 {
            next[len] = (next[len - 1] + u32::from(counts[len - 1])) << 1;
        }
        let mut fast = [0u16; 1 << FAST];
        for (sym, &l) in lengths.iter().enumerate() {
            let len = usize::from(l);
            if len == 0 {
                continue;
            }
            let code = next[len];
            next[len] += 1;
            if len <= FAST {
                let reversed = (code.reverse_bits() >> (32 - len)) as usize;
                for slot in (reversed..1 << FAST).step_by(1 << len) {
                    fast[slot] = (sym as u16) << 4 | u16::from(l);
                }
            }
        }
        Ok(Huffman { counts, symbols, fast })
    }

    #[inline]
    fn decode(&self, bits: &mut Bits<'_>) -> io::Result<u16> {
        if bits.count < 15 {
            bits.refill();
        }
        let entry = self.fast[(bits.bit as usize) & ((1 << FAST) - 1)];
        let len = u32::from(entry & 15);
        if len != 0 && len <= bits.count {
            bits.bit >>= len;
            bits.count -= len;
            return Ok(entry >> 4);
        }
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= bits.take(1)? as i32;
            let count = self.counts[len] as i32;
            if code - count < first {
                return Ok(self.symbols[(index + (code - first)) as usize]);
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        Err(bad("invalid Huffman code"))
    }
}

pub(crate) const LENGTH_BASE: [u16; 29] =
    [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
pub(crate) const LENGTH_EXTRA: [u8; 29] =
    [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
pub(crate) const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145,
    8193, 12289, 16385, 24577,
];
pub(crate) const DIST_EXTRA: [u8; 30] =
    [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

/// Decodes a raw DEFLATE stream. `limit` caps the output so a hostile stream cannot exhaust memory.
pub fn inflate(data: &[u8], limit: usize) -> io::Result<Vec<u8>> {
    let mut out: Vec<u8> = Vec::with_capacity(limit.min(data.len().saturating_mul(4)).min(1 << 26));
    let mut bits = Bits::new(data);
    loop {
        let last = bits.take(1)? == 1;
        match bits.take(2)? {
            0 => {
                // Give back whole bytes already pulled into the bit buffer, then read the block straight from input.
                bits.align();
                bits.pos -= (bits.count / 8) as usize;
                bits.bit = 0;
                bits.count = 0;
                let header = data.get(bits.pos..bits.pos + 4).ok_or_else(|| bad("stored block header cut short"))?;
                let len = u16::from_le_bytes([header[0], header[1]]) as usize;
                let nlen = u16::from_le_bytes([header[2], header[3]]) as usize;
                if len != (!nlen & 0xffff) {
                    return Err(bad("stored block length check failed"));
                }
                bits.pos += 4;
                let block = data.get(bits.pos..bits.pos + len).ok_or_else(|| bad("stored block runs past the end"))?;
                out.extend_from_slice(block);
                bits.pos += len;
            }
            1 => {
                let mut lengths = [0u8; 288];
                lengths[..144].fill(8);
                lengths[144..256].fill(9);
                lengths[256..280].fill(7);
                lengths[280..].fill(8);
                let lit = Huffman::new(&lengths)?;
                let dist = Huffman::new(&[5u8; 30])?;
                codes(&mut bits, &mut out, &lit, &dist, limit)?;
            }
            2 => {
                let hlit = bits.take(5)? as usize + 257;
                let hdist = bits.take(5)? as usize + 1;
                let hclen = bits.take(4)? as usize + 4;
                const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
                let mut cl = [0u8; 19];
                for &i in ORDER.iter().take(hclen) {
                    cl[i] = bits.take(3)? as u8;
                }
                let clh = Huffman::new(&cl)?;
                let mut lengths = vec![0u8; hlit + hdist];
                let mut i = 0;
                while i < lengths.len() {
                    let sym = clh.decode(&mut bits)?;
                    let (value, repeat) = match sym {
                        0..=15 => (sym as u8, 1),
                        16 => {
                            if i == 0 {
                                return Err(bad("repeat with no previous length"));
                            }
                            (lengths[i - 1], 3 + bits.take(2)? as usize)
                        }
                        17 => (0, 3 + bits.take(3)? as usize),
                        _ => (0, 11 + bits.take(7)? as usize),
                    };
                    if i + repeat > lengths.len() {
                        return Err(bad("code lengths overflow"));
                    }
                    lengths[i..i + repeat].fill(value);
                    i += repeat;
                }
                if lengths[256] == 0 {
                    return Err(bad("no end-of-block code"));
                }
                let lit = Huffman::new(&lengths[..hlit])?;
                let dist = Huffman::new(&lengths[hlit..])?;
                codes(&mut bits, &mut out, &lit, &dist, limit)?;
            }
            _ => return Err(bad("reserved block type")),
        }
        if out.len() > limit {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "the entry is larger than allowed"));
        }
        if last {
            return Ok(out);
        }
    }
}

fn codes(bits: &mut Bits<'_>, out: &mut Vec<u8>, lit: &Huffman, dist: &Huffman, limit: usize) -> io::Result<()> {
    loop {
        let sym = lit.decode(bits)?;
        match sym {
            0..=255 => {
                out.push(sym as u8);
                while bits.count >= FAST as u32 {
                    let entry = lit.fast[(bits.bit as usize) & ((1 << FAST) - 1)];
                    let len = u32::from(entry & 15);
                    if len == 0 || entry >> 4 > 255 {
                        break;
                    }
                    bits.bit >>= len;
                    bits.count -= len;
                    out.push((entry >> 4) as u8);
                }
            }
            256 => return Ok(()),
            257..=285 => {
                let i = (sym - 257) as usize;
                let len = LENGTH_BASE[i] as usize + bits.take(LENGTH_EXTRA[i] as u32)? as usize;
                let d = dist.decode(bits)? as usize;
                if d >= 30 {
                    return Err(bad("invalid distance code"));
                }
                let distance = DIST_BASE[d] as usize + bits.take(DIST_EXTRA[d] as u32)? as usize;
                if distance > out.len() {
                    return Err(bad("distance reaches before the start"));
                }
                let start = out.len() - distance;
                if distance == 1 {
                    out.resize(out.len() + len, out[start]);
                }
                let mut left = if distance == 1 { 0 } else { len };
                while left > 0 {
                    let step = left.min(out.len() - start);
                    out.extend_from_within(start..start + step);
                    left -= step;
                }
            }
            _ => return Err(bad("invalid literal/length code")),
        }
        if out.len() > limit {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "the entry is larger than allowed"));
        }
    }
}
