use std::future::Future;
use std::ops::Deref;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tauri::http::Method;
use tauri::http::{header, Request, Response, StatusCode};
use tokio::sync::Mutex;
use url::Url;

use crate::api::{ApiClient, DeviceTokenResult, ItemsQuery};
use crate::browser;
use crate::error::{ClientError, ClientResult};
use crate::models::{
    BootstrapView, DeviceAuthorizationView, DeviceListResponse, DevicePollView, FeatureView,
    LogoutView, MeResponse, MetaResponse, ServerView, SessionView, V1Home, V1ItemDetail,
    V1ItemsResponse, V1Library, V1Progress, V1ProgressWriteResponse,
};
use crate::pkce::{challenge_s256, generate_verifier};
use crate::player::controller::{CapabilityProbe, CapabilityProbeResult, PlaybackSessionService};
use crate::session::{now_unix, SessionManager};
use crate::storage::ClientStorage;
use crate::url_policy::{validate_verification_url, ServerEndpoint};

#[derive(Clone)]
pub(crate) struct ClientManager {
    inner: Arc<ClientManagerInner>,
}

#[derive(Clone)]
struct ApiCapabilityProbe {
    api: ApiClient,
}

#[async_trait::async_trait]
impl CapabilityProbe for ApiCapabilityProbe {
    async fn check(
        &self,
        transport: crate::models::PlaybackTransportKind,
        stream_url: &str,
    ) -> CapabilityProbeResult {
        self.api
            .probe_playback_capability(transport, stream_url)
            .await
    }
}

pub(crate) struct ClientManagerInner {
    storage: ClientStorage,
    session: SessionManager,
    runtime: Mutex<Runtime>,
    pending: Mutex<PendingDeviceState>,
    session_mutation: Mutex<()>,
    allow_loopback_http: bool,
    playback: PlaybackSessionService,
}

impl Deref for ClientManager {
    type Target = ClientManagerInner;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

#[derive(Default)]
struct Runtime {
    endpoint: Option<ServerEndpoint>,
    api: Option<ApiClient>,
}

#[derive(Default)]
struct PendingDeviceState {
    current: Option<PendingDeviceFlow>,
    next_generation: u64,
}

struct PendingDeviceFlow {
    authorization_id: String,
    generation: u64,
    device_code: crate::secret::SecretString,
    verifier: crate::secret::SecretString,
    verification_uri_complete: Url,
    expires_at_unix: i64,
    interval_seconds: u64,
    next_poll: Instant,
    polling: bool,
}

#[async_trait::async_trait]
trait DeviceTokenTransport: Send + Sync {
    async fn device_token(
        &self,
        device_code: &crate::secret::SecretString,
        code_verifier: &crate::secret::SecretString,
    ) -> ClientResult<DeviceTokenResult>;
}

#[async_trait::async_trait]
impl DeviceTokenTransport for ApiClient {
    async fn device_token(
        &self,
        device_code: &crate::secret::SecretString,
        code_verifier: &crate::secret::SecretString,
    ) -> ClientResult<DeviceTokenResult> {
        ApiClient::device_token(self, device_code, code_verifier).await
    }
}

impl ClientManager {
    pub fn with_playback_backend(
        storage: ClientStorage,
        allow_loopback_http: bool,
        playback_backend: Arc<dyn crate::player::controller::PlayerBackend>,
    ) -> Self {
        let session = SessionManager::new(storage.clone());
        let playback = PlaybackSessionService::new(playback_backend, allow_loopback_http);
        Self {
            inner: Arc::new(ClientManagerInner {
                storage,
                session,
                runtime: Mutex::new(Runtime::default()),
                pending: Mutex::new(PendingDeviceState::default()),
                session_mutation: Mutex::new(()),
                allow_loopback_http,
                playback,
            }),
        }
    }

    pub async fn bootstrap(&self) -> ClientResult<BootstrapView> {
        let _mutation = self.session_mutation.lock().await;
        self.session.fence_in_flight_refresh().await;
        let config = match self.storage.read_config() {
            Ok(config) => config,
            Err(error) => {
                let _ = self.playback.stop().await;
                self.clear_runtime().await;
                let view = self.session.reset_unbound(Some(error.clone())).await;
                return Ok(self.bootstrap_view(None, view, Some(error)));
            }
        };
        let Some(config) = config else {
            let _ = self.playback.stop().await;
            self.clear_runtime().await;
            let view = self.session.reset_unbound(None).await;
            return Ok(self.bootstrap_view(None, view, None));
        };

        let endpoint =
            match ServerEndpoint::parse(&config.server_base_url, self.allow_loopback_http) {
                Ok(endpoint) => endpoint,
                Err(error) => {
                    let _ = self.playback.stop().await;
                    self.clear_runtime().await;
                    let view = self.session.reset_unbound(Some(error.clone())).await;
                    return Ok(self.bootstrap_view(None, view, Some(error)));
                }
            };
        let api = match ApiClient::new(endpoint.clone()) {
            Ok(api) => api,
            Err(error) => {
                let _ = self.playback.stop().await;
                self.clear_runtime().await;
                let view = self.session.reset_unbound(Some(error.clone())).await;
                return Ok(self.bootstrap_view(None, view, Some(error)));
            }
        };
        {
            let mut runtime = self.runtime.lock().await;
            runtime.endpoint = Some(endpoint.clone());
            runtime.api = Some(api.clone());
        }

        let bound = match self.session.bind_server(endpoint.as_str()).await {
            Ok(bound) => bound,
            Err(error) => {
                let _ = self.playback.stop().await;
                self.clear_runtime().await;
                let view = self.session.reset_unbound(Some(error.clone())).await;
                return Ok(self.bootstrap_view(None, view, Some(error)));
            }
        };
        let bound_notice = bound.notice.clone();
        let meta = match api.meta().await {
            Ok(meta) => meta,
            Err(error)
                if matches!(
                    error.code.as_str(),
                    "network_unavailable" | "network_timeout"
                ) =>
            {
                let view = self.session.mark_offline(error.clone()).await;
                return Ok(self.bootstrap_view(None, view, Some(error)));
            }
            Err(error) => {
                let _ = self.playback.stop().await;
                let view = self.session.mark_blocked(error.clone()).await;
                return Ok(self.bootstrap_view(None, view, Some(error)));
            }
        };

        if let Err(error) = validate_meta(&meta, env!("CARGO_PKG_VERSION")) {
            let view = self.session.mark_blocked(error.clone()).await;
            return Ok(self.bootstrap_view(Some(server_view(&endpoint, &meta)), view, Some(error)));
        }

        let (session_view, notice) = self.resolve_bound_session(&api, bound).await;
        Ok(self.bootstrap_view(
            Some(server_view(&endpoint, &meta)),
            session_view,
            notice.or(bound_notice),
        ))
    }

    pub async fn set_server(&self, raw_url: &str) -> ClientResult<BootstrapView> {
        let endpoint = ServerEndpoint::parse(raw_url, self.allow_loopback_http)?;
        let api = ApiClient::new(endpoint.clone())?;
        let meta = api.meta().await?;
        validate_meta(&meta, env!("CARGO_PKG_VERSION"))?;

        let _mutation = self.session_mutation.lock().await;
        self.session.fence_in_flight_refresh().await;
        let changed = match self.storage.read_config() {
            Ok(Some(config)) => config.server_base_url != endpoint.as_str(),
            Ok(None) | Err(_) => true,
        };
        if changed {
            let _ = self.playback.stop().await;
        }

        // Publish the new endpoint before touching the old protected session.
        // If the durable config write fails, neither runtime nor session state
        // has been mutated.
        self.storage.write_config(endpoint.as_str())?;
        if changed {
            self.pending.lock().await.current = None;
            self.session.clear_local().await?;
        }
        {
            let mut runtime = self.runtime.lock().await;
            runtime.endpoint = Some(endpoint.clone());
            runtime.api = Some(api.clone());
        }
        let bound = self.session.bind_server(endpoint.as_str()).await?;
        let bound_notice = bound.notice.clone();
        let (session_view, notice) = self.resolve_bound_session(&api, bound).await;
        Ok(self.bootstrap_view(
            Some(server_view(&endpoint, &meta)),
            session_view,
            notice.or(bound_notice),
        ))
    }

    pub async fn start_device_authorization(&self) -> ClientResult<DeviceAuthorizationView> {
        let (api, _meta) = self.require_api_with_meta().await?;
        let verifier = generate_verifier()?;
        let challenge = challenge_s256(verifier.expose());
        let device_name = device_name();
        let started = api
            .device_authorization_start(&device_name, env!("CARGO_PKG_VERSION"), &challenge)
            .await?;

        let verification_uri =
            validate_verification_url(&started.verification_uri, false, self.allow_loopback_http)?;
        let complete = validate_verification_url(
            &started.verification_uri_complete,
            true,
            self.allow_loopback_http,
        )?;
        let code = complete
            .query_pairs()
            .find(|(key, _)| key == "code")
            .map(|(_, value)| value.into_owned())
            .unwrap_or_default();
        if code != started.user_code {
            return Err(ClientError::new(
                "invalid_verification_url",
                "The server returned a mismatched device verification URL.",
            ));
        }
        if started.interval == 0 || started.interval > 60 || started.expires_in == 0 {
            return Err(ClientError::new(
                "protocol_error",
                "The server returned an invalid device authorization lifetime.",
            ));
        }

        let expires_at_unix = now_unix().saturating_add(started.expires_in as i64);
        let next_poll = Instant::now() + Duration::from_secs(started.interval);
        let view = DeviceAuthorizationView {
            state: "pending".to_owned(),
            authorization_id: started.authorization_id.clone(),
            user_code: started.user_code.clone(),
            verification_uri: verification_uri.to_string(),
            expires_at_unix,
            retry_after_seconds: started.interval,
            can_open_browser: true,
        };
        let mut pending = self.pending.lock().await;
        pending.next_generation = pending.next_generation.checked_add(1).unwrap_or(1);
        let generation = pending.next_generation;
        pending.current = Some(PendingDeviceFlow {
            authorization_id: started.authorization_id,
            generation,
            device_code: started.device_code,
            verifier,
            verification_uri_complete: complete,
            expires_at_unix,
            interval_seconds: started.interval,
            next_poll,
            polling: false,
        });
        Ok(view)
    }

    pub async fn poll_device_authorization(&self, flow_id: &str) -> ClientResult<DevicePollView> {
        let api = self.require_api().await?;
        let server_base_url = api.endpoint().as_str().to_owned();
        self.poll_device_authorization_with(&api, &server_base_url, flow_id)
            .await
    }

    async fn poll_device_authorization_with<T: DeviceTokenTransport + ?Sized>(
        &self,
        transport: &T,
        server_base_url: &str,
        flow_id: &str,
    ) -> ClientResult<DevicePollView> {
        let (device_code, verifier, interval_seconds, generation) = {
            let mut pending = self.pending.lock().await;
            let Some(flow) = pending.current.as_mut() else {
                return Err(authorization_not_found());
            };
            if flow.authorization_id != flow_id {
                return Err(authorization_not_found());
            }
            if now_unix() >= flow.expires_at_unix {
                pending.current = None;
                return Err(ClientError::new(
                    "authorization_expired",
                    "The device authorization expired. Start again.",
                )
                .with_action("start_new_authorization"));
            }
            let generation = flow.generation;
            if flow.polling || Instant::now() < flow.next_poll {
                return Ok(DevicePollView {
                    state: "pending".to_owned(),
                    retry_after_seconds: Some(seconds_until(flow.next_poll)),
                    session: None,
                });
            }
            flow.polling = true;
            flow.next_poll = Instant::now() + Duration::from_secs(flow.interval_seconds);
            (
                flow.device_code.clone(),
                flow.verifier.clone(),
                flow.interval_seconds,
                generation,
            )
        };

        let result = transport.device_token(&device_code, &verifier).await;
        let mut pending = self.pending.lock().await;

        let is_current = pending
            .current
            .as_ref()
            .is_some_and(|flow| flow.authorization_id == flow_id && flow.generation == generation);
        if !is_current {
            return Err(authorization_not_found());
        }

        if let Some(flow) = pending.current.as_mut() {
            flow.polling = false;
        }

        match result {
            Ok(DeviceTokenResult::Pending(wait)) => {
                if wait.state != "pending" || wait.expires_at.is_empty() {
                    pending.current = None;
                    return Err(ClientError::new(
                        "protocol_error",
                        "The server returned an invalid pending authorization response.",
                    ));
                }
                let retry = wait.retry_after_seconds.clamp(1, 30);
                if let Some(flow) = pending.current.as_mut() {
                    flow.next_poll = Instant::now() + Duration::from_secs(retry);
                }
                Ok(DevicePollView {
                    state: "pending".to_owned(),
                    retry_after_seconds: Some(retry),
                    session: None,
                })
            }
            Ok(DeviceTokenResult::Pair(pair)) => {
                // Keep the pending-flow lock through adoption. A concurrent
                // start/cancel/switch either wins before this check or waits
                // until this response has been fully committed.
                let session = self.session.adopt_pair(server_base_url, *pair).await;
                pending.current = None;
                let session = session?;
                Ok(DevicePollView {
                    state: "authenticated".to_owned(),
                    retry_after_seconds: None,
                    session: Some(session),
                })
            }
            Err(error) => {
                if is_terminal_device_authorization_error(&error) {
                    pending.current = None;
                } else if error.code == "rate_limited" {
                    let retry = error.retry_after_seconds.unwrap_or(interval_seconds);
                    if let Some(flow) = pending.current.as_mut() {
                        flow.next_poll = Instant::now() + Duration::from_secs(retry.clamp(1, 30));
                    }
                }
                Err(error)
            }
        }
    }

    pub async fn open_auth_browser(&self) -> ClientResult<()> {
        let url = {
            let pending = self.pending.lock().await;
            let Some(flow) = pending.current.as_ref() else {
                return Err(authorization_not_found());
            };
            flow.verification_uri_complete.clone()
        };
        browser::open_verification_url(url, self.allow_loopback_http).await
    }

    pub async fn cancel_device_authorization(&self) {
        self.pending.lock().await.current = None;
    }

    pub async fn session(&self) -> SessionView {
        self.session.view().await
    }

    pub async fn retry_session(&self) -> ClientResult<SessionView> {
        let _mutation = self.session_mutation.lock().await;
        let api = match self.require_api().await {
            Ok(api) => api,
            Err(error) => {
                self.stop_playback_for_terminal_error(&error).await;
                return Err(error);
            }
        };
        let meta = match api.meta().await {
            Ok(meta) => meta,
            Err(error)
                if matches!(
                    error.code.as_str(),
                    "network_unavailable" | "network_timeout"
                ) =>
            {
                return Ok(self.session.mark_offline(error).await);
            }
            Err(error) => {
                let _ = self.playback.stop().await;
                return Ok(self.session.mark_blocked(error).await);
            }
        };
        if let Err(error) = validate_meta(&meta, env!("CARGO_PKG_VERSION")) {
            self.stop_playback_for_terminal_error(&error).await;
            return Ok(self.session.mark_blocked(error).await);
        }
        let view = self.session.retry_refresh(&api).await?;
        if view.state != "authenticated" {
            self.stop_playback_for_terminal_error(&ClientError::new(
                "session_blocked",
                "The saved device session is not usable.",
            ))
            .await;
        }
        let (view, _notice) = self.resolve_bound_session(&api, view).await;
        Ok(view)
    }

    pub async fn me(&self) -> ClientResult<MeResponse> {
        self.with_access(|api, token| {
            let api = api.clone();
            async move { api.me(&token).await }
        })
        .await
    }

    pub async fn devices(&self) -> ClientResult<DeviceListResponse> {
        self.with_access(|api, token| {
            let api = api.clone();
            async move { api.devices(&token).await }
        })
        .await
    }

    pub async fn libraries(&self) -> ClientResult<Vec<V1Library>> {
        self.with_access(|api, token| {
            let api = api.clone();
            async move { api.libraries(&token).await }
        })
        .await
    }

    pub async fn home(&self) -> ClientResult<V1Home> {
        self.with_access(|api, token| {
            let api = api.clone();
            async move { api.home(&token).await }
        })
        .await
    }

    pub async fn items(&self, query: ItemsQuery) -> ClientResult<V1ItemsResponse> {
        self.with_access(|api, token| {
            let api = api.clone();
            let query = query.clone();
            async move { api.items(&token, &query).await }
        })
        .await
    }

    pub async fn item(&self, item_id: i64) -> ClientResult<V1ItemDetail> {
        self.with_access(|api, token| {
            let api = api.clone();
            async move { api.item(&token, item_id).await }
        })
        .await
    }

    pub async fn artwork_response(&self, request: Request<Vec<u8>>) -> Response<Vec<u8>> {
        let Some((item_id, kind)) = artwork_request_target(&request) else {
            return artwork_error(StatusCode::BAD_REQUEST);
        };
        let artwork = self
            .with_access(|api, token| {
                let api = api.clone();
                let kind = kind.to_owned();
                async move { api.artwork(&token, item_id, &kind).await }
            })
            .await;
        match artwork {
            Ok(artwork) => Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, artwork.content_type)
                .header(header::CACHE_CONTROL, "private, max-age=300")
                .header("X-Content-Type-Options", "nosniff")
                .body(artwork.bytes)
                .unwrap_or_else(|_| artwork_error(StatusCode::INTERNAL_SERVER_ERROR)),
            Err(error) => artwork_error(artwork_status(&error)),
        }
    }

    pub async fn progress(&self, file_id: Option<i64>) -> ClientResult<serde_json::Value> {
        if let Some(file_id) = file_id {
            let progress: V1Progress = self
                .with_access(|api, token| {
                    let api = api.clone();
                    async move { api.progress_for_file(&token, file_id).await }
                })
                .await?;
            return serde_json::to_value(progress)
                .map_err(|_| ClientError::new("internal_error", "Could not encode progress."));
        }
        let progress: Vec<V1Progress> = self
            .with_access(|api, token| {
                let api = api.clone();
                async move { api.progress_list(&token).await }
            })
            .await?;
        serde_json::to_value(progress)
            .map_err(|_| ClientError::new("internal_error", "Could not encode progress."))
    }

    pub async fn save_progress(
        &self,
        file_id: i64,
        position: f64,
        duration: f64,
    ) -> ClientResult<V1ProgressWriteResponse> {
        self.with_access(|api, token| {
            let api = api.clone();
            async move { api.save_progress(&token, file_id, position, duration).await }
        })
        .await
    }

    pub async fn playback_start(&self, file_id: i64) -> ClientResult<crate::models::PlaybackView> {
        if file_id <= 0 {
            return Err(ClientError::invalid_request("file_id must be positive."));
        }
        // Reserve the playback generation before any network preflight. A
        // concurrent start or stop must invalidate this attempt immediately,
        // not only after ticket preparation reaches the service.
        let reservation = self.playback.reserve_start();
        let generation = reservation.generation();
        let result = self.playback_start_inner(file_id, generation).await;
        match result {
            Ok(view) => Ok(view),
            Err(error) => {
                // Only the attempt that still owns the reservation may stop
                // the backend. A stale failure must never tear down a newer
                // successful playback session.
                self.playback.stop_if_generation(generation).await;
                Err(error)
            }
        }
    }

    async fn playback_start_inner(
        &self,
        file_id: i64,
        generation: u64,
    ) -> ClientResult<crate::models::PlaybackView> {
        let (api, meta) = self.require_api_with_meta().await?;
        if !meta.features.playback_ticket_enabled || !meta.features.native_player_enabled {
            return Err(ClientError::new(
                "feature_disabled",
                "Native playback is disabled on this server.",
            ));
        }
        let token = self.session.access_token(&api).await?;
        let device_id = match self.session.current_device_id().await {
            Some(device_id) => device_id,
            None => {
                return Err(ClientError::reauth(
                    "The current device identity is not available.",
                ));
            }
        };
        let resume_position = match api.progress_for_file(&token, file_id).await {
            Ok(progress) => progress
                .position
                .is_finite()
                .then_some(progress.position)
                .filter(|position| *position > 0.0 && *position < progress.duration),
            Err(_) => None,
        };
        let probe = ApiCapabilityProbe { api: api.clone() };
        let features = crate::player::controller::PlaybackFeatures::new(
            meta.features.direct_http_enabled,
            meta.features.server_proxy_v1_enabled,
            meta.features.direct_dash_enabled,
            meta.features.server_hls_v1_enabled,
        );
        self.playback
            .start_reserved_with_capability_probe(
                generation,
                &api,
                &probe,
                features,
                &token,
                &device_id,
                file_id,
                resume_position,
            )
            .await
    }

    pub async fn playback_control(
        &self,
        command: crate::models::PlaybackControlCommand,
        value: Option<f64>,
    ) -> ClientResult<crate::models::PlaybackView> {
        self.playback.control(command, value).await
    }

    pub async fn playback_status(&self) -> crate::models::PlaybackView {
        let view = self.playback.status().await;
        if !view.media_failed {
            return view;
        }
        let (Ok(api), Ok(token)) = (
            self.require_api().await,
            self.session.current_access_token().await,
        ) else {
            return view;
        };
        self.playback
            .recover_media_failure(&api, &token)
            .await
            .unwrap_or(view)
    }

    pub async fn playback_recover_after_system_event(&self) -> crate::models::PlaybackView {
        let view = self.playback.status().await;
        if !system_event_recovery_needed(&view) {
            return view;
        }
        let (Ok(api), Ok(token)) = (
            self.require_api().await,
            self.session.current_access_token().await,
        ) else {
            return view;
        };
        match self.playback.recover_after_system_event(&api, &token).await {
            Ok(next) => next,
            Err(error) if !view.media_failed && transient_recovery_error(&error) => view,
            Err(_) => {
                let _ = self.playback.stop().await;
                crate::models::PlaybackView {
                    state: "failed".to_owned(),
                    paused: true,
                    error_code: Some("playback_recovery_failed".to_owned()),
                    ..view
                }
            }
        }
    }

    pub async fn playback_stop(&self) -> ClientResult<crate::models::PlaybackView> {
        self.playback.stop().await
    }

    pub async fn playback_surface(
        &self,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    ) -> ClientResult<()> {
        if x < 0 || y < 0 || width < 0 || height < 0 || width > 16_384 || height > 16_384 {
            return Err(ClientError::invalid_request(
                "The native video surface bounds are invalid.",
            ));
        }
        self.playback.set_bounds(x, y, width, height).await
    }

    pub async fn playback_fullscreen(&self, fullscreen: bool) -> ClientResult<()> {
        self.playback.set_fullscreen(fullscreen).await
    }

    pub async fn revoke_device(&self, device_id: &str) -> ClientResult<()> {
        let _mutation = self.session_mutation.lock().await;
        let current_id = self.session.current_device_id().await;
        let playback_stopped = if current_id.as_deref() == Some(device_id) {
            let _ = self.playback.stop().await;
            true
        } else {
            false
        };
        self.with_access(|api, token| {
            let api = api.clone();
            let device_id = device_id.to_owned();
            async move {
                let response = api.revoke_device(&token, &device_id).await?;
                if response.device_id != device_id
                    || response.state != "revoked"
                    || response.revoked_at.is_empty()
                {
                    return Err(ClientError::new(
                        "protocol_error",
                        "The server returned an invalid device revocation response.",
                    ));
                }
                Ok(())
            }
        })
        .await?;
        if current_id.as_deref() == Some(device_id) {
            self.session.fence_in_flight_refresh().await;
            if let Err(error) = self.session.clear_local().await {
                if playback_stopped {
                    self.session.mark_blocked(error.clone()).await;
                }
                return Err(error);
            }
        }
        Ok(())
    }

    pub async fn logout(&self) -> ClientResult<LogoutView> {
        let _mutation = self.session_mutation.lock().await;
        let mut notice = None;
        let mut remote_revoked = false;
        self.session.fence_in_flight_refresh().await;
        let _ = self.playback.stop().await;
        match self.require_api().await {
            Ok(api) => match self.session.current_access_token().await {
                Ok(token) => match api.logout(&token).await {
                    Ok(()) => remote_revoked = true,
                    Err(error) => notice = Some(error),
                },
                Err(error) => notice = Some(error),
            },
            Err(error) => notice = Some(error),
        }
        self.pending.lock().await.current = None;
        self.session.clear_local().await?;
        Ok(LogoutView {
            state: "signed_out".to_owned(),
            local_session_cleared: true,
            remote_revoked,
            notice,
        })
    }

    async fn probe_session(&self, _api: &ApiClient) -> ClientResult<SessionView> {
        self.session.fence_in_flight_refresh().await;
        self.with_access(|api, token| {
            let api = api.clone();
            async move { api.me(&token).await.map(|_| ()) }
        })
        .await?;
        Ok(self.session.view().await)
    }

    async fn resolve_bound_session(
        &self,
        api: &ApiClient,
        bound: SessionView,
    ) -> (SessionView, Option<ClientError>) {
        if bound.state != "authenticated" {
            return (bound, None);
        }

        match self.probe_session(api).await {
            Ok(view) => (view, None),
            Err(error)
                if matches!(
                    error.code.as_str(),
                    "network_unavailable" | "network_timeout"
                ) =>
            {
                (self.session.mark_offline(error.clone()).await, Some(error))
            }
            Err(error) if error.is_terminal_session_error() => {
                let _ = self.playback.stop().await;
                if let Err(clear_error) = self.session.clear_local().await {
                    return (self.session.view().await, Some(clear_error));
                }
                (self.session.mark_blocked(error.clone()).await, Some(error))
            }
            Err(error) => (self.session.mark_blocked(error.clone()).await, Some(error)),
        }
    }

    async fn with_access<T, F, Fut>(&self, operation: F) -> ClientResult<T>
    where
        F: Fn(&ApiClient, String) -> Fut + Send + Sync,
        Fut: Future<Output = ClientResult<T>> + Send,
    {
        let api = match self.require_api().await {
            Ok(api) => api,
            Err(error) => {
                self.stop_playback_for_terminal_error(&error).await;
                return Err(error);
            }
        };
        let token = match self.session.access_token(&api).await {
            Ok(token) => token,
            Err(error) => {
                self.stop_playback_for_terminal_error(&error).await;
                return Err(error);
            }
        };
        match operation(&api, token.clone()).await {
            Ok(value) => Ok(value),
            Err(error) if error.code == "unauthenticated" => {
                let refreshed = match self.session.refresh_after_unauthorized(&api, &token).await {
                    Ok(refreshed) => refreshed,
                    Err(error) => {
                        self.stop_playback_for_terminal_error(&error).await;
                        return Err(error);
                    }
                };
                match operation(&api, refreshed).await {
                    Ok(value) => Ok(value),
                    Err(error) => {
                        if error.code == "unauthenticated" || error.is_terminal_session_error() {
                            let _ = self.playback.stop().await;
                            let _ = self.session.clear_local().await;
                        }
                        Err(error)
                    }
                }
            }
            Err(error) => {
                if error.is_terminal_session_error() {
                    let _ = self.playback.stop().await;
                    let _ = self.session.clear_local().await;
                }
                Err(error)
            }
        }
    }

    async fn require_api(&self) -> ClientResult<ApiClient> {
        self.runtime
            .lock()
            .await
            .api
            .clone()
            .ok_or_else(ClientError::not_configured)
    }

    async fn require_api_with_meta(&self) -> ClientResult<(ApiClient, MetaResponse)> {
        let api = self.require_api().await?;
        let meta = api.meta().await?;
        validate_meta(&meta, env!("CARGO_PKG_VERSION"))?;
        Ok((api, meta))
    }

    async fn clear_runtime(&self) {
        let mut runtime = self.runtime.lock().await;
        runtime.endpoint = None;
        runtime.api = None;
    }

    async fn stop_playback_for_terminal_error(&self, error: &ClientError) {
        if error.code == "server_not_configured"
            || error.is_terminal_session_error()
            || error.code == "session_blocked"
            || error.code == "unauthenticated"
            || error.code == "forbidden"
            || error.code == "ticket_expired"
            || error.code == "playback_ticket_expired"
        {
            let _ = self.playback.stop().await;
        }
    }

    fn bootstrap_view(
        &self,
        server: Option<ServerView>,
        session: SessionView,
        notice: Option<ClientError>,
    ) -> BootstrapView {
        BootstrapView {
            client_version: env!("CARGO_PKG_VERSION").to_owned(),
            platform: "windows".to_owned(),
            server,
            session,
            notice,
        }
    }
}

fn server_view(endpoint: &ServerEndpoint, meta: &MetaResponse) -> ServerView {
    ServerView {
        base_url: endpoint.as_str().to_owned(),
        server_version: meta.server_version.clone(),
        minimum_windows_version: meta.minimum_client_versions.windows.clone(),
        contract_version: meta.contract_version,
        features: FeatureView {
            client_v1_enabled: meta.features.client_v1_enabled,
            device_auth_enabled: meta.features.device_auth_enabled,
            playback_ticket_enabled: meta.features.playback_ticket_enabled,
            direct_http_enabled: meta.features.direct_http_enabled,
            server_proxy_v1_enabled: meta.features.server_proxy_v1_enabled,
            server_hls_v1_enabled: meta.features.server_hls_v1_enabled,
            direct_dash_enabled: meta.features.direct_dash_enabled,
            local_relay_enabled: meta.features.local_relay_enabled,
            native_player_enabled: meta.features.native_player_enabled,
            libmpv_fallback_enabled: meta.features.libmpv_fallback_enabled,
        },
    }
}

fn artwork_request_target(request: &Request<Vec<u8>>) -> Option<(i64, &'static str)> {
    if request.method() != Method::GET || !request.body().is_empty() {
        return None;
    }
    let uri = request.uri();
    if uri.scheme_str() != Some("http")
        || uri.host() != Some("doriya-artwork.localhost")
        || uri.port_u16().is_some()
        || uri.authority().map(|authority| authority.as_str()) != Some("doriya-artwork.localhost")
        || uri.query().is_some()
    {
        return None;
    }
    let mut segments = uri.path().strip_prefix('/')?.split('/');
    let namespace = segments.next()?;
    let raw_id = segments.next()?;
    let raw_kind = segments.next()?;
    if segments.next().is_some()
        || namespace.len() != 16
        || !namespace
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        || raw_id.is_empty()
        || raw_id.starts_with('0')
        || !raw_id.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let item_id = raw_id.parse::<i64>().ok().filter(|id| *id > 0)?;
    let kind = match raw_kind {
        "poster" => "poster",
        "backdrop" => "backdrop",
        "still" => "still",
        _ => return None,
    };
    Some((item_id, kind))
}

fn artwork_status(error: &ClientError) -> StatusCode {
    if error
        .status
        .is_some_and(|status| (300..400).contains(&status))
    {
        return StatusCode::BAD_GATEWAY;
    }
    if matches!(
        error.code.as_str(),
        "unauthenticated"
            | "device_revoked"
            | "reauth_required"
            | "refresh_token_invalid"
            | "refresh_reuse_detected"
    ) {
        return StatusCode::UNAUTHORIZED;
    }
    if error.status == Some(401) {
        return StatusCode::UNAUTHORIZED;
    }
    if error.code == "forbidden" || error.status == Some(403) {
        return StatusCode::FORBIDDEN;
    }
    if error.code == "not_found" || error.status == Some(404) {
        return StatusCode::NOT_FOUND;
    }
    if error.code == "invalid_request" || error.status == Some(400) {
        return StatusCode::BAD_REQUEST;
    }
    StatusCode::BAD_GATEWAY
}

fn artwork_error(status: StatusCode) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .body(Vec::new())
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

fn validate_meta(meta: &MetaResponse, client_version: &str) -> ClientResult<()> {
    if meta.contract_version != 1 {
        return Err(ClientError::new(
            "client_upgrade_required",
            "This server uses an unsupported client protocol.",
        ));
    }
    if !meta.features.client_v1_enabled || !meta.features.device_auth_enabled {
        return Err(ClientError::new(
            "feature_disabled",
            "The server has disabled the native client API.",
        ));
    }
    if !version_at_least(client_version, &meta.minimum_client_versions.windows) {
        return Err(ClientError::new(
            "client_upgrade_required",
            "This client version is older than the server minimum.",
        ));
    }
    Ok(())
}

fn version_at_least(current: &str, minimum: &str) -> bool {
    parse_version(current) >= parse_version(minimum)
}

fn parse_version(value: &str) -> Vec<u64> {
    value
        .split('.')
        .map(|part| part.parse::<u64>().unwrap_or(0))
        .collect()
}

fn device_name() -> String {
    let name = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "Windows desktop".to_owned());
    let cleaned: String = name
        .chars()
        .filter(|character| !character.is_control())
        .take(80)
        .collect();
    if cleaned.trim().is_empty() {
        "Windows desktop".to_owned()
    } else {
        cleaned.trim().to_owned()
    }
}

fn seconds_until(instant: Instant) -> u64 {
    instant
        .saturating_duration_since(Instant::now())
        .as_secs()
        .max(1)
}

fn authorization_not_found() -> ClientError {
    ClientError::new(
        "authorization_not_found",
        "The pending device authorization is no longer current.",
    )
    .with_action("start_new_authorization")
}

fn is_terminal_device_authorization_error(error: &ClientError) -> bool {
    matches!(
        error.code.as_str(),
        "authorization_expired"
            | "authorization_not_found"
            | "authorization_denied"
            | "authorization_consumed"
            | "invalid_grant"
            | "forbidden"
            | "feature_disabled"
            | "client_upgrade_required"
            | "device_revoked"
    )
}

fn system_event_recovery_needed(view: &crate::models::PlaybackView) -> bool {
    view.state != "stopped"
}

fn transient_recovery_error(error: &ClientError) -> bool {
    matches!(
        error.code.as_str(),
        "network_unavailable"
            | "network_timeout"
            | "server_error"
            | "internal_error"
            | "rate_limited"
    )
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use tokio::sync::{Mutex as AsyncMutex, Notify};
    use url::Url;

    use super::{
        artwork_request_target, artwork_status, parse_version, system_event_recovery_needed,
        transient_recovery_error, validate_meta, version_at_least, ClientManager,
        DeviceTokenTransport, PendingDeviceFlow,
    };
    use crate::api::DeviceTokenResult;
    use crate::error::{ClientError, ClientResult};
    use crate::models::{
        DeviceSummary, FeatureFlags, MetaResponse, MinimumClientVersions, StoredSession,
        TokenPairResponse, UserSummary, STORED_SESSION_SCHEMA_VERSION,
    };
    use crate::secret::SecretString;
    use crate::session::now_unix;
    use crate::storage::{AppPaths, ClientStorage};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct DeferredTransport {
        started: Notify,
        release: Notify,
        calls: AtomicU64,
        result: AsyncMutex<Option<ClientResult<DeviceTokenResult>>>,
    }

    impl DeferredTransport {
        fn new(result: ClientResult<DeviceTokenResult>) -> Arc<Self> {
            Arc::new(Self {
                started: Notify::new(),
                release: Notify::new(),
                calls: AtomicU64::new(0),
                result: AsyncMutex::new(Some(result)),
            })
        }
    }

    #[async_trait::async_trait]
    impl DeviceTokenTransport for DeferredTransport {
        async fn device_token(
            &self,
            _device_code: &SecretString,
            _code_verifier: &SecretString,
        ) -> ClientResult<DeviceTokenResult> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.started.notify_one();
            self.release.notified().await;
            self.result
                .lock()
                .await
                .take()
                .expect("one deferred device-token result")
        }
    }

    struct ImmediateTransport {
        result: AsyncMutex<Option<ClientResult<DeviceTokenResult>>>,
    }

    struct DeferredRefreshTransport {
        started: Notify,
        release: Notify,
        result: AsyncMutex<Option<ClientResult<TokenPairResponse>>>,
    }

    impl DeferredRefreshTransport {
        fn success(pair: TokenPairResponse) -> Arc<Self> {
            Arc::new(Self {
                started: Notify::new(),
                release: Notify::new(),
                result: AsyncMutex::new(Some(Ok(pair))),
            })
        }
    }

    #[async_trait::async_trait]
    impl crate::api::RefreshTransport for DeferredRefreshTransport {
        async fn refresh(&self, _refresh_token: &SecretString) -> ClientResult<TokenPairResponse> {
            self.started.notify_one();
            self.release.notified().await;
            self.result
                .lock()
                .await
                .take()
                .expect("one deferred refresh result")
        }
    }

    impl ImmediateTransport {
        fn new(result: ClientResult<DeviceTokenResult>) -> Self {
            Self {
                result: AsyncMutex::new(Some(result)),
            }
        }
    }

    #[async_trait::async_trait]
    impl DeviceTokenTransport for ImmediateTransport {
        async fn device_token(
            &self,
            _device_code: &SecretString,
            _code_verifier: &SecretString,
        ) -> ClientResult<DeviceTokenResult> {
            self.result
                .lock()
                .await
                .take()
                .expect("one immediate device-token result")
        }
    }

    fn meta() -> MetaResponse {
        MetaResponse {
            contract_version: 1,
            server_version: "0.1.0".to_owned(),
            minimum_client_versions: MinimumClientVersions {
                windows: "0.1.0".to_owned(),
                android: "0.1.0".to_owned(),
            },
            features: FeatureFlags {
                client_v1_enabled: true,
                device_auth_enabled: true,
                playback_ticket_enabled: false,
                direct_http_enabled: false,
                server_proxy_v1_enabled: false,
                server_hls_v1_enabled: false,
                direct_dash_enabled: false,
                local_relay_enabled: false,
                native_player_enabled: false,
                libmpv_fallback_enabled: false,
            },
        }
    }

    #[test]
    fn client_version_checks_are_ordered() {
        assert!(version_at_least("0.1.0", "0.1.0"));
        assert!(version_at_least("0.2.0", "0.1.9"));
        assert!(!version_at_least("0.1.9", "0.2.0"));
        assert_eq!(parse_version("1.2.3"), vec![1, 2, 3]);
    }

    #[test]
    fn feature_disabled_meta_is_rejected() {
        let mut metadata = meta();
        metadata.features.device_auth_enabled = false;
        assert!(validate_meta(&metadata, "0.1.0").is_err());
    }

    #[test]
    fn system_event_recovery_skips_only_stopped_sessions() {
        let stopped = crate::player::controller::stopped_view(0);
        assert!(!system_event_recovery_needed(&stopped));

        let mut failed = stopped.clone();
        failed.state = "failed".to_owned();
        failed.media_failed = true;
        assert!(system_event_recovery_needed(&failed));

        let mut playing = stopped;
        playing.state = "playing".to_owned();
        assert!(system_event_recovery_needed(&playing));
    }

    #[test]
    fn transient_ticket_errors_do_not_stop_healthy_playback() {
        for code in [
            "network_unavailable",
            "network_timeout",
            "server_error",
            "internal_error",
            "rate_limited",
        ] {
            assert!(
                transient_recovery_error(&ClientError::new(code, "temporary")),
                "{code}"
            );
        }
        for code in [
            "reauth_required",
            "playback_ticket_expired",
            "playback_ticket_revoked",
            "playback_transport_exhausted",
            "protocol_error",
        ] {
            assert!(
                !transient_recovery_error(&ClientError::new(code, "terminal")),
                "{code}"
            );
        }
    }

    fn test_manager(label: &str) -> (Arc<ClientManager>, ClientStorage, std::path::PathBuf) {
        let sequence = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("w1-tests")
            .join(format!(
                "doriya-w1-manager-{label}-{}-{sequence}",
                std::process::id()
            ));
        fs::create_dir_all(&root).expect("test directory");
        let storage = ClientStorage::new(AppPaths::custom(root.clone()));
        let manager = Arc::new(ClientManager::with_playback_backend(
            storage.clone(),
            true,
            Arc::new(crate::player::controller::UnavailableBackend),
        ));
        (manager, storage, root)
    }

    fn pair(access: &str, refresh: &str) -> TokenPairResponse {
        TokenPairResponse {
            access_token: SecretString::new(access),
            token_type: "Bearer".to_owned(),
            expires_in: 900,
            refresh_token: SecretString::new(refresh),
            refresh_expires_in: 3600,
            device: DeviceSummary {
                id: "dev_manager_test".to_owned(),
                name: "DESKTOP-TEST".to_owned(),
                platform: "windows".to_owned(),
                client_version: "0.1.0".to_owned(),
                created_at: "2026-11-07T00:00:00Z".to_owned(),
                last_seen_at: "2026-11-07T00:00:00Z".to_owned(),
                revoked_at: None,
            },
            user: UserSummary {
                id: 7,
                name: "viewer".to_owned(),
                role: None,
            },
        }
    }

    fn stored_session() -> StoredSession {
        StoredSession {
            schema_version: STORED_SESSION_SCHEMA_VERSION,
            server_base_url: "https://media.example.com".to_owned(),
            access_token: SecretString::new("manager-test-access-token-0123456789"),
            access_expires_at_unix: now_unix() + 900,
            refresh_token: SecretString::new("manager-test-refresh-token-0123456789"),
            refresh_expires_at_unix: now_unix() + 3600,
            device: pair(
                "manager-test-access-token-0123456789",
                "manager-test-refresh-token-0123456789",
            )
            .device,
            user: pair(
                "manager-test-access-token-0123456789",
                "manager-test-refresh-token-0123456789",
            )
            .user,
        }
    }

    async fn install_pending(manager: &ClientManager, authorization_id: &str) {
        let mut pending = manager.pending.lock().await;
        pending.next_generation = pending.next_generation.checked_add(1).unwrap_or(1);
        let generation = pending.next_generation;
        pending.current = Some(PendingDeviceFlow {
            authorization_id: authorization_id.to_owned(),
            generation,
            device_code: SecretString::new("device-code-for-manager-tests-0123456789"),
            verifier: SecretString::new("verifier-for-manager-tests-0123456789"),
            verification_uri_complete: Url::parse(
                "https://media.example.com/device?code=ABCD-EFGH",
            )
            .expect("verification URL"),
            expires_at_unix: now_unix() + 600,
            interval_seconds: 0,
            next_poll: Instant::now(),
            polling: false,
        });
    }

    async fn pending_authorization_id(manager: &ClientManager) -> Option<String> {
        manager
            .pending
            .lock()
            .await
            .current
            .as_ref()
            .map(|flow| flow.authorization_id.clone())
    }

    #[tokio::test]
    async fn deferred_response_from_cancelled_flow_cannot_replace_a_new_flow() {
        let (manager, _storage, root) = test_manager("deferred-cancelled");
        install_pending(manager.as_ref(), "flow-old").await;
        let transport = DeferredTransport::new(Ok(DeviceTokenResult::Pair(Box::new(pair(
            "deferred-access-token-0123456789abcdef",
            "deferred-refresh-token-0123456789abcdef",
        )))));

        let poll_manager = manager.clone();
        let poll_transport = transport.clone();
        let poll = tokio::spawn(async move {
            poll_manager
                .poll_device_authorization_with(
                    poll_transport.as_ref(),
                    "https://media.example.com",
                    "flow-old",
                )
                .await
        });

        transport.started.notified().await;
        manager.cancel_device_authorization().await;
        install_pending(manager.as_ref(), "flow-new").await;
        transport.release.notify_one();

        let error = poll.await.expect("poll task").expect_err("old flow result");
        assert_eq!(error.code, "authorization_not_found");
        assert_eq!(
            pending_authorization_id(manager.as_ref()).await.as_deref(),
            Some("flow-new")
        );
        assert_eq!(manager.session().await.state, "signed_out");
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn terminal_response_from_superseded_flow_does_not_clear_new_flow() {
        let (manager, _storage, root) = test_manager("deferred-terminal");
        install_pending(manager.as_ref(), "flow-old").await;
        let transport = DeferredTransport::new(Err(ClientError::new("device_revoked", "revoked")));

        let poll_manager = manager.clone();
        let poll_transport = transport.clone();
        let poll = tokio::spawn(async move {
            poll_manager
                .poll_device_authorization_with(
                    poll_transport.as_ref(),
                    "https://media.example.com",
                    "flow-old",
                )
                .await
        });

        transport.started.notified().await;
        install_pending(manager.as_ref(), "flow-new").await;
        transport.release.notify_one();

        let error = poll.await.expect("poll task").expect_err("old flow result");
        assert_eq!(error.code, "authorization_not_found");
        assert_eq!(
            pending_authorization_id(manager.as_ref()).await.as_deref(),
            Some("flow-new")
        );
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn concurrent_poll_for_the_same_flow_is_single_flight() {
        let (manager, _storage, root) = test_manager("same-flow-concurrent");
        install_pending(manager.as_ref(), "flow-one").await;
        let transport = DeferredTransport::new(Ok(DeviceTokenResult::Pair(Box::new(pair(
            "single-flight-access-token-0123456789",
            "single-flight-refresh-token-0123456789",
        )))));

        let poll_manager = manager.clone();
        let poll_transport = transport.clone();
        let first = tokio::spawn(async move {
            poll_manager
                .poll_device_authorization_with(
                    poll_transport.as_ref(),
                    "https://media.example.com",
                    "flow-one",
                )
                .await
        });

        transport.started.notified().await;
        let second = manager
            .poll_device_authorization_with(
                transport.as_ref(),
                "https://media.example.com",
                "flow-one",
            )
            .await
            .expect("concurrent poll");
        assert_eq!(second.state, "pending");
        assert_eq!(transport.calls.load(Ordering::SeqCst), 1);

        transport.release.notify_one();
        let authenticated = first
            .await
            .expect("first poll task")
            .expect("authenticated poll");
        assert_eq!(authenticated.state, "authenticated");
        assert!(authenticated
            .session
            .as_ref()
            .is_some_and(|view| { view.state == "authenticated" && view.user.is_some() }));
        assert!(pending_authorization_id(manager.as_ref()).await.is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn every_terminal_device_error_clears_the_pending_flow() {
        for code in [
            "authorization_expired",
            "authorization_not_found",
            "authorization_denied",
            "authorization_consumed",
            "invalid_grant",
            "forbidden",
            "feature_disabled",
            "client_upgrade_required",
            "device_revoked",
        ] {
            let (manager, _storage, root) = test_manager(&format!("terminal-{code}"));
            install_pending(manager.as_ref(), "flow-terminal").await;
            let transport = ImmediateTransport::new(Err(ClientError::new(code, "preserved error")));

            let error = manager
                .poll_device_authorization_with(
                    &transport,
                    "https://media.example.com",
                    "flow-terminal",
                )
                .await
                .expect_err("terminal authorization error");
            assert_eq!(error.code, code);
            assert!(pending_authorization_id(manager.as_ref()).await.is_none());
            let _ = fs::remove_dir_all(root);
        }
    }

    #[tokio::test]
    async fn corrupt_client_config_returns_a_mounted_signed_out_view() {
        let (manager, storage, root) = test_manager("corrupt-config");
        fs::create_dir_all(storage.paths().root()).expect("config directory");
        fs::write(storage.paths().config_path(), b"{not-json").expect("corrupt config");

        let bootstrap = manager
            .bootstrap()
            .await
            .expect("bootstrap remains available");
        assert_eq!(bootstrap.session.state, "signed_out");
        assert!(bootstrap.session.user.is_none());
        assert_eq!(
            bootstrap.notice.as_ref().map(|error| error.code.as_str()),
            Some("invalid_client_config")
        );
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn bootstrap_without_config_resets_any_in_memory_session() {
        let (manager, _storage, root) = test_manager("bootstrap-unbound");
        manager.session.install_for_test(stored_session()).await;
        assert_eq!(manager.session().await.state, "authenticated");

        let bootstrap = manager.bootstrap().await.expect("bootstrap");
        assert_eq!(bootstrap.session.state, "signed_out");
        assert_eq!(manager.session().await.state, "signed_out");
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn logout_fails_when_local_session_cannot_be_removed() {
        let (manager, storage, root) = test_manager("logout-clear-failure");
        manager.session.install_for_test(stored_session()).await;
        fs::create_dir_all(storage.paths().session_path()).expect("directory at session path");

        let error = manager.logout().await.expect_err("local clear must fail");
        assert_eq!(error.code, "secure_storage_failed");
        assert_eq!(manager.session().await.state, "blocked");
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn successful_logout_reports_local_session_cleared() {
        let (manager, _storage, root) = test_manager("logout-success");
        manager.session.install_for_test(stored_session()).await;

        let result = manager.logout().await.expect("local logout");
        assert!(result.local_session_cleared);
        assert!(!result.remote_revoked);
        assert_eq!(result.state, "signed_out");
        assert_eq!(manager.session().await.state, "signed_out");
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn transient_session_read_error_is_not_quarantined() {
        let (manager, storage, root) = test_manager("session-read-transient");
        fs::create_dir_all(storage.paths().session_path()).expect("directory at session path");

        let view = manager
            .session
            .bind_server("https://media.example.com")
            .await
            .expect("bind remains available");
        assert_eq!(view.state, "signed_out");
        assert_eq!(
            view.notice.as_ref().map(|error| error.code.as_str()),
            Some("secure_storage_failed")
        );
        assert!(storage.paths().session_path().is_dir());
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn set_server_persists_config_before_local_clear_failure() {
        let (manager, storage, root) = test_manager("set-server-order");
        storage
            .write_config("http://127.0.0.1:1")
            .expect("old config");
        fs::create_dir_all(storage.paths().session_path()).expect("directory at session path");

        let listener = TcpListener::bind("127.0.0.1:0").expect("test listener");
        let address = listener.local_addr().expect("listener address");
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("meta request");
            let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
            let mut line = String::new();
            while reader.read_line(&mut line).expect("request headers") > 0 {
                if line == "\r\n" {
                    break;
                }
                line.clear();
            }
            let body = r#"{"contract_version":1,"server_version":"0.1.0","minimum_client_versions":{"windows":"0.1.0","android":"0.1.0"},"features":{"client_v1_enabled":true,"device_auth_enabled":true,"playback_ticket_enabled":false,"direct_http_enabled":false,"server_proxy_v1_enabled":false,"server_hls_v1_enabled":false,"direct_dash_enabled":false,"local_relay_enabled":false,"native_player_enabled":false,"libmpv_fallback_enabled":false}}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
            .expect("meta response");
        });

        let endpoint = format!("http://{address}");
        let error = manager
            .set_server(&endpoint)
            .await
            .expect_err("local session clear must fail");
        assert_eq!(error.code, "secure_storage_failed");
        assert_eq!(
            storage
                .read_config()
                .expect("new config")
                .expect("configured")
                .server_base_url,
            endpoint
        );
        assert!(manager.require_api().await.is_err());
        server.join().expect("meta server");
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn set_server_does_not_touch_config_when_meta_fails() {
        let (manager, storage, root) = test_manager("set-server-meta-failure");
        let old_config = "http://127.0.0.1:1";
        storage.write_config(old_config).expect("old config");

        let listener = TcpListener::bind("127.0.0.1:0").expect("test listener");
        let address = listener.local_addr().expect("listener address");
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("meta request");
            let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
            let mut line = String::new();
            while reader.read_line(&mut line).expect("request headers") > 0 {
                if line == "\r\n" {
                    break;
                }
                line.clear();
            }
            let body = r#"{"error":{"code":"internal_error","message":"temporary failure"}}"#;
            write!(
                stream,
                "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
            .expect("meta error response");
        });

        let endpoint = format!("http://{address}");
        let error = manager
            .set_server(&endpoint)
            .await
            .expect_err("meta must fail");
        assert_eq!(error.code, "internal_error");
        assert_eq!(
            storage
                .read_config()
                .expect("old config remains readable")
                .expect("configured")
                .server_base_url,
            old_config
        );
        server.join().expect("meta server");
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn set_server_response_waiting_refresh_cannot_land_on_the_new_server() {
        let (manager, storage, root) = test_manager("set-server-fenced-refresh");
        storage
            .write_config("https://old.example.com")
            .expect("old config");
        let old_session = StoredSession {
            server_base_url: "https://old.example.com".to_owned(),
            access_expires_at_unix: now_unix() - 10,
            ..stored_session()
        };
        manager.session.install_for_test(old_session).await;
        let transport = DeferredRefreshTransport::success(pair(
            "stale-refresh-access-token-0123456789",
            "stale-refresh-refresh-token-0123456789",
        ));

        let refresh_manager = manager.clone();
        let refresh_transport = transport.clone();
        let refresh = tokio::spawn(async move {
            refresh_manager
                .session
                .access_token(refresh_transport.as_ref())
                .await
        });
        transport.started.notified().await;

        let listener = TcpListener::bind("127.0.0.1:0").expect("test listener");
        let address = listener.local_addr().expect("listener address");
        let endpoint = format!("http://{address}");
        let server_endpoint = endpoint.clone();
        let server = thread::spawn(move || {
            let body = r#"{"contract_version":1,"server_version":"0.1.0","minimum_client_versions":{"windows":"0.1.0","android":"0.1.0"},"features":{"client_v1_enabled":true,"device_auth_enabled":true,"playback_ticket_enabled":false,"direct_http_enabled":false,"server_proxy_v1_enabled":false,"server_hls_v1_enabled":false,"direct_dash_enabled":false,"local_relay_enabled":false,"native_player_enabled":false,"libmpv_fallback_enabled":false}}"#;
            {
                let (mut stream, _) = listener.accept().expect("server request");
                let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
                let mut request_line = String::new();
                reader.read_line(&mut request_line).expect("request line");
                let mut header = String::new();
                loop {
                    header.clear();
                    if reader.read_line(&mut header).expect("request headers") == 0
                        || header == "\r\n"
                    {
                        break;
                    }
                }
                assert!(
                    request_line.starts_with("GET /api/v1/meta "),
                    "unexpected request: {request_line}"
                );
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .expect("meta response");
            }
        });

        let set_server = tokio::spawn({
            let manager = manager.clone();
            let server_endpoint = server_endpoint.clone();
            async move { manager.set_server(&server_endpoint).await }
        });

        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if manager.session().await.server_base_url.as_deref() == Some(&server_endpoint) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("set_server must not wait for the in-flight refresh");
        transport.release.notify_one();
        tokio::time::timeout(Duration::from_secs(5), set_server)
            .await
            .expect("set_server task timed out")
            .expect("set_server task")
            .expect("switch to new server");
        assert_eq!(
            storage
                .read_config()
                .expect("new config")
                .expect("configured")
                .server_base_url,
            server_endpoint
        );

        let error = refresh
            .await
            .expect("refresh task")
            .expect_err("old refresh must be fenced");
        assert_eq!(error.code, "session_superseded");
        assert_eq!(manager.session().await.state, "signed_out");
        assert_eq!(
            manager.session().await.server_base_url.as_deref(),
            Some(server_endpoint.as_str())
        );
        assert!(manager.session.stored_for_test().await.is_none());
        assert!(!storage.paths().session_path().exists());
        server.join().expect("server");
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn current_device_revoke_waits_for_refresh_and_cannot_restore_it() {
        let (manager, storage, root) = test_manager("revoke-current-device-fenced");
        let old_session = StoredSession {
            access_expires_at_unix: now_unix() - 10,
            ..stored_session()
        };
        manager.session.install_for_test(old_session).await;
        let session_path = storage.paths().session_path().to_path_buf();
        let transport = DeferredRefreshTransport::success(pair(
            "revoked-refresh-access-token-0123456789",
            "revoked-refresh-refresh-token-0123456789",
        ));
        let refresh_manager = manager.clone();
        let refresh_transport = transport.clone();
        let refresh = tokio::spawn(async move {
            refresh_manager
                .session
                .access_token(refresh_transport.as_ref())
                .await
        });
        transport.started.notified().await;

        storage
            .clear_session()
            .expect("session should be removable");
        manager.session.clear_local().await.expect("clear session");
        transport.release.notify_one();

        let error = refresh
            .await
            .expect("refresh task")
            .expect_err("revocation must fence the refresh");
        assert_eq!(error.code, "session_superseded");
        assert_eq!(manager.session().await.state, "signed_out");
        assert!(manager.session.stored_for_test().await.is_none());
        assert!(!session_path.exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn artwork_targets_are_limited_to_fixed_get_paths() {
        use tauri::http::{Request, StatusCode};

        let valid = Request::builder()
            .method("GET")
            .uri("http://doriya-artwork.localhost/0123456789abcdef/42/poster")
            .body(Vec::new())
            .expect("artwork request");
        assert_eq!(artwork_request_target(&valid), Some((42, "poster")));

        for uri in [
            "http://doriya-artwork.localhost/0123456789abcdef/42/poster?size=large",
            "http://doriya-artwork.localhost/0123456789abcdef/42/poster/",
            "http://doriya-artwork.localhost/0123456789abcdef/0/poster",
            "http://doriya-artwork.localhost/0123456789abcdef/-1/poster",
            "http://doriya-artwork.localhost/0123456789abcdef/42/cover",
            "http://doriya-artwork.localhost/0123456789abcdef/42/poster/extra",
            "https://doriya-artwork.localhost/0123456789abcdef/42/poster",
            "http://evil.example/0123456789abcdef/42/poster",
            "http://doriya-artwork.localhost/42/poster",
            "http://doriya-artwork.localhost/0123456789abcde/42/poster",
            "http://doriya-artwork.localhost/0123456789abcdef0/42/poster",
            "http://doriya-artwork.localhost/0123456789ABCDEf/42/poster",
            "http://doriya-artwork.localhost/0123456789abcdeg/42/poster",
        ] {
            let request = Request::builder()
                .method("GET")
                .uri(uri)
                .body(Vec::new())
                .expect("invalid artwork request");
            assert_eq!(artwork_request_target(&request), None, "{uri}");
        }

        let post = Request::builder()
            .method("POST")
            .uri("http://doriya-artwork.localhost/0123456789abcdef/42/poster")
            .body(Vec::new())
            .expect("post artwork request");
        assert_eq!(artwork_request_target(&post), None);

        for uri in [
            "http://user@doriya-artwork.localhost/0123456789abcdef/42/poster",
            "http://doriya-artwork.localhost:80/0123456789abcdef/42/poster",
            "http://DORIYA-ARTWORK.localhost/0123456789abcdef/42/poster",
            "http://doriya-artwork.localhost/0123456789abcdef/042/poster",
            "http://doriya-artwork.localhost/0123456789abcdef/+42/poster",
            "http://doriya-artwork.localhost/0123456789abcdef/9223372036854775808/poster",
            "http://doriya-artwork.localhost//0123456789abcdef/42/poster",
            "http://doriya-artwork.localhost/0123456789abcdef/42%2Fposter",
            "http://doriya-artwork.localhost/0123456789abcdef/42/%70oster",
        ] {
            let request = Request::builder()
                .method("GET")
                .uri(uri)
                .body(Vec::new())
                .expect("boundary artwork request");
            assert_eq!(artwork_request_target(&request), None, "{uri}");
        }

        let request_with_body = Request::builder()
            .method("GET")
            .uri("http://doriya-artwork.localhost/0123456789abcdef/42/poster")
            .body(b"not-empty".to_vec())
            .expect("artwork request body");
        assert_eq!(artwork_request_target(&request_with_body), None);

        let _status: StatusCode = StatusCode::BAD_REQUEST;

        let fragment = Request::builder()
            .method("GET")
            .uri("http://doriya-artwork.localhost/0123456789abcdef/42/poster#fragment")
            .body(Vec::<u8>::new())
            .expect("fragment request");
        assert_eq!(fragment.uri().path(), "/0123456789abcdef/42/poster");
    }

    #[test]
    fn artwork_errors_map_to_webview_statuses() {
        use tauri::http::StatusCode;

        let cases = [
            ("unauthenticated", None, StatusCode::UNAUTHORIZED),
            ("device_revoked", None, StatusCode::UNAUTHORIZED),
            ("reauth_required", None, StatusCode::UNAUTHORIZED),
            ("refresh_token_invalid", Some(401), StatusCode::UNAUTHORIZED),
            (
                "refresh_reuse_detected",
                Some(401),
                StatusCode::UNAUTHORIZED,
            ),
            ("forbidden", Some(403), StatusCode::FORBIDDEN),
            ("not_found", Some(404), StatusCode::NOT_FOUND),
            ("invalid_request", Some(400), StatusCode::BAD_REQUEST),
            ("internal_error", Some(500), StatusCode::BAD_GATEWAY),
            ("server_error", Some(302), StatusCode::BAD_GATEWAY),
            ("network_unavailable", None, StatusCode::BAD_GATEWAY),
            ("network_timeout", None, StatusCode::BAD_GATEWAY),
            ("protocol_error", None, StatusCode::BAD_GATEWAY),
        ];
        for (code, status, expected) in cases {
            let mut error = ClientError::new(code, "artwork error");
            if let Some(status) = status {
                error = error.with_status(status);
            }
            assert_eq!(artwork_status(&error), expected, "{code}");
        }
    }

    #[tokio::test]
    async fn bootstrap_device_revocation_clears_the_stored_session() {
        let (manager, storage, root) = test_manager("bootstrap-device-revoked");
        let listener = TcpListener::bind("127.0.0.1:0").expect("test listener");
        let address = listener.local_addr().expect("listener address");
        let endpoint = format!("http://{address}");
        storage
            .write_config(&endpoint)
            .expect("server config should be written");
        manager
            .session
            .adopt_pair(
                &endpoint,
                pair(
                    "revoked-access-token-0123456789abcdef",
                    "revoked-refresh-token-0123456789abcdef",
                ),
            )
            .await
            .expect("session should be stored");
        let session_path = storage.paths().session_path().to_path_buf();
        assert!(session_path.exists());

        let server = thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().expect("bootstrap request");
                let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
                let mut request_line = String::new();
                reader.read_line(&mut request_line).expect("request line");
                let mut header = String::new();
                loop {
                    header.clear();
                    if reader.read_line(&mut header).expect("request headers") == 0
                        || header == "\r\n"
                    {
                        break;
                    }
                }

                let (status, body) = if request_line.starts_with("GET /api/v1/meta ") {
                    (
                        "200 OK",
                        r#"{"contract_version":1,"server_version":"0.1.0","minimum_client_versions":{"windows":"0.1.0","android":"0.1.0"},"features":{"client_v1_enabled":true,"device_auth_enabled":true,"playback_ticket_enabled":false,"direct_http_enabled":false,"server_proxy_v1_enabled":false,"server_hls_v1_enabled":false,"direct_dash_enabled":false,"local_relay_enabled":false,"native_player_enabled":false,"libmpv_fallback_enabled":false}}"#,
                    )
                } else if request_line.starts_with("GET /api/v1/me ") {
                    (
                        "401 Unauthorized",
                        r#"{"error":{"code":"device_revoked","message":"The device was revoked."}}"#,
                    )
                } else {
                    (
                        "404 Not Found",
                        r#"{"error":{"code":"not_found","message":"missing"}}"#,
                    )
                };
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .expect("bootstrap response");
            }
        });

        let bootstrap = manager.bootstrap().await.expect("bootstrap completes");
        assert_eq!(bootstrap.session.state, "signed_out");
        assert!(bootstrap.session.user.is_none());
        assert_eq!(
            bootstrap.notice.as_ref().map(|error| error.code.as_str()),
            Some("device_revoked")
        );
        assert!(!session_path.exists());
        server.join().expect("bootstrap server");
        let _ = fs::remove_dir_all(root);
    }
}
