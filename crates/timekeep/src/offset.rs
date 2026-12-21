//! Time zones: the TimeZone and Offset traits, Utc, FixedOffset, Local (from the system's zone rules through our
//! own FFI) and LocalResult.
//! localtime_r gives the offset (tm_gmtoff) in force at an instant.
//! SystemTimeToTzSpecificLocalTime converts an instant with the zone's rules for that date.

use crate::DateTime;
use crate::naive::{NaiveDate, NaiveDateTime};
use std::fmt;

/// A local time can map to one instant, two (when clocks go back) or none (when they jump forward).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LocalResult<T> {
    Single(T),
    Ambiguous(T, T),
    None,
}

pub type MappedLocalTime<T> = LocalResult<T>;

impl<T> LocalResult<T> {
    pub fn single(self) -> Option<T> {
        match self {
            LocalResult::Single(t) => Some(t),
            _ => None,
        }
    }

    pub fn earliest(self) -> Option<T> {
        match self {
            LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => Some(t),
            LocalResult::None => None,
        }
    }

    pub fn latest(self) -> Option<T> {
        match self {
            LocalResult::Single(t) | LocalResult::Ambiguous(_, t) => Some(t),
            LocalResult::None => None,
        }
    }

    pub fn map<U, F: FnMut(T) -> U>(self, mut f: F) -> LocalResult<U> {
        match self {
            LocalResult::Single(t) => LocalResult::Single(f(t)),
            LocalResult::Ambiguous(a, b) => LocalResult::Ambiguous(f(a), f(b)),
            LocalResult::None => LocalResult::None,
        }
    }

    pub fn unwrap(self) -> T {
        match self {
            LocalResult::Single(t) => t,
            LocalResult::Ambiguous(..) => panic!("Ambiguous local time"),
            LocalResult::None => panic!("No such local time"),
        }
    }
}

/// An offset from UTC.
pub trait Offset: Sized + Clone + fmt::Debug {
    fn fix(&self) -> FixedOffset;
}

/// A time zone.
pub trait TimeZone: Sized + Clone {
    type Offset: Offset;

    fn from_offset(offset: &Self::Offset) -> Self;
    fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> LocalResult<Self::Offset>;
    fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> Self::Offset;

    fn offset_from_local_date(&self, local: &NaiveDate) -> LocalResult<Self::Offset> {
        self.offset_from_local_datetime(&local.and_time(crate::NaiveTime::MIN))
    }

    fn offset_from_utc_date(&self, utc: &NaiveDate) -> Self::Offset {
        self.offset_from_utc_datetime(&utc.and_time(crate::NaiveTime::MIN))
    }

    fn with_ymd_and_hms(
        &self,
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        min: u32,
        sec: u32,
    ) -> LocalResult<DateTime<Self>> {
        match NaiveDate::from_ymd_opt(year, month, day).and_then(|d| d.and_hms_opt(hour, min, sec)) {
            Some(dt) => self.from_local_datetime(&dt),
            None => LocalResult::None,
        }
    }

    fn timestamp_opt(&self, secs: i64, nsecs: u32) -> LocalResult<DateTime<Self>> {
        match NaiveDateTime::from_unix(secs, nsecs) {
            Some(dt) => LocalResult::Single(self.from_utc_datetime(&dt)),
            None => LocalResult::None,
        }
    }

    fn timestamp_millis_opt(&self, millis: i64) -> LocalResult<DateTime<Self>> {
        self.timestamp_opt(millis.div_euclid(1000), (millis.rem_euclid(1000) * 1_000_000) as u32)
    }

    fn timestamp_nanos(&self, nanos: i64) -> DateTime<Self> {
        self.timestamp_opt(nanos.div_euclid(1_000_000_000), nanos.rem_euclid(1_000_000_000) as u32).unwrap()
    }

    #[deprecated = "use timestamp_opt"]
    fn timestamp(&self, secs: i64, nsecs: u32) -> DateTime<Self> {
        self.timestamp_opt(secs, nsecs).unwrap()
    }

    #[allow(clippy::wrong_self_convention)]
    fn from_utc_datetime(&self, utc: &NaiveDateTime) -> DateTime<Self> {
        DateTime::from_naive_utc_and_offset(*utc, self.offset_from_utc_datetime(utc))
    }

    #[allow(clippy::wrong_self_convention)]
    fn from_local_datetime(&self, local: &NaiveDateTime) -> LocalResult<DateTime<Self>> {
        self.offset_from_local_datetime(local).map(|off| {
            let utc = local.shifted(-off.fix().local_minus_utc());
            DateTime::from_naive_utc_and_offset(utc, off)
        })
    }

    fn datetime_from_str(&self, s: &str, fmt: &str) -> crate::ParseResult<DateTime<Self>> {
        let naive = NaiveDateTime::parse_from_str(s, fmt)?;
        self.from_local_datetime(&naive).single().ok_or(crate::ParseError(crate::format::ParseErrorKind::Impossible))
    }
}

/// UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Utc;

impl Utc {
    pub fn now() -> DateTime<Utc> {
        let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        Utc.timestamp_opt(d.as_secs() as i64, d.subsec_nanos()).unwrap()
    }

    #[deprecated = "use Utc::now().date_naive()"]
    pub fn today() -> NaiveDate {
        Utc::now().date_naive()
    }
}

impl Offset for Utc {
    fn fix(&self) -> FixedOffset {
        FixedOffset { secs: 0 }
    }
}

impl TimeZone for Utc {
    type Offset = Utc;
    fn from_offset(_: &Utc) -> Utc {
        Utc
    }
    fn offset_from_local_datetime(&self, _: &NaiveDateTime) -> LocalResult<Utc> {
        LocalResult::Single(Utc)
    }
    fn offset_from_utc_datetime(&self, _: &NaiveDateTime) -> Utc {
        Utc
    }
}

impl fmt::Display for Utc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UTC")
    }
}

/// A fixed offset in seconds east of UTC.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct FixedOffset {
    secs: i32,
}

impl FixedOffset {
    pub fn east_opt(secs: i32) -> Option<FixedOffset> {
        (-86_400 < secs && secs < 86_400).then_some(FixedOffset { secs })
    }

    pub fn west_opt(secs: i32) -> Option<FixedOffset> {
        FixedOffset::east_opt(-secs)
    }

    #[deprecated = "use east_opt"]
    pub fn east(secs: i32) -> FixedOffset {
        FixedOffset::east_opt(secs).expect("FixedOffset::east out of bounds")
    }

    #[deprecated = "use west_opt"]
    pub fn west(secs: i32) -> FixedOffset {
        FixedOffset::west_opt(secs).expect("FixedOffset::west out of bounds")
    }

    pub fn local_minus_utc(&self) -> i32 {
        self.secs
    }

    pub fn utc_minus_local(&self) -> i32 {
        -self.secs
    }
}

impl Offset for FixedOffset {
    fn fix(&self) -> FixedOffset {
        *self
    }
}

impl TimeZone for FixedOffset {
    type Offset = FixedOffset;
    fn from_offset(o: &FixedOffset) -> FixedOffset {
        *o
    }
    fn offset_from_local_datetime(&self, _: &NaiveDateTime) -> LocalResult<FixedOffset> {
        LocalResult::Single(*self)
    }
    fn offset_from_utc_datetime(&self, _: &NaiveDateTime) -> FixedOffset {
        *self
    }
}

impl fmt::Display for FixedOffset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = self.secs.unsigned_abs();
        let sign = if self.secs < 0 { '-' } else { '+' };
        if s.is_multiple_of(60) {
            write!(f, "{sign}{:02}:{:02}", s / 3600, s / 60 % 60)
        } else {
            write!(f, "{sign}{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
        }
    }
}

impl fmt::Debug for FixedOffset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl std::str::FromStr for FixedOffset {
    type Err = crate::ParseError;
    fn from_str(s: &str) -> crate::ParseResult<FixedOffset> {
        let secs =
            crate::format::parse_offset(s.trim()).ok_or(crate::ParseError(crate::format::ParseErrorKind::Invalid))?;
        FixedOffset::east_opt(secs).ok_or(crate::ParseError(crate::format::ParseErrorKind::OutOfRange))
    }
}

/// The system's local time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Local;

impl Local {
    pub fn now() -> DateTime<Local> {
        Utc::now().with_timezone(&Local)
    }

    #[deprecated = "use Local::now().date_naive()"]
    pub fn today() -> NaiveDate {
        Local::now().date_naive()
    }
}

impl TimeZone for Local {
    type Offset = FixedOffset;
    fn from_offset(_: &FixedOffset) -> Local {
        Local
    }

    fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> FixedOffset {
        FixedOffset { secs: sys::offset_at_utc(utc.unix_seconds()) }
    }

    fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> LocalResult<FixedOffset> {
        // Try the offsets in force a day either side; the ones that map back to this local time are the answers.
        let guess = local.unix_seconds();
        let mut offsets: Vec<i32> =
            [guess - 86_400, guess, guess + 86_400].iter().map(|&t| sys::offset_at_utc(t)).collect();
        offsets.sort_unstable();
        offsets.dedup();
        let valid: Vec<i32> =
            offsets.into_iter().filter(|&off| sys::offset_at_utc(guess - off as i64) == off).collect();
        match valid.as_slice() {
            [] => LocalResult::None,
            [one] => LocalResult::Single(FixedOffset { secs: *one }),
            [a, .., b] => {
                // The larger offset gives the earlier instant.
                LocalResult::Ambiguous(FixedOffset { secs: (*a).max(*b) }, FixedOffset { secs: (*a).min(*b) })
            }
        }
    }
}

#[cfg(unix)]
mod sys {
    use std::os::raw::{c_char, c_int, c_long};

    #[repr(C)]
    struct Tm {
        tm_sec: c_int,
        tm_min: c_int,
        tm_hour: c_int,
        tm_mday: c_int,
        tm_mon: c_int,
        tm_year: c_int,
        tm_wday: c_int,
        tm_yday: c_int,
        tm_isdst: c_int,
        tm_gmtoff: c_long,
        tm_zone: *const c_char,
    }

    unsafe extern "C" {
        fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm;
    }

    pub(super) fn offset_at_utc(t: i64) -> i32 {
        let mut tm: Tm = unsafe { std::mem::zeroed() };
        if unsafe { localtime_r(&t, &mut tm) }.is_null() {
            return 0;
        }
        tm.tm_gmtoff as i32
    }
}

#[cfg(not(any(unix, windows)))]
mod sys {
    pub fn offset_at_utc(_: i64) -> i32 {
        0
    }
}

#[cfg(windows)]
mod sys {
    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct SystemTime {
        year: u16,
        month: u16,
        weekday: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        millis: u16,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SystemTimeToTzSpecificLocalTime(tz: *const u8, utc: *const SystemTime, local: *mut SystemTime) -> i32;
    }

    pub(super) fn offset_at_utc(t: i64) -> i32 {
        let (y, m, d) = crate::naive::civil_from_days(t.div_euclid(86400));
        if !(1601..=30827).contains(&y) {
            return 0;
        }
        let sod = t.rem_euclid(86400);
        let utc = SystemTime {
            year: y as u16,
            month: m as u16,
            weekday: 0,
            day: d as u16,
            hour: (sod / 3600) as u16,
            minute: (sod / 60 % 60) as u16,
            second: (sod % 60) as u16,
            millis: 0,
        };
        let mut local = SystemTime::default();
        if unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) } == 0 {
            return 0;
        }
        let lt = crate::naive::days_from_civil(local.year as i64, local.month as u32, local.day as u32) * 86400
            + local.hour as i64 * 3600
            + local.minute as i64 * 60
            + local.second as i64;
        (lt - t) as i32
    }
}
