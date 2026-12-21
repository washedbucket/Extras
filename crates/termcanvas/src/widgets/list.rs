//! List: selectable rows, with an optional highlight and a scroll offset kept in ListState.

use super::{Block, StatefulWidget, Widget};
use crate::buffer::Buffer;
use crate::layout::{Alignment, Rect};
use crate::style::Style;
use crate::text::{Line, Text};

#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
pub struct ListItem<'a> {
    content: Text<'a>,
    style: Style,
}

impl<'a> ListItem<'a> {
    pub fn new<T: Into<Text<'a>>>(content: T) -> ListItem<'a> {
        ListItem { content: content.into(), style: Style::default() }
    }

    pub fn style<S: Into<Style>>(mut self, style: S) -> ListItem<'a> {
        self.style = style.into();
        self
    }

    pub fn height(&self) -> usize {
        self.content.height().max(1)
    }

    pub fn width(&self) -> usize {
        self.content.width()
    }
}

impl<'a, T: Into<Text<'a>>> From<T> for ListItem<'a> {
    fn from(t: T) -> ListItem<'a> {
        ListItem::new(t)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ListState {
    offset: usize,
    selected: Option<usize>,
}

impl ListState {
    pub fn with_selected(mut self, selected: Option<usize>) -> ListState {
        self.selected = selected;
        self
    }

    pub fn with_offset(mut self, offset: usize) -> ListState {
        self.offset = offset;
        self
    }

    pub fn offset(&self) -> usize {
        self.offset
    }

    pub fn offset_mut(&mut self) -> &mut usize {
        &mut self.offset
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn selected_mut(&mut self) -> &mut Option<usize> {
        &mut self.selected
    }

    pub fn select(&mut self, index: Option<usize>) {
        self.selected = index;
        if index.is_none() {
            self.offset = 0;
        }
    }

    pub fn select_next(&mut self) {
        self.selected = Some(self.selected.map_or(0, |i| i.saturating_add(1)));
    }

    pub fn select_previous(&mut self) {
        self.selected = Some(self.selected.map_or(usize::MAX, |i| i.saturating_sub(1)));
    }

    pub fn select_first(&mut self) {
        self.selected = Some(0);
    }

    pub fn select_last(&mut self) {
        self.selected = Some(usize::MAX);
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HighlightSpacing {
    Always,
    #[default]
    WhenSelected,
    Never,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListDirection {
    #[default]
    TopToBottom,
    BottomToTop,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
pub struct List<'a> {
    items: Vec<ListItem<'a>>,
    block: Option<Block<'a>>,
    style: Style,
    highlight_style: Style,
    highlight_symbol: Option<Line<'a>>,
    highlight_spacing: HighlightSpacing,
    direction: ListDirection,
    repeat_highlight_symbol: bool,
}

impl<'a> List<'a> {
    pub fn new<I>(items: I) -> List<'a>
    where
        I: IntoIterator,
        I::Item: Into<ListItem<'a>>,
    {
        List { items: items.into_iter().map(Into::into).collect(), ..List::default() }
    }

    pub fn items<I>(mut self, items: I) -> List<'a>
    where
        I: IntoIterator,
        I::Item: Into<ListItem<'a>>,
    {
        self.items = items.into_iter().map(Into::into).collect();
        self
    }

    pub fn block(mut self, block: Block<'a>) -> List<'a> {
        self.block = Some(block);
        self
    }

    pub fn style<S: Into<Style>>(mut self, style: S) -> List<'a> {
        self.style = style.into();
        self
    }

    pub fn highlight_style<S: Into<Style>>(mut self, style: S) -> List<'a> {
        self.highlight_style = style.into();
        self
    }

    pub fn highlight_symbol<L: Into<Line<'a>>>(mut self, symbol: L) -> List<'a> {
        self.highlight_symbol = Some(symbol.into());
        self
    }

    pub fn highlight_spacing(mut self, spacing: HighlightSpacing) -> List<'a> {
        self.highlight_spacing = spacing;
        self
    }

    pub fn direction(mut self, direction: ListDirection) -> List<'a> {
        self.direction = direction;
        self
    }

    pub fn repeat_highlight_symbol(mut self, on: bool) -> List<'a> {
        self.repeat_highlight_symbol = on;
        self
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

impl<'a, I: Into<ListItem<'a>>> FromIterator<I> for List<'a> {
    fn from_iter<T: IntoIterator<Item = I>>(iter: T) -> Self {
        List::new(iter)
    }
}

impl Widget for List<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let mut state = ListState::default();
        StatefulWidget::render(self, area, buf, &mut state);
    }
}

impl StatefulWidget for List<'_> {
    type State = ListState;

    fn render(self, area: Rect, buf: &mut Buffer, state: &mut ListState) {
        let area = area.intersection(buf.area);
        buf.set_style(area, self.style);
        let inner = match &self.block {
            Some(block) => {
                let inner = block.inner(area);
                block.clone().render(area, buf);
                inner
            }
            None => area,
        };
        if inner.is_empty() || self.items.is_empty() {
            state.offset = 0;
            return;
        }
        if let Some(s) = state.selected {
            state.selected = Some(s.min(self.items.len() - 1));
        }
        // Keep the selected item in view: move the offset just enough.
        let height = inner.height as usize;
        let mut offset = state.offset.min(self.items.len() - 1);
        if let Some(sel) = state.selected {
            if sel < offset {
                offset = sel;
            }
            loop {
                let used: usize = self.items[offset..=sel].iter().map(ListItem::height).sum();
                if used <= height || offset == sel {
                    break;
                }
                offset += 1;
            }
        }
        state.offset = offset;
        let show_symbol = match self.highlight_spacing {
            HighlightSpacing::Always => true,
            HighlightSpacing::WhenSelected => state.selected.is_some(),
            HighlightSpacing::Never => false,
        };
        let symbol = self.highlight_symbol.clone().unwrap_or_default();
        let symbol_width = if show_symbol { symbol.width() as u16 } else { 0 };
        let blank = " ".repeat(symbol_width as usize);
        let mut y = 0u16;
        for (i, item) in self.items.iter().enumerate().skip(offset) {
            if y >= inner.height {
                break;
            }
            let h = (item.height() as u16).min(inner.height - y);
            let row_y = match self.direction {
                ListDirection::TopToBottom => inner.y + y,
                ListDirection::BottomToTop => inner.bottom() - y - h,
            };
            let row = Rect { x: inner.x, y: row_y, width: inner.width, height: h };
            let selected = state.selected == Some(i);
            let item_style = self.style.patch(item.style);
            buf.set_style(row, item_style);
            for (k, line) in item.content.lines.iter().enumerate().take(h as usize) {
                let line_row = Rect { y: row.y + k as u16, height: 1, ..row };
                if show_symbol {
                    let sym = if selected && (k == 0 || self.repeat_highlight_symbol) {
                        symbol.clone()
                    } else {
                        Line::from(blank.clone())
                    };
                    sym.render_aligned(
                        Rect { width: symbol_width.min(line_row.width), ..line_row },
                        buf,
                        Alignment::Left,
                        item_style,
                    );
                }
                let text_row = Rect {
                    x: line_row.x + symbol_width.min(line_row.width),
                    width: line_row.width.saturating_sub(symbol_width),
                    ..line_row
                };
                line.render_aligned(
                    text_row,
                    buf,
                    item.content.alignment.unwrap_or_default(),
                    item_style.patch(item.content.style),
                );
            }
            if selected {
                buf.set_style(row, self.highlight_style);
            }
            y += h;
        }
    }
}
