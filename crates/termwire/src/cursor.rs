//! Cursor commands.

use crate::Command;
use std::fmt;

/// Moves the cursor to a zero-based column and row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MoveTo(pub u16, pub u16);

impl Command for MoveTo {
    fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result {
        write!(f, "\x1b[{};{}H", self.1 + 1, self.0 + 1)
    }
}

macro_rules! moves {
    ($($name:ident $code:literal),*) => {$(
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct $name(pub u16);
        impl Command for $name {
            fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result {
                if self.0 > 0 { write!(f, concat!("\x1b[{}", $code), self.0) } else { Ok(()) }
            }
        }
    )*};
}

moves!(MoveUp "A", MoveDown "B", MoveRight "C", MoveLeft "D", MoveToNextLine "E", MoveToPreviousLine "F");

/// Moves to a zero-based column on the current row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MoveToColumn(pub u16);

impl Command for MoveToColumn {
    fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result {
        write!(f, "\x1b[{}G", self.0 + 1)
    }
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

plain!(Hide "\x1b[?25l", Show "\x1b[?25h", SavePosition "\x1b7", RestorePosition "\x1b8", EnableBlinking "\x1b[?12h", DisableBlinking "\x1b[?12l");

/// The cursor's shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetCursorStyle {
    DefaultUserShape,
    BlinkingBlock,
    SteadyBlock,
    BlinkingUnderScore,
    SteadyUnderScore,
    BlinkingBar,
    SteadyBar,
}

impl Command for SetCursorStyle {
    fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result {
        write!(f, "\x1b[{} q", *self as u8)
    }
}

/// The cursor's zero-based column and row, asked from the terminal.
pub fn position() -> std::io::Result<(u16, u16)> {
    crate::sys::cursor_position()
}
