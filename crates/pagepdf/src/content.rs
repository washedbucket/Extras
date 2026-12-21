//! Content streams as operations: decode a page's drawing commands and encode new ones.

use crate::parser::Lexer;
use crate::writer::write_object;
use crate::{Error, Object, Result};

#[derive(Debug, Clone, PartialEq)]
pub struct Operation {
    pub operator: String,
    pub operands: Vec<Object>,
}

impl Operation {
    pub fn new(operator: &str, operands: Vec<Object>) -> Operation {
        Operation { operator: operator.to_string(), operands }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Content<Operations: AsRef<[Operation]> = Vec<Operation>> {
    pub operations: Operations,
}

impl<O: AsRef<[Operation]>> Content<O> {
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        for op in self.operations.as_ref() {
            for operand in &op.operands {
                write_object(&mut out, operand);
                out.push(b' ');
            }
            out.extend_from_slice(op.operator.as_bytes());
            out.push(b'\n');
        }
        Ok(out)
    }
}

impl Content<Vec<Operation>> {
    /// Parses a decoded content stream. Inline images (BI ... ID ... EI) are kept as one `BI` operation whose
    /// operands are the image dictionary entries followed by the raw data as a string.
    pub fn decode(data: &[u8]) -> Result<Content> {
        let mut lx = Lexer::new(data, 0);
        let mut operations = Vec::new();
        let mut operands = Vec::new();
        loop {
            lx.skip_white();
            let Some(c) = lx.peek() else { break };
            let is_operand = matches!(c, b'/' | b'(' | b'<' | b'[' | b'+' | b'-' | b'.' | b'0'..=b'9');
            if is_operand {
                match lx.object(0) {
                    Ok(o) => operands.push(o),
                    Err(_) => return Err(Error::ContentDecode),
                }
                continue;
            }
            let word = lx.word();
            if word.is_empty() {
                // A stray delimiter such as ']' or '>'.
                lx.pos += 1;
                continue;
            }
            let op = String::from_utf8_lossy(word).into_owned();
            match op.as_str() {
                "true" => operands.push(Object::Boolean(true)),
                "false" => operands.push(Object::Boolean(false)),
                "null" => operands.push(Object::Null),
                "BI" => {
                    let mut parts = Vec::new();
                    loop {
                        lx.skip_white();
                        if lx.keyword(b"ID") {
                            break;
                        }
                        match lx.object(0) {
                            Ok(o) => parts.push(o),
                            Err(_) => return Err(Error::ContentDecode),
                        }
                    }
                    let start = lx.pos + 1;
                    let mut end = start;
                    // EI must stand alone, surrounded by whitespace.
                    while end + 2 <= data.len() {
                        if &data[end..end + 2] == b"EI"
                            && data.get(end.wrapping_sub(1)).is_some_and(|c| c.is_ascii_whitespace())
                            && data.get(end + 2).is_none_or(|c| c.is_ascii_whitespace())
                        {
                            break;
                        }
                        end += 1;
                    }
                    let raw = data[start.min(data.len())..end.saturating_sub(1).max(start).min(data.len())].to_vec();
                    parts.push(Object::string_literal(raw));
                    operations.push(Operation { operator: "BI".into(), operands: parts });
                    lx.pos = (end + 2).min(data.len());
                }
                _ => operations.push(Operation { operator: op, operands: std::mem::take(&mut operands) }),
            }
        }
        Ok(Content { operations })
    }
}
