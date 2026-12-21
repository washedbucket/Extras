//! Part of `extras`, which re-exports it.
#![cfg_attr(target_os = "none", no_std)]

extern crate alloc;

pub(crate) use extras_zeroize::zeroize;
pub mod chacha;
