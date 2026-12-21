//! strftime-style formatting and parsing, RFC 3339 and RFC 2822.
//! The format specifiers are documented on `DelayedFormat`; this module exists for path compatibility.

use crate::DateTime;
use crate::naive::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike, Weekday, days_in_month};
use crate::offset::{FixedOffset, TimeZone};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ParseErrorKind {
    OutOfRange,
    Impossible,
    NotEnough,
    Invalid,
    TooShort,
    TooLong,
    BadFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ParseError(pub(crate) ParseErrorKind);

impl ParseError {
    pub fn kind(&self) -> ParseErrorKind {
        self.0
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.0 {
            ParseErrorKind::OutOfRange => "input is out of range",
            ParseErrorKind::Impossible => "no possible date and time matching input",
            ParseErrorKind::NotEnough => "input is not enough for unique date and time",
            ParseErrorKind::Invalid => "input contains invalid characters",
            ParseErrorKind::TooShort => "premature end of input",
            ParseErrorKind::TooLong => "trailing input",
            ParseErrorKind::BadFormat => "bad or unsupported format string",
        })
    }
}

impl std::error::Error for ParseError {}

pub type ParseResult<T> = Result<T, ParseError>;

fn e(k: ParseErrorKind) -> ParseError {
    ParseError(k)
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// A format bound to a value; `to_string()` or `{}` renders it.
pub struct DelayedFormat<'a> {
    date: Option<NaiveDate>,
    time: Option<NaiveTime>,
    /// The offset and its zone name for `%Z`.
    offset: Option<(FixedOffset, String)>,
    fmt: &'a str,
}

impl<'a> DelayedFormat<'a> {
    pub(crate) fn new(
        date: Option<NaiveDate>,
        time: Option<NaiveTime>,
        offset: Option<(FixedOffset, String)>,
        fmt: &'a str,
    ) -> Self {
        DelayedFormat { date, time, offset, fmt }
    }
}

fn pad(out: &mut String, v: i64, width: usize, padding: Option<char>) {
    match padding {
        None => out.push_str(&v.to_string()),
        Some(' ') => out.push_str(&format!("{v:>width$}")),
        _ => {
            if v < 0 {
                out.push_str(&format!("-{:0width$}", -v, width = width.saturating_sub(1)));
            } else {
                out.push_str(&format!("{v:0width$}"));
            }
        }
    }
}

impl fmt::Display for DelayedFormat<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = String::new();
        let mut chars = self.fmt.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '%' {
                out.push(c);
                continue;
            }
            // Padding flags: %-d (none), %_d (spaces), %0d (zeros).
            let mut padding: Option<Option<char>> = None;
            if let Some(&p) = chars.peek()
                && matches!(p, '-' | '_' | '0')
            {
                padding = Some(match p {
                    '-' => None,
                    '_' => Some(' '),
                    _ => Some('0'),
                });
                chars.next();
            }
            let pd = |default: Option<char>| padding.unwrap_or(default);
            let mut spec = chars.next().ok_or(fmt::Error)?;
            // %.3f, %.6f, %.9f, %.f, %3f, %:z, %::z, %#z
            let mut prefix = String::new();
            while matches!(spec, '.' | ':' | '#' | '3' | '6' | '9') {
                prefix.push(spec);
                spec = chars.next().ok_or(fmt::Error)?;
            }
            let d = self.date;
            let t = self.time;
            let need_d = || d.ok_or(fmt::Error);
            let need_t = || t.ok_or(fmt::Error);
            match spec {
                'Y' => pad(&mut out, need_d()?.year() as i64, 4, pd(Some('0'))),
                'C' => pad(&mut out, (need_d()?.year() as i64).div_euclid(100), 2, pd(Some('0'))),
                'y' => pad(&mut out, (need_d()?.year() as i64).rem_euclid(100), 2, pd(Some('0'))),
                'm' => pad(&mut out, need_d()?.month() as i64, 2, pd(Some('0'))),
                'b' | 'h' => out.push_str(&MONTHS[need_d()?.month() as usize - 1][..3]),
                'B' => out.push_str(MONTHS[need_d()?.month() as usize - 1]),
                'd' => pad(&mut out, need_d()?.day() as i64, 2, pd(Some('0'))),
                'e' => pad(&mut out, need_d()?.day() as i64, 2, pd(Some(' '))),
                'a' => out.push_str(&need_d()?.weekday().name()[..3]),
                'A' => out.push_str(need_d()?.weekday().name()),
                'w' => out.push_str(&need_d()?.weekday().num_days_from_sunday().to_string()),
                'u' => out.push_str(&need_d()?.weekday().number_from_monday().to_string()),
                'j' => pad(&mut out, need_d()?.ordinal() as i64, 3, pd(Some('0'))),
                'U' => {
                    let dd = need_d()?;
                    pad(
                        &mut out,
                        (dd.ordinal() as i64 - 1 - dd.weekday().num_days_from_sunday() as i64 + 7) / 7,
                        2,
                        pd(Some('0')),
                    )
                }
                'W' => {
                    let dd = need_d()?;
                    pad(
                        &mut out,
                        (dd.ordinal() as i64 - 1 - dd.weekday().num_days_from_monday() as i64 + 7) / 7,
                        2,
                        pd(Some('0')),
                    )
                }
                'G' => pad(&mut out, need_d()?.iso_week().year() as i64, 4, pd(Some('0'))),
                'g' => pad(&mut out, (need_d()?.iso_week().year() as i64).rem_euclid(100), 2, pd(Some('0'))),
                'V' => pad(&mut out, need_d()?.iso_week().week() as i64, 2, pd(Some('0'))),
                'D' | 'x' => {
                    let dd = need_d()?;
                    out.push_str(&format!(
                        "{:02}/{:02}/{:02}",
                        dd.month(),
                        dd.day(),
                        (dd.year() as i64).rem_euclid(100)
                    ));
                }
                'F' => out.push_str(&need_d()?.to_string()),
                'v' => {
                    let dd = need_d()?;
                    out.push_str(&format!(
                        "{:>2}-{}-{:04}",
                        dd.day(),
                        &MONTHS[dd.month() as usize - 1][..3],
                        dd.year()
                    ));
                }
                'H' => pad(&mut out, need_t()?.hour() as i64, 2, pd(Some('0'))),
                'k' => pad(&mut out, need_t()?.hour() as i64, 2, pd(Some(' '))),
                'I' => pad(&mut out, need_t()?.hour12().1 as i64, 2, pd(Some('0'))),
                'l' => pad(&mut out, need_t()?.hour12().1 as i64, 2, pd(Some(' '))),
                'P' => out.push_str(if need_t()?.hour12().0 { "pm" } else { "am" }),
                'p' => out.push_str(if need_t()?.hour12().0 { "PM" } else { "AM" }),
                'M' => pad(&mut out, need_t()?.minute() as i64, 2, pd(Some('0'))),
                'S' => pad(
                    &mut out,
                    (need_t()?.second() + need_t()?.nanosecond() / 1_000_000_000) as i64,
                    2,
                    pd(Some('0')),
                ),
                'f' => {
                    let ns = need_t()?.nanosecond() % 1_000_000_000;
                    match prefix.as_str() {
                        "" => out.push_str(&format!("{ns:09}")),
                        "." => {
                            if ns == 0 {
                            } else if ns % 1_000_000 == 0 {
                                out.push_str(&format!(".{:03}", ns / 1_000_000));
                            } else if ns % 1000 == 0 {
                                out.push_str(&format!(".{:06}", ns / 1000));
                            } else {
                                out.push_str(&format!(".{ns:09}"));
                            }
                        }
                        ".3" => out.push_str(&format!(".{:03}", ns / 1_000_000)),
                        ".6" => out.push_str(&format!(".{:06}", ns / 1000)),
                        ".9" => out.push_str(&format!(".{ns:09}")),
                        "3" => out.push_str(&format!("{:03}", ns / 1_000_000)),
                        "6" => out.push_str(&format!("{:06}", ns / 1000)),
                        "9" => out.push_str(&format!("{ns:09}")),
                        _ => return Err(fmt::Error),
                    }
                }
                'R' => {
                    let tt = need_t()?;
                    out.push_str(&format!("{:02}:{:02}", tt.hour(), tt.minute()));
                }
                'T' | 'X' => {
                    let tt = need_t()?;
                    out.push_str(&format!("{:02}:{:02}:{:02}", tt.hour(), tt.minute(), tt.second()));
                }
                'r' => {
                    let tt = need_t()?;
                    out.push_str(&format!(
                        "{:02}:{:02}:{:02} {}",
                        tt.hour12().1,
                        tt.minute(),
                        tt.second(),
                        if tt.hour12().0 { "PM" } else { "AM" }
                    ));
                }
                'c' => {
                    let (dd, tt) = (need_d()?, need_t()?);
                    out.push_str(&format!(
                        "{} {} {:>2} {:02}:{:02}:{:02} {}",
                        &dd.weekday().name()[..3],
                        &MONTHS[dd.month() as usize - 1][..3],
                        dd.day(),
                        tt.hour(),
                        tt.minute(),
                        tt.second(),
                        dd.year()
                    ));
                }
                'z' => {
                    let (off, _) = self.offset.as_ref().ok_or(fmt::Error)?;
                    let s = off.local_minus_utc();
                    let sign = if s < 0 { '-' } else { '+' };
                    let a = s.unsigned_abs();
                    match prefix.as_str() {
                        ":" => out.push_str(&format!("{sign}{:02}:{:02}", a / 3600, a / 60 % 60)),
                        "::" => out.push_str(&format!("{sign}{:02}:{:02}:{:02}", a / 3600, a / 60 % 60, a % 60)),
                        "#" => {
                            if a % 3600 == 0 {
                                out.push_str(&format!("{sign}{:02}", a / 3600))
                            } else {
                                out.push_str(&format!("{sign}{:02}{:02}", a / 3600, a / 60 % 60))
                            }
                        }
                        _ => out.push_str(&format!("{sign}{:02}{:02}", a / 3600, a / 60 % 60)),
                    }
                }
                'Z' => {
                    let (off, name) = self.offset.as_ref().ok_or(fmt::Error)?;
                    if name == "Utc" { out.push_str("UTC") } else { out.push_str(&off.to_string()) }
                }
                's' => {
                    let (dd, tt) = (need_d()?, need_t()?);
                    let local = dd.and_time(tt).unix_seconds();
                    let off = self.offset.as_ref().map_or(0, |(o, _)| o.local_minus_utc() as i64);
                    out.push_str(&(local - off).to_string());
                }
                't' => out.push('\t'),
                'n' => out.push('\n'),
                '%' => out.push('%'),
                _ => return Err(fmt::Error),
            }
        }
        f.write_str(&out)
    }
}

/// The fields a parse found.
#[derive(Debug, Default, Clone)]
pub struct Parsed {
    year: Option<i64>,
    year_mod_100: Option<i64>,
    century: Option<i64>,
    month: Option<u32>,
    day: Option<u32>,
    ordinal: Option<u32>,
    weekday: Option<Weekday>,
    hour: Option<u32>,
    hour12: Option<u32>,
    pm: Option<bool>,
    minute: Option<u32>,
    second: Option<u32>,
    nanosecond: Option<u32>,
    offset: Option<i32>,
    timestamp: Option<i64>,
}

impl Parsed {
    fn year(&self) -> Option<i64> {
        self.year.or_else(|| {
            let y = self.year_mod_100?;
            Some(match self.century {
                Some(c) => c * 100 + y,
                None => {
                    if y < 70 {
                        2000 + y
                    } else {
                        1900 + y
                    }
                }
            })
        })
    }

    pub(crate) fn to_date(&self) -> ParseResult<NaiveDate> {
        if let Some(ts) = self.timestamp {
            let local = ts + self.offset.unwrap_or(0) as i64;
            return NaiveDateTime::from_unix(local, 0).map(|d| d.date()).ok_or(e(ParseErrorKind::OutOfRange));
        }
        let y = self.year().ok_or(e(ParseErrorKind::NotEnough))?;
        let y = i32::try_from(y).map_err(|_| e(ParseErrorKind::OutOfRange))?;
        let date = match (self.month, self.day, self.ordinal) {
            (Some(m), Some(d), _) => NaiveDate::from_ymd_opt(y, m, d).ok_or(e(ParseErrorKind::OutOfRange))?,
            (_, _, Some(o)) => NaiveDate::from_yo_opt(y, o).ok_or(e(ParseErrorKind::OutOfRange))?,
            _ => return Err(e(ParseErrorKind::NotEnough)),
        };
        if let Some(m) = self.month
            && self.day.is_some_and(|d| d > days_in_month(y as i64, m))
        {
            return Err(e(ParseErrorKind::OutOfRange));
        }
        if self.weekday.is_some_and(|w| w != date.weekday()) {
            return Err(e(ParseErrorKind::Impossible));
        }
        Ok(date)
    }

    pub(crate) fn to_time(&self) -> ParseResult<NaiveTime> {
        if let Some(ts) = self.timestamp {
            let local = ts + self.offset.unwrap_or(0) as i64;
            return NaiveDateTime::from_unix(local, self.nanosecond.unwrap_or(0))
                .map(|d| d.time())
                .ok_or(e(ParseErrorKind::OutOfRange));
        }
        let hour = match (self.hour, self.hour12, self.pm) {
            (Some(h), _, _) => h,
            (None, Some(h), Some(pm)) => h % 12 + if pm { 12 } else { 0 },
            (None, Some(h), None) => h,
            _ => return Err(e(ParseErrorKind::NotEnough)),
        };
        let minute = self.minute.ok_or(e(ParseErrorKind::NotEnough))?;
        let second = self.second.unwrap_or(0);
        // A leap second (60) becomes 59 plus a second of nanoseconds, as chrono stores it.
        let (second, extra) = if second == 60 { (59, 1_000_000_000) } else { (second, 0) };
        NaiveTime::from_hms_nano_opt(hour, minute, second, self.nanosecond.unwrap_or(0) + extra)
            .ok_or(e(ParseErrorKind::OutOfRange))
    }

    pub(crate) fn to_naive_datetime(&self) -> ParseResult<NaiveDateTime> {
        if let Some(ts) = self.timestamp {
            let local = ts + self.offset.unwrap_or(0) as i64;
            return NaiveDateTime::from_unix(local, self.nanosecond.unwrap_or(0)).ok_or(e(ParseErrorKind::OutOfRange));
        }
        Ok(self.to_date()?.and_time(self.to_time()?))
    }

    pub(crate) fn to_datetime(&self) -> ParseResult<DateTime<FixedOffset>> {
        let off = self.offset.ok_or(e(ParseErrorKind::NotEnough))?;
        let fixed = FixedOffset::east_opt(off).ok_or(e(ParseErrorKind::OutOfRange))?;
        let local = self.to_naive_datetime()?;
        fixed.from_local_datetime(&local).single().ok_or(e(ParseErrorKind::Impossible))
    }
}

struct Input<'a> {
    s: &'a str,
}

impl<'a> Input<'a> {
    fn number(&mut self, min: usize, max: usize, signed: bool) -> ParseResult<i64> {
        let b = self.s.as_bytes();
        let mut i = 0;
        let neg = signed && b.first() == Some(&b'-');
        if signed && matches!(b.first(), Some(b'-' | b'+')) {
            i += 1;
        }
        let start = i;
        while i < b.len() && i - start < max && b[i].is_ascii_digit() {
            i += 1;
        }
        if i - start < min {
            return Err(e(if b.len() <= start { ParseErrorKind::TooShort } else { ParseErrorKind::Invalid }));
        }
        let v = b[start..i]
            .iter()
            .try_fold(0i64, |v, &d| v.checked_mul(10)?.checked_add(i64::from(d - b'0')))
            .ok_or(e(ParseErrorKind::OutOfRange))?;
        self.s = &self.s[i..];
        Ok(if neg { -v } else { v })
    }

    fn word<'w>(&mut self, words: impl Iterator<Item = (usize, &'w str)>) -> ParseResult<usize> {
        let lower = self.s.to_ascii_lowercase();
        let mut best: Option<(usize, usize)> = None;
        for (i, w) in words {
            let wl = w.to_ascii_lowercase();
            if lower.starts_with(&wl) && best.is_none_or(|(_, len)| wl.len() > len) {
                best = Some((i, wl.len()));
            }
        }
        let (i, len) = best.ok_or(e(ParseErrorKind::Invalid))?;
        self.s = &self.s[len..];
        Ok(i)
    }

    fn literal(&mut self, c: char) -> ParseResult<()> {
        match self.s.strip_prefix(c) {
            Some(rest) => {
                self.s = rest;
                Ok(())
            }
            None => Err(e(if self.s.is_empty() { ParseErrorKind::TooShort } else { ParseErrorKind::Invalid })),
        }
    }

    fn skip_space(&mut self) {
        self.s = self.s.trim_start();
    }
}

/// `+hh:mm`, `+hhmm`, `+hh`, `Z`, `UTC`; returns seconds east.
pub(crate) fn parse_offset(s: &str) -> Option<i32> {
    let mut input = Input { s };
    let v = offset(&mut input, true).ok()?;
    input.s.is_empty().then_some(v)
}

fn offset(input: &mut Input<'_>, allow_z: bool) -> ParseResult<i32> {
    if allow_z {
        for z in ["UTC", "GMT", "Z", "z"] {
            if let Some(rest) = input.s.strip_prefix(z) {
                input.s = rest;
                return Ok(0);
            }
        }
    }
    let sign = match input.s.chars().next() {
        Some('+') => 1,
        Some('-') | Some('−') => -1,
        _ => return Err(e(ParseErrorKind::Invalid)),
    };
    input.s = &input.s[input.s.chars().next().unwrap().len_utf8()..];
    let h = input.number(2, 2, false)?;
    let _ = input.literal(':');
    let m = if input.s.starts_with(|c: char| c.is_ascii_digit()) { input.number(2, 2, false)? } else { 0 };
    if h > 23 || m > 59 {
        return Err(e(ParseErrorKind::OutOfRange));
    }
    Ok(sign * (h as i32 * 3600 + m as i32 * 60))
}

pub(crate) fn parse(s: &str, fmt: &str) -> ParseResult<Parsed> {
    let (p, rest) = parse_prefix(s, fmt)?;
    if !rest.is_empty() {
        return Err(e(ParseErrorKind::TooLong));
    }
    Ok(p)
}

pub(crate) fn parse_prefix<'a>(s: &'a str, fmt: &str) -> ParseResult<(Parsed, &'a str)> {
    let mut p = Parsed::default();
    let mut input = Input { s };
    let mut chars = fmt.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_whitespace() {
            input.skip_space();
            continue;
        }
        if c != '%' {
            input.literal(c)?;
            continue;
        }
        let mut spec = chars.next().ok_or(e(ParseErrorKind::BadFormat))?;
        if matches!(spec, '-' | '_' | '0') {
            spec = chars.next().ok_or(e(ParseErrorKind::BadFormat))?;
        }
        let mut prefix = String::new();
        while matches!(spec, '.' | ':' | '#' | '3' | '6' | '9') {
            prefix.push(spec);
            spec = chars.next().ok_or(e(ParseErrorKind::BadFormat))?;
        }
        match spec {
            'Y' => p.year = Some(input.number(1, 9, true)?),
            'C' => p.century = Some(input.number(1, 2, false)?),
            'y' => p.year_mod_100 = Some(input.number(2, 2, false)?),
            'm' => p.month = Some(input.number(1, 2, false)? as u32),
            'b' | 'h' | 'B' => {
                let i = input.word(MONTHS.iter().enumerate().flat_map(|(i, m)| [(i, *m), (i, &m[..3])]))?;
                p.month = Some(i as u32 + 1);
            }
            'd' | 'e' => {
                input.skip_space();
                p.day = Some(input.number(1, 2, false)? as u32)
            }
            'a' | 'A' => {
                let i = input.word((0..7).flat_map(|i| {
                    let w = Weekday::from_monday(i as u32).name();
                    [(i, w), (i, &w[..3])]
                }))?;
                p.weekday = Some(Weekday::from_monday(i as u32));
            }
            'w' => p.weekday = Some(Weekday::from_monday((input.number(1, 1, false)? as u32 + 6) % 7)),
            'u' => p.weekday = Some(Weekday::from_monday(input.number(1, 1, false)? as u32 - 1)),
            'j' => p.ordinal = Some(input.number(1, 3, false)? as u32),
            'H' | 'k' => {
                input.skip_space();
                p.hour = Some(input.number(1, 2, false)? as u32)
            }
            'I' | 'l' => {
                input.skip_space();
                p.hour12 = Some(input.number(1, 2, false)? as u32)
            }
            'p' | 'P' => {
                let i = input.word([(0, "am"), (1, "pm")].into_iter())?;
                p.pm = Some(i == 1);
            }
            'M' => p.minute = Some(input.number(1, 2, false)? as u32),
            'S' => p.second = Some(input.number(1, 2, false)? as u32),
            'f' => {
                let optional = prefix.starts_with('.');
                if optional {
                    if input.s.starts_with('.') {
                        input.s = &input.s[1..];
                    } else {
                        if prefix == "." {
                            continue;
                        }
                        return Err(e(ParseErrorKind::Invalid));
                    }
                }
                let digits: String = input.s.chars().take_while(|c| c.is_ascii_digit()).collect();
                if digits.is_empty() {
                    return Err(e(ParseErrorKind::Invalid));
                }
                input.s = &input.s[digits.len()..];
                let mut ns = digits.chars().take(9).collect::<String>();
                while ns.len() < 9 {
                    ns.push('0');
                }
                p.nanosecond = Some(ns.parse().map_err(|_| e(ParseErrorKind::Invalid))?);
            }
            'z' => {
                input.skip_space();
                p.offset = Some(offset(&mut input, prefix.contains(':') || prefix.contains('#'))?);
            }
            'Z' => {
                // Zone names are read but cannot be resolved; an offset spelled this way still counts.
                let name: String = input
                    .s
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | ':' | '/' | '_'))
                    .collect();
                input.s = &input.s[name.len()..];
                if let Some(o) = parse_offset(&name) {
                    p.offset = Some(o);
                }
            }
            's' => p.timestamp = Some(input.number(1, 19, true)?),
            'T' => {
                p.hour = Some(input.number(1, 2, false)? as u32);
                input.literal(':')?;
                p.minute = Some(input.number(1, 2, false)? as u32);
                input.literal(':')?;
                p.second = Some(input.number(1, 2, false)? as u32);
            }
            'R' => {
                p.hour = Some(input.number(1, 2, false)? as u32);
                input.literal(':')?;
                p.minute = Some(input.number(1, 2, false)? as u32);
            }
            'F' => {
                p.year = Some(input.number(1, 9, true)?);
                input.literal('-')?;
                p.month = Some(input.number(1, 2, false)? as u32);
                input.literal('-')?;
                p.day = Some(input.number(1, 2, false)? as u32);
            }
            'D' | 'x' => {
                p.month = Some(input.number(1, 2, false)? as u32);
                input.literal('/')?;
                p.day = Some(input.number(1, 2, false)? as u32);
                input.literal('/')?;
                p.year_mod_100 = Some(input.number(2, 2, false)?);
            }
            't' | 'n' => input.skip_space(),
            '%' => input.literal('%')?,
            _ => return Err(e(ParseErrorKind::BadFormat)),
        }
    }
    Ok((p, input.s))
}

/// Strict RFC 3339: `YYYY-MM-DDTHH:MM:SS[.fff](Z|±hh:mm)`.
pub(crate) fn parse_rfc3339(s: &str) -> ParseResult<DateTime<FixedOffset>> {
    let b = s.as_bytes();
    if b.len() < 20
        || b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b'T' | b't' | b' ')
        || b[13] != b':'
        || b[16] != b':'
    {
        return Err(e(ParseErrorKind::Invalid));
    }
    rfc3339_fixed(b).ok_or_else(|| parse_rfc3339_relaxed(s).err().unwrap_or_else(|| e(ParseErrorKind::Invalid)))
}

fn rfc3339_fixed(b: &[u8]) -> Option<DateTime<FixedOffset>> {
    let two = |at: usize| {
        let (a, c) = (b.get(at)?.wrapping_sub(b'0'), b.get(at + 1)?.wrapping_sub(b'0'));
        (a < 10 && c < 10).then(|| u32::from(a) * 10 + u32::from(c))
    };
    let year = (two(0)? * 100 + two(2)?) as i32;
    let date = NaiveDate::from_ymd_opt(year, two(5)?, two(8)?)?;
    let (hour, minute, second) = (two(11)?, two(14)?, two(17)?);
    let (mut at, mut nanos) = (19, 0);
    if b.get(at) == Some(&b'.') {
        at += 1;
        let mut scale = 100_000_000;
        while let Some(digit) = b.get(at).map(|d| d.wrapping_sub(b'0')).filter(|d| *d < 10) {
            nanos += u32::from(digit) * scale;
            scale /= 10;
            at += 1;
        }
        if at == 20 {
            return None;
        }
    }
    let offset = match b.get(at..)? {
        [b'Z' | b'z'] => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let (hours, minutes) = (two(at + 1)?, two(at + 4)?);
            if minutes > 59 {
                return None;
            }
            let seconds = (hours * 3600 + minutes * 60) as i32;
            if *sign == b'-' { -seconds } else { seconds }
        }
        _ => return None,
    };
    let (second, leap) = if second == 60 { (59, 1_000_000_000) } else { (second, 0) };
    let time = NaiveTime::from_hms_nano_opt(hour, minute, second, nanos + leap)?;
    FixedOffset::east_opt(offset)?.from_local_datetime(&NaiveDateTime::new(date, time)).single()
}

/// RFC 3339 that also accepts a space separator, lowercase letters and missing seconds, as chrono's `FromStr`.
pub(crate) fn parse_rfc3339_relaxed(s: &str) -> ParseResult<DateTime<FixedOffset>> {
    let mut p = Parsed::default();
    let mut input = Input { s };
    p.year = Some(input.number(4, 9, true)?);
    input.literal('-')?;
    p.month = Some(input.number(2, 2, false)? as u32);
    input.literal('-')?;
    p.day = Some(input.number(2, 2, false)? as u32);
    match input.s.chars().next() {
        Some('T') | Some('t') | Some(' ') => input.s = &input.s[1..],
        _ => return Err(e(ParseErrorKind::Invalid)),
    }
    p.hour = Some(input.number(2, 2, false)? as u32);
    input.literal(':')?;
    p.minute = Some(input.number(2, 2, false)? as u32);
    if input.s.starts_with(':') {
        input.s = &input.s[1..];
        p.second = Some(input.number(2, 2, false)? as u32);
    }
    if input.s.starts_with('.') || input.s.starts_with(',') {
        input.s = &input.s[1..];
        let digits: String = input.s.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            return Err(e(ParseErrorKind::Invalid));
        }
        input.s = &input.s[digits.len()..];
        let mut ns: String = digits.chars().take(9).collect();
        while ns.len() < 9 {
            ns.push('0');
        }
        p.nanosecond = Some(ns.parse().unwrap_or(0));
    }
    input.skip_space();
    p.offset = Some(offset(&mut input, true)?);
    if !input.s.is_empty() {
        return Err(e(ParseErrorKind::TooLong));
    }
    p.to_datetime()
}

/// RFC 2822: `[Day, ]DD Mon YYYY HH:MM[:SS] zone`.
pub(crate) fn parse_rfc2822(s: &str) -> ParseResult<DateTime<FixedOffset>> {
    let s = match s.find(',') {
        Some(i) if i <= 10 => s[i + 1..].trim_start(),
        _ => s,
    };
    let mut p = Parsed::default();
    let mut input = Input { s };
    p.day = Some(input.number(1, 2, false)? as u32);
    input.skip_space();
    p.month = Some(input.word(MONTHS.iter().enumerate().map(|(i, m)| (i, &m[..3])))? as u32 + 1);
    input.skip_space();
    let y = input.number(2, 4, false)?;
    p.year = Some(if y < 50 {
        2000 + y
    } else if y < 1000 {
        1900 + y
    } else {
        y
    });
    input.skip_space();
    p.hour = Some(input.number(2, 2, false)? as u32);
    input.literal(':')?;
    p.minute = Some(input.number(2, 2, false)? as u32);
    if input.s.starts_with(':') {
        input.s = &input.s[1..];
        p.second = Some(input.number(2, 2, false)? as u32);
    }
    input.skip_space();
    let zone = input.s.trim();
    p.offset = Some(match zone {
        "UT" | "GMT" | "Z" => 0,
        "EST" => -5 * 3600,
        "EDT" => -4 * 3600,
        "CST" => -6 * 3600,
        "CDT" => -5 * 3600,
        "MST" => -7 * 3600,
        "MDT" => -6 * 3600,
        "PST" => -8 * 3600,
        "PDT" => -7 * 3600,
        other => {
            let mut i = Input { s: other };
            let o = offset(&mut i, false)?;
            if !i.s.is_empty() {
                return Err(e(ParseErrorKind::TooLong));
            }
            o
        }
    });
    p.to_datetime()
}

pub mod strftime {}
