//! The cryptography libarchive calls to read WinZip AES members.
//!
//! `build_support/nettle/` declares these functions to the C side. ZIP's older
//! encryption is implemented inside libarchive and needs nothing from here.

use std::ffi::c_uint;

use aes::cipher::{Array, BlockCipherEncrypt, KeyInit};
use aes::{Aes128, Aes192, Aes256};
use hmac::{Hmac, Mac};
use sha1::Sha1;

type HmacSha1 = Hmac<Sha1>;

/// Mirrors `struct hmac_sha1_ctx`. libarchive clears it with `memset` instead
/// of running a destructor. That leaks nothing: the Rust state owns no heap
/// memory, and its destructor would only overwrite these bytes too.
#[repr(C)]
pub struct HmacContext([u64; 32]);

const _: () = {
    assert!(size_of::<HmacSha1>() <= size_of::<HmacContext>());
    assert!(align_of::<HmacSha1>() <= align_of::<HmacContext>());
};

/// Empty input may come with a null pointer, which a slice does not allow.
///
/// # Safety
///
/// `data` must be readable for `length` bytes unless `length` is zero.
unsafe fn bytes<'a>(data: *const u8, length: usize) -> &'a [u8] {
    if length == 0 {
        &[]
    } else {
        // SAFETY: guaranteed by the caller.
        unsafe { std::slice::from_raw_parts(data, length) }
    }
}

/// # Safety
///
/// `key` must be readable for `key_length` bytes, `src` readable and `dst`
/// writable for `length` bytes. The two may overlap.
#[unsafe(no_mangle)]
unsafe extern "C" fn toss_zip_aes_encrypt(
    key: *const u8,
    key_length: usize,
    length: usize,
    dst: *mut u8,
    src: *const u8,
) {
    /// # Safety
    ///
    /// `src` must be readable and `dst` writable for `blocks * 16` bytes.
    /// The two buffers may overlap.
    unsafe fn encrypt_blocks<C: KeyInit + BlockCipherEncrypt>(
        key: &[u8],
        blocks: usize,
        dst: *mut u8,
        src: *const u8,
    ) {
        let cipher = C::new_from_slice(key).expect("the caller matched the key length");
        let mut data = Array::default();
        for offset in (0..blocks).map(|block| block * 16) {
            // SAFETY: the offset leaves a whole block inside both buffers, and
            // byte arrays have no alignment requirement.
            let mut block = unsafe { src.add(offset).cast::<[u8; 16]>().read() };
            data.copy_from_slice(&block);
            cipher.encrypt_block(&mut data);
            block.copy_from_slice(&data);
            // SAFETY: as above, for the output buffer.
            unsafe { dst.add(offset).cast::<[u8; 16]>().write(block) };
        }
    }

    let blocks = length / 16;
    if blocks == 0 {
        return;
    }

    // SAFETY: guaranteed by the caller.
    let key = unsafe { bytes(key, key_length) };
    // SAFETY: `blocks * 16 <= length`, and the caller guarantees both buffers
    // cover `length` bytes.
    unsafe {
        match key_length {
            16 => encrypt_blocks::<Aes128>(key, blocks, dst, src),
            24 => encrypt_blocks::<Aes192>(key, blocks, dst, src),
            _ => encrypt_blocks::<Aes256>(key, blocks, dst, src),
        }
    }
}

/// # Safety
///
/// Every pointer must be valid for the length passed with it.
#[unsafe(no_mangle)]
unsafe extern "C" fn toss_zip_pbkdf2_hmac_sha1(
    key_length: usize,
    key: *const u8,
    iterations: c_uint,
    salt_length: usize,
    salt: *const u8,
    length: usize,
    dst: *mut u8,
) {
    if length == 0 {
        return;
    }
    // SAFETY: guaranteed by the caller, which passes separate buffers.
    let (key, salt, derived) = unsafe {
        (
            bytes(key, key_length),
            bytes(salt, salt_length),
            std::slice::from_raw_parts_mut(dst, length),
        )
    };
    pbkdf2::pbkdf2_hmac::<Sha1>(key, salt, iterations, derived);
}

/// # Safety
///
/// `context` must be writable and `key` readable for `length` bytes.
#[unsafe(no_mangle)]
unsafe extern "C" fn toss_zip_hmac_sha1_set_key(
    context: *mut HmacContext,
    length: usize,
    key: *const u8,
) {
    // SAFETY: guaranteed by the caller. The assertions above prove the state
    // fits, and old state may be overwritten without running its destructor.
    unsafe {
        let state = <HmacSha1 as KeyInit>::new_from_slice(bytes(key, length))
            .expect("HMAC accepts a key of any length");
        context.cast::<HmacSha1>().write(state);
    }
}

/// # Safety
///
/// `context` must have been set up by [`toss_zip_hmac_sha1_set_key`], and
/// `data` must be readable for `length` bytes.
#[unsafe(no_mangle)]
unsafe extern "C" fn toss_zip_hmac_sha1_update(
    context: *mut HmacContext,
    length: usize,
    data: *const u8,
) {
    // SAFETY: guaranteed by the caller.
    unsafe { (*context.cast::<HmacSha1>()).update(bytes(data, length)) };
}

/// # Safety
///
/// `context` must have been set up by [`toss_zip_hmac_sha1_set_key`], and
/// `digest` must be writable for `length` bytes. This consumes the state, so
/// the context needs a new key before it is used again.
#[unsafe(no_mangle)]
unsafe extern "C" fn toss_zip_hmac_sha1_digest(
    context: *mut HmacContext,
    length: usize,
    digest: *mut u8,
) {
    // SAFETY: guaranteed by the caller. A SHA-1 digest has 20 bytes, and no
    // more than `length` of them are written.
    unsafe {
        let result = context.cast::<HmacSha1>().read().finalize().into_bytes();
        std::ptr::copy_nonoverlapping(result.as_ptr(), digest, length.min(result.len()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn aes_matches_the_fips_197_vectors_for_every_key_size() {
        let plain = hex("00112233445566778899aabbccddeeff");
        let key: Vec<u8> = (0..32).collect();
        for (length, expected) in [
            (16, "69c4e0d86a7b0430d8cdb78070b4c55a"),
            (24, "dda97ca4864cdfe06eaf70a0ec0d7191"),
            (32, "8ea2b7ca516745bfeafc49904b496089"),
        ] {
            let mut output = [0_u8; 16];
            // SAFETY: every pointer covers the length passed with it.
            unsafe {
                toss_zip_aes_encrypt(
                    key.as_ptr(),
                    length,
                    16,
                    output.as_mut_ptr(),
                    plain.as_ptr(),
                );
            }
            assert_eq!(output.as_slice(), hex(expected), "AES-{}", length * 8);
        }
    }

    #[test]
    fn aes_encrypts_multiple_blocks_in_place() {
        let plain = hex("00112233445566778899aabbccddeeff");
        let expected = hex("69c4e0d86a7b0430d8cdb78070b4c55a");
        let key: Vec<u8> = (0..16).collect();
        let mut buffer = [plain.as_slice(), plain.as_slice(), &[0xAA, 0x55]].concat();
        // SAFETY: buffer covers all 34 bytes; the trailing partial block is untouched.
        unsafe {
            toss_zip_aes_encrypt(
                key.as_ptr(),
                key.len(),
                buffer.len(),
                buffer.as_mut_ptr(),
                buffer.as_ptr(),
            );
        }
        assert_eq!(&buffer[..16], expected.as_slice());
        assert_eq!(&buffer[16..32], expected.as_slice());
        assert_eq!(&buffer[32..], &[0xAA, 0x55]);
    }

    #[test]
    fn pbkdf2_matches_the_rfc_6070_vector() {
        let mut output = [0_u8; 20];
        // SAFETY: every pointer covers the length passed with it.
        unsafe {
            toss_zip_pbkdf2_hmac_sha1(
                8,
                b"password".as_ptr(),
                4096,
                4,
                b"salt".as_ptr(),
                output.len(),
                output.as_mut_ptr(),
            );
        }
        assert_eq!(
            output.as_slice(),
            hex("4b007901b765489abead49d926f721d065a429c1")
        );
    }

    #[test]
    fn hmac_matches_the_rfc_2202_vector_when_fed_in_pieces() {
        let mut context = HmacContext([0; 32]);
        let mut output = [0_u8; 20];
        // SAFETY: the context is live and every pointer covers its length.
        unsafe {
            toss_zip_hmac_sha1_set_key(&mut context, 4, b"Jefe".as_ptr());
            for part in [&b"what do ya want "[..], b"", b"for nothing?"] {
                toss_zip_hmac_sha1_update(&mut context, part.len(), part.as_ptr());
            }
            toss_zip_hmac_sha1_digest(&mut context, output.len(), output.as_mut_ptr());
        }
        assert_eq!(
            output.as_slice(),
            hex("effcdf6ae5eb2fa2d27416d5f184df9c259a7c79")
        );
    }
}
