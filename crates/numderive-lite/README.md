# num-derive (own)

`#[derive(FromPrimitive)]` and `#[derive(ToPrimitive)]` for enums without data, generating impls of `num_traits` traits. The
using crate must depend on `num-traits`.

## Known gaps

- Enums with fields, structs, `#[num_traits(...)]` options and the other derives (`NumOps`, `Num`, ...) are not supported.
