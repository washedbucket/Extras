//! BMP: decoding 1, 4, 8, 16, 24 and 32-bit bitmaps (with palettes, bit-field masks, RLE4/RLE8 and top-down
//! rows) and encoding 24-bit RGB or 32-bit RGBA.

use super::read_all;
use crate::{DynamicImage, ImageBuffer, ImageError, ImageResult};

fn err(what: &str) -> ImageError {
    ImageError::decoding(format!("BMP: {what}"))
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}

pub(crate) fn dimensions(data: &[u8]) -> ImageResult<(u32, u32)> {
    if data.len() < 26 || !data.starts_with(b"BM") {
        return Err(err("not a BMP file"));
    }
    let header = u32_at(data, 14);
    if header == 12 {
        return Ok((u16_at(data, 18) as u32, u16_at(data, 20) as u32));
    }
    let w = u32_at(data, 18) as i32;
    let h = u32_at(data, 22) as i32;
    Ok((w.unsigned_abs(), h.unsigned_abs()))
}

/// Reads a masked channel scaled to 8 bits.
fn masked(v: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 255;
    }
    let shift = mask.trailing_zeros();
    let bits = (mask >> shift).count_ones();
    let x = (v & mask) >> shift;
    if bits >= 8 { (x >> (bits - 8)) as u8 } else { ((x * 255) / ((1 << bits) - 1)) as u8 }
}

pub(crate) fn decode(data: &[u8]) -> ImageResult<DynamicImage> {
    let (w, h) = dimensions(data)?;
    let header = u32_at(data, 14) as usize;
    if 14 + header > data.len() || w == 0 || h == 0 {
        return Err(err("bad header"));
    }
    let core = header == 12;
    let top_down = !core && (u32_at(data, 22) as i32) < 0;
    let bpp = if core { u16_at(data, 24) } else { u16_at(data, 28) } as usize;
    let compression = if core { 0 } else { u32_at(data, 30) };
    let offset = u32_at(data, 10) as usize;
    let (mut rm, mut gm, mut bm, mut am) = (0x00ff_0000u32, 0x0000_ff00u32, 0x0000_00ffu32, 0u32);
    if bpp == 16 {
        (rm, gm, bm) = (0x7c00, 0x03e0, 0x001f);
    }
    if compression == 3 || compression == 6 {
        let at = if header >= 52 { 14 + 40 } else { 14 + header };
        if at + 12 <= data.len() {
            rm = u32_at(data, at);
            gm = u32_at(data, at + 4);
            bm = u32_at(data, at + 8);
            if (header >= 56 || compression == 6) && at + 16 <= data.len() {
                am = u32_at(data, at + 12);
            }
        }
    } else if bpp == 32 && header >= 56 {
        am = u32_at(data, 14 + 52);
    }
    let colors_used = if core { 0 } else { u32_at(data, 46) as usize };
    let palette_entries = if bpp <= 8 { if colors_used == 0 { 1 << bpp } else { colors_used.min(256) } } else { 0 };
    let entry = if core { 3 } else { 4 };
    let palette: Vec<[u8; 3]> = (0..palette_entries)
        .filter_map(|i| {
            let at = 14 + header + i * entry;
            data.get(at..at + 3).map(|p| [p[2], p[1], p[0]])
        })
        .collect();
    let (w, h) = (w as usize, h as usize);
    if w.checked_mul(h).is_none_or(|n| n > 1 << 28) {
        return Err(ImageError::Limits("the bitmap is too large".into()));
    }
    let mut rgba = vec![0u8; w * h * 4];
    let mut any_alpha = false;
    let put = |rgba: &mut Vec<u8>, x: usize, y: usize, p: [u8; 4]| {
        let row = if top_down { y } else { h - 1 - y };
        let i = (row * w + x) * 4;
        rgba[i..i + 4].copy_from_slice(&p);
    };
    let pal = |i: usize| palette.get(i).copied().unwrap_or([0, 0, 0]);
    if compression == 1 || compression == 2 {
        // RLE8 / RLE4: rows in file order (bottom-up).
        let (mut x, mut y, mut p) = (0usize, 0usize, offset);
        while p + 1 < data.len() && y < h {
            let (n, v) = (data[p] as usize, data[p + 1]);
            p += 2;
            if n > 0 {
                for k in 0..n {
                    let idx = if compression == 1 {
                        v as usize
                    } else if k % 2 == 0 {
                        (v >> 4) as usize
                    } else {
                        (v & 15) as usize
                    };
                    if x < w {
                        let c = pal(idx);
                        put(&mut rgba, x, y, [c[0], c[1], c[2], 255]);
                    }
                    x += 1;
                }
                continue;
            }
            match v {
                0 => {
                    x = 0;
                    y += 1;
                }
                1 => break,
                2 => {
                    x += *data.get(p).unwrap_or(&0) as usize;
                    y += *data.get(p + 1).unwrap_or(&0) as usize;
                    p += 2;
                }
                count => {
                    let count = count as usize;
                    for k in 0..count {
                        let idx = if compression == 1 {
                            *data.get(p + k).unwrap_or(&0) as usize
                        } else {
                            let b = *data.get(p + k / 2).unwrap_or(&0);
                            if k % 2 == 0 { (b >> 4) as usize } else { (b & 15) as usize }
                        };
                        if x < w && y < h {
                            let c = pal(idx);
                            put(&mut rgba, x, y, [c[0], c[1], c[2], 255]);
                        }
                        x += 1;
                    }
                    let used = if compression == 1 { count } else { count.div_ceil(2) };
                    p += used + used % 2;
                }
            }
        }
    } else {
        if !matches!(compression, 0 | 3 | 6) {
            return Err(ImageError::Unsupported("BMP compression other than none, RLE and bit fields".into()));
        }
        let stride = (w * bpp).div_ceil(32) * 4;
        for y in 0..h {
            let row =
                data.get(offset + y * stride..offset + (y + 1) * stride).ok_or_else(|| err("pixel data cut short"))?;
            for x in 0..w {
                let p = match bpp {
                    1 | 2 | 4 | 8 => {
                        let per = 8 / bpp;
                        let b = row[x / per];
                        let shift = 8 - bpp * (x % per + 1);
                        let c = pal(((b >> shift) as usize) & ((1 << bpp) - 1));
                        [c[0], c[1], c[2], 255]
                    }
                    16 => {
                        let v = u16_at(row, x * 2) as u32;
                        [masked(v, rm), masked(v, gm), masked(v, bm), if am != 0 { masked(v, am) } else { 255 }]
                    }
                    24 => [row[x * 3 + 2], row[x * 3 + 1], row[x * 3], 255],
                    32 => {
                        let v = u32_at(row, x * 4);
                        [masked(v, rm), masked(v, gm), masked(v, bm), if am != 0 { masked(v, am) } else { 255 }]
                    }
                    _ => return Err(ImageError::Unsupported(format!("{bpp}-bit BMP"))),
                };
                any_alpha |= p[3] != 255;
                put(&mut rgba, x, y, p);
            }
        }
    }
    let (w, h) = (w as u32, h as u32);
    if any_alpha {
        Ok(DynamicImage::ImageRgba8(ImageBuffer::from_raw(w, h, rgba).expect("sizes match")))
    } else {
        Ok(DynamicImage::ImageRgb8(
            ImageBuffer::from_raw(w, h, crate::buffer::rgba8_to_rgb8(&rgba)).expect("sizes match"),
        ))
    }
}

pub(crate) fn encode(image: &DynamicImage) -> Vec<u8> {
    let alpha = image.color().has_alpha();
    let rgba = image.to_rgba8();
    let (w, h) = (rgba.width() as usize, rgba.height() as usize);
    let bpp = if alpha { 4 } else { 3 };
    let stride = (w * bpp).div_ceil(4) * 4;
    let header = if alpha { 108 } else { 40 };
    let offset = 14 + header;
    let size = offset + stride * h;
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&(offset as u32).to_le_bytes());
    out.extend_from_slice(&(header as u32).to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&((bpp * 8) as u16).to_le_bytes());
    out.extend_from_slice(&(if alpha { 3u32 } else { 0 }).to_le_bytes());
    out.extend_from_slice(&((stride * h) as u32).to_le_bytes());
    out.extend_from_slice(&2835u32.to_le_bytes());
    out.extend_from_slice(&2835u32.to_le_bytes());
    out.extend_from_slice(&[0; 8]);
    if alpha {
        for m in [0x00ff_0000u32, 0x0000_ff00, 0x0000_00ff, 0xff00_0000] {
            out.extend_from_slice(&m.to_le_bytes());
        }
        out.extend_from_slice(b"BGRs");
        out.extend_from_slice(&[0; 48]);
    }
    let raw = rgba.as_raw();
    for y in (0..h).rev() {
        let start = out.len();
        for x in 0..w {
            let p = &raw[(y * w + x) * 4..(y * w + x) * 4 + 4];
            out.extend_from_slice(&[p[2], p[1], p[0]]);
            if alpha {
                out.push(p[3]);
            }
        }
        out.resize(start + stride, 0);
    }
    out
}

/// The BMP decoder; decodes on construction.
pub struct BmpDecoder<R> {
    image: DynamicImage,
    _r: std::marker::PhantomData<R>,
}

impl<R: std::io::Read> BmpDecoder<R> {
    pub fn new(r: R) -> ImageResult<BmpDecoder<R>> {
        Ok(BmpDecoder { image: decode(&read_all(r)?)?, _r: std::marker::PhantomData })
    }
}

impl<R> crate::ImageDecoder for BmpDecoder<R> {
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
