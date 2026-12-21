//! The one error type every JSON operation returns, with the line and column where parsing stopped.

use std::fmt::{self, Display};
use std::io;

/// Alias for results whose error is `serde_json::Error`.
pub type Result<T> = std::result::Result<T, Error>;

/// Why serializing or deserializing JSON failed.
pub struct Error {
    inner: Box<Inner>,
}

struct Inner {
    msg: String,
    line: usize,
    column: usize,
    category: Category,
}

/// The broad kind of an error, as `Error::classify` reports it.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum Category {
    Io,
    Syntax,
    Data,
    Eof,
}

impl Error {
    pub(crate) fn new(category: Category, msg: impl Into<String>, line: usize, column: usize) -> Self {
        Error { inner: Box::new(Inner { msg: msg.into(), line, column, category }) }
    }

    pub(crate) fn io(e: io::Error) -> Self {
        Error::new(Category::Io, e.to_string(), 0, 0)
    }

    /// Fills in the position of a data error raised by a visitor, which does not know where it is.
    pub(crate) fn at(mut self, line: usize, column: usize) -> Self {
        if self.inner.line == 0 {
            self.inner.line = line;
            self.inner.column = column;
        }
        self
    }

    /// One-based line of the error, or 0 when it has no position.
    pub fn line(&self) -> usize {
        self.inner.line
    }

    /// One-based column of the error, or 0 when it has no position.
    pub fn column(&self) -> usize {
        self.inner.column
    }

    pub fn classify(&self) -> Category {
        self.inner.category
    }

    pub fn is_io(&self) -> bool {
        self.inner.category == Category::Io
    }

    pub fn is_syntax(&self) -> bool {
        self.inner.category == Category::Syntax
    }

    pub fn is_data(&self) -> bool {
        self.inner.category == Category::Data
    }

    pub fn is_eof(&self) -> bool {
        self.inner.category == Category::Eof
    }
}

impl Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.inner.line == 0 {
            f.write_str(&self.inner.msg)
        } else {
            write!(f, "{} at line {} column {}", self.inner.msg, self.inner.line, self.inner.column)
        }
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Error({:?}, line: {}, column: {})", self.inner.msg, self.inner.line, self.inner.column)
    }
}

impl std::error::Error for Error {}

impl serde::ser::Error for Error {
    fn custom<T: Display>(msg: T) -> Self {
        Error::new(Category::Data, msg.to_string(), 0, 0)
    }
}

impl serde::de::Error for Error {
    fn custom<T: Display>(msg: T) -> Self {
        Error::new(Category::Data, msg.to_string(), 0, 0)
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::io(e)
    }
}

impl From<Error> for io::Error {
    fn from(e: Error) -> Self {
        match e.classify() {
            Category::Io => io::Error::other(e.to_string()),
            Category::Eof => io::Error::new(io::ErrorKind::UnexpectedEof, e.to_string()),
            Category::Syntax | Category::Data => io::Error::new(io::ErrorKind::InvalidData, e.to_string()),
        }
    }
}
