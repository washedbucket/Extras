//! Inline structure inside a block: code spans, emphasis, links and images, autolinks, raw HTML, entities,
//! math and smart punctuation, using the CommonMark delimiter-stack approach.

use crate::parse::{Ctx, normalize_label};
use crate::{CowStr, Event, LinkType, Options, Tag, TagEnd};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Wrap {
    Em,
    Strong,
    Strike,
    Sup,
    Sub,
}

enum Inl {
    Text(String),
    Code(String),
    Html(String),
    Math(String, bool),
    Soft,
    Hard,
    FootRef(String),
    Delim {
        ch: char,
        n: usize,
        orig: usize,
        open: bool,
        close: bool,
    },
    /// An unmatched `[` or `![`; `pos` is the byte offset just after it.
    Bracket {
        image: bool,
        active: bool,
        pos: usize,
    },
    Link {
        image: bool,
        kind: LinkType,
        url: String,
        title: String,
        id: String,
        kids: Vec<Inl>,
    },
    Wrap(Wrap, Vec<Inl>),
}

/// Removes backslash escapes before ASCII punctuation.
pub(crate) fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek().is_some_and(|n| n.is_ascii_punctuation()) {
            if let Some(n) = chars.next() {
                out.push(n);
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn is_punct(c: char) -> bool {
    c.is_ascii_punctuation() || (!c.is_ascii() && !c.is_alphanumeric() && !c.is_whitespace())
}

/// Current limit: a small table of named entities, upgrade with the full HTML5 list if rarer entities matter.
fn entity(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "hellip" => '…',
        "mdash" => '—',
        "ndash" => '–',
        "laquo" => '«',
        "raquo" => '»',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "bull" => '•',
        "middot" => '·',
        "deg" => '°',
        "plusmn" => '±',
        "times" => '×',
        "divide" => '÷',
        "euro" => '€',
        "pound" => '£',
        "yen" => '¥',
        "cent" => '¢',
        "sect" => '§',
        "para" => '¶',
        "larr" => '←',
        "rarr" => '→',
        "uarr" => '↑',
        "darr" => '↓',
        "harr" => '↔',
        "ne" => '≠',
        "le" => '≤',
        "ge" => '≥',
        "infin" => '∞',
        "check" => '✓',
        _ => return None,
    })
}

struct Scanner<'s, 'c> {
    s: &'s str,
    ctx: &'c Ctx,
    nodes: Vec<Inl>,
    text: String,
}

impl Scanner<'_, '_> {
    fn flush(&mut self) {
        if !self.text.is_empty() {
            self.nodes.push(Inl::Text(std::mem::take(&mut self.text)));
        }
    }

    fn push(&mut self, node: Inl) {
        self.flush();
        self.nodes.push(node);
    }

    fn opt(&self, o: Options) -> bool {
        self.ctx.opts.contains(o)
    }
}

pub(crate) fn inlines<'a>(s: &str, ctx: &Ctx, out: &mut Vec<Event<'a>>) {
    let smart = ctx.opts.contains(Options::ENABLE_SMART_PUNCTUATION);
    if !s.bytes().any(|b| SPECIAL[usize::from(b)] && (smart || !matches!(b, b'.' | b'-' | b'"' | b'\''))) {
        if !s.is_empty() {
            out.push(Event::Text(CowStr::Boxed(s.into())));
        }
        return;
    }
    let mut sc = Scanner { s, ctx, nodes: Vec::new(), text: String::new() };
    scan(&mut sc);
    sc.flush();
    let mut nodes = sc.nodes;
    process_emphasis(&mut nodes, ctx);
    let mut text = String::new();
    emit(nodes, out, &mut text);
    if !text.is_empty() {
        out.push(Event::Text(CowStr::from(text)));
    }
}

/// The bytes `scan` treats specially.
const SPECIAL: [bool; 256] = {
    let mut table = [false; 256];
    let bytes = b"\\`*_~^![]<&$\n\"'.-";
    let mut i = 0;
    while i < bytes.len() {
        table[bytes[i] as usize] = true;
        i += 1;
    }
    table
};

fn scan(sc: &mut Scanner<'_, '_>) {
    let s = sc.s;
    let smart = sc.opt(Options::ENABLE_SMART_PUNCTUATION);
    let mut i = 0;
    while i < s.len() {
        let Some(c) = s[i..].chars().next() else { break };
        let prev = s[..i].chars().next_back();
        match c {
            '\\' => {
                let next = s[i + 1..].chars().next();
                match next {
                    Some('\n') => {
                        sc.push(Inl::Hard);
                        i += 2;
                        i += s[i..].len() - s[i..].trim_start_matches(' ').len();
                    }
                    Some(n) if n.is_ascii_punctuation() => {
                        sc.text.push(n);
                        i += 2;
                    }
                    _ => {
                        sc.text.push('\\');
                        i += 1;
                    }
                }
            }
            '`' => {
                let n = s[i..].len() - s[i..].trim_start_matches('`').len();
                let body_start = i + n;
                let mut j = body_start;
                let mut found = None;
                while let Some(k) = s[j..].find('`') {
                    let at = j + k;
                    let run = s[at..].len() - s[at..].trim_start_matches('`').len();
                    if run == n {
                        found = Some(at);
                        break;
                    }
                    j = at + run;
                }
                match found {
                    Some(end) => {
                        let mut code = s[body_start..end].replace('\n', " ");
                        if code.len() >= 2 && code.starts_with(' ') && code.ends_with(' ') && !code.trim().is_empty() {
                            code = code[1..code.len() - 1].to_string();
                        }
                        sc.push(Inl::Code(code));
                        i = end + n;
                    }
                    None => {
                        sc.text.push_str(&s[i..body_start]);
                        i = body_start;
                    }
                }
            }
            '*' | '_' | '~' | '^' => {
                let allowed = match c {
                    '~' => sc.opt(Options::ENABLE_STRIKETHROUGH) || sc.opt(Options::ENABLE_SUBSCRIPT),
                    '^' => sc.opt(Options::ENABLE_SUPERSCRIPT),
                    _ => true,
                };
                let n = s[i..].len() - s[i..].trim_start_matches(c).len();
                if !allowed || (c == '~' && n > 2) {
                    sc.text.push_str(&s[i..i + n]);
                    i += n;
                    continue;
                }
                let next = s[i + n..].chars().next();
                let ws_prev = prev.is_none_or(char::is_whitespace);
                let ws_next = next.is_none_or(char::is_whitespace);
                let p_prev = prev.is_some_and(is_punct);
                let p_next = next.is_some_and(is_punct);
                let left = !ws_next && (!p_next || ws_prev || p_prev);
                let right = !ws_prev && (!p_prev || ws_next || p_next);
                let (open, close) =
                    if c == '_' { (left && (!right || p_prev), right && (!left || p_next)) } else { (left, right) };
                sc.push(Inl::Delim { ch: c, n, orig: n, open, close });
                i += n;
            }
            '!' if s[i + 1..].starts_with('[') => {
                sc.push(Inl::Bracket { image: true, active: true, pos: i + 2 });
                i += 2;
            }
            '[' => {
                if sc.opt(Options::ENABLE_FOOTNOTES)
                    && s[i + 1..].starts_with('^')
                    && let Some(k) = s[i + 2..].find(']')
                {
                    let label = &s[i + 2..i + 2 + k];
                    if !label.is_empty() && !label.contains(char::is_whitespace) {
                        sc.push(Inl::FootRef(label.to_string()));
                        i += 3 + k;
                        continue;
                    }
                }
                if sc.opt(Options::ENABLE_WIKILINKS)
                    && s[i + 1..].starts_with('[')
                    && let Some(k) = s[i + 2..].find("]]")
                {
                    let inner = &s[i + 2..i + 2 + k];
                    if !inner.trim().is_empty() && !inner.contains(['[', ']', '\n']) {
                        let (target, text) = inner.split_once('|').unwrap_or((inner, inner));
                        let kind = LinkType::WikiLink { has_pothole: inner.contains('|') };
                        sc.push(Inl::Link {
                            image: false,
                            kind,
                            url: target.trim().to_string(),
                            title: String::new(),
                            id: String::new(),
                            kids: vec![Inl::Text(text.to_string())],
                        });
                        i += 4 + k;
                        continue;
                    }
                }
                sc.push(Inl::Bracket { image: false, active: true, pos: i + 1 });
                i += 1;
            }
            ']' => i = close_bracket(sc, i),
            '<' => i = angle(sc, i),
            '&' => {
                let rest = &s[i + 1..];
                let end = rest.find(';').filter(|&e| e > 0 && e <= 32);
                let ch = end.and_then(|e| {
                    let name = &rest[..e];
                    if let Some(num) = name.strip_prefix('#') {
                        let v = if let Some(hex) = num.strip_prefix(['x', 'X']) {
                            u32::from_str_radix(hex, 16).ok()?
                        } else {
                            num.parse::<u32>().ok()?
                        };
                        Some(char::from_u32(v).filter(|&c| c != '\0').unwrap_or('\u{fffd}'))
                    } else {
                        entity(name)
                    }
                });
                match (ch, end) {
                    (Some(ch), Some(e)) => {
                        sc.text.push(ch);
                        i += e + 2;
                    }
                    _ => {
                        sc.text.push('&');
                        i += 1;
                    }
                }
            }
            '$' if sc.opt(Options::ENABLE_MATH) => {
                let display = s[i + 1..].starts_with('$');
                let open = if display { 2 } else { 1 };
                let body = &s[i + open..];
                let end = if display {
                    body.find("$$")
                } else if body.starts_with(char::is_whitespace) {
                    None
                } else {
                    body.char_indices()
                        .find(|&(k, ch)| {
                            ch == '$'
                                && k > 0
                                && !body[..k].ends_with(char::is_whitespace)
                                && !body[..k].ends_with('\\')
                        })
                        .map(|(k, _)| k)
                };
                match end {
                    Some(e) if e > 0 => {
                        sc.push(Inl::Math(body[..e].to_string(), display));
                        i += open + e + open;
                    }
                    _ => {
                        sc.text.push('$');
                        i += 1;
                    }
                }
            }
            '\n' => {
                let trimmed = sc.text.trim_end_matches(' ');
                let hard = sc.text.len() - trimmed.len() >= 2;
                sc.text.truncate(trimmed.len());
                sc.push(if hard { Inl::Hard } else { Inl::Soft });
                i += 1;
                i += s[i..].len() - s[i..].trim_start_matches(' ').len();
            }
            // Current limit: smart quotes only look at the previous character, upgrade with delimiter matching if nested quotes render wrong.
            '"' | '\'' if smart => {
                let opening = prev.is_none_or(|p| p.is_whitespace() || "([{-–—".contains(p));
                sc.text.push(match (c, opening) {
                    ('"', true) => '“',
                    ('"', false) => '”',
                    (_, true) => '‘',
                    _ => '’',
                });
                i += 1;
            }
            '.' if smart && s[i..].starts_with("...") => {
                sc.text.push('…');
                i += 3;
            }
            '-' if smart && s[i..].starts_with("--") => {
                let mut n = s[i..].len() - s[i..].trim_start_matches('-').len();
                i += n;
                let (em, en) = if n.is_multiple_of(3) {
                    (n / 3, 0)
                } else if n.is_multiple_of(2) {
                    (0, n / 2)
                } else {
                    let em = (n - 2) / 3;
                    n -= em * 3;
                    (em, n / 2)
                };
                sc.text.extend(std::iter::repeat_n('—', em));
                sc.text.extend(std::iter::repeat_n('–', en));
            }
            _ => {
                // Nothing up to the next byte that could start something means anything, so it goes in one copy.
                // Every such byte is ASCII, so the cut always falls between characters.
                let from = i + c.len_utf8();
                let end = s.as_bytes()[from..].iter().position(|&b| SPECIAL[b as usize]).map_or(s.len(), |k| from + k);
                sc.text.push_str(&s[i..end]);
                i = end;
            }
        }
    }
}

/// Handles `<`: an autolink, inline HTML or a plain `<`. Returns the next offset.
fn angle(sc: &mut Scanner<'_, '_>, i: usize) -> usize {
    let s = sc.s;
    let rest = &s[i + 1..];
    if let Some(body) = rest.strip_prefix("!--")
        && let Some(e) = body.find("-->")
    {
        let end = i + 1 + 3 + e + 3;
        sc.push(Inl::Html(s[i..end].to_string()));
        return end;
    }
    if let Some(e) = rest.find('>') {
        let inner = &rest[..e];
        let end = i + 1 + e + 1;
        let scheme = inner.find(':').filter(|&k| {
            (2..=32).contains(&k)
                && inner[..k].starts_with(|c: char| c.is_ascii_alphabetic())
                && inner[..k].chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
        });
        if scheme.is_some() && !inner.contains(|c: char| c.is_whitespace() || c == '<') {
            let url = inner.to_string();
            sc.push(Inl::Link {
                image: false,
                kind: LinkType::Autolink,
                url: url.clone(),
                title: String::new(),
                id: String::new(),
                kids: vec![Inl::Text(url)],
            });
            return end;
        }
        if let Some((local, domain)) = inner.split_once('@') {
            let ok_local = !local.is_empty()
                && local.chars().all(|c| c.is_ascii_alphanumeric() || ".!#$%&'*+/=?^_`{|}~-".contains(c));
            let ok_domain =
                !domain.is_empty() && domain.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
            if ok_local && ok_domain {
                let url = inner.to_string();
                sc.push(Inl::Link {
                    image: false,
                    kind: LinkType::Email,
                    url: url.clone(),
                    title: String::new(),
                    id: String::new(),
                    kids: vec![Inl::Text(url)],
                });
                return end;
            }
        }
        // Current limit: inline HTML ends at the first `>`, upgrade if attribute values containing `>` matter.
        let tag = inner.strip_prefix('/').unwrap_or(inner);
        let name_len = tag.len() - tag.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '-').len();
        let named = tag.starts_with(|c: char| c.is_ascii_alphabetic());
        let after = &tag[name_len..];
        if named && (after.is_empty() || after.starts_with(char::is_whitespace) || after == "/") && !inner.contains('<')
        {
            sc.push(Inl::Html(s[i..end].to_string()));
            return end;
        }
        if (inner.starts_with('?') && inner.ends_with('?'))
            || (inner.starts_with('!') && inner[1..].starts_with(|c: char| c.is_ascii_alphabetic()))
        {
            sc.push(Inl::Html(s[i..end].to_string()));
            return end;
        }
    }
    sc.text.push('<');
    i + 1
}

/// Parses `(destination "title")` after a `]`; returns (url, title, bytes used).
fn inline_link(rest: &str) -> Option<(String, String, usize)> {
    let b = rest.as_bytes();
    if b.first() != Some(&b'(') {
        return None;
    }
    let skip_ws = |mut j: usize| {
        while j < b.len() && (b[j] as char).is_ascii_whitespace() {
            j += 1;
        }
        j
    };
    let mut j = skip_ws(1);
    let url;
    if b.get(j) == Some(&b'<') {
        let e = rest[j + 1..].find(['>', '\n'])?;
        if b[j + 1 + e] != b'>' {
            return None;
        }
        url = unescape(&rest[j + 1..j + 1 + e]);
        j += e + 2;
    } else {
        let start = j;
        let mut depth = 0;
        while j < b.len() {
            match b[j] {
                b'\\' if j + 1 < b.len() => j += 1,
                b'(' => depth += 1,
                b')' if depth == 0 => break,
                b')' => depth -= 1,
                c if (c as char).is_ascii_whitespace() || c < 0x20 => break,
                _ => {}
            }
            j += 1;
        }
        url = unescape(&rest[start..j]);
    }
    let before_title = j;
    j = skip_ws(j);
    let mut title = String::new();
    if (j > before_title || b.get(j) == Some(&b')'))
        && let Some(&q) = b.get(j).filter(|&&q| q == b'"' || q == b'\'' || q == b'(')
    {
        let close = if q == b'(' { b')' } else { q };
        let mut k = j + 1;
        while k < b.len() && b[k] != close {
            if b[k] == b'\\' {
                k += 1;
            }
            k += 1;
        }
        if k >= b.len() {
            return None;
        }
        title = unescape(&rest[j + 1..k]);
        j = skip_ws(k + 1);
    }
    if b.get(j) != Some(&b')') {
        return None;
    }
    Some((url, title, j + 1))
}

/// Handles `]`: closes the nearest open bracket into a link or image when what follows makes one.
fn close_bracket(sc: &mut Scanner<'_, '_>, i: usize) -> usize {
    let s = sc.s;
    sc.flush();
    let Some(bi) = sc.nodes.iter().rposition(|n| matches!(n, Inl::Bracket { .. })) else {
        sc.text.push(']');
        return i + 1;
    };
    let Inl::Bracket { image, active, pos } = sc.nodes[bi] else { return i + 1 };
    let opener = if image { "![" } else { "[" };
    if !active {
        sc.nodes[bi] = Inl::Text(opener.to_string());
        sc.text.push(']');
        return i + 1;
    }
    let raw = &s[pos..i];
    let rest = &s[i + 1..];
    let mut found = None;
    if let Some((url, title, used)) = inline_link(rest) {
        found = Some((LinkType::Inline, url, title, String::new(), used));
    } else {
        let (label, kind, used) = if let Some(r) = rest.strip_prefix('[') {
            match r.find(']') {
                Some(0) => (raw.to_string(), LinkType::Collapsed, 2),
                Some(e) => (r[..e].to_string(), LinkType::Reference, e + 2),
                None => (raw.to_string(), LinkType::Shortcut, 0),
            }
        } else {
            (raw.to_string(), LinkType::Shortcut, 0)
        };
        if let Some((url, title)) = sc.ctx.refs.get(&normalize_label(&label)) {
            found = Some((kind, url.clone(), title.clone(), label, used));
        } else if kind != LinkType::Shortcut
            && let Some((url, title)) = sc.ctx.refs.get(&normalize_label(raw))
        {
            found = Some((LinkType::Shortcut, url.clone(), title.clone(), raw.to_string(), 0));
        }
    }
    let Some((kind, url, title, id, used)) = found else {
        sc.nodes[bi] = Inl::Text(opener.to_string());
        sc.text.push(']');
        return i + 1;
    };
    let mut kids: Vec<Inl> = sc.nodes.drain(bi + 1..).collect();
    sc.nodes.pop();
    process_emphasis(&mut kids, sc.ctx);
    if !image {
        // No links inside links: earlier openers can no longer make one.
        for n in sc.nodes.iter_mut() {
            if let Inl::Bracket { image: false, active, .. } = n {
                *active = false;
            }
        }
    }
    sc.nodes.push(Inl::Link { image, kind, url, title, id, kids });
    i + 1 + used
}

fn process_emphasis(nodes: &mut Vec<Inl>, ctx: &Ctx) {
    let mut c = 0;
    while c < nodes.len() {
        let Inl::Delim { ch, n: cn, orig: corig, open: copen, close: true } = nodes[c] else {
            c += 1;
            continue;
        };
        if cn == 0 {
            c += 1;
            continue;
        }
        let mut opener = None;
        for k in (0..c).rev() {
            if let Inl::Delim { ch: oc, n: on, orig: oorig, open: true, close: oclose } = nodes[k] {
                if oc != ch || on == 0 {
                    continue;
                }
                if (ch == '*' || ch == '_')
                    && (oclose || copen)
                    && (oorig + corig) % 3 == 0
                    && !(oorig % 3 == 0 && corig % 3 == 0)
                {
                    continue;
                }
                if (ch == '~' || ch == '^') && on != cn {
                    continue;
                }
                opener = Some((k, on));
                break;
            }
        }
        let Some((k, on)) = opener else {
            c += 1;
            continue;
        };
        let (used, wrap) = match ch {
            '*' | '_' => {
                if on >= 2 && cn >= 2 {
                    (2, Wrap::Strong)
                } else {
                    (1, Wrap::Em)
                }
            }
            '~' => {
                if cn == 1 && ctx.opts.contains(Options::ENABLE_SUBSCRIPT) {
                    (1, Wrap::Sub)
                } else if ctx.opts.contains(Options::ENABLE_STRIKETHROUGH) {
                    (cn, Wrap::Strike)
                } else {
                    c += 1;
                    continue;
                }
            }
            _ => (cn, Wrap::Sup),
        };
        if let Inl::Delim { n, .. } = &mut nodes[k] {
            *n -= used;
        }
        if let Inl::Delim { n, .. } = &mut nodes[c] {
            *n -= used;
        }
        let kids: Vec<Inl> = nodes.drain(k + 1..c).collect();
        nodes.insert(k + 1, Inl::Wrap(wrap, kids));
        let mut closer = k + 2;
        if matches!(nodes[k], Inl::Delim { n: 0, .. }) {
            nodes.remove(k);
            closer -= 1;
        }
        if matches!(nodes[closer], Inl::Delim { n: 0, .. }) {
            nodes.remove(closer);
        }
        c = closer;
    }
}

fn wrap_tag<'a>(w: Wrap) -> (Tag<'a>, TagEnd) {
    match w {
        Wrap::Em => (Tag::Emphasis, TagEnd::Emphasis),
        Wrap::Strong => (Tag::Strong, TagEnd::Strong),
        Wrap::Strike => (Tag::Strikethrough, TagEnd::Strikethrough),
        Wrap::Sup => (Tag::Superscript, TagEnd::Superscript),
        Wrap::Sub => (Tag::Subscript, TagEnd::Subscript),
    }
}

/// Turns nodes into events, merging neighboring text.
fn emit<'a>(nodes: Vec<Inl>, out: &mut Vec<Event<'a>>, text: &mut String) {
    let flush = |out: &mut Vec<Event<'a>>, text: &mut String| {
        if !text.is_empty() {
            out.push(Event::Text(CowStr::Boxed(text.as_str().into())));
            text.clear();
        }
    };
    for node in nodes {
        match node {
            Inl::Text(t) if text.is_empty() => *text = t,
            Inl::Text(t) => text.push_str(&t),
            Inl::Delim { ch, n, .. } => text.extend(std::iter::repeat_n(ch, n)),
            Inl::Bracket { image, .. } => text.push_str(if image { "![" } else { "[" }),
            other => {
                flush(out, text);
                match other {
                    Inl::Code(c) => out.push(Event::Code(CowStr::from(c))),
                    Inl::Html(h) => out.push(Event::InlineHtml(CowStr::from(h))),
                    Inl::Math(m, true) => out.push(Event::DisplayMath(CowStr::from(m))),
                    Inl::Math(m, false) => out.push(Event::InlineMath(CowStr::from(m))),
                    Inl::Soft => out.push(Event::SoftBreak),
                    Inl::Hard => out.push(Event::HardBreak),
                    Inl::FootRef(l) => out.push(Event::FootnoteReference(CowStr::from(l))),
                    Inl::Link { image, kind, url, title, id, kids } => {
                        let (dest_url, title, id) = (CowStr::from(url), CowStr::from(title), CowStr::from(id));
                        if image {
                            out.push(Event::Start(Tag::Image { link_type: kind, dest_url, title, id }));
                        } else {
                            out.push(Event::Start(Tag::Link { link_type: kind, dest_url, title, id }));
                        }
                        emit(kids, out, text);
                        flush(out, text);
                        out.push(Event::End(if image { TagEnd::Image } else { TagEnd::Link }));
                    }
                    Inl::Wrap(w, kids) => {
                        let (start, end) = wrap_tag(w);
                        out.push(Event::Start(start));
                        emit(kids, out, text);
                        flush(out, text);
                        out.push(Event::End(end));
                    }
                    Inl::Text(_) | Inl::Delim { .. } | Inl::Bracket { .. } => {}
                }
            }
        }
    }
}
