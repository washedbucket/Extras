//! Widgets: Block, Paragraph, List and Clear, and the Widget traits.

mod block;
mod list;
mod paragraph;

pub use block::{Block, BorderType, Borders, Padding};
pub use list::{HighlightSpacing, List, ListDirection, ListItem, ListState};
pub use paragraph::{Paragraph, Wrap};

use crate::buffer::Buffer;
use crate::layout::Rect;

pub trait Widget {
    fn render(self, area: Rect, buf: &mut Buffer)
    where
        Self: Sized;
}

pub trait StatefulWidget {
    type State;
    fn render(self, area: Rect, buf: &mut Buffer, state: &mut Self::State);
}

/// A widget drawn from a reference, so it can be drawn again.
pub trait WidgetRef {
    fn render_ref(&self, area: Rect, buf: &mut Buffer);
}

impl Widget for &str {
    fn render(self, area: Rect, buf: &mut Buffer) {
        crate::text::Text::from(self).render(area, buf);
    }
}

impl Widget for String {
    fn render(self, area: Rect, buf: &mut Buffer) {
        crate::text::Text::from(self).render(area, buf);
    }
}

/// Blanks its area, for drawing popups over other widgets.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Clear;

impl Widget for Clear {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let area = buf.area.intersection(area);
        for y in area.top()..area.bottom() {
            for x in area.left()..area.right() {
                buf[(x, y)].reset();
            }
        }
    }
}
