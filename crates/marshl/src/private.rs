//! Support code for the derive macros: `Content`, a buffered copy of any self-describing value, with a serializer that
//! builds it and a deserializer that reads it back. Buffering is what makes internally tagged enums, `flatten` and
//! field matching by name straightforward.

use crate::de::{
    self, Deserialize, DeserializeSeed, Deserializer, EnumAccess, MapAccess, SeqAccess, Unexpected, VariantAccess,
    Visitor,
};
use crate::ser::{self, Serialize, SerializeMap, Serializer};
use std::fmt;
use std::marker::PhantomData;

pub use std::{clone::Clone, default::Default, option::Option, result::Result, string::String, vec::Vec};

#[derive(Debug, Clone, PartialEq)]
pub enum Content<'de> {
    Bool(bool),
    U64(u64),
    I64(i64),
    F64(f64),
    Char(char),
    String(String),
    Str(&'de str),
    ByteBuf(Vec<u8>),
    Bytes(&'de [u8]),
    None,
    Some(Box<Content<'de>>),
    Unit,
    Newtype(Box<Content<'de>>),
    Seq(Vec<Content<'de>>),
    Map(Vec<(Content<'de>, Content<'de>)>),
}

impl Content<'_> {
    fn unexpected(&self) -> Unexpected<'_> {
        match self {
            Content::Bool(b) => Unexpected::Bool(*b),
            Content::U64(n) => Unexpected::Unsigned(*n),
            Content::I64(n) => Unexpected::Signed(*n),
            Content::F64(n) => Unexpected::Float(*n),
            Content::Char(c) => Unexpected::Char(*c),
            Content::String(s) => Unexpected::Str(s),
            Content::Str(s) => Unexpected::Str(s),
            Content::ByteBuf(b) => Unexpected::Bytes(b),
            Content::Bytes(b) => Unexpected::Bytes(b),
            Content::None | Content::Some(_) => Unexpected::Option,
            Content::Unit => Unexpected::Unit,
            Content::Newtype(_) => Unexpected::NewtypeStruct,
            Content::Seq(_) => Unexpected::Seq,
            Content::Map(_) => Unexpected::Map,
        }
    }

    /// The text of a map key or enum tag.
    pub fn as_key(&self) -> Option<String> {
        Some(match self {
            Content::String(s) => s.clone(),
            Content::Str(s) => s.to_string(),
            Content::Char(c) => c.to_string(),
            Content::U64(n) => n.to_string(),
            Content::I64(n) => n.to_string(),
            Content::Bool(b) => b.to_string(),
            Content::ByteBuf(b) => String::from_utf8(b.clone()).ok()?,
            Content::Bytes(b) => String::from_utf8(b.to_vec()).ok()?,
            Content::Newtype(inner) => return inner.as_key(),
            _ => return None,
        })
    }
}

struct ContentVisitor;

impl<'de> Visitor<'de> for ContentVisitor {
    type Value = Content<'de>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any value")
    }
    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Content<'de>, E> {
        Ok(Content::Bool(v))
    }
    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Content<'de>, E> {
        Ok(Content::I64(v))
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Content<'de>, E> {
        Ok(Content::U64(v))
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Content<'de>, E> {
        Ok(Content::F64(v))
    }
    fn visit_char<E: de::Error>(self, v: char) -> Result<Content<'de>, E> {
        Ok(Content::Char(v))
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<Content<'de>, E> {
        Ok(Content::String(v.to_string()))
    }
    fn visit_borrowed_str<E: de::Error>(self, v: &'de str) -> Result<Content<'de>, E> {
        Ok(Content::Str(v))
    }
    fn visit_string<E: de::Error>(self, v: String) -> Result<Content<'de>, E> {
        Ok(Content::String(v))
    }
    fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<Content<'de>, E> {
        Ok(Content::ByteBuf(v.to_vec()))
    }
    fn visit_borrowed_bytes<E: de::Error>(self, v: &'de [u8]) -> Result<Content<'de>, E> {
        Ok(Content::Bytes(v))
    }
    fn visit_byte_buf<E: de::Error>(self, v: Vec<u8>) -> Result<Content<'de>, E> {
        Ok(Content::ByteBuf(v))
    }
    fn visit_none<E: de::Error>(self) -> Result<Content<'de>, E> {
        Ok(Content::None)
    }
    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Content<'de>, D::Error> {
        Content::deserialize(d).map(|c| Content::Some(Box::new(c)))
    }
    fn visit_unit<E: de::Error>(self) -> Result<Content<'de>, E> {
        Ok(Content::Unit)
    }
    fn visit_newtype_struct<D: Deserializer<'de>>(self, d: D) -> Result<Content<'de>, D::Error> {
        Content::deserialize(d).map(|c| Content::Newtype(Box::new(c)))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Content<'de>, A::Error> {
        let mut v = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(4096));
        while let Some(c) = seq.next_element()? {
            v.push(c);
        }
        Ok(Content::Seq(v))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Content<'de>, A::Error> {
        let mut v = Vec::with_capacity(map.size_hint().unwrap_or(0).min(4096));
        while let Some(kv) = map.next_entry()? {
            v.push(kv);
        }
        Ok(Content::Map(v))
    }
    fn visit_enum<A: EnumAccess<'de>>(self, data: A) -> Result<Content<'de>, A::Error> {
        // A format's native enum (a YAML tag, say) becomes `{variant: value}`, as JSON spells it.
        let (tag, variant) = data.variant::<Content<'de>>()?;
        let value = variant.newtype_variant::<Content<'de>>()?;
        Ok(Content::Map(vec![(tag, value)]))
    }
}

impl<'de> Deserialize<'de> for Content<'de> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(ContentVisitor)
    }
}

impl Serialize for Content<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Content::Bool(b) => s.serialize_bool(*b),
            Content::U64(n) => s.serialize_u64(*n),
            Content::I64(n) => s.serialize_i64(*n),
            Content::F64(n) => s.serialize_f64(*n),
            Content::Char(c) => s.serialize_char(*c),
            Content::String(v) => s.serialize_str(v),
            Content::Str(v) => s.serialize_str(v),
            Content::ByteBuf(b) => s.serialize_bytes(b),
            Content::Bytes(b) => s.serialize_bytes(b),
            Content::None => s.serialize_none(),
            Content::Some(c) => s.serialize_some(&**c),
            Content::Unit => s.serialize_unit(),
            Content::Newtype(c) => c.serialize(s),
            Content::Seq(v) => s.collect_seq(v),
            Content::Map(v) => {
                let mut m = s.serialize_map(Some(v.len()))?;
                for (k, v) in v {
                    m.serialize_entry(k, v)?;
                }
                m.end()
            }
        }
    }
}

/// ---- reading Content back ----
pub struct ContentDeserializer<'de, E> {
    content: Content<'de>,
    marker: PhantomData<E>,
}

impl<'de, E> ContentDeserializer<'de, E> {
    pub fn new(content: Content<'de>) -> Self {
        ContentDeserializer { content, marker: PhantomData }
    }
}

pub fn from_content<'de, T: de::Deserialize<'de>, E: de::Error>(c: Content<'de>) -> Result<T, E> {
    T::deserialize(ContentDeserializer::<E>::new(c))
}

struct SeqReader<'de, E> {
    items: std::vec::IntoIter<Content<'de>>,
    marker: PhantomData<E>,
}

impl<'de, E: de::Error> SeqAccess<'de> for SeqReader<'de, E> {
    type Error = E;
    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>, E> {
        match self.items.next() {
            Some(c) => seed.deserialize(ContentDeserializer::new(c)).map(Some),
            None => Ok(None),
        }
    }
    fn size_hint(&self) -> Option<usize> {
        Some(self.items.len())
    }
}

struct MapReader<'de, E> {
    entries: std::vec::IntoIter<(Content<'de>, Content<'de>)>,
    value: Option<Content<'de>>,
    marker: PhantomData<E>,
}

impl<'de, E: de::Error> MapAccess<'de> for MapReader<'de, E> {
    type Error = E;
    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, E> {
        match self.entries.next() {
            Some((k, v)) => {
                self.value = Some(v);
                seed.deserialize(ContentDeserializer::new(k)).map(Some)
            }
            None => Ok(None),
        }
    }
    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, E> {
        let v = self.value.take().ok_or_else(|| E::custom("value is missing"))?;
        seed.deserialize(ContentDeserializer::new(v))
    }
    fn size_hint(&self) -> Option<usize> {
        Some(self.entries.len())
    }
}

struct EnumReader<'de, E> {
    tag: Content<'de>,
    value: Option<Content<'de>>,
    marker: PhantomData<E>,
}

impl<'de, E: de::Error> EnumAccess<'de> for EnumReader<'de, E> {
    type Error = E;
    type Variant = VariantReader<'de, E>;
    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, VariantReader<'de, E>), E> {
        let v = seed.deserialize(ContentDeserializer::new(self.tag))?;
        Ok((v, VariantReader { value: self.value, marker: PhantomData }))
    }
}

pub struct VariantReader<'de, E> {
    value: Option<Content<'de>>,
    marker: PhantomData<E>,
}

impl<'de, E: de::Error> VariantAccess<'de> for VariantReader<'de, E> {
    type Error = E;
    fn unit_variant(self) -> Result<(), E> {
        match self.value {
            None | Some(Content::Unit) => Ok(()),
            Some(other) => Err(E::invalid_type(other.unexpected(), &"unit variant")),
        }
    }
    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, E> {
        match self.value {
            Some(c) => seed.deserialize(ContentDeserializer::new(c)),
            None => Err(E::invalid_type(Unexpected::UnitVariant, &"newtype variant")),
        }
    }
    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value, E> {
        match self.value {
            Some(Content::Seq(items)) => visitor.visit_seq(SeqReader { items: items.into_iter(), marker: PhantomData }),
            Some(other) => Err(E::invalid_type(other.unexpected(), &"tuple variant")),
            None => Err(E::invalid_type(Unexpected::UnitVariant, &"tuple variant")),
        }
    }
    fn struct_variant<V: Visitor<'de>>(self, _fields: &'static [&'static str], visitor: V) -> Result<V::Value, E> {
        match self.value {
            Some(Content::Map(entries)) => {
                visitor.visit_map(MapReader { entries: entries.into_iter(), value: None, marker: PhantomData })
            }
            Some(Content::Seq(items)) => visitor.visit_seq(SeqReader { items: items.into_iter(), marker: PhantomData }),
            Some(other) => Err(E::invalid_type(other.unexpected(), &"struct variant")),
            None => Err(E::invalid_type(Unexpected::UnitVariant, &"struct variant")),
        }
    }
}

impl<'de, E: de::Error> Deserializer<'de> for ContentDeserializer<'de, E> {
    type Error = E;
    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, E> {
        match self.content {
            Content::Bool(b) => visitor.visit_bool(b),
            Content::U64(n) => visitor.visit_u64(n),
            Content::I64(n) => visitor.visit_i64(n),
            Content::F64(n) => visitor.visit_f64(n),
            Content::Char(c) => visitor.visit_char(c),
            Content::String(s) => visitor.visit_string(s),
            Content::Str(s) => visitor.visit_borrowed_str(s),
            Content::ByteBuf(b) => visitor.visit_byte_buf(b),
            Content::Bytes(b) => visitor.visit_borrowed_bytes(b),
            Content::None => visitor.visit_none(),
            Content::Some(c) => visitor.visit_some(ContentDeserializer::new(*c)),
            Content::Unit => visitor.visit_unit(),
            Content::Newtype(c) => visitor.visit_newtype_struct(ContentDeserializer::new(*c)),
            Content::Seq(items) => visitor.visit_seq(SeqReader { items: items.into_iter(), marker: PhantomData }),
            Content::Map(entries) => {
                visitor.visit_map(MapReader { entries: entries.into_iter(), value: None, marker: PhantomData })
            }
        }
    }
    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, E> {
        match self.content {
            Content::None | Content::Unit => visitor.visit_none(),
            Content::Some(c) => visitor.visit_some(ContentDeserializer::new(*c)),
            other => visitor.visit_some(ContentDeserializer::new(other)),
        }
    }
    fn deserialize_newtype_struct<V: Visitor<'de>>(self, _name: &'static str, visitor: V) -> Result<V::Value, E> {
        match self.content {
            Content::Newtype(c) => visitor.visit_newtype_struct(ContentDeserializer::new(*c)),
            other => visitor.visit_newtype_struct(ContentDeserializer::new(other)),
        }
    }
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, E> {
        match self.content {
            Content::Map(mut entries) if entries.len() == 1 => {
                let (tag, value) = entries.pop().expect("one entry");
                visitor.visit_enum(EnumReader { tag, value: Some(value), marker: PhantomData })
            }
            tag @ (Content::String(_) | Content::Str(_)) => {
                visitor.visit_enum(EnumReader { tag, value: None, marker: PhantomData })
            }
            other => Err(E::invalid_type(other.unexpected(), &"string or map")),
        }
    }
    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, E> {
        match self.content {
            Content::Unit | Content::None => visitor.visit_unit(),
            other => ContentDeserializer::new(other).deserialize_any(visitor),
        }
    }
    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, E> {
        visitor.visit_unit()
    }
}

impl<'de, E: de::Error> de::IntoDeserializer<'de, E> for ContentDeserializer<'de, E> {
    type Deserializer = Self;
    fn into_deserializer(self) -> Self {
        self
    }
}

/// ---- helpers the derive output calls ----
/// A struct's entries by field name, from a map or (in field order) a sequence.
pub fn struct_entries<'de, E: de::Error>(
    c: Content<'de>,
    fields: &'static [&'static str],
) -> Result<Vec<(String, Content<'de>)>, E> {
    match c {
        Content::Map(entries) => {
            let mut out = Vec::with_capacity(entries.len());
            for (k, v) in entries {
                let key = k.as_key().ok_or_else(|| E::invalid_type(k.unexpected(), &"a field name"))?;
                out.push((key, v));
            }
            Ok(out)
        }
        Content::Seq(items) => {
            if items.len() > fields.len() {
                return Err(E::invalid_length(items.len(), &"fewer elements in sequence"));
            }
            Ok(fields.iter().map(|f| f.to_string()).zip(items).collect())
        }
        Content::Newtype(inner) | Content::Some(inner) => struct_entries(*inner, fields),
        other => Err(E::invalid_type(other.unexpected(), &"a struct")),
    }
}

/// The elements of a tuple-like value.
pub fn seq_items<'de, E: de::Error>(c: Content<'de>, len: usize) -> Result<std::vec::IntoIter<Content<'de>>, E> {
    match c {
        Content::Seq(items) if items.len() == len => Ok(items.into_iter()),
        Content::Seq(items) => Err(E::invalid_length(items.len(), &format!("a tuple of size {len}").as_str())),
        other => Err(E::invalid_type(other.unexpected(), &"a sequence")),
    }
}

pub fn next_item<'de, E: de::Error>(items: &mut std::vec::IntoIter<Content<'de>>) -> Result<Content<'de>, E> {
    items.next().ok_or_else(|| E::custom("too few elements"))
}

/// An externally tagged enum's variant name and value: `"Name"` or `{"Name": value}`.
pub fn enum_parts<'de, E: de::Error>(c: Content<'de>) -> Result<(String, Option<Content<'de>>), E> {
    match c {
        Content::Map(mut entries) if entries.len() == 1 => {
            let (k, v) = entries.pop().expect("one entry");
            let key = k.as_key().ok_or_else(|| E::invalid_type(k.unexpected(), &"a variant name"))?;
            Ok((key, Some(v)))
        }
        Content::Newtype(inner) => enum_parts(*inner),
        other => match other.as_key() {
            Some(k) => Ok((k, None)),
            None => Err(E::invalid_type(other.unexpected(), &"a string or a map with one entry")),
        },
    }
}

pub fn need_value<'de, E: de::Error>(v: Option<Content<'de>>) -> Result<Content<'de>, E> {
    v.ok_or_else(|| E::invalid_type(Unexpected::UnitVariant, &"a variant with data"))
}

/// Removes and returns the entry named `key`.
pub fn take_entry<'de>(entries: &mut Vec<(String, Content<'de>)>, key: &str) -> Option<Content<'de>> {
    let i = entries.iter().position(|(k, _)| k == key)?;
    Some(entries.remove(i).1)
}

pub fn entries_content(entries: Vec<(String, Content<'_>)>) -> Content<'_> {
    Content::Map(entries.into_iter().map(|(k, v)| (Content::String(k), v)).collect())
}

struct MissingField<E>(&'static str, PhantomData<E>);

impl<'de, E: de::Error> Deserializer<'de> for MissingField<E> {
    type Error = E;
    fn deserialize_any<V: Visitor<'de>>(self, _visitor: V) -> Result<V::Value, E> {
        Err(E::missing_field(self.0))
    }
    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, E> {
        visitor.visit_none()
    }
}

/// A field that is absent: `Option` fields become `None`, anything else is an error.
pub fn missing_field<'de, T: de::Deserialize<'de>, E: de::Error>(name: &'static str) -> Result<T, E> {
    T::deserialize(MissingField(name, PhantomData))
}

/// ---- building Content ----
pub struct ContentSerializer<E>(PhantomData<E>);

pub fn to_content<T: ?Sized + Serialize, E: ser::Error>(v: &T) -> Result<Content<'static>, E> {
    v.serialize(ContentSerializer::<E>(PhantomData))
}

/// Writes the entries of `v` (which must serialize as a map or struct) into an open map.
pub fn flatten_into<M: SerializeMap, T: ?Sized + Serialize>(map: &mut M, v: &T) -> Result<(), M::Error> {
    match to_content::<T, M::Error>(v)? {
        Content::Map(entries) => {
            for (k, v) in entries {
                map.serialize_entry(&k, &v)?;
            }
            Ok(())
        }
        Content::Unit | Content::None => Ok(()),
        Content::Some(inner) => match *inner {
            Content::Map(entries) => {
                for (k, v) in entries {
                    map.serialize_entry(&k, &v)?;
                }
                Ok(())
            }
            _ => Err(ser::Error::custom("can only flatten structs and maps")),
        },
        _ => Err(ser::Error::custom("can only flatten structs and maps")),
    }
}

/// An internally tagged newtype variant: the tag first, then the inner value's entries.
pub fn serialize_tagged<S: Serializer, T: ?Sized + Serialize>(
    s: S,
    tag: &'static str,
    variant: &'static str,
    v: &T,
) -> Result<S::Ok, S::Error> {
    let mut m = s.serialize_map(None)?;
    m.serialize_entry(tag, variant)?;
    flatten_into(&mut m, v).map_err(|_| {
        ser::Error::custom(format!("cannot serialize tagged newtype variant containing a non-map value ({variant})"))
    })?;
    m.end()
}

pub struct SeqBuilder<E> {
    items: Vec<Content<'static>>,
    variant: Option<&'static str>,
    marker: PhantomData<E>,
}

pub struct MapBuilder<E> {
    entries: Vec<(Content<'static>, Content<'static>)>,
    key: Option<Content<'static>>,
    variant: Option<&'static str>,
    marker: PhantomData<E>,
}

fn wrap(variant: Option<&'static str>, c: Content<'static>) -> Content<'static> {
    match variant {
        Some(v) => Content::Map(vec![(Content::Str(v), c)]),
        None => c,
    }
}

macro_rules! seq_builder {
    ($($tr:ident :: $m:ident),*) => {$(
        impl<E: ser::Error> ser::$tr for SeqBuilder<E> {
            type Ok = Content<'static>;
            type Error = E;
            fn $m<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), E> {
                self.items.push(to_content(value)?);
                Ok(())
            }
            fn end(self) -> Result<Content<'static>, E> {
                Ok(wrap(self.variant, Content::Seq(self.items)))
            }
        }
    )*};
}

seq_builder!(
    SerializeSeq::serialize_element,
    SerializeTuple::serialize_element,
    SerializeTupleStruct::serialize_field,
    SerializeTupleVariant::serialize_field
);

impl<E: ser::Error> ser::SerializeMap for MapBuilder<E> {
    type Ok = Content<'static>;
    type Error = E;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<(), E> {
        self.key = Some(to_content(key)?);
        Ok(())
    }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), E> {
        let k = self.key.take().ok_or_else(|| E::custom("serialize_value called before serialize_key"))?;
        self.entries.push((k, to_content(value)?));
        Ok(())
    }
    fn end(self) -> Result<Content<'static>, E> {
        Ok(wrap(self.variant, Content::Map(self.entries)))
    }
}

macro_rules! struct_builder {
    ($($tr:ident),*) => {$(
        impl<E: ser::Error> ser::$tr for MapBuilder<E> {
            type Ok = Content<'static>;
            type Error = E;
            fn serialize_field<T: ?Sized + Serialize>(&mut self, key: &'static str, value: &T) -> Result<(), E> {
                self.entries.push((Content::Str(key), to_content(value)?));
                Ok(())
            }
            fn end(self) -> Result<Content<'static>, E> {
                Ok(wrap(self.variant, Content::Map(self.entries)))
            }
        }
    )*};
}

struct_builder!(SerializeStruct, SerializeStructVariant);

impl<E: ser::Error> Serializer for ContentSerializer<E> {
    type Ok = Content<'static>;
    type Error = E;
    type SerializeSeq = SeqBuilder<E>;
    type SerializeTuple = SeqBuilder<E>;
    type SerializeTupleStruct = SeqBuilder<E>;
    type SerializeTupleVariant = SeqBuilder<E>;
    type SerializeMap = MapBuilder<E>;
    type SerializeStruct = MapBuilder<E>;
    type SerializeStructVariant = MapBuilder<E>;

    fn serialize_bool(self, v: bool) -> Result<Content<'static>, E> {
        Ok(Content::Bool(v))
    }
    fn serialize_i64(self, v: i64) -> Result<Content<'static>, E> {
        Ok(Content::I64(v))
    }
    fn serialize_u64(self, v: u64) -> Result<Content<'static>, E> {
        Ok(Content::U64(v))
    }
    fn serialize_f32(self, v: f32) -> Result<Content<'static>, E> {
        // Through the decimal text, so 0.1f32 stays 0.1 rather than 0.10000000149011612.
        Ok(Content::F64(v.to_string().parse().unwrap_or(v as f64)))
    }
    fn serialize_f64(self, v: f64) -> Result<Content<'static>, E> {
        Ok(Content::F64(v))
    }
    fn serialize_char(self, v: char) -> Result<Content<'static>, E> {
        Ok(Content::Char(v))
    }
    fn serialize_str(self, v: &str) -> Result<Content<'static>, E> {
        Ok(Content::String(v.to_string()))
    }
    fn serialize_bytes(self, v: &[u8]) -> Result<Content<'static>, E> {
        Ok(Content::ByteBuf(v.to_vec()))
    }
    fn serialize_none(self) -> Result<Content<'static>, E> {
        Ok(Content::None)
    }
    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<Content<'static>, E> {
        Ok(Content::Some(Box::new(to_content(value)?)))
    }
    fn serialize_unit(self) -> Result<Content<'static>, E> {
        Ok(Content::Unit)
    }
    fn serialize_unit_struct(self, _name: &'static str) -> Result<Content<'static>, E> {
        Ok(Content::Unit)
    }
    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
    ) -> Result<Content<'static>, E> {
        Ok(Content::Str(variant))
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<Content<'static>, E> {
        to_content(value)
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<Content<'static>, E> {
        Ok(Content::Map(vec![(Content::Str(variant), to_content(value)?)]))
    }
    fn serialize_seq(self, len: Option<usize>) -> Result<SeqBuilder<E>, E> {
        Ok(SeqBuilder { items: Vec::with_capacity(len.unwrap_or(0).min(4096)), variant: None, marker: PhantomData })
    }
    fn serialize_tuple(self, len: usize) -> Result<SeqBuilder<E>, E> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_struct(self, _name: &'static str, len: usize) -> Result<SeqBuilder<E>, E> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<SeqBuilder<E>, E> {
        Ok(SeqBuilder { items: Vec::with_capacity(len.min(4096)), variant: Some(variant), marker: PhantomData })
    }
    fn serialize_map(self, _len: Option<usize>) -> Result<MapBuilder<E>, E> {
        Ok(MapBuilder { entries: Vec::new(), key: None, variant: None, marker: PhantomData })
    }
    fn serialize_struct(self, _name: &'static str, _len: usize) -> Result<MapBuilder<E>, E> {
        self.serialize_map(None)
    }
    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        _len: usize,
    ) -> Result<MapBuilder<E>, E> {
        Ok(MapBuilder { entries: Vec::new(), key: None, variant: Some(variant), marker: PhantomData })
    }
}
