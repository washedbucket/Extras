//! The foundation the Cascade crates share: the data folder and safe file writes ([`fs`]), encryption at rest and
//! the sealed key store ([`vault`]), profiles, encodings, a small ZIP reader, AES-GCM ([`aes`]), ChaCha20-Poly1305 ([`chacha`]), X25519 ([`x25519`]), P-256 signatures and key agreement ([`p256`]), a key-value
//! store in one file ([`store`]) and a Model Context Protocol server ([`mcp`]). The network stack is its own crate,
//! `netwrd`. SE, the browser, the network stack, the inference engine, Cascade Studio and the harness all
//! build on it.

pub use extras_aes::aes;
pub use extras_blake2b::blake2b;
pub use extras_chacha::chacha;
pub use extras_digest::digest;
pub use extras_ed25519::ed25519;
pub use extras_encoding::encoding;
pub use extras_fs::fs;
pub use extras_languages::languages;
pub use extras_lz::lz;
pub use extras_mcp::mcp;
pub use extras_p256::p256;
pub use extras_password::password;
pub use extras_rsa::rsa;
pub use extras_vault::vault;
pub use extras_x25519::x25519;
pub use extras_zip::zip;
pub use runeset::unicode;
pub use tomlet::toml;
pub use yamlet::yaml;

pub use curvek1::secp256k1;
pub use extras_flate::flate;
pub use extras_profile::profile;
pub use extras_random::random;
pub use extras_sha2::sha2;
pub use extras_store::store;
pub use extras_zeroize::zeroize;
pub use saltvault::argon2;
pub use scratchdir::tmp;
pub use spongehash::keccak;
