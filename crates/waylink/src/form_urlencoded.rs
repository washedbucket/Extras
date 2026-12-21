//! `application/x-www-form-urlencoded`: parsing `a=1&b=2`, encoding values, and building query strings.

use std::borrow::{Borrow, Cow};

/// Splits form data into name/value pairs, decoding `+` and `%XX`.
pub fn parse(input: &[u8]) -> Parse<'_> {
    Parse { input }
}

#[derive(Copy, Clone)]
pub struct Parse<'a> {
    input: &'a [u8],
}

fn decode(input: &[u8]) -> Cow<'_, str> {
    if !input.iter().any(|&b| b == b'+' || b == b'%') {
        return String::from_utf8_lossy(input);
    }
    let plus: Vec<u8> = input.iter().map(|&b| if b == b'+' { b' ' } else { b }).collect();
    Cow::Owned(String::from_utf8_lossy(&crate::encode::decode(&plus)).into_owned())
}

impl<'a> Iterator for Parse<'a> {
    type Item = (Cow<'a, str>, Cow<'a, str>);
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if self.input.is_empty() {
                return None;
            }
            let (pair, rest) = match self.input.iter().position(|&b| b == b'&') {
                Some(i) => (&self.input[..i], &self.input[i + 1..]),
                None => (self.input, &self.input[self.input.len()..]),
            };
            self.input = rest;
            if pair.is_empty() {
                continue;
            }
            let (name, value) = match pair.iter().position(|&b| b == b'=') {
                Some(i) => (&pair[..i], &pair[i + 1..]),
                None => (pair, &pair[pair.len()..]),
            };
            return Some((decode(name), decode(value)));
        }
    }
}

impl<'a> Parse<'a> {
    pub fn into_owned(self) -> ParseIntoOwned<'a> {
        ParseIntoOwned { inner: self }
    }
}

pub struct ParseIntoOwned<'a> {
    inner: Parse<'a>,
}

impl Iterator for ParseIntoOwned<'_> {
    type Item = (String, String);
    fn next(&mut self) -> Option<(String, String)> {
        self.inner.next().map(|(k, v)| (k.into_owned(), v.into_owned()))
    }
}

/// Encodes bytes for form data: letters, digits and `*-._` stay, space becomes `+`, the rest `%XX`.
pub fn byte_serialize(input: &[u8]) -> ByteSerialize<'_> {
    ByteSerialize { bytes: input }
}

#[derive(Debug)]
pub struct ByteSerialize<'a> {
    bytes: &'a [u8],
}

fn unchanged(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'*' | b'-' | b'.' | b'_')
}

impl<'a> Iterator for ByteSerialize<'a> {
    type Item = &'a str;
    fn next(&mut self) -> Option<&'a str> {
        let (&first, rest) = self.bytes.split_first()?;
        if unchanged(first) {
            let n = self.bytes.iter().position(|&b| !unchanged(b)).unwrap_or(self.bytes.len());
            let (run, rest) = self.bytes.split_at(n);
            self.bytes = rest;
            // The run is ASCII, so it is valid UTF-8.
            return std::str::from_utf8(run).ok();
        }
        self.bytes = rest;
        Some(if first == b' ' { "+" } else { PERCENT[first as usize] })
    }
}

/// `%00` .. `%FF`, so `byte_serialize` can hand out `&'static str` pieces.
static PERCENT: [&str; 256] = {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    const fn table() -> [[u8; 3]; 256] {
        let mut t = [[0u8; 3]; 256];
        let mut i = 0;
        while i < 256 {
            t[i] = [b'%', HEX[i >> 4], HEX[i & 15]];
            i += 1;
        }
        t
    }
    static BYTES: [[u8; 3]; 256] = table();
    let mut out = [""; 256];
    let mut i = 0;
    while i < 256 {
        // Every entry is `%` plus two ASCII hex digits.
        out[i] = match std::str::from_utf8(&BYTES[i]) {
            Ok(s) => s,
            Err(_) => "",
        };
        i += 1;
    }
    out
};

/// Where a `Serializer` writes: a `String`, or a URL's query.
pub trait Target {
    fn as_mut_string(&mut self) -> &mut String;
    fn finish(self) -> Self::Finished;
    type Finished;
}

impl Target for String {
    fn as_mut_string(&mut self) -> &mut String {
        self
    }
    fn finish(self) -> String {
        self
    }
    type Finished = String;
}

impl Target for &mut String {
    fn as_mut_string(&mut self) -> &mut String {
        self
    }
    fn finish(self) -> Self {
        self
    }
    type Finished = Self;
}

/// Appends `name=value` pairs to a target, separated by `&`.
pub struct Serializer<'a, T: Target> {
    target: Option<T>,
    start_position: usize,
    _marker: std::marker::PhantomData<&'a ()>,
}

impl<'a, T: Target> Serializer<'a, T> {
    /// Appends after whatever the target already holds.
    pub fn new(target: T) -> Self {
        Self::for_suffix(target, 0)
    }

    /// Treats the target's text from `start_position` on as form data.
    pub fn for_suffix(mut target: T, start_position: usize) -> Self {
        let len = target.as_mut_string().len();
        assert!(start_position <= len, "invalid length {start_position} for target of length {len}");
        Serializer { target: Some(target), start_position, _marker: std::marker::PhantomData }
    }

    fn string(&mut self) -> &mut String {
        self.target.as_mut().expect("url::form_urlencoded::Serializer finished").as_mut_string()
    }

    fn separator(&mut self) {
        let start = self.start_position;
        let s = self.string();
        if s.len() > start {
            s.push('&');
        }
    }

    pub fn clear(&mut self) -> &mut Self {
        let start = self.start_position;
        self.string().truncate(start);
        self
    }

    pub fn append_pair(&mut self, name: &str, value: &str) -> &mut Self {
        self.separator();
        let s = self.string();
        s.extend(byte_serialize(name.as_bytes()));
        s.push('=');
        s.extend(byte_serialize(value.as_bytes()));
        self
    }

    pub fn append_key_only(&mut self, name: &str) -> &mut Self {
        self.separator();
        let s = self.string();
        s.extend(byte_serialize(name.as_bytes()));
        self
    }

    pub fn extend_pairs<I, K, V>(&mut self, iter: I) -> &mut Self
    where
        I: IntoIterator,
        I::Item: Borrow<(K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        for pair in iter {
            let (k, v) = pair.borrow();
            self.append_pair(k.as_ref(), v.as_ref());
        }
        self
    }

    pub fn extend_keys_only<I, K>(&mut self, iter: I) -> &mut Self
    where
        I: IntoIterator,
        I::Item: Borrow<K>,
        K: AsRef<str>,
    {
        for k in iter {
            self.append_key_only(k.borrow().as_ref());
        }
        self
    }

    /// Hands back the target. Panics if called twice, like the url crate.
    pub fn finish(&mut self) -> T::Finished {
        self.target.take().expect("url::form_urlencoded::Serializer double finish").finish()
    }
}
