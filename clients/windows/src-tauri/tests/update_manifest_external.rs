//! Cross-language check for the update manifest format.
//!
//! Ignored by default because it needs a manifest signed by
//! `scripts/test-update-signing.ps1`, which generates a throwaway key and sets
//! the environment variables below. It keeps the PowerShell publisher and the
//! Rust verifier byte-compatible without committing a private key.

use doriyamedia_windows_lib::updater::{
    verify_manifest, UpdateDecision, UpdatePolicy, UpdatePublicKey,
};

fn required(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is required"))
}

#[test]
#[ignore = "driven by scripts/test-update-signing.ps1"]
fn external_manifest_is_accepted_and_tampering_is_rejected() {
    let manifest = std::fs::read(required("DORIYA_UPDATE_TEST_MANIFEST")).expect("manifest");
    let signature =
        std::fs::read_to_string(required("DORIYA_UPDATE_TEST_SIGNATURE")).expect("signature");
    let public_key = required("DORIYA_UPDATE_TEST_PUBKEY");
    let key = UpdatePublicKey::from_base64(&public_key).expect("public key");
    let policy = UpdatePolicy {
        current_version: "0.1.0",
        channel: "stable",
        last_sequence: 4,
        allow_loopback_http: false,
    };

    match verify_manifest(&manifest, &signature, &key, &policy).expect("valid manifest") {
        UpdateDecision::Available(candidate) => {
            assert_eq!(candidate.version, "0.2.0");
            assert_eq!(candidate.size, 4096);
        }
        other => panic!("unexpected decision: {other:?}"),
    }

    let mut tampered = manifest.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 0x01;
    let error = verify_manifest(&tampered, &signature, &key, &policy)
        .expect_err("tampered manifest must not verify");
    assert_eq!(error.code, "update_signature_invalid");
}
