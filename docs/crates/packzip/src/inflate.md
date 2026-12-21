# inflate.rs

DEFLATE (RFC 1951) decoder with every length and distance checked, and a caller-given output limit.

## Speed

- The bit buffer is refilled eight bytes at a time.
- Codes of at most 11 bits are decoded with one table lookup; longer codes are read bit by bit.
- Runs of literals are decoded without returning to the outer loop.
- Matches are copied in blocks, and a distance of one is a fill.
