//! Offline Authenticode policy for embedded PE signatures only.

use std::fs::File;
use std::path::Path;

#[cfg(not(windows))]
pub(crate) fn verify(_path: &Path, _file: &File) -> String {
    "not checked (requires Windows)".into()
}

#[cfg(windows)]
pub(crate) use native::verify;

#[cfg(windows)]
mod native {
    use super::*;
    use std::io::Seek;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Security::WinTrust::*;
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    use windows_sys::core::{GUID, s, w};

    type VerifyTrust = unsafe extern "system" fn(HWND, *mut GUID, *mut std::ffi::c_void) -> i32;

    fn load_verifier() -> Option<VerifyTrust> {
        // Keep ordinary info and other verbs independent of WinTrust. Retain
        // one module reference for the lifetime of the cached function pointer.
        static VERIFY: OnceLock<Option<VerifyTrust>> = OnceLock::new();
        *VERIFY.get_or_init(|| {
            // SAFETY: fixed NUL-terminated names, System32-only search. The ABI
            // matches WinVerifyTrust in wintrust.h (LONG, not BOOL).
            unsafe {
                let module = LoadLibraryExW(
                    w!("wintrust.dll"),
                    std::ptr::null_mut(),
                    LOAD_LIBRARY_SEARCH_SYSTEM32,
                );
                if module.is_null() {
                    return None;
                }
                let proc = GetProcAddress(module, s!("WinVerifyTrust"))?;
                Some(std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    VerifyTrust,
                >(proc))
            }
        })
    }

    pub(crate) fn verify(path: &Path, mut file: &File) -> String {
        let Some(verify_trust) = load_verifier() else {
            return "not checked (Windows trust provider unavailable)".into();
        };
        let Ok(path) = std::path::absolute(path) else {
            return "not checked (path unavailable)".into();
        };
        if file.rewind().is_err() {
            return "not checked (file unavailable)".into();
        }
        let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut input = WINTRUST_FILE_INFO {
            cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
            pcwszFilePath: wide.as_ptr(),
            hFile: file.as_raw_handle(),
            pgKnownSubject: std::ptr::null_mut(),
        };
        let mut data = offline_policy();
        data.Anonymous = WINTRUST_DATA_0 { pFile: &mut input };
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        // SAFETY: the NUL-terminated path, original read handle and all nested
        // pointers live through this synchronous call. IGNORE retains no state.
        let code =
            unsafe { verify_trust(INVALID_HANDLE_VALUE, &mut action, (&raw mut data).cast()) };
        describe(code)
    }

    fn offline_policy() -> WINTRUST_DATA {
        WINTRUST_DATA {
            cbStruct: size_of::<WINTRUST_DATA>() as u32,
            dwUIChoice: WTD_UI_NONE,
            fdwRevocationChecks: WTD_REVOKE_NONE,
            dwUnionChoice: WTD_CHOICE_FILE,
            dwStateAction: WTD_STATEACTION_IGNORE,
            // Disabling revocation alone does not prevent URL retrieval.
            dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL
                | WTD_REVOCATION_CHECK_NONE
                | WTD_DISABLE_MD2_MD4,
            ..Default::default()
        }
    }

    fn describe(code: i32) -> String {
        // WinVerifyTrust returns a LONG. Only zero means policy success.
        let reason = match code {
            0 => return "verified (Windows offline policy, revocation not checked)".into(),
            TRUST_E_BAD_DIGEST => "failed (digest mismatch)",
            TRUST_E_EXPLICIT_DISTRUST => "failed (explicit distrust)",
            CERT_E_REVOKED => "failed (certificate revoked)",
            CERT_E_EXPIRED => "failed (certificate outside validity period)",
            CERT_E_UNTRUSTEDROOT => "not verified (untrusted root)",
            CERT_E_CHAINING => "not verified (incomplete chain)",
            CRYPT_E_REVOCATION_OFFLINE | CERT_E_REVOCATION_FAILURE => {
                "not verified (revocation unknown)"
            }
            TRUST_E_NOSIGNATURE => "not verified (no recognized embedded signature)",
            TRUST_E_PROVIDER_UNKNOWN => "not verified (trust provider unavailable)",
            _ => "not verified (Windows policy or provider error)",
        };
        format!("{reason} [0x{:08X}]", code as u32)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn policy_disables_ui_and_network_retrieval() {
            let policy = offline_policy();
            assert_eq!(policy.dwUIChoice, WTD_UI_NONE);
            assert_eq!(policy.dwUnionChoice, WTD_CHOICE_FILE);
            assert_eq!(policy.fdwRevocationChecks, WTD_REVOKE_NONE);
            assert_ne!(policy.dwProvFlags & WTD_CACHE_ONLY_URL_RETRIEVAL, 0);
            assert_ne!(policy.dwProvFlags & WTD_REVOCATION_CHECK_NONE, 0);
        }

        #[test]
        fn only_zero_passes_and_failures_keep_the_native_code() {
            assert_eq!(
                describe(0),
                "verified (Windows offline policy, revocation not checked)"
            );
            for (code, label) in [
                (TRUST_E_BAD_DIGEST, "digest mismatch"),
                (CERT_E_CHAINING, "incomplete chain"),
                (CERT_E_UNTRUSTEDROOT, "untrusted root"),
                (TRUST_E_NOSIGNATURE, "no recognized embedded signature"),
                (1, "not verified"),
                (-1, "not verified"),
            ] {
                let text = describe(code);
                assert!(text.contains(label) && !text.starts_with("verified"));
                assert!(text.ends_with(&format!("[0x{:08X}]", code as u32)));
            }
        }
    }
}
