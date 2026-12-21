//! Cascade's own ZIP archives, mirroring the part of the `zip` crate the workspace uses: `ZipWriter` with
//! `SimpleFileOptions`, and `ZipArchive` for reading, with stored and deflated entries and zip64. The DEFLATE
//! encoder and decoder and the CRC-32 are our own.

mod crc32;
pub mod deflate;
pub mod inflate;
pub mod read;
pub mod result;
pub mod write;

pub use crc32::{Crc32, checksum as crc32};
pub use read::ZipArchive;
pub use write::ZipWriter;

/// How an entry's data is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum CompressionMethod {
    Stored,
    #[default]
    Deflated,
    Unsupported(u16),
}

impl CompressionMethod {
    pub const STORE: CompressionMethod = CompressionMethod::Stored;
    pub const DEFLATE: CompressionMethod = CompressionMethod::Deflated;

    pub fn from_u16(v: u16) -> CompressionMethod {
        match v {
            0 => CompressionMethod::Stored,
            8 => CompressionMethod::Deflated,
            n => CompressionMethod::Unsupported(n),
        }
    }

    pub fn to_u16(self) -> u16 {
        match self {
            CompressionMethod::Stored => 0,
            CompressionMethod::Deflated => 8,
            CompressionMethod::Unsupported(n) => n,
        }
    }
}

/// An MS-DOS timestamp, as ZIP stores it (two-second resolution, years 1980 to 2107).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DateTime {
    year: u16,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
    second: u8,
}

impl Default for DateTime {
    fn default() -> Self {
        DateTime { year: 1980, month: 1, day: 1, hour: 0, minute: 0, second: 0 }
    }
}

/// The date or time is outside what a ZIP timestamp can hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateTimeRangeError;

impl std::fmt::Display for DateTimeRangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a date or time is out of the MS-DOS range")
    }
}

impl std::error::Error for DateTimeRangeError {}

impl DateTime {
    pub fn from_date_and_time(
        year: u16,
        month: u8,
        day: u8,
        hour: u8,
        minute: u8,
        second: u8,
    ) -> Result<DateTime, DateTimeRangeError> {
        if (1980..=2107).contains(&year)
            && (1..=12).contains(&month)
            && (1..=31).contains(&day)
            && hour < 24
            && minute < 60
            && second <= 60
        {
            Ok(DateTime { year, month, day, hour, minute, second })
        } else {
            Err(DateTimeRangeError)
        }
    }

    pub fn from_msdos(date: u16, time: u16) -> DateTime {
        DateTime {
            year: 1980 + (date >> 9),
            month: ((date >> 5) & 0xf) as u8,
            day: (date & 0x1f) as u8,
            hour: (time >> 11) as u8,
            minute: ((time >> 5) & 0x3f) as u8,
            second: ((time & 0x1f) * 2) as u8,
        }
    }

    pub fn timepart(&self) -> u16 {
        (self.hour as u16) << 11 | (self.minute as u16) << 5 | (self.second as u16 / 2)
    }

    pub fn datepart(&self) -> u16 {
        (self.year - 1980) << 9 | (self.month as u16) << 5 | self.day as u16
    }

    pub fn year(&self) -> u16 {
        self.year
    }

    pub fn month(&self) -> u8 {
        self.month
    }

    pub fn day(&self) -> u8 {
        self.day
    }

    pub fn hour(&self) -> u8 {
        self.hour
    }

    pub fn minute(&self) -> u8 {
        self.minute
    }

    pub fn second(&self) -> u8 {
        self.second
    }

    /// The current UTC time, clamped into the ZIP range.
    pub fn now_utc() -> DateTime {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
        let days = secs.div_euclid(86_400);
        let rem = secs.rem_euclid(86_400);
        // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
        let year = (yoe + era * 400 + (month <= 2) as i64).clamp(1980, 2107) as u16;
        DateTime {
            year,
            month,
            day,
            hour: (rem / 3600) as u8,
            minute: (rem % 3600 / 60) as u8,
            second: (rem % 60) as u8,
        }
    }
}
