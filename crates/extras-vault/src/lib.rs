//! Part of `extras`, which re-exports it.

pub(crate) use extras_chacha::chacha;
pub(crate) use extras_fs::fs;
pub(crate) use extras_random::random;
pub(crate) use extras_sha2::sha2;
pub(crate) use extras_zeroize::zeroize;
pub(crate) use saltvault::argon2;
#[cfg(test)]
pub(crate) use scratchdir::tmp;
pub mod vault;
