# dfa.rs

Anchored lazy DFA that finds where a match starting at a given position ends. It runs in front of the Pike VM.

## States

A state is the set of program counters waiting at the current position plus the kind of the byte before it
(start of text, newline, word byte, other). The byte before is what look-around assertions need.
States are built when first reached and cached per program. Each has 129 transitions: one per ASCII byte and one
for the end of the text.

## Limits

- At most 400 states. A pattern that needs more disables the DFA for that program.
- ASCII only. A non-ASCII byte returns `GiveUp`, and the Pike VM runs instead.

## Result

`run` returns `Match(end)`, `NoMatch(scanned_to)` or `GiveUp`. With `earliest` set it stops at the first match
position, which is enough for `is_match`.

## Threads

Threads are walked in priority order. Reaching `Inst::Match` drops every thread of lower priority, which gives
the same leftmost-first answer as the Pike VM.
