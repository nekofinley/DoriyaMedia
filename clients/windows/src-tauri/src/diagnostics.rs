//! Redacted, support-oriented diagnostics export.
//!
//! The report is deliberately an allowlist: it contains versions, the process
//! integrity level, and previously recorded error *codes* only. It never
//! contains messages, tokens, cookies, DPAPI blobs, URLs, headers, media
//! paths, the mpv executable path, or arbitrary user text.

use std::collections::VecDeque;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::error::{ClientError, ClientResult};

const DIAGNOSTICS_SCHEMA_VERSION: u32 = 2;
const MAX_RECENT_ERRORS: usize = 16;
const MAX_ERROR_CODE_BYTES: usize = 64;
const MAX_EXPORT_BYTES: u64 = 256 * 1024;

#[derive(Clone, Debug, Serialize, Eq, PartialEq)]
pub struct IntegrityLevel {
    pub rid: u32,
    pub label: &'static str,
}

#[derive(Clone, Debug, Serialize, Eq, PartialEq)]
pub struct MpvDiagnostics {
    pub configured: bool,
    pub version: Option<String>,
    pub sha256_prefix: Option<String>,
    pub signature_check: &'static str,
    pub isolation: &'static str,
    pub sandbox_rollback: bool,
}

impl Default for MpvDiagnostics {
    fn default() -> Self {
        Self {
            configured: false,
            version: None,
            sha256_prefix: None,
            signature_check: "not-configured",
            isolation: "not-configured",
            sandbox_rollback: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Eq, PartialEq)]
pub struct RecentError {
    pub at_unix: u64,
    pub code: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct DiagnosticsReport {
    pub schema_version: u32,
    pub generated_at_unix: u64,
    pub app_version: String,
    pub os: String,
    pub arch: String,
    pub os_version: Option<String>,
    pub webview2_version: Option<String>,
    pub integrity: Option<IntegrityLevel>,
    pub mpv: MpvDiagnostics,
    pub recent_errors: Vec<RecentError>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsExport {
    pub file_name: String,
    pub bytes: u64,
    pub sha256: String,
}

fn recent_errors() -> &'static Mutex<VecDeque<RecentError>> {
    static ERRORS: OnceLock<Mutex<VecDeque<RecentError>>> = OnceLock::new();
    ERRORS.get_or_init(|| Mutex::new(VecDeque::with_capacity(MAX_RECENT_ERRORS)))
}

/// Records only an ASCII code. Anything that could carry user data (spaces,
/// quotes, URL punctuation, non-ASCII) is dropped rather than truncated.
pub fn record_error_code(code: &str) {
    let Some(code) = sanitize_code(code) else {
        return;
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    let Ok(mut errors) = recent_errors().lock() else {
        return;
    };
    if errors.back().is_some_and(|error| error.code == code) {
        return;
    }
    if errors.len() == MAX_RECENT_ERRORS {
        errors.pop_front();
    }
    errors.push_back(RecentError { at_unix: now, code });
}

fn sanitize_code(code: &str) -> Option<String> {
    if code.is_empty()
        || code.len() > MAX_ERROR_CODE_BYTES
        || !code.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
        })
    {
        return None;
    }
    Some(code.to_owned())
}

#[cfg(test)]
fn clear_recent_errors() {
    if let Ok(mut errors) = recent_errors().lock() {
        errors.clear();
    }
}

pub fn build_report() -> DiagnosticsReport {
    DiagnosticsReport {
        schema_version: DIAGNOSTICS_SCHEMA_VERSION,
        generated_at_unix: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs()),
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        os_version: os_version(),
        webview2_version: webview2_version(),
        integrity: current_integrity(),
        mpv: mpv_diagnostics(),
        recent_errors: recent_errors()
            .lock()
            .map(|errors| errors.iter().cloned().collect())
            .unwrap_or_default(),
    }
}

pub fn export_to(root: &Path) -> ClientResult<DiagnosticsExport> {
    let report = build_report();
    let mut bytes = serde_json::to_vec_pretty(&report).map_err(|_| diagnostics_error())?;
    bytes.push(b'\n');
    if bytes.len() as u64 > MAX_EXPORT_BYTES {
        return Err(diagnostics_error());
    }
    std::fs::create_dir_all(root).map_err(|_| diagnostics_error())?;
    let stamp = report.generated_at_unix;
    let file_name = format!("diagnostics-{stamp}-{}.json", random_suffix());
    let target = root.join(&file_name);
    let temporary = root.join(format!(".{file_name}.tmp"));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|_| diagnostics_error())?;
        file.write_all(&bytes).map_err(|_| diagnostics_error())?;
        file.sync_all().map_err(|_| diagnostics_error())?;
        drop(file);
        std::fs::rename(&temporary, &target).map_err(|_| diagnostics_error())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
        return Err(diagnostics_error());
    }
    let digest = Sha256::digest(&bytes);
    Ok(DiagnosticsExport {
        file_name,
        bytes: bytes.len() as u64,
        sha256: hex(&digest),
    })
}

pub fn export_default() -> ClientResult<DiagnosticsExport> {
    let root = default_root().ok_or_else(diagnostics_error)?;
    export_to(&root)
}

fn default_root() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("DoriyaMedia")
            .join("windows-client")
            .join("diagnostics"),
    )
}

fn diagnostics_error() -> ClientError {
    ClientError::new(
        "diagnostics_export_failed",
        "The diagnostics report could not be written.",
    )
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

fn valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn mpv_diagnostics() -> MpvDiagnostics {
    let Some(path) = std::env::var_os("DORIYA_MPV_PATH") else {
        return MpvDiagnostics::default();
    };
    let path = PathBuf::from(path);
    let sha256_prefix = std::env::var("DORIYA_W0_MPV_SHA256")
        .or_else(|_| std::env::var("DORIYA_MPV_SHA256"))
        .ok()
        .filter(|value| valid_sha256(value))
        .map(|value| value[..12].to_ascii_lowercase());
    let signature_check = match std::env::var("DORIYA_W0_MPV_SIGNER_SHA256") {
        Ok(value) if valid_sha256(&value) => "authenticode-pinned",
        Ok(_) => "authenticode-pin-invalid",
        Err(_) => "sha256-content-only",
    };
    MpvDiagnostics {
        configured: true,
        version: mpv_version(&path),
        sha256_prefix,
        signature_check,
        isolation: crate::mpv::runtime::effective_isolation_mode(),
        sandbox_rollback: crate::mpv::runtime::sandbox_rollback_requested(),
    }
}

#[cfg(test)]
fn project_isolation_diagnostics(
    configured: &'static str,
    actual: Option<&'static str>,
    rollback: bool,
) -> MpvDiagnostics {
    let label = actual.unwrap_or(configured);
    assert!([
        "appcontainer-internet-only",
        "job-restricted",
        "disabled-by-env"
    ]
    .contains(&label));
    MpvDiagnostics {
        configured: true,
        version: None,
        sha256_prefix: None,
        signature_check: "sha256-content-only",
        isolation: label,
        sandbox_rollback: rollback,
    }
}

fn mpv_version(path: &Path) -> Option<String> {
    use std::process::{Command, Stdio};

    let mut child = Command::new(path)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            _ => {
                let _ = child.kill();
                break;
            }
        }
    }
    let output = child.wait_with_output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text.lines().find(|line| line.contains("mpv"))?;
    let sanitized: String = line
        .chars()
        .filter(|character| {
            character.is_ascii_alphanumeric()
                || matches!(
                    character,
                    ' ' | '.' | '-' | '+' | '(' | ')' | '/' | '_' | ':'
                )
        })
        .take(120)
        .collect();
    let sanitized = sanitized.trim().to_owned();
    (!sanitized.is_empty()).then_some(sanitized)
}

#[cfg(windows)]
pub fn current_integrity() -> Option<IntegrityLevel> {
    use std::ffi::c_void;
    use std::ptr;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel,
        TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut info = [0u64; 8];
    // SAFETY: aligned buffer sized for TOKEN_MANDATORY_LABEL; the handle is
    // closed on every path and the SID pointers come from the returned struct.
    unsafe {
        let mut token: HANDLE = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut returned = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenIntegrityLevel,
            info.as_mut_ptr().cast::<c_void>(),
            std::mem::size_of_val(&info) as u32,
            &mut returned,
        );
        CloseHandle(token);
        if ok == 0 {
            return None;
        }
        let label = &*(info.as_ptr().cast::<TOKEN_MANDATORY_LABEL>());
        let sid = label.Label.Sid;
        if sid.is_null() {
            return None;
        }
        let count = GetSidSubAuthorityCount(sid);
        if count.is_null() || *count == 0 {
            return None;
        }
        let rid = *GetSidSubAuthority(sid, u32::from(*count - 1));
        Some(IntegrityLevel {
            rid,
            label: integrity_label(rid),
        })
    }
}

#[cfg(not(windows))]
pub fn current_integrity() -> Option<IntegrityLevel> {
    None
}

pub fn integrity_label(rid: u32) -> &'static str {
    match rid {
        0x0000 => "untrusted",
        0x1000 => "low",
        0x2000 => "medium",
        0x2100 => "medium-plus",
        0x3000 => "high",
        0x4000 => "system",
        _ => "unrecognized",
    }
}

#[cfg(windows)]
fn read_registry_string(
    root: windows_sys::Win32::System::Registry::HKEY,
    path: &str,
    name: &str,
) -> Option<String> {
    use std::ptr;

    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, KEY_READ, KEY_WOW64_32KEY, REG_SZ,
    };

    let wide = |value: &str| -> Vec<u16> { value.encode_utf16().chain([0]).collect() };
    let key_path = wide(path);
    let value_name = wide(name);
    let mut key: HKEY = ptr::null_mut();
    // SAFETY: NUL-terminated UTF-16 buffers, a valid HKEY out-pointer, and a
    // fixed-size stack buffer whose byte length is passed to the registry.
    unsafe {
        if RegOpenKeyExW(
            root,
            key_path.as_ptr(),
            0,
            KEY_READ | KEY_WOW64_32KEY,
            &mut key,
        ) != ERROR_SUCCESS
        {
            return None;
        }
        let mut kind = 0u32;
        let mut bytes = [0u8; 512];
        let mut length = bytes.len() as u32;
        let status = RegQueryValueExW(
            key,
            value_name.as_ptr(),
            ptr::null_mut(),
            &mut kind,
            bytes.as_mut_ptr(),
            &mut length,
        );
        RegCloseKey(key);
        if status != ERROR_SUCCESS || kind != REG_SZ || length == 0 || length as usize > bytes.len()
        {
            return None;
        }
        let units: Vec<u16> = bytes[..length as usize]
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .take_while(|unit| *unit != 0)
            .collect();
        let value = String::from_utf16_lossy(&units);
        let value = value.trim();
        if value.is_empty() || value.len() > 128 {
            return None;
        }
        Some(value.to_owned())
    }
}

#[cfg(windows)]
fn os_version() -> Option<String> {
    use windows_sys::Win32::System::Registry::HKEY_LOCAL_MACHINE;

    let path = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion";
    let name = read_registry_string(HKEY_LOCAL_MACHINE, path, "ProductName")?;
    let build = read_registry_string(HKEY_LOCAL_MACHINE, path, "CurrentBuild")?;
    let display =
        read_registry_string(HKEY_LOCAL_MACHINE, path, "DisplayVersion").unwrap_or_default();
    Some(if display.is_empty() {
        format!("{name} ({build})")
    } else {
        format!("{name} {display} ({build})")
    })
}

#[cfg(not(windows))]
fn os_version() -> Option<String> {
    None
}

#[cfg(windows)]
fn webview2_version() -> Option<String> {
    use windows_sys::Win32::System::Registry::HKEY_LOCAL_MACHINE;

    read_registry_string(
        HKEY_LOCAL_MACHINE,
        "SOFTWARE\\Microsoft\\EdgeUpdate\\Clients\\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",
        "pv",
    )
}

#[cfg(not(windows))]
fn webview2_version() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use sha2::Digest;

    use super::{
        build_report, clear_recent_errors, export_to, project_isolation_diagnostics,
        record_error_code, sanitize_code,
    };

    #[test]
    fn error_codes_are_allowlisted() {
        assert_eq!(
            sanitize_code("network_timeout"),
            Some("network_timeout".to_owned())
        );
        assert_eq!(
            sanitize_code("player-subtitle-2"),
            Some("player-subtitle-2".to_owned())
        );
        assert_eq!(sanitize_code("https://evil.test/?token=abc"), None);
        assert_eq!(sanitize_code("Bearer abc"), None);
        assert_eq!(sanitize_code(&"a".repeat(65)), None);
        assert_eq!(sanitize_code(""), None);
    }

    #[test]
    fn report_never_contains_arbitrary_error_text() {
        clear_recent_errors();
        record_error_code("token_canary_SECRET123");
        record_error_code("https://media.example.test/watch?token=SECRET123");
        record_error_code("network_timeout");
        let report = build_report();
        let json = serde_json::to_string(&report).expect("serialize");
        assert!(json.contains("network_timeout"));
        assert!(!json.contains("SECRET123"));
        assert!(!json.contains("media.example.test"));
        assert!(!json.contains("token_canary"));
    }

    #[test]
    fn report_has_only_allowlisted_fields() {
        let report = build_report();
        let value = serde_json::to_value(&report).expect("json");
        let object = value.as_object().expect("object");
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![
                "app_version",
                "arch",
                "generated_at_unix",
                "integrity",
                "mpv",
                "os",
                "os_version",
                "recent_errors",
                "schema_version",
                "webview2_version"
            ]
        );
    }

    #[test]
    fn mpv_report_includes_only_allowlisted_isolation_labels() {
        let values = [
            "appcontainer-internet-only",
            "job-restricted",
            "disabled-by-env",
        ];
        let report = build_report();
        if report.mpv.configured {
            let isolation = crate::mpv::runtime::effective_isolation_mode();
            assert!(values.contains(&isolation));
            assert_eq!(report.mpv.isolation, isolation);
        } else {
            assert_eq!(report.mpv.isolation, "not-configured");
        }
        assert_eq!(
            report.mpv.sandbox_rollback,
            crate::mpv::runtime::sandbox_rollback_requested()
        );
        let json = serde_json::to_string(&report).expect("serialize");
        assert!(json.contains("\"isolation\":"));
    }

    #[test]
    fn isolation_diagnostics_project_actual_over_configured() {
        let actual = project_isolation_diagnostics(
            "job-restricted",
            Some("appcontainer-internet-only"),
            false,
        );
        assert_eq!(actual.isolation, "appcontainer-internet-only");
        assert!(!actual.sandbox_rollback);

        let rollback = project_isolation_diagnostics("disabled-by-env", None, true);
        assert_eq!(rollback.isolation, "disabled-by-env");
        assert!(rollback.sandbox_rollback);
        let json = serde_json::to_string(&rollback).expect("serialize");
        assert!(!json.contains("DORIYA"));
        assert!(!json.contains(r"C:\\"));
    }

    #[test]
    fn export_writes_bounded_json() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("w4-tests")
            .join(format!(
                "diagnostics-{}-{}",
                std::process::id(),
                super::random_suffix()
            ));
        let export = export_to(&root).expect("export");
        assert!(export.bytes > 0 && export.bytes < 256 * 1024);
        let written = std::fs::read(root.join(&export.file_name)).expect("written report");
        assert_eq!(written.len() as u64, export.bytes);
        let text = String::from_utf8(written).expect("utf8");
        assert!(!text.contains("LOCALAPPDATA"));
        assert!(!text.contains("DoriyaMedia\\windows-client"));
        assert_eq!(
            super::hex(&super::Sha256::digest(text.as_bytes())),
            export.sha256
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
