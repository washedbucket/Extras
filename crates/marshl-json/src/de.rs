//! The JSON parser: a `serde::Deserializer` over borrowed input, plus `from_str`, `from_slice`, `from_reader` and
//! `StreamDeserializer` for several values in a row.

use crate::error::{Category, Error, Result};
use crate::read::{self, Read};
use serde::Deserialize;
use serde::de::{self, DeserializeOwned, DeserializeSeed, Unexpected, Visitor};
use std::io;
use std::marker::PhantomData;

/// How deep arrays and objects may nest before parsing stops, like serde_json, so hostile input cannot overflow the stack.
const RECURSION_LIMIT: u8 = 128;

/// A JSON parser over an input source.
pub struct Deserializer<R> {
    read: R,
    pos: usize,
    scratch: String,
    remaining_depth: u8,
}

/// A parsed string: borrowed straight from the input when it had no escapes, else from the scratch buffer.
enum Ref<'de, 's> {
    Borrowed(&'de str),
    Copied(&'s str),
}

impl<'a> Deserializer<read::StrRead<'a>> {
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &'a str) -> Self {
        Deserializer::new(read::StrRead::new(s))
    }
}

impl<'a> Deserializer<read::SliceRead<'a>> {
    pub fn from_slice(bytes: &'a [u8]) -> Self {
        Deserializer::new(read::SliceRead::new(bytes))
    }
}

impl<'de, R: Read<'de>> Deserializer<R> {
    pub fn new(read: R) -> Self {
        Deserializer { read, pos: 0, scratch: String::new(), remaining_depth: RECURSION_LIMIT }
    }

    #[allow(clippy::should_implement_trait)]
    /// Parses one value after another, separated by whitespace.
    pub fn into_iter<T: Deserialize<'de>>(self) -> StreamDeserializer<'de, R, T> {
        StreamDeserializer { de: self, offset: 0, failed: false, output: PhantomData, lifetime: PhantomData }
    }

    /// Checks that only whitespace follows the value.
    pub fn end(&mut self) -> Result<()> {
        match self.eat_ws() {
            None => Ok(()),
            Some(_) => Err(self.error(Category::Syntax, "trailing characters")),
        }
    }

    fn input(&self) -> &'de [u8] {
        self.read.input()
    }

    fn position(&self) -> (usize, usize) {
        let before = &self.input()[..self.pos.min(self.input().len())];
        let line = 1 + before.iter().filter(|&&b| b == b'\n').count();
        let line_start = before.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
        (line, self.pos - line_start + 1)
    }

    fn error(&self, category: Category, msg: &str) -> Error {
        let (line, column) = self.position();
        Error::new(category, msg, line, column)
    }

    fn syntax(&self, msg: &str) -> Error {
        self.error(Category::Syntax, msg)
    }

    fn eof(&self, msg: &str) -> Error {
        self.error(Category::Eof, msg)
    }

    /// Gives a visitor's error, which knows no position, the place parsing reached.
    fn fix(&self, e: Error) -> Error {
        let (line, column) = self.position();
        e.at(line, column)
    }

    /// Skips whitespace and returns the next byte without consuming it.
    fn eat_ws(&mut self) -> Option<u8> {
        let input = self.input();
        while let Some(&b) = input.get(self.pos) {
            if matches!(b, b' ' | b'\n' | b'\r' | b'\t') {
                self.pos += 1;
            } else {
                return Some(b);
            }
        }
        None
    }

    fn ident(&mut self, word: &[u8]) -> Result<()> {
        for &want in word {
            match self.input().get(self.pos) {
                Some(&b) if b == want => self.pos += 1,
                Some(_) => return Err(self.syntax("expected ident")),
                None => return Err(self.eof("EOF while parsing a value")),
            }
        }
        Ok(())
    }

    fn enter(&mut self) -> Result<()> {
        if self.remaining_depth == 0 {
            return Err(self.syntax("recursion limit exceeded"));
        }
        self.remaining_depth -= 1;
        Ok(())
    }

    fn parse_number<V: Visitor<'de>>(&mut self, visitor: V) -> Result<V::Value> {
        let input = self.input();
        let start = self.pos;
        let mut pos = start;
        let digit = |p: usize| input.get(p).is_some_and(u8::is_ascii_digit);
        let neg = input.get(pos) == Some(&b'-');
        if neg {
            pos += 1;
        }
        match input.get(pos) {
            Some(b'0') => pos += 1,
            Some(b'1'..=b'9') => {
                while digit(pos) {
                    pos += 1;
                }
            }
            Some(_) => {
                self.pos = pos;
                return Err(self.syntax("invalid number"));
            }
            None => {
                self.pos = pos;
                return Err(self.eof("EOF while parsing a value"));
            }
        }
        let mut float = false;
        if input.get(pos) == Some(&b'.') {
            pos += 1;
            if !digit(pos) {
                self.pos = pos;
                return Err(self.syntax("invalid number"));
            }
            while digit(pos) {
                pos += 1;
            }
            float = true;
        }
        if matches!(input.get(pos), Some(b'e' | b'E')) {
            pos += 1;
            if matches!(input.get(pos), Some(b'+' | b'-')) {
                pos += 1;
            }
            if !digit(pos) {
                self.pos = pos;
                return Err(self.syntax("invalid number"));
            }
            while digit(pos) {
                pos += 1;
            }
            float = true;
        }
        self.pos = pos;
        // The scanned bytes are ASCII digits and signs, so this is always valid UTF-8.
        let text = std::str::from_utf8(&input[start..pos]).unwrap_or("");
        if !float {
            if neg {
                if let Ok(v) = text.parse::<i64>() {
                    return visitor.visit_i64(v);
                }
            } else if let Ok(v) = text.parse::<u64>() {
                return visitor.visit_u64(v);
            }
        }
        // Integers too large for 64 bits read as floats, like serde_json without `arbitrary_precision`.
        match text.parse::<f64>() {
            Ok(f) if f.is_finite() => visitor.visit_f64(f),
            _ => Err(self.syntax("number out of range")),
        }
    }

    fn hex4(&mut self) -> Result<u16> {
        let input = self.input();
        let Some(digits) = input.get(self.pos..self.pos + 4) else {
            self.pos = input.len();
            return Err(self.eof("EOF while parsing a string"));
        };
        let mut n = 0u16;
        for &d in digits {
            let v = match d {
                b'0'..=b'9' => d - b'0',
                b'a'..=b'f' => d - b'a' + 10,
                b'A'..=b'F' => d - b'A' + 10,
                _ => return Err(self.syntax("invalid escape")),
            };
            n = n * 16 + v as u16;
            self.pos += 1;
        }
        Ok(n)
    }

    /// Reads one escape after its backslash into the scratch buffer.
    fn parse_escape(&mut self) -> Result<()> {
        let Some(&c) = self.input().get(self.pos) else {
            return Err(self.eof("EOF while parsing a string"));
        };
        self.pos += 1;
        let ch = match c {
            b'"' => '"',
            b'\\' => '\\',
            b'/' => '/',
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => {
                let first = self.hex4()?;
                match first {
                    0xDC00..=0xDFFF => return Err(self.syntax("lone leading surrogate in hex escape")),
                    0xD800..=0xDBFF => {
                        if self.input().get(self.pos..self.pos + 2) != Some(b"\\u") {
                            return Err(self.syntax("unexpected end of hex escape"));
                        }
                        self.pos += 2;
                        let second = self.hex4()?;
                        if !(0xDC00..=0xDFFF).contains(&second) {
                            return Err(self.syntax("lone leading surrogate in hex escape"));
                        }
                        let code = 0x10000 + (((first as u32) - 0xD800) << 10) + ((second as u32) - 0xDC00);
                        char::from_u32(code).ok_or_else(|| self.syntax("invalid unicode code point"))?
                    }
                    n => char::from_u32(n as u32).ok_or_else(|| self.syntax("invalid unicode code point"))?,
                }
            }
            _ => return Err(self.syntax("invalid escape")),
        };
        self.scratch.push(ch);
        Ok(())
    }

    /// Checks one run of raw string bytes for UTF-8; runs end at ASCII bytes, so whole strings are checked piecewise.
    fn utf8(&self, bytes: &'de [u8]) -> Result<&'de str> {
        std::str::from_utf8(bytes).map_err(|_| self.syntax("invalid unicode code point"))
    }

    /// Parses a string whose opening quote was already consumed.
    fn parse_str(&mut self) -> Result<Ref<'de, '_>> {
        let input = self.input();
        self.scratch.clear();
        let mut escaped = false;
        let mut start = self.pos;
        loop {
            let mut i = skip_plain(input, self.pos);
            while i < input.len() && !matches!(input[i], b'"' | b'\\' | 0..=0x1f) {
                i += 1;
            }
            if i == input.len() {
                self.pos = i;
                return Err(self.eof("EOF while parsing a string"));
            }
            match input[i] {
                b'"' => {
                    let run = self.utf8(&input[start..i])?;
                    self.pos = i + 1;
                    if !escaped {
                        return Ok(Ref::Borrowed(run));
                    }
                    self.scratch.push_str(run);
                    return Ok(Ref::Copied(&self.scratch));
                }
                b'\\' => {
                    let run = self.utf8(&input[start..i])?;
                    self.scratch.push_str(run);
                    self.pos = i + 1;
                    self.parse_escape()?;
                    escaped = true;
                    start = self.pos;
                }
                _ => {
                    self.pos = i;
                    return Err(self.syntax("control character (\\u0000-\\u001F) found while parsing a string"));
                }
            }
        }
    }

    fn end_seq(&mut self) -> Result<()> {
        match self.eat_ws() {
            Some(b']') => {
                self.pos += 1;
                Ok(())
            }
            Some(b',') => {
                self.pos += 1;
                match self.eat_ws() {
                    Some(b']') => Err(self.syntax("trailing comma")),
                    _ => Err(self.syntax("trailing characters")),
                }
            }
            Some(_) => Err(self.syntax("trailing characters")),
            None => Err(self.eof("EOF while parsing a list")),
        }
    }

    fn end_map(&mut self) -> Result<()> {
        match self.eat_ws() {
            Some(b'}') => {
                self.pos += 1;
                Ok(())
            }
            Some(b',') => Err(self.syntax("trailing comma")),
            Some(_) => Err(self.syntax("trailing characters")),
            None => Err(self.eof("EOF while parsing an object")),
        }
    }

    fn colon(&mut self) -> Result<()> {
        match self.eat_ws() {
            Some(b':') => {
                self.pos += 1;
                Ok(())
            }
            Some(_) => Err(self.syntax("expected `:`")),
            None => Err(self.eof("EOF while parsing an object")),
        }
    }

    fn peek_value(&mut self) -> Result<u8> {
        self.eat_ws().ok_or_else(|| self.eof("EOF while parsing a value"))
    }

    fn any<V: Visitor<'de>>(&mut self, visitor: V) -> Result<V::Value> {
        match self.peek_value()? {
            b'n' => {
                self.pos += 1;
                self.ident(b"ull")?;
                visitor.visit_unit()
            }
            b't' => {
                self.pos += 1;
                self.ident(b"rue")?;
                visitor.visit_bool(true)
            }
            b'f' => {
                self.pos += 1;
                self.ident(b"alse")?;
                visitor.visit_bool(false)
            }
            b'-' | b'0'..=b'9' => self.parse_number(visitor),
            b'"' => {
                self.pos += 1;
                match self.parse_str()? {
                    Ref::Borrowed(s) => visitor.visit_borrowed_str(s),
                    Ref::Copied(s) => visitor.visit_str(s),
                }
            }
            b'[' => {
                self.enter()?;
                self.pos += 1;
                let out = visitor.visit_seq(SeqAccess { de: self, first: true });
                self.remaining_depth += 1;
                let out = out?;
                self.end_seq()?;
                Ok(out)
            }
            b'{' => {
                self.enter()?;
                self.pos += 1;
                let out = visitor.visit_map(MapAccess { de: self, first: true });
                self.remaining_depth += 1;
                let out = out?;
                self.end_map()?;
                Ok(out)
            }
            _ => Err(self.syntax("expected value")),
        }
    }
}

impl<'de, R: Read<'de>> de::Deserializer<'de> for &mut Deserializer<R> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let out = self.any(visitor);
        out.map_err(|e| self.fix(e))
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        if self.peek_value()? == b'n' {
            self.pos += 1;
            self.ident(b"ull")?;
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(self, _name: &'static str, visitor: V) -> Result<V::Value> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        if self.peek_value()? == b'"' {
            self.pos += 1;
            let out = match self.parse_str()? {
                Ref::Borrowed(s) => visitor.visit_borrowed_bytes(s.as_bytes()),
                Ref::Copied(s) => visitor.visit_bytes(s.as_bytes()),
            };
            out.map_err(|e| self.fix(e))
        } else {
            self.deserialize_any(visitor)
        }
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_bytes(visitor)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        let out = match self.peek_value()? {
            b'"' => visitor.visit_enum(UnitVariantAccess { de: &mut *self }),
            b'{' => {
                self.enter()?;
                self.pos += 1;
                let out = visitor.visit_enum(VariantAccess { de: &mut *self });
                self.remaining_depth += 1;
                let out = out?;
                match self.eat_ws() {
                    Some(b'}') => {
                        self.pos += 1;
                        Ok(out)
                    }
                    Some(_) => Err(self.syntax("expected `}`")),
                    None => Err(self.eof("EOF while parsing an object")),
                }
            }
            _ => Err(self.syntax("expected value")),
        };
        out.map_err(|e| self.fix(e))
    }
}

struct SeqAccess<'a, R> {
    de: &'a mut Deserializer<R>,
    first: bool,
}

impl<'de, R: Read<'de>> de::SeqAccess<'de> for SeqAccess<'_, R> {
    type Error = Error;
    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>> {
        match self.de.eat_ws() {
            Some(b']') => return Ok(None),
            Some(b',') if !self.first => {
                self.de.pos += 1;
                match self.de.eat_ws() {
                    Some(b']') => return Err(self.de.syntax("trailing comma")),
                    None => return Err(self.de.eof("EOF while parsing a list")),
                    Some(_) => {}
                }
            }
            Some(_) if self.first => self.first = false,
            Some(_) => return Err(self.de.syntax("expected `,` or `]`")),
            None => return Err(self.de.eof("EOF while parsing a list")),
        }
        seed.deserialize(&mut *self.de).map(Some)
    }
}

struct MapAccess<'a, R> {
    de: &'a mut Deserializer<R>,
    first: bool,
}

impl<'de, R: Read<'de>> de::MapAccess<'de> for MapAccess<'_, R> {
    type Error = Error;
    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>> {
        match self.de.eat_ws() {
            Some(b'}') => return Ok(None),
            Some(b',') if !self.first => {
                self.de.pos += 1;
                match self.de.eat_ws() {
                    Some(b'}') => return Err(self.de.syntax("trailing comma")),
                    None => return Err(self.de.eof("EOF while parsing an object")),
                    Some(_) => {}
                }
            }
            Some(_) if self.first => self.first = false,
            Some(_) => return Err(self.de.syntax("expected `,` or `}`")),
            None => return Err(self.de.eof("EOF while parsing an object")),
        }
        if self.de.eat_ws() != Some(b'"') {
            return Err(self.de.syntax("key must be a string"));
        }
        seed.deserialize(MapKey { de: &mut *self.de }).map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value> {
        self.de.colon()?;
        seed.deserialize(&mut *self.de)
    }
}

/// An object key. Number and boolean hints parse the key's text, so `{"1": ..}` reads into `HashMap<u32, _>`.
struct MapKey<'a, R> {
    de: &'a mut Deserializer<R>,
}

macro_rules! parse_key {
    ($($m:ident => $visit:ident),*) => {$(
        fn $m<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
            self.de.pos += 1;
            let parsed = match self.de.parse_str()? {
                Ref::Borrowed(s) => s.parse().map_err(|_| s.to_owned()),
                Ref::Copied(s) => s.parse().map_err(|_| s.to_owned()),
            };
            let out = match parsed {
                Ok(v) => visitor.$visit(v),
                Err(text) => Err(de::Error::invalid_value(Unexpected::Str(&text), &visitor)),
            };
            out.map_err(|e| self.de.fix(e))
        }
    )*};
}

impl<'de, R: Read<'de>> de::Deserializer<'de> for MapKey<'_, R> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.de.pos += 1;
        let out = match self.de.parse_str()? {
            Ref::Borrowed(s) => visitor.visit_borrowed_str(s),
            Ref::Copied(s) => visitor.visit_str(s),
        };
        out.map_err(|e| self.de.fix(e))
    }

    parse_key!(deserialize_bool => visit_bool, deserialize_i8 => visit_i8, deserialize_i16 => visit_i16,
        deserialize_i32 => visit_i32, deserialize_i64 => visit_i64, deserialize_u8 => visit_u8,
        deserialize_u16 => visit_u16, deserialize_u32 => visit_u32, deserialize_u64 => visit_u64,
        deserialize_f32 => visit_f32, deserialize_f64 => visit_f64);

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_some(self)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(self, _name: &'static str, visitor: V) -> Result<V::Value> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        visitor.visit_enum(UnitVariantAccess { de: self.de })
    }
}

/// An enum written as a bare string: a unit variant.
struct UnitVariantAccess<'a, R> {
    de: &'a mut Deserializer<R>,
}

impl<'de, R: Read<'de>> de::EnumAccess<'de> for UnitVariantAccess<'_, R> {
    type Error = Error;
    type Variant = Self;
    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Self)> {
        let v = seed.deserialize(&mut *self.de)?;
        Ok((v, self))
    }
}

impl<'de, R: Read<'de>> de::VariantAccess<'de> for UnitVariantAccess<'_, R> {
    type Error = Error;
    fn unit_variant(self) -> Result<()> {
        Ok(())
    }
    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, _seed: T) -> Result<T::Value> {
        Err(de::Error::invalid_type(Unexpected::UnitVariant, &"newtype variant"))
    }
    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, _visitor: V) -> Result<V::Value> {
        Err(de::Error::invalid_type(Unexpected::UnitVariant, &"tuple variant"))
    }
    fn struct_variant<V: Visitor<'de>>(self, _fields: &'static [&'static str], _visitor: V) -> Result<V::Value> {
        Err(de::Error::invalid_type(Unexpected::UnitVariant, &"struct variant"))
    }
}

/// An enum written as `{"Variant": value}`.
struct VariantAccess<'a, R> {
    de: &'a mut Deserializer<R>,
}

impl<'de, R: Read<'de>> de::EnumAccess<'de> for VariantAccess<'_, R> {
    type Error = Error;
    type Variant = Self;
    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Self)> {
        if self.de.eat_ws() != Some(b'"') {
            return Err(self.de.syntax("key must be a string"));
        }
        let v = seed.deserialize(&mut *self.de)?;
        self.de.colon()?;
        Ok((v, self))
    }
}

impl<'de, R: Read<'de>> de::VariantAccess<'de> for VariantAccess<'_, R> {
    type Error = Error;
    fn unit_variant(self) -> Result<()> {
        <()>::deserialize(self.de)
    }
    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value> {
        seed.deserialize(self.de)
    }
    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value> {
        de::Deserializer::deserialize_seq(self.de, visitor)
    }
    fn struct_variant<V: Visitor<'de>>(self, _fields: &'static [&'static str], visitor: V) -> Result<V::Value> {
        de::Deserializer::deserialize_map(self.de, visitor)
    }
}

/// Several JSON values one after another, such as JSON Lines.
pub struct StreamDeserializer<'de, R, T> {
    de: Deserializer<R>,
    offset: usize,
    failed: bool,
    output: PhantomData<T>,
    lifetime: PhantomData<&'de ()>,
}

impl<'de, R: Read<'de>, T: Deserialize<'de>> StreamDeserializer<'de, R, T> {
    pub fn new(read: R) -> Self {
        Deserializer::new(read).into_iter()
    }

    /// Bytes consumed so far: right after the last value parsed, before any whitespace that follows it.
    pub fn byte_offset(&self) -> usize {
        self.offset
    }
}

impl<'de, R: Read<'de>, T: Deserialize<'de>> Iterator for StreamDeserializer<'de, R, T> {
    type Item = Result<T>;
    fn next(&mut self) -> Option<Result<T>> {
        if self.failed {
            return None;
        }
        match self.de.eat_ws() {
            None => {
                self.offset = self.de.pos;
                None
            }
            Some(_) => {
                self.offset = self.de.pos;
                match T::deserialize(&mut self.de) {
                    Ok(v) => {
                        self.offset = self.de.pos;
                        Some(Ok(v))
                    }
                    Err(e) => {
                        self.failed = true;
                        Some(Err(self.de.fix(e)))
                    }
                }
            }
        }
    }
}

fn from_trait<'de, R: Read<'de>, T: Deserialize<'de>>(read: R) -> Result<T> {
    let mut de = Deserializer::new(read);
    let value = T::deserialize(&mut de).map_err(|e| de.fix(e))?;
    de.end()?;
    Ok(value)
}

/// Skips whole words that hold no quote, backslash or control byte; returns where a byte-wise scan must continue.
pub(crate) fn skip_plain(input: &[u8], mut at: usize) -> usize {
    const ONES: u64 = u64::MAX / 255;
    let zero = |v: u64| v.wrapping_sub(ONES) & !v;
    while let Some(word) = input.get(at..at + 8) {
        let v = u64::from_le_bytes(word.try_into().expect("eight bytes"));
        let control = v.wrapping_sub(ONES * 0x20) & !v;
        let hit = (zero(v ^ ONES * u64::from(b'"')) | zero(v ^ ONES * u64::from(b'\\')) | control) & (ONES * 0x80);
        if hit != 0 {
            return at + hit.trailing_zeros() as usize / 8;
        }
        at += 8;
    }
    at
}

pub fn from_str<'a, T: Deserialize<'a>>(s: &'a str) -> Result<T> {
    from_trait(read::StrRead::new(s))
}

pub fn from_slice<'a, T: Deserialize<'a>>(v: &'a [u8]) -> Result<T> {
    from_trait(read::SliceRead::new(v))
}

/// Current limit: reads the whole input into memory before parsing, stream it if huge inputs ever come through a reader.
pub fn from_reader<R: io::Read, T: DeserializeOwned>(mut rdr: R) -> Result<T> {
    let mut buf = Vec::new();
    rdr.read_to_end(&mut buf).map_err(Error::io)?;
    from_slice(&buf)
}
