//! Turns pattern text into a syntax tree, applying flags (`i`, `m`, `s`, `U`, `x`, `u`) while parsing so later
//! stages never see them.

use crate::class::{self, Class};

/// Zero-width assertions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Look {
    StartText,
    EndText,
    /// Current limit: line anchors only know `\n`, upgrade if `(?R)` must also treat `\r` as a line end.
    StartLine,
    EndLine,
    /// `\b`; the flag says whether word characters are Unicode.
    Word(bool),
    NotWord(bool),
    WordStart(bool),
    WordEnd(bool),
}

#[derive(Clone, Debug)]
pub(crate) enum Node {
    Empty,
    Char(char),
    Class(Class),
    Look(Look),
    /// A capture group with its index.
    Group(usize, Box<Node>),
    Concat(Vec<Node>),
    Alt(Vec<Node>),
    Repeat {
        node: Box<Node>,
        min: u32,
        max: Option<u32>,
        greedy: bool,
    },
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Flags {
    pub(crate) i: bool,
    pub(crate) m: bool,
    pub(crate) s: bool,
    pub(crate) swap: bool,
    pub(crate) x: bool,
    pub(crate) u: bool,
    pub(crate) crlf: bool,
}

pub(crate) struct Parsed {
    pub(crate) node: Node,
    /// Group names by index; index 0 is the whole match and has no name.
    pub(crate) names: Vec<Option<String>>,
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
    names: Vec<Option<String>>,
    depth: u32,
    nest_limit: u32,
    octal: bool,
}

pub(crate) fn parse(pattern: &str, flags: Flags, nest_limit: u32, octal: bool) -> Result<Parsed, String> {
    let mut p = Parser { chars: pattern.chars().collect(), pos: 0, names: vec![None], depth: 0, nest_limit, octal };
    let mut flags = flags;
    let node = p.alt(&mut flags)?;
    if p.pos < p.chars.len() {
        return Err(p.err("unopened group"));
    }
    Ok(Parsed { node, names: p.names })
}

impl Parser {
    fn err(&self, msg: &str) -> String {
        let pattern: String = self.chars.iter().collect();
        format!("regex parse error:\n    {pattern}\nerror at offset {}: {msg}", self.pos)
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, n: usize) -> Option<char> {
        self.chars.get(self.pos + n).copied()
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn eat_str(&mut self, s: &str) -> bool {
        let n = s.chars().count();
        if self.chars.len() >= self.pos + n && self.chars[self.pos..self.pos + n].iter().copied().eq(s.chars()) {
            self.pos += n;
            true
        } else {
            false
        }
    }

    fn nest(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > self.nest_limit { Err(self.err("exceeds the nest limit")) } else { Ok(()) }
    }

    /// Skips whitespace and `#` comments in `x` mode.
    fn skip_space(&mut self, flags: &Flags) {
        if !flags.x {
            return;
        }
        while let Some(c) = self.peek() {
            if c.is_whitespace() {
                self.pos += 1;
            } else if c == '#' {
                while let Some(c) = self.peek() {
                    self.pos += 1;
                    if c == '\n' {
                        break;
                    }
                }
            } else {
                break;
            }
        }
    }

    fn alt(&mut self, flags: &mut Flags) -> Result<Node, String> {
        let mut branches = vec![self.concat(flags)?];
        while self.eat('|') {
            branches.push(self.concat(flags)?);
        }
        Ok(if branches.len() == 1 { branches.pop().unwrap_or(Node::Empty) } else { Node::Alt(branches) })
    }

    fn concat(&mut self, flags: &mut Flags) -> Result<Node, String> {
        let mut items: Vec<Node> = Vec::new();
        loop {
            self.skip_space(flags);
            let Some(c) = self.peek() else { break };
            match c {
                '|' | ')' => break,
                '*' | '+' | '?' => {
                    self.pos += 1;
                    let (min, max) = match c {
                        '*' => (0, None),
                        '+' => (1, None),
                        _ => (0, Some(1)),
                    };
                    self.repeat(&mut items, min, max, flags)?;
                }
                '{' => {
                    let save = self.pos;
                    match self.counted() {
                        Some((min, max)) => self.repeat(&mut items, min, max, flags)?,
                        None => {
                            // Not a valid repetition: a literal brace, as many patterns in the wild expect.
                            self.pos = save + 1;
                            items.push(literal('{', flags));
                        }
                    }
                }
                '(' => {
                    self.pos += 1;
                    if let Some(node) = self.group(flags)? {
                        items.push(node);
                    }
                }
                '[' => {
                    self.pos += 1;
                    self.nest()?;
                    let cls = self.class(flags)?;
                    self.depth -= 1;
                    items.push(Node::Class(cls));
                }
                '.' => {
                    self.pos += 1;
                    items.push(Node::Class(dot(flags)));
                }
                '^' => {
                    self.pos += 1;
                    items.push(Node::Look(if flags.m { Look::StartLine } else { Look::StartText }));
                }
                '$' => {
                    self.pos += 1;
                    items.push(Node::Look(if flags.m { Look::EndLine } else { Look::EndText }));
                }
                '\\' => {
                    self.pos += 1;
                    let node = self.escape(flags)?;
                    items.push(node);
                }
                _ => {
                    self.pos += 1;
                    items.push(literal(c, flags));
                }
            }
        }
        Ok(match items.len() {
            0 => Node::Empty,
            1 => items.pop().unwrap_or(Node::Empty),
            _ => Node::Concat(items),
        })
    }

    /// Parses `{n}`, `{n,}` or `{n,m}` after the cursor; `None` leaves it for the caller to treat as literal.
    fn counted(&mut self) -> Option<(u32, Option<u32>)> {
        self.pos += 1;
        let num = |p: &mut Parser| -> Option<u32> {
            while p.peek().is_some_and(char::is_whitespace) {
                p.pos += 1;
            }
            let start = p.pos;
            while p.peek().is_some_and(|c| c.is_ascii_digit()) {
                p.pos += 1;
            }
            let s: String = p.chars[start..p.pos].iter().collect();
            while p.peek().is_some_and(char::is_whitespace) {
                p.pos += 1;
            }
            s.parse().ok()
        };
        let min = num(self)?;
        let max = if self.eat(',') {
            if self.peek().is_some_and(|c| c.is_whitespace() || c == '}') {
                while self.peek().is_some_and(char::is_whitespace) {
                    self.pos += 1;
                }
                None
            } else {
                Some(num(self)?)
            }
        } else {
            Some(min)
        };
        if !self.eat('}') {
            return None;
        }
        Some((min, max))
    }

    fn repeat(&mut self, items: &mut Vec<Node>, min: u32, max: Option<u32>, flags: &Flags) -> Result<(), String> {
        let lazy = self.eat('?');
        if max.is_some_and(|m| m < min) {
            return Err(self.err("invalid repetition count range, the start must be <= the end"));
        }
        let Some(node) = items.pop() else {
            return Err(self.err("repetition operator missing expression"));
        };
        if matches!(node, Node::Look(_)) {
            // Repeating an assertion is allowed but pointless; keep it as is.
            items.push(node);
            return Ok(());
        }
        items.push(Node::Repeat { node: Box::new(node), min, max, greedy: lazy == flags.swap });
        Ok(())
    }

    /// Parses after `(`; returns `None` for a bare flag group like `(?i)`.
    fn group(&mut self, flags: &mut Flags) -> Result<Option<Node>, String> {
        self.nest()?;
        let mut name = None;
        let mut capture = true;
        let mut inner_flags = *flags;
        if self.eat('?') {
            if self.eat_str("P<")
                || (self.peek() == Some('<') && !matches!(self.peek_at(1), Some('=' | '!')) && self.eat('<'))
            {
                let start = self.pos;
                while self.peek().is_some_and(|c| c != '>') {
                    self.pos += 1;
                }
                let n: String = self.chars[start..self.pos].iter().collect();
                if !self.eat('>') {
                    return Err(self.err("unclosed capture group name"));
                }
                let valid = n.chars().next().is_some_and(|c| c == '_' || c.is_alphabetic())
                    && n.chars().all(|c| c == '_' || c == '.' || c == '[' || c == ']' || c.is_alphanumeric());
                if !valid {
                    return Err(self.err("invalid capture group character"));
                }
                if self.names.iter().any(|x| x.as_deref() == Some(n.as_str())) {
                    return Err(self.err("duplicate capture group name"));
                }
                name = Some(n);
            } else if matches!(self.peek(), Some('=' | '!')) || self.eat_str("<=") || self.eat_str("<!") {
                return Err(self.err("look-around, including look-ahead and look-behind, is not supported"));
            } else if self.peek() == Some('P') {
                return Err(self.err("backreferences are not supported"));
            } else {
                let mut on = true;
                let mut any = false;
                loop {
                    let Some(c) = self.peek() else { return Err(self.err("unclosed group")) };
                    self.pos += 1;
                    match c {
                        '-' if on => on = false,
                        'i' => inner_flags.i = on,
                        'm' => inner_flags.m = on,
                        's' => inner_flags.s = on,
                        'U' => inner_flags.swap = on,
                        'x' => inner_flags.x = on,
                        'u' => inner_flags.u = on,
                        'R' => inner_flags.crlf = on,
                        ':' => {
                            capture = false;
                            break;
                        }
                        ')' => {
                            if !any && on {
                                return Err(self.err("empty flag group"));
                            }
                            *flags = inner_flags;
                            self.depth -= 1;
                            return Ok(None);
                        }
                        _ => return Err(self.err("unrecognized flag")),
                    }
                    any = true;
                }
            }
        }
        let index = if capture {
            self.names.push(name);
            Some(self.names.len() - 1)
        } else {
            None
        };
        let inner = self.alt(&mut inner_flags)?;
        if !self.eat(')') {
            return Err(self.err("unclosed group"));
        }
        self.depth -= 1;
        Ok(Some(match index {
            Some(i) => Node::Group(i, Box::new(inner)),
            None => inner,
        }))
    }

    fn hex(&mut self, digits: usize) -> Result<char, String> {
        let s: String = if self.eat('{') {
            let start = self.pos;
            while self.peek().is_some_and(|c| c != '}') {
                self.pos += 1;
            }
            let s = self.chars[start..self.pos].iter().collect();
            if !self.eat('}') {
                return Err(self.err("unclosed hexadecimal literal"));
            }
            s
        } else {
            if self.pos + digits > self.chars.len() {
                return Err(self.err("incomplete hexadecimal literal"));
            }
            let s = self.chars[self.pos..self.pos + digits].iter().collect();
            self.pos += digits;
            s
        };
        u32::from_str_radix(s.trim(), 16)
            .ok()
            .and_then(char::from_u32)
            .ok_or_else(|| self.err("invalid hexadecimal literal"))
    }

    /// Escapes that stand for one character; `None` if `c` is not one.
    fn char_escape(&mut self, c: char) -> Result<Option<char>, String> {
        Ok(Some(match c {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            'f' => '\x0c',
            'v' => '\x0b',
            'a' => '\x07',
            'x' => self.hex(2)?,
            'u' => self.hex(4)?,
            'U' => self.hex(8)?,
            '0'..='7' if self.octal => {
                let mut v = c as u32 - '0' as u32;
                for _ in 0..2 {
                    match self.peek() {
                        Some(d @ '0'..='7') => {
                            v = v * 8 + (d as u32 - '0' as u32);
                            self.pos += 1;
                        }
                        _ => break,
                    }
                }
                char::from_u32(v).unwrap_or('\0')
            }
            c if !c.is_alphanumeric() && c != '<' && c != '>' => c,
            _ => return Ok(None),
        }))
    }

    /// Escapes that stand for a class (`\d`, `\pL`, ...).
    fn class_escape(&mut self, c: char, flags: &Flags) -> Result<Option<Class>, String> {
        let u = flags.u;
        Ok(Some(match c {
            'd' => class::perl_digit(u),
            'D' => class::perl_digit(u).negate(),
            'w' => class::perl_word(u),
            'W' => class::perl_word(u).negate(),
            's' => class::perl_space(u),
            'S' => class::perl_space(u).negate(),
            'p' | 'P' => {
                let name: String = if self.eat('{') {
                    let start = self.pos;
                    while self.peek().is_some_and(|c| c != '}') {
                        self.pos += 1;
                    }
                    let n = self.chars[start..self.pos].iter().collect();
                    if !self.eat('}') {
                        return Err(self.err("unclosed Unicode class"));
                    }
                    n
                } else {
                    match self.peek() {
                        Some(c) => {
                            self.pos += 1;
                            c.to_string()
                        }
                        None => return Err(self.err("incomplete Unicode class")),
                    }
                };
                let (neg, name) = match name.strip_prefix('^') {
                    Some(rest) => (true, rest.to_string()),
                    None => (false, name),
                };
                let Some(mut cls) = class::unicode(&name) else {
                    return Err(self.err("Unicode property not found"));
                };
                if flags.i {
                    cls = cls.case_fold();
                }
                if neg != (c == 'P') { cls.negate() } else { cls }
            }
            _ => return Ok(None),
        }))
    }

    fn escape(&mut self, flags: &Flags) -> Result<Node, String> {
        let Some(c) = self.peek() else { return Err(self.err("incomplete escape sequence")) };
        self.pos += 1;
        let u = flags.u;
        let look = match c {
            'A' => Some(Look::StartText),
            'z' => Some(Look::EndText),
            'b' => {
                if self.eat_str("{start}") {
                    Some(Look::WordStart(u))
                } else if self.eat_str("{end}") {
                    Some(Look::WordEnd(u))
                } else {
                    Some(Look::Word(u))
                }
            }
            'B' => Some(Look::NotWord(u)),
            '<' => Some(Look::WordStart(u)),
            '>' => Some(Look::WordEnd(u)),
            _ => None,
        };
        if let Some(l) = look {
            return Ok(Node::Look(l));
        }
        if let Some(cls) = self.class_escape(c, flags)? {
            return Ok(Node::Class(cls));
        }
        if c.is_ascii_digit() && !self.octal {
            return Err(self.err("backreferences are not supported"));
        }
        match self.char_escape(c)? {
            Some(ch) => Ok(literal(ch, flags)),
            None => Err(self.err("unrecognized escape sequence")),
        }
    }

    /// One class member: `Ok(char)` can be a range end, `Err(Class)` is an escape like `\d`.
    fn class_atom(&mut self, flags: &Flags) -> Result<Result<char, Class>, String> {
        let Some(c) = self.peek() else { return Err(self.err("unclosed character class")) };
        self.pos += 1;
        if c != '\\' {
            return Ok(Ok(c));
        }
        let Some(e) = self.peek() else { return Err(self.err("incomplete escape sequence")) };
        self.pos += 1;
        if let Some(cls) = self.class_escape(e, flags)? {
            return Ok(Err(cls));
        }
        match self.char_escape(e)? {
            Some(ch) => Ok(Ok(ch)),
            None => Err(self.err("unrecognized escape sequence in class")),
        }
    }

    /// Parses after `[` up to and including the closing `]`.
    fn class(&mut self, flags: &Flags) -> Result<Class, String> {
        let negated = self.eat('^');
        let mut items: Vec<Class> = Vec::new();
        let mut acc: Option<(char, Class)> = None;
        let mut first = true;
        loop {
            self.skip_space(flags);
            let Some(c) = self.peek() else { return Err(self.err("unclosed character class")) };
            if c == ']' && !first {
                self.pos += 1;
                break;
            }
            let op = ["&&", "--", "~~"].into_iter().find(|op| !first && self.eat_str(op));
            if let Some(op) = op {
                let cur = Class::union(std::mem::take(&mut items));
                acc = Some(match acc {
                    Some((prev, lhs)) => (op.chars().next().unwrap_or('&'), combine(prev, lhs, cur)),
                    None => (op.chars().next().unwrap_or('&'), cur),
                });
                continue;
            }
            first = false;
            if c == '[' {
                if self.peek_at(1) == Some(':') {
                    let save = self.pos;
                    self.pos += 2;
                    let neg = self.eat('^');
                    let start = self.pos;
                    while self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
                        self.pos += 1;
                    }
                    let name: String = self.chars[start..self.pos].iter().collect();
                    if self.eat_str(":]") {
                        let Some(cls) = class::posix(&name) else { return Err(self.err("invalid ASCII class")) };
                        items.push(if neg { cls.negate() } else { cls });
                        continue;
                    }
                    self.pos = save;
                }
                self.pos += 1;
                self.nest()?;
                let inner = self.class(flags)?;
                self.depth -= 1;
                items.push(inner);
                continue;
            }
            match self.class_atom(flags)? {
                Err(cls) => items.push(cls),
                Ok(lo) => {
                    if self.peek() == Some('-') && !matches!(self.peek_at(1), Some(']') | Some('-') | None) {
                        self.pos += 1;
                        match self.class_atom(flags)? {
                            Ok(hi) => {
                                if hi < lo {
                                    return Err(self.err("invalid character class range, the start must be <= the end"));
                                }
                                items.push(Class::ranges(vec![(lo, hi)]));
                            }
                            Err(_) => return Err(self.err("invalid range boundary, must be a literal")),
                        }
                    } else {
                        items.push(Class::single(lo));
                    }
                }
            }
        }
        let cur = Class::union(items);
        let mut cls = match acc {
            Some((op, lhs)) => combine(op, lhs, cur),
            None => cur,
        };
        if flags.i {
            cls = cls.case_fold();
        }
        Ok(if negated { cls.negate() } else { cls })
    }
}

fn combine(op: char, a: Class, b: Class) -> Class {
    match op {
        '&' => Class::And(Box::new(a), Box::new(b)),
        '-' => Class::Minus(Box::new(a), Box::new(b)),
        _ => Class::Xor(Box::new(a), Box::new(b)),
    }
}

fn literal(c: char, flags: &Flags) -> Node {
    if flags.i {
        let vars = class::case_variants(c);
        if !vars.is_empty() {
            let mut r = vec![(c, c)];
            r.extend(vars.into_iter().map(|v| (v, v)));
            return Node::Class(Class::ranges(r));
        }
    }
    Node::Char(c)
}

fn dot(flags: &Flags) -> Class {
    if flags.s {
        Class::ranges(vec![('\0', char::MAX)])
    } else if flags.crlf {
        Class::ranges(vec![('\0', '\t'), ('\x0b', '\x0c'), ('\x0e', char::MAX)])
    } else {
        Class::ranges(vec![('\0', '\t'), ('\x0b', char::MAX)])
    }
}

/// Whether every capture group in `node` takes part in every match.
pub(crate) fn always_participates(node: &Node) -> bool {
    fn has_group(node: &Node) -> bool {
        match node {
            Node::Group(..) => true,
            Node::Concat(v) | Node::Alt(v) => v.iter().any(has_group),
            Node::Repeat { node, .. } => has_group(node),
            _ => false,
        }
    }
    match node {
        Node::Group(_, inner) => always_participates(inner),
        Node::Concat(items) => items.iter().all(always_participates),
        Node::Alt(branches) => !branches.iter().any(has_group),
        Node::Repeat { node, min, .. } => {
            if *min == 0 {
                !has_group(node)
            } else {
                always_participates(node)
            }
        }
        _ => true,
    }
}
