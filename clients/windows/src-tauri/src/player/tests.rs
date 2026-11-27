//! Cross-module contracts that must hold before the player is declared in
//! `lib.rs`. The crate-level harness discovers this test target explicitly.

use crate::player::ipc::{
    command_allowed, command_allowed_with_policy, GuardedConnection, IpcConnection, IpcError,
    IpcReply,
};
use crate::player::media::{
    validate_media, MediaLoadRequest, MediaPolicy, MediaStreamRequest, ValidatedMedia,
};
use crate::player::state::{
    PlaybackCommand, PlaybackMetrics, PlayerError, PlayerState, PlayerStateMachine,
};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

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

fn command_allowed_value(command: &Value) -> bool {
    command_allowed(command.as_array().expect("command must be an array"))
}

fn validated(url: &str, headers: &[(&str, &str)]) -> ValidatedMedia {
    validate_media(request(url, headers), MediaPolicy::strict()).expect("valid media")
}

fn ready_machine() -> PlayerStateMachine {
    let mut machine = PlayerStateMachine::new();
    machine.begin_start();
    machine.mark_ready();
    machine
}

fn media_loaded_machine() -> PlayerStateMachine {
    let mut machine = ready_machine();
    machine.begin_open(1_000, false);
    machine.apply_event(crate::player::ipc::MpvEvent::StartFile);
    machine.apply_event(crate::player::ipc::MpvEvent::FileLoaded);
    machine.update_metrics(PlaybackMetrics {
        position_seconds: Some(12.5),
        duration_seconds: Some(120.0),
        paused: Some(false),
        volume: Some(80.0),
    });
    machine
}

#[test]
fn media_and_ipc_contracts_agree_on_header_and_url_boundaries() {
    let media = validated(
        "https://media.example.invalid/video.mkv",
        &[
            ("Referer", "https://www.example.invalid/watch"),
            ("User-Agent", "Doriya-Windows/0.1"),
        ],
    );
    assert_eq!(media.header_fields().len(), 2);
    assert!(command_allowed_value(&json!(["loadfile", media.url()])));
    assert!(command_allowed_value(&json!([
        "set_property",
        "http-header-fields",
        media.header_fields()
    ])));
    assert!(command_allowed_value(&json!([
        "set_property",
        "http-header-fields",
        []
    ])));
    let commands = crate::player::load_commands(&media);
    assert_eq!(
        commands.headers(),
        &json!([
            "set_property",
            "http-header-fields",
            [
                "Referer: https://www.example.invalid/watch",
                "User-Agent: Doriya-Windows/0.1"
            ]
        ])
    );
    assert_eq!(commands.pause(), &json!(["set_property", "pause", true]));
    assert_eq!(commands.load(), &json!(["loadfile", media.url()]));
    assert!(commands.audio().is_none());
    let dual = MediaLoadRequest {
        url: "https://media.example.invalid/video.mp4".to_owned(),
        headers: [(
            "Referer".to_owned(),
            "https://video.example.invalid/".to_owned(),
        )]
        .into_iter()
        .collect(),
        audio: Some(MediaStreamRequest {
            url: "https://media.example.invalid/audio.mp4".to_owned(),
            headers: [(
                "Referer".to_owned(),
                "https://audio.example.invalid/".to_owned(),
            )]
            .into_iter()
            .collect(),
        }),
    };
    let dual = validate_media(dual, MediaPolicy::strict()).expect("dual media");
    let dual_commands = crate::player::load_commands(&dual);
    let (audio_headers, audio) = dual_commands.audio().expect("audio commands");
    assert_eq!(
        audio_headers,
        &json!([
            "set_property",
            "http-header-fields",
            ["Referer: https://audio.example.invalid/"]
        ])
    );
    assert_eq!(
        audio,
        &json!([
            "audio-add",
            "https://media.example.invalid/audio.mp4",
            "select"
        ])
    );
    assert_eq!(
        crate::player::media_command_plan(&dual).commands(),
        &[
            json!([
                "set_property",
                "http-header-fields",
                ["Referer: https://video.example.invalid/"]
            ]),
            json!(["set_property", "pause", true]),
            json!(["loadfile", "https://media.example.invalid/video.mp4"]),
            json!([
                "set_property",
                "http-header-fields",
                ["Referer: https://audio.example.invalid/"]
            ]),
            json!([
                "audio-add",
                "https://media.example.invalid/audio.mp4",
                "select"
            ]),
        ]
    );
    crate::player::media_commands_allowed(&dual, MediaPolicy::strict())
        .expect("distinct per-stream headers are allowed");
    crate::player::media_commands_allowed(&media, MediaPolicy::strict())
        .expect("validated media commands");
    assert_eq!(
        crate::player::media_command_plan(&media).commands(),
        &[
            json!([
                "set_property",
                "http-header-fields",
                [
                    "Referer: https://www.example.invalid/watch",
                    "User-Agent: Doriya-Windows/0.1"
                ]
            ]),
            json!(["set_property", "pause", true]),
            json!(["loadfile", media.url()]),
        ]
    );
    assert!(command_allowed_value(&json!([
        "audio-add",
        "https://media.example.invalid/audio.m4a",
        "select"
    ])));

    for forbidden in [
        json!(["set_property", "http-header-fields", ["Cookie: SID=secret"]]),
        json!(["set_property", "input-ipc-server", r"\\.\pipe\x"]),
        json!(["loadfile", "file:///C:/secret.mkv"]),
        json!(["get_property", "metadata"]),
    ] {
        assert!(!command_allowed_value(&forbidden), "{forbidden}");
    }
}

#[test]
fn server_urls_with_no_header_remain_valid_but_reject_private_literals() {
    assert!(validated("https://media.example.invalid/stream", &[])
        .header_fields()
        .is_empty());
    assert!(validate_media(
        request("https://127.0.0.1/stream", &[]),
        MediaPolicy::strict()
    )
    .is_err());
}

#[test]
fn direct_http_requires_explicit_debug_policy_and_loopback_only() {
    let media = validate_media(
        request("http://127.0.0.1:19090/media.mp4", &[]),
        MediaPolicy::allow_loopback_http(),
    )
    .expect("debug loopback URL");
    assert_eq!(media.url_scheme(), "http");
    assert!(!command_allowed_value(&json!(["loadfile", media.url()])));
    let command = json!(["loadfile", media.url()]);
    assert!(command_allowed_with_policy(
        command.as_array().expect("command array"),
        MediaPolicy::allow_loopback_http()
    ));
    crate::player::media_commands_allowed(&media, MediaPolicy::allow_loopback_http())
        .expect("explicit loopback debug commands");
    assert!(crate::player::media_commands_allowed(&media, MediaPolicy::strict()).is_err());
    assert!(validate_media(
        request("http://media.example.invalid/media.mp4", &[]),
        MediaPolicy::allow_loopback_http()
    )
    .is_err());
}

#[test]
fn strict_url_and_header_limits_match_the_protocol_surface() {
    let mut audio_request = request(
        "https://media.example.invalid/video.mp4",
        &[("Referer", "https://www.example.invalid/")],
    );
    audio_request.audio = Some(MediaStreamRequest {
        url: "https://media.example.invalid/audio.mp4".to_owned(),
        headers: audio_request.headers.clone(),
    });
    let media = validate_media(audio_request, MediaPolicy::strict()).expect("dual stream");
    assert_eq!(
        media.audio().map(|stream| stream.url_scheme()),
        Some("https")
    );
    assert_eq!(
        media.audio().map(|stream| stream.header_fields().len()),
        Some(1)
    );
}

#[test]
fn diagnostic_probe_has_a_read_only_separate_surface() {
    let command = json!(["get_property", "video-codec"]);
    assert!(!command_allowed_value(&command));
    assert!(crate::player::diagnostic_command_allowed(
        command.as_array().expect("command array"),
        MediaPolicy::strict()
    ));
    assert!(!crate::player::diagnostic_command_allowed(
        json!(["set_property", "video-codec", "h264"])
            .as_array()
            .expect("command array"),
        MediaPolicy::strict()
    ));
}

#[test]
fn command_intents_are_consumed_only_after_runtime_acknowledgement() {
    let mut machine = media_loaded_machine();
    machine
        .control(PlaybackCommand::SeekRelativeMillis(1_500))
        .expect("seek intent");
    machine
        .control(PlaybackCommand::SetVolume(70))
        .expect("volume intent");

    // State remains unchanged until metrics are refreshed by a successful IPC
    // response.
    assert_eq!(machine.snapshot().position_seconds, Some(12.5));
    assert_eq!(machine.snapshot().volume, Some(80.0));
    assert_eq!(machine.take_pending_seek_millis(), Some(1_500));
    assert_eq!(machine.take_pending_volume(), Some(70));
}

#[test]
fn playback_state_projection_never_reports_playing_before_file_loaded() {
    let mut machine = ready_machine();
    machine.begin_open(10, true);
    machine.apply_event(crate::player::ipc::MpvEvent::StartFile);
    let snapshot = machine.tick(20);
    assert_eq!(snapshot.state, PlayerState::Opening);
    assert!(!snapshot.media_loaded);
    assert!(snapshot.process_alive);

    machine.apply_event(crate::player::ipc::MpvEvent::FileLoaded);
    let snapshot = machine.tick(21);
    assert_eq!(snapshot.state, PlayerState::Playing);
    assert!(snapshot.media_loaded);
}

#[test]
fn seek_volume_and_control_values_are_bounded() {
    let mut machine = media_loaded_machine();
    assert_eq!(
        machine.control(PlaybackCommand::SeekRelativeMillis(86_400_001)),
        Err(PlayerError::InvalidCommand)
    );
    assert_eq!(
        machine.control(PlaybackCommand::SetVolume(131)),
        Err(PlayerError::InvalidCommand)
    );

    machine
        .control(PlaybackCommand::Pause)
        .expect("pause is valid");
    assert_eq!(machine.snapshot().state, PlayerState::Paused);
    machine
        .control(PlaybackCommand::TogglePause)
        .expect("toggle is valid");
    assert_eq!(machine.snapshot().state, PlayerState::Playing);
}

#[test]
fn guarded_ipc_adapter_rejects_unknown_values_before_delegate_call() {
    struct CountingIpc(Arc<AtomicUsize>);

    impl IpcConnection for CountingIpc {
        fn request(&mut self, _request_id: u64, _command: &[Value]) -> Result<IpcReply, IpcError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(IpcReply {
                data: None,
                events: Vec::new(),
            })
        }

        fn notify(&mut self, _command: &[Value]) -> Result<(), IpcError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    let calls = Arc::new(AtomicUsize::new(0));
    let mut guarded = GuardedConnection::new(CountingIpc(Arc::clone(&calls)));
    assert!(matches!(
        guarded.request(1, &[json!("run"), json!("cmd")]),
        Err(IpcError::Rejected)
    ));
    assert!(matches!(
        guarded.notify(&[json!("set_property"), json!("script-opts"), json!("x")]),
        Err(IpcError::Rejected)
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}
