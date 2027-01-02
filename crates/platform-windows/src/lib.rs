#![cfg(windows)]

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr;
use windows_sys::Win32::Foundation::E_UNEXPECTED;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_Downloads, FOLDERID_Screenshots, SHGetKnownFolderPath,
};

pub enum KnownFolder {
    Downloads,
    Screenshots,
}

/// Resolves the current user's configured location, including redirected folders.
pub fn known_folder(folder: KnownFolder) -> Result<PathBuf, i32> {
    let id = match folder {
        KnownFolder::Downloads => &FOLDERID_Downloads,
        KnownFolder::Screenshots => &FOLDERID_Screenshots,
    };
    let mut path = ptr::null_mut();
    // The null token selects the current user. The Shell owns the allocation
    // until we take it and must free it even if the HRESULT indicates failure.
    let result = unsafe { SHGetKnownFolderPath(id, 0, ptr::null_mut(), &mut path) };
    let path = ShellPath(path);
    if result < 0 {
        return Err(result);
    }
    if path.0.is_null() {
        return Err(E_UNEXPECTED);
    }

    // A successful call returns a null-terminated string.
    let len = (0..)
        .find(|&index| unsafe { *path.0.add(index) == 0 })
        .unwrap();
    let units = unsafe { std::slice::from_raw_parts(path.0, len) };
    Ok(PathBuf::from(OsString::from_wide(units)))
}

struct ShellPath(*mut u16);

impl Drop for ShellPath {
    fn drop(&mut self) {
        // CoTaskMemFree accepts a null pointer.
        unsafe { CoTaskMemFree(self.0.cast()) }
    }
}
