//! Playback ticket acquisition and control for the no-process integration slice.
//!
//! The controller deliberately separates three concerns:
//! - ticket state and secret transport material live only in this module;
//! - the WebView receives a fixed, sanitized [`PlaybackView`];
//! - a backend receives an already validated [`ValidatedMedia`] and controls
//!   that do not contain a ticket, URL, header, or path.
//!
//! No backend that starts a process is wired here yet. `UnavailableBackend`
//! fails closed, which lets the complete ticket/command/front-end path be
//! exercised without pretending that playback succeeded.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Mutex;

use crate::api::{ApiClient, PlaybackTicketResponse};
use crate::error::ClientError;
use crate::models::{
    PlaybackClientCapabilities, PlaybackControlCommand, PlaybackStreamRole, PlaybackSubtitleFormat,
    PlaybackTicketState, PlaybackTransportKind, PlaybackView,
};
use crate::player::media::{
    validate_media, MediaLoadRequest, MediaPolicy, MediaStreamRequest, ValidatedMedia,
};

const PROBE_TIMEOUT: Duration = Duration::from_secs(90);
const PROBE_POLL_INTERVAL: Duration = Duration::from_secs(1);
const MAX_SUBTITLES: usize = 64;
const MAX_SUBTITLE_ID_BYTES: usize = 128;
const MAX_SUBTITLE_TEXT_BYTES: usize = 256;
const MAX_SUBTITLE_URL_BYTES: usize = 8 * 1024;

/// All values crossing the backend boundary are validated and non-secret.
pub struct PreparedPlayback {
    file_id: i64,
    transport: PlaybackTransportKind,
    media: ValidatedMedia,
    duration_seconds: f64,
    subtitles: Vec<PreparedSubtitle>,
    start_position_seconds: Option<f64>,
    muxed_audio_expected: bool,
}

impl PreparedPlayback {
    #[cfg(test)]
    pub(crate) fn from_test_parts(
        file_id: i64,
        transport: PlaybackTransportKind,
        media: ValidatedMedia,
        duration_seconds: f64,
        subtitles: Vec<PreparedSubtitle>,
        start_position_seconds: Option<f64>,
    ) -> Self {
        Self {
            file_id,
            transport,
            media,
            duration_seconds,
            subtitles,
            start_position_seconds,
            muxed_audio_expected: false,
        }
    }

    pub fn file_id(&self) -> i64 {
        self.file_id
    }

    pub fn transport(&self) -> PlaybackTransportKind {
        self.transport
    }

    pub fn media(&self) -> &ValidatedMedia {
        &self.media
    }

    pub fn duration_seconds(&self) -> f64 {
        self.duration_seconds
    }

    pub fn subtitles(&self) -> &[PreparedSubtitle] {
        &self.subtitles
    }

    pub fn start_position_seconds(&self) -> Option<f64> {
        self.start_position_seconds
    }

    pub fn muxed_audio_expected(&self) -> bool {
        self.muxed_audio_expected
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PreparedSubtitle {
    pub id: String,
    pub language: String,
    pub label: String,
    pub format: PlaybackSubtitleFormat,
    pub url: Option<String>,
    pub default: bool,
    pub forced: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BackendError {
    NotInstalled,
    Rejected,
    Exited,
    IpcTimeout,
    StopFailed,
    MediaDecodeFailed,
    MediaOpenTimeout,
    MediaLoadFailed,
}

impl BackendError {
    pub const fn code(self) -> &'static str {
        match self {
            Self::NotInstalled => "player_backend_unavailable",
            Self::Rejected => "player_command_rejected",
            Self::Exited => "player_process_exited",
            Self::IpcTimeout => "player_ipc_timeout",
            Self::StopFailed => "player_stop_failed",
            Self::MediaDecodeFailed => "player_media_decode_failed",
            Self::MediaOpenTimeout => "player_media_open_timeout",
            Self::MediaLoadFailed => "player_media_load_failed",
        }
    }

    pub const fn message(self) -> &'static str {
        match self {
            Self::NotInstalled => "The native playback backend is not installed in this build.",
            Self::Rejected => "The native playback backend rejected the command.",
            Self::Exited => "The native playback process exited.",
            Self::IpcTimeout => "The native playback process stopped responding.",
            Self::StopFailed => {
                "The native player could not confirm that the playback process stopped."
            }
            Self::MediaDecodeFailed => "The native player could not decode the media.",
            Self::MediaOpenTimeout => "Timed out while opening the media in the native player.",
            Self::MediaLoadFailed => "The native player could not load the media.",
        }
    }
}

/// The future mpv adapter implements this trait. Implementations must not log
/// the `PreparedPlayback` or expose its URL/header values to the WebView.
pub trait PlayerBackend: Send + Sync {
    fn open(&self, media: PreparedPlayback) -> Result<PlaybackView, BackendError>;
    fn control(
        &self,
        command: PlaybackControlCommand,
        value: Option<f64>,
    ) -> Result<PlaybackView, BackendError>;
    fn snapshot(&self) -> PlaybackView;
    fn stop(&self) -> Result<PlaybackView, BackendError>;
    fn set_bounds(&self, _x: i32, _y: i32, _width: i32, _height: i32) -> Result<(), BackendError> {
        Err(BackendError::Rejected)
    }
    fn set_fullscreen(&self, _fullscreen: bool) -> Result<(), BackendError> {
        Err(BackendError::Rejected)
    }
}

pub struct UnavailableBackend;

impl PlayerBackend for UnavailableBackend {
    fn open(&self, _media: PreparedPlayback) -> Result<PlaybackView, BackendError> {
        Err(BackendError::NotInstalled)
    }

    fn control(
        &self,
        _command: PlaybackControlCommand,
        _value: Option<f64>,
    ) -> Result<PlaybackView, BackendError> {
        Err(BackendError::NotInstalled)
    }

    fn snapshot(&self) -> PlaybackView {
        stopped_view(0)
    }

    fn stop(&self) -> Result<PlaybackView, BackendError> {
        Ok(stopped_view(0))
    }
}

#[async_trait::async_trait]
pub trait CapabilityProbe: Send + Sync {
    async fn check(
        &self,
        transport: PlaybackTransportKind,
        stream_url: &str,
    ) -> CapabilityProbeResult;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CapabilityProbeResult {
    Usable,
    Refreshable,
    Expired,
    Revoked,
    Fail,
}

#[cfg(test)]
struct NoCapabilityProbe;

#[cfg(test)]
#[async_trait::async_trait]
impl CapabilityProbe for NoCapabilityProbe {
    async fn check(
        &self,
        _transport: PlaybackTransportKind,
        _stream_url: &str,
    ) -> CapabilityProbeResult {
        CapabilityProbeResult::Fail
    }
}

/// Narrow test seam: production and tests both use the same ticket state
/// machine, while tests can supply a deterministic API without a server.
#[async_trait::async_trait]
pub trait PlaybackTicketSource: Send + Sync {
    async fn create(
        &self,
        access_token: &str,
        file_id: i64,
        device_id: &str,
        client: &PlaybackClientCapabilities,
        preferred_transports: &[PlaybackTransportKind],
    ) -> Result<PlaybackTicketResponse, ClientError>;

    async fn status(
        &self,
        access_token: &str,
        ticket_id: &str,
    ) -> Result<crate::models::PlaybackTicket, ClientError>;

    async fn refresh(
        &self,
        access_token: &str,
        ticket_id: &str,
    ) -> Result<PlaybackTicketResponse, ClientError>;
}

#[async_trait::async_trait]
impl PlaybackTicketSource for ApiClient {
    async fn create(
        &self,
        access_token: &str,
        file_id: i64,
        device_id: &str,
        client: &PlaybackClientCapabilities,
        preferred_transports: &[PlaybackTransportKind],
    ) -> Result<PlaybackTicketResponse, ClientError> {
        self.create_playback_ticket(
            access_token,
            file_id,
            device_id,
            client,
            preferred_transports,
        )
        .await
    }

    async fn status(
        &self,
        access_token: &str,
        ticket_id: &str,
    ) -> Result<crate::models::PlaybackTicket, ClientError> {
        self.playback_ticket(access_token, ticket_id).await
    }

    async fn refresh(
        &self,
        access_token: &str,
        ticket_id: &str,
    ) -> Result<PlaybackTicketResponse, ClientError> {
        self.refresh_playback_ticket(access_token, ticket_id).await
    }
}

pub struct PlaybackSessionService {
    backend: Arc<dyn PlayerBackend>,
    allow_loopback_http: bool,
    operation: Arc<Mutex<()>>,
    state: Mutex<ServiceState>,
    generation: std::sync::atomic::AtomicU64,
}

pub struct PlaybackStartReservation {
    generation: u64,
}

struct RecoveredPlayback {
    view: PlaybackView,
    transport: PlaybackTransportKind,
    ticket_id: String,
    remaining_transports: Vec<PlaybackTransportKind>,
}

impl PlaybackStartReservation {
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

#[derive(Default)]
struct ServiceState {
    current: Option<PlaybackHandle>,
}

struct PlaybackHandle {
    generation: u64,
    file_id: i64,
    view: PlaybackView,
    transport: PlaybackTransportKind,
    ticket_id: String,
    remaining_transports: Vec<PlaybackTransportKind>,
    features: PlaybackFeatures,
    media_recovery_attempted: bool,
}

/// Feature gates are server-owned. The client only stops advertising and
/// requesting a transport when the corresponding gate is off.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlaybackFeatures {
    pub direct_http_enabled: bool,
    pub server_proxy_enabled: bool,
    pub direct_dash_enabled: bool,
    pub server_hls_enabled: bool,
}

impl PlaybackFeatures {
    pub const fn new(
        direct_http_enabled: bool,
        server_proxy_enabled: bool,
        direct_dash_enabled: bool,
        server_hls_enabled: bool,
    ) -> Self {
        Self {
            direct_http_enabled,
            server_proxy_enabled,
            direct_dash_enabled,
            server_hls_enabled,
        }
    }

    const fn allows(self, transport: PlaybackTransportKind) -> bool {
        match transport {
            PlaybackTransportKind::DirectHttp => self.direct_http_enabled,
            PlaybackTransportKind::DirectDash => self.direct_dash_enabled,
            PlaybackTransportKind::ServerProxy => self.server_proxy_enabled,
            PlaybackTransportKind::ServerHls => self.server_hls_enabled,
        }
    }
}

impl PlaybackSessionService {
    pub fn new(backend: Arc<dyn PlayerBackend>, allow_loopback_http: bool) -> Self {
        Self {
            backend,
            allow_loopback_http,
            operation: Arc::new(Mutex::new(())),
            state: Mutex::new(ServiceState::default()),
            generation: std::sync::atomic::AtomicU64::new(0),
        }
    }

    #[cfg(test)]
    pub async fn start(
        &self,
        source: &dyn PlaybackTicketSource,
        access_token: &str,
        device_id: &str,
        file_id: i64,
    ) -> Result<PlaybackView, ClientError> {
        self.start_with_capability_probe(
            source,
            &NoCapabilityProbe,
            access_token,
            device_id,
            file_id,
            None,
        )
        .await
    }

    #[cfg(test)]
    pub(crate) async fn start_with_capability_probe(
        &self,
        source: &dyn PlaybackTicketSource,
        capability_probe: &dyn CapabilityProbe,
        access_token: &str,
        device_id: &str,
        file_id: i64,
        start_position_seconds: Option<f64>,
    ) -> Result<PlaybackView, ClientError> {
        self.start_with_capability_probe_and_features(
            source,
            capability_probe,
            PlaybackFeatures::new(true, true, false, true),
            access_token,
            device_id,
            file_id,
            start_position_seconds,
        )
        .await
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn start_with_capability_probe_and_features(
        &self,
        source: &dyn PlaybackTicketSource,
        capability_probe: &dyn CapabilityProbe,
        features: PlaybackFeatures,
        access_token: &str,
        device_id: &str,
        file_id: i64,
        start_position_seconds: Option<f64>,
    ) -> Result<PlaybackView, ClientError> {
        let generation = self.reserve_start().generation();
        self.start_reserved_with_capability_probe(
            generation,
            source,
            capability_probe,
            features,
            access_token,
            device_id,
            file_id,
            start_position_seconds,
        )
        .await
    }

    pub(crate) fn reserve_start(&self) -> PlaybackStartReservation {
        // SeqCst pairs with stop/superseding starts so the reservation is
        // visible before any preflight network work begins.
        let generation = self
            .generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            .wrapping_add(1);
        PlaybackStartReservation { generation }
    }

    pub(crate) async fn stop_if_generation(&self, generation: u64) -> bool {
        // Compare-exchange claims exactly this generation before stopping.
        // A newer start that reserves after this point keeps its generation
        // and is not cancelled by cleanup for the stale attempt.
        if self
            .generation
            .compare_exchange(
                generation,
                generation.wrapping_add(1),
                std::sync::atomic::Ordering::SeqCst,
                std::sync::atomic::Ordering::SeqCst,
            )
            .is_err()
        {
            return false;
        }
        let _operation = self.operation.clone().lock_owned().await;
        let _ = self.stop_locked().await;
        true
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn start_reserved_with_capability_probe(
        &self,
        generation: u64,
        source: &dyn PlaybackTicketSource,
        capability_probe: &dyn CapabilityProbe,
        features: PlaybackFeatures,
        access_token: &str,
        device_id: &str,
        file_id: i64,
        start_position_seconds: Option<f64>,
    ) -> Result<PlaybackView, ClientError> {
        if file_id <= 0 {
            return Err(ClientError::invalid_request("file_id must be positive."));
        }
        if device_id.is_empty() {
            return Err(ClientError::reauth(
                "The current device identity is not available.",
            ));
        }
        if start_position_seconds.is_some_and(|position| !position.is_finite() || position < 0.0) {
            return Err(ClientError::invalid_request(
                "The playback start position is invalid.",
            ));
        }

        // The caller reserves the generation before its own preflight work.
        // This method must never bump it again, otherwise failures before
        // reaching this point could not be attributed to the reservation.
        let operation = self.operation.clone().lock_owned().await;
        self.ensure_generation(generation)?;
        self.stop_locked().await?;
        self.ensure_generation(generation)?;
        *self.state.lock().await = ServiceState::default();

        if !self.is_current_generation(generation) {
            return Err(playback_cancelled());
        }

        let capabilities = playback_capabilities_for(features);
        let transport_order = playback_transport_order(features);

        let ticket = tokio::select! {
            biased;
            _ = self.cancelled(generation) => return Err(playback_cancelled()),
            maybe_ticket = source.create(
                access_token,
                file_id,
                device_id,
                &capabilities,
                &transport_order,
            ) => maybe_ticket?,
        };
        self.ensure_generation(generation)?;
        let issued = tokio::select! {
            biased;
            _ = self.cancelled(generation) => return Err(playback_cancelled()),
            maybe_issued = self.resolve_ticket(source, access_token, ticket) => maybe_issued?,
        };
        self.ensure_generation(generation)?;
        let ticket_id = issued.ticket_id.clone();
        let remaining_transports = issued.remaining_transports.clone();
        let issued_kind = issued
            .transport
            .as_ref()
            .map(crate::models::PlaybackTransport::kind);
        let issued_transport = issued
            .transport
            .as_ref()
            .map(crate::models::PlaybackTransport::kind)
            .ok_or_else(|| protocol_error("The playback ticket did not include a transport."))?;
        let next_fallback =
            next_playback_fallback(issued_transport, &remaining_transports, features);
        if issued_kind.is_some_and(|kind| {
            !remaining_transports.is_empty()
                && remaining_transports.iter().all(|next| *next == kind)
        }) {
            return Err(protocol_error(
                "The playback ticket did not advertise a different fallback transport.",
            ));
        }
        let mut prepared = self.prepare_playback(file_id, issued, features)?;
        let issued_ticket_id = ticket_id.clone();
        let mut opened_transport = issued_transport;
        let mut opened_remaining_transports = remaining_transports.clone();
        let mut recovery_candidate = next_fallback
            .is_some()
            .then(|| self.recovery_candidate(&prepared, &remaining_transports))
            .flatten();
        prepared.start_position_seconds = start_position_seconds;
        let view = match self.open_prepared(generation, prepared).await {
            Ok(view) => view,
            Err(error) => {
                if error.code == BackendError::MediaLoadFailed.code()
                    && is_direct_transport(issued_transport)
                {
                    if let Some(recovered) = self
                        .refresh_next_transport(
                            generation,
                            source,
                            access_token,
                            file_id,
                            start_position_seconds,
                            &ticket_id,
                            issued_transport,
                            &remaining_transports,
                            features,
                        )
                        .await?
                    {
                        let mut state = self.state.lock().await;
                        state.current = Some(PlaybackHandle {
                            generation,
                            file_id,
                            view: recovered.view.clone(),
                            transport: recovered.transport,
                            ticket_id: recovered.ticket_id,
                            remaining_transports: recovered.remaining_transports,
                            features,
                            media_recovery_attempted: false,
                        });
                        drop(operation);
                        return Ok(recovered.view);
                    }
                }
                let Some((probe_transport, probe_url)) = recovery_candidate
                    .take()
                    .filter(|_| error.code == BackendError::MediaLoadFailed.code())
                else {
                    return Err(error);
                };
                let probe = tokio::select! {
                    biased;
                    _ = self.cancelled(generation) => return Err(playback_cancelled()),
                    result = capability_probe.check(probe_transport, &probe_url) => result,
                };
                self.ensure_generation(generation)?;
                match probe {
                    CapabilityProbeResult::Refreshable | CapabilityProbeResult::Expired => {}
                    CapabilityProbeResult::Revoked => {
                        self.stop_and_clear().await;
                        return Err(ClientError::reauth(
                            "Playback authorization is no longer valid.",
                        ));
                    }
                    CapabilityProbeResult::Usable | CapabilityProbeResult::Fail => {
                        return Err(error);
                    }
                }
                self.stop_and_clear().await;
                self.ensure_generation(generation)?;
                let refreshed = tokio::select! {
                    biased;
                    _ = self.cancelled(generation) => return Err(playback_cancelled()),
                    refreshed = source.refresh(access_token, &ticket_id) => refreshed,
                };
                let refreshed = match refreshed {
                    Ok(refreshed) => refreshed,
                    Err(error) => {
                        self.clear_current_state().await;
                        return Err(refresh_request_error(error));
                    }
                };
                self.ensure_generation(generation)?;
                let issuance = match refreshed {
                    PlaybackTicketResponse::Issuance(issuance)
                        if issuance.state == PlaybackTicketState::Consuming
                            && issuance.transport.is_some() =>
                    {
                        *issuance
                    }
                    response => {
                        self.clear_current_state().await;
                        return Err(refresh_response_error(&response));
                    }
                };
                if issuance.ticket_id != ticket_id {
                    self.clear_current_state().await;
                    return Err(protocol_error(
                        "The refreshed playback ticket changed identity.",
                    ));
                }
                let next_remaining_transports = issuance.remaining_transports.clone();
                let mut refreshed = match self.prepare_playback(file_id, issuance, features) {
                    Ok(refreshed) => refreshed,
                    Err(error) => {
                        self.clear_current_state().await;
                        return Err(error);
                    }
                };
                let next_transport = refreshed.transport();
                if next_fallback != Some(next_transport) {
                    self.clear_current_state().await;
                    return Err(protocol_error(
                        "The refreshed playback transport did not advance to the advertised fallback.",
                    ));
                }
                refreshed.start_position_seconds = start_position_seconds;
                match self.open_prepared(generation, refreshed).await {
                    Ok(view) => {
                        opened_transport = next_transport;
                        opened_remaining_transports = next_remaining_transports;
                        view
                    }
                    Err(error) => {
                        self.clear_current_state().await;
                        return Err(error);
                    }
                }
            }
        };
        let mut state = self.state.lock().await;
        state.current = Some(PlaybackHandle {
            generation,
            file_id,
            view: view.clone(),
            transport: opened_transport,
            ticket_id: issued_ticket_id,
            remaining_transports: opened_remaining_transports,
            features,
            media_recovery_attempted: false,
        });
        drop(operation);
        Ok(view)
    }

    async fn stop_backend(&self) -> Result<PlaybackView, ClientError> {
        let backend = Arc::clone(&self.backend);
        tauri::async_runtime::spawn_blocking(move || backend.stop())
            .await
            .map_err(|_| {
                ClientError::new(
                    "player_stop_failed",
                    "The native playback task could not confirm process cleanup.",
                )
            })?
            .map_err(backend_error)
    }

    async fn stop_and_clear(&self) {
        let _ = self.stop_backend().await;
        self.clear_current_state().await;
    }

    async fn clear_current_state(&self) {
        self.state.lock().await.current = None;
    }

    async fn open_prepared(
        &self,
        generation: u64,
        prepared: PreparedPlayback,
    ) -> Result<PlaybackView, ClientError> {
        let backend = Arc::clone(&self.backend);
        let mut open_task = tokio::spawn(async move {
            tauri::async_runtime::spawn_blocking(move || backend.open(prepared))
                .await
                .map_err(|_| ClientError::new("player_internal_error", "Playback task failed."))?
                .map_err(backend_error)
        });
        let view = tokio::select! {
            biased;
            _ = self.cancelled(generation) => {
                let _ = (&mut open_task).await;
                let _ = self.stop_backend().await;
                return Err(playback_cancelled());
            }
            result = &mut open_task => result.map_err(|_| {
                ClientError::new("player_internal_error", "Playback task failed.")
            })??,
        };
        if let Err(error) = self.ensure_generation(generation) {
            let _ = self.stop_backend().await;
            return Err(error);
        }
        Ok(view)
    }

    fn recovery_candidate(
        &self,
        prepared: &PreparedPlayback,
        remaining_transports: &[PlaybackTransportKind],
    ) -> Option<(PlaybackTransportKind, String)> {
        if remaining_transports.is_empty() {
            return None;
        }
        let url = prepared.media().url();
        let Ok(parsed) = url::Url::parse(url) else {
            return None;
        };
        let transport = prepared.transport();
        let suffix = recovery_probe_path(&transport)?;
        if !recovery_capability_path(parsed.path(), suffix) {
            return None;
        }
        Some((transport, url.to_owned()))
    }

    /// Refreshes a transport ticket at most one step. The server advances exactly
    /// one candidate per ticket refresh; the new transport is validated and
    /// opened here without ever constructing a second ticket.
    #[allow(clippy::too_many_arguments)]
    async fn refresh_next_transport(
        &self,
        generation: u64,
        source: &dyn PlaybackTicketSource,
        access_token: &str,
        file_id: i64,
        start_position_seconds: Option<f64>,
        ticket_id: &str,
        issued_transport: PlaybackTransportKind,
        remaining_transports: &[PlaybackTransportKind],
        features: PlaybackFeatures,
    ) -> Result<Option<RecoveredPlayback>, ClientError> {
        let Some(expected_fallback) =
            next_playback_fallback(issued_transport, remaining_transports, features)
        else {
            return Ok(None);
        };
        self.stop_and_clear().await;
        self.ensure_generation(generation)?;
        let refreshed = tokio::select! {
            biased;
            _ = self.cancelled(generation) => return Err(playback_cancelled()),
            refreshed = source.refresh(access_token, ticket_id) => refreshed,
        };
        let refreshed = match refreshed {
            Ok(refreshed) => refreshed,
            Err(error) => {
                self.clear_current_state().await;
                return Err(refresh_request_error(error));
            }
        };
        self.ensure_generation(generation)?;
        let issuance = match refreshed {
            PlaybackTicketResponse::Issuance(issuance)
                if issuance.state == PlaybackTicketState::Consuming
                    && issuance.transport.is_some() =>
            {
                *issuance
            }
            response => {
                self.clear_current_state().await;
                return Err(refresh_response_error(&response));
            }
        };
        if issuance.ticket_id != ticket_id {
            self.clear_current_state().await;
            return Err(protocol_error(
                "The refreshed playback ticket changed identity.",
            ));
        }
        let remaining = issuance.remaining_transports.clone();
        let mut prepared = match self.prepare_playback(file_id, issuance, features) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.clear_current_state().await;
                return Err(error);
            }
        };
        let next_transport = prepared.transport();
        if next_transport != expected_fallback {
            self.clear_current_state().await;
            return Err(protocol_error(
                "The refreshed playback transport did not advance to the advertised fallback.",
            ));
        }
        prepared.start_position_seconds = start_position_seconds;
        match self.open_prepared(generation, prepared).await {
            Ok(view) => Ok(Some(RecoveredPlayback {
                view,
                transport: next_transport,
                ticket_id: ticket_id.to_owned(),
                remaining_transports: remaining,
            })),
            Err(error) => {
                self.clear_current_state().await;
                Err(error)
            }
        }
    }

    pub async fn control(
        &self,
        command: PlaybackControlCommand,
        value: Option<f64>,
    ) -> Result<PlaybackView, ClientError> {
        let _operation = self.operation.lock().await;
        let current = self
            .state
            .lock()
            .await
            .current
            .as_ref()
            .map(|handle| handle.file_id)
            .ok_or_else(playback_not_active)?;
        if current <= 0 {
            return Err(playback_not_active());
        }
        // The backend validates and clamps control values before touching the
        // runtime. Keeping this check behind the active-session guard prevents
        // a stale subtitle selection from surfacing as a fatal inactive-session
        // error after playback has already ended.
        validate_control(command, value)?;
        let backend = Arc::clone(&self.backend);
        let view = tauri::async_runtime::spawn_blocking(move || backend.control(command, value))
            .await
            .map_err(|_| ClientError::new("player_internal_error", "Playback task failed."))?
            .map_err(backend_error)?;
        let mut state = self.state.lock().await;
        if let Some(handle) = state.current.as_mut() {
            handle.view = view.clone();
        }
        Ok(view)
    }

    pub async fn status(&self) -> PlaybackView {
        let file_id = {
            let state = self.state.lock().await;
            state.current.as_ref().map(|handle| handle.file_id)
        };
        let Some(file_id) = file_id else {
            return stopped_view(0);
        };
        let backend = Arc::clone(&self.backend);
        match tauri::async_runtime::spawn_blocking(move || backend.snapshot()).await {
            Ok(view) if view.file_id == file_id || view.file_id == 0 => {
                let mut state = self.state.lock().await;
                if let Some(handle) = state.current.as_mut() {
                    handle.view = view.clone();
                }
                view
            }
            _ => {
                let state = self.state.lock().await;
                state
                    .current
                    .as_ref()
                    .map(|handle| handle.view.clone())
                    .unwrap_or_else(|| stopped_view(0))
            }
        }
    }

    /// Attempts one ticket-preserving fallback after a media failure. The
    /// caller supplies the authenticated ticket source so the WebView never
    /// sees ticket state or transport material.
    pub async fn recover_media_failure(
        &self,
        source: &dyn PlaybackTicketSource,
        access_token: &str,
    ) -> Option<PlaybackView> {
        self.recover_after_interruption_inner(source, access_token)
            .await
            .ok()
    }

    /// Revalidates the ticket and, if the native backend reports a media
    /// failure, performs the same one-step fallback used by ordinary playback.
    /// Healthy playback is left running; a terminal ticket stops it and returns
    /// a sanitized, retryable error to the caller.
    pub async fn recover_after_system_event(
        &self,
        source: &dyn PlaybackTicketSource,
        access_token: &str,
    ) -> Result<PlaybackView, ClientError> {
        self.recover_after_interruption_inner(source, access_token)
            .await
    }

    async fn recover_after_interruption_inner(
        &self,
        source: &dyn PlaybackTicketSource,
        access_token: &str,
    ) -> Result<PlaybackView, ClientError> {
        let _operation = self.operation.lock().await;
        let (generation, file_id, ticket_id, transport, remaining_transports, features) = {
            let state = self.state.lock().await;
            let Some(handle) = state.current.as_ref() else {
                return Ok(stopped_view(0));
            };
            if handle.media_recovery_attempted {
                return Err(playback_recovery_failed());
            }
            (
                handle.generation,
                handle.file_id,
                handle.ticket_id.clone(),
                handle.transport,
                handle.remaining_transports.clone(),
                handle.features,
            )
        };

        let ticket = source
            .status(access_token, &ticket_id)
            .await
            .map_err(refresh_request_error)?;
        if ticket.ticket_id != ticket_id {
            return Err(protocol_error(
                "The suspension recovery response changed ticket identity.",
            ));
        }
        match ticket.state {
            PlaybackTicketState::Consuming | PlaybackTicketState::Ready => {}
            PlaybackTicketState::Expired => return Err(playback_ticket_expired()),
            PlaybackTicketState::Revoked => {
                return Err(ClientError::reauth(
                    "Playback authorization is no longer valid.",
                ));
            }
            PlaybackTicketState::Exhausted => {
                return Err(ClientError::new(
                    "playback_transport_exhausted",
                    "No playback transport remains available for this file.",
                ));
            }
            state => return Err(ticket_state_error(&state)),
        }
        self.ensure_generation(generation)?;

        let backend = Arc::clone(&self.backend);
        let view = tauri::async_runtime::spawn_blocking(move || backend.snapshot())
            .await
            .map_err(|_| ClientError::new("player_internal_error", "Playback task failed."))?;
        if view.media_failed {
            let resume = view.position_seconds.max(0.0);
            if next_playback_fallback(transport, &remaining_transports, features).is_none() {
                return Err(playback_recovery_failed());
            }
            {
                let mut state = self.state.lock().await;
                let Some(handle) = state.current.as_mut() else {
                    return Err(playback_not_active());
                };
                if handle.generation != generation {
                    return Err(playback_cancelled());
                }
                handle.media_recovery_attempted = true;
            }
            let recovered = self
                .refresh_next_transport(
                    generation,
                    source,
                    access_token,
                    file_id,
                    Some(resume),
                    &ticket_id,
                    transport,
                    &remaining_transports,
                    features,
                )
                .await?
                .ok_or_else(playback_recovery_failed)?;
            let mut state = self.state.lock().await;
            if !self.is_current_generation(generation) {
                return Err(playback_cancelled());
            }
            state.current = Some(PlaybackHandle {
                generation,
                file_id,
                view: recovered.view.clone(),
                transport: recovered.transport,
                ticket_id: recovered.ticket_id,
                remaining_transports: recovered.remaining_transports,
                features,
                media_recovery_attempted: false,
            });
            return Ok(recovered.view);
        }

        let mut state = self.state.lock().await;
        if let Some(handle) = state.current.as_mut() {
            handle.view = view.clone();
        }
        Ok(view)
    }

    pub async fn stop(&self) -> Result<PlaybackView, ClientError> {
        self.generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let _operation = self.operation.lock().await;
        self.stop_locked().await
    }

    pub async fn set_bounds(
        &self,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    ) -> Result<(), ClientError> {
        let active = self.state.lock().await.current.is_some();
        if !active {
            return Err(playback_not_active());
        }
        let backend = Arc::clone(&self.backend);
        tauri::async_runtime::spawn_blocking(move || backend.set_bounds(x, y, width, height))
            .await
            .map_err(|_| ClientError::new("player_internal_error", "Playback task failed."))?
            .map_err(backend_error)
    }

    pub async fn set_fullscreen(&self, fullscreen: bool) -> Result<(), ClientError> {
        let active = self.state.lock().await.current.is_some();
        if !active {
            return Err(playback_not_active());
        }
        let backend = Arc::clone(&self.backend);
        tauri::async_runtime::spawn_blocking(move || backend.set_fullscreen(fullscreen))
            .await
            .map_err(|_| ClientError::new("player_internal_error", "Playback task failed."))?
            .map_err(backend_error)
    }

    async fn stop_locked(&self) -> Result<PlaybackView, ClientError> {
        let backend = Arc::clone(&self.backend);
        let view = tauri::async_runtime::spawn_blocking(move || backend.stop())
            .await
            .map_err(|_| {
                ClientError::new(
                    "player_stop_failed",
                    "The native playback task could not confirm process cleanup.",
                )
            })?
            .map_err(backend_error)?;
        let mut state = self.state.lock().await;
        state.current = None;
        Ok(view)
    }

    async fn resolve_ticket(
        &self,
        source: &dyn PlaybackTicketSource,
        access_token: &str,
        response: PlaybackTicketResponse,
    ) -> Result<crate::models::PlaybackTicketIssuance, ClientError> {
        match response {
            PlaybackTicketResponse::Issuance(issuance)
                if issuance.state == PlaybackTicketState::Consuming
                    && issuance.transport.is_some() =>
            {
                Ok(*issuance)
            }
            PlaybackTicketResponse::Status {
                ticket,
                retry_after_seconds,
            } if ticket.state == PlaybackTicketState::Probing => {
                self.poll_until_ready(
                    source,
                    access_token,
                    ticket.ticket_id.clone(),
                    retry_after_seconds,
                )
                .await
            }
            response => Err(ticket_state_error(response.state())),
        }
    }

    async fn poll_until_ready(
        &self,
        source: &dyn PlaybackTicketSource,
        access_token: &str,
        ticket_id: String,
        first_delay: Option<u64>,
    ) -> Result<crate::models::PlaybackTicketIssuance, ClientError> {
        let deadline = Instant::now() + PROBE_TIMEOUT;
        let mut delay = bounded_delay(first_delay);

        loop {
            sleep_until(deadline, delay).await?;
            let ticket = source.status(access_token, &ticket_id).await?;
            match ticket.state {
                PlaybackTicketState::Probing => delay = PROBE_POLL_INTERVAL,
                PlaybackTicketState::Ready => {
                    let issuance = source.refresh(access_token, &ticket_id).await?;
                    return match issuance {
                        PlaybackTicketResponse::Issuance(issuance)
                            if issuance.state == PlaybackTicketState::Consuming
                                && issuance.transport.is_some() =>
                        {
                            Ok(*issuance)
                        }
                        response => Err(ticket_state_error(response.state())),
                    };
                }
                PlaybackTicketState::Consuming => {
                    // A status response never carries a transport. Consuming
                    // therefore needs a refresh rather than being treated as a
                    // playable issuance.
                    let issuance = source.refresh(access_token, &ticket_id).await?;
                    return match issuance {
                        PlaybackTicketResponse::Issuance(issuance)
                            if issuance.state == PlaybackTicketState::Consuming
                                && issuance.transport.is_some() =>
                        {
                            Ok(*issuance)
                        }
                        response => Err(ticket_state_error(response.state())),
                    };
                }
                state => return Err(ticket_state_error(&state)),
            }
        }
    }

    fn prepare_playback(
        &self,
        file_id: i64,
        issuance: crate::models::PlaybackTicketIssuance,
        features: PlaybackFeatures,
    ) -> Result<PreparedPlayback, ClientError> {
        let transport = issuance
            .transport
            .ok_or_else(|| protocol_error("The playback ticket did not include a transport."))?;
        let kind = transport.kind();
        if !features.allows(kind) {
            return Err(protocol_error(
                "The server issued a playback transport that was disabled.",
            ));
        }
        let muxed = transport
            .streams()
            .iter()
            .find(|stream| stream.role == PlaybackStreamRole::Muxed);
        let video = transport
            .streams()
            .iter()
            .find(|stream| stream.role == PlaybackStreamRole::Video);
        let audio = transport
            .streams()
            .iter()
            .find(|stream| stream.role == PlaybackStreamRole::Audio);
        let primary = muxed.or(video).ok_or_else(|| {
            protocol_error("The playback transport did not include a playable stream.")
        })?;
        if kind == PlaybackTransportKind::DirectDash
            && (muxed.is_some()
                || video.is_none()
                || audio.is_none()
                || transport.streams().len() != 2)
        {
            return Err(protocol_error(
                "The direct DASH transport must contain exactly one video and one audio stream.",
            ));
        }
        if kind != PlaybackTransportKind::DirectDash && transport.streams().len() > 3 {
            return Err(protocol_error(
                "The playback transport included unexpected stream roles.",
            ));
        }
        let policy = if self.allow_loopback_http {
            MediaPolicy::allow_loopback_http()
        } else {
            MediaPolicy::strict()
        };
        let primary_headers = playback_stream_headers(primary)?;
        let audio_headers = audio
            .map(playback_stream_headers)
            .transpose()?
            .unwrap_or_default();
        let request = MediaLoadRequest {
            url: primary.url.clone(),
            headers: primary_headers,
            audio: audio.map(|stream| MediaStreamRequest {
                url: stream.url.clone(),
                headers: audio_headers,
            }),
        };
        let media = validate_media(request, policy)
            .map_err(|error| ClientError::new(error.code(), error.message()))?;

        let duration_seconds = issuance
            .media
            .as_ref()
            .map(|media| media.duration)
            .filter(|duration| duration.is_finite() && *duration > 0.0)
            .unwrap_or(0.0);
        let subtitles = sanitize_subtitles(&transport);

        Ok(PreparedPlayback {
            file_id,
            transport: kind,
            media,
            duration_seconds,
            subtitles,
            start_position_seconds: None,
            muxed_audio_expected: muxed.is_some() && audio.is_none(),
        })
    }

    fn ensure_generation(&self, expected: u64) -> Result<(), ClientError> {
        let current = self.generation.load(std::sync::atomic::Ordering::SeqCst);
        if current <= expected {
            Ok(())
        } else {
            Err(playback_cancelled())
        }
    }

    fn is_current_generation(&self, expected: u64) -> bool {
        self.generation.load(std::sync::atomic::Ordering::SeqCst) == expected
    }

    async fn cancelled(&self, expected: u64) {
        loop {
            if self.ensure_generation(expected).is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
}

fn sanitize_subtitles(transport: &crate::models::PlaybackTransport) -> Vec<PreparedSubtitle> {
    transport
        .subtitles()
        .iter()
        .take(MAX_SUBTITLES)
        .filter_map(|subtitle| {
            if subtitle.id.is_empty()
                || subtitle.id.len() > MAX_SUBTITLE_ID_BYTES
                || !subtitle
                    .id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
                || subtitle.language.len() > MAX_SUBTITLE_TEXT_BYTES
                || subtitle.label.len() > MAX_SUBTITLE_TEXT_BYTES
            {
                return None;
            }
            let url = subtitle.url.as_ref().filter(|url| {
                url.len() <= MAX_SUBTITLE_URL_BYTES
                    && !url.contains(['\r', '\n'])
                    && subtitle_capability_allowed(url)
            });
            Some(PreparedSubtitle {
                id: subtitle.id.clone(),
                language: subtitle.language.clone(),
                label: subtitle.label.clone(),
                format: subtitle.format.clone(),
                url: url.cloned(),
                default: subtitle.default,
                forced: subtitle.forced,
            })
        })
        .collect()
}

fn playback_stream_headers(
    stream: &crate::models::PlaybackStream,
) -> Result<BTreeMap<String, String>, ClientError> {
    let mut headers = BTreeMap::new();
    for (name, value) in [
        ("Referer", stream.headers.referer.as_deref()),
        ("Origin", stream.headers.origin.as_deref()),
        ("User-Agent", stream.headers.user_agent.as_deref()),
        ("Accept", stream.headers.accept.as_deref()),
        ("Accept-Language", stream.headers.accept_language.as_deref()),
    ] {
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            headers.insert(name.to_owned(), value.to_owned());
        }
    }
    Ok(headers)
}

fn subtitle_capability_allowed(raw: &str) -> bool {
    let Ok(url) = url::Url::parse(raw) else {
        return false;
    };
    if !matches!(url.scheme(), "https" | "http")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    if url.scheme() == "http" && !(cfg!(debug_assertions) && is_loopback_host(&url)) {
        return false;
    }
    let segments = url.path().split('/').collect::<Vec<_>>();
    match segments.as_slice() {
        ["", "api", "v1", "playback", "subtitle-sessions", subtitle, "subtitle.vtt"] => {
            valid_capability_id(subtitle, "ss_")
        }
        ["", "api", "v1", "playback", "media-sessions", media, "subtitle-sessions", subtitle] => {
            valid_capability_id(media, "ms_")
                && subtitle
                    .strip_suffix(".vtt")
                    .is_some_and(|subtitle| valid_capability_id(subtitle, "ss_"))
        }
        _ => false,
    }
}

fn is_loopback_host(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

fn valid_capability_id(value: &str, prefix: &str) -> bool {
    value.strip_prefix(prefix).is_some_and(|suffix| {
        (22..=96).contains(&suffix.len())
            && suffix
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    })
}

fn recovery_probe_path(transport: &PlaybackTransportKind) -> Option<&'static str> {
    match transport {
        PlaybackTransportKind::ServerProxy => Some("stream"),
        PlaybackTransportKind::ServerHls => Some("index.m3u8"),
        PlaybackTransportKind::DirectHttp | PlaybackTransportKind::DirectDash => None,
    }
}

fn is_direct_transport(transport: PlaybackTransportKind) -> bool {
    matches!(
        transport,
        PlaybackTransportKind::DirectHttp | PlaybackTransportKind::DirectDash
    )
}

fn playback_transport_order(features: PlaybackFeatures) -> Vec<PlaybackTransportKind> {
    [
        PlaybackTransportKind::DirectHttp,
        PlaybackTransportKind::DirectDash,
        PlaybackTransportKind::ServerProxy,
        PlaybackTransportKind::ServerHls,
    ]
    .into_iter()
    .filter(|transport| features.allows(*transport))
    .collect()
}

fn next_playback_fallback(
    issued: PlaybackTransportKind,
    remaining: &[PlaybackTransportKind],
    features: PlaybackFeatures,
) -> Option<PlaybackTransportKind> {
    let can_fallback = |transport: PlaybackTransportKind| match issued {
        PlaybackTransportKind::DirectHttp => {
            matches!(
                transport,
                PlaybackTransportKind::ServerProxy | PlaybackTransportKind::ServerHls
            ) && features.allows(transport)
        }
        PlaybackTransportKind::DirectDash | PlaybackTransportKind::ServerProxy => {
            transport == PlaybackTransportKind::ServerHls && features.server_hls_enabled
        }
        PlaybackTransportKind::ServerHls => false,
    };
    remaining
        .iter()
        .copied()
        .find(|transport| can_fallback(*transport))
}

fn recovery_capability_path(path: &str, expected: &str) -> bool {
    let Some(rest) = path.strip_prefix("/api/v1/playback/media-sessions/") else {
        return false;
    };
    let Some((capability, actual_suffix)) = rest.split_once('/') else {
        return false;
    };
    actual_suffix == expected
        && capability.strip_prefix("ms_").is_some_and(|capability| {
            (22..=96).contains(&capability.len())
                && capability
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        })
}

#[cfg(test)]
pub fn playback_capabilities() -> PlaybackClientCapabilities {
    playback_capabilities_for(PlaybackFeatures::new(true, true, false, true))
}

fn playback_capabilities_for(features: PlaybackFeatures) -> PlaybackClientCapabilities {
    PlaybackClientCapabilities {
        platform: "windows".to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        engine: "mpv".to_owned(),
        containers: strings(&["mp4", "mkv", "webm"]),
        video_codecs: strings(&["h264", "hevc", "hevc10"]),
        audio_codecs: strings(&["aac", "eac3", "flac"]),
        subtitle_codecs: strings(&["text", "ass", "pgs"]),
        supports_dash_merge: features.direct_dash_enabled,
        supports_range: true,
        supports_headers: true,
    }
}

pub fn validate_control(
    command: PlaybackControlCommand,
    value: Option<f64>,
) -> Result<(), ClientError> {
    let valid = match command {
        PlaybackControlCommand::Pause
        | PlaybackControlCommand::Play
        | PlaybackControlCommand::TogglePause => value.is_none(),
        PlaybackControlCommand::Seek => {
            value.is_some_and(|value| value.is_finite() && (0.0..=86_400.0).contains(&value))
        }
        PlaybackControlCommand::Volume => {
            value.is_some_and(|value| value.is_finite() && (0.0..=130.0).contains(&value))
        }
        PlaybackControlCommand::Subtitle => value.is_some_and(|value| {
            value.is_finite() && value >= 0.0 && value.fract() == 0.0 && value <= u32::MAX as f64
        }),
    };
    if valid {
        Ok(())
    } else {
        Err(ClientError::invalid_request(
            "The playback command or value is invalid.",
        ))
    }
}

pub fn playback_not_active() -> ClientError {
    ClientError::new("playback_not_active", "No playback session is active.")
}

fn playback_recovery_failed() -> ClientError {
    ClientError::new(
        "playback_recovery_failed",
        "Playback could not continue after the system or network recovered.",
    )
    .with_action("retry_playback")
}

fn playback_cancelled() -> ClientError {
    ClientError::new(
        "playback_cancelled",
        "Playback was cancelled before it started.",
    )
}

pub fn stopped_view(file_id: i64) -> PlaybackView {
    PlaybackView {
        state: "stopped".to_owned(),
        file_id,
        position_seconds: 0.0,
        duration_seconds: 0.0,
        paused: true,
        volume: 100.0,
        subtitles: Vec::new(),
        subtitle_error_code: None,
        media_failed: false,
        error_code: None,
    }
}

fn playback_ticket_expired() -> ClientError {
    ClientError::new(
        "playback_ticket_expired",
        "The playback ticket expired before it could be used.",
    )
    .with_action("request_new_ticket")
}

fn refresh_response_error(response: &PlaybackTicketResponse) -> ClientError {
    match response.state() {
        PlaybackTicketState::Expired => playback_ticket_expired(),
        PlaybackTicketState::Revoked => {
            ClientError::reauth("Playback authorization is no longer valid.")
        }
        PlaybackTicketState::Exhausted => ClientError::new(
            "playback_transport_exhausted",
            "No playback transport remains available for this file.",
        ),
        state => ticket_state_error(state),
    }
}

fn refresh_request_error(error: ClientError) -> ClientError {
    match error.status {
        Some(403) => ClientError::reauth("Playback authorization is no longer valid."),
        Some(410) => playback_ticket_expired(),
        _ => error,
    }
}

fn backend_error(error: BackendError) -> ClientError {
    ClientError::new(error.code(), error.message())
}

fn ticket_state_error(state: &PlaybackTicketState) -> ClientError {
    match state {
        PlaybackTicketState::Unsupported => ClientError::new(
            "unsupported_media",
            "This file cannot be played on the current device.",
        ),
        PlaybackTicketState::Failed => ClientError::new(
            "playback_probe_failed",
            "The server could not prepare this file for playback.",
        ),
        PlaybackTicketState::Expired => ClientError::new(
            "playback_ticket_expired",
            "The playback ticket expired before it could be used.",
        ),
        PlaybackTicketState::Revoked => ClientError::new(
            "playback_ticket_revoked",
            "The playback ticket is no longer valid.",
        ),
        PlaybackTicketState::Exhausted => ClientError::new(
            "playback_transport_exhausted",
            "No playback transport remains available for this file.",
        ),
        PlaybackTicketState::Probing => ClientError::new(
            "playback_probe_timeout",
            "The server did not finish probing this file in time.",
        ),
        PlaybackTicketState::Ready => ClientError::new(
            "playback_ticket_not_consumed",
            "The playback ticket is ready but no transport was issued.",
        ),
        PlaybackTicketState::Consuming => ClientError::new(
            "protocol_error",
            "The playback ticket did not include a transport.",
        ),
    }
}

fn protocol_error(message: &'static str) -> ClientError {
    ClientError::new("protocol_error", message)
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn bounded_delay(value: Option<u64>) -> Duration {
    value
        .filter(|seconds| (1..=30).contains(seconds))
        .map(Duration::from_secs)
        .unwrap_or(PROBE_POLL_INTERVAL)
}

async fn sleep_until(deadline: Instant, delay: Duration) -> Result<(), ClientError> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(ticket_state_error(&PlaybackTicketState::Probing));
    }
    tokio::time::sleep(delay.min(remaining)).await;
    if Instant::now() >= deadline {
        Err(ticket_state_error(&PlaybackTicketState::Probing))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::models::{
        PlaybackMediaAudio, PlaybackMediaSummary, PlaybackMediaVideo, PlaybackStream,
        PlaybackStreamHeaders, PlaybackSubtitle, PlaybackTicket, PlaybackTicketIssuance,
        PlaybackTransport,
    };

    struct FakeTickets {
        create_calls: AtomicUsize,
        status_calls: AtomicUsize,
        refresh_calls: AtomicUsize,
        responses: Mutex<Vec<PlaybackTicketResponse>>,
        statuses: Mutex<Vec<PlaybackTicket>>,
        refresh_error: Mutex<Option<ClientError>>,
        created: Mutex<Vec<String>>,
        last_create: Mutex<Option<(PlaybackClientCapabilities, Vec<PlaybackTransportKind>)>>,
    }

    impl FakeTickets {
        fn new(responses: Vec<PlaybackTicketResponse>, statuses: Vec<PlaybackTicket>) -> Self {
            Self {
                create_calls: AtomicUsize::new(0),
                status_calls: AtomicUsize::new(0),
                refresh_calls: AtomicUsize::new(0),
                responses: Mutex::new(responses),
                statuses: Mutex::new(statuses),
                refresh_error: Mutex::new(None),
                created: Mutex::new(Vec::new()),
                last_create: Mutex::new(None),
            }
        }

        async fn set_refresh_error(&self, error: ClientError) {
            *self.refresh_error.lock().await = Some(error);
        }
    }

    #[async_trait::async_trait]
    impl PlaybackTicketSource for FakeTickets {
        async fn create(
            &self,
            _access_token: &str,
            _file_id: i64,
            _device_id: &str,
            client: &PlaybackClientCapabilities,
            preferred_transports: &[PlaybackTransportKind],
        ) -> Result<PlaybackTicketResponse, ClientError> {
            self.create_calls.fetch_add(1, Ordering::SeqCst);
            self.created.lock().await.push("create".to_owned());
            *self.last_create.lock().await = Some((client.clone(), preferred_transports.to_vec()));
            self.responses
                .lock()
                .await
                .pop()
                .ok_or_else(|| ClientError::new("test_exhausted", "No create response."))
        }

        async fn status(
            &self,
            _access_token: &str,
            _ticket_id: &str,
        ) -> Result<PlaybackTicket, ClientError> {
            self.status_calls.fetch_add(1, Ordering::SeqCst);
            self.created.lock().await.push("status".to_owned());
            self.statuses
                .lock()
                .await
                .pop()
                .ok_or_else(|| ClientError::new("test_exhausted", "No status response."))
        }

        async fn refresh(
            &self,
            _access_token: &str,
            _ticket_id: &str,
        ) -> Result<PlaybackTicketResponse, ClientError> {
            self.refresh_calls.fetch_add(1, Ordering::SeqCst);
            self.created.lock().await.push("refresh".to_owned());
            if let Some(error) = self.refresh_error.lock().await.take() {
                return Err(error);
            }
            self.responses
                .lock()
                .await
                .pop()
                .ok_or_else(|| ClientError::new("test_exhausted", "No refresh response."))
        }
    }

    type OpenedMedia = (String, Vec<String>, Option<(String, Vec<String>)>);

    struct FakeBackend {
        opens: AtomicUsize,
        stops: AtomicUsize,
        fail_opens: std::sync::Mutex<usize>,
        fail_error: std::sync::Mutex<BackendError>,
        stop_error: std::sync::Mutex<Option<BackendError>>,
        current_file_id: AtomicUsize,
        opened: std::sync::Mutex<Option<OpenedMedia>>,
        state: Mutex<PlaybackView>,
    }

    impl FakeBackend {
        fn new() -> Self {
            Self {
                opens: AtomicUsize::new(0),
                stops: AtomicUsize::new(0),
                fail_opens: std::sync::Mutex::new(0),
                fail_error: std::sync::Mutex::new(BackendError::MediaLoadFailed),
                stop_error: std::sync::Mutex::new(None),
                current_file_id: AtomicUsize::new(0),
                opened: std::sync::Mutex::new(None),
                state: Mutex::new(PlaybackView {
                    state: "playing".to_owned(),
                    file_id: 0,
                    position_seconds: 12.0,
                    duration_seconds: 120.0,
                    paused: false,
                    volume: 0.8,
                    subtitles: Vec::new(),
                    subtitle_error_code: None,
                    media_failed: false,
                    error_code: None,
                }),
            }
        }
    }

    impl PlayerBackend for FakeBackend {
        fn open(&self, media: PreparedPlayback) -> Result<PlaybackView, BackendError> {
            self.opens.fetch_add(1, Ordering::SeqCst);
            if let Ok(mut remaining) = self.fail_opens.lock() {
                if *remaining > 0 {
                    *remaining -= 1;
                    return Err(*self.fail_error.lock().expect("fake backend error"));
                }
            }
            self.current_file_id
                .store(media.file_id() as usize, Ordering::SeqCst);
            *self.opened.lock().expect("opened streams") = Some((
                media.media().url().to_owned(),
                media.media().header_fields(),
                media
                    .media()
                    .audio()
                    .map(|audio| (audio.url().to_owned(), audio.header_fields())),
            ));
            let mut view = self.state.try_lock().expect("fake backend is uncontended");
            view.file_id = media.file_id();
            view.duration_seconds = media.duration_seconds();
            view.position_seconds = 12.0;
            view.state = "playing".to_owned();
            view.paused = false;
            view.position_seconds = media.start_position_seconds().unwrap_or(12.0);
            Ok(view.clone())
        }

        fn control(
            &self,
            command: PlaybackControlCommand,
            value: Option<f64>,
        ) -> Result<PlaybackView, BackendError> {
            let mut view = self.state.try_lock().expect("fake backend is uncontended");
            match command {
                PlaybackControlCommand::Pause => {
                    view.paused = true;
                    view.state = "paused".to_owned();
                }
                PlaybackControlCommand::Play => {
                    view.paused = false;
                    view.state = "playing".to_owned();
                }
                PlaybackControlCommand::TogglePause => {
                    view.paused = !view.paused;
                    view.state = if view.paused { "paused" } else { "playing" }.to_owned();
                }
                PlaybackControlCommand::Seek => {
                    view.position_seconds = value.unwrap_or(view.position_seconds);
                }
                PlaybackControlCommand::Volume => {
                    view.volume = value.unwrap_or(view.volume) / 100.0;
                }
                PlaybackControlCommand::Subtitle => {}
            }
            Ok(view.clone())
        }

        fn snapshot(&self) -> PlaybackView {
            let mut view = self
                .state
                .try_lock()
                .expect("fake backend is uncontended")
                .clone();
            view.file_id = self.current_file_id.load(Ordering::SeqCst) as i64;
            view
        }

        fn stop(&self) -> Result<PlaybackView, BackendError> {
            self.stops.fetch_add(1, Ordering::SeqCst);
            if let Some(error) = self.stop_error.lock().expect("stop error").take() {
                return Err(error);
            }
            let mut view = self.state.try_lock().expect("fake backend is uncontended");
            view.state = "stopped".to_owned();
            view.paused = true;
            view.position_seconds = 0.0;
            self.current_file_id.store(0, Ordering::SeqCst);
            Ok(view.clone())
        }
    }

    struct FakeProbe {
        calls: AtomicUsize,
        result: CapabilityProbeResult,
    }

    #[async_trait::async_trait]
    impl CapabilityProbe for FakeProbe {
        async fn check(
            &self,
            _transport: PlaybackTransportKind,
            _stream_url: &str,
        ) -> CapabilityProbeResult {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.result
        }
    }

    fn media() -> PlaybackMediaSummary {
        PlaybackMediaSummary {
            container: "mp4".to_owned(),
            duration: 120.0,
            video: PlaybackMediaVideo {
                codec: "h264".to_owned(),
                width: Some(1920),
                height: Some(1080),
                bit_depth: Some(8),
                hdr: None,
            },
            audio: vec![PlaybackMediaAudio {
                codec: "aac".to_owned(),
                channels: 2,
                language: Some("jpn".to_owned()),
            }],
        }
    }

    fn no_subtitle_transport(mut transport: PlaybackTransport) -> PlaybackTransport {
        match &mut transport {
            PlaybackTransport::DirectHttp { subtitles, .. }
            | PlaybackTransport::DirectDash { subtitles, .. }
            | PlaybackTransport::ServerProxy { subtitles, .. }
            | PlaybackTransport::ServerHls { subtitles, .. } => subtitles.clear(),
        }
        transport
    }

    fn server_proxy_transport() -> PlaybackTransport {
        PlaybackTransport::ServerProxy {
            media_session: crate::models::PlaybackMediaSession {
                idle_expires_at: "2026-11-26T12:20:00Z".to_owned(),
                absolute_expires_at: "2026-11-26T18:05:00Z".to_owned(),
            },
            streams: vec![PlaybackStream {
                role: PlaybackStreamRole::Muxed,
                url: "https://media.example.invalid/api/v1/playback/media-sessions/ms_abcdefghijklmnopqrstuv/stream"
                    .to_owned(),
                mime: "video/mp4".to_owned(),
                headers: PlaybackStreamHeaders::default(),
                range: true,
            }],
            subtitles: Vec::new(),
        }
    }

    fn server_hls_transport() -> PlaybackTransport {
        PlaybackTransport::ServerHls {
            media_session: crate::models::PlaybackMediaSession {
                idle_expires_at: "2026-11-26T12:20:00Z".to_owned(),
                absolute_expires_at: "2026-11-26T18:05:00Z".to_owned(),
            },
            streams: vec![PlaybackStream {
                role: PlaybackStreamRole::Muxed,
                url: "https://media.example.invalid/api/v1/playback/media-sessions/ms_abcdefghijklmnopqrstuv/index.m3u8"
                    .to_owned(),
                mime: "application/vnd.apple.mpegurl".to_owned(),
                headers: PlaybackStreamHeaders::default(),
                range: true,
            }],
            subtitles: Vec::new(),
        }
    }

    fn transport() -> PlaybackTransport {
        PlaybackTransport::DirectHttp {
            source_expires_at: None,
            streams: vec![PlaybackStream {
                role: PlaybackStreamRole::Muxed,
                url: "https://media.example.invalid/video.mp4".to_owned(),
                mime: "video/mp4".to_owned(),
                headers: PlaybackStreamHeaders::default(),
                range: true,
            }],
            subtitles: vec![PlaybackSubtitle {
                id: "sub_1".to_owned(),
                language: "zh".to_owned(),
                label: "Chinese".to_owned(),
                format: PlaybackSubtitleFormat::Vtt,
                url: Some(
                    "https://media.example.invalid/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/subtitle.vtt"
                        .to_owned(),
                ),
                default: true,
                forced: false,
            }],
        }
    }

    fn direct_dash_transport(headers: PlaybackStreamHeaders) -> PlaybackTransport {
        PlaybackTransport::DirectDash {
            streams: vec![
                PlaybackStream {
                    role: PlaybackStreamRole::Video,
                    url: "https://media.example.invalid/video.mp4".to_owned(),
                    mime: "video/mp4".to_owned(),
                    headers: headers.clone(),
                    range: false,
                },
                PlaybackStream {
                    role: PlaybackStreamRole::Audio,
                    url: "https://media.example.invalid/audio.mp4".to_owned(),
                    mime: "audio/mp4".to_owned(),
                    headers,
                    range: false,
                },
            ],
            subtitles: Vec::new(),
        }
    }

    fn direct_http_transport() -> PlaybackTransport {
        no_subtitle_transport(transport())
    }

    fn ticket_responses(responses: Vec<PlaybackTicketResponse>) -> Vec<PlaybackTicketResponse> {
        responses.into_iter().rev().collect()
    }

    fn terminal_refresh(state: PlaybackTicketState) -> PlaybackTicketResponse {
        PlaybackTicketResponse::Status {
            ticket: Box::new(PlaybackTicket {
                ticket_id: "pt_abcdefgh".to_owned(),
                state,
                contract_version: 1,
                expires_at: "2026-11-26T12:00:00Z".to_owned(),
                media: None,
                remaining_transports: Vec::new(),
                message: None,
                failure_code: None,
            }),
            retry_after_seconds: None,
        }
    }

    fn issuance(transport: PlaybackTransport) -> PlaybackTicketResponse {
        issuance_with_remaining(transport, Vec::new())
    }

    fn issuance_with_remaining(
        transport: PlaybackTransport,
        remaining_transports: Vec<PlaybackTransportKind>,
    ) -> PlaybackTicketResponse {
        issuance_with_id_and_remaining("pt_abcdefgh", transport, remaining_transports)
    }

    fn issuance_with_id_and_remaining(
        ticket_id: &str,
        transport: PlaybackTransport,
        remaining_transports: Vec<PlaybackTransportKind>,
    ) -> PlaybackTicketResponse {
        PlaybackTicketResponse::Issuance(Box::new(PlaybackTicketIssuance {
            ticket_id: ticket_id.to_owned(),
            state: PlaybackTicketState::Consuming,
            contract_version: 1,
            expires_at: "2026-11-26T12:00:00Z".to_owned(),
            transport: Some(transport),
            media: Some(media()),
            remaining_transports,
            message: None,
            failure_code: None,
        }))
    }

    fn probing() -> PlaybackTicketResponse {
        PlaybackTicketResponse::Status {
            ticket: Box::new(PlaybackTicket {
                ticket_id: "pt_abcdefgh".to_owned(),
                state: PlaybackTicketState::Probing,
                contract_version: 1,
                expires_at: "2026-11-26T12:00:00Z".to_owned(),
                media: None,
                remaining_transports: vec![PlaybackTransportKind::DirectHttp],
                message: None,
                failure_code: None,
            }),
            retry_after_seconds: Some(1),
        }
    }

    fn ready_status() -> PlaybackTicket {
        PlaybackTicket {
            ticket_id: "pt_abcdefgh".to_owned(),
            state: PlaybackTicketState::Ready,
            contract_version: 1,
            expires_at: "2026-11-26T12:00:00Z".to_owned(),
            media: Some(media()),
            remaining_transports: vec![PlaybackTransportKind::DirectHttp],
            message: None,
            failure_code: None,
        }
    }

    fn consuming_status() -> PlaybackTicket {
        PlaybackTicket {
            ticket_id: "pt_abcdefgh".to_owned(),
            state: PlaybackTicketState::Consuming,
            contract_version: 1,
            expires_at: "2026-11-26T12:00:00Z".to_owned(),
            media: Some(media()),
            remaining_transports: Vec::new(),
            message: None,
            failure_code: None,
        }
    }

    #[tokio::test]
    async fn probing_waits_then_refreshes_exactly_once() {
        let tickets = Arc::new(FakeTickets::new(
            vec![issuance(transport()), probing()],
            vec![ready_status()],
        ));
        let backend = Arc::new(FakeBackend::new());
        let service = PlaybackSessionService::new(backend.clone(), true);

        let view = service
            .start(tickets.as_ref(), "access", "dev_1", 42)
            .await
            .expect("playback starts");
        assert_eq!(view.file_id, 42);
        assert_eq!(view.state, "playing");
        assert_eq!(tickets.create_calls.load(Ordering::SeqCst), 1);
        assert_eq!(tickets.status_calls.load(Ordering::SeqCst), 1);
        assert_eq!(tickets.refresh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            tickets.created.lock().await.as_slice(),
            ["create", "status", "refresh"]
        );
        assert_eq!(backend.opens.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn expired_capability_refreshes_once_to_a_different_transport() {
        let tickets = Arc::new(FakeTickets::new(
            ticket_responses(vec![
                issuance_with_remaining(
                    server_proxy_transport(),
                    vec![PlaybackTransportKind::ServerHls],
                ),
                issuance_with_remaining(server_hls_transport(), Vec::new()),
            ]),
            Vec::new(),
        ));
        let backend = Arc::new(FakeBackend::new());
        *backend.fail_opens.lock().expect("fail count") = 1;
        let probe = Arc::new(FakeProbe {
            calls: AtomicUsize::new(0),
            result: CapabilityProbeResult::Expired,
        });
        let service = PlaybackSessionService::new(backend.clone(), true);

        let view = service
            .start_with_capability_probe(
                tickets.as_ref(),
                probe.as_ref(),
                "access",
                "dev_1",
                42,
                Some(17.0),
            )
            .await
            .expect("recovered playback");
        assert_eq!(view.state, "playing");
        assert_eq!(backend.opens.load(Ordering::SeqCst), 2);
        assert_eq!(probe.calls.load(Ordering::SeqCst), 1);
        assert_eq!(tickets.refresh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(view.position_seconds, 17.0);
        assert_eq!(
            tickets.created.lock().await.as_slice(),
            ["create", "refresh"]
        );
    }

    #[tokio::test]
    async fn replacement_open_failure_is_terminal_without_a_second_refresh() {
        let tickets = Arc::new(FakeTickets::new(
            ticket_responses(vec![
                issuance_with_remaining(
                    server_proxy_transport(),
                    vec![PlaybackTransportKind::ServerHls],
                ),
                issuance_with_remaining(server_hls_transport(), Vec::new()),
            ]),
            Vec::new(),
        ));
        let backend = Arc::new(FakeBackend::new());
        *backend.fail_opens.lock().expect("fail count") = 2;
        let probe = Arc::new(FakeProbe {
            calls: AtomicUsize::new(0),
            result: CapabilityProbeResult::Refreshable,
        });
        let service = PlaybackSessionService::new(backend.clone(), true);

        let error = service
            .start_with_capability_probe(
                tickets.as_ref(),
                probe.as_ref(),
                "access",
                "dev_1",
                42,
                None,
            )
            .await
            .expect_err("the second transport failure is terminal");
        assert_eq!(error.code, "player_media_load_failed");
        assert_eq!(tickets.refresh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(probe.calls.load(Ordering::SeqCst), 1);
        assert_eq!(backend.opens.load(Ordering::SeqCst), 2);
        assert_eq!(service.status().await.file_id, 0);
    }

    #[tokio::test]
    async fn refreshed_ticket_must_keep_identity_and_advance_transport() {
        for (ticket_id, next_transport, message) in [
            (
                "pt_differentticket",
                server_hls_transport(),
                "The refreshed playback ticket changed identity.",
            ),
            (
                "pt_abcdefgh",
                server_proxy_transport(),
                "The refreshed playback transport did not advance to the advertised fallback.",
            ),
        ] {
            let tickets = Arc::new(FakeTickets::new(
                ticket_responses(vec![
                    issuance_with_remaining(
                        server_proxy_transport(),
                        vec![PlaybackTransportKind::ServerHls],
                    ),
                    issuance_with_id_and_remaining(ticket_id, next_transport, Vec::new()),
                ]),
                Vec::new(),
            ));
            let backend = Arc::new(FakeBackend::new());
            *backend.fail_opens.lock().expect("fail count") = 1;
            let probe = Arc::new(FakeProbe {
                calls: AtomicUsize::new(0),
                result: CapabilityProbeResult::Refreshable,
            });
            let service = PlaybackSessionService::new(backend.clone(), true);
            let error = service
                .start_with_capability_probe(
                    tickets.as_ref(),
                    probe.as_ref(),
                    "access",
                    "dev_1",
                    42,
                    None,
                )
                .await
                .expect_err("invalid refresh response");
            assert_eq!(error.code, "protocol_error");
            assert_eq!(error.message, message);
            assert_eq!(tickets.refresh_calls.load(Ordering::SeqCst), 1);
            assert_eq!(backend.opens.load(Ordering::SeqCst), 1);
            assert_eq!(service.status().await.file_id, 0);
        }
    }

    #[tokio::test]
    async fn refresh_terminal_states_keep_actionable_error_codes() {
        for (state, code, action) in [
            (
                PlaybackTicketState::Expired,
                "playback_ticket_expired",
                Some("request_new_ticket"),
            ),
            (
                PlaybackTicketState::Revoked,
                "reauth_required",
                Some("reauth"),
            ),
            (
                PlaybackTicketState::Exhausted,
                "playback_transport_exhausted",
                None,
            ),
        ] {
            let tickets = Arc::new(FakeTickets::new(
                ticket_responses(vec![
                    issuance_with_remaining(
                        server_proxy_transport(),
                        vec![PlaybackTransportKind::ServerHls],
                    ),
                    terminal_refresh(state.clone()),
                ]),
                Vec::new(),
            ));
            let backend = Arc::new(FakeBackend::new());
            *backend.fail_opens.lock().expect("fail count") = 1;
            let probe = Arc::new(FakeProbe {
                calls: AtomicUsize::new(0),
                result: CapabilityProbeResult::Expired,
            });
            let service = PlaybackSessionService::new(backend.clone(), true);
            let error = service
                .start_with_capability_probe(
                    tickets.as_ref(),
                    probe.as_ref(),
                    "access",
                    "dev_1",
                    42,
                    None,
                )
                .await
                .expect_err("terminal refresh response");
            assert_eq!(error.code, code, "{state:?}");
            assert_eq!(error.action.as_deref(), action, "{state:?}");
            assert_eq!(tickets.refresh_calls.load(Ordering::SeqCst), 1);
        }
    }

    #[tokio::test]
    async fn decode_failure_never_probes_or_refreshes() {
        let tickets = Arc::new(FakeTickets::new(
            vec![issuance_with_remaining(
                server_proxy_transport(),
                vec![PlaybackTransportKind::ServerHls],
            )],
            Vec::new(),
        ));
        let backend = Arc::new(FakeBackend::new());
        *backend.fail_opens.lock().expect("fail count") = 1;
        *backend.fail_error.lock().expect("fail error") = BackendError::MediaDecodeFailed;
        let probe = Arc::new(FakeProbe {
            calls: AtomicUsize::new(0),
            result: CapabilityProbeResult::Expired,
        });
        let service = PlaybackSessionService::new(backend, true);
        let error = service
            .start_with_capability_probe(
                tickets.as_ref(),
                probe.as_ref(),
                "access",
                "dev_1",
                42,
                None,
            )
            .await
            .expect_err("decode failure is terminal");
        assert_eq!(error.code, "player_media_decode_failed");
        assert_eq!(probe.calls.load(Ordering::SeqCst), 0);
        assert_eq!(tickets.refresh_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn direct_dash_does_not_use_a_server_proxy_fallback() {
        let tickets = Arc::new(FakeTickets::new(
            vec![issuance_with_remaining(
                direct_dash_transport(PlaybackStreamHeaders::default()),
                vec![PlaybackTransportKind::ServerProxy],
            )],
            Vec::new(),
        ));
        let backend = Arc::new(FakeBackend::new());
        *backend.fail_opens.lock().expect("fail count") = 1;
        let probe = Arc::new(FakeProbe {
            calls: AtomicUsize::new(0),
            result: CapabilityProbeResult::Expired,
        });
        let service = PlaybackSessionService::new(backend, true);
        let error = service
            .start_with_capability_probe_and_features(
                tickets.as_ref(),
                probe.as_ref(),
                PlaybackFeatures::new(true, true, true, true),
                "access",
                "dev_1",
                42,
                None,
            )
            .await
            .expect_err("direct-dash cannot use a server-proxy fallback");
        assert_eq!(error.code, "player_media_load_failed");
        assert_eq!(probe.calls.load(Ordering::SeqCst), 0);
        assert_eq!(tickets.refresh_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn non_refreshable_probe_results_are_terminal() {
        for result in [
            CapabilityProbeResult::Usable,
            CapabilityProbeResult::Fail,
            CapabilityProbeResult::Revoked,
        ] {
            let tickets = Arc::new(FakeTickets::new(
                vec![issuance_with_remaining(
                    server_proxy_transport(),
                    vec![PlaybackTransportKind::ServerHls],
                )],
                Vec::new(),
            ));
            let backend = Arc::new(FakeBackend::new());
            *backend.fail_opens.lock().expect("fail count") = 1;
            let probe = Arc::new(FakeProbe {
                calls: AtomicUsize::new(0),
                result,
            });
            let service = PlaybackSessionService::new(backend.clone(), true);
            let error = service
                .start_with_capability_probe(
                    tickets.as_ref(),
                    probe.as_ref(),
                    "access",
                    "dev_1",
                    42,
                    None,
                )
                .await
                .expect_err("terminal probe result");
            let expected = if result == CapabilityProbeResult::Revoked {
                "reauth_required"
            } else {
                "player_media_load_failed"
            };
            assert_eq!(error.code, expected, "{result:?}");
            assert_eq!(probe.calls.load(Ordering::SeqCst), 1, "{result:?}");
            assert_eq!(
                tickets.refresh_calls.load(Ordering::SeqCst),
                0,
                "{result:?}"
            );
            assert_eq!(service.status().await.file_id, 0, "{result:?}");
        }
    }

    #[tokio::test]
    async fn refresh_request_http_errors_are_projected_to_ticket_actions() {
        for (status, code, action) in [
            (403, "reauth_required", Some("reauth")),
            (410, "playback_ticket_expired", Some("request_new_ticket")),
            (409, "server_error", None),
        ] {
            let tickets = Arc::new(FakeTickets::new(
                ticket_responses(vec![
                    issuance_with_remaining(
                        server_proxy_transport(),
                        vec![PlaybackTransportKind::ServerHls],
                    ),
                    PlaybackTicketResponse::Issuance(Box::new(
                        crate::models::PlaybackTicketIssuance {
                            ticket_id: "pt_abcdefgh".to_owned(),
                            state: PlaybackTicketState::Consuming,
                            contract_version: 1,
                            expires_at: "2026-11-26T12:00:00Z".to_owned(),
                            transport: None,
                            media: None,
                            remaining_transports: Vec::new(),
                            message: None,
                            failure_code: None,
                        },
                    )),
                ]),
                Vec::new(),
            ));
            tickets
                .set_refresh_error(ClientError::new("server_error", "refresh").with_status(status))
                .await;
            let backend = Arc::new(FakeBackend::new());
            *backend.fail_opens.lock().expect("fail count") = 1;
            let probe = Arc::new(FakeProbe {
                calls: AtomicUsize::new(0),
                result: CapabilityProbeResult::Expired,
            });
            let service = PlaybackSessionService::new(backend.clone(), true);
            let error = service
                .start_with_capability_probe(
                    tickets.as_ref(),
                    probe.as_ref(),
                    "access",
                    "dev_1",
                    42,
                    None,
                )
                .await
                .expect_err("refresh request error");
            assert_eq!(error.code, code, "{status}");
            assert_eq!(error.action.as_deref(), action, "{status}");
            assert_eq!(tickets.refresh_calls.load(Ordering::SeqCst), 1, "{status}");
            assert_eq!(service.status().await.file_id, 0, "{status}");
        }
    }

    #[tokio::test]
    async fn direct_issuance_is_consumed_without_polling_or_refresh() {
        let tickets = Arc::new(FakeTickets::new(vec![issuance(transport())], Vec::new()));
        let backend = Arc::new(FakeBackend::new());
        let service = PlaybackSessionService::new(backend, true);

        service
            .start(tickets.as_ref(), "access", "dev_1", 42)
            .await
            .expect("direct playback starts");
        assert_eq!(tickets.status_calls.load(Ordering::SeqCst), 0);
        assert_eq!(tickets.refresh_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn muxed_audio_expectation_follows_the_issued_stream_role() {
        for (transport, expected) in [
            (transport(), true),
            (server_hls_transport(), true),
            (
                PlaybackTransport::DirectHttp {
                    source_expires_at: None,
                    streams: vec![
                        PlaybackStream {
                            role: PlaybackStreamRole::Video,
                            url: "https://media.example.invalid/video.mp4".to_owned(),
                            mime: "video/mp4".to_owned(),
                            headers: PlaybackStreamHeaders::default(),
                            range: true,
                        },
                        PlaybackStream {
                            role: PlaybackStreamRole::Audio,
                            url: "https://media.example.invalid/audio.mp4".to_owned(),
                            mime: "audio/mp4".to_owned(),
                            headers: PlaybackStreamHeaders::default(),
                            range: true,
                        },
                    ],
                    subtitles: Vec::new(),
                },
                false,
            ),
        ] {
            let service = PlaybackSessionService::new(Arc::new(FakeBackend::new()), true);
            let prepared = match issuance(transport) {
                PlaybackTicketResponse::Issuance(issuance) => service.prepare_playback(
                    42,
                    *issuance,
                    PlaybackFeatures::new(true, true, false, true),
                ),
                _ => unreachable!("issuance helper"),
            };
            assert_eq!(
                prepared.expect("prepare transport").muxed_audio_expected(),
                expected
            );
        }
    }

    #[tokio::test]
    async fn concurrent_start_and_refresh_are_single_flight() {
        let tickets = Arc::new(FakeTickets::new(
            vec![issuance(transport()), issuance(transport())],
            Vec::new(),
        ));
        let backend = Arc::new(FakeBackend::new());
        let service = Arc::new(PlaybackSessionService::new(backend, true));

        let first = {
            let service = Arc::clone(&service);
            let tickets = Arc::clone(&tickets);
            tokio::spawn(
                async move { service.start(tickets.as_ref(), "access", "dev_1", 42).await },
            )
        };
        let second = {
            let service = Arc::clone(&service);
            let tickets = Arc::clone(&tickets);
            tokio::spawn(
                async move { service.start(tickets.as_ref(), "access", "dev_1", 43).await },
            )
        };
        let first = first.await.expect("first task");
        let second = second.await.expect("second task");
        assert!(
            first.is_ok() || second.is_ok(),
            "at least one start must succeed: {first:?} / {second:?}"
        );
        assert!(
            first
                .as_ref()
                .err()
                .is_none_or(|error| error.code == "playback_cancelled"),
            "superseded starts fail closed: {first:?}"
        );
        assert!(
            second
                .as_ref()
                .err()
                .is_none_or(|error| error.code == "playback_cancelled"),
            "superseded starts fail closed: {second:?}"
        );
        assert!(
            tickets.create_calls.load(Ordering::SeqCst) <= 2,
            "the superseding start may cancel before ticket creation"
        );
        assert!(service.status().await.file_id > 0);
    }

    #[tokio::test]
    async fn status_refreshes_from_the_backend_snapshot() {
        let tickets = Arc::new(FakeTickets::new(vec![issuance(transport())], Vec::new()));
        let backend = Arc::new(FakeBackend::new());
        let service = PlaybackSessionService::new(backend.clone(), true);

        let initial = service
            .start(tickets.as_ref(), "access", "dev_1", 42)
            .await
            .expect("playback");
        assert_eq!(initial.position_seconds, 12.0);

        backend.state.lock().await.position_seconds = 37.0;
        let snapshot = service.status().await;
        assert_eq!(snapshot.file_id, 42);
        assert_eq!(snapshot.position_seconds, 37.0);
    }

    #[tokio::test]
    async fn unconfirmed_backend_stop_is_reported_instead_of_a_false_stopped_view() {
        let backend = Arc::new(FakeBackend::new());
        *backend.stop_error.lock().expect("stop error") = Some(BackendError::StopFailed);
        let service = PlaybackSessionService::new(backend.clone(), true);

        let error = service
            .stop()
            .await
            .expect_err("unconfirmed process cleanup must fail");
        assert_eq!(error.code, "player_stop_failed");
        assert_eq!(backend.stops.load(Ordering::SeqCst), 1);
        assert_eq!(service.status().await.state, "stopped");
    }

    #[tokio::test]
    async fn stop_invalidates_the_probe_and_does_not_allow_a_late_ticket() {
        let tickets = Arc::new(FakeTickets::new(
            vec![issuance(transport()), probing()],
            vec![ready_status()],
        ));
        let backend = Arc::new(FakeBackend::new());
        let service = Arc::new(PlaybackSessionService::new(backend.clone(), true));
        let start = {
            let service = Arc::clone(&service);
            let tickets = Arc::clone(&tickets);
            tokio::spawn(
                async move { service.start(tickets.as_ref(), "access", "dev_1", 42).await },
            )
        };

        tokio::task::yield_now().await;
        let _ = service.stop().await;
        let error = start
            .await
            .expect("start task")
            .expect_err("a stopped probe must not open playback");
        assert_eq!(error.code, "playback_cancelled");
        assert_eq!(backend.opens.load(Ordering::SeqCst), 0);
        assert_eq!(service.status().await.state, "stopped");
    }

    #[tokio::test]
    async fn stop_cancels_a_reserved_start_before_ticket_creation() {
        let tickets = Arc::new(FakeTickets::new(vec![issuance(transport())], Vec::new()));
        let backend = Arc::new(FakeBackend::new());
        let service = Arc::new(PlaybackSessionService::new(backend.clone(), true));

        let reservation = service.reserve_start();
        tokio::task::yield_now().await;
        let _ = service.stop().await;

        let error = service
            .start_reserved_with_capability_probe(
                reservation.generation(),
                tickets.as_ref(),
                &NoCapabilityProbe,
                PlaybackFeatures::new(true, true, false, true),
                "access",
                "dev_1",
                42,
                None,
            )
            .await
            .expect_err("a stopped reservation must not create tickets");
        assert_eq!(error.code, "playback_cancelled");
        assert_eq!(tickets.create_calls.load(Ordering::SeqCst), 0);
        assert_eq!(backend.opens.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn stale_start_stops_only_its_own_backend_generation() {
        let tickets = Arc::new(FakeTickets::new(vec![issuance(transport())], Vec::new()));
        let backend = Arc::new(FakeBackend::new());
        let service = PlaybackSessionService::new(backend.clone(), true);

        let stale = service.reserve_start();
        let current = service.reserve_start();
        let stopped = service.stop_if_generation(stale.generation()).await;
        assert!(!stopped, "the stale start must not stop the backend");
        assert_eq!(backend.stops.load(Ordering::SeqCst), 0);

        let view = service
            .start_reserved_with_capability_probe(
                current.generation(),
                tickets.as_ref(),
                &NoCapabilityProbe,
                PlaybackFeatures::new(true, true, false, true),
                "access",
                "dev_1",
                42,
                None,
            )
            .await
            .expect("the current start still succeeds");
        assert_eq!(view.file_id, 42);
        assert_eq!(backend.opens.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn view_serialization_has_no_ticket_transport_or_headers() {
        let tickets = Arc::new(FakeTickets::new(vec![issuance(transport())], Vec::new()));
        let service = PlaybackSessionService::new(Arc::new(FakeBackend::new()), true);
        let view = service
            .start(tickets.as_ref(), "access", "dev_1", 42)
            .await
            .expect("playback");
        let encoded = serde_json::to_string(&view).expect("playback view");
        for forbidden in [
            "pt_abcdefgh",
            "media.example.invalid",
            "Referer",
            "transport",
            "headers",
        ] {
            assert!(!encoded.contains(forbidden), "{encoded}");
        }
    }

    #[tokio::test]
    async fn invalid_file_and_control_values_fail_before_ticket_creation() {
        let tickets = Arc::new(FakeTickets::new(Vec::new(), Vec::new()));
        let service = PlaybackSessionService::new(Arc::new(FakeBackend::new()), true);
        let error = service
            .start(tickets.as_ref(), "access", "dev_1", 0)
            .await
            .expect_err("invalid file");
        assert_eq!(error.code, "invalid_request");
        assert_eq!(tickets.create_calls.load(Ordering::SeqCst), 0);

        for (command, value) in [
            (PlaybackControlCommand::Seek, None),
            (PlaybackControlCommand::Seek, Some(-1.0)),
            (PlaybackControlCommand::Volume, Some(131.0)),
            (PlaybackControlCommand::Pause, Some(1.0)),
        ] {
            let error = service
                .control(command, value)
                .await
                .expect_err("invalid control");
            assert_eq!(error.code, "playback_not_active");
        }
    }

    #[tokio::test]
    async fn inactive_subtitle_control_cannot_stop_an_unrelated_session() {
        let service = PlaybackSessionService::new(Arc::new(FakeBackend::new()), true);
        let error = service
            .control(PlaybackControlCommand::Subtitle, Some(1.0))
            .await
            .expect_err("no active playback session");
        assert_eq!(error.code, "playback_not_active");
    }

    #[test]
    fn capabilities_follow_the_server_feature_gates() {
        let capabilities = playback_capabilities();
        assert_eq!(capabilities.platform, "windows");
        assert_eq!(capabilities.engine, "mpv");
        assert!(capabilities.supports_headers);
        assert!(capabilities.supports_range);
        assert!(!capabilities.supports_dash_merge);

        let enabled = playback_capabilities_for(PlaybackFeatures::new(true, true, true, true));
        assert!(enabled.supports_dash_merge);
        assert!(enabled.supports_headers);
    }

    #[test]
    fn preferred_transports_follow_all_feature_gates() {
        assert_eq!(
            playback_transport_order(PlaybackFeatures::new(true, true, true, true)),
            [
                PlaybackTransportKind::DirectHttp,
                PlaybackTransportKind::DirectDash,
                PlaybackTransportKind::ServerProxy,
                PlaybackTransportKind::ServerHls,
            ]
        );
        assert_eq!(
            playback_transport_order(PlaybackFeatures::new(false, true, false, true)),
            [
                PlaybackTransportKind::ServerProxy,
                PlaybackTransportKind::ServerHls,
            ]
        );
        assert!(
            playback_transport_order(PlaybackFeatures::new(false, false, false, false)).is_empty()
        );
    }

    #[tokio::test]
    async fn disabled_direct_dash_is_neither_advertised_nor_preferred() {
        for (enabled, expected_capability, expects_dash) in
            [(false, false, false), (true, true, true)]
        {
            let tickets = Arc::new(FakeTickets::new(vec![issuance(transport())], Vec::new()));
            let service = PlaybackSessionService::new(Arc::new(FakeBackend::new()), true);
            service
                .start_with_capability_probe_and_features(
                    tickets.as_ref(),
                    &NoCapabilityProbe,
                    PlaybackFeatures::new(true, true, enabled, true),
                    "access",
                    "dev_1",
                    42,
                    None,
                )
                .await
                .expect("direct-http playback");
            let created = tickets
                .last_create
                .lock()
                .await
                .clone()
                .expect("create args");
            assert_eq!(created.0.supports_dash_merge, expected_capability);
            assert_eq!(
                created.1.contains(&PlaybackTransportKind::DirectDash),
                expects_dash
            );
        }
    }

    #[tokio::test]
    async fn disabled_transport_issuance_fails_closed_before_backend_open() {
        for (label, transport, features) in [
            (
                "direct-http",
                direct_http_transport(),
                PlaybackFeatures::new(false, true, false, true),
            ),
            (
                "direct-dash",
                direct_dash_transport(PlaybackStreamHeaders::default()),
                PlaybackFeatures::new(true, true, false, true),
            ),
            (
                "server-proxy",
                server_proxy_transport(),
                PlaybackFeatures::new(true, false, false, true),
            ),
            (
                "server-hls",
                server_hls_transport(),
                PlaybackFeatures::new(true, true, false, false),
            ),
        ] {
            let tickets = Arc::new(FakeTickets::new(vec![issuance(transport)], Vec::new()));
            let backend = Arc::new(FakeBackend::new());
            let service = PlaybackSessionService::new(backend.clone(), true);
            let error = service
                .start_with_capability_probe_and_features(
                    tickets.as_ref(),
                    &NoCapabilityProbe,
                    features,
                    "access",
                    "dev_1",
                    42,
                    None,
                )
                .await
                .expect_err("a disabled transport must not reach the backend");
            assert_eq!(error.code, "protocol_error", "{label}");
            assert_eq!(backend.opens.load(Ordering::SeqCst), 0, "{label}");
            assert_eq!(tickets.refresh_calls.load(Ordering::SeqCst), 0, "{label}");
        }
    }

    #[tokio::test]
    async fn source_headers_are_forwarded_per_stream_and_invalid_headers_fail_closed() {
        let headers = PlaybackStreamHeaders {
            referer: Some("https://www.example.invalid/".to_owned()),
            user_agent: Some("Doriya-W3/1".to_owned()),
            ..PlaybackStreamHeaders::default()
        };
        let tickets = Arc::new(FakeTickets::new(
            vec![issuance(direct_dash_transport(headers))],
            Vec::new(),
        ));
        let backend = Arc::new(FakeBackend::new());
        let service = PlaybackSessionService::new(backend.clone(), true);
        service
            .start_with_capability_probe_and_features(
                tickets.as_ref(),
                &NoCapabilityProbe,
                PlaybackFeatures::new(true, true, true, true),
                "access",
                "dev_1",
                42,
                None,
            )
            .await
            .expect("direct-dash with headers is accepted");
        assert_eq!(backend.opens.load(Ordering::SeqCst), 1);
        let (video_url, video_headers, audio) = backend
            .opened
            .lock()
            .expect("opened streams")
            .as_ref()
            .expect("opened dual stream")
            .clone();
        assert_eq!(video_url, "https://media.example.invalid/video.mp4");
        assert_eq!(
            video_headers,
            &[
                "Referer: https://www.example.invalid/".to_owned(),
                "User-Agent: Doriya-W3/1".to_owned(),
            ]
        );
        let (audio_url, audio_headers) = audio.expect("external audio");
        assert_eq!(audio_url, "https://media.example.invalid/audio.mp4");
        assert_eq!(&audio_headers, &video_headers);

        let mut separate = direct_dash_transport(PlaybackStreamHeaders::default());
        if let PlaybackTransport::DirectDash { streams, .. } = &mut separate {
            streams[0].headers.referer = Some("https://video.example.invalid/".to_owned());
            streams[1].headers.referer = Some("https://audio.example.invalid/".to_owned());
            streams[1].headers.user_agent = Some("Doriya-W3-Audio/1".to_owned());
        }
        let tickets = Arc::new(FakeTickets::new(vec![issuance(separate)], Vec::new()));
        let backend = Arc::new(FakeBackend::new());
        let service = PlaybackSessionService::new(backend.clone(), true);
        service
            .start_with_capability_probe_and_features(
                tickets.as_ref(),
                &NoCapabilityProbe,
                PlaybackFeatures::new(true, true, true, true),
                "access",
                "dev_1",
                42,
                None,
            )
            .await
            .expect("distinct per-stream headers are accepted");
        assert_eq!(backend.opens.load(Ordering::SeqCst), 1);
        let (_, video_headers, audio) = backend
            .opened
            .lock()
            .expect("opened streams")
            .as_ref()
            .expect("opened dual stream")
            .clone();
        assert_eq!(
            video_headers,
            &["Referer: https://video.example.invalid/".to_owned()]
        );
        let (_, audio_headers) = audio.expect("external audio");
        assert_eq!(
            audio_headers,
            &[
                "Referer: https://audio.example.invalid/".to_owned(),
                "User-Agent: Doriya-W3-Audio/1".to_owned(),
            ]
        );

        let mut invalid = direct_dash_transport(PlaybackStreamHeaders::default());
        if let PlaybackTransport::DirectDash { streams, .. } = &mut invalid {
            streams[0].headers.referer = Some("https://one.example.invalid/".to_owned());
            streams[1].headers.referer = Some("https://two.example.invalid/".to_owned());
            streams[1].headers.accept = Some("video/mp4\r\nCookie: SID=secret".to_owned());
        }
        let tickets = Arc::new(FakeTickets::new(vec![issuance(invalid)], Vec::new()));
        let backend = Arc::new(FakeBackend::new());
        let service = PlaybackSessionService::new(backend.clone(), true);
        let error = service
            .start_with_capability_probe_and_features(
                tickets.as_ref(),
                &NoCapabilityProbe,
                PlaybackFeatures::new(true, true, true, true),
                "access",
                "dev_1",
                42,
                None,
            )
            .await
            .expect_err("an arbitrary stream header must fail closed");
        assert_eq!(error.code, "header_value_invalid");
        assert_eq!(backend.opens.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn direct_dash_requires_both_stream_roles() {
        let mut invalid = direct_dash_transport(PlaybackStreamHeaders::default());
        if let PlaybackTransport::DirectDash { streams, .. } = &mut invalid {
            streams.pop();
        }
        let tickets = Arc::new(FakeTickets::new(vec![issuance(invalid)], Vec::new()));
        let backend = Arc::new(FakeBackend::new());
        let service = PlaybackSessionService::new(backend.clone(), true);

        let error = service
            .start_with_capability_probe_and_features(
                tickets.as_ref(),
                &NoCapabilityProbe,
                PlaybackFeatures::new(true, true, true, true),
                "access",
                "dev_1",
                42,
                None,
            )
            .await
            .expect_err("direct-dash without audio must fail closed");
        assert_eq!(error.code, "protocol_error");
        assert_eq!(backend.opens.load(Ordering::SeqCst), 0);
        assert_eq!(tickets.refresh_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn direct_dash_open_failure_refreshes_once_to_server_hls() {
        let headers = PlaybackStreamHeaders::default();
        let tickets = Arc::new(FakeTickets::new(
            ticket_responses(vec![
                issuance_with_remaining(
                    direct_dash_transport(headers),
                    vec![PlaybackTransportKind::ServerHls],
                ),
                issuance_with_remaining(server_hls_transport(), Vec::new()),
            ]),
            Vec::new(),
        ));
        let backend = Arc::new(FakeBackend::new());
        *backend.fail_opens.lock().expect("fail count") = 1;
        let service = PlaybackSessionService::new(backend.clone(), true);

        let view = service
            .start_with_capability_probe_and_features(
                tickets.as_ref(),
                &NoCapabilityProbe,
                PlaybackFeatures::new(true, true, true, true),
                "access",
                "dev_1",
                42,
                Some(11.0),
            )
            .await
            .expect("one direct-dash fallback");
        assert_eq!(backend.opens.load(Ordering::SeqCst), 2);
        assert_eq!(tickets.refresh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(view.position_seconds, 11.0);
    }

    #[tokio::test]
    async fn direct_http_open_failure_uses_the_next_server_transport() {
        let tickets = Arc::new(FakeTickets::new(
            ticket_responses(vec![
                issuance_with_remaining(
                    direct_http_transport(),
                    vec![
                        PlaybackTransportKind::ServerProxy,
                        PlaybackTransportKind::ServerHls,
                    ],
                ),
                issuance_with_remaining(
                    server_proxy_transport(),
                    vec![PlaybackTransportKind::ServerHls],
                ),
            ]),
            Vec::new(),
        ));
        let backend = Arc::new(FakeBackend::new());
        *backend.fail_opens.lock().expect("fail count") = 1;
        let service = PlaybackSessionService::new(backend.clone(), true);

        let view = service
            .start_with_capability_probe_and_features(
                tickets.as_ref(),
                &NoCapabilityProbe,
                PlaybackFeatures::new(true, true, true, true),
                "access",
                "dev_1",
                42,
                Some(9.0),
            )
            .await
            .expect("direct-http falls back to the advertised server-proxy");
        assert_eq!(backend.opens.load(Ordering::SeqCst), 2);
        assert_eq!(tickets.refresh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(view.position_seconds, 9.0);
        let (url, _, _) = backend
            .opened
            .lock()
            .expect("opened streams")
            .as_ref()
            .expect("opened fallback")
            .clone();
        assert!(url.ends_with("/stream"), "{url}");
    }

    #[tokio::test]
    async fn direct_http_skips_a_disabled_server_proxy_for_server_hls() {
        let tickets = Arc::new(FakeTickets::new(
            ticket_responses(vec![
                issuance_with_remaining(
                    direct_http_transport(),
                    vec![
                        PlaybackTransportKind::ServerProxy,
                        PlaybackTransportKind::ServerHls,
                    ],
                ),
                issuance_with_remaining(server_hls_transport(), Vec::new()),
            ]),
            Vec::new(),
        ));
        let backend = Arc::new(FakeBackend::new());
        *backend.fail_opens.lock().expect("fail count") = 1;
        let service = PlaybackSessionService::new(backend.clone(), true);

        service
            .start_with_capability_probe_and_features(
                tickets.as_ref(),
                &NoCapabilityProbe,
                PlaybackFeatures::new(true, false, true, true),
                "access",
                "dev_1",
                42,
                None,
            )
            .await
            .expect("direct-http skips disabled proxy and falls back to server-hls");
        assert_eq!(backend.opens.load(Ordering::SeqCst), 2);
        assert_eq!(tickets.refresh_calls.load(Ordering::SeqCst), 1);
        let (url, _, _) = backend
            .opened
            .lock()
            .expect("opened streams")
            .as_ref()
            .expect("opened fallback")
            .clone();
        assert!(url.ends_with("/index.m3u8"), "{url}");
    }

    #[tokio::test]
    async fn direct_dash_falls_back_to_hls_without_using_server_proxy() {
        let tickets = Arc::new(FakeTickets::new(
            ticket_responses(vec![
                issuance_with_remaining(
                    direct_dash_transport(PlaybackStreamHeaders::default()),
                    vec![
                        PlaybackTransportKind::ServerProxy,
                        PlaybackTransportKind::ServerHls,
                    ],
                ),
                issuance_with_remaining(server_hls_transport(), Vec::new()),
            ]),
            Vec::new(),
        ));
        let backend = Arc::new(FakeBackend::new());
        *backend.fail_opens.lock().expect("fail count") = 1;
        let service = PlaybackSessionService::new(backend.clone(), true);

        service
            .start_with_capability_probe_and_features(
                tickets.as_ref(),
                &NoCapabilityProbe,
                PlaybackFeatures::new(true, true, true, true),
                "access",
                "dev_1",
                42,
                None,
            )
            .await
            .expect("direct-dash uses only its server-hls fallback");
        assert_eq!(backend.opens.load(Ordering::SeqCst), 2);
        assert_eq!(tickets.refresh_calls.load(Ordering::SeqCst), 1);
        let (url, _, _) = backend
            .opened
            .lock()
            .expect("opened streams")
            .as_ref()
            .expect("opened fallback")
            .clone();
        assert!(url.ends_with("/index.m3u8"), "{url}");
    }

    #[tokio::test]
    async fn direct_http_open_failure_refreshes_once_to_server_hls() {
        let tickets = Arc::new(FakeTickets::new(
            ticket_responses(vec![
                issuance_with_remaining(
                    direct_http_transport(),
                    vec![PlaybackTransportKind::ServerHls],
                ),
                issuance_with_remaining(server_hls_transport(), Vec::new()),
            ]),
            Vec::new(),
        ));
        let backend = Arc::new(FakeBackend::new());
        *backend.fail_opens.lock().expect("fail count") = 1;
        let service = PlaybackSessionService::new(backend.clone(), true);

        let view = service
            .start_with_capability_probe_and_features(
                tickets.as_ref(),
                &NoCapabilityProbe,
                PlaybackFeatures::new(true, true, true, true),
                "access",
                "dev_1",
                42,
                Some(9.0),
            )
            .await
            .expect("direct-http falls back to server-hls");
        assert_eq!(backend.opens.load(Ordering::SeqCst), 2);
        assert_eq!(tickets.refresh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(view.position_seconds, 9.0);
        let snapshot = service.status().await;
        assert_eq!(snapshot.file_id, 42);
    }

    #[tokio::test]
    async fn a_failed_server_hls_replacement_ends_direct_recovery() {
        let tickets = Arc::new(FakeTickets::new(
            ticket_responses(vec![
                issuance_with_remaining(
                    direct_http_transport(),
                    vec![PlaybackTransportKind::ServerHls],
                ),
                issuance_with_remaining(server_hls_transport(), Vec::new()),
            ]),
            Vec::new(),
        ));
        let backend = Arc::new(FakeBackend::new());
        *backend.fail_opens.lock().expect("fail count") = 2;
        let service = PlaybackSessionService::new(backend.clone(), true);

        let error = service
            .start_with_capability_probe_and_features(
                tickets.as_ref(),
                &NoCapabilityProbe,
                PlaybackFeatures::new(true, true, true, true),
                "access",
                "dev_1",
                42,
                None,
            )
            .await
            .expect_err("replacement failure is terminal");
        assert_eq!(error.code, "player_media_load_failed");
        assert_eq!(tickets.refresh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(backend.opens.load(Ordering::SeqCst), 2);
        assert_eq!(service.status().await.file_id, 0);
    }

    #[tokio::test]
    async fn direct_dash_does_not_refresh_when_server_hls_is_disabled() {
        let tickets = Arc::new(FakeTickets::new(
            vec![issuance_with_remaining(
                direct_dash_transport(PlaybackStreamHeaders::default()),
                vec![PlaybackTransportKind::ServerProxy],
            )],
            Vec::new(),
        ));
        let backend = Arc::new(FakeBackend::new());
        *backend.fail_opens.lock().expect("fail count") = 1;
        let service = PlaybackSessionService::new(backend.clone(), true);
        let error = service
            .start_with_capability_probe_and_features(
                tickets.as_ref(),
                &NoCapabilityProbe,
                PlaybackFeatures::new(true, true, true, false),
                "access",
                "dev_1",
                42,
                None,
            )
            .await
            .expect_err("no eligible fallback");
        assert_eq!(error.code, "player_media_load_failed");
        assert_eq!(tickets.refresh_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn server_proxy_does_not_probe_or_refresh_to_disabled_server_hls() {
        let tickets = Arc::new(FakeTickets::new(
            vec![issuance_with_remaining(
                server_proxy_transport(),
                vec![PlaybackTransportKind::ServerHls],
            )],
            Vec::new(),
        ));
        let backend = Arc::new(FakeBackend::new());
        *backend.fail_opens.lock().expect("fail count") = 1;
        let probe = Arc::new(FakeProbe {
            calls: AtomicUsize::new(0),
            result: CapabilityProbeResult::Refreshable,
        });
        let service = PlaybackSessionService::new(backend.clone(), true);

        let error = service
            .start_with_capability_probe_and_features(
                tickets.as_ref(),
                probe.as_ref(),
                PlaybackFeatures::new(true, true, false, false),
                "access",
                "dev_1",
                42,
                None,
            )
            .await
            .expect_err("server-hls fallback is disabled");
        assert_eq!(error.code, "player_media_load_failed");
        assert_eq!(probe.calls.load(Ordering::SeqCst), 0);
        assert_eq!(tickets.refresh_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn media_failure_recovery_is_one_shot_and_advances_the_handle() {
        let tickets = Arc::new(FakeTickets::new(
            ticket_responses(vec![
                issuance_with_remaining(
                    direct_http_transport(),
                    vec![PlaybackTransportKind::ServerHls],
                ),
                issuance_with_remaining(server_hls_transport(), Vec::new()),
            ]),
            vec![consuming_status()],
        ));
        let backend = Arc::new(FakeBackend::new());
        let service = PlaybackSessionService::new(backend.clone(), true);
        service
            .start_with_capability_probe_and_features(
                tickets.as_ref(),
                &NoCapabilityProbe,
                PlaybackFeatures::new(true, true, true, true),
                "access",
                "dev_1",
                42,
                None,
            )
            .await
            .expect("initial direct playback");
        {
            let mut view = backend.state.lock().await;
            view.state = "failed".to_owned();
            view.paused = true;
            view.media_failed = true;
        }

        let recovered = service
            .recover_media_failure(tickets.as_ref(), "access")
            .await
            .expect("one recovery");
        assert_eq!(recovered.file_id, 42);
        assert!(service
            .recover_media_failure(tickets.as_ref(), "access")
            .await
            .is_none());
        assert_eq!(tickets.refresh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(backend.opens.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn system_resume_keeps_healthy_playback_and_only_checks_the_ticket() {
        let tickets = Arc::new(FakeTickets::new(
            vec![issuance_with_remaining(
                direct_http_transport(),
                vec![PlaybackTransportKind::ServerHls],
            )],
            vec![consuming_status()],
        ));
        let backend = Arc::new(FakeBackend::new());
        let service = PlaybackSessionService::new(backend.clone(), true);
        service
            .start_with_capability_probe_and_features(
                tickets.as_ref(),
                &NoCapabilityProbe,
                PlaybackFeatures::new(true, true, true, true),
                "access",
                "dev_1",
                42,
                None,
            )
            .await
            .expect("initial playback");

        let view = service
            .recover_after_system_event(tickets.as_ref(), "access")
            .await
            .expect("healthy playback survives resume");

        assert_eq!(view.file_id, 42);
        assert_eq!(tickets.status_calls.load(Ordering::SeqCst), 1);
        assert_eq!(tickets.refresh_calls.load(Ordering::SeqCst), 0);
        assert_eq!(backend.opens.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn system_resume_after_media_failure_falls_back_from_the_current_position() {
        let tickets = Arc::new(FakeTickets::new(
            ticket_responses(vec![
                issuance_with_remaining(
                    direct_http_transport(),
                    vec![PlaybackTransportKind::ServerHls],
                ),
                issuance_with_remaining(server_hls_transport(), Vec::new()),
            ]),
            vec![consuming_status()],
        ));
        let backend = Arc::new(FakeBackend::new());
        let service = PlaybackSessionService::new(backend.clone(), true);
        service
            .start_with_capability_probe_and_features(
                tickets.as_ref(),
                &NoCapabilityProbe,
                PlaybackFeatures::new(true, true, true, true),
                "access",
                "dev_1",
                42,
                Some(9.0),
            )
            .await
            .expect("initial direct playback");
        {
            let mut view = backend.state.lock().await;
            view.state = "failed".to_owned();
            view.paused = true;
            view.media_failed = true;
            view.position_seconds = 44.0;
        }

        let recovered = service
            .recover_after_system_event(tickets.as_ref(), "access")
            .await
            .expect("resume recovers a failed media session");

        assert_eq!(recovered.file_id, 42);
        assert_eq!(recovered.position_seconds, 44.0);
        assert_eq!(recovered.state, "playing");
        assert_eq!(tickets.status_calls.load(Ordering::SeqCst), 1);
        assert_eq!(tickets.refresh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(backend.opens.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn server_proxy_media_failure_can_fall_back_to_server_hls() {
        let tickets = Arc::new(FakeTickets::new(
            ticket_responses(vec![
                issuance_with_remaining(
                    server_proxy_transport(),
                    vec![PlaybackTransportKind::ServerHls],
                ),
                issuance_with_remaining(server_hls_transport(), Vec::new()),
            ]),
            vec![consuming_status()],
        ));
        let backend = Arc::new(FakeBackend::new());
        let service = PlaybackSessionService::new(backend.clone(), true);
        service
            .start_with_capability_probe_and_features(
                tickets.as_ref(),
                &NoCapabilityProbe,
                PlaybackFeatures::new(true, true, false, true),
                "access",
                "dev_1",
                42,
                Some(17.0),
            )
            .await
            .expect("initial server-proxy playback");
        {
            let mut view = backend.state.lock().await;
            view.state = "failed".to_owned();
            view.paused = true;
            view.media_failed = true;
            view.position_seconds = 31.0;
        }

        let recovered = service
            .recover_media_failure(tickets.as_ref(), "access")
            .await
            .expect("server hls fallback");

        assert_eq!(recovered.file_id, 42);
        assert_eq!(recovered.position_seconds, 31.0);
        assert_eq!(tickets.refresh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(backend.opens.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn probing_rejections_do_not_reach_the_backend() {
        for (state, expected) in [
            (PlaybackTicketState::Unsupported, "unsupported_media"),
            (PlaybackTicketState::Expired, "playback_ticket_expired"),
            (PlaybackTicketState::Revoked, "playback_ticket_revoked"),
            (
                PlaybackTicketState::Exhausted,
                "playback_transport_exhausted",
            ),
        ] {
            let tickets = Arc::new(FakeTickets::new(
                vec![probing()],
                vec![PlaybackTicket {
                    ticket_id: "pt_abcdefgh".to_owned(),
                    state,
                    contract_version: 1,
                    expires_at: "2026-11-26T12:00:00Z".to_owned(),
                    media: None,
                    remaining_transports: Vec::new(),
                    message: None,
                    failure_code: None,
                }],
            ));
            let backend = Arc::new(FakeBackend::new());
            let service = PlaybackSessionService::new(backend.clone(), true);
            let error = service
                .start(tickets.as_ref(), "access", "dev_1", 42)
                .await
                .expect_err("terminal ticket state");
            assert_eq!(error.code, expected);
            assert_eq!(backend.opens.load(Ordering::SeqCst), 0);
        }
    }
}
