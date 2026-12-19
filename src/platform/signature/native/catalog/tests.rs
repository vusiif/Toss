//! Exercise catalog selection without relying on the host's installed catalogs.
use super::*;

#[test]
fn member_tags_are_uppercase_utf16_with_leading_zeroes() {
    assert_eq!(
        member_tag(&[0, 0x0f, 0xa1, 0xbc]),
        "000FA1BC\0".encode_utf16().collect::<Vec<_>>()
    );
}

// Keep the actual WinTrust context and file hashing. Only the catalog database
// and trust decision are simulated. Fake handles must never reach WinTrust.
fn simulate(enumerate: Enumerate, verify: VerifyTrust) -> String {
    unsafe extern "system" fn info(handle: isize, out: *mut CATALOG_INFO, _: u32) -> BOOL {
        // SAFETY: verify_member provides a zeroed path in a writable structure.
        unsafe { (*out).wszCatalogFile[0] = handle as u16 };
        1
    }
    unsafe extern "system" fn release(_: isize, _: isize, _: u32) -> BOOL {
        1
    }
    let base = load_verifier().unwrap().catalog.as_ref().unwrap();
    let api = Api {
        enumerate,
        info,
        release_catalog: release,
        ..*base
    };
    let input = File::open(std::env::current_exe().unwrap()).unwrap();
    api.check(verify, &[b'x' as u16, 0], &input)
}

unsafe extern "system" fn two_matches(
    _: isize,
    _: *const u8,
    len: u32,
    _: u32,
    prev: *mut isize,
) -> isize {
    // SAFETY: advance passes the address of the initialized cursor.
    let previous = unsafe { *prev };
    if len == 32 && previous < 2 {
        previous + 1
    } else {
        0
    }
}

unsafe extern "system" fn reject(_: HWND, _: *mut GUID, _: *mut std::ffi::c_void) -> i32 {
    TRUST_E_NOSIGNATURE
}

#[test]
fn matching_catalogs_still_require_policy_success() {
    let result = simulate(two_matches, reject);
    assert_eq!(
        result,
        "not verified (no recognized catalog signature) [0x800B0100]"
    );
}

#[test]
fn a_later_catalog_can_pass_after_an_earlier_rejection() {
    unsafe extern "system" fn accept_second(
        _: HWND,
        _: *mut GUID,
        raw: *mut std::ffi::c_void,
    ) -> i32 {
        // SAFETY: verify_member supplies the catalog union and all its live buffers.
        let data = unsafe { &*raw.cast::<WINTRUST_DATA>() };
        if data.dwUnionChoice != WTD_CHOICE_CATALOG {
            return TRUST_E_NOSIGNATURE;
        }
        // SAFETY: the checked union tag selects the live WINTRUST_CATALOG_INFO.
        let input = unsafe { &*data.Anonymous.pCatalog };
        // SAFETY: the simulated info callback wrote a one-character path.
        let index = unsafe { *input.pcwszCatalogFilePath };
        if input.cbCalculatedFileHash == 32
            && input.hCatAdmin != 0
            && !input.hMemberFile.is_null()
            && index == 2
        {
            0
        } else {
            TRUST_E_NOSIGNATURE
        }
    }
    assert!(simulate(two_matches, accept_second).ends_with("[SHA-256 member hash]"));
}

#[test]
fn legacy_lookup_uses_the_sha1_member_hash() {
    unsafe extern "system" fn legacy(
        _: isize,
        _: *const u8,
        len: u32,
        _: u32,
        _: *mut isize,
    ) -> isize {
        isize::from(len == 20)
    }
    unsafe extern "system" fn accept(_: HWND, _: *mut GUID, _: *mut std::ffi::c_void) -> i32 {
        0
    }
    assert!(simulate(legacy, accept).ends_with("[SHA-1 member hash]"));
}

#[test]
fn lookup_failures_and_limits_are_not_absence() {
    unsafe extern "system" fn fail(_: isize, _: *const u8, _: u32, _: u32, _: *mut isize) -> isize {
        // SAFETY: set only the calling thread's error.
        unsafe { SetLastError(ERROR_DATABASE_FAILURE) };
        0
    }
    unsafe extern "system" fn repeat(
        _: isize,
        _: *const u8,
        _: u32,
        _: u32,
        _: *mut isize,
    ) -> isize {
        1
    }
    assert!(simulate(fail, reject).starts_with("not checked (catalog lookup error)"));
    assert_eq!(
        simulate(repeat, reject),
        "not verified (catalog inspection limit reached)"
    );
}
