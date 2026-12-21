# clap (Cascade's own)

A drop-in for the part of `clap` 4.5 the workspace uses: everything is derive-based, so this crate carries the
builder model the derives produce, the parser, help/version output and clap's exit codes. The derives live in
`own/clap_derive`, written on the bare `proc_macro` API.

## Mirrored API

- Derives: `Parser`, `Args`, `Subcommand`, `ValueEnum`.
- `#[command(...)]`: `name`, `version`, `about` (bare = doc comment or package description), `long_about`,
  `subcommand`, `flatten`, `hide`, `arg_required_else_help`, `subcommand_required`.
- `#[arg(...)]`: `long`, `long = "..."`, `short`, `short = 'x'`, `default_value`, `default_value_t`, `env`,
  `value_enum`, `global`, `hide`, `last`, `num_args` (`n` or `a..=b`), `required`, `help`, `value_name`, `skip`,
  `action` (SetTrue/SetFalse/Count). Doc comments become help.
- `#[value(name = "...", alias = "...", hide, skip)]` on `ValueEnum` variants; kebab-case names by default.
- Field types: `bool`, `T`, `Option<T>`, `Vec<T>`, `Option<Vec<T>>`; values parse through `ValueEnum` when the type
  implements it, else `FromStr` (autoref specialisation, as clap's `value_parser!`).
- Traits: `Parser` (`parse`, `try_parse`, `parse_from`, `try_parse_from`, `update_from`), `CommandFactory`,
  `FromArgMatches`, `Args`, `Subcommand`, `ValueEnum`.
- Builder: `Command`, `Arg`, `ArgAction`, `PossibleValue`, `ArgMatches` (`get_flag`, `get_count`, `get_one::<String>`,
  `get_raw`, `subcommand`, ...), `Error`, `ErrorKind`.
- Parsing: `--long value`, `--long=value`, `-s value`, `-svalue`, bundled `-abc`, `--`, `last` arguments, global
  options in subcommands, `help` subcommand, `-h/--help`, `-V/--version`.

## Known gaps

- Values are kept as text: `ArgMatches::get_one::<T>` only returns `String`; typed access goes through the derives.
- No shell completion, suggestions for typos, colours, argument groups, conflicts, `requires`, or custom
  `value_parser` functions.
