/* See README.md. */
#ifndef TOSS_NETTLE_HMAC_H
#define TOSS_NETTLE_HMAC_H

#include <stddef.h>
#include <stdint.h>

#define SHA1_DIGEST_SIZE 20

/* Holds the Rust HMAC state, which owns no heap memory and can be
 * discarded without cleanup. crypto.rs asserts the size and alignment. */
struct hmac_sha1_ctx { uint64_t state[32]; };

void toss_zip_hmac_sha1_set_key(struct hmac_sha1_ctx *ctx, size_t length,
    const uint8_t *key);
void toss_zip_hmac_sha1_update(struct hmac_sha1_ctx *ctx, size_t length,
    const uint8_t *data);
void toss_zip_hmac_sha1_digest(struct hmac_sha1_ctx *ctx, size_t length,
    uint8_t *digest);

#define hmac_sha1_set_key toss_zip_hmac_sha1_set_key
#define hmac_sha1_update toss_zip_hmac_sha1_update
#define hmac_sha1_digest toss_zip_hmac_sha1_digest

#endif
