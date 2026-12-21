//! A hand-written Python grammar for Cascade's own tree-sitter: `function_definition` and `class_definition`
//! (bodies by indentation, nested as written) and `call` nodes whose `function` is an `identifier` or an
//! `attribute { object, attribute }`.

use tree_sitter::grammar::{Built, Ctx, Engine, Lang, LexOptions, Style};
use tree_sitter::{Grammar, LanguageFn};

static STYLE: Style = Style {
    member_ops: &["."],
    member_kind: "attribute",
    member_object: "object",
    member_name: "attribute",
    member_name_kind: "identifier",
    path: None,
    call_kind: "call",
    call_function: "function",
    java_calls: false,
    new_expr: None,
    self_words: &[],
    keywords: &[
        "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del",
        "elif", "else", "except", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "nonlocal",
        "not", "or", "pass", "raise", "return", "try", "while", "with", "yield", "match", "case",
    ],
    type_name_suppresses_call: false,
    macros: false,
    turbofish: false,
};

struct Python;

impl Python {
    fn column(e: &Engine<'_>, i: usize) -> usize {
        let start = e.start_of(i);
        let line_start = e.src[..start].rfind('\n').map_or(0, |p| p + 1);
        start - line_start
    }

    /// The first token of the line holding token `i`.
    fn line_head(e: &Engine<'_>, mut i: usize) -> usize {
        while i > 0 && !e.toks[i].line_start {
            i -= 1;
        }
        i
    }
}

impl Lang for Python {
    fn declaration(&self, e: &mut Engine<'_>, i: usize, hi: usize, parent: usize, _ctx: Ctx) -> Option<usize> {
        let mut k = i;
        if !e.toks[k].line_start && !e.is(k.wrapping_sub(1), ";") {
            return None;
        }
        if e.is(k, "async") {
            k += 1;
        }
        let kind = match e.text(k) {
            "def" => "function_definition",
            "class" => "class_definition",
            _ => return None,
        };
        if !e.is_ident(k + 1) {
            return None;
        }
        // The header ends at the `:` at depth 0.
        let colon = e.find(k + 2, hi, |e, x| e.is(x, ":"))?;
        let indent = Python::column(e, Python::line_head(e, i));
        // The body: the rest of the header line, then every following line indented deeper.
        let mut last = colon;
        let mut x = colon + 1;
        while x < hi {
            if e.toks[x].line_start && Python::column(e, x) <= indent {
                break;
            }
            last = if e.kind(x) == Some(tree_sitter::grammar::TokKind::Open) {
                e.close_of(x).min(hi.saturating_sub(1))
            } else {
                x
            };
            x = last + 1;
        }
        let n = e.span(kind, i, last, parent, None);
        e.leaf("identifier", k + 1, n, Some("name"));
        // Default values and base classes can hold calls.
        e.block(self, k + 2, colon, n, Ctx::Body);
        e.block(self, colon + 1, last + 1, n, Ctx::Body);
        Some(last + 1)
    }
}

fn parse(src: &str) -> Built {
    let options = LexOptions { hash_comments: true, python: true, ..LexOptions::default() };
    let mut e = Engine::new(src, options, &STYLE, "module");
    let n = e.toks.len();
    e.block(&Python, 0, n, 0, Ctx::Top);
    e.finish()
}

static GRAMMAR: Grammar = Grammar { name: "python", parse };

pub const LANGUAGE: LanguageFn = LanguageFn::new(&GRAMMAR);
