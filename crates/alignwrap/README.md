# aligned (own)

`Aligned<A, T>`, the `Aligned(value)` constructor, and the markers `A1` to `A64`; it derefs to the value.

## Known gaps

- `Aligned` of unsized values and the `Alignment` trait of the original are not mirrored. Only `cargo check` was run.
