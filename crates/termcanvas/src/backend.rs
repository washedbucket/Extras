//! Backends: what the terminal draws through. `CrosstermBackend` writes our crossterm's commands.

use crate::buffer::Cell;
use crate::layout::{Position, Size};
use crate::style::{Color, Modifier};
use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::queue;
use crossterm::style::{Attribute, Print, SetAttribute, SetBackgroundColor, SetForegroundColor};
use crossterm::terminal::{Clear, ClearType};
use std::io::{self, Write};

/// The window size in cells and pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowSize {
    pub columns_rows: Size,
    pub pixels: Size,
}

pub trait Backend {
    fn draw<'a, I: Iterator<Item = (u16, u16, &'a Cell)>>(&mut self, content: I) -> io::Result<()>;
    fn hide_cursor(&mut self) -> io::Result<()>;
    fn show_cursor(&mut self) -> io::Result<()>;
    fn get_cursor_position(&mut self) -> io::Result<Position>;
    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()>;
    fn clear(&mut self) -> io::Result<()>;
    fn size(&self) -> io::Result<Size>;
    fn window_size(&mut self) -> io::Result<WindowSize>;
    fn flush(&mut self) -> io::Result<()>;
}

pub struct CrosstermBackend<W: Write> {
    writer: W,
}

impl<W: Write> CrosstermBackend<W> {
    pub const fn new(writer: W) -> Self {
        CrosstermBackend { writer }
    }

    pub const fn writer(&self) -> &W {
        &self.writer
    }

    pub fn writer_mut(&mut self) -> &mut W {
        &mut self.writer
    }
}

impl<W: Write> Write for CrosstermBackend<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.writer.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

/// Emits the attribute changes needed to go from `from` to `to`.
fn modifier_diff<W: Write>(w: &mut W, from: Modifier, to: Modifier) -> io::Result<()> {
    let removed = from - to;
    let added = to - from;
    if removed.intersects(Modifier::BOLD | Modifier::DIM) {
        queue!(w, SetAttribute(Attribute::NormalIntensity))?;
        // NormalIntensity clears both bold and dim; put back the one that stays.
        if to.contains(Modifier::BOLD) {
            queue!(w, SetAttribute(Attribute::Bold))?;
        }
        if to.contains(Modifier::DIM) {
            queue!(w, SetAttribute(Attribute::Dim))?;
        }
    }
    let pairs = [
        (Modifier::ITALIC, Attribute::Italic, Attribute::NoItalic),
        (Modifier::UNDERLINED, Attribute::Underlined, Attribute::NoUnderline),
        (Modifier::REVERSED, Attribute::Reverse, Attribute::NoReverse),
        (Modifier::HIDDEN, Attribute::Hidden, Attribute::NoHidden),
        (Modifier::CROSSED_OUT, Attribute::CrossedOut, Attribute::NotCrossedOut),
        (Modifier::SLOW_BLINK, Attribute::SlowBlink, Attribute::NoBlink),
        (Modifier::RAPID_BLINK, Attribute::RapidBlink, Attribute::NoBlink),
    ];
    for (m, on, off) in pairs {
        if removed.contains(m) {
            queue!(w, SetAttribute(off))?;
        }
        if added.contains(m) {
            queue!(w, SetAttribute(on))?;
        }
    }
    if added.contains(Modifier::BOLD) {
        queue!(w, SetAttribute(Attribute::Bold))?;
    }
    if added.contains(Modifier::DIM) {
        queue!(w, SetAttribute(Attribute::Dim))?;
    }
    Ok(())
}

impl<W: Write> Backend for CrosstermBackend<W> {
    fn draw<'a, I: Iterator<Item = (u16, u16, &'a Cell)>>(&mut self, content: I) -> io::Result<()> {
        let (mut fg, mut bg, mut modifier) = (Color::Reset, Color::Reset, Modifier::empty());
        let mut last: Option<(u16, u16)> = None;
        for (x, y, cell) in content {
            // Skip the cursor move when this cell follows the one just written.
            if !matches!(last, Some((lx, ly)) if ly == y && lx + 1 == x) {
                queue!(self.writer, MoveTo(x, y))?;
            }
            last = Some((x + crate::width::str_width(cell.symbol()).saturating_sub(1) as u16, y));
            if cell.modifier != modifier {
                modifier_diff(&mut self.writer, modifier, cell.modifier)?;
                modifier = cell.modifier;
            }
            if cell.fg != fg {
                queue!(self.writer, SetForegroundColor(cell.fg.into()))?;
                fg = cell.fg;
            }
            if cell.bg != bg {
                queue!(self.writer, SetBackgroundColor(cell.bg.into()))?;
                bg = cell.bg;
            }
            queue!(self.writer, Print(cell.symbol()))?;
        }
        queue!(
            self.writer,
            SetForegroundColor(crossterm::style::Color::Reset),
            SetBackgroundColor(crossterm::style::Color::Reset),
            SetAttribute(Attribute::Reset)
        )
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        crossterm::execute!(self.writer, Hide)
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        crossterm::execute!(self.writer, Show)
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        let (x, y) = crossterm::cursor::position()?;
        Ok(Position { x, y })
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        let p = position.into();
        crossterm::execute!(self.writer, MoveTo(p.x, p.y))
    }

    fn clear(&mut self) -> io::Result<()> {
        crossterm::execute!(self.writer, Clear(ClearType::All))
    }

    fn size(&self) -> io::Result<Size> {
        let (w, h) = crossterm::terminal::size()?;
        Ok(Size { width: w, height: h })
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        Ok(WindowSize { columns_rows: self.size()?, pixels: Size::default() })
    }

    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}
