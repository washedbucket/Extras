# tree-sitter-javascript (Cascade's own)

A hand-written javascript grammar for `own/tree-sitter`, mirroring what the workspace uses from the upstream crate: the
`LANGUAGE` constant that converts into a `tree_sitter::Language`.
It builds the definition and call nodes the project map reads, with upstream's node kinds and field names; see
`own/tree-sitter/README.md` for the scope.

## Known gaps

- Not a full grammar; no `HIGHLIGHTS_QUERY`, `NODE_TYPES` or other query constants.
