//! A JSON number: an unsigned or negative integer kept exact, or a finite float.

use serde::de::{self, Unexpected, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::hash::{Hash, Hasher};

#[derive(Clone, Copy)]
enum N {
    PosInt(u64),
    /// Always below zero.
    NegInt(i64),
    /// Always finite.
    Float(f64),
}

impl PartialEq for N {
    fn eq(&self, other: &N) -> bool {
        match (self, other) {
            (N::PosInt(a), N::PosInt(b)) => a == b,
            (N::NegInt(a), N::NegInt(b)) => a == b,
            (N::Float(a), N::Float(b)) => a == b,
            _ => false,
        }
    }
}

/// Floats are never NaN here, so equality is total.
impl Eq for N {}

impl Hash for N {
    fn hash<H: Hasher>(&self, h: &mut H) {
        match *self {
            N::PosInt(i) => i.hash(h),
            N::NegInt(i) => i.hash(h),
            // 0.0 and -0.0 are equal, so they must hash alike.
            N::Float(f) => if f == 0.0 { 0.0f64.to_bits() } else { f.to_bits() }.hash(h),
        }
    }
}

/// A JSON number.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Number {
    n: N,
}

impl Number {
    pub fn is_i64(&self) -> bool {
        match self.n {
            N::PosInt(v) => v <= i64::MAX as u64,
            N::NegInt(_) => true,
            N::Float(_) => false,
        }
    }

    pub fn is_u64(&self) -> bool {
        matches!(self.n, N::PosInt(_))
    }

    pub fn is_f64(&self) -> bool {
        matches!(self.n, N::Float(_))
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self.n {
            N::PosInt(v) => i64::try_from(v).ok(),
            N::NegInt(v) => Some(v),
            N::Float(_) => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self.n {
            N::PosInt(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        Some(match self.n {
            N::PosInt(v) => v as f64,
            N::NegInt(v) => v as f64,
            N::Float(v) => v,
        })
    }

    /// `None` for NaN and infinities, which JSON cannot hold.
    pub fn from_f64(f: f64) -> Option<Number> {
        f.is_finite().then_some(Number { n: N::Float(f) })
    }

    pub fn as_i128(&self) -> Option<i128> {
        match self.n {
            N::PosInt(v) => Some(v as i128),
            N::NegInt(v) => Some(v as i128),
            N::Float(_) => None,
        }
    }

    pub fn from_i128(i: i128) -> Option<Number> {
        if let Ok(u) = u64::try_from(i) { Some(u.into()) } else { i64::try_from(i).ok().map(Number::from) }
    }

    pub fn from_u128(i: u128) -> Option<Number> {
        u64::try_from(i).ok().map(Number::from)
    }

    pub(crate) fn unexpected(&self) -> Unexpected<'static> {
        match self.n {
            N::PosInt(v) => Unexpected::Unsigned(v),
            N::NegInt(v) => Unexpected::Signed(v),
            N::Float(v) => Unexpected::Float(v),
        }
    }

    pub(crate) fn visit<'de, V: Visitor<'de>, E: de::Error>(&self, visitor: V) -> Result<V::Value, E> {
        match self.n {
            N::PosInt(v) => visitor.visit_u64(v),
            N::NegInt(v) => visitor.visit_i64(v),
            N::Float(v) => visitor.visit_f64(v),
        }
    }
}

/// Writes a finite float the way serde_json does: always with a `.` or an exponent so it reads back as a float.
pub(crate) fn write_f64(out: &mut String, f: f64) {
    use fmt::Write;
    // Debug prints the shortest text that reads back exactly, with ".0" or an exponent, like ryu.
    let _ = write!(out, "{f:?}");
}

pub(crate) fn write_f32(out: &mut String, f: f32) {
    use fmt::Write;
    let _ = write!(out, "{f:?}");
}

impl fmt::Display for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.n {
            N::PosInt(v) => fmt::Display::fmt(&v, f),
            N::NegInt(v) => fmt::Display::fmt(&v, f),
            N::Float(v) => {
                let mut s = String::new();
                write_f64(&mut s, v);
                f.write_str(&s)
            }
        }
    }
}

impl fmt::Debug for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Number({self})")
    }
}

impl std::str::FromStr for Number {
    type Err = crate::Error;
    fn from_str(s: &str) -> Result<Number, crate::Error> {
        match crate::from_str::<crate::Value>(s)? {
            crate::Value::Number(n) => Ok(n),
            _ => Err(<crate::Error as de::Error>::custom("invalid number")),
        }
    }
}

macro_rules! from_unsigned {
    ($($t:ty)*) => {$(
        impl From<$t> for Number {
            fn from(v: $t) -> Number {
                Number { n: N::PosInt(v as u64) }
            }
        }
    )*};
}

macro_rules! from_signed {
    ($($t:ty)*) => {$(
        impl From<$t> for Number {
            fn from(v: $t) -> Number {
                let n = if v < 0 { N::NegInt(v as i64) } else { N::PosInt(v as u64) };
                Number { n }
            }
        }
    )*};
}

from_unsigned!(u8 u16 u32 u64 usize);
from_signed!(i8 i16 i32 i64 isize);

impl Serialize for Number {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.n {
            N::PosInt(v) => s.serialize_u64(v),
            N::NegInt(v) => s.serialize_i64(v),
            N::Float(v) => s.serialize_f64(v),
        }
    }
}

impl<'de> Deserialize<'de> for Number {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Number, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Number;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON number")
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Number, E> {
                Ok(v.into())
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Number, E> {
                Ok(v.into())
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Number, E> {
                Number::from_f64(v).ok_or_else(|| E::custom("not a JSON number"))
            }
        }
        d.deserialize_any(V)
    }
}
