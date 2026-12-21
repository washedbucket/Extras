//! Rectangles and the layout solver that splits them by constraints.

use std::rc::Rc;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

impl Rect {
    pub const ZERO: Rect = Rect { x: 0, y: 0, width: 0, height: 0 };

    pub const fn new(x: u16, y: u16, width: u16, height: u16) -> Rect {
        // Keep the far edge inside u16, as ratatui does.
        let width = if (x as u32 + width as u32) > u16::MAX as u32 { u16::MAX - x } else { width };
        let height = if (y as u32 + height as u32) > u16::MAX as u32 { u16::MAX - y } else { height };
        Rect { x, y, width, height }
    }

    pub const fn area(self) -> u32 {
        self.width as u32 * self.height as u32
    }

    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub const fn left(self) -> u16 {
        self.x
    }

    pub const fn right(self) -> u16 {
        self.x.saturating_add(self.width)
    }

    pub const fn top(self) -> u16 {
        self.y
    }

    pub const fn bottom(self) -> u16 {
        self.y.saturating_add(self.height)
    }

    pub fn inner(self, margin: Margin) -> Rect {
        let dx = margin.horizontal.saturating_mul(2);
        let dy = margin.vertical.saturating_mul(2);
        if self.width < dx || self.height < dy {
            return Rect::ZERO;
        }
        Rect {
            x: self.x + margin.horizontal,
            y: self.y + margin.vertical,
            width: self.width - dx,
            height: self.height - dy,
        }
    }

    pub fn intersection(self, other: Rect) -> Rect {
        let x1 = self.x.max(other.x);
        let y1 = self.y.max(other.y);
        let x2 = self.right().min(other.right());
        let y2 = self.bottom().min(other.bottom());
        Rect { x: x1, y: y1, width: x2.saturating_sub(x1), height: y2.saturating_sub(y1) }
    }

    pub fn union(self, other: Rect) -> Rect {
        let x1 = self.x.min(other.x);
        let y1 = self.y.min(other.y);
        let x2 = self.right().max(other.right());
        let y2 = self.bottom().max(other.bottom());
        Rect { x: x1, y: y1, width: x2 - x1, height: y2 - y1 }
    }

    pub fn intersects(self, other: Rect) -> bool {
        self.x < other.right() && self.right() > other.x && self.y < other.bottom() && self.bottom() > other.y
    }

    pub fn contains(self, p: Position) -> bool {
        p.x >= self.x && p.x < self.right() && p.y >= self.y && p.y < self.bottom()
    }

    pub fn as_position(self) -> Position {
        Position { x: self.x, y: self.y }
    }

    pub fn as_size(self) -> Size {
        Size { width: self.width, height: self.height }
    }

    pub fn rows(self) -> impl Iterator<Item = Rect> {
        (self.y..self.bottom()).map(move |y| Rect { x: self.x, y, width: self.width, height: 1 })
    }

    pub fn columns(self) -> impl Iterator<Item = Rect> {
        (self.x..self.right()).map(move |x| Rect { x, y: self.y, width: 1, height: self.height })
    }
}

impl From<Size> for Rect {
    fn from(s: Size) -> Rect {
        Rect { x: 0, y: 0, width: s.width, height: s.height }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Position {
    pub x: u16,
    pub y: u16,
}

impl Position {
    pub const ORIGIN: Position = Position { x: 0, y: 0 };

    pub const fn new(x: u16, y: u16) -> Position {
        Position { x, y }
    }
}

impl From<(u16, u16)> for Position {
    fn from((x, y): (u16, u16)) -> Position {
        Position { x, y }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Size {
    pub width: u16,
    pub height: u16,
}

impl Size {
    pub const fn new(width: u16, height: u16) -> Size {
        Size { width, height }
    }
}

impl From<(u16, u16)> for Size {
    fn from((width, height): (u16, u16)) -> Size {
        Size { width, height }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Margin {
    pub horizontal: u16,
    pub vertical: u16,
}

impl Margin {
    pub const fn new(horizontal: u16, vertical: u16) -> Margin {
        Margin { horizontal, vertical }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    Horizontal,
    #[default]
    Vertical,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Alignment {
    #[default]
    Left,
    Center,
    Right,
}

pub type HorizontalAlignment = Alignment;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Constraint {
    Min(u16),
    Max(u16),
    Length(u16),
    Percentage(u16),
    Ratio(u32, u32),
    Fill(u16),
}

impl Default for Constraint {
    fn default() -> Self {
        Constraint::Percentage(100)
    }
}

impl From<u16> for Constraint {
    fn from(n: u16) -> Constraint {
        Constraint::Length(n)
    }
}

impl From<&Constraint> for Constraint {
    fn from(c: &Constraint) -> Constraint {
        *c
    }
}

/// How leftover space is placed when nothing grows to take it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Flex {
    #[default]
    Legacy,
    Start,
    End,
    Center,
    SpaceBetween,
    SpaceAround,
}

/// Splits a rectangle into pieces by constraints.
#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
pub struct Layout {
    direction: Direction,
    constraints: Vec<Constraint>,
    margin: Margin,
    flex: Flex,
    spacing: u16,
}

impl Layout {
    pub fn new<I>(direction: Direction, constraints: I) -> Layout
    where
        I: IntoIterator,
        I::Item: Into<Constraint>,
    {
        Layout { direction, constraints: constraints.into_iter().map(Into::into).collect(), ..Layout::default() }
    }

    pub fn vertical<I>(constraints: I) -> Layout
    where
        I: IntoIterator,
        I::Item: Into<Constraint>,
    {
        Layout::new(Direction::Vertical, constraints)
    }

    pub fn horizontal<I>(constraints: I) -> Layout
    where
        I: IntoIterator,
        I::Item: Into<Constraint>,
    {
        Layout::new(Direction::Horizontal, constraints)
    }

    pub fn direction(mut self, direction: Direction) -> Layout {
        self.direction = direction;
        self
    }

    pub fn constraints<I>(mut self, constraints: I) -> Layout
    where
        I: IntoIterator,
        I::Item: Into<Constraint>,
    {
        self.constraints = constraints.into_iter().map(Into::into).collect();
        self
    }

    pub fn margin(mut self, margin: u16) -> Layout {
        self.margin = Margin::new(margin, margin);
        self
    }

    pub fn horizontal_margin(mut self, m: u16) -> Layout {
        self.margin.horizontal = m;
        self
    }

    pub fn vertical_margin(mut self, m: u16) -> Layout {
        self.margin.vertical = m;
        self
    }

    pub fn flex(mut self, flex: Flex) -> Layout {
        self.flex = flex;
        self
    }

    pub fn spacing(mut self, spacing: u16) -> Layout {
        self.spacing = spacing;
        self
    }

    pub fn split(&self, area: Rect) -> Rc<[Rect]> {
        let inner = area.inner(self.margin);
        let (start, total) = match self.direction {
            Direction::Horizontal => (inner.x, inner.width),
            Direction::Vertical => (inner.y, inner.height),
        };
        let gaps = self.spacing as u32 * self.constraints.len().saturating_sub(1) as u32;
        let sizes = solve(&self.constraints, (total as u32).saturating_sub(gaps), self.flex);
        let used: u32 = sizes.iter().sum::<u32>() + gaps;
        let free = (total as u32).saturating_sub(used);
        let mut pos = start as u32
            + match self.flex {
                Flex::End => free,
                Flex::Center => free / 2,
                _ => 0,
            };
        let n = sizes.len() as u32;
        let between = match self.flex {
            Flex::SpaceBetween if n > 1 => free / (n - 1),
            Flex::SpaceAround if n > 0 => free / (n + 1),
            _ => 0,
        };
        if self.flex == Flex::SpaceAround {
            pos += between;
        }
        let mut out = Vec::with_capacity(sizes.len());
        for size in sizes {
            let s = size.min(u16::MAX as u32) as u16;
            let p = pos.min(u16::MAX as u32) as u16;
            out.push(match self.direction {
                Direction::Horizontal => Rect { x: p, y: inner.y, width: s, height: inner.height },
                Direction::Vertical => Rect { x: inner.x, y: p, width: inner.width, height: s },
            });
            pos += size + self.spacing as u32 + between;
        }
        out.into()
    }

    /// Splits into a fixed number of pieces.
    pub fn areas<const N: usize>(&self, area: Rect) -> [Rect; N] {
        let parts = self.split(area);
        std::array::from_fn(|i| parts.get(i).copied().unwrap_or_default())
    }
}

/// Sizes for each constraint within `total`.
///
/// Current limit: a priority pass instead of ratatui's cassowary solver. Fixed sizes (Length, Percentage, Ratio, Max) are
/// placed first, Min grows from its minimum, Fill shares what is left by weight; on overflow pieces shrink from the
/// last one back. That matches ratatui for the layouts in use; switch to a real constraint solver if mixed Min/Max
/// layouts start to disagree.
fn solve(constraints: &[Constraint], total: u32, flex: Flex) -> Vec<u32> {
    let mut sizes: Vec<u32> = constraints
        .iter()
        .map(|c| match *c {
            Constraint::Length(n) | Constraint::Min(n) | Constraint::Max(n) => n as u32,
            Constraint::Percentage(p) => ((total as u64 * p.min(100) as u64 + 50) / 100) as u32,
            Constraint::Ratio(a, b) => {
                if b == 0 {
                    0
                } else {
                    ((total as u64 * a as u64 + b as u64 / 2) / b as u64).min(total as u64) as u32
                }
            }
            Constraint::Fill(_) => 0,
        })
        .collect();
    let mut used: u32 = sizes.iter().sum();
    if used > total {
        // Shrink from the end until it fits, never below a Min.
        let mut over = used - total;
        for (i, c) in constraints.iter().enumerate().rev() {
            if over == 0 {
                break;
            }
            let floor = if let Constraint::Min(n) = c { (*n as u32).min(sizes[i]) } else { 0 };
            let take = (sizes[i] - floor).min(over);
            sizes[i] -= take;
            over -= take;
        }
        // If the minimums alone overflow, squeeze them too.
        for i in (0..sizes.len()).rev() {
            if over == 0 {
                break;
            }
            let take = sizes[i].min(over);
            sizes[i] -= take;
            over -= take;
        }
        return sizes;
    }
    let mut free = total - used;
    let fills: Vec<(usize, u32)> = constraints
        .iter()
        .enumerate()
        .filter_map(|(i, c)| if let Constraint::Fill(w) = c { Some((i, *w as u32)) } else { None })
        .collect();
    let mins: Vec<usize> =
        constraints.iter().enumerate().filter_map(|(i, c)| matches!(c, Constraint::Min(_)).then_some(i)).collect();
    if !fills.is_empty() {
        let weight: u32 = fills.iter().map(|(_, w)| w.max(&0)).sum::<u32>().max(1);
        let mut given = 0;
        for (k, (i, w)) in fills.iter().enumerate() {
            let share = if k + 1 == fills.len() { free - given } else { free * w / weight };
            sizes[*i] += share;
            given += share;
        }
        free = 0;
    } else if !mins.is_empty() {
        let each = free / mins.len() as u32;
        for (k, i) in mins.iter().enumerate() {
            sizes[*i] += if k + 1 == mins.len() { free - each * (mins.len() as u32 - 1) } else { each };
        }
        free = 0;
    }
    if free > 0 && flex == Flex::Legacy {
        // Legacy flex stretches the last piece over the rest.
        if let Some(last) = sizes.len().checked_sub(1) {
            sizes[last] += free;
        }
    }
    used = sizes.iter().sum();
    debug_assert!(used <= total || constraints.is_empty());
    sizes
}
