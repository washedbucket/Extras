//! Block structure: splits the document into headings, paragraphs, lists, quotes, code, tables and so on, then
//! turns the blocks into events, handing paragraph text to the inline parser.

use std::collections::HashMap;

use crate::inline;
use crate::{
    Alignment, BlockQuoteKind, CodeBlockKind, CowStr, Event, HeadingLevel, MetadataBlockKind, Options, Tag, TagEnd,
};

/// What inline parsing needs to know about the whole document.
pub(crate) struct Ctx {
    pub(crate) opts: Options,
    /// Link reference definitions: normalized label to (destination, title).
    pub(crate) refs: HashMap<String, (String, String)>,
}

enum Block {
    Para(String),
    Heading(u8, String),
    Rule,
    Code(Option<String>, String),
    Html(String),
    Quote(Option<BlockQuoteKind>, Vec<Block>),
    List {
        start: Option<u64>,
        tight: bool,
        items: Vec<(Option<bool>, Vec<Block>)>,
    },
    Table(Vec<Alignment>, Vec<String>, Vec<Vec<String>>),
    Footnote(String, Vec<Block>),
    /// Terms, each with its definitions; a definition is (tight, blocks).
    DefList(Vec<(String, Vec<(bool, Vec<Block>)>)>),
    Meta(MetadataBlockKind, String),
}

pub(crate) type Events<'a> = std::iter::Flatten<std::vec::IntoIter<Vec<Event<'a>>>>;

pub(crate) fn parse<'a>(text: &str, opts: Options) -> Events<'a> {
    let text = if text.contains('\r') {
        std::borrow::Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        std::borrow::Cow::Borrowed(text)
    };
    let expanded: Vec<String>;
    let lines: Vec<&str> = if text.contains('\t') {
        expanded = text.lines().map(expand_tabs).collect();
        expanded.iter().map(String::as_str).collect()
    } else {
        text.lines().collect()
    };
    let mut blocks = Vec::new();
    let mut from = 0;
    if let Some((kind, body, used)) = metadata(&lines, opts) {
        blocks.push(Block::Meta(kind, body));
        from = used;
    }
    let lines = &lines[from..];
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let starts = if threads == 1 || text.len() < 1 << 16 || opts.contains(Options::ENABLE_DEFINITION_LIST) {
        vec![0]
    } else {
        section_starts(lines, lines.len().div_ceil(threads))
    };
    let mut ctx = Ctx { opts, refs: HashMap::new() };
    if let [_] = starts[..] {
        blocks.extend(parse_blocks(lines, &mut ctx));
        let mut out = Vec::new();
        render(blocks, &ctx, &mut out, false);
        return vec![out].into_iter().flatten();
    }
    let ends = starts.iter().skip(1).copied().chain([lines.len()]);
    let mut parts: Vec<Vec<Block>> = std::thread::scope(|scope| {
        let running: Vec<_> = starts
            .iter()
            .copied()
            .zip(ends)
            .map(|(start, end)| {
                scope.spawn(move || {
                    let mut ctx = Ctx { opts, refs: HashMap::new() };
                    (parse_blocks(&lines[start..end], &mut ctx), ctx.refs)
                })
            })
            .collect();
        running
            .into_iter()
            .map(|thread| {
                let (part, refs) = thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic));
                for (label, target) in refs {
                    ctx.refs.entry(label).or_insert(target);
                }
                part
            })
            .collect()
    });
    if let Some(first) = parts.first_mut() {
        blocks.append(first);
        std::mem::swap(first, &mut blocks);
    }
    let ctx = &ctx;
    std::thread::scope(|scope| {
        let running: Vec<_> = parts
            .into_iter()
            .map(|part| {
                scope.spawn(move || {
                    let mut events = Vec::new();
                    render(part, ctx, &mut events, false);
                    events
                })
            })
            .collect();
        running
            .into_iter()
            .map(|thread| thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
            .collect::<Vec<_>>()
    })
    .into_iter()
    .flatten()
}

fn section_starts(lines: &[&str], share: usize) -> Vec<usize> {
    let mut starts = vec![0];
    let mut open: Option<(char, usize)> = None;
    let mut after_blank = false;
    for (i, line) in lines.iter().enumerate() {
        let ind = indent(line);
        let t = &line[ind..];
        if let Some((mark, count)) = open {
            let end = t.trim_end();
            if ind < 4 && end.len() >= count && end.chars().all(|c| c == mark) {
                open = None;
            }
            after_blank = false;
            continue;
        }
        if is_blank(line) {
            after_blank = true;
            continue;
        }
        if after_blank
            && ind == 0
            && i >= starts.last().copied().unwrap_or(0) + share
            && list_marker(line).is_none()
            && !t.starts_with(':')
        {
            starts.push(i);
        }
        after_blank = false;
        if ind < 4
            && let Some((mark, count, _)) = fence(t)
        {
            if ind > 0 {
                return vec![0];
            }
            open = Some((mark, count));
        }
    }
    starts
}

/// Current limit: tabs become spaces to the next multiple of 4 everywhere (also inside code), upgrade if tabs must survive in code blocks.
fn expand_tabs(line: &str) -> String {
    if !line.contains('\t') {
        return line.to_string();
    }
    let mut out = String::with_capacity(line.len() + 8);
    let mut col = 0;
    for c in line.chars() {
        if c == '\t' {
            let n = 4 - col % 4;
            out.extend(std::iter::repeat_n(' ', n));
            col += n;
        } else {
            out.push(c);
            col += 1;
        }
    }
    out
}

fn metadata(lines: &[&str], opts: Options) -> Option<(MetadataBlockKind, String, usize)> {
    let first = lines.first()?.trim_end();
    let (kind, ends): (MetadataBlockKind, &[&str]) =
        if first == "---" && opts.contains(Options::ENABLE_YAML_STYLE_METADATA_BLOCKS) {
            (MetadataBlockKind::YamlStyle, &["---", "..."])
        } else if first == "+++" && opts.contains(Options::ENABLE_PLUSES_DELIMITED_METADATA_BLOCKS) {
            (MetadataBlockKind::PlusesStyle, &["+++"])
        } else {
            return None;
        };
    if lines.get(1).is_none_or(|l| is_blank(l)) {
        return None;
    }
    let end = lines.iter().skip(1).position(|l| ends.contains(&l.trim_end()))? + 1;
    let mut body = lines[1..end].join("\n");
    body.push('\n');
    Some((kind, body, end + 1))
}

fn is_blank(l: &str) -> bool {
    l.trim().is_empty()
}

fn indent(l: &str) -> usize {
    l.len() - l.trim_start_matches(' ').len()
}

fn atx(t: &str) -> Option<(u8, String)> {
    let n = t.len() - t.trim_start_matches('#').len();
    if n == 0 || n > 6 {
        return None;
    }
    let rest = &t[n..];
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    let mut content = rest.trim();
    let stripped = content.trim_end_matches('#');
    if stripped.is_empty() {
        content = "";
    } else if stripped.ends_with(' ') {
        content = stripped.trim_end();
    }
    Some((n as u8, content.to_string()))
}

fn rule(t: &str) -> bool {
    let t = t.trim_end();
    let Some(c) = t.chars().next() else { return false };
    matches!(c, '*' | '-' | '_') && t.chars().all(|x| x == c || x == ' ') && t.chars().filter(|&x| x == c).count() >= 3
}

fn fence(t: &str) -> Option<(char, usize, String)> {
    let c = t.chars().next()?;
    if c != '`' && c != '~' {
        return None;
    }
    let n = t.len() - t.trim_start_matches(c).len();
    if n < 3 {
        return None;
    }
    let info = t[n..].trim();
    if c == '`' && info.contains('`') {
        return None;
    }
    Some((c, n, info.to_string()))
}

#[derive(Clone, Copy)]
struct Marker {
    ordered: bool,
    ch: char,
    start: u64,
    /// Column where the item's content starts.
    width: usize,
    empty: bool,
}

fn list_marker(line: &str) -> Option<Marker> {
    let ind = indent(line);
    if ind >= 4 {
        return None;
    }
    let t = &line[ind..];
    if rule(t) {
        return None;
    }
    let (ordered, ch, start, mlen) = match t.chars().next()? {
        c @ ('-' | '+' | '*') => (false, c, 0, 1),
        _ => {
            let digits = t.len() - t.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            if digits == 0 || digits > 9 {
                return None;
            }
            let d = t[digits..].chars().next()?;
            if d != '.' && d != ')' {
                return None;
            }
            (true, d, t[..digits].parse().ok()?, digits + 1)
        }
    };
    let rest = &t[mlen..];
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    let spaces = indent(rest);
    let empty = is_blank(rest);
    let width = if empty || spaces > 4 { ind + mlen + 1 } else { ind + mlen + spaces };
    Some(Marker { ordered, ch, start, width, empty })
}

fn html_start(t: &str) -> bool {
    let mut it = t.chars();
    if it.next() != Some('<') {
        return false;
    }
    match it.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '!' || c == '?' => true,
        Some('/') => it.next().is_some_and(|c| c.is_ascii_alphabetic()),
        _ => false,
    }
}

fn quote_start(line: &str) -> bool {
    indent(line) < 4 && line.trim_start().starts_with('>')
}

/// Whether a line would start a new block and so cannot continue a paragraph lazily.
fn starts_block(line: &str) -> bool {
    if is_blank(line) {
        return true;
    }
    let ind = indent(line);
    if ind >= 4 {
        return false;
    }
    let t = &line[ind..];
    atx(t).is_some()
        || rule(t)
        || fence(t).is_some()
        || t.starts_with('>')
        || list_marker(line).is_some_and(|m| !m.empty && (!m.ordered || m.start == 1))
}

pub(crate) fn normalize_label(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Parses `[label]: destination "title"` on one line.
/// Current limit: definitions must fit on one line, upgrade if multi-line reference definitions are needed.
fn ref_def(line: &str) -> Option<(String, String, String)> {
    let t = line.trim_start();
    let rest = t.strip_prefix('[')?;
    let close = rest.find(']')?;
    let label = &rest[..close];
    if label.trim().is_empty() || label.starts_with('^') || label.contains('[') {
        return None;
    }
    let after = rest[close + 1..].strip_prefix(':')?.trim_start();
    if after.is_empty() {
        return None;
    }
    let (dest, rest) = if let Some(r) = after.strip_prefix('<') {
        let e = r.find('>')?;
        (&r[..e], &r[e + 1..])
    } else {
        let e = after.find(' ').unwrap_or(after.len());
        (&after[..e], &after[e..])
    };
    let rest = rest.trim();
    let title = if rest.is_empty() {
        String::new()
    } else {
        let open = rest.chars().next()?;
        let close = match open {
            '"' => '"',
            '\'' => '\'',
            '(' => ')',
            _ => return None,
        };
        let inner = rest[1..].strip_suffix(close)?;
        inline::unescape(inner)
    };
    Some((normalize_label(label), inline::unescape(dest), title))
}

fn split_row(t: &str) -> Vec<String> {
    let mut t = t.trim();
    if let Some(r) = t.strip_prefix('|') {
        t = r;
    }
    if t.ends_with('|') && !t.ends_with("\\|") {
        t = &t[..t.len() - 1];
    }
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut chars = t.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                cur.push('|');
                chars.next();
            }
            '|' => cells.push(std::mem::take(&mut cur).trim().to_string()),
            _ => cur.push(c),
        }
    }
    cells.push(cur.trim().to_string());
    cells
}

fn table_delim(t: &str) -> Option<Vec<Alignment>> {
    if !t.contains('-') {
        return None;
    }
    split_row(t)
        .iter()
        .map(|c| {
            let left = c.starts_with(':');
            let right = c.ends_with(':');
            let core = c.trim_matches(':');
            if core.is_empty() || !core.chars().all(|x| x == '-') {
                return None;
            }
            Some(match (left, right) {
                (true, true) => Alignment::Center,
                (true, false) => Alignment::Left,
                (false, true) => Alignment::Right,
                _ => Alignment::None,
            })
        })
        .collect()
}

fn flush_para(para: &mut Vec<&str>, out: &mut Vec<Block>, ctx: &mut Ctx) {
    let mut lines = std::mem::take(para);
    let mut used = 0;
    while let Some((label, dest, title)) = lines.get(used).and_then(|l| ref_def(l)) {
        ctx.refs.entry(label).or_insert((dest, title));
        used += 1;
    }
    lines.drain(..used);
    if !lines.is_empty() {
        let mut text = lines.join("\n");
        text.truncate(text.trim_end().len());
        out.push(Block::Para(text));
    }
}

fn parse_blocks(lines: &[&str], ctx: &mut Ctx) -> Vec<Block> {
    let mut out = Vec::new();
    let mut para: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = &lines[i];
        if is_blank(line) {
            flush_para(&mut para, &mut out, ctx);
            i += 1;
            continue;
        }
        let ind = indent(line);
        if ind >= 4 {
            if !para.is_empty() {
                para.push(line.trim_start());
                i += 1;
                continue;
            }
            let mut body: Vec<&str> = Vec::new();
            while i < lines.len() && (is_blank(&lines[i]) || indent(&lines[i]) >= 4) {
                let l = &lines[i];
                body.push(if l.len() >= 4 { &l[4..] } else { "" });
                i += 1;
            }
            while body.last().is_some_and(|l| is_blank(l)) {
                body.pop();
            }
            let mut text = body.join("\n");
            text.push('\n');
            out.push(Block::Code(None, text));
            continue;
        }
        let t = &line[ind..];
        if !para.is_empty() {
            let tt = t.trim_end();
            let level = if !tt.is_empty() && tt.chars().all(|c| c == '=') {
                1
            } else if !tt.is_empty() && tt.chars().all(|c| c == '-') {
                2
            } else {
                0
            };
            if level > 0 {
                let mut lines = std::mem::take(&mut para);
                while let Some((label, dest, title)) = lines.first().and_then(|l| ref_def(l)) {
                    ctx.refs.entry(label).or_insert((dest, title));
                    lines.remove(0);
                }
                if lines.is_empty() {
                    para.push(t);
                } else {
                    out.push(Block::Heading(level, lines.join("\n").trim().to_string()));
                }
                i += 1;
                continue;
            }
        }
        if ctx.opts.contains(Options::ENABLE_DEFINITION_LIST)
            && (t.starts_with(": ") || t == ":")
            && (!para.is_empty() || matches!(out.last(), Some(Block::DefList(_))))
        {
            let mut body = vec![t[1..].trim_start()];
            i += 1;
            while i < lines.len() {
                let l = &lines[i];
                if is_blank(l) {
                    // A blank line belongs to the definition only if indented content follows it.
                    if lines[i + 1..].iter().find(|n| !is_blank(n)).is_some_and(|n| indent(n) >= 2) {
                        body.push("");
                    } else {
                        break;
                    }
                } else if indent(l) >= 2 {
                    body.push(&l[2..]);
                } else if body.last().is_some_and(|p| !is_blank(p))
                    && !starts_block(l)
                    && !l.trim_start().starts_with(':')
                {
                    body.push(l.trim_start());
                } else {
                    break;
                }
                i += 1;
            }
            let tight = !body.iter().any(|l| is_blank(l));
            let inner = parse_blocks(&body, ctx);
            if !para.is_empty() {
                let title = std::mem::take(&mut para).join("\n");
                match out.last_mut() {
                    Some(Block::DefList(items)) => items.push((title, vec![(tight, inner)])),
                    _ => out.push(Block::DefList(vec![(title, vec![(tight, inner)])])),
                }
            } else if let Some(Block::DefList(items)) = out.last_mut()
                && let Some(item) = items.last_mut()
            {
                item.1.push((tight, inner));
            }
            continue;
        }
        if let Some((level, text)) = atx(t) {
            flush_para(&mut para, &mut out, ctx);
            out.push(Block::Heading(level, text));
            i += 1;
            continue;
        }
        if rule(t) {
            flush_para(&mut para, &mut out, ctx);
            out.push(Block::Rule);
            i += 1;
            continue;
        }
        if let Some((ch, n, info)) = fence(t) {
            flush_para(&mut para, &mut out, ctx);
            i += 1;
            let mut body = String::new();
            while i < lines.len() {
                let l = &lines[i];
                let li = indent(l);
                let lt = l[li..].trim_end();
                i += 1;
                if li < 4 && lt.len() >= n && lt.chars().all(|c| c == ch) {
                    break;
                }
                body.push_str(&l[li.min(ind)..]);
                body.push('\n');
            }
            out.push(Block::Code(Some(info), body));
            continue;
        }
        if t.starts_with('>') {
            flush_para(&mut para, &mut out, ctx);
            let mut q: Vec<&str> = Vec::new();
            while i < lines.len() {
                let l = &lines[i];
                if quote_start(l) {
                    let s = &l.trim_start()[1..];
                    q.push(s.strip_prefix(' ').unwrap_or(s));
                } else if !is_blank(l) && q.last().is_some_and(|p| !is_blank(p) && !starts_block(p)) && !starts_block(l)
                {
                    q.push(l.trim_start());
                } else {
                    break;
                }
                i += 1;
            }
            let mut kind = None;
            if ctx.opts.contains(Options::ENABLE_GFM)
                && let Some(first) = q.first()
            {
                kind = match first.trim().to_ascii_uppercase().as_str() {
                    "[!NOTE]" => Some(BlockQuoteKind::Note),
                    "[!TIP]" => Some(BlockQuoteKind::Tip),
                    "[!IMPORTANT]" => Some(BlockQuoteKind::Important),
                    "[!WARNING]" => Some(BlockQuoteKind::Warning),
                    "[!CAUTION]" => Some(BlockQuoteKind::Caution),
                    _ => None,
                };
                if kind.is_some() {
                    q.remove(0);
                }
            }
            let inner = parse_blocks(&q, ctx);
            out.push(Block::Quote(kind, inner));
            continue;
        }
        if para.is_empty() && html_start(t) {
            // Current limit: every HTML block ends at a blank line, upgrade if <pre>/<script> blocks with blank lines matter.
            let mut text = String::new();
            while i < lines.len() && !is_blank(&lines[i]) {
                text.push_str(&lines[i]);
                text.push('\n');
                i += 1;
            }
            out.push(Block::Html(text));
            continue;
        }
        if para.is_empty()
            && ctx.opts.contains(Options::ENABLE_FOOTNOTES)
            && t.starts_with("[^")
            && let Some(close) = t.find("]:")
        {
            let label = &t[2..close];
            if !label.is_empty() && !label.contains(char::is_whitespace) {
                let mut body = vec![t[close + 2..].trim_start()];
                i += 1;
                while i < lines.len() {
                    let l = &lines[i];
                    if indent(l) >= 4 {
                        body.push(&l[4..]);
                    } else if is_blank(l) {
                        body.push("");
                    } else if body.last().is_some_and(|p| !is_blank(p)) && !starts_block(l) {
                        body.push(l.trim_start());
                    } else {
                        break;
                    }
                    i += 1;
                }
                let inner = parse_blocks(&body, ctx);
                out.push(Block::Footnote(label.to_string(), inner));
                continue;
            }
        }
        if para.is_empty() && ctx.opts.contains(Options::ENABLE_TABLES) && t.contains('|') {
            let head = split_row(t);
            if let Some(aligns) = lines.get(i + 1).and_then(|l| table_delim(l))
                && aligns.len() == head.len()
            {
                i += 2;
                let mut rows = Vec::new();
                while i < lines.len() && !starts_block(&lines[i]) {
                    let mut row = split_row(&lines[i]);
                    row.resize(head.len(), String::new());
                    rows.push(row);
                    i += 1;
                }
                out.push(Block::Table(aligns, head, rows));
                continue;
            }
        }
        if let Some(m) = list_marker(line)
            && (para.is_empty() || (!m.empty && (!m.ordered || m.start == 1)))
        {
            flush_para(&mut para, &mut out, ctx);
            let (block, next) = parse_list(lines, i, m, ctx);
            out.push(block);
            i = next;
            continue;
        }
        para.push(t);
        i += 1;
    }
    flush_para(&mut para, &mut out, ctx);
    out
}

fn parse_list(lines: &[&str], mut i: usize, first: Marker, ctx: &mut Ctx) -> (Block, usize) {
    let mut m = first;
    let mut items = Vec::new();
    let mut loose = false;
    loop {
        let w = m.width;
        let line = &lines[i];
        let mut body: Vec<&str> = vec![if line.len() > w { &line[w..] } else { "" }];
        i += 1;
        while i < lines.len() {
            let l = &lines[i];
            if is_blank(l) {
                // An item that starts empty ends at the first blank line.
                if body.len() == 1 && is_blank(&body[0]) {
                    break;
                }
                body.push("");
            } else if indent(l) >= w {
                body.push(&l[w..]);
            } else if body.last().is_some_and(|p| is_blank(p)) || list_marker(l).is_some() || starts_block(l) {
                break;
            } else {
                body.push(l.trim_start());
            }
            i += 1;
        }
        let mut trailing = 0;
        while body.len() > 1 && body.last().is_some_and(|p| is_blank(p)) {
            body.pop();
            trailing += 1;
        }
        let mut task = None;
        if ctx.opts.contains(Options::ENABLE_TASKLISTS) {
            let b = &body[0];
            for (mark, val) in [("[ ]", false), ("[x]", true), ("[X]", true)] {
                if let Some(rest) = b.strip_prefix(mark)
                    && (rest.is_empty() || rest.starts_with(' '))
                {
                    task = Some(val);
                    body[0] = rest.trim_start();
                    break;
                }
            }
        }
        // Current limit: a blank line anywhere between an item's blocks makes the list loose, even inside a nested list, upgrade with exact CommonMark looseness if output differs.
        let inner = parse_blocks(&body, ctx);
        if inner.len() > 1 && body.iter().any(|l| is_blank(l)) && !matches!(inner.last(), Some(Block::Code(..))) {
            loose = true;
        }
        items.push((task, inner));
        let next = lines.get(i).and_then(|l| list_marker(l));
        match next {
            Some(n) if n.ordered == m.ordered && n.ch == m.ch => {
                if trailing > 0 {
                    loose = true;
                }
                m = n;
            }
            _ => break,
        }
    }
    let start = if first.ordered { Some(first.start) } else { None };
    (Block::List { start, tight: !loose, items }, i)
}

type Attrs<'a> = (Option<CowStr<'a>>, Vec<CowStr<'a>>, Vec<(CowStr<'a>, Option<CowStr<'a>>)>);

/// Splits a trailing `{#id .class key=value}` off heading text.
fn heading_attrs<'a>(text: &str) -> (String, Attrs<'a>) {
    let mut none: Attrs<'a> = (None, Vec::new(), Vec::new());
    let t = text.trim_end();
    let Some(open) = t.rfind('{').filter(|_| t.ends_with('}')) else { return (text.to_string(), none) };
    for part in t[open + 1..t.len() - 1].split_whitespace() {
        if let Some(id) = part.strip_prefix('#') {
            none.0 = Some(CowStr::from(id.to_string()));
        } else if let Some(c) = part.strip_prefix('.') {
            none.1.push(CowStr::from(c.to_string()));
        } else if let Some((k, v)) = part.split_once('=') {
            none.2.push((CowStr::from(k.to_string()), Some(CowStr::from(v.to_string()))));
        } else {
            none.2.push((CowStr::from(part.to_string()), None));
        }
    }
    (t[..open].trim_end().to_string(), none)
}

fn render<'a>(blocks: Vec<Block>, ctx: &Ctx, out: &mut Vec<Event<'a>>, tight: bool) {
    for b in blocks {
        match b {
            Block::Para(s) => {
                if tight {
                    inline::inlines(&s, ctx, out);
                } else {
                    out.push(Event::Start(Tag::Paragraph));
                    inline::inlines(&s, ctx, out);
                    out.push(Event::End(TagEnd::Paragraph));
                }
            }
            Block::Heading(level, s) => {
                let level = HeadingLevel::from_u8(level);
                let (text, (id, classes, attrs)) = if ctx.opts.contains(Options::ENABLE_HEADING_ATTRIBUTES) {
                    heading_attrs(&s)
                } else {
                    (s, (None, Vec::new(), Vec::new()))
                };
                out.push(Event::Start(Tag::Heading { level, id, classes, attrs }));
                inline::inlines(&text, ctx, out);
                out.push(Event::End(TagEnd::Heading(level)));
            }
            Block::Rule => out.push(Event::Rule),
            Block::Code(info, text) => {
                let kind = match info {
                    Some(i) => CodeBlockKind::Fenced(CowStr::from(i)),
                    None => CodeBlockKind::Indented,
                };
                out.push(Event::Start(Tag::CodeBlock(kind)));
                if !text.is_empty() {
                    out.push(Event::Text(CowStr::from(text)));
                }
                out.push(Event::End(TagEnd::CodeBlock));
            }
            Block::Html(s) => {
                out.push(Event::Start(Tag::HtmlBlock));
                out.push(Event::Html(CowStr::from(s)));
                out.push(Event::End(TagEnd::HtmlBlock));
            }
            Block::Quote(kind, inner) => {
                out.push(Event::Start(Tag::BlockQuote(kind)));
                render(inner, ctx, out, false);
                out.push(Event::End(TagEnd::BlockQuote(kind)));
            }
            Block::List { start, tight, items } => {
                out.push(Event::Start(Tag::List(start)));
                for (task, inner) in items {
                    out.push(Event::Start(Tag::Item));
                    if let Some(t) = task {
                        out.push(Event::TaskListMarker(t));
                    }
                    render(inner, ctx, out, tight);
                    out.push(Event::End(TagEnd::Item));
                }
                out.push(Event::End(TagEnd::List(start.is_some())));
            }
            Block::Table(aligns, head, rows) => {
                out.push(Event::Start(Tag::Table(aligns)));
                out.push(Event::Start(Tag::TableHead));
                for cell in head {
                    out.push(Event::Start(Tag::TableCell));
                    inline::inlines(&cell, ctx, out);
                    out.push(Event::End(TagEnd::TableCell));
                }
                out.push(Event::End(TagEnd::TableHead));
                for row in rows {
                    out.push(Event::Start(Tag::TableRow));
                    for cell in row {
                        out.push(Event::Start(Tag::TableCell));
                        inline::inlines(&cell, ctx, out);
                        out.push(Event::End(TagEnd::TableCell));
                    }
                    out.push(Event::End(TagEnd::TableRow));
                }
                out.push(Event::End(TagEnd::Table));
            }
            Block::Footnote(label, inner) => {
                out.push(Event::Start(Tag::FootnoteDefinition(CowStr::from(label))));
                render(inner, ctx, out, false);
                out.push(Event::End(TagEnd::FootnoteDefinition));
            }
            Block::DefList(items) => {
                out.push(Event::Start(Tag::DefinitionList));
                for (title, defs) in items {
                    out.push(Event::Start(Tag::DefinitionListTitle));
                    inline::inlines(&title, ctx, out);
                    out.push(Event::End(TagEnd::DefinitionListTitle));
                    for (tight, inner) in defs {
                        out.push(Event::Start(Tag::DefinitionListDefinition));
                        render(inner, ctx, out, tight);
                        out.push(Event::End(TagEnd::DefinitionListDefinition));
                    }
                }
                out.push(Event::End(TagEnd::DefinitionList));
            }
            Block::Meta(kind, body) => {
                out.push(Event::Start(Tag::MetadataBlock(kind)));
                out.push(Event::Text(CowStr::from(body.clone())));
                out.push(Event::End(TagEnd::MetadataBlock(kind)));
            }
        }
    }
}
