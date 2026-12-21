//! Renders an event stream to HTML in the same shape as the original's `html` module.

use std::collections::HashMap;
use std::fmt;
use std::io;

use crate::{Alignment, BlockQuoteKind, CodeBlockKind, Event, LinkType, Tag, TagEnd};

/// Copies `s` in whole runs, replacing only the characters `entity` names; all of them are ASCII.
fn escape(out: &mut String, s: &str, entity: impl Fn(u8) -> Option<&'static str>) {
    let mut done = 0;
    for (i, b) in s.bytes().enumerate() {
        if let Some(replacement) = entity(b) {
            out.push_str(&s[done..i]);
            out.push_str(replacement);
            done = i + 1;
        }
    }
    out.push_str(&s[done..]);
}

fn body_entity(b: u8) -> Option<&'static str> {
    match b {
        b'&' => Some("&amp;"),
        b'<' => Some("&lt;"),
        b'>' => Some("&gt;"),
        _ => None,
    }
}

fn escape_body(out: &mut String, s: &str) {
    escape(out, s, body_entity);
}

fn escape_attr(out: &mut String, s: &str) {
    escape(out, s, |b| if b == b'"' { Some("&quot;") } else { body_entity(b) });
}

fn escape_href(out: &mut String, s: &str) {
    for b in s.bytes() {
        match b {
            b'&' => out.push_str("&amp;"),
            b'\'' => out.push_str("&#x27;"),
            b'!' | b'#' | b'$' | b'%' | b'(' | b')' | b'*' | b'+' | b',' | b'-' | b'.' | b'/' | b':' | b';' | b'='
            | b'?' | b'@' | b'_' | b'~' => out.push(b as char),
            b if b.is_ascii_alphanumeric() => out.push(b as char),
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
}

struct Writer {
    out: String,
    in_head: bool,
    aligns: Vec<Alignment>,
    cell: usize,
    numbers: HashMap<String, usize>,
    skip: usize,
}

impl Writer {
    fn newline(&mut self) {
        if !self.out.is_empty() && !self.out.ends_with('\n') {
            self.out.push('\n');
        }
    }

    fn footnote_number(&mut self, name: &str) -> usize {
        let next = self.numbers.len() + 1;
        *self.numbers.entry(name.to_string()).or_insert(next)
    }

    fn run<'a, I: Iterator<Item = Event<'a>>>(&mut self, mut iter: I) {
        while let Some(event) = iter.next() {
            if self.skip > 0 {
                if let Event::End(TagEnd::MetadataBlock(_)) = event {
                    self.skip -= 1;
                }
                continue;
            }
            match event {
                Event::Start(tag) => self.start(tag, &mut iter),
                Event::End(tag) => self.end(tag),
                Event::Text(t) => escape_body(&mut self.out, &t),
                Event::Code(t) => {
                    self.out.push_str("<code>");
                    escape_body(&mut self.out, &t);
                    self.out.push_str("</code>");
                }
                Event::InlineMath(t) => {
                    self.out.push_str("<span class=\"math math-inline\">");
                    escape_body(&mut self.out, &t);
                    self.out.push_str("</span>");
                }
                Event::DisplayMath(t) => {
                    self.out.push_str("<span class=\"math math-display\">");
                    escape_body(&mut self.out, &t);
                    self.out.push_str("</span>");
                }
                Event::Html(t) | Event::InlineHtml(t) => self.out.push_str(&t),
                Event::SoftBreak => self.out.push('\n'),
                Event::HardBreak => self.out.push_str("<br />\n"),
                Event::Rule => {
                    self.newline();
                    self.out.push_str("<hr />\n");
                }
                Event::FootnoteReference(name) => {
                    let n = self.footnote_number(&name);
                    self.out.push_str("<sup class=\"footnote-reference\"><a href=\"#");
                    escape_attr(&mut self.out, &name);
                    self.out.push_str(&format!("\">{n}</a></sup>"));
                }
                Event::TaskListMarker(true) => {
                    self.out.push_str("<input disabled=\"\" type=\"checkbox\" checked=\"\"/>\n")
                }
                Event::TaskListMarker(false) => self.out.push_str("<input disabled=\"\" type=\"checkbox\"/>\n"),
            }
        }
    }

    fn start<'a, I: Iterator<Item = Event<'a>>>(&mut self, tag: Tag<'a>, iter: &mut I) {
        match tag {
            Tag::Paragraph => {
                self.newline();
                self.out.push_str("<p>");
            }
            Tag::Heading { level, id, classes, attrs } => {
                self.newline();
                self.out.push_str(&format!("<{level}"));
                if let Some(id) = id {
                    self.out.push_str(" id=\"");
                    escape_attr(&mut self.out, &id);
                    self.out.push('"');
                }
                if !classes.is_empty() {
                    self.out.push_str(" class=\"");
                    let joined: Vec<&str> = classes.iter().map(|c| &**c).collect();
                    escape_attr(&mut self.out, &joined.join(" "));
                    self.out.push('"');
                }
                for (k, v) in attrs {
                    self.out.push(' ');
                    escape_attr(&mut self.out, &k);
                    self.out.push_str("=\"");
                    if let Some(v) = v {
                        escape_attr(&mut self.out, &v);
                    }
                    self.out.push('"');
                }
                self.out.push('>');
            }
            Tag::Table(aligns) => {
                self.aligns = aligns;
                self.newline();
                self.out.push_str("<table>");
            }
            Tag::TableHead => {
                self.in_head = true;
                self.cell = 0;
                self.out.push_str("<thead><tr>");
            }
            Tag::TableRow => {
                self.cell = 0;
                self.out.push_str("<tr>");
            }
            Tag::TableCell => {
                self.out.push_str(if self.in_head { "<th" } else { "<td" });
                match self.aligns.get(self.cell) {
                    Some(Alignment::Left) => self.out.push_str(" style=\"text-align: left\""),
                    Some(Alignment::Center) => self.out.push_str(" style=\"text-align: center\""),
                    Some(Alignment::Right) => self.out.push_str(" style=\"text-align: right\""),
                    _ => {}
                }
                self.out.push('>');
            }
            Tag::BlockQuote(kind) => {
                self.newline();
                let class = match kind {
                    Some(BlockQuoteKind::Note) => " class=\"markdown-alert-note\"",
                    Some(BlockQuoteKind::Tip) => " class=\"markdown-alert-tip\"",
                    Some(BlockQuoteKind::Important) => " class=\"markdown-alert-important\"",
                    Some(BlockQuoteKind::Warning) => " class=\"markdown-alert-warning\"",
                    Some(BlockQuoteKind::Caution) => " class=\"markdown-alert-caution\"",
                    None => "",
                };
                self.out.push_str(&format!("<blockquote{class}>\n"));
            }
            Tag::CodeBlock(kind) => {
                self.newline();
                match kind {
                    CodeBlockKind::Fenced(info) => match info.split(' ').next().filter(|l| !l.is_empty()) {
                        Some(lang) => {
                            self.out.push_str("<pre><code class=\"language-");
                            escape_attr(&mut self.out, lang);
                            self.out.push_str("\">");
                        }
                        None => self.out.push_str("<pre><code>"),
                    },
                    CodeBlockKind::Indented => self.out.push_str("<pre><code>"),
                }
            }
            Tag::HtmlBlock => {}
            Tag::List(Some(1)) => {
                self.newline();
                self.out.push_str("<ol>\n");
            }
            Tag::List(Some(n)) => {
                self.newline();
                self.out.push_str(&format!("<ol start=\"{n}\">\n"));
            }
            Tag::List(None) => {
                self.newline();
                self.out.push_str("<ul>\n");
            }
            Tag::Item => {
                self.newline();
                self.out.push_str("<li>");
            }
            Tag::DefinitionList => {
                self.newline();
                self.out.push_str("<dl>\n");
            }
            Tag::DefinitionListTitle => {
                self.newline();
                self.out.push_str("<dt>");
            }
            Tag::DefinitionListDefinition => {
                self.newline();
                self.out.push_str("<dd>");
            }
            Tag::Emphasis => self.out.push_str("<em>"),
            Tag::Strong => self.out.push_str("<strong>"),
            Tag::Strikethrough => self.out.push_str("<del>"),
            Tag::Superscript => self.out.push_str("<sup>"),
            Tag::Subscript => self.out.push_str("<sub>"),
            Tag::Link { link_type, dest_url, title, .. } => {
                self.out.push_str("<a href=\"");
                if link_type == LinkType::Email {
                    self.out.push_str("mailto:");
                }
                escape_href(&mut self.out, &dest_url);
                if !title.is_empty() {
                    self.out.push_str("\" title=\"");
                    escape_attr(&mut self.out, &title);
                }
                self.out.push_str("\">");
            }
            Tag::Image { dest_url, title, .. } => {
                self.out.push_str("<img src=\"");
                escape_href(&mut self.out, &dest_url);
                self.out.push_str("\" alt=\"");
                self.alt_text(iter);
                self.out.push('"');
                if !title.is_empty() {
                    self.out.push_str(" title=\"");
                    escape_attr(&mut self.out, &title);
                    self.out.push('"');
                }
                self.out.push_str(" />");
            }
            Tag::FootnoteDefinition(name) => {
                self.newline();
                let n = self.footnote_number(&name);
                self.out.push_str("<div class=\"footnote-definition\" id=\"");
                escape_attr(&mut self.out, &name);
                self.out.push_str(&format!("\"><sup class=\"footnote-definition-label\">{n}</sup>"));
            }
            Tag::MetadataBlock(_) => self.skip += 1,
        }
    }

    /// Writes the plain text inside an image as its `alt` attribute, consuming events up to the image's end.
    fn alt_text<'a, I: Iterator<Item = Event<'a>>>(&mut self, iter: &mut I) {
        let mut depth = 0;
        for event in iter.by_ref() {
            match event {
                Event::Start(_) => depth += 1,
                Event::End(_) if depth == 0 => return,
                Event::End(_) => depth -= 1,
                Event::Text(t) | Event::Code(t) | Event::InlineMath(t) | Event::DisplayMath(t) => {
                    escape_attr(&mut self.out, &t)
                }
                Event::SoftBreak | Event::HardBreak => self.out.push(' '),
                _ => {}
            }
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => self.out.push_str("</p>\n"),
            TagEnd::Heading(level) => self.out.push_str(&format!("</{level}>\n")),
            TagEnd::Table => self.out.push_str("</tbody></table>\n"),
            TagEnd::TableHead => {
                self.in_head = false;
                self.out.push_str("</tr></thead><tbody>\n");
            }
            TagEnd::TableRow => self.out.push_str("</tr>\n"),
            TagEnd::TableCell => {
                self.out.push_str(if self.in_head { "</th>" } else { "</td>" });
                self.cell += 1;
            }
            TagEnd::BlockQuote(_) => self.out.push_str("</blockquote>\n"),
            TagEnd::CodeBlock => self.out.push_str("</code></pre>\n"),
            TagEnd::HtmlBlock => {}
            TagEnd::List(true) => self.out.push_str("</ol>\n"),
            TagEnd::List(false) => self.out.push_str("</ul>\n"),
            TagEnd::Item => self.out.push_str("</li>\n"),
            TagEnd::DefinitionList => self.out.push_str("</dl>\n"),
            TagEnd::DefinitionListTitle => self.out.push_str("</dt>\n"),
            TagEnd::DefinitionListDefinition => self.out.push_str("</dd>\n"),
            TagEnd::Emphasis => self.out.push_str("</em>"),
            TagEnd::Strong => self.out.push_str("</strong>"),
            TagEnd::Strikethrough => self.out.push_str("</del>"),
            TagEnd::Superscript => self.out.push_str("</sup>"),
            TagEnd::Subscript => self.out.push_str("</sub>"),
            TagEnd::Link => self.out.push_str("</a>"),
            TagEnd::Image => {}
            TagEnd::FootnoteDefinition => self.out.push_str("</div>\n"),
            TagEnd::MetadataBlock(_) => {}
        }
    }
}

fn render<'a, I: Iterator<Item = Event<'a>>>(iter: I) -> String {
    let mut w =
        Writer { out: String::new(), in_head: false, aligns: Vec::new(), cell: 0, numbers: HashMap::new(), skip: 0 };
    w.run(iter);
    w.out
}

/// Appends the HTML for `iter` to `s`.
pub fn push_html<'a, I: Iterator<Item = Event<'a>>>(s: &mut String, iter: I) {
    let html = render(iter);
    if s.is_empty() {
        *s = html;
    } else {
        s.push_str(&html);
    }
}

pub fn write_html_fmt<'a, I: Iterator<Item = Event<'a>>, W: fmt::Write>(mut writer: W, iter: I) -> fmt::Result {
    writer.write_str(&render(iter))
}

pub fn write_html_io<'a, I: Iterator<Item = Event<'a>>, W: io::Write>(mut writer: W, iter: I) -> io::Result<()> {
    writer.write_all(render(iter).as_bytes())
}
