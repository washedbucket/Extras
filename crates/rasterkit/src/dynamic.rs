//! DynamicImage: one image in whichever pixel layout it was decoded as.

use crate::buffer::{rgb8_to_rgba8, rgba8_to_rgb8};
use crate::color::{ColorType, Luma, LumaA, Pixel, Rgb, Rgba};
use crate::imageops::{self, FilterType};
use crate::{
    GenericImageView, GrayAlphaImage, GrayImage, ImageBuffer, ImageFormat, ImageResult, Rgb32FImage, RgbImage,
    Rgba32FImage, RgbaImage,
};
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum DynamicImage {
    ImageLuma8(GrayImage),
    ImageLumaA8(GrayAlphaImage),
    ImageRgb8(RgbImage),
    ImageRgba8(RgbaImage),
    ImageLuma16(ImageBuffer<Luma<u16>, Vec<u16>>),
    ImageLumaA16(ImageBuffer<LumaA<u16>, Vec<u16>>),
    ImageRgb16(ImageBuffer<Rgb<u16>, Vec<u16>>),
    ImageRgba16(ImageBuffer<Rgba<u16>, Vec<u16>>),
    ImageRgb32F(Rgb32FImage),
    ImageRgba32F(Rgba32FImage),
}

macro_rules! each {
    ($me:expr, |$img:ident| $body:expr) => {
        match $me {
            DynamicImage::ImageLuma8($img) => $body,
            DynamicImage::ImageLumaA8($img) => $body,
            DynamicImage::ImageRgb8($img) => $body,
            DynamicImage::ImageRgba8($img) => $body,
            DynamicImage::ImageLuma16($img) => $body,
            DynamicImage::ImageLumaA16($img) => $body,
            DynamicImage::ImageRgb16($img) => $body,
            DynamicImage::ImageRgba16($img) => $body,
            DynamicImage::ImageRgb32F($img) => $body,
            DynamicImage::ImageRgba32F($img) => $body,
        }
    };
}

// The same operation on every variant, keeping the variant.
macro_rules! keep {
    ($me:expr, |$img:ident| $body:expr) => {
        match $me {
            DynamicImage::ImageLuma8($img) => DynamicImage::ImageLuma8($body),
            DynamicImage::ImageLumaA8($img) => DynamicImage::ImageLumaA8($body),
            DynamicImage::ImageRgb8($img) => DynamicImage::ImageRgb8($body),
            DynamicImage::ImageRgba8($img) => DynamicImage::ImageRgba8($body),
            DynamicImage::ImageLuma16($img) => DynamicImage::ImageLuma16($body),
            DynamicImage::ImageLumaA16($img) => DynamicImage::ImageLumaA16($body),
            DynamicImage::ImageRgb16($img) => DynamicImage::ImageRgb16($body),
            DynamicImage::ImageRgba16($img) => DynamicImage::ImageRgba16($body),
            DynamicImage::ImageRgb32F($img) => DynamicImage::ImageRgb32F($body),
            DynamicImage::ImageRgba32F($img) => DynamicImage::ImageRgba32F($body),
        }
    };
}

macro_rules! from_buffer {
    ($($variant:ident: $ty:ty),*) => {$(
        impl From<$ty> for DynamicImage {
            fn from(b: $ty) -> DynamicImage {
                DynamicImage::$variant(b)
            }
        }
    )*};
}

from_buffer!(ImageLuma8: GrayImage, ImageLumaA8: GrayAlphaImage, ImageRgb8: RgbImage, ImageRgba8: RgbaImage, ImageLuma16: ImageBuffer<Luma<u16>, Vec<u16>>, ImageLumaA16: ImageBuffer<LumaA<u16>, Vec<u16>>, ImageRgb16: ImageBuffer<Rgb<u16>, Vec<u16>>, ImageRgba16: ImageBuffer<Rgba<u16>, Vec<u16>>, ImageRgb32F: Rgb32FImage, ImageRgba32F: Rgba32FImage);

impl Default for DynamicImage {
    fn default() -> Self {
        DynamicImage::ImageRgba8(RgbaImage::new(0, 0))
    }
}

impl DynamicImage {
    pub fn new(w: u32, h: u32, color: ColorType) -> DynamicImage {
        match color {
            ColorType::L8 => DynamicImage::new_luma8(w, h),
            ColorType::La8 => DynamicImage::new_luma_a8(w, h),
            ColorType::Rgb8 => DynamicImage::new_rgb8(w, h),
            ColorType::L16 => DynamicImage::ImageLuma16(ImageBuffer::new(w, h)),
            ColorType::La16 => DynamicImage::ImageLumaA16(ImageBuffer::new(w, h)),
            ColorType::Rgb16 => DynamicImage::ImageRgb16(ImageBuffer::new(w, h)),
            ColorType::Rgba16 => DynamicImage::ImageRgba16(ImageBuffer::new(w, h)),
            ColorType::Rgb32F => DynamicImage::ImageRgb32F(ImageBuffer::new(w, h)),
            ColorType::Rgba32F => DynamicImage::ImageRgba32F(ImageBuffer::new(w, h)),
            _ => DynamicImage::new_rgba8(w, h),
        }
    }

    pub fn new_luma8(w: u32, h: u32) -> DynamicImage {
        DynamicImage::ImageLuma8(GrayImage::new(w, h))
    }

    pub fn new_luma_a8(w: u32, h: u32) -> DynamicImage {
        DynamicImage::ImageLumaA8(GrayAlphaImage::new(w, h))
    }

    pub fn new_rgb8(w: u32, h: u32) -> DynamicImage {
        DynamicImage::ImageRgb8(RgbImage::new(w, h))
    }

    pub fn new_rgba8(w: u32, h: u32) -> DynamicImage {
        DynamicImage::ImageRgba8(RgbaImage::new(w, h))
    }

    pub fn width(&self) -> u32 {
        each!(self, |i| i.width())
    }

    pub fn height(&self) -> u32 {
        each!(self, |i| i.height())
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width(), self.height())
    }

    pub fn color(&self) -> ColorType {
        match self {
            DynamicImage::ImageLuma8(_) => ColorType::L8,
            DynamicImage::ImageLumaA8(_) => ColorType::La8,
            DynamicImage::ImageRgb8(_) => ColorType::Rgb8,
            DynamicImage::ImageRgba8(_) => ColorType::Rgba8,
            DynamicImage::ImageLuma16(_) => ColorType::L16,
            DynamicImage::ImageLumaA16(_) => ColorType::La16,
            DynamicImage::ImageRgb16(_) => ColorType::Rgb16,
            DynamicImage::ImageRgba16(_) => ColorType::Rgba16,
            DynamicImage::ImageRgb32F(_) => ColorType::Rgb32F,
            DynamicImage::ImageRgba32F(_) => ColorType::Rgba32F,
        }
    }

    pub fn to_rgb8(&self) -> RgbImage {
        match self {
            DynamicImage::ImageRgb8(i) => i.clone(),
            DynamicImage::ImageRgba8(i) => {
                RgbImage::from_raw(i.width(), i.height(), rgba8_to_rgb8(i.as_raw())).expect("sizes match")
            }
            DynamicImage::ImageLuma8(i) => {
                RgbImage::from_raw(i.width(), i.height(), i.as_raw().iter().flat_map(|&v| [v, v, v]).collect())
                    .expect("sizes match")
            }
            other => each!(other, |i| i.convert()),
        }
    }

    pub fn to_rgba8(&self) -> RgbaImage {
        match self {
            DynamicImage::ImageRgba8(i) => i.clone(),
            DynamicImage::ImageRgb8(i) => {
                RgbaImage::from_raw(i.width(), i.height(), rgb8_to_rgba8(i.as_raw())).expect("sizes match")
            }
            DynamicImage::ImageLuma8(i) => {
                RgbaImage::from_raw(i.width(), i.height(), i.as_raw().iter().flat_map(|&v| [v, v, v, 255]).collect())
                    .expect("sizes match")
            }
            other => each!(other, |i| i.convert()),
        }
    }

    pub fn to_luma8(&self) -> GrayImage {
        match self {
            DynamicImage::ImageLuma8(i) => i.clone(),
            other => each!(other, |i| i.convert()),
        }
    }

    pub fn to_luma_alpha8(&self) -> GrayAlphaImage {
        each!(self, |i| i.convert())
    }

    pub fn to_rgb16(&self) -> ImageBuffer<Rgb<u16>, Vec<u16>> {
        each!(self, |i| i.convert())
    }

    pub fn to_rgba16(&self) -> ImageBuffer<Rgba<u16>, Vec<u16>> {
        each!(self, |i| i.convert())
    }

    pub fn to_luma16(&self) -> ImageBuffer<Luma<u16>, Vec<u16>> {
        each!(self, |i| i.convert())
    }

    pub fn to_rgb32f(&self) -> Rgb32FImage {
        each!(self, |i| i.convert())
    }

    pub fn to_rgba32f(&self) -> Rgba32FImage {
        each!(self, |i| i.convert())
    }

    pub fn into_rgb8(self) -> RgbImage {
        match self {
            DynamicImage::ImageRgb8(i) => i,
            other => other.to_rgb8(),
        }
    }

    pub fn into_rgba8(self) -> RgbaImage {
        match self {
            DynamicImage::ImageRgba8(i) => i,
            other => other.to_rgba8(),
        }
    }

    pub fn into_luma8(self) -> GrayImage {
        match self {
            DynamicImage::ImageLuma8(i) => i,
            other => other.to_luma8(),
        }
    }

    pub fn as_rgb8(&self) -> Option<&RgbImage> {
        match self {
            DynamicImage::ImageRgb8(i) => Some(i),
            _ => None,
        }
    }

    pub fn as_rgba8(&self) -> Option<&RgbaImage> {
        match self {
            DynamicImage::ImageRgba8(i) => Some(i),
            _ => None,
        }
    }

    pub fn as_luma8(&self) -> Option<&GrayImage> {
        match self {
            DynamicImage::ImageLuma8(i) => Some(i),
            _ => None,
        }
    }

    pub fn as_mut_rgb8(&mut self) -> Option<&mut RgbImage> {
        match self {
            DynamicImage::ImageRgb8(i) => Some(i),
            _ => None,
        }
    }

    pub fn as_mut_rgba8(&mut self) -> Option<&mut RgbaImage> {
        match self {
            DynamicImage::ImageRgba8(i) => Some(i),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> &[u8] {
        each!(self, |i| i.as_bytes())
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.as_bytes().to_vec()
    }

    /// Scales to fit within `w` x `h`, keeping the aspect ratio.
    pub fn resize(&self, w: u32, h: u32, filter: FilterType) -> DynamicImage {
        if (w, h) == self.dimensions() {
            return self.clone();
        }
        let (nw, nh) = fit(self.width(), self.height(), w, h, false);
        self.resize_exact(nw, nh, filter)
    }

    pub fn resize_exact(&self, w: u32, h: u32, filter: FilterType) -> DynamicImage {
        keep!(self, |i| imageops::resize(i, w, h, filter))
    }

    /// Scales to cover `w` x `h`, then crops the centre.
    pub fn resize_to_fill(&self, w: u32, h: u32, filter: FilterType) -> DynamicImage {
        let (nw, nh) = fit(self.width(), self.height(), w, h, true);
        let scaled = self.resize_exact(nw, nh, filter);
        if (nw, nh) == (w, h) {
            return scaled;
        }
        scaled.crop_imm((nw - w.min(nw)) / 2, (nh - h.min(nh)) / 2, w, h)
    }

    pub fn thumbnail(&self, w: u32, h: u32) -> DynamicImage {
        self.resize(w, h, FilterType::Triangle)
    }

    pub fn thumbnail_exact(&self, w: u32, h: u32) -> DynamicImage {
        self.resize_exact(w, h, FilterType::Triangle)
    }

    pub fn crop_imm(&self, x: u32, y: u32, w: u32, h: u32) -> DynamicImage {
        keep!(self, |i| imageops::crop_imm(i, x, y, w, h).to_image())
    }

    pub fn crop(&mut self, x: u32, y: u32, w: u32, h: u32) -> DynamicImage {
        self.crop_imm(x, y, w, h)
    }

    pub fn rotate90(&self) -> DynamicImage {
        keep!(self, |i| imageops::rotate90(i))
    }

    pub fn rotate180(&self) -> DynamicImage {
        keep!(self, |i| imageops::rotate180(i))
    }

    pub fn rotate270(&self) -> DynamicImage {
        keep!(self, |i| imageops::rotate270(i))
    }

    pub fn fliph(&self) -> DynamicImage {
        keep!(self, |i| imageops::flip_horizontal(i))
    }

    pub fn flipv(&self) -> DynamicImage {
        keep!(self, |i| imageops::flip_vertical(i))
    }

    pub fn grayscale(&self) -> DynamicImage {
        match self {
            DynamicImage::ImageLuma8(_)
            | DynamicImage::ImageLumaA8(_)
            | DynamicImage::ImageLuma16(_)
            | DynamicImage::ImageLumaA16(_) => self.clone(),
            DynamicImage::ImageRgba8(i) => DynamicImage::ImageLumaA8(i.convert()),
            DynamicImage::ImageRgba16(i) => DynamicImage::ImageLumaA16(i.convert()),
            DynamicImage::ImageRgb16(i) => DynamicImage::ImageLuma16(i.convert()),
            other => DynamicImage::ImageLuma8(other.to_luma8()),
        }
    }

    pub fn invert(&mut self) {
        each!(self, |i| imageops::invert(i))
    }

    pub fn blur(&self, sigma: f32) -> DynamicImage {
        keep!(self, |i| imageops::blur(i, sigma))
    }

    pub fn brighten(&self, value: i32) -> DynamicImage {
        keep!(self, |i| imageops::brighten(i, value))
    }

    pub fn adjust_contrast(&self, contrast: f32) -> DynamicImage {
        keep!(self, |i| imageops::contrast(i, contrast))
    }

    pub fn huerotate(&self, degrees: i32) -> DynamicImage {
        keep!(self, |i| imageops::huerotate(i, degrees))
    }

    pub fn unsharpen(&self, sigma: f32, threshold: i32) -> DynamicImage {
        keep!(self, |i| imageops::unsharpen(i, sigma, threshold))
    }

    pub fn write_to<W: std::io::Write + std::io::Seek>(&self, w: &mut W, format: ImageFormat) -> ImageResult<()> {
        let bytes = crate::io::encode(self, format)?;
        w.write_all(&bytes)?;
        Ok(())
    }

    pub fn save<Q: AsRef<Path>>(&self, path: Q) -> ImageResult<()> {
        let format = ImageFormat::from_path(path.as_ref())?;
        self.save_with_format(path, format)
    }

    pub fn save_with_format<Q: AsRef<Path>>(&self, path: Q, format: ImageFormat) -> ImageResult<()> {
        let bytes = crate::io::encode(self, format)?;
        std::fs::write(path, bytes)?;
        Ok(())
    }

    pub fn from_decoder(decoder: impl crate::ImageDecoder) -> ImageResult<DynamicImage> {
        decoder.into_dynamic()
    }
}

/// The size that fits (or, with `fill`, covers) the target box while keeping the aspect ratio.
fn fit(w: u32, h: u32, nw: u32, nh: u32, fill: bool) -> (u32, u32) {
    if w == 0 || h == 0 {
        return (nw, nh);
    }
    let rw = nw as f64 / w as f64;
    let rh = nh as f64 / h as f64;
    let r = if fill { rw.max(rh) } else { rw.min(rh) };
    (((w as f64 * r).round() as u32).max(1), ((h as f64 * r).round() as u32).max(1))
}

impl GenericImageView for DynamicImage {
    type Pixel = Rgba<u8>;
    fn dimensions(&self) -> (u32, u32) {
        DynamicImage::dimensions(self)
    }
    fn get_pixel(&self, x: u32, y: u32) -> Rgba<u8> {
        each!(self, |i| i.get_pixel(x, y).to_rgba_u8())
    }
}

trait ToRgbaU8 {
    fn to_rgba_u8(&self) -> Rgba<u8>;
}

impl<P: Pixel> ToRgbaU8 for P {
    fn to_rgba_u8(&self) -> Rgba<u8> {
        Rgba::<u8>::from_unit_rgba(self.to_unit_rgba())
    }
}
