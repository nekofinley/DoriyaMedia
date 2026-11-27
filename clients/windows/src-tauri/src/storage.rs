use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::dpapi::{protect, unprotect, SESSION_ENTROPY};
use crate::error::{ClientError, ClientResult};
use crate::models::{StoredSession, STORED_SESSION_SCHEMA_VERSION};

const CONFIG_SCHEMA_VERSION: u8 = 1;
const MAX_CONFIG_BYTES: u64 = 64 * 1024;
const MAX_SESSION_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientConfig {
    pub schema_version: u8,
    pub server_base_url: String,
}

#[derive(Clone, Debug)]
pub struct AppPaths {
    root: PathBuf,
}

impl AppPaths {
    pub fn discover() -> ClientResult<Self> {
        let local_app_data = std::env::var_os("LOCALAPPDATA").ok_or_else(storage_error)?;
        Ok(Self {
            root: PathBuf::from(local_app_data)
                .join("DoriyaMedia")
                .join("windows-client"),
        })
    }

    #[cfg(test)]
    pub fn custom(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn config_path(&self) -> PathBuf {
        self.root.join("client.json")
    }

    pub fn session_path(&self) -> PathBuf {
        self.root.join("session-v1.dpapi")
    }

    #[cfg(test)]
    pub fn root(&self) -> &Path {
        &self.root
    }
}

#[derive(Clone, Debug)]
pub struct ClientStorage {
    paths: AppPaths,
}

impl ClientStorage {
    pub fn new(paths: AppPaths) -> Self {
        Self { paths }
    }

    #[cfg(test)]
    pub fn paths(&self) -> &AppPaths {
        &self.paths
    }

    pub fn read_config(&self) -> ClientResult<Option<ClientConfig>> {
        let path = self.paths.config_path();
        let Some(bytes) = read_bounded(&path, MAX_CONFIG_BYTES)? else {
            return Ok(None);
        };
        let config: ClientConfig = serde_json::from_slice(&bytes).map_err(|_| {
            ClientError::new(
                "invalid_client_config",
                "The saved server configuration is invalid.",
            )
        })?;
        if config.schema_version != CONFIG_SCHEMA_VERSION || config.server_base_url.is_empty() {
            return Err(ClientError::new(
                "invalid_client_config",
                "The saved server configuration version is unsupported.",
            ));
        }
        Ok(Some(config))
    }

    pub fn write_config(&self, server_base_url: &str) -> ClientResult<()> {
        let config = ClientConfig {
            schema_version: CONFIG_SCHEMA_VERSION,
            server_base_url: server_base_url.to_owned(),
        };
        let bytes = Zeroizing::new(serde_json::to_vec(&config).map_err(|_| storage_error())?);
        atomic_write(&self.paths.config_path(), &bytes)
    }

    pub fn read_session(&self) -> ClientResult<Option<StoredSession>> {
        let path = self.paths.session_path();
        let Some(ciphertext) = read_bounded(&path, MAX_SESSION_BYTES)? else {
            return Ok(None);
        };
        let plaintext = Zeroizing::new(unprotect(&ciphertext, SESSION_ENTROPY)?);
        serde_json::from_slice(&plaintext)
            .map(Some)
            .map_err(|_| ClientError::corrupt_secure_storage())
    }

    pub fn write_session(&self, session: &StoredSession) -> ClientResult<()> {
        if session.schema_version != STORED_SESSION_SCHEMA_VERSION {
            return Err(ClientError::secure_storage());
        }
        let plaintext = Zeroizing::new(serde_json::to_vec(session).map_err(|_| storage_error())?);
        let ciphertext = protect(&plaintext, SESSION_ENTROPY)?;
        atomic_write(&self.paths.session_path(), &ciphertext)
    }

    pub fn clear_session(&self) -> ClientResult<()> {
        match fs::remove_file(self.paths.session_path()) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(storage_error()),
        }
    }

    pub fn quarantine_invalid_session(&self) -> ClientResult<()> {
        let path = self.paths.session_path();
        if !path.exists() {
            return Ok(());
        }
        let quarantine = self
            .paths
            .root
            .join(format!("session-v1.invalid-{}.dpapi", random_suffix()));
        match fs::rename(path, quarantine) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(storage_error()),
        }
    }
}

fn read_bounded(path: &Path, limit: u64) -> ClientResult<Option<Vec<u8>>> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(storage_error()),
    };
    if !metadata.is_file() || metadata.len() > limit {
        return Err(storage_error());
    }
    let mut file = File::open(path).map_err(|_| storage_error())?;
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.read_to_end(&mut bytes).map_err(|_| storage_error())?;
    if bytes.len() as u64 > limit {
        return Err(storage_error());
    }
    Ok(Some(bytes))
}

fn atomic_write(path: &Path, bytes: &[u8]) -> ClientResult<()> {
    let parent = path.parent().ok_or_else(storage_error)?;
    fs::create_dir_all(parent).map_err(|_| storage_error())?;
    let temporary = parent.join(format!(".{}.{}.tmp", file_name(path), random_suffix()));

    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|_| storage_error())?;
        file.write_all(bytes).map_err(|_| storage_error())?;
        file.sync_all().map_err(|_| storage_error())?;
        drop(file);
        replace_file(&temporary, path)
    })();

    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("data")
        .to_owned()
}

fn random_suffix() -> String {
    let mut bytes = [0_u8; 8];
    if getrandom::getrandom(&mut bytes).is_err() {
        return format!("{}", std::process::id());
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(windows)]
fn replace_file(source: &Path, target: &Path) -> ClientResult<()> {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    let source: Vec<u16> = source.as_os_str().encode_wide().chain([0]).collect();
    let target: Vec<u16> = target.as_os_str().encode_wide().chain([0]).collect();
    let ok = unsafe {
        MoveFileExW(
            source.as_ptr(),
            target.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        return Err(storage_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn replace_file(source: &Path, target: &Path) -> ClientResult<()> {
    fs::rename(source, target).map_err(|_| storage_error())
}

fn storage_error() -> ClientError {
    ClientError::secure_storage()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::dpapi::{protect, SESSION_ENTROPY};
    use crate::models::{DeviceSummary, StoredSession, STORED_SESSION_SCHEMA_VERSION};
    use crate::secret::SecretString;

    use super::{AppPaths, ClientStorage};

    fn test_storage(label: &str) -> (ClientStorage, std::path::PathBuf) {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("w1-tests")
            .join(format!(
                "doriya-w1-storage-{label}-{}-{}",
                std::process::id(),
                super::random_suffix()
            ));
        fs::create_dir_all(&root).expect("test directory");
        let storage = ClientStorage::new(AppPaths::custom(root.clone()));
        (storage, root)
    }

    fn sample_session() -> StoredSession {
        StoredSession {
            schema_version: STORED_SESSION_SCHEMA_VERSION,
            server_base_url: "https://media.example.com".to_owned(),
            access_token: SecretString::new("access-token-canary-0123456789abcdef"),
            access_expires_at_unix: 1_800_000_000,
            refresh_token: SecretString::new("refresh-token-canary-0123456789abcdef"),
            refresh_expires_at_unix: 1_801_000_000,
            device: DeviceSummary {
                id: "dev_example1234".to_owned(),
                name: "DESKTOP-TEST".to_owned(),
                platform: "windows".to_owned(),
                client_version: "0.1.0".to_owned(),
                created_at: "2026-11-07T00:00:00Z".to_owned(),
                last_seen_at: "2026-11-07T00:00:00Z".to_owned(),
                revoked_at: None,
            },
            user: crate::models::UserSummary {
                id: 7,
                name: "viewer".to_owned(),
                role: None,
            },
        }
    }

    #[test]
    fn session_round_trip_never_writes_token_plaintext() {
        let (storage, root) = test_storage("round-trip");
        let session = sample_session();
        storage.write_session(&session).expect("write session");

        let disk = fs::read(storage.paths().session_path()).expect("read protected session");
        assert!(!disk
            .windows(b"access-token-canary".len())
            .any(|window| window == b"access-token-canary"));
        assert!(!disk
            .windows(b"refresh-token-canary".len())
            .any(|window| window == b"refresh-token-canary"));

        let restored = storage
            .read_session()
            .expect("read session")
            .expect("stored session");
        assert_eq!(restored.server_base_url, session.server_base_url);
        assert_eq!(restored.user, session.user);
        assert_eq!(restored.device, session.device);
        assert_eq!(
            restored.access_token.expose(),
            session.access_token.expose()
        );
        assert_eq!(
            restored.refresh_token.expose(),
            session.refresh_token.expose()
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn config_is_plain_nonsecret_and_bounded() {
        let (storage, root) = test_storage("config");
        storage
            .write_config("https://media.example.com")
            .expect("write config");
        let raw = fs::read_to_string(storage.paths().config_path()).expect("config");
        assert!(raw.contains("https://media.example.com"));
        assert!(!raw.contains("token"));
        assert_eq!(
            storage
                .read_config()
                .expect("read config")
                .expect("config")
                .server_base_url,
            "https://media.example.com"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn invalid_ciphertext_fails_closed() {
        let (storage, root) = test_storage("invalid");
        fs::create_dir_all(storage.paths().root()).expect("directory");
        fs::write(storage.paths().session_path(), b"not-dpapi").expect("fixture");
        let error = storage.read_session().err().expect("invalid ciphertext");
        assert_eq!(error.code, "secure_storage_failed");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn malformed_plaintext_is_classified_as_corrupt_and_quarantined() {
        let (storage, root) = test_storage("malformed-plaintext");
        fs::create_dir_all(storage.paths().root()).expect("directory");
        let ciphertext = protect(b"not-json", SESSION_ENTROPY).expect("protect fixture");
        fs::write(storage.paths().session_path(), ciphertext).expect("fixture");

        let error = storage.read_session().err().expect("malformed session");
        assert!(error.is_corrupt_secure_storage());
        storage
            .quarantine_invalid_session()
            .expect("quarantine corrupt session");
        assert!(!storage.paths().session_path().exists());
        assert!(fs::read_dir(storage.paths().root())
            .expect("quarantine directory")
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().contains(".invalid-")));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn transient_session_io_errors_are_not_classified_as_corruption() {
        let (storage, root) = test_storage("transient-io");
        fs::create_dir_all(storage.paths().session_path()).expect("directory at file path");
        let error = storage
            .read_session()
            .err()
            .expect("directory is not a session file");
        assert!(!error.is_corrupt_secure_storage());
        let _ = fs::remove_dir_all(root);
    }
}
