//! Hand-written TypeScript and TSX grammars for Cascade's own tree-sitter, sharing the JavaScript grammar's code
//! with TypeScript's declarations (interfaces, type aliases, enums, namespaces, signatures) turned on. Plain
//! TypeScript reads `<` as an operator; TSX reads JSX elements.

use tree_sitter::grammar::Built;
use tree_sitter::{Grammar, LanguageFn};

fn parse_ts(src: &str) -> Built {
    tree_sitter_javascript::parse_ecma(src, true, false)
}

fn parse_tsx(src: &str) -> Built {
    tree_sitter_javascript::parse_ecma(src, true, true)
}

static TYPESCRIPT: Grammar = Grammar { name: "typescript", parse: parse_ts };
static TSX: Grammar = Grammar { name: "tsx", parse: parse_tsx };

pub const LANGUAGE_TYPESCRIPT: LanguageFn = LanguageFn::new(&TYPESCRIPT);
pub const LANGUAGE_TSX: LanguageFn = LanguageFn::new(&TSX);
