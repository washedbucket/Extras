//! Errors.

use std::fmt;
use std::io;

#[derive(Debug)]
#[non_exhaustive]
pub enum ZipError {
    Io(io::Error),
    InvalidArchive(std::borrow::Cow<'static, str>),
    UnsupportedArchive(&'static str),
    FileNotFound,
    InvalidPassword,
}

pub type ZipResult<T> = Result<T, ZipError>;

impl fmt::Display for ZipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ZipError::Io(e) => write!(f, "i/o error: {e}"),
            ZipError::InvalidArchive(m) => write!(f, "invalid Zip archive: {m}"),
            ZipError::UnsupportedArchive(m) => write!(f, "unsupported Zip archive: {m}"),
            ZipError::FileNotFound => f.write_str("specified file not found in archive"),
            ZipError::InvalidPassword => f.write_str("incorrect password for encrypted file"),
        }
    }
}

impl std::error::Error for ZipError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ZipError::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for ZipError {
    fn from(e: io::Error) -> Self {
        ZipError::Io(e)
    }
}

impl From<ZipError> for io::Error {
    fn from(e: ZipError) -> Self {
        match e {
            ZipError::Io(e) => e,
            other => io::Error::other(other.to_string()),
        }
    }
}

pub(crate) fn invalid<T>(what: &'static str) -> ZipResult<T> {
    Err(ZipError::InvalidArchive(what.into()))
}
