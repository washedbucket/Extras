//! Part of `extras`, which re-exports it.
#![cfg_attr(target_os = "none", no_std)]

pub(crate) use extras_zeroize::zeroize;
pub mod x25519;
