//! A hand-written Java grammar for Cascade's own tree-sitter: class, interface, enum and record declarations,
//! `method_declaration` and `constructor_declaration`, `method_invocation { object, name }` and
//! `object_creation_expression { type }`.

use tree_sitter::grammar::{Built, Ctx, Engine, Lang, LexOptions, Style, TokKind};
use tree_sitter::{Grammar, LanguageFn};

static STYLE: Style = Style {
    member_ops: &["."],
    member_kind: "field_access",
    member_object: "object",
    member_name: "field",
    member_name_kind: "identifier",
    path: None,
    call_kind: "method_invocation",
    call_function: "name",
    java_calls: true,
    new_expr: Some(("object_creation_expression", "type")),
    self_words: &["this", "super"],
    keywords: &[
        "abstract",
        "assert",
        "boolean",
        "break",
        "byte",
        "case",
        "catch",
        "char",
        "class",
        "const",
        "continue",
        "default",
        "do",
        "double",
        "else",
        "enum",
        "extends",
        "final",
        "finally",
        "float",
        "for",
        "goto",
        "if",
        "implements",
        "import",
        "instanceof",
        "int",
        "interface",
        "long",
        "native",
        "new",
        "package",
        "private",
        "protected",
        "public",
        "return",
        "short",
        "static",
        "strictfp",
        "switch",
        "synchronized",
        "throw",
        "throws",
        "transient",
        "try",
        "void",
        "volatile",
        "while",
        "var",
        "record",
        "yield",
        "sealed",
        "permits",
        "true",
        "false",
        "null",
    ],
    type_name_suppresses_call: false,
    macros: false,
    turbofish: false,
};

const MODIFIERS: [&str; 14] = [
    "public",
    "private",
    "protected",
    "static",
    "final",
    "abstract",
    "native",
    "synchronized",
    "transient",
    "volatile",
    "strictfp",
    "default",
    "sealed",
    "non",
];

struct Java;

impl Java {
    fn skip_annotations(e: &Engine<'_>, mut k: usize) -> usize {
        while e.is(k, "@") && !e.is(k + 1, "interface") {
            k += 1;
            while e.is_ident(k) || e.is(k, ".") {
                k += 1;
            }
            if e.is_open(k, '(') {
                k = e.close_of(k) + 1;
            }
        }
        k
    }
}

impl Lang for Java {
    fn declaration(&self, e: &mut Engine<'_>, i: usize, hi: usize, parent: usize, ctx: Ctx) -> Option<usize> {
        if i > 0 && !matches!(e.text(i - 1), ";" | "{" | "}") && !e.is(i, "@") {
            return None;
        }
        let start = i;
        let mut k = Java::skip_annotations(e, i);
        while MODIFIERS.contains(&e.text(k)) || e.is(k, "-") && e.is(k - 1, "non") {
            k += 1;
        }
        let word = e.text(k);
        match word {
            "package" | "import" => return Some(e.find(k, hi, |e, x| e.is(x, ";")).unwrap_or(hi) + 1),
            "class" | "interface" | "enum" | "record" | "@"
                if e.is_ident(k + 1) || e.is(k, "@") && e.is(k + 1, "interface") =>
            {
                let name_at = if e.is(k, "@") { k + 2 } else { k + 1 };
                let body = e.find(name_at + 1, hi, |e, x| e.is_open(x, '{'))?;
                let close = e.close_of(body);
                let kind = match word {
                    "class" => "class_declaration",
                    "interface" => "interface_declaration",
                    "enum" => "enum_declaration",
                    "record" => "record_declaration",
                    _ => "annotation_type_declaration",
                };
                let n = e.span(kind, start, close.min(hi.saturating_sub(1)), parent, None);
                e.leaf("identifier", name_at, n, Some("name"));
                e.block(self, body + 1, close, n, Ctx::ClassBody);
                return Some(close + 1);
            }
            _ => {}
        }
        // A method: [<T>] Type name(...) [throws ...] { } | ;   A constructor (class bodies only): Name(...) { }
        if e.is(k, "<") {
            k = e.skip_angles(k, hi);
        }
        let paren = e.find(k, hi, |e, x| e.is_open(x, '(') || e.is(x, ";") || e.is(x, "=") || e.is_open(x, '{'))?;
        if !e.is_open(paren, '(') || paren == k || !e.is_ident(paren - 1) || e.is_keyword(paren - 1) {
            return None;
        }
        let name_at = paren - 1;
        let typed = name_at > k;
        if typed {
            // Everything before the name must look like a type: names, dots, generics, arrays.
            let ok = (k..name_at).all(|x| {
                e.is_ident(x)
                    && (!e.is_keyword(x)
                        || matches!(
                            e.text(x),
                            "void" | "int" | "long" | "short" | "byte" | "char" | "boolean" | "float" | "double"
                        ))
                    || matches!(e.text(x), "." | "<" | ">" | "," | "?" | "&")
                    || e.is_open(x, '[')
            });
            if !ok {
                return None;
            }
        } else if ctx != Ctx::ClassBody {
            return None;
        }
        let close = e.close_of(paren);
        let end = e.find(close + 1, hi, |e, x| e.is_open(x, '{') || e.is(x, ";"))?;
        let (last, body) = if e.is_open(end, '{') { (e.close_of(end), Some(end)) } else { (end, None) };
        if !typed && body.is_none() {
            return None;
        }
        let kind = if typed { "method_declaration" } else { "constructor_declaration" };
        let n = e.span(kind, start, last.min(hi.saturating_sub(1)), parent, None);
        e.leaf("identifier", name_at, n, Some("name"));
        if let Some(b) = body {
            let bc = e.close_of(b);
            e.block(self, b + 1, bc, n, Ctx::Body);
        }
        let _ = TokKind::Ident;
        Some(last + 1)
    }
}

fn parse(src: &str) -> Built {
    let options = LexOptions { slash_comments: true, char_literals: true, ..LexOptions::default() };
    let mut e = Engine::new(src, options, &STYLE, "program");
    let n = e.toks.len();
    e.block(&Java, 0, n, 0, Ctx::Top);
    e.finish()
}

static GRAMMAR: Grammar = Grammar { name: "java", parse };

pub const LANGUAGE: LanguageFn = LanguageFn::new(&GRAMMAR);
