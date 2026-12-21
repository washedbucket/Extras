//! A hand-written C++ grammar for Cascade's own tree-sitter: the C grammar with namespaces, classes, templates,
//! qualified names (`Type::method`) and access specifiers.

use tree_sitter::grammar::Built;
use tree_sitter::{Grammar, LanguageFn};

fn parse(src: &str) -> Built {
    tree_sitter_c::parse_c(src, true)
}

static GRAMMAR: Grammar = Grammar { name: "cpp", parse };

pub const LANGUAGE: LanguageFn = LanguageFn::new(&GRAMMAR);
