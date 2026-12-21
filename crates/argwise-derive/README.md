# clap_derive (Cascade's own)

The `Parser`, `Args`, `Subcommand` and `ValueEnum` derives for `own/clap`, written on the bare `proc_macro` API (no
syn or quote): a small token reader for structs and enums and their `#[command]`, `#[arg]`, `#[value]` and doc
attributes; the generated code is built as text. See `own/clap/README.md` for the supported attributes.

## Known gaps

- Generic types cannot derive.
- Compile errors point at the derive, not at the offending attribute.
