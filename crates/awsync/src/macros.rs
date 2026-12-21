//! `select!`, `join!`, `try_join!`, `pin!` and `task_local!`, as macro_rules, plus the helpers they expand to.
//!
//! The futures of each branch live in locals made by separate macro steps; macro hygiene keeps them apart, so no
//! index-to-name mapping is needed.

#[doc(hidden)]
pub use std::future::{IntoFuture, poll_fn};
#[doc(hidden)]
pub use std::pin::pin;
#[doc(hidden)]
pub use std::task::Poll;

/// Picks where `select!` starts polling, rotating so no branch starves the others (tokio picks at random).
#[doc(hidden)]
pub fn start(branches: usize) -> usize {
    use std::cell::Cell;
    thread_local!(static NEXT: Cell<usize> = const { Cell::new(0) });
    NEXT.with(|n| {
        let v = n.get();
        n.set(v.wrapping_add(1));
        v % branches.max(1)
    })
}

/// A future that has finished keeps its output until `join!` collects it.
#[doc(hidden)]
pub enum MaybeDone<F: std::future::Future> {
    Future(F),
    Done(F::Output),
    Gone,
}

impl<F: std::future::Future> MaybeDone<F> {
    /// Polls once; true when the output is ready.
    pub fn poll_done(self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> bool {
        // MaybeDone never moves F out while it is pinned: Future -> Done replaces the whole value only after F
        // finished, which is allowed for a pinned value that is dropped in place.
        let this = unsafe { self.get_unchecked_mut() };
        match this {
            MaybeDone::Future(f) => match unsafe { std::pin::Pin::new_unchecked(f) }.poll(cx) {
                Poll::Ready(v) => {
                    *this = MaybeDone::Done(v);
                    true
                }
                Poll::Pending => false,
            },
            MaybeDone::Done(_) => true,
            MaybeDone::Gone => panic!("MaybeDone polled after its output was taken"),
        }
    }

    pub fn take(self: std::pin::Pin<&mut Self>) -> F::Output {
        let this = unsafe { self.get_unchecked_mut() };
        match std::mem::replace(this, MaybeDone::Gone) {
            MaybeDone::Done(v) => v,
            _ => panic!("MaybeDone taken before it finished"),
        }
    }
}

#[macro_export]
macro_rules! pin {
    ($($x:ident),* $(,)?) => {
        $( let mut $x = $crate::macros::pin!($x); )*
    };
}

#[macro_export]
macro_rules! join {
    // `cx` and `all` come from the first call so every step's poll code names the same bindings.
    (@ ($cx:ident $all:ident) ($($poll:tt)*) ($($take:tt)*) ) => {{
        $crate::macros::poll_fn(|$cx| {
            let mut $all = true;
            $( $poll )*
            if $all { $crate::macros::Poll::Ready(()) } else { $crate::macros::Poll::Pending }
        }).await;
        ( $( $take ),* )
    }};
    (@ ($cx:ident $all:ident) ($($poll:tt)*) ($($take:tt)*) $e:expr $(, $rest:expr)*) => {{
        let mut fut = $crate::macros::pin!($crate::macros::MaybeDone::Future($crate::macros::IntoFuture::into_future($e)));
        $crate::join!(@ ($cx $all) ($($poll)* $all &= fut.as_mut().poll_done($cx);) ($($take)* (fut.as_mut().take())) $($rest),*)
    }};
    ($($e:expr),+ $(,)?) => {
        $crate::join!(@ (cx all) () () $($e),+)
    };
    () => { () };
}

#[macro_export]
macro_rules! try_join {
    (@ ($cx:ident $all:ident) ($($poll:tt)*) ($($take:tt)*) ) => {{
        let out = $crate::macros::poll_fn(|$cx| {
            let mut $all = true;
            $( $poll )*
            if $all { $crate::macros::Poll::Ready(::std::result::Result::Ok(())) } else { $crate::macros::Poll::Pending }
        }).await;
        match out {
            ::std::result::Result::Err(e) => ::std::result::Result::Err(e),
            ::std::result::Result::Ok(()) => ::std::result::Result::Ok(( $( match $take { ::std::result::Result::Ok(v) => v, ::std::result::Result::Err(_) => ::std::unreachable!() } ),* )),
        }
    }};
    (@ ($cx:ident $all:ident) ($($poll:tt)*) ($($take:tt)*) $e:expr $(, $rest:expr)*) => {{
        let mut fut = $crate::macros::pin!($crate::macros::MaybeDone::Future($crate::macros::IntoFuture::into_future($e)));
        $crate::try_join!(@ ($cx $all) ($($poll)*
            if fut.as_mut().poll_done($cx) {
                if fut.as_mut().peek_err().is_err() {
                    return $crate::macros::Poll::Ready(::std::result::Result::Err(match fut.as_mut().take() { ::std::result::Result::Err(e) => e, ::std::result::Result::Ok(_) => ::std::unreachable!() }));
                }
            } else {
                $all = false;
            }
        ) ($($take)* (fut.as_mut().take())) $($rest),*)
    }};
    ($($e:expr),+ $(,)?) => {
        $crate::try_join!(@ (cx all) () () $($e),+)
    };
}

impl<T, E, F: std::future::Future<Output = Result<T, E>>> MaybeDone<F> {
    #[allow(clippy::result_unit_err)]
    /// Tells `try_join!` whether a finished future failed, without taking its output.
    #[doc(hidden)]
    pub fn peek_err(self: std::pin::Pin<&mut Self>) -> Result<(), ()> {
        match &*self {
            MaybeDone::Done(Err(_)) => Err(()),
            _ => Ok(()),
        }
    }
}

// `select!` with tokio's syntax: `pattern = future (, if condition)? => handler`, an optional `else` branch and an
// optional leading `biased;`. A branch whose output does not match its pattern is disabled and the rest keep
// running; with every branch disabled the `else` branch runs, or the macro panics, as in tokio.
#[macro_export]
macro_rules! select {
    // Every branch is parsed into [ (pattern) (future) (condition) (handler) ].
    (@parse {$($done:tt)*} ) => {
        $crate::select!(@outs () () (0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32 33 34 35 36 37 38 39 40 41 42 43 44 45 46 47 48 49 50 51 52 53 54 55 56 57 58 59 60 61 62 63) [$($done)*] { ::std::panic!("all branches are disabled and there is no else branch") })
    };
    (@parse {$($done:tt)*} else => $else:expr $(,)?) => {
        $crate::select!(@outs () () (0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32 33 34 35 36 37 38 39 40 41 42 43 44 45 46 47 48 49 50 51 52 53 54 55 56 57 58 59 60 61 62 63) [$($done)*] { $else })
    };
    (@parse {$($done:tt)*} $p:pat = $f:expr, if $c:expr => $h:block $(,)? $($rest:tt)*) => {
        $crate::select!(@parse {$($done)* [($p) ($f) ($c) ($h)]} $($rest)*)
    };
    (@parse {$($done:tt)*} $p:pat = $f:expr, if $c:expr => $h:expr, $($rest:tt)*) => {
        $crate::select!(@parse {$($done)* [($p) ($f) ($c) ($h)]} $($rest)*)
    };
    (@parse {$($done:tt)*} $p:pat = $f:expr, if $c:expr => $h:expr) => {
        $crate::select!(@parse {$($done)* [($p) ($f) ($c) ($h)]})
    };
    (@parse {$($done:tt)*} $p:pat = $f:expr => $h:block $(,)? $($rest:tt)*) => {
        $crate::select!(@parse {$($done)* [($p) ($f) (true) ($h)]} $($rest)*)
    };
    (@parse {$($done:tt)*} $p:pat = $f:expr => $h:expr, $($rest:tt)*) => {
        $crate::select!(@parse {$($done)* [($p) ($f) (true) ($h)]} $($rest)*)
    };
    (@parse {$($done:tt)*} $p:pat = $f:expr => $h:expr) => {
        $crate::select!(@parse {$($done)* [($p) ($f) (true) ($h)]})
    };

    (@outs ($($branches:tt)*) ($($arms:tt)*) ($i:tt $($is:tt)*) [ [($p:pat) ($f:expr) ($c:expr) ($h:expr)] $($rest:tt)* ] $else:block) => {{
        let mut out = ::std::option::Option::None;
        $crate::select!(@outs
            ($($branches)* [$i ($f) ($c) ($p) out])
            ($($arms)* $i => match out.take().expect("the chosen branch has an output") {
                #[allow(unreachable_patterns)]
                $p => $h,
                #[allow(unreachable_patterns)]
                _ => ::std::unreachable!(),
            },)
            ($($is)*) [$($rest)*] $else)
    }};
    (@outs ($($branches:tt)*) ($($arms:tt)*) ($count:tt $($is:tt)*) [] $else:block) => {{
        let chosen: usize = $crate::select!(@futs (cx any) () ($count) $($branches)*);
        match chosen {
            $($arms)*
            _ => $else,
        }
    }};

    (@futs ($cx:ident $any:ident) ($($polls:tt)*) ($count:tt) [$i:tt ($f:expr) ($c:expr) ($p:pat) $out:ident] $($rest:tt)*) => {{
        let mut fut = if $c { ::std::option::Option::Some($crate::macros::IntoFuture::into_future($f)) } else { ::std::option::Option::None };
        let mut fut = $crate::macros::pin!(fut);
        $crate::select!(@futs ($cx $any)
            ($($polls)* $i => {
                if let ::std::option::Option::Some(f) = fut.as_mut().as_pin_mut() {
                    match ::std::future::Future::poll(f, $cx) {
                        $crate::macros::Poll::Ready(v) => {
                            fut.set(::std::option::Option::None);
                            #[allow(unused_variables, unreachable_patterns)]
                            if ::std::matches!(&v, $p) {
                                $out = ::std::option::Option::Some(v);
                                return $crate::macros::Poll::Ready($i);
                            }
                        }
                        $crate::macros::Poll::Pending => $any = true,
                    }
                }
            })
            ($count) $($rest)*)
    }};
    (@futs ($cx:ident $any:ident) ($($polls:tt)*) ($count:tt)) => {{
        $crate::macros::poll_fn(|$cx| {
            let start = $crate::macros::start($count);
            let mut $any = false;
            for n in 0..$count {
                match (start + n) % $count {
                    $($polls)*
                    _ => {}
                }
            }
            if $any { $crate::macros::Poll::Pending } else { $crate::macros::Poll::Ready(usize::MAX) }
        }).await
    }};

    (biased; $($t:tt)*) => {
        $crate::select!(@parse {} $($t)*)
    };
    ($($t:tt)*) => {
        $crate::select!(@parse {} $($t)*)
    };
}

#[macro_export]
macro_rules! task_local {
    () => {};
    ($(#[$attr:meta])* $vis:vis static $name:ident: $t:ty; $($rest:tt)*) => {
        $(#[$attr])*
        $vis static $name: $crate::task::LocalKey<$t> = {
            ::std::thread_local! {
                static __KEY: ::std::cell::RefCell<::std::option::Option<$t>> = const { ::std::cell::RefCell::new(::std::option::Option::None) };
            }
            $crate::task::LocalKey { inner: __KEY }
        };
        $crate::task_local!($($rest)*);
    };
}
