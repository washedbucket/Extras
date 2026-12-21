# awsync-macros

`#[tokio::main]` and `#[tokio::test]` for `awsync`, written on the bare `proc_macro` API.

## Mirrored API

- `#[tokio::main]` (multi-thread by default) and `#[tokio::test]` (current-thread by default).
- Arguments: `flavor = "multi_thread" | "current_thread"`, `worker_threads = N`, `crate = "path"`.

## Known gaps

- Other arguments (`start_paused`, `unhandled_panic`) are accepted and ignored.
- Errors point at the call site instead of the offending token.
