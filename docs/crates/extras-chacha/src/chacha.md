# chacha.rs

## Four blocks at once

Runs of 256 bytes or more make four key stream blocks side by side, with SSE2 on x86-64 and plain arrays elsewhere. The rest goes one block at a time.
