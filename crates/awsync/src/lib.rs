//! Cascade's own async runtime, a drop-in for the part of tokio this workspace uses: runtimes, tasks, time, sync,
//! net, io, fs, process, signal and the select!/join! and #[tokio::main]/#[tokio::test] macros. It depends on no
//! outside crate; the poller talks to epoll (Linux), kqueue (macOS) or WSAPoll (Windows) through its own FFI.

mod driver;
mod sys;

pub mod fs;
pub mod io;
#[doc(hidden)]
pub mod macros;
pub mod net;
pub mod process;
pub mod runtime;
pub mod signal;
pub mod sync;
pub mod task;
pub mod time;

pub use task::spawn;
pub use tokio_macros::{main, test};
