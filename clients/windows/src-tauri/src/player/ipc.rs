//! Strict JSON IPC framing for the mpv sidecar.
//!
//! The parser keeps only the small event vocabulary the player needs. Other
//! mpv events may contain filenames, titles or URLs, so their payloads are
//! discarded rather than retained in an error or diagnostic value.

use std::io::{BufRead, BufReader, Read, Write};

use serde_json::{json, Value};

use crate::player::media::{
    ipc_load_url_allowed, validate_header_field_sequence, MediaPolicy, MAX_HEADER_COUNT,
};

pub const MAX_IPC_LINE_BYTES: usize = 64 * 1024;
pub const MAX_IPC_EVENTS_PER_REQUEST: usize = 128;

/// The fixed command allowlist accepted by the production IPC boundary.
///
/// This list is deliberately narrower than mpv's command surface. In
/// particular, it contains no command that can load scripts, add external
/// files, change network policy or expose raw properties.
pub const ALLOWED_COMMANDS: &[&str] = &[
    "audio-add",
    "get_property",
    "loadfile",
    "quit",
    "seek",
    "set_property",
    "stop",
    "sub-add",
];

/// Properties that may be read through `get_property`.
pub const ALLOWED_READ_PROPERTIES: &[&str] = &[
    "duration",
    "mpv-version",
    "pause",
    "seeking",
    "time-pos",
    "track-list",
    "track-list/count",
    "volume",
];

/// Properties reserved for an explicitly separate diagnostic probe.
///
/// The normal runtime allowlist above deliberately remains narrow. A probe
/// can opt into these read-only fields after proving the sidecar identity.
#[cfg(test)]
pub const DIAGNOSTIC_READ_PROPERTIES: &[&str] = &[
    "audio-codec-name",
    "audio-params/channel-count",
    "audio-pts",
    "current-tracks/audio/codec",
    "current-tracks/sub/codec",
    "current-tracks/video/codec-profile",
    "height",
    "hwdec-current",
    "video-codec",
    "video-frame-info/picture-type",
    "video-params/pixelformat",
    "width",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IpcError {
    Io,
    Timeout,
    Protocol,
    Rejected,
    Closed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EndFileReason {
    Eof,
    Stop,
    Quit,
    Error,
    Redirect,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MpvEvent {
    StartFile,
    FileLoaded,
    EndFile(EndFileReason),
}

pub struct IpcReply {
    pub data: Option<Value>,
    pub events: Vec<MpvEvent>,
}

pub trait IpcConnection: Send {
    fn request(&mut self, request_id: u64, command: &[Value]) -> Result<IpcReply, IpcError>;

    fn notify(&mut self, command: &[Value]) -> Result<(), IpcError>;
}

/// A narrow adapter that enforces the allowlist even when the underlying
/// transport is supplied by tests or a later runtime implementation.
pub struct GuardedConnection<C> {
    inner: C,
    policy: MediaPolicy,
}

impl<C> GuardedConnection<C> {
    #[cfg(test)]
    pub fn new(inner: C) -> Self {
        Self::with_policy(inner, MediaPolicy::strict())
    }

    pub fn with_policy(inner: C, policy: MediaPolicy) -> Self {
        Self { inner, policy }
    }
}

impl<C: IpcConnection> IpcConnection for GuardedConnection<C> {
    fn request(&mut self, request_id: u64, command: &[Value]) -> Result<IpcReply, IpcError> {
        if request_id == 0 || !command_allowed_with_policy(command, self.policy) {
            return Err(IpcError::Rejected);
        }
        self.inner.request(request_id, command)
    }

    fn notify(&mut self, command: &[Value]) -> Result<(), IpcError> {
        if !command_allowed_with_policy(command, self.policy) {
            return Err(IpcError::Rejected);
        }
        self.inner.notify(command)
    }
}

/// Returns whether a command is safe to send through `JsonPipe`.
///
/// The validation is structural: `get_property` and `set_property` must name
/// an allowlisted property, while all other commands must have exactly the
/// arity expected by the pure state/runtime layer.
pub fn command_allowed(command: &[Value]) -> bool {
    command_allowed_with_policy(command, MediaPolicy::strict())
}

/// Returns whether a command is safe for a media policy. The only policy
/// difference is the explicit loopback HTTP debug allowance for media URLs.
pub fn command_allowed_with_policy(command: &[Value], policy: MediaPolicy) -> bool {
    command_allowed_with_properties(command, policy, ALLOWED_READ_PROPERTIES)
}

/// Returns whether a command is safe for the separate diagnostic probe
/// surface. This is read-only and does not widen the runtime allowlist.
#[cfg(test)]
pub fn command_allowed_with_diagnostics(command: &[Value], policy: MediaPolicy) -> bool {
    let mut properties = ALLOWED_READ_PROPERTIES.to_vec();
    properties.extend_from_slice(DIAGNOSTIC_READ_PROPERTIES);
    command_allowed_with_properties(command, policy, &properties)
}

fn command_allowed_with_properties(
    command: &[Value],
    policy: MediaPolicy,
    read_properties: &[&str],
) -> bool {
    let Some(name) = command.first().and_then(Value::as_str) else {
        return false;
    };
    if !ALLOWED_COMMANDS.contains(&name) {
        return false;
    }

    match name {
        "get_property" => {
            command.len() == 2
                && command
                    .get(1)
                    .and_then(Value::as_str)
                    .is_some_and(|property| read_properties.contains(&property))
        }
        "set_property" => {
            let Some(property) = command.get(1).and_then(Value::as_str) else {
                return false;
            };
            match property {
                // `http-header-fields` is deliberately not a generic write
                // property; it is handled only by the arm below.
                "pause" => command.len() == 3 && command.get(2).is_some_and(Value::is_boolean),
                "volume" => {
                    command.len() == 3
                        && command
                            .get(2)
                            .and_then(Value::as_f64)
                            .is_some_and(|volume| {
                                volume.is_finite() && (0.0..=130.0).contains(&volume)
                            })
                }
                "http-header-fields" => {
                    command.len() == 3
                        && header_field_arguments(command.get(2)).is_some_and(|fields| {
                            validate_header_field_sequence(&fields, policy).is_ok()
                        })
                }
                "sid" => {
                    command.len() == 3
                        && command.get(2).is_some_and(|value| {
                            value.as_str() == Some("no")
                                || value.as_i64().is_some_and(|sid| sid > 0)
                        })
                }
                _ => false,
            }
        }
        "loadfile" => {
            command.len() == 2
                && command
                    .get(1)
                    .and_then(Value::as_str)
                    .is_some_and(|target| valid_load_target(target, policy))
        }
        "audio-add" => {
            command.len() == 3
                && command
                    .get(1)
                    .and_then(Value::as_str)
                    .is_some_and(|target| valid_load_target(target, policy))
                && command.get(2).and_then(Value::as_str) == Some("select")
        }
        "seek" => {
            command.len() == 3
                && command
                    .get(1)
                    .and_then(Value::as_f64)
                    .is_some_and(|seconds| seconds.is_finite() && seconds.abs() <= 86_400.0)
                && matches!(
                    command.get(2).and_then(Value::as_str),
                    Some("relative" | "absolute+exact")
                )
        }
        "sub-add" => {
            command.len() == 3
                && command
                    .get(1)
                    .and_then(Value::as_str)
                    .is_some_and(|target| valid_subtitle_target(target, policy))
                && command.get(2).and_then(Value::as_str) == Some("select")
        }
        "stop" | "quit" => command.len() == 1,
        _ => false,
    }
}

fn valid_load_target(target: &str, policy: MediaPolicy) -> bool {
    ipc_load_url_allowed(target, policy)
}

fn valid_subtitle_target(target: &str, policy: MediaPolicy) -> bool {
    if !ipc_load_url_allowed(target, policy) {
        return false;
    }
    let Ok(url) = url::Url::parse(target) else {
        return false;
    };
    url.query().is_none() && subtitle_capability_path(url.path())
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

fn header_field_arguments(value: Option<&Value>) -> Option<Vec<String>> {
    let values = value?.as_array()?;
    if values.len() > MAX_HEADER_COUNT {
        return None;
    }
    values
        .iter()
        .map(|value| value.as_str().map(str::to_owned))
        .collect()
}

pub struct JsonPipe {
    reader: BufReader<Box<dyn Read + Send>>,
    writer: Box<dyn Write + Send>,
    policy: MediaPolicy,
}

impl JsonPipe {
    #[cfg(test)]
    pub fn from_parts(reader: Box<dyn Read + Send>, writer: Box<dyn Write + Send>) -> Self {
        Self::from_parts_with_policy(reader, writer, MediaPolicy::strict())
    }

    pub fn from_parts_with_policy(
        reader: Box<dyn Read + Send>,
        writer: Box<dyn Write + Send>,
        policy: MediaPolicy,
    ) -> Self {
        Self {
            reader: BufReader::new(reader),
            writer,
            policy,
        }
    }

    fn write_message(&mut self, value: &Value) -> Result<(), IpcError> {
        let mut encoded = serde_json::to_vec(value).map_err(|_| IpcError::Protocol)?;
        encoded.push(b'\n');
        self.writer.write_all(&encoded).map_err(|_| IpcError::Io)?;
        self.writer.flush().map_err(|_| IpcError::Io)
    }

    fn read_line(&mut self) -> Result<Vec<u8>, IpcError> {
        let mut line = Vec::new();
        let read = {
            let mut limited = (&mut self.reader).take((MAX_IPC_LINE_BYTES + 1) as u64);
            limited
                .read_until(b'\n', &mut line)
                .map_err(|_| IpcError::Io)?
        };
        if read == 0 {
            return Err(IpcError::Closed);
        }
        if read > MAX_IPC_LINE_BYTES || !line.ends_with(b"\n") {
            return Err(IpcError::Protocol);
        }
        Ok(line)
    }
}

impl IpcConnection for JsonPipe {
    fn request(&mut self, request_id: u64, command: &[Value]) -> Result<IpcReply, IpcError> {
        if request_id == 0 || !command_allowed_with_policy(command, self.policy) {
            return Err(IpcError::Rejected);
        }
        self.write_message(&json!({
            "command": command,
            "request_id": request_id,
        }))?;

        let mut events = Vec::new();
        loop {
            let line = self.read_line()?;
            match parse_mpv_message(&line, request_id)? {
                ParsedIpcMessage::Event(event) => {
                    if events.len() >= MAX_IPC_EVENTS_PER_REQUEST {
                        return Err(IpcError::Protocol);
                    }
                    events.push(event);
                }
                ParsedIpcMessage::Ignored => {}
                ParsedIpcMessage::Response(data) => {
                    return Ok(IpcReply { data, events });
                }
            }
        }
    }

    fn notify(&mut self, command: &[Value]) -> Result<(), IpcError> {
        if !command_allowed_with_policy(command, self.policy) {
            return Err(IpcError::Rejected);
        }
        self.write_message(&json!({ "command": command }))
    }
}

#[derive(Debug, PartialEq)]
enum ParsedIpcMessage {
    Event(MpvEvent),
    Ignored,
    Response(Option<Value>),
}

fn parse_mpv_message(line: &[u8], expected_request_id: u64) -> Result<ParsedIpcMessage, IpcError> {
    let value: Value = serde_json::from_slice(line).map_err(|_| IpcError::Protocol)?;
    let object = value.as_object().ok_or(IpcError::Protocol)?;

    if let Some(event) = object.get("event").and_then(Value::as_str) {
        return match event {
            "start-file" => Ok(ParsedIpcMessage::Event(MpvEvent::StartFile)),
            "file-loaded" => Ok(ParsedIpcMessage::Event(MpvEvent::FileLoaded)),
            "end-file" => {
                let reason = match object.get("reason").and_then(Value::as_str) {
                    Some("eof") => EndFileReason::Eof,
                    Some("stop") => EndFileReason::Stop,
                    Some("quit") => EndFileReason::Quit,
                    Some("error") => EndFileReason::Error,
                    Some("redirect") => EndFileReason::Redirect,
                    _ => EndFileReason::Unknown,
                };
                Ok(ParsedIpcMessage::Event(MpvEvent::EndFile(reason)))
            }
            // Event payloads can contain media metadata. Ignore all unrelated events.
            _ => Ok(ParsedIpcMessage::Ignored),
        };
    }

    let request_id = object
        .get("request_id")
        .and_then(Value::as_u64)
        .ok_or(IpcError::Protocol)?;
    if request_id == 0 || request_id != expected_request_id {
        return Err(IpcError::Protocol);
    }

    match object.get("error").and_then(Value::as_str) {
        Some("success") => Ok(ParsedIpcMessage::Response(Some(
            object.get("data").cloned().unwrap_or(Value::Null),
        ))),
        Some("property unavailable") => Ok(ParsedIpcMessage::Response(None)),
        Some(_) => Err(IpcError::Rejected),
        None => Err(IpcError::Protocol),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allowed(command: &Value) -> bool {
        command_allowed(command.as_array().expect("command must be an array"))
    }

    #[test]
    fn parses_playback_events_without_exposing_event_payloads() {
        let start = br#"{"event":"start-file","playlist_entry_id":7}
"#;
        let loaded = br#"{"event":"file-loaded","playlist_entry_id":7}
"#;
        let ended = br#"{"event":"end-file","reason":"error","error":"secret"}
"#;
        assert!(matches!(
            parse_mpv_message(start, 7),
            Ok(ParsedIpcMessage::Event(MpvEvent::StartFile))
        ));
        assert!(matches!(
            parse_mpv_message(loaded, 7),
            Ok(ParsedIpcMessage::Event(MpvEvent::FileLoaded))
        ));
        assert!(matches!(
            parse_mpv_message(ended, 7),
            Ok(ParsedIpcMessage::Event(MpvEvent::EndFile(
                EndFileReason::Error
            )))
        ));
    }

    #[test]
    fn parses_the_matching_response() {
        let response = br#"{"request_id":7,"error":"success","data":{"ok":true}}
"#;
        let parsed = match parse_mpv_message(response, 7).expect("valid response") {
            ParsedIpcMessage::Response(value) => value,
            ParsedIpcMessage::Event(_) => panic!("expected a response"),
            ParsedIpcMessage::Ignored => panic!("expected a response"),
        };
        assert_eq!(parsed, Some(json!({"ok": true})));
    }

    #[test]
    fn parses_success_without_data_as_null() {
        let response = br#"{"request_id":10,"error":"success"}
"#;
        let parsed = match parse_mpv_message(response, 10).expect("valid response") {
            ParsedIpcMessage::Response(value) => value,
            ParsedIpcMessage::Event(_) => panic!("expected a response"),
            ParsedIpcMessage::Ignored => panic!("expected a response"),
        };
        assert_eq!(parsed, Some(Value::Null));
    }

    #[test]
    fn rejects_error_response_without_echoing_mpv_data() {
        let response = br#"{"request_id":11,"error":"loading failed","data":"secret"}
"#;
        assert_eq!(parse_mpv_message(response, 11), Err(IpcError::Rejected));
    }

    #[test]
    fn distinguishes_an_unavailable_property_from_a_rejection() {
        let response = br#"{"request_id":13,"error":"property unavailable","data":null}
"#;
        assert_eq!(
            parse_mpv_message(response, 13),
            Ok(ParsedIpcMessage::Response(None))
        );
    }

    #[test]
    fn rejects_malformed_and_wrong_request_responses() {
        let malformed = b"not json\n";
        let wrong_id = br#"{"request_id":99,"error":"success","data":null}
"#;
        let missing_error = br#"{"request_id":12,"data":null}
"#;

        assert_eq!(parse_mpv_message(malformed, 12), Err(IpcError::Protocol));
        assert_eq!(parse_mpv_message(wrong_id, 12), Err(IpcError::Protocol));
        assert_eq!(
            parse_mpv_message(missing_error, 12),
            Err(IpcError::Protocol)
        );
    }

    #[test]
    fn ignores_unrelated_events_but_rejects_invalid_objects() {
        let unrelated = br#"{"event":"property-change","name":"pause","data":false}
"#;
        let invalid = br#"{"data":false}
"#;

        assert!(matches!(
            parse_mpv_message(unrelated, 12),
            Ok(ParsedIpcMessage::Ignored)
        ));
        assert_eq!(parse_mpv_message(invalid, 12), Err(IpcError::Protocol));
    }

    #[test]
    fn command_allowlist_rejects_generic_and_mutating_escape_hatches() {
        for command in [
            json!(["run", "powershell"]),
            json!(["script-message", "x"]),
            json!(["get_property", "metadata"]),
            json!(["set_property", "http-header-fields", ["Cookie: x"]]),
            json!(["set_property", "script-opts", "x"]),
            json!(["loadfile", "file:///C:/secret"]),
            json!(["loadfile", "http://example.com/video.mkv"]),
        ] {
            assert!(!allowed(&command), "{command}");
        }
    }

    #[test]
    fn command_allowlist_accepts_only_expected_shapes() {
        for command in [
            json!(["stop"]),
            json!(["quit"]),
            json!(["get_property", "pause"]),
            json!(["set_property", "pause", true]),
            json!(["seek", 5.0, "relative"]),
            json!(["seek", 42.0, "absolute+exact"]),
            json!(["loadfile", "https://media.example.invalid/video.mkv"]),
            json!([
                "audio-add",
                "https://media.example.invalid/audio.m4a",
                "select"
            ]),
            json!([
                "sub-add",
                "https://media.example.invalid/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/subtitle.vtt",
                "select"
            ]),
            json!(["set_property", "sid", "no"]),
            json!(["set_property", "sid", 2]),
        ] {
            assert!(allowed(&command), "{command}");
        }
        assert!(!allowed(&json!(["seek", f64::NAN, "relative"])));
        assert!(!allowed(&json!(["stop", "extra"])));
        assert!(!allowed(&json!(["loadfile", "https://[::1]/secret"])));
        assert!(!allowed(&json!(["seek", 1.0, "absolute"])));
        assert!(!allowed(&json!([
            "loadfile",
            "http://media.example/video.mp4"
        ])));
        assert!(!allowed(&json!([
            "loadfile",
            "http://localhost.evil.test/video.mp4"
        ])));
        assert!(!allowed(&json!(["loadfile", "http://127.0.0.2/video.mp4"])));
    }

    #[test]
    fn subtitle_and_sid_shapes_are_narrow() {
        for command in [
            json!([
                "sub-add",
                "https://media.example.invalid/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/subtitle.vtt",
                "select",
                "extra"
            ]),
            json!([
                "sub-add",
                "https://media.example.invalid/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/subtitle.vtt",
                "auto",
            ]),
            json!([
                "sub-add",
                "file:///C:/secret.vtt",
                "select"
            ]),
            json!([
                "sub-add",
                "https://media.example.invalid/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/other.vtt",
                "select"
            ]),
            json!(["set_property", "sid", 0]),
            json!(["set_property", "sid", -1]),
            json!(["set_property", "sid", "yes"]),
            json!(["set_property", "sub-file", "https://evil.example/x.vtt"]),
            json!(["run", "sub-add"]),
        ] {
            assert!(!allowed(&command), "{command}");
        }
    }

    #[test]
    fn headers_are_a_dedicated_structured_property() {
        for command in [
            json!([
                "set_property",
                "http-header-fields",
                [
                    "Referer: https://www.example.invalid/watch",
                    "User-Agent: Doriya-Windows/0.1"
                ]
            ]),
            json!(["set_property", "http-header-fields", []]),
        ] {
            assert!(allowed(&command), "{command}");
        }

        for command in [
            json!([
                "set_property",
                "http-header-fields",
                ["Cookie: session=secret"]
            ]),
            json!([
                "set_property",
                "http-header-fields",
                "Referer: https://www.example.invalid/"
            ]),
            json!(["set_property", "http-header-fields", [["Referer", "x"]]]),
            json!(["set_property", "pause", "true"]),
            json!(["set_property", "volume", 131]),
        ] {
            assert!(!allowed(&command), "{command}");
        }
    }

    #[test]
    fn loopback_http_requires_the_explicit_policy_at_the_ipc_boundary() {
        let command = json!(["loadfile", "http://127.0.0.1:19090/media.mp4"]);
        let command = command.as_array().expect("command array");
        assert!(!command_allowed(command));
        assert!(command_allowed_with_policy(
            command,
            MediaPolicy::allow_loopback_http()
        ));

        let remote = json!(["loadfile", "http://media.example.invalid/media.mp4"]);
        assert!(!command_allowed_with_policy(
            remote.as_array().expect("command array"),
            MediaPolicy::allow_loopback_http()
        ));
    }

    #[test]
    fn guarded_connection_rejects_before_the_underlying_transport() {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));

        struct CountingConnection(std::sync::Arc<std::sync::atomic::AtomicUsize>);

        impl IpcConnection for CountingConnection {
            fn request(
                &mut self,
                _request_id: u64,
                _command: &[Value],
            ) -> Result<IpcReply, IpcError> {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(IpcReply {
                    data: None,
                    events: Vec::new(),
                })
            }

            fn notify(&mut self, _command: &[Value]) -> Result<(), IpcError> {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            }
        }

        let mut pipe = GuardedConnection::new(CountingConnection(calls.clone()));
        assert!(matches!(
            pipe.request(1, &[json!("run"), json!("cmd")]),
            Err(IpcError::Rejected)
        ));
        assert!(matches!(
            pipe.notify(&[json!("set_property"), json!("script-opts"), json!("x")]),
            Err(IpcError::Rejected)
        ));
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);

        pipe.request(1, &[json!("get_property"), json!("pause")])
            .expect("allowlisted request");
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn writer_failures_are_classified_as_io_not_protocol_errors() {
        struct FailingWriter;

        impl Write for FailingWriter {
            fn write(&mut self, _buffer: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "closed test pipe",
                ))
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let mut pipe = JsonPipe::from_parts(Box::new(std::io::empty()), Box::new(FailingWriter));
        assert_eq!(pipe.notify(&[json!("stop")]), Err(IpcError::Io));
    }
}
