//! Parsing: the lexer for objects, indirect objects, classic xref tables and xref streams, object streams, and a
//! full-file scan when the cross-references are damaged.

use crate::{Dictionary, Error, Object, ObjectId, Result, Stream, StringFormat};
use std::collections::BTreeMap;

pub(crate) struct Lexer<'a> {
    pub data: &'a [u8],
    pub pos: usize,
}

fn is_white(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r' | b'\n' | b'\x0c' | b'\0')
}

fn is_delim(c: u8) -> bool {
    matches!(c, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

impl<'a> Lexer<'a> {
    pub fn new(data: &'a [u8], pos: usize) -> Self {
        Lexer { data, pos }
    }

    fn err<T>(&self, what: &str) -> Result<T> {
        Err(Error::Parse { offset: self.pos, what: what.into() })
    }

    pub fn skip_white(&mut self) {
        while self.pos < self.data.len() {
            let c = self.data[self.pos];
            if is_white(c) {
                self.pos += 1;
            } else if c == b'%' {
                while self.pos < self.data.len() && !matches!(self.data[self.pos], b'\r' | b'\n') {
                    self.pos += 1;
                }
            } else {
                break;
            }
        }
    }

    pub fn peek(&self) -> Option<u8> {
        self.data.get(self.pos).copied()
    }

    /// A bare word: a number, keyword or boolean.
    pub fn word(&mut self) -> &'a [u8] {
        let start = self.pos;
        while self.pos < self.data.len() && !is_white(self.data[self.pos]) && !is_delim(self.data[self.pos]) {
            self.pos += 1;
        }
        &self.data[start..self.pos]
    }

    pub fn keyword(&mut self, k: &[u8]) -> bool {
        self.skip_white();
        let save = self.pos;
        if self.word() == k {
            true
        } else {
            self.pos = save;
            false
        }
    }

    fn name(&mut self) -> Vec<u8> {
        self.pos += 1;
        let mut out = Vec::new();
        while let Some(c) = self.peek() {
            if is_white(c) || is_delim(c) {
                break;
            }
            if c == b'#' && self.pos + 2 < self.data.len() + 1 {
                let hex = self
                    .data
                    .get(self.pos + 1..self.pos + 3)
                    .and_then(|h| std::str::from_utf8(h).ok())
                    .and_then(|h| u8::from_str_radix(h, 16).ok());
                if let Some(b) = hex {
                    out.push(b);
                    self.pos += 3;
                    continue;
                }
            }
            out.push(c);
            self.pos += 1;
        }
        out
    }

    fn literal_string(&mut self) -> Result<Vec<u8>> {
        self.pos += 1;
        let mut out = Vec::new();
        let mut depth = 1;
        while let Some(c) = self.peek() {
            self.pos += 1;
            match c {
                b'(' => {
                    depth += 1;
                    out.push(c);
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(out);
                    }
                    out.push(c);
                }
                b'\\' => {
                    let Some(e) = self.peek() else { break };
                    self.pos += 1;
                    match e {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'\r' => {
                            if self.peek() == Some(b'\n') {
                                self.pos += 1;
                            }
                        }
                        b'\n' => {}
                        b'0'..=b'7' => {
                            let mut v = (e - b'0') as u32;
                            for _ in 0..2 {
                                match self.peek() {
                                    Some(d @ b'0'..=b'7') => {
                                        v = v * 8 + (d - b'0') as u32;
                                        self.pos += 1;
                                    }
                                    _ => break,
                                }
                            }
                            out.push(v as u8);
                        }
                        other => out.push(other),
                    }
                }
                _ => out.push(c),
            }
        }
        self.err("unterminated string")
    }

    fn hex_string(&mut self) -> Result<Vec<u8>> {
        self.pos += 1;
        let mut out = Vec::new();
        let mut high: Option<u8> = None;
        while let Some(c) = self.peek() {
            self.pos += 1;
            if c == b'>' {
                if let Some(h) = high {
                    out.push(h << 4);
                }
                return Ok(out);
            }
            if is_white(c) {
                continue;
            }
            let Some(v) = (c as char).to_digit(16) else { return self.err("bad hex string") };
            match high.take() {
                None => high = Some(v as u8),
                Some(h) => out.push(h << 4 | v as u8),
            }
        }
        self.err("unterminated hex string")
    }

    /// One direct object. `R` after two integers makes a reference.
    pub fn object(&mut self, depth: usize) -> Result<Object> {
        if depth > 256 {
            return self.err("objects nested too deeply");
        }
        self.skip_white();
        let Some(c) = self.peek() else { return self.err("unexpected end of file") };
        match c {
            b'/' => Ok(Object::Name(self.name())),
            b'(' => Ok(Object::String(self.literal_string()?, StringFormat::Literal)),
            b'<' if self.data.get(self.pos + 1) == Some(&b'<') => {
                self.pos += 2;
                let mut dict = Dictionary::new();
                loop {
                    self.skip_white();
                    match self.peek() {
                        Some(b'>') => {
                            self.pos += 2;
                            return Ok(Object::Dictionary(dict));
                        }
                        Some(b'/') => {
                            let key = self.name();
                            let value = self.object(depth + 1)?;
                            dict.set(key, value);
                        }
                        None => return self.err("unterminated dictionary"),
                        _ => {
                            // Skip junk inside a dictionary rather than failing the whole file.
                            self.pos += 1;
                        }
                    }
                }
            }
            b'<' => Ok(Object::String(self.hex_string()?, StringFormat::Hexadecimal)),
            b'[' => {
                self.pos += 1;
                let mut items = Vec::new();
                loop {
                    self.skip_white();
                    match self.peek() {
                        Some(b']') => {
                            self.pos += 1;
                            return Ok(Object::Array(items));
                        }
                        None => return self.err("unterminated array"),
                        _ => items.push(self.object(depth + 1)?),
                    }
                }
            }
            _ => {
                let start = self.pos;
                let w = self.word();
                if w.is_empty() {
                    self.pos += 1;
                    return self.err("unexpected delimiter");
                }
                match w {
                    b"true" => return Ok(Object::Boolean(true)),
                    b"false" => return Ok(Object::Boolean(false)),
                    b"null" => return Ok(Object::Null),
                    _ => {}
                }
                let text = std::str::from_utf8(w).unwrap_or("");
                if let Ok(i) = text.parse::<i64>() {
                    // Maybe "id generation R".
                    let save = self.pos;
                    self.skip_white();
                    let g = self.word();
                    if let Ok(generation) = std::str::from_utf8(g).unwrap_or("").parse::<u16>() {
                        self.skip_white();
                        if self.word() == b"R" && i >= 0 && i <= u32::MAX as i64 {
                            return Ok(Object::Reference((i as u32, generation)));
                        }
                    }
                    self.pos = save;
                    return Ok(Object::Integer(i));
                }
                if let Ok(r) = text.parse::<f32>() {
                    return Ok(Object::Real(r));
                }
                // Writers emit numbers like "-.5" or "1.-2"; read what parses as a prefix.
                let cleaned: String =
                    text.chars().take_while(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+')).collect();
                if let Ok(r) = cleaned.parse::<f32>() {
                    return Ok(Object::Real(r));
                }
                self.pos = start;
                self.err("unknown token")
            }
        }
    }
}

/// Parses "id generation obj ... endobj" at `pos`. Streams with an indirect /Length get it from `length_of` later.
pub(crate) fn indirect(data: &[u8], pos: usize) -> Result<(ObjectId, Object)> {
    let mut lx = Lexer::new(data, pos);
    lx.skip_white();
    let id = std::str::from_utf8(lx.word()).ok().and_then(|w| w.parse::<u32>().ok());
    lx.skip_white();
    let generation = std::str::from_utf8(lx.word()).ok().and_then(|w| w.parse::<u16>().ok());
    let (Some(id), Some(generation)) = (id, generation) else { return lx.err("expected an object number") };
    if !lx.keyword(b"obj") {
        return lx.err("expected obj");
    }
    let object = lx.object(0)?;
    if let Object::Dictionary(dict) = &object
        && lx.keyword(b"stream")
    {
        // The data starts after one end of line (CRLF or LF; a lone CR is tolerated).
        let mut start = lx.pos;
        if data.get(start) == Some(&b'\r') {
            start += 1;
        }
        if data.get(start) == Some(&b'\n') {
            start += 1;
        }
        let declared = dict.get(b"Length").ok().and_then(|l| l.as_i64().ok()).filter(|&l| l >= 0).map(|l| l as usize);
        let fits = declared.filter(|&l| start + l <= data.len() && endstream_near(data, start + l));
        let (content, known) = match fits {
            Some(l) => (data[start..start + l].to_vec(), true),
            None => match find(data, start, b"endstream") {
                Some(end) => {
                    let mut e = end;
                    while e > start && matches!(data[e - 1], b'\r' | b'\n') {
                        e -= 1;
                    }
                    (data[start..e].to_vec(), declared.is_some() || dict.get(b"Length").is_err())
                }
                None => return lx.err("stream without endstream"),
            },
        };
        let mut stream = Stream { dict: dict.clone(), content, allows_compression: true, start_position: None };
        if !known {
            stream.start_position = Some(start);
        }
        return Ok(((id, generation), Object::Stream(stream)));
    }
    Ok(((id, generation), object))
}

fn endstream_near(data: &[u8], at: usize) -> bool {
    let mut lx = Lexer::new(data, at);
    lx.skip_white();
    data[lx.pos..].starts_with(b"endstream")
}

pub(crate) fn find(data: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if from >= data.len() {
        return None;
    }
    data[from..].windows(needle.len()).position(|w| w == needle).map(|p| p + from)
}

fn rfind(data: &[u8], needle: &[u8]) -> Option<usize> {
    data.windows(needle.len()).rposition(|w| w == needle)
}

/// Where each object lives.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Location {
    Offset(usize),
    /// Inside an object stream: (stream object number, index).
    Compressed(u32, u32),
}

pub(crate) struct Xref {
    pub entries: BTreeMap<u32, (u16, Location)>,
    pub trailer: Dictionary,
}

/// Reads the cross-reference chain from `startxref`, newest section first, so later updates win.
pub(crate) fn read_xref(data: &[u8]) -> Result<Xref> {
    let tail_start = data.len().saturating_sub(2048);
    let at = rfind(&data[tail_start..], b"startxref")
        .map(|p| p + tail_start)
        .ok_or_else(|| Error::Xref("no startxref".into()))?;
    let mut lx = Lexer::new(data, at + 9);
    lx.skip_white();
    let mut offset: usize = std::str::from_utf8(lx.word())
        .ok()
        .and_then(|w| w.parse().ok())
        .ok_or_else(|| Error::Xref("bad startxref".into()))?;
    let mut entries: BTreeMap<u32, (u16, Location)> = BTreeMap::new();
    let mut trailer: Option<Dictionary> = None;
    let mut seen = std::collections::HashSet::new();
    loop {
        if offset >= data.len() || !seen.insert(offset) {
            return Err(Error::Xref("an xref offset is out of range or repeats".into()));
        }
        let (section, dict) = if Lexer::new(data, offset).keyword(b"xref") {
            xref_table(data, offset)?
        } else {
            xref_stream(data, offset)?
        };
        for (id, e) in section {
            entries.entry(id).or_insert(e);
        }
        // A hybrid file points from its classic trailer to an xref stream as well.
        if let Some(stm) = dict.get(b"XRefStm").ok().and_then(|v| v.as_i64().ok())
            && let Ok((extra, _)) = xref_stream(data, stm as usize)
        {
            for (id, e) in extra {
                entries.entry(id).or_insert(e);
            }
        }
        let prev = dict.get(b"Prev").ok().and_then(|v| v.as_i64().ok());
        if trailer.is_none() {
            trailer = Some(dict);
        }
        match prev {
            Some(p) if p >= 0 => offset = p as usize,
            _ => break,
        }
    }
    Ok(Xref { entries, trailer: trailer.unwrap_or_default() })
}

type Section = Vec<(u32, (u16, Location))>;

fn xref_table(data: &[u8], offset: usize) -> Result<(Section, Dictionary)> {
    let mut lx = Lexer::new(data, offset);
    lx.keyword(b"xref");
    let mut out = Vec::new();
    loop {
        lx.skip_white();
        if lx.keyword(b"trailer") {
            let dict = lx.object(0)?;
            return Ok((out, dict.as_dict().cloned().unwrap_or_default()));
        }
        let start: u32 = std::str::from_utf8(lx.word())
            .ok()
            .and_then(|w| w.parse().ok())
            .ok_or_else(|| Error::Xref("bad subsection start".into()))?;
        lx.skip_white();
        let count: u32 = std::str::from_utf8(lx.word())
            .ok()
            .and_then(|w| w.parse().ok())
            .ok_or_else(|| Error::Xref("bad subsection count".into()))?;
        for i in 0..count {
            lx.skip_white();
            let off: usize = std::str::from_utf8(lx.word())
                .ok()
                .and_then(|w| w.parse().ok())
                .ok_or_else(|| Error::Xref("bad entry offset".into()))?;
            lx.skip_white();
            let generation: u16 = std::str::from_utf8(lx.word()).ok().and_then(|w| w.parse().ok()).unwrap_or(0);
            lx.skip_white();
            let kind = lx.word();
            if kind == b"n" && off > 0 {
                out.push((start + i, (generation, Location::Offset(off))));
            }
        }
    }
}

fn xref_stream(data: &[u8], offset: usize) -> Result<(Section, Dictionary)> {
    let (_, object) = indirect(data, offset)?;
    let Object::Stream(stream) = object else { return Err(Error::Xref("expected an xref stream".into())) };
    let dict = stream.dict.clone();
    let plain = crate::filters::decode_stream(&stream, 256 << 20)?;
    let widths: Vec<usize> =
        dict.get(b"W")?.as_array()?.iter().map(|w| w.as_i64().unwrap_or(0).clamp(0, 8) as usize).collect();
    if widths.len() < 3 {
        return Err(Error::Xref("bad /W".into()));
    }
    let size = dict.get(b"Size").and_then(Object::as_i64).unwrap_or(0);
    let index: Vec<i64> = match dict.get(b"Index") {
        Ok(Object::Array(a)) => a.iter().map(|v| v.as_i64().unwrap_or(0)).collect(),
        _ => vec![0, size],
    };
    let row = widths[0] + widths[1] + widths[2];
    if row == 0 {
        return Err(Error::Xref("empty /W".into()));
    }
    let field = |r: &[u8], from: usize, w: usize, default: u64| {
        if w == 0 { default } else { r[from..from + w].iter().fold(0u64, |a, &b| a << 8 | b as u64) }
    };
    let mut out = Vec::new();
    let mut rows = plain.chunks_exact(row);
    for pair in index.chunks(2) {
        let (start, count) = (pair[0].max(0) as u32, pair.get(1).copied().unwrap_or(0).max(0) as u32);
        for i in 0..count {
            let Some(r) = rows.next() else { break };
            let kind = field(r, 0, widths[0], 1);
            let a = field(r, widths[0], widths[1], 0);
            let b = field(r, widths[0] + widths[1], widths[2], 0);
            match kind {
                1 => out.push((start + i, (b as u16, Location::Offset(a as usize)))),
                2 => out.push((start + i, (0, Location::Compressed(a as u32, b as u32)))),
                _ => {}
            }
        }
    }
    Ok((out, dict))
}

/// The objects inside an object stream, in order.
pub(crate) fn object_stream(stream: &Stream) -> Result<Vec<(u32, Object)>> {
    let plain = crate::filters::decode_stream(stream, 256 << 20)?;
    let n = stream.dict.get(b"N").and_then(Object::as_i64).unwrap_or(0).max(0) as usize;
    let first = stream.dict.get(b"First").and_then(Object::as_i64).unwrap_or(0).max(0) as usize;
    let mut lx = Lexer::new(&plain, 0);
    let mut heads = Vec::with_capacity(n.min(100_000));
    for _ in 0..n {
        let id = lx.object(0)?.as_i64().unwrap_or(-1);
        let off = lx.object(0)?.as_i64().unwrap_or(-1);
        if id < 0 || off < 0 {
            break;
        }
        heads.push((id as u32, off as usize));
    }
    let mut out = Vec::with_capacity(heads.len());
    for (id, off) in heads {
        let mut lx = Lexer::new(&plain, first + off);
        if let Ok(o) = lx.object(0) {
            out.push((id, o));
        }
    }
    Ok(out)
}

/// Recovers objects from a file with broken cross-references by looking for every "n g obj".
pub(crate) fn scan(data: &[u8]) -> (BTreeMap<ObjectId, Object>, Dictionary) {
    let mut objects = BTreeMap::new();
    let mut trailer = Dictionary::new();
    let mut pos = 0;
    while let Some(at) = find(data, pos, b"obj") {
        pos = at + 3;
        // Walk back over "generation" and "id".
        let mut s = at;
        while s > 0 && is_white(data[s - 1]) {
            s -= 1;
        }
        let mut g = s;
        while g > 0 && data[g - 1].is_ascii_digit() {
            g -= 1;
        }
        let mut i = g;
        while i > 0 && is_white(data[i - 1]) {
            i -= 1;
        }
        let mut id = i;
        while id > 0 && data[id - 1].is_ascii_digit() {
            id -= 1;
        }
        if g == s || id == i || g == i {
            continue;
        }
        if let Ok((oid, object)) = indirect(data, id) {
            if let Object::Stream(st) = &object
                && st.dict.type_is(b"XRef")
            {
                for k in [&b"Root"[..], b"Info", b"ID", b"Encrypt"] {
                    if let Ok(v) = st.dict.get(k) {
                        trailer.set(k.to_vec(), v.clone());
                    }
                }
            }
            objects.insert(oid, object);
        }
    }
    let mut tpos = 0;
    while let Some(at) = find(data, tpos, b"trailer") {
        tpos = at + 7;
        let mut lx = Lexer::new(data, tpos);
        if let Ok(Object::Dictionary(d)) = lx.object(0) {
            for (k, v) in d.iter() {
                trailer.set(k.clone(), v.clone());
            }
        }
    }
    (objects, trailer)
}
