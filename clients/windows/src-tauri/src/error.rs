use std::fmt;

use serde::Serialize;

/// An IPC-safe error. It never contains a request URL, response body, header,
/// token, device code, or verifier.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientError {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after_seconds: Option<u64>,
    #[serde(skip)]
    corrupt_secure_storage: bool,
}

impl ClientError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        let code = code.into();
        crate::diagnostics::record_error_code(&code);
        Self {
            code,
            message: message.into(),
            status: None,
            action: None,
            retry_after_seconds: None,
            corrupt_secure_storage: false,
        }
    }

    pub fn with_status(mut self, status: u16) -> Self {
        self.status = Some(status);
        self
    }

    pub fn with_action(mut self, action: impl Into<String>) -> Self {
        self.action = Some(action.into());
        self
    }

    pub fn with_retry_after(mut self, seconds: u64) -> Self {
        self.retry_after_seconds = Some(seconds);
        self
    }

    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::new("invalid_request", message)
    }

    pub fn not_configured() -> Self {
        Self::new(
            "server_not_configured",
            "Choose a DoriyaMedia server before signing in.",
        )
    }

    pub fn secure_storage() -> Self {
        Self::new(
            "secure_storage_failed",
            "The protected session could not be read or written.",
        )
    }

    pub(crate) fn corrupt_secure_storage() -> Self {
        let mut error = Self::secure_storage();
        error.corrupt_secure_storage = true;
        error
    }

    pub(crate) fn is_corrupt_secure_storage(&self) -> bool {
        self.corrupt_secure_storage
    }

    pub fn reauth(message: impl Into<String>) -> Self {
        Self::new("reauth_required", message).with_action("reauth")
    }

    pub fn network() -> Self {
        Self::new(
            "network_unavailable",
            "The server could not be reached. Check the connection and try again.",
        )
    }

    pub fn timeout() -> Self {
        Self::new(
            "network_timeout",
            "The server did not answer before the request deadline.",
        )
    }

    pub fn is_terminal_session_error(&self) -> bool {
        matches!(
            self.code.as_str(),
            "device_revoked"
                | "refresh_token_invalid"
                | "refresh_reuse_detected"
                | "reauth_required"
        )
    }
}

impl fmt::Debug for ClientError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClientError")
            .field("code", &self.code)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

impl fmt::Display for ClientError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ClientError {}

pub type ClientResult<T> = Result<T, ClientError>;
