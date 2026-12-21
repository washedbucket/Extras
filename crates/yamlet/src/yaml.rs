//! YAML 1.2 (core schema), read into JSON values and written back from them. Reads block mappings and
//! sequences (compact `- key: v` and `- - x` included), flow collections across lines, plain scalars across lines,
//! single- and double-quoted scalars with escapes and line folding, literal and folded block scalars with chomping
//! and indentation indicators, anchors and aliases, merge keys (`<<`), tags (core tags convert, others are
//! ignored), comments, directives and several documents. Typed reading goes through `serde_json::from_value`.
//! Current limit: explicit keys (`? `) and non-scalar keys are refused; add them if real files need them.

use serde_json::{Map, Number, Value};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "YAML line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for Error {}

/// Reads the first document into a `T` (an empty text reads as null).
pub fn from_str<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, Error> {
    let value = documents(text)?.into_iter().next().unwrap_or(Value::Null);
    serde_json::from_value(value).map_err(|e| Error { line: 0, message: e.to_string() })
}

/// Writes a value as a YAML document in block style.
pub fn to_string<T: serde::Serialize + ?Sized>(value: &T) -> Result<String, Error> {
    let value = serde_json::to_value(value).map_err(|e| Error { line: 0, message: e.to_string() })?;
    let mut out = String::new();
    emit(&mut out, &value, 0, Place::Top);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

/// Every document in `text`, in order; empty documents are skipped.
pub fn documents(text: &str) -> Result<Vec<Value>, Error> {
    let mut p = Parser { s: text.as_bytes(), at: 0, anchors: HashMap::new(), depth: 0 };
    if text.starts_with('\u{feff}') {
        p.at = 3;
    }
    let mut out = Vec::new();
    // Directives and document markers.
    loop {
        loop {
            p.skip_blank()?;
            if p.at >= p.s.len() {
                return Ok(out);
            }
            if p.column() == 0 && p.peek() == Some(b'%') {
                p.skip_line();
                continue;
            }
            if p.marker(b"---") {
                p.at += 3;
                continue;
            }
            if p.marker(b"...") {
                p.at += 3;
                continue;
            }
            break;
        }
        let indent = p.column();
        let value = p.node(indent, Some(indent), Context::Block)?;
        out.push(value);
        p.skip_blank()?;
        if p.at < p.s.len() && !p.marker(b"---") && !p.marker(b"...") {
            return Err(p.error("unexpected text after the document; check the indentation"));
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Context {
    Block,
    Flow,
}

struct Parser<'a> {
    s: &'a [u8],
    at: usize,
    anchors: HashMap<String, Value>,
    depth: usize,
}

const MAX_DEPTH: usize = 256;

impl Parser<'_> {
    fn error(&self, message: &str) -> Error {
        let line = 1 + self.s[..self.at.min(self.s.len())].iter().filter(|b| **b == b'\n').count();
        Error { line, message: message.into() }
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.at).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.s.get(self.at + offset).copied()
    }

    fn line_start(&self, at: usize) -> usize {
        self.s[..at].iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1)
    }

    fn column(&self) -> usize {
        self.at - self.line_start(self.at)
    }

    /// `---` or `...` at the start of a line, followed by a space or the end of the line.
    fn marker(&self, which: &[u8]) -> bool {
        self.column() == 0
            && self.s[self.at..].starts_with(which)
            && matches!(self.s.get(self.at + 3), None | Some(b' ' | b'\t' | b'\r' | b'\n'))
    }

    fn skip_line(&mut self) {
        while let Some(b) = self.peek() {
            self.at += 1;
            if b == b'\n' {
                break;
            }
        }
    }

    fn spaces(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t')) {
            self.at += 1;
        }
    }

    /// At the end of the line content (a comment counts as the end).
    fn at_line_end(&self) -> bool {
        let mut i = self.at;
        while matches!(self.s.get(i), Some(b' ' | b'\t')) {
            i += 1;
        }
        match self.s.get(i) {
            None | Some(b'\n' | b'\r') => true,
            Some(b'#') => i == self.at || matches!(self.s[i - 1], b' ' | b'\t'),
            _ => false,
        }
    }

    /// Skips spaces, comments and empty lines; stops at the first content byte.
    fn skip_blank(&mut self) -> Result<(), Error> {
        loop {
            self.spaces();
            match self.peek() {
                Some(b'#') => self.skip_line(),
                Some(b'\r' | b'\n') => self.skip_line(),
                _ => return Ok(()),
            }
        }
    }

    /// Moves past the rest of this line (only a comment may remain) to the next content; false when there was
    /// other text on the line.
    fn finish_line(&mut self) -> bool {
        if !self.at_line_end() {
            return false;
        }
        self.skip_line();
        true
    }

    /// The column of the next content, without moving.
    fn next_indent(&mut self) -> Result<Option<usize>, Error> {
        let keep = self.at;
        self.skip_blank()?;
        let indent = (self.at < self.s.len() && !self.marker(b"---") && !self.marker(b"...")).then(|| self.column());
        self.at = keep;
        Ok(indent)
    }

    /// A node starting here. `parent` is the indentation the node must be deeper than (continuation lines of
    /// plain scalars); `block_indent` is the column a block collection here would sit at.
    fn node(&mut self, parent: usize, block_indent: Option<usize>, context: Context) -> Result<Value, Error> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.error("the document nests too deeply"));
        }
        let result = self.node_inner(parent, block_indent, context);
        self.depth -= 1;
        result
    }

    fn node_inner(&mut self, parent: usize, block_indent: Option<usize>, context: Context) -> Result<Value, Error> {
        let mut anchor = None;
        let mut tag = None;
        // Properties: an anchor and a tag, in either order.
        loop {
            self.spaces();
            match self.peek() {
                Some(b'&') => {
                    self.at += 1;
                    anchor = Some(self.name());
                }
                Some(b'!') => {
                    let start = self.at;
                    while self
                        .peek()
                        .is_some_and(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b',' | b'[' | b']' | b'{' | b'}'))
                    {
                        self.at += 1;
                    }
                    tag = Some(String::from_utf8_lossy(&self.s[start..self.at]).into_owned());
                }
                _ => break,
            }
        }
        // A node after properties may start on the next line (a block collection).
        let mut block_indent = block_indent;
        if (anchor.is_some() || tag.is_some()) && context == Context::Block && self.at_line_end() {
            self.skip_line();
            match self.next_indent()? {
                Some(indent) if indent > parent || (indent == parent && self.seq_here_at(indent)?) => {
                    self.skip_blank()?;
                    block_indent = Some(indent);
                }
                _ => return Ok(self.finish_node(Value::Null, anchor, tag)),
            }
        }
        let value = match self.peek() {
            Some(b'*') => {
                self.at += 1;
                let name = self.name();
                let value =
                    self.anchors.get(&name).cloned().ok_or_else(|| self.error(&format!("unknown alias *{name}")))?;
                return Ok(value);
            }
            Some(b'[' | b'{') => {
                let value = self.flow()?;
                if context == Context::Block && !self.at_line_end() {
                    // A flow mapping or sequence used as a key is not supported.
                    self.spaces();
                    if self.peek() == Some(b':') {
                        return Err(self.error("collections as mapping keys are not supported"));
                    }
                }
                value
            }
            Some(b'|' | b'>') if context == Context::Block => self.block_scalar(parent)?,
            Some(b'-')
                if context == Context::Block
                    && block_indent.is_some()
                    && matches!(self.peek_at(1), None | Some(b' ' | b'\t' | b'\r' | b'\n')) =>
            {
                self.sequence(block_indent.expect("checked"))?
            }
            Some(b'?') if matches!(self.peek_at(1), Some(b' ' | b'\t' | b'\r' | b'\n')) => {
                return Err(self.error("explicit keys (?) are not supported"));
            }
            _ => {
                if context == Context::Block
                    && let Some(indent) = block_indent
                    && self.key_ahead()
                {
                    self.mapping(indent)?
                } else {
                    self.scalar(parent, context, tag.is_some())?
                }
            }
        };
        Ok(self.finish_node(value, anchor, tag))
    }

    fn finish_node(&mut self, value: Value, anchor: Option<String>, tag: Option<String>) -> Value {
        let value = match (tag.as_deref(), &value) {
            (Some("!!str"), Value::Number(n)) => Value::String(n.to_string()),
            (Some("!!str"), Value::Bool(b)) => Value::String(b.to_string()),
            (Some("!!str"), Value::Null) => Value::String(String::new()),
            (Some("!!int" | "!!float"), Value::String(s)) => resolve(s).filter(Value::is_number).unwrap_or(value),
            (Some("!!bool"), Value::String(s)) => resolve(s).filter(Value::is_boolean).unwrap_or(value),
            _ => value,
        };
        if let Some(name) = anchor {
            self.anchors.insert(name, value.clone());
        }
        value
    }

    fn name(&mut self) -> String {
        let start = self.at;
        while self.peek().is_some_and(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b',' | b'[' | b']' | b'{' | b'}'))
        {
            self.at += 1;
        }
        String::from_utf8_lossy(&self.s[start..self.at]).into_owned()
    }

    fn seq_here_at(&mut self, indent: usize) -> Result<bool, Error> {
        let keep = self.at;
        self.skip_blank()?;
        let yes = self.column() == indent
            && self.peek() == Some(b'-')
            && matches!(self.peek_at(1), None | Some(b' ' | b'\t' | b'\r' | b'\n'));
        self.at = keep;
        Ok(yes)
    }

    /// Whether a `key:` (followed by a space or the line end) starts here, on this line.
    fn key_ahead(&self) -> bool {
        let mut i = self.at;
        match self.s.get(i) {
            Some(&q @ (b'"' | b'\'')) => {
                i += 1;
                while let Some(&b) = self.s.get(i) {
                    if b == b'\n' && q == b'\'' {
                        return false;
                    }
                    if b == b'\\' && q == b'"' {
                        i += 2;
                        continue;
                    }
                    if b == q {
                        if q == b'\'' && self.s.get(i + 1) == Some(&b'\'') {
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    i += 1;
                }
                i += 1;
                while matches!(self.s.get(i), Some(b' ' | b'\t')) {
                    i += 1;
                }
                self.s.get(i) == Some(&b':') && matches!(self.s.get(i + 1), None | Some(b' ' | b'\t' | b'\r' | b'\n'))
            }
            Some(b'*' | b'&' | b'!' | b'[' | b'{') => false,
            _ => {
                while let Some(&b) = self.s.get(i) {
                    match b {
                        b'\n' | b'\r' => return false,
                        b'#' if i > self.at && matches!(self.s[i - 1], b' ' | b'\t') => return false,
                        b':' if matches!(self.s.get(i + 1), None | Some(b' ' | b'\t' | b'\r' | b'\n')) => return true,
                        _ => i += 1,
                    }
                }
                false
            }
        }
    }

    fn sequence(&mut self, indent: usize) -> Result<Value, Error> {
        let mut items = Vec::new();
        loop {
            // Here: '-' at `indent`.
            self.at += 1;
            if self.at_line_end() {
                self.skip_line();
                match self.next_indent()? {
                    Some(next) if next > indent => {
                        self.skip_blank()?;
                        items.push(self.node(indent, Some(next), Context::Block)?);
                    }
                    _ => items.push(Value::Null),
                }
            } else {
                self.spaces();
                let column = self.column();
                items.push(self.node(indent, Some(column), Context::Block)?);
                self.end_of_node()?;
            }
            match self.next_indent()? {
                Some(next) if next == indent => {
                    self.skip_blank()?;
                    if !(self.peek() == Some(b'-')
                        && matches!(self.peek_at(1), None | Some(b' ' | b'\t' | b'\r' | b'\n')))
                    {
                        // A mapping key at the sequence's column ends a sequence nested under that mapping.
                        let back = self.line_start(self.at);
                        self.at = back;
                        return Ok(Value::Array(items));
                    }
                }
                Some(next) if next > indent => {
                    self.skip_blank()?;
                    return Err(self.error("unexpected indentation in a sequence"));
                }
                _ => return Ok(Value::Array(items)),
            }
        }
    }

    /// After an inline node in block context: only a comment may follow on the line.
    fn end_of_node(&mut self) -> Result<(), Error> {
        if self.at >= self.s.len() {
            return Ok(());
        }
        if self.at_line_end() {
            self.skip_line();
            return Ok(());
        }
        // The node already ended at a line start (block collections and multi-line scalars stop there).
        if self.column() == 0 || self.s[self.line_start(self.at)..self.at].iter().all(|b| *b == b' ' || *b == b'\t') {
            return Ok(());
        }
        Err(self.error("unexpected text after a value"))
    }

    fn mapping(&mut self, indent: usize) -> Result<Value, Error> {
        let mut map = Map::new();
        let mut merges: Vec<Value> = Vec::new();
        loop {
            // Here: a key at `indent`.
            let key = match self.peek() {
                Some(b'"') => self.double_quoted(indent)?,
                Some(b'\'') => self.single_quoted(indent)?,
                _ => {
                    let start = self.at;
                    while !(self.peek() == Some(b':')
                        && matches!(self.peek_at(1), None | Some(b' ' | b'\t' | b'\r' | b'\n')))
                    {
                        self.at += 1;
                    }
                    let raw = String::from_utf8_lossy(&self.s[start..self.at]).trim_end().to_string();
                    match resolve(&raw) {
                        Some(Value::Null) => String::new(),
                        _ => raw,
                    }
                }
            };
            self.spaces();
            if self.peek() != Some(b':') {
                return Err(self.error("expected ':' after a key"));
            }
            self.at += 1;
            let value = if self.at_line_end() {
                self.skip_line();
                match self.next_indent()? {
                    Some(next) if next > indent => {
                        self.skip_blank()?;
                        self.node(indent, Some(next), Context::Block)?
                    }
                    Some(next) if next == indent && self.seq_here_at(indent)? => {
                        self.skip_blank()?;
                        self.node(indent, Some(indent), Context::Block)?
                    }
                    _ => Value::Null,
                }
            } else {
                self.spaces();
                let v = self.node(indent, None, Context::Block)?;
                self.end_of_node()?;
                v
            };
            if key == "<<" {
                merges.push(value);
            } else if map.insert(key.clone(), value).is_some() {
                return Err(self.error(&format!("duplicate key {key}")));
            }
            match self.next_indent()? {
                Some(next) if next == indent => {
                    self.skip_blank()?;
                    if self.peek() == Some(b'-') && matches!(self.peek_at(1), None | Some(b' ' | b'\t' | b'\r' | b'\n'))
                    {
                        return Err(self.error("a sequence item where a mapping key was expected"));
                    }
                    if !self.key_ahead() {
                        return Err(self.error("expected key: value"));
                    }
                }
                Some(next) if next > indent => {
                    self.skip_blank()?;
                    return Err(self.error("unexpected indentation in a mapping"));
                }
                _ => break,
            }
        }
        // Merge keys: explicit keys win, then earlier merged mappings over later ones.
        for merge in merges {
            let sources = match merge {
                Value::Array(items) => items,
                other => vec![other],
            };
            for source in sources {
                let Value::Object(source) = source else { return Err(self.error("<< merges only mappings")) };
                for (k, v) in source {
                    map.entry(k).or_insert(v);
                }
            }
        }
        Ok(Value::Object(map))
    }

    fn scalar(&mut self, parent: usize, context: Context, tagged: bool) -> Result<Value, Error> {
        match self.peek() {
            Some(b'"') => Ok(Value::String(self.double_quoted(parent)?)),
            Some(b'\'') => Ok(Value::String(self.single_quoted(parent)?)),
            _ => {
                let text = self.plain(parent, context)?;
                let _ = tagged;
                Ok(resolve(&text).unwrap_or(Value::String(text)))
            }
        }
    }

    /// A plain scalar; it may continue on following lines (deeper than `parent` in block context).
    fn plain(&mut self, parent: usize, context: Context) -> Result<String, Error> {
        let mut out = String::new();
        let mut breaks = 0usize;
        loop {
            let start = self.at;
            let mut end = self.at;
            while let Some(b) = self.peek() {
                let stop = match b {
                    b'\n' | b'\r' => true,
                    b':' => {
                        matches!(self.peek_at(1), None | Some(b' ' | b'\t' | b'\r' | b'\n'))
                            || (context == Context::Flow && matches!(self.peek_at(1), Some(b',' | b']' | b'}')))
                    }
                    b'#' => self.at > start && matches!(self.s[self.at - 1], b' ' | b'\t'),
                    b',' | b']' | b'}' | b'[' | b'{' => context == Context::Flow,
                    _ => false,
                };
                if stop {
                    break;
                }
                self.at += 1;
                if !matches!(b, b' ' | b'\t') {
                    end = self.at;
                }
            }
            let piece = std::str::from_utf8(&self.s[start..end]).map_err(|_| self.error("not UTF-8"))?;
            if !piece.is_empty() {
                if !out.is_empty() {
                    if breaks <= 1 {
                        out.push(' ');
                    } else {
                        out.extend(std::iter::repeat_n('\n', breaks - 1));
                    }
                }
                out.push_str(piece);
            }
            self.at = end;
            if !self.at_line_end() {
                return Ok(out);
            }
            // Look at the next content line: it continues the scalar when it is deep enough and starts no
            // other construct.
            let mut probe = self.at;
            let mut count = 0;
            loop {
                while matches!(self.s.get(probe), Some(b' ' | b'\t' | b'\r')) {
                    probe += 1;
                }
                if self.s.get(probe) == Some(&b'\n') {
                    probe += 1;
                    count += 1;
                } else {
                    break;
                }
            }
            if count == 0 || probe >= self.s.len() {
                return Ok(out);
            }
            let saved = self.at;
            self.at = probe;
            let column = self.column();
            let continues = match context {
                Context::Flow => !matches!(self.peek(), Some(b',' | b']' | b'}' | b'#' | b':')),
                Context::Block => {
                    column > parent
                        && self.peek() != Some(b'#')
                        && !self.marker(b"---")
                        && !self.marker(b"...")
                        && !self.key_ahead()
                }
            };
            if !continues {
                self.at = saved;
                return Ok(out);
            }
            breaks = count;
        }
    }

    fn double_quoted(&mut self, _parent: usize) -> Result<String, Error> {
        self.at += 1;
        let mut out = String::new();
        loop {
            match self.peek() {
                None => return Err(self.error("unfinished double-quoted string")),
                Some(b'"') => {
                    self.at += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    self.at += 1;
                    let c = self.peek().ok_or_else(|| self.error("unfinished escape"))?;
                    self.at += 1;
                    match c {
                        b'0' => out.push('\0'),
                        b'a' => out.push('\u{7}'),
                        b'b' => out.push('\u{8}'),
                        b't' | b'\t' => out.push('\t'),
                        b'n' => out.push('\n'),
                        b'v' => out.push('\u{b}'),
                        b'f' => out.push('\u{c}'),
                        b'r' => out.push('\r'),
                        b'e' => out.push('\u{1b}'),
                        b' ' => out.push(' '),
                        b'"' => out.push('"'),
                        b'/' => out.push('/'),
                        b'\\' => out.push('\\'),
                        b'N' => out.push('\u{85}'),
                        b'_' => out.push('\u{a0}'),
                        b'L' => out.push('\u{2028}'),
                        b'P' => out.push('\u{2029}'),
                        b'x' | b'u' | b'U' => {
                            let len = match c {
                                b'x' => 2,
                                b'u' => 4,
                                _ => 8,
                            };
                            let hex = self.s.get(self.at..self.at + len).ok_or_else(|| self.error("short escape"))?;
                            let code = u32::from_str_radix(std::str::from_utf8(hex).unwrap_or("x"), 16)
                                .map_err(|_| self.error("bad escape"))?;
                            out.push(char::from_u32(code).ok_or_else(|| self.error("escape is not a Unicode scalar"))?);
                            self.at += len;
                        }
                        b'\r' | b'\n' => {
                            // An escaped line break joins the lines without a space.
                            if c == b'\r' && self.peek() == Some(b'\n') {
                                self.at += 1;
                            }
                            self.spaces();
                        }
                        _ => return Err(self.error("unknown escape")),
                    }
                }
                Some(b'\r' | b'\n') => self.fold_quoted(&mut out),
                Some(_) => self.push_char(&mut out)?,
            }
        }
    }

    fn single_quoted(&mut self, _parent: usize) -> Result<String, Error> {
        self.at += 1;
        let mut out = String::new();
        loop {
            match self.peek() {
                None => return Err(self.error("unfinished single-quoted string")),
                Some(b'\'') if self.peek_at(1) == Some(b'\'') => {
                    out.push('\'');
                    self.at += 2;
                }
                Some(b'\'') => {
                    self.at += 1;
                    return Ok(out);
                }
                Some(b'\r' | b'\n') => self.fold_quoted(&mut out),
                Some(_) => self.push_char(&mut out)?,
            }
        }
    }

    /// Line folding inside quoted scalars: trailing spaces go, one break becomes a space, more become breaks.
    fn fold_quoted(&mut self, out: &mut String) {
        while out.ends_with([' ', '\t']) {
            out.pop();
        }
        let mut breaks = 0;
        loop {
            match self.peek() {
                Some(b'\r') => self.at += 1,
                Some(b'\n') => {
                    self.at += 1;
                    breaks += 1;
                    self.spaces();
                }
                _ => break,
            }
        }
        if breaks == 1 {
            out.push(' ');
        } else {
            out.extend(std::iter::repeat_n('\n', breaks - 1));
        }
    }

    fn push_char(&mut self, out: &mut String) -> Result<(), Error> {
        let end = (self.at + 4).min(self.s.len());
        let chunk = match std::str::from_utf8(&self.s[self.at..end]) {
            Ok(s) => s,
            Err(e) if e.valid_up_to() > 0 => {
                std::str::from_utf8(&self.s[self.at..self.at + e.valid_up_to()]).expect("valid prefix")
            }
            Err(_) => return Err(self.error("not UTF-8")),
        };
        let c = chunk.chars().next().expect("a char");
        out.push(c);
        self.at += c.len_utf8();
        Ok(())
    }

    /// `|` or `>` with optional chomping (`-`, `+`) and indentation (1-9) indicators.
    fn block_scalar(&mut self, parent: usize) -> Result<Value, Error> {
        let folded = self.peek() == Some(b'>');
        self.at += 1;
        // -1 strip, 0 clip, 1 keep
        let mut chomp = 0i8;
        let mut explicit = None;
        for _ in 0..2 {
            match self.peek() {
                Some(b'-') => {
                    chomp = -1;
                    self.at += 1;
                }
                Some(b'+') => {
                    chomp = 1;
                    self.at += 1;
                }
                Some(d @ b'1'..=b'9') => {
                    explicit = Some((d - b'0') as usize);
                    self.at += 1;
                }
                _ => {}
            }
        }
        if !self.finish_line() {
            return Err(self.error("text after a block scalar indicator"));
        }
        // The content lines: the indentation is the indicator's, else the first non-empty line's.
        let mut lines: Vec<&str> = Vec::new();
        let mut indent = explicit.map(|e| parent + e);
        let mut probe = self.at;
        let mut last_content_end = self.at;
        while probe < self.s.len() {
            let line_end = self.s[probe..].iter().position(|b| *b == b'\n').map_or(self.s.len(), |i| probe + i);
            let raw = std::str::from_utf8(&self.s[probe..line_end])
                .map_err(|_| self.error("not UTF-8"))?
                .trim_end_matches('\r');
            let spaces = raw.len() - raw.trim_start_matches(' ').len();
            let blank = raw.trim().is_empty();
            if !blank {
                let want = *indent.get_or_insert(spaces);
                if spaces < want || (spaces <= parent && parent > 0) {
                    break;
                }
                if probe == self.line_start(probe) && spaces == 0 && (raw.starts_with("---") || raw.starts_with("..."))
                {
                    break;
                }
            }
            lines.push(raw);
            probe = (line_end + 1).min(self.s.len());
            if !blank {
                last_content_end = probe;
            }
            if line_end == self.s.len() {
                break;
            }
        }
        let indent = indent.unwrap_or(parent + 1);
        // Trailing blank lines belong to the scalar only for "keep"; the parser resumes after the last content.
        let content_lines = {
            let mut n = lines.len();
            while n > 0 && lines[n - 1].trim().is_empty() {
                n -= 1;
            }
            n
        };
        let trailing = lines.len() - content_lines;
        self.at = if chomp == 1 { probe } else { last_content_end.max(self.at) };
        let body: Vec<&str> =
            lines[..content_lines].iter().map(|l| if l.len() >= indent { &l[indent..] } else { "" }).collect();
        let mut text = if folded { refold(&body) } else { body.join("\n") };
        if content_lines > 0 {
            match chomp {
                -1 => {}
                0 => text.push('\n'),
                _ => {
                    text.push('\n');
                    text.extend(std::iter::repeat_n('\n', trailing));
                }
            }
        } else if chomp == 1 {
            text.extend(std::iter::repeat_n('\n', trailing));
        }
        Ok(Value::String(text))
    }

    fn flow(&mut self) -> Result<Value, Error> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.error("the document nests too deeply"));
        }
        let open = self.peek().expect("a bracket");
        self.at += 1;
        let close = if open == b'[' { b']' } else { b'}' };
        let mut items = Vec::new();
        let mut map = Map::new();
        loop {
            self.skip_blank()?;
            if self.peek() == Some(close) {
                self.at += 1;
                break;
            }
            // An entry: a value, or key: value (in sequences, a single-pair mapping).
            let key_or_value = self.flow_node()?;
            self.skip_blank()?;
            if self.peek() == Some(b':') {
                self.at += 1;
                self.skip_blank()?;
                let value = if matches!(self.peek(), Some(b',')) || self.peek() == Some(close) {
                    Value::Null
                } else {
                    self.flow_node()?
                };
                let key = key_text(&key_or_value)
                    .ok_or_else(|| self.error("collections as mapping keys are not supported"))?;
                if open == b'{' {
                    map.insert(key, value);
                } else {
                    let mut single = Map::new();
                    single.insert(key, value);
                    items.push(Value::Object(single));
                }
            } else if open == b'{' {
                let key = key_text(&key_or_value)
                    .ok_or_else(|| self.error("collections as mapping keys are not supported"))?;
                map.insert(key, Value::Null);
            } else {
                items.push(key_or_value);
            }
            self.skip_blank()?;
            match self.peek() {
                Some(b',') => self.at += 1,
                Some(c) if c == close => {}
                _ => return Err(self.error(&format!("expected ',' or '{}'", close as char))),
            }
        }
        self.depth -= 1;
        Ok(if open == b'[' { Value::Array(items) } else { Value::Object(map) })
    }

    fn flow_node(&mut self) -> Result<Value, Error> {
        self.skip_blank()?;
        match self.peek() {
            Some(b'[' | b'{') => self.flow(),
            _ => self.node(0, None, Context::Flow),
        }
    }
}

/// Folded block scalar text: lines join with a space; an empty line is a break; more-indented lines keep theirs.
fn refold(body: &[&str]) -> String {
    let mut text = String::new();
    let mut i = 0;
    while i < body.len() {
        let line = body[i];
        text.push_str(line);
        i += 1;
        if i >= body.len() {
            break;
        }
        let more = |l: &str| l.starts_with([' ', '\t']);
        // Count empty lines that follow.
        let mut empties = 0;
        while i < body.len() && body[i].is_empty() {
            empties += 1;
            i += 1;
        }
        if i >= body.len() {
            text.extend(std::iter::repeat_n('\n', empties));
            break;
        }
        let next = body[i];
        if more(line) || more(next) {
            text.extend(std::iter::repeat_n('\n', empties + 1));
        } else if empties > 0 {
            text.extend(std::iter::repeat_n('\n', empties));
        } else {
            text.push(' ');
        }
    }
    text
}

fn key_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Null => Some(String::new()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// The core schema's reading of a plain scalar: null, booleans, integers and floats; `None` for a string.
fn resolve(text: &str) -> Option<Value> {
    match text {
        "" | "~" | "null" | "Null" | "NULL" => return Some(Value::Null),
        "true" | "True" | "TRUE" => return Some(Value::Bool(true)),
        "false" | "False" | "FALSE" => return Some(Value::Bool(false)),
        _ => {}
    }
    let bytes = text.as_bytes();
    let body = text.strip_prefix(['+', '-']).unwrap_or(text);
    if !body.is_empty() && body.bytes().all(|b| b.is_ascii_digit()) {
        if let Ok(n) = text.parse::<i64>() {
            return Some(Value::from(n));
        }
        if let Ok(n) = text.trim_start_matches('+').parse::<u64>() {
            return Some(Value::from(n));
        }
        return text.parse::<f64>().ok().and_then(Number::from_f64).map(Value::Number);
    }
    if let Some(hex) = text.strip_prefix("0x") {
        return i64::from_str_radix(hex, 16).ok().map(Value::from);
    }
    if let Some(oct) = text.strip_prefix("0o") {
        return i64::from_str_radix(oct, 8).ok().map(Value::from);
    }
    // [-+]?(\.[0-9]+|[0-9]+(\.[0-9]*)?)([eE][-+]?[0-9]+)?
    let (mantissa, exponent) = match body.find(['e', 'E']) {
        Some(i) => (&body[..i], Some(&body[i + 1..])),
        // shortcut: .inf and .nan stay text, as JSON values cannot hold them.
        None => (body, None),
    };
    let mantissa_ok = match mantissa.split_once('.') {
        Some((w, f)) => {
            (!w.is_empty() || !f.is_empty())
                && w.bytes().all(|b| b.is_ascii_digit())
                && f.bytes().all(|b| b.is_ascii_digit())
                && !(w.is_empty() && f.is_empty())
        }
        None => false,
    } || (exponent.is_some() && !mantissa.is_empty() && mantissa.bytes().all(|b| b.is_ascii_digit()));
    let exponent_ok = exponent.is_none_or(|e| {
        let e = e.strip_prefix(['+', '-']).unwrap_or(e);
        !e.is_empty() && e.bytes().all(|b| b.is_ascii_digit())
    });
    if mantissa_ok && exponent_ok && !bytes.is_empty() {
        let normal = if mantissa.starts_with('.') { text.replacen('.', "0.", 1) } else { text.to_string() };
        return normal.parse::<f64>().ok().and_then(Number::from_f64).map(Value::Number);
    }
    None
}

/// ---------------------------------------------------------------- writing
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Top,
    /// After "key:" on the same line.
    Value,
    /// After "- " on the same line.
    Item,
}

fn plain_safe(text: &str) -> bool {
    if text.is_empty() || text.trim() != text || resolve(text).is_some() {
        // "-x" and ":x" are fine in YAML 1.2, but quoting them is clearer and always right.
        return false;
    }
    let first = text.as_bytes()[0];
    if b"-?:,[]{}#&*!|>'\"%@`".contains(&first) {
        return false;
    }
    if matches!(
        text,
        ".inf"
            | "-.inf"
            | "+.inf"
            | ".nan"
            | ".Inf"
            | ".NaN"
            | "y"
            | "n"
            | "yes"
            | "no"
            | "on"
            | "off"
            | "Yes"
            | "No"
            | "On"
            | "Off"
            | "YES"
            | "NO"
            | "ON"
            | "OFF"
    ) {
        return false;
    }
    !(text.contains(": ")
        || text.contains(" #")
        || text.ends_with(':')
        || text.chars().any(|c| c.is_control() || c == '\u{feff}'))
}

fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() || c == '\u{feff}' => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn scalar_text(value: &Value) -> Option<String> {
    Some(match value {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => {
            if plain_safe(s) {
                s.clone()
            } else {
                quoted(s)
            }
        }
        Value::Array(a) if a.is_empty() => "[]".into(),
        Value::Object(m) if m.is_empty() => "{}".into(),
        _ => return None,
    })
}

/// A multi-line string as a literal block, when its lines allow one.
fn literal_block(text: &str, indent: usize) -> Option<String> {
    if !text.contains('\n')
        || text.chars().any(|c| c.is_control() && c != '\n')
        || text.starts_with([' ', '\t'])
        || text.lines().any(|l| l.ends_with([' ', '\t']))
    {
        return None;
    }
    let body = text.strip_suffix('\n');
    let (head, body) = match body {
        Some(b) if !b.ends_with('\n') => ("|", b),
        Some(_) => ("|+", text.strip_suffix('\n').unwrap_or(text)),
        None => ("|-", text),
    };
    let pad = " ".repeat(indent);
    let mut out = String::from(head);
    for line in body.split('\n') {
        out.push('\n');
        if !line.is_empty() {
            out.push_str(&pad);
            out.push_str(line);
        }
    }
    Some(out)
}

fn emit(out: &mut String, value: &Value, indent: usize, place: Place) {
    if let Value::String(s) = value
        && let Some(block) = literal_block(
            s,
            indent.max(if place == Place::Top { 0 } else { indent }) + if place == Place::Top { 0 } else { 2 },
        )
    {
        if place != Place::Top {
            out.push(' ');
        }
        out.push_str(&block);
        out.push('\n');
        return;
    }
    if let Some(text) = scalar_text(value) {
        if place != Place::Top {
            out.push(' ');
        }
        out.push_str(&text);
        out.push('\n');
        return;
    }
    let pad = " ".repeat(indent);
    match value {
        Value::Object(map) => {
            if place == Place::Value {
                out.push('\n');
            }
            for (i, (k, v)) in map.iter().enumerate() {
                if !(place == Place::Item && i == 0) {
                    out.push_str(&pad);
                } else {
                    out.push(' ');
                }
                out.push_str(&scalar_text(&Value::String(k.clone())).expect("a string"));
                out.push(':');
                let child = match v {
                    // Sequences under a key sit at the key's column, as most YAML writers do.
                    Value::Array(a) if !a.is_empty() => indent,
                    _ => indent + 2,
                };
                emit(out, v, child, Place::Value);
            }
        }
        Value::Array(items) => {
            if place == Place::Value {
                out.push('\n');
            }
            for (i, item) in items.iter().enumerate() {
                if !(place == Place::Item && i == 0) {
                    out.push_str(&pad);
                } else {
                    out.push(' ');
                }
                out.push('-');
                emit(out, item, indent + 2, Place::Item);
            }
        }
        _ => unreachable!("scalars handled above"),
    }
}
