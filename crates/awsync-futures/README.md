# futures-util (own)

Cascade's own future and stream combinators, a stand-in for `futures-util`. No dependencies.
License: BSD 3-Clause, see [LICENSE.md](../../LICENSE.md).

## Mirrored API

- Root: `Future`, `FutureExt`, `Stream`, `StreamExt`, `ready!`, `pin_mut!`.
- `future`: `join`, `join_all`, `try_join_all`, `select`, `Either`, `Join`, `JoinAll`, `Shared` (`peek`), `BoxFuture`, `LocalBoxFuture`, `CatchUnwind`,
  `Map`, `Then`, plus `ready`, `pending`, `poll_fn` from std.
  `FutureExt`: `boxed`, `boxed_local`, `shared`, `catch_unwind`, `map`, `then`, `poll_unpin`, `now_or_never`.
- `stream`: `Stream`, `StreamExt`, `iter`, `empty`, `once`, `unfold`, `FuturesOrdered`, `FuturesUnordered` (`new`, `push`, `len`,
  `is_empty`, `clear`, `FromIterator`, `Extend`), `BoxStream`, `LocalBoxStream`.
  `StreamExt`: `next`, `poll_next_unpin`, `collect`, `fold`, `for_each`, `map`, `then`, `filter`, `filter_map`,
  `take`, `skip`, `enumerate`, `chain`, `fuse`, `buffered`, `buffer_unordered`, `boxed`, `boxed_local`.

## Known gaps

- Our `Stream` is a separate trait, not `futures_core::Stream`; types from other crates' streams do not mix.
- No `TryFuture`/`TryStream` extensions, `select!`/`join!` macros, sinks, channels, locks or io.
- Adapters box what they wrap (one allocation each) so they are `Unpin` without unsafe code.
- `FuturesUnordered` polls every member on each wake-up (fine for small sets); `Shared` polls its future under a
  lock, so a shared future must not poll itself.
