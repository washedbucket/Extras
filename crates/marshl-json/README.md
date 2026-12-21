# serde_json (own)

Our own JSON, replacing the `serde_json` crate. Depends only on our `serde`.

## Mirrored API
- `Value` (`Null`, `Bool`, `Number`, `String`, `Array`, `Object`) with `get(_mut)`, `as_*`/`is_*`, `pointer(_mut)`,
  `take`, `Index`/`IndexMut` (missing keys read as `Null`, writes insert), comparisons with Rust primitives and
  strings, `From` conversions, `FromIterator`, `Display` (`{:#}` is pretty), `FromStr`, `Default`, `Hash`
- `Map<String, Value>` (`new`, `get`, `insert`, `remove`, `entry`, `retain`, iterators, `Index`, `Extend`, ...), `Number`
- `json!` (same token muncher as serde_json)
- `from_str`, `from_slice`, `from_reader`, `from_value`; `to_string(_pretty)`, `to_vec(_pretty)`,
  `to_writer(_pretty)`, `to_value`
- `Deserializer::from_str/from_slice/new`, `into_iter` → `StreamDeserializer` with `byte_offset`, `end`
- `Serializer::new/pretty/into_inner`, `Error` (`line`, `column`, `classify`, `is_*`, into `io::Error`), `Result`
- Recursion limit 128, borrowed strings when there are no escapes, integer object keys read and written as strings

## Known gaps
- `Map` keeps keys sorted (serde_json without `preserve_order`).
- No `Formatter`/`PrettyFormatter` customisation, `RawValue`, `arbitrary_precision`, `IoRead`, or
  `Deserializer::from_reader`; `from_reader` reads the whole input first.
- Integers beyond 64 bits are read as floats; floats print via Rust's shortest round-trip form, not ryu
  (same digits, possibly different exponent style in rare cases).
