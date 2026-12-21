//! A small LZ77 compressor in the manner of LZ4: fast to decode, written here so packs and caches need no
//! compression crate. A block is the uncompressed length (u32, little-endian), then sequences: a token (literal
//! count in the high four bits, match length minus four in the low four, 15 meaning more bytes follow, each adding
//! up to 255), the literals, and, unless the input ends there, a two-byte little-endian offset back into the output.
//! Decoding checks every length and offset, so a damaged or hostile block gives `None`, never a panic.

use alloc::vec;
use alloc::vec::Vec;

const MIN_MATCH: usize = 4;
const HASH_BITS: u32 = 14;
const MAX_OFFSET: usize = 65_535;

fn read4(data: &[u8], at: usize) -> u32 {
    // One bounds check instead of four.
    u32::from_le_bytes(data[at..at + 4].try_into().expect("four bytes"))
}

fn length(out: &mut Vec<u8>, mut rest: usize) {
    while rest >= 255 {
        out.push(255);
        rest -= 255;
    }
    out.push(rest as u8);
}

fn common(a: &[u8], b: &[u8]) -> usize {
    let (words_a, words_b) = (a.as_chunks::<8>().0, b.as_chunks::<8>().0);
    let mut len = 0;
    for (x, y) in words_a.iter().zip(words_b) {
        let diff = u64::from_le_bytes(*x) ^ u64::from_le_bytes(*y);
        if diff != 0 {
            return len + diff.trailing_zeros() as usize / 8;
        }
        len += 8;
    }
    len + a[len..].iter().zip(&b[len..]).take_while(|(x, y)| x == y).count()
}

fn sequence(out: &mut Vec<u8>, literals: &[u8], matched: Option<(usize, usize)>) {
    let literal_nibble = literals.len().min(15);
    let match_nibble = matched.map_or(0, |(_, len)| (len - MIN_MATCH).min(15));
    out.push(((literal_nibble as u8) << 4) | match_nibble as u8);
    if literals.len() >= 15 {
        length(out, literals.len() - 15);
    }
    out.extend_from_slice(literals);
    if let Some((offset, len)) = matched {
        out.extend_from_slice(&(offset as u16).to_le_bytes());
        if len - MIN_MATCH >= 15 {
            length(out, len - MIN_MATCH - 15);
        }
    }
}

/// Compresses `data` into one block.
pub fn compress(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 2 + 16);
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    let mut table = vec![u32::MAX; 1 << HASH_BITS];
    let (mut at, mut anchor, mut misses) = (0, 0, 0usize);
    while at + MIN_MATCH <= data.len() {
        let word = read4(data, at);
        let slot = (word.wrapping_mul(2_654_435_761) >> (32 - HASH_BITS)) as usize;
        let candidate = table[slot] as usize;
        table[slot] = at as u32;
        if candidate != u32::MAX as usize && at - candidate <= MAX_OFFSET && read4(data, candidate) == word {
            let len = MIN_MATCH + common(&data[candidate + MIN_MATCH..], &data[at + MIN_MATCH..]);
            sequence(&mut out, &data[anchor..at], Some((at - candidate, len)));
            at += len;
            anchor = at;
            misses = 0;
        } else {
            at += 1 + (misses >> 6);
            misses += 1;
        }
    }
    sequence(&mut out, &data[anchor..], None);
    out
}

/// Decompresses one block; `limit` caps the uncompressed size it claims. `None` when the block is damaged.
pub fn decompress(block: &[u8], limit: usize) -> Option<Vec<u8>> {
    let size = u32::from_le_bytes(block.get(..4)?.try_into().ok()?) as usize;
    if size > limit {
        return None;
    }
    let mut out = vec![0u8; size.checked_add(32)?];
    let (mut at, mut filled) = (4, 0);
    let more = |at: &mut usize, mut value: usize| -> Option<usize> {
        loop {
            let byte = *block.get(*at)?;
            *at += 1;
            value = value.checked_add(byte as usize)?;
            if byte != 255 {
                return Some(value);
            }
        }
    };
    loop {
        let token = *block.get(at)?;
        at += 1;
        let mut literals = (token >> 4) as usize;
        if literals == 15 {
            literals = more(&mut at, 15)?;
        }
        let end = at.checked_add(literals)?;
        if literals > size - filled {
            return None;
        }
        match block.get(at..at + 16) {
            Some(chunk) if literals <= 16 => out[filled..filled + 16].copy_from_slice(chunk),
            _ => out[filled..filled + literals].copy_from_slice(block.get(at..end)?),
        }
        filled += literals;
        at = end;
        if at == block.len() {
            out.truncate(size);
            return (filled == size).then_some(out);
        }
        let offset = u16::from_le_bytes([*block.get(at)?, *block.get(at + 1)?]) as usize;
        at += 2;
        let mut len = (token & 15) as usize;
        if len == 15 {
            len = more(&mut at, 15)?;
        }
        len = len.checked_add(MIN_MATCH)?;
        if offset == 0 || offset > filled || len > size - filled {
            return None;
        }
        let start = filled - offset;
        if offset >= 16 {
            for done in (0..len).step_by(16) {
                out.copy_within(start + done..start + done + 16, filled + done);
            }
        } else {
            // An overlapping match repeats with period `offset`: each copy doubles what can be copied next.
            let mut done = 0;
            while done < len {
                let n = (offset + done).min(len - done);
                out.copy_within(start..start + n, filled + done);
                done += n;
            }
        }
        filled += len;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_refuses_damage() {
        let text: Vec<u8> = b"the quick brown fox jumps over the lazy dog. ".repeat(200);
        let mut noise = vec![0u8; 70_000];
        let mut x = 1u32;
        for byte in noise.iter_mut() {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            *byte = x as u8;
        }
        for data in [&b""[..], b"a", b"abcabcabcabcabcabcabc", &text, &noise, &vec![7u8; 100_000]] {
            let block = compress(data);
            assert_eq!(decompress(&block, usize::MAX).as_deref(), Some(data));
        }
        assert!(compress(&text).len() < text.len() / 10);
        let block = compress(&text);
        assert!(decompress(&block, 10).is_none());
        for cut in [3, 5, block.len() / 2, block.len() - 1] {
            assert!(decompress(&block[..cut], usize::MAX).is_none(), "cut at {cut}");
        }
        let mut bad = block.clone();
        bad[6] ^= 0xff;
        let _ = decompress(&bad, usize::MAX);
    }
}
