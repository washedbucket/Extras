//! The smaller still image formats: QOI, TGA, PNM (PBM, PGM, PPM), farbfeld, ICO and baseline TIFF, read and written.
//! Every reader checks the pixel count against the data or a fixed limit before it allocates.

use crate::{DynamicImage, ImageBuffer, ImageError, ImageFormat, ImageResult, RgbaImage};

const LIMIT: u64 = 1 << 26;

fn bad<T>(what: &str) -> ImageResult<T> {
    Err(ImageError::Decoding(what.into()))
}

fn take<'a>(data: &'a [u8], at: usize, len: usize) -> ImageResult<&'a [u8]> {
    at.checked_add(len).and_then(|end| data.get(at..end)).map_or_else(|| bad("truncated image"), Ok)
}

fn pixels(width: u32, height: u32) -> ImageResult<usize> {
    let n = u64::from(width) * u64::from(height);
    if n == 0 || n > LIMIT {
        return Err(ImageError::Limits(format!("{width}x{height} is not a usable size")));
    }
    Ok(n as usize)
}

fn rgba(width: u32, height: u32, data: Vec<u8>) -> ImageResult<DynamicImage> {
    RgbaImage::from_raw(width, height, data)
        .map_or_else(|| bad("wrong pixel count"), |i| Ok(DynamicImage::ImageRgba8(i)))
}

fn le16(data: &[u8], at: usize) -> ImageResult<u32> {
    take(data, at, 2).map(|b| u32::from(u16::from_le_bytes([b[0], b[1]])))
}

fn be32(data: &[u8], at: usize) -> ImageResult<u32> {
    take(data, at, 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn le32(data: &[u8], at: usize) -> ImageResult<u32> {
    take(data, at, 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

pub(crate) fn dimensions(data: &[u8], format: ImageFormat) -> ImageResult<(u32, u32)> {
    match format {
        ImageFormat::Qoi => Ok((be32(data, 4)?, be32(data, 8)?)),
        ImageFormat::Farbfeld => Ok((be32(data, 8)?, be32(data, 12)?)),
        ImageFormat::Tga => Ok((le16(data, 12)?, le16(data, 14)?)),
        ImageFormat::Pnm => pnm_header(data).map(|h| (h.width, h.height)),
        _ => decode(data, format).map(|i| i.dimensions()),
    }
}

pub(crate) fn decode(data: &[u8], format: ImageFormat) -> ImageResult<DynamicImage> {
    match format {
        ImageFormat::Qoi => qoi(data),
        ImageFormat::Farbfeld => farbfeld(data),
        ImageFormat::Tga => tga(data),
        ImageFormat::Pnm => pnm(data),
        ImageFormat::Ico => ico(data),
        ImageFormat::Tiff => tiff(data),
        other => Err(ImageError::Unsupported(format!("reading {other:?} is not supported"))),
    }
}

fn qoi_hash(p: [u8; 4]) -> usize {
    (usize::from(p[0]) * 3 + usize::from(p[1]) * 5 + usize::from(p[2]) * 7 + usize::from(p[3]) * 11) % 64
}

fn qoi(data: &[u8]) -> ImageResult<DynamicImage> {
    if !data.starts_with(b"qoif") {
        return bad("not a QOI image");
    }
    let (width, height) = dimensions(data, ImageFormat::Qoi)?;
    let count = pixels(width, height)?;
    let mut out = Vec::with_capacity(count.min(data.len() * 62) * 4);
    let mut seen = [[0u8; 4]; 64];
    let mut p = [0, 0, 0, 255u8];
    let mut at = 14;
    while out.len() < count * 4 {
        let op = take(data, at, 1)?[0];
        at += 1;
        let mut run = 1;
        match op {
            0xfe => {
                p[..3].copy_from_slice(take(data, at, 3)?);
                at += 3;
            }
            0xff => {
                p.copy_from_slice(take(data, at, 4)?);
                at += 4;
            }
            _ => match op >> 6 {
                0 => p = seen[usize::from(op)],
                1 => {
                    for (i, shift) in [4, 2, 0].into_iter().enumerate() {
                        p[i] = p[i].wrapping_add(((op >> shift) & 3).wrapping_sub(2));
                    }
                }
                2 => {
                    let next = take(data, at, 1)?[0];
                    at += 1;
                    let green = (op & 63).wrapping_sub(32);
                    p[0] = p[0].wrapping_add(green.wrapping_add(next >> 4).wrapping_sub(8));
                    p[1] = p[1].wrapping_add(green);
                    p[2] = p[2].wrapping_add(green.wrapping_add(next & 15).wrapping_sub(8));
                }
                _ => run = usize::from(op & 63) + 1,
            },
        }
        seen[qoi_hash(p)] = p;
        for _ in 0..run.min(count - out.len() / 4) {
            out.extend_from_slice(&p);
        }
    }
    rgba(width, height, out)
}

fn encode_qoi(image: &RgbaImage) -> Vec<u8> {
    let mut out = b"qoif".to_vec();
    out.extend_from_slice(&image.width().to_be_bytes());
    out.extend_from_slice(&image.height().to_be_bytes());
    out.extend_from_slice(&[4, 0]);
    let mut seen = [[0u8; 4]; 64];
    let mut last = [0, 0, 0, 255u8];
    let mut run = 0u8;
    for chunk in image.as_raw().chunks_exact(4) {
        let p = [chunk[0], chunk[1], chunk[2], chunk[3]];
        if p == last {
            run += 1;
            if run == 62 {
                out.push(0xc0 | (run - 1));
                run = 0;
            }
            continue;
        }
        if run > 0 {
            out.push(0xc0 | (run - 1));
            run = 0;
        }
        let slot = qoi_hash(p);
        if seen[slot] == p {
            out.push(slot as u8);
        } else {
            seen[slot] = p;
            if p[3] == last[3] {
                let d: [i8; 3] = std::array::from_fn(|i| p[i].wrapping_sub(last[i]) as i8);
                let (rg, bg) = (d[0].wrapping_sub(d[1]), d[2].wrapping_sub(d[1]));
                if d.iter().all(|v| (-2..2).contains(v)) {
                    out.push(0x40 | ((d[0] + 2) as u8) << 4 | ((d[1] + 2) as u8) << 2 | (d[2] + 2) as u8);
                } else if (-32..32).contains(&d[1]) && (-8..8).contains(&rg) && (-8..8).contains(&bg) {
                    out.push(0x80 | (d[1] + 32) as u8);
                    out.push(((rg + 8) as u8) << 4 | (bg + 8) as u8);
                } else {
                    out.extend_from_slice(&[0xfe, p[0], p[1], p[2]]);
                }
            } else {
                out.push(0xff);
                out.extend_from_slice(&p);
            }
        }
        last = p;
    }
    if run > 0 {
        out.push(0xc0 | (run - 1));
    }
    out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
    out
}

fn farbfeld(data: &[u8]) -> ImageResult<DynamicImage> {
    let (width, height) = dimensions(data, ImageFormat::Farbfeld)?;
    let count = pixels(width, height)?;
    let body = take(data, 16, count * 8)?;
    let samples = body.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
    ImageBuffer::from_raw(width, height, samples)
        .map_or_else(|| bad("wrong pixel count"), |i| Ok(DynamicImage::ImageRgba16(i)))
}

fn encode_farbfeld(image: &DynamicImage) -> Vec<u8> {
    let wide = image.to_rgba16();
    let mut out = b"farbfeld".to_vec();
    out.extend_from_slice(&wide.width().to_be_bytes());
    out.extend_from_slice(&wide.height().to_be_bytes());
    for s in wide.as_raw() {
        out.extend_from_slice(&s.to_be_bytes());
    }
    out
}

fn tga(data: &[u8]) -> ImageResult<DynamicImage> {
    let head = take(data, 0, 18)?;
    let (kind, depth) = (head[2], head[16]);
    if head[1] != 0
        || !matches!(kind, 2 | 3 | 10 | 11)
        || !matches!(depth, 8 | 24 | 32)
        || (depth == 8) != (kind & 3 == 3)
    {
        return Err(ImageError::Unsupported("this kind of TGA".into()));
    }
    let (width, height) = dimensions(data, ImageFormat::Tga)?;
    let count = pixels(width, height)?;
    let size = usize::from(depth / 8);
    let mut raw = Vec::new();
    let mut at = 18 + usize::from(head[0]);
    if kind < 8 {
        raw.extend_from_slice(take(data, at, count * size)?);
    }
    while raw.len() < count * size {
        let packet = take(data, at, 1)?[0];
        let n = usize::from(packet & 127) + 1;
        at += 1;
        if packet & 128 != 0 {
            let p = take(data, at, size)?;
            at += size;
            for _ in 0..n {
                raw.extend_from_slice(p);
            }
        } else {
            raw.extend_from_slice(take(data, at, n * size)?);
            at += n * size;
        }
    }
    raw.truncate(count * size);
    let (w, h) = (width as usize, height as usize);
    let mut out = vec![255u8; count * 4];
    for (i, p) in raw.chunks_exact(size).enumerate() {
        let x = if head[17] & 0x10 != 0 { w - 1 - i % w } else { i % w };
        let y = if head[17] & 0x20 != 0 { i / w } else { h - 1 - i / w };
        let to = &mut out[(y * w + x) * 4..][..4];
        match size {
            1 => to[..3].fill(p[0]),
            _ => {
                to[..3].copy_from_slice(&[p[2], p[1], p[0]]);
                if size == 4 {
                    to[3] = p[3];
                }
            }
        }
    }
    rgba(width, height, out)
}

fn encode_tga(image: &RgbaImage) -> ImageResult<Vec<u8>> {
    let (Ok(w), Ok(h)) = (u16::try_from(image.width()), u16::try_from(image.height())) else {
        return Err(ImageError::Limits("TGA holds at most 65535 pixels a side".into()));
    };
    let mut out = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&h.to_le_bytes());
    out.extend_from_slice(&[32, 0x28]);
    for p in image.as_raw().chunks_exact(4) {
        out.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
    }
    Ok(out)
}

struct Pnm {
    kind: u8,
    width: u32,
    height: u32,
    max: u32,
    body: usize,
}

fn number(data: &[u8], at: &mut usize) -> ImageResult<u32> {
    loop {
        match data.get(*at) {
            Some(b'#') => {
                while data.get(*at).is_some_and(|&c| c != b'\n') {
                    *at += 1;
                }
            }
            Some(c) if c.is_ascii_whitespace() => *at += 1,
            _ => break,
        }
    }
    let mut value = None::<u32>;
    while let Some(c) = data.get(*at).filter(|c| c.is_ascii_digit()) {
        value = value.unwrap_or(0).checked_mul(10).and_then(|v| v.checked_add(u32::from(c - b'0')));
        if value.is_none() {
            return bad("number too large");
        }
        *at += 1;
    }
    value.map_or_else(|| bad("missing number"), Ok)
}

fn pnm_header(data: &[u8]) -> ImageResult<Pnm> {
    let kind = match data.get(..2) {
        Some([b'P', k @ b'1'..=b'6']) => k - b'0',
        _ => return Err(ImageError::Unsupported("this kind of PNM".into())),
    };
    let mut at = 2;
    let width = number(data, &mut at)?;
    let height = number(data, &mut at)?;
    let max = if matches!(kind, 1 | 4) { 1 } else { number(data, &mut at)? };
    if max == 0 || max > 65535 {
        return bad("bad maximum value");
    }
    Ok(Pnm { kind, width, height, max, body: at + 1 })
}

fn pnm(data: &[u8]) -> ImageResult<DynamicImage> {
    let h = pnm_header(data)?;
    let count = pixels(h.width, h.height)?;
    let channels = if matches!(h.kind, 3 | 6) { 3 } else { 1 };
    if count * channels / 8 > data.len() {
        return bad("truncated image");
    }
    let wide = if h.max > 255 { 2 } else { 1 };
    let mut values = Vec::with_capacity(count * channels);
    let mut at = h.body - 1;
    match h.kind {
        1 => {
            while values.len() < count {
                match take(data, at, 1)?[0] {
                    b'0' => values.push(1),
                    b'1' => values.push(0),
                    _ => {}
                }
                at += 1;
            }
        }
        2 | 3 => {
            while values.len() < count * channels {
                values.push(number(data, &mut at)?);
            }
        }
        4 => {
            let row = (h.width as usize).div_ceil(8);
            let body = take(data, h.body, row * h.height as usize)?;
            for line in body.chunks_exact(row) {
                values.extend((0..h.width as usize).map(|x| u32::from(line[x / 8] >> (7 - x % 8) & 1 == 0)));
            }
        }
        _ => {
            let body = take(data, h.body, count * channels * wide)?;
            values.extend(body.chunks_exact(wide).map(|c| c.iter().fold(0, |v, &b| v << 8 | u32::from(b))));
        }
    }
    let scale = |v: u32| ((v.min(h.max) * 255 + h.max / 2) / h.max) as u8;
    let mut out = Vec::with_capacity(count * 4);
    for p in values.chunks_exact(channels) {
        out.extend_from_slice(&[scale(p[0]), scale(p[channels / 2]), scale(p[channels - 1]), 255]);
    }
    rgba(h.width, h.height, out)
}

fn encode_pnm(image: &DynamicImage) -> Vec<u8> {
    let rgb = image.to_rgb8();
    let mut out = format!("P6\n{} {}\n255\n", rgb.width(), rgb.height()).into_bytes();
    out.extend_from_slice(rgb.as_raw());
    out
}

fn ico(data: &[u8]) -> ImageResult<DynamicImage> {
    let count = le16(data, 4)? as usize;
    let mut best = None::<(u32, usize, usize)>;
    for i in 0..count.min(256) {
        let entry = take(data, 6 + i * 16, 16)?;
        let side = |v: u8| if v == 0 { 256 } else { u32::from(v) };
        let area = side(entry[0]) * side(entry[1]);
        let (len, at) = (le32(entry, 8)? as usize, le32(entry, 12)? as usize);
        if best.is_none_or(|(a, ..)| area > a) {
            best = Some((area, at, len));
        }
    }
    let Some((_, at, len)) = best else { return bad("no images in the icon") };
    let entry = take(data, at, len)?;
    if entry.starts_with(b"\x89PNG") {
        return crate::codecs::png::decode(entry);
    }
    let (width, height, depth) = (le32(entry, 4)?, le32(entry, 8)? / 2, le16(entry, 14)?);
    if depth != 32 && depth != 24 {
        return Err(ImageError::Unsupported("palette icons".into()));
    }
    let n = pixels(width, height)?;
    let size = depth as usize / 8;
    let stride = (width as usize * size).div_ceil(4) * 4;
    let head = le32(entry, 0)? as usize;
    let body = take(entry, head, stride * height as usize)?;
    let mask_stride = (width as usize).div_ceil(32) * 4;
    let mask = entry.get(head + body.len()..).filter(|m| m.len() >= mask_stride * height as usize);
    let mut out = Vec::with_capacity(n * 4);
    for y in (0..height as usize).rev() {
        for x in 0..width as usize {
            let p = &body[y * stride + x * size..][..size];
            let hidden = mask.is_some_and(|m| m[y * mask_stride + x / 8] >> (7 - x % 8) & 1 == 1);
            let alpha = if size == 4 {
                p[3]
            } else if hidden {
                0
            } else {
                255
            };
            out.extend_from_slice(&[p[2], p[1], p[0], alpha]);
        }
    }
    rgba(width, height, out)
}

fn encode_ico(image: &DynamicImage) -> ImageResult<Vec<u8>> {
    let (width, height) = image.dimensions();
    if width > 256 || height > 256 {
        return Err(ImageError::Limits("an icon is at most 256x256".into()));
    }
    let png = crate::codecs::png::encode(&DynamicImage::ImageRgba8(image.to_rgba8()));
    let mut out = vec![0, 0, 1, 0, 1, 0, width as u8, height as u8, 0, 0, 1, 0, 32, 0];
    out.extend_from_slice(&(png.len() as u32).to_le_bytes());
    out.extend_from_slice(&22u32.to_le_bytes());
    out.extend_from_slice(&png);
    Ok(out)
}

fn unpack_bits(data: &[u8], out: &mut Vec<u8>, want: usize) -> ImageResult<()> {
    let end = out.len() + want;
    let mut at = 0;
    while out.len() < end {
        let n = take(data, at, 1)?[0] as i8;
        at += 1;
        if n >= 0 {
            let len = n as usize + 1;
            out.extend_from_slice(take(data, at, len)?);
            at += len;
        } else if n != -128 {
            let value = take(data, at, 1)?[0];
            at += 1;
            out.extend(std::iter::repeat_n(value, 1 + usize::from(n.unsigned_abs())));
        }
    }
    out.truncate(end);
    Ok(())
}

fn tiff(data: &[u8]) -> ImageResult<DynamicImage> {
    let big = data.starts_with(b"MM");
    let u16_at = |at| {
        take(data, at, 2)
            .map(|b| u32::from(if big { u16::from_be_bytes([b[0], b[1]]) } else { u16::from_le_bytes([b[0], b[1]]) }))
    };
    let u32_at = |at| if big { be32(data, at) } else { le32(data, at) };
    let ifd = u32_at(4)? as usize;
    let (mut width, mut height, mut bits, mut compression, mut photometric, mut samples, mut rows, mut predictor) =
        (0, 0, 1, 1, 1, 1, u32::MAX, 1);
    let (mut offsets, mut lengths) = (Vec::new(), Vec::new());
    for i in 0..u16_at(ifd)? as usize {
        let at = ifd + 2 + i * 12;
        let (tag, kind, count) = (u16_at(at)?, u16_at(at + 2)?, u32_at(at + 4)? as usize);
        let size = if kind == 3 { 2 } else { 4 };
        if count > data.len() / size {
            return bad("tag too long");
        }
        let start = if count * size <= 4 { at + 8 } else { u32_at(at + 8)? as usize };
        let value = |n: usize| if kind == 3 { u16_at(start + n * 2) } else { u32_at(start + n * 4) };
        match tag {
            256 => width = value(0)?,
            257 => height = value(0)?,
            258 => bits = value(0)?,
            259 => compression = value(0)?,
            262 => photometric = value(0)?,
            273 => offsets = (0..count).map(value).collect::<ImageResult<Vec<_>>>()?,
            277 => samples = value(0)?,
            278 => rows = value(0)?,
            279 => lengths = (0..count).map(value).collect::<ImageResult<Vec<_>>>()?,
            317 => predictor = value(0)?,
            _ => {}
        }
    }
    if bits != 8 || !matches!(compression, 1 | 32773) || !matches!(photometric, 0..=2) || !matches!(samples, 1 | 3 | 4)
    {
        return Err(ImageError::Unsupported("only 8 bit gray or RGB TIFF, plain or PackBits".into()));
    }
    let n = pixels(width, height)?;
    let samples = samples as usize;
    let line = width as usize * samples;
    let mut raw = Vec::new();
    let mut left = height;
    for (&at, &len) in offsets.iter().zip(&lengths) {
        let here = left.min(rows);
        let want = line * here as usize;
        let strip = take(data, at as usize, len as usize)?;
        if compression == 1 {
            raw.extend_from_slice(take(strip, 0, want)?);
        } else {
            unpack_bits(strip, &mut raw, want)?;
        }
        left -= here;
        if left == 0 {
            break;
        }
    }
    if raw.len() != line * height as usize {
        return bad("truncated image");
    }
    if predictor == 2 {
        for row in raw.chunks_exact_mut(line) {
            for i in samples..line {
                row[i] = row[i].wrapping_add(row[i - samples]);
            }
        }
    }
    let mut out = Vec::with_capacity(n * 4);
    for p in raw.chunks_exact(samples) {
        if samples == 1 {
            let v = if photometric == 0 { 255 - p[0] } else { p[0] };
            out.extend_from_slice(&[v, v, v, 255]);
        } else {
            out.extend_from_slice(&[p[0], p[1], p[2], *p.get(3).unwrap_or(&255)]);
        }
    }
    rgba(width, height, out)
}

fn encode_tiff(image: &RgbaImage) -> ImageResult<Vec<u8>> {
    let length = u32::try_from(image.as_raw().len()).map_err(|_| ImageError::Limits("too large for TIFF".into()))?;
    let ifd = 8 + length + 8;
    let mut out = b"II*\0".to_vec();
    out.extend_from_slice(&ifd.to_le_bytes());
    out.extend_from_slice(image.as_raw());
    for _ in 0..4 {
        out.extend_from_slice(&8u16.to_le_bytes());
    }
    let tags: [(u16, u16, u32, u32); 11] = [
        (256, 4, 1, image.width()),
        (257, 4, 1, image.height()),
        (258, 3, 4, 8 + length),
        (259, 3, 1, 1),
        (262, 3, 1, 2),
        (273, 4, 1, 8),
        (277, 3, 1, 4),
        (278, 4, 1, image.height()),
        (279, 4, 1, length),
        (284, 3, 1, 1),
        (338, 3, 1, 2),
    ];
    out.extend_from_slice(&(tags.len() as u16).to_le_bytes());
    for (tag, kind, count, value) in tags {
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(&0u32.to_le_bytes());
    Ok(out)
}

pub(crate) fn encode(image: &DynamicImage, format: ImageFormat) -> ImageResult<Vec<u8>> {
    match format {
        ImageFormat::Qoi => Ok(encode_qoi(&image.to_rgba8())),
        ImageFormat::Farbfeld => Ok(encode_farbfeld(image)),
        ImageFormat::Tga => encode_tga(&image.to_rgba8()),
        ImageFormat::Pnm => Ok(encode_pnm(image)),
        ImageFormat::Ico => encode_ico(image),
        ImageFormat::Tiff => encode_tiff(&image.to_rgba8()),
        other => Err(ImageError::Unsupported(format!("writing {other:?} is not supported"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> RgbaImage {
        let data = (0..19 * 7)
            .flat_map(|i: u32| {
                [
                    (i / 9) as u8,
                    (i * 5) as u8,
                    if i < 40 { 7 } else { (i * i) as u8 },
                    if i % 31 == 0 { 9 } else { 255 },
                ]
            })
            .collect();
        RgbaImage::from_raw(19, 7, data).expect("size")
    }

    #[test]
    fn every_format_reads_what_it_writes() {
        let image = DynamicImage::ImageRgba8(sample());
        for format in [
            ImageFormat::Qoi,
            ImageFormat::Farbfeld,
            ImageFormat::Tga,
            ImageFormat::Pnm,
            ImageFormat::Ico,
            ImageFormat::Tiff,
        ] {
            let file = encode(&image, format).expect("encode");
            assert_eq!(dimensions(&file, format).expect("size"), (19, 7), "{format:?}");
            let back = decode(&file, format).expect("decode").to_rgba8();
            let mut want = image.to_rgba8().into_raw();
            if format == ImageFormat::Pnm {
                want.chunks_exact_mut(4).for_each(|p| p[3] = 255);
            }
            assert_eq!(back.into_raw(), want, "{format:?}");
            for cut in [0, 3, file.len() / 2] {
                let _ = decode(&file[..cut], format);
            }
        }
    }
}
