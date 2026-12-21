//! Styled text: Span (one style), Line (spans on one row) and Text (lines).

use crate::buffer::Buffer;
use crate::layout::{Alignment, Rect};
use crate::style::Style;
use crate::widgets::Widget;
use std::borrow::Cow;
use std::fmt;

#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
pub struct Span<'a> {
    pub content: Cow<'a, str>,
    pub style: Style,
}

impl<'a> Span<'a> {
    pub fn raw<T: Into<Cow<'a, str>>>(content: T) -> Span<'a> {
        Span { content: content.into(), style: Style::default() }
    }

    pub fn styled<T: Into<Cow<'a, str>>, S: Into<Style>>(content: T, style: S) -> Span<'a> {
        Span { content: content.into(), style: style.into() }
    }

    pub fn style<S: Into<Style>>(mut self, style: S) -> Span<'a> {
        self.style = style.into();
        self
    }

    pub fn content<T: Into<Cow<'a, str>>>(mut self, content: T) -> Span<'a> {
        self.content = content.into();
        self
    }

    pub fn width(&self) -> usize {
        crate::width::str_width(&self.content)
    }

    pub fn patch_style<S: Into<Style>>(mut self, style: S) -> Span<'a> {
        self.style = self.style.patch(style);
        self
    }
}

impl<'a> From<&'a str> for Span<'a> {
    fn from(s: &'a str) -> Span<'a> {
        Span::raw(s)
    }
}

impl From<String> for Span<'_> {
    fn from(s: String) -> Self {
        Span::raw(s)
    }
}

impl<'a> From<&'a String> for Span<'a> {
    fn from(s: &'a String) -> Span<'a> {
        Span::raw(s.as_str())
    }
}

impl<'a> From<Cow<'a, str>> for Span<'a> {
    fn from(s: Cow<'a, str>) -> Span<'a> {
        Span::raw(s)
    }
}

impl fmt::Display for Span<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.content)
    }
}

impl Widget for Span<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        buf.set_stringn(area.x, area.y, &self.content, area.width as usize, self.style);
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
pub struct Line<'a> {
    pub spans: Vec<Span<'a>>,
    pub style: Style,
    pub alignment: Option<Alignment>,
}

impl<'a> Line<'a> {
    pub fn raw<T: Into<Cow<'a, str>>>(content: T) -> Line<'a> {
        Line::from(Span::raw(content))
    }

    pub fn styled<T: Into<Cow<'a, str>>, S: Into<Style>>(content: T, style: S) -> Line<'a> {
        Line { spans: vec![Span::raw(content)], style: style.into(), alignment: None }
    }

    pub fn style<S: Into<Style>>(mut self, style: S) -> Line<'a> {
        self.style = style.into();
        self
    }

    pub fn alignment(mut self, alignment: Alignment) -> Line<'a> {
        self.alignment = Some(alignment);
        self
    }

    pub fn left_aligned(self) -> Line<'a> {
        self.alignment(Alignment::Left)
    }

    pub fn centered(self) -> Line<'a> {
        self.alignment(Alignment::Center)
    }

    pub fn right_aligned(self) -> Line<'a> {
        self.alignment(Alignment::Right)
    }

    pub fn width(&self) -> usize {
        self.spans.iter().map(Span::width).sum()
    }

    pub fn push_span<S: Into<Span<'a>>>(&mut self, span: S) {
        self.spans.push(span.into());
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Span<'a>> {
        self.spans.iter()
    }

    /// Draws the line in one row, aligned, clipped to `area` width; returns nothing.
    pub(crate) fn render_aligned(&self, area: Rect, buf: &mut Buffer, fallback: Alignment, base: Style) {
        if area.is_empty() {
            return;
        }
        let width = self.width().min(area.width as usize) as u16;
        let offset = match self.alignment.unwrap_or(fallback) {
            Alignment::Left => 0,
            Alignment::Center => (area.width - width) / 2,
            Alignment::Right => area.width - width,
        };
        let style = base.patch(self.style);
        buf.set_style(area, style);
        let mut x = area.x + offset;
        let end = area.right();
        for span in &self.spans {
            if x >= end {
                break;
            }
            let (nx, _) = buf.set_stringn(x, area.y, &span.content, (end - x) as usize, style.patch(span.style));
            x = nx;
        }
    }
}

impl<'a> From<&'a str> for Line<'a> {
    fn from(s: &'a str) -> Line<'a> {
        Line::from(Span::raw(s))
    }
}

impl From<String> for Line<'_> {
    fn from(s: String) -> Self {
        Line::from(Span::raw(s))
    }
}

impl<'a> From<&'a String> for Line<'a> {
    fn from(s: &'a String) -> Line<'a> {
        Line::from(Span::raw(s.as_str()))
    }
}

impl<'a> From<Cow<'a, str>> for Line<'a> {
    fn from(s: Cow<'a, str>) -> Line<'a> {
        Line::from(Span::raw(s))
    }
}

impl<'a> From<Span<'a>> for Line<'a> {
    fn from(span: Span<'a>) -> Line<'a> {
        Line { spans: vec![span], style: Style::default(), alignment: None }
    }
}

impl<'a> From<Vec<Span<'a>>> for Line<'a> {
    fn from(spans: Vec<Span<'a>>) -> Line<'a> {
        Line { spans, style: Style::default(), alignment: None }
    }
}

impl<'a> FromIterator<Span<'a>> for Line<'a> {
    fn from_iter<I: IntoIterator<Item = Span<'a>>>(iter: I) -> Self {
        Line::from(iter.into_iter().collect::<Vec<_>>())
    }
}

impl fmt::Display for Line<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for s in &self.spans {
            f.write_str(&s.content)?;
        }
        Ok(())
    }
}

impl Widget for Line<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        self.render_aligned(Rect { height: area.height.min(1), ..area }, buf, Alignment::Left, Style::default());
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
pub struct Text<'a> {
    pub lines: Vec<Line<'a>>,
    pub style: Style,
    pub alignment: Option<Alignment>,
}

impl<'a> Text<'a> {
    pub fn raw<T: Into<Cow<'a, str>>>(content: T) -> Text<'a> {
        Text::from(content.into())
    }

    pub fn styled<T: Into<Cow<'a, str>>, S: Into<Style>>(content: T, style: S) -> Text<'a> {
        Text { style: style.into(), ..Text::raw(content) }
    }

    pub fn style<S: Into<Style>>(mut self, style: S) -> Text<'a> {
        self.style = style.into();
        self
    }

    pub fn alignment(mut self, alignment: Alignment) -> Text<'a> {
        self.alignment = Some(alignment);
        self
    }

    pub fn width(&self) -> usize {
        self.lines.iter().map(Line::width).max().unwrap_or(0)
    }

    pub fn height(&self) -> usize {
        self.lines.len()
    }

    pub fn push_line<L: Into<Line<'a>>>(&mut self, line: L) {
        self.lines.push(line.into());
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Line<'a>> {
        self.lines.iter()
    }
}

impl<'a> From<Cow<'a, str>> for Text<'a> {
    fn from(s: Cow<'a, str>) -> Text<'a> {
        let lines = match s {
            Cow::Borrowed(b) => b.lines().map(Line::from).collect(),
            Cow::Owned(o) => o.lines().map(|l| Line::from(l.to_string())).collect(),
        };
        Text { lines, style: Style::default(), alignment: None }
    }
}

impl<'a> From<&'a str> for Text<'a> {
    fn from(s: &'a str) -> Text<'a> {
        Text::from(Cow::Borrowed(s))
    }
}

impl From<String> for Text<'_> {
    fn from(s: String) -> Self {
        Text::from(Cow::<str>::Owned(s))
    }
}

impl<'a> From<&'a String> for Text<'a> {
    fn from(s: &'a String) -> Text<'a> {
        Text::from(s.as_str())
    }
}

impl<'a> From<Span<'a>> for Text<'a> {
    fn from(span: Span<'a>) -> Text<'a> {
        Text::from(Line::from(span))
    }
}

impl<'a> From<Line<'a>> for Text<'a> {
    fn from(line: Line<'a>) -> Text<'a> {
        Text { lines: vec![line], style: Style::default(), alignment: None }
    }
}

impl<'a> From<Vec<Line<'a>>> for Text<'a> {
    fn from(lines: Vec<Line<'a>>) -> Text<'a> {
        Text { lines, style: Style::default(), alignment: None }
    }
}

impl<'a> FromIterator<Line<'a>> for Text<'a> {
    fn from_iter<I: IntoIterator<Item = Line<'a>>>(iter: I) -> Self {
        Text::from(iter.into_iter().collect::<Vec<_>>())
    }
}

impl<'a> IntoIterator for Text<'a> {
    type Item = Line<'a>;
    type IntoIter = std::vec::IntoIter<Line<'a>>;
    fn into_iter(self) -> Self::IntoIter {
        self.lines.into_iter()
    }
}

impl fmt::Display for Text<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, l) in self.lines.iter().enumerate() {
            if i > 0 {
                f.write_str("\n")?;
            }
            write!(f, "{l}")?;
        }
        Ok(())
    }
}

impl Widget for Text<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let fallback = self.alignment.unwrap_or_default();
        for (line, row) in self.lines.iter().zip(area.rows()) {
            line.render_aligned(row, buf, fallback, self.style);
        }
    }
}
