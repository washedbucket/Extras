//! Cascade's own image library, mirroring the part of the `image` 0.25 API the workspace uses: pixel buffers and
//! `DynamicImage`, `imageops` (resize with the usual filters, crop, overlay, colour and geometry operations),
//! `ImageReader` with limits, format guessing, and codecs for PNG (with APNG), JPEG (baseline and progressive
//! decoding, baseline encoding), GIF (animated), WebP (lossy VP8, lossless VP8L, alpha and animation decoding;
//! lossless encoding) and BMP. Deflate for PNG comes from own/zip.
//! Kept as a module path for code that names it; no flat-sample views are provided.
#![allow(clippy::type_complexity)]

mod animation;
mod buffer;
pub mod codecs;
mod color;
mod dynamic;
mod error;
pub mod imageops;
mod io;

pub use animation::{AnimationDecoder, Delay, Frame, Frames};
pub use buffer::{
    GenericImage, GenericImageView, GrayAlphaImage, GrayImage, ImageBuffer, Pixels, Rgb32FImage, RgbImage,
    Rgba32FImage, RgbaImage, SubImage,
};
pub use color::{ColorType, Luma, LumaA, Pixel, Primitive, Rgb, Rgba};
pub use dynamic::DynamicImage;
pub use error::{ImageError, ImageResult};
pub use io::{
    ImageDecoder, ImageEncoder, ImageFormat, ImageReader, Limits, guess_format, image_dimensions, load,
    load_from_memory, load_from_memory_with_format, open,
};

/// The old name of `ImageReader`.
pub type Reader<R> = ImageReader<R>;

/// `ExtendedColorType` is what encoders take in the real crate; here it is the same as `ColorType`.
pub type ExtendedColorType = ColorType;

pub mod flat {}
