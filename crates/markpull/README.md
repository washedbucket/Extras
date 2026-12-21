# pulldown-cmark (own)

Cascade's own Markdown parser and HTML renderer, a stand-in for `pulldown-cmark`. No dependencies.
License: BSD 3-Clause, see [LICENSE.md](../../LICENSE.md).

## Mirrored API

- `Parser::new`, `Parser::new_ext`, `Iterator<Item = Event>`.
- `Event`, `Tag`, `TagEnd`, `CowStr`, `HeadingLevel`, `Alignment`, `BlockQuoteKind`, `CodeBlockKind`, `LinkType`,
  `MetadataBlockKind`, `Options` (all `ENABLE_*` flags, `all`, `empty`, `contains`, `insert`, `remove`, `|`).
- `html::push_html`, `html::write_html_fmt`, `html::write_html_io`.
- Blocks: ATX and setext headings, rules, fenced and indented code, block quotes (with GFM alert kinds), bullet
  and ordered lists, task lists, HTML blocks, tables, footnote definitions, link reference definitions,
  YAML/`+++` metadata blocks, heading attributes, definition lists (`Term` / `: definition`).
- Inlines: code spans, emphasis and strong (delimiter rules incl. rule of 3), strikethrough, superscript,
  subscript, inline/reference/collapsed/shortcut links and images, autolinks, e-mail links, inline HTML, entities,
  backslash escapes, hard/soft breaks, `$`/`$$` math, footnote references, wiki links (`[[target|text]]`),
  smart punctuation.

## Known gaps

- The whole document is parsed up front; no `into_offset_iter`, no broken-link callback, no `CowStr::Inlined`.
- Simplified rules: HTML blocks end at a blank line, inline HTML ends at the first `>`, reference definitions must
  fit on one line, list looseness is approximate, tabs become spaces, smart quotes look only at the previous
  character, and only a small set of named entities is known.
- Output matches the original's HTML for common documents, not byte for byte in every edge case.
