//! OnceCell: a value set once, with async initialisation that runs at most once at a time.

use super::semaphore::Semaphore;
use std::fmt;
use std::future::Future;
use std::sync::OnceLock;

pub struct OnceCell<T> {
    value: OnceLock<T>,
    init: Semaphore,
}

/// Why `OnceCell::set` failed.
#[derive(Debug, PartialEq, Eq)]
pub enum SetError<T> {
    AlreadyInitializedError(T),
    InitializingError(T),
}

impl<T> fmt::Display for SetError<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            SetError::AlreadyInitializedError(_) => "AlreadyInitializedError",
            SetError::InitializingError(_) => "InitializingError",
        })
    }
}

impl<T: fmt::Debug> std::error::Error for SetError<T> {}

impl<T> OnceCell<T> {
    pub fn new() -> Self {
        OnceCell::const_new()
    }

    pub const fn const_new() -> Self {
        OnceCell { value: OnceLock::new(), init: Semaphore::const_new(1) }
    }

    pub fn new_with(value: Option<T>) -> Self {
        let cell = OnceCell::new();
        if let Some(v) = value {
            let _ = cell.value.set(v);
        }
        cell
    }

    pub fn get(&self) -> Option<&T> {
        self.value.get()
    }

    pub fn get_mut(&mut self) -> Option<&mut T> {
        self.value.get_mut()
    }

    pub fn initialized(&self) -> bool {
        self.value.get().is_some()
    }

    pub fn set(&self, value: T) -> Result<(), SetError<T>> {
        if self.initialized() {
            return Err(SetError::AlreadyInitializedError(value));
        }
        let Ok(()) = self.init.try_take(1) else { return Err(SetError::InitializingError(value)) };
        let result = self.value.set(value).map_err(SetError::AlreadyInitializedError);
        self.init.add_permits(1);
        result
    }

    pub async fn get_or_init<F, Fut>(&self, f: F) -> &T
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = T>,
    {
        if let Some(v) = self.value.get() {
            return v;
        }
        let _permit = self.init.acquire().await;
        if let Some(v) = self.value.get() {
            return v;
        }
        let value = f().await;
        let _ = self.value.set(value);
        self.value.get().expect("just set")
    }

    pub async fn get_or_try_init<E, F, Fut>(&self, f: F) -> Result<&T, E>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        if let Some(v) = self.value.get() {
            return Ok(v);
        }
        let _permit = self.init.acquire().await;
        if let Some(v) = self.value.get() {
            return Ok(v);
        }
        let value = f().await?;
        let _ = self.value.set(value);
        Ok(self.value.get().expect("just set"))
    }

    pub fn into_inner(self) -> Option<T> {
        self.value.into_inner()
    }

    pub fn take(&mut self) -> Option<T> {
        self.value.take()
    }
}

impl<T> Default for OnceCell<T> {
    fn default() -> Self {
        OnceCell::new()
    }
}

impl<T: fmt::Debug> fmt::Debug for OnceCell<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OnceCell").field("value", &self.get()).finish()
    }
}

impl<T: Clone> Clone for OnceCell<T> {
    fn clone(&self) -> Self {
        OnceCell::new_with(self.get().cloned())
    }
}
