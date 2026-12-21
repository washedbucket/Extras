//! Input sources for `Deserializer`: a `&str` or a `&[u8]`, both borrowed so strings without escapes need no copy.

/// Something the parser can read the whole input from.
pub trait Read<'de>: private::Sealed {
    #[doc(hidden)]
    fn input(&self) -> &'de [u8];
}

mod private {
    pub trait Sealed {}
}

/// Bytes that are checked for UTF-8 inside strings as they are parsed.
pub struct SliceRead<'a> {
    slice: &'a [u8],
}

impl<'a> SliceRead<'a> {
    pub fn new(slice: &'a [u8]) -> Self {
        SliceRead { slice }
    }
}

impl private::Sealed for SliceRead<'_> {}

impl<'a> Read<'a> for SliceRead<'a> {
    fn input(&self) -> &'a [u8] {
        self.slice
    }
}

/// Text that is already known to be UTF-8.
pub struct StrRead<'a> {
    s: &'a str,
}

impl<'a> StrRead<'a> {
    pub fn new(s: &'a str) -> Self {
        StrRead { s }
    }
}

impl private::Sealed for StrRead<'_> {}

impl<'a> Read<'a> for StrRead<'a> {
    fn input(&self) -> &'a [u8] {
        self.s.as_bytes()
    }
}
