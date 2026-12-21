//! TOML 1.0, read into JSON values and written back from them: tables, arrays of tables, dotted and quoted keys,
//! inline tables, arrays, every string form, integers (decimal, hex, octal, binary, `_` separators), floats
//! (`inf`, `nan`), booleans, and dates and times (kept as their text). Typed reading goes through
//! `serde_json::from_value`, so any `Deserialize` type reads TOML.

use serde_json::{Map, Number, Value};
use std::fmt::Write as _;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TOML line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for Error {}

/// Reads a TOML document into a `T`.
pub fn from_str<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, Error> {
    let value = parse(text)?;
    serde_json::from_value(value).map_err(|e| Error { line: 0, message: e.to_string() })
}

/// Writes a value as a TOML document (`None` fields are left out, as TOML has no null).
pub fn to_string_pretty<T: serde::Serialize + ?Sized>(value: &T) -> Result<String, Error> {
    let value = serde_json::to_value(value).map_err(|e| Error { line: 0, message: e.to_string() })?;
    let Value::Object(table) = value else {
        return Err(Error { line: 0, message: "a TOML document is a table".into() });
    };
    let mut out = String::new();
    write_table(&mut out, &mut Vec::new(), &table)?;
    Ok(out)
}

/// ---------------------------------------------------------------- reading
struct Parser<'a> {
    text: &'a [u8],
    at: usize,
    line: usize,
}

/// Which tables were made how, so a document cannot define one twice.
#[derive(Default)]
struct Defined {
    explicit: std::collections::HashSet<Vec<String>>,
    inline: std::collections::HashSet<Vec<String>>,
}

pub fn parse(text: &str) -> Result<Value, Error> {
    let mut p = Parser { text: text.as_bytes(), at: 0, line: 1 };
    let mut root = Map::new();
    let mut current: Vec<String> = Vec::new();
    let mut defined = Defined::default();
    loop {
        p.blank_lines()?;
        if p.at >= p.text.len() {
            break;
        }
        if p.peek() == Some(b'[') {
            let array = p.text.get(p.at + 1) == Some(&b'[');
            p.at += if array { 2 } else { 1 };
            p.spaces();
            let path = p.key()?;
            p.spaces();
            p.expect(b']')?;
            if array {
                p.expect(b']')?;
            }
            p.end_line()?;
            if array {
                let parent = p.walk(&mut root, &path[..path.len() - 1], &defined)?;
                let last = path.last().expect("a key").clone();
                let entry = parent.entry(last).or_insert_with(|| Value::Array(Vec::new()));
                let Value::Array(items) = entry else {
                    return Err(p.error("a key is both a table and an array of tables"));
                };
                if defined.inline.contains(&path) {
                    return Err(p.error("an inline array cannot be extended"));
                }
                items.push(Value::Object(Map::new()));
                // Subtables of an earlier element no longer count as defined.
                defined.explicit.retain(|d| !(d.len() > path.len() && d.starts_with(&path)));
            } else {
                if !defined.explicit.insert(path.clone()) {
                    return Err(p.error(&format!("table [{}] is defined twice", path.join("."))));
                }
                let table = p.walk(&mut root, &path, &defined)?;
                let _ = table;
            }
            current = path;
        } else {
            let path = p.key()?;
            p.spaces();
            p.expect(b'=')?;
            p.spaces();
            let value = p.value(&mut defined, &current, &path)?;
            p.end_line()?;
            let table = p.walk(&mut root, &current, &defined)?;
            p.insert(table, &path, value, &mut defined, &current)?;
        }
    }
    Ok(Value::Object(root))
}

impl<'a> Parser<'a> {
    fn error(&self, message: &str) -> Error {
        Error { line: self.line, message: message.into() }
    }

    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }

    fn expect(&mut self, b: u8) -> Result<(), Error> {
        if self.peek() == Some(b) {
            self.at += 1;
            Ok(())
        } else {
            Err(self.error(&format!("expected '{}'", b as char)))
        }
    }

    fn spaces(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t')) {
            self.at += 1;
        }
    }

    fn comment(&mut self) -> Result<(), Error> {
        if self.peek() == Some(b'#') {
            while let Some(b) = self.peek() {
                if b == b'\n' {
                    break;
                }
                if b == b'\r' && self.text.get(self.at + 1) == Some(&b'\n') {
                    break;
                }
                if (b < 0x20 && b != b'\t') || b == 0x7f {
                    return Err(self.error("control character in a comment"));
                }
                self.at += 1;
            }
        }
        Ok(())
    }

    fn newline(&mut self) -> bool {
        match self.peek() {
            Some(b'\n') => {
                self.at += 1;
                self.line += 1;
                true
            }
            Some(b'\r') if self.text.get(self.at + 1) == Some(&b'\n') => {
                self.at += 2;
                self.line += 1;
                true
            }
            _ => false,
        }
    }

    fn blank_lines(&mut self) -> Result<(), Error> {
        loop {
            self.spaces();
            self.comment()?;
            if !self.newline() {
                return Ok(());
            }
        }
    }

    fn end_line(&mut self) -> Result<(), Error> {
        self.spaces();
        self.comment()?;
        if self.at >= self.text.len() || self.newline() {
            Ok(())
        } else {
            Err(self.error("expected the end of the line"))
        }
    }

    /// A dotted key: bare, "basic" or 'literal' parts.
    fn key(&mut self) -> Result<Vec<String>, Error> {
        let mut parts = Vec::new();
        loop {
            self.spaces();
            let part = match self.peek() {
                Some(b'"') => {
                    if self.text[self.at..].starts_with(b"\"\"\"") {
                        return Err(self.error("a key cannot be a multi-line string"));
                    }
                    self.basic_string()?
                }
                Some(b'\'') => {
                    if self.text[self.at..].starts_with(b"'''") {
                        return Err(self.error("a key cannot be a multi-line string"));
                    }
                    self.literal_string()?
                }
                _ => {
                    let start = self.at;
                    while matches!(self.peek(), Some(b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-')) {
                        self.at += 1;
                    }
                    if start == self.at {
                        return Err(self.error("expected a key"));
                    }
                    String::from_utf8_lossy(&self.text[start..self.at]).into_owned()
                }
            };
            parts.push(part);
            self.spaces();
            if self.peek() == Some(b'.') {
                self.at += 1;
            } else {
                return Ok(parts);
            }
        }
    }

    /// The table at `path` under `root`, made as needed; the last element of an array of tables is entered.
    fn walk<'m>(
        &self,
        root: &'m mut Map<String, Value>,
        path: &[String],
        defined: &Defined,
    ) -> Result<&'m mut Map<String, Value>, Error> {
        let mut table = root;
        for (i, part) in path.iter().enumerate() {
            if defined.inline.contains(&path[..=i]) {
                return Err(self.error("an inline table cannot be extended"));
            }
            let entry = table.entry(part.clone()).or_insert_with(|| Value::Object(Map::new()));
            table = match entry {
                Value::Object(inner) => inner,
                Value::Array(items) => match items.last_mut() {
                    Some(Value::Object(inner)) => inner,
                    _ => return Err(self.error(&format!("key {part} is not a table"))),
                },
                _ => return Err(self.error(&format!("key {part} is already a value"))),
            };
        }
        Ok(table)
    }

    fn insert(
        &self,
        table: &mut Map<String, Value>,
        path: &[String],
        value: Value,
        defined: &mut Defined,
        base: &[String],
    ) -> Result<(), Error> {
        let mut table = table;
        let mut full = base.to_vec();
        for part in &path[..path.len() - 1] {
            full.push(part.clone());
            if defined.inline.contains(&full) || defined.explicit.contains(&full) && full.len() > base.len() {
                return Err(self.error("a dotted key cannot extend a table defined elsewhere"));
            }
            let entry = table.entry(part.clone()).or_insert_with(|| Value::Object(Map::new()));
            table = match entry {
                Value::Object(inner) => inner,
                _ => return Err(self.error(&format!("key {part} is already a value"))),
            };
        }
        let last = path.last().expect("a key");
        if table.contains_key(last) {
            return Err(self.error(&format!("key {last} is defined twice")));
        }
        table.insert(last.clone(), value);
        Ok(())
    }

    fn value(&mut self, defined: &mut Defined, base: &[String], key: &[String]) -> Result<Value, Error> {
        match self.peek() {
            Some(b'"') => Ok(Value::String(if self.text[self.at..].starts_with(b"\"\"\"") {
                self.multiline_basic()?
            } else {
                self.basic_string()?
            })),
            Some(b'\'') => Ok(Value::String(if self.text[self.at..].starts_with(b"'''") {
                self.multiline_literal()?
            } else {
                self.literal_string()?
            })),
            Some(b'[') => {
                self.at += 1;
                let mut items = Vec::new();
                let mut path = base.to_vec();
                path.extend_from_slice(key);
                loop {
                    self.array_space()?;
                    if self.peek() == Some(b']') {
                        self.at += 1;
                        break;
                    }
                    items.push(self.value(defined, &path, &[])?);
                    self.array_space()?;
                    match self.peek() {
                        Some(b',') => self.at += 1,
                        Some(b']') => {
                            self.at += 1;
                            break;
                        }
                        _ => return Err(self.error("expected ',' or ']' in an array")),
                    }
                }
                defined.inline.insert(path);
                Ok(Value::Array(items))
            }
            Some(b'{') => {
                self.at += 1;
                let mut table = Map::new();
                let mut path = base.to_vec();
                path.extend_from_slice(key);
                self.spaces();
                if self.peek() == Some(b'}') {
                    self.at += 1;
                } else {
                    loop {
                        self.spaces();
                        let inner = self.key()?;
                        self.spaces();
                        self.expect(b'=')?;
                        self.spaces();
                        let value = self.value(defined, &path, &inner)?;
                        let mut scratch = Defined::default();
                        self.insert(&mut table, &inner, value, &mut scratch, &[])?;
                        self.spaces();
                        match self.peek() {
                            Some(b',') => self.at += 1,
                            Some(b'}') => {
                                self.at += 1;
                                break;
                            }
                            _ => return Err(self.error("expected ',' or '}' in an inline table")),
                        }
                    }
                }
                defined.inline.insert(path);
                Ok(Value::Object(table))
            }
            Some(_) => self.atom(),
            None => Err(self.error("expected a value")),
        }
    }

    fn array_space(&mut self) -> Result<(), Error> {
        loop {
            self.spaces();
            self.comment()?;
            if !self.newline() {
                return Ok(());
            }
        }
    }

    fn atom(&mut self) -> Result<Value, Error> {
        let start = self.at;
        while let Some(b) = self.peek() {
            // A space may sit between a date and a time.
            if b == b' '
                && self.at - start == 10
                && self.text[start..self.at].iter().filter(|c| **c == b'-').count() == 2
                && self.text.get(self.at + 1).is_some_and(u8::is_ascii_digit)
            {
                self.at += 1;
                continue;
            }
            if matches!(b, b',' | b']' | b'}' | b' ' | b'\t' | b'\r' | b'\n' | b'#') {
                break;
            }
            self.at += 1;
        }
        let raw = std::str::from_utf8(&self.text[start..self.at]).map_err(|_| self.error("not UTF-8"))?;
        match raw {
            "true" => return Ok(Value::Bool(true)),
            "false" => return Ok(Value::Bool(false)),
            "inf" | "+inf" | "-inf" | "nan" | "+nan" | "-nan" => {
                // Current limit: JSON values hold no infinity or NaN, so these stay text and a float field refuses them;
                // carry them through once Cascade's own value type replaces serde_json's.
                return Ok(Value::String(raw.into()));
            }
            _ => {}
        }
        if let Some(n) = integer(raw) {
            return Ok(Value::Number(n.into()));
        }
        if let Some(f) = float(raw) {
            return Number::from_f64(f).map(Value::Number).ok_or_else(|| self.error("a float out of range"));
        }
        if datetime(raw) {
            return Ok(Value::String(raw.replace(' ', "T")));
        }
        Err(self.error(&format!("unknown value {raw}")))
    }

    fn escape(&mut self, out: &mut String) -> Result<(), Error> {
        self.at += 1;
        let c = self.peek().ok_or_else(|| self.error("unfinished escape"))?;
        self.at += 1;
        match c {
            b'b' => out.push('\u{8}'),
            b't' => out.push('\t'),
            b'n' => out.push('\n'),
            b'f' => out.push('\u{c}'),
            b'r' => out.push('\r'),
            b'e' => out.push('\u{1b}'),
            b'"' => out.push('"'),
            b'\\' => out.push('\\'),
            b'u' | b'U' => {
                let len = if c == b'u' { 4 } else { 8 };
                let hex = self.text.get(self.at..self.at + len).ok_or_else(|| self.error("short unicode escape"))?;
                let code = u32::from_str_radix(std::str::from_utf8(hex).unwrap_or("x"), 16)
                    .map_err(|_| self.error("bad unicode escape"))?;
                out.push(char::from_u32(code).ok_or_else(|| self.error("escape is not a Unicode scalar"))?);
                self.at += len;
            }
            _ => return Err(self.error("unknown escape")),
        }
        Ok(())
    }

    fn char_at(&self) -> Result<(char, usize), Error> {
        let rest = std::str::from_utf8(&self.text[self.at..(self.at + 4).min(self.text.len())])
            .or_else(|e| std::str::from_utf8(&self.text[self.at..self.at + e.valid_up_to().max(1)]))
            .map_err(|_| self.error("not UTF-8"))?;
        let c = rest.chars().next().ok_or_else(|| self.error("unfinished string"))?;
        if (c < ' ' && c != '\t') || c == '\u{7f}' {
            return Err(self.error("control character in a string"));
        }
        Ok((c, c.len_utf8()))
    }

    fn basic_string(&mut self) -> Result<String, Error> {
        self.at += 1;
        let mut out = String::new();
        loop {
            match self.peek() {
                None | Some(b'\n') => return Err(self.error("unfinished string")),
                Some(b'"') => {
                    self.at += 1;
                    return Ok(out);
                }
                Some(b'\\') => self.escape(&mut out)?,
                Some(_) => {
                    let (c, len) = self.char_at()?;
                    out.push(c);
                    self.at += len;
                }
            }
        }
    }

    fn literal_string(&mut self) -> Result<String, Error> {
        self.at += 1;
        let mut out = String::new();
        loop {
            match self.peek() {
                None | Some(b'\n') => return Err(self.error("unfinished string")),
                Some(b'\'') => {
                    self.at += 1;
                    return Ok(out);
                }
                Some(_) => {
                    let (c, len) = self.char_at()?;
                    out.push(c);
                    self.at += len;
                }
            }
        }
    }

    fn multiline_basic(&mut self) -> Result<String, Error> {
        self.at += 3;
        self.newline();
        let mut out = String::new();
        loop {
            if self.text[self.at..].starts_with(b"\"\"\"") {
                // Up to two more quotes belong to the string.
                let mut quotes = 3;
                while self.text.get(self.at + quotes) == Some(&b'"') && quotes < 5 {
                    quotes += 1;
                }
                out.extend(std::iter::repeat_n('"', quotes - 3));
                self.at += quotes;
                return Ok(out);
            }
            match self.peek() {
                None => return Err(self.error("unfinished string")),
                Some(b'\\') => {
                    // A backslash at the end of a line trims the newline and the whitespace after it.
                    let mut look = self.at + 1;
                    while matches!(self.text.get(look), Some(b' ' | b'\t')) {
                        look += 1;
                    }
                    if matches!(self.text.get(look), Some(b'\n' | b'\r')) {
                        self.at = look;
                        loop {
                            self.spaces();
                            if !self.newline() {
                                break;
                            }
                        }
                    } else {
                        self.escape(&mut out)?;
                    }
                }
                Some(b'\n' | b'\r') => {
                    if !self.newline() {
                        return Err(self.error("a lone carriage return"));
                    }
                    out.push('\n');
                }
                Some(_) => {
                    let (c, len) = self.char_at()?;
                    out.push(c);
                    self.at += len;
                }
            }
        }
    }

    fn multiline_literal(&mut self) -> Result<String, Error> {
        self.at += 3;
        self.newline();
        let mut out = String::new();
        loop {
            if self.text[self.at..].starts_with(b"'''") {
                let mut quotes = 3;
                while self.text.get(self.at + quotes) == Some(&b'\'') && quotes < 5 {
                    quotes += 1;
                }
                out.extend(std::iter::repeat_n('\'', quotes - 3));
                self.at += quotes;
                return Ok(out);
            }
            match self.peek() {
                None => return Err(self.error("unfinished string")),
                Some(b'\n' | b'\r') => {
                    if !self.newline() {
                        return Err(self.error("a lone carriage return"));
                    }
                    out.push('\n');
                }
                Some(_) => {
                    let (c, len) = self.char_at()?;
                    out.push(c);
                    self.at += len;
                }
            }
        }
    }
}

/// `_` only between digits.
fn digits(text: &str, radix: u32) -> Option<String> {
    let bytes = text.as_bytes();
    if bytes.is_empty() || bytes[0] == b'_' || bytes[bytes.len() - 1] == b'_' || text.contains("__") {
        return None;
    }
    let clean: String = text.chars().filter(|c| *c != '_').collect();
    clean.chars().all(|c| c.is_digit(radix)).then_some(clean)
}

fn integer(raw: &str) -> Option<i64> {
    for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(rest) = raw.strip_prefix(prefix) {
            return i64::from_str_radix(&digits(rest, radix)?, radix).ok();
        }
    }
    let (sign, body) = match raw.as_bytes().first()? {
        b'+' => ("", &raw[1..]),
        b'-' => ("-", &raw[1..]),
        _ => ("", raw),
    };
    let clean = digits(body, 10)?;
    if clean.len() > 1 && clean.starts_with('0') {
        return None;
    }
    format!("{sign}{clean}").parse().ok()
}

fn float(raw: &str) -> Option<f64> {
    let body = raw.strip_prefix(['+', '-']).unwrap_or(raw);
    let (mantissa, exponent) = match body.find(['e', 'E']) {
        Some(i) => (&body[..i], Some(&body[i + 1..])),
        None => (body, None),
    };
    let (whole, fraction) = match mantissa.split_once('.') {
        Some((w, f)) => (w, Some(f)),
        None => (mantissa, None),
    };
    if fraction.is_none() && exponent.is_none() {
        return None;
    }
    let whole = digits(whole, 10)?;
    if whole.len() > 1 && whole.starts_with('0') {
        return None;
    }
    let mut text = format!("{}{whole}", if raw.starts_with('-') { "-" } else { "" });
    if let Some(f) = fraction {
        text.push('.');
        text.push_str(&digits(f, 10)?);
    }
    if let Some(e) = exponent {
        let (sign, e) = match e.as_bytes().first()? {
            b'+' => ("", &e[1..]),
            b'-' => ("-", &e[1..]),
            _ => ("", e),
        };
        text.push('e');
        text.push_str(sign);
        text.push_str(&digits(e, 10)?);
    }
    text.parse().ok()
}

/// RFC 3339 dates, times and date-times (offset or local), as TOML allows them.
fn datetime(raw: &str) -> bool {
    let b = raw.as_bytes();
    let num = |s: &[u8]| !s.is_empty() && s.iter().all(u8::is_ascii_digit);
    let date =
        |s: &[u8]| s.len() == 10 && num(&s[..4]) && s[4] == b'-' && num(&s[5..7]) && s[7] == b'-' && num(&s[8..10]);
    let time = |s: &[u8]| -> bool {
        if s.len() < 8 || !(num(&s[..2]) && s[2] == b':' && num(&s[3..5]) && s[5] == b':' && num(&s[6..8])) {
            return false;
        }
        let mut rest = &s[8..];
        if rest.first() == Some(&b'.') {
            let n = rest[1..].iter().take_while(|c| c.is_ascii_digit()).count();
            if n == 0 {
                return false;
            }
            rest = &rest[1 + n..];
        }
        match rest {
            [] | [b'Z' | b'z'] => true,
            [b'+' | b'-', h1, h2, b':', m1, m2] => [h1, h2, m1, m2].iter().all(|c| c.is_ascii_digit()),
            _ => false,
        }
    };
    if date(b) {
        return true;
    }
    if b.len() > 11 && date(&b[..10]) && matches!(b[10], b'T' | b't' | b' ') {
        return time(&b[11..]);
    }
    time(b) && !b.iter().any(|c| matches!(c, b'Z' | b'z' | b'+')) && !b[8..].contains(&b'-')
}

/// ---------------------------------------------------------------- writing
fn bare(key: &str) -> bool {
    !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn write_key(out: &mut String, key: &str) {
    if bare(key) {
        out.push_str(key);
    } else {
        write_string(out, key);
    }
}

fn write_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => {
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn is_table(v: &Value) -> bool {
    matches!(v, Value::Object(_))
}

fn is_table_array(v: &Value) -> bool {
    matches!(v, Value::Array(items) if !items.is_empty() && items.iter().all(is_table))
}

fn write_inline(out: &mut String, value: &Value) -> Result<(), Error> {
    match value {
        Value::Null => return Err(Error { line: 0, message: "TOML has no null inside arrays".into() }),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            if let Some(f) = n.as_f64().filter(|_| n.is_f64()) {
                let text = format!("{f:?}");
                out.push_str(&text);
            } else {
                out.push_str(&n.to_string());
            }
        }
        Value::String(s) => write_string(out, s),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_inline(out, item)?;
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            let mut first = true;
            for (k, v) in map.iter().filter(|(_, v)| !v.is_null()) {
                out.push_str(if first { " " } else { ", " });
                first = false;
                write_key(out, k);
                out.push_str(" = ");
                write_inline(out, v)?;
            }
            out.push_str(if first { "}" } else { " }" });
        }
    }
    Ok(())
}

fn write_header(out: &mut String, path: &[String], array: bool) {
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(if array { "[[" } else { "[" });
    for (i, part) in path.iter().enumerate() {
        if i > 0 {
            out.push('.');
        }
        write_key(out, part);
    }
    out.push_str(if array { "]]\n" } else { "]\n" });
}

fn write_table(out: &mut String, path: &mut Vec<String>, table: &Map<String, Value>) -> Result<(), Error> {
    for (k, v) in table {
        if v.is_null() || is_table(v) || is_table_array(v) {
            continue;
        }
        write_key(out, k);
        out.push_str(" = ");
        write_inline(out, v)?;
        out.push('\n');
    }
    for (k, v) in table {
        path.push(k.clone());
        match v {
            Value::Object(inner) => {
                // A table holding only subtables needs no header of its own.
                if inner.values().any(|v| !(v.is_null() || is_table(v) || is_table_array(v))) || inner.is_empty() {
                    write_header(out, path, false);
                }
                write_table(out, path, inner)?;
            }
            Value::Array(items) if is_table_array(v) => {
                for item in items {
                    write_header(out, path, true);
                    if let Value::Object(inner) = item {
                        write_table(out, path, inner)?;
                    }
                }
            }
            _ => {}
        }
        path.pop();
    }
    Ok(())
}
