//! The PDF object model: Object, Dictionary (ordered), Stream and object ids.

use crate::{Error, Result};
use std::fmt;

pub type ObjectId = (u32, u16);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum StringFormat {
    #[default]
    Literal,
    Hexadecimal,
}

#[derive(Clone, PartialEq, Default)]
pub enum Object {
    #[default]
    Null,
    Boolean(bool),
    Integer(i64),
    Real(f32),
    Name(Vec<u8>),
    String(Vec<u8>, StringFormat),
    Array(Vec<Object>),
    Dictionary(Dictionary),
    Stream(Stream),
    Reference(ObjectId),
}

impl Object {
    pub fn string_literal<S: Into<Vec<u8>>>(s: S) -> Object {
        Object::String(s.into(), StringFormat::Literal)
    }

    pub fn type_name(&self) -> Result<&[u8]> {
        match self {
            Object::Dictionary(d) => d.type_name(),
            Object::Stream(s) => s.dict.type_name(),
            _ => Err(self.wrong("a dictionary")),
        }
    }

    pub fn enum_variant(&self) -> &'static str {
        match self {
            Object::Null => "Null",
            Object::Boolean(_) => "Boolean",
            Object::Integer(_) => "Integer",
            Object::Real(_) => "Real",
            Object::Name(_) => "Name",
            Object::String(..) => "String",
            Object::Array(_) => "Array",
            Object::Dictionary(_) => "Dictionary",
            Object::Stream(_) => "Stream",
            Object::Reference(_) => "Reference",
        }
    }

    fn wrong(&self, expected: &'static str) -> Error {
        Error::Type { expected, found: self.enum_variant() }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Object::Null)
    }

    pub fn as_bool(&self) -> Result<bool> {
        match self {
            Object::Boolean(b) => Ok(*b),
            _ => Err(self.wrong("Boolean")),
        }
    }

    pub fn as_i64(&self) -> Result<i64> {
        match self {
            Object::Integer(i) => Ok(*i),
            _ => Err(self.wrong("Integer")),
        }
    }

    pub fn as_f32(&self) -> Result<f32> {
        match self {
            Object::Real(r) => Ok(*r),
            _ => Err(self.wrong("Real")),
        }
    }

    /// Integer or real as a float.
    pub fn as_float(&self) -> Result<f32> {
        match self {
            Object::Integer(i) => Ok(*i as f32),
            Object::Real(r) => Ok(*r),
            _ => Err(self.wrong("a number")),
        }
    }

    pub fn as_name(&self) -> Result<&[u8]> {
        match self {
            Object::Name(n) => Ok(n),
            _ => Err(self.wrong("Name")),
        }
    }

    pub fn as_name_str(&self) -> Result<&str> {
        std::str::from_utf8(self.as_name()?).map_err(|_| Error::Invalid("a name is not UTF-8".into()))
    }

    pub fn as_str(&self) -> Result<&[u8]> {
        match self {
            Object::String(s, _) => Ok(s),
            _ => Err(self.wrong("String")),
        }
    }

    pub fn as_str_mut(&mut self) -> Result<&mut Vec<u8>> {
        match self {
            Object::String(s, _) => Ok(s),
            other => Err(other.wrong("String")),
        }
    }

    pub fn as_reference(&self) -> Result<ObjectId> {
        match self {
            Object::Reference(id) => Ok(*id),
            _ => Err(self.wrong("Reference")),
        }
    }

    pub fn as_array(&self) -> Result<&Vec<Object>> {
        match self {
            Object::Array(a) => Ok(a),
            _ => Err(self.wrong("Array")),
        }
    }

    pub fn as_array_mut(&mut self) -> Result<&mut Vec<Object>> {
        match self {
            Object::Array(a) => Ok(a),
            other => Err(other.wrong("Array")),
        }
    }

    pub fn as_dict(&self) -> Result<&Dictionary> {
        match self {
            Object::Dictionary(d) => Ok(d),
            Object::Stream(s) => Ok(&s.dict),
            _ => Err(self.wrong("Dictionary")),
        }
    }

    pub fn as_dict_mut(&mut self) -> Result<&mut Dictionary> {
        match self {
            Object::Dictionary(d) => Ok(d),
            Object::Stream(s) => Ok(&mut s.dict),
            other => Err(other.wrong("Dictionary")),
        }
    }

    pub fn as_stream(&self) -> Result<&Stream> {
        match self {
            Object::Stream(s) => Ok(s),
            _ => Err(self.wrong("Stream")),
        }
    }

    pub fn as_stream_mut(&mut self) -> Result<&mut Stream> {
        match self {
            Object::Stream(s) => Ok(s),
            other => Err(other.wrong("Stream")),
        }
    }
}

impl fmt::Debug for Object {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Object::Null => f.write_str("null"),
            Object::Boolean(b) => write!(f, "{b}"),
            Object::Integer(i) => write!(f, "{i}"),
            Object::Real(r) => write!(f, "{r}"),
            Object::Name(n) => write!(f, "/{}", String::from_utf8_lossy(n)),
            Object::String(s, _) => write!(f, "({})", String::from_utf8_lossy(s)),
            Object::Array(a) => f.debug_list().entries(a).finish(),
            Object::Dictionary(d) => d.fmt(f),
            Object::Stream(s) => write!(f, "{:?} stream({} bytes)", s.dict, s.content.len()),
            Object::Reference((id, g)) => write!(f, "{id} {g} R"),
        }
    }
}

macro_rules! from_int {
    ($($t:ty),*) => {$(
        impl From<$t> for Object {
            fn from(v: $t) -> Object {
                Object::Integer(v as i64)
            }
        }
    )*};
}

from_int!(i8, i16, i32, i64, u8, u16, u32, u64, usize, isize);

impl From<bool> for Object {
    fn from(v: bool) -> Object {
        Object::Boolean(v)
    }
}

impl From<f32> for Object {
    fn from(v: f32) -> Object {
        Object::Real(v)
    }
}

impl From<f64> for Object {
    fn from(v: f64) -> Object {
        Object::Real(v as f32)
    }
}

/// A `&str` becomes a name, as in lopdf.
impl From<&str> for Object {
    fn from(v: &str) -> Object {
        Object::Name(v.as_bytes().to_vec())
    }
}

impl From<String> for Object {
    fn from(v: String) -> Object {
        Object::Name(v.into_bytes())
    }
}

impl From<Vec<Object>> for Object {
    fn from(v: Vec<Object>) -> Object {
        Object::Array(v)
    }
}

impl From<Dictionary> for Object {
    fn from(v: Dictionary) -> Object {
        Object::Dictionary(v)
    }
}

impl From<Stream> for Object {
    fn from(v: Stream) -> Object {
        Object::Stream(v)
    }
}

impl From<ObjectId> for Object {
    fn from(v: ObjectId) -> Object {
        Object::Reference(v)
    }
}

/// A dictionary that keeps its keys in insertion order, as written files do.
#[derive(Clone, PartialEq, Default)]
pub struct Dictionary {
    entries: Vec<(Vec<u8>, Object)>,
}

impl Dictionary {
    pub fn new() -> Dictionary {
        Dictionary::default()
    }

    pub fn has(&self, key: &[u8]) -> bool {
        self.entries.iter().any(|(k, _)| k == key)
    }

    pub fn get(&self, key: &[u8]) -> Result<&Object> {
        self.entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
            .ok_or_else(|| Error::DictKey(String::from_utf8_lossy(key).into_owned()))
    }

    pub fn get_mut(&mut self, key: &[u8]) -> Result<&mut Object> {
        self.entries
            .iter_mut()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
            .ok_or_else(|| Error::DictKey(String::from_utf8_lossy(key).into_owned()))
    }

    /// Looks a key up after resolving a reference stored under it.
    pub fn get_deref<'a>(&'a self, key: &[u8], doc: &'a crate::Document) -> Result<&'a Object> {
        match self.get(key)? {
            Object::Reference(id) => doc.get_object(*id),
            other => Ok(other),
        }
    }

    pub fn set<K: Into<Vec<u8>>, V: Into<Object>>(&mut self, key: K, value: V) {
        let key = key.into();
        let value = value.into();
        match self.entries.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = value,
            None => self.entries.push((key, value)),
        }
    }

    pub fn remove(&mut self, key: &[u8]) -> Option<Object> {
        let i = self.entries.iter().position(|(k, _)| k == key)?;
        Some(self.entries.remove(i).1)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Vec<u8>, &Object)> {
        self.entries.iter().map(|(k, v)| (k, v))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&Vec<u8>, &mut Object)> {
        self.entries.iter_mut().map(|(k, v)| (&*k, v))
    }

    pub fn type_name(&self) -> Result<&[u8]> {
        self.get(b"Type").and_then(Object::as_name)
    }

    pub fn type_is(&self, name: &[u8]) -> bool {
        self.type_name().is_ok_and(|t| t == name)
    }

    pub fn extend(&mut self, other: &Dictionary) {
        for (k, v) in other.iter() {
            self.set(k.clone(), v.clone());
        }
    }
}

impl fmt::Debug for Dictionary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<<")?;
        for (k, v) in &self.entries {
            write!(f, " /{} {v:?}", String::from_utf8_lossy(k))?;
        }
        f.write_str(" >>")
    }
}

impl IntoIterator for Dictionary {
    type Item = (Vec<u8>, Object);
    type IntoIter = std::vec::IntoIter<(Vec<u8>, Object)>;
    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter()
    }
}

impl<K: Into<Vec<u8>>> FromIterator<(K, Object)> for Dictionary {
    fn from_iter<I: IntoIterator<Item = (K, Object)>>(iter: I) -> Self {
        let mut d = Dictionary::new();
        for (k, v) in iter {
            d.set(k, v);
        }
        d
    }
}

// Builds a dictionary: `dictionary! { "Type" => "Page", "Count" => 3 }`.
#[macro_export]
macro_rules! dictionary {
    () => { $crate::Dictionary::new() };
    ($($key:expr => $value:expr),+ $(,)?) => {{
        let mut dict = $crate::Dictionary::new();
        $( dict.set($key, $value); )+
        dict
    }};
}

/// A stream: a dictionary and its (possibly encoded) bytes.
#[derive(Clone, PartialEq, Default)]
pub struct Stream {
    pub dict: Dictionary,
    pub content: Vec<u8>,
    /// Whether `compress` may encode this stream.
    pub allows_compression: bool,
    /// Where the content starts in the source file, when its length was not known while parsing.
    pub start_position: Option<usize>,
}

impl fmt::Debug for Stream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} stream({} bytes)", self.dict, self.content.len())
    }
}

impl Stream {
    pub fn new(mut dict: Dictionary, content: Vec<u8>) -> Stream {
        dict.set("Length", content.len() as i64);
        Stream { dict, content, allows_compression: true, start_position: None }
    }

    pub fn with_compression(mut self, allows: bool) -> Stream {
        self.allows_compression = allows;
        self
    }

    pub fn set_content(&mut self, content: Vec<u8>) {
        self.content = content;
        self.dict.set("Length", self.content.len() as i64);
    }

    pub fn set_plain_content(&mut self, content: Vec<u8>) {
        self.dict.remove(b"DecodeParms");
        self.dict.remove(b"Filter");
        self.set_content(content);
    }

    /// The names of the stream's filters, in decoding order.
    pub fn filters(&self) -> Result<Vec<&[u8]>> {
        match self.dict.get(b"Filter") {
            Ok(Object::Name(n)) => Ok(vec![n.as_slice()]),
            Ok(Object::Array(a)) => a.iter().map(Object::as_name).collect(),
            Ok(other) => Err(Error::Type { expected: "Name or Array", found: other.enum_variant() }),
            Err(_) => Ok(Vec::new()),
        }
    }

    /// The content with every supported filter undone.
    pub fn decompressed_content(&self) -> Result<Vec<u8>> {
        crate::filters::decode_stream(self, usize::MAX)
    }

    /// Undoes the filters in place.
    pub fn decompress(&mut self) -> Result<()> {
        let plain = self.decompressed_content()?;
        self.set_plain_content(plain);
        Ok(())
    }

    /// Flate-encodes an unfiltered stream when that makes it smaller.
    pub fn compress(&mut self) -> Result<()> {
        if !self.allows_compression || self.dict.has(b"Filter") || self.content.len() < 32 {
            return Ok(());
        }
        let packed = crate::filters::zlib_encode(&self.content);
        if packed.len() < self.content.len() {
            self.dict.set("Filter", "FlateDecode");
            self.set_content(packed);
        }
        Ok(())
    }
}
