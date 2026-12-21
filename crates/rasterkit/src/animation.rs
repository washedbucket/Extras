//! Animation frames.

use crate::{ImageResult, RgbaImage};

/// A frame delay as a fraction of milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Delay {
    numer: u32,
    denom: u32,
}

impl Delay {
    pub fn from_numer_denom_ms(numerator: u32, denominator: u32) -> Delay {
        Delay { numer: numerator, denom: denominator.max(1) }
    }

    pub fn from_saturating_duration(d: std::time::Duration) -> Delay {
        Delay { numer: d.as_millis().min(u32::MAX as u128) as u32, denom: 1 }
    }

    pub fn numer_denom_ms(self) -> (u32, u32) {
        (self.numer, self.denom.max(1))
    }

    pub(crate) fn as_ms(self) -> f64 {
        self.numer as f64 / self.denom.max(1) as f64
    }
}

impl From<Delay> for std::time::Duration {
    fn from(d: Delay) -> Self {
        std::time::Duration::from_secs_f64(d.as_ms() / 1000.0)
    }
}

/// One composed frame of an animation, the size of the whole canvas.
#[derive(Debug, Clone)]
pub struct Frame {
    buffer: RgbaImage,
    left: u32,
    top: u32,
    delay: Delay,
}

impl Frame {
    pub fn new(buffer: RgbaImage) -> Frame {
        Frame { buffer, left: 0, top: 0, delay: Delay::default() }
    }

    pub fn from_parts(buffer: RgbaImage, left: u32, top: u32, delay: Delay) -> Frame {
        Frame { buffer, left, top, delay }
    }

    pub fn delay(&self) -> Delay {
        self.delay
    }

    pub fn left(&self) -> u32 {
        self.left
    }

    pub fn top(&self) -> u32 {
        self.top
    }

    pub fn buffer(&self) -> &RgbaImage {
        &self.buffer
    }

    pub fn buffer_mut(&mut self) -> &mut RgbaImage {
        &mut self.buffer
    }

    pub fn into_buffer(self) -> RgbaImage {
        self.buffer
    }
}

/// An iterator of frames.
pub struct Frames<'a> {
    iter: Box<dyn Iterator<Item = ImageResult<Frame>> + 'a>,
}

impl<'a> Frames<'a> {
    pub fn new(iter: Box<dyn Iterator<Item = ImageResult<Frame>> + 'a>) -> Frames<'a> {
        Frames { iter }
    }

    pub fn collect_frames(self) -> ImageResult<Vec<Frame>> {
        self.collect()
    }
}

impl Iterator for Frames<'_> {
    type Item = ImageResult<Frame>;
    fn next(&mut self) -> Option<Self::Item> {
        self.iter.next()
    }
}

/// Decoders that yield animation frames.
pub trait AnimationDecoder<'a> {
    fn into_frames(self) -> Frames<'a>;
}
