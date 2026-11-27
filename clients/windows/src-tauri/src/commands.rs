use tauri::Emitter;
use tauri::State;

use crate::diagnostics::DiagnosticsExport;
use crate::error::ClientResult;
use crate::manager::ClientManager;
use crate::models::{
    BootstrapView, DeviceAuthorizationView, DeviceListResponse, DevicePollView, LogoutView,
    MeResponse, PlaybackControlCommand, PlaybackView, SessionView, V1Home, V1ItemDetail,
    V1ItemsResponse, V1Library, V1ProgressWriteResponse,
};
use crate::player::system_integration::SystemIntegration;
use crate::updater::{UpdateError, UpdateService, UpdateStatus};

#[tauri::command]
pub async fn w1_bootstrap(manager: State<'_, ClientManager>) -> ClientResult<BootstrapView> {
    manager.bootstrap().await
}

#[tauri::command]
pub async fn w1_set_server(
    manager: State<'_, ClientManager>,
    server_url: String,
) -> ClientResult<BootstrapView> {
    manager.set_server(&server_url).await
}

#[tauri::command]
pub async fn w1_start_device_auth(
    manager: State<'_, ClientManager>,
) -> ClientResult<DeviceAuthorizationView> {
    manager.start_device_authorization().await
}

#[tauri::command]
pub async fn w1_poll_device_auth(
    manager: State<'_, ClientManager>,
    flow_id: String,
) -> ClientResult<DevicePollView> {
    manager.poll_device_authorization(&flow_id).await
}

#[tauri::command]
pub async fn w1_open_auth_browser(manager: State<'_, ClientManager>) -> ClientResult<()> {
    manager.open_auth_browser().await
}

#[tauri::command]
pub async fn w1_cancel_device_auth(manager: State<'_, ClientManager>) -> ClientResult<()> {
    manager.cancel_device_authorization().await;
    Ok(())
}

#[tauri::command]
pub async fn w1_session(manager: State<'_, ClientManager>) -> ClientResult<SessionView> {
    Ok(manager.session().await)
}

#[tauri::command]
pub async fn w1_retry_session(manager: State<'_, ClientManager>) -> ClientResult<SessionView> {
    manager.retry_session().await
}

#[tauri::command]
pub async fn w1_me(manager: State<'_, ClientManager>) -> ClientResult<MeResponse> {
    manager.me().await
}

#[tauri::command]
pub async fn w1_devices(manager: State<'_, ClientManager>) -> ClientResult<DeviceListResponse> {
    manager.devices().await
}

#[tauri::command]
pub async fn w1_libraries(manager: State<'_, ClientManager>) -> ClientResult<Vec<V1Library>> {
    manager.libraries().await
}

#[tauri::command]
pub async fn w1_home(manager: State<'_, ClientManager>) -> ClientResult<V1Home> {
    manager.home().await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn w1_items(
    manager: State<'_, ClientManager>,
    library_id: i64,
    item_type: Option<String>,
    search: Option<String>,
    sort: Option<String>,
    roots: Option<bool>,
    offset: Option<u32>,
    limit: Option<u32>,
) -> ClientResult<V1ItemsResponse> {
    manager
        .items(crate::api::ItemsQuery {
            library_id,
            item_type,
            search,
            sort,
            roots,
            offset,
            limit,
        })
        .await
}

#[tauri::command]
pub async fn w1_item(
    manager: State<'_, ClientManager>,
    item_id: i64,
) -> ClientResult<V1ItemDetail> {
    manager.item(item_id).await
}

#[tauri::command]
pub async fn w1_progress(
    manager: State<'_, ClientManager>,
    file_id: Option<i64>,
) -> ClientResult<serde_json::Value> {
    manager.progress(file_id).await
}

#[tauri::command]
pub async fn w1_save_progress(
    manager: State<'_, ClientManager>,
    file_id: i64,
    position: f64,
    duration: f64,
) -> ClientResult<V1ProgressWriteResponse> {
    manager.save_progress(file_id, position, duration).await
}

#[tauri::command]
pub async fn w1_revoke_device(
    manager: State<'_, ClientManager>,
    device_id: String,
) -> ClientResult<()> {
    manager.revoke_device(&device_id).await
}

#[tauri::command]
pub async fn w1_logout(manager: State<'_, ClientManager>) -> ClientResult<LogoutView> {
    manager.logout().await
}

#[tauri::command]
pub async fn w2_player_open(
    manager: State<'_, ClientManager>,
    system: State<'_, SystemIntegration>,
    file_id: i64,
) -> ClientResult<PlaybackView> {
    let view = manager.playback_start(file_id).await?;
    system.sync_playback(&view);
    Ok(view)
}

#[tauri::command]
pub async fn w2_player_control(
    manager: State<'_, ClientManager>,
    system: State<'_, SystemIntegration>,
    command: PlaybackControlCommand,
    value: Option<f64>,
) -> ClientResult<PlaybackView> {
    let view = manager.playback_control(command, value).await?;
    system.sync_playback(&view);
    Ok(view)
}

#[tauri::command]
pub async fn w2_player_status(
    manager: State<'_, ClientManager>,
    system: State<'_, SystemIntegration>,
) -> ClientResult<PlaybackView> {
    let view = manager.playback_status().await;
    system.sync_playback(&view);
    Ok(view)
}

#[tauri::command]
pub async fn w2_player_stop(
    manager: State<'_, ClientManager>,
    system: State<'_, SystemIntegration>,
) -> ClientResult<PlaybackView> {
    let view = manager.playback_stop().await?;
    system.sync_playback(&view);
    Ok(view)
}

#[tauri::command]
pub async fn w2_player_surface(
    manager: State<'_, ClientManager>,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) -> ClientResult<()> {
    manager.playback_surface(x, y, width, height).await
}

#[tauri::command]
pub async fn w2_player_fullscreen(
    manager: State<'_, ClientManager>,
    fullscreen: bool,
) -> ClientResult<()> {
    manager.playback_fullscreen(fullscreen).await
}

#[tauri::command]
pub async fn w4_export_diagnostics() -> ClientResult<DiagnosticsExport> {
    crate::diagnostics::export_default()
}

fn update_error(error: UpdateError) -> crate::error::ClientError {
    crate::error::ClientError::new(error.code, error.message)
}

#[tauri::command]
pub fn w4_update_status(updates: State<'_, UpdateService>) -> UpdateStatus {
    updates.status()
}

#[tauri::command]
pub async fn w4_update_check(updates: State<'_, UpdateService>) -> ClientResult<UpdateStatus> {
    updates.check().await.map_err(update_error)
}

#[tauri::command]
pub async fn w4_update_download(
    app: tauri::AppHandle,
    updates: State<'_, UpdateService>,
) -> ClientResult<UpdateStatus> {
    let handle = app.clone();
    updates
        .download(&move |progress| {
            let _ = handle.emit("w4-update-progress", progress);
        })
        .await
        .map_err(update_error)
}

#[tauri::command]
pub fn w4_update_install(updates: State<'_, UpdateService>, confirmed: bool) -> ClientResult<()> {
    updates.install(confirmed).map_err(update_error)
}
