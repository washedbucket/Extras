# rsa.rs

## Signing speed

A key read from PKCS #1 or PKCS #8 keeps its primes and signs with the Chinese remainder theorem, about four times less work than one exponentiation modulo n. Every signature is still checked with the public exponent before it is returned, so a faulty half cannot leak the key. A key built from n, e and d only signs without the primes. The public exponent is public, so its exponentiation walks only its own bits.
