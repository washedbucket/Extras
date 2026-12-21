//! Part of `extras`, which re-exports it.
#![cfg_attr(target_os = "none", no_std)]

extern crate alloc;

pub(crate) use extras_sha2::sha2;
pub(crate) use extras_x25519::x25519;
pub(crate) use extras_zeroize::zeroize;
pub mod ed25519;
