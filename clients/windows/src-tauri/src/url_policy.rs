use std::net::{Ipv4Addr, Ipv6Addr};

use url::Url;

use crate::error::{ClientError, ClientResult};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ServerEndpoint {
    base: Url,
    display: String,
}

impl ServerEndpoint {
    pub fn parse(raw: &str, allow_loopback_http: bool) -> ClientResult<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.len() > 2048 {
            return Err(invalid_server_url());
        }
        if trimmed.chars().any(char::is_control) {
            return Err(invalid_server_url());
        }

        let mut url = Url::parse(trimmed).map_err(|_| invalid_server_url())?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(invalid_server_url());
        }
        if url.scheme() == "http" && (!allow_loopback_http || !is_loopback_host(&url)) {
            return Err(ClientError::new(
                "insecure_server_url",
                "Production servers must use HTTPS. Plain HTTP is limited to loopback development.",
            ));
        }

        let normalized_path = url.path().trim_end_matches('/').to_owned();
        url.set_path(if normalized_path.is_empty() {
            "/"
        } else {
            &normalized_path
        });
        url.set_query(None);
        url.set_fragment(None);
        let display = url.as_str().trim_end_matches('/').to_owned();
        Ok(Self {
            base: Url::parse(&format!("{display}/")).map_err(|_| invalid_server_url())?,
            display,
        })
    }

    pub fn as_str(&self) -> &str {
        &self.display
    }

    pub fn url(&self, path: &str) -> ClientResult<Url> {
        if !path.starts_with('/') || path.starts_with("//") || path.contains('#') {
            return Err(ClientError::invalid_request("Invalid fixed API path."));
        }
        self.base
            .join(path.trim_start_matches('/'))
            .map_err(|_| ClientError::invalid_request("Invalid fixed API path."))
    }
}

pub fn validate_verification_url(
    raw: &str,
    complete: bool,
    allow_loopback_http: bool,
) -> ClientResult<Url> {
    let url = Url::parse(raw).map_err(|_| invalid_verification_url())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid_verification_url());
    }
    if url.scheme() == "http" && (!allow_loopback_http || !is_loopback_host(&url)) {
        return Err(invalid_verification_url());
    }
    if !url.path().ends_with("/device") {
        return Err(invalid_verification_url());
    }

    let mut pairs = url.query_pairs();
    if complete {
        let Some((key, value)) = pairs.next() else {
            return Err(invalid_verification_url());
        };
        if key != "code" || !valid_user_code(&value) || pairs.next().is_some() {
            return Err(invalid_verification_url());
        }
    } else if url.query().is_some() {
        return Err(invalid_verification_url());
    }
    Ok(url)
}

pub fn webview_navigation_allowed(url: &Url) -> bool {
    if url.scheme() == "tauri" {
        return true;
    }
    if matches!(url.scheme(), "http" | "https")
        && matches!(
            url.host_str(),
            Some("tauri.localhost") | Some("localhost") | Some("127.0.0.1")
        )
    {
        if url.host_str() == Some("127.0.0.1") || url.host_str() == Some("localhost") {
            return cfg!(debug_assertions)
                && url.port_or_known_default() == Some(1420)
                && matches!(url.path(), "/" | "/index.html");
        }
        return true;
    }
    url.as_str() == "about:blank"
}

fn is_loopback_host(url: &Url) -> bool {
    url.host_str().is_some_and(|host| {
        host.eq_ignore_ascii_case("localhost")
            || host
                .parse::<Ipv4Addr>()
                .is_ok_and(|address| address.is_loopback())
            || host
                .trim_matches(['[', ']'])
                .parse::<Ipv6Addr>()
                .is_ok_and(|address| address.is_loopback())
    })
}

fn valid_user_code(value: &str) -> bool {
    value.len() == 11
        && value.as_bytes()[5] == b'-'
        && value.bytes().enumerate().all(|(index, byte)| {
            index == 5 || byte.is_ascii_digit() || matches!(byte, b'A'..=b'H' | b'J' | b'K' | b'M' | b'N' | b'P'..=b'T' | b'V'..=b'Z')
        })
}

fn invalid_server_url() -> ClientError {
    ClientError::new(
        "invalid_server_url",
        "Enter an absolute HTTPS server URL without credentials, query, or fragment.",
    )
}

fn invalid_verification_url() -> ClientError {
    ClientError::new(
        "invalid_verification_url",
        "The server returned an unsafe device verification URL.",
    )
}

#[cfg(test)]
mod tests {
    use super::{validate_verification_url, ServerEndpoint};

    #[test]
    fn server_urls_are_normalized_and_restricted() {
        let endpoint = ServerEndpoint::parse(" https://media.example.com/root/ ", false)
            .expect("valid endpoint");
        assert_eq!(endpoint.as_str(), "https://media.example.com/root");
        assert_eq!(
            endpoint.url("/api/v1/meta").expect("url").as_str(),
            "https://media.example.com/root/api/v1/meta"
        );

        for invalid in [
            "http://media.example.com",
            "https://user:password@media.example.com",
            "https://media.example.com/?token=x",
            "javascript:alert(1)",
            "file:///C:/secret",
        ] {
            assert!(ServerEndpoint::parse(invalid, false).is_err(), "{invalid}");
        }
    }

    #[test]
    fn loopback_http_is_debug_only_and_does_not_match_lookalikes() {
        assert!(ServerEndpoint::parse("http://127.0.0.1:5666", true).is_ok());
        assert!(ServerEndpoint::parse("http://[::1]:5666", true).is_ok());
        assert!(ServerEndpoint::parse("http://localhost:5666", true).is_ok());
        assert!(ServerEndpoint::parse("http://localhost.evil.test:5666", true).is_err());
        assert!(ServerEndpoint::parse("http://127.0.0.1:5666", false).is_err());
    }

    #[test]
    fn browser_urls_accept_only_device_entries() {
        assert!(
            validate_verification_url("https://media.example.com/device", false, false).is_ok()
        );
        assert!(validate_verification_url(
            "https://media.example.com/device?code=ABCDE-FGHJK",
            true,
            false
        )
        .is_ok());
        for invalid in [
            "javascript:alert(1)",
            "https://media.example.com/device#fragment",
            "https://media.example.com/device?code=ABCDE-FGHJK&next=https://evil.test",
            "https://media.example.com/not-device?code=ABCDE-FGHJK",
            "http://media.example.com/device",
        ] {
            assert!(
                validate_verification_url(invalid, true, false).is_err(),
                "{invalid}"
            );
        }
    }
}
