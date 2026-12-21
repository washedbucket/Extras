//! Pixels: Luma, LumaA, Rgb and Rgba over u8, u16 or f32 channels, and the conversions between them.

use std::fmt::Debug;
use std::ops::{Index, IndexMut};

/// A channel type.
pub trait Primitive: Copy + Clone + Default + PartialEq + PartialOrd + Send + Sync + Debug + 'static {
    const DEFAULT_MAX_VALUE: Self;
    const DEFAULT_MIN_VALUE: Self;
    fn to_unit(self) -> f32;
    fn from_unit(v: f32) -> Self;
}

impl Primitive for u8 {
    const DEFAULT_MAX_VALUE: u8 = 255;
    const DEFAULT_MIN_VALUE: u8 = 0;
    fn to_unit(self) -> f32 {
        self as f32 / 255.0
    }
    fn from_unit(v: f32) -> u8 {
        (v * 255.0).round().clamp(0.0, 255.0) as u8
    }
}

impl Primitive for u16 {
    const DEFAULT_MAX_VALUE: u16 = 65535;
    const DEFAULT_MIN_VALUE: u16 = 0;
    fn to_unit(self) -> f32 {
        self as f32 / 65535.0
    }
    fn from_unit(v: f32) -> u16 {
        (v * 65535.0).round().clamp(0.0, 65535.0) as u16
    }
}

impl Primitive for f32 {
    const DEFAULT_MAX_VALUE: f32 = 1.0;
    const DEFAULT_MIN_VALUE: f32 = 0.0;
    fn to_unit(self) -> f32 {
        self
    }
    fn from_unit(v: f32) -> f32 {
        v
    }
}

/// The colour layouts the decoders produce and encoders accept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ColorType {
    L8,
    La8,
    Rgb8,
    Rgba8,
    L16,
    La16,
    Rgb16,
    Rgba16,
    Rgb32F,
    Rgba32F,
}

impl ColorType {
    pub fn bytes_per_pixel(self) -> u8 {
        match self {
            ColorType::L8 => 1,
            ColorType::La8 | ColorType::L16 => 2,
            ColorType::Rgb8 => 3,
            ColorType::Rgba8 | ColorType::La16 => 4,
            ColorType::Rgb16 => 6,
            ColorType::Rgba16 => 8,
            ColorType::Rgb32F => 12,
            ColorType::Rgba32F => 16,
        }
    }

    pub fn has_alpha(self) -> bool {
        matches!(self, ColorType::La8 | ColorType::Rgba8 | ColorType::La16 | ColorType::Rgba16 | ColorType::Rgba32F)
    }

    pub fn has_color(self) -> bool {
        !matches!(self, ColorType::L8 | ColorType::La8 | ColorType::L16 | ColorType::La16)
    }

    pub fn channel_count(self) -> u8 {
        match self {
            ColorType::L8 | ColorType::L16 => 1,
            ColorType::La8 | ColorType::La16 => 2,
            ColorType::Rgb8 | ColorType::Rgb16 | ColorType::Rgb32F => 3,
            _ => 4,
        }
    }
}

/// One pixel.
pub trait Pixel: Copy + Clone + Debug + PartialEq + Send + Sync + 'static {
    type Subpixel: Primitive;
    const CHANNEL_COUNT: u8;
    const COLOR_MODEL: &'static str;

    fn channels(&self) -> &[Self::Subpixel];
    fn channels_mut(&mut self) -> &mut [Self::Subpixel];
    fn from_slice(slice: &[Self::Subpixel]) -> &Self;
    fn from_slice_mut(slice: &mut [Self::Subpixel]) -> &mut Self;
    /// Unit-range RGBA.
    fn to_unit_rgba(&self) -> [f32; 4];
    fn from_unit_rgba(c: [f32; 4]) -> Self;

    fn to_rgb(&self) -> Rgb<Self::Subpixel> {
        let c = self.to_unit_rgba();
        Rgb([Self::Subpixel::from_unit(c[0]), Self::Subpixel::from_unit(c[1]), Self::Subpixel::from_unit(c[2])])
    }

    fn to_rgba(&self) -> Rgba<Self::Subpixel> {
        let c = self.to_unit_rgba();
        Rgba([
            Self::Subpixel::from_unit(c[0]),
            Self::Subpixel::from_unit(c[1]),
            Self::Subpixel::from_unit(c[2]),
            Self::Subpixel::from_unit(c[3]),
        ])
    }

    fn to_luma(&self) -> Luma<Self::Subpixel> {
        let c = self.to_unit_rgba();
        Luma([Self::Subpixel::from_unit(luma(c))])
    }

    fn to_luma_alpha(&self) -> LumaA<Self::Subpixel> {
        let c = self.to_unit_rgba();
        LumaA([Self::Subpixel::from_unit(luma(c)), Self::Subpixel::from_unit(c[3])])
    }

    fn map<F: Fn(Self::Subpixel) -> Self::Subpixel>(&self, f: F) -> Self {
        let mut p = *self;
        for c in p.channels_mut() {
            *c = f(*c);
        }
        p
    }

    fn apply<F: FnMut(Self::Subpixel) -> Self::Subpixel>(&mut self, mut f: F) {
        for c in self.channels_mut() {
            *c = f(*c);
        }
    }

    /// Source-over alpha compositing of `other` onto this pixel.
    fn blend(&mut self, other: &Self) {
        let (a, b) = (self.to_unit_rgba(), other.to_unit_rgba());
        let out_a = b[3] + a[3] * (1.0 - b[3]);
        if out_a <= 0.0 {
            *self = Self::from_unit_rgba([0.0; 4]);
            return;
        }
        let mix = |x: f32, y: f32| (y * b[3] + x * a[3] * (1.0 - b[3])) / out_a;
        *self = Self::from_unit_rgba([mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2]), out_a]);
    }
}

/// Rec. 601 luma, as the image crate uses.
fn luma(c: [f32; 4]) -> f32 {
    0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]
}

macro_rules! pixel {
    ($name:ident, $n:literal, $model:literal, |$s:ident| $to:expr, |$c:ident| $from:expr) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
        #[repr(transparent)]
        pub struct $name<T>(pub [T; $n]);

        impl<T: Primitive> Pixel for $name<T> {
            type Subpixel = T;
            const CHANNEL_COUNT: u8 = $n;
            const COLOR_MODEL: &'static str = $model;

            fn channels(&self) -> &[T] {
                &self.0
            }

            fn channels_mut(&mut self) -> &mut [T] {
                &mut self.0
            }

            fn from_slice(slice: &[T]) -> &Self {
                assert_eq!(slice.len(), $n);
                // A repr(transparent) wrapper around [T; N] has the slice's layout.
                unsafe { &*(slice.as_ptr() as *const Self) }
            }

            fn from_slice_mut(slice: &mut [T]) -> &mut Self {
                assert_eq!(slice.len(), $n);
                unsafe { &mut *(slice.as_mut_ptr() as *mut Self) }
            }

            fn to_unit_rgba(&self) -> [f32; 4] {
                let $s = self.0.map(|v| v.to_unit());
                $to
            }

            fn from_unit_rgba($c: [f32; 4]) -> Self {
                $name($from.map(T::from_unit))
            }
        }

        impl<T> Index<usize> for $name<T> {
            type Output = T;
            fn index(&self, i: usize) -> &T {
                &self.0[i]
            }
        }

        impl<T> IndexMut<usize> for $name<T> {
            fn index_mut(&mut self, i: usize) -> &mut T {
                &mut self.0[i]
            }
        }

        impl<T> From<[T; $n]> for $name<T> {
            fn from(a: [T; $n]) -> Self {
                $name(a)
            }
        }
    };
}

pixel!(Luma, 1, "Y", |s| [s[0], s[0], s[0], 1.0], |c| [luma(c)]);
pixel!(LumaA, 2, "YA", |s| [s[0], s[0], s[0], s[1]], |c| [luma(c), c[3]]);
pixel!(Rgb, 3, "RGB", |s| [s[0], s[1], s[2], 1.0], |c| [c[0], c[1], c[2]]);
pixel!(Rgba, 4, "RGBA", |s| [s[0], s[1], s[2], s[3]], |c| [c[0], c[1], c[2], c[3]]);
