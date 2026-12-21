//! Base64 in its standard and URL-safe forms, without padding surprises.

use anyhow::{Result, bail, ensure};

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

const PAIRS: [[u8; 2]; 4096] = {
    let mut table = [[0u8; 2]; 4096];
    let mut i = 0;
    while i < 4096 {
        table[i] = [ALPHABET[i >> 6], ALPHABET[i & 63]];
        i += 1;
    }
    table
};

const VALUES: [u8; 256] = {
    let mut table = [0xff_u8; 256];
    let mut i = 0;
    while i < 64 {
        table[ALPHABET[i] as usize] = i as u8;
        i += 1;
    }
    table
};

const PLACED: [[u32; 256]; 4] = {
    let mut table = [[1u32; 256]; 4];
    let mut place = 0;
    while place < 4 {
        let mut i = 0;
        while i < 64 {
            table[place][ALPHABET[i] as usize] = (i as u32) << (26 - 6 * place);
            i += 1;
        }
        place += 1;
    }
    table
};

pub fn base64(data: &[u8]) -> String {
    let mut out = vec![b'='; data.len().div_ceil(3) * 4];
    let whole = data.len() / 3;
    let wide = (data.len().saturating_sub(2) / 6).min(whole / 2);
    for (at, quads) in out.chunks_exact_mut(8).take(wide).enumerate() {
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&data[at * 6..at * 6 + 8]);
        let n = u64::from_be_bytes(bytes);
        for (place, pair) in quads.chunks_exact_mut(2).enumerate() {
            pair.copy_from_slice(&PAIRS[(n >> (52 - 12 * place)) as usize & 4095]);
        }
    }
    for (chunk, quad) in data.chunks_exact(3).zip(out.chunks_exact_mut(4)).skip(wide * 2) {
        let n = (usize::from(chunk[0]) << 16) | (usize::from(chunk[1]) << 8) | usize::from(chunk[2]);
        quad[..2].copy_from_slice(&PAIRS[n >> 12]);
        quad[2..].copy_from_slice(&PAIRS[n & 4095]);
    }
    let rest = &data[whole * 3..];
    if let Some(&first) = rest.first() {
        let second = rest.get(1).copied().unwrap_or(0);
        let n = (usize::from(first) << 16) | (usize::from(second) << 8);
        let quad = &mut out[whole * 4..];
        quad[..2].copy_from_slice(&PAIRS[n >> 12]);
        if rest.len() > 1 {
            quad[2] = ALPHABET[(n >> 6) & 63];
        }
    }
    String::from_utf8(out).unwrap_or_default()
}

pub fn base64_decode(text: &str) -> Result<Vec<u8>> {
    decode(text.as_bytes()).or_else(|error| {
        if !text.bytes().any(|b| b.is_ascii_whitespace()) {
            return Err(error);
        }
        decode(&text.bytes().filter(|b| !b.is_ascii_whitespace()).collect::<Vec<u8>>())
    })
}

fn decode(clean: &[u8]) -> Result<Vec<u8>> {
    ensure!(clean.len().is_multiple_of(4), "base64 input has an invalid length");
    let pads = clean.iter().rev().take_while(|b| **b == b'=').count();
    ensure!(pads <= 2, "base64 padding is misplaced");
    let digits = &clean[..clean.len() - pads];
    let mut out = vec![0u8; clean.len() / 4 * 3 - pads];
    let whole = digits.len() / 4;
    let wide = whole.saturating_sub(1);
    let mut invalid = 0u32;
    for (at, quad) in digits.chunks_exact(4).take(wide).enumerate() {
        let n = PLACED[0][usize::from(quad[0])]
            | PLACED[1][usize::from(quad[1])]
            | PLACED[2][usize::from(quad[2])]
            | PLACED[3][usize::from(quad[3])];
        invalid |= n;
        out[at * 3..at * 3 + 4].copy_from_slice(&n.to_be_bytes());
    }
    let mut bad = if invalid & 1 != 0 { 0x80u8 } else { 0 };
    for (quad, bytes) in digits.chunks_exact(4).zip(out.chunks_exact_mut(3)).skip(wide) {
        let v =
            [VALUES[quad[0] as usize], VALUES[quad[1] as usize], VALUES[quad[2] as usize], VALUES[quad[3] as usize]];
        bad |= v[0] | v[1] | v[2] | v[3];
        let n = (u32::from(v[0]) << 18) | (u32::from(v[1]) << 12) | (u32::from(v[2]) << 6) | u32::from(v[3]);
        bytes.copy_from_slice(&[(n >> 16) as u8, (n >> 8) as u8, n as u8]);
    }
    let mut n = 0u32;
    for (i, &digit) in digits[whole * 4..].iter().enumerate() {
        let v = VALUES[digit as usize];
        bad |= v;
        n |= u32::from(v) << (18 - 6 * i as u32);
    }
    let tail = &mut out[whole * 3..];
    let length = tail.len();
    tail.copy_from_slice(&n.to_be_bytes()[1..1 + length]);
    if bad == 0xff || bad & 0x80 != 0 {
        if digits.contains(&b'=') {
            bail!("base64 padding is misplaced");
        }
        bail!("base64 input contains an invalid character");
    }
    Ok(out)
}

/// URL-safe base64 without padding (RFC 4648 section 5), as cookies and OAuth use it.
pub fn base64url(data: &[u8]) -> String {
    base64(data).replace('+', "-").replace('/', "_").trim_end_matches('=').to_string()
}

#[cfg(test)]
mod base64_checks {
    use super::*;

    #[test]
    fn round_trips_and_refuses() {
        for length in 0..70 {
            let data: Vec<u8> = (0..length as u32).map(|i| (i * 37 % 256) as u8).collect();
            assert_eq!(base64_decode(&base64(&data)).unwrap(), data);
        }
        assert_eq!(base64(b"hello"), "aGVsbG8=");
        for wrong in ["abc", "a===", "ab=c", "ab!d", "====", "ab==cdef"] {
            assert!(base64_decode(wrong).is_err(), "{wrong}");
        }
    }
}
