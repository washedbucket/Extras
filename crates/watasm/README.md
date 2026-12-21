# wat (own)

Our own WebAssembly text assembler. No dependencies.

## Mirrored API
- `parse_str`, `parse_bytes` (binary passes through), `parse_file`, `Error` (line:column), `Result`

## Covered
- Flat and folded instructions, `$names` for types, functions, tables, memories, globals, locals, labels, elem and
  data segments; inline `(export)`/`(import)`; implicit types; `(module binary ...)` / `(module quote ...)`.
- MVP opcodes, sign extension, saturating truncation, bulk memory (adds the data count section when needed),
  reference types, tail calls, multi-value block types, multi-memory memargs.
- Integer, decimal and hex float literals, `inf`, `nan`, `nan:0x...`.

## Known gaps
- No SIMD (`v128` ops), threads/atomics, exceptions, GC or component model.
- No custom/name section output.
- Hex floats in the subnormal range and f32 literals at an exact tie can round one ulp off (see `num.rs`).
