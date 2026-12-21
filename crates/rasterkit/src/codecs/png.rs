//! PNG and APNG: decoding every colour type, bit depth and Adam7 interlacing, and encoding with per-row filter
//! choice. Deflate comes from own/zip.

use super::{adler32, read_all};
use crate::color::{Luma, LumaA, Rgb, Rgba};
use crate::{AnimationDecoder, Delay, DynamicImage, Frame, Frames, ImageBuffer, ImageError, ImageResult, RgbaImage};

const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

#[derive(Clone, Copy)]
pub(crate) struct Info {
    pub width: u32,
    pub height: u32,
    depth: u8,
    color: u8,
    interlace: bool,
}

fn chunks(data: &[u8]) -> ImageResult<Vec<(&[u8], &[u8])>> {
    if !data.starts_with(SIGNATURE) {
        return Err(ImageError::decoding("not a PNG file"));
    }
    let mut out = Vec::new();
    let mut p = 8;
    while p + 8 <= data.len() {
        let len = u32::from_be_bytes(data[p..p + 4].try_into().unwrap()) as usize;
        let kind = &data[p + 4..p + 8];
        let body_end = p + 8 + len;
        if body_end + 4 > data.len() {
            // A truncated last chunk: keep what came before it.
            break;
        }
        out.push((kind, &data[p + 8..body_end]));
        if kind == b"IEND" {
            break;
        }
        p = body_end + 4;
    }
    Ok(out)
}

pub(crate) fn info(data: &[u8]) -> ImageResult<Info> {
    let list = chunks(data)?;
    let (_, h) = list.iter().find(|(k, _)| *k == b"IHDR").ok_or_else(|| ImageError::decoding("PNG has no IHDR"))?;
    if h.len() < 13 {
        return Err(ImageError::decoding("PNG IHDR is too short"));
    }
    let info = Info {
        width: u32::from_be_bytes(h[0..4].try_into().unwrap()),
        height: u32::from_be_bytes(h[4..8].try_into().unwrap()),
        depth: h[8],
        color: h[9],
        interlace: h[12] == 1,
    };
    let ok = matches!(
        (info.color, info.depth),
        (0, 1 | 2 | 4 | 8 | 16) | (2, 8 | 16) | (3, 1 | 2 | 4 | 8) | (4, 8 | 16) | (6, 8 | 16)
    );
    if !ok || info.width == 0 || info.height == 0 {
        return Err(ImageError::decoding("PNG has an invalid header"));
    }
    Ok(info)
}

fn channels(color: u8) -> usize {
    match color {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        _ => 4,
    }
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = a as i16 + b as i16 - c as i16;
    let (pa, pb, pc) = ((p - a as i16).abs(), (p - b as i16).abs(), (p - c as i16).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// Reverses the row filters of one (sub)image in place; returns the raw rows.
fn unfilter(data: &[u8], width: usize, height: usize, bpp_bits: usize) -> ImageResult<Vec<u8>> {
    let stride = (width * bpp_bits).div_ceil(8);
    let mut out = vec![0u8; stride * height];
    let zero = vec![0u8; stride];
    for y in 0..height {
        let at = y * (stride + 1);
        if at + 1 + stride > data.len() {
            return Err(ImageError::decoding("PNG image data is too short"));
        }
        let src = &data[at + 1..at + 1 + stride];
        let (done, rest) = out.split_at_mut(y * stride);
        let prev = if y > 0 { &done[(y - 1) * stride..] } else { &zero[..] };
        let row = &mut rest[..stride];
        match bpp_bits.div_ceil(8).max(1) {
            1 => unfilter_row::<1>(data[at], src, prev, row)?,
            2 => unfilter_row::<2>(data[at], src, prev, row)?,
            3 => unfilter_row::<3>(data[at], src, prev, row)?,
            4 => unfilter_row::<4>(data[at], src, prev, row)?,
            6 => unfilter_row::<6>(data[at], src, prev, row)?,
            _ => unfilter_row::<8>(data[at], src, prev, row)?,
        }
    }
    Ok(out)
}
fn unfilter_row<const N: usize>(kind: u8, src: &[u8], prev: &[u8], row: &mut [u8]) -> ImageResult<()> {
    let pixels = row.chunks_exact_mut(N).zip(src.chunks_exact(N)).zip(prev.chunks_exact(N));
    let mut left = [0u8; N];
    let mut corner = [0u8; N];
    match kind {
        0 => row.copy_from_slice(src),
        1 => {
            for ((out, raw), _) in pixels {
                for i in 0..N {
                    left[i] = raw[i].wrapping_add(left[i]);
                }
                out.copy_from_slice(&left);
            }
        }
        2 => {
            for ((x, &raw), &above) in row.iter_mut().zip(src).zip(prev) {
                *x = raw.wrapping_add(above);
            }
        }
        3 => {
            for ((out, raw), above) in pixels {
                for i in 0..N {
                    left[i] = raw[i].wrapping_add(((u16::from(left[i]) + u16::from(above[i])) / 2) as u8);
                }
                out.copy_from_slice(&left);
            }
        }
        4 => {
            for ((out, raw), above) in pixels {
                for i in 0..N {
                    left[i] = raw[i].wrapping_add(paeth(left[i], above[i], corner[i]));
                    corner[i] = above[i];
                }
                out.copy_from_slice(&left);
            }
        }
        _ => return Err(ImageError::decoding("PNG has an unknown filter type")),
    }
    Ok(())
}
/// Sample `x` of a packed row of `depth`-bit samples.
fn sample(row: &[u8], x: usize, depth: u8) -> u16 {
    match depth {
        8 => row[x] as u16,
        16 => u16::from_be_bytes([row[2 * x], row[2 * x + 1]]),
        d => {
            let per = 8 / d as usize;
            let byte = row[x / per];
            let shift = 8 - d as usize * (x % per + 1);
            ((byte >> shift) & ((1u8 << d) - 1)) as u16
        }
    }
}

struct Palette {
    rgb: Vec<[u8; 3]>,
    alpha: Vec<u8>,
}

/// Decodes the image data of one frame into RGBA16 samples (so every layout goes through one path), plus whether
/// the result has alpha.
fn frame_pixels(
    raw: &[u8],
    w: usize,
    h: usize,
    info: &Info,
    palette: &Palette,
    trns: Option<&[u8]>,
) -> ImageResult<Vec<[u16; 4]>> {
    let ch = channels(info.color);
    let bits = ch * info.depth as usize;
    let max = if info.depth == 16 { 65535u32 } else { (1u32 << info.depth) - 1 };
    let scale = |v: u16| -> u16 { if info.depth == 16 { v } else { (v as u32 * 65535 / max) as u16 } };
    let key: Option<[u16; 3]> = trns.and_then(|t| match info.color {
        0 if t.len() >= 2 => Some([u16::from_be_bytes([t[0], t[1]]); 3]),
        2 if t.len() >= 6 => {
            Some([u16::from_be_bytes([t[0], t[1]]), u16::from_be_bytes([t[2], t[3]]), u16::from_be_bytes([t[4], t[5]])])
        }
        _ => None,
    });
    let mut out = vec![[0u16; 4]; w * h];
    let mut place =
        |rows: &[u8], pw: usize, ph: usize, x0: usize, y0: usize, dx: usize, dy: usize| -> ImageResult<()> {
            let stride = (pw * bits).div_ceil(8);
            for py in 0..ph {
                let row = &rows[py * stride..(py + 1) * stride];
                for px in 0..pw {
                    let s = |c: usize| sample(row, px * ch + c, info.depth);
                    let p = match info.color {
                        0 => {
                            let g = s(0);
                            let a = if key.is_some_and(|k| k[0] == g) { 0 } else { 65535 };
                            [scale(g), scale(g), scale(g), a]
                        }
                        2 => {
                            let (r, g, b) = (s(0), s(1), s(2));
                            let a = if key.is_some_and(|k| k == [r, g, b]) { 0 } else { 65535 };
                            [scale(r), scale(g), scale(b), a]
                        }
                        3 => {
                            let i = s(0) as usize;
                            let c = palette.rgb.get(i).copied().unwrap_or([0, 0, 0]);
                            let a = palette.alpha.get(i).copied().unwrap_or(255);
                            [c[0] as u16 * 257, c[1] as u16 * 257, c[2] as u16 * 257, a as u16 * 257]
                        }
                        4 => [scale(s(0)), scale(s(0)), scale(s(0)), scale(s(1))],
                        _ => [scale(s(0)), scale(s(1)), scale(s(2)), scale(s(3))],
                    };
                    let (x, y) = (x0 + px * dx, y0 + py * dy);
                    if x < w && y < h {
                        out[y * w + x] = p;
                    }
                }
            }
            Ok(())
        };
    if info.interlace {
        const PASSES: [(usize, usize, usize, usize); 7] =
            [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)];
        let mut at = 0;
        for (x0, y0, dx, dy) in PASSES {
            let pw = (w + dx - 1 - x0) / dx;
            let ph = (h + dy - 1 - y0) / dy;
            if pw == 0 || ph == 0 {
                continue;
            }
            let len = ((pw * bits).div_ceil(8) + 1) * ph;
            let part = raw.get(at..at + len).ok_or_else(|| ImageError::decoding("PNG image data is too short"))?;
            let rows = unfilter(part, pw, ph, bits)?;
            place(&rows, pw, ph, x0, y0, dx, dy)?;
            at += len;
        }
    } else {
        let rows = unfilter(raw, w, h, bits)?;
        place(&rows, w, h, 0, 0, 1, 1)?;
    }
    Ok(out)
}

fn inflate(zdata: &[u8], expected: usize) -> ImageResult<Vec<u8>> {
    if zdata.len() < 2 {
        return Err(ImageError::decoding("PNG image data is empty"));
    }
    zip::inflate::inflate(&zdata[2..], expected + 1024)
        .map_err(|e| ImageError::decoding(format!("PNG image data: {e}")))
}

fn raw_len(w: usize, h: usize, info: &Info) -> usize {
    let bits = channels(info.color) * info.depth as usize;
    if info.interlace { ((w * bits).div_ceil(8) + 1) * h * 2 + 64 } else { ((w * bits).div_ceil(8) + 1) * h }
}

/// Builds the output image in the layout the file declares.
fn to_dynamic(px: &[[u16; 4]], w: u32, h: u32, info: &Info, has_alpha: bool) -> DynamicImage {
    let wide = info.depth == 16;
    let gray = matches!(info.color, 0 | 4);
    let alpha = has_alpha || matches!(info.color, 4 | 6);
    let c8 = |v: u16| (v >> 8) as u8;
    match (gray, alpha, wide) {
        (true, false, false) => {
            DynamicImage::ImageLuma8(ImageBuffer::from_raw(w, h, px.iter().map(|p| c8(p[0])).collect()).unwrap())
        }
        (true, true, false) => DynamicImage::ImageLumaA8(
            ImageBuffer::from_raw(w, h, px.iter().flat_map(|p| [c8(p[0]), c8(p[3])]).collect()).unwrap(),
        ),
        (false, false, false) => DynamicImage::ImageRgb8(
            ImageBuffer::from_raw(w, h, px.iter().flat_map(|p| [c8(p[0]), c8(p[1]), c8(p[2])]).collect()).unwrap(),
        ),
        (false, true, false) => DynamicImage::ImageRgba8(
            ImageBuffer::from_raw(w, h, px.iter().flat_map(|p| [c8(p[0]), c8(p[1]), c8(p[2]), c8(p[3])]).collect())
                .unwrap(),
        ),
        (true, false, true) => DynamicImage::ImageLuma16(
            ImageBuffer::<Luma<u16>, _>::from_raw(w, h, px.iter().map(|p| p[0]).collect()).unwrap(),
        ),
        (true, true, true) => DynamicImage::ImageLumaA16(
            ImageBuffer::<LumaA<u16>, _>::from_raw(w, h, px.iter().flat_map(|p| [p[0], p[3]]).collect()).unwrap(),
        ),
        (false, false, true) => DynamicImage::ImageRgb16(
            ImageBuffer::<Rgb<u16>, _>::from_raw(w, h, px.iter().flat_map(|p| [p[0], p[1], p[2]]).collect()).unwrap(),
        ),
        (false, true, true) => DynamicImage::ImageRgba16(
            ImageBuffer::<Rgba<u16>, _>::from_raw(w, h, px.iter().flat_map(|p| *p).collect()).unwrap(),
        ),
    }
}

fn palette_and_trns<'a>(list: &[(&'a [u8], &'a [u8])]) -> (Palette, Option<&'a [u8]>) {
    let plte = list.iter().find(|(k, _)| *k == b"PLTE").map(|(_, b)| *b).unwrap_or(&[]);
    let trns = list.iter().find(|(k, _)| *k == b"tRNS").map(|(_, b)| *b);
    let palette = Palette {
        rgb: plte.as_chunks::<3>().0.iter().map(|c| [c[0], c[1], c[2]]).collect(),
        alpha: trns.map(|t| t.to_vec()).unwrap_or_default(),
    };
    (palette, trns)
}

fn plain(raw: &[u8], info: &Info) -> ImageResult<DynamicImage> {
    let (w, h) = (info.width, info.height);
    let bytes = unfilter(raw, w as usize, h as usize, channels(info.color) * 8)?;
    let short = || ImageError::decoding("PNG image data is too short");
    Ok(match info.color {
        0 => DynamicImage::ImageLuma8(ImageBuffer::from_raw(w, h, bytes).ok_or_else(short)?),
        4 => DynamicImage::ImageLumaA8(ImageBuffer::from_raw(w, h, bytes).ok_or_else(short)?),
        2 => DynamicImage::ImageRgb8(ImageBuffer::from_raw(w, h, bytes).ok_or_else(short)?),
        _ => DynamicImage::ImageRgba8(ImageBuffer::from_raw(w, h, bytes).ok_or_else(short)?),
    })
}

pub(crate) fn decode(data: &[u8]) -> ImageResult<DynamicImage> {
    let info = info(data)?;
    let list = chunks(data)?;
    let (palette, trns) = palette_and_trns(&list);
    let parts: Vec<&[u8]> = list.iter().filter(|(k, _)| *k == b"IDAT").map(|(_, b)| *b).collect();
    let idat = parts.concat();
    let (w, h) = (info.width as usize, info.height as usize);
    let raw = inflate(&idat, raw_len(w, h, &info))?;
    if info.depth == 8 && !info.interlace && trns.is_none() && info.color != 3 {
        return plain(&raw, &info);
    }
    let px = frame_pixels(&raw, w, h, &info, &palette, trns)?;
    let has_alpha = trns.is_some();
    Ok(to_dynamic(&px, info.width, info.height, &info, has_alpha))
}

/// The PNG decoder; decodes on construction.
pub struct PngDecoder<R> {
    image: DynamicImage,
    data: Vec<u8>,
    _reader: std::marker::PhantomData<R>,
}

impl<R: std::io::Read> PngDecoder<R> {
    pub fn new(r: R) -> ImageResult<PngDecoder<R>> {
        let data = read_all(r)?;
        let image = decode(&data)?;
        Ok(PngDecoder { image, data, _reader: std::marker::PhantomData })
    }

    pub fn is_apng(&self) -> ImageResult<bool> {
        Ok(chunks(&self.data)?.iter().any(|(k, _)| *k == b"acTL"))
    }

    pub fn apng(self) -> ImageResult<ApngDecoder> {
        Ok(ApngDecoder { data: self.data })
    }
}

impl<R> crate::ImageDecoder for PngDecoder<R> {
    fn dimensions(&self) -> (u32, u32) {
        self.image.dimensions()
    }
    fn color_type(&self) -> crate::ColorType {
        self.image.color()
    }
    fn read_image(self, buf: &mut [u8]) -> ImageResult<()> {
        let bytes = self.image.as_bytes();
        if buf.len() < bytes.len() {
            return Err(ImageError::Parameter("the buffer is too small".into()));
        }
        buf[..bytes.len()].copy_from_slice(bytes);
        Ok(())
    }
    fn into_dynamic(self) -> ImageResult<DynamicImage> {
        Ok(self.image)
    }
}

/// The frames of an APNG, composed on the canvas.
pub struct ApngDecoder {
    data: Vec<u8>,
}

impl<'a> AnimationDecoder<'a> for ApngDecoder {
    fn into_frames(self) -> Frames<'a> {
        Frames::new(Box::new(apng_frames(&self.data).into_iter()))
    }
}

fn apng_frames(data: &[u8]) -> Vec<ImageResult<Frame>> {
    let run = || -> ImageResult<Vec<Frame>> {
        let info = info(data)?;
        let list = chunks(data)?;
        let (palette, trns) = palette_and_trns(&list);
        let (cw, ch) = (info.width, info.height);
        let mut canvas = RgbaImage::new(cw, ch);
        let mut frames = Vec::new();
        // Each frame: its fcTL and the data chunks until the next fcTL.
        let mut i = 0;
        while i < list.len() {
            let (k, body) = list[i];
            i += 1;
            if k != b"fcTL" || body.len() < 26 {
                continue;
            }
            let be = |o: usize| u32::from_be_bytes(body[o..o + 4].try_into().unwrap());
            let (fw, fh, fx, fy) = (be(4), be(8), be(12), be(16));
            let (dn, dd) = (u16::from_be_bytes([body[20], body[21]]), u16::from_be_bytes([body[22], body[23]]));
            let (dispose, blend) = (body[24], body[25]);
            if fx.saturating_add(fw) > cw || fy.saturating_add(fh) > ch || fw == 0 || fh == 0 {
                return Err(ImageError::decoding("an APNG frame lies outside the canvas"));
            }
            let mut z = Vec::new();
            while i < list.len() && list[i].0 != b"fcTL" {
                match list[i].0 {
                    b"IDAT" => z.extend_from_slice(list[i].1),
                    b"fdAT" if list[i].1.len() > 4 => z.extend_from_slice(&list[i].1[4..]),
                    _ => {}
                }
                i += 1;
            }
            if z.is_empty() {
                continue;
            }
            let frame_info = Info { width: fw, height: fh, ..info };
            let raw = inflate(&z, raw_len(fw as usize, fh as usize, &frame_info))?;
            let px = frame_pixels(&raw, fw as usize, fh as usize, &frame_info, &palette, trns)?;
            let previous = canvas.clone();
            for y in 0..fh {
                for x in 0..fw {
                    let p = px[(y * fw + x) as usize];
                    let src = Rgba([(p[0] >> 8) as u8, (p[1] >> 8) as u8, (p[2] >> 8) as u8, (p[3] >> 8) as u8]);
                    let dst = canvas.get_pixel_mut(fx + x, fy + y);
                    if blend == 1 {
                        crate::Pixel::blend(dst, &src);
                    } else {
                        *dst = src;
                    }
                }
            }
            let delay = Delay::from_numer_denom_ms(dn as u32 * 1000, if dd == 0 { 100 } else { dd as u32 });
            frames.push(Frame::from_parts(canvas.clone(), 0, 0, delay));
            match dispose {
                1 => {
                    for y in 0..fh {
                        for x in 0..fw {
                            canvas.put_pixel(fx + x, fy + y, Rgba([0, 0, 0, 0]));
                        }
                    }
                }
                2 => canvas = previous,
                _ => {}
            }
        }
        Ok(frames)
    };
    match run() {
        Ok(f) => f.into_iter().map(Ok).collect(),
        Err(e) => vec![Err(e)],
    }
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    let crc = zip::crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// Encodes 8- or 16-bit gray, gray+alpha, RGB or RGBA (float images as 16-bit RGBA).
pub(crate) fn encode(image: &DynamicImage) -> Vec<u8> {
    let (w, h) = image.dimensions();
    let (color, depth, bytes): (u8, u8, std::borrow::Cow<'_, [u8]>) = match image {
        DynamicImage::ImageLuma8(i) => (0, 8, i.as_raw().as_slice().into()),
        DynamicImage::ImageLumaA8(i) => (4, 8, i.as_raw().as_slice().into()),
        DynamicImage::ImageRgb8(i) => (2, 8, i.as_raw().as_slice().into()),
        DynamicImage::ImageRgba8(i) => (6, 8, i.as_raw().as_slice().into()),
        DynamicImage::ImageLuma16(i) => {
            (0, 16, i.as_raw().iter().flat_map(|v| v.to_be_bytes()).collect::<Vec<u8>>().into())
        }
        DynamicImage::ImageLumaA16(i) => {
            (4, 16, i.as_raw().iter().flat_map(|v| v.to_be_bytes()).collect::<Vec<u8>>().into())
        }
        DynamicImage::ImageRgb16(i) => {
            (2, 16, i.as_raw().iter().flat_map(|v| v.to_be_bytes()).collect::<Vec<u8>>().into())
        }
        DynamicImage::ImageRgba16(i) => {
            (6, 16, i.as_raw().iter().flat_map(|v| v.to_be_bytes()).collect::<Vec<u8>>().into())
        }
        other => (6, 16, other.to_rgba16().as_raw().iter().flat_map(|v| v.to_be_bytes()).collect::<Vec<u8>>().into()),
    };
    encode_raw(&bytes, w, h, color, depth)
}

/// Filters the rows from `first` on into `out`, one filter byte and one row each, choosing every row's filter by the
/// smallest sum of absolute values, the usual heuristic.
fn filter_rows(bytes: &[u8], stride: usize, bpp: usize, first: usize, out: &mut [u8]) {
    let zero = vec![0u8; stride];
    let mut candidate = vec![0u8; stride];
    for (at, line) in out.chunks_mut(stride + 1).enumerate() {
        let y = first + at;
        let row = &bytes[y * stride..(y + 1) * stride];
        let prev = if y > 0 { &bytes[(y - 1) * stride..y * stride] } else { &zero[..] };
        let (kind_out, best) = line.split_at_mut(1);
        let mut best_score = u64::MAX;
        for kind in [1u8, 2] {
            apply(kind, row, prev, bpp, &mut candidate);
            let score = cost(&candidate);
            if score < best_score {
                best_score = score;
                kind_out[0] = kind;
                best.copy_from_slice(&candidate);
            }
        }
    }
}

fn apply(kind: u8, row: &[u8], prev: &[u8], bpp: usize, out: &mut [u8]) {
    let n = row.len();
    let bpp = bpp.min(n);
    let (head, tail) = out.split_at_mut(bpp);
    let left = &row[..n - bpp];
    let (here, above, corner) = (&row[bpp..], &prev[bpp..], &prev[..n - bpp]);
    match kind {
        0 => {
            head.copy_from_slice(&row[..bpp]);
            tail.copy_from_slice(here);
        }
        1 => {
            head.copy_from_slice(&row[..bpp]);
            for ((o, x), a) in tail.iter_mut().zip(here).zip(left) {
                *o = x.wrapping_sub(*a);
            }
        }
        2 => {
            for ((o, x), b) in head.iter_mut().chain(tail.iter_mut()).zip(row).zip(prev) {
                *o = x.wrapping_sub(*b);
            }
        }
        3 => {
            for ((o, x), b) in head.iter_mut().zip(row).zip(prev) {
                *o = x.wrapping_sub(b / 2);
            }
            for (((o, x), a), b) in tail.iter_mut().zip(here).zip(left).zip(above) {
                *o = x.wrapping_sub(((u16::from(*a) + u16::from(*b)) / 2) as u8);
            }
        }
        _ => {
            for ((o, x), b) in head.iter_mut().zip(row).zip(prev) {
                *o = x.wrapping_sub(*b);
            }
            for ((((o, x), a), b), c) in tail.iter_mut().zip(here).zip(left).zip(above).zip(corner) {
                *o = x.wrapping_sub(paeth(*a, *b, *c));
            }
        }
    }
}

fn cost(line: &[u8]) -> u64 {
    line.chunks(4096)
        .map(|part| u64::from(part.iter().map(|&v| u32::from((v as i8).unsigned_abs())).sum::<u32>()))
        .sum()
}

fn encode_raw(bytes: &[u8], w: u32, h: u32, color: u8, depth: u8) -> Vec<u8> {
    let bpp = channels(color) * depth as usize / 8;
    let stride = w as usize * bpp;
    let mut filtered = vec![0u8; (stride + 1) * h as usize];
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    // A row's filter reads only the raw bytes above it, so bands of rows are filtered on all cores.
    let band = (h as usize).div_ceil(threads).max(32);
    std::thread::scope(|scope| {
        for (index, rows) in filtered.chunks_mut((stride + 1) * band).enumerate() {
            scope.spawn(move || filter_rows(bytes, stride, bpp, index * band, rows));
        }
    });
    let mut z = vec![0x78, 0x9c];
    z.extend(zip::deflate::deflate(&filtered, 1));
    z.extend_from_slice(&adler32(&filtered).to_be_bytes());
    let mut out = SIGNATURE.to_vec();
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[depth, color, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

/// Writes PNG files.
pub struct PngEncoder<W: std::io::Write> {
    w: W,
}

impl<W: std::io::Write> PngEncoder<W> {
    pub fn new(w: W) -> PngEncoder<W> {
        PngEncoder { w }
    }
}

impl<W: std::io::Write> crate::ImageEncoder for PngEncoder<W> {
    fn write_image(mut self, buf: &[u8], width: u32, height: u32, color: crate::ColorType) -> ImageResult<()> {
        use crate::ColorType as C;
        let (c, d, bytes) = match color {
            C::L8 => (0, 8, buf.to_vec()),
            C::La8 => (4, 8, buf.to_vec()),
            C::Rgb8 => (2, 8, buf.to_vec()),
            C::Rgba8 => (6, 8, buf.to_vec()),
            // 16-bit input comes in native byte order; PNG stores big-endian.
            C::L16 | C::La16 | C::Rgb16 | C::Rgba16 => {
                let c = match color {
                    C::L16 => 0,
                    C::La16 => 4,
                    C::Rgb16 => 2,
                    _ => 6,
                };
                (
                    c,
                    16,
                    buf.as_chunks::<2>()
                        .0
                        .iter()
                        .flat_map(|p| u16::from_ne_bytes([p[0], p[1]]).to_be_bytes())
                        .collect(),
                )
            }
            other => return Err(ImageError::Unsupported(format!("PNG cannot store {other:?}"))),
        };
        let need = width as usize * height as usize * channels(c) * d as usize / 8;
        if bytes.len() < need {
            return Err(ImageError::Parameter("the buffer is too small".into()));
        }
        self.w.write_all(&encode_raw(&bytes[..need], width, height, c, d))?;
        Ok(())
    }
}
