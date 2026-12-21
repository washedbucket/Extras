//! Cascade's own date and time library, mirroring the part of `chrono` 0.4 the workspace uses: `DateTime` in `Utc`,
//! `Local` and `FixedOffset`, `NaiveDate`/`NaiveTime`/`NaiveDateTime`, `TimeDelta` (also `Duration`), `Weekday`,
//! `Datelike`/`Timelike`, strftime-style `format` and `parse_from_str`, RFC 3339 and RFC 2822. The local zone comes
//! from the system (localtime_r on Unix, SystemTimeToTzSpecificLocalTime on Windows) through our own FFI.
//! The common imports.

mod datetime;
mod delta;
pub mod format;
mod naive;
pub mod offset;
#[cfg(feature = "serde")]
mod serde_impls;

pub use datetime::{DateTime, SecondsFormat};
pub use delta::{OutOfRangeError, TimeDelta};
pub use format::{ParseError, ParseResult};
pub use naive::{Datelike, IsoWeek, NaiveDate, NaiveDateTime, NaiveTime, ParseWeekdayError, Timelike, Weekday};
pub use offset::{FixedOffset, Local, LocalResult, MappedLocalTime, Offset, TimeZone, Utc};

/// The old name of `TimeDelta`.
pub type Duration = TimeDelta;

/// A count of days, for calendar arithmetic that keeps the time of day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Days(pub(crate) u64);

impl Days {
    pub const fn new(n: u64) -> Days {
        Days(n)
    }
}

/// A count of months; adding one clamps the day to the target month.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Months(pub(crate) u32);

impl Months {
    pub const fn new(n: u32) -> Months {
        Months(n)
    }
}

/// A calendar month.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Month {
    January,
    February,
    March,
    April,
    May,
    June,
    July,
    August,
    September,
    October,
    November,
    December,
}

impl Month {
    pub fn number_from_month(&self) -> u32 {
        *self as u32 + 1
    }

    pub fn name(&self) -> &'static str {
        [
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
        ][*self as usize]
    }

    pub fn try_from_number(n: u32) -> Option<Month> {
        use Month::*;
        [January, February, March, April, May, June, July, August, September, October, November, December]
            .get(n.checked_sub(1)? as usize)
            .copied()
    }

    pub fn succ(&self) -> Month {
        Month::try_from_number(self.number_from_month() % 12 + 1).expect("1..=12")
    }

    pub fn pred(&self) -> Month {
        Month::try_from_number((self.number_from_month() + 10) % 12 + 1).expect("1..=12")
    }
}

pub mod prelude {
    pub use crate::{
        DateTime, Datelike, Duration, FixedOffset, Local, NaiveDate, NaiveDateTime, NaiveTime, Offset, SecondsFormat,
        TimeDelta, TimeZone, Timelike, Utc, Weekday,
    };
}
