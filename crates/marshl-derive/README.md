# serde_derive (own)

Our own `#[derive(Serialize, Deserialize)]`, replacing `serde_derive`. A proc-macro crate with no dependencies (it
parses tokens by hand).

## Mirrored API
- Structs (named, tuple, newtype, unit), enums (unit, newtype, tuple, struct variants), generics, lifetimes, where clauses
- Container attributes: `rename_all` (all case rules), `tag`, `tag` + `content`, `untagged`, `deny_unknown_fields`,
  `default`, `transparent`, `from`, `try_from`, `into`, `rename`; `bound`, `crate`, `expecting`, `borrow` are accepted
  and ignored
- Field/variant attributes: `rename`, `alias`, `default`, `default = "path"`, `skip`, `skip_serializing`,
  `skip_deserializing`, `skip_serializing_if`, `flatten`

## Known gaps
- No `with`, `serialize_with`, `deserialize_with`, `rename_all_fields`, `getter`, `remote`, `other`; `borrow` is
  ignored, so borrowed fields copy only when the format hands out borrowed strings.
- Generated `Deserialize` relies on our serde's `__private::Content`, so it needs a self-describing format.
