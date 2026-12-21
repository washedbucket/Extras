# secp256k1.rs

## Multiples of the base point

`multiply_base` adds one entry per four bits of the scalar from a table built on first use. Entries are selected with masks over the whole row.
