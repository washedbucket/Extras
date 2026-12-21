//! Errors.

use std::fmt;

#[derive(Debug)]
#[non_exhaustive]
pub enum ImageError {
    /// The data is not a valid image of its format.
    Decoding(String),
    Encoding(String),
    /// Bad arguments (sizes, positions).
    Parameter(String),
    /// A size or memory limit was hit.
    Limits(String),
    Unsupported(String),
    IoError(std::io::Error),
}

pub type ImageResult<T> = Result<T, ImageError>;

impl ImageError {
    pub(crate) fn decoding(what: impl Into<String>) -> ImageError {
        ImageError::Decoding(what.into())
    }
}

impl fmt::Display for ImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImageError::Decoding(m) => write!(f, "Format error decoding image: {m}"),
            ImageError::Encoding(m) => write!(f, "Format error encoding image: {m}"),
            ImageError::Parameter(m) => write!(f, "The parameter is malformed: {m}"),
            ImageError::Limits(m) => write!(f, "The image exceeds a limit: {m}"),
            ImageError::Unsupported(m) => write!(f, "The image format is not supported: {m}"),
            ImageError::IoError(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ImageError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ImageError::IoError(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for ImageError {
    fn from(e: std::io::Error) -> Self {
        ImageError::IoError(e)
    }
}
