//! Validation for media URLs and the small header surface allowed to reach mpv.

use std::collections::{BTreeMap, HashSet};
use std::net::{Ipv4Addr, Ipv6Addr};

use serde::Deserialize;
use url::{Host, Url};

pub const MAX_URL_BYTES: usize = 8 * 1024;
pub const MAX_HEADER_COUNT: usize = 5;
pub const MAX_HEADER_VALUE_BYTES: usize = 2 * 1024;
pub const MAX_HEADER_TOTAL_BYTES: usize = 8 * 1024;
pub const MAX_ORIGIN_BYTES: usize = 512;
pub const MAX_REFERER_BYTES: usize = 2 * 1024;
pub const MAX_USER_AGENT_BYTES: usize = 512;
pub const MAX_ACCEPT_BYTES: usize = 512;
pub const MAX_ACCEPT_LANGUAGE_BYTES: usize = 256;

const ALLOWED_HEADERS: [(&str, &str); 5] = [
    ("accept", "Accept"),
    ("accept-language", "Accept-Language"),
    ("origin", "Origin"),
    ("referer", "Referer"),
    ("user-agent", "User-Agent"),
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MediaLoadRequest {
    pub url: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub audio: Option<MediaStreamRequest>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MediaStreamRequest {
    pub url: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
}

pub struct ValidatedMedia {
    video: ValidatedStream,
    audio: Option<ValidatedStream>,
}

pub struct ValidatedStream {
    url: Url,
    headers: Vec<ValidatedHeader>,
}

impl ValidatedMedia {
    pub fn url(&self) -> &str {
        self.video.url()
    }

    #[cfg(test)]
    pub fn url_scheme(&self) -> &str {
        self.video.url_scheme()
    }

    pub fn header_fields(&self) -> Vec<String> {
        self.video.header_fields()
    }

    pub fn audio(&self) -> Option<&ValidatedStream> {
        self.audio.as_ref()
    }
}

impl ValidatedStream {
    pub fn url(&self) -> &str {
        self.url.as_str()
    }

    #[cfg(test)]
    pub fn url_scheme(&self) -> &str {
        self.url.scheme()
    }

    pub fn header_fields(&self) -> Vec<String> {
        self.headers
            .iter()
            .map(|header| format!("{}: {}", header.name, header.value))
            .collect()
    }
}

/// Revalidates the exact array shape accepted by mpv's
/// `http-header-fields` property. The IPC boundary uses this so a generic
/// property write cannot smuggle a header or an unvalidated URL into mpv.
pub(crate) fn validate_header_field_sequence(
    fields: &[String],
    policy: MediaPolicy,
) -> Result<(), MediaError> {
    if fields.len() > MAX_HEADER_COUNT {
        return Err(MediaError::HeaderTooLarge);
    }

    let mut entries = Vec::with_capacity(fields.len());
    for field in fields {
        let (name, value) = field
            .split_once(':')
            .ok_or(MediaError::HeaderValueInvalid)?;
        let value = value
            .strip_prefix(' ')
            .ok_or(MediaError::HeaderValueInvalid)?;
        entries.push((name.to_owned(), value.to_owned()));
    }
    validate_header_entries(entries, policy).map(|_| ())
}

/// Applies the same URL policy at the IPC boundary as the media request
/// validator. This is the strict HTTPS / explicit-loopback-debug contract.
pub(crate) fn ipc_load_url_allowed(target: &str, policy: MediaPolicy) -> bool {
    validate_url(target, policy).is_ok()
}

#[derive(Eq, PartialEq)]
struct ValidatedHeader {
    name: &'static str,
    value: String,
}

#[derive(Clone, Copy)]
pub struct MediaPolicy {
    allow_loopback_http: bool,
}

impl MediaPolicy {
    pub const fn strict() -> Self {
        Self {
            allow_loopback_http: false,
        }
    }

    /// Reserved for tests and explicitly enabled development builds.
    pub const fn allow_loopback_http() -> Self {
        Self {
            allow_loopback_http: cfg!(debug_assertions),
        }
    }

    pub fn allows_loopback_http(self) -> bool {
        self.allow_loopback_http
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MediaError {
    UrlRequired,
    UrlTooLong,
    UrlInvalid,
    UrlUserInfo,
    UrlFragment,
    UrlScheme,
    UrlInsecure,
    UrlHostNotPublic,
    HeaderNotAllowed,
    HeaderDuplicate,
    HeaderValueInvalid,
    HeaderTooLarge,
    AudioUrlDuplicate,
    AudioHeadersMismatch,
}

impl MediaError {
    pub const fn code(self) -> &'static str {
        match self {
            Self::UrlRequired => "media_url_required",
            Self::UrlTooLong => "media_url_too_long",
            Self::UrlInvalid => "media_url_invalid",
            Self::UrlUserInfo => "media_url_userinfo",
            Self::UrlFragment => "media_url_fragment",
            Self::UrlScheme => "media_url_scheme",
            Self::UrlInsecure => "media_url_insecure",
            Self::UrlHostNotPublic => "media_url_host_not_public",
            Self::HeaderNotAllowed => "header_not_allowed",
            Self::HeaderDuplicate => "header_duplicate",
            Self::HeaderValueInvalid => "header_value_invalid",
            Self::HeaderTooLarge => "header_too_large",
            Self::AudioUrlDuplicate => "media_audio_url_duplicate",
            Self::AudioHeadersMismatch => "media_audio_headers_mismatch",
        }
    }

    pub const fn message(self) -> &'static str {
        match self {
            Self::UrlRequired => "A media URL is required.",
            Self::UrlTooLong => "The media URL exceeds the configured limit.",
            Self::UrlInvalid => "The media URL is invalid.",
            Self::UrlUserInfo => "Media URLs must not contain user information.",
            Self::UrlFragment => "Media URLs must not contain a fragment.",
            Self::UrlScheme => "Only HTTPS media URLs are allowed.",
            Self::UrlInsecure => "Plain HTTP is limited to loopback debug mode.",
            Self::UrlHostNotPublic => "Media URLs must target a public host.",
            Self::HeaderNotAllowed => "A header is not on the playback allowlist.",
            Self::HeaderDuplicate => "A header was supplied more than once.",
            Self::HeaderValueInvalid => "A header value is malformed.",
            Self::HeaderTooLarge => "The supplied headers exceed the configured limit.",
            Self::AudioUrlDuplicate => "The audio stream must use a different media URL.",
            Self::AudioHeadersMismatch => {
                "Both media streams must use the same allowlisted headers."
            }
        }
    }
}

pub fn validate_media(
    request: MediaLoadRequest,
    policy: MediaPolicy,
) -> Result<ValidatedMedia, MediaError> {
    let video = validate_stream(request.url, request.headers, policy)?;
    let audio = request
        .audio
        .map(|request| validate_stream(request.url, request.headers, policy))
        .transpose()?;

    if let Some(audio) = audio.as_ref() {
        if video.url == audio.url {
            return Err(MediaError::AudioUrlDuplicate);
        }
        if video.headers != audio.headers {
            return Err(MediaError::AudioHeadersMismatch);
        }
    }

    Ok(ValidatedMedia { video, audio })
}

fn validate_stream(
    url: String,
    headers: BTreeMap<String, String>,
    policy: MediaPolicy,
) -> Result<ValidatedStream, MediaError> {
    let parsed = validate_url(&url, policy)?;
    let headers = validate_headers(headers, policy)?;
    Ok(ValidatedStream {
        url: parsed,
        headers,
    })
}

fn validate_url(input: &str, policy: MediaPolicy) -> Result<Url, MediaError> {
    if input.trim().is_empty() {
        return Err(MediaError::UrlRequired);
    }
    if input.len() > MAX_URL_BYTES {
        return Err(MediaError::UrlTooLong);
    }
    if input.trim() != input {
        return Err(MediaError::UrlInvalid);
    }

    let url = Url::parse(input).map_err(|_| MediaError::UrlInvalid)?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(MediaError::UrlUserInfo);
    }
    if url.fragment().is_some() {
        return Err(MediaError::UrlFragment);
    }

    match url.scheme() {
        "https" if !is_public_https_host(&url) => Err(MediaError::UrlHostNotPublic),
        "https" => Ok(url),
        "http"
            if policy.allows_loopback_http() && url.host().is_some() && is_loopback_host(&url) =>
        {
            Ok(url)
        }
        "http" if url.host().is_some() => Err(MediaError::UrlInsecure),
        "http" => Err(MediaError::UrlInvalid),
        _ => Err(MediaError::UrlScheme),
    }
}

fn is_public_https_host(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(host)) => normalize_public_dns_name(host).is_some(),
        Some(Host::Ipv4(address)) => is_public_ipv4(address),
        Some(Host::Ipv6(address)) => is_public_ipv6(address),
        None => false,
    }
}

fn is_loopback_host(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

fn validate_headers(
    headers: BTreeMap<String, String>,
    policy: MediaPolicy,
) -> Result<Vec<ValidatedHeader>, MediaError> {
    validate_header_entries(headers.into_iter().collect(), policy)
}

fn validate_header_entries(
    headers: Vec<(String, String)>,
    policy: MediaPolicy,
) -> Result<Vec<ValidatedHeader>, MediaError> {
    if headers.len() > MAX_HEADER_COUNT {
        return Err(MediaError::HeaderTooLarge);
    }

    let mut total_bytes = 0usize;
    let mut seen = HashSet::with_capacity(headers.len());
    let mut validated = Vec::with_capacity(headers.len());

    for (name, value) in headers {
        let canonical = canonical_header(&name).ok_or(MediaError::HeaderNotAllowed)?;

        if !seen.insert(canonical) {
            return Err(MediaError::HeaderDuplicate);
        }
        validate_header_value(canonical, &value)?;
        if canonical == "Origin" || canonical == "Referer" {
            validate_header_url(canonical, &value, policy)?;
        }

        total_bytes = total_bytes
            .checked_add(canonical.len() + 2 + value.len())
            .ok_or(MediaError::HeaderTooLarge)?;
        if total_bytes > MAX_HEADER_TOTAL_BYTES {
            return Err(MediaError::HeaderTooLarge);
        }

        validated.push(ValidatedHeader {
            name: canonical,
            value,
        });
    }

    validated.sort_by_key(|header| header.name);
    Ok(validated)
}

fn validate_header_value(name: &str, value: &str) -> Result<(), MediaError> {
    if value.is_empty() || value.trim() != value {
        return Err(MediaError::HeaderValueInvalid);
    }
    if value.len() > max_header_value_bytes(name) {
        return Err(MediaError::HeaderTooLarge);
    }
    if !value.bytes().all(|byte| (0x20..=0x7e).contains(&byte)) {
        return Err(MediaError::HeaderValueInvalid);
    }
    Ok(())
}

fn validate_header_url(name: &str, value: &str, policy: MediaPolicy) -> Result<(), MediaError> {
    let url = validate_url(value, policy).map_err(|_| MediaError::HeaderValueInvalid)?;
    if name == "Origin" && (url.path() != "/" || url.query().is_some()) {
        return Err(MediaError::HeaderValueInvalid);
    }
    Ok(())
}

fn canonical_header(name: &str) -> Option<&'static str> {
    ALLOWED_HEADERS.iter().find_map(|(lowercase, canonical)| {
        name.eq_ignore_ascii_case(lowercase).then_some(*canonical)
    })
}

fn max_header_value_bytes(name: &str) -> usize {
    match name {
        "Accept" => MAX_ACCEPT_BYTES,
        "Accept-Language" => MAX_ACCEPT_LANGUAGE_BYTES,
        "Origin" => MAX_ORIGIN_BYTES,
        "Referer" => MAX_REFERER_BYTES,
        "User-Agent" => MAX_USER_AGENT_BYTES,
        _ => MAX_HEADER_VALUE_BYTES,
    }
}

fn normalize_public_dns_name(host: &str) -> Option<String> {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty()
        || host.len() > 253
        || !host.contains('.')
        || host == "localhost"
        || host.ends_with(".localhost")
    {
        return None;
    }

    for label in host.split('.') {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return None;
        }
    }
    Some(host)
}

fn is_public_ipv4(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    !(a == 0
        || a == 10
        || a == 127
        || (a == 100 && (64..=127).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 192 && b == 0 && c == 2)
        || (a == 192 && b == 88 && c == 99)
        || (a == 192 && b == 168)
        || (a == 198 && (b == 18 || b == 19))
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
        || a >= 224)
}

fn is_public_ipv6(address: Ipv6Addr) -> bool {
    const GLOBAL_UNICAST_ALLOCATIONS: &[(u16, u16, u8)] = &[
        (0x2001, 0x0200, 23),
        (0x2001, 0x0400, 23),
        (0x2001, 0x0600, 23),
        (0x2001, 0x0800, 22),
        (0x2001, 0x0c00, 23),
        (0x2001, 0x0e00, 23),
        (0x2001, 0x1200, 23),
        (0x2001, 0x1400, 22),
        (0x2001, 0x1800, 23),
        (0x2001, 0x1a00, 23),
        (0x2001, 0x1c00, 22),
        (0x2001, 0x2000, 19),
        (0x2001, 0x4000, 23),
        (0x2001, 0x4200, 23),
        (0x2001, 0x4400, 23),
        (0x2001, 0x4600, 23),
        (0x2001, 0x4800, 23),
        (0x2001, 0x4a00, 23),
        (0x2001, 0x4c00, 23),
        (0x2001, 0x5000, 20),
        (0x2001, 0x8000, 19),
        (0x2001, 0xa000, 20),
        (0x2001, 0xb000, 20),
        (0x2003, 0x0000, 18),
        (0x2400, 0x0000, 12),
        (0x2410, 0x0000, 12),
        (0x2600, 0x0000, 12),
        (0x2610, 0x0000, 23),
        (0x2620, 0x0000, 23),
        (0x2630, 0x0000, 12),
        (0x2800, 0x0000, 12),
        (0x2a00, 0x0000, 12),
        (0x2a10, 0x0000, 12),
        (0x2c00, 0x0000, 12),
    ];

    let segments = address.segments();
    GLOBAL_UNICAST_ALLOCATIONS
        .iter()
        .any(|&(prefix, base, length)| {
            prefix_matches(segments, prefix, base, length)
                && !(segments[0] == 0x2001 && segments[1] == 0x0db8)
        })
}

fn prefix_matches(segments: [u16; 8], prefix: u16, base: u16, length: u8) -> bool {
    let first_remaining_bits = length.min(16);
    let first_mask = u16::MAX << (16 - first_remaining_bits);
    if (segments[0] & first_mask) != (prefix & first_mask) {
        return false;
    }
    if length <= 16 {
        return true;
    }
    let full_segments = usize::from(length / 16);
    let remaining_bits = length % 16;
    for segment in segments.iter().take(full_segments).skip(1) {
        if *segment != base {
            return false;
        }
    }

    if remaining_bits == 0 {
        return true;
    }

    let mask = u16::MAX << (16 - remaining_bits);
    (segments[full_segments] & mask) == (base & mask)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn request(url: &str, headers: &[(&str, &str)]) -> MediaLoadRequest {
        MediaLoadRequest {
            url: url.to_owned(),
            headers: headers
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
            audio: None,
        }
    }

    #[test]
    fn accepts_https_and_allowlisted_headers() {
        let media = validate_media(
            request(
                "https://media.example.invalid/file.mkv?expires=123",
                &[
                    ("Referer", "https://www.example.invalid/"),
                    ("User-Agent", "Doriya-Windows/0.1"),
                    ("Origin", "https://www.example.invalid"),
                ],
            ),
            MediaPolicy::strict(),
        )
        .expect("valid request");

        assert_eq!(
            media.url(),
            "https://media.example.invalid/file.mkv?expires=123"
        );
        assert_eq!(
            media.header_fields(),
            vec![
                "Origin: https://www.example.invalid".to_owned(),
                "Referer: https://www.example.invalid/".to_owned(),
                "User-Agent: Doriya-Windows/0.1".to_owned(),
            ]
        );
    }

    #[test]
    fn rejects_non_https_and_credentialed_urls() {
        let cases = [
            (
                "http://media.example.invalid/file.mkv",
                MediaError::UrlInsecure,
            ),
            ("file:///C:/secret.mkv", MediaError::UrlScheme),
            (
                "https://user:password@media.example.invalid/file.mkv",
                MediaError::UrlUserInfo,
            ),
            (
                "https://media.example.invalid/file.mkv#fragment",
                MediaError::UrlFragment,
            ),
            ("not a url", MediaError::UrlInvalid),
        ];

        for (url, expected) in cases {
            let error = validate_media(request(url, &[]), MediaPolicy::strict())
                .err()
                .expect("URL must be rejected");
            assert_eq!(error, expected);
        }
    }

    #[test]
    fn rejects_private_and_local_https_hosts() {
        for url in [
            "https://127.0.0.1/media.mkv",
            "https://10.0.0.8/media.mkv",
            "https://169.254.1.1/media.mkv",
            "https://[::1]/media.mkv",
            "https://[fd00::1]/media.mkv",
            "https://localhost/media.mkv",
            "https://media.localhost/media.mkv",
        ] {
            assert_eq!(
                validate_media(request(url, &[]), MediaPolicy::strict())
                    .err()
                    .expect("private HTTPS host must be rejected"),
                MediaError::UrlHostNotPublic,
                "unexpected result for {url}"
            );
        }
    }

    #[test]
    fn accepts_public_ip_literal_https_hosts() {
        for url in [
            "https://8.8.8.8/media.mkv",
            "https://[2606:4700:4700::1111]/media.mkv",
        ] {
            assert!(
                validate_media(request(url, &[]), MediaPolicy::strict()).is_ok(),
                "public HTTPS host must be accepted: {url}"
            );
        }
    }

    #[test]
    fn permits_loopback_http_only_with_explicit_policy() {
        let url = "http://127.0.0.1:19090/media.mkv";
        assert_eq!(
            validate_media(request(url, &[]), MediaPolicy::strict())
                .err()
                .expect("strict policy must reject"),
            MediaError::UrlInsecure
        );
        assert!(validate_media(request(url, &[]), MediaPolicy::allow_loopback_http()).is_ok());
        assert_eq!(
            validate_media(
                request("http://192.0.2.1/media.mkv", &[]),
                MediaPolicy::allow_loopback_http()
            )
            .err()
            .expect("non-loopback HTTP must stay blocked"),
            MediaError::UrlInsecure
        );
    }

    #[test]
    fn rejects_headers_outside_the_allowlist_and_injection() {
        let cases = [
            (vec![("Cookie", "SID=secret")], MediaError::HeaderNotAllowed),
            (
                vec![("Authorization", "Bearer secret")],
                MediaError::HeaderNotAllowed,
            ),
            (
                vec![("User-Agent", "safe\r\nX-Injected: yes")],
                MediaError::HeaderValueInvalid,
            ),
            (
                vec![("Referer", "javascript:alert(1)")],
                MediaError::HeaderValueInvalid,
            ),
            (
                vec![("User-Agent", " trailing")],
                MediaError::HeaderValueInvalid,
            ),
        ];

        for (headers, expected) in cases {
            let error = validate_media(
                request("https://media.example.invalid/file.mkv", &headers),
                MediaPolicy::strict(),
            )
            .err()
            .expect("header must be rejected");
            assert_eq!(error, expected);
        }
    }

    #[test]
    fn enforces_per_header_value_limits() {
        let cases = [
            (
                "Origin",
                "https://example.invalid/".to_owned() + &"a".repeat(600),
                512,
            ),
            (
                "Referer",
                "https://example.invalid/".to_owned() + &"a".repeat(2_100),
                2 * 1024,
            ),
            ("User-Agent", "a".repeat(513), 512),
            ("Accept", "a".repeat(513), 512),
            ("Accept-Language", "a".repeat(257), 256),
        ];

        for (name, value, _limit) in cases {
            assert_eq!(
                validate_media(
                    request("https://media.example.invalid/file.mkv", &[(name, &value)]),
                    MediaPolicy::strict()
                )
                .err()
                .expect("oversized header must be rejected"),
                MediaError::HeaderTooLarge,
                "unexpected result for {name}"
            );
        }
    }

    #[test]
    fn origin_must_be_an_origin_without_path_or_query() {
        for value in [
            "https://www.example.invalid/path",
            "https://www.example.invalid/?token=secret",
        ] {
            assert_eq!(
                validate_media(
                    request(
                        "https://media.example.invalid/file.mkv",
                        &[("Origin", value)]
                    ),
                    MediaPolicy::strict()
                )
                .err()
                .expect("non-origin Origin must fail"),
                MediaError::HeaderValueInvalid
            );
        }
    }

    #[test]
    fn rejects_case_insensitive_duplicate_headers() {
        let error = validate_media(
            request(
                "https://media.example.invalid/file.mkv",
                &[
                    ("Referer", "https://example.invalid/"),
                    ("referer", "https://example.invalid/"),
                ],
            ),
            MediaPolicy::strict(),
        )
        .err()
        .expect("duplicate header must be rejected");

        assert_eq!(error, MediaError::HeaderDuplicate);
    }

    #[test]
    fn limits_header_count_and_total_size() {
        let mut headers = BTreeMap::new();
        for (name, value) in [
            ("Accept", "a"),
            ("Accept-Language", "b"),
            ("Origin", "https://example.invalid"),
            ("Referer", "https://example.invalid/"),
            ("User-Agent", "c"),
        ] {
            headers.insert(name.to_owned(), value.to_owned());
        }
        let request = MediaLoadRequest {
            url: "https://media.example.invalid/file.mkv".to_owned(),
            headers: headers.clone(),
            audio: None,
        };
        assert!(validate_media(request, MediaPolicy::strict()).is_ok());

        headers.insert("X-Extra".to_owned(), "x".to_owned());
        let request = MediaLoadRequest {
            url: "https://media.example.invalid/file.mkv".to_owned(),
            headers,
            audio: None,
        };
        assert_eq!(
            validate_media(request, MediaPolicy::strict())
                .err()
                .expect("six headers must fail"),
            MediaError::HeaderTooLarge
        );
    }

    #[test]
    fn accepts_distinct_video_and_audio_streams_with_matching_headers() {
        let mut request = request(
            "https://media.example.invalid/video.mp4",
            &[("Referer", "https://www.example.invalid/")],
        );
        request.audio = Some(MediaStreamRequest {
            url: "https://media.example.invalid/audio.mp4".to_owned(),
            headers: request.headers.clone(),
        });

        let media = validate_media(request, MediaPolicy::strict()).expect("valid dual stream");

        assert_eq!(
            media.audio().map(ValidatedStream::url),
            Some("https://media.example.invalid/audio.mp4")
        );
        assert_eq!(
            media.audio().expect("audio stream").header_fields(),
            vec!["Referer: https://www.example.invalid/".to_owned()]
        );
    }

    #[test]
    fn rejects_duplicate_audio_url_and_mismatched_headers() {
        let url = "https://media.example.invalid/video.mp4";
        let mut duplicate = request(url, &[]);
        duplicate.audio = Some(MediaStreamRequest {
            url: url.to_owned(),
            headers: Default::default(),
        });
        assert_eq!(
            validate_media(duplicate, MediaPolicy::strict())
                .err()
                .expect("duplicate URL must fail"),
            MediaError::AudioUrlDuplicate
        );

        let mut mismatched = request(url, &[("User-Agent", "Doriya-Windows/0.1")]);
        mismatched.audio = Some(MediaStreamRequest {
            url: "https://media.example.invalid/audio.mp4".to_owned(),
            headers: [("User-Agent".to_owned(), "Doriya-Windows/0.2".to_owned())]
                .into_iter()
                .collect(),
        });
        assert_eq!(
            validate_media(mismatched, MediaPolicy::strict())
                .err()
                .expect("mismatched headers must fail"),
            MediaError::AudioHeadersMismatch
        );
    }

    #[test]
    fn compares_headers_after_canonical_normalization() {
        let mut request = request(
            "https://media.example.invalid/video.mp4",
            &[("Accept", "video/*"), ("user-agent", "Doriya-Windows/0.1")],
        );
        request.audio = Some(MediaStreamRequest {
            url: "https://media.example.invalid/audio.mp4".to_owned(),
            headers: [
                ("User-Agent".to_owned(), "Doriya-Windows/0.1".to_owned()),
                ("accept".to_owned(), "video/*".to_owned()),
            ]
            .into_iter()
            .collect(),
        });

        assert!(validate_media(request, MediaPolicy::strict()).is_ok());
    }

    #[test]
    fn loopback_http_never_accepts_remote_hosts() {
        for url in [
            "http://localhost.evil.test:19090/media.mkv",
            "http://192.0.2.1:19090/media.mkv",
            "http://[fd00::1]:19090/media.mkv",
        ] {
            assert!(validate_media(request(url, &[]), MediaPolicy::allow_loopback_http()).is_err());
        }
        assert!(
            validate_media(
                request("http://127.0.0.2:19090/media.mkv", &[]),
                MediaPolicy::allow_loopback_http()
            )
            .is_ok(),
            "all 127.0.0.0/8 addresses are loopback under the explicit debug policy"
        );
    }

    #[test]
    fn header_transport_sequence_rejects_malformed_or_duplicate_entries() {
        for fields in [
            vec!["Referer https://example.invalid/".to_owned()],
            vec!["Referer:  https://example.invalid/".to_owned()],
            vec![
                "Referer: https://example.invalid/".to_owned(),
                "referer: https://example.invalid/".to_owned(),
            ],
            vec!["X-Unknown: value".to_owned()],
            vec!["".to_owned()],
        ] {
            assert!(
                validate_header_field_sequence(&fields, MediaPolicy::strict()).is_err(),
                "{fields:?}"
            );
        }

        assert!(validate_header_field_sequence(
            &["User-Agent: Doriya-Windows/0.1".to_owned()],
            MediaPolicy::strict()
        )
        .is_ok());
    }
}
