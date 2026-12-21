//! Stand-in for `simd_helpers`: the original marks a function `#[cold]` on the listed architectures (a hint that an
//! assembly version replaces it). Without assembly the plain Rust function is the hot path, so it stays unmarked.

use proc_macro::TokenStream;

/// Leaves the annotated function unchanged.
#[proc_macro_attribute]
pub fn cold_for_target_arch(_attr: TokenStream, item: TokenStream) -> TokenStream {
    item
}
