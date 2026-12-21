//! Writing any `Serialize` type as JSON text, compact or pretty, into an `io::Write`.

use crate::error::{Error, Result};
use crate::value::ser::MapKeySerializer;
use serde::ser::{self, Serialize};
use std::io;

const ESCAPED: [bool; 256] = {
    let mut table = [false; 256];
    let mut i = 0;
    while i < 0x20 {
        table[i] = true;
        i += 1;
    }
    table[b'"' as usize] = true;
    table[b'\\' as usize] = true;
    table
};

/// A JSON writer. `new` writes compact JSON; `pretty` indents with two spaces.
pub struct Serializer<W> {
    writer: W,
    indent: Option<&'static [u8]>,
    level: usize,
}

impl<W: io::Write> Serializer<W> {
    pub fn new(writer: W) -> Self {
        Serializer { writer, indent: None, level: 0 }
    }

    pub fn pretty(writer: W) -> Self {
        Serializer { writer, indent: Some(b"  "), level: 0 }
    }

    pub fn into_inner(self) -> W {
        self.writer
    }

    fn put(&mut self, bytes: &[u8]) -> Result<()> {
        self.writer.write_all(bytes).map_err(Error::io)
    }

    fn put_str(&mut self, s: &str) -> Result<()> {
        self.put(b"\"")?;
        let bytes = s.as_bytes();
        let mut start = 0;
        let mut from = 0;
        loop {
            let plain = crate::de::skip_plain(bytes, from);
            let Some(offset) = bytes[plain..].iter().position(|&b| ESCAPED[usize::from(b)]) else { break };
            let i = plain + offset;
            let b = bytes[i];
            from = i + 1;
            let esc: &[u8] = match b {
                b'"' => b"\\\"",
                b'\\' => b"\\\\",
                b'\n' => b"\\n",
                b'\r' => b"\\r",
                b'\t' => b"\\t",
                0x08 => b"\\b",
                0x0c => b"\\f",
                0..=0x1f => b"",
                _ => continue,
            };
            self.put(&bytes[start..i])?;
            if esc.is_empty() {
                const HEX: &[u8; 16] = b"0123456789abcdef";
                self.put(&[b'\\', b'u', b'0', b'0', HEX[(b >> 4) as usize], HEX[(b & 15) as usize]])?;
            } else {
                self.put(esc)?;
            }
            start = i + 1;
        }
        self.put(&bytes[start..])?;
        self.put(b"\"")
    }

    fn newline(&mut self) -> Result<()> {
        if let Some(indent) = self.indent {
            self.writer.write_all(b"\n").map_err(Error::io)?;
            for _ in 0..self.level {
                self.writer.write_all(indent).map_err(Error::io)?;
            }
        }
        Ok(())
    }

    fn open(&mut self, c: u8) -> Result<()> {
        self.level += 1;
        self.put(&[c])
    }

    /// Closes a container; `empty` keeps `[]` and `{}` on one line in pretty output.
    fn close(&mut self, c: u8, empty: bool) -> Result<()> {
        self.level -= 1;
        if !empty {
            self.newline()?;
        }
        self.put(&[c])
    }

    fn begin_item(&mut self, first: bool) -> Result<()> {
        if !first {
            self.put(b",")?;
        }
        self.newline()
    }

    fn colon(&mut self) -> Result<()> {
        self.put(if self.indent.is_some() { b": " } else { b":" })
    }

    fn display<T: std::fmt::Display>(&mut self, v: T) -> Result<()> {
        write!(self.writer, "{v}").map_err(Error::io)
    }
}

/// An open array or object. `variant` means it sits inside `{"Variant": ...}`, which `end` must close too.
pub struct Compound<'a, W> {
    ser: &'a mut Serializer<W>,
    first: bool,
    variant: bool,
}

impl<W: io::Write> Compound<'_, W> {
    fn element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<()> {
        self.ser.begin_item(self.first)?;
        self.first = false;
        value.serialize(&mut *self.ser)
    }

    fn field<T: ?Sized + Serialize>(&mut self, key: &str, value: &T) -> Result<()> {
        self.ser.begin_item(self.first)?;
        self.first = false;
        self.ser.put_str(key)?;
        self.ser.colon()?;
        value.serialize(&mut *self.ser)
    }

    fn finish(self, c: u8) -> Result<()> {
        self.ser.close(c, self.first)?;
        if self.variant {
            self.ser.close(b'}', false)?;
        }
        Ok(())
    }
}

impl<'a, W: io::Write> ser::Serializer for &'a mut Serializer<W> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = Compound<'a, W>;
    type SerializeTuple = Compound<'a, W>;
    type SerializeTupleStruct = Compound<'a, W>;
    type SerializeTupleVariant = Compound<'a, W>;
    type SerializeMap = Compound<'a, W>;
    type SerializeStruct = Compound<'a, W>;
    type SerializeStructVariant = Compound<'a, W>;

    fn serialize_bool(self, v: bool) -> Result<()> {
        self.put(if v { b"true" } else { b"false" })
    }
    fn serialize_i64(self, v: i64) -> Result<()> {
        self.display(v)
    }
    fn serialize_i128(self, v: i128) -> Result<()> {
        self.display(v)
    }
    fn serialize_u64(self, v: u64) -> Result<()> {
        self.display(v)
    }
    fn serialize_u128(self, v: u128) -> Result<()> {
        self.display(v)
    }
    fn serialize_f32(self, v: f32) -> Result<()> {
        if !v.is_finite() {
            return self.put(b"null");
        }
        let mut s = String::new();
        crate::number::write_f32(&mut s, v);
        self.put(s.as_bytes())
    }
    fn serialize_f64(self, v: f64) -> Result<()> {
        if !v.is_finite() {
            return self.put(b"null");
        }
        let mut s = String::new();
        crate::number::write_f64(&mut s, v);
        self.put(s.as_bytes())
    }
    fn serialize_char(self, v: char) -> Result<()> {
        self.put_str(v.encode_utf8(&mut [0; 4]))
    }
    fn serialize_str(self, v: &str) -> Result<()> {
        self.put_str(v)
    }
    fn serialize_bytes(self, v: &[u8]) -> Result<()> {
        ser::Serializer::collect_seq(self, v)
    }
    fn serialize_none(self) -> Result<()> {
        self.put(b"null")
    }
    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<()> {
        value.serialize(self)
    }
    fn serialize_unit(self) -> Result<()> {
        self.put(b"null")
    }
    fn serialize_unit_struct(self, _name: &'static str) -> Result<()> {
        self.put(b"null")
    }
    fn serialize_unit_variant(self, _name: &'static str, _index: u32, variant: &'static str) -> Result<()> {
        self.put_str(variant)
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(self, _name: &'static str, value: &T) -> Result<()> {
        value.serialize(self)
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<()> {
        self.open(b'{')?;
        self.newline()?;
        self.put_str(variant)?;
        self.colon()?;
        value.serialize(&mut *self)?;
        self.close(b'}', false)
    }
    fn serialize_seq(self, _len: Option<usize>) -> Result<Compound<'a, W>> {
        self.open(b'[')?;
        Ok(Compound { ser: self, first: true, variant: false })
    }
    fn serialize_tuple(self, len: usize) -> Result<Compound<'a, W>> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_struct(self, _name: &'static str, len: usize) -> Result<Compound<'a, W>> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        _len: usize,
    ) -> Result<Compound<'a, W>> {
        self.open(b'{')?;
        self.newline()?;
        self.put_str(variant)?;
        self.colon()?;
        self.open(b'[')?;
        Ok(Compound { ser: self, first: true, variant: true })
    }
    fn serialize_map(self, _len: Option<usize>) -> Result<Compound<'a, W>> {
        self.open(b'{')?;
        Ok(Compound { ser: self, first: true, variant: false })
    }
    fn serialize_struct(self, _name: &'static str, len: usize) -> Result<Compound<'a, W>> {
        self.serialize_map(Some(len))
    }
    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        _len: usize,
    ) -> Result<Compound<'a, W>> {
        self.open(b'{')?;
        self.newline()?;
        self.put_str(variant)?;
        self.colon()?;
        self.open(b'{')?;
        Ok(Compound { ser: self, first: true, variant: true })
    }
    fn collect_str<T: ?Sized + std::fmt::Display>(self, value: &T) -> Result<()> {
        self.put_str(&value.to_string())
    }
}

macro_rules! seq_like {
    ($trait:ident, $method:ident) => {
        impl<W: io::Write> ser::$trait for Compound<'_, W> {
            type Ok = ();
            type Error = Error;
            fn $method<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<()> {
                self.element(value)
            }
            fn end(self) -> Result<()> {
                self.finish(b']')
            }
        }
    };
}

seq_like!(SerializeSeq, serialize_element);
seq_like!(SerializeTuple, serialize_element);
seq_like!(SerializeTupleStruct, serialize_field);
seq_like!(SerializeTupleVariant, serialize_field);

impl<W: io::Write> ser::SerializeMap for Compound<'_, W> {
    type Ok = ();
    type Error = Error;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<()> {
        let key = key.serialize(MapKeySerializer)?;
        self.ser.begin_item(self.first)?;
        self.first = false;
        self.ser.put_str(&key)?;
        self.ser.colon()
    }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<()> {
        value.serialize(&mut *self.ser)
    }
    fn end(self) -> Result<()> {
        self.finish(b'}')
    }
}

impl<W: io::Write> ser::SerializeStruct for Compound<'_, W> {
    type Ok = ();
    type Error = Error;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, key: &'static str, value: &T) -> Result<()> {
        self.field(key, value)
    }
    fn end(self) -> Result<()> {
        self.finish(b'}')
    }
}

impl<W: io::Write> ser::SerializeStructVariant for Compound<'_, W> {
    type Ok = ();
    type Error = Error;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, key: &'static str, value: &T) -> Result<()> {
        self.field(key, value)
    }
    fn end(self) -> Result<()> {
        self.finish(b'}')
    }
}

pub fn to_writer<W: io::Write, T: ?Sized + Serialize>(writer: W, value: &T) -> Result<()> {
    value.serialize(&mut Serializer::new(writer))
}

pub fn to_writer_pretty<W: io::Write, T: ?Sized + Serialize>(writer: W, value: &T) -> Result<()> {
    value.serialize(&mut Serializer::pretty(writer))
}

pub fn to_vec<T: ?Sized + Serialize>(value: &T) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(128);
    to_writer(&mut out, value)?;
    Ok(out)
}

pub fn to_vec_pretty<T: ?Sized + Serialize>(value: &T) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(128);
    to_writer_pretty(&mut out, value)?;
    Ok(out)
}

fn into_string(bytes: Vec<u8>) -> Result<String> {
    // The writer only emits whole UTF-8 strings and ASCII, so this never fails.
    String::from_utf8(bytes).map_err(<Error as ser::Error>::custom)
}

pub fn to_string<T: ?Sized + Serialize>(value: &T) -> Result<String> {
    into_string(to_vec(value)?)
}

pub fn to_string_pretty<T: ?Sized + Serialize>(value: &T) -> Result<String> {
    into_string(to_vec_pretty(value)?)
}
