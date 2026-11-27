use serde::{Deserialize, Serialize};

use crate::error::{ClientError, ClientResult};
use crate::secret::SecretString;

pub const STORED_SESSION_SCHEMA_VERSION: u8 = 1;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetaResponse {
    pub contract_version: u32,
    pub server_version: String,
    pub minimum_client_versions: MinimumClientVersions,
    pub features: FeatureFlags,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MinimumClientVersions {
    pub windows: String,
    #[allow(dead_code)]
    pub android: String,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeatureFlags {
    pub client_v1_enabled: bool,
    pub device_auth_enabled: bool,
    pub playback_ticket_enabled: bool,
    pub direct_http_enabled: bool,
    pub server_proxy_v1_enabled: bool,
    pub server_hls_v1_enabled: bool,
    pub direct_dash_enabled: bool,
    pub local_relay_enabled: bool,
    pub native_player_enabled: bool,
    pub libmpv_fallback_enabled: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceAuthorizationStart {
    pub authorization_id: String,
    pub device_code: SecretString,
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: String,
    pub expires_in: u64,
    pub interval: u64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceTokenPending {
    pub state: String,
    pub retry_after_seconds: u64,
    pub expires_at: String,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenPairResponse {
    pub access_token: SecretString,
    pub token_type: String,
    pub expires_in: u64,
    pub refresh_token: SecretString,
    pub refresh_expires_in: u64,
    pub device: DeviceSummary,
    pub user: UserSummary,
}

impl TokenPairResponse {
    pub fn validate(&self) -> ClientResult<()> {
        let access = self.access_token.expose();
        let refresh = self.refresh_token.expose();
        if self.token_type != "Bearer"
            || self.expires_in == 0
            || self.expires_in > 900
            || self.refresh_expires_in > 2_592_000
            || !valid_opaque_token(access)
            || !valid_opaque_token(refresh)
            || self.device.id.is_empty()
            || self.user.id <= 0
            || self.user.name.is_empty()
        {
            return Err(ClientError::new(
                "protocol_error",
                "The server returned an invalid device token response.",
            ));
        }
        Ok(())
    }
}

fn valid_opaque_token(value: &str) -> bool {
    (32..=512).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'~' | b'-'))
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DeviceSummary {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub client_version: String,
    pub created_at: String,
    pub last_seen_at: String,
    pub revoked_at: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct UserSummary {
    pub id: i64,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MeResponse {
    pub user: UserSummary,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceListResponse {
    pub devices: Vec<DeviceSummary>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceRevocationResponse {
    pub device_id: String,
    pub state: String,
    pub revoked_at: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredSession {
    pub schema_version: u8,
    pub server_base_url: String,
    pub access_token: SecretString,
    pub access_expires_at_unix: i64,
    pub refresh_token: SecretString,
    pub refresh_expires_at_unix: i64,
    pub device: DeviceSummary,
    pub user: UserSummary,
}

impl StoredSession {
    pub fn validate_format(&self) -> ClientResult<()> {
        if self.schema_version != STORED_SESSION_SCHEMA_VERSION
            || self.server_base_url.is_empty()
            || self.access_token.is_empty()
            || self.refresh_token.is_empty()
            || self.device.id.is_empty()
            || self.user.id <= 0
        {
            return Err(ClientError::corrupt_secure_storage());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionView {
    pub state: String,
    pub server_base_url: Option<String>,
    pub user: Option<UserSummary>,
    pub device: Option<DeviceSummary>,
    pub access_expires_at_unix: Option<i64>,
    pub refresh_expires_at_unix: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<ClientError>,
}

impl SessionView {
    pub fn signed_out_with_notice(
        server_base_url: Option<String>,
        notice: Option<ClientError>,
    ) -> Self {
        Self {
            state: "signed_out".to_owned(),
            server_base_url,
            user: None,
            device: None,
            access_expires_at_unix: None,
            refresh_expires_at_unix: None,
            notice,
        }
    }

    pub fn from_session(state: &str, session: &StoredSession, notice: Option<ClientError>) -> Self {
        let authenticated = state == "authenticated";
        Self {
            state: state.to_owned(),
            server_base_url: Some(session.server_base_url.clone()),
            user: authenticated.then(|| session.user.clone()),
            device: Some(session.device.clone()),
            access_expires_at_unix: Some(session.access_expires_at_unix),
            refresh_expires_at_unix: Some(session.refresh_expires_at_unix),
            notice,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceAuthorizationView {
    pub state: String,
    pub authorization_id: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_at_unix: i64,
    pub retry_after_seconds: u64,
    pub can_open_browser: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DevicePollView {
    pub state: String,
    pub retry_after_seconds: Option<u64>,
    pub session: Option<SessionView>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerView {
    pub base_url: String,
    pub server_version: String,
    pub minimum_windows_version: String,
    pub contract_version: u32,
    pub features: FeatureView,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeatureView {
    pub client_v1_enabled: bool,
    pub device_auth_enabled: bool,
    pub playback_ticket_enabled: bool,
    pub direct_http_enabled: bool,
    pub server_proxy_v1_enabled: bool,
    pub server_hls_v1_enabled: bool,
    pub direct_dash_enabled: bool,
    pub local_relay_enabled: bool,
    pub native_player_enabled: bool,
    pub libmpv_fallback_enabled: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BootstrapView {
    pub client_version: String,
    pub platform: String,
    pub server: Option<ServerView>,
    pub session: SessionView,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<ClientError>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogoutView {
    pub state: String,
    pub local_session_cleared: bool,
    pub remote_revoked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<ClientError>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct V1Library {
    pub id: i64,
    pub name: String,
    #[serde(rename = "type")]
    pub library_type: String,
    pub created_at: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct V1Item {
    pub id: i64,
    pub library_id: i64,
    #[serde(rename = "type")]
    pub item_type: String,
    #[serde(default)]
    pub parent_id: Option<i64>,
    pub name: String,
    #[serde(default)]
    pub original_title: Option<String>,
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default)]
    pub tmdb_id: Option<i64>,
    #[serde(default)]
    pub bgm_id: Option<i64>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub poster_path: Option<String>,
    #[serde(default)]
    pub backdrop_path: Option<String>,
    #[serde(default)]
    pub still_path: Option<String>,
    #[serde(default)]
    pub rating: Option<f64>,
    #[serde(default)]
    pub genres: Option<String>,
    #[serde(default)]
    pub season: Option<i32>,
    #[serde(default)]
    pub episode: Option<i32>,
    #[serde(default)]
    pub air_date: Option<String>,
    pub added_at: String,
    #[serde(default)]
    pub source_type: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct V1Season {
    #[serde(flatten)]
    pub item: V1Item,
    #[serde(default)]
    pub episodes: Vec<V1Item>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct V1Version {
    pub id: i64,
    pub label: String,
    pub size: i64,
    pub current: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct V1Episode {
    #[serde(flatten)]
    pub item: V1Item,
    #[serde(default)]
    pub versions: Vec<V1Version>,
    #[serde(default)]
    pub file_id: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct V1Subtitle {
    pub id: i64,
    pub file_id: i64,
    #[serde(default)]
    pub lang: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub format: Option<String>,
    pub embedded: bool,
    #[serde(default)]
    pub stream_idx: Option<i32>,
    pub convertible: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct V1Video {
    pub codec: String,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub profile: Option<String>,
    pub width: i32,
    pub height: i32,
    #[serde(default)]
    pub frame_rate: Option<f64>,
    #[serde(default)]
    pub dv_profile: Option<i32>,
    #[serde(default)]
    pub bit_rate: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct V1Audio {
    pub ordinal: i32,
    pub index: i32,
    pub codec: String,
    #[serde(default)]
    pub lang: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub channels: Option<i32>,
    pub selected: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct V1Media {
    #[serde(default)]
    pub container: Option<String>,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub bit_rate: Option<i64>,
    #[serde(default)]
    pub video: Option<V1Video>,
    #[serde(default)]
    pub audio: Vec<V1Audio>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct V1MediaFile {
    pub id: i64,
    pub size: i64,
    pub mtime: i64,
    pub label: String,
    #[serde(default)]
    pub media: Option<V1Media>,
    #[serde(default)]
    pub subtitles: Vec<V1Subtitle>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct V1ItemDetail {
    pub item: V1Item,
    pub library: Option<V1Library>,
    #[serde(default)]
    pub seasons: Vec<V1Season>,
    #[serde(default)]
    pub episodes: Vec<V1Episode>,
    #[serde(default)]
    pub show: Option<V1Item>,
    #[serde(default)]
    pub files: Vec<V1MediaFile>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct V1HomeContinue {
    pub item: V1Item,
    pub file_id: i64,
    pub position: f64,
    pub duration: f64,
    pub percent: f64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct V1Home {
    pub continue_watching: Vec<V1HomeContinue>,
    pub recent_movies: Vec<V1Item>,
    pub recent_shows: Vec<V1Item>,
    pub movie_total: i64,
    pub show_total: i64,
    pub libraries: Vec<V1Library>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct V1ItemsResponse {
    pub items: Vec<V1Item>,
    pub total: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct V1Progress {
    pub file_id: i64,
    #[serde(default)]
    pub item_id: Option<i64>,
    pub position: f64,
    pub duration: f64,
    #[serde(default)]
    pub updated_at: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct V1ProgressWriteResponse {
    pub ok: bool,
}

/// The only playback state exposed to the WebView. Tickets, transport URLs,
/// headers and local paths intentionally have no representation here.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackView {
    pub state: String,
    pub file_id: i64,
    pub position_seconds: f64,
    pub duration_seconds: f64,
    pub paused: bool,
    pub volume: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subtitles: Vec<PlaybackSubtitleView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle_error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
}

/// Non-secret subtitle metadata. Track capability URLs and formats that the
/// current UI cannot select are deliberately not projected here.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackSubtitleView {
    pub id: String,
    pub language: String,
    pub label: String,
    pub default: bool,
    pub forced: bool,
    pub selected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unavailable_code: Option<String>,
}

/// A fixed, non-secret command vocabulary. The WebView cannot send arbitrary
/// values or an enum variant that this DTO does not parse.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackControlCommand {
    Pause,
    Play,
    TogglePause,
    Seek,
    Volume,
    Subtitle,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackClientCapabilities {
    pub platform: String,
    pub version: String,
    pub engine: String,
    pub containers: Vec<String>,
    pub video_codecs: Vec<String>,
    pub audio_codecs: Vec<String>,
    pub subtitle_codecs: Vec<String>,
    #[serde(default)]
    pub supports_dash_merge: bool,
    pub supports_range: bool,
    pub supports_headers: bool,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackTicketCreateRequest {
    pub file_id: i64,
    pub device_id: String,
    pub client: PlaybackClientCapabilities,
    pub preferred_transports: Vec<PlaybackTransportKind>,
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum PlaybackTransportKind {
    DirectHttp,
    ServerProxy,
    ServerHls,
    DirectDash,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackTicketState {
    Probing,
    Ready,
    Consuming,
    Unsupported,
    Failed,
    Expired,
    Revoked,
    Exhausted,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackFailureCode {
    SourceUnavailable,
    ProbeTimeout,
    ProbeInterrupted,
    ProbeFinalizeFailed,
    UnsupportedMedia,
}

#[allow(dead_code)]
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackTicket {
    pub ticket_id: String,
    pub state: PlaybackTicketState,
    pub contract_version: u32,
    pub expires_at: String,
    #[serde(default)]
    pub media: Option<PlaybackMediaSummary>,
    pub remaining_transports: Vec<PlaybackTransportKind>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub failure_code: Option<PlaybackFailureCode>,
}

#[allow(dead_code)]
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackTicketIssuance {
    pub ticket_id: String,
    pub state: PlaybackTicketState,
    pub contract_version: u32,
    pub expires_at: String,
    #[serde(default)]
    pub transport: Option<PlaybackTransport>,
    #[serde(default)]
    pub media: Option<PlaybackMediaSummary>,
    pub remaining_transports: Vec<PlaybackTransportKind>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub failure_code: Option<PlaybackFailureCode>,
}

impl PlaybackTicketIssuance {
    pub fn transport_order(&self) -> impl Iterator<Item = PlaybackTransportKind> + '_ {
        self.transport
            .iter()
            .map(PlaybackTransport::kind)
            .chain(self.remaining_transports.iter().copied())
    }
}

#[allow(dead_code)]
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackMediaSummary {
    pub container: String,
    pub duration: f64,
    pub video: PlaybackMediaVideo,
    pub audio: Vec<PlaybackMediaAudio>,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackMediaVideo {
    pub codec: String,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub bit_depth: Option<u32>,
    #[serde(default)]
    pub hdr: Option<bool>,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackMediaAudio {
    pub codec: String,
    pub channels: u32,
    #[serde(default)]
    pub language: Option<String>,
}

#[allow(dead_code)]
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum PlaybackTransport {
    DirectHttp {
        #[serde(default)]
        source_expires_at: Option<String>,
        streams: Vec<PlaybackStream>,
        #[serde(default)]
        subtitles: Vec<PlaybackSubtitle>,
    },
    ServerProxy {
        media_session: PlaybackMediaSession,
        streams: Vec<PlaybackStream>,
        #[serde(default)]
        subtitles: Vec<PlaybackSubtitle>,
    },
    ServerHls {
        media_session: PlaybackMediaSession,
        streams: Vec<PlaybackStream>,
        #[serde(default)]
        subtitles: Vec<PlaybackSubtitle>,
    },
    DirectDash {
        streams: Vec<PlaybackStream>,
        #[serde(default)]
        subtitles: Vec<PlaybackSubtitle>,
    },
}

#[allow(dead_code)]
impl PlaybackTransport {
    pub fn kind(&self) -> PlaybackTransportKind {
        match self {
            Self::DirectHttp { .. } => PlaybackTransportKind::DirectHttp,
            Self::ServerProxy { .. } => PlaybackTransportKind::ServerProxy,
            Self::ServerHls { .. } => PlaybackTransportKind::ServerHls,
            Self::DirectDash { .. } => PlaybackTransportKind::DirectDash,
        }
    }

    pub fn streams(&self) -> &[PlaybackStream] {
        match self {
            Self::DirectHttp { streams, .. }
            | Self::ServerProxy { streams, .. }
            | Self::ServerHls { streams, .. }
            | Self::DirectDash { streams, .. } => streams,
        }
    }

    pub fn subtitles(&self) -> &[PlaybackSubtitle] {
        match self {
            Self::DirectHttp { subtitles, .. }
            | Self::ServerProxy { subtitles, .. }
            | Self::ServerHls { subtitles, .. }
            | Self::DirectDash { subtitles, .. } => subtitles,
        }
    }
}

#[allow(dead_code)]
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackMediaSession {
    pub idle_expires_at: String,
    pub absolute_expires_at: String,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackStreamRole {
    Muxed,
    Video,
    Audio,
    Subtitle,
}

#[allow(dead_code)]
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackStream {
    pub role: PlaybackStreamRole,
    pub url: String,
    pub mime: String,
    pub headers: PlaybackStreamHeaders,
    pub range: bool,
}

#[allow(dead_code)]
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackStreamHeaders {
    #[serde(rename = "Referer", default)]
    pub referer: Option<String>,
    #[serde(rename = "Origin", default)]
    pub origin: Option<String>,
    #[serde(rename = "User-Agent", default)]
    pub user_agent: Option<String>,
    #[serde(rename = "Accept", default)]
    pub accept: Option<String>,
    #[serde(rename = "Accept-Language", default)]
    pub accept_language: Option<String>,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackSubtitleFormat {
    Vtt,
    Srt,
    Ass,
    Pgs,
}

#[allow(dead_code)]
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackSubtitle {
    pub id: String,
    pub language: String,
    pub label: String,
    pub format: PlaybackSubtitleFormat,
    #[serde(default)]
    pub url: Option<String>,
    pub default: bool,
    pub forced: bool,
}

#[cfg(test)]
mod tests {
    use serde::de::DeserializeOwned;
    use serde_json::Value;

    use super::*;

    // models.rs lives in clients/windows/src-tauri/src, four levels below the
    // repository root.
    const V1_HOME_FIXTURE: &str = include_str!("../../../../protocol/fixtures/v1-home.json");
    const V1_ITEMS_FIXTURE: &str = include_str!("../../../../protocol/fixtures/v1-items.json");
    const V1_ITEM_DETAIL_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/v1-item-detail.json");
    const V1_ITEM_DETAIL_SEASON_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/v1-item-detail-season.json");
    const V1_ITEM_DETAIL_SHOW_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/v1-item-detail-show.json");
    const V1_PROGRESS_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/v1-progress.json");
    const V1_PROGRESS_LIST_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/v1-progress-list.json");
    const V1_PROGRESS_WRITE_RESPONSE_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/v1-progress-write-response.json");
    const PLAYBACK_CREATE_REQUEST_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/ticket-create-request.json");
    const PLAYBACK_PROBING_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/ticket-probing.json");
    const PLAYBACK_READY_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/ticket-ready.json");
    const PLAYBACK_CONSUMING_STATUS_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/ticket-consuming-status.json");
    const PLAYBACK_EXHAUSTED_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/ticket-exhausted.json");
    const PLAYBACK_EXPIRED_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/ticket-expired.json");
    const PLAYBACK_REVOKED_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/ticket-revoked.json");
    const PLAYBACK_UNSUPPORTED_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/ticket-unsupported.json");
    const PLAYBACK_FAILED_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/ticket-failed.json");
    const PLAYBACK_DIRECT_HTTP_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/ticket-direct-http.json");
    const PLAYBACK_SERVER_PROXY_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/ticket-server-proxy.json");
    const PLAYBACK_SERVER_HLS_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/ticket-server-hls.json");
    const PLAYBACK_DIRECT_DASH_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/ticket-direct-dash.json");
    const PLAYBACK_MEDIA_SESSION_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/media-session.json");
    const PLAYBACK_SUBTITLE_VTT_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/subtitle-vtt.json");
    const PLAYBACK_SUBTITLE_PGS_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/subtitle-pgs.json");

    fn parse_fixture<T: DeserializeOwned>(fixture: &str) -> T {
        serde_json::from_str(fixture)
            .expect("protocol fixture must deserialize into the Windows DTO")
    }

    fn assert_closed_root_rejects_unknown_field<T: DeserializeOwned>(fixture: &str) {
        let mut value: Value = parse_fixture(fixture);
        value
            .as_object_mut()
            .expect("closed response fixture must be a JSON object")
            .insert("future_field".to_owned(), Value::Bool(true));
        assert!(
            serde_json::from_value::<T>(value).is_err(),
            "new root fields must be reviewed before this DTO accepts them"
        );
    }

    #[test]
    fn v1_home_fixture_matches_dto() {
        let home: V1Home = parse_fixture(V1_HOME_FIXTURE);

        assert_eq!(home.movie_total, 1);
        assert_eq!(home.show_total, 1);
        assert_eq!(home.continue_watching.len(), 1);
        assert_eq!(home.recent_movies.len(), 1);
        assert_eq!(home.recent_shows.len(), 1);
        assert_eq!(home.libraries.len(), 2);

        let continue_watching = &home.continue_watching[0];
        assert_eq!(continue_watching.file_id, 502);
        assert_eq!(continue_watching.position, 900.0);
        assert_eq!(continue_watching.duration, 1440.0);
        assert_eq!(continue_watching.percent, 62.5);
        assert_eq!(continue_watching.item.id, 102);
        assert_eq!(continue_watching.item.library_id, 2);
        assert_eq!(continue_watching.item.item_type, "episode");
        assert_eq!(continue_watching.item.parent_id, Some(202));
        assert_eq!(continue_watching.item.name, "Episode 1");
        assert_eq!(continue_watching.item.original_title, None);
        assert_eq!(continue_watching.item.year, None);
        assert_eq!(continue_watching.item.tmdb_id, None);
        assert_eq!(continue_watching.item.bgm_id, None);
        assert_eq!(continue_watching.item.overview, None);
        assert_eq!(continue_watching.item.poster_path, None);
        assert_eq!(continue_watching.item.backdrop_path, None);
        assert_eq!(
            continue_watching.item.still_path.as_deref(),
            Some("still-example.jpg")
        );
        assert_eq!(continue_watching.item.rating, None);
        assert_eq!(continue_watching.item.genres, None);
        assert_eq!(continue_watching.item.season, Some(1));
        assert_eq!(continue_watching.item.episode, Some(1));
        assert_eq!(continue_watching.item.air_date, None);
        assert_eq!(continue_watching.item.added_at, "2026-10-26T10:03:00Z");
        assert_eq!(
            continue_watching.item.source_type.as_deref(),
            Some("webdav")
        );

        let recent_movie = &home.recent_movies[0];
        assert_eq!(recent_movie.id, 101);
        assert_eq!(recent_movie.library_id, 1);
        assert_eq!(recent_movie.item_type, "movie");
        assert_eq!(recent_movie.parent_id, None);
        assert_eq!(recent_movie.name, "Example Movie");
        assert_eq!(recent_movie.original_title, None);
        assert_eq!(recent_movie.year, Some(2026));
        assert_eq!(recent_movie.tmdb_id, None);
        assert_eq!(recent_movie.bgm_id, None);
        assert_eq!(recent_movie.overview, None);
        assert_eq!(recent_movie.poster_path, None);
        assert_eq!(recent_movie.backdrop_path, None);
        assert_eq!(recent_movie.still_path, None);
        assert_eq!(recent_movie.rating, Some(8.4));
        assert_eq!(recent_movie.genres, None);
        assert_eq!(recent_movie.season, None);
        assert_eq!(recent_movie.episode, None);
        assert_eq!(recent_movie.air_date, None);
        assert_eq!(recent_movie.added_at, "2026-10-26T10:02:00Z");
        assert_eq!(recent_movie.source_type.as_deref(), Some("webdav"));

        let recent_show = &home.recent_shows[0];
        assert_eq!(recent_show.id, 201);
        assert_eq!(recent_show.library_id, 2);
        assert_eq!(recent_show.item_type, "show");
        assert_eq!(recent_show.parent_id, None);
        assert_eq!(recent_show.name, "Example Show");
        assert_eq!(recent_show.original_title, None);
        assert_eq!(recent_show.year, Some(2025));
        assert_eq!(recent_show.tmdb_id, None);
        assert_eq!(recent_show.bgm_id, None);
        assert_eq!(recent_show.overview, None);
        assert_eq!(recent_show.poster_path, None);
        assert_eq!(recent_show.backdrop_path, None);
        assert_eq!(recent_show.still_path, None);
        assert_eq!(recent_show.rating, Some(7.9));
        assert_eq!(recent_show.genres, None);
        assert_eq!(recent_show.season, None);
        assert_eq!(recent_show.episode, None);
        assert_eq!(recent_show.air_date, None);
        assert_eq!(recent_show.added_at, "2026-10-26T10:03:00Z");
        assert_eq!(recent_show.source_type.as_deref(), Some("webdav"));

        assert_eq!(home.libraries[0].id, 1);
        assert_eq!(home.libraries[0].name, "Movies");
        assert_eq!(home.libraries[0].library_type, "movie");
        assert_eq!(home.libraries[0].created_at, "2026-10-26T10:00:00Z");
        assert_eq!(home.libraries[1].id, 2);
        assert_eq!(home.libraries[1].name, "Series");
        assert_eq!(home.libraries[1].library_type, "series");
        assert_eq!(home.libraries[1].created_at, "2026-10-26T10:01:00Z");
    }

    #[test]
    fn v1_items_fixture_matches_dto() {
        let response: V1ItemsResponse = parse_fixture(V1_ITEMS_FIXTURE);

        assert_eq!(response.total, 1);
        assert_eq!(response.items.len(), 1);

        let item = &response.items[0];
        assert_eq!(item.id, 101);
        assert_eq!(item.library_id, 1);
        assert_eq!(item.item_type, "movie");
        assert_eq!(item.parent_id, None);
        assert_eq!(item.name, "Example Movie");
        assert_eq!(item.original_title.as_deref(), Some("Example Movie"));
        assert_eq!(item.year, Some(2026));
        assert_eq!(item.tmdb_id, Some(12345));
        assert_eq!(item.bgm_id, None);
        assert_eq!(item.overview.as_deref(), Some("A safe example overview."));
        assert_eq!(item.poster_path.as_deref(), Some("poster-example.jpg"));
        assert_eq!(item.backdrop_path.as_deref(), Some("backdrop-example.jpg"));
        assert_eq!(item.still_path, None);
        assert_eq!(item.rating, Some(8.4));
        assert_eq!(item.genres.as_deref(), Some("[\"Drama\"]"));
        assert_eq!(item.season, None);
        assert_eq!(item.episode, None);
        assert_eq!(item.air_date, None);
        assert_eq!(item.added_at, "2026-10-26T10:02:00Z");
        assert_eq!(item.source_type.as_deref(), Some("webdav"));
    }

    #[test]
    fn v1_movie_detail_fixture_matches_dto() {
        let detail: V1ItemDetail = parse_fixture(V1_ITEM_DETAIL_FIXTURE);

        assert_eq!(detail.item.id, 101);
        assert_eq!(detail.item.library_id, 1);
        assert_eq!(detail.item.item_type, "movie");
        assert_eq!(detail.item.parent_id, None);
        assert_eq!(detail.item.name, "Example Movie");
        assert_eq!(detail.item.original_title.as_deref(), Some("Example Movie"));
        assert_eq!(detail.item.year, Some(2026));
        assert_eq!(detail.item.tmdb_id, Some(12345));
        assert_eq!(detail.item.bgm_id, None);
        assert_eq!(
            detail.item.overview.as_deref(),
            Some("A safe example overview.")
        );
        assert_eq!(
            detail.item.poster_path.as_deref(),
            Some("poster-example.jpg")
        );
        assert_eq!(
            detail.item.backdrop_path.as_deref(),
            Some("backdrop-example.jpg")
        );
        assert_eq!(detail.item.still_path, None);
        assert_eq!(detail.item.rating, Some(8.4));
        assert_eq!(detail.item.genres.as_deref(), Some("[\"Drama\"]"));
        assert_eq!(detail.item.season, None);
        assert_eq!(detail.item.episode, None);
        assert_eq!(detail.item.air_date, None);
        assert_eq!(detail.item.added_at, "2026-10-26T10:02:00Z");
        assert_eq!(detail.item.source_type.as_deref(), Some("webdav"));

        let library = detail.library.as_ref().expect("fixture has a library");
        assert_eq!(library.id, 1);
        assert_eq!(library.name, "Movies");
        assert_eq!(library.library_type, "movie");
        assert_eq!(library.created_at, "2026-10-26T10:00:00Z");

        assert!(detail.seasons.is_empty());
        assert!(detail.episodes.is_empty());
        assert!(detail.show.is_none());
        assert_eq!(detail.files.len(), 1);

        let file = &detail.files[0];
        assert_eq!(file.id, 501);
        assert_eq!(file.size, 123_456_789);
        assert_eq!(file.mtime, 1_761_472_920);
        assert_eq!(file.label, "BDRip \u{00b7} HEVC 10bit \u{00b7} 1080p");

        let media = file.media.as_ref().expect("fixture has media metadata");
        assert_eq!(media.container.as_deref(), Some("matroska,webm"));
        assert_eq!(media.duration, Some(7200.0));
        assert_eq!(media.bit_rate, Some(12_000_000));

        let video = media.video.as_ref().expect("fixture has video metadata");
        assert_eq!(video.codec, "hevc");
        assert_eq!(video.tag, None);
        assert_eq!(video.profile, None);
        assert_eq!(video.width, 1920);
        assert_eq!(video.height, 1080);
        assert_eq!(video.frame_rate, Some(23.976));
        assert_eq!(video.dv_profile, None);
        assert_eq!(video.bit_rate, None);

        assert_eq!(media.audio.len(), 1);
        let audio = &media.audio[0];
        assert_eq!(audio.ordinal, 0);
        assert_eq!(audio.index, 1);
        assert_eq!(audio.codec, "aac");
        assert_eq!(audio.lang.as_deref(), Some("jpn"));
        assert_eq!(audio.title, None);
        assert_eq!(audio.channels, Some(2));
        assert!(!audio.selected);

        assert_eq!(file.subtitles.len(), 1);
        let subtitle = &file.subtitles[0];
        assert_eq!(subtitle.id, 701);
        assert_eq!(subtitle.file_id, 501);
        assert_eq!(subtitle.lang.as_deref(), Some("zh"));
        assert_eq!(subtitle.title.as_deref(), Some("Chinese"));
        assert_eq!(subtitle.format.as_deref(), Some("ass"));
        assert!(!subtitle.embedded);
        assert_eq!(subtitle.stream_idx, None);
        assert!(subtitle.convertible);
    }

    #[test]
    fn v1_season_detail_fixture_matches_dto() {
        let detail: V1ItemDetail = parse_fixture(V1_ITEM_DETAIL_SEASON_FIXTURE);

        assert_eq!(detail.item.id, 202);
        assert_eq!(detail.item.library_id, 2);
        assert_eq!(detail.item.item_type, "season");
        assert_eq!(detail.item.parent_id, Some(201));
        assert_eq!(detail.item.name, "Season 1");
        assert_eq!(detail.item.original_title, None);
        assert_eq!(detail.item.year, None);
        assert_eq!(detail.item.tmdb_id, None);
        assert_eq!(detail.item.bgm_id, None);
        assert_eq!(detail.item.overview, None);
        assert_eq!(detail.item.poster_path, None);
        assert_eq!(detail.item.backdrop_path, None);
        assert_eq!(detail.item.still_path, None);
        assert_eq!(detail.item.rating, None);
        assert_eq!(detail.item.genres, None);
        assert_eq!(detail.item.season, Some(1));
        assert_eq!(detail.item.episode, None);
        assert_eq!(detail.item.air_date, None);
        assert_eq!(detail.item.added_at, "2026-10-26T10:03:00Z");
        assert_eq!(detail.item.source_type.as_deref(), Some("webdav"));

        let library = detail.library.as_ref().expect("fixture has a library");
        assert_eq!(library.id, 2);
        assert_eq!(library.name, "Series");
        assert_eq!(library.library_type, "series");
        assert_eq!(library.created_at, "2026-10-26T10:01:00Z");

        assert!(detail.seasons.is_empty());
        assert_eq!(detail.episodes.len(), 1);
        assert!(detail.files.is_empty());

        let show = detail
            .show
            .as_ref()
            .expect("season fixture includes its show");
        assert_eq!(show.id, 201);
        assert_eq!(show.library_id, 2);
        assert_eq!(show.item_type, "show");
        assert_eq!(show.parent_id, None);
        assert_eq!(show.name, "Example Show");
        assert_eq!(show.original_title, None);
        assert_eq!(show.year, Some(2025));
        assert_eq!(show.tmdb_id, None);
        assert_eq!(show.bgm_id, None);
        assert_eq!(show.overview, None);
        assert_eq!(show.poster_path, None);
        assert_eq!(show.backdrop_path, None);
        assert_eq!(show.still_path, None);
        assert_eq!(show.rating, None);
        assert_eq!(show.genres, None);
        assert_eq!(show.season, None);
        assert_eq!(show.episode, None);
        assert_eq!(show.air_date, None);
        assert_eq!(show.added_at, "2026-10-26T10:03:00Z");
        assert_eq!(show.source_type.as_deref(), Some("webdav"));

        let episode = &detail.episodes[0];
        assert_eq!(episode.item.id, 203);
        assert_eq!(episode.item.library_id, 2);
        assert_eq!(episode.item.item_type, "episode");
        assert_eq!(episode.item.parent_id, Some(202));
        assert_eq!(episode.item.name, "Episode 1");
        assert_eq!(episode.item.original_title, None);
        assert_eq!(episode.item.year, None);
        assert_eq!(episode.item.tmdb_id, None);
        assert_eq!(episode.item.bgm_id, None);
        assert_eq!(episode.item.overview, None);
        assert_eq!(episode.item.poster_path, None);
        assert_eq!(episode.item.backdrop_path, None);
        assert_eq!(
            episode.item.still_path.as_deref(),
            Some("still-example.jpg")
        );
        assert_eq!(episode.item.rating, None);
        assert_eq!(episode.item.genres, None);
        assert_eq!(episode.item.season, Some(1));
        assert_eq!(episode.item.episode, Some(1));
        assert_eq!(episode.item.air_date, None);
        assert_eq!(episode.item.added_at, "2026-10-26T10:03:00Z");
        assert_eq!(episode.item.source_type.as_deref(), Some("webdav"));
        assert_eq!(episode.file_id, Some(502));
        assert_eq!(episode.versions.len(), 1);
        assert_eq!(episode.versions[0].id, 502);
        assert_eq!(
            episode.versions[0].label,
            "WebRip \u{00b7} AVC \u{00b7} 1080p"
        );
        assert_eq!(episode.versions[0].size, 987_654_321);
        assert!(episode.versions[0].current);
    }

    #[test]
    fn v1_show_detail_fixture_matches_dto() {
        let detail: V1ItemDetail = parse_fixture(V1_ITEM_DETAIL_SHOW_FIXTURE);

        assert_eq!(detail.item.id, 201);
        assert_eq!(detail.item.library_id, 2);
        assert_eq!(detail.item.item_type, "show");
        assert_eq!(detail.item.parent_id, None);
        assert_eq!(detail.item.name, "Example Show");
        assert_eq!(detail.item.original_title.as_deref(), Some("Example Show"));
        assert_eq!(detail.item.year, Some(2025));
        assert_eq!(detail.item.tmdb_id, None);
        assert_eq!(detail.item.bgm_id, None);
        assert_eq!(
            detail.item.overview.as_deref(),
            Some("A safe show overview.")
        );
        assert_eq!(
            detail.item.poster_path.as_deref(),
            Some("show-poster-example.jpg")
        );
        assert_eq!(
            detail.item.backdrop_path.as_deref(),
            Some("show-backdrop-example.jpg")
        );
        assert_eq!(detail.item.still_path, None);
        assert_eq!(detail.item.rating, Some(7.9));
        assert_eq!(detail.item.genres.as_deref(), Some("[\"Mystery\"]"));
        assert_eq!(detail.item.season, None);
        assert_eq!(detail.item.episode, None);
        assert_eq!(detail.item.air_date, None);
        assert_eq!(detail.item.added_at, "2026-10-26T10:03:00Z");
        assert_eq!(detail.item.source_type.as_deref(), Some("webdav"));

        let library = detail.library.as_ref().expect("fixture has a library");
        assert_eq!(library.id, 2);
        assert_eq!(library.name, "Series");
        assert_eq!(library.library_type, "series");
        assert_eq!(library.created_at, "2026-10-26T10:01:00Z");

        assert_eq!(detail.seasons.len(), 1);
        assert!(detail.episodes.is_empty());
        assert!(detail.show.is_none());
        assert!(detail.files.is_empty());

        let season = &detail.seasons[0];
        assert_eq!(season.item.id, 202);
        assert_eq!(season.item.library_id, 2);
        assert_eq!(season.item.item_type, "season");
        assert_eq!(season.item.parent_id, Some(201));
        assert_eq!(season.item.name, "Season 1");
        assert_eq!(season.item.original_title, None);
        assert_eq!(season.item.year, None);
        assert_eq!(season.item.tmdb_id, None);
        assert_eq!(season.item.bgm_id, None);
        assert_eq!(season.item.overview, None);
        assert_eq!(season.item.poster_path, None);
        assert_eq!(season.item.backdrop_path, None);
        assert_eq!(season.item.still_path, None);
        assert_eq!(season.item.rating, None);
        assert_eq!(season.item.genres, None);
        assert_eq!(season.item.season, Some(1));
        assert_eq!(season.item.episode, None);
        assert_eq!(season.item.air_date, None);
        assert_eq!(season.item.added_at, "2026-10-26T10:03:00Z");
        assert_eq!(season.item.source_type.as_deref(), Some("webdav"));
        assert_eq!(season.episodes.len(), 1);

        let episode = &season.episodes[0];
        assert_eq!(episode.id, 203);
        assert_eq!(episode.library_id, 2);
        assert_eq!(episode.item_type, "episode");
        assert_eq!(episode.parent_id, Some(202));
        assert_eq!(episode.name, "Episode 1");
        assert_eq!(episode.original_title, None);
        assert_eq!(episode.year, None);
        assert_eq!(episode.tmdb_id, None);
        assert_eq!(episode.bgm_id, None);
        assert_eq!(episode.overview, None);
        assert_eq!(episode.poster_path, None);
        assert_eq!(episode.backdrop_path, None);
        assert_eq!(episode.still_path.as_deref(), Some("still-example.jpg"));
        assert_eq!(episode.rating, None);
        assert_eq!(episode.genres, None);
        assert_eq!(episode.season, Some(1));
        assert_eq!(episode.episode, Some(1));
        assert_eq!(episode.air_date, None);
        assert_eq!(episode.added_at, "2026-10-26T10:03:00Z");
        assert_eq!(episode.source_type.as_deref(), Some("webdav"));
    }

    #[test]
    fn v1_progress_fixtures_match_dto() {
        let progress: V1Progress = parse_fixture(V1_PROGRESS_FIXTURE);
        assert_eq!(progress.file_id, 501);
        assert_eq!(progress.item_id, Some(101));
        assert_eq!(progress.position, 900.0);
        assert_eq!(progress.duration, 1440.0);
        assert_eq!(progress.updated_at.as_deref(), Some("2026-10-26T10:05:00Z"));

        let progress_list: Vec<V1Progress> = parse_fixture(V1_PROGRESS_LIST_FIXTURE);
        assert_eq!(progress_list.len(), 1);
        assert_eq!(progress_list[0].file_id, 501);
        assert_eq!(progress_list[0].item_id, Some(101));
        assert_eq!(progress_list[0].position, 900.0);
        assert_eq!(progress_list[0].duration, 1440.0);
        assert_eq!(
            progress_list[0].updated_at.as_deref(),
            Some("2026-10-26T10:05:00Z")
        );

        let write_response: V1ProgressWriteResponse =
            parse_fixture(V1_PROGRESS_WRITE_RESPONSE_FIXTURE);
        assert!(write_response.ok);
    }

    #[test]
    fn closed_v1_roots_reject_unknown_fields() {
        assert_closed_root_rejects_unknown_field::<V1Home>(V1_HOME_FIXTURE);
        assert_closed_root_rejects_unknown_field::<V1ItemsResponse>(V1_ITEMS_FIXTURE);
        assert_closed_root_rejects_unknown_field::<V1Progress>(V1_PROGRESS_FIXTURE);
        assert_closed_root_rejects_unknown_field::<V1ProgressWriteResponse>(
            V1_PROGRESS_WRITE_RESPONSE_FIXTURE,
        );

        let mut items: Value = parse_fixture(V1_ITEMS_FIXTURE);
        items["items"][0]
            .as_object_mut()
            .expect("item fixture must be a JSON object")
            .insert("future_field".to_owned(), Value::Bool(true));
        assert!(
            serde_json::from_value::<V1ItemsResponse>(items).is_err(),
            "new item fields must be reviewed before the Windows DTO accepts them"
        );
    }

    #[test]
    fn playback_create_request_fixture_matches_dto() {
        let request: PlaybackTicketCreateRequest = parse_fixture(PLAYBACK_CREATE_REQUEST_FIXTURE);

        assert_eq!(request.file_id, 123);
        assert_eq!(request.device_id, "dev_example_windows");
        assert_eq!(request.client.platform, "windows");
        assert_eq!(request.client.version, "0.1.0");
        assert_eq!(request.client.engine, "mpv");
        assert_eq!(request.client.containers, ["mp4", "mkv"]);
        assert_eq!(request.client.video_codecs, ["h264", "hevc"]);
        assert_eq!(request.client.audio_codecs, ["aac", "flac"]);
        assert_eq!(request.client.subtitle_codecs, ["text", "ass"]);
        assert!(!request.client.supports_dash_merge);
        assert!(request.client.supports_range);
        assert!(request.client.supports_headers);
        assert_eq!(
            request.preferred_transports,
            [
                PlaybackTransportKind::DirectHttp,
                PlaybackTransportKind::ServerProxy,
                PlaybackTransportKind::ServerHls,
            ]
        );
    }

    #[test]
    fn playback_status_fixtures_match_dto() {
        let probing: PlaybackTicket = parse_fixture(PLAYBACK_PROBING_FIXTURE);
        assert_eq!(probing.ticket_id, "pt_example_probing");
        assert_eq!(probing.state, PlaybackTicketState::Probing);
        assert_eq!(probing.contract_version, 1);
        assert!(probing.media.is_none());
        assert!(probing.remaining_transports.is_empty());
        assert!(probing.message.is_none());
        assert!(probing.failure_code.is_none());

        let ready: PlaybackTicket = parse_fixture(PLAYBACK_READY_FIXTURE);
        assert_eq!(ready.state, PlaybackTicketState::Ready);
        assert_eq!(
            ready.remaining_transports,
            [
                PlaybackTransportKind::DirectHttp,
                PlaybackTransportKind::ServerProxy,
                PlaybackTransportKind::ServerHls,
            ]
        );
        let media = ready.media.as_ref().expect("ready media");
        assert_eq!(media.container, "mp4");
        assert_eq!(media.duration, 1440.0);
        assert_eq!(media.video.codec, "h264");
        assert_eq!(media.video.width, Some(1920));
        assert_eq!(media.video.height, Some(1080));
        assert_eq!(media.video.bit_depth, Some(8));
        assert_eq!(media.video.hdr, None);
        assert_eq!(media.audio.len(), 1);
        assert_eq!(media.audio[0].codec, "aac");
        assert_eq!(media.audio[0].channels, 2);
        assert_eq!(media.audio[0].language.as_deref(), Some("jpn"));

        let consuming: PlaybackTicket = parse_fixture(PLAYBACK_CONSUMING_STATUS_FIXTURE);
        assert_eq!(consuming.state, PlaybackTicketState::Consuming);
        assert_eq!(
            consuming.remaining_transports,
            [PlaybackTransportKind::ServerHls]
        );
        assert_eq!(
            consuming.media.as_ref().map(|media| media.duration),
            Some(1440.0)
        );

        let exhausted: PlaybackTicket = parse_fixture(PLAYBACK_EXHAUSTED_FIXTURE);
        assert_eq!(exhausted.state, PlaybackTicketState::Exhausted);
        assert!(exhausted.remaining_transports.is_empty());
        assert_eq!(
            exhausted.message.as_deref(),
            Some("No untried playback transport remains.")
        );

        let expired: PlaybackTicket = parse_fixture(PLAYBACK_EXPIRED_FIXTURE);
        assert_eq!(expired.state, PlaybackTicketState::Expired);
        assert!(expired.media.is_none());
        assert_eq!(
            expired.message.as_deref(),
            Some("This playback ticket has expired.")
        );

        let revoked: PlaybackTicket = parse_fixture(PLAYBACK_REVOKED_FIXTURE);
        assert_eq!(revoked.state, PlaybackTicketState::Revoked);
        assert_eq!(
            revoked.message.as_deref(),
            Some("This playback ticket is no longer authorized.")
        );

        let unsupported: PlaybackTicket = parse_fixture(PLAYBACK_UNSUPPORTED_FIXTURE);
        assert_eq!(unsupported.state, PlaybackTicketState::Unsupported);
        assert_eq!(
            unsupported.failure_code,
            Some(PlaybackFailureCode::UnsupportedMedia)
        );

        let failed: PlaybackTicket = parse_fixture(PLAYBACK_FAILED_FIXTURE);
        assert_eq!(failed.state, PlaybackTicketState::Failed);
        assert_eq!(
            failed.failure_code,
            Some(PlaybackFailureCode::SourceUnavailable)
        );
    }

    #[test]
    fn playback_issuance_fixtures_match_all_transport_variants() {
        let direct_http: PlaybackTicketIssuance = parse_fixture(PLAYBACK_DIRECT_HTTP_FIXTURE);
        assert_eq!(direct_http.state, PlaybackTicketState::Consuming);
        let transport = direct_http.transport.expect("direct-http transport");
        assert_eq!(transport.kind(), PlaybackTransportKind::DirectHttp);
        assert_eq!(transport.streams().len(), 1);
        assert_eq!(transport.streams()[0].role, PlaybackStreamRole::Muxed);
        assert_eq!(
            transport.streams()[0].url,
            "https://source.example/library/example.mp4"
        );
        assert_eq!(transport.streams()[0].mime, "video/mp4");
        assert_eq!(
            transport.streams()[0].headers.referer.as_deref(),
            Some("https://player.example/watch/example")
        );
        assert_eq!(
            transport.streams()[0].headers.origin.as_deref(),
            Some("https://player.example")
        );
        assert_eq!(
            transport.streams()[0].headers.user_agent.as_deref(),
            Some("DoriyaMedia/0.1")
        );
        assert_eq!(
            transport.streams()[0].headers.accept.as_deref(),
            Some("*/*")
        );
        assert_eq!(transport.streams()[0].headers.accept_language, None);
        assert!(transport.streams()[0].range);
        assert_eq!(transport.subtitles().len(), 2);
        assert_eq!(transport.subtitles()[0].format, PlaybackSubtitleFormat::Vtt);
        assert!(transport.subtitles()[0].default);
        assert_eq!(transport.subtitles()[1].format, PlaybackSubtitleFormat::Pgs);
        assert_eq!(transport.subtitles()[1].url, None);

        let server_proxy: PlaybackTicketIssuance = parse_fixture(PLAYBACK_SERVER_PROXY_FIXTURE);
        let transport = server_proxy.transport.expect("server-proxy transport");
        assert_eq!(transport.kind(), PlaybackTransportKind::ServerProxy);
        assert!(matches!(
            transport,
            PlaybackTransport::ServerProxy {
                ref media_session,
                ..
            } if media_session.idle_expires_at == "2026-10-26T12:20:00Z"
        ));
        assert!(transport.streams()[0].headers.referer.is_none());

        let server_hls: PlaybackTicketIssuance = parse_fixture(PLAYBACK_SERVER_HLS_FIXTURE);
        let transport = server_hls.transport.expect("server-hls transport");
        assert_eq!(transport.kind(), PlaybackTransportKind::ServerHls);
        assert_eq!(transport.streams()[0].mime, "application/vnd.apple.mpegurl");
        assert_eq!(transport.subtitles().len(), 2);
        assert!(transport
            .subtitles()
            .iter()
            .all(|subtitle| subtitle.format == PlaybackSubtitleFormat::Vtt));

        let direct_dash: PlaybackTicketIssuance = parse_fixture(PLAYBACK_DIRECT_DASH_FIXTURE);
        let transport = direct_dash.transport.expect("direct-dash transport");
        assert_eq!(transport.kind(), PlaybackTransportKind::DirectDash);
        assert_eq!(transport.streams().len(), 2);
        assert_eq!(transport.streams()[0].role, PlaybackStreamRole::Video);
        assert_eq!(transport.streams()[1].role, PlaybackStreamRole::Audio);
        assert!(!transport.streams()[0].range);
        assert!(transport.subtitles().is_empty());
    }

    #[test]
    fn playback_nested_fixtures_match_dto() {
        let media_session: PlaybackMediaSession = parse_fixture(PLAYBACK_MEDIA_SESSION_FIXTURE);
        assert_eq!(media_session.idle_expires_at, "2026-10-26T12:20:00Z");
        assert_eq!(media_session.absolute_expires_at, "2026-10-26T18:05:00Z");

        let vtt: PlaybackSubtitle = parse_fixture(PLAYBACK_SUBTITLE_VTT_FIXTURE);
        assert_eq!(vtt.id, "sub_42");
        assert_eq!(vtt.language, "zh-CN");
        assert_eq!(vtt.label, "\u{7b80}\u{4f53}\u{4e2d}\u{6587}");
        assert_eq!(vtt.format, PlaybackSubtitleFormat::Vtt);
        assert!(vtt.url.is_some());
        assert!(vtt.default);
        assert!(!vtt.forced);

        let pgs: PlaybackSubtitle = parse_fixture(PLAYBACK_SUBTITLE_PGS_FIXTURE);
        assert_eq!(pgs.id, "sub_43");
        assert_eq!(pgs.format, PlaybackSubtitleFormat::Pgs);
        assert_eq!(pgs.url, None);
    }

    #[test]
    fn playback_closed_roots_and_transports_reject_unknown_fields() {
        assert_closed_root_rejects_unknown_field::<PlaybackTicket>(PLAYBACK_PROBING_FIXTURE);
        assert_closed_root_rejects_unknown_field::<PlaybackTicket>(PLAYBACK_READY_FIXTURE);
        assert_closed_root_rejects_unknown_field::<PlaybackTicketIssuance>(
            PLAYBACK_DIRECT_HTTP_FIXTURE,
        );

        let mut request: Value = parse_fixture(PLAYBACK_CREATE_REQUEST_FIXTURE);
        request
            .as_object_mut()
            .expect("create request object")
            .insert("source_url".to_owned(), Value::Bool(true));
        assert!(serde_json::from_value::<PlaybackTicketCreateRequest>(request).is_err());

        let mut issuance: Value = parse_fixture(PLAYBACK_SERVER_PROXY_FIXTURE);
        issuance["transport"]
            .as_object_mut()
            .expect("transport object")
            .insert("force".to_owned(), Value::Bool(true));
        assert!(serde_json::from_value::<PlaybackTicketIssuance>(issuance).is_err());

        let mut media: Value = parse_fixture(PLAYBACK_READY_FIXTURE);
        media["media"]
            .as_object_mut()
            .expect("media object")
            .insert("source_path".to_owned(), Value::Bool(true));
        assert!(serde_json::from_value::<PlaybackTicket>(media).is_err());
    }
}
