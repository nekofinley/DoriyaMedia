use std::time::Duration;

use reqwest::header::{ACCEPT, AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE};
use reqwest::{Method, Response, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use url::Url;
use zeroize::Zeroizing;

use crate::error::{ClientError, ClientResult};
use crate::models::{
    DeviceAuthorizationStart, DeviceListResponse, DeviceRevocationResponse, DeviceTokenPending,
    MeResponse, MetaResponse, PlaybackTicket, PlaybackTicketCreateRequest, PlaybackTicketIssuance,
    PlaybackTicketState, PlaybackTransportKind, TokenPairResponse, V1Home, V1ItemDetail,
    V1ItemsResponse, V1Library, V1Progress, V1ProgressWriteResponse,
};
use crate::secret::SecretString;
use crate::url_policy::ServerEndpoint;

const AUTH_RESPONSE_LIMIT: usize = 64 * 1024;
const DATA_RESPONSE_LIMIT: usize = 4 * 1024 * 1024;
// The metadata cache accepts source images up to 20 MiB, so the native reader
// must not reject a server-cached image that the server itself considers valid.
const ARTWORK_RESPONSE_LIMIT: usize = 20 * 1024 * 1024;
const REMOTE_TIMEOUT: Duration = Duration::from_secs(20);
const CAPABILITY_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

pub struct Artwork {
    pub content_type: &'static str,
    pub bytes: Vec<u8>,
}

#[allow(dead_code)]
pub struct PlaybackSubtitleBody {
    pub bytes: Vec<u8>,
}

#[allow(dead_code)]
pub struct PlaybackTransportBody {
    pub content_type: String,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Copy)]
enum PlaybackCapabilityKind {
    Subtitle,
}

#[allow(dead_code)]
#[derive(Clone)]
pub enum PlaybackTicketResponse {
    Status {
        ticket: Box<PlaybackTicket>,
        retry_after_seconds: Option<u64>,
    },
    Issuance(Box<PlaybackTicketIssuance>),
}

#[allow(dead_code)]
impl PlaybackTicketResponse {
    pub fn retry_after_seconds(&self) -> Option<u64> {
        match self {
            Self::Status {
                retry_after_seconds,
                ..
            } => *retry_after_seconds,
            Self::Issuance(_) => None,
        }
    }

    pub fn state(&self) -> &PlaybackTicketState {
        match self {
            Self::Status { ticket, .. } => &ticket.state,
            Self::Issuance(issuance) => &issuance.state,
        }
    }

    pub fn transport(&self) -> Option<&crate::models::PlaybackTransport> {
        match self {
            Self::Status { .. } => None,
            Self::Issuance(issuance) => issuance.transport.as_ref(),
        }
    }
}

#[derive(Clone)]
pub enum DeviceTokenResult {
    Pending(DeviceTokenPending),
    Pair(Box<TokenPairResponse>),
}

#[derive(Clone, Debug, Default)]
pub struct ItemsQuery {
    pub library_id: i64,
    pub item_type: Option<String>,
    pub search: Option<String>,
    pub sort: Option<String>,
    pub roots: Option<bool>,
    pub offset: Option<u32>,
    pub limit: Option<u32>,
}

impl ItemsQuery {
    pub fn validate(&self) -> ClientResult<()> {
        if self.library_id <= 0 {
            return Err(ClientError::invalid_request("library_id must be positive."));
        }
        if let Some(item_type) = &self.item_type {
            if !matches!(item_type.as_str(), "movie" | "show" | "season" | "episode") {
                return Err(ClientError::invalid_request("Invalid item type."));
            }
        }
        if let Some(search) = &self.search {
            if search.chars().count() > 200 {
                return Err(ClientError::invalid_request("Search text is too long."));
            }
        }
        if let Some(sort) = &self.sort {
            if !matches!(sort.as_str(), "added" | "name" | "year" | "rating") {
                return Err(ClientError::invalid_request("Invalid item sort."));
            }
        }
        if self.limit.is_some_and(|limit| limit == 0 || limit > 500) {
            return Err(ClientError::invalid_request("Invalid item limit."));
        }
        Ok(())
    }
}

#[derive(Clone)]
pub struct ApiClient {
    endpoint: ServerEndpoint,
    client: reqwest::Client,
}

#[async_trait::async_trait]
pub trait RefreshTransport: Send + Sync {
    async fn refresh(&self, refresh_token: &SecretString) -> ClientResult<TokenPairResponse>;
}

impl ApiClient {
    pub fn new(endpoint: ServerEndpoint) -> ClientResult<Self> {
        let client = reqwest::Client::builder()
            // No cookie jar and no redirect following: device Bearer credentials
            // must never be forwarded to a redirect target.
            .redirect(reqwest::redirect::Policy::none())
            .timeout(REMOTE_TIMEOUT)
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(|_| {
                ClientError::new(
                    "http_client_unavailable",
                    "The Windows client could not initialize its network client.",
                )
            })?;
        Ok(Self { endpoint, client })
    }

    pub fn endpoint(&self) -> &ServerEndpoint {
        &self.endpoint
    }

    pub async fn meta(&self) -> ClientResult<MetaResponse> {
        let response = self
            .request(Method::GET, "/api/v1/meta", None, None, AUTH_RESPONSE_LIMIT)
            .await?;
        parse_json(response, AUTH_RESPONSE_LIMIT).await
    }

    pub async fn device_authorization_start(
        &self,
        device_name: &str,
        client_version: &str,
        code_challenge: &str,
    ) -> ClientResult<DeviceAuthorizationStart> {
        let body = DeviceAuthorizationRequest {
            device_name: device_name.to_owned(),
            platform: "windows".to_owned(),
            client_version: client_version.to_owned(),
            code_challenge: code_challenge.to_owned(),
            code_challenge_method: crate::pkce::CODE_CHALLENGE_METHOD.to_owned(),
        };
        let response = self
            .json_request(
                Method::POST,
                "/api/v1/auth/device/authorizations",
                &body,
                None,
                AUTH_RESPONSE_LIMIT,
            )
            .await?;
        let start: DeviceAuthorizationStart = parse_json(response, AUTH_RESPONSE_LIMIT).await?;
        if start.authorization_id.is_empty()
            || start.user_code.is_empty()
            || start.device_code.is_empty()
            || start.expires_in == 0
            || start.interval == 0
        {
            return Err(protocol_error());
        }
        Ok(start)
    }

    pub async fn device_token(
        &self,
        device_code: &SecretString,
        code_verifier: &SecretString,
    ) -> ClientResult<DeviceTokenResult> {
        let body = DeviceTokenRequest {
            device_code: device_code.clone(),
            code_verifier: code_verifier.clone(),
        };
        let response = self
            .json_request(
                Method::POST,
                "/api/v1/auth/device/token",
                &body,
                None,
                AUTH_RESPONSE_LIMIT,
            )
            .await?;
        match response.status() {
            StatusCode::ACCEPTED => Ok(DeviceTokenResult::Pending(
                parse_json(response, AUTH_RESPONSE_LIMIT).await?,
            )),
            StatusCode::OK => {
                let pair: TokenPairResponse = parse_json(response, AUTH_RESPONSE_LIMIT).await?;
                pair.validate()?;
                Ok(DeviceTokenResult::Pair(Box::new(pair)))
            }
            _ => Err(map_status_error(response.status())),
        }
    }

    pub async fn refresh(&self, refresh_token: &SecretString) -> ClientResult<TokenPairResponse> {
        let body = RefreshRequest {
            refresh_token: refresh_token.clone(),
        };
        let response = self
            .json_request(
                Method::POST,
                "/api/v1/auth/refresh",
                &body,
                None,
                AUTH_RESPONSE_LIMIT,
            )
            .await?;
        if response.status() != StatusCode::OK {
            return Err(map_status_error(response.status()));
        }
        let pair: TokenPairResponse = parse_json(response, AUTH_RESPONSE_LIMIT).await?;
        pair.validate()?;
        Ok(pair)
    }

    pub async fn me(&self, access_token: &str) -> ClientResult<MeResponse> {
        let response = self
            .request(
                Method::GET,
                "/api/v1/me",
                None,
                Some(access_token),
                AUTH_RESPONSE_LIMIT,
            )
            .await?;
        parse_json(response, AUTH_RESPONSE_LIMIT).await
    }

    pub async fn devices(&self, access_token: &str) -> ClientResult<DeviceListResponse> {
        let response = self
            .request(
                Method::GET,
                "/api/v1/devices",
                None,
                Some(access_token),
                DATA_RESPONSE_LIMIT,
            )
            .await?;
        parse_json(response, DATA_RESPONSE_LIMIT).await
    }

    pub async fn revoke_device(
        &self,
        access_token: &str,
        device_id: &str,
    ) -> ClientResult<DeviceRevocationResponse> {
        if !valid_device_id(device_id) {
            return Err(ClientError::invalid_request("Invalid device identifier."));
        }
        let path = format!("/api/v1/devices/{device_id}");
        let response = self
            .request(
                Method::DELETE,
                &path,
                None,
                Some(access_token),
                AUTH_RESPONSE_LIMIT,
            )
            .await?;
        parse_json(response, AUTH_RESPONSE_LIMIT).await
    }

    pub async fn logout(&self, access_token: &str) -> ClientResult<()> {
        let response = self
            .request(
                Method::POST,
                "/api/v1/auth/logout",
                None,
                Some(access_token),
                AUTH_RESPONSE_LIMIT,
            )
            .await?;
        if response.status() == StatusCode::NO_CONTENT {
            Ok(())
        } else {
            Err(map_status_error(response.status()))
        }
    }

    pub async fn libraries(&self, access_token: &str) -> ClientResult<Vec<V1Library>> {
        let response = self
            .request(
                Method::GET,
                "/api/v1/libraries",
                None,
                Some(access_token),
                DATA_RESPONSE_LIMIT,
            )
            .await?;
        parse_json(response, DATA_RESPONSE_LIMIT).await
    }

    pub async fn home(&self, access_token: &str) -> ClientResult<V1Home> {
        let response = self
            .request(
                Method::GET,
                "/api/v1/home",
                None,
                Some(access_token),
                DATA_RESPONSE_LIMIT,
            )
            .await?;
        parse_json(response, DATA_RESPONSE_LIMIT).await
    }

    pub async fn items(
        &self,
        access_token: &str,
        query: &ItemsQuery,
    ) -> ClientResult<V1ItemsResponse> {
        query.validate()?;
        let mut url = self.endpoint.url("/api/v1/items")?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("library_id", &query.library_id.to_string());
            if let Some(item_type) = query.item_type.as_deref().filter(|value| !value.is_empty()) {
                pairs.append_pair("type", item_type);
            }
            if let Some(search) = query.search.as_deref().filter(|value| !value.is_empty()) {
                pairs.append_pair("search", search);
            }
            if let Some(sort) = query
                .sort
                .as_deref()
                .filter(|value| !value.is_empty() && *value != "added")
            {
                pairs.append_pair("sort", sort);
            }
            if let Some(roots) = query.roots {
                pairs.append_pair("roots", if roots { "true" } else { "false" });
            }
            if let Some(offset) = query.offset.filter(|value| *value > 0) {
                pairs.append_pair("offset", &offset.to_string());
            }
            if let Some(limit) = query.limit {
                pairs.append_pair("limit", &limit.to_string());
            }
        }
        let response = self
            .request_url(
                Method::GET,
                url,
                None,
                Some(access_token),
                DATA_RESPONSE_LIMIT,
            )
            .await?;
        parse_json(response, DATA_RESPONSE_LIMIT).await
    }

    pub async fn item(&self, access_token: &str, item_id: i64) -> ClientResult<V1ItemDetail> {
        if item_id <= 0 {
            return Err(ClientError::invalid_request("item_id must be positive."));
        }
        let path = format!("/api/v1/items/{item_id}");
        let response = self
            .request(
                Method::GET,
                &path,
                None,
                Some(access_token),
                DATA_RESPONSE_LIMIT,
            )
            .await?;
        parse_json(response, DATA_RESPONSE_LIMIT).await
    }

    pub async fn artwork(
        &self,
        access_token: &str,
        item_id: i64,
        kind: &str,
    ) -> ClientResult<Artwork> {
        let path = artwork_path(item_id, kind)?;
        let url = self.endpoint.url(&path)?;
        let response = self
            .request_url_with_accept(
                Method::GET,
                url,
                None,
                Some(access_token),
                ARTWORK_RESPONSE_LIMIT,
                "image/png,image/jpeg,image/webp,image/gif,image/avif",
            )
            .await?;
        artwork_from_response(response).await
    }

    pub async fn progress_for_file(
        &self,
        access_token: &str,
        file_id: i64,
    ) -> ClientResult<V1Progress> {
        if file_id <= 0 {
            return Err(ClientError::invalid_request("file_id must be positive."));
        }
        let mut url = self.endpoint.url("/api/v1/progress")?;
        url.query_pairs_mut()
            .append_pair("file_id", &file_id.to_string());
        let response = self
            .request_url(
                Method::GET,
                url,
                None,
                Some(access_token),
                DATA_RESPONSE_LIMIT,
            )
            .await?;
        parse_json(response, DATA_RESPONSE_LIMIT).await
    }

    pub async fn progress_list(&self, access_token: &str) -> ClientResult<Vec<V1Progress>> {
        let response = self
            .request(
                Method::GET,
                "/api/v1/progress",
                None,
                Some(access_token),
                DATA_RESPONSE_LIMIT,
            )
            .await?;
        parse_json(response, DATA_RESPONSE_LIMIT).await
    }

    pub async fn save_progress(
        &self,
        access_token: &str,
        file_id: i64,
        position: f64,
        duration: f64,
    ) -> ClientResult<V1ProgressWriteResponse> {
        if file_id <= 0
            || !position.is_finite()
            || !duration.is_finite()
            || duration <= 0.0
            || position < 0.0
            || position > duration
        {
            return Err(ClientError::invalid_request(
                "Playback progress is outside the valid range.",
            ));
        }
        let path = format!("/api/v1/progress/{file_id}");
        let body = ProgressRequest { position, duration };
        let response = self
            .json_request(
                Method::PUT,
                &path,
                &body,
                Some(access_token),
                AUTH_RESPONSE_LIMIT,
            )
            .await?;
        parse_json(response, AUTH_RESPONSE_LIMIT).await
    }

    #[allow(dead_code)]
    pub async fn create_playback_ticket(
        &self,
        access_token: &str,
        file_id: i64,
        device_id: &str,
        client: &crate::models::PlaybackClientCapabilities,
        preferred_transports: &[PlaybackTransportKind],
    ) -> ClientResult<PlaybackTicketResponse> {
        let body = PlaybackTicketCreateRequest {
            file_id,
            device_id: device_id.to_owned(),
            client: client.clone(),
            preferred_transports: preferred_transports.to_vec(),
        };
        validate_playback_create_request(&body)?;
        let response = self
            .json_request(
                Method::POST,
                "/api/v1/playback/tickets",
                &body,
                Some(access_token),
                DATA_RESPONSE_LIMIT,
            )
            .await?;
        match response.status() {
            StatusCode::CREATED => {
                let location = playback_location_ticket_id(response.headers())?;
                let issuance = parse_playback_issuance(response, DATA_RESPONSE_LIMIT).await?;
                if location != issuance.ticket_id {
                    return Err(protocol_error());
                }
                Ok(PlaybackTicketResponse::Issuance(Box::new(issuance)))
            }
            StatusCode::ACCEPTED => {
                let retry_after_seconds = response
                    .headers()
                    .get(reqwest::header::RETRY_AFTER)
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.parse::<u64>().ok())
                    .filter(|value| (1..=30).contains(value));
                let location = playback_location_ticket_id(response.headers())?;
                let ticket = parse_playback_status(response, DATA_RESPONSE_LIMIT).await?;
                if ticket.state != PlaybackTicketState::Probing || ticket.ticket_id != location {
                    return Err(protocol_error());
                }
                Ok(PlaybackTicketResponse::Status {
                    ticket: Box::new(ticket),
                    retry_after_seconds,
                })
            }
            status => Err(map_status_error(status)),
        }
    }

    #[allow(dead_code)]
    pub async fn playback_ticket(
        &self,
        access_token: &str,
        ticket_id: &str,
    ) -> ClientResult<PlaybackTicket> {
        let path = playback_ticket_path(ticket_id)?;
        let response = self
            .request(
                Method::GET,
                &path,
                None,
                Some(access_token),
                DATA_RESPONSE_LIMIT,
            )
            .await?;
        parse_playback_status(response, DATA_RESPONSE_LIMIT).await
    }

    #[allow(dead_code)]
    pub async fn playback_subtitle(
        &self,
        subtitle_url: &str,
    ) -> ClientResult<PlaybackSubtitleBody> {
        let url = validate_capability_url(subtitle_url, PlaybackCapabilityKind::Subtitle)?;
        let response = self
            .request_url_with_accept(
                Method::GET,
                url,
                None,
                None,
                DATA_RESPONSE_LIMIT,
                "text/vtt",
            )
            .await?;
        playback_subtitle_from_response(response, DATA_RESPONSE_LIMIT).await
    }

    #[allow(dead_code)]
    pub async fn playback_transport_body(
        &self,
        stream_url: &str,
    ) -> ClientResult<PlaybackTransportBody> {
        let url = validate_transport_url(stream_url)?;
        self.issue_playback_transport(url).await.map(|body| *body)
    }

    pub async fn probe_playback_capability(
        &self,
        transport: PlaybackTransportKind,
        stream_url: &str,
    ) -> crate::player::controller::CapabilityProbeResult {
        use crate::player::controller::CapabilityProbeResult;

        let Some((method, expected_suffix)) = capability_probe_target(&transport) else {
            return CapabilityProbeResult::Fail;
        };
        let Ok(url) = validate_capability_probe_url(stream_url, expected_suffix) else {
            return CapabilityProbeResult::Fail;
        };
        let response = match tokio::time::timeout(
            CAPABILITY_PROBE_TIMEOUT,
            self.client
                .request(method, url)
                .header(CACHE_CONTROL, "no-store")
                .send(),
        )
        .await
        {
            Ok(Ok(response)) => response,
            _ => return CapabilityProbeResult::Fail,
        };

        capability_probe_result(response.status())
    }

    #[allow(dead_code)]
    pub async fn refresh_playback_ticket(
        &self,
        access_token: &str,
        ticket_id: &str,
    ) -> ClientResult<PlaybackTicketResponse> {
        let path = playback_ticket_path(ticket_id)?;
        let path = format!("{path}/refresh");
        let url = self.endpoint.url(&path)?;
        let response = self
            .request_url(
                Method::POST,
                url,
                None,
                Some(access_token),
                DATA_RESPONSE_LIMIT,
            )
            .await?;
        let status = response.status();
        match status {
            StatusCode::OK | StatusCode::CREATED => Ok(PlaybackTicketResponse::Issuance(Box::new(
                parse_playback_issuance(response, DATA_RESPONSE_LIMIT).await?,
            ))),
            StatusCode::ACCEPTED => {
                let retry_after_seconds = response
                    .headers()
                    .get(reqwest::header::RETRY_AFTER)
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.parse::<u64>().ok())
                    .filter(|value| (1..=30).contains(value));
                let ticket = parse_playback_status(response, DATA_RESPONSE_LIMIT).await?;
                Ok(PlaybackTicketResponse::Status {
                    ticket: Box::new(ticket),
                    retry_after_seconds,
                })
            }
            _ => Err(map_status_error_with_response(response, DATA_RESPONSE_LIMIT).await),
        }
    }

    async fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<Vec<u8>>,
        access_token: Option<&str>,
        limit: usize,
    ) -> ClientResult<Response> {
        let url = self.endpoint.url(path)?;
        self.request_url(method, url, body, access_token, limit)
            .await
    }

    async fn request_url(
        &self,
        method: Method,
        url: url::Url,
        body: Option<Vec<u8>>,
        access_token: Option<&str>,
        limit: usize,
    ) -> ClientResult<Response> {
        self.request_url_with_accept(method, url, body, access_token, limit, "application/json")
            .await
    }

    async fn issue_playback_transport(&self, url: Url) -> ClientResult<Box<PlaybackTransportBody>> {
        let response = self
            .request_url_with_accept(Method::GET, url, None, None, DATA_RESPONSE_LIMIT, "*/*")
            .await?;
        if response.status() != StatusCode::OK {
            return Err(map_status_error(response.status()));
        }
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if response
            .content_length()
            .is_some_and(|length| length > DATA_RESPONSE_LIMIT as u64)
        {
            return Err(protocol_error());
        }
        let bytes = response_bytes(response, DATA_RESPONSE_LIMIT).await?;
        Ok(Box::new(PlaybackTransportBody {
            content_type,
            bytes,
        }))
    }

    async fn request_url_with_accept(
        &self,
        method: Method,
        url: url::Url,
        body: Option<Vec<u8>>,
        access_token: Option<&str>,
        limit: usize,
        accept: &'static str,
    ) -> ClientResult<Response> {
        let mut request = self
            .client
            .request(method, url)
            .header(ACCEPT, accept)
            .header(CACHE_CONTROL, "no-store");
        if let Some(token) = access_token {
            request = request.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(body) = body {
            request = request.header(CONTENT_TYPE, "application/json").body(body);
        }
        let response = request.send().await.map_err(map_network_error)?;
        if response.status() == StatusCode::OK
            || response.status() == StatusCode::CREATED
            || response.status() == StatusCode::ACCEPTED
            || response.status() == StatusCode::NO_CONTENT
        {
            if response
                .content_length()
                .is_some_and(|length| length as usize > limit)
            {
                return Err(protocol_error());
            }
            return Ok(response);
        }
        Err(map_status_error_with_response(response, limit).await)
    }

    async fn json_request<T: Serialize>(
        &self,
        method: Method,
        path: &str,
        body: &T,
        access_token: Option<&str>,
        limit: usize,
    ) -> ClientResult<Response> {
        let body = Zeroizing::new(serde_json::to_vec(body).map_err(|_| protocol_error())?);
        self.request(method, path, Some(body.to_vec()), access_token, limit)
            .await
    }
}

#[async_trait::async_trait]
impl RefreshTransport for ApiClient {
    async fn refresh(&self, refresh_token: &SecretString) -> ClientResult<TokenPairResponse> {
        ApiClient::refresh(self, refresh_token).await
    }
}

async fn parse_json<T: DeserializeOwned>(response: Response, limit: usize) -> ClientResult<T> {
    if response.status() == StatusCode::NO_CONTENT {
        return Err(protocol_error());
    }
    let bytes = response_bytes(response, limit).await?;
    serde_json::from_slice(&bytes).map_err(|_| protocol_error())
}

#[allow(dead_code)]
async fn parse_playback_status(response: Response, limit: usize) -> ClientResult<PlaybackTicket> {
    let status = response.status();
    if status != StatusCode::OK && status != StatusCode::ACCEPTED {
        return Err(map_status_error(status));
    }
    let ticket: PlaybackTicket = parse_json(response, limit).await?;
    validate_playback_ticket(&ticket)?;
    Ok(ticket)
}

#[allow(dead_code)]
async fn parse_playback_issuance(
    response: Response,
    limit: usize,
) -> ClientResult<PlaybackTicketIssuance> {
    let status = response.status();
    if status != StatusCode::OK && status != StatusCode::CREATED {
        return Err(map_status_error(status));
    }
    let issuance: PlaybackTicketIssuance = parse_json(response, limit).await?;
    validate_playback_issuance(&issuance)?;
    Ok(issuance)
}

async fn playback_subtitle_from_response(
    response: Response,
    limit: usize,
) -> ClientResult<PlaybackSubtitleBody> {
    if response.status() != StatusCode::OK {
        return Err(map_status_error(response.status()));
    }
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if content_type != "text/vtt" {
        return Err(protocol_error());
    }
    let bytes = response_bytes(response, limit).await?;
    if !bytes.starts_with(b"WEBVTT")
        || bytes
            .get(6)
            .is_some_and(|byte| !matches!(byte, b'\n' | b'\r' | b' ' | b'\t'))
    {
        return Err(protocol_error());
    }
    Ok(PlaybackSubtitleBody { bytes })
}

#[allow(dead_code)]
fn validate_playback_create_request(request: &PlaybackTicketCreateRequest) -> ClientResult<()> {
    if request.file_id <= 0
        || !valid_device_id(&request.device_id)
        || request.client.platform != "windows"
        || !valid_playback_token(&request.client.version, 64, true)
        || !matches!(request.client.engine.as_str(), "mpv" | "libmpv" | "media3")
        || request.client.containers.is_empty()
        || request.client.containers.len() > 32
        || !unique_playback_tokens(&request.client.containers, 32, true)
        || request.client.video_codecs.len() > 32
        || !unique_playback_tokens(&request.client.video_codecs, 64, false)
        || request.client.audio_codecs.len() > 32
        || !unique_playback_tokens(&request.client.audio_codecs, 64, false)
        || request.client.subtitle_codecs.len() > 32
        || !request
            .client
            .subtitle_codecs
            .iter()
            .all(|codec| matches!(codec.as_str(), "text" | "ass" | "pgs"))
        || !unique_strings(&request.client.subtitle_codecs)
        || request.preferred_transports.is_empty()
        || request.preferred_transports.len() > 4
        || !unique_transports(&request.preferred_transports)
        || (request
            .preferred_transports
            .contains(&PlaybackTransportKind::DirectDash)
            && !request.client.supports_dash_merge)
    {
        return Err(ClientError::invalid_request(
            "The playback ticket request is invalid.",
        ));
    }
    Ok(())
}

#[allow(dead_code)]
fn validate_playback_ticket(ticket: &PlaybackTicket) -> ClientResult<()> {
    if !valid_playback_ticket_id(&ticket.ticket_id)
        || ticket.contract_version != 1
        || ticket.expires_at.is_empty()
        || ticket.remaining_transports.len() > 4
        || !unique_transports(&ticket.remaining_transports)
        || (ticket.state == PlaybackTicketState::Ready
            && (ticket.media.is_none() || ticket.remaining_transports.is_empty()))
        || (matches!(
            ticket.state,
            PlaybackTicketState::Probing | PlaybackTicketState::Expired
        ) && ticket.media.is_some())
        || (matches!(
            ticket.state,
            PlaybackTicketState::Unsupported
                | PlaybackTicketState::Failed
                | PlaybackTicketState::Expired
                | PlaybackTicketState::Revoked
                | PlaybackTicketState::Exhausted
        ) && ticket.message.is_none())
        || (matches!(
            ticket.state,
            PlaybackTicketState::Unsupported | PlaybackTicketState::Failed
        ) && ticket.failure_code.is_none())
    {
        return Err(protocol_error());
    }
    Ok(())
}

#[allow(dead_code)]
fn validate_playback_issuance(issuance: &PlaybackTicketIssuance) -> ClientResult<()> {
    let ticket = PlaybackTicket {
        ticket_id: issuance.ticket_id.clone(),
        state: issuance.state.clone(),
        contract_version: issuance.contract_version,
        expires_at: issuance.expires_at.clone(),
        media: issuance.media.clone(),
        remaining_transports: issuance.remaining_transports.clone(),
        message: issuance.message.clone(),
        failure_code: issuance.failure_code.clone(),
    };
    validate_playback_ticket(&ticket)?;
    if (issuance.state == PlaybackTicketState::Consuming) != issuance.transport.is_some()
        || (matches!(
            issuance.state,
            PlaybackTicketState::Unsupported
                | PlaybackTicketState::Failed
                | PlaybackTicketState::Expired
                | PlaybackTicketState::Revoked
                | PlaybackTicketState::Exhausted
        ) && issuance.message.is_none())
        || (matches!(
            issuance.state,
            PlaybackTicketState::Unsupported | PlaybackTicketState::Failed
        ) && issuance.failure_code.is_none())
    {
        return Err(protocol_error());
    }
    Ok(())
}

#[allow(dead_code)]
fn valid_playback_ticket_id(value: &str) -> bool {
    value.strip_prefix("pt_").is_some_and(|suffix| {
        (8..=96).contains(&suffix.len())
            && suffix
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    })
}

#[allow(dead_code)]
fn playback_ticket_path(ticket_id: &str) -> ClientResult<String> {
    if !valid_playback_ticket_id(ticket_id) {
        return Err(ClientError::invalid_request(
            "Invalid playback ticket identifier.",
        ));
    }
    Ok(format!("/api/v1/playback/tickets/{ticket_id}"))
}

fn validate_capability_url(raw: &str, kind: PlaybackCapabilityKind) -> ClientResult<url::Url> {
    let url = url::Url::parse(raw).map_err(|_| protocol_error())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(protocol_error());
    }
    if url.scheme() == "http"
        && url
            .host_str()
            .is_none_or(|host| !matches!(host, "127.0.0.1" | "localhost" | "::1"))
    {
        return Err(protocol_error());
    }
    let valid = match kind {
        PlaybackCapabilityKind::Subtitle => subtitle_capability_path(url.path()),
    };
    if !valid {
        return Err(protocol_error());
    }
    Ok(url)
}

fn validate_transport_url(raw: &str) -> ClientResult<Url> {
    let url = Url::parse(raw).map_err(|_| protocol_error())?;
    if url.scheme() != "https"
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.path().is_empty()
        || stream_path_is_capability(url.path())
    {
        return Err(protocol_error());
    }
    Ok(url)
}

fn stream_path_is_capability(path: &str) -> bool {
    path.starts_with("/api/v1/playback/media-sessions/")
        || path.starts_with("/api/v1/playback/subtitle-sessions/")
}

fn subtitle_capability_path(path: &str) -> bool {
    let segments = path.split('/').collect::<Vec<_>>();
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

fn valid_capability_id(value: &str, prefix: &str) -> bool {
    value.strip_prefix(prefix).is_some_and(|suffix| {
        (22..=96).contains(&suffix.len())
            && suffix
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    })
}

fn capability_probe_target(transport: &PlaybackTransportKind) -> Option<(Method, &'static str)> {
    match transport {
        PlaybackTransportKind::ServerProxy => Some((Method::HEAD, "stream")),
        PlaybackTransportKind::ServerHls => Some((Method::GET, "index.m3u8")),
        PlaybackTransportKind::DirectHttp | PlaybackTransportKind::DirectDash => None,
    }
}

fn capability_probe_result(status: StatusCode) -> crate::player::controller::CapabilityProbeResult {
    use crate::player::controller::CapabilityProbeResult;

    match status {
        StatusCode::OK | StatusCode::NO_CONTENT | StatusCode::PARTIAL_CONTENT => {
            CapabilityProbeResult::Usable
        }
        StatusCode::FORBIDDEN => CapabilityProbeResult::Revoked,
        StatusCode::GONE => CapabilityProbeResult::Expired,
        StatusCode::REQUEST_TIMEOUT
        | StatusCode::TOO_MANY_REQUESTS
        | StatusCode::BAD_GATEWAY
        | StatusCode::SERVICE_UNAVAILABLE
        | StatusCode::GATEWAY_TIMEOUT => CapabilityProbeResult::Refreshable,
        _ => CapabilityProbeResult::Fail,
    }
}

fn validate_capability_probe_url(raw: &str, expected_suffix: &'static str) -> ClientResult<Url> {
    let url = Url::parse(raw).map_err(|_| protocol_error())?;
    if url.scheme() != "https"
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(protocol_error());
    }
    let Some(rest) = url.path().strip_prefix("/api/v1/playback/media-sessions/") else {
        return Err(protocol_error());
    };
    let Some((capability, suffix)) = rest.split_once('/') else {
        return Err(protocol_error());
    };
    if !valid_capability_id(capability, "ms_") || suffix != expected_suffix {
        return Err(protocol_error());
    }
    Ok(url)
}

#[allow(dead_code)]
fn playback_location_ticket_id(headers: &reqwest::header::HeaderMap) -> ClientResult<String> {
    let value = headers
        .get(reqwest::header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(protocol_error)?;
    let prefix = "/api/v1/playback/tickets/";
    let Some(ticket_id) = value.strip_prefix(prefix) else {
        return Err(protocol_error());
    };
    if playback_ticket_path(ticket_id).is_err() {
        return Err(protocol_error());
    }
    Ok(ticket_id.to_owned())
}

#[allow(dead_code)]
fn valid_playback_token(value: &str, max_len: usize, allow_dot: bool) -> bool {
    !value.is_empty()
        && value.len() <= max_len
        && value.bytes().enumerate().all(|(index, byte)| {
            (index == 0 && byte.is_ascii_alphanumeric())
                || (index > 0
                    && (byte.is_ascii_alphanumeric()
                        || matches!(byte, b'_' | b'-' | b'+')
                        || (allow_dot && byte == b'.')))
        })
}

#[allow(dead_code)]
fn unique_playback_tokens(values: &[String], max_len: usize, allow_dot: bool) -> bool {
    unique_strings(values)
        && values
            .iter()
            .all(|value| valid_playback_token(value, max_len, allow_dot))
}

#[allow(dead_code)]
fn unique_strings(values: &[String]) -> bool {
    values
        .iter()
        .enumerate()
        .all(|(index, value)| !values[..index].contains(value))
}

#[allow(dead_code)]
fn unique_transports(values: &[PlaybackTransportKind]) -> bool {
    values
        .iter()
        .enumerate()
        .all(|(index, value)| !values[..index].contains(value))
}

fn artwork_path(item_id: i64, kind: &str) -> ClientResult<String> {
    if item_id <= 0 || !matches!(kind, "poster" | "backdrop" | "still") {
        return Err(ClientError::invalid_request("Invalid artwork request."));
    }
    Ok(format!("/api/v1/items/{item_id}/artwork/{kind}"))
}

async fn artwork_from_response(response: Response) -> ClientResult<Artwork> {
    artwork_from_response_with_limit(response, ARTWORK_RESPONSE_LIMIT).await
}

async fn artwork_from_response_with_limit(
    response: Response,
    limit: usize,
) -> ClientResult<Artwork> {
    if response.status() != StatusCode::OK {
        return Err(protocol_error());
    }
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let content_type = match content_type.as_str() {
        "image/png" => "image/png",
        "image/jpeg" => "image/jpeg",
        "image/webp" => "image/webp",
        "image/gif" => "image/gif",
        "image/avif" => "image/avif",
        _ => {
            return Err(ClientError::new(
                "protocol_error",
                "The server returned an unsupported artwork type.",
            ))
        }
    };
    let bytes = response_bytes(response, limit).await?;
    if !artwork_magic_matches(content_type, &bytes) {
        return Err(ClientError::new(
            "protocol_error",
            "The server returned malformed artwork.",
        ));
    }
    Ok(Artwork {
        content_type,
        bytes,
    })
}

fn artwork_magic_matches(content_type: &str, bytes: &[u8]) -> bool {
    match content_type {
        "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => bytes.starts_with(b"\xff\xd8\xff"),
        "image/gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "image/webp" => {
            bytes.len() >= 12 && bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP")
        }
        "image/avif" => is_avif(bytes),
        _ => false,
    }
}

fn is_avif(bytes: &[u8]) -> bool {
    if bytes.len() < 16 || bytes.get(4..8) != Some(b"ftyp") {
        return false;
    }
    let declared_box_size = u32::from_be_bytes(bytes[0..4].try_into().expect("four bytes"));
    let box_end = match declared_box_size {
        0 => bytes.len(),
        size => match usize::try_from(size) {
            Ok(size) if (16..=bytes.len()).contains(&size) => size,
            _ => return false,
        },
    };
    let compatible_brands = &bytes[16..box_end];
    if !compatible_brands.len().is_multiple_of(4) {
        return false;
    }
    matches!(bytes.get(8..12), Some(b"avif" | b"avis"))
        || compatible_brands
            .chunks_exact(4)
            .any(|brand| matches!(brand, b"avif" | b"avis"))
}

async fn response_bytes(mut response: Response, limit: usize) -> ClientResult<Vec<u8>> {
    let declared_length = response
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .map(|value| {
            value
                .to_str()
                .ok()
                .and_then(|value| value.parse::<u64>().ok())
                .ok_or_else(protocol_error)
        })
        .transpose()?;
    if declared_length.is_some_and(|length| length > limit as u64)
        || response
            .content_length()
            .is_some_and(|length| length > limit as u64)
    {
        return Err(protocol_error());
    }

    let capacity = declared_length
        .and_then(|length| usize::try_from(length).ok())
        .unwrap_or(0)
        .min(limit);
    let mut bytes = Vec::with_capacity(capacity);
    while let Some(chunk) = response.chunk().await.map_err(map_network_error)? {
        if bytes
            .len()
            .checked_add(chunk.len())
            .is_none_or(|length| length > limit)
        {
            return Err(protocol_error());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn map_network_error(error: reqwest::Error) -> ClientError {
    if error.is_timeout() {
        ClientError::timeout()
    } else {
        ClientError::network()
    }
}

fn map_status_error(status: StatusCode) -> ClientError {
    let code = status.as_u16();
    let fallback = match status {
        StatusCode::BAD_REQUEST => "invalid_request",
        StatusCode::UNAUTHORIZED => "unauthenticated",
        StatusCode::FORBIDDEN => "forbidden",
        StatusCode::NOT_FOUND => "not_found",
        StatusCode::TOO_MANY_REQUESTS => "rate_limited",
        _ => "server_error",
    };
    ClientError::new(fallback, "The server could not complete the request.").with_status(code)
}

async fn map_status_error_with_response(response: Response, limit: usize) -> ClientError {
    let status = response.status();
    if status.is_redirection() {
        return map_status_error(status);
    }
    let bytes = match response_bytes(response, limit).await {
        Ok(bytes) => bytes,
        // An error response with a hostile or broken body must not erase the
        // upstream authentication/not-found status.
        Err(_) => return map_status_error(status),
    };
    let parsed = serde_json::from_slice::<ErrorEnvelope>(&bytes).ok();
    let Some(error) = parsed.map(|envelope| envelope.error) else {
        return map_status_error(status);
    };

    let known = matches!(
        error.code.as_str(),
        "invalid_request"
            | "unauthenticated"
            | "forbidden"
            | "feature_disabled"
            | "client_upgrade_required"
            | "device_revoked"
            | "authorization_denied"
            | "authorization_expired"
            | "authorization_consumed"
            | "authorization_not_found"
            | "invalid_grant"
            | "refresh_token_invalid"
            | "refresh_reuse_detected"
            | "device_not_found"
            | "ticket_expired"
            | "ticket_not_found"
            | "unsupported_media"
            | "source_unavailable"
            | "transport_disabled"
            | "media_session_not_found"
            | "media_session_expired"
            | "rate_limited"
            | "internal_error"
            | "not_found"
    );
    let code = if known {
        error.code
    } else {
        "server_error".to_owned()
    };
    let mut result =
        ClientError::new(code.clone(), safe_message(&code)).with_status(status.as_u16());
    if let Some(details) = error.details {
        if let Some(action) = details
            .get("action")
            .and_then(serde_json::Value::as_str)
            .filter(|value| {
                matches!(
                    *value,
                    "reauth"
                        | "start_new_authorization"
                        | "reload_authorization"
                        | "retry"
                        | "status"
                        | "reauthorize"
                        | "request_new_ticket"
                )
            })
        {
            result = result.with_action(action);
        }
        if let Some(retry) = details
            .get("retry_after_seconds")
            .and_then(serde_json::Value::as_u64)
            .filter(|value| *value <= 3600)
        {
            result = result.with_retry_after(retry);
        }
        if code == "ticket_expired"
            && details
                .get("ticket_id")
                .and_then(serde_json::Value::as_str)
                .is_some_and(valid_playback_ticket_id)
        {
            result = result.with_action("request_new_ticket");
        }
    }
    result
}

fn safe_message(code: &str) -> &'static str {
    match code {
        "invalid_request" => "The server rejected the request.",
        "unauthenticated" => "The device session is no longer valid.",
        "forbidden" => "The account is not allowed to use this client.",
        "feature_disabled" => "The server has disabled the native client API.",
        "client_upgrade_required" => "This client version is no longer supported.",
        "device_revoked" => "This device has been revoked. Sign in again.",
        "authorization_denied" => "The device authorization was denied.",
        "authorization_expired" => "The device authorization expired. Start again.",
        "authorization_consumed" => "The device authorization was already used.",
        "authorization_not_found" => "The device authorization was not found.",
        "invalid_grant" => "The device authorization is invalid.",
        "refresh_token_invalid" => "The refresh token is invalid or expired.",
        "refresh_reuse_detected" => "The refresh token was reused. Sign in again.",
        "device_not_found" => "The device was not found.",
        "ticket_expired" => "This playback ticket can no longer be used.",
        "ticket_not_found" => "The playback ticket was not found.",
        "unsupported_media" => "The media has no supported playback transport.",
        "source_unavailable" => "The media source is unavailable.",
        "transport_disabled" => "The server has disabled this playback transport.",
        "media_session_not_found" => "The playback media session was not found.",
        "media_session_expired" => "The playback media session has expired.",
        "rate_limited" => "Too many requests. Try again later.",
        "internal_error" | "server_error" => "The server could not complete the request.",
        _ => "The request could not be completed.",
    }
}

fn protocol_error() -> ClientError {
    ClientError::new("protocol_error", "The server returned an invalid response.")
}

fn valid_device_id(value: &str) -> bool {
    value.starts_with("dev_")
        && (12..=100).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

#[derive(Serialize)]
struct DeviceAuthorizationRequest {
    device_name: String,
    platform: String,
    client_version: String,
    code_challenge: String,
    code_challenge_method: String,
}

#[derive(Serialize)]
struct DeviceTokenRequest {
    device_code: SecretString,
    code_verifier: SecretString,
}

#[derive(Serialize)]
struct RefreshRequest {
    refresh_token: SecretString,
}

#[derive(Serialize)]
struct ProgressRequest {
    position: f64,
    duration: f64,
}

#[derive(Deserialize)]
struct ErrorEnvelope {
    error: ErrorBody,
}

#[derive(Deserialize)]
struct ErrorBody {
    code: String,
    #[allow(dead_code)]
    message: String,
    details: Option<serde_json::Value>,
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use reqwest::StatusCode;

    use super::{
        artwork_from_response, artwork_from_response_with_limit, artwork_path, map_status_error,
        map_status_error_with_response, parse_playback_status, playback_ticket_path, safe_message,
        validate_capability_probe_url, validate_capability_url, validate_playback_create_request,
        ApiClient, Artwork, PlaybackCapabilityKind, PlaybackTicketResponse,
    };
    use crate::error::{ClientError, ClientResult};
    use crate::models::{
        PlaybackClientCapabilities, PlaybackTicketCreateRequest, PlaybackTicketState,
        PlaybackTransportKind,
    };
    use crate::url_policy::ServerEndpoint;

    const PLAYBACK_PROBING_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/ticket-probing.json");
    const PLAYBACK_READY_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/ticket-ready.json");
    const PLAYBACK_DIRECT_HTTP_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/ticket-direct-http.json");
    const PLAYBACK_EXPIRED_FIXTURE: &str =
        include_str!("../../../../protocol/fixtures/ticket-expired.json");

    fn image_response(status: StatusCode, content_type: &str, body: &[u8]) -> reqwest::Response {
        let mut builder = tauri::http::Response::builder().status(status);
        if !content_type.is_empty() {
            builder = builder.header(reqwest::header::CONTENT_TYPE, content_type);
        }
        reqwest::Response::from(builder.body(body.to_vec()).expect("HTTP response"))
    }

    fn chunked_response(status: StatusCode, content_type: &str, body: &[u8]) -> reqwest::Response {
        tauri::http::Response::builder()
            .status(status)
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .body(body.to_vec())
            .expect("HTTP response")
            .into()
    }

    fn error_response(status: StatusCode, body: &str) -> reqwest::Response {
        tauri::http::Response::builder()
            .status(status)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body.as_bytes().to_vec())
            .expect("HTTP error response")
            .into()
    }

    fn png() -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        bytes.extend_from_slice(b"test-image");
        bytes
    }

    fn serve_once<F>(handler: F) -> (String, mpsc::Receiver<String>, thread::JoinHandle<()>)
    where
        F: FnOnce(&str) -> Vec<u8> + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("test listener");
        let address = listener.local_addr().expect("listener address");
        let (sender, receiver) = mpsc::channel();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("test request");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("read timeout");
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            loop {
                let read = stream.read(&mut buffer).expect("read request");
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..read]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            let request = String::from_utf8(request).expect("UTF-8 request");
            sender.send(request.clone()).expect("request capture");
            let response = handler(&request);
            stream.write_all(&response).expect("write test response");
            stream.flush().expect("flush test response");
        });
        (format!("http://{address}"), receiver, server)
    }

    fn api(server: &str) -> ApiClient {
        let endpoint = ServerEndpoint::parse(server, true).expect("loopback endpoint");
        ApiClient::new(endpoint).expect("API client")
    }

    fn expect_artwork_error(result: ClientResult<Artwork>) -> ClientError {
        match result {
            Ok(_) => panic!("artwork should have been rejected"),
            Err(error) => error,
        }
    }

    fn expect_client_error<T>(result: ClientResult<T>) -> ClientError {
        match result {
            Ok(_) => panic!("request should have been rejected"),
            Err(error) => error,
        }
    }

    fn valid_create_request() -> PlaybackTicketCreateRequest {
        PlaybackTicketCreateRequest {
            file_id: 123,
            device_id: "dev_example_windows".to_owned(),
            client: PlaybackClientCapabilities {
                platform: "windows".to_owned(),
                version: "0.1.0".to_owned(),
                engine: "mpv".to_owned(),
                containers: vec!["mp4".to_owned(), "mkv".to_owned()],
                video_codecs: vec!["h264".to_owned(), "hevc".to_owned()],
                audio_codecs: vec!["aac".to_owned(), "flac".to_owned()],
                subtitle_codecs: vec!["text".to_owned(), "ass".to_owned()],
                supports_dash_merge: false,
                supports_range: true,
                supports_headers: true,
            },
            preferred_transports: vec![
                PlaybackTransportKind::DirectHttp,
                PlaybackTransportKind::ServerProxy,
                PlaybackTransportKind::ServerHls,
            ],
        }
    }

    fn json_response(
        status: StatusCode,
        headers: &[(&str, &str)],
        body: &str,
    ) -> reqwest::Response {
        let mut builder = tauri::http::Response::builder()
            .status(status)
            .header(reqwest::header::CONTENT_TYPE, "application/json");
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        reqwest::Response::from(
            builder
                .body(body.as_bytes().to_vec())
                .expect("JSON response"),
        )
    }

    fn http_response(status: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
        let mut response = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        )
        .into_bytes();
        for (name, value) in headers {
            response.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
        }
        response.extend_from_slice(b"\r\n");
        response.extend_from_slice(body);
        response
    }

    #[test]
    fn error_messages_are_fixed_and_do_not_echo_server_text() {
        assert_eq!(
            safe_message("device_revoked"),
            "This device has been revoked. Sign in again."
        );
        assert_eq!(
            safe_message("unknown_server_code"),
            "The request could not be completed."
        );
    }

    #[test]
    fn playback_ticket_paths_accept_only_server_ids() {
        assert_eq!(
            playback_ticket_path("pt_abcd1234").expect("valid ticket id"),
            "/api/v1/playback/tickets/pt_abcd1234"
        );
        for invalid in [
            "",
            "pt_",
            "pt_short",
            "pt_abcd/extra",
            "pt_abcd?query=1",
            "pt_abcd#fragment",
            "PT_abcd1234",
            "dev_abcd1234",
        ] {
            assert_eq!(
                playback_ticket_path(invalid)
                    .expect_err("invalid ticket id")
                    .code,
                "invalid_request",
                "{invalid}"
            );
        }
    }

    #[test]
    fn subtitle_capability_urls_are_https_path_only() {
        let valid =
        "https://media.example/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/subtitle.vtt";
        assert!(validate_capability_url(valid, PlaybackCapabilityKind::Subtitle).is_ok());
        assert!(validate_capability_url(
            "https://media.example/api/v1/playback/media-sessions/ms_abcdefghijklmnopqrstuv/subtitle-sessions/ss_abcdefghijklmnopqrstuv.vtt",
            PlaybackCapabilityKind::Subtitle,
        )
        .is_ok());
        assert!(validate_capability_url(
            "http://127.0.0.1/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/subtitle.vtt",
            PlaybackCapabilityKind::Subtitle,
        )
        .is_ok());
        for invalid in [
            "http://media.example/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/subtitle.vtt",
            "https://user:pass@media.example/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/subtitle.vtt",
            "https://media.example/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/subtitle.vtt?token=x",
            "https://media.example/api/v1/playback/subtitle-sessions/ss_short/subtitle.vtt",
            "https://media.example/api/v1/playback/media-sessions/ms_abcdefghijklmnopqrstuv/index.m3u8",
            "https://media.example/api/v1/playback/media-sessions/ms_short/subtitle-sessions/ss_abcdefghijklmnopqrstuv.vtt",
            "https://media.example/api/v1/playback/media-sessions/ms_abcdefghijklmnopqrstuv/subtitle-sessions/ss_abcdefghijklmnopqrstuv.srt",
            "https://media.example/api/v1/playback/media-sessions/ms_abcdefghijklmnopqrstuv/subtitle-sessions/ss_abcdefghijklmnopqrstuv.vtt/extra",
            "https://media.example/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/other.vtt",
        ] {
            assert_eq!(
                validate_capability_url(invalid, PlaybackCapabilityKind::Subtitle)
                    .expect_err("unsafe capability URL")
                    .code,
                "protocol_error",
                "{invalid}"
            );
        }
    }

    #[test]
    fn capability_probe_urls_are_fixed_https_capabilities() {
        for (transport, suffix) in [
            (PlaybackTransportKind::ServerProxy, "stream"),
            (PlaybackTransportKind::ServerHls, "index.m3u8"),
        ] {
            let valid = format!(
                "https://media.example/api/v1/playback/media-sessions/ms_abcdefghijklmnopqrstuv/{suffix}"
            );
            assert_eq!(
                super::capability_probe_target(&transport),
                Some((
                    if transport == PlaybackTransportKind::ServerProxy {
                        tauri::http::Method::HEAD
                    } else {
                        tauri::http::Method::GET
                    },
                    suffix
                ))
            );
            assert!(validate_capability_probe_url(&valid, suffix).is_ok());
            for invalid in [
                format!(
                    "http://media.example/api/v1/playback/media-sessions/ms_abcdefghijklmnopqrstuv/{suffix}"
                ),
                format!(
                    "https://user:pass@media.example/api/v1/playback/media-sessions/ms_abcdefghijklmnopqrstuv/{suffix}"
                ),
                format!(
                    "https://media.example/api/v1/playback/media-sessions/ms_abcdefghijklmnopqrstuv/{suffix}?token=x"
                ),
                format!(
                    "https://media.example/api/v1/playback/media-sessions/ms_abcdefghijklmnopqrstuv/{suffix}#fragment"
                ),
                format!(
                    "https://media.example/api/v1/playback/media-sessions/ms_short/{suffix}"
                ),
                "https://media.example/api/v1/playback/media-sessions/ms_abcdefghijklmnopqrstuv/not-the-expected-suffix"
                    .to_owned(),
                format!(
                    "https://media.example/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/{suffix}"
                ),
                format!(
                    "https://media.example/api/v1/playback/media-sessions/ms_abcdefghijklmnopqrstuv/{suffix}/extra"
                ),
            ] {
                assert!(
                    validate_capability_probe_url(&invalid, suffix).is_err(),
                    "{transport:?}: {invalid}"
                );
            }
        }
        assert!(super::capability_probe_target(&PlaybackTransportKind::DirectHttp).is_none());
        assert!(super::capability_probe_target(&PlaybackTransportKind::DirectDash).is_none());
    }

    #[test]
    fn playback_create_request_is_validated_before_requesting() {
        let request = valid_create_request();
        validate_playback_create_request(&request).expect("baseline request");

        let mut invalid = request.clone();
        invalid.file_id = 0;
        assert_eq!(
            validate_playback_create_request(&invalid)
                .expect_err("invalid file id")
                .code,
            "invalid_request"
        );

        let mut invalid = request.clone();
        invalid.device_id = "device-1".to_owned();
        assert!(validate_playback_create_request(&invalid).is_err());

        let mut invalid = request.clone();
        invalid.client.version = "-0.1.0".to_owned();
        assert!(validate_playback_create_request(&invalid).is_err());

        let mut invalid = request.clone();
        invalid.client.containers = vec!["mp4;evil".to_owned()];
        assert!(validate_playback_create_request(&invalid).is_err());

        let mut invalid = request.clone();
        invalid.client.video_codecs = vec!["h264".to_owned(), "h264".to_owned()];
        assert!(validate_playback_create_request(&invalid).is_err());

        let mut invalid = request.clone();
        invalid.client.subtitle_codecs = vec!["burn".to_owned()];
        assert!(validate_playback_create_request(&invalid).is_err());

        let mut invalid = request.clone();
        invalid.preferred_transports = vec![
            PlaybackTransportKind::ServerHls,
            PlaybackTransportKind::ServerHls,
        ];
        assert!(validate_playback_create_request(&invalid).is_err());

        let mut invalid = request.clone();
        invalid.preferred_transports = vec![PlaybackTransportKind::DirectDash];
        invalid.client.supports_dash_merge = false;
        assert!(validate_playback_create_request(&invalid).is_err());

        invalid.client.supports_dash_merge = true;
        validate_playback_create_request(&invalid).expect("capability-gated DASH request");
    }

    #[tokio::test]
    async fn playback_status_accepts_202_probing_fixture() {
        let response = json_response(
            StatusCode::ACCEPTED,
            &[("Cache-Control", "no-store"), ("Retry-After", "2")],
            PLAYBACK_PROBING_FIXTURE,
        );
        let ticket = parse_playback_status(response, 4096)
            .await
            .expect("202 probing status");
        assert_eq!(ticket.state, PlaybackTicketState::Probing);
        assert_eq!(ticket.ticket_id, "pt_example_probing");
    }

    #[tokio::test]
    async fn playback_status_accepts_200_ready_fixture() {
        let response = json_response(StatusCode::OK, &[], PLAYBACK_READY_FIXTURE);
        let ticket = parse_playback_status(response, 4096)
            .await
            .expect("200 ready status");
        assert_eq!(ticket.state, PlaybackTicketState::Ready);
        assert!(ticket.media.is_some());
    }

    #[tokio::test]
    async fn playback_status_rejects_unknown_fields() {
        let mut value: serde_json::Value =
            serde_json::from_str(PLAYBACK_READY_FIXTURE).expect("ready fixture");
        value["source_url"] = serde_json::Value::String("https://source.example/secret".to_owned());
        let response = json_response(
            StatusCode::OK,
            &[],
            &serde_json::to_string(&value).expect("serialized fixture"),
        );
        let error = expect_client_error(parse_playback_status(response, 4096).await);
        assert_eq!(error.code, "protocol_error");
        assert!(!error.message.contains("source.example"));
    }

    #[tokio::test]
    async fn playback_status_rejects_malformed_state_shapes() {
        let mut value: serde_json::Value =
            serde_json::from_str(PLAYBACK_READY_FIXTURE).expect("ready fixture");
        value["remaining_transports"] = serde_json::json!([]);
        let response = json_response(
            StatusCode::OK,
            &[],
            &serde_json::to_string(&value).expect("serialized fixture"),
        );
        assert_eq!(
            expect_client_error(parse_playback_status(response, 4096).await).code,
            "protocol_error"
        );

        let mut value: serde_json::Value =
            serde_json::from_str(PLAYBACK_PROBING_FIXTURE).expect("probing fixture");
        value["media"] = serde_json::from_str(
            &serde_json::from_str::<serde_json::Value>(PLAYBACK_READY_FIXTURE)
                .expect("ready fixture")["media"]
                .to_string(),
        )
        .expect("media value");
        let response = json_response(
            StatusCode::ACCEPTED,
            &[],
            &serde_json::to_string(&value).expect("serialized fixture"),
        );
        assert_eq!(
            expect_client_error(parse_playback_status(response, 4096).await).code,
            "protocol_error"
        );
    }

    #[tokio::test]
    async fn playback_status_rejects_non_success_statuses() {
        for status in [
            StatusCode::CREATED,
            StatusCode::NO_CONTENT,
            StatusCode::FOUND,
        ] {
            let response = json_response(status, &[], PLAYBACK_READY_FIXTURE);
            let error = expect_client_error(parse_playback_status(response, 4096).await);
            assert_eq!(error.status, Some(status.as_u16()));
        }
    }

    #[tokio::test]
    async fn playback_create_parses_201_issuance_and_sends_fixed_request() {
        let (server, requests, handle) = serve_once(|request| {
            assert!(request.starts_with("POST /api/v1/playback/tickets HTTP/1.1\r\n"));
            assert!(request
                .to_ascii_lowercase()
                .contains("authorization: bearer playback-token\r\n"));
            assert!(request
                .to_ascii_lowercase()
                .contains("cache-control: no-store\r\n"));
            assert!(request.contains("\"file_id\":123"));
            assert!(request.contains("\"device_id\":\"dev_example_windows\""));
            assert!(request.contains("\"preferred_transports\":[\"direct-http\""));
            assert!(!request.contains("source_url"));
            http_response(
                "201 Created",
                &[
                    ("Content-Type", "application/json"),
                    (
                        "Location",
                        "/api/v1/playback/tickets/pt_example_direct_http",
                    ),
                    ("Cache-Control", "no-store"),
                ],
                PLAYBACK_DIRECT_HTTP_FIXTURE.as_bytes(),
            )
        });

        let result = api(&server)
            .create_playback_ticket(
                "playback-token",
                123,
                "dev_example_windows",
                &valid_create_request().client,
                &[
                    PlaybackTransportKind::DirectHttp,
                    PlaybackTransportKind::ServerProxy,
                    PlaybackTransportKind::ServerHls,
                ],
            )
            .await
            .expect("created ticket");
        assert_eq!(result.state(), &PlaybackTicketState::Consuming);
        assert_eq!(
            result.transport().map(|transport| transport.kind()),
            Some(PlaybackTransportKind::DirectHttp)
        );
        handle.join().expect("test server");
        let request = requests.recv().expect("request capture");
        assert!(request.starts_with("POST /api/v1/playback/tickets HTTP/1.1"));
    }

    #[tokio::test]
    async fn playback_create_parses_202_and_retry_after() {
        let (server, _requests, handle) = serve_once(|_| {
            http_response(
                "202 Accepted",
                &[
                    ("Content-Type", "application/json"),
                    ("Location", "/api/v1/playback/tickets/pt_example_probing"),
                    ("Retry-After", "3"),
                    ("Cache-Control", "no-store"),
                ],
                PLAYBACK_PROBING_FIXTURE.as_bytes(),
            )
        });

        let result = api(&server)
            .create_playback_ticket(
                "playback-token",
                123,
                "dev_example_windows",
                &valid_create_request().client,
                &[
                    PlaybackTransportKind::DirectHttp,
                    PlaybackTransportKind::ServerProxy,
                    PlaybackTransportKind::ServerHls,
                ],
            )
            .await
            .expect("probing ticket");
        assert_eq!(result.retry_after_seconds(), Some(3));
        match result {
            PlaybackTicketResponse::Status {
                ticket,
                retry_after_seconds,
            } => {
                assert_eq!(ticket.state, PlaybackTicketState::Probing);
                assert_eq!(retry_after_seconds, Some(3));
            }
            PlaybackTicketResponse::Issuance(_) => panic!("202 must not be an issuance"),
        }
        handle.join().expect("test server");
    }

    #[tokio::test]
    async fn playback_status_and_refresh_use_fixed_paths() {
        for (expected_line, fixture, state) in [
            (
                "GET /api/v1/playback/tickets/pt_example_probing HTTP/1.1",
                PLAYBACK_PROBING_FIXTURE,
                PlaybackTicketState::Probing,
            ),
            (
                "GET /api/v1/playback/tickets/pt_example_ready HTTP/1.1",
                PLAYBACK_READY_FIXTURE,
                PlaybackTicketState::Ready,
            ),
        ] {
            let (server, _requests, handle) = serve_once(move |request| {
                assert!(request.starts_with(expected_line));
                http_response(
                    "200 OK",
                    &[
                        ("Content-Type", "application/json"),
                        ("Cache-Control", "no-store"),
                    ],
                    fixture.as_bytes(),
                )
            });
            let ticket_id = if state == PlaybackTicketState::Probing {
                "pt_example_probing"
            } else {
                "pt_example_ready"
            };
            let ticket = api(&server)
                .playback_ticket("playback-token", ticket_id)
                .await
                .expect("ticket status");
            assert_eq!(ticket.state, state);
            handle.join().expect("test server");
        }

        let (server, _requests, handle) = serve_once(|request| {
            assert!(request.starts_with(
                "POST /api/v1/playback/tickets/pt_example_direct_http/refresh HTTP/1.1"
            ));
            assert!(request.ends_with("\r\n\r\n"));
            http_response(
                "200 OK",
                &[
                    ("Content-Type", "application/json"),
                    ("Cache-Control", "no-store"),
                ],
                PLAYBACK_DIRECT_HTTP_FIXTURE.as_bytes(),
            )
        });
        let result = api(&server)
            .refresh_playback_ticket("playback-token", "pt_example_direct_http")
            .await
            .expect("ticket refresh");
        assert_eq!(
            result.transport().map(|transport| transport.kind()),
            Some(PlaybackTransportKind::DirectHttp)
        );
        handle.join().expect("test server");
    }

    #[tokio::test]
    async fn playback_create_rejects_mismatched_location_and_body() {
        let (server, _requests, handle) = serve_once(|_| {
            http_response(
                "202 Accepted",
                &[
                    ("Content-Type", "application/json"),
                    ("Location", "/api/v1/playback/tickets/pt_example_other"),
                ],
                PLAYBACK_PROBING_FIXTURE.as_bytes(),
            )
        });
        let error = expect_client_error(
            api(&server)
                .create_playback_ticket(
                    "playback-token",
                    123,
                    "dev_example_windows",
                    &valid_create_request().client,
                    &[PlaybackTransportKind::DirectHttp],
                )
                .await,
        );
        assert_eq!(error.code, "protocol_error");
        handle.join().expect("test server");
    }

    #[tokio::test]
    async fn playback_subtitle_fetches_capability_url_without_bearer() {
        for path in [
            "/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/subtitle.vtt",
            "/api/v1/playback/media-sessions/ms_abcdefghijklmnopqrstuv/subtitle-sessions/ss_abcdefghijklmnopqrstuv.vtt",
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").expect("test listener");
            let address = listener.local_addr().expect("listener address");
            let (sender, requests) = mpsc::channel();
            let server = thread::spawn(move || {
                let (mut stream, _) = listener.accept().expect("subtitle request");
                let mut request = Vec::new();
                let mut buffer = [0_u8; 1024];
                loop {
                    let read = stream.read(&mut buffer).expect("subtitle request read");
                    if read == 0 {
                        break;
                    }
                    request.extend_from_slice(&buffer[..read]);
                    if request.windows(4).any(|window| window == b"\r\n\r\n") {
                        break;
                    }
                }
                let request = String::from_utf8(request).expect("UTF-8 request");
                sender.send(request.clone()).expect("request capture");
                assert!(request.starts_with(&format!("GET {path} HTTP/1.1")));
                assert!(!request.to_ascii_lowercase().contains("authorization:"));
                assert!(!request.contains('?'));
                let response = http_response(
                    "200 OK",
                    &[
                        ("Content-Type", "text/vtt; charset=utf-8"),
                        ("Cache-Control", "private, no-store"),
                    ],
                    b"WEBVTT\n\n00:00:00.000 --> 00:00:01.000\nhello\n",
                );
                stream.write_all(&response).expect("subtitle response");
                stream.flush().expect("flush subtitle response");
            });
            let base = format!("http://{address}");
            let subtitle = api(&base)
                .playback_subtitle(&format!("{base}{path}"))
                .await
                .expect("subtitle bytes");
            assert!(subtitle.bytes.starts_with(b"WEBVTT"));
            let request = requests.recv().expect("request capture");
            assert!(!request.to_ascii_lowercase().contains("authorization:"));
            server.join().expect("test server");
        }
    }

    #[tokio::test]
    async fn capability_probe_uses_fixed_methods_paths_and_status_mapping() {
        use crate::player::controller::CapabilityProbeResult;

        for (transport, method, suffix, status, expected) in [
            (
                PlaybackTransportKind::ServerProxy,
                "HEAD",
                "stream",
                "200 OK",
                CapabilityProbeResult::Usable,
            ),
            (
                PlaybackTransportKind::ServerProxy,
                "HEAD",
                "stream",
                "206 Partial Content",
                CapabilityProbeResult::Usable,
            ),
            (
                PlaybackTransportKind::ServerProxy,
                "HEAD",
                "stream",
                "204 No Content",
                CapabilityProbeResult::Usable,
            ),
            (
                PlaybackTransportKind::ServerProxy,
                "HEAD",
                "stream",
                "403 Forbidden",
                CapabilityProbeResult::Revoked,
            ),
            (
                PlaybackTransportKind::ServerProxy,
                "HEAD",
                "stream",
                "410 Gone",
                CapabilityProbeResult::Expired,
            ),
            (
                PlaybackTransportKind::ServerProxy,
                "HEAD",
                "stream",
                "503 Service Unavailable",
                CapabilityProbeResult::Refreshable,
            ),
            (
                PlaybackTransportKind::ServerProxy,
                "HEAD",
                "stream",
                "429 Too Many Requests",
                CapabilityProbeResult::Refreshable,
            ),
            (
                PlaybackTransportKind::ServerProxy,
                "HEAD",
                "stream",
                "401 Unauthorized",
                CapabilityProbeResult::Fail,
            ),
            (
                PlaybackTransportKind::ServerProxy,
                "HEAD",
                "stream",
                "404 Not Found",
                CapabilityProbeResult::Fail,
            ),
            (
                PlaybackTransportKind::ServerProxy,
                "HEAD",
                "stream",
                "405 Method Not Allowed",
                CapabilityProbeResult::Fail,
            ),
            (
                PlaybackTransportKind::ServerProxy,
                "HEAD",
                "stream",
                "409 Conflict",
                CapabilityProbeResult::Fail,
            ),
            (
                PlaybackTransportKind::ServerHls,
                "GET",
                "index.m3u8",
                "200 OK",
                CapabilityProbeResult::Usable,
            ),
            (
                PlaybackTransportKind::ServerHls,
                "GET",
                "index.m3u8",
                "410 Gone",
                CapabilityProbeResult::Expired,
            ),
            (
                PlaybackTransportKind::ServerHls,
                "GET",
                "index.m3u8",
                "500 Internal Server Error",
                CapabilityProbeResult::Fail,
            ),
        ] {
            let path =
                format!("/api/v1/playback/media-sessions/ms_abcdefghijklmnopqrstuv/{suffix}");
            assert_eq!(
                super::capability_probe_target(&transport)
                    .expect("network transport")
                    .0
                    .as_str(),
                method
            );
            let status_code = StatusCode::from_u16(
                status
                    .split_whitespace()
                    .next()
                    .expect("status code")
                    .parse()
                    .expect("numeric status"),
            )
            .expect("valid status");
            let result = super::capability_probe_result(status_code);
            assert!(
                path.starts_with("/api/v1/playback/media-sessions/ms_") && path.ends_with(suffix),
                "{transport:?}: {path}"
            );
            assert_eq!(result, expected, "{method} {status}");
        }
    }

    #[tokio::test]
    async fn capability_probe_rejects_unsafe_urls_without_connecting() {
        use crate::player::controller::CapabilityProbeResult;

        let listener = TcpListener::bind("127.0.0.1:0").expect("test listener");
        let address = listener.local_addr().expect("listener address");
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let client = api(&format!("http://{address}"));
        for (transport, url) in [
            (
                PlaybackTransportKind::ServerProxy,
                "http://media.example/api/v1/playback/media-sessions/ms_abcdefghijklmnopqrstuv/stream",
            ),
            (
                PlaybackTransportKind::ServerProxy,
                "https://user:pass@media.example/api/v1/playback/media-sessions/ms_abcdefghijklmnopqrstuv/stream",
            ),
            (
                PlaybackTransportKind::ServerProxy,
                "https://media.example/api/v1/playback/media-sessions/ms_abcdefghijklmnopqrstuv/stream?token=x",
            ),
            (
                PlaybackTransportKind::ServerHls,
                "https://media.example/api/v1/playback/media-sessions/ms_abcdefghijklmnopqrstuv/index.m3u8#fragment",
            ),
            (
                PlaybackTransportKind::ServerHls,
                "https://media.example/api/v1/playback/media-sessions/ms_short/index.m3u8",
            ),
            (
                PlaybackTransportKind::ServerHls,
                "https://media.example/api/v1/playback/media-sessions/ms_abcdefghijklmnopqrstuv/stream",
            ),
        ] {
            assert_eq!(
                client
                    .probe_playback_capability(transport, url)
                    .await,
                CapabilityProbeResult::Fail,
                "{url}"
            );
        }
        for transport in [
            PlaybackTransportKind::DirectHttp,
            PlaybackTransportKind::DirectDash,
        ] {
            assert_eq!(
                client
                    .probe_playback_capability(
                        transport,
                        "https://media.example/api/v1/playback/media-sessions/ms_abcdefghijklmnopqrstuv/stream",
                    )
                    .await,
                CapabilityProbeResult::Fail
            );
        }
        assert!(
            listener.accept().is_err(),
            "invalid probe URLs must be rejected before connecting"
        );
    }

    #[tokio::test]
    async fn playback_subtitle_rejects_unsafe_or_wrong_payloads() {
        for (content_type, body) in [
            ("text/html", b"WEBVTT\n\n".as_slice()),
            ("text/vtt", b"<html>not subtitles</html>".as_slice()),
            ("text/vtt", b"".as_slice()),
        ] {
            let body = body.to_vec();
            let response = tauri::http::Response::builder()
                .status(StatusCode::OK)
                .header(reqwest::header::CONTENT_TYPE, content_type)
                .body(body)
                .expect("subtitle response")
                .into();
            let error =
                expect_client_error(super::playback_subtitle_from_response(response, 4096).await);
            assert_eq!(error.code, "protocol_error", "{content_type}");
        }

        let listener = TcpListener::bind("127.0.0.1:0").expect("test listener");
        let address = listener.local_addr().expect("listener address");
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let client = api(&format!("http://{address}"));
        let error = expect_client_error(
            client
                .playback_subtitle(
                    "http://media.example/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/subtitle.vtt",
                )
                .await,
        );
        assert_eq!(error.code, "protocol_error");
        assert!(
            listener.accept().is_err(),
            "unsafe subtitle URLs must be rejected before connecting"
        );
    }

    #[tokio::test]
    async fn playback_api_reports_stable_ticket_errors() {
        for (status, body, expected_code) in [
            (
                "410 Gone",
                r#"{"error":{"code":"ticket_expired","message":"The playback ticket has expired.","details":{"action":"request_new_ticket"}}}"#,
                "ticket_expired",
            ),
            (
                "403 Forbidden",
                r#"{"error":{"code":"forbidden","message":"revoked","details":{"action":"reauthorize"}}}"#,
                "forbidden",
            ),
            (
                "409 Conflict",
                r#"{"error":{"code":"invalid_request","message":"probing","details":{"action":"status"}}}"#,
                "invalid_request",
            ),
            (
                "404 Not Found",
                r#"{"error":{"code":"ticket_not_found","message":"missing"}}"#,
                "ticket_not_found",
            ),
        ] {
            let (server, _requests, handle) = serve_once(move |_| {
                http_response(
                    status,
                    &[("Content-Type", "application/json")],
                    body.as_bytes(),
                )
            });
            let error = expect_client_error(
                api(&server)
                    .playback_ticket("playback-token", "pt_example_probing")
                    .await,
            );
            assert_eq!(error.code, expected_code, "{status}");
            assert!(!error.message.contains("revoked\""), "{status}");
            handle.join().expect("test server");
        }
    }

    #[tokio::test]
    async fn refresh_returns_probing_status_without_losing_retry_hint() {
        let (server, _requests, handle) = serve_once(|request| {
            assert!(request
                .starts_with("POST /api/v1/playback/tickets/pt_example_probing/refresh HTTP/1.1"));
            http_response(
                "202 Accepted",
                &[("Content-Type", "application/json"), ("Retry-After", "7")],
                PLAYBACK_PROBING_FIXTURE.as_bytes(),
            )
        });
        let response = api(&server)
            .refresh_playback_ticket("playback-token", "pt_example_probing")
            .await
            .expect("probing refresh response");
        match response {
            PlaybackTicketResponse::Status {
                ticket,
                retry_after_seconds,
            } => {
                assert_eq!(ticket.state, PlaybackTicketState::Probing);
                assert_eq!(retry_after_seconds, Some(7));
            }
            PlaybackTicketResponse::Issuance(_) => panic!("expected probing status"),
        }
        handle.join().expect("test server");
    }

    #[tokio::test]
    async fn playback_invalid_id_never_starts_a_request() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("test listener");
        let address = listener.local_addr().expect("listener address");
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let client = api(&format!("http://{address}"));

        for ticket_id in ["", "pt_short", "pt_abcd/refresh", "PT_abcd1234"] {
            let error =
                expect_client_error(client.playback_ticket("playback-token", ticket_id).await);
            assert_eq!(error.code, "invalid_request");
            let error = expect_client_error(
                client
                    .refresh_playback_ticket("playback-token", ticket_id)
                    .await,
            );
            assert_eq!(error.code, "invalid_request");
        }
        assert!(
            listener.accept().is_err(),
            "validation must happen before opening a connection"
        );
    }

    #[tokio::test]
    async fn playback_issuance_accepts_create_terminal_shape() {
        let response = json_response(StatusCode::OK, &[], PLAYBACK_EXPIRED_FIXTURE);
        let issuance = super::parse_playback_issuance(response, 4096)
            .await
            .expect("create may legally return a terminal state");
        assert_eq!(issuance.state, PlaybackTicketState::Expired);
        assert!(issuance.transport.is_none());
    }

    #[test]
    fn artwork_paths_are_fixed_and_validate_before_requesting() {
        assert_eq!(
            artwork_path(42, "poster").expect("valid artwork path"),
            "/api/v1/items/42/artwork/poster"
        );
        assert_eq!(
            artwork_path(i64::MAX, "still").expect("large artwork path"),
            format!("/api/v1/items/{}/artwork/still", i64::MAX)
        );
        for item_id in [0, -1, i64::MIN] {
            assert_eq!(
                artwork_path(item_id, "poster")
                    .expect_err("invalid item id")
                    .code,
                "invalid_request"
            );
        }
        for kind in ["", "cover", "POSTER", "poster/extra", "poster?x=1"] {
            assert_eq!(
                artwork_path(42, kind)
                    .expect_err("invalid artwork kind")
                    .code,
                "invalid_request"
            );
        }
    }

    #[test]
    fn supported_bitmap_magic_is_enforced() {
        let cases: [(&str, Vec<u8>); 5] = [
            ("image/png", png()),
            ("image/jpeg", b"\xff\xd8\xff\xe0artwork".to_vec()),
            ("image/gif", b"GIF89aartwork".to_vec()),
            ("image/webp", b"RIFF\x10\0\0\0WEBPartwork".to_vec()),
            ("image/avif", b"\0\0\0\x14ftypavif\0\0\0\0avif".to_vec()),
        ];
        for (content_type, bytes) in cases {
            assert!(
                super::artwork_magic_matches(content_type, &bytes),
                "{content_type}"
            );
        }
        assert!(!super::artwork_magic_matches("image/png", b"\xff\xd8\xff"));
        assert!(!super::artwork_magic_matches("image/gif", b"GIF80a"));
        assert!(!super::artwork_magic_matches(
            "image/webp",
            b"RIFF\x10\0\0\0NOPE"
        ));
        assert!(!super::artwork_magic_matches(
            "image/avif",
            b"\0\0\0\x18ftypmif1"
        ));
        for malformed in [
            b"\xff\xff\xff\xffftypavif".as_slice(),
            b"\0\0\0\x04ftypavif".as_slice(),
            b"\0\0\0\x11ftypavifabc".as_slice(),
            b"\0\0\0\x18ftypavifabc".as_slice(),
        ] {
            assert!(!super::artwork_magic_matches("image/avif", malformed));
        }
    }

    #[tokio::test]
    async fn valid_artwork_returns_bytes_and_content_type() {
        let artwork = artwork_from_response(image_response(
            StatusCode::OK,
            "image/png; charset=binary",
            &png(),
        ))
        .await
        .expect("valid artwork");
        assert_eq!(artwork.content_type, "image/png");
        assert_eq!(artwork.bytes, png());
    }

    #[tokio::test]
    async fn svg_and_unknown_content_types_are_rejected() {
        for content_type in ["image/svg+xml", "text/plain", "image/avif-sequence"] {
            let error = expect_artwork_error(
                artwork_from_response(image_response(
                    StatusCode::OK,
                    content_type,
                    b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>",
                ))
                .await,
            );
            assert_eq!(error.code, "protocol_error", "{content_type}");
        }
    }

    #[tokio::test]
    async fn malformed_and_empty_bitmaps_are_rejected() {
        for (content_type, bytes) in [
            ("image/png", b"\xff\xd8\xff".as_slice()),
            ("image/jpeg", b"\x89PNG\r\n\x1a\n".as_slice()),
            ("image/gif", b"GIF80a".as_slice()),
            ("image/webp", b"RIFF\0\0\0\0NOPE".as_slice()),
            ("image/avif", b"\0\0\0\x18ftypmif1".as_slice()),
            ("image/png", b"".as_slice()),
        ] {
            let error = expect_artwork_error(
                artwork_from_response(image_response(StatusCode::OK, content_type, bytes)).await,
            );
            assert_eq!(error.code, "protocol_error", "{content_type}");
        }
    }

    #[tokio::test]
    async fn artwork_non_200_success_statuses_are_rejected() {
        for status in [
            StatusCode::CREATED,
            StatusCode::NO_CONTENT,
            StatusCode::FOUND,
            StatusCode::NOT_MODIFIED,
        ] {
            let error = expect_artwork_error(
                artwork_from_response(image_response(status, "image/png", &png())).await,
            );
            assert_eq!(error.code, "protocol_error", "{status}");
        }
    }

    #[tokio::test]
    async fn artwork_actual_and_declared_sizes_are_bounded() {
        let oversized = expect_artwork_error(
            artwork_from_response_with_limit(
                chunked_response(StatusCode::OK, "image/png", b"\x89PNG\r\n\x1a\noverflow"),
                12,
            )
            .await,
        );
        assert_eq!(oversized.code, "protocol_error");

        let mut declared = tauri::http::Response::builder()
            .status(StatusCode::OK)
            .header(reqwest::header::CONTENT_TYPE, "image/png")
            .header(reqwest::header::CONTENT_LENGTH, "17")
            .body(png())
            .expect("declared size response");
        declared.headers_mut().insert(
            reqwest::header::CONTENT_LENGTH,
            "17".parse().expect("header"),
        );
        let oversized =
            expect_artwork_error(artwork_from_response_with_limit(declared.into(), 16).await);
        assert_eq!(oversized.code, "protocol_error");
    }

    #[tokio::test]
    async fn status_errors_map_to_stable_codes() {
        let cases = [
            (
                StatusCode::BAD_REQUEST,
                r#"{"error":{"code":"invalid_request","message":"bad"}}"#,
                "invalid_request",
            ),
            (
                StatusCode::UNAUTHORIZED,
                r#"{"error":{"code":"device_revoked","message":"revoked"}}"#,
                "device_revoked",
            ),
            (
                StatusCode::NOT_FOUND,
                r#"{"error":{"code":"not_found","message":"missing"}}"#,
                "not_found",
            ),
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                r#"{"error":{"code":"internal_error","message":"failed"}}"#,
                "internal_error",
            ),
            (
                StatusCode::FOUND,
                r#"{"error":{"code":"not_found","message":"redirect"}}"#,
                "server_error",
            ),
        ];
        for (status, body, expected) in cases {
            let error = map_status_error_with_response(error_response(status, body), 4096).await;
            assert_eq!(error.code, expected, "{status}");
            assert_eq!(error.status, Some(status.as_u16()), "{status}");
        }
        for status in [
            StatusCode::BAD_REQUEST,
            StatusCode::UNAUTHORIZED,
            StatusCode::FORBIDDEN,
            StatusCode::NOT_FOUND,
            StatusCode::INTERNAL_SERVER_ERROR,
            StatusCode::FOUND,
            StatusCode::SERVICE_UNAVAILABLE,
            StatusCode::BAD_GATEWAY,
        ] {
            let error = map_status_error(status);
            assert_eq!(error.status, Some(status.as_u16()), "{status}");
            let expected = match status {
                StatusCode::BAD_REQUEST => "invalid_request",
                StatusCode::UNAUTHORIZED => "unauthenticated",
                StatusCode::FORBIDDEN => "forbidden",
                StatusCode::NOT_FOUND => "not_found",
                _ => "server_error",
            };
            assert_eq!(error.code, expected, "{status}");
        }

        let too_large = error_response(StatusCode::UNAUTHORIZED, &"x".repeat(512));
        let error = map_status_error_with_response(too_large, 16).await;
        assert_eq!(error.code, "unauthenticated");
        assert_eq!(error.status, Some(401));
    }

    #[tokio::test]
    async fn artwork_request_uses_v1_path_and_device_bearer() {
        let (server, requests, handle) = serve_once(|request| {
            assert!(request.starts_with("GET /api/v1/items/42/artwork/poster HTTP/1.1\r\n"));
            assert!(request
                .to_ascii_lowercase()
                .contains("authorization: bearer test-device-token\r\n"));
            let body = png();
            let mut response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .into_bytes();
            response.extend_from_slice(&body);
            response
        });

        let artwork = api(&server)
            .artwork("test-device-token", 42, "poster")
            .await
            .expect("artwork response");
        assert_eq!(artwork.content_type, "image/png");
        assert_eq!(artwork.bytes, png());
        let request = requests.recv().expect("request capture");
        assert!(request.contains("GET /api/v1/items/42/artwork/poster"));
        handle.join().expect("test server");
    }

    #[tokio::test]
    async fn artwork_invalid_input_never_starts_a_request() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("test listener");
        let address = listener.local_addr().expect("listener address");
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let client = api(&format!("http://{address}"));

        for (item_id, kind) in [(0, "poster"), (42, "cover")] {
            let error =
                expect_artwork_error(client.artwork("test-device-token", item_id, kind).await);
            assert_eq!(error.code, "invalid_request");
        }
        assert!(
            listener.accept().is_err(),
            "validation must happen before opening a connection"
        );
    }

    #[tokio::test]
    async fn artwork_http_errors_are_not_treated_as_images() {
        for (status, reason, body) in [
            (
                "404 Not Found",
                StatusCode::NOT_FOUND,
                r#"{"error":{"code":"not_found","message":"missing"}}"#,
            ),
            (
                "401 Unauthorized",
                StatusCode::UNAUTHORIZED,
                r#"{"error":{"code":"unauthenticated","message":"expired"}}"#,
            ),
            (
                "500 Internal Server Error",
                StatusCode::INTERNAL_SERVER_ERROR,
                r#"{"error":{"code":"internal_error","message":"failed"}}"#,
            ),
            (
                "503 Service Unavailable",
                StatusCode::SERVICE_UNAVAILABLE,
                r#"{"error":{"code":"internal_error","message":"busy"}}"#,
            ),
            (
                "302 Found",
                StatusCode::FOUND,
                r#"{"error":{"code":"invalid_request","message":"redirect"}}"#,
            ),
        ] {
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .into_bytes();
            let (server, _requests, handle) = serve_once(move |_| response);
            let error = expect_artwork_error(
                api(&server)
                    .artwork("test-device-token", 42, "poster")
                    .await,
            );
            assert_eq!(error.status, Some(reason.as_u16()), "{status}");
            assert_ne!(error.code, "protocol_error", "{status}");
            handle.join().expect("test server");
        }
    }

    #[tokio::test]
    async fn artwork_redirects_are_not_followed() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("test listener");
        let address = listener.local_addr().expect("listener address");
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("first request");
            let mut request = [0_u8; 2048];
            let _ = stream.read(&mut request).expect("redirect request");
            write!(
                stream,
                "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/escape\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .expect("redirect response");
            stream.flush().expect("flush redirect");
            listener
                .set_nonblocking(true)
                .expect("nonblocking listener");
            assert!(
                listener.accept().is_err(),
                "redirect target must not be requested"
            );
        });

        let error = expect_artwork_error(
            api(&format!("http://{address}"))
                .artwork("test-device-token", 42, "poster")
                .await,
        );
        assert_eq!(error.status, Some(302));
        assert_eq!(error.code, "server_error");
        server.join().expect("redirect server");
    }

    #[tokio::test]
    async fn artwork_live_body_over_cache_limit_is_rejected() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("test listener");
        let address = listener.local_addr().expect("listener address");
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("artwork request");
            let mut request = [0_u8; 2048];
            let _ = stream.read(&mut request).expect("artwork headers");
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
            )
            .expect("chunked headers");

            let first = b"\x89PNG\r\n\x1a\n";
            write!(stream, "{:x}\r\n", first.len()).expect("first chunk size");
            stream.write_all(first).expect("first chunk");
            stream.write_all(b"\r\n").expect("first chunk terminator");

            let chunk = vec![b'x'; 64 * 1024];
            let mut sent = first.len();
            while sent <= super::ARTWORK_RESPONSE_LIMIT {
                if write!(stream, "{:x}\r\n", chunk.len()).is_err()
                    || stream.write_all(&chunk).is_err()
                    || stream.write_all(b"\r\n").is_err()
                {
                    return;
                }
                sent += chunk.len();
            }
            let _ = stream.write_all(b"0\r\n\r\n");
        });
        let error = expect_artwork_error(
            api(&format!("http://{address}"))
                .artwork("test-device-token", 42, "poster")
                .await,
        );
        assert_eq!(error.code, "protocol_error");
        server.join().expect("test server");
    }
}
