//! Image operations: resizing with the usual filters, cropping, overlaying, and colour and geometry changes.

use crate::buffer::{GenericImage, GenericImageView, ImageBuffer, SubImage};
use crate::color::{Luma, Pixel, Primitive};

/// The resampling filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FilterType {
    Nearest,
    Triangle,
    CatmullRom,
    Gaussian,
    Lanczos3,
}

impl FilterType {
    fn support(self) -> f32 {
        match self {
            FilterType::Nearest => 0.0,
            FilterType::Triangle => 1.0,
            FilterType::CatmullRom => 2.0,
            FilterType::Gaussian => 3.0,
            FilterType::Lanczos3 => 3.0,
        }
    }

    fn kernel(self, x: f32) -> f32 {
        let x = x.abs();
        match self {
            FilterType::Nearest => {
                if x <= 0.5 {
                    1.0
                } else {
                    0.0
                }
            }
            FilterType::Triangle => (1.0 - x).max(0.0),
            FilterType::CatmullRom => {
                // Cubic with B = 0, C = 0.5.
                if x < 1.0 {
                    1.5 * x * x * x - 2.5 * x * x + 1.0
                } else if x < 2.0 {
                    -0.5 * x * x * x + 2.5 * x * x - 4.0 * x + 2.0
                } else {
                    0.0
                }
            }
            FilterType::Gaussian => (-2.0 * x * x).exp() * (2.0 / std::f32::consts::PI).sqrt() * 0.8,
            FilterType::Lanczos3 => {
                if x < 1e-6 {
                    1.0
                } else if x < 3.0 {
                    let px = std::f32::consts::PI * x;
                    3.0 * px.sin() * (px / 3.0).sin() / (px * px)
                } else {
                    0.0
                }
            }
        }
    }
}

/// For each output index, the first source index and its weights.
fn weights(src: u32, dst: u32, filter: FilterType) -> Vec<(usize, Vec<f32>)> {
    let ratio = src as f32 / dst.max(1) as f32;
    let scale = ratio.max(1.0);
    let support = if filter == FilterType::Nearest { 0.5 } else { filter.support() * scale };
    (0..dst)
        .map(|o| {
            let center = (o as f32 + 0.5) * ratio;
            if filter == FilterType::Nearest {
                let i = (center.floor() as i64).clamp(0, src as i64 - 1) as usize;
                return (i, vec![1.0]);
            }
            let lo = ((center - support).floor() as i64).max(0) as usize;
            let hi = ((center + support).ceil() as i64).min(src as i64) as usize;
            let mut w: Vec<f32> =
                (lo..hi.max(lo + 1)).map(|i| filter.kernel((i as f32 + 0.5 - center) / scale)).collect();
            let sum: f32 = w.iter().sum();
            if sum.abs() > 1e-12 {
                for v in &mut w {
                    *v /= sum;
                }
            } else {
                w = vec![1.0];
            }
            (lo.min(src as usize - 1), w)
        })
        .collect()
}

/// Calls `f(row, its slice)` for every `width`-long row of `out`, spread over the processor's cores when there is
/// enough work to pay for starting threads.
fn par_rows(out: &mut [f32], width: usize, f: impl Fn(usize, &mut [f32]) + Sync) {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    if threads == 1 || out.len() < 1 << 17 {
        out.chunks_mut(width).enumerate().for_each(|(y, row)| f(y, row));
        return;
    }
    let band = (out.len() / width).div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        for (index, part) in out.chunks_mut(band * width).enumerate() {
            let f = &f;
            scope.spawn(move || part.chunks_mut(width).enumerate().for_each(|(y, row)| f(index * band + y, row)));
        }
    });
}

/// Resizes to exactly `w` x `h`: one pass per axis.
pub fn resize<I: GenericImageView>(
    image: &I,
    w: u32,
    h: u32,
    filter: FilterType,
) -> ImageBuffer<I::Pixel, Vec<<I::Pixel as Pixel>::Subpixel>> {
    let (sw, sh) = image.dimensions();
    if sw == 0 || sh == 0 || w == 0 || h == 0 {
        return ImageBuffer::new(w, h);
    }
    let n = <I::Pixel as Pixel>::CHANNEL_COUNT as usize;
    // Source as floats.
    let mut src = vec![0f32; sw as usize * sh as usize * n];
    for y in 0..sh {
        for x in 0..sw {
            let p = image.get_pixel(x, y);
            let base = (y as usize * sw as usize + x as usize) * n;
            for (c, v) in p.channels().iter().enumerate() {
                src[base + c] = v.to_unit();
            }
        }
    }
    // Horizontal pass: sh rows of w.
    let hw = weights(sw, w, filter);
    let mut mid = vec![0f32; w as usize * sh as usize * n];
    par_rows(&mut mid, w as usize * n, |y, line| {
        for (pixel, (lo, ws)) in line.chunks_exact_mut(n).zip(&hw) {
            for (k, wt) in ws.iter().enumerate() {
                let sx = (lo + k).min(sw as usize - 1);
                let from = &src[(y * sw as usize + sx) * n..][..n];
                for (acc, value) in pixel.iter_mut().zip(from) {
                    *acc += value * wt;
                }
            }
        }
    });
    // Vertical pass.
    let vw = weights(sh, h, filter);
    let mut out = ImageBuffer::<I::Pixel, Vec<<I::Pixel as Pixel>::Subpixel>>::new(w, h);
    let max = <I::Pixel as Pixel>::Subpixel::DEFAULT_MAX_VALUE.to_unit();
    let stride = w as usize * n;
    let mut sums = vec![0f32; stride * h as usize];
    par_rows(&mut sums, stride, |y, line| {
        let (lo, ws) = &vw[y];
        for (k, wt) in ws.iter().enumerate() {
            let sy = (lo + k).min(sh as usize - 1);
            for (acc, value) in line.iter_mut().zip(&mid[sy * stride..(sy + 1) * stride]) {
                *acc += value * wt;
            }
        }
    });
    let data: &mut [<I::Pixel as Pixel>::Subpixel] = &mut out;
    for (value, acc) in data.iter_mut().zip(sums) {
        *value = <I::Pixel as Pixel>::Subpixel::from_unit(acc.clamp(0.0, max));
    }
    out
}

pub fn thumbnail<I: GenericImageView>(
    image: &I,
    w: u32,
    h: u32,
) -> ImageBuffer<I::Pixel, Vec<<I::Pixel as Pixel>::Subpixel>> {
    resize(image, w, h, FilterType::Triangle)
}

pub fn crop_imm<I: GenericImageView>(image: &I, x: u32, y: u32, w: u32, h: u32) -> SubImage<&I> {
    SubImage::new(image, x, y, w, h)
}

pub fn crop<I: GenericImageView>(image: &mut I, x: u32, y: u32, w: u32, h: u32) -> SubImage<&mut I> {
    SubImage::new(image, x, y, w, h)
}

/// Draws `top` over `bottom` at (x, y), blending alpha; the part outside `bottom` is dropped.
pub fn overlay<I: GenericImage, J: GenericImageView<Pixel = I::Pixel>>(bottom: &mut I, top: &J, x: i64, y: i64) {
    let (bw, bh) = bottom.dimensions();
    let (tw, th) = top.dimensions();
    for ty in 0..th {
        for tx in 0..tw {
            let (bx, by) = (x + tx as i64, y + ty as i64);
            if bx < 0 || by < 0 || bx >= bw as i64 || by >= bh as i64 {
                continue;
            }
            let p = top.get_pixel(tx, ty);
            bottom.blend_pixel(bx as u32, by as u32, p);
        }
    }
}

/// Copies `top` over `bottom` without blending.
pub fn replace<I: GenericImage, J: GenericImageView<Pixel = I::Pixel>>(bottom: &mut I, top: &J, x: i64, y: i64) {
    let (bw, bh) = bottom.dimensions();
    for ty in 0..top.height() {
        for tx in 0..top.width() {
            let (bx, by) = (x + tx as i64, y + ty as i64);
            if bx >= 0 && by >= 0 && bx < bw as i64 && by < bh as i64 {
                bottom.put_pixel(bx as u32, by as u32, top.get_pixel(tx, ty));
            }
        }
    }
}

pub fn grayscale<I: GenericImageView>(
    image: &I,
) -> ImageBuffer<Luma<<I::Pixel as Pixel>::Subpixel>, Vec<<I::Pixel as Pixel>::Subpixel>> {
    let (w, h) = image.dimensions();
    ImageBuffer::from_fn(w, h, |x, y| image.get_pixel(x, y).to_luma())
}

fn map_rgb<P: Pixel, C: std::ops::DerefMut<Target = [P::Subpixel]>>(
    image: &mut ImageBuffer<P, C>,
    f: impl Fn(f32) -> f32,
) {
    let alpha = P::CHANNEL_COUNT == 2 || P::CHANNEL_COUNT == 4;
    for p in image.pixels_mut() {
        let n = p.channels().len();
        for (c, v) in p.channels_mut().iter_mut().enumerate() {
            if alpha && c == n - 1 {
                continue;
            }
            *v = P::Subpixel::from_unit(f(v.to_unit()).clamp(0.0, 1.0));
        }
    }
}

pub fn invert<P: Pixel, C: std::ops::DerefMut<Target = [P::Subpixel]>>(image: &mut ImageBuffer<P, C>) {
    map_rgb(image, |v| 1.0 - v);
}

pub fn brighten<P: Pixel>(image: &ImageBuffer<P, Vec<P::Subpixel>>, value: i32) -> ImageBuffer<P, Vec<P::Subpixel>> {
    let mut out = image.clone();
    let d = value as f32 / 255.0;
    map_rgb(&mut out, |v| v + d);
    out
}

/// `contrast` in percent: positive raises it, negative lowers it.
pub fn contrast<P: Pixel>(image: &ImageBuffer<P, Vec<P::Subpixel>>, contrast: f32) -> ImageBuffer<P, Vec<P::Subpixel>> {
    let mut out = image.clone();
    let k = ((100.0 + contrast) / 100.0).powi(2);
    map_rgb(&mut out, |v| (v - 0.5) * k + 0.5);
    out
}

pub fn huerotate<P: Pixel>(image: &ImageBuffer<P, Vec<P::Subpixel>>, degrees: i32) -> ImageBuffer<P, Vec<P::Subpixel>> {
    let mut out = image.clone();
    let a = (degrees as f32).to_radians();
    let (c, s) = (a.cos(), a.sin());
    let m = [
        0.213 + c * 0.787 - s * 0.213,
        0.715 - c * 0.715 - s * 0.715,
        0.072 - c * 0.072 + s * 0.928,
        0.213 - c * 0.213 + s * 0.143,
        0.715 + c * 0.285 + s * 0.140,
        0.072 - c * 0.072 - s * 0.283,
        0.213 - c * 0.213 - s * 0.787,
        0.715 - c * 0.715 + s * 0.715,
        0.072 + c * 0.928 + s * 0.072,
    ];
    if P::CHANNEL_COUNT < 3 {
        return out;
    }
    for p in out.pixels_mut() {
        let u = p.to_unit_rgba();
        let r = m[0] * u[0] + m[1] * u[1] + m[2] * u[2];
        let g = m[3] * u[0] + m[4] * u[1] + m[5] * u[2];
        let b = m[6] * u[0] + m[7] * u[1] + m[8] * u[2];
        *p = P::from_unit_rgba([r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0), u[3]]);
    }
    out
}

/// Gaussian blur with standard deviation `sigma`, in two separable passes.
pub fn blur<P: Pixel>(image: &ImageBuffer<P, Vec<P::Subpixel>>, sigma: f32) -> ImageBuffer<P, Vec<P::Subpixel>> {
    let sigma = if sigma <= 0.0 { 1.0 } else { sigma };
    let radius = (sigma * 3.0).ceil() as i64;
    let kernel: Vec<f32> = (-radius..=radius).map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp()).collect();
    let sum: f32 = kernel.iter().sum();
    let kernel: Vec<f32> = kernel.iter().map(|k| k / sum).collect();
    let (w, h) = image.dimensions();
    let n = P::CHANNEL_COUNT as usize;
    let src: Vec<f32> = image.iter().map(|v| v.to_unit()).collect();
    let pass = |data: &[f32], horizontal: bool| -> Vec<f32> {
        let mut out = vec![0f32; data.len()];
        for y in 0..h as i64 {
            for x in 0..w as i64 {
                for c in 0..n {
                    let mut acc = 0.0;
                    for (k, wt) in kernel.iter().enumerate() {
                        let d = k as i64 - radius;
                        let (sx, sy) = if horizontal {
                            ((x + d).clamp(0, w as i64 - 1), y)
                        } else {
                            (x, (y + d).clamp(0, h as i64 - 1))
                        };
                        acc += data[(sy as usize * w as usize + sx as usize) * n + c] * wt;
                    }
                    out[(y as usize * w as usize + x as usize) * n + c] = acc;
                }
            }
        }
        out
    };
    if w == 0 || h == 0 {
        return image.clone();
    }
    let blurred = pass(&pass(&src, true), false);
    ImageBuffer::from_raw(w, h, blurred.into_iter().map(P::Subpixel::from_unit).collect()).expect("sizes match")
}

/// Sharpens by adding back the difference from a blur where it exceeds `threshold`.
pub fn unsharpen<P: Pixel>(
    image: &ImageBuffer<P, Vec<P::Subpixel>>,
    sigma: f32,
    threshold: i32,
) -> ImageBuffer<P, Vec<P::Subpixel>> {
    let blurred = blur(image, sigma);
    let t = threshold as f32 / 255.0;
    let data: Vec<P::Subpixel> = image
        .iter()
        .zip(blurred.iter())
        .map(|(a, b)| {
            let (a, b) = (a.to_unit(), b.to_unit());
            let d = a - b;
            P::Subpixel::from_unit(if d.abs() > t { (a + d).clamp(0.0, 1.0) } else { a })
        })
        .collect();
    ImageBuffer::from_raw(image.width(), image.height(), data).expect("sizes match")
}

fn remap<I: GenericImageView>(
    image: &I,
    w: u32,
    h: u32,
    f: impl Fn(u32, u32) -> (u32, u32),
) -> ImageBuffer<I::Pixel, Vec<<I::Pixel as Pixel>::Subpixel>> {
    ImageBuffer::from_fn(w, h, |x, y| {
        let (sx, sy) = f(x, y);
        image.get_pixel(sx, sy)
    })
}

pub fn rotate90<I: GenericImageView>(image: &I) -> ImageBuffer<I::Pixel, Vec<<I::Pixel as Pixel>::Subpixel>> {
    let (w, h) = image.dimensions();
    remap(image, h, w, |x, y| (y, h - 1 - x))
}

pub fn rotate180<I: GenericImageView>(image: &I) -> ImageBuffer<I::Pixel, Vec<<I::Pixel as Pixel>::Subpixel>> {
    let (w, h) = image.dimensions();
    remap(image, w, h, |x, y| (w - 1 - x, h - 1 - y))
}

pub fn rotate270<I: GenericImageView>(image: &I) -> ImageBuffer<I::Pixel, Vec<<I::Pixel as Pixel>::Subpixel>> {
    let (w, h) = image.dimensions();
    remap(image, h, w, |x, y| (w - 1 - y, x))
}

pub fn flip_horizontal<I: GenericImageView>(image: &I) -> ImageBuffer<I::Pixel, Vec<<I::Pixel as Pixel>::Subpixel>> {
    let (w, h) = image.dimensions();
    remap(image, w, h, |x, y| (w - 1 - x, y))
}

pub fn flip_vertical<I: GenericImageView>(image: &I) -> ImageBuffer<I::Pixel, Vec<<I::Pixel as Pixel>::Subpixel>> {
    let (w, h) = image.dimensions();
    remap(image, w, h, |x, y| (x, h - 1 - y))
}
