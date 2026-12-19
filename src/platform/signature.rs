//! Offline Windows trust checks for PE images and MSI packages.

use std::fs::File;
use std::path::Path;

pub(crate) struct Report {
    pub(crate) embedded: String,
    pub(crate) catalog: String,
}

pub(crate) fn verify(path: &Path, file: &File, certificate: Option<bool>) -> Report {
    let embedded = match certificate {
        Some(true) => None,
        Some(false) => Some("not found (no embedded certificate table)"),
        None => Some("not checked (unreadable certificate table)"),
    };
    let unavailable = |reason: &str| Report {
        embedded: embedded.unwrap_or(reason).into(),
        catalog: reason.into(),
    };
    #[cfg(not(windows))]
    {
        let _ = (path, file);
        unavailable("not checked (requires Windows)")
    }
    #[cfg(windows)]
    {
        let (provider, wide) = match native::prepare(path) {
            Ok(input) => input,
            Err(reason) => return unavailable(reason),
        };
        Report {
            embedded: embedded.map_or_else(|| provider.embedded(&wide, file, None), String::from),
            catalog: provider.catalog(&wide, file),
        }
    }
}

#[cfg(not(windows))]
pub(crate) fn verify_msi(_path: &Path, _file: &File) -> String {
    "not checked (requires Windows)".into()
}

#[cfg(windows)]
pub(crate) fn verify_msi(path: &Path, file: &File) -> String {
    use windows_sys::core::GUID;
    // The MSI SIP subject identifier differs from the database CLSID.
    // Select the package provider even when the extension has changed.
    const MSI_SUBJECT: GUID = GUID::from_u128(0x000c10f1_0000_0000_c000_000000000046);
    match native::prepare(path) {
        Ok((provider, wide)) => provider.embedded(&wide, file, Some(MSI_SUBJECT)),
        Err(reason) => reason.into(),
    }
}

#[cfg(windows)]
mod native {
    mod catalog;

    use super::*;
    use std::io::Seek;
    use std::os::windows::io::AsRawHandle;
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Security::WinTrust::*;
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    use windows_sys::core::{GUID, s, w};

    type VerifyTrust = unsafe extern "system" fn(HWND, *mut GUID, *mut std::ffi::c_void) -> i32;

    pub(super) struct Provider {
        verify: VerifyTrust,
        catalog: Option<catalog::Api>,
    }

    pub(super) fn prepare(path: &Path) -> Result<(&'static Provider, Vec<u16>), &'static str> {
        use std::os::windows::ffi::OsStrExt;
        let provider = load_verifier().ok_or("not checked (Windows trust provider unavailable)")?;
        let path = std::path::absolute(path).map_err(|_| "not checked (path unavailable)")?;
        Ok((
            provider,
            path.as_os_str().encode_wide().chain([0]).collect(),
        ))
    }

    pub(super) fn load_verifier() -> Option<&'static Provider> {
        // Keep ordinary info and other verbs independent of WinTrust. Retain
        // one module reference for the lifetime of the cached function pointer.
        static VERIFY: OnceLock<Option<Provider>> = OnceLock::new();
        VERIFY
            .get_or_init(|| {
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
                    let verify = std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        VerifyTrust,
                    >(proc);
                    Some(Provider {
                        verify,
                        catalog: catalog::Api::load(module),
                    })
                }
            })
            .as_ref()
    }

    impl Provider {
        pub(super) fn embedded(
            &self,
            wide: &[u16],
            mut file: &File,
            mut subject: Option<GUID>,
        ) -> String {
            if file.rewind().is_err() {
                return "not checked (file unavailable)".into();
            }
            let mut input = WINTRUST_FILE_INFO {
                cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
                pcwszFilePath: wide.as_ptr(),
                hFile: file.as_raw_handle(),
                pgKnownSubject: subject
                    .as_mut()
                    .map_or(std::ptr::null_mut(), std::ptr::from_mut),
            };
            let mut data = offline_policy(WTD_CHOICE_FILE);
            data.Anonymous = WINTRUST_DATA_0 { pFile: &mut input };
            let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
            // SAFETY: the NUL-terminated path, original read handle and all nested
            // pointers live through this synchronous call. IGNORE retains no state.
            let code =
                unsafe { (self.verify)(INVALID_HANDLE_VALUE, &mut action, (&raw mut data).cast()) };
            describe(code, WTD_CHOICE_FILE)
        }

        pub(super) fn catalog(&self, wide: &[u16], file: &File) -> String {
            match &self.catalog {
                Some(api) => api.check(self.verify, wide, file),
                None => "not checked (Windows catalog API unavailable)".into(),
            }
        }
    }

    fn offline_policy(choice: u32) -> WINTRUST_DATA {
        WINTRUST_DATA {
            cbStruct: size_of::<WINTRUST_DATA>() as u32,
            dwUIChoice: WTD_UI_NONE,
            fdwRevocationChecks: WTD_REVOKE_NONE,
            dwUnionChoice: choice,
            dwStateAction: WTD_STATEACTION_IGNORE,
            // Disabling revocation alone does not prevent URL retrieval.
            dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL
                | WTD_REVOCATION_CHECK_NONE
                | WTD_DISABLE_MD2_MD4,
            ..Default::default()
        }
    }

    fn describe(code: i32, choice: u32) -> String {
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
            TRUST_E_NOSIGNATURE if choice == WTD_CHOICE_CATALOG => {
                "not verified (no recognized catalog signature)"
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
            for choice in [WTD_CHOICE_FILE, WTD_CHOICE_CATALOG] {
                let policy = offline_policy(choice);
                assert_eq!(policy.dwUIChoice, WTD_UI_NONE);
                assert_eq!(policy.dwUnionChoice, choice);
                assert_eq!(policy.fdwRevocationChecks, WTD_REVOKE_NONE);
                assert_ne!(policy.dwProvFlags & WTD_CACHE_ONLY_URL_RETRIEVAL, 0);
                assert_ne!(policy.dwProvFlags & WTD_REVOCATION_CHECK_NONE, 0);
            }
        }

        #[test]
        fn only_zero_passes_and_failures_keep_the_native_code() {
            assert_eq!(
                describe(0, WTD_CHOICE_FILE),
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
                let text = describe(code, WTD_CHOICE_FILE);
                assert!(text.contains(label) && !text.starts_with("verified"));
                assert!(text.ends_with(&format!("[0x{:08X}]", code as u32)));
            }
        }
    }
}
