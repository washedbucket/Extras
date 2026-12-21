//! Image buffers, views and sub-images.

use crate::color::{Luma, LumaA, Pixel, Primitive, Rgb, Rgba};
use crate::{ImageFormat, ImageResult};
use std::ops::{Deref, DerefMut};
use std::path::Path;

/// Read access to an image.
pub trait GenericImageView {
    type Pixel: Pixel;
    fn dimensions(&self) -> (u32, u32);
    fn get_pixel(&self, x: u32, y: u32) -> Self::Pixel;

    fn width(&self) -> u32 {
        self.dimensions().0
    }

    fn height(&self) -> u32 {
        self.dimensions().1
    }

    fn in_bounds(&self, x: u32, y: u32) -> bool {
        x < self.width() && y < self.height()
    }

    fn view(&self, x: u32, y: u32, width: u32, height: u32) -> SubImage<&Self>
    where
        Self: Sized,
    {
        SubImage::new(self, x, y, width, height)
    }

    fn pixels(&self) -> Pixels<'_, Self>
    where
        Self: Sized,
    {
        Pixels { image: self, x: 0, y: 0 }
    }
}

/// Write access to an image.
pub trait GenericImage: GenericImageView {
    fn put_pixel(&mut self, x: u32, y: u32, pixel: Self::Pixel);

    fn blend_pixel(&mut self, x: u32, y: u32, pixel: Self::Pixel) {
        let mut p = self.get_pixel(x, y);
        p.blend(&pixel);
        self.put_pixel(x, y, p);
    }

    fn copy_from<O: GenericImageView<Pixel = Self::Pixel>>(&mut self, other: &O, x: u32, y: u32) -> ImageResult<()>
    where
        Self: Sized,
    {
        if x + other.width() > self.width() || y + other.height() > self.height() {
            return Err(crate::ImageError::Parameter("the image does not fit".into()));
        }
        for oy in 0..other.height() {
            for ox in 0..other.width() {
                self.put_pixel(x + ox, y + oy, other.get_pixel(ox, oy));
            }
        }
        Ok(())
    }
}

/// Every pixel of a view with its position.
pub struct Pixels<'a, I: ?Sized> {
    image: &'a I,
    x: u32,
    y: u32,
}

impl<I: GenericImageView> Iterator for Pixels<'_, I> {
    type Item = (u32, u32, I::Pixel);
    fn next(&mut self) -> Option<Self::Item> {
        let (w, h) = self.image.dimensions();
        if self.x >= w {
            self.x = 0;
            self.y += 1;
        }
        if self.y >= h || w == 0 {
            return None;
        }
        let p = self.image.get_pixel(self.x, self.y);
        let item = (self.x, self.y, p);
        self.x += 1;
        Some(item)
    }
}

/// A pixel buffer: `width * height` pixels, row by row, in a container of channel values.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct ImageBuffer<P: Pixel, Container = Vec<<P as Pixel>::Subpixel>> {
    width: u32,
    height: u32,
    _pixel: std::marker::PhantomData<P>,
    data: Container,
}

pub type RgbImage = ImageBuffer<Rgb<u8>, Vec<u8>>;
pub type RgbaImage = ImageBuffer<Rgba<u8>, Vec<u8>>;
pub type GrayImage = ImageBuffer<Luma<u8>, Vec<u8>>;
pub type GrayAlphaImage = ImageBuffer<LumaA<u8>, Vec<u8>>;
pub type Rgb32FImage = ImageBuffer<Rgb<f32>, Vec<f32>>;
pub type Rgba32FImage = ImageBuffer<Rgba<f32>, Vec<f32>>;

impl<P: Pixel> ImageBuffer<P, Vec<P::Subpixel>> {
    pub fn new(width: u32, height: u32) -> Self {
        let len = width as usize * height as usize * P::CHANNEL_COUNT as usize;
        ImageBuffer { width, height, _pixel: std::marker::PhantomData, data: vec![P::Subpixel::default(); len] }
    }

    #[allow(clippy::chunks_exact_to_as_chunks)]
    pub fn from_pixel(width: u32, height: u32, pixel: P) -> Self {
        let mut img = Self::new(width, height);
        for chunk in img.data.chunks_exact_mut(P::CHANNEL_COUNT as usize) {
            chunk.copy_from_slice(pixel.channels());
        }
        img
    }

    pub fn from_fn<F: FnMut(u32, u32) -> P>(width: u32, height: u32, mut f: F) -> Self {
        let mut img = Self::new(width, height);
        for y in 0..height {
            for x in 0..width {
                img.put_pixel(x, y, f(x, y));
            }
        }
        img
    }

    pub fn from_vec(width: u32, height: u32, data: Vec<P::Subpixel>) -> Option<Self> {
        Self::from_raw(width, height, data)
    }
}

impl<P: Pixel, C: Deref<Target = [P::Subpixel]>> ImageBuffer<P, C> {
    /// Wraps channel data; `None` when it is too short for the size.
    pub fn from_raw(width: u32, height: u32, data: C) -> Option<Self> {
        let len = (width as usize).checked_mul(height as usize)?.checked_mul(P::CHANNEL_COUNT as usize)?;
        if data.len() < len {
            return None;
        }
        Some(ImageBuffer { width, height, _pixel: std::marker::PhantomData, data })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn into_raw(self) -> C {
        self.data
    }

    pub fn as_raw(&self) -> &C {
        &self.data
    }

    fn index(&self, x: u32, y: u32) -> usize {
        (y as usize * self.width as usize + x as usize) * P::CHANNEL_COUNT as usize
    }

    pub fn get_pixel(&self, x: u32, y: u32) -> &P {
        assert!(
            x < self.width && y < self.height,
            "pixel ({x}, {y}) is outside the {}x{} image",
            self.width,
            self.height
        );
        let i = self.index(x, y);
        P::from_slice(&self.data[i..i + P::CHANNEL_COUNT as usize])
    }

    pub fn get_pixel_checked(&self, x: u32, y: u32) -> Option<&P> {
        (x < self.width && y < self.height).then(|| self.get_pixel(x, y))
    }

    #[allow(clippy::chunks_exact_to_as_chunks)]
    pub fn pixels(&self) -> impl ExactSizeIterator<Item = &P> + DoubleEndedIterator {
        self.data[..self.len()].chunks_exact(P::CHANNEL_COUNT as usize).map(P::from_slice)
    }

    fn len(&self) -> usize {
        self.width as usize * self.height as usize * P::CHANNEL_COUNT as usize
    }

    pub fn enumerate_pixels(&self) -> impl Iterator<Item = (u32, u32, &P)> {
        let w = self.width.max(1);
        self.pixels().enumerate().map(move |(i, p)| ((i as u32) % w, (i as u32) / w, p))
    }

    #[allow(clippy::chunks_exact_to_as_chunks)]
    pub fn rows(&self) -> impl Iterator<Item = std::slice::ChunksExact<'_, P::Subpixel>> {
        let row = (self.width as usize * P::CHANNEL_COUNT as usize).max(1);
        self.data[..self.len()].chunks_exact(row).map(|r| r.chunks_exact(P::CHANNEL_COUNT as usize))
    }

    /// The data as bytes in the platform's byte order.
    pub fn as_bytes(&self) -> &[u8] {
        let s: &[P::Subpixel] = &self.data[..self.len()];
        // Channel types are plain numbers with no padding.
        unsafe { std::slice::from_raw_parts(s.as_ptr() as *const u8, std::mem::size_of_val(s)) }
    }

    pub fn sample_layout_len(&self) -> usize {
        self.len()
    }
}

impl<P: Pixel, C: DerefMut<Target = [P::Subpixel]>> ImageBuffer<P, C> {
    pub fn get_pixel_mut(&mut self, x: u32, y: u32) -> &mut P {
        assert!(
            x < self.width && y < self.height,
            "pixel ({x}, {y}) is outside the {}x{} image",
            self.width,
            self.height
        );
        let i = self.index(x, y);
        P::from_slice_mut(&mut self.data[i..i + P::CHANNEL_COUNT as usize])
    }

    pub fn put_pixel(&mut self, x: u32, y: u32, pixel: P) {
        *self.get_pixel_mut(x, y) = pixel;
    }

    pub fn get_pixel_mut_checked(&mut self, x: u32, y: u32) -> Option<&mut P> {
        (x < self.width && y < self.height).then(|| self.get_pixel_mut(x, y))
    }

    #[allow(clippy::chunks_exact_to_as_chunks)]
    pub fn pixels_mut(&mut self) -> impl Iterator<Item = &mut P> {
        let len = self.len();
        self.data[..len].chunks_exact_mut(P::CHANNEL_COUNT as usize).map(P::from_slice_mut)
    }

    pub fn enumerate_pixels_mut(&mut self) -> impl Iterator<Item = (u32, u32, &mut P)> {
        let w = self.width.max(1);
        self.pixels_mut().enumerate().map(move |(i, p)| ((i as u32) % w, (i as u32) / w, p))
    }
}

impl<P: Pixel> ImageBuffer<P, Vec<P::Subpixel>>
where
    crate::DynamicImage: From<ImageBuffer<P, Vec<P::Subpixel>>>,
{
    pub fn save<Q: AsRef<Path>>(&self, path: Q) -> ImageResult<()> {
        crate::DynamicImage::from(self.clone()).save(path)
    }

    pub fn save_with_format<Q: AsRef<Path>>(&self, path: Q, format: ImageFormat) -> ImageResult<()> {
        crate::DynamicImage::from(self.clone()).save_with_format(path, format)
    }

    pub fn write_to<W: std::io::Write + std::io::Seek>(&self, w: &mut W, format: ImageFormat) -> ImageResult<()> {
        crate::DynamicImage::from(self.clone()).write_to(w, format)
    }
}

impl<P: Pixel> ImageBuffer<P, Vec<P::Subpixel>> {
    /// Converts every pixel to another pixel type.
    pub fn convert<Q: Pixel>(&self) -> ImageBuffer<Q, Vec<Q::Subpixel>> {
        let mut out = ImageBuffer::<Q, Vec<Q::Subpixel>>::new(self.width, self.height);
        for (dst, src) in out.pixels_mut().zip(self.pixels()) {
            *dst = Q::from_unit_rgba(src.to_unit_rgba());
        }
        out
    }
}

impl<P: Pixel, C: Deref<Target = [P::Subpixel]>> GenericImageView for ImageBuffer<P, C> {
    type Pixel = P;
    fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    fn get_pixel(&self, x: u32, y: u32) -> P {
        *ImageBuffer::get_pixel(self, x, y)
    }
}

impl<P: Pixel, C: DerefMut<Target = [P::Subpixel]>> GenericImage for ImageBuffer<P, C> {
    fn put_pixel(&mut self, x: u32, y: u32, pixel: P) {
        ImageBuffer::put_pixel(self, x, y, pixel)
    }
}

impl<P: Pixel, C: Deref<Target = [P::Subpixel]>> Deref for ImageBuffer<P, C> {
    type Target = [P::Subpixel];
    fn deref(&self) -> &[P::Subpixel] {
        &self.data
    }
}

impl<P: Pixel, C: DerefMut<Target = [P::Subpixel]>> DerefMut for ImageBuffer<P, C> {
    fn deref_mut(&mut self) -> &mut [P::Subpixel] {
        &mut self.data
    }
}

impl<P: Pixel, C: Deref<Target = [P::Subpixel]>> std::ops::Index<(u32, u32)> for ImageBuffer<P, C> {
    type Output = P;
    fn index(&self, (x, y): (u32, u32)) -> &P {
        self.get_pixel(x, y)
    }
}

impl<P: Pixel, C: DerefMut<Target = [P::Subpixel]>> std::ops::IndexMut<(u32, u32)> for ImageBuffer<P, C> {
    fn index_mut(&mut self, (x, y): (u32, u32)) -> &mut P {
        self.get_pixel_mut(x, y)
    }
}

/// A rectangle of another image.
#[derive(Clone, Copy)]
pub struct SubImage<I> {
    image: I,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

impl<I: Deref> SubImage<I>
where
    I::Target: GenericImageView,
{
    pub fn new(image: I, x: u32, y: u32, width: u32, height: u32) -> SubImage<I> {
        let (w, h) = image.dimensions();
        let x = x.min(w);
        let y = y.min(h);
        SubImage { image, x, y, width: width.min(w - x), height: height.min(h - y) }
    }

    pub fn offsets(&self) -> (u32, u32) {
        (self.x, self.y)
    }

    pub fn to_image(
        &self,
    ) -> ImageBuffer<
        <I::Target as GenericImageView>::Pixel,
        Vec<<<I::Target as GenericImageView>::Pixel as Pixel>::Subpixel>,
    > {
        let mut out = ImageBuffer::new(self.width, self.height);
        for y in 0..self.height {
            for x in 0..self.width {
                out.put_pixel(x, y, self.image.get_pixel(self.x + x, self.y + y));
            }
        }
        out
    }

    pub fn view(&self, x: u32, y: u32, width: u32, height: u32) -> SubImage<&I::Target> {
        SubImage::new(
            &*self.image,
            self.x + x,
            self.y + y,
            width.min(self.width.saturating_sub(x)),
            height.min(self.height.saturating_sub(y)),
        )
    }
}

impl<I: Deref> GenericImageView for SubImage<I>
where
    I::Target: GenericImageView,
{
    type Pixel = <I::Target as GenericImageView>::Pixel;
    fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    fn get_pixel(&self, x: u32, y: u32) -> Self::Pixel {
        self.image.get_pixel(self.x + x, self.y + y)
    }
}

impl<I: DerefMut> GenericImage for SubImage<I>
where
    I::Target: GenericImage,
{
    fn put_pixel(&mut self, x: u32, y: u32, pixel: Self::Pixel) {
        self.image.put_pixel(self.x + x, self.y + y, pixel)
    }
}

impl<T: GenericImageView + ?Sized> GenericImageView for &T {
    type Pixel = T::Pixel;
    fn dimensions(&self) -> (u32, u32) {
        (**self).dimensions()
    }
    fn get_pixel(&self, x: u32, y: u32) -> T::Pixel {
        (**self).get_pixel(x, y)
    }
}

/// u8 conversions without the float round trip, for the common paths.
pub(crate) fn rgba8_to_rgb8(src: &[u8]) -> Vec<u8> {
    src.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect()
}

pub(crate) fn rgb8_to_rgba8(src: &[u8]) -> Vec<u8> {
    src.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect()
}

#[allow(dead_code)]
fn _check<T: Primitive>() {}
