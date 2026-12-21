# serde (own)

Our own serialization framework, replacing the `serde` crate. No dependencies besides our `serde_derive` (feature `derive`).

## Mirrored API
- `ser`: `Serialize`, `Serializer` (narrow ints, `char`, `f32`, `collect_*` have defaults), `SerializeSeq/Tuple/
  TupleStruct/TupleVariant/Map/Struct/StructVariant`, `Impossible`, `ser::Error`
- `de`: `Deserialize`, `DeserializeOwned`, `DeserializeSeed`, `Deserializer` (every hint falls back to
  `deserialize_any`), `Visitor`, `SeqAccess`, `MapAccess`, `EnumAccess`, `VariantAccess`, `IntoDeserializer`,
  `IgnoredAny`, `Unexpected`, `Expected`, `de::Error`, `de::value::*` (primitive, str, string, unit deserializers)
- Impls for primitives, `NonZero*`, strings, paths, `OsString`, smart pointers, `Cow`, cells, locks, `Option`,
  `Result`, `PhantomData`, arrays, slices, `Vec`, `VecDeque`, `LinkedList`, sets, maps, tuples 1–12, `Duration`,
  `SystemTime`, net addresses, `Wrapping`, `Reverse`, `Range`
- `forward_to_deserialize_any!` (expands to nothing: the trait defaults already forward)

## Known gaps
- Derived `Deserialize` buffers input into a private `Content` tree and matches fields by name, so it only works with
  self-describing formats (JSON, our `serde_json`); bincode-style formats would need real `deserialize_struct` paths.
- `toml`, `serde_yaml`, `tauri` and other crates.io crates still bring crates.io serde; their traits are not ours.
- `i128`/`u128` go through 64-bit paths by default; net addresses always serialize as strings.
