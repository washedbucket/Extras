//! Cascade's own anyhow-compatible error type; see [`imp`] for the parts covered.

mod imp;
pub use imp::*;

/// `anyhow::Ok(value)`, for closures whose error type cannot be inferred.
#[allow(non_snake_case)]
pub fn Ok<T>(t: T) -> Result<T> {
    Result::Ok(t)
}
