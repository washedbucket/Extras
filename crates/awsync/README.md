# awsync

A drop-in for the part of tokio the Cascade workspace uses, with no outside crates. Swap it in with
`tokio = { package = "awsync", path = "../awsync" }`; the feature names of real tokio are accepted and do nothing.

## Mirrored API

- `runtime`: `Builder` (`new_current_thread`, `new_multi_thread`, `enable_all`, `worker_threads`, `thread_name`,
  `thread_stack_size`, `build`), `Runtime` (`new`, `block_on`, `spawn`, `spawn_blocking`, `handle`, `enter`),
  `Handle` (`current`, `try_current`, `spawn`, `spawn_blocking`, `block_on`, `enter`, `runtime_flavor`).
- `task`: `spawn`, `spawn_blocking`, `block_in_place`, `yield_now`, `JoinHandle` (`abort`, `is_finished`,
  `abort_handle`), `JoinError`, `AbortHandle`, `LocalKey` and `task_local!`.
- `time`: `sleep`, `sleep_until`, `Sleep` (`reset`, `deadline`), `timeout`, `timeout_at`, `Timeout`, `Instant`,
  `interval`, `interval_at`, `Interval` (`tick`, `reset*`, `MissedTickBehavior`), `error::Elapsed`.
- `sync`: `Mutex` (+ owned guard, `const_new`), `RwLock`, `Semaphore` (+ owned permits), `Notify`, `OnceCell`,
  `mpsc` (bounded and unbounded), `oneshot`, `broadcast`.
- `net`: `TcpListener`, `TcpStream` (`split`, `into_split`, `peek`, `set_nodelay`, ...), `TcpSocket`, `UdpSocket`,
  `UnixStream`/`UnixListener`, `windows::named_pipe::ClientOptions`, `lookup_host`, `ToSocketAddrs`.
- `io`: `AsyncRead`, `AsyncWrite`, `AsyncBufRead`, `AsyncSeek`, `ReadBuf`, the four `*Ext` traits, `BufReader`,
  `BufWriter`, `BufStream`, `Lines`, `Split`, `Take`, `split`, `duplex`, `copy`, `copy_bidirectional`, `empty`,
  `sink`, `stdin`/`stdout`/`stderr`.
- `fs`: the free functions (`read`, `write`, `create_dir_all`, `rename`, `metadata`, `try_exists`, `read_dir`, ...),
  `File`, `OpenOptions`, `ReadDir`, `DirEntry`.
- `process`: `Command` (incl. `kill_on_drop`, `creation_flags`, `process_group`, `pre_exec`), `Child` (`wait`,
  `try_wait`, `kill`, `start_kill`, `wait_with_output`, `raw_handle`), `ChildStdin`/`ChildStdout`/`ChildStderr`.
- `signal::ctrl_c`.
- Macros: `select!` (patterns, `if` guards, `else`, `biased;`), `join!`, `try_join!`, `pin!`, `task_local!`,
  `#[tokio::main]` and `#[tokio::test]` (with `flavor` and `worker_threads`), from `awsync-macros`.

## How it works

One process-wide driver thread waits on the poller (epoll on Linux, kqueue on macOS, WSAPoll on Windows, all through
my own FFI) and on a timer heap. Runtimes share it. The multi-thread runtime runs tasks on worker threads from one
run queue; the current-thread runtime runs them inside `block_on`. Files, stdio and Windows pipes go through the
blocking pool, as in tokio. On Linux a child's exit is watched with a pidfd.

## Known gaps

- Windows uses WSAPoll instead of IOCP: it rescans waiting sockets each turn and does not poll pipes (shortcut,
  noted in `src/sys/wsapoll.rs`).
- `block_in_place` does not hand the worker's queue to another thread.
- `select!` rotates its start branch instead of picking at random.
- Child exit is polled (1 to 50 ms) where no pidfd exists (macOS, Windows, old Linux).
- `UnixStream::connect` blocks for the connect call itself; named pipes are half duplex.
- Not mirrored: `watch`, `Barrier`, `JoinSet`, `LocalSet`, `signal::unix`, `io::unix::AsyncFd`, test-util time
  pausing, runtime metrics.
