//! A hand-written JavaScript grammar (with JSX) for Cascade's own tree-sitter. The same code serves TypeScript and
//! TSX through `own/tree-sitter-typescript`. It builds declarations (`function_declaration`, `class_declaration`,
//! `method_definition`, `variable_declarator` with a function value, and the TypeScript forms) and
//! `call_expression`/`new_expression` nodes with `identifier` or `member_expression` callees.

use tree_sitter::grammar::{Built, Ctx, Engine, Lang, LexOptions, Style, TokKind};
use tree_sitter::{Grammar, LanguageFn};

static STYLE: Style = Style {
    member_ops: &[".", "?."],
    member_kind: "member_expression",
    member_object: "object",
    member_name: "property",
    member_name_kind: "property_identifier",
    path: None,
    call_kind: "call_expression",
    call_function: "function",
    java_calls: false,
    new_expr: Some(("new_expression", "constructor")),
    self_words: &["this", "super"],
    keywords: &[
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "debugger",
        "default",
        "delete",
        "do",
        "else",
        "export",
        "extends",
        "finally",
        "for",
        "function",
        "if",
        "import",
        "in",
        "instanceof",
        "let",
        "new",
        "return",
        "switch",
        "throw",
        "try",
        "typeof",
        "var",
        "void",
        "while",
        "with",
        "yield",
        "await",
        "async",
        "of",
        "static",
        "get",
        "set",
        "interface",
        "type",
        "enum",
        "namespace",
        "module",
        "declare",
        "abstract",
        "implements",
        "private",
        "protected",
        "public",
        "readonly",
        "as",
        "satisfies",
        "keyof",
        "infer",
        "is",
    ],
    type_name_suppresses_call: false,
    macros: false,
    turbofish: false,
};

#[doc(hidden)]
pub struct Ecma {
    pub typescript: bool,
}

const MEMBER_MODIFIERS: [&str; 13] = [
    "static",
    "async",
    "get",
    "set",
    "public",
    "private",
    "protected",
    "readonly",
    "abstract",
    "override",
    "declare",
    "accessor",
    "*",
];

impl Ecma {
    /// Where an expression that started at `from` ends: `;` or `,` at depth 0, or a line break that does not
    /// continue the expression.
    fn expression_end(e: &Engine<'_>, from: usize, hi: usize) -> usize {
        let mut k = from;
        while k < hi {
            if e.is(k, ";") || e.is(k, ",") {
                return k;
            }
            if k > from && e.toks[k].line_start {
                let prev = e.text(k - 1);
                let continues = matches!(
                    prev,
                    "=" | "=>"
                        | "+"
                        | "-"
                        | "*"
                        | "/"
                        | "?"
                        | ":"
                        | "&&"
                        | "||"
                        | "&"
                        | "|"
                        | "."
                        | "?."
                        | "("
                        | "["
                        | ","
                ) || matches!(e.text(k), "." | "?." | "?" | ":" | "&&" | "||" | "+" | "*");
                if !continues {
                    return k - 1;
                }
            }
            if e.kind(k) == Some(TokKind::Open) {
                k = e.close_of(k);
            }
            k += 1;
        }
        hi.saturating_sub(1)
    }

    fn function_value(e: &Engine<'_>, v: usize, hi: usize) -> Option<&'static str> {
        let mut k = v;
        if e.is(k, "async") {
            k += 1;
        }
        if e.is(k, "function") {
            return Some(if e.is(k + 1, "*") { "generator_function" } else { "function_expression" });
        }
        if e.is_open(k, '(') {
            let close = e.close_of(k);
            let mut after = close + 1;
            // A return type annotation sits between the parameters and the arrow.
            if e.is(after, ":") {
                after = e.find(after, hi, |e, x| e.is(x, "=>") || e.is(x, ";")).unwrap_or(hi);
            }
            if e.is(after, "=>") {
                return Some("arrow_function");
            }
        }
        if e.is_ident(k) && e.is(k + 1, "=>") {
            return Some("arrow_function");
        }
        if e.is(k, "<") {
            let after = e.skip_angles(k, hi);
            return Ecma::function_value(e, after, hi);
        }
        None
    }

    fn named(
        e: &mut Engine<'_>,
        kind: &'static str,
        start: usize,
        name_at: usize,
        last: usize,
        parent: usize,
        name_kind: &'static str,
    ) -> usize {
        let n = e.span(kind, start, last, parent, None);
        if e.is_ident(name_at) || e.kind(name_at) == Some(TokKind::Str) {
            e.leaf(name_kind, name_at, n, Some("name"));
        }
        n
    }

    fn class_member(&self, e: &mut Engine<'_>, i: usize, hi: usize, parent: usize, interface: bool) -> Option<usize> {
        let mut k = i;
        while e.is(k, "@") {
            k += 1;
            while e.is_ident(k) || e.is(k, ".") {
                k += 1;
            }
            if e.is_open(k, '(') {
                k = e.close_of(k) + 1;
            }
        }
        let start = k;
        let mut abstract_ = false;
        while MEMBER_MODIFIERS.contains(&e.text(k))
            && (e.is_ident(k + 1)
                || e.is(k + 1, "*")
                || e.is_open(k + 1, '[')
                || e.kind(k + 1) == Some(TokKind::Str)
                || e.is(k + 1, "#"))
        {
            abstract_ |= e.is(k, "abstract");
            k += 1;
        }
        let name_at = k;
        if e.is(k, "#") {
            k += 1;
        }
        if !(e.is_ident(k) || e.kind(k) == Some(TokKind::Str) || e.is_open(k, '[') || e.kind(k) == Some(TokKind::Num)) {
            return None;
        }
        k = if e.is_open(k, '[') { e.close_of(k) + 1 } else { k + 1 };
        if e.is(k, "?") || e.is(k, "!") {
            k += 1;
        }
        if e.is(k, "<") {
            k = e.skip_angles(k, hi);
        }
        if !e.is_open(k, '(') {
            return None;
        }
        let params_close = e.close_of(k);
        let body = e.find(params_close + 1, hi, |e, x| {
            e.is_open(x, '{')
                || e.is(x, ";")
                || e.toks[x].line_start
                    && !e.is(x - 1, ":")
                    && !e.is(x - 1, "|")
                    && x > params_close + 1
                    && !matches!(e.text(x), "|" | "&")
        });
        let (kind, last, body_open) = match body {
            Some(b) if e.is_open(b, '{') && !interface => ("method_definition", e.close_of(b), Some(b)),
            Some(b) if e.is(b, ";") => {
                (if abstract_ { "abstract_method_signature" } else { "method_signature" }, b, None)
            }
            Some(b) => (if abstract_ { "abstract_method_signature" } else { "method_signature" }, b - 1, None),
            None => ("method_signature", hi.saturating_sub(1), None),
        };
        let name_tok = if e.is(name_at, "#") { name_at + 1 } else { name_at };
        let n = Ecma::named(e, kind, start, name_tok, last.min(hi.saturating_sub(1)), parent, "property_identifier");
        e.block(self, k + 1, params_close, n, Ctx::Body);
        if let Some(b) = body_open {
            let close = e.close_of(b);
            e.block(self, b + 1, close, n, Ctx::Body);
        }
        Some(last + 1 + usize::from(e.is(last + 1, ";")))
    }
}

impl Lang for Ecma {
    fn declaration(&self, e: &mut Engine<'_>, i: usize, hi: usize, parent: usize, ctx: Ctx) -> Option<usize> {
        if matches!(ctx, Ctx::ClassBody | Ctx::InterfaceBody)
            && let Some(next) = self.class_member(e, i, hi, parent, ctx == Ctx::InterfaceBody)
        {
            return Some(next);
        }
        // Statement starts only.
        if i > 0 && !matches!(e.text(i - 1), ";" | "{" | "}" | ")") && !e.toks[i].line_start {
            return None;
        }
        let start = i;
        let mut k = i;
        while e.is(k, "@") {
            k += 1;
            while e.is_ident(k) || e.is(k, ".") {
                k += 1;
            }
            if e.is_open(k, '(') {
                k = e.close_of(k) + 1;
            }
        }
        let mut abstract_ = false;
        loop {
            match e.text(k) {
                "export" | "default" | "declare" => k += 1,
                "async" if e.is(k + 1, "function") => k += 1,
                "abstract" if e.is(k + 1, "class") => {
                    abstract_ = true;
                    k += 1;
                }
                _ => break,
            }
        }
        match e.text(k) {
            "function" => {
                let generator = e.is(k + 1, "*");
                let name_at = k + 1 + usize::from(generator);
                if !e.is_ident(name_at) {
                    return None;
                }
                let params = e.find(name_at + 1, hi, |e, x| e.is_open(x, '('))?;
                let close = e.close_of(params);
                let body = e.find(close + 1, hi, |e, x| {
                    e.is_open(x, '{') || e.is(x, ";") || e.toks[x].line_start && x > close + 1 && !e.is(x - 1, ":")
                });
                match body {
                    Some(b) if e.is_open(b, '{') => {
                        let bc = e.close_of(b);
                        let n = Ecma::named(
                            e,
                            if generator { "generator_function_declaration" } else { "function_declaration" },
                            start,
                            name_at,
                            bc.min(hi.saturating_sub(1)),
                            parent,
                            "identifier",
                        );
                        e.block(self, params + 1, close, n, Ctx::Body);
                        e.block(self, b + 1, bc, n, Ctx::Body);
                        Some(bc + 1)
                    }
                    other => {
                        let last = match other {
                            Some(b) if e.is(b, ";") => b,
                            Some(b) => b - 1,
                            None => hi.saturating_sub(1),
                        };
                        Ecma::named(e, "function_signature", start, name_at, last, parent, "identifier");
                        Some(last + 1)
                    }
                }
            }
            "class" | "interface" if e.is_ident(k + 1) => {
                let interface = e.is(k, "interface");
                let body = e.find(k + 2, hi, |e, x| e.is_open(x, '{'))?;
                let close = e.close_of(body);
                let kind = if interface {
                    "interface_declaration"
                } else if abstract_ {
                    "abstract_class_declaration"
                } else {
                    "class_declaration"
                };
                let n = Ecma::named(
                    e,
                    kind,
                    start,
                    k + 1,
                    close.min(hi.saturating_sub(1)),
                    parent,
                    if self.typescript { "type_identifier" } else { "identifier" },
                );
                // `extends Base(...)` and decorators can hold calls.
                e.block(self, k + 2, body, n, Ctx::Body);
                e.block(self, body + 1, close, n, if interface { Ctx::InterfaceBody } else { Ctx::ClassBody });
                Some(close + 1)
            }
            "enum" | "const" if e.is(k, "enum") || e.is(k + 1, "enum") => {
                let at = if e.is(k, "const") { k + 1 } else { k };
                let body = e.find(at + 2, hi, |e, x| e.is_open(x, '{'))?;
                let close = e.close_of(body);
                Ecma::named(
                    e,
                    "enum_declaration",
                    start,
                    at + 1,
                    close.min(hi.saturating_sub(1)),
                    parent,
                    "identifier",
                );
                Some(close + 1)
            }
            "type" if self.typescript && e.is_ident(k + 1) && (e.is(k + 2, "=") || e.is(k + 2, "<")) => {
                let eq = e.find(k + 2, hi, |e, x| e.is(x, "="))?;
                let last = Ecma::expression_end(e, eq + 1, hi);
                Ecma::named(e, "type_alias_declaration", start, k + 1, last, parent, "type_identifier");
                Some(last + 1)
            }
            "namespace" | "module" if self.typescript && (e.is_ident(k + 1) || e.kind(k + 1) == Some(TokKind::Str)) => {
                let body = e.find(k + 2, hi, |e, x| e.is_open(x, '{') || e.is(x, ";"))?;
                if !e.is_open(body, '{') {
                    return Some(body + 1);
                }
                let close = e.close_of(body);
                let kind = if e.is(k, "namespace") { "internal_module" } else { "module" };
                let n = Ecma::named(e, kind, start, k + 1, close.min(hi.saturating_sub(1)), parent, "identifier");
                e.block(self, body + 1, close, n, Ctx::Top);
                Some(close + 1)
            }
            "const" | "let" | "var" => {
                // Each declarator; those whose value is a function become variable_declarator nodes.
                let mut d = k + 1;
                let mut last = d;
                while d < hi && e.is_ident(d) {
                    let mut t = d + 1;
                    if e.is(t, "!") {
                        t += 1;
                    }
                    if e.is(t, ":") {
                        t = e.find(t, hi, |e, x| e.is(x, "=") || e.is(x, ";") || e.is(x, ",")).unwrap_or(hi);
                    }
                    if !e.is(t, "=") {
                        last = t.min(hi);
                        if !e.is(t, ",") {
                            break;
                        }
                        d = t + 1;
                        continue;
                    }
                    let value = t + 1;
                    let end = Ecma::expression_end(e, value, hi);
                    match Ecma::function_value(e, value, hi) {
                        Some(vkind) => {
                            let n = Ecma::named(e, "variable_declarator", d, d, end, parent, "identifier");
                            let v = e.span(vkind, value, end, n, Some("value"));
                            e.block(self, value, end + 1, v, Ctx::Body);
                        }
                        None => e.block(self, value, end + 1, parent, ctx),
                    }
                    last = end + 1;
                    if !e.is(last, ",") {
                        break;
                    }
                    d = last + 1;
                }
                Some(last.max(k + 1))
            }
            _ => None,
        }
    }
}

#[doc(hidden)]
pub fn parse_ecma(src: &str, typescript: bool, jsx: bool) -> Built {
    let options = LexOptions { slash_comments: true, javascript: true, jsx, ..LexOptions::default() };
    let mut e = Engine::new(src, options, &STYLE, "program");
    let n = e.toks.len();
    e.block(&Ecma { typescript }, 0, n, 0, Ctx::Top);
    e.finish()
}

fn parse(src: &str) -> Built {
    parse_ecma(src, false, true)
}

static GRAMMAR: Grammar = Grammar { name: "javascript", parse };

pub const LANGUAGE: LanguageFn = LanguageFn::new(&GRAMMAR);
