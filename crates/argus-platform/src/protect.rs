//! Encryption that only the signed-in Windows user can undo (DPAPI). Windows keeps the key.

use std::io;
use std::ptr::null;

use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};

/// Encrypt for this user on this computer.
///
/// # Errors
/// Windows refuses.
pub fn protect(data: &[u8]) -> io::Result<Vec<u8>> {
    convert(data, |input, output| {
        // SAFETY: both pointers come from `convert` and are valid during the call. Every
        // optional argument is null, which Windows allows.
        #[allow(unsafe_code)]
        unsafe {
            CryptProtectData(
                input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                output,
            )
        }
    })
}

/// Undo [`protect`].
///
/// # Errors
/// Another user or computer encrypted it, or the data was changed.
pub fn unprotect(data: &[u8]) -> io::Result<Vec<u8>> {
    convert(data, |input, output| {
        // SAFETY: as in `protect`. Without a place for the description, Windows makes none.
        #[allow(unsafe_code)]
        unsafe {
            CryptUnprotectData(
                input,
                std::ptr::null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                output,
            )
        }
    })
}

fn convert(
    data: &[u8],
    call: impl Fn(*const CRYPT_INTEGER_BLOB, *mut CRYPT_INTEGER_BLOB) -> i32,
) -> io::Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(data.len()).map_err(io::Error::other)?,
        // Windows only reads from it, although the type says otherwise.
        pbData: data.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    if call(&raw const input, &raw mut output) == 0 || output.pbData.is_null() {
        return Err(io::Error::last_os_error());
    }
    let length = usize::try_from(output.cbData).map_err(io::Error::other)?;
    // SAFETY: the call succeeded, so `pbData` points to `cbData` bytes that Windows
    // allocated. They are copied before they are freed, and nothing else holds them.
    #[allow(unsafe_code)]
    unsafe {
        let result = std::slice::from_raw_parts(output.pbData, length).to_vec();
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_unchanged_data_can_be_read_again() {
        for data in [&b"a dummy value"[..], b""] {
            let mut hidden = protect(data).unwrap();
            assert_ne!(hidden, data);
            assert_eq!(unprotect(&hidden).unwrap(), data);
            let last = hidden.len() - 1;
            hidden[last] ^= 1;
            assert!(unprotect(&hidden).is_err());
        }
        assert!(unprotect(b"not encrypted").is_err());
    }
}
