//! Dates and times without a time zone, the weekday enum and the Datelike/Timelike traits.

use crate::TimeDelta;
use crate::format::{self, DelayedFormat, ParseResult};
use std::fmt;
use std::str::FromStr;

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's algorithm).
pub(crate) fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

pub(crate) fn is_leap(y: i64) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

pub(crate) fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if is_leap(y) {
                29
            } else {
                28
            }
        }
    }
}

const MIN_YEAR: i64 = -262_143;
const MAX_YEAR: i64 = 262_142;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Weekday {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl Weekday {
    pub fn num_days_from_monday(&self) -> u32 {
        *self as u32
    }

    pub fn number_from_monday(&self) -> u32 {
        *self as u32 + 1
    }

    pub fn num_days_from_sunday(&self) -> u32 {
        (*self as u32 + 1) % 7
    }

    pub fn number_from_sunday(&self) -> u32 {
        self.num_days_from_sunday() + 1
    }

    pub fn from_monday(n: u32) -> Weekday {
        [Weekday::Mon, Weekday::Tue, Weekday::Wed, Weekday::Thu, Weekday::Fri, Weekday::Sat, Weekday::Sun]
            [(n % 7) as usize]
    }

    pub fn succ(&self) -> Weekday {
        Weekday::from_monday(*self as u32 + 1)
    }

    pub fn pred(&self) -> Weekday {
        Weekday::from_monday(*self as u32 + 6)
    }

    pub fn name(&self) -> &'static str {
        ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"][*self as usize]
    }
}

impl fmt::Display for Weekday {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name()[..3])
    }
}

/// The weekday name was not recognised.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseWeekdayError(());

impl fmt::Display for ParseWeekdayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid weekday")
    }
}

impl std::error::Error for ParseWeekdayError {}

impl FromStr for Weekday {
    type Err = ParseWeekdayError;
    fn from_str(s: &str) -> Result<Weekday, ParseWeekdayError> {
        let l = s.to_ascii_lowercase();
        (0..7)
            .map(Weekday::from_monday)
            .find(|w| l == w.name().to_ascii_lowercase() || l == w.name()[..3].to_ascii_lowercase())
            .ok_or(ParseWeekdayError(()))
    }
}

/// Date parts.
pub trait Datelike: Sized {
    fn year(&self) -> i32;
    fn month(&self) -> u32;
    fn day(&self) -> u32;
    fn ordinal(&self) -> u32;
    fn weekday(&self) -> Weekday;
    fn with_year(&self, year: i32) -> Option<Self>;
    fn with_month(&self, month: u32) -> Option<Self>;
    fn with_day(&self, day: u32) -> Option<Self>;
    fn with_ordinal(&self, ordinal: u32) -> Option<Self>;

    fn month0(&self) -> u32 {
        self.month() - 1
    }

    fn day0(&self) -> u32 {
        self.day() - 1
    }

    fn ordinal0(&self) -> u32 {
        self.ordinal() - 1
    }

    fn year_ce(&self) -> (bool, u32) {
        let y = self.year();
        if y < 1 { (false, (1 - y) as u32) } else { (true, y as u32) }
    }

    fn iso_week(&self) -> IsoWeek {
        let (y, w) = iso_week(self.year() as i64, self.ordinal(), self.weekday());
        IsoWeek { year: y as i32, week: w }
    }

    fn num_days_from_ce(&self) -> i32 {
        (days_from_civil(self.year() as i64, self.month(), self.day()) + 719_163) as i32
    }
}

/// An ISO 8601 week: its year and number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IsoWeek {
    year: i32,
    week: u32,
}

impl IsoWeek {
    pub fn year(&self) -> i32 {
        self.year
    }

    pub fn week(&self) -> u32 {
        self.week
    }

    pub fn week0(&self) -> u32 {
        self.week - 1
    }
}

pub(crate) fn iso_week(year: i64, ordinal: u32, wd: Weekday) -> (i64, u32) {
    let w = (ordinal as i64 - wd.number_from_monday() as i64 + 10) / 7;
    if w < 1 {
        let prev = year - 1;
        let last_ord = if is_leap(prev) { 366 } else { 365 };
        let last_wd = Weekday::from_monday(((days_from_civil(prev, 12, 31) + 3).rem_euclid(7)) as u32);
        return iso_week(prev, last_ord, last_wd);
    }
    let len = if is_leap(year) { 366 } else { 365 };
    if w == 53 {
        // Week 53 exists only when 31 December falls on Thursday or later in the week.
        let dec31 = Weekday::from_monday(((days_from_civil(year, 12, 31) + 3).rem_euclid(7)) as u32);
        if dec31.number_from_monday() < 4 {
            return (year + 1, 1);
        }
    }
    let _ = len;
    (year, w as u32)
}

/// Time parts.
pub trait Timelike: Sized {
    fn hour(&self) -> u32;
    fn minute(&self) -> u32;
    fn second(&self) -> u32;
    fn nanosecond(&self) -> u32;
    fn with_hour(&self, hour: u32) -> Option<Self>;
    fn with_minute(&self, min: u32) -> Option<Self>;
    fn with_second(&self, sec: u32) -> Option<Self>;
    fn with_nanosecond(&self, nano: u32) -> Option<Self>;

    fn hour12(&self) -> (bool, u32) {
        let h = self.hour();
        let h12 = if h.is_multiple_of(12) { 12 } else { h % 12 };
        (h >= 12, h12)
    }

    fn num_seconds_from_midnight(&self) -> u32 {
        self.hour() * 3600 + self.minute() * 60 + self.second()
    }
}

/// A calendar date.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct NaiveDate {
    /// Days since 1970-01-01.
    days: i32,
}

impl NaiveDate {
    pub const MIN: NaiveDate = NaiveDate { days: -96_465_292 };
    pub const MAX: NaiveDate = NaiveDate { days: 95_026_236 };

    pub(crate) fn from_days(days: i64) -> Option<NaiveDate> {
        if days < NaiveDate::MIN.days as i64 || days > NaiveDate::MAX.days as i64 {
            return None;
        }
        Some(NaiveDate { days: days as i32 })
    }

    pub(crate) fn days(&self) -> i64 {
        self.days as i64
    }

    pub fn from_ymd_opt(year: i32, month: u32, day: u32) -> Option<NaiveDate> {
        let y = year as i64;
        if !(MIN_YEAR..=MAX_YEAR).contains(&y)
            || !(1..=12).contains(&month)
            || day == 0
            || day > days_in_month(y, month)
        {
            return None;
        }
        NaiveDate::from_days(days_from_civil(y, month, day))
    }

    #[deprecated = "use from_ymd_opt"]
    pub fn from_ymd(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).expect("invalid or out-of-range date")
    }

    pub fn from_yo_opt(year: i32, ordinal: u32) -> Option<NaiveDate> {
        let len = if is_leap(year as i64) { 366 } else { 365 };
        if ordinal == 0 || ordinal > len {
            return None;
        }
        NaiveDate::from_days(days_from_civil(year as i64, 1, 1) + ordinal as i64 - 1)
    }

    pub fn from_isoywd_opt(year: i32, week: u32, weekday: Weekday) -> Option<NaiveDate> {
        // ISO week 1 contains 4 January.
        let jan4 = days_from_civil(year as i64, 1, 4);
        let jan4_wd = (jan4 + 3).rem_euclid(7);
        let week1_monday = jan4 - jan4_wd;
        if week == 0 || week > 53 {
            return None;
        }
        NaiveDate::from_days(week1_monday + (week as i64 - 1) * 7 + weekday.num_days_from_monday() as i64)
    }

    pub fn from_num_days_from_ce_opt(days: i32) -> Option<NaiveDate> {
        NaiveDate::from_days(days as i64 - 719_163)
    }

    pub fn from_weekday_of_month_opt(year: i32, month: u32, weekday: Weekday, n: u8) -> Option<NaiveDate> {
        let first = NaiveDate::from_ymd_opt(year, month, 1)?;
        let offset =
            (weekday.num_days_from_monday() as i64 - first.weekday().num_days_from_monday() as i64).rem_euclid(7);
        let d = 1 + offset as u32 + (n as u32).checked_sub(1)? * 7;
        NaiveDate::from_ymd_opt(year, month, d)
    }

    pub(crate) fn ymd(&self) -> (i64, u32, u32) {
        civil_from_days(self.days as i64)
    }

    pub fn succ_opt(&self) -> Option<NaiveDate> {
        NaiveDate::from_days(self.days as i64 + 1)
    }

    pub fn pred_opt(&self) -> Option<NaiveDate> {
        NaiveDate::from_days(self.days as i64 - 1)
    }

    pub fn and_time(&self, time: NaiveTime) -> NaiveDateTime {
        NaiveDateTime { date: *self, time }
    }

    pub fn and_hms_opt(&self, h: u32, m: u32, s: u32) -> Option<NaiveDateTime> {
        NaiveTime::from_hms_opt(h, m, s).map(|t| self.and_time(t))
    }

    pub fn and_hms_milli_opt(&self, h: u32, m: u32, s: u32, ms: u32) -> Option<NaiveDateTime> {
        NaiveTime::from_hms_milli_opt(h, m, s, ms).map(|t| self.and_time(t))
    }

    pub fn and_hms_micro_opt(&self, h: u32, m: u32, s: u32, us: u32) -> Option<NaiveDateTime> {
        NaiveTime::from_hms_micro_opt(h, m, s, us).map(|t| self.and_time(t))
    }

    pub fn and_hms_nano_opt(&self, h: u32, m: u32, s: u32, ns: u32) -> Option<NaiveDateTime> {
        NaiveTime::from_hms_nano_opt(h, m, s, ns).map(|t| self.and_time(t))
    }

    #[deprecated = "use and_hms_opt"]
    pub fn and_hms(&self, h: u32, m: u32, s: u32) -> NaiveDateTime {
        self.and_hms_opt(h, m, s).expect("invalid time")
    }

    pub fn checked_add_signed(self, d: TimeDelta) -> Option<NaiveDate> {
        NaiveDate::from_days(self.days as i64 + d.num_days())
    }

    pub fn checked_sub_signed(self, d: TimeDelta) -> Option<NaiveDate> {
        NaiveDate::from_days(self.days as i64 - d.num_days())
    }

    pub fn checked_add_days(self, days: crate::Days) -> Option<NaiveDate> {
        NaiveDate::from_days(self.days as i64 + days.0 as i64)
    }

    pub fn checked_sub_days(self, days: crate::Days) -> Option<NaiveDate> {
        NaiveDate::from_days(self.days as i64 - days.0 as i64)
    }

    pub fn checked_add_months(self, months: crate::Months) -> Option<NaiveDate> {
        self.add_months(months.0 as i64)
    }

    pub fn checked_sub_months(self, months: crate::Months) -> Option<NaiveDate> {
        self.add_months(-(months.0 as i64))
    }

    /// Adds months, clamping the day to the target month's length, as chrono does.
    fn add_months(self, n: i64) -> Option<NaiveDate> {
        let (y, m, d) = self.ymd();
        let total = y * 12 + (m as i64 - 1) + n;
        let (ny, nm) = (total.div_euclid(12), (total.rem_euclid(12) + 1) as u32);
        NaiveDate::from_ymd_opt(i32::try_from(ny).ok()?, nm, d.min(days_in_month(ny, nm)))
    }

    pub fn signed_duration_since(self, rhs: NaiveDate) -> TimeDelta {
        TimeDelta::days(self.days as i64 - rhs.days as i64)
    }

    pub fn years_since(&self, base: NaiveDate) -> Option<u32> {
        let mut years = self.year() - base.year();
        if (self.month(), self.day()) < (base.month(), base.day()) {
            years -= 1;
        }
        u32::try_from(years).ok()
    }

    pub fn iter_days(&self) -> impl Iterator<Item = NaiveDate> {
        let mut cur = Some(*self);
        std::iter::from_fn(move || {
            let d = cur?;
            cur = d.succ_opt();
            Some(d)
        })
    }

    pub fn parse_from_str(s: &str, fmt: &str) -> ParseResult<NaiveDate> {
        format::parse(s, fmt)?.to_date()
    }

    pub fn format<'a>(&self, fmt: &'a str) -> DelayedFormat<'a> {
        DelayedFormat::new(Some(*self), None, None, fmt)
    }

    pub fn leap_year(&self) -> bool {
        is_leap(self.ymd().0)
    }
}

impl Datelike for NaiveDate {
    fn year(&self) -> i32 {
        self.ymd().0 as i32
    }

    fn month(&self) -> u32 {
        self.ymd().1
    }

    fn day(&self) -> u32 {
        self.ymd().2
    }

    fn ordinal(&self) -> u32 {
        (self.days as i64 - days_from_civil(self.ymd().0, 1, 1) + 1) as u32
    }

    fn weekday(&self) -> Weekday {
        // 1970-01-01 was a Thursday.
        Weekday::from_monday(((self.days as i64 + 3).rem_euclid(7)) as u32)
    }

    fn with_year(&self, year: i32) -> Option<NaiveDate> {
        let (_, m, d) = self.ymd();
        NaiveDate::from_ymd_opt(year, m, d)
    }

    fn with_month(&self, month: u32) -> Option<NaiveDate> {
        let (y, _, d) = self.ymd();
        NaiveDate::from_ymd_opt(y as i32, month, d)
    }

    fn with_day(&self, day: u32) -> Option<NaiveDate> {
        let (y, m, _) = self.ymd();
        NaiveDate::from_ymd_opt(y as i32, m, day)
    }

    fn with_ordinal(&self, ordinal: u32) -> Option<NaiveDate> {
        NaiveDate::from_yo_opt(self.year(), ordinal)
    }
}

impl std::ops::Add<TimeDelta> for NaiveDate {
    type Output = NaiveDate;
    fn add(self, d: TimeDelta) -> NaiveDate {
        self.checked_add_signed(d).expect("`NaiveDate + TimeDelta` overflowed")
    }
}

impl std::ops::Sub<TimeDelta> for NaiveDate {
    type Output = NaiveDate;
    fn sub(self, d: TimeDelta) -> NaiveDate {
        self.checked_sub_signed(d).expect("`NaiveDate - TimeDelta` overflowed")
    }
}

impl std::ops::Sub<NaiveDate> for NaiveDate {
    type Output = TimeDelta;
    fn sub(self, o: NaiveDate) -> TimeDelta {
        self.signed_duration_since(o)
    }
}

impl std::ops::Add<crate::Days> for NaiveDate {
    type Output = NaiveDate;
    fn add(self, d: crate::Days) -> NaiveDate {
        self.checked_add_days(d).expect("`NaiveDate + Days` out of range")
    }
}

impl std::ops::Sub<crate::Days> for NaiveDate {
    type Output = NaiveDate;
    fn sub(self, d: crate::Days) -> NaiveDate {
        self.checked_sub_days(d).expect("`NaiveDate - Days` out of range")
    }
}

impl std::ops::Add<crate::Months> for NaiveDate {
    type Output = NaiveDate;
    fn add(self, m: crate::Months) -> NaiveDate {
        self.checked_add_months(m).expect("`NaiveDate + Months` out of range")
    }
}

impl fmt::Display for NaiveDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (y, m, d) = self.ymd();
        if (0..=9999).contains(&y) { write!(f, "{y:04}-{m:02}-{d:02}") } else { write!(f, "{y:+05}-{m:02}-{d:02}") }
    }
}

impl fmt::Debug for NaiveDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl FromStr for NaiveDate {
    type Err = format::ParseError;
    fn from_str(s: &str) -> ParseResult<NaiveDate> {
        NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d")
    }
}

/// A time of day with nanoseconds (a nanosecond count of a second or more marks a leap second).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct NaiveTime {
    secs: u32,
    frac: u32,
}

impl NaiveTime {
    pub const MIN: NaiveTime = NaiveTime { secs: 0, frac: 0 };

    pub fn from_hms_opt(h: u32, m: u32, s: u32) -> Option<NaiveTime> {
        NaiveTime::from_hms_nano_opt(h, m, s, 0)
    }

    pub fn from_hms_milli_opt(h: u32, m: u32, s: u32, ms: u32) -> Option<NaiveTime> {
        NaiveTime::from_hms_nano_opt(h, m, s, ms.checked_mul(1_000_000)?)
    }

    pub fn from_hms_micro_opt(h: u32, m: u32, s: u32, us: u32) -> Option<NaiveTime> {
        NaiveTime::from_hms_nano_opt(h, m, s, us.checked_mul(1000)?)
    }

    pub fn from_hms_nano_opt(h: u32, m: u32, s: u32, ns: u32) -> Option<NaiveTime> {
        if h >= 24 || m >= 60 || s >= 60 || ns >= 2_000_000_000 {
            return None;
        }
        Some(NaiveTime { secs: h * 3600 + m * 60 + s, frac: ns })
    }

    #[deprecated = "use from_hms_opt"]
    pub fn from_hms(h: u32, m: u32, s: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(h, m, s).expect("invalid time")
    }

    pub fn from_num_seconds_from_midnight_opt(secs: u32, nano: u32) -> Option<NaiveTime> {
        if secs >= 86400 || nano >= 2_000_000_000 {
            return None;
        }
        Some(NaiveTime { secs, frac: nano })
    }

    pub fn parse_from_str(s: &str, fmt: &str) -> ParseResult<NaiveTime> {
        format::parse(s, fmt)?.to_time()
    }

    pub fn format<'a>(&self, fmt: &'a str) -> DelayedFormat<'a> {
        DelayedFormat::new(None, Some(*self), None, fmt)
    }

    pub fn signed_duration_since(self, rhs: NaiveTime) -> TimeDelta {
        TimeDelta::seconds(self.secs as i64 - rhs.secs as i64)
            + TimeDelta::nanoseconds(self.frac as i64 - rhs.frac as i64)
    }

    /// Adds a span, returning the new time and the whole seconds that wrapped past midnight.
    pub fn overflowing_add_signed(&self, d: TimeDelta) -> (NaiveTime, i64) {
        let total = self.secs as i128 * 1_000_000_000
            + self.frac.min(999_999_999) as i128
            + d.num_nanoseconds().map(|n| n as i128).unwrap_or(d.num_seconds() as i128 * 1_000_000_000);
        let day = 86_400_000_000_000i128;
        let wrapped = total.rem_euclid(day);
        let days = total.div_euclid(day);
        (
            NaiveTime { secs: (wrapped / 1_000_000_000) as u32, frac: (wrapped % 1_000_000_000) as u32 },
            (days * 86400) as i64,
        )
    }

    pub(crate) fn secs(&self) -> u32 {
        self.secs
    }

    pub(crate) fn frac(&self) -> u32 {
        self.frac
    }
}

impl Timelike for NaiveTime {
    fn hour(&self) -> u32 {
        self.secs / 3600
    }

    fn minute(&self) -> u32 {
        self.secs / 60 % 60
    }

    fn second(&self) -> u32 {
        self.secs % 60
    }

    fn nanosecond(&self) -> u32 {
        self.frac
    }

    fn with_hour(&self, hour: u32) -> Option<NaiveTime> {
        (hour < 24).then(|| NaiveTime { secs: hour * 3600 + self.secs % 3600, frac: self.frac })
    }

    fn with_minute(&self, min: u32) -> Option<NaiveTime> {
        (min < 60).then(|| NaiveTime { secs: self.secs / 3600 * 3600 + min * 60 + self.secs % 60, frac: self.frac })
    }

    fn with_second(&self, sec: u32) -> Option<NaiveTime> {
        (sec < 60).then(|| NaiveTime { secs: self.secs / 60 * 60 + sec, frac: self.frac })
    }

    fn with_nanosecond(&self, nano: u32) -> Option<NaiveTime> {
        (nano < 2_000_000_000).then_some(NaiveTime { secs: self.secs, frac: nano })
    }
}

impl fmt::Display for NaiveTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (h, m, s) = (self.secs / 3600, self.secs / 60 % 60, self.secs % 60);
        let (s, frac) = if self.frac >= 1_000_000_000 { (s + 1, self.frac - 1_000_000_000) } else { (s, self.frac) };
        write!(f, "{h:02}:{m:02}:{s:02}")?;
        if frac == 0 {
            Ok(())
        } else if frac % 1_000_000 == 0 {
            write!(f, ".{:03}", frac / 1_000_000)
        } else if frac % 1000 == 0 {
            write!(f, ".{:06}", frac / 1000)
        } else {
            write!(f, ".{frac:09}")
        }
    }
}

impl fmt::Debug for NaiveTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl FromStr for NaiveTime {
    type Err = format::ParseError;
    fn from_str(s: &str) -> ParseResult<NaiveTime> {
        NaiveTime::parse_from_str(s.trim(), "%H:%M:%S%.f").or_else(|_| NaiveTime::parse_from_str(s.trim(), "%H:%M"))
    }
}

impl std::ops::Add<TimeDelta> for NaiveTime {
    type Output = NaiveTime;
    fn add(self, d: TimeDelta) -> NaiveTime {
        self.overflowing_add_signed(d).0
    }
}

impl std::ops::Sub<TimeDelta> for NaiveTime {
    type Output = NaiveTime;
    fn sub(self, d: TimeDelta) -> NaiveTime {
        self.overflowing_add_signed(-d).0
    }
}

impl std::ops::Sub<NaiveTime> for NaiveTime {
    type Output = TimeDelta;
    fn sub(self, o: NaiveTime) -> TimeDelta {
        self.signed_duration_since(o)
    }
}

/// A date and time without a zone.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct NaiveDateTime {
    date: NaiveDate,
    time: NaiveTime,
}

impl NaiveDateTime {
    pub const MIN: NaiveDateTime = NaiveDateTime { date: NaiveDate::MIN, time: NaiveTime::MIN };
    pub const UNIX_EPOCH: NaiveDateTime = NaiveDateTime { date: NaiveDate { days: 0 }, time: NaiveTime::MIN };

    pub fn new(date: NaiveDate, time: NaiveTime) -> NaiveDateTime {
        NaiveDateTime { date, time }
    }

    pub(crate) fn shifted(mut self, seconds: i32) -> NaiveDateTime {
        // An offset mostly stays within the day, where only the seconds change.
        let same_day = i64::from(self.time.secs) + i64::from(seconds);
        if (0..86400).contains(&same_day) {
            self.time.secs = same_day as u32;
            return self;
        }
        let leap = self.time.frac / 1_000_000_000 * 1_000_000_000;
        self.time.frac -= leap;
        let mut out = self + TimeDelta::seconds(i64::from(seconds));
        out.time.frac += leap;
        out
    }

    pub(crate) fn from_unix(secs: i64, nanos: u32) -> Option<NaiveDateTime> {
        let days = secs.div_euclid(86400);
        let sod = secs.rem_euclid(86400) as u32;
        Some(NaiveDateTime {
            date: NaiveDate::from_days(days)?,
            time: NaiveTime::from_num_seconds_from_midnight_opt(sod, nanos)?,
        })
    }

    #[deprecated = "use DateTime::from_timestamp"]
    pub fn from_timestamp_opt(secs: i64, nsecs: u32) -> Option<NaiveDateTime> {
        NaiveDateTime::from_unix(secs, nsecs)
    }

    pub fn date(&self) -> NaiveDate {
        self.date
    }

    pub fn time(&self) -> NaiveTime {
        self.time
    }

    pub(crate) fn unix_seconds(&self) -> i64 {
        self.date.days() * 86400 + self.time.secs() as i64
    }

    #[deprecated = "use and_utc().timestamp()"]
    pub fn timestamp(&self) -> i64 {
        self.unix_seconds()
    }

    pub fn and_utc(&self) -> crate::DateTime<crate::Utc> {
        crate::DateTime::from_naive_utc_and_offset(*self, crate::Utc)
    }

    pub fn and_local_timezone<Tz: crate::TimeZone>(&self, tz: Tz) -> crate::LocalResult<crate::DateTime<Tz>> {
        tz.from_local_datetime(self)
    }

    pub fn checked_add_signed(self, d: TimeDelta) -> Option<NaiveDateTime> {
        let (time, carry) = self.time.overflowing_add_signed(d);
        let date = NaiveDate::from_days(self.date.days().checked_add(carry.div_euclid(86400))?)?;
        Some(NaiveDateTime { date, time })
    }

    pub fn checked_sub_signed(self, d: TimeDelta) -> Option<NaiveDateTime> {
        self.checked_add_signed(-d)
    }

    pub fn checked_add_days(self, days: crate::Days) -> Option<NaiveDateTime> {
        Some(NaiveDateTime { date: self.date.checked_add_days(days)?, time: self.time })
    }

    pub fn checked_sub_days(self, days: crate::Days) -> Option<NaiveDateTime> {
        Some(NaiveDateTime { date: self.date.checked_sub_days(days)?, time: self.time })
    }

    pub fn checked_add_months(self, m: crate::Months) -> Option<NaiveDateTime> {
        Some(NaiveDateTime { date: self.date.checked_add_months(m)?, time: self.time })
    }

    pub fn checked_sub_months(self, m: crate::Months) -> Option<NaiveDateTime> {
        Some(NaiveDateTime { date: self.date.checked_sub_months(m)?, time: self.time })
    }

    pub fn signed_duration_since(self, rhs: NaiveDateTime) -> TimeDelta {
        TimeDelta::seconds(self.unix_seconds() - rhs.unix_seconds())
            + TimeDelta::nanoseconds(self.time.frac() as i64 - rhs.time.frac() as i64)
    }

    pub fn parse_from_str(s: &str, fmt: &str) -> ParseResult<NaiveDateTime> {
        format::parse(s, fmt)?.to_naive_datetime()
    }

    pub fn format<'a>(&self, fmt: &'a str) -> DelayedFormat<'a> {
        DelayedFormat::new(Some(self.date), Some(self.time), None, fmt)
    }
}

impl Datelike for NaiveDateTime {
    fn year(&self) -> i32 {
        self.date.year()
    }
    fn month(&self) -> u32 {
        self.date.month()
    }
    fn day(&self) -> u32 {
        self.date.day()
    }
    fn ordinal(&self) -> u32 {
        self.date.ordinal()
    }
    fn weekday(&self) -> Weekday {
        self.date.weekday()
    }
    fn with_year(&self, y: i32) -> Option<Self> {
        Some(NaiveDateTime { date: self.date.with_year(y)?, time: self.time })
    }
    fn with_month(&self, m: u32) -> Option<Self> {
        Some(NaiveDateTime { date: self.date.with_month(m)?, time: self.time })
    }
    fn with_day(&self, d: u32) -> Option<Self> {
        Some(NaiveDateTime { date: self.date.with_day(d)?, time: self.time })
    }
    fn with_ordinal(&self, o: u32) -> Option<Self> {
        Some(NaiveDateTime { date: self.date.with_ordinal(o)?, time: self.time })
    }
}

impl Timelike for NaiveDateTime {
    fn hour(&self) -> u32 {
        self.time.hour()
    }
    fn minute(&self) -> u32 {
        self.time.minute()
    }
    fn second(&self) -> u32 {
        self.time.second()
    }
    fn nanosecond(&self) -> u32 {
        self.time.nanosecond()
    }
    fn with_hour(&self, v: u32) -> Option<Self> {
        Some(NaiveDateTime { date: self.date, time: self.time.with_hour(v)? })
    }
    fn with_minute(&self, v: u32) -> Option<Self> {
        Some(NaiveDateTime { date: self.date, time: self.time.with_minute(v)? })
    }
    fn with_second(&self, v: u32) -> Option<Self> {
        Some(NaiveDateTime { date: self.date, time: self.time.with_second(v)? })
    }
    fn with_nanosecond(&self, v: u32) -> Option<Self> {
        Some(NaiveDateTime { date: self.date, time: self.time.with_nanosecond(v)? })
    }
}

impl std::ops::Add<TimeDelta> for NaiveDateTime {
    type Output = NaiveDateTime;
    fn add(self, d: TimeDelta) -> NaiveDateTime {
        self.checked_add_signed(d).expect("`NaiveDateTime + TimeDelta` overflowed")
    }
}

impl std::ops::Sub<TimeDelta> for NaiveDateTime {
    type Output = NaiveDateTime;
    fn sub(self, d: TimeDelta) -> NaiveDateTime {
        self.checked_sub_signed(d).expect("`NaiveDateTime - TimeDelta` overflowed")
    }
}

impl std::ops::Sub<NaiveDateTime> for NaiveDateTime {
    type Output = TimeDelta;
    fn sub(self, o: NaiveDateTime) -> TimeDelta {
        self.signed_duration_since(o)
    }
}

impl std::ops::AddAssign<TimeDelta> for NaiveDateTime {
    fn add_assign(&mut self, d: TimeDelta) {
        *self = *self + d;
    }
}

impl std::ops::SubAssign<TimeDelta> for NaiveDateTime {
    fn sub_assign(&mut self, d: TimeDelta) {
        *self = *self - d;
    }
}

impl fmt::Display for NaiveDateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.date, self.time)
    }
}

impl fmt::Debug for NaiveDateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}T{:?}", self.date, self.time)
    }
}

impl FromStr for NaiveDateTime {
    type Err = format::ParseError;
    fn from_str(s: &str) -> ParseResult<NaiveDateTime> {
        let s = s.trim();
        NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f")
            .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f"))
    }
}
