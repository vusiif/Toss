//! Look up a PE in installed catalogs, then verify the member under Authenticode.
//! Catalog membership alone never establishes trust.

use super::*;
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_SHA1_ALGORITHM, BCRYPT_SHA256_ALGORITHM, CERT_STRONG_SIGN_PARA, Catalog::CATALOG_INFO,
};
use windows_sys::core::{BOOL, PCWSTR};

type Acquire = unsafe extern "system" fn(
    *mut isize,
    *const GUID,
    PCWSTR,
    *const CERT_STRONG_SIGN_PARA,
    u32,
) -> BOOL;
type HashFile = unsafe extern "system" fn(isize, HANDLE, *mut u32, *mut u8, u32) -> BOOL;
type Enumerate = unsafe extern "system" fn(isize, *const u8, u32, u32, *mut isize) -> isize;
type Info = unsafe extern "system" fn(isize, *mut CATALOG_INFO, u32) -> BOOL;
type ReleaseCatalog = unsafe extern "system" fn(isize, isize, u32) -> BOOL;
type ReleaseAdmin = unsafe extern "system" fn(isize, u32) -> BOOL;

pub(super) struct Api {
    acquire: Acquire,
    hash: HashFile,
    enumerate: Enumerate,
    info: Info,
    release_catalog: ReleaseCatalog,
    release_admin: ReleaseAdmin,
}

const MAX_CATALOGS: usize = 16;

impl Api {
    // SAFETY: module must be the retained system WinTrust DLL.
    pub(super) unsafe fn load(module: HMODULE) -> Option<Self> {
        macro_rules! resolve {
            ($name:literal, $ty:ty) => {{
                // SAFETY: signatures match mscat.h. Missing exports only disable catalog checks.
                unsafe {
                    let proc = GetProcAddress(module, s!($name))?;
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(proc)
                }
            }};
        }
        Some(Self {
            acquire: resolve!("CryptCATAdminAcquireContext2", Acquire),
            hash: resolve!("CryptCATAdminCalcHashFromFileHandle2", HashFile),
            enumerate: resolve!("CryptCATAdminEnumCatalogFromHash", Enumerate),
            info: resolve!("CryptCATCatalogInfoFromContext", Info),
            release_catalog: resolve!("CryptCATAdminReleaseCatalogContext", ReleaseCatalog),
            release_admin: resolve!("CryptCATAdminReleaseContext", ReleaseAdmin),
        })
    }

    pub(super) fn check(&self, verify: VerifyTrust, path: &[u16], file: &File) -> String {
        let mut issue = None;
        for (algorithm, size, label) in [
            (BCRYPT_SHA256_ALGORITHM, 32, "SHA-256"),
            (BCRYPT_SHA1_ALGORITHM, 20, "SHA-1"),
        ] {
            match self.search(algorithm, size, verify, path, file) {
                Ok(true) => {
                    return format!("{} [{label} member hash]", describe(0, WTD_CHOICE_CATALOG));
                }
                Ok(false) => (),
                Err(reason) => {
                    issue.get_or_insert(reason);
                }
            }
        }
        issue.unwrap_or_else(|| "not found (no matching local catalog)".into())
    }

    fn search(
        &self,
        algorithm: PCWSTR,
        size: usize,
        verify: VerifyTrust,
        path: &[u16],
        mut file: &File,
    ) -> Result<bool, String> {
        let mut admin = 0;
        // SAFETY: the caller supplies a static CNG name. A null subsystem searches
        // the installed catalogs globally. No catalogs are added or modified.
        if unsafe { (self.acquire)(&mut admin, std::ptr::null(), algorithm, std::ptr::null(), 0) }
            == 0
        {
            return Err(last_error("catalog context"));
        }
        let mut cursor = Cursor {
            api: self,
            admin,
            current: 0,
        };
        let mut hash = [0u8; 32];
        let mut len = hash.len() as u32;
        file.rewind()
            .map_err(|_| "not checked (file unavailable)")?;
        // SAFETY: live read handle, matching admin context and writable buffer of len bytes.
        if unsafe { (self.hash)(admin, file.as_raw_handle(), &mut len, hash.as_mut_ptr(), 0) } == 0
        {
            return Err(last_error("catalog hash"));
        }
        if len as usize != size {
            return Err("not checked (unexpected catalog hash size)".into());
        }
        let hash = &mut hash[..size];
        let tag = member_tag(hash);
        let mut issue = None;
        for _ in 0..MAX_CATALOGS {
            if !cursor.advance(hash)? {
                return issue.map_or(Ok(false), Err);
            }
            match cursor.verify_member(verify, path, file, hash, &tag) {
                Ok(()) => return Ok(true),
                Err(reason) => {
                    issue.get_or_insert(reason);
                }
            }
        }
        Err("not verified (catalog inspection limit reached)".into())
    }
}

struct Cursor<'a> {
    api: &'a Api,
    admin: isize,
    current: isize,
}

impl Cursor<'_> {
    fn advance(&mut self, hash: &[u8]) -> Result<bool, String> {
        // SAFETY: mscat.h specifies an initially null cursor. Each enumeration
        // consumes the previous context, including the final call returning null.
        unsafe {
            SetLastError(ERROR_SUCCESS);
            self.current = (self.api.enumerate)(
                self.admin,
                hash.as_ptr(),
                hash.len() as u32,
                0,
                &mut self.current,
            );
            if self.current != 0 {
                return Ok(true);
            }
            match GetLastError() {
                ERROR_SUCCESS | ERROR_NOT_FOUND | ERROR_NO_MORE_ITEMS => Ok(false),
                code => Err(format!("not checked (catalog lookup error) [0x{code:08X}]")),
            }
        }
    }

    fn verify_member(
        &self,
        verify: VerifyTrust,
        path: &[u16],
        mut file: &File,
        hash: &mut [u8],
        tag: &[u16],
    ) -> Result<(), String> {
        let mut info = CATALOG_INFO {
            cbStruct: size_of::<CATALOG_INFO>() as u32,
            ..Default::default()
        };
        // SAFETY: current belongs to this live enumeration and info is writable.
        if unsafe { (self.api.info)(self.current, &mut info, 0) } == 0 {
            return Err(last_error("catalog information"));
        }
        if info.wszCatalogFile[0] == 0 || !info.wszCatalogFile.contains(&0) {
            return Err("not checked (invalid catalog path)".into());
        }
        file.rewind()
            .map_err(|_| "not checked (file unavailable)")?;
        let mut input = WINTRUST_CATALOG_INFO {
            cbStruct: size_of::<WINTRUST_CATALOG_INFO>() as u32,
            pcwszCatalogFilePath: info.wszCatalogFile.as_ptr(),
            pcwszMemberTag: tag.as_ptr(),
            pcwszMemberFilePath: path.as_ptr(),
            hMemberFile: file.as_raw_handle(),
            pbCalculatedFileHash: hash.as_mut_ptr(),
            cbCalculatedFileHash: hash.len() as u32,
            hCatAdmin: self.admin,
            ..Default::default()
        };
        let mut data = offline_policy(WTD_CHOICE_CATALOG);
        data.Anonymous = WINTRUST_DATA_0 {
            pCatalog: &mut input,
        };
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        // SAFETY: both paths and the tag are NUL-terminated. All buffers and
        // handles remain live until this synchronous, stateless call returns.
        let code = unsafe { verify(INVALID_HANDLE_VALUE, &mut action, (&raw mut data).cast()) };
        if code == 0 {
            Ok(())
        } else {
            Err(describe(code, WTD_CHOICE_CATALOG))
        }
    }
}

impl Drop for Cursor<'_> {
    fn drop(&mut self) {
        // SAFETY: only early exits leave an outstanding catalog context.
        unsafe {
            if self.current != 0 {
                (self.api.release_catalog)(self.admin, self.current, 0);
            }
            (self.api.release_admin)(self.admin, 0);
        }
    }
}

fn last_error(step: &str) -> String {
    // SAFETY: read this thread's last error immediately after the failed call.
    let code = unsafe { GetLastError() };
    format!("not checked ({step} error) [0x{code:08X}]")
}

fn member_tag(hash: &[u8]) -> Vec<u16> {
    const HEX: &[u8] = b"0123456789ABCDEF";
    hash.iter()
        .flat_map(|&b| [HEX[(b >> 4) as usize] as u16, HEX[(b & 15) as usize] as u16])
        .chain([0])
        .collect()
}

#[cfg(test)]
mod tests;
