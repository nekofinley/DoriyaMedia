use crate::error::ClientResult;

pub const SESSION_ENTROPY: &[u8] = b"DoriyaMedia.Windows.W1.session.v1";

pub fn protect(plaintext: &[u8], entropy: &[u8]) -> ClientResult<Vec<u8>> {
    platform::protect(plaintext, entropy)
}

pub fn unprotect(ciphertext: &[u8], entropy: &[u8]) -> ClientResult<Vec<u8>> {
    platform::unprotect(ciphertext, entropy)
}

#[cfg(windows)]
mod platform {
    use std::ptr;

    use windows_sys::Win32::Foundation::{GetLastError, LocalFree, ERROR_INVALID_DATA};
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    use crate::error::{ClientError, ClientResult};

    fn blob(bytes: &[u8]) -> ClientResult<CRYPT_INTEGER_BLOB> {
        let length = u32::try_from(bytes.len()).map_err(|_| ClientError::secure_storage())?;
        Ok(CRYPT_INTEGER_BLOB {
            cbData: length,
            pbData: bytes.as_ptr().cast_mut(),
        })
    }

    unsafe fn copy_and_free(output: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        if output.pbData.is_null() || output.cbData == 0 {
            return Vec::new();
        }
        let copied = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(output.pbData.cast());
        copied
    }

    pub fn protect(plaintext: &[u8], entropy: &[u8]) -> ClientResult<Vec<u8>> {
        let input = blob(plaintext)?;
        let entropy = blob(entropy)?;
        let mut output = CRYPT_INTEGER_BLOB::default();

        // DPAPI is scoped to the current Windows user. No LOCAL_MACHINE flag or
        // prompt UI is used, so another user or a non-interactive worker cannot
        // silently decrypt the session.
        let ok = unsafe {
            CryptProtectData(
                &input,
                ptr::null(),
                &entropy,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(ClientError::secure_storage());
        }
        Ok(unsafe { copy_and_free(output) })
    }

    pub fn unprotect(ciphertext: &[u8], entropy: &[u8]) -> ClientResult<Vec<u8>> {
        let input = blob(ciphertext)?;
        let entropy = blob(entropy)?;
        let mut output = CRYPT_INTEGER_BLOB::default();

        let ok = unsafe {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                &entropy,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            // Only a definite DPAPI format/entropy failure is safe to treat as
            // corrupted data. AccessDenied and transient profile/I/O failures
            // must not cause the session file to be quarantined.
            if unsafe { GetLastError() } == ERROR_INVALID_DATA {
                return Err(ClientError::corrupt_secure_storage());
            }
            return Err(ClientError::secure_storage());
        }
        Ok(unsafe { copy_and_free(output) })
    }
}

#[cfg(not(windows))]
mod platform {
    use crate::error::{ClientError, ClientResult};

    pub fn protect(_plaintext: &[u8], _entropy: &[u8]) -> ClientResult<Vec<u8>> {
        Err(ClientError::secure_storage())
    }

    pub fn unprotect(_ciphertext: &[u8], _entropy: &[u8]) -> ClientResult<Vec<u8>> {
        Err(ClientError::secure_storage())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::{protect, unprotect, SESSION_ENTROPY};

    #[test]
    fn round_trip_is_user_scoped_and_hides_plaintext() {
        let plaintext = b"session canary: access_token_123 refresh_token_456";
        let protected = protect(plaintext, SESSION_ENTROPY).expect("protect");
        assert!(!protected.windows(8).any(|window| window == b"session "));
        assert_eq!(
            unprotect(&protected, SESSION_ENTROPY).expect("unprotect"),
            plaintext
        );
    }

    #[test]
    fn tampered_or_wrong_entropy_blobs_fail_closed() {
        let protected = protect(b"secret", SESSION_ENTROPY).expect("protect");
        let mut tampered = protected.clone();
        let midpoint = tampered.len() / 2;
        tampered[midpoint] ^= 0x80;
        let tampered_error = unprotect(&tampered, SESSION_ENTROPY).expect_err("tampered blob");
        assert!(tampered_error.is_corrupt_secure_storage());
        let entropy_error = unprotect(&protected, b"wrong-entropy").expect_err("wrong entropy");
        assert!(entropy_error.is_corrupt_secure_storage());
    }
}
