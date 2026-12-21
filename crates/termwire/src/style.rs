//! Colours, attributes and printing.

use crate::Command;
use std::fmt;

/// A terminal colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Color {
    Reset,
    Black,
    DarkGrey,
    Red,
    DarkRed,
    Green,
    DarkGreen,
    Yellow,
    DarkYellow,
    Blue,
    DarkBlue,
    Magenta,
    DarkMagenta,
    Cyan,
    DarkCyan,
    White,
    Grey,
    Rgb { r: u8, g: u8, b: u8 },
    AnsiValue(u8),
}

impl Color {
    /// The SGR parameters after the 38/48 prefix (or the plain code for the sixteen named colours).
    fn sgr(&self, f: &mut impl fmt::Write, foreground: bool) -> fmt::Result {
        let base = if foreground { 30 } else { 40 };
        let named = |n: u16, bright: bool| if bright { base + 60 + n } else { base + n };
        let code = match *self {
            Color::Reset => base + 9,
            Color::Black => named(0, false),
            Color::DarkRed => named(1, false),
            Color::DarkGreen => named(2, false),
            Color::DarkYellow => named(3, false),
            Color::DarkBlue => named(4, false),
            Color::DarkMagenta => named(5, false),
            Color::DarkCyan => named(6, false),
            Color::Grey => named(7, false),
            Color::DarkGrey => named(0, true),
            Color::Red => named(1, true),
            Color::Green => named(2, true),
            Color::Yellow => named(3, true),
            Color::Blue => named(4, true),
            Color::Magenta => named(5, true),
            Color::Cyan => named(6, true),
            Color::White => named(7, true),
            Color::Rgb { r, g, b } => return write!(f, "{};2;{r};{g};{b}", base + 8),
            Color::AnsiValue(v) => return write!(f, "{};5;{v}", base + 8),
        };
        write!(f, "{code}")
    }
}

/// A text attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Attribute {
    Reset,
    Bold,
    Dim,
    Italic,
    Underlined,
    SlowBlink,
    RapidBlink,
    Reverse,
    Hidden,
    CrossedOut,
    NormalIntensity,
    NoItalic,
    NoUnderline,
    NoBlink,
    NoReverse,
    NoHidden,
    NotCrossedOut,
}

impl Attribute {
    pub fn sgr(self) -> u8 {
        match self {
            Attribute::Reset => 0,
            Attribute::Bold => 1,
            Attribute::Dim => 2,
            Attribute::Italic => 3,
            Attribute::Underlined => 4,
            Attribute::SlowBlink => 5,
            Attribute::RapidBlink => 6,
            Attribute::Reverse => 7,
            Attribute::Hidden => 8,
            Attribute::CrossedOut => 9,
            Attribute::NormalIntensity => 22,
            Attribute::NoItalic => 23,
            Attribute::NoUnderline => 24,
            Attribute::NoBlink => 25,
            Attribute::NoReverse => 27,
            Attribute::NoHidden => 28,
            Attribute::NotCrossedOut => 29,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetForegroundColor(pub Color);

impl Command for SetForegroundColor {
    fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result {
        f.write_str("\x1b[")?;
        self.0.sgr(f, true)?;
        f.write_str("m")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetBackgroundColor(pub Color);

impl Command for SetBackgroundColor {
    fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result {
        f.write_str("\x1b[")?;
        self.0.sgr(f, false)?;
        f.write_str("m")
    }
}

/// Foreground and background together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetColors(pub Colors);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colors {
    pub foreground: Option<Color>,
    pub background: Option<Color>,
}

impl Command for SetColors {
    fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result {
        if let Some(c) = self.0.foreground {
            SetForegroundColor(c).write_ansi(f)?;
        }
        if let Some(c) = self.0.background {
            SetBackgroundColor(c).write_ansi(f)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetAttribute(pub Attribute);

impl Command for SetAttribute {
    fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result {
        write!(f, "\x1b[{}m", self.0.sgr())
    }
}

/// Resets colours (not attributes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResetColor;

impl Command for ResetColor {
    fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result {
        f.write_str("\x1b[39;49m")
    }
}

/// Prints anything that displays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Print<T: fmt::Display>(pub T);

impl<T: fmt::Display> Command for Print<T> {
    fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}
