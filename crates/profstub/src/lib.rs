//! Stand-in for the `profiling` crate: `#[profiling::function]` leaves the function as it is and `scope!` expands to
//! nothing, so profiled code costs nothing and needs no profiler backend.

use proc_macro::TokenStream;

/// Leaves the annotated item unchanged.
#[proc_macro_attribute]
pub fn function(_attr: TokenStream, item: TokenStream) -> TokenStream {
    item
}

/// Expands to nothing.
#[proc_macro]
pub fn scope(_input: TokenStream) -> TokenStream {
    TokenStream::new()
}
