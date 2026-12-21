//! DateTime: an instant in a time zone.

use crate::TimeDelta;
use crate::format::{self, DelayedFormat, ParseResult};
use crate::naive::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike, Weekday};
use crate::offset::{FixedOffset, Local, Offset, TimeZone, Utc};
use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::str::FromStr;

/// How many fractional digits `to_rfc3339_opts` writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecondsFormat {
    Secs,
    Millis,
    Micros,
    Nanos,
    AutoSi,
}

pub struct DateTime<Tz: TimeZone> {
    utc: NaiveDateTime,
    offset: Tz::Offset,
}

impl<Tz: TimeZone> Clone for DateTime<Tz> {
    fn clone(&self) -> Self {
        DateTime { utc: self.utc, offset: self.offset.clone() }
    }
}

impl<Tz: TimeZone> Copy for DateTime<Tz> where Tz::Offset: Copy {}

impl DateTime<Utc> {
    pub const UNIX_EPOCH: DateTime<Utc> = DateTime { utc: NaiveDateTime::UNIX_EPOCH, offset: Utc };

    pub fn from_timestamp(secs: i64, nsecs: u32) -> Option<DateTime<Utc>> {
        Utc.timestamp_opt(secs, nsecs).single()
    }

    pub fn from_timestamp_millis(millis: i64) -> Option<DateTime<Utc>> {
        Utc.timestamp_millis_opt(millis).single()
    }

    pub fn from_timestamp_micros(micros: i64) -> Option<DateTime<Utc>> {
        Utc.timestamp_opt(micros.div_euclid(1_000_000), (micros.rem_euclid(1_000_000) * 1000) as u32).single()
    }

    pub fn from_timestamp_nanos(nanos: i64) -> DateTime<Utc> {
        Utc.timestamp_nanos(nanos)
    }
}

impl DateTime<FixedOffset> {
    pub fn parse_from_rfc3339(s: &str) -> ParseResult<DateTime<FixedOffset>> {
        format::parse_rfc3339(s)
    }

    pub fn parse_from_rfc2822(s: &str) -> ParseResult<DateTime<FixedOffset>> {
        format::parse_rfc2822(s.trim())
    }

    /// Parses with a format that must include an offset (`%z`).
    pub fn parse_from_str(s: &str, fmt: &str) -> ParseResult<DateTime<FixedOffset>> {
        format::parse(s, fmt)?.to_datetime()
    }

    pub fn parse_and_remainder<'a>(s: &'a str, fmt: &str) -> ParseResult<(DateTime<FixedOffset>, &'a str)> {
        let (parsed, rest) = format::parse_prefix(s, fmt)?;
        Ok((parsed.to_datetime()?, rest))
    }
}

impl<Tz: TimeZone> DateTime<Tz> {
    pub fn from_naive_utc_and_offset(utc: NaiveDateTime, offset: Tz::Offset) -> DateTime<Tz> {
        DateTime { utc, offset }
    }

    #[deprecated = "use from_naive_utc_and_offset"]
    pub fn from_utc(utc: NaiveDateTime, offset: Tz::Offset) -> DateTime<Tz> {
        DateTime { utc, offset }
    }

    pub fn timestamp(&self) -> i64 {
        self.utc.unix_seconds()
    }

    pub fn timestamp_millis(&self) -> i64 {
        self.timestamp() * 1000 + (self.utc.time().frac() / 1_000_000) as i64
    }

    pub fn timestamp_micros(&self) -> i64 {
        self.timestamp() * 1_000_000 + (self.utc.time().frac() / 1000) as i64
    }

    pub fn timestamp_nanos_opt(&self) -> Option<i64> {
        self.timestamp().checked_mul(1_000_000_000)?.checked_add(self.utc.time().frac() as i64)
    }

    pub fn timestamp_subsec_millis(&self) -> u32 {
        self.utc.time().frac() / 1_000_000
    }

    pub fn timestamp_subsec_micros(&self) -> u32 {
        self.utc.time().frac() / 1000
    }

    pub fn timestamp_subsec_nanos(&self) -> u32 {
        self.utc.time().frac()
    }

    pub fn offset(&self) -> &Tz::Offset {
        &self.offset
    }

    pub fn timezone(&self) -> Tz {
        Tz::from_offset(&self.offset)
    }

    pub fn with_timezone<Tz2: TimeZone>(&self, tz: &Tz2) -> DateTime<Tz2> {
        tz.from_utc_datetime(&self.utc)
    }

    pub fn fixed_offset(&self) -> DateTime<FixedOffset> {
        DateTime { utc: self.utc, offset: self.offset.fix() }
    }

    pub fn to_utc(&self) -> DateTime<Utc> {
        DateTime { utc: self.utc, offset: Utc }
    }

    pub fn naive_utc(&self) -> NaiveDateTime {
        self.utc
    }

    pub fn naive_local(&self) -> NaiveDateTime {
        self.utc.shifted(self.offset.fix().local_minus_utc())
    }

    pub fn date_naive(&self) -> NaiveDate {
        self.naive_local().date()
    }

    pub fn time(&self) -> NaiveTime {
        self.naive_local().time()
    }

    pub fn checked_add_signed(self, d: TimeDelta) -> Option<DateTime<Tz>> {
        let utc = self.utc.checked_add_signed(d)?;
        Some(Tz::from_offset(&self.offset).from_utc_datetime(&utc))
    }

    pub fn checked_sub_signed(self, d: TimeDelta) -> Option<DateTime<Tz>> {
        self.checked_add_signed(-d)
    }

    pub fn checked_add_days(self, days: crate::Days) -> Option<DateTime<Tz>> {
        let local = self.naive_local().checked_add_days(days)?;
        Tz::from_offset(&self.offset).from_local_datetime(&local).single()
    }

    pub fn checked_sub_days(self, days: crate::Days) -> Option<DateTime<Tz>> {
        let local = self.naive_local().checked_sub_days(days)?;
        Tz::from_offset(&self.offset).from_local_datetime(&local).single()
    }

    pub fn checked_add_months(self, m: crate::Months) -> Option<DateTime<Tz>> {
        let local = self.naive_local().checked_add_months(m)?;
        Tz::from_offset(&self.offset).from_local_datetime(&local).single()
    }

    pub fn checked_sub_months(self, m: crate::Months) -> Option<DateTime<Tz>> {
        let local = self.naive_local().checked_sub_months(m)?;
        Tz::from_offset(&self.offset).from_local_datetime(&local).single()
    }

    pub fn signed_duration_since<Tz2: TimeZone>(self, rhs: impl std::borrow::Borrow<DateTime<Tz2>>) -> TimeDelta {
        self.utc.signed_duration_since(rhs.borrow().utc)
    }

    pub fn format<'a>(&self, fmt: &'a str) -> DelayedFormat<'a> {
        let local = self.naive_local();
        DelayedFormat::new(
            Some(local.date()),
            Some(local.time()),
            Some((self.offset.fix(), format!("{:?}", self.offset))),
            fmt,
        )
    }

    pub fn to_rfc3339(&self) -> String {
        let local = self.naive_local();
        let (date, time) = (local.date(), local.time());
        let (year, month, day) = date.ymd();
        let offset = self.offset.fix().local_minus_utc();
        let ahead = offset.unsigned_abs();
        if !(0..=9999).contains(&year) || !ahead.is_multiple_of(60) || ahead >= 360_000 {
            return self.to_rfc3339_opts(SecondsFormat::AutoSi, false);
        }
        // "YYYY-MM-DDTHH:MM:SS.fffffffff+HH:MM" is built in place.
        let mut s = *b"0000-00-00T00:00:00.000000000+00:00";
        let mut two = |at: usize, v: u32| {
            s[at] = b'0' + (v / 10 % 10) as u8;
            s[at + 1] = b'0' + (v % 10) as u8;
        };
        let nanos = time.frac();
        two(0, year as u32 / 100);
        two(2, year as u32);
        two(5, month);
        two(8, day);
        two(11, time.hour());
        two(14, time.minute());
        two(17, time.second() + nanos / 1_000_000_000);
        let frac = nanos % 1_000_000_000;
        let mut end = 19;
        if frac != 0 {
            let (digits, mut value) = if frac.is_multiple_of(1_000_000) {
                (3, frac / 1_000_000)
            } else if frac.is_multiple_of(1_000) {
                (6, frac / 1_000)
            } else {
                (9, frac)
            };
            for place in s[20..20 + digits].iter_mut().rev() {
                *place = b'0' + (value % 10) as u8;
                value /= 10;
            }
            end = 20 + digits;
        }
        let (hours, minutes) = (ahead / 3600, ahead / 60 % 60);
        s[end..end + 6].copy_from_slice(&[
            if offset < 0 { b'-' } else { b'+' },
            b'0' + (hours / 10) as u8,
            b'0' + (hours % 10) as u8,
            b':',
            b'0' + (minutes / 10) as u8,
            b'0' + (minutes % 10) as u8,
        ]);
        std::str::from_utf8(&s[..end + 6]).expect("digits and punctuation").to_owned()
    }

    pub fn to_rfc3339_opts(&self, secform: SecondsFormat, use_z: bool) -> String {
        let local = self.naive_local();
        let frac = local.time().frac() % 1_000_000_000;
        let mut s = format!("{}T{}", local.date(), local.format("%H:%M:%S"));
        match secform {
            SecondsFormat::Secs => {}
            SecondsFormat::Millis => s.push_str(&format!(".{:03}", frac / 1_000_000)),
            SecondsFormat::Micros => s.push_str(&format!(".{:06}", frac / 1000)),
            SecondsFormat::Nanos => s.push_str(&format!(".{frac:09}")),
            SecondsFormat::AutoSi => {
                if frac == 0 {
                } else if frac.is_multiple_of(1_000_000) {
                    s.push_str(&format!(".{:03}", frac / 1_000_000))
                } else if frac.is_multiple_of(1000) {
                    s.push_str(&format!(".{:06}", frac / 1000))
                } else {
                    s.push_str(&format!(".{frac:09}"))
                }
            }
        }
        let off = self.offset.fix();
        if use_z && off.local_minus_utc() == 0 {
            s.push('Z');
        } else {
            s.push_str(&off.to_string());
        }
        s
    }

    pub fn to_rfc2822(&self) -> String {
        let local = self.naive_local();
        let off = self.offset.fix().local_minus_utc();
        let sign = if off < 0 { '-' } else { '+' };
        let a = off.unsigned_abs();
        format!("{} {sign}{:02}{:02}", local.format("%a, %-d %b %Y %H:%M:%S"), a / 3600, a / 60 % 60)
    }

    pub fn years_since(&self, base: Self) -> Option<u32> {
        self.date_naive().years_since(base.date_naive())
    }
}

impl<Tz: TimeZone> Datelike for DateTime<Tz> {
    fn year(&self) -> i32 {
        self.naive_local().year()
    }
    fn month(&self) -> u32 {
        self.naive_local().month()
    }
    fn day(&self) -> u32 {
        self.naive_local().day()
    }
    fn ordinal(&self) -> u32 {
        self.naive_local().ordinal()
    }
    fn weekday(&self) -> Weekday {
        self.naive_local().weekday()
    }
    fn with_year(&self, v: i32) -> Option<Self> {
        Tz::from_offset(&self.offset).from_local_datetime(&self.naive_local().with_year(v)?).single()
    }
    fn with_month(&self, v: u32) -> Option<Self> {
        Tz::from_offset(&self.offset).from_local_datetime(&self.naive_local().with_month(v)?).single()
    }
    fn with_day(&self, v: u32) -> Option<Self> {
        Tz::from_offset(&self.offset).from_local_datetime(&self.naive_local().with_day(v)?).single()
    }
    fn with_ordinal(&self, v: u32) -> Option<Self> {
        Tz::from_offset(&self.offset).from_local_datetime(&self.naive_local().with_ordinal(v)?).single()
    }
}

impl<Tz: TimeZone> Timelike for DateTime<Tz> {
    fn hour(&self) -> u32 {
        self.naive_local().hour()
    }
    fn minute(&self) -> u32 {
        self.naive_local().minute()
    }
    fn second(&self) -> u32 {
        self.naive_local().second()
    }
    fn nanosecond(&self) -> u32 {
        self.naive_local().nanosecond()
    }
    fn with_hour(&self, v: u32) -> Option<Self> {
        Tz::from_offset(&self.offset).from_local_datetime(&self.naive_local().with_hour(v)?).single()
    }
    fn with_minute(&self, v: u32) -> Option<Self> {
        Tz::from_offset(&self.offset).from_local_datetime(&self.naive_local().with_minute(v)?).single()
    }
    fn with_second(&self, v: u32) -> Option<Self> {
        Tz::from_offset(&self.offset).from_local_datetime(&self.naive_local().with_second(v)?).single()
    }
    fn with_nanosecond(&self, v: u32) -> Option<Self> {
        Tz::from_offset(&self.offset).from_local_datetime(&self.naive_local().with_nanosecond(v)?).single()
    }
}

impl<Tz: TimeZone, Tz2: TimeZone> PartialEq<DateTime<Tz2>> for DateTime<Tz> {
    fn eq(&self, other: &DateTime<Tz2>) -> bool {
        self.utc == other.utc
    }
}

impl<Tz: TimeZone> Eq for DateTime<Tz> {}

impl<Tz: TimeZone, Tz2: TimeZone> PartialOrd<DateTime<Tz2>> for DateTime<Tz> {
    fn partial_cmp(&self, other: &DateTime<Tz2>) -> Option<Ordering> {
        self.utc.partial_cmp(&other.utc)
    }
}

impl<Tz: TimeZone> Ord for DateTime<Tz> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.utc.cmp(&other.utc)
    }
}

impl<Tz: TimeZone> Hash for DateTime<Tz> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.utc.hash(state)
    }
}

impl<Tz: TimeZone> std::ops::Add<TimeDelta> for DateTime<Tz> {
    type Output = DateTime<Tz>;
    fn add(self, d: TimeDelta) -> DateTime<Tz> {
        self.checked_add_signed(d).expect("`DateTime + TimeDelta` overflowed")
    }
}

impl<Tz: TimeZone> std::ops::Sub<TimeDelta> for DateTime<Tz> {
    type Output = DateTime<Tz>;
    fn sub(self, d: TimeDelta) -> DateTime<Tz> {
        self.checked_sub_signed(d).expect("`DateTime - TimeDelta` overflowed")
    }
}

impl<Tz: TimeZone> std::ops::AddAssign<TimeDelta> for DateTime<Tz> {
    fn add_assign(&mut self, d: TimeDelta) {
        *self = self.clone() + d;
    }
}

impl<Tz: TimeZone> std::ops::SubAssign<TimeDelta> for DateTime<Tz> {
    fn sub_assign(&mut self, d: TimeDelta) {
        *self = self.clone() - d;
    }
}

impl<Tz: TimeZone> std::ops::Sub<DateTime<Tz>> for DateTime<Tz> {
    type Output = TimeDelta;
    fn sub(self, o: DateTime<Tz>) -> TimeDelta {
        self.utc.signed_duration_since(o.utc)
    }
}

impl<Tz: TimeZone> std::ops::Sub<&DateTime<Tz>> for DateTime<Tz> {
    type Output = TimeDelta;
    fn sub(self, o: &DateTime<Tz>) -> TimeDelta {
        self.utc.signed_duration_since(o.utc)
    }
}

impl<Tz: TimeZone> std::ops::Add<crate::Days> for DateTime<Tz> {
    type Output = DateTime<Tz>;
    fn add(self, d: crate::Days) -> DateTime<Tz> {
        self.checked_add_days(d).expect("`DateTime + Days` out of range")
    }
}

impl<Tz: TimeZone> std::ops::Sub<crate::Days> for DateTime<Tz> {
    type Output = DateTime<Tz>;
    fn sub(self, d: crate::Days) -> DateTime<Tz> {
        self.checked_sub_days(d).expect("`DateTime - Days` out of range")
    }
}

impl<Tz: TimeZone> std::ops::Add<crate::Months> for DateTime<Tz> {
    type Output = DateTime<Tz>;
    fn add(self, m: crate::Months) -> DateTime<Tz> {
        self.checked_add_months(m).expect("`DateTime + Months` out of range")
    }
}

impl<Tz: TimeZone> std::ops::Sub<crate::Months> for DateTime<Tz> {
    type Output = DateTime<Tz>;
    fn sub(self, m: crate::Months) -> DateTime<Tz> {
        self.checked_sub_months(m).expect("`DateTime - Months` out of range")
    }
}

impl<Tz: TimeZone> fmt::Display for DateTime<Tz>
where
    Tz::Offset: fmt::Display,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.naive_local(), self.offset)
    }
}

impl<Tz: TimeZone> fmt::Debug for DateTime<Tz> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}{:?}", self.naive_local(), self.offset)
    }
}

impl FromStr for DateTime<Utc> {
    type Err = format::ParseError;
    fn from_str(s: &str) -> ParseResult<DateTime<Utc>> {
        format::parse_rfc3339_relaxed(s.trim()).map(|d| d.with_timezone(&Utc))
    }
}

impl FromStr for DateTime<FixedOffset> {
    type Err = format::ParseError;
    fn from_str(s: &str) -> ParseResult<DateTime<FixedOffset>> {
        format::parse_rfc3339_relaxed(s.trim())
    }
}

impl FromStr for DateTime<Local> {
    type Err = format::ParseError;
    fn from_str(s: &str) -> ParseResult<DateTime<Local>> {
        format::parse_rfc3339_relaxed(s.trim()).map(|d| d.with_timezone(&Local))
    }
}

impl From<DateTime<Utc>> for DateTime<FixedOffset> {
    fn from(d: DateTime<Utc>) -> Self {
        d.fixed_offset()
    }
}

impl From<DateTime<Utc>> for DateTime<Local> {
    fn from(d: DateTime<Utc>) -> Self {
        d.with_timezone(&Local)
    }
}

impl From<DateTime<FixedOffset>> for DateTime<Utc> {
    fn from(d: DateTime<FixedOffset>) -> Self {
        d.to_utc()
    }
}

impl From<DateTime<Local>> for DateTime<Utc> {
    fn from(d: DateTime<Local>) -> Self {
        d.to_utc()
    }
}

impl From<DateTime<Local>> for DateTime<FixedOffset> {
    fn from(d: DateTime<Local>) -> Self {
        d.fixed_offset()
    }
}

impl From<std::time::SystemTime> for DateTime<Utc> {
    fn from(t: std::time::SystemTime) -> Self {
        match t.duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => Utc.timestamp_opt(d.as_secs() as i64, d.subsec_nanos()).unwrap(),
            Err(e) => {
                let d = e.duration();
                let (s, n) = (d.as_secs() as i64, d.subsec_nanos());
                if n == 0 {
                    Utc.timestamp_opt(-s, 0).unwrap()
                } else {
                    Utc.timestamp_opt(-s - 1, 1_000_000_000 - n).unwrap()
                }
            }
        }
    }
}

impl From<std::time::SystemTime> for DateTime<Local> {
    fn from(t: std::time::SystemTime) -> Self {
        DateTime::<Utc>::from(t).with_timezone(&Local)
    }
}

impl<Tz: TimeZone> From<DateTime<Tz>> for std::time::SystemTime {
    fn from(d: DateTime<Tz>) -> Self {
        let secs = d.timestamp();
        let nanos = d.timestamp_subsec_nanos();
        if secs >= 0 {
            std::time::UNIX_EPOCH + std::time::Duration::new(secs as u64, nanos)
        } else {
            std::time::UNIX_EPOCH - std::time::Duration::new(secs.unsigned_abs(), 0)
                + std::time::Duration::new(0, nanos)
        }
    }
}

impl Default for DateTime<Utc> {
    fn default() -> Self {
        DateTime::UNIX_EPOCH
    }
}

impl Default for DateTime<FixedOffset> {
    fn default() -> Self {
        DateTime::<Utc>::UNIX_EPOCH.fixed_offset()
    }
}

impl Default for DateTime<Local> {
    fn default() -> Self {
        DateTime::<Utc>::UNIX_EPOCH.with_timezone(&Local)
    }
}
