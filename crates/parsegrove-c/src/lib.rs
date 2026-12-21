//! A hand-written C grammar for Cascade's own tree-sitter; with `cpp` on it also serves C++ through
//! `own/tree-sitter-cpp`. It builds `function_definition` (its `declarator` a `function_declarator` around the
//! name, an `identifier`, `field_identifier` or `qualified_identifier`), struct/class/union/enum specifiers with a
//! `body`, `namespace_definition`, and `call_expression` nodes. `Type name(...)` is a declaration, not a call.

use tree_sitter::grammar::{Built, Ctx, Engine, Lang, LexOptions, Style, TokKind};
use tree_sitter::{Grammar, LanguageFn};

const KEYWORDS: &[&str] = &[
    "auto",
    "break",
    "case",
    "char",
    "const",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extern",
    "float",
    "for",
    "goto",
    "if",
    "inline",
    "int",
    "long",
    "register",
    "restrict",
    "return",
    "short",
    "signed",
    "sizeof",
    "static",
    "struct",
    "switch",
    "typedef",
    "union",
    "unsigned",
    "void",
    "volatile",
    "while",
    "_Bool",
    "bool",
    "true",
    "false",
    "NULL",
    "nullptr",
    "class",
    "namespace",
    "template",
    "typename",
    "public",
    "private",
    "protected",
    "virtual",
    "override",
    "final",
    "explicit",
    "friend",
    "operator",
    "new",
    "delete",
    "throw",
    "try",
    "catch",
    "using",
    "constexpr",
    "consteval",
    "constinit",
    "decltype",
    "noexcept",
    "static_assert",
    "alignof",
    "alignas",
    "co_await",
    "co_return",
    "co_yield",
    "mutable",
    "thread_local",
    "typeid",
    "static_cast",
    "dynamic_cast",
    "reinterpret_cast",
    "const_cast",
    "concept",
    "requires",
    "export",
    "this",
];

static C_STYLE: Style = Style {
    member_ops: &[".", "->"],
    member_kind: "field_expression",
    member_object: "argument",
    member_name: "field",
    member_name_kind: "field_identifier",
    path: None,
    call_kind: "call_expression",
    call_function: "function",
    java_calls: false,
    new_expr: None,
    self_words: &[],
    keywords: KEYWORDS,
    type_name_suppresses_call: true,
    macros: false,
    turbofish: false,
};

static CPP_STYLE: Style = Style {
    path: Some(("qualified_identifier", "scope", "name", "namespace_identifier")),
    self_words: &["this"],
    ..C_STYLE
};

#[doc(hidden)]
pub struct C {
    pub cpp: bool,
}

const CONTROL: [&str; 12] = [
    "if",
    "while",
    "for",
    "switch",
    "catch",
    "return",
    "sizeof",
    "alignof",
    "decltype",
    "noexcept",
    "static_assert",
    "requires",
];

impl C {
    /// The declarator name before a parameter list: `name`, `Type::name`, `~Type`, `operator==`.
    fn declarator(&self, e: &mut Engine<'_>, paren: usize, lo: usize, in_class: bool) -> Option<usize> {
        let mut name_lo = paren.checked_sub(1)?;
        // operator overloads: `operator` followed by symbols.
        if let Some(op) = (lo..paren).rev().find(|&x| e.is(x, "operator")) {
            if op + 3 >= paren {
                name_lo = op;
            }
        } else if !e.is_ident(name_lo) {
            return None;
        }
        if name_lo > lo && e.is(name_lo - 1, "~") {
            name_lo -= 1;
        }
        // The qualified path in front: A::B::name.
        let mut scope_lo = name_lo;
        while scope_lo >= lo + 2 && e.is(scope_lo - 1, "::") && e.is_ident(scope_lo - 2) {
            scope_lo -= 2;
        }
        let last = paren - 1;
        if scope_lo < name_lo {
            let q = e.node("qualified_identifier", e.start_of(scope_lo), e.end_of(last));
            let scope = e.node("namespace_identifier", e.start_of(scope_lo), e.end_of(name_lo - 2));
            let name = e.node("identifier", e.start_of(name_lo), e.end_of(last));
            e.attach(q, scope, Some("scope"));
            e.attach(q, name, Some("name"));
            return Some(q);
        }
        let kind = if in_class && self.cpp { "field_identifier" } else { "identifier" };
        Some(e.node(kind, e.start_of(name_lo), e.end_of(last)))
    }
}

impl Lang for C {
    fn declaration(&self, e: &mut Engine<'_>, i: usize, hi: usize, parent: usize, ctx: Ctx) -> Option<usize> {
        if i > 0 && !matches!(e.text(i - 1), ";" | "{" | "}" | ":") && !e.toks[i].line_start {
            return None;
        }
        if e.is(i - usize::from(i > 0), ":")
            && i > 0
            && !matches!(e.text(i.saturating_sub(2)), "public" | "private" | "protected")
        {
            return None;
        }
        let start = i;
        let mut k = i;
        if self.cpp && matches!(e.text(k), "public" | "private" | "protected") && e.is(k + 1, ":") {
            return Some(k + 2);
        }
        if self.cpp && e.is(k, "template") && e.is(k + 1, "<") {
            k = e.skip_angles(k + 1, hi);
        }
        if e.is(k, "extern") && e.kind(k + 1) == Some(TokKind::Str) && e.is_open(k + 2, '{') {
            let close = e.close_of(k + 2);
            e.block(self, k + 3, close, parent, ctx);
            return Some(close + 1);
        }
        if e.is(k, "typedef") {
            k += 1;
        }
        // namespace NAME { ... }
        if self.cpp && e.is(k, "namespace") {
            let body = e.find(k + 1, hi, |e, x| e.is_open(x, '{') || e.is(x, ";") || e.is(x, "="))?;
            if !e.is_open(body, '{') {
                return Some(body + 1);
            }
            let close = e.close_of(body);
            let n = e.span("namespace_definition", start, close.min(hi.saturating_sub(1)), parent, None);
            if body > k + 1 {
                e.span("namespace_identifier", k + 1, body - 1, n, Some("name"));
            }
            e.block(self, body + 1, close, n, Ctx::Top);
            return Some(close + 1);
        }
        // struct/class/union/enum NAME [: bases] { ... } [declarators];
        let mut s = k;
        while matches!(e.text(s), "const" | "static" | "inline" | "volatile") {
            s += 1;
        }
        if matches!(e.text(s), "struct" | "union" | "enum" | "class") && (self.cpp || !e.is(s, "class")) {
            let mut name_at = s + 1;
            if e.is(s, "enum") && matches!(e.text(name_at), "class" | "struct") {
                name_at += 1;
            }
            while e.is(name_at, "[") || e.is(name_at, "__attribute__") {
                name_at =
                    if e.kind(name_at + 1) == Some(TokKind::Open) { e.close_of(name_at + 1) + 1 } else { name_at + 1 };
            }
            let stop =
                e.find(name_at, hi, |e, x| e.is_open(x, '{') || e.is(x, ";") || e.is_open(x, '(') || e.is(x, "="));
            if let Some(b) = stop.filter(|&b| e.is_open(b, '{')) {
                let close = e.close_of(b);
                let kind = match e.text(s) {
                    "struct" => "struct_specifier",
                    "union" => "union_specifier",
                    "enum" => "enum_specifier",
                    _ => "class_specifier",
                };
                let n = e.span(kind, s, close.min(hi.saturating_sub(1)), parent, None);
                if e.is_ident(name_at) && name_at < b {
                    e.leaf("type_identifier", name_at, n, Some("name"));
                }
                let body = e.span("field_declaration_list", b, close.min(hi.saturating_sub(1)), n, Some("body"));
                let _ = body;
                e.block(self, b + 1, close, n, Ctx::ClassBody);
                // Declarators after the body run to the `;`.
                let end = e.find(close + 1, hi, |e, x| e.is(x, ";")).unwrap_or(close);
                return Some(end + 1);
            }
        }
        // A function definition: specifiers, a declarator name, parameters, qualifiers, then a body.
        let stop =
            e.find(k, hi, |e, x| e.is(x, ";") || e.is_open(x, '{') || e.is(x, "=") && !e.is(x - 1, "operator"))?;
        if !e.is_open(stop, '{') {
            return None;
        }
        let paren = e.find(k, stop, |e, x| {
            e.is_open(x, '(') && x > k && (e.is_ident(x - 1) || x >= 2 && e.is(x - 2, "operator") || e.is(x - 1, ">"))
        })?;
        if e.is_keyword(paren - 1) && !e.is(paren - 1, "operator")
            || CONTROL.contains(&e.text(paren - 1))
            || e.is(paren - 1, ">")
        {
            return None;
        }
        // Lambdas, macros used as statements and initialiser braces are not functions: the name must follow a type
        // (or be qualified, or be a constructor/destructor in a class).
        let has_type = paren - 1 > k;
        if !has_type && ctx != Ctx::ClassBody && !(paren >= 3 && e.is(paren - 2, "::")) {
            return None;
        }
        let close = e.close_of(paren);
        let body_close = e.close_of(stop);
        let n = e.span("function_definition", start, body_close.min(hi.saturating_sub(1)), parent, None);
        let fd = e.span("function_declarator", paren - 1, close.min(hi.saturating_sub(1)), n, Some("declarator"));
        if let Some(name) = self.declarator(e, paren, k, ctx == Ctx::ClassBody) {
            e.attach(fd, name, Some("declarator"));
        }
        e.span("parameter_list", paren, close.min(hi.saturating_sub(1)), fd, Some("parameters"));
        // A constructor's member initialisers sit between `)` and the body.
        e.block(self, close + 1, stop, n, Ctx::Body);
        e.span("compound_statement", stop, body_close.min(hi.saturating_sub(1)), n, Some("body"));
        e.block(self, stop + 1, body_close, n, Ctx::Body);
        Some(body_close + 1)
    }
}

#[doc(hidden)]
pub fn parse_c(src: &str, cpp: bool) -> Built {
    let options = LexOptions { slash_comments: true, char_literals: true, preprocessor: true, ..LexOptions::default() };
    let style = if cpp { &CPP_STYLE } else { &C_STYLE };
    let mut e = Engine::new(src, options, style, "translation_unit");
    let n = e.toks.len();
    e.block(&C { cpp }, 0, n, 0, Ctx::Top);
    e.finish()
}

fn parse(src: &str) -> Built {
    parse_c(src, false)
}

static GRAMMAR: Grammar = Grammar { name: "c", parse };

pub const LANGUAGE: LanguageFn = LanguageFn::new(&GRAMMAR);
