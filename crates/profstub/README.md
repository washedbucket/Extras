# profiling (own)

Stand-in for the `profiling` crate: `#[profiling::function]` and `profiling::scope!` are accepted and do nothing.

## Known gaps

- No profiler backend of any kind, and no other macros of the original (`register_thread!`, `finish_frame!`).
