//! A hand-written Go grammar for Cascade's own tree-sitter: `function_declaration`, `method_declaration` (with a
//! `receiver` holding the receiver's `type_identifier`), `type_spec` (with `struct_type`/`interface_type`), and
//! `call_expression` with `identifier` or `selector_expression` callees.

use tree_sitter::grammar::{Built, Ctx, Engine, Lang, LexOptions, Style};
use tree_sitter::{Grammar, LanguageFn};

static STYLE: Style = Style {
    member_ops: &["."],
    member_kind: "selector_expression",
    member_object: "operand",
    member_name: "field",
    member_name_kind: "field_identifier",
    path: None,
    call_kind: "call_expression",
    call_function: "function",
    java_calls: false,
    new_expr: None,
    self_words: &[],
    keywords: &[
        "break",
        "case",
        "chan",
        "const",
        "continue",
        "default",
        "defer",
        "else",
        "fallthrough",
        "for",
        "func",
        "go",
        "goto",
        "if",
        "import",
        "interface",
        "map",
        "package",
        "range",
        "return",
        "select",
        "struct",
        "switch",
        "type",
        "var",
    ],
    type_name_suppresses_call: false,
    macros: false,
    turbofish: false,
};

struct Go;

impl Go {
    fn type_spec(e: &mut Engine<'_>, k: usize, hi: usize, parent: usize) -> usize {
        // NAME [type params] [=] TYPE
        if !e.is_ident(k) {
            return k + 1;
        }
        let mut t = k + 1;
        // Type parameters (`[T any]`), not an array type (`[5]int`).
        if e.is_open(t, '[') && e.is_ident(t + 1) && e.is_ident(t + 2) {
            t = e.close_of(t) + 1;
        }
        if e.is(t, "=") {
            t += 1;
        }
        let (type_kind, last) = match e.text(t) {
            "struct" | "interface" if e.is_open(t + 1, '{') => {
                (if e.is(t, "struct") { "struct_type" } else { "interface_type" }, e.close_of(t + 1))
            }
            _ => {
                // Up to the end of the line (or the next `;`).
                let mut end = t;
                while end + 1 < hi && !e.toks[end + 1].line_start && !e.is(end + 1, ";") {
                    end = if e.kind(end + 1) == Some(tree_sitter::grammar::TokKind::Open) {
                        e.close_of(end + 1)
                    } else {
                        end + 1
                    };
                }
                ("type_identifier", end)
            }
        };
        let last = last.min(hi.saturating_sub(1));
        let n = e.span("type_spec", k, last, parent, None);
        e.leaf("type_identifier", k, n, Some("name"));
        if t < hi {
            e.span(type_kind, t, last, n, Some("type"));
        }
        last + 1
    }
}

impl Lang for Go {
    fn declaration(&self, e: &mut Engine<'_>, i: usize, hi: usize, parent: usize, _ctx: Ctx) -> Option<usize> {
        match e.text(i) {
            "package" => Some(i + 2),
            "import" => Some(if e.kind(i + 1) == Some(tree_sitter::grammar::TokKind::Open) {
                e.close_of(i + 1) + 1
            } else {
                i + 2
            }),
            "type" => {
                if e.is_open(i + 1, '(') {
                    let close = e.close_of(i + 1);
                    let mut k = i + 2;
                    while k < close {
                        k = Go::type_spec(e, k, close, parent);
                        while k < close && !e.toks[k].line_start && !e.is(k, ";") {
                            k += 1;
                        }
                        if e.is(k, ";") {
                            k += 1;
                        }
                    }
                    Some(close + 1)
                } else {
                    Some(Go::type_spec(e, i + 1, hi, parent))
                }
            }
            "func" if e.is_ident(i + 1) || e.is_open(i + 1, '(') && e.is_ident(e.close_of(i + 1) + 1) => {
                let method = e.is_open(i + 1, '(');
                let name_at = if method { e.close_of(i + 1) + 1 } else { i + 1 };
                let body = e.find(name_at + 1, hi, |e, k| {
                    e.is_open(k, '{') && !e.is(k - 1, "struct") && !e.is(k - 1, "interface")
                })?;
                let close = e.close_of(body);
                let n = e.span(
                    if method { "method_declaration" } else { "function_declaration" },
                    i,
                    close.min(hi.saturating_sub(1)),
                    parent,
                    None,
                );
                if method {
                    let r = e.span("parameter_list", i + 1, e.close_of(i + 1), n, Some("receiver"));
                    // The receiver's type is its last name before any type arguments: (s *Server[T]) -> Server.
                    let rc = e.close_of(i + 1);
                    let ty = (i + 2..rc)
                        .filter(|&k| e.is_ident(k) && !e.is_open(k - 1, '['))
                        .take_while(|&k| !e.is(k - 1, "["))
                        .last();
                    if let Some(t) = ty {
                        e.leaf("type_identifier", t, r, None);
                    }
                }
                e.leaf(if method { "field_identifier" } else { "identifier" }, name_at, n, Some("name"));
                e.block(&Go, body + 1, close, n, Ctx::Body);
                Some(close + 1)
            }
            _ => None,
        }
    }
}

fn parse(src: &str) -> Built {
    let options = LexOptions { slash_comments: true, char_literals: true, backtick_raw: true, ..LexOptions::default() };
    let mut e = Engine::new(src, options, &STYLE, "source_file");
    let n = e.toks.len();
    e.block(&Go, 0, n, 0, Ctx::Top);
    e.finish()
}

static GRAMMAR: Grammar = Grammar { name: "go", parse };

pub const LANGUAGE: LanguageFn = LanguageFn::new(&GRAMMAR);
