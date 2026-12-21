//! Block: borders, titles and padding around another widget.

use super::Widget;
use crate::buffer::Buffer;
use crate::layout::{Alignment, Rect};
use crate::style::Style;
use crate::text::Line;
use std::ops::{BitOr, BitOrAssign};

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Debug)]
pub struct Borders(u8);

impl Borders {
    pub const NONE: Borders = Borders(0);
    pub const TOP: Borders = Borders(1);
    pub const RIGHT: Borders = Borders(2);
    pub const BOTTOM: Borders = Borders(4);
    pub const LEFT: Borders = Borders(8);
    pub const ALL: Borders = Borders(15);

    pub const fn empty() -> Borders {
        Borders(0)
    }

    pub const fn all() -> Borders {
        Borders::ALL
    }

    pub const fn contains(self, other: Borders) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn intersects(self, other: Borders) -> bool {
        self.0 & other.0 != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl BitOr for Borders {
    type Output = Borders;
    fn bitor(self, o: Borders) -> Borders {
        Borders(self.0 | o.0)
    }
}

impl BitOrAssign for Borders {
    fn bitor_assign(&mut self, o: Borders) {
        self.0 |= o.0;
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BorderType {
    #[default]
    Plain,
    Rounded,
    Double,
    Thick,
}

impl BorderType {
    /// top-left, top-right, bottom-left, bottom-right, horizontal, vertical
    fn symbols(self) -> [&'static str; 6] {
        match self {
            BorderType::Plain => ["┌", "┐", "└", "┘", "─", "│"],
            BorderType::Rounded => ["╭", "╮", "╰", "╯", "─", "│"],
            BorderType::Double => ["╔", "╗", "╚", "╝", "═", "║"],
            BorderType::Thick => ["┏", "┓", "┗", "┛", "━", "┃"],
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Padding {
    pub left: u16,
    pub right: u16,
    pub top: u16,
    pub bottom: u16,
}

impl Padding {
    pub const ZERO: Padding = Padding { left: 0, right: 0, top: 0, bottom: 0 };

    pub const fn new(left: u16, right: u16, top: u16, bottom: u16) -> Padding {
        Padding { left, right, top, bottom }
    }

    pub const fn uniform(n: u16) -> Padding {
        Padding { left: n, right: n, top: n, bottom: n }
    }

    pub const fn horizontal(n: u16) -> Padding {
        Padding { left: n, right: n, top: 0, bottom: 0 }
    }

    pub const fn vertical(n: u16) -> Padding {
        Padding { left: 0, right: 0, top: n, bottom: n }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
pub struct Block<'a> {
    titles: Vec<(Line<'a>, bool)>,
    title_alignment: Alignment,
    borders: Borders,
    border_style: Style,
    border_type: BorderType,
    style: Style,
    title_style: Style,
    padding: Padding,
}

impl<'a> Block<'a> {
    pub fn new() -> Block<'a> {
        Block::default()
    }

    pub fn bordered() -> Block<'a> {
        Block::default().borders(Borders::ALL)
    }

    pub fn title<T: Into<Line<'a>>>(mut self, title: T) -> Block<'a> {
        self.titles.push((title.into(), true));
        self
    }

    pub fn title_top<T: Into<Line<'a>>>(self, title: T) -> Block<'a> {
        self.title(title)
    }

    pub fn title_bottom<T: Into<Line<'a>>>(mut self, title: T) -> Block<'a> {
        self.titles.push((title.into(), false));
        self
    }

    pub fn title_alignment(mut self, alignment: Alignment) -> Block<'a> {
        self.title_alignment = alignment;
        self
    }

    pub fn title_style<S: Into<Style>>(mut self, style: S) -> Block<'a> {
        self.title_style = style.into();
        self
    }

    pub fn borders(mut self, borders: Borders) -> Block<'a> {
        self.borders = borders;
        self
    }

    pub fn border_style<S: Into<Style>>(mut self, style: S) -> Block<'a> {
        self.border_style = style.into();
        self
    }

    pub fn border_type(mut self, t: BorderType) -> Block<'a> {
        self.border_type = t;
        self
    }

    pub fn style<S: Into<Style>>(mut self, style: S) -> Block<'a> {
        self.style = style.into();
        self
    }

    pub fn padding(mut self, padding: Padding) -> Block<'a> {
        self.padding = padding;
        self
    }

    /// The area inside the borders, titles and padding.
    pub fn inner(&self, area: Rect) -> Rect {
        let mut r = area;
        let b = self.borders;
        let has_top_title = self.titles.iter().any(|(_, top)| *top);
        let has_bottom_title = self.titles.iter().any(|(_, top)| !*top);
        if b.contains(Borders::LEFT) {
            r.x = r.x.saturating_add(1).min(r.right());
            r.width = r.width.saturating_sub(1);
        }
        if b.contains(Borders::TOP) || has_top_title {
            r.y = r.y.saturating_add(1).min(r.bottom());
            r.height = r.height.saturating_sub(1);
        }
        if b.contains(Borders::RIGHT) {
            r.width = r.width.saturating_sub(1);
        }
        if b.contains(Borders::BOTTOM) || has_bottom_title {
            r.height = r.height.saturating_sub(1);
        }
        let p = self.padding;
        r.x = r.x.saturating_add(p.left).min(r.right());
        r.y = r.y.saturating_add(p.top).min(r.bottom());
        r.width = r.width.saturating_sub(p.left + p.right);
        r.height = r.height.saturating_sub(p.top + p.bottom);
        r
    }
}

impl Widget for Block<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let area = area.intersection(buf.area);
        if area.is_empty() {
            return;
        }
        buf.set_style(area, self.style);
        let [tl, tr, bl, br, h, v] = self.border_type.symbols();
        let b = self.borders;
        let style = self.style.patch(self.border_style);
        let (left, right, top, bottom) = (area.left(), area.right() - 1, area.top(), area.bottom() - 1);
        if b.contains(Borders::TOP) {
            for x in left..=right {
                buf[(x, top)].set_symbol(h).set_style(style);
            }
        }
        if b.contains(Borders::BOTTOM) {
            for x in left..=right {
                buf[(x, bottom)].set_symbol(h).set_style(style);
            }
        }
        if b.contains(Borders::LEFT) {
            for y in top..=bottom {
                buf[(left, y)].set_symbol(v).set_style(style);
            }
        }
        if b.contains(Borders::RIGHT) {
            for y in top..=bottom {
                buf[(right, y)].set_symbol(v).set_style(style);
            }
        }
        for (corner, needs, x, y) in [
            (tl, Borders::TOP | Borders::LEFT, left, top),
            (tr, Borders::TOP | Borders::RIGHT, right, top),
            (bl, Borders::BOTTOM | Borders::LEFT, left, bottom),
            (br, Borders::BOTTOM | Borders::RIGHT, right, bottom),
        ] {
            if b.contains(needs) {
                buf[(x, y)].set_symbol(corner).set_style(style);
            }
        }
        // Titles sit on the border row, inside the corners.
        let x0 = left + b.contains(Borders::LEFT) as u16;
        let x1 = right + 1 - b.contains(Borders::RIGHT) as u16;
        if x1 <= x0 {
            return;
        }
        for top_row in [true, false] {
            let y = if top_row { top } else { bottom };
            let mut x = x0;
            for (title, _) in self.titles.iter().filter(|(_, t)| *t == top_row) {
                if x >= x1 {
                    break;
                }
                let row = Rect { x, y, width: x1 - x, height: 1 };
                let width = (title.width() as u16).min(row.width);
                title.render_aligned(
                    Rect {
                        width: if title.alignment.unwrap_or(self.title_alignment) == Alignment::Left {
                            width
                        } else {
                            row.width
                        },
                        ..row
                    },
                    buf,
                    self.title_alignment,
                    self.style.patch(self.title_style),
                );
                x += width + 1;
            }
        }
    }
}
