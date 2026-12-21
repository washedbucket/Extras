//! WebP: the RIFF container (simple lossy, simple lossless, extended with alpha, and animation) on top of the VP8
//! and VP8L decoders, and lossless encoding.

use super::{read_all, vp8, vp8l};
use crate::{AnimationDecoder, Delay, DynamicImage, Frame, Frames, ImageBuffer, ImageError, ImageResult, RgbaImage};

fn err(what: &str) -> ImageError {
    ImageError::decoding(format!("WebP: {what}"))
}

fn chunks(data: &[u8]) -> ImageResult<Vec<(&[u8], &[u8])>> {
    if data.len() < 12 || &data[..4] != b"RIFF" || &data[8..12] != b"WEBP" {
        return Err(err("not a WebP file"));
    }
    let mut out = Vec::new();
    let mut p = 12;
    while p + 8 <= data.len() {
        let kind = &data[p..p + 4];
        let len = u32::from_le_bytes(data[p + 4..p + 8].try_into().unwrap()) as usize;
        let end = (p + 8 + len).min(data.len());
        out.push((kind, &data[p + 8..end]));
        p = p + 8 + len + (len & 1);
    }
    Ok(out)
}

fn u24(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], 0])
}

pub(crate) fn dimensions(data: &[u8]) -> ImageResult<(u32, u32)> {
    for (kind, body) in chunks(data)? {
        match kind {
            b"VP8X" if body.len() >= 10 => return Ok((u24(&body[4..7]) + 1, u24(&body[7..10]) + 1)),
            b"VP8 " => return vp8::dimensions(body).map(|(w, h)| (w as u32, h as u32)),
            b"VP8L" => return vp8l::dimensions(body).map(|(w, h)| (w as u32, h as u32)),
            _ => {}
        }
    }
    Err(err("no image chunk"))
}

/// Undoes the alpha plane's prediction filter in place.
fn unfilter_alpha(a: &mut [u8], w: usize, h: usize, method: u8) {
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let pred = if x == 0 && y == 0 {
                0
            } else {
                match method {
                    1 => {
                        if x == 0 {
                            a[i - w]
                        } else {
                            a[i - 1]
                        }
                    }
                    2 => {
                        if y == 0 {
                            a[i - 1]
                        } else {
                            a[i - w]
                        }
                    }
                    3 if y == 0 => a[i - 1],
                    3 if x == 0 => a[i - w],
                    3 => (a[i - 1] as i32 + a[i - w] as i32 - a[i - w - 1] as i32).clamp(0, 255) as u8,
                    _ => 0,
                }
            };
            a[i] = a[i].wrapping_add(pred);
        }
    }
}

fn decode_alpha(body: &[u8], w: usize, h: usize) -> ImageResult<Vec<u8>> {
    let header = *body.first().ok_or_else(|| err("empty alpha chunk"))?;
    let (compression, filter) = (header & 3, (header >> 2) & 3);
    let mut a = match compression {
        0 => body.get(1..1 + w * h).ok_or_else(|| err("alpha data cut short"))?.to_vec(),
        1 => vp8l::decode_stream(&body[1..], w, h)?.iter().map(|p| (p >> 8) as u8).collect(),
        _ => return Err(err("unknown alpha compression")),
    };
    if filter != 0 {
        unfilter_alpha(&mut a, w, h, filter);
    }
    Ok(a)
}

/// One still image from its VP8 or VP8L chunk (and an optional ALPH chunk), as RGBA plus whether alpha matters.
fn still(image: (&[u8], &[u8]), alpha: Option<&[u8]>) -> ImageResult<(RgbaImage, bool)> {
    match image.0 {
        b"VP8 " => {
            let yuv = vp8::decode(image.1)?;
            let (w, h) = (yuv.width, yuv.height);
            let rgb = vp8::to_rgb(&yuv);
            let a = match alpha {
                Some(body) => Some(decode_alpha(body, w, h)?),
                None => None,
            };
            let mut rgba = Vec::with_capacity(w * h * 4);
            for (i, p) in rgb.as_chunks::<3>().0.iter().enumerate() {
                rgba.extend_from_slice(&[p[0], p[1], p[2], a.as_ref().map_or(255, |a| a[i])]);
            }
            Ok((ImageBuffer::from_raw(w as u32, h as u32, rgba).expect("sizes match"), a.is_some()))
        }
        b"VP8L" => {
            let (w, h, px) = vp8l::decode(image.1)?;
            let alpha_used = image.1.get(4).is_some_and(|b| b & 0x10 != 0);
            let rgba: Vec<u8> =
                px.iter().flat_map(|&p| [(p >> 16) as u8, (p >> 8) as u8, p as u8, (p >> 24) as u8]).collect();
            Ok((ImageBuffer::from_raw(w as u32, h as u32, rgba).expect("sizes match"), alpha_used))
        }
        _ => Err(err("no image chunk")),
    }
}

pub(crate) fn decode(data: &[u8]) -> ImageResult<DynamicImage> {
    let list = chunks(data)?;
    if list.iter().any(|(k, _)| *k == b"ANMF") {
        let first = frames(data)?.into_iter().next().ok_or_else(|| err("no frames"))?;
        return Ok(DynamicImage::ImageRgba8(first.into_buffer()));
    }
    let image =
        list.iter().find(|(k, _)| *k == b"VP8 " || *k == b"VP8L").copied().ok_or_else(|| err("no image chunk"))?;
    let alpha = list.iter().find(|(k, _)| *k == b"ALPH").map(|(_, b)| *b);
    let (rgba, has_alpha) = still(image, alpha)?;
    Ok(if has_alpha {
        DynamicImage::ImageRgba8(rgba)
    } else {
        DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(rgba).to_rgb8())
    })
}

fn frames(data: &[u8]) -> ImageResult<Vec<Frame>> {
    let list = chunks(data)?;
    let (cw, ch) = dimensions(data)?;
    let background = list
        .iter()
        .find(|(k, _)| *k == b"ANIM")
        .filter(|(_, b)| b.len() >= 4)
        .map(|(_, b)| [b[2], b[1], b[0], b[3]])
        .unwrap_or([0, 0, 0, 0]);
    // Browsers ignore the background colour and start from transparent; so does the image crate.
    let _ = background;
    let mut canvas = RgbaImage::new(cw, ch);
    let mut out = Vec::new();
    for (kind, body) in &list {
        if *kind != b"ANMF" || body.len() < 16 {
            continue;
        }
        let (fx, fy) = (u24(&body[0..3]) * 2, u24(&body[3..6]) * 2);
        let duration = u24(&body[12..15]);
        let flags = body[15];
        let (no_blend, dispose) = (flags & 2 != 0, flags & 1 != 0);
        let inner = chunks_inner(&body[16..]);
        let image = inner
            .iter()
            .find(|(k, _)| *k == b"VP8 " || *k == b"VP8L")
            .copied()
            .ok_or_else(|| err("a frame has no image"))?;
        let alpha = inner.iter().find(|(k, _)| *k == b"ALPH").map(|(_, b)| *b);
        let (img, _) = still(image, alpha)?;
        for y in 0..img.height() {
            for x in 0..img.width() {
                let (cx, cy) = (fx + x, fy + y);
                if cx >= cw || cy >= ch {
                    continue;
                }
                let src = *img.get_pixel(x, y);
                let dst = canvas.get_pixel_mut(cx, cy);
                if no_blend {
                    *dst = src;
                } else {
                    crate::Pixel::blend(dst, &src);
                }
            }
        }
        out.push(Frame::from_parts(canvas.clone(), 0, 0, Delay::from_numer_denom_ms(duration, 1)));
        if dispose {
            for y in fy..(fy + img.height()).min(ch) {
                for x in fx..(fx + img.width()).min(cw) {
                    canvas.put_pixel(x, y, crate::Rgba([0, 0, 0, 0]));
                }
            }
        }
    }
    Ok(out)
}

fn chunks_inner(data: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut out = Vec::new();
    let mut p = 0;
    while p + 8 <= data.len() {
        let len = u32::from_le_bytes(data[p + 4..p + 8].try_into().unwrap()) as usize;
        out.push((&data[p..p + 4], &data[p + 8..(p + 8 + len).min(data.len())]));
        p += 8 + len + (len & 1);
    }
    out
}

/// A lossless WebP file.
pub(crate) fn encode_lossless(image: &RgbaImage) -> Vec<u8> {
    let (w, h) = image.dimensions();
    let body = vp8l::encode(image.as_raw(), w.clamp(1, 16384), h.clamp(1, 16384));
    let mut out = Vec::with_capacity(body.len() + 20);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((4 + 8 + body.len() + (body.len() & 1)) as u32).to_le_bytes());
    out.extend_from_slice(b"WEBPVP8L");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    if body.len() & 1 == 1 {
        out.push(0);
    }
    out
}

/// The WebP decoder; decodes on construction.
pub struct WebPDecoder<R> {
    image: DynamicImage,
    data: Vec<u8>,
    _r: std::marker::PhantomData<R>,
}

impl<R: std::io::Read> WebPDecoder<R> {
    pub fn new(r: R) -> ImageResult<WebPDecoder<R>> {
        let data = read_all(r)?;
        Ok(WebPDecoder { image: decode(&data)?, data, _r: std::marker::PhantomData })
    }

    pub fn has_animation(&self) -> bool {
        chunks(&self.data).map(|c| c.iter().any(|(k, _)| *k == b"ANMF")).unwrap_or(false)
    }
}

impl<R> crate::ImageDecoder for WebPDecoder<R> {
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

impl<'a, R: 'a> AnimationDecoder<'a> for WebPDecoder<R> {
    fn into_frames(self) -> Frames<'a> {
        let list: Vec<ImageResult<Frame>> = match frames(&self.data) {
            Ok(f) if !f.is_empty() => f.into_iter().map(Ok).collect(),
            Ok(_) => vec![Ok(Frame::new(self.image.to_rgba8()))],
            Err(e) => vec![Err(e)],
        };
        Frames::new(Box::new(list.into_iter()))
    }
}

/// Writes lossless WebP files.
pub struct WebPEncoder<W: std::io::Write> {
    w: W,
}

impl<W: std::io::Write> WebPEncoder<W> {
    pub fn new_lossless(w: W) -> WebPEncoder<W> {
        WebPEncoder { w }
    }
}

impl<W: std::io::Write> crate::ImageEncoder for WebPEncoder<W> {
    fn write_image(mut self, buf: &[u8], width: u32, height: u32, color: crate::ColorType) -> ImageResult<()> {
        let rgba = match color {
            crate::ColorType::Rgba8 => RgbaImage::from_raw(width, height, buf.to_vec()),
            crate::ColorType::Rgb8 => RgbaImage::from_raw(width, height, crate::buffer::rgb8_to_rgba8(buf)),
            _ => None,
        }
        .ok_or_else(|| ImageError::Parameter("unsupported layout or short buffer".into()))?;
        self.w.write_all(&encode_lossless(&rgba))?;
        Ok(())
    }
}
