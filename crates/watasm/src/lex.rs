//! Turns WebAssembly text into a tree of lists, atoms and strings, dropping comments.

use crate::Error;

#[derive(Debug, Clone)]
pub(crate) enum Sx {
    List(Vec<Sx>, Pos),
    Atom(String, Pos),
    Str(Vec<u8>, Pos),
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Pos {
    pub line: u32,
    pub col: u32,
}

impl Sx {
    pub fn pos(&self) -> Pos {
        match self {
            Sx::List(_, p) | Sx::Atom(_, p) | Sx::Str(_, p) => *p,
        }
    }

    pub fn atom(&self) -> Option<&str> {
        match self {
            Sx::Atom(a, _) => Some(a),
            _ => None,
        }
    }

    pub fn list(&self) -> Option<&[Sx]> {
        match self {
            Sx::List(l, _) => Some(l),
            _ => None,
        }
    }

    /// The keyword a list starts with: `(func ...)` is `func`.
    pub fn head(&self) -> Option<&str> {
        self.list()?.first()?.atom()
    }
}

struct Lexer<'a> {
    b: &'a [u8],
    i: usize,
    line: u32,
    col: u32,
}

impl Lexer<'_> {
    fn pos(&self) -> Pos {
        Pos { line: self.line, col: self.col }
    }

    fn bump(&mut self) -> u8 {
        let c = self.b[self.i];
        self.i += 1;
        if c == b'\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        c
    }

    fn err(&self, msg: impl Into<String>) -> Error {
        Error::at(self.pos(), msg)
    }

    fn skip(&mut self) -> Result<(), Error> {
        loop {
            match self.b.get(self.i) {
                Some(c) if c.is_ascii_whitespace() => {
                    self.bump();
                }
                Some(b';') if self.b.get(self.i + 1) == Some(&b';') => {
                    while self.i < self.b.len() && self.b[self.i] != b'\n' {
                        self.bump();
                    }
                }
                Some(b'(') if self.b.get(self.i + 1) == Some(&b';') => {
                    let start = self.pos();
                    self.bump();
                    self.bump();
                    let mut depth = 1;
                    while depth > 0 {
                        if self.i >= self.b.len() {
                            return Err(Error::at(start, "unterminated block comment"));
                        }
                        if self.b[self.i..].starts_with(b"(;") {
                            depth += 1;
                            self.bump();
                        } else if self.b[self.i..].starts_with(b";)") {
                            depth -= 1;
                            self.bump();
                        }
                        self.bump();
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn string(&mut self) -> Result<Vec<u8>, Error> {
        let start = self.pos();
        self.bump();
        let mut out = Vec::new();
        loop {
            if self.i >= self.b.len() {
                return Err(Error::at(start, "unterminated string"));
            }
            match self.bump() {
                b'"' => return Ok(out),
                b'\\' => {
                    let c = *self.b.get(self.i).ok_or_else(|| self.err("unterminated string"))?;
                    self.bump();
                    match c {
                        b't' => out.push(b'\t'),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b'"' => out.push(b'"'),
                        b'\'' => out.push(b'\''),
                        b'\\' => out.push(b'\\'),
                        b'u' => {
                            if self.b.get(self.i) != Some(&b'{') {
                                return Err(self.err("expected { after \\u"));
                            }
                            self.bump();
                            let mut v: u32 = 0;
                            while self.b.get(self.i).is_some_and(|c| *c != b'}') {
                                let d = (self.bump() as char).to_digit(16).ok_or_else(|| self.err("bad \\u escape"))?;
                                v = v
                                    .checked_mul(16)
                                    .and_then(|v| v.checked_add(d))
                                    .ok_or_else(|| self.err("bad \\u escape"))?;
                            }
                            self.bump();
                            let ch = char::from_u32(v).ok_or_else(|| self.err("bad \\u escape"))?;
                            out.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
                        }
                        h => {
                            let l = *self.b.get(self.i).ok_or_else(|| self.err("bad escape"))?;
                            let hi = (h as char).to_digit(16).ok_or_else(|| self.err("bad escape"))?;
                            let lo = (l as char).to_digit(16).ok_or_else(|| self.err("bad escape"))?;
                            self.bump();
                            out.push((hi * 16 + lo) as u8);
                        }
                    }
                }
                c => out.push(c),
            }
        }
    }

    fn item(&mut self) -> Result<Option<Sx>, Error> {
        self.skip()?;
        let Some(&c) = self.b.get(self.i) else { return Ok(None) };
        let pos = self.pos();
        match c {
            b'(' => {
                self.bump();
                let mut items = Vec::new();
                loop {
                    self.skip()?;
                    match self.b.get(self.i) {
                        None => return Err(Error::at(pos, "unclosed (")),
                        Some(b')') => {
                            self.bump();
                            return Ok(Some(Sx::List(items, pos)));
                        }
                        _ => items.push(self.item()?.expect("not at end")),
                    }
                }
            }
            b')' => Err(self.err("unexpected )")),
            b'"' => Ok(Some(Sx::Str(self.string()?, pos))),
            _ => {
                let start = self.i;
                while self.i < self.b.len()
                    && !matches!(self.b[self.i], b'(' | b')' | b'"' | b';')
                    && !self.b[self.i].is_ascii_whitespace()
                {
                    self.bump();
                }
                let s = std::str::from_utf8(&self.b[start..self.i]).map_err(|_| Error::at(pos, "invalid UTF-8"))?;
                Ok(Some(Sx::Atom(s.to_string(), pos)))
            }
        }
    }
}

pub(crate) fn parse(src: &str) -> Result<Vec<Sx>, Error> {
    let mut lx = Lexer { b: src.as_bytes(), i: 0, line: 1, col: 1 };
    let mut out = Vec::new();
    while let Some(item) = lx.item()? {
        out.push(item);
    }
    Ok(out)
}
