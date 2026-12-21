# rayon (own)

Single-threaded stand-in for rayon: `iter::{IntoParallelIterator, IntoParallelRefIterator, IntoParallelRefMutIterator,
ParallelIterator, IndexedParallelIterator}` (they return the ordinary iterators), `prelude`, `join`, `scope`,
`current_num_threads`, `ThreadPool`, `ThreadPoolBuilder`.

## Known gaps

- Nothing runs in parallel; results are the same, speed is one core. Not the rest of rayon (`par_chunks`, `par_bridge`,
  `spawn`, `scope_fifo`, `reduce`...). Only `cargo check` was run.
