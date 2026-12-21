//! Cascade's own future and stream helpers, mirroring the part of `futures-util` the workspace uses:
//! `StreamExt`, `FutureExt`, `join`, `join_all`, `Shared`, `FuturesUnordered`, `stream::iter` and `stream::unfold`.
//!
//! Adapters box what they wrap so they are always `Unpin` and need no unsafe pin projection.
#![allow(clippy::type_complexity)]

pub mod future;
pub mod stream;

pub use future::{Future, FutureExt};
pub use stream::{Stream, StreamExt};

// Returns early with `Poll::Pending` when the expression is pending, like `std::task::ready!`.
#[macro_export]
macro_rules! ready {
    ($e:expr $(,)?) => {
        match $e {
            ::std::task::Poll::Ready(t) => t,
            ::std::task::Poll::Pending => return ::std::task::Poll::Pending,
        }
    };
}

// Pins values on the stack, like `std::pin::pin!` bound to the same names.
#[macro_export]
macro_rules! pin_mut {
    ($($x:ident),* $(,)?) => { $( let mut $x = ::std::pin::pin!($x); )* };
}
