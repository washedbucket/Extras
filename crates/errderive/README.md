# thiserror (own)

`#[derive(Error)]` for enums and structs without generics: `#[error("message")]` with `{0}` / `{name}` field captures writes the
`Display` impl, and an empty `std::error::Error` impl is added. Without any `#[error]` attribute only `Error` is implemented.

## Known gaps

- No `#[from]`, `#[source]`, `#[backtrace]`, `#[error(transparent)]`, extra format arguments after the string, or generics.
  Only `cargo check` was run.
