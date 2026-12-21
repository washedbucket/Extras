# assert_cmd (own)

Our own `assert_cmd`. No dependencies.

## Mirrored API
- `Command` (`new`, `cargo_bin`, `arg(s)`, `env*`, `current_dir`, `write_stdin`, `output`, `ok`, `unwrap`, `assert`)
- `cargo::{cargo_bin, CommandCargoExt, CargoError}`, `prelude`, `OutputOkExt`, `OutputAssertExt`
- `Assert`: `success`, `failure`, `interrupted`, `code`, `stdout`, `stderr`, `get_output`

## Known gaps
- `stdout`/`stderr` take exact text/bytes or our small `predicate` module (`str::contains`, `starts_with`,
  `ends_with`, `is_empty`, `diff`, `function`, `.not()`), not the `predicates` crate.
- No `timeout`, no `code` with predicates.
