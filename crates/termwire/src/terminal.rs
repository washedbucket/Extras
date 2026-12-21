//! Raw mode, the alternate screen, clearing, scrolling and the window size.

use crate::Command;
use std::fmt;
use std::io;

pub fn enable_raw_mode() -> io::Result<()> {
    crate::sys::enable_raw_mode()
}

pub fn disable_raw_mode() -> io::Result<()> {
    crate::sys::disable_raw_mode()
}

pub fn is_raw_mode_enabled() -> io::Result<bool> {
    Ok(crate::sys::is_raw_mode_enabled())
}

/// Columns and rows.
pub fn size() -> io::Result<(u16, u16)> {
    crate::sys::size()
}

/// The window size in cells and pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowSize {
    pub rows: u16,
    pub columns: u16,
    pub width: u16,
    pub height: u16,
}

pub fn window_size() -> io::Result<WindowSize> {
    let (columns, rows) = size()?;
    Ok(WindowSize { rows, columns, width: 0, height: 0 })
}

macro_rules! plain {
    ($($name:ident $seq:literal),*) => {$(
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct $name;
        impl Command for $name {
            fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result {
                f.write_str($seq)
            }
        }
    )*};
}

plain!(EnterAlternateScreen "\x1b[?1049h", LeaveAlternateScreen "\x1b[?1049l", DisableLineWrap "\x1b[?7l", EnableLineWrap "\x1b[?7h", BeginSynchronizedUpdate "\x1b[?2026h", EndSynchronizedUpdate "\x1b[?2026l");

/// Which part of the screen `Clear` empties.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClearType {
    All,
    Purge,
    FromCursorDown,
    FromCursorUp,
    CurrentLine,
    UntilNewLine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clear(pub ClearType);

impl Command for Clear {
    fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result {
        f.write_str(match self.0 {
            ClearType::All => "\x1b[2J",
            ClearType::Purge => "\x1b[3J",
            ClearType::FromCursorDown => "\x1b[J",
            ClearType::FromCursorUp => "\x1b[1J",
            ClearType::CurrentLine => "\x1b[2K",
            ClearType::UntilNewLine => "\x1b[K",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollUp(pub u16);

impl Command for ScrollUp {
    fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result {
        if self.0 > 0 { write!(f, "\x1b[{}S", self.0) } else { Ok(()) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollDown(pub u16);

impl Command for ScrollDown {
    fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result {
        if self.0 > 0 { write!(f, "\x1b[{}T", self.0) } else { Ok(()) }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetTitle<T>(pub T);

impl<T: fmt::Display> Command for SetTitle<T> {
    fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result {
        write!(f, "\x1b]0;{}\x07", self.0)
    }
}
