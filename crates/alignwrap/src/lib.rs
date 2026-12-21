//! `Aligned<A, T>`: a value of type `T` placed at the alignment of the marker type `A` (`A2` to `A64`), as in the
//! `aligned` crate. `Aligned(value)` builds one and it dereferences to the value.

use std::ops::{Deref, DerefMut};

macro_rules! markers {
    ($($name:ident = $n:literal),*) => {$(
        /// Alignment marker.
        #[derive(Clone, Copy, Debug)]
        #[repr(align($n))]
        pub struct $name;
    )*};
}
markers!(A1 = 1, A2 = 2, A4 = 4, A8 = 8, A16 = 16, A32 = 32, A64 = 64);

/// A value aligned like `A`.
#[repr(C)]
pub struct Aligned<A, T: ?Sized> {
    _alignment: [A; 0],
    value: T,
}

/// Builds an [`Aligned`] value.
#[allow(non_snake_case)]
pub const fn Aligned<A, T>(value: T) -> Aligned<A, T> {
    Aligned { _alignment: [], value }
}

impl<A, T: ?Sized> Deref for Aligned<A, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}

impl<A, T: ?Sized> DerefMut for Aligned<A, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.value
    }
}

impl<A, T: Clone> Clone for Aligned<A, T> {
    fn clone(&self) -> Self {
        Aligned(self.value.clone())
    }
}

impl<A, T: Default> Default for Aligned<A, T> {
    fn default() -> Self {
        Aligned(T::default())
    }
}

impl<A, T: std::fmt::Debug + ?Sized> std::fmt::Debug for Aligned<A, T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.value.fmt(f)
    }
}
