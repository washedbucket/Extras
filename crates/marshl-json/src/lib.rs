//! Cascade's own JSON crate, mirroring the part of serde_json the workspace uses: `Value`, `Map`, `Number`, the
//! `json!` macro, `from_str`/`from_slice`/`from_reader`/`from_value`, `to_string`/`to_vec`/`to_writer`/`to_value`
//! (compact and pretty) and a streaming `Deserializer`. It runs on our own `serde`.

pub mod de;
pub mod error;
pub mod map;
mod number;
pub mod read;
pub mod ser;
pub mod value;

#[doc(hidden)]
#[path = "macros.rs"]
mod macros;

pub use crate::de::{Deserializer, StreamDeserializer, from_reader, from_slice, from_str};
pub use crate::error::{Error, Result};
pub use crate::map::Map;
pub use crate::number::Number;
pub use crate::ser::{Serializer, to_string, to_string_pretty, to_vec, to_vec_pretty, to_writer, to_writer_pretty};
pub use crate::value::Value;
pub use crate::value::de::from_value;
pub use crate::value::ser::to_value;
