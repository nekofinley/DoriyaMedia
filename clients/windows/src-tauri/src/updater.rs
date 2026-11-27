//! Signed update manifest verification and interrupted-safe staging.
//!
//! The manifest is a small JSON document signed with RSA PKCS#1 v1.5 /
//! SHA-256. The signature is distributed as a base64 sidecar file so the
//! signed bytes are exactly the bytes an operator publishes. Verification
//! uses the Windows CNG RSA implementation, which is already part of the
//! platform; no network or certificate service is required.
//!
//! Automatic installation is deliberately not wired here. This module never
//! executes a downloaded file: it only verifies and stages it. Launching an
//! installer stays behind the release signing pipeline in W4.

use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;

pub const MANIFEST_SCHEMA_VERSION: u32 = 1;
pub const PRODUCT_ID: &str = "doriya-windows";
pub const MAX_MANIFEST_BYTES: usize = 64 * 1024;
pub const MAX_SIGNATURE_BYTES: usize = 1024;
pub const MAX_INSTALLER_BYTES: u64 = 512 * 1024 * 1024;
const MAX_URL_BYTES: usize = 2048;
const PUBLIC_KEY_MAGIC: u32 = 0x3141_5352; // "RSA1"

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UpdateError {
    pub code: &'static str,
    pub message: &'static str,
}

impl UpdateError {
    const fn new(code: &'static str, message: &'static str) -> Self {
        Self { code, message }
    }
}

impl fmt::Display for UpdateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for UpdateError {}

fn invalid_manifest() -> UpdateError {
    UpdateError::new("update_manifest_invalid", "The update manifest is invalid.")
}

fn invalid_signature() -> UpdateError {
    UpdateError::new(
        "update_signature_invalid",
        "The update manifest signature is not valid.",
    )
}

fn fetch_error() -> UpdateError {
    UpdateError::new(
        "update_fetch_failed",
        "The signed update manifest could not be downloaded.",
    )
}

fn not_configured() -> UpdateError {
    UpdateError::new(
        "update_not_configured",
        "This build has no update public key or manifest URL.",
    )
}

fn not_checked() -> UpdateError {
    UpdateError::new(
        "update_not_checked",
        "Check for updates before downloading an installer.",
    )
}

fn not_staged() -> UpdateError {
    UpdateError::new(
        "update_not_staged",
        "Download and verify the installer before launching it.",
    )
}

fn unsupported_platform() -> UpdateError {
    UpdateError::new(
        "update_unsupported_platform",
        "Update signature verification is only implemented on Windows.",
    )
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateManifest {
    pub schema_version: u32,
    pub product: String,
    pub channel: String,
    pub version: String,
    pub minimum_supported_version: String,
    pub sequence: u64,
    pub published_at: String,
    #[serde(default)]
    pub revoked_versions: Vec<String>,
    pub installer: UpdateInstaller,
    #[serde(default)]
    pub notes_url: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateInstaller {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UpdateKind {
    Upgrade,
    Rollback,
}

#[derive(Clone, Eq, PartialEq)]
pub struct UpdateCandidate {
    pub version: String,
    pub kind: UpdateKind,
    pub sha256: String,
    pub size: u64,
    pub sequence: u64,
    installer_url: String,
}

impl fmt::Debug for UpdateCandidate {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UpdateCandidate")
            .field("version", &self.version)
            .field("kind", &self.kind)
            .field("sha256", &self.sha256)
            .field("size", &self.size)
            .field("sequence", &self.sequence)
            .field("installer_url", &"<redacted>")
            .finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UpdateDecision {
    NoUpdate,
    Available(UpdateCandidate),
}

#[derive(Clone, Debug)]
pub struct UpdatePolicy<'a> {
    pub current_version: &'a str,
    pub channel: &'a str,
    pub last_sequence: u64,
    /// Only the debug/test policy may accept plain HTTP loopback installers.
    pub allow_loopback_http: bool,
}

#[derive(Clone)]
pub struct UpdatePublicKey {
    blob: Vec<u8>,
}

impl fmt::Debug for UpdatePublicKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("UpdatePublicKey(<redacted>)")
    }
}

impl UpdatePublicKey {
    pub fn from_base64(value: &str) -> Result<Self, UpdateError> {
        let value = value.trim();
        if value.is_empty() || value.len() > 16 * 1024 {
            return Err(invalid_manifest());
        }
        let blob = BASE64.decode(value).map_err(|_| invalid_manifest())?;
        validate_public_key_blob(&blob)?;
        Ok(Self { blob })
    }

    /// The production key is compiled in from `DORIYA_UPDATE_PUBKEY_B64`.
    /// Builds without that variable refuse every manifest instead of
    /// silently trusting an unkeyed one.
    pub fn from_build() -> Option<Self> {
        let value = option_env!("DORIYA_UPDATE_PUBKEY_B64")?;
        Self::from_base64(value).ok()
    }

    pub fn from_env(name: &str) -> Option<Self> {
        let value = std::env::var(name).ok()?;
        Self::from_base64(&value).ok()
    }
}

fn validate_public_key_blob(blob: &[u8]) -> Result<(), UpdateError> {
    if blob.len() < 24 {
        return Err(invalid_manifest());
    }
    let magic = u32::from_le_bytes(blob[0..4].try_into().map_err(|_| invalid_manifest())?);
    let bits = u32::from_le_bytes(blob[4..8].try_into().map_err(|_| invalid_manifest())?);
    let exponent = u32::from_le_bytes(blob[8..12].try_into().map_err(|_| invalid_manifest())?);
    let modulus = u32::from_le_bytes(blob[12..16].try_into().map_err(|_| invalid_manifest())?);
    let prime1 = u32::from_le_bytes(blob[16..20].try_into().map_err(|_| invalid_manifest())?);
    let prime2 = u32::from_le_bytes(blob[20..24].try_into().map_err(|_| invalid_manifest())?);
    let expected = 24usize
        .checked_add(exponent as usize)
        .and_then(|size| size.checked_add(modulus as usize))
        .ok_or_else(invalid_manifest)?;
    if magic != PUBLIC_KEY_MAGIC
        || !(2048..=4096).contains(&bits)
        || bits % 8 != 0
        || exponent == 0
        || modulus == 0
        || prime1 != 0
        || prime2 != 0
        || expected != blob.len()
    {
        return Err(invalid_manifest());
    }
    Ok(())
}

pub fn verify_manifest(
    manifest_bytes: &[u8],
    signature_b64: &str,
    key: &UpdatePublicKey,
    policy: &UpdatePolicy<'_>,
) -> Result<UpdateDecision, UpdateError> {
    if manifest_bytes.is_empty() || manifest_bytes.len() > MAX_MANIFEST_BYTES {
        return Err(invalid_manifest());
    }
    let signature = BASE64
        .decode(signature_b64.trim())
        .map_err(|_| invalid_signature())?;
    if signature.is_empty() || signature.len() > MAX_SIGNATURE_BYTES {
        return Err(invalid_signature());
    }
    if !rsa_sha256_verify(&key.blob, manifest_bytes, &signature)? {
        return Err(invalid_signature());
    }
    let manifest: UpdateManifest =
        serde_json::from_slice(manifest_bytes).map_err(|_| invalid_manifest())?;
    evaluate_manifest(manifest, policy)
}

/// Downloads `latest.json` and its `.sig` sidecar, verifies the signature over
/// the exact downloaded bytes, and applies the normal version/sequence policy.
///
/// Redirects are refused so a compromised origin cannot hand the client a
/// different host after validation. The manifest URL is never returned to the
/// WebView and query parameters (CDN tokens) stay inside this function.
pub async fn fetch_signed_manifest(
    manifest_url: &str,
    allow_loopback_http: bool,
    key: &UpdatePublicKey,
    policy: &UpdatePolicy<'_>,
) -> Result<UpdateDecision, UpdateError> {
    let manifest_url = validate_update_url(manifest_url, allow_loopback_http)?;
    let signature_url = signature_url(&manifest_url)?;
    let manifest = fetch_limited(&manifest_url, MAX_MANIFEST_BYTES).await?;
    let signature = fetch_limited(&signature_url, MAX_SIGNATURE_BYTES).await?;
    let signature = String::from_utf8(signature).map_err(|_| invalid_signature())?;
    verify_manifest(&manifest, &signature, key, policy)
}

fn signature_url(manifest_url: &Url) -> Result<Url, UpdateError> {
    let raw = manifest_url.as_str();
    let signature = match raw.find('?') {
        Some(index) => format!("{}.sig{}", &raw[..index], &raw[index..]),
        None => format!("{raw}.sig"),
    };
    Url::parse(&signature).map_err(|_| invalid_manifest())
}

async fn fetch_limited(url: &Url, limit: usize) -> Result<Vec<u8>, UpdateError> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| fetch_error())?;
    let mut response = client
        .get(url.clone())
        .send()
        .await
        .map_err(|_| fetch_error())?;
    if !response.status().is_success() {
        return Err(fetch_error());
    }
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err(invalid_manifest());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| fetch_error())? {
        if body.len().saturating_add(chunk.len()) > limit {
            return Err(invalid_manifest());
        }
        body.extend_from_slice(&chunk);
    }
    if body.is_empty() {
        return Err(fetch_error());
    }
    Ok(body)
}

fn evaluate_manifest(
    manifest: UpdateManifest,
    policy: &UpdatePolicy<'_>,
) -> Result<UpdateDecision, UpdateError> {
    if manifest.schema_version != MANIFEST_SCHEMA_VERSION
        || manifest.product != PRODUCT_ID
        || manifest.channel != policy.channel
        || manifest.sequence <= policy.last_sequence
        || manifest.installer.size == 0
        || manifest.installer.size > MAX_INSTALLER_BYTES
        || !valid_published_at(&manifest.published_at)
    {
        return Err(invalid_manifest());
    }
    let current = parse_version(policy.current_version).ok_or_else(invalid_manifest)?;
    let candidate = parse_version(&manifest.version).ok_or_else(invalid_manifest)?;
    let minimum =
        parse_version(&manifest.minimum_supported_version).ok_or_else(invalid_manifest)?;
    if candidate < minimum {
        return Err(UpdateError::new(
            "update_below_minimum",
            "The offered update is older than the approved minimum version.",
        ));
    }
    let revoked = manifest
        .revoked_versions
        .iter()
        .filter_map(|version| parse_version(version))
        .any(|version| version == current);
    let kind = if candidate > current {
        UpdateKind::Upgrade
    } else if candidate < current && revoked {
        UpdateKind::Rollback
    } else if candidate == current {
        return Ok(UpdateDecision::NoUpdate);
    } else {
        return Err(UpdateError::new(
            "update_downgrade_blocked",
            "The offered update would be a downgrade and the current version is not revoked.",
        ));
    };

    if let Some(notes_url) = manifest.notes_url.as_deref() {
        validate_update_url(notes_url, policy.allow_loopback_http)?;
    }
    let sha256 = normalize_sha256(&manifest.installer.sha256).ok_or_else(invalid_manifest)?;
    validate_update_url(&manifest.installer.url, policy.allow_loopback_http)?;

    Ok(UpdateDecision::Available(UpdateCandidate {
        version: manifest.version,
        kind,
        sha256,
        size: manifest.installer.size,
        sequence: manifest.sequence,
        installer_url: manifest.installer.url,
    }))
}

fn valid_published_at(value: &str) -> bool {
    value.len() == 20
        && value.ends_with('Z')
        && value.as_bytes()[4] == b'-'
        && value.as_bytes()[7] == b'-'
        && value.as_bytes()[10] == b'T'
        && value.as_bytes()[13] == b':'
        && value.as_bytes()[16] == b':'
        && value.bytes().enumerate().all(|(index, byte)| {
            matches!(index, 4 | 7 | 10 | 13 | 16 | 19) || byte.is_ascii_digit()
        })
}

fn validate_update_url(raw: &str, allow_loopback_http: bool) -> Result<Url, UpdateError> {
    if raw.len() > MAX_URL_BYTES || raw.chars().any(char::is_control) {
        return Err(invalid_manifest());
    }
    let url = Url::parse(raw).map_err(|_| invalid_manifest())?;
    let host = url.host_str().ok_or_else(invalid_manifest)?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || matches!(host, "localhost" | "127.0.0.1" | "::1")
            && url.scheme() == "http"
            && !allow_loopback_http
    {
        return Err(invalid_manifest());
    }
    if url.scheme() != "https" && !(allow_loopback_http && url.scheme() == "http") {
        return Err(UpdateError::new(
            "update_insecure_url",
            "The update manifest must use HTTPS.",
        ));
    }
    Ok(url)
}

fn normalize_sha256(value: &str) -> Option<String> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(value.to_ascii_lowercase())
}

fn parse_version(value: &str) -> Option<(u64, u64, u64)> {
    let mut parts = value.split('.');
    let major = parse_component(parts.next()?)?;
    let minor = parse_component(parts.next()?)?;
    let patch = parse_component(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

fn parse_component(value: &str) -> Option<u64> {
    if value.is_empty() || value.len() > 10 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

#[derive(Debug)]
pub struct StagedUpdate {
    path: PathBuf,
    pub version: String,
    pub sha256: String,
}

impl StagedUpdate {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Downloads an installer into `staging_root`, verifies its size and SHA-256,
/// and only then renames it from a `.partial-*` file to its final name.
///
/// An interrupted download never leaves a file that could be mistaken for a
/// verified installer, and a stale partial from a previous attempt is removed
/// on the next call.
pub async fn stage_installer(
    candidate: &UpdateCandidate,
    staging_root: &Path,
    allow_loopback_http: bool,
) -> Result<StagedUpdate, UpdateError> {
    stage_installer_with_progress(candidate, staging_root, allow_loopback_http, &|_, _| {}).await
}

/// Same as [`stage_installer`], with a bounded progress callback. The callback
/// receives `(downloaded, total)` and is throttled to roughly 1% increments.
pub async fn stage_installer_with_progress(
    candidate: &UpdateCandidate,
    staging_root: &Path,
    allow_loopback_http: bool,
    progress: &(dyn Fn(u64, u64) + Send + Sync),
) -> Result<StagedUpdate, UpdateError> {
    let url = validate_update_url(&candidate.installer_url, allow_loopback_http)?;
    std::fs::create_dir_all(staging_root).map_err(|_| staging_error())?;
    cleanup_partials(staging_root);

    let final_name = format!(
        "DoriyaMedia-{}-{}.exe",
        candidate.version,
        &candidate.sha256[..12]
    );
    let final_path = staging_root.join(&final_name);
    if final_path.is_file() && file_sha256_matches(&final_path, &candidate.sha256) {
        return Ok(StagedUpdate {
            path: final_path,
            version: candidate.version.clone(),
            sha256: candidate.sha256.clone(),
        });
    }

    let partial_name = format!(
        ".{final_name}.partial-{}-{}",
        std::process::id(),
        random_suffix()
    );
    let partial_path = staging_root.join(partial_name);
    let result = download_to(&url, candidate, &partial_path, progress).await;
    let staged = match result {
        Ok(()) => std::fs::rename(&partial_path, &final_path)
            .map_err(|_| staging_error())
            .map(|()| StagedUpdate {
                path: final_path,
                version: candidate.version.clone(),
                sha256: candidate.sha256.clone(),
            }),
        Err(error) => Err(error),
    };
    if staged.is_err() {
        let _ = std::fs::remove_file(&partial_path);
    }
    staged
}

async fn download_to(
    url: &Url,
    candidate: &UpdateCandidate,
    partial_path: &Path,
    progress: &(dyn Fn(u64, u64) + Send + Sync),
) -> Result<(), UpdateError> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|_| staging_error())?;
    let mut response = client
        .get(url.clone())
        .send()
        .await
        .map_err(|_| staging_error())?;
    if !response.status().is_success() {
        return Err(staging_error());
    }
    if let Some(length) = response.content_length() {
        if length != candidate.size {
            return Err(staging_error());
        }
    }

    let file = std::fs::File::create(partial_path).map_err(|_| staging_error())?;
    let mut writer = std::io::BufWriter::new(file);
    let mut hasher = Sha256::new();
    let mut written = 0u64;
    let mut reported = 0u64;
    let step = (candidate.size / 100).max(64 * 1024);
    progress(0, candidate.size);
    while let Some(chunk) = response.chunk().await.map_err(|_| staging_error())? {
        written = written
            .checked_add(chunk.len() as u64)
            .ok_or_else(staging_error)?;
        if written > candidate.size || written > MAX_INSTALLER_BYTES {
            return Err(staging_error());
        }
        hasher.update(&chunk);
        writer.write_all(&chunk).map_err(|_| staging_error())?;
        if written == candidate.size || written.saturating_sub(reported) >= step {
            reported = written;
            progress(written, candidate.size);
        }
    }
    if written != candidate.size {
        return Err(staging_error());
    }
    writer.flush().map_err(|_| staging_error())?;
    let file = writer.into_inner().map_err(|_| staging_error())?;
    file.sync_all().map_err(|_| staging_error())?;
    let digest: [u8; 32] = hasher.finalize().into();
    if hex(&digest) != candidate.sha256 {
        return Err(UpdateError::new(
            "update_hash_mismatch",
            "The downloaded installer does not match the signed digest.",
        ));
    }
    Ok(())
}

impl UpdateKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Upgrade => "upgrade",
            Self::Rollback => "rollback",
        }
    }
}

/// The only update state that is allowed to cross into the WebView. It names
/// versions and a short digest prefix; it never contains a manifest/installer
/// URL, query string, signature, or local staging path.
#[derive(Clone, Debug, Serialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    pub configured: bool,
    pub current_version: String,
    pub channel: String,
    pub available_version: Option<String>,
    pub kind: Option<&'static str>,
    pub size: Option<u64>,
    pub staged: bool,
    pub staged_sha256_prefix: Option<String>,
    pub last_checked_at: Option<u64>,
}

#[derive(Clone, Copy, Debug, Serialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgress {
    pub downloaded: u64,
    pub total: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstallerSigner {
    None,
    Pinned([u8; 32]),
    Invalid,
}

impl InstallerSigner {
    fn from_environment() -> Self {
        let value = std::env::var("DORIYA_W0_INSTALLER_SIGNER_SHA256")
            .or_else(|_| std::env::var("DORIYA_INSTALLER_SIGNER_SHA256"))
            .ok();
        match value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            None => Self::None,
            Some(value) => match parse_sha256_hex(value) {
                Some(pin) => Self::Pinned(pin),
                None => Self::Invalid,
            },
        }
    }
}

struct UpdateSession {
    last_sequence: u64,
    last_checked_at: Option<u64>,
    candidate: Option<UpdateCandidate>,
    staged: Option<StagedUpdate>,
}

/// Owns the in-memory update decision and the verified staging directory.
/// Network and filesystem work stays outside the mutex; the WebView only sees
/// [`UpdateStatus`].
pub struct UpdateService {
    current_version: String,
    channel: String,
    manifest_url: Option<String>,
    key: Option<UpdatePublicKey>,
    staging_root: PathBuf,
    allow_loopback_http: bool,
    installer_signer: InstallerSigner,
    session: Mutex<UpdateSession>,
}

impl fmt::Debug for UpdateService {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UpdateService")
            .field("configured", &self.configured())
            .field("channel", &self.channel)
            .field("staging_root", &"<redacted>")
            .finish_non_exhaustive()
    }
}

impl UpdateService {
    pub fn from_build(staging_root: PathBuf) -> Self {
        let manifest_url = option_env!("DORIYA_UPDATE_MANIFEST_URL")
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        Self::new(
            env!("CARGO_PKG_VERSION"),
            "stable",
            manifest_url,
            UpdatePublicKey::from_build(),
            staging_root,
            cfg!(debug_assertions),
            InstallerSigner::from_environment(),
        )
    }

    pub fn new(
        current_version: impl Into<String>,
        channel: impl Into<String>,
        manifest_url: Option<String>,
        key: Option<UpdatePublicKey>,
        staging_root: PathBuf,
        allow_loopback_http: bool,
        installer_signer: InstallerSigner,
    ) -> Self {
        Self {
            current_version: current_version.into(),
            channel: channel.into(),
            manifest_url,
            key,
            staging_root,
            allow_loopback_http,
            installer_signer,
            session: Mutex::new(UpdateSession {
                last_sequence: 0,
                last_checked_at: None,
                candidate: None,
                staged: None,
            }),
        }
    }

    pub fn configured(&self) -> bool {
        self.key.is_some() && self.manifest_url.is_some()
    }

    pub fn status(&self) -> UpdateStatus {
        match self.lock() {
            Ok(session) => self.status_locked(&session),
            Err(_) => UpdateStatus {
                configured: self.configured(),
                current_version: self.current_version.clone(),
                channel: self.channel.clone(),
                available_version: None,
                kind: None,
                size: None,
                staged: false,
                staged_sha256_prefix: None,
                last_checked_at: None,
            },
        }
    }

    pub async fn check(&self) -> Result<UpdateStatus, UpdateError> {
        let (Some(manifest_url), Some(key)) = (self.manifest_url.as_deref(), self.key.clone())
        else {
            return Err(not_configured());
        };
        let last_sequence = self.lock()?.last_sequence;
        let policy = UpdatePolicy {
            current_version: &self.current_version,
            channel: &self.channel,
            last_sequence,
            allow_loopback_http: self.allow_loopback_http,
        };
        let decision =
            fetch_signed_manifest(manifest_url, self.allow_loopback_http, &key, &policy).await?;
        let mut session = self.lock()?;
        session.last_checked_at = Some(now());
        match decision {
            UpdateDecision::NoUpdate => {
                session.candidate = None;
                session.staged = None;
            }
            UpdateDecision::Available(candidate) => {
                if session
                    .candidate
                    .as_ref()
                    .is_some_and(|current| current.sequence != candidate.sequence)
                {
                    session.staged = None;
                }
                session.last_sequence = candidate.sequence;
                session.candidate = Some(candidate);
            }
        }
        Ok(self.status_locked(&session))
    }

    pub async fn download(
        &self,
        progress: &(dyn Fn(UpdateProgress) + Send + Sync),
    ) -> Result<UpdateStatus, UpdateError> {
        let candidate = self.lock()?.candidate.clone().ok_or_else(not_checked)?;
        let staged = stage_installer_with_progress(
            &candidate,
            &self.staging_root,
            self.allow_loopback_http,
            &|downloaded, total| progress(UpdateProgress { downloaded, total }),
        )
        .await?;
        let mut session = self.lock()?;
        let current = session.candidate.as_ref().ok_or_else(not_checked)?;
        if current.sequence != candidate.sequence {
            return Err(UpdateError::new(
                "update_candidate_changed",
                "The update candidate changed while it was downloading.",
            ));
        }
        session.staged = Some(staged);
        Ok(self.status_locked(&session))
    }

    /// Re-verifies the staged bytes and optional publisher pin immediately
    /// before handing the installer to the shell. The UI must pass an explicit
    /// user confirmation; there is no silent-install path.
    pub fn install(&self, confirmed: bool) -> Result<(), UpdateError> {
        if !confirmed {
            return Err(UpdateError::new(
                "update_confirmation_required",
                "Starting the installer requires explicit user confirmation.",
            ));
        }
        let mut session = self.lock()?;
        let candidate = session.candidate.as_ref().ok_or_else(not_checked)?.clone();
        let staged = session.staged.as_ref().ok_or_else(not_staged)?;
        if staged.version != candidate.version
            || staged.sha256 != candidate.sha256
            || !staged.path.starts_with(&self.staging_root)
        {
            return Err(UpdateError::new(
                "update_staged_mismatch",
                "The staged installer no longer matches the checked manifest.",
            ));
        }
        let metadata = std::fs::metadata(&staged.path).map_err(|_| not_staged())?;
        if metadata.len() != candidate.size || !file_sha256_matches(&staged.path, &candidate.sha256)
        {
            return Err(UpdateError::new(
                "update_hash_mismatch",
                "The staged installer does not match the signed digest.",
            ));
        }
        verify_installer_signature(&staged.path, self.installer_signer)?;
        launch_installer(&staged.path)?;
        session.candidate = None;
        session.staged = None;
        Ok(())
    }

    fn lock(&self) -> Result<MutexGuard<'_, UpdateSession>, UpdateError> {
        self.session
            .lock()
            .map_err(|_| UpdateError::new("update_internal", "The update state is unavailable."))
    }

    fn status_locked(&self, session: &UpdateSession) -> UpdateStatus {
        let candidate = session.candidate.as_ref();
        UpdateStatus {
            configured: self.configured(),
            current_version: self.current_version.clone(),
            channel: self.channel.clone(),
            available_version: candidate.map(|candidate| candidate.version.clone()),
            kind: candidate.map(|candidate| candidate.kind.as_str()),
            size: candidate.map(|candidate| candidate.size),
            staged: session.staged.is_some(),
            staged_sha256_prefix: session
                .staged
                .as_ref()
                .map(|staged| staged.sha256[..12].to_owned()),
            last_checked_at: session.last_checked_at,
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn parse_sha256_hex(value: &str) -> Option<[u8; 32]> {
    if value.len() != 64 {
        return None;
    }
    let mut bytes = [0u8; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        let start = index * 2;
        *byte = u8::from_str_radix(&value[start..start + 2], 16).ok()?;
    }
    Some(bytes)
}

fn verify_installer_signature(path: &Path, signer: InstallerSigner) -> Result<(), UpdateError> {
    match signer {
        InstallerSigner::None => Ok(()),
        InstallerSigner::Invalid => Err(UpdateError::new(
            "update_signer_invalid",
            "The configured installer signer pin is malformed.",
        )),
        InstallerSigner::Pinned(pin) => verify_pinned_signer(path, &pin),
    }
}

#[cfg(windows)]
fn verify_pinned_signer(path: &Path, pin: &[u8; 32]) -> Result<(), UpdateError> {
    let file = std::fs::File::open(path).map_err(|_| not_staged())?;
    let signer =
        crate::mpv::authenticode::verify_embedded_signature(path, &file).map_err(|_| {
            UpdateError::new(
                "update_installer_signature_invalid",
                "The installer Authenticode signature is missing or untrusted.",
            )
        })?;
    if &signer != pin {
        return Err(UpdateError::new(
            "update_installer_signer_mismatch",
            "The installer signer does not match the configured publisher pin.",
        ));
    }
    Ok(())
}

#[cfg(not(windows))]
fn verify_pinned_signer(_path: &Path, _pin: &[u8; 32]) -> Result<(), UpdateError> {
    Err(unsupported_platform())
}

#[cfg(windows)]
fn launch_installer(path: &Path) -> Result<(), UpdateError> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let file = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    // SAFETY: `file` is a live, NUL-terminated UTF-16 path; the optional
    // verb/parameters/directory pointers are deliberately null.
    let result = unsafe {
        ShellExecuteW(
            null_mut(),
            null(),
            file.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize <= 32 {
        return Err(UpdateError::new(
            "update_launch_failed",
            "Windows could not start the verified installer.",
        ));
    }
    Ok(())
}

#[cfg(not(windows))]
fn launch_installer(_path: &Path) -> Result<(), UpdateError> {
    Err(unsupported_platform())
}

fn file_sha256_matches(path: &Path, expected: &str) -> bool {
    use std::io::Read;

    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if metadata.len() > MAX_INSTALLER_BYTES {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => hasher.update(&buffer[..read]),
            Err(_) => return false,
        }
    }
    hex(&hasher.finalize()) == expected
}

fn cleanup_partials(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') && name.contains(".partial-") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut value = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(value, "{byte:02x}");
    }
    value
}

fn random_suffix() -> String {
    let mut bytes = [0u8; 8];
    if getrandom::getrandom(&mut bytes).is_err() {
        return format!("{}", std::process::id());
    }
    hex(&bytes)
}

fn staging_error() -> UpdateError {
    UpdateError::new(
        "update_download_failed",
        "The update installer could not be downloaded or verified.",
    )
}

#[cfg(windows)]
fn rsa_sha256_verify(
    public_key: &[u8],
    message: &[u8],
    signature: &[u8],
) -> Result<bool, UpdateError> {
    use std::ffi::c_void;
    use std::ptr;

    use windows_sys::Win32::Security::Cryptography::{
        BCryptCloseAlgorithmProvider, BCryptDestroyKey, BCryptImportKeyPair,
        BCryptOpenAlgorithmProvider, BCryptVerifySignature, BCRYPT_PAD_PKCS1,
        BCRYPT_PKCS1_PADDING_INFO, BCRYPT_RSAPUBLIC_BLOB, BCRYPT_RSA_ALGORITHM,
        BCRYPT_SHA256_ALGORITHM,
    };

    let digest = Sha256::digest(message);
    // SAFETY: every pointer refers to a live local or to input slices whose
    // lengths are passed to CNG. Handles are closed on all paths.
    unsafe {
        let mut algorithm = ptr::null_mut();
        if BCryptOpenAlgorithmProvider(&mut algorithm, BCRYPT_RSA_ALGORITHM, ptr::null(), 0) < 0 {
            return Err(unsupported_platform());
        }
        let mut key = ptr::null_mut();
        let imported = BCryptImportKeyPair(
            algorithm,
            ptr::null_mut(),
            BCRYPT_RSAPUBLIC_BLOB,
            &mut key,
            public_key.as_ptr(),
            public_key.len() as u32,
            0,
        );
        if imported < 0 {
            BCryptCloseAlgorithmProvider(algorithm, 0);
            return Err(invalid_signature());
        }
        let padding = BCRYPT_PKCS1_PADDING_INFO {
            pszAlgId: BCRYPT_SHA256_ALGORITHM,
        };
        let status = BCryptVerifySignature(
            key,
            (&padding as *const BCRYPT_PKCS1_PADDING_INFO).cast::<c_void>(),
            digest.as_ptr(),
            digest.len() as u32,
            signature.as_ptr(),
            signature.len() as u32,
            BCRYPT_PAD_PKCS1,
        );
        BCryptDestroyKey(key);
        BCryptCloseAlgorithmProvider(algorithm, 0);
        if status < 0 {
            Ok(false)
        } else {
            Ok(true)
        }
    }
}

#[cfg(not(windows))]
fn rsa_sha256_verify(
    _public_key: &[u8],
    _message: &[u8],
    _signature: &[u8],
) -> Result<bool, UpdateError> {
    Err(unsupported_platform())
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use super::{
        evaluate_manifest, fetch_signed_manifest, parse_version, signature_url, stage_installer,
        verify_installer_signature, InstallerSigner, UpdateCandidate, UpdateDecision,
        UpdateInstaller, UpdateKind, UpdateManifest, UpdatePolicy, UpdatePublicKey, UpdateService,
        MAX_INSTALLER_BYTES,
    };

    fn policy(current: &str) -> UpdatePolicy<'_> {
        UpdatePolicy {
            current_version: current,
            channel: "stable",
            last_sequence: 3,
            allow_loopback_http: false,
        }
    }

    fn manifest(version: &str, minimum: &str, sequence: u64) -> UpdateManifest {
        UpdateManifest {
            schema_version: 1,
            product: "doriya-windows".to_owned(),
            channel: "stable".to_owned(),
            version: version.to_owned(),
            minimum_supported_version: minimum.to_owned(),
            sequence,
            published_at: "2026-11-28T00:00:00Z".to_owned(),
            revoked_versions: Vec::new(),
            installer: UpdateInstaller {
                url: "https://updates.example.com/DoriyaMedia-0.2.0.exe".to_owned(),
                sha256: "a".repeat(64),
                size: 1024,
            },
            notes_url: None,
        }
    }

    #[test]
    fn version_is_numeric_three_part_only() {
        assert_eq!(parse_version("1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("1.2"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
        assert_eq!(parse_version("1.2.x"), None);
        assert_eq!(parse_version("01.2.3"), Some((1, 2, 3)));
    }

    #[test]
    fn newer_signed_manifest_is_available() {
        match evaluate_manifest(manifest("0.2.0", "0.1.0", 4), &policy("0.1.0")) {
            Ok(UpdateDecision::Available(candidate)) => {
                assert_eq!(candidate.version, "0.2.0");
                assert_eq!(candidate.kind, UpdateKind::Upgrade);
            }
            other => panic!("unexpected decision: {other:?}"),
        }
    }

    #[test]
    fn equal_and_lower_versions_are_rejected() {
        assert_eq!(
            evaluate_manifest(manifest("0.1.0", "0.1.0", 4), &policy("0.1.0")),
            Ok(UpdateDecision::NoUpdate)
        );
        let error = evaluate_manifest(manifest("0.0.9", "0.1.0", 4), &policy("0.1.0"))
            .expect_err("below minimum");
        assert_eq!(error.code, "update_below_minimum");
        let error = evaluate_manifest(manifest("0.1.0", "0.1.0", 4), &policy("0.2.0"))
            .expect_err("downgrade");
        assert_eq!(error.code, "update_downgrade_blocked");
    }

    #[test]
    fn revoked_current_version_allows_rollback() {
        let mut revoked = manifest("0.1.0", "0.1.0", 4);
        revoked.revoked_versions = vec!["0.2.0".to_owned()];
        match evaluate_manifest(revoked, &policy("0.2.0")) {
            Ok(UpdateDecision::Available(candidate)) => {
                assert_eq!(candidate.kind, UpdateKind::Rollback);
                assert_eq!(candidate.version, "0.1.0");
            }
            other => panic!("unexpected decision: {other:?}"),
        }
    }

    #[test]
    fn manifest_replay_and_bad_fields_are_rejected() {
        let error = evaluate_manifest(manifest("0.2.0", "0.1.0", 3), &policy("0.1.0"))
            .expect_err("replayed sequence");
        assert_eq!(error.code, "update_manifest_invalid");

        let mut insecure = manifest("0.2.0", "0.1.0", 4);
        insecure.installer.url = "http://updates.example.com/a.exe".to_owned();
        let error = evaluate_manifest(insecure, &policy("0.1.0")).expect_err("http");
        assert_eq!(error.code, "update_insecure_url");

        let mut oversized = manifest("0.2.0", "0.1.0", 4);
        oversized.installer.size = MAX_INSTALLER_BYTES + 1;
        assert!(evaluate_manifest(oversized, &policy("0.1.0")).is_err());

        let mut bad_hash = manifest("0.2.0", "0.1.0", 4);
        bad_hash.installer.sha256 = "zz".repeat(32);
        assert!(evaluate_manifest(bad_hash, &policy("0.1.0")).is_err());

        let mut bad_time = manifest("0.2.0", "0.1.0", 4);
        bad_time.published_at = "yesterday".to_owned();
        assert!(evaluate_manifest(bad_time, &policy("0.1.0")).is_err());
    }

    fn candidate_for(port: u16, bytes: &[u8]) -> UpdateCandidate {
        use sha2::{Digest, Sha256};
        UpdateCandidate {
            version: "0.2.0".to_owned(),
            kind: UpdateKind::Upgrade,
            sha256: super::hex(&Sha256::digest(bytes)),
            size: bytes.len() as u64,
            sequence: 4,
            installer_url: format!("http://127.0.0.1:{port}/installer.exe"),
        }
    }

    fn serve_once(body: Vec<u8>, truncate: bool) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request);
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            if truncate {
                let _ = stream.write_all(&body[..body.len() / 2]);
            } else {
                let _ = stream.write_all(&body);
            }
            let _ = stream.flush();
        });
        port
    }

    fn serve_pair(manifest: Vec<u8>, signature: Vec<u8>) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().expect("accept");
                let mut request = [0u8; 2048];
                let read = stream.read(&mut request).expect("request");
                let request = String::from_utf8_lossy(&request[..read]);
                let body = if request.starts_with("GET /latest.json.sig") {
                    &signature
                } else {
                    &manifest
                };
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(body);
                let _ = stream.flush();
            }
        });
        port
    }

    fn fake_public_key() -> UpdatePublicKey {
        let mut blob = Vec::new();
        blob.extend(0x3141_5352u32.to_le_bytes());
        blob.extend(2048u32.to_le_bytes());
        blob.extend(3u32.to_le_bytes());
        blob.extend(256u32.to_le_bytes());
        blob.extend(0u32.to_le_bytes());
        blob.extend(0u32.to_le_bytes());
        blob.extend([1u8, 0, 1]);
        blob.extend([0x11u8; 256]);
        UpdatePublicKey { blob }
    }

    fn service_with(root: &std::path::Path) -> UpdateService {
        UpdateService::new(
            "0.1.0",
            "stable",
            Some("https://updates.example.test/latest.json?token=canary".to_owned()),
            Some(fake_public_key()),
            root.to_path_buf(),
            true,
            InstallerSigner::None,
        )
    }

    #[tokio::test]
    async fn interrupted_download_leaves_no_verified_installer() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "w4-update-test-{}-{}",
                std::process::id(),
                super::random_suffix()
            ));
        let body = vec![7u8; 4096];
        let port = serve_once(body.clone(), true);
        let candidate = candidate_for(port, &body);
        let error = stage_installer(&candidate, &root, true)
            .await
            .expect_err("truncated download");
        assert_eq!(error.code, "update_download_failed");
        let names: Vec<String> = std::fs::read_dir(&root)
            .expect("staging")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.is_empty(), "unexpected staged files: {names:?}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn complete_download_matches_the_signed_digest() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "w4-update-test-{}-{}",
                std::process::id(),
                super::random_suffix()
            ));
        let body = vec![9u8; 2048];
        let port = serve_once(body.clone(), false);
        let candidate = candidate_for(port, &body);
        let staged = stage_installer(&candidate, &root, true)
            .await
            .expect("staged download");
        assert!(staged.path().exists());
        assert_eq!(
            std::fs::read(staged.path()).expect("staged bytes").len(),
            body.len()
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn hash_mismatch_is_rejected_and_removed() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "w4-update-test-{}-{}",
                std::process::id(),
                super::random_suffix()
            ));
        let body = vec![1u8; 512];
        let port = serve_once(body.clone(), false);
        let mut candidate = candidate_for(port, &body);
        candidate.sha256 = "b".repeat(64);
        let error = stage_installer(&candidate, &root, true)
            .await
            .expect_err("hash mismatch");
        assert_eq!(error.code, "update_hash_mismatch");
        assert_eq!(
            std::fs::read_dir(&root).expect("staging").count(),
            0,
            "no file may survive a failed digest check"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn status_never_serializes_manifest_url_or_query() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("w4-update-status");
        let status = service_with(&root).status();
        assert!(status.configured);
        let json = serde_json::to_string(&status).expect("serialize status");
        assert!(!json.contains("http"));
        assert!(!json.contains("updates.example.test"));
        assert!(!json.contains("canary"));
        let value = serde_json::to_value(status).expect("json");
        let mut keys: Vec<&str> = value
            .as_object()
            .expect("object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![
                "availableVersion",
                "channel",
                "configured",
                "currentVersion",
                "kind",
                "lastCheckedAt",
                "size",
                "staged",
                "stagedSha256Prefix",
            ]
        );
    }

    #[tokio::test]
    async fn unconfigured_service_refuses_to_check() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("w4-update-unconfigured");
        let service = UpdateService::new(
            "0.1.0",
            "stable",
            None,
            None,
            root,
            true,
            InstallerSigner::None,
        );
        assert!(!service.status().configured);
        let error = service.check().await.expect_err("not configured");
        assert_eq!(error.code, "update_not_configured");
    }

    #[test]
    fn install_requires_confirmation_and_a_staged_candidate() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("w4-update-install");
        let service = service_with(&root);
        assert_eq!(
            service.install(false).expect_err("confirmation").code,
            "update_confirmation_required"
        );
        assert_eq!(
            service.install(true).expect_err("nothing staged").code,
            "update_not_checked"
        );
    }

    #[test]
    fn signature_sidecar_keeps_the_manifest_query() {
        let url =
            url::Url::parse("https://updates.example.test/a/latest.json?token=abc").expect("url");
        assert_eq!(
            signature_url(&url).expect("signature url").as_str(),
            "https://updates.example.test/a/latest.json.sig?token=abc"
        );
    }

    #[tokio::test]
    async fn fetched_manifest_is_signature_checked_before_use() {
        let port = serve_pair(
            br#"{"schema_version":1,"product":"doriya-windows","channel":"stable","version":"0.2.0","minimum_supported_version":"0.1.0","sequence":4,"published_at":"2026-11-28T00:00:00Z","installer":{"url":"https://updates.example.test/a.exe","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","size":10}}"#.to_vec(),
            b"AAAA".to_vec(),
        );
        let policy = UpdatePolicy {
            current_version: "0.1.0",
            channel: "stable",
            last_sequence: 3,
            allow_loopback_http: true,
        };
        let error = fetch_signed_manifest(
            &format!("http://127.0.0.1:{port}/latest.json"),
            true,
            &fake_public_key(),
            &policy,
        )
        .await
        .expect_err("unsigned manifest");
        assert_eq!(error.code, "update_signature_invalid");
    }

    #[test]
    fn pinned_installer_signature_fails_closed_for_unsigned_bytes() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "w4-update-unsigned-{}-{}.exe",
                std::process::id(),
                super::random_suffix()
            ));
        std::fs::create_dir_all(path.parent().expect("target")).expect("target dir");
        std::fs::write(&path, b"not a signed installer").expect("fixture");
        let error = verify_installer_signature(&path, InstallerSigner::Pinned([0u8; 32]))
            .expect_err("unsigned installer");
        assert_eq!(error.code, "update_installer_signature_invalid");
        let malformed =
            verify_installer_signature(&path, InstallerSigner::Invalid).expect_err("malformed pin");
        assert_eq!(malformed.code, "update_signer_invalid");
        let _ = std::fs::remove_file(path);
    }
}
