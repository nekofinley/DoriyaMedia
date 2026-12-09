//! Bounded process lifecycle for an isolated mpv sidecar.
//!
//! The runtime accepts only a pinned, absolute executable and a validated
//! `--wid` target. It owns the pipe/process/Job Object lifetime and delegates
//! every JSON message to the production `player::ipc` boundary. It deliberately
//! does not own tickets, media refresh, progress, playback state, or HWND
//! creation.

use std::env;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::mpsc::{self, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

use crate::player::ipc::{
    EndFileReason, GuardedConnection, IpcConnection, IpcError, IpcReply, JsonPipe, MpvEvent,
};
use crate::player::media::{MediaPolicy, ValidatedMedia};
use crate::player::media_commands_allowed;

use super::windows_security::{
    current_user_session_id, current_user_sid, verify_process_identity, verify_process_sandbox,
    AppContainerProfile, JobObject, NamedPipeServer, PipeError, ProcessSandbox, SidecarChild,
};

pub const MPV_STARTUP_TIMEOUT: Duration = Duration::from_secs(15);
pub const MPV_IPC_TIMEOUT: Duration = Duration::from_secs(5);
pub const MPV_MEDIA_OPEN_TIMEOUT: Duration = Duration::from_secs(30);
pub const MPV_GRACEFUL_EXIT_TIMEOUT: Duration = Duration::from_millis(1500);
pub const MPV_FORCED_EXIT_TIMEOUT: Duration = Duration::from_secs(2);

const PIPE_NAME_PREFIX: &str = r"\\.\pipe\doriya-w2-mpv-";
const MEDIA_OPEN_POLL_INTERVAL: Duration = Duration::from_millis(25);
const MAX_SEEK_SECONDS: f64 = 86_400.0;
const SIDECAR_ENV_ALLOWLIST: &[&str] = &[
    "ALLUSERSPROFILE",
    "APPDATA",
    "COMMONPROGRAMFILES",
    "COMMONPROGRAMFILES(X86)",
    "COMMONPROGRAMW6432",
    "COMSPEC",
    "HOMEDRIVE",
    "HOMEPATH",
    "LOCALAPPDATA",
    "NUMBER_OF_PROCESSORS",
    "OS",
    "PATH",
    "PATHEXT",
    "PROCESSOR_ARCHITECTURE",
    "PROCESSOR_IDENTIFIER",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "PROGRAMW6432",
    "PUBLIC",
    "SESSIONNAME",
    "SYSTEMDRIVE",
    "SYSTEMROOT",
    "TEMP",
    "TMP",
    "USERDOMAIN",
    "USERNAME",
    "USERPROFILE",
    "WINDIR",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MpvError {
    InvalidExecutablePath,
    InvalidIdentity,
    ExecutableMissing,
    IdentityMismatch,
    SignerMissing,
    SignerInvalid,
    SignerMismatch,
    StartFailed,
    StartTimeout,
    IpcTimeout,
    IpcIo,
    IpcProtocol,
    IpcRejected,
    MediaOpenTimeout,
    MediaLoadFailed,
    MediaAudioLoadFailed,
    Exited,
    InvalidCommand,
    Internal,
}

impl MpvError {
    #[cfg(test)]
    pub const fn code(self) -> &'static str {
        match self {
            Self::InvalidExecutablePath => "mpv_executable_path_invalid",
            Self::InvalidIdentity => "mpv_identity_invalid",
            Self::ExecutableMissing => "mpv_executable_missing",
            Self::IdentityMismatch => "mpv_identity_mismatch",
            Self::SignerMissing => "mpv_signer_missing",
            Self::SignerInvalid => "mpv_signer_invalid",
            Self::SignerMismatch => "mpv_signer_mismatch",
            Self::StartFailed => "mpv_start_failed",
            Self::StartTimeout => "mpv_start_timeout",
            Self::IpcTimeout => "mpv_ipc_timeout",
            Self::IpcIo => "mpv_ipc_io",
            Self::IpcProtocol => "mpv_ipc_protocol",
            Self::IpcRejected => "mpv_ipc_rejected",
            Self::MediaOpenTimeout => "mpv_media_open_timeout",
            Self::MediaLoadFailed => "mpv_media_load_failed",
            Self::MediaAudioLoadFailed => "mpv_audio_load_failed",
            Self::Exited => "mpv_exited",
            Self::InvalidCommand => "invalid_command",
            Self::Internal => "internal_error",
        }
    }
}

impl From<IpcError> for MpvError {
    fn from(error: IpcError) -> Self {
        match error {
            IpcError::Timeout => Self::IpcTimeout,
            IpcError::Protocol => Self::IpcProtocol,
            IpcError::Rejected => Self::IpcRejected,
            IpcError::Io | IpcError::Closed => Self::IpcIo,
        }
    }
}

impl From<PipeError> for MpvError {
    fn from(error: PipeError) -> Self {
        match error {
            PipeError::Create => Self::StartFailed,
            PipeError::Security | PipeError::Identity => Self::StartFailed,
            PipeError::Connect => Self::StartFailed,
        }
    }
}

#[derive(Clone, Debug)]
pub struct MpvLaunchConfig {
    executable: PathBuf,
    expected_sha256: [u8; 32],
    signer_sha256: Option<[u8; 32]>,
    video_target: isize,
    sandbox: Option<SandboxPolicy>,
}

impl MpvLaunchConfig {
    #[cfg(test)]
    pub fn new(
        executable: impl Into<PathBuf>,
        expected_sha256: &str,
        video_target: isize,
    ) -> Result<Self, MpvError> {
        Self::new_with_signer(executable, expected_sha256, None, video_target)
    }

    pub fn new_with_signer(
        executable: impl Into<PathBuf>,
        expected_sha256: &str,
        signer_sha256: Option<&str>,
        video_target: isize,
    ) -> Result<Self, MpvError> {
        let executable = executable.into();
        if executable.as_os_str().is_empty() || !executable.is_absolute() {
            return Err(MpvError::InvalidExecutablePath);
        }
        let expected_sha256 = parse_sha256(expected_sha256).ok_or(MpvError::InvalidIdentity)?;
        let signer_sha256 = signer_sha256
            .map(|value| parse_sha256(value).ok_or(MpvError::InvalidIdentity))
            .transpose()?;
        if video_target == 0 {
            return Err(MpvError::InvalidCommand);
        }
        Ok(Self {
            executable,
            expected_sha256,
            signer_sha256,
            video_target,
            sandbox: None,
        })
    }

    #[cfg(test)]
    pub(crate) fn isolation_mode(&self) -> &'static str {
        self.sandbox_for(MediaPolicy::strict()).diagnostics_label()
    }

    #[cfg(test)]
    pub(crate) fn with_sandbox(mut self, sandbox: SandboxPolicy) -> Self {
        self.sandbox = Some(sandbox);
        self
    }

    fn sandbox_for(&self, media_policy: MediaPolicy) -> SandboxPolicy {
        self.sandbox
            .unwrap_or_else(|| SandboxPolicy::from_media_policy(media_policy))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SandboxPolicy {
    #[cfg_attr(not(test), allow(dead_code))]
    AppContainerInternetOnly,
    JobRestricted,
    DisabledByEnvironment,
}

impl SandboxPolicy {
    pub fn from_values(
        disabled: Option<&OsStr>,
        loopback_media: bool,
        appcontainer_opt_in: bool,
    ) -> Self {
        if disabled.is_some_and(env_flag_enabled) {
            Self::DisabledByEnvironment
        } else if appcontainer_opt_in && !loopback_media {
            Self::AppContainerInternetOnly
        } else {
            // The embedded --wid video path did not produce a usable child
            // window under an AppContainer on the measured Windows build. The
            // exact UIPI/kernel cause is not proven, so keep the production
            // default on the verifiable Job/identity boundary and expose
            // AppContainer only for explicit compatibility evaluation.
            Self::JobRestricted
        }
    }

    pub fn from_media_policy(media_policy: MediaPolicy) -> Self {
        let rollback = env::var_os("DORIYA_MPV_DISABLE_SANDBOX");
        let appcontainer = env::var_os("DORIYA_MPV_FORCE_APPCONTAINER");
        Self::from_values(
            rollback.as_deref(),
            media_policy.allows_loopback_http(),
            appcontainer.is_some_and(|value| env_flag_enabled(&value)),
        )
    }

    pub fn diagnostics_label(self) -> &'static str {
        match self {
            Self::AppContainerInternetOnly => "appcontainer-internet-only",
            Self::JobRestricted => "job-restricted",
            Self::DisabledByEnvironment => "disabled-by-env",
        }
    }

    pub(crate) fn process_sandbox(self) -> ProcessSandbox {
        match self {
            Self::AppContainerInternetOnly => ProcessSandbox::AppContainerInternetOnly,
            Self::JobRestricted => ProcessSandbox::JobRestricted,
            Self::DisabledByEnvironment => ProcessSandbox::Unrestricted,
        }
    }
}

fn env_flag_enabled(value: &OsStr) -> bool {
    matches!(value.to_str().map(str::trim), Some("1" | "true" | "yes"))
}

pub fn configured_isolation_mode() -> &'static str {
    if sandbox_rollback_requested() {
        SandboxPolicy::DisabledByEnvironment.diagnostics_label()
    } else {
        SandboxPolicy::from_media_policy(MediaPolicy::strict()).diagnostics_label()
    }
}

pub fn sandbox_rollback_requested() -> bool {
    env::var_os("DORIYA_MPV_DISABLE_SANDBOX").is_some_and(|value| env_flag_enabled(&value))
}

fn actual_isolation() -> &'static Mutex<Option<&'static str>> {
    static ACTUAL: OnceLock<Mutex<Option<&'static str>>> = OnceLock::new();
    ACTUAL.get_or_init(|| Mutex::new(None))
}

fn record_actual_isolation(isolation: &'static str) {
    if let Ok(mut actual) = actual_isolation().lock() {
        *actual = Some(isolation);
    }
}

/// Returns the mode used by the most recently spawned sidecar, or the
/// configured policy when no sidecar has started in this process yet.
pub fn effective_isolation_mode() -> &'static str {
    actual_isolation()
        .lock()
        .ok()
        .and_then(|actual| *actual)
        .unwrap_or_else(configured_isolation_mode)
}

pub struct RuntimeReply {
    data: Option<Value>,
    events: Vec<MpvEvent>,
}

#[derive(Debug)]
pub struct MediaOpened {
    events: Vec<MpvEvent>,
}

impl MediaOpened {
    pub fn events(&self) -> &[MpvEvent] {
        &self.events
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TrackKind {
    Video,
    Audio,
    Subtitle,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct TrackSummary {
    kind: TrackKind,
    selected: bool,
    external: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct TrackSelection {
    tracks: Vec<TrackSummary>,
}

impl TrackSelection {
    fn from_value(value: Option<&Value>) -> Result<Self, MpvError> {
        let values = value
            .and_then(Value::as_array)
            .ok_or(MpvError::MediaLoadFailed)?;
        if values.is_empty() || values.len() > 256 {
            return Err(MpvError::MediaLoadFailed);
        }
        let mut tracks = Vec::with_capacity(values.len());
        for track in values {
            let kind = match track.get("type").and_then(Value::as_str) {
                Some("video") => TrackKind::Video,
                Some("audio") => TrackKind::Audio,
                Some("sub") => TrackKind::Subtitle,
                _ => continue,
            };
            tracks.push(TrackSummary {
                kind,
                selected: track
                    .get("selected")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                external: track
                    .get("external")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            });
        }
        Ok(Self { tracks })
    }

    fn has_selected(&self, kind: TrackKind, external: Option<bool>) -> bool {
        self.tracks.iter().any(|track| {
            track.kind == kind
                && track.selected
                && external.is_none_or(|expected| track.external == expected)
        })
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CleanupReport {
    pub graceful_exit: bool,
    pub forced_termination: bool,
    /// False when no child handle existed or a kill/wait could not prove exit.
    /// Cleanup is still attempted; callers must not report "stopped" when this
    /// is false and a child may still be alive.
    pub exit_confirmed: bool,
}

pub(super) trait SupervisedChild: Send {
    fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>>;
    fn kill(&mut self) -> std::io::Result<()>;
    fn pid(&self) -> Option<u32> {
        None
    }
}

pub struct MpvRuntime {
    child: Option<Box<dyn SupervisedChild>>,
    ipc: Option<IpcWorker>,
    job: Option<JobObject>,
    next_request_id: u64,
    timeouts: RuntimeTimeouts,
    #[cfg_attr(not(test), allow(dead_code))]
    isolation: &'static str,
    failed: bool,
    pending_events: Vec<MpvEvent>,
}

#[derive(Clone, Copy)]
#[cfg_attr(test, allow(dead_code))]
pub(crate) struct RuntimeTimeouts {
    #[cfg_attr(test, allow(dead_code))]
    pub(crate) startup: Duration,
    #[cfg_attr(test, allow(dead_code))]
    pub(crate) request: Duration,
    #[cfg_attr(test, allow(dead_code))]
    pub(crate) media_open: Duration,
    #[cfg_attr(test, allow(dead_code))]
    pub(crate) graceful_exit: Duration,
    #[cfg_attr(test, allow(dead_code))]
    pub(crate) forced_exit: Duration,
}

impl Default for RuntimeTimeouts {
    fn default() -> Self {
        Self {
            startup: MPV_STARTUP_TIMEOUT,
            request: MPV_IPC_TIMEOUT,
            media_open: MPV_MEDIA_OPEN_TIMEOUT,
            graceful_exit: MPV_GRACEFUL_EXIT_TIMEOUT,
            forced_exit: MPV_FORCED_EXIT_TIMEOUT,
        }
    }
}

impl MpvRuntime {
    pub fn spawn_with_policy(
        config: MpvLaunchConfig,
        media_policy: MediaPolicy,
    ) -> Result<Self, MpvError> {
        Self::spawn_with_timeouts(config, RuntimeTimeouts::default(), media_policy)
    }

    fn spawn_with_timeouts(
        config: MpvLaunchConfig,
        timeouts: RuntimeTimeouts,
        media_policy: MediaPolicy,
    ) -> Result<Self, MpvError> {
        let startup_deadline = Instant::now()
            .checked_add(timeouts.startup)
            .ok_or(MpvError::Internal)?;
        let executable = verify_mpv_executable(
            &config.executable,
            config.expected_sha256,
            config.signer_sha256,
            startup_deadline,
        )?;
        if Instant::now() >= startup_deadline {
            return Err(MpvError::StartTimeout);
        }

        let pipe_path = next_pipe_path()?;
        let user_sid = current_user_sid().map_err(MpvError::from)?;
        let user_session_id = current_user_session_id().map_err(MpvError::from)?;
        let requested_sandbox = config.sandbox_for(media_policy);
        let (effective_sandbox, app_container) = match requested_sandbox {
            SandboxPolicy::AppContainerInternetOnly => {
                let profile = AppContainerProfile::create_or_derive().map_err(MpvError::from)?;
                (SandboxPolicy::AppContainerInternetOnly, Some(profile))
            }
            SandboxPolicy::JobRestricted | SandboxPolicy::DisabledByEnvironment => {
                (requested_sandbox, None)
            }
        };
        let pipe_server = NamedPipeServer::create(
            &pipe_path,
            &user_sid,
            app_container.as_ref().map(|profile| profile.sid()),
        )
        .map_err(MpvError::from)?;
        let client = pipe_server
            .connect_client_until(startup_deadline)
            .map_err(MpvError::from)?;
        let arguments = fixed_mpv_arguments(config.video_target, media_policy);
        let environment = sidecar_environment();
        let job = JobObject::new_for_policy(effective_sandbox.process_sandbox())
            .map_err(MpvError::from)?;
        let mut child = SidecarChild::spawn_restricted(
            executable.path.as_os_str(),
            &arguments,
            &environment,
            client,
            &job,
            effective_sandbox.process_sandbox(),
            app_container.as_ref(),
        )
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                MpvError::ExecutableMissing
            } else {
                MpvError::StartFailed
            }
        })?;
        // The no-write/no-delete share handle stays open through CreateProcessW,
        // so the hashed image cannot be replaced before the child starts.
        drop(executable);

        let job_check = if effective_sandbox == SandboxPolicy::DisabledByEnvironment {
            Ok(())
        } else {
            job.ensure_assigned(&child)
        };
        let sandbox_check = verify_process_sandbox(&child, effective_sandbox.process_sandbox());
        let identity_check = verify_process_identity(&child, &user_sid, user_session_id);
        let exited = matches!(child.try_wait(), Ok(Some(_)));
        if job_check.is_err() || sandbox_check.is_err() || identity_check.is_err() || exited {
            terminate_child(&mut child, timeouts.forced_exit);
            return Err(MpvError::StartFailed);
        }

        let transport = pipe_server.into_transport();
        let pipe = JsonPipe::from_parts_with_policy(
            Box::new(transport.clone()),
            Box::new(transport),
            media_policy,
        );
        let guarded = GuardedConnection::with_policy(pipe, media_policy);
        let ipc = IpcWorker::new(Box::new(guarded), timeouts.request);
        let mut runtime = Self {
            child: Some(Box::new(child)),
            ipc: Some(ipc),
            job: Some(job),
            next_request_id: 1,
            timeouts,
            isolation: effective_sandbox.diagnostics_label(),
            failed: false,
            pending_events: Vec::new(),
        };

        // This first acknowledgement shares the startup deadline with pipe
        // connection and process creation.
        if let Err(error) = runtime.command_until(
            &[json!("get_property"), json!("mpv-version")],
            startup_deadline,
        ) {
            runtime.abort();
            return Err(match error {
                MpvError::IpcTimeout => MpvError::StartTimeout,
                other => other,
            });
        }

        record_actual_isolation(effective_sandbox.diagnostics_label());
        Ok(runtime)
    }

    pub fn command(&mut self, command: &[Value]) -> Result<RuntimeReply, MpvError> {
        let mut reply = self.command_until(
            command,
            Instant::now()
                .checked_add(self.timeouts.request)
                .ok_or(MpvError::Internal)?,
        )?;
        self.pending_events.append(&mut reply.events);
        Ok(RuntimeReply {
            data: reply.data,
            events: Vec::new(),
        })
    }

    pub fn request_property(&mut self, property: &str) -> Result<Option<Value>, MpvError> {
        let (value, mut events) = self.request_property_with_events(property)?;
        self.pending_events.append(&mut events);
        Ok(value)
    }

    pub fn request_property_with_events(
        &mut self,
        property: &str,
    ) -> Result<(Option<Value>, Vec<MpvEvent>), MpvError> {
        if !crate::player::ipc::ALLOWED_READ_PROPERTIES.contains(&property) {
            return Err(MpvError::InvalidCommand);
        }
        let reply = self.command_until(
            &[json!("get_property"), json!(property)],
            Instant::now()
                .checked_add(self.timeouts.request)
                .ok_or(MpvError::Internal)?,
        )?;
        let mut events = std::mem::take(&mut self.pending_events);
        events.extend(reply.events);
        Ok((reply.data, events))
    }

    pub fn open_media(
        &mut self,
        media: &ValidatedMedia,
        policy: MediaPolicy,
    ) -> Result<MediaOpened, MpvError> {
        let deadline = Instant::now()
            .checked_add(self.timeouts.media_open)
            .ok_or(MpvError::Internal)?;
        self.open_media_until(media, policy, deadline)
    }

    pub fn confirm_loaded_tracks(
        &mut self,
        audio_requested: bool,
        muxed_audio_expected: bool,
    ) -> Result<(), MpvError> {
        self.confirm_loaded_tracks_until(
            audio_requested,
            muxed_audio_expected,
            Instant::now()
                .checked_add(self.timeouts.request)
                .ok_or(MpvError::Internal)?,
        )
    }

    pub fn stop(&mut self) -> CleanupReport {
        self.shutdown()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn isolation_mode(&self) -> &'static str {
        self.isolation
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn child_pid(&self) -> Option<u32> {
        self.child.as_deref().and_then(SupervisedChild::pid)
    }

    pub fn seek_to(&mut self, position_seconds: f64) -> Result<(), MpvError> {
        if !position_seconds.is_finite() || !(0.0..=MAX_SEEK_SECONDS).contains(&position_seconds) {
            return Err(MpvError::InvalidCommand);
        }
        let deadline = Instant::now()
            .checked_add(self.timeouts.request)
            .ok_or(MpvError::Internal)?;
        let command =
            crate::player::seek_command(position_seconds).ok_or(MpvError::InvalidCommand)?;
        let reply = self.command_until(command_array(&command), deadline)?;
        self.pending_events.extend(reply.events);
        self.wait_until_seek_complete(deadline)
    }

    fn wait_until_seek_complete(&mut self, deadline: Instant) -> Result<(), MpvError> {
        loop {
            let seeking = self.request_property("seeking")?;
            if seeking.as_ref().and_then(Value::as_bool) == Some(false) {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(MpvError::MediaOpenTimeout);
            }
            thread::sleep(
                MEDIA_OPEN_POLL_INTERVAL.min(deadline.saturating_duration_since(Instant::now())),
            );
        }
    }

    fn command_until(
        &mut self,
        command: &[Value],
        deadline: Instant,
    ) -> Result<RuntimeReply, MpvError> {
        if self.failed || self.child.is_none() || self.ipc.is_none() {
            return Err(MpvError::Exited);
        }
        self.try_reap()?;
        let request_id = self.next_request_id;
        self.next_request_id = self
            .next_request_id
            .checked_add(1)
            .ok_or(MpvError::Internal)?;
        let reply = self
            .ipc
            .as_ref()
            .ok_or(MpvError::Exited)?
            .request_until(request_id, command, deadline);
        let reply = match reply {
            Ok(reply) => reply,
            Err(IpcError::Timeout) => {
                // Once an IPC request times out the worker may still be
                // blocked inside pipe I/O. Reusing it would queue every later
                // command behind an unbounded request, so fail closed and
                // terminate the child instead.
                self.failed = true;
                self.abort();
                return Err(MpvError::IpcTimeout);
            }
            Err(error) => return Err(error.into()),
        };
        Ok(RuntimeReply {
            data: reply.data,
            events: reply.events,
        })
    }

    fn open_media_until(
        &mut self,
        media: &ValidatedMedia,
        policy: MediaPolicy,
        deadline: Instant,
    ) -> Result<MediaOpened, MpvError> {
        media_commands_allowed(media, policy).map_err(MpvError::from)?;
        let commands = crate::player::load_commands(media);
        let header_reply = self.command_until(command_array(commands.headers()), deadline)?;
        // Events from the header update belong to the previous media
        // generation (or are spurious), so they must not satisfy this open.
        drop(header_reply);
        self.command_until(command_array(commands.pause()), deadline)?;
        let load_reply = self.command_until(command_array(commands.load()), deadline)?;
        let mut events = Vec::new();
        events.extend(load_reply.events);
        if let Some(error) = media_event_error(&events, false) {
            return Err(error);
        }
        // mpv rejects `audio-add` until the main file has finished loading.
        // The W2 single-stream path implicitly waited here; the dual-stream
        // path must make that ordering explicit rather than relying on a
        // later track poll.
        loop {
            if media_file_has_loaded(&events) {
                break;
            }
            if let Some(error) = media_event_error(&events, false) {
                return Err(error);
            }
            if Instant::now() >= deadline {
                return Err(MpvError::MediaOpenTimeout);
            }
            let reply = self.command_until(&[json!("get_property"), json!("pause")], deadline)?;
            let observed_events = reply.events.len();
            events.extend(reply.events);
            if observed_events == 0 {
                thread::sleep(
                    MEDIA_OPEN_POLL_INTERVAL
                        .min(deadline.saturating_duration_since(Instant::now())),
                );
            }
        }
        if let Some((audio_headers, audio_command)) = commands.audio() {
            self.command_until(command_array(audio_headers), deadline)?;
            let reply = self
                .command_until(command_array(audio_command), deadline)
                .map_err(|error| match error {
                    MpvError::IpcRejected => MpvError::MediaAudioLoadFailed,
                    other => other,
                })?;
            let audio_events = reply.events;
            events.extend(audio_events);
        }

        Ok(MediaOpened { events })
    }

    fn confirm_loaded_tracks_until(
        &mut self,
        audio_requested: bool,
        muxed_audio_expected: bool,
        deadline: Instant,
    ) -> Result<(), MpvError> {
        loop {
            let value = self.request_property("track-list")?;
            let tracks = TrackSelection::from_value(value.as_ref())?;
            let video_ready = tracks.has_selected(TrackKind::Video, None);
            let external_audio_ready = if audio_requested {
                tracks.has_selected(TrackKind::Audio, Some(true))
            } else {
                true
            };
            let muxed_audio_ready = if muxed_audio_expected {
                tracks.has_selected(TrackKind::Audio, Some(false))
            } else {
                true
            };
            if video_ready && external_audio_ready && muxed_audio_ready {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(if audio_requested && !external_audio_ready {
                    MpvError::MediaAudioLoadFailed
                } else {
                    MpvError::MediaLoadFailed
                });
            }
            thread::sleep(
                MEDIA_OPEN_POLL_INTERVAL.min(deadline.saturating_duration_since(Instant::now())),
            );
        }
    }

    fn try_reap(&mut self) -> Result<(), MpvError> {
        let Some(child) = self.child.as_mut() else {
            return Err(MpvError::Exited);
        };
        match child.try_wait() {
            Ok(Some(_)) => {
                self.child = None;
                self.ipc = None;
                self.job = None;
                Err(MpvError::Exited)
            }
            Ok(None) => Ok(()),
            Err(_) => Err(MpvError::Internal),
        }
    }

    pub fn shutdown(&mut self) -> CleanupReport {
        let _ = self
            .ipc
            .as_ref()
            .and_then(|ipc| ipc.notify(&[json!("quit")]).ok());
        let mut report = CleanupReport::default();

        if let Some(child) = self.child.as_mut() {
            if wait_for_exit(child.as_mut(), self.timeouts.graceful_exit) {
                report.graceful_exit = true;
                report.exit_confirmed = true;
            } else {
                report.forced_termination = true;
                let _ = child.kill();
                report.exit_confirmed = wait_for_exit(child.as_mut(), self.timeouts.forced_exit);
            }
        }

        self.child = None;
        self.ipc = None;
        self.job = None;
        report
    }

    fn abort(&mut self) {
        if let Some(child) = self.child.as_mut() {
            terminate_child(child.as_mut(), self.timeouts.forced_exit);
        }
        self.child = None;
        self.ipc = None;
        self.job = None;
    }

    #[cfg(test)]
    pub(super) fn from_test_parts(
        child: Box<dyn SupervisedChild>,
        ipc: Box<dyn IpcConnection>,
        timeouts: RuntimeTimeouts,
    ) -> Self {
        Self {
            child: Some(child),
            ipc: Some(IpcWorker::new(ipc, timeouts.request)),
            job: None,
            next_request_id: 1,
            timeouts,
            isolation: "job-restricted",
            failed: false,
            pending_events: Vec::new(),
        }
    }
}

impl Drop for MpvRuntime {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

#[derive(Debug)]
struct VerifiedMpvExecutable {
    path: PathBuf,
    _verification_handle: File,
}

fn verify_mpv_executable(
    configured_path: &Path,
    expected: [u8; 32],
    signer_pin: Option<[u8; 32]>,
    deadline: Instant,
) -> Result<VerifiedMpvExecutable, MpvError> {
    if !configured_path.is_absolute() {
        return Err(MpvError::InvalidExecutablePath);
    }
    let path = fs::canonicalize(configured_path).map_err(|_| MpvError::ExecutableMissing)?;
    if !path.is_file() {
        return Err(MpvError::ExecutableMissing);
    }
    let mut verification_handle = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&path)
        .map_err(|_| MpvError::ExecutableMissing)?;
    if sha256_file_until(&mut verification_handle, deadline)? != expected {
        return Err(MpvError::IdentityMismatch);
    }
    if let Some(pin) = signer_pin {
        let thumbprint =
            super::authenticode::verify_embedded_signature(&path, &verification_handle).map_err(
                |error| match error {
                    super::authenticode::SignatureError::Missing => MpvError::SignerMissing,
                    super::authenticode::SignatureError::NoSigner
                    | super::authenticode::SignatureError::Thumbprint => MpvError::SignerInvalid,
                    super::authenticode::SignatureError::Invalid
                    | super::authenticode::SignatureError::Untrusted => MpvError::SignerInvalid,
                },
            )?;
        if thumbprint != pin {
            return Err(MpvError::SignerMismatch);
        }
    }
    Ok(VerifiedMpvExecutable {
        path,
        _verification_handle: verification_handle,
    })
}

fn sha256_file_until(file: &mut File, deadline: Instant) -> Result<[u8; 32], MpvError> {
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        if Instant::now() >= deadline {
            return Err(MpvError::StartTimeout);
        }
        let read = file.read(&mut buffer).map_err(|_| MpvError::StartFailed)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(digest.finalize().into())
}

fn parse_sha256(value: &str) -> Option<[u8; 32]> {
    if value.len() != 64 {
        return None;
    }
    let mut bytes = [0u8; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        let start = index * 2;
        *byte = u8::from_str_radix(&value[start..start + 2], 16).ok()?;
    }
    Some(bytes)
}

fn fixed_mpv_arguments(video_target: isize, media_policy: MediaPolicy) -> Vec<OsString> {
    let protocols = if media_policy.allows_loopback_http() {
        "http,https,tcp,tls,crypto,httpproxy"
    } else {
        "https,tcp,tls,crypto,httpproxy"
    };
    vec![
        OsString::from("--no-config"),
        OsString::from("--no-load-scripts"),
        OsString::from("--no-autoload-files"),
        OsString::from("--idle=yes"),
        OsString::from("--force-window=yes"),
        OsString::from("--keep-open=yes"),
        OsString::from("--no-terminal"),
        OsString::from("--really-quiet"),
        OsString::from("--osc=no"),
        OsString::from("--sub-auto=no"),
        OsString::from("--audio-file-auto=no"),
        OsString::from("--cover-art-auto=no"),
        OsString::from("--load-unsafe-playlists=no"),
        OsString::from("--tls-verify=yes"),
        OsString::from("--ytdl=no"),
        OsString::from("--network-timeout=15"),
        OsString::from(format!(
            "--stream-lavf-o-append=protocol_whitelist={protocols}"
        )),
        OsString::from(format!(
            "--demuxer-lavf-o-append=protocol_whitelist={protocols}"
        )),
        OsString::from("--stream-lavf-o-append=max_redirects=3"),
        OsString::from("--demuxer-lavf-o-append=max_redirects=3"),
        OsString::from("--input-ipc-client=fd://0"),
        OsString::from("--title=Doriya Media player"),
        OsString::from(format!("--wid={video_target}")),
    ]
}

fn next_pipe_path() -> Result<PathBuf, MpvError> {
    let mut random = [0u8; 16];
    getrandom::getrandom(&mut random).map_err(|_| MpvError::Internal)?;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut name = String::with_capacity(PIPE_NAME_PREFIX.len() + random.len() * 2);
    name.push_str(PIPE_NAME_PREFIX);
    for byte in random {
        name.push(HEX[(byte >> 4) as usize] as char);
        name.push(HEX[(byte & 0x0f) as usize] as char);
    }
    Ok(PathBuf::from(name))
}

fn sidecar_environment() -> Vec<(OsString, OsString)> {
    sidecar_environment_from(env::vars_os())
}

fn sidecar_environment_from(
    variables: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    variables
        .into_iter()
        .filter(|(name, _)| is_sidecar_environment_variable(name))
        .collect()
}

fn is_sidecar_environment_variable(name: &OsString) -> bool {
    let name = name.to_string_lossy();
    SIDECAR_ENV_ALLOWLIST
        .iter()
        .any(|allowed| name.eq_ignore_ascii_case(allowed))
}

fn command_array(command: &Value) -> &[Value] {
    command.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn media_event_error(events: &[MpvEvent], audio_requested: bool) -> Option<MpvError> {
    let mut saw_start = false;
    for event in events {
        match event {
            MpvEvent::StartFile => saw_start = true,
            MpvEvent::EndFile(EndFileReason::Error | EndFileReason::Unknown) if saw_start => {
                return Some(if audio_requested {
                    MpvError::MediaAudioLoadFailed
                } else {
                    MpvError::MediaLoadFailed
                });
            }
            MpvEvent::EndFile(EndFileReason::Error | EndFileReason::Unknown) => {}
            MpvEvent::EndFile(_) => saw_start = false,
            MpvEvent::FileLoaded => {}
        }
    }
    None
}

fn media_file_has_loaded(events: &[MpvEvent]) -> bool {
    let mut saw_start = false;
    for event in events {
        match event {
            MpvEvent::StartFile => saw_start = true,
            MpvEvent::FileLoaded if saw_start => return true,
            MpvEvent::EndFile(_) => saw_start = false,
            _ => {}
        }
    }
    false
}

fn wait_for_exit(child: &mut dyn SupervisedChild, timeout: Duration) -> bool {
    let deadline = Instant::now()
        .checked_add(timeout)
        .unwrap_or_else(Instant::now);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(10));
            }
            _ => return false,
        }
    }
}

fn terminate_child(child: &mut dyn SupervisedChild, forced_exit_timeout: Duration) {
    if matches!(child.try_wait(), Ok(None)) {
        let _ = child.kill();
    }
    let _ = wait_for_exit(child, forced_exit_timeout);
}

enum WorkerCommand {
    Request {
        request_id: u64,
        command: Vec<Value>,
        response: SyncSender<Result<IpcReply, IpcError>>,
    },
    Notify(Vec<Value>),
}

struct IpcWorker {
    commands: Sender<WorkerCommand>,
    request_timeout: Duration,
}

impl IpcWorker {
    fn new(mut ipc: Box<dyn IpcConnection>, request_timeout: Duration) -> Self {
        let (commands, receiver) = mpsc::channel::<WorkerCommand>();
        // Blocking pipe I/O must never run on the command/UI thread. The worker
        // is intentionally not joined: closing/killing the child unblocks it.
        thread::spawn(move || {
            while let Ok(command) = receiver.recv() {
                match command {
                    WorkerCommand::Request {
                        request_id,
                        command,
                        response,
                    } => {
                        let _ = response.send(ipc.request(request_id, &command));
                    }
                    WorkerCommand::Notify(command) => {
                        let _ = ipc.notify(&command);
                    }
                }
            }
        });
        Self {
            commands,
            request_timeout,
        }
    }

    fn request_until(
        &self,
        request_id: u64,
        command: &[Value],
        deadline: Instant,
    ) -> Result<IpcReply, IpcError> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(IpcError::Timeout);
        }
        let (response, receiver) = mpsc::sync_channel(1);
        self.commands
            .send(WorkerCommand::Request {
                request_id,
                command: command.to_vec(),
                response,
            })
            .map_err(|_| IpcError::Closed)?;
        match receiver.recv_timeout(remaining.min(self.request_timeout)) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => Err(IpcError::Timeout),
            Err(RecvTimeoutError::Disconnected) => Err(IpcError::Closed),
        }
    }

    fn notify(&self, command: &[Value]) -> Result<(), IpcError> {
        self.commands
            .send(WorkerCommand::Notify(command.to_vec()))
            .map_err(|_| IpcError::Closed)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::os::windows::process::ExitStatusExt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use crate::player::media::{validate_media, MediaLoadRequest};

    use super::*;

    const ZERO_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

    pub(crate) struct QuickIpc {
        events: Vec<MpvEvent>,
    }

    impl IpcConnection for QuickIpc {
        fn request(&mut self, _request_id: u64, _command: &[Value]) -> Result<IpcReply, IpcError> {
            Ok(IpcReply {
                data: Some(Value::Bool(true)),
                events: self.events.clone(),
            })
        }

        fn notify(&mut self, _command: &[Value]) -> Result<(), IpcError> {
            Ok(())
        }
    }

    struct SlowIpc {
        delay: Duration,
    }

    impl IpcConnection for SlowIpc {
        fn request(&mut self, _request_id: u64, _command: &[Value]) -> Result<IpcReply, IpcError> {
            thread::sleep(self.delay);
            Ok(IpcReply {
                data: Some(Value::Bool(true)),
                events: Vec::new(),
            })
        }

        fn notify(&mut self, _command: &[Value]) -> Result<(), IpcError> {
            Ok(())
        }
    }

    struct TrackListIpc {
        tracks: Option<Value>,
        requests: Arc<AtomicUsize>,
        fail_command: bool,
        commands: Arc<std::sync::Mutex<Vec<Value>>>,
    }

    impl IpcConnection for TrackListIpc {
        fn request(&mut self, _request_id: u64, command: &[Value]) -> Result<IpcReply, IpcError> {
            let previous = self.requests.fetch_add(1, Ordering::SeqCst);
            assert_eq!(command, &[json!("get_property"), json!("track-list")]);
            if self.fail_command && previous > 0 {
                return Err(IpcError::Io);
            }
            self.commands
                .lock()
                .expect("track list commands")
                .push(Value::Array(command.to_vec()));
            Ok(IpcReply {
                data: self.tracks.clone(),
                events: Vec::new(),
            })
        }

        fn notify(&mut self, _command: &[Value]) -> Result<(), IpcError> {
            Ok(())
        }
    }

    struct RejectAudioAddIpc {
        requests: Arc<AtomicUsize>,
    }

    impl IpcConnection for RejectAudioAddIpc {
        fn request(&mut self, _request_id: u64, command: &[Value]) -> Result<IpcReply, IpcError> {
            self.requests.fetch_add(1, Ordering::SeqCst);
            match command {
                [operation, _, _] if operation.as_str() == Some("audio-add") => {
                    Err(IpcError::Rejected)
                }
                [operation, property] if operation == "get_property" && property == "pause" => {
                    Ok(IpcReply {
                        data: Some(Value::Bool(true)),
                        events: vec![MpvEvent::StartFile, MpvEvent::FileLoaded],
                    })
                }
                _ => Ok(IpcReply {
                    data: Some(Value::Null),
                    events: Vec::new(),
                }),
            }
        }

        fn notify(&mut self, _command: &[Value]) -> Result<(), IpcError> {
            Ok(())
        }
    }

    struct OrderedAudioAddIpc {
        file_loaded: bool,
        video_headers_loaded: bool,
        audio_headers_loaded: bool,
        audio_added: bool,
    }

    impl IpcConnection for OrderedAudioAddIpc {
        fn request(&mut self, _request_id: u64, command: &[Value]) -> Result<IpcReply, IpcError> {
            match command {
                [operation, property, headers]
                    if operation.as_str() == Some("set_property")
                        && property.as_str() == Some("http-header-fields") =>
                {
                    let fields = headers.as_array().expect("header fields");
                    if fields.iter().any(|value| {
                        value
                            .as_str()
                            .is_some_and(|value| value == "Referer: https://video.example.invalid/")
                    }) {
                        assert!(!self.file_loaded, "video headers must precede loadfile");
                        self.video_headers_loaded = true;
                    } else {
                        assert!(self.file_loaded, "audio headers must follow file-loaded");
                        assert!(
                            fields.iter().any(|value| {
                                value.as_str().is_some_and(|value| {
                                    value == "Referer: https://audio.example.invalid/"
                                })
                            }),
                            "audio header update must use the audio stream headers"
                        );
                        self.audio_headers_loaded = true;
                    }
                    Ok(IpcReply {
                        data: None,
                        events: Vec::new(),
                    })
                }
                [operation, _] if operation.as_str() == Some("loadfile") => Ok(IpcReply {
                    data: None,
                    events: Vec::new(),
                }),
                [operation, property] if operation.as_str() == Some("get_property") => {
                    self.file_loaded = true;
                    Ok(IpcReply {
                        data: if property.as_str() == Some("pause") {
                            Some(Value::Bool(true))
                        } else {
                            None
                        },
                        events: vec![MpvEvent::StartFile, MpvEvent::FileLoaded],
                    })
                }
                [operation, _, _] if operation.as_str() == Some("audio-add") => {
                    assert!(self.file_loaded, "audio-add must follow file-loaded");
                    assert!(
                        self.video_headers_loaded && self.audio_headers_loaded,
                        "audio-add must follow the per-stream header switch"
                    );
                    self.audio_added = true;
                    Ok(IpcReply {
                        data: None,
                        events: Vec::new(),
                    })
                }
                _ => Ok(IpcReply {
                    data: None,
                    events: Vec::new(),
                }),
            }
        }

        fn notify(&mut self, _command: &[Value]) -> Result<(), IpcError> {
            Ok(())
        }
    }

    pub(crate) struct FakeChild {
        pub(crate) exited: bool,
        pub(crate) kills: Arc<AtomicUsize>,
        pub(crate) kill_fails: bool,
        pub(crate) exits_after: Option<Duration>,
        pub(crate) requested_at: Option<Instant>,
    }

    impl SupervisedChild for FakeChild {
        fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
            if !self.exited {
                if let (Some(delay), Some(requested_at)) = (self.exits_after, self.requested_at) {
                    if requested_at.elapsed() >= delay {
                        self.exited = true;
                    }
                }
            }
            if self.exited {
                Ok(Some(ExitStatus::from_raw(0)))
            } else {
                self.requested_at.get_or_insert_with(Instant::now);
                Ok(None)
            }
        }

        fn kill(&mut self) -> std::io::Result<()> {
            self.kills.fetch_add(1, Ordering::SeqCst);
            if self.kill_fails {
                return Err(std::io::Error::from(std::io::ErrorKind::Other));
            }
            self.exited = true;
            Ok(())
        }
    }

    fn test_timeouts() -> RuntimeTimeouts {
        RuntimeTimeouts {
            startup: Duration::from_millis(100),
            request: Duration::from_millis(50),
            media_open: Duration::from_millis(60),
            graceful_exit: Duration::from_millis(20),
            forced_exit: Duration::from_millis(30),
        }
    }

    fn valid_media() -> ValidatedMedia {
        validate_media(
            MediaLoadRequest {
                url: "https://media.example.invalid/video.mkv".to_owned(),
                headers: Default::default(),
                audio: None,
            },
            MediaPolicy::strict(),
        )
        .expect("valid test media")
    }

    fn valid_dual_stream_media() -> ValidatedMedia {
        validate_media(
            MediaLoadRequest {
                url: "https://media.example.invalid/video.mp4".to_owned(),
                headers: [(
                    "Referer".to_owned(),
                    "https://video.example.invalid/".to_owned(),
                )]
                .into_iter()
                .collect(),
                audio: Some(crate::player::media::MediaStreamRequest {
                    url: "https://media.example.invalid/audio.mp4".to_owned(),
                    headers: [(
                        "Referer".to_owned(),
                        "https://audio.example.invalid/".to_owned(),
                    )]
                    .into_iter()
                    .collect(),
                }),
            },
            MediaPolicy::strict(),
        )
        .expect("valid dual-stream media")
    }

    #[test]
    fn fixed_arguments_have_mandatory_isolation_flags_and_one_wid() {
        let args = fixed_mpv_arguments(0x1234, MediaPolicy::strict());
        let args = args
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();

        for required in [
            "--no-config",
            "--no-load-scripts",
            "--no-autoload-files",
            "--load-unsafe-playlists=no",
            "--tls-verify=yes",
            "--ytdl=no",
            "--network-timeout=15",
            "--input-ipc-client=fd://0",
        ] {
            assert!(args.iter().any(|arg| arg == required), "{required}");
        }
        assert_eq!(
            args.iter().filter(|arg| arg.starts_with("--wid=")).count(),
            1
        );
        assert!(args.iter().any(|arg| arg == "--wid=4660"));
        assert!(!args.iter().any(|arg| arg.starts_with("--input-ipc-server")));
        assert!(!args.iter().any(|arg| arg.contains("https://")));
        assert!(!args.iter().any(|arg| arg.contains(r"\\.\pipe\")));
    }

    #[test]
    fn loopback_debug_policy_adds_http_to_both_lavf_whitelists() {
        fn whitelists(policy: MediaPolicy) -> Vec<String> {
            fixed_mpv_arguments(0x1234, policy)
                .iter()
                .map(|arg| arg.to_string_lossy().into_owned())
                .filter(|arg| arg.contains("protocol_whitelist="))
                .collect()
        }

        let strict = whitelists(MediaPolicy::strict());
        assert_eq!(strict.len(), 2);
        for arg in &strict {
            assert!(arg.contains("protocol_whitelist=https,tcp,tls,crypto,httpproxy"));
            assert!(!arg.contains("protocol_whitelist=http,"));
        }

        let loopback = whitelists(MediaPolicy::allow_loopback_http());
        assert_eq!(loopback.len(), 2);
        for arg in &loopback {
            assert!(arg.contains("protocol_whitelist=http,https,tcp,tls,crypto,httpproxy"));
        }
    }

    #[test]
    fn sandbox_policy_matrix_and_rollback_are_explicit() {
        let disabled = OsString::from("1");
        assert_eq!(
            SandboxPolicy::from_values(Some(&disabled), false, true),
            SandboxPolicy::DisabledByEnvironment
        );
        assert_eq!(
            SandboxPolicy::from_values(None, true, true),
            SandboxPolicy::JobRestricted
        );
        assert_eq!(
            SandboxPolicy::from_values(None, false, false),
            SandboxPolicy::JobRestricted
        );
        assert_eq!(
            SandboxPolicy::from_values(None, false, true),
            SandboxPolicy::AppContainerInternetOnly
        );
        assert_eq!(
            SandboxPolicy::DisabledByEnvironment.diagnostics_label(),
            "disabled-by-env"
        );
        assert_eq!(
            SandboxPolicy::JobRestricted.diagnostics_label(),
            "job-restricted"
        );
        assert_eq!(
            SandboxPolicy::AppContainerInternetOnly.diagnostics_label(),
            "appcontainer-internet-only"
        );
        assert_eq!(
            SandboxPolicy::JobRestricted.process_sandbox(),
            ProcessSandbox::JobRestricted
        );
        assert_eq!(
            SandboxPolicy::AppContainerInternetOnly.process_sandbox(),
            ProcessSandbox::AppContainerInternetOnly
        );
        assert_eq!(
            SandboxPolicy::DisabledByEnvironment.process_sandbox(),
            ProcessSandbox::Unrestricted
        );
    }

    #[test]
    fn rollback_environment_flag_uses_the_public_projection() {
        let disabled = OsString::from(" yes ");
        assert_eq!(
            SandboxPolicy::from_values(Some(&disabled), false, true),
            SandboxPolicy::DisabledByEnvironment
        );
        let disabled = OsString::from("0");
        assert_eq!(
            SandboxPolicy::from_values(Some(&disabled), false, true),
            SandboxPolicy::AppContainerInternetOnly
        );
    }

    #[test]
    fn launch_config_projects_the_effective_isolation_mode() {
        let launch = MpvLaunchConfig::new(PathBuf::from(r"C:\mpv.exe"), &"ab".repeat(32), 1)
            .expect("launch config");
        assert_eq!(
            launch
                .clone()
                .with_sandbox(SandboxPolicy::AppContainerInternetOnly)
                .isolation_mode(),
            "appcontainer-internet-only"
        );
        assert_eq!(
            launch
                .clone()
                .with_sandbox(SandboxPolicy::JobRestricted)
                .isolation_mode(),
            "job-restricted"
        );
        assert_eq!(
            launch
                .clone()
                .with_sandbox(SandboxPolicy::DisabledByEnvironment)
                .isolation_mode(),
            "disabled-by-env"
        );
    }

    #[test]
    fn launch_config_requires_absolute_path_hash_and_nonzero_wid() {
        assert_eq!(
            MpvLaunchConfig::new(PathBuf::from("mpv.exe"), ZERO_HASH, 1).unwrap_err(),
            MpvError::InvalidExecutablePath
        );
        assert_eq!(
            MpvLaunchConfig::new(PathBuf::from(r"C:\mpv.exe"), "bad", 1).unwrap_err(),
            MpvError::InvalidIdentity
        );
        assert_eq!(
            MpvLaunchConfig::new(PathBuf::from(r"C:\mpv.exe"), ZERO_HASH, 0).unwrap_err(),
            MpvError::InvalidCommand
        );
        assert!(
            MpvLaunchConfig::new(PathBuf::from(r"C:\mpv.exe"), &"ab".repeat(32), isize::MAX)
                .is_ok()
        );
    }

    #[test]
    fn track_validation_requires_selected_roles_but_ignores_other_fields() {
        let muxed = json!([
            {"type": "video", "selected": true},
            {"type": "audio", "selected": true}
        ]);
        let tracks = TrackSelection::from_value(Some(&muxed)).expect("muxed tracks");
        assert!(tracks.has_selected(TrackKind::Video, None));
        assert!(!tracks.has_selected(TrackKind::Audio, Some(true)));

        let dual_and_subtitle = json!([
            {"type": "video", "selected": true, "external-filename": "secret"},
            {"type": "audio", "selected": true, "external": true},
            {"type": "sub", "selected": true, "external": true}
        ]);
        let tracks = TrackSelection::from_value(Some(&dual_and_subtitle)).expect("dual tracks");
        assert!(tracks.has_selected(TrackKind::Audio, Some(true)));
        assert!(tracks.has_selected(TrackKind::Subtitle, Some(true)));
        assert!(!format!("{tracks:?}").contains("secret"));
    }

    #[test]
    fn track_validation_distinguishes_muxed_and_external_audio() {
        let muxed = json!([
            {"type": "video", "selected": true},
            {"type": "audio", "selected": true, "external": false}
        ]);
        let tracks = TrackSelection::from_value(Some(&muxed)).expect("muxed tracks");
        assert!(tracks.has_selected(TrackKind::Audio, Some(false)));
        assert!(!tracks.has_selected(TrackKind::Audio, Some(true)));

        let external = json!([
            {"type": "video", "selected": true},
            {"type": "audio", "selected": true, "external": true}
        ]);
        let tracks = TrackSelection::from_value(Some(&external)).expect("external tracks");
        assert!(tracks.has_selected(TrackKind::Audio, Some(true)));
        assert!(!tracks.has_selected(TrackKind::Audio, Some(false)));
    }

    #[test]
    fn track_validation_rejects_empty_or_unbounded_track_lists() {
        assert_eq!(
            TrackSelection::from_value(Some(&json!([]))),
            Err(MpvError::MediaLoadFailed)
        );
        let too_many = json!((0..257)
            .map(|_| json!({"type": "video", "selected": true}))
            .collect::<Vec<_>>());
        assert_eq!(
            TrackSelection::from_value(Some(&too_many)),
            Err(MpvError::MediaLoadFailed)
        );
    }

    #[test]
    fn confirm_loaded_tracks_does_not_require_a_subtitle_track() {
        let requests = Arc::new(AtomicUsize::new(0));
        let mut runtime = MpvRuntime::from_test_parts(
            Box::new(FakeChild {
                exited: false,
                kills: Arc::new(AtomicUsize::new(0)),
                exits_after: None,
                requested_at: None,
                kill_fails: false,
            }),
            Box::new(TrackListIpc {
                tracks: Some(json!([
                    {"type": "video", "selected": true},
                    {"type": "audio", "selected": true, "external": false}
                ])),
                requests: requests.clone(),
                fail_command: false,
                commands: Arc::new(std::sync::Mutex::new(Vec::new())),
            }),
            test_timeouts(),
        );

        runtime
            .confirm_loaded_tracks(false, true)
            .expect("video and muxed audio are sufficient");
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        let _ = runtime.stop();
    }

    #[test]
    fn confirm_loaded_tracks_still_requires_the_expected_audio_roles() {
        let requests = Arc::new(AtomicUsize::new(0));
        let mut runtime = MpvRuntime::from_test_parts(
            Box::new(FakeChild {
                exited: false,
                kills: Arc::new(AtomicUsize::new(0)),
                exits_after: None,
                requested_at: None,
                kill_fails: false,
            }),
            Box::new(TrackListIpc {
                tracks: Some(json!([
                    {"type": "video", "selected": true},
                    {"type": "sub", "selected": true, "external": true}
                ])),
                requests: requests.clone(),
                fail_command: false,
                commands: Arc::new(std::sync::Mutex::new(Vec::new())),
            }),
            RuntimeTimeouts {
                request: Duration::from_millis(30),
                ..test_timeouts()
            },
        );

        assert_eq!(
            runtime.confirm_loaded_tracks(false, true),
            Err(MpvError::MediaLoadFailed)
        );
        assert!(requests.load(Ordering::SeqCst) > 1);
        let _ = runtime.stop();
    }

    #[test]
    fn missing_external_audio_is_a_retryable_media_failure() {
        let requests = Arc::new(AtomicUsize::new(0));
        let mut runtime = MpvRuntime::from_test_parts(
            Box::new(FakeChild {
                exited: false,
                kills: Arc::new(AtomicUsize::new(0)),
                exits_after: None,
                requested_at: None,
                kill_fails: false,
            }),
            Box::new(TrackListIpc {
                tracks: Some(json!([
                    {"type": "video", "selected": true},
                    {"type": "audio", "selected": true, "external": false}
                ])),
                requests,
                fail_command: false,
                commands: Arc::new(std::sync::Mutex::new(Vec::new())),
            }),
            RuntimeTimeouts {
                request: Duration::from_millis(30),
                ..test_timeouts()
            },
        );

        assert_eq!(
            runtime.confirm_loaded_tracks(true, false),
            Err(MpvError::MediaAudioLoadFailed)
        );
        let _ = runtime.stop();
    }

    #[test]
    fn rejected_audio_add_is_retryable_and_does_not_wait_for_timeout() {
        let requests = Arc::new(AtomicUsize::new(0));
        let mut runtime = MpvRuntime::from_test_parts(
            Box::new(FakeChild {
                exited: false,
                kills: Arc::new(AtomicUsize::new(0)),
                exits_after: None,
                requested_at: None,
                kill_fails: false,
            }),
            Box::new(RejectAudioAddIpc {
                requests: requests.clone(),
            }),
            test_timeouts(),
        );

        assert!(matches!(
            runtime.open_media(&valid_dual_stream_media(), MediaPolicy::strict()),
            Err(MpvError::MediaAudioLoadFailed)
        ));
        assert!(requests.load(Ordering::SeqCst) >= 4);
        let _ = runtime.stop();
    }

    #[test]
    fn audio_add_is_only_sent_after_the_primary_file_loaded() {
        let mut runtime = MpvRuntime::from_test_parts(
            Box::new(FakeChild {
                exited: false,
                kills: Arc::new(AtomicUsize::new(0)),
                exits_after: None,
                requested_at: None,
                kill_fails: false,
            }),
            Box::new(OrderedAudioAddIpc {
                file_loaded: false,
                video_headers_loaded: false,
                audio_headers_loaded: false,
                audio_added: false,
            }),
            test_timeouts(),
        );

        runtime
            .open_media(&valid_dual_stream_media(), MediaPolicy::strict())
            .expect("ordered dual-stream open");
        let _ = runtime.stop();
    }

    #[test]
    fn sha256_parser_accepts_upper_and_lower_hex_only() {
        assert!(
            parse_sha256("2CF24DBA5FB0A30E26E83B2AC5B9E29E1B161E5C1FA7425E73043362938B9824")
                .is_some()
        );
        assert!(
            parse_sha256("2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824")
                .is_some()
        );
        assert!(
            parse_sha256("2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b982z")
                .is_none()
        );
        assert!(parse_sha256("00").is_none());
    }

    #[test]
    fn sha256_pinning_hashes_the_exact_open_file_and_rejects_a_mismatch() {
        let path = env::current_exe().expect("test executable");
        // Hashing the test executable avoids depending on an installed mpv.
        let mut file = File::open(&path).expect("open test executable");
        let actual = sha256_file_until(&mut file, Instant::now() + Duration::from_secs(5))
            .expect("hash test executable");
        drop(file);
        let pinned = verify_mpv_executable(
            &path,
            parse_sha256(ZERO_HASH).expect("zero hash"),
            None,
            Instant::now() + Duration::from_secs(5),
        );
        assert_eq!(pinned.err(), Some(MpvError::IdentityMismatch));
        let verified =
            verify_mpv_executable(&path, actual, None, Instant::now() + Duration::from_secs(5))
                .expect("matching file digest");
        assert_eq!(
            verified.path,
            fs::canonicalize(&path).expect("canonical path")
        );

        let mismatched = verify_mpv_executable(
            &path,
            actual,
            Some(parse_sha256(ZERO_HASH).expect("zero hash")),
            Instant::now() + Duration::from_secs(5),
        );
        assert_eq!(
            mismatched.err(),
            Some(if cfg!(windows) {
                MpvError::SignerMissing
            } else {
                MpvError::SignerMismatch
            })
        );
    }

    #[test]
    fn hashing_observes_the_startup_deadline() {
        let path = env::current_exe().expect("test executable");
        let mut file = File::open(path).expect("open test executable");
        assert_eq!(
            sha256_file_until(&mut file, Instant::now()).err(),
            Some(MpvError::StartTimeout)
        );
    }

    #[test]
    fn environment_allowlist_drops_credentials_proxy_and_loader_hooks() {
        let input = [
            ("SystemRoot", "C:\\Windows"),
            ("PATH", "C:\\Windows\\System32"),
            ("DORIYA_ACCESS_TOKEN", "secret"),
            ("HTTP_PROXY", "http://proxy.invalid"),
            ("RUST_LOG", "trace"),
            ("__COMPAT_LAYER", "RunAsInvoker"),
        ]
        .into_iter()
        .map(|(name, value)| (OsString::from(name), OsString::from(value)))
        .collect::<Vec<_>>();

        let kept = sidecar_environment_from(input);
        assert_eq!(kept.len(), 2);
        assert!(kept
            .iter()
            .any(|(name, value)| { name == "SystemRoot" && value == "C:\\Windows" }));
        assert!(kept
            .iter()
            .any(|(name, _)| name.to_string_lossy().eq_ignore_ascii_case("PATH")));
        assert!(!kept.iter().any(|(name, _)| {
            matches!(
                name.to_string_lossy().to_ascii_uppercase().as_str(),
                "DORIYA_ACCESS_TOKEN" | "HTTP_PROXY" | "RUST_LOG" | "__COMPAT_LAYER"
            )
        }));
    }

    #[test]
    fn timeout_contracts_match_w0() {
        assert_eq!(MPV_STARTUP_TIMEOUT, Duration::from_secs(15));
        assert_eq!(MPV_IPC_TIMEOUT, Duration::from_secs(5));
        assert_eq!(MPV_MEDIA_OPEN_TIMEOUT, Duration::from_secs(30));
        assert_eq!(MPV_GRACEFUL_EXIT_TIMEOUT, Duration::from_millis(1500));
        assert_eq!(MPV_FORCED_EXIT_TIMEOUT, Duration::from_secs(2));
    }

    #[test]
    fn subtitle_ipc_shapes_match_the_runtime_allowlist() {
        let url = "https://media.example.invalid/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/subtitle.vtt";
        for command in [
            vec![json!("sub-add"), json!(url), json!("select")],
            vec![json!("set_property"), json!("sid"), json!("no")],
        ] {
            assert!(crate::player::ipc::command_allowed(&command));
        }
    }

    #[test]
    fn blocking_ipc_timeout_returns_without_joining_the_worker() {
        let worker = IpcWorker::new(
            Box::new(SlowIpc {
                delay: Duration::from_millis(250),
            }),
            Duration::from_millis(25),
        );
        let started = Instant::now();
        let result = worker.request_until(
            1,
            &[json!("get_property"), json!("pause")],
            Instant::now() + Duration::from_secs(1),
        );
        assert!(matches!(result, Err(IpcError::Timeout)));
        assert!(started.elapsed() < Duration::from_millis(150));
    }

    #[test]
    fn ipc_timeout_fails_closed_and_rejects_followup_requests() {
        let kills = Arc::new(AtomicUsize::new(0));
        let mut runtime = MpvRuntime::from_test_parts(
            Box::new(FakeChild {
                exited: false,
                kills: kills.clone(),
                exits_after: None,
                requested_at: None,
                kill_fails: false,
            }),
            Box::new(SlowIpc {
                delay: Duration::from_millis(250),
            }),
            RuntimeTimeouts {
                request: Duration::from_millis(20),
                forced_exit: Duration::from_millis(20),
                ..test_timeouts()
            },
        );

        let started = Instant::now();
        assert!(matches!(
            runtime.command(&[json!("get_property"), json!("pause")]),
            Err(MpvError::IpcTimeout)
        ));
        assert!(matches!(
            runtime.command(&[json!("get_property"), json!("pause")]),
            Err(MpvError::Exited)
        ));
        assert_eq!(kills.load(Ordering::SeqCst), 1);
        assert!(started.elapsed() < Duration::from_millis(200));
    }

    #[test]
    fn ipc_errors_map_to_stable_safe_codes() {
        assert_eq!(MpvError::from(IpcError::Timeout).code(), "mpv_ipc_timeout");
        assert_eq!(
            MpvError::from(IpcError::Protocol).code(),
            "mpv_ipc_protocol"
        );
        assert_eq!(
            MpvError::from(IpcError::Rejected).code(),
            "mpv_ipc_rejected"
        );
        assert_eq!(MpvError::from(IpcError::Io).code(), "mpv_ipc_io");
        assert_eq!(MpvError::from(IpcError::Closed).code(), "mpv_ipc_io");
    }

    #[test]
    fn media_open_timeout_is_bounded_and_has_a_stable_error() {
        let kills = Arc::new(AtomicUsize::new(0));
        let mut runtime = MpvRuntime::from_test_parts(
            Box::new(FakeChild {
                exited: false,
                kills: kills.clone(),
                exits_after: None,
                requested_at: None,
                kill_fails: false,
            }),
            Box::new(QuickIpc { events: Vec::new() }),
            RuntimeTimeouts {
                media_open: Duration::from_millis(45),
                request: Duration::from_millis(10),
                ..test_timeouts()
            },
        );
        let started = Instant::now();
        assert!(matches!(
            runtime.open_media(&valid_media(), MediaPolicy::strict()),
            Err(MpvError::MediaOpenTimeout)
        ));
        assert!(started.elapsed() < Duration::from_millis(250));
        let report = runtime.stop();
        assert!(report.forced_termination);
        assert!(report.exit_confirmed);
        assert_eq!(kills.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn file_loaded_event_completes_media_open_without_second_state_machine() {
        let mut runtime = MpvRuntime::from_test_parts(
            Box::new(FakeChild {
                exited: false,
                kills: Arc::new(AtomicUsize::new(0)),
                exits_after: None,
                requested_at: None,
                kill_fails: false,
            }),
            Box::new(QuickIpc {
                events: vec![MpvEvent::StartFile, MpvEvent::FileLoaded],
            }),
            test_timeouts(),
        );
        let opened = runtime
            .open_media(&valid_media(), MediaPolicy::strict())
            .expect("file-loaded event");
        assert!(opened
            .events()
            .iter()
            .any(|event| matches!(event, MpvEvent::FileLoaded)));
        let _ = runtime.stop();
    }

    #[test]
    fn stale_end_file_events_cannot_abort_a_new_media_generation() {
        assert_eq!(
            media_event_error(
                &[
                    MpvEvent::EndFile(EndFileReason::Stop),
                    MpvEvent::StartFile,
                    MpvEvent::FileLoaded,
                ],
                false,
            ),
            None
        );
        assert_eq!(
            media_event_error(
                &[MpvEvent::StartFile, MpvEvent::EndFile(EndFileReason::Error)],
                false,
            ),
            Some(MpvError::MediaLoadFailed)
        );
    }

    #[test]
    fn stop_is_bounded_and_kills_a_child_that_ignores_quit() {
        let kills = Arc::new(AtomicUsize::new(0));
        let mut runtime = MpvRuntime::from_test_parts(
            Box::new(FakeChild {
                exited: false,
                kills: kills.clone(),
                exits_after: None,
                requested_at: None,
                kill_fails: false,
            }),
            Box::new(QuickIpc { events: Vec::new() }),
            test_timeouts(),
        );
        let started = Instant::now();
        let report = runtime.stop();
        assert!(report.forced_termination);
        assert!(!report.graceful_exit);
        assert!(report.exit_confirmed);
        assert_eq!(kills.load(Ordering::SeqCst), 1);
        assert!(started.elapsed() < Duration::from_millis(250));
    }

    #[test]
    fn stop_does_not_claim_exit_when_kill_fails() {
        let kills = Arc::new(AtomicUsize::new(0));
        let mut runtime = MpvRuntime::from_test_parts(
            Box::new(FakeChild {
                exited: false,
                kills: kills.clone(),
                exits_after: None,
                requested_at: None,
                kill_fails: true,
            }),
            Box::new(QuickIpc { events: Vec::new() }),
            test_timeouts(),
        );

        let report = runtime.stop();
        assert!(report.forced_termination);
        assert!(!report.exit_confirmed);
        assert_eq!(kills.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn graceful_exit_confirms_cleanup_before_forced_termination() {
        let kills = Arc::new(AtomicUsize::new(0));
        let mut runtime = MpvRuntime::from_test_parts(
            Box::new(FakeChild {
                exited: false,
                kills: kills.clone(),
                exits_after: Some(Duration::from_millis(5)),
                requested_at: None,
                kill_fails: false,
            }),
            Box::new(QuickIpc { events: Vec::new() }),
            test_timeouts(),
        );

        let report = runtime.stop();
        assert!(report.graceful_exit);
        assert!(report.exit_confirmed);
        assert!(!report.forced_termination);
        assert_eq!(kills.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn drop_uses_the_same_bounded_cleanup_path() {
        let kills = Arc::new(AtomicUsize::new(0));
        {
            let _runtime = MpvRuntime::from_test_parts(
                Box::new(FakeChild {
                    exited: false,
                    kills: kills.clone(),
                    exits_after: None,
                    requested_at: None,
                    kill_fails: false,
                }),
                Box::new(QuickIpc { events: Vec::new() }),
                test_timeouts(),
            );
        }
        assert_eq!(kills.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn random_pipe_names_are_prefixed_and_unique() {
        let first = next_pipe_path().expect("first pipe");
        let second = next_pipe_path().expect("second pipe");
        let first = first.to_string_lossy();
        let second = second.to_string_lossy();
        assert!(first.starts_with(PIPE_NAME_PREFIX));
        assert_eq!(first.len(), PIPE_NAME_PREFIX.len() + 32);
        assert_ne!(first, second);
    }

    /// Opt-in smoke against the real installed mpv. It exercises the exact
    /// production spawn path (restricted handle inheritance, `fd://0` IPC,
    /// Job Object, identity checks) plus a loopback Range fixture and a
    /// capability-shaped VTT subtitle.
    ///
    /// Run with:
    /// `cargo test --locked real_mpv_end_to_end -- --ignored --nocapture`
    #[test]
    #[ignore = "requires an installed mpv and a desktop session for --wid"]
    fn real_mpv_end_to_end_loads_subtitle_and_seeks() {
        run_real_mpv_smoke(false);
    }

    #[test]
    #[ignore = "requires an installed mpv and a desktop session for --wid"]
    fn real_mpv_end_to_end_dual_stream_headers_and_seeks() {
        for run in 1..=3 {
            eprintln!("dual-stream smoke run {run}/3");
            run_real_mpv_smoke(true);
        }
    }

    #[test]
    #[ignore = "requires an installed mpv and a desktop session for --wid"]
    fn real_mpv_appcontainer_ipc_wid_and_loopback_denial() {
        run_real_mpv_isolation_smoke();
    }

    #[test]
    #[ignore = "requires an installed mpv and a desktop session for --wid"]
    fn real_mpv_job_restricted_wid_window() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};

        let fixture = fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../spikes/windows-player/fixtures/synthetic/s1-h264-aac.mp4"),
        )
        .expect("read synthetic video fixture");
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind fixture");
        let port = listener.local_addr().expect("fixture addr").port();
        let accepted = Arc::new(Mutex::new(Vec::<String>::new()));
        let accepted_clone = accepted.clone();
        listener.set_nonblocking(true).expect("nonblocking fixture");
        let stop_fixture = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_fixture_thread = stop_fixture.clone();
        let fixture_thread = std::thread::spawn(move || {
            while !stop_fixture_thread.load(std::sync::atomic::Ordering::SeqCst) {
                let stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                    Err(_) => break,
                };
                let mut stream = stream;
                let mut reader = BufReader::new(stream.try_clone().expect("clone fixture"));
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                accepted_clone.lock().expect("fixture requests").push(line);
                let mut range = None;
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
                        break;
                    }
                    if header.to_ascii_lowercase().starts_with("range:") {
                        range = header
                            .split_once(':')
                            .map(|(_, value)| value.trim().to_owned());
                    }
                }
                let (start, end, partial) = match range.as_deref() {
                    Some(value) => {
                        let (start, end) =
                            value.trim_start_matches("bytes=").split_once('-').unwrap();
                        let start = start.parse::<usize>().unwrap_or(0);
                        let end = end.parse::<usize>().unwrap_or(fixture.len() - 1);
                        (start, end.min(fixture.len() - 1), true)
                    }
                    None => (0, fixture.len() - 1, false),
                };
                let body = &fixture[start..=end];
                let mut response = format!(
                    "HTTP/1.1 {}\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\n\
                     Content-Length: {}\r\n",
                    if partial {
                        "206 Partial Content"
                    } else {
                        "200 OK"
                    },
                    body.len(),
                );
                if partial {
                    response.push_str(&format!(
                        "Content-Range: bytes {start}-{end}/{}\r\n",
                        fixture.len()
                    ));
                }
                response.push_str("Connection: close\r\n\r\n");
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.write_all(body);
            }
        });

        let application = hidden_test_window("DoriyaJobSandbox");
        let executable = env::var_os("DORIYA_MPV_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files\MPV Player\mpv.exe"));
        let digest = sha256_file(&executable);
        let launch = MpvLaunchConfig::new(executable, &digest, application.0)
            .expect("launch config")
            .with_sandbox(SandboxPolicy::JobRestricted);
        let policy = MediaPolicy::allow_loopback_http();
        let mut runtime =
            MpvRuntime::spawn_with_policy(launch, policy).expect("Job-restricted mpv must start");
        assert_eq!(runtime.isolation_mode(), "job-restricted");
        assert_job_restricted(&runtime);
        let media = crate::player::media::validate_media(
            crate::player::media::MediaLoadRequest {
                url: format!("http://127.0.0.1:{port}/video.mp4"),
                headers: Default::default(),
                audio: None,
            },
            policy,
        )
        .expect("valid fixture");
        runtime.open_media(&media, policy).expect("load video");
        thread::sleep(Duration::from_millis(150));
        let mpv_pid = runtime.child_pid().expect("mpv pid");
        let deadline = Instant::now() + Duration::from_secs(8);
        let (window, style, ex_style, visible, rect) = loop {
            let (window, style, ex_style, visible, rect) = mpv_child_window(application.0, mpv_pid);
            if window.is_some() && visible != 0 || Instant::now() >= deadline {
                break (window, style, ex_style, visible, rect);
            }
            thread::sleep(Duration::from_millis(25));
        };
        let window = window.expect("job-restricted mpv must attach a --wid child");
        assert_ne!(
            visible, 0,
            "job-restricted --wid child did not become visible"
        );
        assert_ne!(
            style & windows_sys::Win32::UI::WindowsAndMessaging::WS_VISIBLE as isize,
            0
        );
        assert!(rect.right > rect.left && rect.bottom > rect.top);
        assert!(!accepted.lock().expect("fixture requests").is_empty());
        eprintln!(
            "job-restricted --wid: pid={mpv_pid} hwnd={window:#x} style=0x{style:x} \
             exstyle=0x{ex_style:x} visible={visible}"
        );
        let report = runtime.stop();
        assert!(report.exit_confirmed, "{report:?}");
        assert!(!process_alive(mpv_pid), "mpv survived Job cleanup");
        stop_fixture.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = fixture_thread.join();
    }

    struct TestWindow(isize);

    impl Drop for TestWindow {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe {
                    windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow(
                        self.0 as *mut std::ffi::c_void,
                    );
                }
            }
        }
    }

    fn hidden_test_window(class_suffix: &str) -> TestWindow {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, RegisterClassW, ShowWindow, SW_SHOWNOACTIVATE, WNDCLASSW,
            WS_OVERLAPPEDWINDOW,
        };

        unsafe extern "system" fn window_proc(
            window: *mut std::ffi::c_void,
            message: u32,
            wparam: usize,
            lparam: isize,
        ) -> isize {
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::DefWindowProcW(
                    window, message, wparam, lparam,
                )
            }
        }

        let class_name = std::ffi::OsStr::new(class_suffix)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>();
        let class = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(window_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: unsafe { GetModuleHandleW(std::ptr::null()) },
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        let atom = unsafe { RegisterClassW(&class) };
        if atom == 0 {
            assert_eq!(
                unsafe { windows_sys::Win32::Foundation::GetLastError() },
                windows_sys::Win32::Foundation::ERROR_CLASS_ALREADY_EXISTS
            );
        }
        let window = unsafe {
            CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                320,
                180,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                GetModuleHandleW(std::ptr::null()),
                std::ptr::null(),
            )
        };
        assert!(!window.is_null());
        unsafe {
            ShowWindow(window, SW_SHOWNOACTIVATE);
        }
        TestWindow(window as isize)
    }

    fn sha256_file(path: &Path) -> String {
        let mut file = File::open(path).expect("open hashed executable");
        let mut digest = Sha256::new();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let read = file.read(&mut buffer).expect("hash executable");
            if read == 0 {
                break;
            }
            digest.update(&buffer[..read]);
        }
        digest
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    fn process_alive(pid: u32) -> bool {
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return false;
        }
        let mut code = 0u32;
        let queried = unsafe { GetExitCodeProcess(process, &mut code) } != 0;
        unsafe {
            CloseHandle(process);
        }
        queried && code == STILL_ACTIVE as u32
    }

    fn assert_job_restricted(runtime: &MpvRuntime) {
        let pid = runtime.child_pid().expect("child pid");
        let process = unsafe {
            windows_sys::Win32::System::Threading::OpenProcess(
                windows_sys::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            )
        };
        assert!(!process.is_null(), "open mpv for Job verification");
        let mut in_job = 0i32;
        let result = unsafe {
            windows_sys::Win32::System::JobObjects::IsProcessInJob(
                process,
                std::ptr::null_mut(),
                &mut in_job,
            )
        };
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(process);
        }
        assert_ne!(result, 0);
        assert_ne!(in_job, 0, "mpv is not in a Job Object");
    }

    fn assert_appcontainer_token(pid: u32) {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::Security::{
            GetTokenInformation, IsValidSid, TokenAppContainerSid, TokenIsAppContainer,
            TOKEN_APPCONTAINER_INFORMATION, TOKEN_QUERY,
        };
        use windows_sys::Win32::System::Threading::{
            OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
        };

        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        assert!(!process.is_null(), "open mpv for token verification");
        let mut token = std::ptr::null_mut();
        let opened = unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } != 0;
        unsafe {
            CloseHandle(process);
        }
        assert!(opened, "open mpv token");
        let mut is_app_container = 0u32;
        let mut returned = 0u32;
        let queried = unsafe {
            GetTokenInformation(
                token,
                TokenIsAppContainer,
                (&mut is_app_container as *mut u32).cast(),
                std::mem::size_of::<u32>() as u32,
                &mut returned,
            )
        } != 0;
        assert!(
            queried && is_app_container != 0,
            "mpv token is not an AppContainer"
        );
        let mut required = 0u32;
        unsafe {
            GetTokenInformation(
                token,
                TokenAppContainerSid,
                std::ptr::null_mut(),
                0,
                &mut required,
            );
        }
        assert_ne!(required, 0, "query AppContainer SID size");
        let mut storage = vec![0usize; (required as usize).div_ceil(std::mem::size_of::<usize>())];
        let queried = unsafe {
            GetTokenInformation(
                token,
                TokenAppContainerSid,
                storage.as_mut_ptr().cast(),
                required,
                &mut returned,
            )
        } != 0;
        assert!(queried, "query AppContainer SID");
        let info = unsafe { &*storage.as_ptr().cast::<TOKEN_APPCONTAINER_INFORMATION>() };
        assert!(!info.TokenAppContainer.is_null());
        assert_ne!(unsafe { IsValidSid(info.TokenAppContainer) }, 0);
        unsafe {
            CloseHandle(token);
        }
    }

    fn mpv_child_window(
        parent: isize,
        mpv_pid: u32,
    ) -> (
        Option<isize>,
        isize,
        isize,
        i32,
        windows_sys::Win32::Foundation::RECT,
    ) {
        use windows_sys::Win32::Foundation::{HWND, RECT};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            EnumChildWindows, GetClassNameW, GetParent, GetWindowLongPtrW, GetWindowRect,
            GetWindowThreadProcessId, IsWindowVisible, GWL_EXSTYLE, GWL_STYLE, WS_CHILD,
        };

        struct Context {
            parent: isize,
            mpv_pid: u32,
            window: Option<isize>,
            style: isize,
            ex_style: isize,
            visible: i32,
            rect: RECT,
        }

        unsafe extern "system" fn enum_child(window: HWND, lparam: isize) -> i32 {
            let context = unsafe { &mut *(lparam as *mut Context) };
            let mut owner = 0u32;
            unsafe {
                GetWindowThreadProcessId(window, &mut owner);
            }
            if owner != context.mpv_pid {
                return 1;
            }
            if unsafe { GetParent(window) } != context.parent as HWND {
                return 1;
            }
            let style = unsafe { GetWindowLongPtrW(window, GWL_STYLE) };
            if style & WS_CHILD as isize == 0 {
                return 1;
            }
            let mut class_name = [0u16; 128];
            let class_length =
                unsafe { GetClassNameW(window, class_name.as_mut_ptr(), class_name.len() as i32) };
            let class_name =
                String::from_utf16_lossy(&class_name[..usize::try_from(class_length).unwrap_or(0)]);
            let mut rect = RECT::default();
            unsafe {
                GetWindowRect(window, &mut rect);
            }
            eprintln!(
                "mpv --wid child: hwnd={window:?} class={class_name:?} pid={owner} \
                 style=0x{style:x} exstyle=0x{:x} visible={} rect={}x{}",
                unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) },
                unsafe { IsWindowVisible(window) },
                rect.right - rect.left,
                rect.bottom - rect.top,
            );
            context.window = Some(window as isize);
            context.style = style;
            context.ex_style = unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) };
            context.visible = unsafe { IsWindowVisible(window) };
            context.rect = rect;
            0
        }

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let mut context = Context {
                parent,
                mpv_pid,
                window: None,
                style: 0,
                ex_style: 0,
                visible: 0,
                rect: RECT::default(),
            };
            unsafe {
                EnumChildWindows(
                    parent as HWND,
                    Some(enum_child),
                    (&mut context as *mut Context) as isize,
                );
            }
            if context.window.is_some() || Instant::now() >= deadline {
                return (
                    context.window,
                    context.style,
                    context.ex_style,
                    context.visible,
                    context.rect,
                );
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn run_real_mpv_isolation_smoke() {
        use std::net::{TcpListener, TcpStream};
        use std::sync::atomic::{AtomicBool, Ordering};

        let application = hidden_test_window("DoriyaAppContainerSandbox");

        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback probe");
        let port = listener.local_addr().expect("loopback port").port();
        let accepted = std::sync::Arc::new(AtomicBool::new(false));
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let server = {
            let accepted = accepted.clone();
            let stop = stop.clone();
            std::thread::spawn(move || {
                listener
                    .set_nonblocking(true)
                    .expect("nonblocking listener");
                while !stop.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            accepted.store(true, Ordering::SeqCst);
                            use std::io::{BufRead, BufReader, Write};
                            stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
                            let mut reader =
                                BufReader::new(stream.try_clone().expect("clone probe stream"));
                            let mut request_line = String::new();
                            if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
                                continue;
                            }
                            let mut header = String::new();
                            while reader.read_line(&mut header).unwrap_or(0) > 0
                                && header != "\r\n"
                                && header != "\n"
                            {
                                header.clear();
                            }
                            let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        }
                        Err(error)
                            if error.kind() == std::io::ErrorKind::WouldBlock
                                || error.kind() == std::io::ErrorKind::TimedOut =>
                        {
                            thread::sleep(Duration::from_millis(25));
                        }
                        Err(_) => break,
                    }
                }
            })
        };

        let executable = env::var_os("DORIYA_MPV_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files\MPV Player\mpv.exe"));
        let digest = sha256_file(&executable);
        let profile = AppContainerProfile::create_or_derive()
            .expect("AppContainer profile creation requires a Medium-integrity test process");
        assert!(!profile.sid().is_empty());
        let launch = MpvLaunchConfig::new(executable, &digest, application.0)
            .expect("launch config")
            .with_sandbox(SandboxPolicy::AppContainerInternetOnly);
        let loopback_policy = MediaPolicy::allow_loopback_http();
        let mut runtime = MpvRuntime::spawn_with_policy(launch.clone(), loopback_policy)
            .expect("AppContainer mpv must start with fd://0 IPC");
        assert_eq!(runtime.isolation_mode(), "appcontainer-internet-only");
        assert_appcontainer_token(runtime.child_pid().expect("mpv pid"));
        let version = runtime
            .request_property("mpv-version")
            .expect("fd://0 IPC under AppContainer");
        assert!(version
            .as_ref()
            .and_then(Value::as_str)
            .is_some_and(|value| value.starts_with("mpv")));
        let mpv_pid = runtime.child_pid().expect("mpv process handle");
        let (mpv_window, style, ex_style, visible, rect) = mpv_child_window(application.0, mpv_pid);
        assert!(
            mpv_window.is_none(),
            "measured appcontainer --wid compatibility changed; update the policy before enabling it in production"
        );
        eprintln!(
            "AppContainer --wid limitation: pid={mpv_pid} child={mpv_window:?} style=0x{style:x} \
             exstyle=0x{ex_style:x} visible={visible} rect={}x{}",
            rect.right - rect.left,
            rect.bottom - rect.top
        );
        let exit_report = runtime.stop();
        assert!(exit_report.exit_confirmed, "{exit_report:?}");
        assert!(!process_alive(mpv_pid), "mpv survived AppContainer exit");
        let second_launch = MpvLaunchConfig::new(
            env::var_os("DORIYA_MPV_PATH")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\Program Files\MPV Player\mpv.exe")),
            &digest,
            application.0,
        )
        .expect("second launch config")
        .with_sandbox(SandboxPolicy::AppContainerInternetOnly);
        let mut runtime = MpvRuntime::spawn_with_policy(second_launch, loopback_policy)
            .expect("AppContainer mpv must restart with fd://0 IPC");
        let second_pid = runtime.child_pid().expect("second mpv process handle");
        let loopback_url = format!("http://127.0.0.1:{port}/denied.mp4");
        let load = runtime.command(&[json!("loadfile"), json!(loopback_url)]);
        assert!(load.is_ok(), "mpv accepted the loopback URL into its queue");
        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline && !accepted.load(Ordering::SeqCst) {
            let _ = runtime.request_property("time-pos");
            thread::sleep(Duration::from_millis(50));
        }
        assert!(
            !accepted.load(Ordering::SeqCst),
            "AppContainer without privateNetworkClientServer must not connect to 127.0.0.1"
        );
        let plain_executable = env::var_os("DORIYA_MPV_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files\MPV Player\mpv.exe"));
        let plain_launch =
            MpvLaunchConfig::new(plain_executable, &digest, application.0).expect("plain config");
        let mut plain = MpvRuntime::spawn_with_policy(plain_launch, loopback_policy)
            .expect("uncontained mpv must start");
        plain
            .command(&[
                json!("loadfile"),
                json!(format!("http://127.0.0.1:{port}/control.mp4")),
            ])
            .expect("plain loadfile");
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline && !accepted.load(Ordering::SeqCst) {
            let _ = plain.request_property("time-pos");
            thread::sleep(Duration::from_millis(50));
        }
        assert!(
            accepted.load(Ordering::SeqCst),
            "the control run must reach the loopback listener"
        );
        let report = plain.stop();
        assert!(report.exit_confirmed, "{report:?}");
        let report = runtime.stop();
        assert!(report.exit_confirmed, "{report:?}");
        assert!(
            !process_alive(second_pid),
            "mpv survived AppContainer cleanup"
        );
        stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", port));
        let _ = server.join();
    }

    fn run_real_mpv_smoke(dual_stream: bool) {
        use std::io::{BufRead, BufReader, Write};
        use std::net::{TcpListener, TcpStream};
        use std::sync::atomic::AtomicBool;
        use std::sync::Mutex;

        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, RegisterClassW, WNDCLASSW, WS_OVERLAPPEDWINDOW,
        };

        const CLASS_NAME: &[u16] = &[
            b'D' as u16,
            b'o' as u16,
            b'r' as u16,
            b'i' as u16,
            b'y' as u16,
            b'a' as u16,
            b'S' as u16,
            b'm' as u16,
            b'o' as u16,
            b'k' as u16,
            b'e' as u16,
            0,
        ];
        const VTT: &[u8] = b"WEBVTT\n\n00:00:00.000 --> 00:00:02.000\nDoriya smoke\n";

        unsafe extern "system" fn window_proc(
            window: *mut std::ffi::c_void,
            message: u32,
            wparam: usize,
            lparam: isize,
        ) -> isize {
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::DefWindowProcW(
                    window, message, wparam, lparam,
                )
            }
        }

        struct HiddenWindow(isize);
        impl Drop for HiddenWindow {
            fn drop(&mut self) {
                if self.0 != 0 {
                    // SAFETY: The handle is the hidden top-level window this
                    // test created and it is destroyed exactly once.
                    unsafe {
                        DestroyWindow(self.0 as *mut std::ffi::c_void);
                    }
                }
            }
        }

        fn hidden_window() -> HiddenWindow {
            let class = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(window_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: unsafe { GetModuleHandleW(std::ptr::null()) },
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: CLASS_NAME.as_ptr(),
            };
            // SAFETY: The class name is NUL-terminated and the struct is live.
            let atom = unsafe { RegisterClassW(&class) };
            if atom == 0 {
                // SAFETY: This only reads the calling thread's last-error value.
                let error = unsafe { windows_sys::Win32::Foundation::GetLastError() };
                assert_eq!(
                    error,
                    windows_sys::Win32::Foundation::ERROR_CLASS_ALREADY_EXISTS,
                    "register test window class"
                );
            }
            // SAFETY: The class is registered and all handles are either
            // process-owned or null.
            let window = unsafe {
                CreateWindowExW(
                    0,
                    CLASS_NAME.as_ptr(),
                    CLASS_NAME.as_ptr(),
                    WS_OVERLAPPEDWINDOW,
                    0,
                    0,
                    320,
                    180,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    GetModuleHandleW(std::ptr::null()),
                    std::ptr::null(),
                )
            };
            assert!(!window.is_null(), "create hidden test window");
            HiddenWindow(window as isize)
        }

        struct FixtureServer {
            // Kept last so the thread observes `stop` before the handle drops.
            stop: std::sync::Arc<AtomicBool>,
            thread: Option<std::thread::JoinHandle<()>>,
            port: u16,
        }
        impl Drop for FixtureServer {
            fn drop(&mut self) {
                self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
                let _ = TcpStream::connect(("127.0.0.1", self.port));
                if let Some(thread) = self.thread.take() {
                    let _ = thread.join();
                }
            }
        }

        #[allow(clippy::too_many_arguments)]
        fn serve(
            stream: &mut TcpStream,
            video: &[u8],
            media_path: &str,
            subtitle_path: &str,
            expected_referer: &str,
            expected_user_agent: &str,
            audio: Option<&[u8]>,
            audio_path: &str,
            expected_audio_referer: &str,
            expected_audio_user_agent: &str,
            requests: &Mutex<Vec<String>>,
        ) {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
            let mut reader = BufReader::new(stream.try_clone().expect("clone fixture stream"));
            let mut request_line = String::new();
            if reader.read_line(&mut request_line).is_err() {
                return;
            }
            let mut header_bytes = 0usize;
            let mut range = None;
            let head = request_line.starts_with("HEAD ");
            let mut referers = Vec::new();
            let mut user_agents = Vec::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                if line == "\r\n" || line == "\n" {
                    break;
                }
                header_bytes += line.len();
                assert!(header_bytes < 16 * 1024, "oversized fixture request");
                let (name, value) = line.split_once(':').unwrap_or((line.as_str(), ""));
                let name = name.to_ascii_lowercase();
                let value = value.trim();
                if name == "range" {
                    range = Some(value.to_owned());
                } else if name == "referer" {
                    referers.push(value.to_owned());
                } else if name == "user-agent" {
                    user_agents.push(value.to_owned());
                }
            }
            let target = request_line.split_whitespace().nth(1).unwrap_or("");
            requests
                .lock()
                .expect("fixture request log")
                .push(request_line.trim_end().to_owned());

            // Each stream must carry its own headers on every request,
            // including Range reconnects after a seek. mpv appends its own
            // User-Agent after the injected value, so that line is a
            // containment check while Referer is exact.
            let expected = if target == audio_path {
                (expected_audio_referer, expected_audio_user_agent)
            } else if target == media_path {
                (expected_referer, expected_user_agent)
            } else {
                ("", "")
            };
            let is_media_path = target == media_path || target == audio_path;
            let cross_stream_leak = if target == audio_path {
                referers.iter().any(|value| value == expected_referer)
                    || user_agents
                        .iter()
                        .any(|value| value.contains(expected_user_agent))
            } else if target == media_path {
                referers.iter().any(|value| value == expected_audio_referer)
                    || user_agents
                        .iter()
                        .any(|value| value.contains(expected_audio_user_agent))
            } else {
                false
            };
            let header_mismatch = is_media_path
                && (!referers.iter().any(|value| value == expected.0)
                    || !user_agents.iter().any(|value| value.contains(expected.1))
                    || cross_stream_leak);
            let (status, headers, body): (&str, Vec<String>, &[u8]) = if header_mismatch {
                (
                    "403 Forbidden",
                    vec!["Content-Length: 0".to_owned()],
                    &[][..],
                )
            } else if target == subtitle_path {
                (
                    "200 OK",
                    vec![
                        "Content-Type: text/vtt".to_owned(),
                        format!("Content-Length: {}", VTT.len()),
                    ],
                    VTT,
                )
            } else if target == media_path || audio.is_some_and(|_| target == audio_path) {
                let (body, content_type) = if target == audio_path {
                    (
                        audio.expect("audio path only exists for a dual-stream fixture"),
                        "audio/mp4",
                    )
                } else {
                    (video, "video/mp4")
                };
                let size = body.len();
                let (start, end, partial) = match range.as_deref() {
                    Some(value) => {
                        let value = value.trim_start_matches("bytes=");
                        let (start, end) = value.split_once('-').unwrap_or(("0", ""));
                        let start = start.parse::<usize>().unwrap_or(0).min(size - 1);
                        let end = if end.is_empty() {
                            size - 1
                        } else {
                            end.parse::<usize>().unwrap_or(size - 1).min(size - 1)
                        };
                        (start, end, true)
                    }
                    None => (0, size - 1, false),
                };
                let slice = &body[start..=end];
                let mut headers = vec![
                    format!("Content-Type: {content_type}"),
                    "Accept-Ranges: bytes".to_owned(),
                    format!("Content-Length: {}", slice.len()),
                ];
                if partial {
                    headers.push(format!("Content-Range: bytes {start}-{end}/{size}"));
                }
                (
                    if partial {
                        "206 Partial Content"
                    } else {
                        "200 OK"
                    },
                    headers,
                    slice,
                )
            } else {
                (
                    "404 Not Found",
                    vec!["Content-Length: 0".to_owned()],
                    &[][..],
                )
            };

            let mut response = format!("HTTP/1.1 {status}\r\nConnection: close\r\n");
            for header in headers {
                response.push_str(&header);
                response.push_str("\r\n");
            }
            response.push_str("\r\n");
            let _ = stream.write_all(response.as_bytes());
            if !head {
                let _ = stream.write_all(body);
            }
            let _ = stream.flush();
        }

        let fixture_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("..")
            .join("spikes/windows-player/fixtures/synthetic");
        let media_path = fixture_root.join(if dual_stream {
            "s1-video-only.mp4"
        } else {
            "s1-h264-aac.mp4"
        });
        let media = fs::read(&media_path).expect("read synthetic fixture");
        let audio = dual_stream.then(|| {
            fs::read(fixture_root.join("s1-audio-only.mp4")).expect("read synthetic audio fixture")
        });
        let token = format!("doriya-smoke-{}", std::process::id());
        let media_target = format!(
            "/{token}/{}",
            if dual_stream {
                "s1-video-only.mp4"
            } else {
                "s1-h264-aac.mp4"
            }
        );
        let audio_target = format!("/{token}/s1-audio-only.mp4");
        let subtitle_target =
            "/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuvwx/subtitle.vtt"
                .to_owned();
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind fixture");
        let port = listener.local_addr().expect("fixture addr").port();
        let subtitle_url = format!("http://127.0.0.1:{port}{subtitle_target}");
        let media_url = format!("http://127.0.0.1:{port}{media_target}");
        let audio_url = format!("http://127.0.0.1:{port}{audio_target}");
        let referer = "https://www.bilibili.com/".to_owned();
        let user_agent = "Doriya-W2-Smoke/1".to_owned();
        // mpv has one global `http-header-fields` property. The runtime
        // installs the video value before `loadfile` and switches to the audio
        // value only after the primary file has loaded, immediately before
        // `audio-add`. Distinct values expose any cross-stream inheritance.
        let audio_referer = "https://www.bilibili.com/audio/".to_owned();
        let audio_user_agent = "Doriya-W3-Audio-Headers/1".to_owned();
        let policy = MediaPolicy::allow_loopback_http();

        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let requests = std::sync::Arc::new(Mutex::new(Vec::new()));
        let thread = {
            let stop = stop.clone();
            let requests = requests.clone();
            let media = media.clone();
            let media_target = media_target.clone();
            let audio = audio.clone();
            let audio_target = audio_target.clone();
            let subtitle_target = subtitle_target.clone();
            let referer = referer.clone();
            let user_agent = user_agent.clone();
            let audio_referer = audio_referer.clone();
            let audio_user_agent = audio_user_agent.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    if stop.load(std::sync::atomic::Ordering::SeqCst) {
                        break;
                    }
                    let Ok(mut stream) = stream else { continue };
                    let media = media.clone();
                    let media_target = media_target.clone();
                    let audio = audio.clone();
                    let audio_target = audio_target.clone();
                    let subtitle_target = subtitle_target.clone();
                    let referer = referer.clone();
                    let user_agent = user_agent.clone();
                    let audio_referer = audio_referer.clone();
                    let audio_user_agent = audio_user_agent.clone();
                    let requests = requests.clone();
                    // mpv opens speculative connections and keeps them idle;
                    // one thread per connection keeps later GETs from being
                    // serialized behind them.
                    std::thread::spawn(move || {
                        serve(
                            &mut stream,
                            &media,
                            &media_target,
                            &subtitle_target,
                            &referer,
                            &user_agent,
                            audio.as_deref(),
                            &audio_target,
                            &audio_referer,
                            &audio_user_agent,
                            &requests,
                        );
                    });
                }
            })
        };
        let fixture = FixtureServer {
            stop,
            thread: Some(thread),
            port,
        };
        let missing_audio: Option<ValidatedMedia> = dual_stream.then(|| {
            validate_media(
                MediaLoadRequest {
                    url: media_url.clone(),
                    headers: [
                        ("Referer".to_owned(), referer.clone()),
                        ("User-Agent".to_owned(), user_agent.clone()),
                    ]
                    .into_iter()
                    .collect(),
                    audio: Some(crate::player::media::MediaStreamRequest {
                        url: format!("http://127.0.0.1:{port}/{token}/missing-audio.mp4"),
                        headers: [
                            ("Referer".to_owned(), referer.clone()),
                            ("User-Agent".to_owned(), user_agent.clone()),
                        ]
                        .into_iter()
                        .collect(),
                    }),
                },
                policy,
            )
            .expect("valid missing-audio media shape")
        });

        let application = hidden_window();
        let executable = env::var_os("DORIYA_MPV_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files\MPV Player\mpv.exe"));
        let digest = {
            let mut file = File::open(&executable).expect("open mpv");
            let mut digest = Sha256::new();
            let mut buffer = [0u8; 64 * 1024];
            loop {
                let read = file.read(&mut buffer).expect("hash mpv");
                if read == 0 {
                    break;
                }
                digest.update(&buffer[..read]);
            }
            digest
                .finalize()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        };
        let launch = MpvLaunchConfig::new(executable, &digest, application.0).expect("launch cfg");
        let spawned_at = Instant::now();
        let mut runtime = match MpvRuntime::spawn_with_policy(launch, policy) {
            Ok(runtime) => runtime,
            Err(error) => panic!("spawn real mpv: {error:?}"),
        };
        eprintln!(
            "spawn + fd://0 first acknowledgement: {:?}",
            spawned_at.elapsed()
        );
        eprintln!("fixture pid={} port={port}", std::process::id());

        let version = runtime
            .request_property("mpv-version")
            .expect("mpv-version over fd ipc");
        assert!(
            version
                .as_ref()
                .and_then(Value::as_str)
                .is_some_and(|value| value.starts_with("mpv")),
            "mpv must answer the version property: {version:?}"
        );

        let media = validate_media(
            MediaLoadRequest {
                url: media_url,
                headers: [
                    ("Referer".to_owned(), referer.clone()),
                    ("User-Agent".to_owned(), user_agent.clone()),
                ]
                .into_iter()
                .collect(),
                audio: audio.map(|_| crate::player::media::MediaStreamRequest {
                    url: audio_url,
                    headers: [
                        ("Referer".to_owned(), audio_referer.clone()),
                        ("User-Agent".to_owned(), audio_user_agent.clone()),
                    ]
                    .into_iter()
                    .collect(),
                }),
            },
            policy,
        )
        .expect("validate fixture media");
        runtime
            .open_media(&media, policy)
            .expect("load fixture through mpv");
        runtime
            .confirm_loaded_tracks(dual_stream, !dual_stream)
            .expect("confirm video and audio roles");
        runtime
            .command(&[json!("sub-add"), json!(subtitle_url), json!("select")])
            .expect("attach vtt subtitle");
        let tracks = runtime
            .request_property("track-list")
            .expect("read tracks")
            .expect("track list");
        let tracks = TrackSelection::from_value(Some(&tracks)).expect("parse tracks");
        assert!(
            tracks.has_selected(TrackKind::Subtitle, Some(true)),
            "external subtitle must be selected"
        );
        runtime
            .command(&[json!("set_property"), json!("sid"), json!("no")])
            .expect("disable subtitle");
        let tracks = runtime
            .request_property("track-list")
            .expect("read tracks")
            .expect("track list");
        let tracks = TrackSelection::from_value(Some(&tracks)).expect("parse tracks");
        assert!(
            !tracks.has_selected(TrackKind::Subtitle, None),
            "sid=no must deselect every subtitle"
        );
        let positions: &[f64] = if dual_stream {
            &[
                1.0, 2.0, 0.5, 2.5, 1.5, 0.75, 2.25, 1.25, 2.75, 0.25, 1.0, 2.0, 0.5, 2.5, 1.5,
                0.75, 2.25, 1.25, 2.75, 0.25,
            ]
        } else {
            &[1.0, 0.5, 1.5, 2.0]
        };
        for position in positions.iter().copied() {
            runtime.seek_to(position).expect("seek fixture");
            // mpv reports `seeking=false` once the decoder has repositioned,
            // but `time-pos` can lag by a poll or two on a short synthetic
            // file, so allow a bounded convergence window instead of reading
            // once.
            let deadline = Instant::now() + Duration::from_secs(2);
            let observed = loop {
                let observed = runtime
                    .request_property("time-pos")
                    .expect("read position")
                    .and_then(|value| value.as_f64())
                    .expect("numeric position");
                if (observed - position).abs() < 0.25 || Instant::now() >= deadline {
                    break observed;
                }
                thread::sleep(Duration::from_millis(25));
            };
            assert!(
                (observed - position).abs() < 0.25,
                "seek must land near {position}s, got {observed}"
            );
        }
        runtime
            .command(&[json!("set_property"), json!("pause"), json!(true)])
            .expect("pause");
        if let Some(missing_audio) = missing_audio.as_ref() {
            match runtime.open_media(missing_audio, policy) {
                Err(MpvError::MediaAudioLoadFailed) => {}
                Ok(_) => assert_eq!(
                    runtime.confirm_loaded_tracks(true, false),
                    Err(MpvError::MediaAudioLoadFailed),
                    "a missing external audio source must fail closed"
                ),
                Err(error) => {
                    panic!("a missing external audio source returned unexpected error: {error:?}")
                }
            }
        }

        let report = runtime.stop();
        assert!(report.exit_confirmed, "mpv must exit: {report:?}");
        drop(application);
        drop(fixture);
        assert!(
            requests
                .lock()
                .expect("fixture request log")
                .iter()
                .any(|line| line.contains(&media_target) && line.starts_with("GET ")),
            "mpv must GET the fixture media"
        );
        assert!(
            requests
                .lock()
                .expect("fixture request log")
                .iter()
                .any(|line| line.contains(&subtitle_target)),
            "mpv must fetch the VTT capability"
        );
        if dual_stream {
            assert!(
                requests
                    .lock()
                    .expect("fixture request log")
                    .iter()
                    .any(|line| line.contains(&audio_target) && line.starts_with("GET ")),
                "mpv must GET the external audio stream"
            );
        }
    }
}
