//! Cascade's own serialization framework, mirroring serde 1.0's data model: `Serialize`/`Serializer`,
//! `Deserialize`/`Deserializer` with visitors, impls for the standard library, and (feature `derive`) the
//! `#[derive(Serialize, Deserialize)]` macros from our own `serde_derive`.
#![allow(clippy::type_complexity)]

pub mod de;
pub mod ser;

#[doc(hidden)]
#[path = "private.rs"]
pub mod __private;

pub use de::{Deserialize, Deserializer};
pub use ser::{Serialize, Serializer};

#[cfg(feature = "derive")]
pub use serde_derive::{Deserialize, Serialize};

// `forward_to_deserialize_any! { bool i32 ... }`: kept for manual Deserializer impls; our trait already forwards
// every hint to `deserialize_any` by default, so this expands to nothing.
#[macro_export]
macro_rules! forward_to_deserialize_any {
    ($($t:tt)*) => {};
}
