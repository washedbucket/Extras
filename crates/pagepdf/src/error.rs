//! Errors.

use std::fmt;

#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    Io(std::io::Error),
    /// The file is not PDF or a part of it could not be parsed.
    Parse {
        offset: usize,
        what: String,
    },
    Xref(String),
    ObjectNotFound((u32, u16)),
    DictKey(String),
    Type {
        expected: &'static str,
        found: &'static str,
    },
    PageNumberNotFound(u32),
    Decompress(String),
    ContentDecode,
    Unsupported(String),
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Parse { offset, what } => write!(f, "parse error at byte {offset}: {what}"),
            Error::Xref(m) => write!(f, "invalid cross-reference table: {m}"),
            Error::ObjectNotFound((id, g)) => write!(f, "object {id} {g} R not found"),
            Error::DictKey(k) => write!(f, "missing required dictionary key \"{k}\""),
            Error::Type { expected, found } => write!(f, "expected {expected}, found {found}"),
            Error::PageNumberNotFound(n) => write!(f, "page number {n} not found"),
            Error::Decompress(m) => write!(f, "could not decode a stream: {m}"),
            Error::ContentDecode => f.write_str("could not parse a content stream"),
            Error::Unsupported(m) => write!(f, "unsupported: {m}"),
            Error::Invalid(m) => write!(f, "invalid PDF: {m}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}
