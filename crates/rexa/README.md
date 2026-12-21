# regex (own)

Cascade's own regular expressions, a stand-in for the `regex` crate. No dependencies. License: BSD 3-Clause.

## Mirrored API

- `Regex`: `new`, `as_str`, `is_match(_at)`, `find(_at)`, `find_iter`, `captures(_at)`, `captures_iter`,
  `captures_len`, `static_captures_len`, `capture_names`, `split`, `splitn`, `replace`, `replace_all`, `replacen`,
  `shortest_match(_at)`; `Display`, `Debug`, `FromStr`, `TryFrom<&str>`, `TryFrom<String>`.
- `RegexBuilder`: `new`, `build`, `case_insensitive`, `multi_line`, `dot_matches_new_line`, `crlf`,
  `line_terminator`, `swap_greed`, `ignore_whitespace`, `unicode`, `octal`, `size_limit`, `dfa_size_limit`,
  `nest_limit`.
- `Match`, `Captures` (`get`, `get_match`, `name`, `len`, `iter`, `expand`, `Index<usize>`, `Index<&str>`),
  `Matches`, `CaptureMatches`, `Split`, `SplitN`, `CaptureNames`, `SubCaptureMatches`.
- `Replacer` (for `&str`, `String`, `&String`, `Cow<str>`, closures, `NoExpand`, `ReplacerRef`), `escape`, `Error`.
- `RegexSet`, `RegexSetBuilder`, `SetMatches` (each pattern runs on its own).
- Syntax: flags `imsUxuR` (also scoped), named and non-capturing groups, `\d \w \s \p{..} \P{..} \b \B \A \z \< \>`,
  `\b{start}`/`\b{end}`, hex escapes, nested classes, POSIX classes, `&&` `--` `~~`, greedy and lazy repetition.

## Known gaps

- No `regex::bytes`, no `CaptureLocations`/`captures_read`, no `Captures::extract`.
- Unicode classes are approximate: categories use `char` methods plus small tables, scripts use their main blocks.
- Case-insensitive matching uses simple one-to-one case mappings; huge ranges are not folded.
- Only `\n` ends lines for `^`/`$` in multi-line mode; `line_terminator` is ignored.
- `static_captures_len` returns `None` when a group sits in an alternation or optional repetition, even if the
  original could prove a fixed count; the size limit is an estimate.
- Pike VM only (no DFA), so it is linear but slower than the original on large inputs.
- Look-around and backreferences are rejected, as in the original.
