# vm.rs

A Pike VM that gives leftmost-first matches in time linear in the text length. The lazy DFA in `dfa.rs` runs first
and the VM runs only when capture groups are needed or the DFA gives up.

## Skipping ahead

`skip` returns the next position where a match could start:

1. A literal prefix: SSE2 searches for its first two bytes, then the whole prefix is compared.
2. Two leading ASCII characters or two-character classes, as in a case-insensitive word: SSE2 searches for both
   positions at once (`find_sets`).
3. A set of at most three possible first bytes: SSE2 search (`find_any`). Larger sets use a table lookup per byte.

Other processors use the plain loop.
