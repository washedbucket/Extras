# crc32.rs

CRC-32 (the polynomial of ZIP, gzip and PNG). Eight bytes are processed per step with eight lookup tables built at
compile time; the last bytes are processed one at a time.

On x86-64 with PCLMULQDQ, inputs of 128 bytes or more are folded 64 bytes at a time with carry-less multiplies and reduced once (Barrett); the tail and other processors use the eight-byte table.
