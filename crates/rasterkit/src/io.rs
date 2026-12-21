//! Formats, format guessing, limits, `ImageReader`, the decoder and encoder traits, and the encode dispatch.

use crate::{DynamicImage, ImageError, ImageResult, codecs};
use std::io::{BufRead, Read, Seek};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ImageFormat {
    Png,
    Jpeg,
    Gif,
    WebP,
    Pnm,
    Tiff,
    Tga,
    Dds,
    Bmp,
    Ico,
    Hdr,
    OpenExr,
    Farbfeld,
    Avif,
    Qoi,
}

impl ImageFormat {
    pub fn from_extension<S: AsRef<std::ffi::OsStr>>(ext: S) -> Option<ImageFormat> {
        let e = ext.as_ref().to_str()?.to_ascii_lowercase();
        Some(match e.as_str() {
            "png" | "apng" => ImageFormat::Png,
            "jpg" | "jpeg" | "jfif" | "jpe" => ImageFormat::Jpeg,
            "gif" => ImageFormat::Gif,
            "webp" => ImageFormat::WebP,
            "bmp" | "dib" => ImageFormat::Bmp,
            "tif" | "tiff" => ImageFormat::Tiff,
            "tga" => ImageFormat::Tga,
            "dds" => ImageFormat::Dds,
            "ico" => ImageFormat::Ico,
            "hdr" => ImageFormat::Hdr,
            "exr" => ImageFormat::OpenExr,
            "pbm" | "pgm" | "ppm" | "pam" => ImageFormat::Pnm,
            "ff" => ImageFormat::Farbfeld,
            "avif" => ImageFormat::Avif,
            "qoi" => ImageFormat::Qoi,
            _ => return None,
        })
    }

    pub fn from_path<P: AsRef<Path>>(path: P) -> ImageResult<ImageFormat> {
        path.as_ref()
            .extension()
            .and_then(ImageFormat::from_extension)
            .ok_or_else(|| ImageError::Unsupported(format!("no image format for {}", path.as_ref().display())))
    }

    pub fn from_mime_type<M: AsRef<str>>(mime: M) -> Option<ImageFormat> {
        Some(match mime.as_ref() {
            "image/png" | "image/apng" => ImageFormat::Png,
            "image/jpeg" => ImageFormat::Jpeg,
            "image/gif" => ImageFormat::Gif,
            "image/webp" => ImageFormat::WebP,
            "image/bmp" => ImageFormat::Bmp,
            "image/tiff" => ImageFormat::Tiff,
            "image/x-icon" | "image/vnd.microsoft.icon" => ImageFormat::Ico,
            "image/avif" => ImageFormat::Avif,
            _ => return None,
        })
    }

    pub fn to_mime_type(&self) -> &'static str {
        match self {
            ImageFormat::Png => "image/png",
            ImageFormat::Jpeg => "image/jpeg",
            ImageFormat::Gif => "image/gif",
            ImageFormat::WebP => "image/webp",
            ImageFormat::Bmp => "image/bmp",
            ImageFormat::Tiff => "image/tiff",
            ImageFormat::Ico => "image/x-icon",
            ImageFormat::Avif => "image/avif",
            _ => "application/octet-stream",
        }
    }

    pub fn extensions_str(self) -> &'static [&'static str] {
        match self {
            ImageFormat::Png => &["png"],
            ImageFormat::Jpeg => &["jpg", "jpeg"],
            ImageFormat::Gif => &["gif"],
            ImageFormat::WebP => &["webp"],
            ImageFormat::Bmp => &["bmp"],
            ImageFormat::Tiff => &["tiff", "tif"],
            ImageFormat::Ico => &["ico"],
            _ => &[],
        }
    }

    /// Whether this crate can read the format.
    pub fn reading_enabled(&self) -> bool {
        matches!(self, ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP | ImageFormat::Bmp)
    }

    pub fn writing_enabled(&self) -> bool {
        self.reading_enabled()
    }

    pub fn can_read(&self) -> bool {
        self.reading_enabled()
    }

    pub fn can_write(&self) -> bool {
        self.writing_enabled()
    }
}

/// The format from the first bytes.
pub fn guess_format(buffer: &[u8]) -> ImageResult<ImageFormat> {
    let b = buffer;
    let f = if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        ImageFormat::Png
    } else if b.starts_with(&[0xff, 0xd8, 0xff]) {
        ImageFormat::Jpeg
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        ImageFormat::Gif
    } else if b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        ImageFormat::WebP
    } else if b.starts_with(b"BM") {
        ImageFormat::Bmp
    } else if b.starts_with(b"II*\0") || b.starts_with(b"MM\0*") {
        ImageFormat::Tiff
    } else if b.starts_with(&[0, 0, 1, 0]) {
        ImageFormat::Ico
    } else if b.starts_with(b"#?RADIANCE") {
        ImageFormat::Hdr
    } else if b.starts_with(&[0x76, 0x2f, 0x31, 0x01]) {
        ImageFormat::OpenExr
    } else if b.starts_with(b"farbfeld") {
        ImageFormat::Farbfeld
    } else if b.starts_with(b"qoif") {
        ImageFormat::Qoi
    } else if b.starts_with(b"DDS ") {
        ImageFormat::Dds
    } else if b.len() >= 12 && &b[4..8] == b"ftyp" && (&b[8..12] == b"avif" || &b[8..12] == b"avis") {
        ImageFormat::Avif
    } else if b.len() >= 2 && b[0] == b'P' && (b'1'..=b'7').contains(&b[1]) {
        ImageFormat::Pnm
    } else {
        return Err(ImageError::Unsupported("the image format could not be determined".into()));
    };
    Ok(f)
}

/// Decoding limits. `max_alloc` caps the decoded pixel data in bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    pub max_image_width: Option<u32>,
    pub max_image_height: Option<u32>,
    pub max_alloc: Option<u64>,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_image_width: None, max_image_height: None, max_alloc: Some(512 * 1024 * 1024) }
    }
}

impl Limits {
    pub fn no_limits() -> Limits {
        Limits { max_image_width: None, max_image_height: None, max_alloc: None }
    }

    pub fn check_dimensions(&self, w: u32, h: u32) -> ImageResult<()> {
        if self.max_image_width.is_some_and(|m| w > m) || self.max_image_height.is_some_and(|m| h > m) {
            return Err(ImageError::Limits(format!("{w}x{h} is larger than allowed")));
        }
        if self.max_alloc.is_some_and(|m| w as u64 * h as u64 * 4 > m) {
            return Err(ImageError::Limits(format!("{w}x{h} needs more memory than allowed")));
        }
        Ok(())
    }
}

/// Reads an image from a source, guessing or being told its format.
pub struct ImageReader<R> {
    inner: R,
    format: Option<ImageFormat>,
    limits: Limits,
}

impl<R: BufRead + Seek> ImageReader<R> {
    pub fn new(inner: R) -> ImageReader<R> {
        ImageReader { inner, format: None, limits: Limits::default() }
    }

    pub fn with_format(inner: R, format: ImageFormat) -> ImageReader<R> {
        ImageReader { inner, format: Some(format), limits: Limits::default() }
    }

    pub fn with_guessed_format(mut self) -> std::io::Result<ImageReader<R>> {
        let start = self.inner.stream_position()?;
        let mut head = Vec::with_capacity(16);
        (&mut self.inner).take(16).read_to_end(&mut head)?;
        self.inner.seek(std::io::SeekFrom::Start(start))?;
        if let Ok(f) = guess_format(&head) {
            self.format = Some(f);
        }
        Ok(self)
    }

    pub fn format(&self) -> Option<ImageFormat> {
        self.format
    }

    pub fn set_format(&mut self, format: ImageFormat) {
        self.format = Some(format);
    }

    pub fn clear_format(&mut self) {
        self.format = None;
    }

    pub fn limits(&mut self, limits: Limits) {
        self.limits = limits;
    }

    pub fn no_limits(&mut self) {
        self.limits = Limits::no_limits();
    }

    pub fn into_inner(self) -> R {
        self.inner
    }

    fn bytes(&mut self) -> ImageResult<Vec<u8>> {
        let mut data = Vec::new();
        self.inner.read_to_end(&mut data)?;
        Ok(data)
    }

    pub fn into_dimensions(mut self) -> ImageResult<(u32, u32)> {
        let format = self.format.ok_or_else(|| ImageError::Unsupported("the image format is unknown".into()))?;
        let data = self.bytes()?;
        codecs::dimensions(&data, format)
    }

    pub fn decode(mut self) -> ImageResult<DynamicImage> {
        let format = self.format.ok_or_else(|| ImageError::Unsupported("the image format is unknown".into()))?;
        let data = self.bytes()?;
        decode_checked(&data, format, &self.limits)
    }
}

impl ImageReader<std::io::BufReader<std::fs::File>> {
    pub fn open<P: AsRef<Path>>(path: P) -> std::io::Result<Self> {
        let format = ImageFormat::from_path(path.as_ref()).ok();
        let file = std::fs::File::open(path)?;
        Ok(ImageReader { inner: std::io::BufReader::new(file), format, limits: Limits::default() })
    }
}

pub(crate) fn decode_checked(data: &[u8], format: ImageFormat, limits: &Limits) -> ImageResult<DynamicImage> {
    let (w, h) = codecs::dimensions(data, format)?;
    limits.check_dimensions(w, h)?;
    codecs::decode(data, format)
}

pub fn load_from_memory(buffer: &[u8]) -> ImageResult<DynamicImage> {
    decode_checked(buffer, guess_format(buffer)?, &Limits::default())
}

pub fn load_from_memory_with_format(buffer: &[u8], format: ImageFormat) -> ImageResult<DynamicImage> {
    decode_checked(buffer, format, &Limits::default())
}

pub fn load<R: BufRead + Seek>(reader: R, format: ImageFormat) -> ImageResult<DynamicImage> {
    ImageReader::with_format(reader, format).decode()
}

pub fn open<P: AsRef<Path>>(path: P) -> ImageResult<DynamicImage> {
    let data = std::fs::read(path.as_ref())?;
    let format = guess_format(&data).or_else(|_| ImageFormat::from_path(path.as_ref()))?;
    decode_checked(&data, format, &Limits::default())
}

pub fn image_dimensions<P: AsRef<Path>>(path: P) -> ImageResult<(u32, u32)> {
    let data = std::fs::read(path)?;
    codecs::dimensions(&data, guess_format(&data)?)
}

pub(crate) fn encode(image: &DynamicImage, format: ImageFormat) -> ImageResult<Vec<u8>> {
    match format {
        ImageFormat::Png => Ok(codecs::png::encode(image)),
        ImageFormat::Jpeg => Ok(codecs::jpeg::encode(&image.to_rgb8(), 75)),
        ImageFormat::Gif => {
            let mut out = Vec::new();
            let mut enc = codecs::gif::GifEncoder::new(&mut out);
            enc.encode_frame(crate::Frame::new(image.to_rgba8()))?;
            drop(enc);
            Ok(out)
        }
        ImageFormat::WebP => Ok(codecs::webp::encode_lossless(&image.to_rgba8())),
        ImageFormat::Bmp => Ok(codecs::bmp::encode(image)),
        other => codecs::encode_more(image, other),
    }
}

/// A decoder that knows its size and colour type and can produce the image.
pub trait ImageDecoder {
    fn dimensions(&self) -> (u32, u32);
    fn color_type(&self) -> crate::ColorType;
    fn read_image(self, buf: &mut [u8]) -> ImageResult<()>
    where
        Self: Sized;

    fn total_bytes(&self) -> u64 {
        let (w, h) = self.dimensions();
        w as u64 * h as u64 * self.color_type().bytes_per_pixel() as u64
    }

    fn set_limits(&mut self, limits: Limits) -> ImageResult<()> {
        let (w, h) = self.dimensions();
        limits.check_dimensions(w, h)
    }

    #[doc(hidden)]
    fn into_dynamic(self) -> ImageResult<DynamicImage>
    where
        Self: Sized;
}

/// An encoder that writes a whole image from raw bytes.
pub trait ImageEncoder {
    fn write_image(self, buf: &[u8], width: u32, height: u32, color: crate::ColorType) -> ImageResult<()>;
}
