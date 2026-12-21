//! The codecs and the dispatch from a format to its decoder.

pub mod bmp;
pub mod gif;
pub mod jpeg;
mod more;
pub mod png;
mod vp8;
mod vp8_tables;
mod vp8l;
pub mod webp;

use crate::{DynamicImage, ImageFormat, ImageResult};

pub(crate) fn encode_more(image: &DynamicImage, format: ImageFormat) -> ImageResult<Vec<u8>> {
    more::encode(image, format)
}

pub(crate) fn dimensions(data: &[u8], format: ImageFormat) -> ImageResult<(u32, u32)> {
    match format {
        ImageFormat::Png => png::info(data).map(|i| (i.width, i.height)),
        ImageFormat::Jpeg => jpeg::dimensions(data),
        ImageFormat::Gif => gif::dimensions(data),
        ImageFormat::WebP => webp::dimensions(data),
        ImageFormat::Bmp => bmp::dimensions(data),
        other => more::dimensions(data, other),
    }
}

pub(crate) fn decode(data: &[u8], format: ImageFormat) -> ImageResult<DynamicImage> {
    match format {
        ImageFormat::Png => png::decode(data),
        ImageFormat::Jpeg => jpeg::decode(data),
        ImageFormat::Gif => gif::decode_first(data),
        ImageFormat::WebP => webp::decode(data),
        ImageFormat::Bmp => bmp::decode(data),
        other => more::decode(data, other),
    }
}

/// Reads a whole source into memory; every decoder here works on bytes.
pub(crate) fn read_all<R: std::io::Read>(mut r: R) -> ImageResult<Vec<u8>> {
    let mut v = Vec::new();
    r.read_to_end(&mut v)?;
    Ok(v)
}

#[cfg(target_arch = "x86_64")]
fn adler_blocks(blocks: &[[u8; 32]], a: u32) -> (u32, u32) {
    use std::arch::x86_64::*;
    let total = |v: __m128i| {
        let mut lanes = [0u32; 4];
        unsafe { _mm_storeu_si128(lanes.as_mut_ptr().cast(), v) };
        lanes.iter().fold(0u32, |sum, lane| sum.wrapping_add(*lane))
    };
    unsafe {
        let zero = _mm_setzero_si128();
        let weights: [__m128i; 4] = std::array::from_fn(|q| {
            let top = 32 - 8 * q as i16;
            _mm_setr_epi16(top, top - 1, top - 2, top - 3, top - 4, top - 5, top - 6, top - 7)
        });
        let (mut sums, mut earlier, mut weighted) = (zero, zero, zero);
        for block in blocks {
            earlier = _mm_add_epi32(earlier, sums);
            let low = _mm_loadu_si128(block.as_ptr().cast());
            let high = _mm_loadu_si128(block.as_ptr().add(16).cast());
            sums = _mm_add_epi32(sums, _mm_add_epi32(_mm_sad_epu8(low, zero), _mm_sad_epu8(high, zero)));
            let words = [
                _mm_unpacklo_epi8(low, zero),
                _mm_unpackhi_epi8(low, zero),
                _mm_unpacklo_epi8(high, zero),
                _mm_unpackhi_epi8(high, zero),
            ];
            for (word, weight) in words.into_iter().zip(weights) {
                weighted = _mm_add_epi32(weighted, _mm_madd_epi16(word, weight));
            }
        }
        let count = blocks.len() as u32 * 32;
        (total(sums), count * a + 32 * total(earlier) + total(weighted))
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn adler_blocks(blocks: &[[u8; 32]], a: u32) -> (u32, u32) {
    let (mut sum, mut weighted) = (0u32, 0u32);
    for block in blocks {
        weighted += 32 * (a + sum) + block.iter().zip((1..=32).rev()).map(|(&x, w)| w * u32::from(x)).sum::<u32>();
        sum += block.iter().map(|&x| u32::from(x)).sum::<u32>();
    }
    (sum, weighted)
}

/// The zlib checksum.
pub(crate) fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        let (blocks, rest) = chunk.as_chunks::<32>();
        let (sum, weighted) = adler_blocks(blocks, a);
        a += sum;
        b += weighted;
        for &x in rest {
            a += x as u32;
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    (b << 16) | a
}
