# simd_helpers (own)

Stand-in for `simd_helpers`: only `#[cold_for_target_arch("arch")]`, which leaves the function unchanged.

## Known gaps

- The original also marks the function cold on the named architecture; here it never does. No other macros.
