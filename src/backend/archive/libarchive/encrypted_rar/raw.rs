//! Declarations of `shim.cpp`. Keep both in step.

use std::ffi::{c_char, c_int, c_void};
use std::marker::{PhantomData, PhantomPinned};

/// An open archive, owned by C++.
#[repr(C)]
pub struct Rar {
    _data: [u8; 0],
    _marker: PhantomData<(*mut u8, PhantomPinned)>,
}

#[repr(C)]
pub struct Source {
    pub context: *mut c_void,
    pub read: extern "C" fn(*mut c_void, u64, *mut c_void, usize) -> isize,
    pub size: u64,
}

#[repr(C)]
pub struct Limits {
    pub dictionary_bytes: u64,
    pub file_bytes: u64,
    pub total_bytes: u64,
    pub entries: usize,
}

#[repr(C)]
pub struct Entry {
    pub name: *const c_char,
    pub name_length: usize,
    pub size: u64,
    pub has_size: u8,
    pub is_directory: u8,
    pub is_link: u8,
    pub is_encrypted: u8,
    pub is_solid: u8,
    pub has_checksum: u8,
}

#[repr(C)]
pub struct Visitor {
    pub context: *mut c_void,
    pub begin: extern "C" fn(*mut c_void, usize) -> c_int,
    pub write: extern "C" fn(*mut c_void, *const c_void, usize) -> c_int,
    pub end: extern "C" fn(*mut c_void, usize) -> c_int,
}

unsafe extern "C" {
    pub fn toss_rar_open(
        source: *const Source,
        password: *const c_char,
        password_length: usize,
        limits: *const Limits,
        out: *mut *mut Rar,
        text: *mut c_char,
        text_capacity: usize,
    ) -> u32;
    pub fn toss_rar_close(archive: *mut Rar);
    pub fn toss_rar_needs_password(archive: *const Rar) -> c_int;
    pub fn toss_rar_has_encrypted_headers(archive: *const Rar) -> c_int;
    pub fn toss_rar_is_version_5(archive: *const Rar) -> c_int;
    pub fn toss_rar_count(archive: *const Rar) -> usize;
    pub fn toss_rar_entry_at(archive: *const Rar, index: usize, out: *mut Entry);
    pub fn toss_rar_decode(
        archive: *mut Rar,
        visitor: *const Visitor,
        text: *mut c_char,
        text_capacity: usize,
    ) -> u32;
}
