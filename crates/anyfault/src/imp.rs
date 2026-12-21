//! A flat error type with a chain of context messages, API-compatible with the parts of `anyhow` the workspace uses:
//! [`Error`], [`Result`], [`Context`], [`anyhow!`], [`bail!`] and [`ensure!`].
//! Current limit: no backtraces and no `downcast` by value for context layers, add them when a caller needs them.

use std::error::Error as StdError;
use std::fmt::{self, Debug, Display};
use std::ops::Deref;

pub type Result<T, E = Error> = std::result::Result<T, E>;

pub struct Error {
    top: Box<dyn StdError + Send + Sync + 'static>,
}

struct Message<M>(M);

impl<M: Display> Display for Message<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl<M: Debug> Debug for Message<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl<M: Display + Debug> StdError for Message<M> {}

struct ContextLayer<C> {
    context: C,
    source: Box<dyn StdError + Send + Sync + 'static>,
}

impl<C: Display> Display for ContextLayer<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.context.fmt(f)
    }
}
impl<C: Display> Debug for ContextLayer<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.context)
    }
}
impl<C: Display> StdError for ContextLayer<C> {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(&*self.source)
    }
}

impl Error {
    pub fn new<E: StdError + Send + Sync + 'static>(error: E) -> Self {
        Error { top: Box::new(error) }
    }

    pub fn msg<M: Display + Debug + Send + Sync + 'static>(message: M) -> Self {
        Error { top: Box::new(Message(message)) }
    }

    pub fn context<C: Display + Send + Sync + 'static>(self, context: C) -> Self {
        Error { top: Box::new(ContextLayer { context, source: self.top }) }
    }

    /// The error and everything it wraps, outermost first.
    pub fn chain(&self) -> Chain<'_> {
        Chain { next: Some(&*self.top) }
    }

    pub fn root_cause(&self) -> &(dyn StdError + 'static) {
        self.chain().last().unwrap_or(&*self.top)
    }

    pub fn is<E: StdError + Send + Sync + 'static>(&self) -> bool {
        self.downcast_ref::<E>().is_some()
    }

    pub fn downcast_ref<E: StdError + Send + Sync + 'static>(&self) -> Option<&E> {
        self.chain().find_map(|e| e.downcast_ref::<E>())
    }

    pub fn downcast_mut<E: StdError + Send + Sync + 'static>(&mut self) -> Option<&mut E> {
        // Only the outermost error can be reached mutably without unsafe; that is where a bare error sits.
        let top: &mut (dyn StdError + 'static) = &mut *self.top;
        top.downcast_mut::<E>()
    }

    pub fn downcast<E: StdError + Send + Sync + 'static>(self) -> std::result::Result<E, Self> {
        match self.top.downcast::<E>() {
            Ok(e) => Ok(*e),
            Err(top) => Err(Error { top }),
        }
    }
}

pub struct Chain<'a> {
    next: Option<&'a (dyn StdError + 'static)>,
}

impl<'a> Iterator for Chain<'a> {
    type Item = &'a (dyn StdError + 'static);
    fn next(&mut self) -> Option<Self::Item> {
        let cur = self.next?;
        self.next = cur.source();
        Some(cur)
    }
}

impl<E: StdError + Send + Sync + 'static> From<E> for Error {
    fn from(error: E) -> Self {
        Error::new(error)
    }
}

impl Deref for Error {
    type Target = dyn StdError + Send + Sync + 'static;
    fn deref(&self) -> &Self::Target {
        &*self.top
    }
}

impl From<Error> for Box<dyn StdError + Send + Sync + 'static> {
    fn from(e: Error) -> Self {
        e.top
    }
}

impl From<Error> for Box<dyn StdError + 'static> {
    fn from(e: Error) -> Self {
        e.top
    }
}

impl AsRef<dyn StdError + Send + Sync> for Error {
    fn as_ref(&self) -> &(dyn StdError + Send + Sync + 'static) {
        &*self.top
    }
}

impl Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.top)?;
        if f.alternate() {
            for cause in self.chain().skip(1) {
                write!(f, ": {cause}")?;
            }
        }
        Ok(())
    }
}

impl Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.top)?;
        if self.top.source().is_some() {
            write!(f, "\n\nCaused by:")?;
            for (i, cause) in self.chain().skip(1).enumerate() {
                write!(f, "\n    {i}: {cause}")?;
            }
        }
        Ok(())
    }
}

mod ext {
    use super::*;
    pub trait StdErrorExt {
        fn ext_context<C: Display + Send + Sync + 'static>(self, context: C) -> Error;
    }
    impl<E: StdError + Send + Sync + 'static> StdErrorExt for E {
        fn ext_context<C: Display + Send + Sync + 'static>(self, context: C) -> Error {
            Error::new(self).context(context)
        }
    }
    impl StdErrorExt for Error {
        fn ext_context<C: Display + Send + Sync + 'static>(self, context: C) -> Error {
            self.context(context)
        }
    }
}

/// `.context(..)` and `.with_context(..)` on `Result` and `Option`.
pub trait Context<T, E>: private::Sealed {
    fn context<C: Display + Send + Sync + 'static>(self, context: C) -> Result<T, Error>;
    fn with_context<C: Display + Send + Sync + 'static, F: FnOnce() -> C>(self, f: F) -> Result<T, Error>;
}

mod private {
    pub trait Sealed {}
    impl<T, E> Sealed for Result<T, E> {}
    impl<T> Sealed for Option<T> {}
}

impl<T, E: ext::StdErrorExt> Context<T, E> for std::result::Result<T, E> {
    fn context<C: Display + Send + Sync + 'static>(self, context: C) -> Result<T, Error> {
        self.map_err(|e| e.ext_context(context))
    }
    fn with_context<C: Display + Send + Sync + 'static, F: FnOnce() -> C>(self, f: F) -> Result<T, Error> {
        self.map_err(|e| e.ext_context(f()))
    }
}

impl<T> Context<T, std::convert::Infallible> for Option<T> {
    fn context<C: Display + Send + Sync + 'static>(self, context: C) -> Result<T, Error> {
        self.ok_or_else(|| Error::msg(context.to_string()))
    }
    fn with_context<C: Display + Send + Sync + 'static, F: FnOnce() -> C>(self, f: F) -> Result<T, Error> {
        self.ok_or_else(|| Error::msg(f().to_string()))
    }
}

#[doc(hidden)]
pub mod __private {
    use super::Error;
    use std::fmt::{Debug, Display};

    pub use std::format;

    pub struct Adhoc;
    pub trait AdhocKind: Sized {
        fn anyhow_kind(&self) -> Adhoc {
            Adhoc
        }
    }
    impl<T: Display + Debug + Send + Sync + 'static> AdhocKind for &T {}
    impl Adhoc {
        #[allow(clippy::new_ret_no_self)]
        pub fn new<M: Display + Debug + Send + Sync + 'static>(self, message: M) -> Error {
            Error::msg(message)
        }
    }

    pub struct Trait;
    pub trait TraitKind: Sized {
        fn anyhow_kind(&self) -> Trait {
            Trait
        }
    }
    impl<E: Into<Error>> TraitKind for E {}
    impl Trait {
        #[allow(clippy::new_ret_no_self)]
        pub fn new<E: Into<Error>>(self, error: E) -> Error {
            error.into()
        }
    }
}

#[macro_export]
macro_rules! anyhow {
    ($msg:literal $(,)?) => { $crate::Error::msg($crate::__private::format!($msg)) };
    ($err:expr $(,)?) => {{
        use $crate::__private::{AdhocKind, TraitKind};
        match $err { error => (&error).anyhow_kind().new(error) }
    }};
    ($fmt:expr, $($arg:tt)*) => { $crate::Error::msg($crate::__private::format!($fmt, $($arg)*)) };
}

#[macro_export]
macro_rules! bail {
    ($($t:tt)*) => { return ::core::result::Result::Err($crate::anyhow!($($t)*)) };
}

#[macro_export]
macro_rules! ensure {
    ($cond:expr $(,)?) => {
        if !$cond {
            return ::core::result::Result::Err($crate::Error::msg(concat!("Condition failed: `", stringify!($cond), "`")));
        }
    };
    ($cond:expr, $($t:tt)+) => {
        if !$cond {
            return ::core::result::Result::Err($crate::anyhow!($($t)+));
        }
    };
}
