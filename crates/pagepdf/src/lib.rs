//! Cascade's own PDF library, mirroring the part of `lopdf` 0.45 the workspace uses: the object model and
//! `dictionary!`, loading (xref tables, xref streams, object streams, recovery scan), the page tree, text and image
//! extraction, content stream encoding, renumbering, pruning, compression and saving. Flate comes from own/zip.

pub mod content;
mod document;
mod error;
mod filters;
mod object;
mod parser;
mod text;
mod writer;
pub mod xobject;

pub use document::{Document, EncryptionState};
pub use error::{Error, Result};
pub use object::{Dictionary, Object, ObjectId, Stream, StringFormat};
