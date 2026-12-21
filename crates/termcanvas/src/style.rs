//! Colours, modifiers and styles.

use std::ops::{BitOr, BitOrAssign, Not, Sub};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Color {
    #[default]
    Reset,
    Black,
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
    Gray,
    DarkGray,
    LightRed,
    LightGreen,
    LightYellow,
    LightBlue,
    LightMagenta,
    LightCyan,
    White,
    Rgb(u8, u8, u8),
    Indexed(u8),
}

impl From<Color> for crossterm::style::Color {
    fn from(c: Color) -> Self {
        use crossterm::style::Color as C;
        match c {
            Color::Reset => C::Reset,
            Color::Black => C::Black,
            Color::Red => C::DarkRed,
            Color::Green => C::DarkGreen,
            Color::Yellow => C::DarkYellow,
            Color::Blue => C::DarkBlue,
            Color::Magenta => C::DarkMagenta,
            Color::Cyan => C::DarkCyan,
            Color::Gray => C::Grey,
            Color::DarkGray => C::DarkGrey,
            Color::LightRed => C::Red,
            Color::LightGreen => C::Green,
            Color::LightYellow => C::Yellow,
            Color::LightBlue => C::Blue,
            Color::LightMagenta => C::Magenta,
            Color::LightCyan => C::Cyan,
            Color::White => C::White,
            Color::Rgb(r, g, b) => C::Rgb { r, g, b },
            Color::Indexed(i) => C::AnsiValue(i),
        }
    }
}

/// Text modifiers as bit flags.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Modifier(u16);

impl Modifier {
    pub const BOLD: Modifier = Modifier(1);
    pub const DIM: Modifier = Modifier(1 << 1);
    pub const ITALIC: Modifier = Modifier(1 << 2);
    pub const UNDERLINED: Modifier = Modifier(1 << 3);
    pub const SLOW_BLINK: Modifier = Modifier(1 << 4);
    pub const RAPID_BLINK: Modifier = Modifier(1 << 5);
    pub const REVERSED: Modifier = Modifier(1 << 6);
    pub const HIDDEN: Modifier = Modifier(1 << 7);
    pub const CROSSED_OUT: Modifier = Modifier(1 << 8);

    pub const fn empty() -> Modifier {
        Modifier(0)
    }

    pub const fn all() -> Modifier {
        Modifier(0x1ff)
    }

    pub const fn bits(self) -> u16 {
        self.0
    }

    pub const fn contains(self, other: Modifier) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn intersects(self, other: Modifier) -> bool {
        self.0 & other.0 != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn insert(&mut self, other: Modifier) {
        self.0 |= other.0;
    }

    pub fn remove(&mut self, other: Modifier) {
        self.0 &= !other.0;
    }

    pub const fn union(self, other: Modifier) -> Modifier {
        Modifier(self.0 | other.0)
    }

    pub const fn difference(self, other: Modifier) -> Modifier {
        Modifier(self.0 & !other.0)
    }
}

impl BitOr for Modifier {
    type Output = Modifier;
    fn bitor(self, o: Modifier) -> Modifier {
        Modifier(self.0 | o.0)
    }
}

impl BitOrAssign for Modifier {
    fn bitor_assign(&mut self, o: Modifier) {
        self.0 |= o.0;
    }
}

impl Sub for Modifier {
    type Output = Modifier;
    fn sub(self, o: Modifier) -> Modifier {
        Modifier(self.0 & !o.0)
    }
}

impl Not for Modifier {
    type Output = Modifier;
    fn not(self) -> Modifier {
        Modifier(!self.0 & 0x1ff)
    }
}

impl std::fmt::Debug for Modifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names =
            ["BOLD", "DIM", "ITALIC", "UNDERLINED", "SLOW_BLINK", "RAPID_BLINK", "REVERSED", "HIDDEN", "CROSSED_OUT"];
        let set: Vec<&str> =
            names.iter().enumerate().filter(|(i, _)| self.0 & (1 << i) != 0).map(|(_, n)| *n).collect();
        write!(f, "Modifier({})", if set.is_empty() { "NONE".to_string() } else { set.join(" | ") })
    }
}

/// Colours and modifiers; `None` fields leave what is underneath unchanged when patched on.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Style {
    pub fg: Option<Color>,
    pub bg: Option<Color>,
    pub underline_color: Option<Color>,
    pub add_modifier: Modifier,
    pub sub_modifier: Modifier,
}

impl Style {
    pub const fn new() -> Style {
        Style {
            fg: None,
            bg: None,
            underline_color: None,
            add_modifier: Modifier::empty(),
            sub_modifier: Modifier::empty(),
        }
    }

    pub const fn reset() -> Style {
        Style {
            fg: Some(Color::Reset),
            bg: Some(Color::Reset),
            underline_color: Some(Color::Reset),
            add_modifier: Modifier::empty(),
            sub_modifier: Modifier::all(),
        }
    }

    pub const fn fg(mut self, color: Color) -> Style {
        self.fg = Some(color);
        self
    }

    pub const fn bg(mut self, color: Color) -> Style {
        self.bg = Some(color);
        self
    }

    pub const fn underline_color(mut self, color: Color) -> Style {
        self.underline_color = Some(color);
        self
    }

    pub const fn add_modifier(mut self, m: Modifier) -> Style {
        self.sub_modifier = self.sub_modifier.difference(m);
        self.add_modifier = self.add_modifier.union(m);
        self
    }

    pub const fn remove_modifier(mut self, m: Modifier) -> Style {
        self.add_modifier = self.add_modifier.difference(m);
        self.sub_modifier = self.sub_modifier.union(m);
        self
    }

    /// Lays `other` over this style.
    pub fn patch<S: Into<Style>>(mut self, other: S) -> Style {
        let other = other.into();
        self.fg = other.fg.or(self.fg);
        self.bg = other.bg.or(self.bg);
        self.underline_color = other.underline_color.or(self.underline_color);
        self.add_modifier.remove(other.sub_modifier);
        self.add_modifier.insert(other.add_modifier);
        self.sub_modifier.remove(other.add_modifier);
        self.sub_modifier.insert(other.sub_modifier);
        self
    }
}

impl From<Color> for Style {
    fn from(c: Color) -> Style {
        Style::new().fg(c)
    }
}

impl From<Modifier> for Style {
    fn from(m: Modifier) -> Style {
        Style::new().add_modifier(m)
    }
}

impl From<(Color, Color)> for Style {
    fn from((fg, bg): (Color, Color)) -> Style {
        Style::new().fg(fg).bg(bg)
    }
}

/// Shorthands like `.bold()` and `.red()` on anything that has a style.
pub trait Stylize<'a, T>: Sized {
    fn set_style<S: Into<Style>>(self, style: S) -> T;
    fn get_style(&self) -> Style;

    fn fg(self, c: Color) -> T {
        let s = self.get_style().fg(c);
        self.set_style(s)
    }

    fn bg(self, c: Color) -> T {
        let s = self.get_style().bg(c);
        self.set_style(s)
    }

    fn bold(self) -> T {
        let s = self.get_style().add_modifier(Modifier::BOLD);
        self.set_style(s)
    }

    fn italic(self) -> T {
        let s = self.get_style().add_modifier(Modifier::ITALIC);
        self.set_style(s)
    }

    fn dim(self) -> T {
        let s = self.get_style().add_modifier(Modifier::DIM);
        self.set_style(s)
    }

    fn underlined(self) -> T {
        let s = self.get_style().add_modifier(Modifier::UNDERLINED);
        self.set_style(s)
    }

    fn reversed(self) -> T {
        let s = self.get_style().add_modifier(Modifier::REVERSED);
        self.set_style(s)
    }

    fn red(self) -> T {
        self.fg(Color::Red)
    }

    fn green(self) -> T {
        self.fg(Color::Green)
    }

    fn yellow(self) -> T {
        self.fg(Color::Yellow)
    }

    fn blue(self) -> T {
        self.fg(Color::Blue)
    }

    fn cyan(self) -> T {
        self.fg(Color::Cyan)
    }

    fn magenta(self) -> T {
        self.fg(Color::Magenta)
    }

    fn gray(self) -> T {
        self.fg(Color::Gray)
    }

    fn dark_gray(self) -> T {
        self.fg(Color::DarkGray)
    }

    fn white(self) -> T {
        self.fg(Color::White)
    }
}

impl<'a> Stylize<'a, crate::text::Span<'a>> for &'a str {
    fn set_style<S: Into<Style>>(self, style: S) -> crate::text::Span<'a> {
        crate::text::Span::styled(self, style)
    }
    fn get_style(&self) -> Style {
        Style::new()
    }
}

impl<'a> Stylize<'a, crate::text::Span<'a>> for String {
    fn set_style<S: Into<Style>>(self, style: S) -> crate::text::Span<'a> {
        crate::text::Span::styled(self, style)
    }
    fn get_style(&self) -> Style {
        Style::new()
    }
}

impl<'a> Stylize<'a, crate::text::Span<'a>> for crate::text::Span<'a> {
    fn set_style<S: Into<Style>>(mut self, style: S) -> crate::text::Span<'a> {
        self.style = style.into();
        self
    }
    fn get_style(&self) -> Style {
        self.style
    }
}

impl<'a> Stylize<'a, crate::text::Line<'a>> for crate::text::Line<'a> {
    fn set_style<S: Into<Style>>(mut self, style: S) -> crate::text::Line<'a> {
        self.style = style.into();
        self
    }
    fn get_style(&self) -> Style {
        self.style
    }
}

impl Stylize<'static, Style> for Style {
    fn set_style<S: Into<Style>>(self, style: S) -> Style {
        style.into()
    }
    fn get_style(&self) -> Style {
        *self
    }
}
