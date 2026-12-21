//! What the grammar crates build on: a configurable lexer (comments, every kind of string, Rust lifetimes, Go raw
//! strings, JavaScript templates, regexes and JSX), bracket matching, a node builder, and an engine that walks
//! token blocks, asks the language for declarations and turns postfix chains (`a.b::c(...)`) into call nodes.

#[doc(hidden)]
pub struct NodeData {
    pub kind: &'static str,
    pub start: usize,
    pub end: usize,
    pub children: Vec<usize>,
    pub fields: Vec<(&'static str, usize)>,
    pub parent: Option<usize>,
}

/// A finished tree: nodes (root first) and whether the source had errors.
pub struct Built {
    pub nodes: Vec<NodeData>,
    pub error: bool,
}

pub(crate) fn line_starts(src: &str) -> Vec<usize> {
    let mut v = vec![0];
    for (i, b) in src.bytes().enumerate() {
        if b == b'\n' {
            v.push(i + 1);
        }
    }
    v
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokKind {
    Ident,
    Punct,
    Str,
    Num,
    Open,
    Close,
}

#[derive(Debug, Clone, Copy)]
pub struct Token {
    pub kind: TokKind,
    pub start: usize,
    pub end: usize,
    /// The first token on its line.
    pub line_start: bool,
}

/// Which lexical features a language has.
#[derive(Debug, Clone, Copy, Default)]
pub struct LexOptions {
    pub hash_comments: bool,
    pub slash_comments: bool,
    pub nested_block_comments: bool,
    /// `'x'` is a character (C family, Go, Java) rather than a string (JavaScript, Python).
    pub char_literals: bool,
    /// Rust: `r#"..."#`, `b"..."`, and `'a` lifetimes.
    pub rust: bool,
    /// Go: backtick raw strings.
    pub backtick_raw: bool,
    /// JavaScript: template literals with `${}` and regex literals.
    pub javascript: bool,
    pub jsx: bool,
    /// Python: triple-quoted strings and string prefixes.
    pub python: bool,
    /// C: preprocessor lines starting with `#` are skipped.
    pub preprocessor: bool,
}

pub struct Lexed {
    pub tokens: Vec<Token>,
    /// For each Open/Close token, the index of its partner.
    pub pairs: Vec<usize>,
    pub error: bool,
}

struct Lexer<'a> {
    b: &'a [u8],
    o: LexOptions,
    pos: usize,
    tokens: Vec<Token>,
    error: bool,
    last_line: usize,
    line: usize,
}

const MULTI: [&str; 6] = ["::", "->", "=>", "?.", "...", ":="];

impl<'a> Lexer<'a> {
    fn push(&mut self, kind: TokKind, start: usize, end: usize) {
        let line_start = self.tokens.is_empty() || self.line != self.last_line;
        self.last_line = self.line;
        self.tokens.push(Token { kind, start, end, line_start });
    }

    fn advance_to(&mut self, end: usize) {
        let end = end.min(self.b.len());
        self.line += self.b[self.pos..end].iter().filter(|&&c| c == b'\n').count();
        self.pos = end;
    }

    fn peek(&self, k: usize) -> u8 {
        self.b.get(self.pos + k).copied().unwrap_or(0)
    }

    /// Whether a `/` here starts a regex: after an operator, an opening bracket, a keyword, or at the start.
    fn regex_allowed(&self) -> bool {
        match self.tokens.last() {
            None => true,
            Some(t) => match t.kind {
                TokKind::Ident => matches!(
                    &self.b[t.start..t.end],
                    b"return"
                        | b"typeof"
                        | b"instanceof"
                        | b"in"
                        | b"of"
                        | b"new"
                        | b"delete"
                        | b"void"
                        | b"throw"
                        | b"case"
                        | b"do"
                        | b"else"
                        | b"yield"
                        | b"await"
                ),
                TokKind::Str | TokKind::Num | TokKind::Close => false,
                TokKind::Open | TokKind::Punct => true,
            },
        }
    }

    /// Whether a `<` here opens a JSX element.
    fn jsx_allowed(&self) -> bool {
        let next = self.peek(1);
        if !(next.is_ascii_alphabetic() || next == b'>') {
            return false;
        }
        match self.tokens.last() {
            None => true,
            Some(t) => match t.kind {
                TokKind::Ident => matches!(&self.b[t.start..t.end], b"return" | b"yield" | b"await" | b"default"),
                TokKind::Open => true,
                TokKind::Punct => matches!(
                    &self.b[t.start..t.end],
                    b"=" | b"=>" | b"," | b":" | b"?" | b"&&" | b"||" | b"&" | b"|" | b"!" | b";"
                ),
                _ => false,
            },
        }
    }

    fn string(&mut self, quote: u8, start: usize) {
        // pos is just after the opening quote.
        loop {
            match self.peek(0) {
                0 if self.pos >= self.b.len() => {
                    // Unterminated on this line.
                    self.error = true;
                    break;
                }
                b'\\' => self.advance_to(self.pos + 2),
                b'\n' if quote != b'`' => {
                    self.error = true;
                    break;
                }
                c if c == quote => {
                    self.advance_to(self.pos + 1);
                    break;
                }
                _ => self.advance_to(self.pos + 1),
            }
        }
        self.push(TokKind::Str, start, self.pos);
    }

    fn template(&mut self, start: usize) {
        // pos is just after the backtick; `${ ... }` parts are lexed as code.
        loop {
            match self.peek(0) {
                0 if self.pos >= self.b.len() => {
                    self.error = true;
                    self.push(TokKind::Str, start, self.pos);
                    return;
                }
                b'\\' => self.advance_to(self.pos + 2),
                b'`' => {
                    self.advance_to(self.pos + 1);
                    self.push(TokKind::Str, start, self.pos);
                    return;
                }
                b'$' if self.peek(1) == b'{' => {
                    self.push(TokKind::Str, start, self.pos);
                    let open = self.pos + 1;
                    self.advance_to(self.pos + 2);
                    self.push(TokKind::Open, open, open + 1);
                    self.code_until_close();
                    return self.template(self.pos);
                }
                _ => self.advance_to(self.pos + 1),
            }
        }
    }

    /// Lexes code until the `}` that closes the current brace (used inside templates and JSX).
    fn code_until_close(&mut self) {
        // pos is at '<'. Tags are skipped; attribute values in braces and children in braces are code.
        let mut depth = 0usize;
        while self.pos < self.b.len() {
            let c = self.peek(0);
            if c == b'}' && depth == 0 {
                self.push(TokKind::Close, self.pos, self.pos + 1);
                self.advance_to(self.pos + 1);
                return;
            }
            if c == b'{' {
                depth += 1;
            }
            if c == b'}' {
                depth -= 1;
            }
            self.one();
        }
        self.error = true;
    }

    fn jsx(&mut self) {
        let mut depth = 0usize;
        loop {
            if self.pos >= self.b.len() {
                self.error = true;
                return;
            }
            // A tag.
            if self.peek(0) == b'<' {
                let closing = self.peek(1) == b'/';
                self.advance_to(self.pos + 1);
                let mut self_closing = false;
                while self.pos < self.b.len() {
                    // Children: text, or code in braces.
                    match self.peek(0) {
                        b'>' => {
                            self.advance_to(self.pos + 1);
                            break;
                        }
                        b'/' if self.peek(1) == b'>' => {
                            self_closing = true;
                            self.advance_to(self.pos + 2);
                            break;
                        }
                        b'{' => {
                            self.push(TokKind::Open, self.pos, self.pos + 1);
                            self.advance_to(self.pos + 1);
                            self.code_until_close();
                        }
                        q @ (b'"' | b'\'') => {
                            let s = self.pos;
                            self.advance_to(self.pos + 1);
                            while self.pos < self.b.len() && self.peek(0) != q {
                                self.advance_to(self.pos + 1);
                            }
                            self.advance_to(self.pos + 1);
                            let _ = s;
                        }
                        _ => self.advance_to(self.pos + 1),
                    }
                }
                if closing {
                    depth = depth.saturating_sub(1);
                } else if !self_closing {
                    depth += 1;
                }
                if depth == 0 {
                    return;
                }
                continue;
            }
            match self.peek(0) {
                b'{' => {
                    self.push(TokKind::Open, self.pos, self.pos + 1);
                    self.advance_to(self.pos + 1);
                    self.code_until_close();
                }
                _ => self.advance_to(self.pos + 1),
            }
        }
    }

    /// Lexes one token (or skips whitespace/comments).
    fn one(&mut self) {
        let c = self.peek(0);
        let start = self.pos;
        let o = self.o;
        if c.is_ascii_whitespace() {
            self.advance_to(self.pos + 1);
            return;
        }
        if o.slash_comments && c == b'/' && self.peek(1) == b'/' || o.hash_comments && c == b'#' {
            // A directive runs to the end of the line, with backslash continuations.
            while self.pos < self.b.len() && self.peek(0) != b'\n' {
                self.advance_to(self.pos + 1);
            }
            return;
        }
        if o.slash_comments && c == b'/' && self.peek(1) == b'*' {
            let mut depth = 1;
            self.advance_to(self.pos + 2);
            while self.pos < self.b.len() && depth > 0 {
                if self.peek(0) == b'*' && self.peek(1) == b'/' {
                    depth -= 1;
                    self.advance_to(self.pos + 2);
                } else if o.nested_block_comments && self.peek(0) == b'/' && self.peek(1) == b'*' {
                    depth += 1;
                    self.advance_to(self.pos + 2);
                } else {
                    self.advance_to(self.pos + 1);
                }
            }
            if depth > 0 {
                self.error = true;
            }
            return;
        }
        if o.preprocessor && c == b'#' && self.tokens.last().is_none_or(|_| self.line != self.last_line) {
            while self.pos < self.b.len() {
                let ch = self.peek(0);
                if ch == b'\\' && self.peek(1) == b'\n' {
                    self.advance_to(self.pos + 2);
                    continue;
                }
                if ch == b'\n' {
                    break;
                }
                self.advance_to(self.pos + 1);
            }
            return;
        }
        if c.is_ascii_alphabetic() || c == b'_' || c == b'$' && o.javascript || c >= 0x80 {
            // Rust raw and byte strings, Python prefixed strings.
            if o.rust && (c == b'r' || c == b'b') {
                let mut k = 1;
                if c == b'b' && self.peek(1) == b'r' {
                    k = 2;
                }
                let hashes = (0..).take_while(|&h| self.peek(k + h) == b'#').count();
                if self.peek(k + hashes) == b'"' && (c == b'r' || k == 2 || hashes == 0) {
                    if c == b'b' && k == 1 && hashes == 0 {
                        self.advance_to(self.pos + 2);
                        return self.string(b'"', start);
                    }
                    self.advance_to(self.pos + k + hashes + 1);
                    let closing: Vec<u8> = std::iter::once(b'"').chain(std::iter::repeat_n(b'#', hashes)).collect();
                    match self.b[self.pos..].windows(closing.len()).position(|w| w == closing.as_slice()) {
                        Some(p) => self.advance_to(self.pos + p + closing.len()),
                        None => {
                            self.error = true;
                            self.advance_to(self.b.len());
                        }
                    }
                    self.push(TokKind::Str, start, self.pos);
                    return;
                }
                if c == b'b' && self.peek(1) == b'\'' {
                    self.advance_to(self.pos + 2);
                    return self.string(b'\'', start);
                }
            }
            if o.python {
                let prefix = (0..3)
                    .take_while(|&k| matches!(self.peek(k).to_ascii_lowercase(), b'r' | b'b' | b'u' | b'f'))
                    .count();
                if prefix > 0 && matches!(self.peek(prefix), b'"' | b'\'') {
                    self.advance_to(self.pos + prefix);
                    return self.python_string(start);
                }
            }
            while self.pos < self.b.len()
                && (self.peek(0).is_ascii_alphanumeric()
                    || self.peek(0) == b'_'
                    || self.peek(0) == b'$' && o.javascript
                    || self.peek(0) >= 0x80)
            {
                self.advance_to(self.pos + 1);
            }
            self.push(TokKind::Ident, start, self.pos);
            return;
        }
        if c.is_ascii_digit() || c == b'.' && self.peek(1).is_ascii_digit() {
            while self.pos < self.b.len()
                && (self.peek(0).is_ascii_alphanumeric()
                    || self.peek(0) == b'_'
                    || self.peek(0) == b'.' && self.peek(1).is_ascii_digit())
            {
                self.advance_to(self.pos + 1);
            }
            self.push(TokKind::Num, start, self.pos);
            return;
        }
        match c {
            b'"' if o.python => self.python_string(start),
            b'\'' if o.python => self.python_string(start),
            b'"' => {
                self.advance_to(self.pos + 1);
                self.string(b'"', start)
            }
            b'\'' if o.rust => {
                // A character literal, or a lifetime / loop label.
                let is_char = self.peek(1) == b'\\'
                    || self.peek(2) == b'\''
                    || (self.peek(1) >= 0x80 && self.b[self.pos + 1..].iter().take(5).any(|&b| b == b'\''));
                if is_char {
                    self.advance_to(self.pos + 1);
                    self.string(b'\'', start)
                } else {
                    self.advance_to(self.pos + 1);
                    while self.pos < self.b.len() && (self.peek(0).is_ascii_alphanumeric() || self.peek(0) == b'_') {
                        self.advance_to(self.pos + 1);
                    }
                    self.push(TokKind::Ident, start, self.pos);
                }
            }
            b'\'' => {
                self.advance_to(self.pos + 1);
                self.string(b'\'', start)
            }
            b'`' if o.backtick_raw => {
                self.advance_to(self.pos + 1);
                match self.b[self.pos..].iter().position(|&b| b == b'`') {
                    Some(p) => self.advance_to(self.pos + p + 1),
                    None => {
                        self.error = true;
                        self.advance_to(self.b.len());
                    }
                }
                self.push(TokKind::Str, start, self.pos);
            }
            b'`' if o.javascript => {
                self.advance_to(self.pos + 1);
                self.template(start)
            }
            b'/' if o.javascript && self.regex_allowed() => {
                self.advance_to(self.pos + 1);
                let mut class = false;
                loop {
                    match self.peek(0) {
                        b'\n' | 0 => {
                            self.error = true;
                            break;
                        }
                        b'\\' => self.advance_to(self.pos + 2),
                        b'[' => {
                            class = true;
                            self.advance_to(self.pos + 1);
                        }
                        b']' => {
                            class = false;
                            self.advance_to(self.pos + 1);
                        }
                        b'/' if !class => {
                            self.advance_to(self.pos + 1);
                            break;
                        }
                        _ => self.advance_to(self.pos + 1),
                    }
                }
                while self.peek(0).is_ascii_alphabetic() {
                    self.advance_to(self.pos + 1);
                }
                self.push(TokKind::Str, start, self.pos);
            }
            b'<' if o.jsx && self.jsx_allowed() => self.jsx(),
            b'(' | b'[' | b'{' => {
                self.advance_to(self.pos + 1);
                self.push(TokKind::Open, start, self.pos);
            }
            b')' | b']' | b'}' => {
                self.advance_to(self.pos + 1);
                self.push(TokKind::Close, start, self.pos);
            }
            _ => {
                let rest = &self.b[self.pos..];
                let len = MULTI.iter().find(|m| rest.starts_with(m.as_bytes())).map_or(1, |m| m.len());
                // `?.` before a digit is a conditional, not optional chaining.
                let len = if len == 2 && rest.starts_with(b"?.") && rest.get(2).is_some_and(|d| d.is_ascii_digit()) {
                    1
                } else {
                    len
                };
                let len = if c >= 0x80 { 1 } else { len };
                self.advance_to(self.pos + len);
                self.push(TokKind::Punct, start, self.pos);
            }
        }
    }

    fn python_string(&mut self, start: usize) {
        let q = self.peek(0);
        if self.peek(1) == q && self.peek(2) == q {
            self.advance_to(self.pos + 3);
            loop {
                if self.pos >= self.b.len() {
                    self.error = true;
                    break;
                }
                if self.peek(0) == b'\\' {
                    self.advance_to(self.pos + 2);
                    continue;
                }
                if self.peek(0) == q && self.peek(1) == q && self.peek(2) == q {
                    self.advance_to(self.pos + 3);
                    break;
                }
                self.advance_to(self.pos + 1);
            }
            self.push(TokKind::Str, start, self.pos);
        } else {
            self.advance_to(self.pos + 1);
            self.string(q, start);
        }
    }
}

pub fn lex(src: &str, options: LexOptions) -> Lexed {
    let mut lx = Lexer {
        b: src.as_bytes(),
        o: options,
        pos: 0,
        tokens: Vec::new(),
        error: false,
        last_line: usize::MAX,
        line: 0,
    };
    while lx.pos < lx.b.len() {
        lx.one();
    }
    let mut pairs = vec![usize::MAX; lx.tokens.len()];
    let mut stack: Vec<usize> = Vec::new();
    let mut error = lx.error;
    for (i, t) in lx.tokens.iter().enumerate() {
        match t.kind {
            TokKind::Open => stack.push(i),
            TokKind::Close => match stack.pop() {
                Some(o) => {
                    pairs[o] = i;
                    pairs[i] = o;
                }
                None => error = true,
            },
            _ => {}
        }
    }
    // Unclosed groups run to the end.
    for o in stack {
        pairs[o] = lx.tokens.len();
        error = true;
    }
    Lexed { tokens: lx.tokens, pairs, error }
}

/// How a language spells member access, paths and calls in its syntax tree.
pub struct Style {
    pub member_ops: &'static [&'static str],
    pub member_kind: &'static str,
    pub member_object: &'static str,
    pub member_name: &'static str,
    pub member_name_kind: &'static str,
    /// `::` paths: (kind, scope field, name field, scope kind).
    pub path: Option<(&'static str, &'static str, &'static str, &'static str)>,
    pub call_kind: &'static str,
    pub call_function: &'static str,
    /// Java: calls are `method_invocation { object, name }`.
    pub java_calls: bool,
    /// `new X(...)`: (kind, field). Java uses `object_creation_expression` with `type`.
    pub new_expr: Option<(&'static str, &'static str)>,
    /// Words that are expressions of their own kind (`self`, `this`).
    pub self_words: &'static [&'static str],
    pub keywords: &'static [&'static str],
    /// C family: `Type name(...)` is a declaration, not a call.
    pub type_name_suppresses_call: bool,
    /// Rust: `name!(...)` is a macro; its tokens are not parsed.
    pub macros: bool,
    /// Rust: `name::<T>(...)` turbofish calls, as `generic_function`.
    pub turbofish: bool,
}

/// Grammar-specific recognition of declarations.
pub trait Lang {
    /// When tokens at `i` start a declaration, builds it under `parent` and returns the index after it.
    fn declaration(&self, e: &mut Engine<'_>, i: usize, hi: usize, parent: usize, ctx: Ctx) -> Option<usize>;
}

/// Where a block sits, for declarations that only exist in some places (methods in class bodies).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ctx {
    Top,
    Body,
    ClassBody,
    InterfaceBody,
}

pub struct Engine<'a> {
    pub src: &'a str,
    pub toks: Vec<Token>,
    pub pairs: Vec<usize>,
    pub nodes: Vec<NodeData>,
    pub error: bool,
    pub style: &'a Style,
}

impl<'a> Engine<'a> {
    pub fn new(src: &'a str, options: LexOptions, style: &'a Style, root_kind: &'static str) -> Engine<'a> {
        let lexed = lex(src, options);
        let mut e =
            Engine { src, toks: lexed.tokens, pairs: lexed.pairs, nodes: Vec::new(), error: lexed.error, style };
        e.node(root_kind, 0, src.len());
        e
    }

    pub fn finish(mut self) -> Built {
        for n in &mut self.nodes {
            n.children.sort_unstable();
        }
        // Children were added in id order, not always position order; sort by start byte.
        let starts: Vec<usize> = self.nodes.iter().map(|n| n.start).collect();
        for n in &mut self.nodes {
            n.children.sort_by_key(|&c| (starts[c], c));
        }
        Built { nodes: self.nodes, error: self.error }
    }

    pub fn text(&self, i: usize) -> &'a str {
        let t = self.toks[i];
        &self.src[t.start..t.end]
    }

    pub fn is(&self, i: usize, s: &str) -> bool {
        i < self.toks.len() && self.text(i) == s
    }

    pub fn kind(&self, i: usize) -> Option<TokKind> {
        self.toks.get(i).map(|t| t.kind)
    }

    pub fn is_ident(&self, i: usize) -> bool {
        self.kind(i) == Some(TokKind::Ident)
    }

    pub fn is_keyword(&self, i: usize) -> bool {
        self.style.keywords.contains(&self.text(i))
    }

    pub fn is_open(&self, i: usize, c: char) -> bool {
        self.kind(i) == Some(TokKind::Open) && self.text(i).starts_with(c)
    }

    /// The partner of an Open token (or the end when unclosed).
    pub fn close_of(&self, i: usize) -> usize {
        self.pairs[i].min(self.toks.len())
    }

    /// The byte where token `i` ends (or the source end).
    pub fn end_of(&self, i: usize) -> usize {
        self.toks.get(i).map_or(self.src.len(), |t| t.end)
    }

    pub fn start_of(&self, i: usize) -> usize {
        self.toks.get(i).map_or(self.src.len(), |t| t.start)
    }

    pub fn node(&mut self, kind: &'static str, start: usize, end: usize) -> usize {
        self.nodes.push(NodeData { kind, start, end, children: Vec::new(), fields: Vec::new(), parent: None });
        self.nodes.len() - 1
    }

    pub fn attach(&mut self, parent: usize, child: usize, field: Option<&'static str>) {
        if self.nodes[child].parent.is_some() {
            return;
        }
        self.nodes[child].parent = Some(parent);
        self.nodes[parent].children.push(child);
        if let Some(f) = field {
            self.nodes[parent].fields.push((f, child));
        }
    }

    /// A node for one token, attached under `parent` with `field` (`usize::MAX` leaves it detached for now).
    pub fn leaf(&mut self, kind: &'static str, i: usize, parent: usize, field: Option<&'static str>) -> usize {
        let (s, e) = (self.start_of(i), self.end_of(i));
        let n = self.node(kind, s, e);
        if parent != usize::MAX {
            self.attach(parent, n, field);
        }
        n
    }

    /// The index of the first token at depth 0 in `i..hi` matching `pred`.
    pub fn find(&self, mut i: usize, hi: usize, pred: impl Fn(&Engine<'_>, usize) -> bool) -> Option<usize> {
        while i < hi {
            if pred(self, i) {
                return Some(i);
            }
            if self.kind(i) == Some(TokKind::Open) {
                i = self.close_of(i) + 1;
            } else {
                i += 1;
            }
        }
        None
    }

    /// Skips a `<...>` list starting at `i` (which must be `<`), counting nested angles; returns the index after it.
    pub fn skip_angles(&self, i: usize, hi: usize) -> usize {
        let mut depth = 0i32;
        let mut k = i;
        while k < hi {
            match self.text(k) {
                "<" => depth += 1,
                ">" => {
                    depth -= 1;
                    if depth == 0 {
                        return k + 1;
                    }
                }
                "->" | "=>" => {}
                ";" | "{" => return k,
                _ => {}
            }
            if self.kind(k) == Some(TokKind::Open) {
                k = self.close_of(k);
            }
            k += 1;
        }
        k
    }

    /// Walks the tokens in `lo..hi`, building declarations and calls under `parent`.
    pub fn block(&mut self, lang: &dyn Lang, lo: usize, hi: usize, parent: usize, ctx: Ctx) {
        let mut i = lo;
        let hi = hi.min(self.toks.len());
        while i < hi {
            if let Some(next) = lang.declaration(self, i, hi, parent, ctx) {
                i = next.max(i + 1);
                continue;
            }
            let t = self.toks[i];
            match t.kind {
                TokKind::Open => {
                    let j = self.close_of(i);
                    let inner = if self.text(i) == "{" { Ctx::Body } else { ctx };
                    self.block(lang, i + 1, j, parent, inner);
                    i = j + 1;
                }
                TokKind::Ident => {
                    let w = self.text(i);
                    if let Some((kind, field)) = self.style.new_expr
                        && w == "new"
                    {
                        i = self.new_expression(lang, i, hi, parent, kind, field, ctx);
                        continue;
                    }
                    if self.is_keyword(i) && !self.style.self_words.contains(&w) {
                        i += 1;
                        continue;
                    }
                    i = self.chain(lang, i, hi, parent, ctx);
                }
                _ => i += 1,
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn new_expression(
        &mut self,
        lang: &dyn Lang,
        i: usize,
        hi: usize,
        parent: usize,
        kind: &'static str,
        field: &'static str,
        ctx: Ctx,
    ) -> usize {
        let mut k = i + 1;
        if !self.is_ident(k) {
            return k;
        }
        // The constructor: a name or a dotted path, with optional type arguments.
        let mut ctor =
            self.leaf(if self.style.java_calls { "type_identifier" } else { "identifier" }, k, usize::MAX, None);
        k += 1;
        while k + 1 < hi && self.style.member_ops.contains(&self.text(k)) && self.is_ident(k + 1) {
            let name = self.leaf(
                if self.style.java_calls { "type_identifier" } else { self.style.member_name_kind },
                k + 1,
                usize::MAX,
                None,
            );
            let m = self.node(
                if self.style.java_calls { "scoped_type_identifier" } else { self.style.member_kind },
                self.nodes[ctor].start,
                self.end_of(k + 1),
            );
            self.attach(m, ctor, Some(if self.style.java_calls { "scope" } else { self.style.member_object }));
            self.attach(m, name, Some(if self.style.java_calls { "name" } else { self.style.member_name }));
            ctor = m;
            k += 2;
        }
        if self.is(k, "<") {
            let after = self.skip_angles(k, hi);
            if self.style.java_calls {
                let g = self.node("generic_type", self.nodes[ctor].start, self.end_of(after - 1));
                self.attach(g, ctor, None);
                ctor = g;
            }
            k = after;
        }
        let n = self.node(kind, self.start_of(i), self.end_of(k.saturating_sub(1)));
        self.attach(n, ctor, Some(field));
        if self.is_open(k, '(') {
            let j = self.close_of(k);
            self.nodes[n].end = self.end_of(j);
            self.block(lang, k + 1, j, parent, ctx);
            k = j + 1;
        }
        self.attach(parent, n, None);
        k
    }

    fn name_kind(&self, i: usize) -> &'static str {
        let w = self.text(i);
        self.style.self_words.iter().find(|s| **s == w).copied().unwrap_or("identifier")
    }

    /// A postfix chain from token `i`: names joined by member and path operators, calls and indexing. Returns the
    /// index after it.
    pub fn chain(&mut self, lang: &dyn Lang, i: usize, hi: usize, parent: usize, ctx: Ctx) -> usize {
        let st = self.style;
        // A name right after another plain name is a declaration (`Shop *make(...)`, `void buy();`).
        let declaration_like = st.type_name_suppresses_call && i > 0 && self.declares(i);
        if st.macros && self.is(i + 1, "!") && self.kind(i + 2) == Some(TokKind::Open) {
            return self.close_of(i + 2) + 1;
        }
        let kind = self.name_kind(i);
        let mut expr = self.leaf(kind, i, usize::MAX, None);
        let mut last_was_name = true;
        let mut k = i + 1;
        loop {
            if k >= hi {
                break;
            }
            let t = self.text(k);
            if st.member_ops.contains(&t) && self.is_ident(k + 1) {
                let name = self.leaf(st.member_name_kind, k + 1, usize::MAX, None);
                let m = self.node(
                    if st.java_calls { "field_access" } else { st.member_kind },
                    self.nodes[expr].start,
                    self.end_of(k + 1),
                );
                self.attach(m, expr, Some(if st.java_calls { "object" } else { st.member_object }));
                self.attach(m, name, Some(if st.java_calls { "field" } else { st.member_name }));
                expr = m;
                k += 2;
                last_was_name = true;
                continue;
            }
            if let Some((pkind, scope, name_field, scope_kind)) = st.path {
                if t == "::" && self.is_ident(k + 1) {
                    if self.nodes[expr].kind == "identifier" {
                        self.nodes[expr].kind = scope_kind;
                    }
                    let name = self.leaf("identifier", k + 1, usize::MAX, None);
                    let p = self.node(pkind, self.nodes[expr].start, self.end_of(k + 1));
                    self.attach(p, expr, Some(scope));
                    self.attach(p, name, Some(name_field));
                    expr = p;
                    k += 2;
                    last_was_name = true;
                    continue;
                }
                if st.turbofish && t == "::" && self.is(k + 1, "<") {
                    let after = self.skip_angles(k + 1, hi);
                    let g = self.node("generic_function", self.nodes[expr].start, self.end_of(after.saturating_sub(1)));
                    self.attach(g, expr, Some("function"));
                    expr = g;
                    k = after;
                    continue;
                }
            }
            if self.is_open(k, '(') && last_was_name && !declaration_like {
                let j = self.close_of(k);
                let call = if st.java_calls {
                    let n = self.node("method_invocation", self.nodes[expr].start, self.end_of(j));
                    if self.nodes[expr].kind == "field_access" {
                        let (object, name) = (self.field_of(expr, "object"), self.field_of(expr, "field"));
                        if let (Some(o), Some(nm)) = (object, name) {
                            self.nodes[o].parent = None;
                            self.nodes[nm].parent = None;
                            self.nodes[nm].kind = "identifier";
                            self.attach(n, o, Some("object"));
                            self.attach(n, nm, Some("name"));
                        }
                    } else {
                        self.attach(n, expr, Some("name"));
                    }
                    n
                } else {
                    let n = self.node(st.call_kind, self.nodes[expr].start, self.end_of(j));
                    self.attach(n, expr, Some(st.call_function));
                    n
                };
                self.block(lang, k + 1, j, parent, ctx);
                expr = call;
                k = j + 1;
                last_was_name = false;
                continue;
            }
            if self.is_open(k, '(') || self.is_open(k, '[') {
                let j = self.close_of(k);
                self.block(lang, k + 1, j, parent, ctx);
                k = j + 1;
                last_was_name = false;
                continue;
            }
            // Optional chaining calls `a?.()` and non-null `a!.b` keep the chain going.
            if t == "!" && !st.macros && self.style.member_ops.contains(&self.text(k + 1)) {
                k += 1;
                continue;
            }
            break;
        }
        self.attach(parent, expr, None);
        k
    }

    /// C family: whether the name at `i` is being declared (`void buy();`, `Shop *make(int)`) rather than called.
    fn declares(&self, i: usize) -> bool {
        const TYPE_WORDS: [&str; 20] = [
            "void", "int", "char", "bool", "float", "double", "long", "short", "unsigned", "signed", "auto", "const",
            "static", "inline", "virtual", "explicit", "struct", "class", "enum", "extern",
        ];
        let p = i - 1;
        if self.is_ident(p) {
            return !self.is_keyword(p) || TYPE_WORDS.contains(&self.text(p));
        }
        // `Type *name(` or `Type &name(` only at the start of a statement; elsewhere `*` multiplies.
        if matches!(self.text(p), "*" | "&" | "&&") && p > 0 && (self.is_ident(p - 1) || self.text(p - 1) == ">") {
            let before = p - 1;
            return before == 0 || self.toks[before].line_start || matches!(self.text(before - 1), ";" | "{" | "}");
        }
        false
    }

    pub fn field_of(&self, node: usize, field: &str) -> Option<usize> {
        self.nodes[node].fields.iter().find(|(f, _)| *f == field).map(|(_, c)| *c)
    }

    /// A node from token `lo` to token `last` (inclusive), attached under `parent`.
    pub fn span(
        &mut self,
        kind: &'static str,
        lo: usize,
        last: usize,
        parent: usize,
        field: Option<&'static str>,
    ) -> usize {
        let (s, e) = (self.start_of(lo), self.end_of(last));
        let n = self.node(kind, s, e.max(s));
        self.attach(parent, n, field);
        n
    }
}
