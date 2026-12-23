/* See README.md. */
#ifndef TOSS_NETTLE_PBKDF2_H
#define TOSS_NETTLE_PBKDF2_H

#include <stddef.h>
#include <stdint.h>

void toss_zip_pbkdf2_hmac_sha1(size_t key_length, const uint8_t *key,
    unsigned iterations, size_t salt_length, const uint8_t *salt,
    size_t length, uint8_t *dst);

#define pbkdf2_hmac_sha1 toss_zip_pbkdf2_hmac_sha1

#endif
