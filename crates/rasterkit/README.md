# rasterkit

A drop-in for the part of the `image` 0.25 API the workspace uses, with no outside crates. PNG deflate comes from
`packzip`; the VP8 tables were extracted from RFC 6386.

## Mirrored API

- Buffers: `ImageBuffer` (`new`, `from_raw`, `from_pixel`, `from_fn`, `get_pixel(_mut)`, `put_pixel`, `pixels(_mut)`,
  `enumerate_pixels(_mut)`, `rows`, `as_raw`, `into_raw`, `as_bytes`, `save`, `write_to`, `convert`), `RgbImage`,
  `RgbaImage`, `GrayImage`, `GrayAlphaImage`, `Rgb32FImage`, `Rgba32FImage`; pixels `Rgb`, `Rgba`, `Luma`, `LumaA`
  over u8/u16/f32 with the `Pixel` and `Primitive` traits; `GenericImageView`, `GenericImage`, `SubImage`.
- `DynamicImage` (all ten variants): conversions (`to_rgb8`, `to_rgba8`, `to_luma8`, 16-bit and float, `into_*`,
  `as_*`), `resize`, `resize_exact`, `resize_to_fill`, `thumbnail`, `crop_imm`, `rotate90/180/270`, `fliph`,
  `flipv`, `grayscale`, `invert`, `blur`, `brighten`, `adjust_contrast`, `huerotate`, `unsharpen`, `write_to`, `save`.
- `imageops`: `resize` with `FilterType::{Nearest, Triangle, CatmullRom, Gaussian, Lanczos3}`, `crop_imm`, `crop`,
  `overlay`, `replace`, `grayscale`, `invert`, `blur`, `brighten`, `contrast`, `huerotate`, `unsharpen`, rotations and
  flips.
- I/O: `ImageReader` (`new`, `with_format`, `with_guessed_format`, `limits`, `no_limits`, `decode`,
  `into_dimensions`, `open`), `Limits`, `ImageFormat`, `guess_format`, `load_from_memory(_with_format)`, `open`,
  `image_dimensions`, `ImageDecoder`, `ImageEncoder`, `ImageError`, `ColorType`.
- Animation: `Frame`, `Delay`, `Frames`, `AnimationDecoder`.
- Codecs: `png::{PngDecoder (is_apng, apng), PngEncoder}`, `jpeg::{JpegDecoder, JpegEncoder (new_with_quality,
  encode_image)}`, `gif::{GifDecoder, GifEncoder (new_with_speed, set_repeat, encode_frame(s)), Repeat}`,
  `webp::{WebPDecoder (has_animation), WebPEncoder::new_lossless}`, `bmp::BmpDecoder`.

## Formats

| Format | Decode | Encode |
| --- | --- | --- |
| PNG | all colour types and depths, Adam7, tRNS, APNG frames | 8/16-bit gray, gray+alpha, RGB, RGBA, adaptive filters |
| JPEG | baseline and progressive, any sampling, restarts, gray/YCbCr/RGB/CMYK/YCCK | baseline 4:2:0, quality 1-100 |
| GIF | all frames with disposal and transparency, interlace | exact palette or median cut, loop count |
| WebP | lossy VP8 (with loop filter), lossless VP8L, ALPH alpha, animation | lossless only (literal pixels) |
| BMP | 1/2/4/8/16/24/32-bit, bit fields, RLE4/RLE8, top-down | 24-bit RGB, 32-bit RGBA |

## Known gaps

- JPEG: chroma is upsampled by replication (no "fancy" upsampling), EXIF orientation is not applied, arithmetic
  coding and 12-bit samples are not supported; the encoder has no progressive mode or optimised tables.
- WebP: no lossy encoding; the lossless encoder uses no transforms or backward references, so files are larger than
  libwebp's.
- TIFF, ICO, TGA, PNM, HDR, EXR, AVIF, QOI and DDS are recognised by `guess_format` but not decoded.
- Decoders read the whole input into memory and decode eagerly.
