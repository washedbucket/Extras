# tree-sitter (Cascade's own)

A drop-in for the part of the `tree-sitter` 0.25 API the workspace uses (`harness/src/syntax.rs`, the project map),
with no outside crates and no C. Grammars are hand-written Rust in `own/tree-sitter-{rust,python,javascript,
typescript,go,java,c,cpp}`, built on the shared lexer and expression engine in `src/grammar.rs`.

## Mirrored API

- `Parser` (`new`, `set_language`, `parse`), `Language`, `LanguageFn` (what grammar crates export as `LANGUAGE`),
  `LanguageError`.
- `Tree` (`root_node`, `walk`, `language`), `Node` (`kind`, `start/end_byte`, `start/end_position`, `range`,
  `child`, `named_child`, `child_count`, `child_by_field_name`, `children`, `named_children`, `parent`,
  siblings, `has_error`, `is_error`, `utf8_text`, `walk`, `to_sexp`, `descendant_for_byte_range`), `TreeCursor`,
  `Point`, `Range`.

## What the grammars build

Named nodes with tree-sitter's kinds and field names for what the project map reads: definitions (functions,
methods, classes, structs, enums, traits, impls, interfaces, type aliases, namespaces, modules, constants) nested
as written, and calls (`call_expression`, `call`, `method_invocation`, `new_expression`,
`object_creation_expression`) whose callee is a name, a member access or a path. Comments and every kind of string
(raw, template, triple-quoted, regex, JSX text) are lexed so their contents never look like code.

## Known gaps

- Not full grammars: statements, types, patterns and most expressions are not represented, there are no anonymous
  (punctuation) nodes, and `is_named()` is always true.
- No queries (`Query`, `QueryCursor`, highlight queries), no incremental re-parse, no `Tree::edit`.
- `has_error` reports lexical problems (unterminated strings, unbalanced brackets), not grammar errors.
- TypeScript calls with explicit type arguments (`f<T>(x)`) are not reported.
