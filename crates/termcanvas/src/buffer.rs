//! The cell buffer widgets draw into, and the diff the terminal sends.

use crate::layout::{Position, Rect};
use crate::style::{Color, Modifier, Style};
use crate::width::char_width;

/// One screen cell.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Cell {
    symbol: String,
    pub fg: Color,
    pub bg: Color,
    pub underline_color: Color,
    pub modifier: Modifier,
    /// Set on the cell after a wide character so the diff does not draw over its right half.
    pub skip: bool,
}

impl Default for Cell {
    fn default() -> Cell {
        Cell::EMPTY
    }
}

impl Cell {
    pub const EMPTY: Cell = Cell {
        symbol: String::new(),
        fg: Color::Reset,
        bg: Color::Reset,
        underline_color: Color::Reset,
        modifier: Modifier::empty(),
        skip: false,
    };

    pub fn new(symbol: &str) -> Cell {
        Cell { symbol: symbol.to_string(), ..Cell::EMPTY }
    }

    pub fn symbol(&self) -> &str {
        if self.symbol.is_empty() { " " } else { &self.symbol }
    }

    pub fn set_symbol(&mut self, symbol: &str) -> &mut Cell {
        self.symbol.clear();
        self.symbol.push_str(symbol);
        self
    }

    pub fn set_char(&mut self, c: char) -> &mut Cell {
        self.symbol.clear();
        self.symbol.push(c);
        self
    }

    pub fn set_fg(&mut self, c: Color) -> &mut Cell {
        self.fg = c;
        self
    }

    pub fn set_bg(&mut self, c: Color) -> &mut Cell {
        self.bg = c;
        self
    }

    pub fn set_style<S: Into<Style>>(&mut self, style: S) -> &mut Cell {
        let s = style.into();
        if let Some(c) = s.fg {
            self.fg = c;
        }
        if let Some(c) = s.bg {
            self.bg = c;
        }
        if let Some(c) = s.underline_color {
            self.underline_color = c;
        }
        self.modifier.insert(s.add_modifier);
        self.modifier.remove(s.sub_modifier);
        self
    }

    pub fn style(&self) -> Style {
        Style {
            fg: Some(self.fg),
            bg: Some(self.bg),
            underline_color: Some(self.underline_color),
            add_modifier: self.modifier,
            sub_modifier: Modifier::empty(),
        }
    }

    pub fn reset(&mut self) {
        *self = Cell::EMPTY;
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
pub struct Buffer {
    pub area: Rect,
    pub content: Vec<Cell>,
}

impl Buffer {
    pub fn empty(area: Rect) -> Buffer {
        Buffer::filled(area, Cell::EMPTY)
    }

    pub fn filled(area: Rect, cell: Cell) -> Buffer {
        Buffer { area, content: vec![cell; area.area() as usize] }
    }

    pub fn area(&self) -> &Rect {
        &self.area
    }

    pub fn index_of(&self, x: u16, y: u16) -> usize {
        debug_assert!(self.area.contains(Position { x, y }), "({x}, {y}) is outside the buffer {:?}", self.area);
        (y - self.area.y) as usize * self.area.width as usize + (x - self.area.x) as usize
    }

    pub fn pos_of(&self, i: usize) -> (u16, u16) {
        let w = self.area.width.max(1) as usize;
        (self.area.x + (i % w) as u16, self.area.y + (i / w) as u16)
    }

    pub fn cell(&self, p: impl Into<Position>) -> Option<&Cell> {
        let p = p.into();
        self.area.contains(p).then(|| &self.content[self.index_of(p.x, p.y)])
    }

    pub fn cell_mut(&mut self, p: impl Into<Position>) -> Option<&mut Cell> {
        let p = p.into();
        if !self.area.contains(p) {
            return None;
        }
        let i = self.index_of(p.x, p.y);
        Some(&mut self.content[i])
    }

    #[deprecated = "use cell_mut()"]
    pub fn get_mut(&mut self, x: u16, y: u16) -> &mut Cell {
        let i = self.index_of(x, y);
        &mut self.content[i]
    }

    pub fn set_string<S: AsRef<str>, T: Into<Style>>(&mut self, x: u16, y: u16, s: S, style: T) {
        self.set_stringn(x, y, s, usize::MAX, style);
    }

    /// Writes at most `max_width` columns; returns where writing stopped.
    pub fn set_stringn<S: AsRef<str>, T: Into<Style>>(
        &mut self,
        x: u16,
        y: u16,
        s: S,
        max_width: usize,
        style: T,
    ) -> (u16, u16) {
        let style = style.into();
        if !self.area.contains(Position { x, y }) {
            return (x, y);
        }
        let max = max_width.min((self.area.right() - x) as usize);
        let mut used = 0usize;
        let mut cx = x;
        for c in s.as_ref().chars() {
            if c == '\n' || c == '\r' {
                continue;
            }
            let w = char_width(c);
            if w == 0 {
                // Combining marks join the previous cell.
                if cx > x {
                    let i = self.index_of(cx - 1, y);
                    self.content[i].symbol.push(c);
                }
                continue;
            }
            if used + w > max {
                break;
            }
            let i = self.index_of(cx, y);
            self.content[i].set_char(c).set_style(style);
            self.content[i].skip = false;
            for k in 1..w {
                let j = self.index_of(cx + k as u16, y);
                self.content[j].reset();
                self.content[j].skip = true;
            }
            cx += w as u16;
            used += w;
        }
        (cx, y)
    }

    pub fn set_line(&mut self, x: u16, y: u16, line: &crate::text::Line<'_>, max_width: u16) -> (u16, u16) {
        let mut cx = x;
        let end = x.saturating_add(max_width);
        for span in &line.spans {
            if cx >= end {
                break;
            }
            let (nx, _) = self.set_stringn(cx, y, &span.content, (end - cx) as usize, line.style.patch(span.style));
            cx = nx;
        }
        (cx, y)
    }

    pub fn set_span(&mut self, x: u16, y: u16, span: &crate::text::Span<'_>, max_width: u16) -> (u16, u16) {
        self.set_stringn(x, y, &span.content, max_width as usize, span.style)
    }

    pub fn set_style<S: Into<Style>>(&mut self, area: Rect, style: S) {
        let style = style.into();
        let area = self.area.intersection(area);
        for y in area.top()..area.bottom() {
            for x in area.left()..area.right() {
                let i = self.index_of(x, y);
                self.content[i].set_style(style);
            }
        }
    }

    pub fn resize(&mut self, area: Rect) {
        let len = area.area() as usize;
        self.content.truncate(len);
        self.content.resize(len, Cell::EMPTY);
        self.area = area;
    }

    pub fn reset(&mut self) {
        for c in &mut self.content {
            c.reset();
        }
    }

    /// The cells of `next` that differ from `self`, with their positions.
    pub fn diff<'a>(&self, next: &'a Buffer) -> Vec<(u16, u16, &'a Cell)> {
        let mut out = Vec::new();
        // columns still covered by a wide character just sent
        let mut hidden = 0usize;
        for (i, (now, before)) in next.content.iter().zip(&self.content).enumerate() {
            if !now.skip && hidden == 0 && (now != before || before.skip) {
                let (x, y) = next.pos_of(i);
                out.push((x, y, now));
            }
            hidden = hidden.saturating_sub(1);
            if !now.skip {
                hidden = crate::width::str_width(now.symbol()).saturating_sub(1);
            }
        }
        out
    }

    /// Copies another buffer into this one at its own position.
    pub fn merge(&mut self, other: &Buffer) {
        let area = self.area.union(other.area);
        let mut merged = Buffer::empty(area);
        for src in [&*self, other] {
            for (i, c) in src.content.iter().enumerate() {
                let (x, y) = src.pos_of(i);
                let j = merged.index_of(x, y);
                merged.content[j] = c.clone();
            }
        }
        *self = merged;
    }
}

impl std::ops::Index<(u16, u16)> for Buffer {
    type Output = Cell;
    fn index(&self, (x, y): (u16, u16)) -> &Cell {
        &self.content[self.index_of(x, y)]
    }
}

impl std::ops::IndexMut<(u16, u16)> for Buffer {
    fn index_mut(&mut self, (x, y): (u16, u16)) -> &mut Cell {
        let i = self.index_of(x, y);
        &mut self.content[i]
    }
}
