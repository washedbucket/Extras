//! Wiping secrets from memory: `Zeroize` writes zeros the optimizer cannot drop, and `Zeroizing` wipes its value
//! when it goes out of scope.

use alloc::string::String;
use alloc::vec::Vec;

use core::ops::{Deref, DerefMut};
use core::sync::atomic::{Ordering, compiler_fence};

pub trait Zeroize {
    fn zeroize(&mut self);

    /// Wipes a whole run of values; plain integers do it in one block.
    #[doc(hidden)]
    fn zeroize_slice(items: &mut [Self])
    where
        Self: Sized,
    {
        items.iter_mut().for_each(Zeroize::zeroize);
    }
}

macro_rules! integers {
    ($($t:ty),*) => {$(
        impl Zeroize for $t {
            fn zeroize(&mut self) {
                // SAFETY: `self` is a valid, aligned, exclusive reference.
                unsafe { core::ptr::write_volatile(self, 0) };
                compiler_fence(Ordering::SeqCst);
            }

            #[cfg(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64", target_arch = "arm"))]
            fn zeroize_slice(items: &mut [Self]) {
                let start = items.as_mut_ptr();
                // SAFETY: the pointer and length come from one exclusive slice, and zero is a valid integer.
                // The empty assembly may read the memory, so the writes cannot be dropped as dead.
                unsafe {
                    core::ptr::write_bytes(start, 0, items.len());
                    core::arch::asm!("/* {0} */", in(reg) start, options(nostack, preserves_flags));
                }
                compiler_fence(Ordering::SeqCst);
            }
        }
    )*};
}

integers!(u8, u16, u32, u64, u128, usize, i8, i16, i32, i64, i128, isize);

impl<T: Zeroize> Zeroize for [T] {
    /// Wipes the whole allocation (spare capacity too), then empties the vector.
    fn zeroize(&mut self) {
        T::zeroize_slice(self);
    }
}

impl<T: Zeroize, const N: usize> Zeroize for [T; N] {
    fn zeroize(&mut self) {
        T::zeroize_slice(self);
    }
}

impl<T: Zeroize + Default + Clone> Zeroize for Vec<T> {
    fn zeroize(&mut self) {
        let capacity = self.capacity();
        self.resize(capacity, T::default());
        self.as_mut_slice().zeroize();
        self.clear();
    }
}

impl Zeroize for String {
    fn zeroize(&mut self) {
        // SAFETY: only zeros are written, which is valid UTF-8, and the string is emptied after.
        unsafe { self.as_mut_vec() }.zeroize();
    }
}

impl<T: Zeroize> Zeroize for Option<T> {
    fn zeroize(&mut self) {
        if let Some(v) = self {
            v.zeroize();
        }
        *self = None;
    }
}

/// A value wiped when dropped.
#[derive(Default)]
pub struct Zeroizing<T: Zeroize>(T);

impl<T: Zeroize> Zeroizing<T> {
    pub fn new(value: T) -> Self {
        Zeroizing(value)
    }
}

impl<T: Zeroize> From<T> for Zeroizing<T> {
    fn from(value: T) -> Self {
        Zeroizing(value)
    }
}

impl<T: Zeroize + Clone> Clone for Zeroizing<T> {
    fn clone(&self) -> Self {
        Zeroizing(self.0.clone())
    }
}

impl<T: Zeroize> Deref for Zeroizing<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Zeroize> DerefMut for Zeroizing<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T: Zeroize + AsRef<[u8]>> AsRef<[u8]> for Zeroizing<T> {
    fn as_ref(&self) -> &[u8] {
        self.0.as_ref()
    }
}

impl<T: Zeroize + AsMut<[u8]>> AsMut<[u8]> for Zeroizing<T> {
    fn as_mut(&mut self) -> &mut [u8] {
        self.0.as_mut()
    }
}

impl<T: Zeroize> Drop for Zeroizing<T> {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wipes() {
        let mut v = b"secret".to_vec();
        v.zeroize();
        assert!(v.is_empty());
        let mut a = [7u8; 4];
        a.zeroize();
        assert_eq!(a, [0; 4]);
        let z = Zeroizing::new(String::from("pw"));
        assert_eq!(z.as_str(), "pw");
    }
}
