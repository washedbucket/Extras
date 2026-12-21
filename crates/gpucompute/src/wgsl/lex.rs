//! WGSL tokens: identifiers, numeric literals (with their suffixes) and punctuation, with line numbers for errors.

use super::Error;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Suffix {
    None,
    I,
    U,
    F,
    H,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Ident(String),
    Int(u64, Suffix),
    Float(f64, Suffix),
    /// Punctuation and operators, longest match (`>>=` is one token; the parser splits `>>` inside template lists).
    P(&'static str),
    End,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub line: u32,
}

const PUNCT: &[&str] = &[
    ">>=", "<<=", "&&", "||", "==", "!=", "<=", ">=", "<<", ">>", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "++",
    "--", "->", "(", ")", "{", "}", "[", "]", ",", ";", ":", ".", "@", "=", "<", ">", "+", "-", "*", "/", "%", "&",
    "|", "^", "!", "~", "_", "?",
];

pub fn lex(src: &str) -> Result<Vec<Token>, Error> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let (mut i, mut line) = (0usize, 1u32);
    while i < b.len() {
        let c = b[i];
        if c == b'\n' {
            line += 1;
            i += 1;
        } else if c.is_ascii_whitespace() {
            i += 1;
        } else if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            // Block comments nest in WGSL.
            let mut depth = 1;
            i += 2;
            while i < b.len() && depth > 0 {
                if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                    depth += 1;
                    i += 2;
                } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                    depth -= 1;
                    i += 2;
                } else {
                    if b[i] == b'\n' {
                        line += 1;
                    }
                    i += 1;
                }
            }
        } else if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            let (tok, n) = number(&b[i..]).ok_or_else(|| Error::new(line, "malformed number"))?;
            out.push(Token { tok, line });
            i += n;
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            let word = &src[s..i];
            if word == "_" {
                out.push(Token { tok: Tok::P("_"), line });
            } else {
                out.push(Token { tok: Tok::Ident(word.to_string()), line });
            }
        } else {
            let rest = &src[i..];
            let Some(p) = PUNCT.iter().find(|p| rest.starts_with(**p)) else {
                return Err(Error::new(line, format!("unexpected character {:?}", rest.chars().next().unwrap_or(' '))));
            };
            out.push(Token { tok: Tok::P(p), line });
            i += p.len();
        }
    }
    out.push(Token { tok: Tok::End, line });
    Ok(out)
}

/// One numeric literal at the start of `b`: its token and byte length.
fn number(b: &[u8]) -> Option<(Tok, usize)> {
    let mut i = 0;
    if b[0] == b'0' && matches!(b.get(1), Some(b'x' | b'X')) {
        i = 2;
        let s = i;
        while i < b.len() && b[i].is_ascii_hexdigit() {
            i += 1;
        }
        if i == s {
            return None;
        }
        let v = u64::from_str_radix(std::str::from_utf8(&b[s..i]).ok()?, 16).ok()?;
        let suffix = match b.get(i) {
            Some(b'u') => Suffix::U,
            Some(b'i') => Suffix::I,
            _ => Suffix::None,
        };
        if suffix != Suffix::None {
            i += 1;
        }
        return Some((Tok::Int(v, suffix), i));
    }
    let mut float = false;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i < b.len() && b[i] == b'.' {
        float = true;
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    }
    if i < b.len() && matches!(b[i], b'e' | b'E') {
        let mut j = i + 1;
        if j < b.len() && matches!(b[j], b'+' | b'-') {
            j += 1;
        }
        if j < b.len() && b[j].is_ascii_digit() {
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            float = true;
            i = j;
        }
    }
    let text = std::str::from_utf8(&b[..i]).ok()?;
    match b.get(i) {
        Some(b'f') => Some((Tok::Float(text.parse().ok()?, Suffix::F), i + 1)),
        Some(b'h') => Some((Tok::Float(text.parse().ok()?, Suffix::H), i + 1)),
        Some(b'u') if !float => Some((Tok::Int(text.parse().ok()?, Suffix::U), i + 1)),
        Some(b'i') if !float => Some((Tok::Int(text.parse().ok()?, Suffix::I), i + 1)),
        _ if float => Some((Tok::Float(text.parse().ok()?, Suffix::None), i)),
        _ => Some((Tok::Int(text.parse().ok()?, Suffix::None), i)),
    }
}
