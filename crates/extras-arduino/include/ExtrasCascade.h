/* Hashes, key exchange and signatures from the Cascade extras crates, for boards without an operating system.
 * Every output buffer is the caller's; sizes are in bytes. */
#ifndef EXTRAS_CASCADE_H
#define EXTRAS_CASCADE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

void extras_sha256(const uint8_t *data, size_t len, uint8_t out[32]);
void extras_sha512(const uint8_t *data, size_t len, uint8_t out[64]);
void extras_blake2b_512(const uint8_t *data, size_t len, uint8_t out[64]);
void extras_keccak256(const uint8_t *data, size_t len, uint8_t out[32]);
void extras_x25519_public(const uint8_t secret[32], uint8_t out[32]);
int extras_x25519_shared(const uint8_t secret[32], const uint8_t other[32], uint8_t out[32]);
void extras_ed25519_public(const uint8_t seed[32], uint8_t out[32]);
void extras_ed25519_sign(const uint8_t seed[32], const uint8_t *message, size_t len, uint8_t out[64]);
int extras_ed25519_verify(const uint8_t public_key[32], const uint8_t *message, size_t len, const uint8_t signature[64]);

#ifdef __cplusplus
}
#endif

#endif
