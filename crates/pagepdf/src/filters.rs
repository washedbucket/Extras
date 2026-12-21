//! Stream filters: Flate (with PNG and TIFF predictors), LZW, ASCIIHex, ASCII85 and RunLength. Image codecs
//! (DCT, JPX, CCITT, JBIG2) are left encoded, as in lopdf.

use crate::{Dictionary, Error, Object, Result, Stream};

fn decompress_error(what: &str) -> Error {
    Error::Decompress(what.into())
}

/// Adler-32, the zlib checksum.
fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &x in chunk {
            a += x as u32;
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    (b << 16) | a
}

pub(crate) fn zlib_encode(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x9c];
    out.extend(zip::deflate::deflate(data, 6));
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

/// Inflates zlib data; raw deflate data (no header) is accepted too, as many writers get the header wrong.
pub(crate) fn zlib_decode(data: &[u8], limit: usize) -> Result<Vec<u8>> {
    let header_ok = data.len() >= 2 && data[0] & 0x0f == 8 && u16::from_be_bytes([data[0], data[1]]).is_multiple_of(31);
    let body = if header_ok { &data[2..] } else { data };
    match zip::inflate::inflate(body, limit) {
        Ok(out) => Ok(out),
        Err(e) if header_ok => zip::inflate::inflate(data, limit).map_err(|_| decompress_error(&e.to_string())),
        Err(e) => Err(decompress_error(&e.to_string())),
    }
}

fn param(params: Option<&Dictionary>, key: &[u8], default: i64) -> i64 {
    params.and_then(|p| p.get(key).ok()).and_then(|v| v.as_i64().ok()).unwrap_or(default)
}

/// Undoes a PNG (10 to 15) or TIFF (2) predictor.
fn unpredict(data: Vec<u8>, params: Option<&Dictionary>) -> Result<Vec<u8>> {
    let predictor = param(params, b"Predictor", 1);
    if predictor < 2 {
        return Ok(data);
    }
    let colors = param(params, b"Colors", 1).clamp(1, 32) as usize;
    let bits = param(params, b"BitsPerComponent", 8).clamp(1, 16) as usize;
    let columns = param(params, b"Columns", 1).clamp(1, 1 << 24) as usize;
    let bpp = (colors * bits).div_ceil(8).max(1);
    let row = (colors * bits * columns).div_ceil(8);
    if predictor == 2 {
        if bits != 8 {
            return Err(Error::Unsupported("TIFF predictor with other than 8 bits per component".into()));
        }
        let mut out = data;
        for r in out.chunks_mut(row) {
            for i in bpp..r.len() {
                r[i] = r[i].wrapping_add(r[i - bpp]);
            }
        }
        return Ok(out);
    }
    let mut out = Vec::with_capacity(data.len());
    let mut prev = vec![0u8; row];
    for chunk in data.chunks(row + 1) {
        if chunk.len() < 2 {
            break;
        }
        let kind = chunk[0];
        let mut cur = chunk[1..].to_vec();
        cur.resize(row, 0);
        for i in 0..row {
            let left = if i >= bpp { cur[i - bpp] } else { 0 };
            let up = prev[i];
            let up_left = if i >= bpp { prev[i - bpp] } else { 0 };
            cur[i] = match kind {
                0 => cur[i],
                1 => cur[i].wrapping_add(left),
                2 => cur[i].wrapping_add(up),
                3 => cur[i].wrapping_add(((left as u16 + up as u16) / 2) as u8),
                4 => {
                    let p = left as i16 + up as i16 - up_left as i16;
                    let (pa, pb, pc) = ((p - left as i16).abs(), (p - up as i16).abs(), (p - up_left as i16).abs());
                    let pred = if pa <= pb && pa <= pc {
                        left
                    } else if pb <= pc {
                        up
                    } else {
                        up_left
                    };
                    cur[i].wrapping_add(pred)
                }
                _ => return Err(decompress_error("unknown PNG predictor")),
            };
        }
        out.extend_from_slice(&cur);
        prev = cur;
    }
    Ok(out)
}

fn ascii_hex(data: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut high: Option<u8> = None;
    for &c in data {
        if c == b'>' {
            break;
        }
        if c.is_ascii_whitespace() {
            continue;
        }
        let v = (c as char).to_digit(16).ok_or_else(|| decompress_error("bad ASCIIHex digit"))? as u8;
        match high.take() {
            None => high = Some(v),
            Some(h) => out.push(h << 4 | v),
        }
    }
    if let Some(h) = high {
        out.push(h << 4);
    }
    Ok(out)
}

fn ascii85(data: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut group = [0u32; 5];
    let mut n = 0;
    let body = data.strip_prefix(b"<~").unwrap_or(data);
    for &c in body {
        match c {
            b'~' => break,
            b'z' if n == 0 => out.extend_from_slice(&[0; 4]),
            b'!'..=b'u' => {
                group[n] = (c - b'!') as u32;
                n += 1;
                if n == 5 {
                    let v = group.iter().fold(0u64, |acc, &d| acc * 85 + d as u64);
                    if v > u32::MAX as u64 {
                        return Err(decompress_error("ASCII85 group overflows"));
                    }
                    out.extend_from_slice(&(v as u32).to_be_bytes());
                    n = 0;
                }
            }
            c if c.is_ascii_whitespace() => {}
            _ => return Err(decompress_error("bad ASCII85 character")),
        }
    }
    if n > 1 {
        for g in group.iter_mut().skip(n) {
            *g = 84;
        }
        let v = group.iter().fold(0u64, |acc, &d| acc * 85 + d as u64) as u32;
        out.extend_from_slice(&v.to_be_bytes()[..n - 1]);
    }
    Ok(out)
}

fn run_length(data: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < data.len() {
        let len = data[i] as usize;
        i += 1;
        match len {
            128 => break,
            0..=127 => {
                let end = (i + len + 1).min(data.len());
                out.extend_from_slice(&data[i..end]);
                i = end;
            }
            _ => {
                if let Some(&b) = data.get(i) {
                    out.extend(std::iter::repeat_n(b, 257 - len));
                }
                i += 1;
            }
        }
    }
    Ok(out)
}

#[allow(clippy::if_same_then_else)]
fn lzw(data: &[u8], early_change: bool, limit: usize) -> Result<Vec<u8>> {
    let mut table: Vec<Vec<u8>> = Vec::new();
    let reset = |t: &mut Vec<Vec<u8>>| {
        t.clear();
        t.extend((0..=255u8).map(|b| vec![b]));
        t.push(Vec::new());
        t.push(Vec::new());
    };
    reset(&mut table);
    let mut out = Vec::new();
    let (mut bits, mut acc, mut width) = (0u32, 0u32, 9u32);
    let mut prev: Option<usize> = None;
    for &byte in data {
        acc = acc << 8 | byte as u32;
        bits += 8;
        while bits >= width {
            let code = ((acc >> (bits - width)) & ((1 << width) - 1)) as usize;
            bits -= width;
            match code {
                256 => {
                    reset(&mut table);
                    width = 9;
                    prev = None;
                    continue;
                }
                257 => return Ok(out),
                _ => {}
            }
            let entry = if code < table.len() {
                table[code].clone()
            } else if let Some(p) = prev {
                let mut e = table[p].clone();
                e.push(table[p][0]);
                e
            } else {
                return Err(decompress_error("bad LZW code"));
            };
            out.extend_from_slice(&entry);
            if out.len() > limit {
                return Err(decompress_error("the stream is larger than allowed"));
            }
            if let Some(p) = prev {
                let mut e = table[p].clone();
                e.push(entry[0]);
                table.push(e);
            }
            prev = Some(code);
            let next = table.len() + early_change as usize;
            width = if next >= 4096 {
                12
            } else if next >= 2048 {
                12
            } else if next >= 1024 {
                11
            } else if next >= 512 {
                10
            } else {
                9
            };
        }
    }
    Ok(out)
}

/// Decodes a stream, stopping at `limit` output bytes.
pub(crate) fn decode_stream(stream: &Stream, limit: usize) -> Result<Vec<u8>> {
    let filters = stream.filters()?;
    let params: Vec<Option<&Dictionary>> = match stream.dict.get(b"DecodeParms") {
        Ok(Object::Dictionary(d)) => vec![Some(d)],
        Ok(Object::Array(a)) => a.iter().map(|p| p.as_dict().ok()).collect(),
        _ => Vec::new(),
    };
    let mut data = stream.content.clone();
    for (i, f) in filters.iter().enumerate() {
        let p = params.get(i).copied().flatten();
        data = match *f {
            b"FlateDecode" | b"Fl" => unpredict(zlib_decode(&data, limit)?, p)?,
            b"LZWDecode" | b"LZW" => unpredict(lzw(&data, param(p, b"EarlyChange", 1) != 0, limit)?, p)?,
            b"ASCIIHexDecode" | b"AHx" => ascii_hex(&data)?,
            b"ASCII85Decode" | b"A85" => ascii85(&data)?,
            b"RunLengthDecode" | b"RL" => run_length(&data)?,
            other => return Err(Error::Unsupported(format!("the {} filter", String::from_utf8_lossy(other)))),
        };
        if data.len() > limit {
            return Err(decompress_error("the stream is larger than allowed"));
        }
    }
    Ok(data)
}
