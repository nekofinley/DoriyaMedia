use std::time::{SystemTime, UNIX_EPOCH};

use tokio::sync::Mutex;

use crate::api::RefreshTransport;
use crate::error::{ClientError, ClientResult};
use crate::models::{SessionView, StoredSession, TokenPairResponse, STORED_SESSION_SCHEMA_VERSION};
use crate::secret::SecretString;
use crate::storage::ClientStorage;

const ACCESS_REFRESH_SKEW_SECONDS: i64 = 30;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EffectiveSessionState {
    SignedOut,
    Authenticated,
    Offline,
    Blocked,
}

impl EffectiveSessionState {
    fn as_str(self) -> &'static str {
        match self {
            Self::SignedOut => "signed_out",
            Self::Authenticated => "authenticated",
            Self::Offline => "offline",
            Self::Blocked => "blocked",
        }
    }
}

struct SessionState {
    current: Option<StoredSession>,
    refresh_blocked: Option<ClientError>,
    server_base_url: Option<String>,
    refresh_epoch: u64,
    effective_state: EffectiveSessionState,
    notice: Option<ClientError>,
}

#[derive(Clone)]
struct RefreshSnapshot {
    epoch: u64,
    server_base_url: String,
    refresh_token: SecretString,
}

pub struct SessionManager {
    storage: ClientStorage,
    state: Mutex<SessionState>,
    refresh_gate: Mutex<()>,
    refresh_landing: Mutex<()>,
}

impl SessionManager {
    pub fn new(storage: ClientStorage) -> Self {
        Self {
            storage,
            state: Mutex::new(SessionState {
                current: None,
                refresh_blocked: None,
                server_base_url: None,
                refresh_epoch: 0,
                effective_state: EffectiveSessionState::SignedOut,
                notice: None,
            }),
            refresh_gate: Mutex::new(()),
            refresh_landing: Mutex::new(()),
        }
    }

    pub async fn bind_server(&self, server_base_url: &str) -> ClientResult<SessionView> {
        let _landing = self.refresh_landing.lock().await;
        let (loaded, notice) = match self.storage.read_session() {
            Ok(Some(session)) => {
                if let Err(error) = session.validate_format() {
                    let notice = self.quarantine_corrupt_session(error);
                    (None, Some(notice))
                } else if session.server_base_url != server_base_url {
                    match self.storage.clear_session() {
                        Ok(()) => (None, None),
                        Err(error) => (None, Some(error)),
                    }
                } else {
                    (Some(session), None)
                }
            }
            Ok(None) => (None, None),
            Err(error) if error.is_corrupt_secure_storage() => {
                let notice = self.quarantine_corrupt_session(error);
                (None, Some(notice))
            }
            Err(error) => (None, Some(error)),
        };

        let mut state = self.state.lock().await;
        state.refresh_epoch = next_refresh_epoch(state.refresh_epoch);
        state.server_base_url = Some(server_base_url.to_owned());
        state.refresh_blocked = None;
        state.current = loaded;
        state.effective_state = if state.current.is_some() {
            EffectiveSessionState::Authenticated
        } else {
            EffectiveSessionState::SignedOut
        };
        state.notice = notice;
        Ok(view_from_state(&state))
    }

    pub async fn view(&self) -> SessionView {
        let state = self.state.lock().await;
        view_from_state(&state)
    }

    pub async fn reset_unbound(&self, notice: Option<ClientError>) -> SessionView {
        let _landing = self.refresh_landing.lock().await;
        let mut state = self.state.lock().await;
        state.refresh_epoch = next_refresh_epoch(state.refresh_epoch);
        state.current = None;
        state.refresh_blocked = None;
        state.server_base_url = None;
        state.effective_state = EffectiveSessionState::SignedOut;
        state.notice = notice;
        view_from_state(&state)
    }

    pub async fn mark_offline(&self, error: ClientError) -> SessionView {
        self.mark_effective(EffectiveSessionState::Offline, error)
            .await
    }

    pub async fn mark_blocked(&self, error: ClientError) -> SessionView {
        self.mark_effective(EffectiveSessionState::Blocked, error)
            .await
    }

    pub async fn adopt_pair(
        &self,
        server_base_url: &str,
        pair: TokenPairResponse,
    ) -> ClientResult<SessionView> {
        let session = StoredSession::from_pair(server_base_url, pair)?;
        let _landing = self.refresh_landing.lock().await;
        if let Err(error) = self.storage.write_session(&session) {
            self.record_error(error.clone()).await;
            return Err(error);
        }

        let mut state = self.state.lock().await;
        state.refresh_epoch = next_refresh_epoch(state.refresh_epoch);
        state.server_base_url = Some(server_base_url.to_owned());
        state.refresh_blocked = None;
        state.current = Some(session.clone());
        state.effective_state = EffectiveSessionState::Authenticated;
        state.notice = None;
        Ok(view_from_state(&state))
    }

    pub async fn access_token<T: RefreshTransport>(&self, transport: &T) -> ClientResult<String> {
        if let Some(token) = self.valid_access_token().await? {
            return Ok(token);
        }

        let _gate = self.refresh_gate.lock().await;
        if let Some(token) = self.valid_access_token().await? {
            return Ok(token);
        }
        let snapshot = self.refresh_snapshot().await?;
        let pair = match transport.refresh(&snapshot.refresh_token).await {
            Ok(pair) => pair,
            Err(error) => {
                if error.is_terminal_session_error()
                    || matches!(
                        error.code.as_str(),
                        "refresh_token_invalid" | "device_revoked"
                    )
                {
                    let error = self.fail_refresh_locked(&snapshot, error).await?;
                    return Err(error);
                }
                let error = self.block_refresh_locked(&snapshot, error).await?;
                return Err(error);
            }
        };
        self.commit_refresh_locked(&snapshot, pair).await
    }

    pub async fn refresh_after_unauthorized<T: RefreshTransport>(
        &self,
        transport: &T,
        stale_access_token: &str,
    ) -> ClientResult<String> {
        let _gate = self.refresh_gate.lock().await;

        let state = self.state.lock().await;
        if state.effective_state != EffectiveSessionState::Authenticated {
            return Err(effective_state_error(&state));
        }
        let Some(session) = state.current.as_ref() else {
            return Err(ClientError::reauth(
                "The device session is no longer available.",
            ));
        };
        if session.access_token.expose() != stale_access_token {
            return Ok(session.access_token.expose().to_owned());
        }
        if let Some(error) = state.refresh_blocked.clone() {
            return Err(error);
        }
        drop(state);

        let snapshot = self.refresh_snapshot().await?;
        let pair = match transport.refresh(&snapshot.refresh_token).await {
            Ok(pair) => pair,
            Err(error) => {
                if error.is_terminal_session_error()
                    || matches!(
                        error.code.as_str(),
                        "refresh_token_invalid" | "device_revoked"
                    )
                {
                    let error = self.fail_refresh_locked(&snapshot, error).await?;
                    return Err(error);
                }
                let error = self.block_refresh_locked(&snapshot, error).await?;
                return Err(error);
            }
        };
        self.commit_refresh_locked(&snapshot, pair).await
    }

    pub async fn fence_in_flight_refresh(&self) {
        let mut state = self.state.lock().await;
        state.refresh_epoch = next_refresh_epoch(state.refresh_epoch);
    }

    pub async fn retry_refresh<T: RefreshTransport>(
        &self,
        transport: &T,
    ) -> ClientResult<SessionView> {
        {
            let mut state = self.state.lock().await;
            state.refresh_blocked = None;
            state.notice = None;
            state.effective_state = if state.current.is_some() {
                EffectiveSessionState::Authenticated
            } else {
                EffectiveSessionState::SignedOut
            };
        }
        if let Err(error) = self.access_token(transport).await {
            self.record_error(error).await;
        }
        Ok(self.view().await)
    }

    pub async fn clear_local(&self) -> ClientResult<()> {
        let _landing = self.refresh_landing.lock().await;
        if let Err(error) = self.storage.clear_session() {
            let mut state = self.state.lock().await;
            state.refresh_epoch = next_refresh_epoch(state.refresh_epoch);
            state.effective_state = effective_state_for_error(&error, state.current.is_some());
            state.notice = Some(error.clone());
            return Err(error);
        }
        let mut state = self.state.lock().await;
        state.refresh_epoch = next_refresh_epoch(state.refresh_epoch);
        state.current = None;
        state.refresh_blocked = None;
        state.effective_state = EffectiveSessionState::SignedOut;
        state.notice = None;
        Ok(())
    }

    pub async fn current_device_id(&self) -> Option<String> {
        self.state
            .lock()
            .await
            .current
            .as_ref()
            .map(|session| session.device.id.clone())
    }

    // Logout and current-device revocation must not refresh a token while
    // tearing the session down. They use this read-only snapshot instead of
    // access_token(), which can perform a network refresh and land a pair.
    pub async fn current_access_token(&self) -> ClientResult<String> {
        let state = self.state.lock().await;
        if state.effective_state != EffectiveSessionState::Authenticated {
            return Err(effective_state_error(&state));
        }
        state
            .current
            .as_ref()
            .map(|session| session.access_token.expose().to_owned())
            .ok_or_else(|| ClientError::reauth("The device session is no longer available."))
    }

    async fn valid_access_token(&self) -> ClientResult<Option<String>> {
        let state = self.state.lock().await;
        if state.effective_state != EffectiveSessionState::Authenticated {
            return Err(effective_state_error(&state));
        }
        let Some(session) = state.current.as_ref() else {
            return Err(ClientError::reauth(
                "The device session is no longer available.",
            ));
        };
        if let Some(error) = state.refresh_blocked.clone() {
            return Err(error);
        }
        if now_unix() + ACCESS_REFRESH_SKEW_SECONDS < session.access_expires_at_unix {
            return Ok(Some(session.access_token.expose().to_owned()));
        }
        Ok(None)
    }

    async fn refresh_snapshot(&self) -> ClientResult<RefreshSnapshot> {
        let state = self.state.lock().await;
        if state.effective_state != EffectiveSessionState::Authenticated {
            return Err(effective_state_error(&state));
        }
        if let Some(error) = state.refresh_blocked.clone() {
            return Err(error);
        }
        let Some(session) = state.current.as_ref() else {
            return Err(ClientError::reauth(
                "The device session is no longer available.",
            ));
        };
        if now_unix() >= session.refresh_expires_at_unix {
            let snapshot = RefreshSnapshot {
                epoch: state.refresh_epoch,
                server_base_url: session.server_base_url.clone(),
                refresh_token: session.refresh_token.clone(),
            };
            drop(state);
            let error = ClientError::reauth("The refresh token has expired. Sign in again.");
            self.fail_refresh_locked(&snapshot, error.clone()).await?;
            return Err(error);
        }
        Ok(RefreshSnapshot {
            epoch: state.refresh_epoch,
            server_base_url: session.server_base_url.clone(),
            refresh_token: session.refresh_token.clone(),
        })
    }

    async fn commit_refresh_locked(
        &self,
        snapshot: &RefreshSnapshot,
        pair: TokenPairResponse,
    ) -> ClientResult<String> {
        let _landing = self.refresh_landing.lock().await;
        {
            let state = self.state.lock().await;
            if !refresh_snapshot_is_current(&state, snapshot) {
                return Err(session_superseded());
            }
        }

        let replacement = match StoredSession::from_pair(&snapshot.server_base_url, pair) {
            Ok(replacement) => replacement,
            Err(error) => {
                let mut state = self.state.lock().await;
                state.refresh_blocked = Some(error.clone());
                state.effective_state = EffectiveSessionState::Blocked;
                state.notice = Some(error.clone());
                return Err(error);
            }
        };

        // Persisting before swapping the in-memory token is intentional. If the
        // DPAPI write fails, the response must not be exposed as a live session.
        if let Err(error) = self.storage.write_session(&replacement) {
            let mut state = self.state.lock().await;
            state.refresh_blocked = Some(error.clone());
            state.effective_state = EffectiveSessionState::Blocked;
            state.notice = Some(error.clone());
            return Err(error);
        }
        let access_token = replacement.access_token.expose().to_owned();
        let mut state = self.state.lock().await;
        state.refresh_epoch = next_refresh_epoch(state.refresh_epoch);
        state.current = Some(replacement);
        state.refresh_blocked = None;
        state.effective_state = EffectiveSessionState::Authenticated;
        state.notice = None;
        Ok(access_token)
    }

    async fn block_refresh_locked(
        &self,
        snapshot: &RefreshSnapshot,
        error: ClientError,
    ) -> ClientResult<ClientError> {
        let _landing = self.refresh_landing.lock().await;
        let mut state = self.state.lock().await;
        if !refresh_snapshot_is_current(&state, snapshot) {
            return Err(session_superseded());
        }
        state.refresh_blocked = Some(error.clone());
        state.effective_state = effective_state_for_error(&error, state.current.is_some());
        state.notice = Some(error.clone());
        Ok(error)
    }

    async fn fail_refresh_locked(
        &self,
        snapshot: &RefreshSnapshot,
        error: ClientError,
    ) -> ClientResult<ClientError> {
        let _landing = self.refresh_landing.lock().await;
        let mut state = self.state.lock().await;
        if !refresh_snapshot_is_current(&state, snapshot) {
            return Err(session_superseded());
        }

        if self.storage.clear_session().is_ok() {
            state.refresh_epoch = next_refresh_epoch(state.refresh_epoch);
            state.current = None;
            state.refresh_blocked = None;
        }
        state.effective_state = effective_state_for_error(&error, state.current.is_some());
        state.notice = Some(error.clone());
        Ok(error)
    }

    async fn mark_effective(
        &self,
        requested: EffectiveSessionState,
        error: ClientError,
    ) -> SessionView {
        let mut state = self.state.lock().await;
        state.effective_state = if state.current.is_some() {
            requested
        } else {
            EffectiveSessionState::SignedOut
        };
        state.notice = Some(error);
        view_from_state(&state)
    }

    async fn record_error(&self, error: ClientError) {
        let mut state = self.state.lock().await;
        state.effective_state = effective_state_for_error(&error, state.current.is_some());
        state.notice = Some(error);
    }

    fn quarantine_corrupt_session(&self, error: ClientError) -> ClientError {
        match self.storage.quarantine_invalid_session() {
            Ok(()) => error,
            Err(quarantine_error) => quarantine_error,
        }
    }

    #[cfg(test)]
    pub async fn install_for_test(&self, session: StoredSession) {
        let _landing = self.refresh_landing.lock().await;
        let mut state = self.state.lock().await;
        state.refresh_epoch = next_refresh_epoch(state.refresh_epoch);
        state.server_base_url = Some(session.server_base_url.clone());
        state.current = Some(session);
        state.refresh_blocked = None;
        state.effective_state = EffectiveSessionState::Authenticated;
        state.notice = None;
    }

    #[cfg(test)]
    pub async fn stored_for_test(&self) -> Option<StoredSession> {
        self.state.lock().await.current.clone()
    }
}

fn next_refresh_epoch(epoch: u64) -> u64 {
    epoch.wrapping_add(1)
}

fn refresh_snapshot_is_current(state: &SessionState, snapshot: &RefreshSnapshot) -> bool {
    state.refresh_epoch == snapshot.epoch
        && state.server_base_url.as_deref() == Some(snapshot.server_base_url.as_str())
        && state.current.as_ref().is_some_and(|session| {
            session.refresh_token.expose() == snapshot.refresh_token.expose()
        })
}

fn session_superseded() -> ClientError {
    ClientError::new(
        "session_superseded",
        "The device session changed while the request was in progress.",
    )
}
fn effective_state_for_error(error: &ClientError, has_session: bool) -> EffectiveSessionState {
    if !has_session || error.is_terminal_session_error() {
        EffectiveSessionState::SignedOut
    } else if matches!(
        error.code.as_str(),
        "network_unavailable" | "network_timeout"
    ) {
        EffectiveSessionState::Offline
    } else {
        EffectiveSessionState::Blocked
    }
}

fn effective_state_error(state: &SessionState) -> ClientError {
    match state.effective_state {
        EffectiveSessionState::Offline => state.notice.clone().unwrap_or_else(ClientError::network),
        EffectiveSessionState::Blocked => state.notice.clone().unwrap_or_else(|| {
            ClientError::new(
                "session_blocked",
                "The device session is temporarily blocked. Try again.",
            )
        }),
        EffectiveSessionState::SignedOut | EffectiveSessionState::Authenticated => {
            ClientError::reauth("The device session is no longer available.")
        }
    }
}

fn view_from_state(state: &SessionState) -> SessionView {
    match state.current.as_ref() {
        Some(session) => SessionView::from_session(
            state.effective_state.as_str(),
            session,
            state.notice.clone(),
        ),
        None => {
            SessionView::signed_out_with_notice(state.server_base_url.clone(), state.notice.clone())
        }
    }
}

impl StoredSession {
    pub fn from_pair(server_base_url: &str, pair: TokenPairResponse) -> ClientResult<Self> {
        pair.validate()?;
        let now = now_unix();
        let access_expires_at_unix = now.saturating_add(pair.expires_in as i64);
        let refresh_expires_at_unix = now.saturating_add(pair.refresh_expires_in as i64);
        Ok(Self {
            schema_version: STORED_SESSION_SCHEMA_VERSION,
            server_base_url: server_base_url.to_owned(),
            access_token: pair.access_token,
            access_expires_at_unix,
            refresh_token: pair.refresh_token,
            refresh_expires_at_unix,
            device: pair.device,
            user: pair.user,
        })
    }
}

pub(crate) fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs().min(i64::MAX as u64) as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Arc,
    };

    use async_trait::async_trait;
    use tokio::sync::{Mutex, Notify};

    use crate::api::RefreshTransport;
    use crate::error::{ClientError, ClientResult};
    use crate::models::{
        DeviceSummary, StoredSession, TokenPairResponse, UserSummary, STORED_SESSION_SCHEMA_VERSION,
    };
    use crate::secret::SecretString;
    use crate::storage::{AppPaths, ClientStorage};

    use super::{now_unix, SessionManager};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct FakeRefresh {
        attempts: AtomicUsize,
        result: Mutex<ClientResult<TokenPairResponse>>,
    }

    struct DeferredRefresh {
        started: Notify,
        release: Notify,
        result: Mutex<Option<ClientResult<TokenPairResponse>>>,
    }

    impl DeferredRefresh {
        fn success(pair: TokenPairResponse) -> Arc<Self> {
            Arc::new(Self {
                started: Notify::new(),
                release: Notify::new(),
                result: Mutex::new(Some(Ok(pair))),
            })
        }
    }

    #[async_trait]
    impl RefreshTransport for DeferredRefresh {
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

    impl FakeRefresh {
        fn success(pair: TokenPairResponse) -> Arc<Self> {
            Arc::new(Self {
                attempts: AtomicUsize::new(0),
                result: Mutex::new(Ok(pair.clone())),
            })
        }

        fn failure(error: ClientError) -> Arc<Self> {
            Arc::new(Self {
                attempts: AtomicUsize::new(0),
                result: Mutex::new(Err(error)),
            })
        }
    }

    #[async_trait]
    impl RefreshTransport for FakeRefresh {
        async fn refresh(&self, _refresh_token: &SecretString) -> ClientResult<TokenPairResponse> {
            self.attempts.fetch_add(1, Ordering::SeqCst);
            self.result.lock().await.clone()
        }
    }

    fn pair(access: &str, refresh: &str) -> TokenPairResponse {
        TokenPairResponse {
            access_token: SecretString::new(access),
            token_type: "Bearer".to_owned(),
            expires_in: 900,
            refresh_token: SecretString::new(refresh),
            refresh_expires_in: 2_592_000,
            device: DeviceSummary {
                id: "dev_example1234".to_owned(),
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

    fn manager(label: &str) -> (Arc<SessionManager>, std::path::PathBuf) {
        let sequence = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("w1-tests")
            .join(format!(
                "doriya-w1-session-{label}-{}-{sequence}",
                std::process::id(),
            ));
        std::fs::create_dir_all(&root).expect("test directory");
        let storage = ClientStorage::new(AppPaths::custom(root.clone()));
        (Arc::new(SessionManager::new(storage)), root)
    }

    fn expired_session() -> StoredSession {
        expired_session_for("https://media.example.com")
    }

    fn expired_session_for(server_base_url: &str) -> StoredSession {
        StoredSession {
            schema_version: STORED_SESSION_SCHEMA_VERSION,
            server_base_url: server_base_url.to_owned(),
            access_token: SecretString::new("expired-access-token-0123456789abcdef"),
            access_expires_at_unix: now_unix() - 10,
            refresh_token: SecretString::new("valid-refresh-token-0123456789abcdef"),
            refresh_expires_at_unix: now_unix() + 3600,
            device: pair("a", "b").device,
            user: pair("a", "b").user,
        }
    }

    #[tokio::test]
    async fn concurrent_expired_requests_share_one_refresh() {
        let (manager, root) = manager("single-flight");
        manager
            .bind_server("https://media.example.com")
            .await
            .unwrap();
        manager.install_for_test(expired_session()).await;
        let refreshed = pair(
            "new-access-token-0123456789abcdef",
            "new-refresh-token-0123456789abcdef",
        );
        let transport = FakeRefresh::success(refreshed);

        let (left, right) = tokio::join!(
            manager.access_token(transport.as_ref()),
            manager.access_token(transport.as_ref())
        );
        assert!(left.is_ok());
        assert!(right.is_ok());
        assert_eq!(transport.attempts.load(Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn ambiguous_refresh_failure_is_not_replayed() {
        let (manager, root) = manager("no-replay");
        manager
            .bind_server("https://media.example.com")
            .await
            .unwrap();
        manager.install_for_test(expired_session()).await;
        let transport = FakeRefresh::failure(ClientError::timeout());

        assert!(manager.access_token(transport.as_ref()).await.is_err());
        assert!(manager.access_token(transport.as_ref()).await.is_err());
        assert_eq!(transport.attempts.load(Ordering::SeqCst), 1);
        let view = manager.view().await;
        assert_eq!(view.state, "offline");
        assert!(view.user.is_none());
        assert!(view.notice.is_some());
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn terminal_refresh_failure_clears_the_local_session() {
        let (manager, root) = manager("terminal");
        manager
            .bind_server("https://media.example.com")
            .await
            .unwrap();
        manager.install_for_test(expired_session()).await;
        manager
            .adopt_pair(
                "https://media.example.com",
                pair(
                    "active-access-token-0123456789abcdef",
                    "active-refresh-token-0123456789abcdef",
                ),
            )
            .await
            .unwrap();
        manager.install_for_test(expired_session()).await;
        let transport = FakeRefresh::failure(ClientError::new("refresh_reuse_detected", "reused"));

        assert!(manager.access_token(transport.as_ref()).await.is_err());
        assert_eq!(manager.view().await.state, "signed_out");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn generated_pair_is_valid_and_has_future_expiry() {
        let stored = StoredSession::from_pair(
            "https://media.example.com",
            pair(
                "access-token-0123456789abcdefghij",
                "refresh-token-0123456789abcdefghij",
            ),
        )
        .expect("valid pair");
        assert!(stored.access_expires_at_unix > now_unix());
        assert!(stored.refresh_expires_at_unix > stored.access_expires_at_unix);
    }

    #[tokio::test]
    async fn effective_offline_and_blocked_states_survive_view_lookup() {
        let (manager, root) = manager("effective-state");
        manager
            .bind_server("https://media.example.com")
            .await
            .unwrap();
        manager.install_for_test(expired_session()).await;

        let offline = manager.mark_offline(ClientError::timeout()).await;
        assert_eq!(offline.state, "offline");
        assert!(offline.user.is_none());
        assert!(offline.device.is_some());
        assert_eq!(
            manager
                .view()
                .await
                .notice
                .as_ref()
                .map(|error| error.code.as_str()),
            Some("network_timeout")
        );

        let blocked = manager
            .mark_blocked(ClientError::new("feature_disabled", "disabled"))
            .await;
        assert_eq!(blocked.state, "blocked");
        assert!(blocked.user.is_none());
        assert_eq!(manager.view().await.state, "blocked");

        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn successful_retry_restores_the_authenticated_state() {
        let (manager, root) = manager("retry-state");
        manager
            .bind_server("https://media.example.com")
            .await
            .unwrap();
        manager.install_for_test(expired_session()).await;
        manager.mark_offline(ClientError::timeout()).await;
        let transport = FakeRefresh::success(pair(
            "retry-access-token-0123456789abcdefghijk",
            "retry-refresh-token-0123456789abcdefghijk",
        ));

        let view = manager.retry_refresh(transport.as_ref()).await.unwrap();
        assert!(
            view.notice.is_none(),
            "unexpected notice: {:?}",
            view.notice
        );
        assert_eq!(view.state, "authenticated");
        assert!(view.user.is_some());
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn server_mismatch_clears_the_saved_session_without_quarantine() {
        let (manager, root) = manager("server-mismatch");
        manager
            .adopt_pair(
                "https://old.example.com",
                pair(
                    "mismatch-access-token-0123456789abcdef",
                    "mismatch-refresh-token-0123456789abcdef",
                ),
            )
            .await
            .expect("old server session");
        let session_path = manager.storage.paths().session_path().to_path_buf();
        assert!(session_path.exists());

        let view = manager
            .bind_server("https://new.example.com")
            .await
            .expect("bind new server");
        assert_eq!(view.state, "signed_out");
        assert!(!session_path.exists());
        assert!(!std::fs::read_dir(manager.storage.paths().root())
            .expect("session directory")
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().contains(".invalid-")));
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn refresh_that_finishes_after_server_switch_cannot_restore_the_old_session() {
        let (manager, root) = manager("refresh-vs-switch");
        manager
            .bind_server("https://old.example.com")
            .await
            .expect("bind old server");
        let old_session = expired_session_for("https://old.example.com");
        manager.install_for_test(old_session).await;
        let session_path = manager.storage.paths().session_path().to_path_buf();
        let transport = DeferredRefresh::success(pair(
            "switched-refresh-access-token-0123456789",
            "switched-refresh-token-0123456789abcdef",
        ));

        let refresh_manager = manager.clone();
        let refresh_transport = transport.clone();
        let refresh = tokio::spawn(async move {
            refresh_manager
                .access_token(refresh_transport.as_ref())
                .await
        });
        transport.started.notified().await;

        manager
            .bind_server("https://new.example.com")
            .await
            .expect("switch server");
        assert_eq!(manager.view().await.state, "signed_out");

        transport.release.notify_one();
        let error = refresh
            .await
            .expect("refresh task")
            .expect_err("superseded refresh must not land");
        assert_eq!(error.code, "session_superseded");
        assert_eq!(manager.view().await.state, "signed_out");
        assert_eq!(
            manager.view().await.server_base_url.as_deref(),
            Some("https://new.example.com")
        );
        assert!(
            !session_path.exists(),
            "old refresh must not write a session"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn refresh_that_finishes_after_logout_cannot_restore_authentication() {
        let (manager, root) = manager("refresh-vs-logout");
        manager
            .bind_server("https://media.example.com")
            .await
            .expect("bind server");
        let old_session = expired_session();
        manager.install_for_test(old_session).await;
        let session_path = manager.storage.paths().session_path().to_path_buf();
        let transport = DeferredRefresh::success(pair(
            "logout-refresh-access-token-0123456789",
            "logout-refresh-token-0123456789abcdef",
        ));

        let refresh_manager = manager.clone();
        let refresh_transport = transport.clone();
        let refresh = tokio::spawn(async move {
            refresh_manager
                .access_token(refresh_transport.as_ref())
                .await
        });
        transport.started.notified().await;

        manager.clear_local().await.expect("logout clears session");
        assert_eq!(manager.view().await.state, "signed_out");

        transport.release.notify_one();
        let error = refresh
            .await
            .expect("refresh task")
            .expect_err("logout must fence the refresh");
        assert_eq!(error.code, "session_superseded");
        assert_eq!(manager.view().await.state, "signed_out");
        assert!(
            !session_path.exists(),
            "refresh must not recreate the session"
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
