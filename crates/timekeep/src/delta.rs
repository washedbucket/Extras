//! TimeDelta (also exported as Duration): a signed span of seconds and nanoseconds.

use std::fmt;
use std::ops::{Add, AddAssign, Div, Mul, Neg, Sub, SubAssign};

const NANOS: i64 = 1_000_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct TimeDelta {
    secs: i64,
    /// Always 0..1e9.
    nanos: i32,
}

/// The span does not fit (or is negative where that is not allowed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutOfRangeError(());

impl fmt::Display for OutOfRangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("source duration value is out of range for the target type")
    }
}

impl std::error::Error for OutOfRangeError {}

impl TimeDelta {
    pub const MAX: TimeDelta = TimeDelta { secs: i64::MAX / 1000, nanos: 807_000_000 };
    pub const MIN: TimeDelta = TimeDelta { secs: -i64::MAX / 1000 - 1, nanos: 193_000_000 };

    pub const fn new(secs: i64, nanos: u32) -> Option<TimeDelta> {
        if nanos >= 1_000_000_000 {
            return None;
        }
        Some(TimeDelta { secs, nanos: nanos as i32 })
    }

    pub const fn zero() -> TimeDelta {
        TimeDelta { secs: 0, nanos: 0 }
    }

    fn from_nanos_i128(n: i128) -> Option<TimeDelta> {
        let secs = n.div_euclid(NANOS as i128);
        let nanos = n.rem_euclid(NANOS as i128) as i32;
        if secs > i64::MAX as i128 || secs < i64::MIN as i128 {
            return None;
        }
        Some(TimeDelta { secs: secs as i64, nanos })
    }

    fn total_nanos(&self) -> i128 {
        self.secs as i128 * NANOS as i128 + self.nanos as i128
    }

    pub fn try_weeks(w: i64) -> Option<TimeDelta> {
        w.checked_mul(7 * 86400).map(|s| TimeDelta { secs: s, nanos: 0 })
    }

    pub fn try_days(d: i64) -> Option<TimeDelta> {
        d.checked_mul(86400).map(|s| TimeDelta { secs: s, nanos: 0 })
    }

    pub fn try_hours(h: i64) -> Option<TimeDelta> {
        h.checked_mul(3600).map(|s| TimeDelta { secs: s, nanos: 0 })
    }

    pub fn try_minutes(m: i64) -> Option<TimeDelta> {
        m.checked_mul(60).map(|s| TimeDelta { secs: s, nanos: 0 })
    }

    pub fn try_seconds(s: i64) -> Option<TimeDelta> {
        Some(TimeDelta { secs: s, nanos: 0 })
    }

    pub fn try_milliseconds(ms: i64) -> Option<TimeDelta> {
        TimeDelta::from_nanos_i128(ms as i128 * 1_000_000)
    }

    pub fn weeks(w: i64) -> TimeDelta {
        TimeDelta::try_weeks(w).expect("TimeDelta::weeks out of bounds")
    }

    pub fn days(d: i64) -> TimeDelta {
        TimeDelta::try_days(d).expect("TimeDelta::days out of bounds")
    }

    pub fn hours(h: i64) -> TimeDelta {
        TimeDelta::try_hours(h).expect("TimeDelta::hours out of bounds")
    }

    pub fn minutes(m: i64) -> TimeDelta {
        TimeDelta::try_minutes(m).expect("TimeDelta::minutes out of bounds")
    }

    pub fn seconds(s: i64) -> TimeDelta {
        TimeDelta { secs: s, nanos: 0 }
    }

    pub fn milliseconds(ms: i64) -> TimeDelta {
        TimeDelta::try_milliseconds(ms).expect("TimeDelta::milliseconds out of bounds")
    }

    pub fn microseconds(us: i64) -> TimeDelta {
        TimeDelta::from_nanos_i128(us as i128 * 1000).expect("in range")
    }

    pub fn nanoseconds(ns: i64) -> TimeDelta {
        TimeDelta::from_nanos_i128(ns as i128).expect("in range")
    }

    pub fn num_weeks(&self) -> i64 {
        self.num_days() / 7
    }

    pub fn num_days(&self) -> i64 {
        self.num_seconds() / 86400
    }

    pub fn num_hours(&self) -> i64 {
        self.num_seconds() / 3600
    }

    pub fn num_minutes(&self) -> i64 {
        self.num_seconds() / 60
    }

    /// Whole seconds, rounded toward zero.
    pub fn num_seconds(&self) -> i64 {
        if self.secs < 0 && self.nanos > 0 { self.secs + 1 } else { self.secs }
    }

    pub fn num_milliseconds(&self) -> i64 {
        (self.total_nanos() / 1_000_000) as i64
    }

    pub fn num_microseconds(&self) -> Option<i64> {
        i64::try_from(self.total_nanos() / 1000).ok()
    }

    pub fn num_nanoseconds(&self) -> Option<i64> {
        i64::try_from(self.total_nanos()).ok()
    }

    pub fn subsec_nanos(&self) -> i32 {
        if self.secs < 0 && self.nanos > 0 { self.nanos - NANOS as i32 } else { self.nanos }
    }

    pub fn as_seconds_f64(&self) -> f64 {
        self.secs as f64 + self.nanos as f64 / 1e9
    }

    pub fn is_zero(&self) -> bool {
        self.secs == 0 && self.nanos == 0
    }

    pub fn abs(&self) -> TimeDelta {
        if self.secs < 0 { -*self } else { *self }
    }

    pub fn checked_add(&self, o: &TimeDelta) -> Option<TimeDelta> {
        TimeDelta::from_nanos_i128(self.total_nanos() + o.total_nanos())
    }

    pub fn checked_sub(&self, o: &TimeDelta) -> Option<TimeDelta> {
        TimeDelta::from_nanos_i128(self.total_nanos() - o.total_nanos())
    }

    pub fn checked_mul(&self, rhs: i32) -> Option<TimeDelta> {
        TimeDelta::from_nanos_i128(self.total_nanos().checked_mul(rhs as i128)?)
    }

    pub fn checked_div(&self, rhs: i32) -> Option<TimeDelta> {
        if rhs == 0 {
            return None;
        }
        TimeDelta::from_nanos_i128(self.total_nanos() / rhs as i128)
    }

    pub fn to_std(&self) -> Result<std::time::Duration, OutOfRangeError> {
        if self.secs < 0 {
            return Err(OutOfRangeError(()));
        }
        Ok(std::time::Duration::new(self.secs as u64, self.nanos as u32))
    }

    pub fn from_std(d: std::time::Duration) -> Result<TimeDelta, OutOfRangeError> {
        if d.as_secs() > i64::MAX as u64 {
            return Err(OutOfRangeError(()));
        }
        Ok(TimeDelta { secs: d.as_secs() as i64, nanos: d.subsec_nanos() as i32 })
    }
}

impl Neg for TimeDelta {
    type Output = TimeDelta;
    fn neg(self) -> TimeDelta {
        TimeDelta::from_nanos_i128(-self.total_nanos()).expect("negation fits")
    }
}

impl Add for TimeDelta {
    type Output = TimeDelta;
    fn add(self, o: TimeDelta) -> TimeDelta {
        self.checked_add(&o).expect("`TimeDelta + TimeDelta` overflowed")
    }
}

impl Sub for TimeDelta {
    type Output = TimeDelta;
    fn sub(self, o: TimeDelta) -> TimeDelta {
        self.checked_sub(&o).expect("`TimeDelta - TimeDelta` overflowed")
    }
}

impl AddAssign for TimeDelta {
    fn add_assign(&mut self, o: TimeDelta) {
        *self = *self + o;
    }
}

impl SubAssign for TimeDelta {
    fn sub_assign(&mut self, o: TimeDelta) {
        *self = *self - o;
    }
}

impl Mul<i32> for TimeDelta {
    type Output = TimeDelta;
    fn mul(self, rhs: i32) -> TimeDelta {
        self.checked_mul(rhs).expect("`TimeDelta * i32` overflowed")
    }
}

impl Div<i32> for TimeDelta {
    type Output = TimeDelta;
    fn div(self, rhs: i32) -> TimeDelta {
        self.checked_div(rhs).expect("`i32` is zero")
    }
}

impl std::iter::Sum for TimeDelta {
    fn sum<I: Iterator<Item = TimeDelta>>(iter: I) -> TimeDelta {
        iter.fold(TimeDelta::zero(), |a, b| a + b)
    }
}

impl fmt::Display for TimeDelta {
    /// ISO 8601 duration, as chrono prints it (`PT90S`, `-P1DT2S`).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let abs = self.abs();
        let sign = if self.secs < 0 { "-" } else { "" };
        let (days, secs) = (abs.secs / 86400, abs.secs % 86400);
        write!(f, "{sign}P")?;
        if days != 0 {
            write!(f, "{days}D")?;
        }
        if secs != 0 || abs.nanos != 0 || days == 0 {
            write!(f, "T{secs}")?;
            if abs.nanos != 0 {
                let frac = format!("{:09}", abs.nanos);
                write!(f, ".{}", frac.trim_end_matches('0'))?;
            }
            f.write_str("S")?;
        }
        Ok(())
    }
}
