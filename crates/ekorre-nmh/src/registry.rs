//! The default value of one registry key, which is how Windows browsers find a manifest.
#![allow(unsafe_code)]

use std::{ffi::OsStr, io, os::windows::ffi::OsStrExt, path::Path, ptr};

use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
    System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_SZ, RRF_RT_REG_SZ, RegDeleteTreeW,
        RegGetValueW, RegSetKeyValueW,
    },
};

use crate::browsers::Scope;

fn hive(scope: Scope) -> HKEY {
    match scope {
        Scope::User => HKEY_CURRENT_USER,
        Scope::System => HKEY_LOCAL_MACHINE,
    }
}

/// UTF-16 with the zero at the end that Windows expects.
fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

fn check(code: u32) -> io::Result<()> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code.cast_signed()))
    }
}

/// Creates the key if needed.
pub fn set_default(scope: Scope, key: &str, value: &Path) -> io::Result<()> {
    let (key, value) = (wide(key), wide(value));
    let bytes = u32::try_from(value.len() * 2).map_err(io::Error::other)?;
    // SAFETY: both strings end in a zero and outlive the call, and `bytes` is the size of `value`.
    // A null name means the default value.
    check(unsafe {
        RegSetKeyValueW(
            hive(scope),
            key.as_ptr(),
            ptr::null(),
            REG_SZ,
            value.as_ptr().cast(),
            bytes,
        )
    })
}

/// A key that does not exist counts as deleted.
pub fn delete(scope: Scope, key: &str) -> io::Result<()> {
    let key = wide(key);
    // SAFETY: the string ends in a zero and outlives the call.
    match unsafe { RegDeleteTreeW(hive(scope), key.as_ptr()) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        code => check(code),
    }
}

/// Whether the key points at `expected`.
pub fn default_is(scope: Scope, key: &str, expected: &Path) -> bool {
    let (key, expected) = (wide(key), wide(expected));
    let mut value = vec![0_u16; expected.len()];
    let mut bytes = u32::try_from(value.len() * 2).unwrap_or(0);
    // SAFETY: the key ends in a zero and `bytes` is the size of `value`. A longer value makes the
    // call fail instead of writing past the end.
    let code = unsafe {
        RegGetValueW(
            hive(scope),
            key.as_ptr(),
            ptr::null(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            value.as_mut_ptr().cast(),
            &raw mut bytes,
        )
    };
    code == ERROR_SUCCESS && value == expected
}
