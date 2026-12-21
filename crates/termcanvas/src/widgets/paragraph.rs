//! Paragraph: text with optional wrapping, scrolling, alignment and a block.

use super::{Block, Widget};
use crate::buffer::Buffer;
use crate::layout::{Alignment, Rect};
use crate::style::Style;
use crate::text::{Line, Span, Text};
use crate::width::char_width;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Wrap {
    pub trim: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
pub struct Paragraph<'a> {
    text: Text<'a>,
    block: Option<Block<'a>>,
    style: Style,
    wrap: Option<Wrap>,
    scroll: (u16, u16),
    alignment: Alignment,
}

impl<'a> Paragraph<'a> {
    pub fn new<T: Into<Text<'a>>>(text: T) -> Paragraph<'a> {
        Paragraph { text: text.into(), ..Paragraph::default() }
    }

    pub fn block(mut self, block: Block<'a>) -> Paragraph<'a> {
        self.block = Some(block);
        self
    }

    pub fn style<S: Into<Style>>(mut self, style: S) -> Paragraph<'a> {
        self.style = style.into();
        self
    }

    pub fn wrap(mut self, wrap: Wrap) -> Paragraph<'a> {
        self.wrap = Some(wrap);
        self
    }

    /// Scrolls by (rows, columns).
    pub fn scroll(mut self, offset: (u16, u16)) -> Paragraph<'a> {
        self.scroll = offset;
        self
    }

    pub fn alignment(mut self, alignment: Alignment) -> Paragraph<'a> {
        self.alignment = alignment;
        self
    }

    pub fn left_aligned(self) -> Paragraph<'a> {
        self.alignment(Alignment::Left)
    }

    pub fn centered(self) -> Paragraph<'a> {
        self.alignment(Alignment::Center)
    }

    pub fn right_aligned(self) -> Paragraph<'a> {
        self.alignment(Alignment::Right)
    }

    /// Rows the text takes at `width` (with wrapping as set).
    pub fn line_count(&self, width: u16) -> usize {
        match self.wrap {
            Some(w) => self.text.lines.iter().map(|l| wrap_line(l, width as usize, w.trim).len().max(1)).sum(),
            None => self.text.lines.len(),
        }
    }

    pub fn line_width(&self) -> usize {
        self.text.width()
    }
}

/// One wrapped row: styled pieces of the original line.
type Row<'a> = Vec<(String, Style)>;

/// Word-wraps a line to `width` columns, breaking inside a word only when the word alone is too long. With `trim`,
/// whitespace at the start of each wrapped row is dropped, as ratatui does.
fn wrap_line(line: &Line<'_>, width: usize, trim: bool) -> Vec<Row<'static>> {
    if width == 0 {
        return Vec::new();
    }
    // Flatten into (char, style) then into words that keep their trailing spaces.
    let chars: Vec<(char, Style)> =
        line.spans.iter().flat_map(|s| s.content.chars().map(move |c| (c, s.style))).collect();
    let mut rows: Vec<Vec<(char, Style)>> = vec![Vec::new()];
    let mut row_width = 0usize;
    let mut i = 0;
    while i < chars.len() {
        // A word: non-space chars, then the spaces after them.
        let start = i;
        while i < chars.len() && !chars[i].0.is_whitespace() {
            i += 1;
        }
        let word_end = i;
        while i < chars.len() && chars[i].0.is_whitespace() {
            i += 1;
        }
        let word = &chars[start..word_end];
        let spaces = &chars[word_end..i];
        let word_width: usize = word.iter().map(|(c, _)| char_width(*c)).sum();
        if row_width > 0 && row_width + word_width > width {
            rows.push(Vec::new());
            row_width = 0;
        }
        for &(c, s) in word {
            let w = char_width(c);
            if row_width + w > width && row_width > 0 {
                rows.push(Vec::new());
                row_width = 0;
            }
            rows.last_mut().expect("a row exists").push((c, s));
            row_width += w;
        }
        for &(c, s) in spaces {
            let w = char_width(c).max(1);
            if row_width + w > width {
                rows.push(Vec::new());
                row_width = 0;
                if trim {
                    continue;
                }
            }
            if trim && row_width == 0 && rows.len() > 1 {
                continue;
            }
            rows.last_mut().expect("a row exists").push((' ', s));
            row_width += w;
        }
    }
    if trim && let Some(first) = rows.first_mut() {
        let lead = first.iter().take_while(|(c, _)| c.is_whitespace()).count();
        first.drain(..lead);
    }
    rows.into_iter()
        .map(|r| {
            let mut out: Row<'static> = Vec::new();
            for (c, s) in r {
                match out.last_mut() {
                    Some((text, style)) if *style == s => text.push(c),
                    _ => out.push((c.to_string(), s)),
                }
            }
            out
        })
        .collect()
}

impl Widget for Paragraph<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let area = area.intersection(buf.area);
        buf.set_style(area, self.style);
        let inner = match self.block {
            Some(block) => {
                let inner = block.inner(area);
                block.render(area, buf);
                inner
            }
            None => area,
        };
        if inner.is_empty() {
            return;
        }
        let base = self.style.patch(self.text.style);
        let fallback = self.text.alignment.unwrap_or(self.alignment);
        let mut rows: Vec<Line<'static>> = Vec::new();
        for line in &self.text.lines {
            let alignment = line.alignment.or(Some(fallback));
            match self.wrap {
                Some(w) => {
                    let wrapped = wrap_line(line, inner.width as usize, w.trim);
                    if wrapped.is_empty() {
                        rows.push(Line { spans: Vec::new(), style: line.style, alignment });
                    }
                    for r in wrapped {
                        rows.push(Line {
                            spans: r.into_iter().map(|(t, s)| Span::styled(t, s)).collect(),
                            style: line.style,
                            alignment,
                        });
                    }
                }
                None => {
                    // Horizontal scroll: drop the first `scroll.1` columns.
                    let mut skip = self.scroll.1 as usize;
                    let mut spans = Vec::new();
                    for span in &line.spans {
                        let mut text = String::new();
                        for c in span.content.chars() {
                            let w = char_width(c);
                            if skip >= w && w > 0 {
                                skip -= w;
                                continue;
                            }
                            skip = 0;
                            text.push(c);
                        }
                        spans.push(Span::styled(text, span.style));
                    }
                    rows.push(Line { spans, style: line.style, alignment });
                }
            }
        }
        for (line, row) in rows.iter().skip(self.scroll.0 as usize).zip(inner.rows()) {
            line.render_aligned(row, buf, fallback, base);
        }
    }
}
