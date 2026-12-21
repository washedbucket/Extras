//! A reduced fraction `Ratio<T>` with the aliases `Rational32` and `Rational64`: construction, `numer`/`denom`,
//! `recip`, comparison, `+ - * /`, and `to_integer`. It mirrors the part of `num-rational` that the AV1 encoder and
//! scene-change detector use.
//! Current limit: only i32 and i64 ratios and the basic operators, no float conversion or parsing; add them if a caller needs them.

use std::cmp::Ordering;
use std::ops::{Add, Div, Mul, Sub};

/// A fraction in lowest terms with a positive denominator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Ratio<T> {
    numer: T,
    denom: T,
}

pub type Rational32 = Ratio<i32>;
pub type Rational64 = Ratio<i64>;

fn gcd(mut a: i64, mut b: i64) -> i64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.abs()
}

macro_rules! ratio {
    ($t:ty) => {
        impl Ratio<$t> {
            /// Reduces `numer / denom`; panics when `denom` is zero.
            pub fn new(numer: $t, denom: $t) -> Self {
                assert!(denom != 0, "denominator == 0");
                let g = gcd(numer as i64, denom as i64).max(1) as $t;
                let sign = if denom < 0 { -1 } else { 1 };
                Ratio { numer: sign * numer / g, denom: sign * denom / g }
            }
            pub const fn new_raw(numer: $t, denom: $t) -> Self {
                Ratio { numer, denom }
            }
            pub fn from_integer(n: $t) -> Self {
                Ratio { numer: n, denom: 1 }
            }
            pub const fn numer(&self) -> &$t {
                &self.numer
            }
            pub const fn denom(&self) -> &$t {
                &self.denom
            }
            pub fn to_integer(&self) -> $t {
                self.numer / self.denom
            }
            pub fn recip(&self) -> Self {
                Self::new(self.denom, self.numer)
            }
        }
        impl Add for Ratio<$t> {
            type Output = Self;
            fn add(self, o: Self) -> Self {
                Self::new(self.numer * o.denom + o.numer * self.denom, self.denom * o.denom)
            }
        }
        impl Sub for Ratio<$t> {
            type Output = Self;
            fn sub(self, o: Self) -> Self {
                Self::new(self.numer * o.denom - o.numer * self.denom, self.denom * o.denom)
            }
        }
        impl Mul for Ratio<$t> {
            type Output = Self;
            fn mul(self, o: Self) -> Self {
                Self::new(self.numer * o.numer, self.denom * o.denom)
            }
        }
        impl Div for Ratio<$t> {
            type Output = Self;
            fn div(self, o: Self) -> Self {
                Self::new(self.numer * o.denom, self.denom * o.numer)
            }
        }
        impl PartialOrd for Ratio<$t> {
            fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
                Some(self.cmp(o))
            }
        }
        impl Ord for Ratio<$t> {
            fn cmp(&self, o: &Self) -> Ordering {
                (self.numer as i128 * o.denom as i128).cmp(&(o.numer as i128 * self.denom as i128))
            }
        }
        impl std::fmt::Display for Ratio<$t> {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "{}/{}", self.numer, self.denom)
            }
        }
    };
}
ratio!(i32);
ratio!(i64);
