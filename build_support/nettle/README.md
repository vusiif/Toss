# ZIP decryption headers

libarchive can only decrypt WinZip AES members when it is built against a
crypto library. It supports Nettle through a small, stable set of functions,
so these headers declare just that set. They are written for Toss and contain
no Nettle code.

The functions are implemented in Rust, in
`src/backend/archive/libarchive/crypto.rs`, on top of the RustCrypto `aes`,
`hmac`, `pbkdf2` and `sha1` crates. This leaves the vendored libarchive source
unmodified and gives Windows and Linux the same implementation.
