//! Seals small secrets, such as a credential key, so a copy of the file is useless elsewhere.
//!
//! Windows protects them with DPAPI; other systems rely on the file's permissions, so the bytes
//! stay as they are.

use std::io;

/// Who may unseal a sealed secret.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Scope {
    /// Only the account that sealed it.
    User,
    /// Any account on this machine, as for a service an administrator sets up for its own
    /// account; a copy taken to another machine still cannot be read.
    Machine,
}

/// SECRET sealed for SCOPE.
pub fn seal(secret: &[u8], scope: Scope) -> io::Result<Vec<u8>> {
    #[cfg(windows)]
    {
        dpapi::protect(secret, scope)
    }

    #[cfg(not(windows))]
    {
        let _ = scope;
        Ok(secret.to_vec())
    }
}

/// The secret in SEALED, or `None` when it was not sealed here or cannot be unsealed.
pub fn unseal(sealed: &[u8]) -> Option<Vec<u8>> {
    #[cfg(windows)]
    {
        dpapi::unprotect(sealed)
    }

    #[cfg(not(windows))]
    {
        Some(sealed.to_vec())
    }
}

#[cfg(windows)]
mod dpapi {
    use std::io;

    use windows_sys::Win32::Foundation::LocalFree;

    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_LOCAL_MACHINE, CRYPTPROTECT_UI_FORBIDDEN,
        CryptProtectData, CryptUnprotectData,
    };

    use super::Scope;

    pub(super) fn protect(secret: &[u8], scope: Scope) -> io::Result<Vec<u8>> {
        let input = blob(secret)?;
        let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };

        let machine = if scope == Scope::Machine { CRYPTPROTECT_LOCAL_MACHINE } else { 0 };

        let flags = CRYPTPROTECT_UI_FORBIDDEN | machine;

        // SAFETY: input points at SECRET for the call, the optional pointers are null, and
        // output receives a buffer that `owned` copies and frees.
        let protected = unsafe {
            CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                flags,
                &mut output,
            )
        };

        if protected == 0 {
            return Err(io::Error::last_os_error());
        }

        Ok(owned(output))
    }

    pub(super) fn unprotect(sealed: &[u8]) -> Option<Vec<u8>> {
        let input = blob(sealed).ok()?;
        let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };

        // SAFETY: input points at SEALED for the call, the optional pointers are null, and
        // output receives a buffer that `owned` copies and frees.
        let unprotected = unsafe {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };

        (unprotected != 0).then(|| owned(output))
    }

    fn blob(bytes: &[u8]) -> io::Result<CRYPT_INTEGER_BLOB> {
        let size = u32::try_from(bytes.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "The secret is too large."))?;

        Ok(CRYPT_INTEGER_BLOB { cbData: size, pbData: bytes.as_ptr().cast_mut() })
    }

    /// The bytes of a blob DPAPI allocated, which this frees.
    fn owned(blob: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        if blob.pbData.is_null() {
            return Vec::new();
        }

        // SAFETY: DPAPI returned a buffer of cbData bytes that this process now owns.
        let buffer = unsafe { std::slice::from_raw_parts_mut(blob.pbData, blob.cbData as usize) };

        let bytes = buffer.to_vec();

        // The buffer may hold an unsealed key, so it is cleared before Windows reuses it.
        buffer.fill(0);

        // SAFETY: the buffer came from LocalAlloc inside DPAPI and is freed exactly once.
        unsafe { LocalFree(blob.pbData.cast()) };

        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sealed_secret_unseals_to_itself() {
        let secret = [7_u8; 32];

        for scope in [Scope::User, Scope::Machine] {
            let sealed = seal(&secret, scope).unwrap();

            assert_eq!(unseal(&sealed).as_deref(), Some(&secret[..]));
        }
    }
}
