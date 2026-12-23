/* See README.md. */
#ifndef TOSS_NETTLE_AES_H
#define TOSS_NETTLE_AES_H

#include <stddef.h>
#include <stdint.h>
#include <string.h>

#define AES_BLOCK_SIZE 16
#define AES128_KEY_SIZE 16
#define AES192_KEY_SIZE 24
#define AES256_KEY_SIZE 32

struct aes128_ctx { uint8_t key[AES128_KEY_SIZE]; };
struct aes192_ctx { uint8_t key[AES192_KEY_SIZE]; };
struct aes256_ctx { uint8_t key[AES256_KEY_SIZE]; };

/* `length` must be a multiple of the 16-byte block. */
void toss_zip_aes_encrypt(const uint8_t *key, size_t key_length, size_t length,
    uint8_t *dst, const uint8_t *src);

#define TOSS_AES(bits)                                                        \
	static inline void aes##bits##_set_encrypt_key(                       \
	    struct aes##bits##_ctx *ctx, const uint8_t *key)                  \
	{                                                                     \
		memcpy(ctx->key, key, sizeof(ctx->key));                      \
	}                                                                     \
	static inline void aes##bits##_encrypt(                               \
	    const struct aes##bits##_ctx *ctx, size_t length, uint8_t *dst,   \
	    const uint8_t *src)                                               \
	{                                                                     \
		toss_zip_aes_encrypt(ctx->key, sizeof(ctx->key), length, dst, \
		    src);                                                     \
	}

TOSS_AES(128)
TOSS_AES(192)
TOSS_AES(256)
#undef TOSS_AES

#endif
