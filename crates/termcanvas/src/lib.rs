//! Cascade's own terminal user interface library, mirroring the part of `ratatui` 0.30 the workspace uses: layout,
//! styles, styled text, the Block, Paragraph, List and Clear widgets, a cell buffer and a terminal that redraws only
//! the cells that changed, through the crossterm backend.
//! The common imports.

pub mod backend;
pub mod buffer;
pub mod layout;
pub mod style;
pub mod text;
pub mod widgets;
mod width;

pub use crossterm;

use backend::Backend;
use buffer::Buffer;
use layout::{Position, Rect, Size};
use std::io;
use widgets::{StatefulWidget, Widget};

/// What a draw closure renders into.
pub struct Frame<'a> {
    area: Rect,
    buffer: &'a mut Buffer,
    cursor: Option<Position>,
    count: usize,
}

impl Frame<'_> {
    pub fn area(&self) -> Rect {
        self.area
    }

    #[deprecated = "use area()"]
    pub fn size(&self) -> Rect {
        self.area
    }

    pub fn render_widget<W: Widget>(&mut self, widget: W, area: Rect) {
        widget.render(area, self.buffer);
    }

    pub fn render_stateful_widget<W: StatefulWidget>(&mut self, widget: W, area: Rect, state: &mut W::State) {
        widget.render(area, self.buffer, state);
    }

    pub fn set_cursor_position<P: Into<Position>>(&mut self, position: P) {
        self.cursor = Some(position.into());
    }

    #[deprecated = "use set_cursor_position()"]
    pub fn set_cursor(&mut self, x: u16, y: u16) {
        self.cursor = Some(Position { x, y });
    }

    pub fn buffer_mut(&mut self) -> &mut Buffer {
        self.buffer
    }

    pub fn count(&self) -> usize {
        self.count
    }
}

/// The result of a draw.
pub struct CompletedFrame<'a> {
    pub buffer: &'a Buffer,
    pub area: Rect,
    pub count: usize,
}

/// A terminal with two buffers: each draw renders into the spare one and sends only the differences.
pub struct Terminal<B: Backend> {
    backend: B,
    buffers: [Buffer; 2],
    current: usize,
    hidden_cursor: bool,
    area: Rect,
    frames: usize,
}

impl<B: Backend> Terminal<B> {
    pub fn new(mut backend: B) -> io::Result<Terminal<B>> {
        let size = backend.size()?;
        let area = Rect::new(0, 0, size.width, size.height);
        backend.clear()?;
        Ok(Terminal {
            backend,
            buffers: [Buffer::empty(area), Buffer::empty(area)],
            current: 0,
            hidden_cursor: false,
            area,
            frames: 0,
        })
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    pub fn size(&self) -> io::Result<Size> {
        self.backend.size()
    }

    pub fn get_frame(&mut self) -> Frame<'_> {
        Frame { area: self.area, buffer: &mut self.buffers[self.current], cursor: None, count: self.frames }
    }

    pub fn current_buffer_mut(&mut self) -> &mut Buffer {
        &mut self.buffers[self.current]
    }

    /// Resizes the buffers when the window changed size, clearing the screen so stale cells do not linger.
    pub fn autoresize(&mut self) -> io::Result<()> {
        let size = self.backend.size()?;
        let area = Rect::new(0, 0, size.width, size.height);
        if area != self.area {
            self.resize(area)?;
        }
        Ok(())
    }

    pub fn resize(&mut self, area: Rect) -> io::Result<()> {
        self.buffers[self.current].resize(area);
        self.buffers[1 - self.current].resize(area);
        self.buffers[1 - self.current].reset();
        self.area = area;
        self.backend.clear()
    }

    pub fn clear(&mut self) -> io::Result<()> {
        self.backend.clear()?;
        self.buffers[1 - self.current].reset();
        Ok(())
    }

    pub fn flush(&mut self) -> io::Result<()> {
        let previous = &self.buffers[1 - self.current];
        let current = &self.buffers[self.current];
        let updates = previous.diff(current);
        self.backend.draw(updates.into_iter())
    }

    pub fn draw<F: FnOnce(&mut Frame<'_>)>(&mut self, render: F) -> io::Result<CompletedFrame<'_>> {
        self.autoresize()?;
        let cursor = {
            let mut frame = self.get_frame();
            render(&mut frame);
            frame.cursor
        };
        self.flush()?;
        match cursor {
            Some(p) => {
                self.backend.set_cursor_position(p)?;
                self.show_cursor()?;
            }
            None => self.hide_cursor()?,
        }
        self.swap_buffers();
        self.backend.flush()?;
        self.frames = self.frames.wrapping_add(1);
        Ok(CompletedFrame { buffer: &self.buffers[1 - self.current], area: self.area, count: self.frames - 1 })
    }

    fn swap_buffers(&mut self) {
        self.buffers[1 - self.current].reset();
        self.current = 1 - self.current;
    }

    pub fn hide_cursor(&mut self) -> io::Result<()> {
        self.backend.hide_cursor()?;
        self.hidden_cursor = true;
        Ok(())
    }

    pub fn show_cursor(&mut self) -> io::Result<()> {
        self.backend.show_cursor()?;
        self.hidden_cursor = false;
        Ok(())
    }

    pub fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        self.backend.set_cursor_position(position.into())
    }
}

impl<B: Backend> Drop for Terminal<B> {
    fn drop(&mut self) {
        // Leave the cursor visible for the shell, as ratatui does.
        if self.hidden_cursor {
            let _ = self.show_cursor();
        }
    }
}

pub mod prelude {
    pub use crate::backend::{Backend, CrosstermBackend};
    pub use crate::buffer::Buffer;
    pub use crate::layout::{Alignment, Constraint, Direction, Layout, Margin, Position, Rect, Size};
    pub use crate::style::{Color, Modifier, Style, Stylize};
    pub use crate::text::{Line, Span, Text};
    pub use crate::widgets::{StatefulWidget, Widget};
    pub use crate::{Frame, Terminal};
}
