//! A hand-written Rust grammar for Cascade's own tree-sitter. It builds items (`function_item`, `struct_item`,
//! `impl_item`, ...) with their `name`/`type` fields, nested as written, and `call_expression` nodes whose
//! `function` is an `identifier`, `field_expression`, `scoped_identifier` or `generic_function`. Macro bodies are
//! not parsed, as in tree-sitter-rust.

use tree_sitter::grammar::{Built, Ctx, Engine, Lang, LexOptions, Style, TokKind};
use tree_sitter::{Grammar, LanguageFn};

static STYLE: Style = Style {
    member_ops: &["."],
    member_kind: "field_expression",
    member_object: "value",
    member_name: "field",
    member_name_kind: "field_identifier",
    path: Some(("scoped_identifier", "path", "name", "identifier")),
    call_kind: "call_expression",
    call_function: "function",
    java_calls: false,
    new_expr: None,
    self_words: &["self", "super", "crate", "Self"],
    keywords: &[
        "as",
        "break",
        "const",
        "continue",
        "crate",
        "else",
        "enum",
        "extern",
        "false",
        "fn",
        "for",
        "if",
        "impl",
        "in",
        "let",
        "loop",
        "match",
        "mod",
        "move",
        "mut",
        "pub",
        "ref",
        "return",
        "self",
        "Self",
        "static",
        "struct",
        "super",
        "trait",
        "true",
        "type",
        "unsafe",
        "use",
        "where",
        "while",
        "async",
        "await",
        "dyn",
        "union",
        "macro_rules",
        "yield",
    ],
    type_name_suppresses_call: false,
    macros: true,
    turbofish: true,
};

struct Rust;

impl Rust {
    /// The end of an item: a `{...}` body or a `;` at depth 0. Returns (index of the last token, body open index).
    fn item_end(e: &Engine<'_>, from: usize, hi: usize) -> (usize, Option<usize>) {
        match e.find(from, hi, |e, k| e.is_open(k, '{') || e.is(k, ";")) {
            Some(k) if e.is_open(k, '{') => {
                let close = e.close_of(k);
                // A tuple or unit struct body is `(...);`; a braced one may still be followed by nothing.
                (close.min(hi.saturating_sub(1)), Some(k))
            }
            Some(k) => (k, None),
            None => (hi.saturating_sub(1), None),
        }
    }

    fn type_node(e: &mut Engine<'_>, lo: usize, hi: usize) -> Option<usize> {
        // `Store`, `Store<T>`, `crate::store::Store<'a>`, `&mut T`.
        let mut k = lo;
        while k < hi && matches!(e.text(k), "&" | "mut" | "dyn" | "*" | "const") {
            k += 1;
        }
        if k >= hi || !e.is_ident(k) {
            return None;
        }
        let first = k;
        let mut last_name = k;
        while k + 2 <= hi && e.is(k + 1, "::") && e.is_ident(k + 2) {
            k += 2;
            last_name = k;
        }
        let path = if last_name == first {
            e.leaf("type_identifier", first, usize::MAX, None)
        } else {
            let n = e.node("scoped_type_identifier", e.start_of(first), e.end_of(last_name));
            let name = e.leaf("type_identifier", last_name, usize::MAX, None);
            e.attach(n, name, Some("name"));
            n
        };
        if e.is(last_name + 1, "<") {
            let after = e.skip_angles(last_name + 1, hi);
            let g = e.node("generic_type", e.start_of(first), e.end_of(after.saturating_sub(1)));
            e.attach(g, path, Some("type"));
            return Some(g);
        }
        Some(path)
    }
}

impl Lang for Rust {
    fn declaration(&self, e: &mut Engine<'_>, i: usize, hi: usize, parent: usize, _ctx: Ctx) -> Option<usize> {
        // Only at the start of a statement: after ; { } or an attribute.
        if i > 0 && !matches!(e.text(i - 1), ";" | "{" | "}" | "]") && e.kind(i - 1) != Some(TokKind::Close) {
            return None;
        }
        let mut k = i;
        // Attributes: #[...] and #![...].
        if e.is(k, "#") {
            let mut a = k + 1;
            if e.is(a, "!") {
                a += 1;
            }
            if e.is_open(a, '[') {
                return Some(e.close_of(a) + 1);
            }
        }
        let start = k;
        if e.is(k, "pub") {
            k += 1;
            if e.is_open(k, '(') {
                k = e.close_of(k) + 1;
            }
        }
        loop {
            match e.text(k) {
                "async" | "unsafe" | "default" => k += 1,
                "const" if matches!(e.text(k + 1), "fn" | "unsafe" | "async" | "extern") => k += 1,
                "extern" if e.is(k + 1, "fn") || e.kind(k + 1) == Some(TokKind::Str) && e.is(k + 2, "fn") => {
                    k += if e.kind(k + 1) == Some(TokKind::Str) { 2 } else { 1 };
                }
                _ => break,
            }
        }
        let word = e.text(k);
        let kind = match word {
            "fn" => "function_item",
            "struct" => "struct_item",
            "enum" => "enum_item",
            "union" if e.is_ident(k + 1) && (e.is_open(k + 2, '{') || e.is(k + 2, "<")) => "union_item",
            "trait" => "trait_item",
            "mod" => "mod_item",
            "type" => "type_item",
            "const" if e.is_ident(k + 1) => "const_item",
            "static" => "static_item",
            "macro_rules" if e.is(k + 1, "!") => "macro_definition",
            "impl" => "impl_item",
            "use" | "extern" => {
                let end = e.find(k, hi, |e, x| e.is(x, ";")).unwrap_or(hi.saturating_sub(1));
                return Some(end + 1);
            }
            _ => return None,
        };
        if kind == "macro_definition" {
            let name_at = k + 2;
            let body = name_at + 1;
            let end = if e.kind(body) == Some(TokKind::Open) { e.close_of(body) } else { name_at };
            let end = if e.is(end + 1, ";") { end + 1 } else { end };
            let n = e.span(kind, start, end.min(hi.saturating_sub(1)), parent, None);
            if e.is_ident(name_at) {
                e.leaf("identifier", name_at, n, Some("name"));
            }
            return Some(end + 1);
        }
        if kind == "impl_item" {
            let mut t = k + 1;
            if e.is(t, "<") {
                t = e.skip_angles(t, hi);
            }
            let (last, body) = Rust::item_end(e, t, hi);
            let type_end = body.unwrap_or(last);
            // `impl Trait for Type` names the type after `for`; `where` ends it.
            let stop = e.find(t, type_end, |e, x| e.is(x, "where")).unwrap_or(type_end);
            let type_lo = e.find(t, stop, |e, x| e.is(x, "for")).map_or(t, |f| f + 1);
            let n = e.span(kind, start, last, parent, None);
            if let Some(ty) = Rust::type_node(e, type_lo, stop) {
                e.attach(n, ty, Some("type"));
            }
            if let Some(b) = body {
                let close = e.close_of(b);
                e.block(&Rust, b + 1, close, n, Ctx::Body);
            }
            return Some(last + 1);
        }
        let mut name_at = k + 1;
        if kind == "static_item" && e.is(name_at, "mut") {
            name_at += 1;
        }
        if !e.is_ident(name_at) {
            return None;
        }
        let (mut last, body) = match kind {
            "type_item" | "const_item" | "static_item" => {
                let end = e.find(name_at, hi, |e, x| e.is(x, ";")).unwrap_or(hi.saturating_sub(1));
                (end, None)
            }
            _ => Rust::item_end(e, name_at + 1, hi),
        };
        let kind = if kind == "function_item" && body.is_none() { "function_signature_item" } else { kind };
        if matches!(kind, "struct_item" | "union_item") && body.is_some() && e.is(last + 1, ";") {
            last += 1;
        }
        let n = e.span(kind, start, last, parent, None);
        let name_kind = match kind {
            "function_item" | "function_signature_item" | "mod_item" | "const_item" | "static_item" => "identifier",
            _ => "type_identifier",
        };
        e.leaf(name_kind, name_at, n, Some("name"));
        match body {
            Some(b) => {
                let close = e.close_of(b);
                // Parameters and initialisers can hold calls too.
                e.block(&Rust, name_at + 1, b, n, Ctx::Body);
                e.block(&Rust, b + 1, close, n, Ctx::Body);
            }
            None => e.block(&Rust, name_at + 1, last, n, Ctx::Body),
        }
        Some(last + 1)
    }
}

fn parse(src: &str) -> Built {
    let options = LexOptions {
        slash_comments: true,
        nested_block_comments: true,
        char_literals: true,
        rust: true,
        ..LexOptions::default()
    };
    let mut e = Engine::new(src, options, &STYLE, "source_file");
    let n = e.toks.len();
    e.block(&Rust, 0, n, 0, Ctx::Top);
    e.finish()
}

static GRAMMAR: Grammar = Grammar { name: "rust", parse };

pub const LANGUAGE: LanguageFn = LanguageFn::new(&GRAMMAR);
