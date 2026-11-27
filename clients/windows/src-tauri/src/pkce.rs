use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use sha2::{Digest, Sha256};

use crate::error::{ClientError, ClientResult};
use crate::secret::SecretString;

pub const CODE_CHALLENGE_METHOD: &str = "S256";

pub fn generate_verifier() -> ClientResult<SecretString> {
    let mut random = [0_u8; 32];
    getrandom::getrandom(&mut random).map_err(|_| {
        ClientError::new(
            "secure_random_unavailable",
            "Windows could not create a secure authorization verifier.",
        )
    })?;
    Ok(SecretString::new(URL_SAFE_NO_PAD.encode(random)))
}

pub fn challenge_s256(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::{challenge_s256, generate_verifier};

    #[test]
    fn matches_rfc_7636_appendix_b_vector() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            challenge_s256(verifier),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn generated_verifier_is_base64url_without_padding() {
        let verifier = generate_verifier().expect("random verifier");
        assert_eq!(verifier.expose().len(), 43);
        assert!(verifier
            .expose()
            .bytes()
            .all(|value| value.is_ascii_alphanumeric() || matches!(value, b'-' | b'_')));
    }
}
