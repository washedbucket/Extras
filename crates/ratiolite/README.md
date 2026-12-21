# num-rational (own)

`Ratio<T>` for `i32` and `i64` (`Rational32`, `Rational64`): `new`, `new_raw`, `from_integer`, `numer`, `denom`, `to_integer`, `recip`,
`+ - * /`, ordering, `Display`.

## Known gaps

- No other integer types, no float conversion, no parsing, no `Num`/`Zero`/`One` impls, no checked ops. Only `cargo check` was run.
