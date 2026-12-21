//! Deserializers that wrap one plain value, for `into_deserializer()` and for reading enum tags.

use super::{DeserializeSeed, Deserializer, EnumAccess, IntoDeserializer, VariantAccess, Visitor};
use std::fmt;
use std::marker::PhantomData;

/// A plain error carrying its message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    msg: String,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for Error {}

impl super::Error for Error {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Error { msg: msg.to_string() }
    }
}

impl crate::ser::Error for Error {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Error { msg: msg.to_string() }
    }
}

macro_rules! primitive {
    ($($name:ident($t:ty) => $visit:ident),*) => {$(
        pub struct $name<E> {
            value: $t,
            marker: PhantomData<E>,
        }

        impl<E> $name<E> {
            pub fn new(value: $t) -> Self {
                $name { value, marker: PhantomData }
            }
        }

        impl<'de, E: super::Error> Deserializer<'de> for $name<E> {
            type Error = E;
            fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, E> {
                visitor.$visit(self.value)
            }
        }

        impl<'de, E: super::Error> IntoDeserializer<'de, E> for $t {
            type Deserializer = $name<E>;
            fn into_deserializer(self) -> $name<E> {
                $name::new(self)
            }
        }
    )*};
}

primitive!(BoolDeserializer(bool) => visit_bool, I8Deserializer(i8) => visit_i8, I16Deserializer(i16) => visit_i16,
    I32Deserializer(i32) => visit_i32, I64Deserializer(i64) => visit_i64, U8Deserializer(u8) => visit_u8,
    U16Deserializer(u16) => visit_u16, U32Deserializer(u32) => visit_u32, U64Deserializer(u64) => visit_u64,
    F32Deserializer(f32) => visit_f32, F64Deserializer(f64) => visit_f64, CharDeserializer(char) => visit_char);

pub struct UnitDeserializer<E>(PhantomData<E>);

impl<E> UnitDeserializer<E> {
    pub fn new() -> Self {
        UnitDeserializer(PhantomData)
    }
}

impl<E> Default for UnitDeserializer<E> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'de, E: super::Error> Deserializer<'de> for UnitDeserializer<E> {
    type Error = E;
    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, E> {
        visitor.visit_unit()
    }
    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, E> {
        visitor.visit_none()
    }
}

impl<'de, E: super::Error> IntoDeserializer<'de, E> for () {
    type Deserializer = UnitDeserializer<E>;
    fn into_deserializer(self) -> UnitDeserializer<E> {
        UnitDeserializer::new()
    }
}

// Reads a string as itself or as the name of a unit variant.
macro_rules! string_like {
    ($name:ident < $($lt:lifetime)? > ($t:ty)) => {
        pub struct $name<$($lt,)? E> {
            value: $t,
            marker: PhantomData<E>,
        }

        impl<$($lt,)? E> $name<$($lt,)? E> {
            pub fn new(value: $t) -> Self {
                $name { value, marker: PhantomData }
            }
        }

        impl<'de, $($lt,)? E: super::Error> Deserializer<'de> for $name<$($lt,)? E>
        where
            $t: StrSource<'de>,
        {
            type Error = E;
            fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, E> {
                self.value.visit(visitor)
            }
            fn deserialize_enum<V: Visitor<'de>>(self, _name: &'static str, _variants: &'static [&'static str], visitor: V) -> Result<V::Value, E> {
                visitor.visit_enum(self)
            }
        }

        impl<'de, $($lt,)? E: super::Error> EnumAccess<'de> for $name<$($lt,)? E>
        where
            $t: StrSource<'de>,
        {
            type Error = E;
            type Variant = UnitOnly<E>;
            fn variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<(T::Value, UnitOnly<E>), E> {
                Ok((seed.deserialize(self)?, UnitOnly(PhantomData)))
            }
        }
    };
}

/// How each string-holding deserializer hands its text to a visitor.
pub trait StrSource<'de> {
    fn visit<V: Visitor<'de>, E: super::Error>(self, visitor: V) -> Result<V::Value, E>;
}

impl<'de> StrSource<'de> for &str {
    fn visit<V: Visitor<'de>, E: super::Error>(self, visitor: V) -> Result<V::Value, E> {
        visitor.visit_str(self)
    }
}

impl<'de> StrSource<'de> for String {
    fn visit<V: Visitor<'de>, E: super::Error>(self, visitor: V) -> Result<V::Value, E> {
        visitor.visit_string(self)
    }
}

/// A `&'de str` that can be lent out for the whole input lifetime.
pub struct Borrowed<'de>(pub &'de str);

impl<'de> StrSource<'de> for Borrowed<'de> {
    fn visit<V: Visitor<'de>, E: super::Error>(self, visitor: V) -> Result<V::Value, E> {
        visitor.visit_borrowed_str(self.0)
    }
}

string_like!(StrDeserializer<'a>(&'a str));
string_like!(StringDeserializer<>(String));

pub struct BorrowedStrDeserializer<'de, E> {
    value: &'de str,
    marker: PhantomData<E>,
}

impl<'de, E> BorrowedStrDeserializer<'de, E> {
    pub fn new(value: &'de str) -> Self {
        BorrowedStrDeserializer { value, marker: PhantomData }
    }
}

impl<'de, E: super::Error> Deserializer<'de> for BorrowedStrDeserializer<'de, E> {
    type Error = E;
    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, E> {
        visitor.visit_borrowed_str(self.value)
    }
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, E> {
        visitor.visit_enum(self)
    }
}

impl<'de, E: super::Error> EnumAccess<'de> for BorrowedStrDeserializer<'de, E> {
    type Error = E;
    type Variant = UnitOnly<E>;
    fn variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<(T::Value, UnitOnly<E>), E> {
        Ok((seed.deserialize(self)?, UnitOnly(PhantomData)))
    }
}

impl<'de, 'a, E: super::Error> IntoDeserializer<'de, E> for &'a str {
    type Deserializer = StrDeserializer<'a, E>;
    fn into_deserializer(self) -> StrDeserializer<'a, E> {
        StrDeserializer::new(self)
    }
}

impl<'de, E: super::Error> IntoDeserializer<'de, E> for String {
    type Deserializer = StringDeserializer<E>;
    fn into_deserializer(self) -> StringDeserializer<E> {
        StringDeserializer::new(self)
    }
}

/// The variant half of a bare-string enum: only unit variants fit.
pub struct UnitOnly<E>(PhantomData<E>);

impl<'de, E: super::Error> VariantAccess<'de> for UnitOnly<E> {
    type Error = E;
    fn unit_variant(self) -> Result<(), E> {
        Ok(())
    }
    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, _seed: T) -> Result<T::Value, E> {
        Err(super::Error::invalid_type(super::Unexpected::UnitVariant, &"newtype variant"))
    }
    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, _visitor: V) -> Result<V::Value, E> {
        Err(super::Error::invalid_type(super::Unexpected::UnitVariant, &"tuple variant"))
    }
    fn struct_variant<V: Visitor<'de>>(self, _fields: &'static [&'static str], _visitor: V) -> Result<V::Value, E> {
        Err(super::Error::invalid_type(super::Unexpected::UnitVariant, &"struct variant"))
    }
}
