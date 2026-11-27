mod api;
mod browser;
mod commands;
pub mod diagnostics;
mod dpapi;
mod error;
mod manager;
mod models;
mod mpv;
mod pkce;
mod player;
mod secret;
mod session;
mod storage;
pub mod updater;
mod url_policy;

use tauri::plugin::{Builder as PluginBuilder, TauriPlugin};
use tauri::{Manager, Runtime};

use crate::manager::ClientManager;
use crate::storage::{AppPaths, ClientStorage};
use crate::url_policy::webview_navigation_allowed;

const ARTWORK_PROTOCOL: &str = "doriya-artwork";
const WEBVIEW_DATA_DIRECTORY: &str = "DoriyaMedia\\windows-client\\WebView2";

#[cfg(windows)]
fn native_manager(
    storage: ClientStorage,
    allow_loopback_http: bool,
    window: tauri::WebviewWindow,
) -> ClientManager {
    use std::sync::Arc;

    use crate::mpv::backend::MpvBackend;
    use crate::player::controller::{BackendError, PlayerBackend, UnavailableBackend};

    let backend: Arc<dyn PlayerBackend> = match mpv_backend_config(allow_loopback_http, window) {
        Ok(config) => Arc::new(MpvBackend::new(config)),
        Err(BackendError::NotInstalled) => Arc::new(UnavailableBackend),
        Err(_) => Arc::new(UnavailableBackend),
    };
    ClientManager::with_playback_backend(storage, allow_loopback_http, backend)
}

#[cfg(windows)]
fn mpv_backend_config(
    allow_loopback_http: bool,
    window: tauri::WebviewWindow,
) -> Result<mpv::backend::MpvBackendConfig, crate::player::controller::BackendError> {
    use std::sync::Arc;

    use crate::mpv::surface_host::TauriSurfaceHost;
    use crate::player::controller::BackendError;

    let executable = std::env::var_os("DORIYA_MPV_PATH").ok_or(BackendError::NotInstalled)?;
    let sha256 = std::env::var("DORIYA_W0_MPV_SHA256")
        .or_else(|_| std::env::var("DORIYA_MPV_SHA256"))
        .map_err(|_| BackendError::NotInstalled)?;
    let signer_sha256 = std::env::var("DORIYA_W0_MPV_SIGNER_SHA256")
        .ok()
        .filter(|value| !value.trim().is_empty());
    mpv::backend::MpvBackendConfig::new_with_signer(
        executable,
        sha256,
        signer_sha256,
        allow_loopback_http,
        Arc::new(TauriSurfaceHost::new(window)),
    )
}

#[cfg(not(windows))]
fn native_manager(storage: ClientStorage, allow_loopback_http: bool) -> ClientManager {
    ClientManager::with_playback_backend(
        storage,
        allow_loopback_http,
        std::sync::Arc::new(crate::player::controller::UnavailableBackend),
    )
}

fn navigation_guard<R: Runtime>() -> TauriPlugin<R> {
    PluginBuilder::new("navigation-guard")
        .on_navigation(|_, url| webview_navigation_allowed(url))
        .build()
}

pub fn run() {
    install_stderr_logger();
    let paths = AppPaths::discover().expect("LOCALAPPDATA is required for the Windows client");
    let storage = ClientStorage::new(paths);

    tauri::Builder::default()
        .setup(move |app| {
            let allow_loopback_http = cfg!(debug_assertions);
            // W4 system-integration hook: media keys, SMTC, power and network
            // listeners are initialised by the system-integration owner here.
            #[cfg(windows)]
            {
                log_integrity_level();
                let local_app_data = std::env::var_os("LOCALAPPDATA")
                    .ok_or_else(|| "LOCALAPPDATA is unavailable".to_string())?;
                let data_directory =
                    std::path::PathBuf::from(local_app_data).join(WEBVIEW_DATA_DIRECTORY);
                std::fs::create_dir_all(&data_directory).map_err(|error| {
                    format!("failed to create the WebView2 data directory: {error}")
                })?;
                let config =
                    app.config().app.windows.first().cloned().ok_or_else(|| {
                        "the main window configuration is unavailable".to_string()
                    })?;
                let window = tauri::WebviewWindowBuilder::from_config(app, &config)?
                    .data_directory(data_directory)
                    .build()?;
                let manager = native_manager(storage, allow_loopback_http, window.clone());
                let system =
                    player::system_integration::SystemIntegration::install(window, manager.clone());
                app.manage(manager);
                app.manage(system);
                app.manage(updater::UpdateService::from_build(update_staging_root()));
            }
            #[cfg(not(windows))]
            {
                let config =
                    app.config().app.windows.first().cloned().ok_or_else(|| {
                        "the main window configuration is unavailable".to_string()
                    })?;
                tauri::WebviewWindowBuilder::from_config(app, &config)?.build()?;
                app.manage(native_manager(storage, allow_loopback_http));
                app.manage(player::system_integration::SystemIntegration::default());
                app.manage(updater::UpdateService::from_build(update_staging_root()));
            }
            Ok(())
        })
        .on_page_load(|_webview, payload| {
            log::info!(
                "webview page load {}: {}",
                if payload.event() == tauri::webview::PageLoadEvent::Started {
                    "started"
                } else {
                    "finished"
                },
                payload.url()
            );
        })
        .plugin(navigation_guard())
        // Artwork is fetched through a fixed, WebView-visible capability rather
        // than a generic URL bridge. The request path can only name one local
        // artwork ID; no server URL, query, credentials, or file path crosses
        // this boundary.
        .register_asynchronous_uri_scheme_protocol(ARTWORK_PROTOCOL, |ctx, request, responder| {
            let manager = ctx.app_handle().state::<ClientManager>().inner().clone();
            tauri::async_runtime::spawn(async move {
                responder.respond(manager.artwork_response(request).await);
            });
        })
        .invoke_handler(tauri::generate_handler![
            commands::w1_bootstrap,
            commands::w1_set_server,
            commands::w1_start_device_auth,
            commands::w1_poll_device_auth,
            commands::w1_open_auth_browser,
            commands::w1_cancel_device_auth,
            commands::w1_session,
            commands::w1_retry_session,
            commands::w1_me,
            commands::w1_devices,
            commands::w1_libraries,
            commands::w1_home,
            commands::w1_items,
            commands::w1_item,
            commands::w1_progress,
            commands::w1_save_progress,
            commands::w1_revoke_device,
            commands::w1_logout,
            commands::w2_player_open,
            commands::w2_player_control,
            commands::w2_player_status,
            commands::w2_player_stop,
            commands::w2_player_surface,
            commands::w2_player_fullscreen,
            commands::w4_export_diagnostics,
            commands::w4_update_status,
            commands::w4_update_check,
            commands::w4_update_download,
            commands::w4_update_install,
        ])
        .run(tauri::generate_context!())
        .expect("failed to run the DoriyaMedia Windows client");
}

fn update_staging_root() -> std::path::PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("DoriyaMedia")
        .join("windows-client")
        .join("updates")
}

fn install_stderr_logger() {
    static LOGGER: std::sync::OnceLock<StderrLogger> = std::sync::OnceLock::new();
    let logger = LOGGER.get_or_init(StderrLogger::default);
    if log::set_logger(logger).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
}

/// A process launched from a Low-integrity directory is itself Low integrity.
/// WebView2 then cannot create its browser process and fails with
/// `msedge.dll +0x34b1d3e` / `0x80000003`, leaving the app window empty.
#[cfg(windows)]
fn log_integrity_level() {
    let Some(integrity) = crate::diagnostics::current_integrity() else {
        log::warn!("could not read the process integrity level");
        return;
    };
    if integrity.rid == 0x1000 {
        log::warn!(
            "process integrity is low (WebView2 cannot start; the workspace is tagged Low); expect an empty window until the executable is raised to Medium with `icacls <exe> /setintegritylevel M`"
        );
    } else {
        log::info!("process integrity is {}", integrity.label);
    }
}

#[derive(Default)]
struct StderrLogger;

impl log::Log for StderrLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            eprintln!("[{}] {}", record.level(), record.args());
        }
    }

    fn flush(&self) {}
}
