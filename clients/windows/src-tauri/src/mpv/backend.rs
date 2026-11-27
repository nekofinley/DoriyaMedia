//! mpv implementation of the sanitized playback backend contract.
//!
//! The backend owns the sidecar, video child window and playback state. URLs,
//! headers and ticket values never leave this module; the WebView only sees
//! the fixed `PlaybackView` projection.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;

use crate::models::{PlaybackControlCommand, PlaybackSubtitleView, PlaybackView};
use crate::player::controller::{BackendError, PlayerBackend, PreparedPlayback};
use crate::player::media::MediaPolicy;
use crate::player::state::{PlaybackCommand, PlaybackMetrics, PlayerState, PlayerStateMachine};

use super::runtime::{CleanupReport, MpvError, MpvLaunchConfig, MpvRuntime};
use super::surface_host::{SurfaceHost, SurfaceHostError};
use super::video_surface::{SurfaceBounds, VideoSurface};

const DEFAULT_VOLUME: f64 = 100.0;
const SUBTITLE_LOAD_FAILED: &str = "player_subtitle_load_failed";
const SUBTITLE_UNSUPPORTED: &str = "player_subtitle_unsupported";
const SUBTITLE_UNAVAILABLE: &str = "player_subtitle_unavailable";

#[derive(Clone, Debug, Eq, PartialEq)]
struct SubtitleState {
    id: String,
    language: String,
    label: String,
    url: Option<String>,
    default: bool,
    forced: bool,
    unavailable_code: Option<String>,
    selected: bool,
}

impl SubtitleState {
    fn view(&self) -> PlaybackSubtitleView {
        PlaybackSubtitleView {
            id: self.id.clone(),
            language: self.language.clone(),
            label: self.label.clone(),
            default: self.default,
            forced: self.forced,
            selected: self.selected,
            unavailable_code: self.unavailable_code.clone(),
        }
    }
}

#[derive(Clone)]
pub struct MpvBackendConfig {
    executable: PathBuf,
    sha256: String,
    signer_sha256: Option<String>,
    allow_loopback_http: bool,
    surface_host: Arc<dyn SurfaceHost>,
}

impl std::fmt::Debug for MpvBackendConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MpvBackendConfig")
            .field("executable", &self.executable)
            .field("sha256", &"<redacted>")
            .field(
                "signer_sha256",
                &self.signer_sha256.as_ref().map(|_| "<redacted>"),
            )
            .field("allow_loopback_http", &self.allow_loopback_http)
            .finish_non_exhaustive()
    }
}

impl MpvBackendConfig {
    #[cfg(test)]
    pub fn new(
        executable: impl Into<PathBuf>,
        sha256: impl Into<String>,
        allow_loopback_http: bool,
        surface_host: Arc<dyn SurfaceHost>,
    ) -> Result<Self, BackendError> {
        Self::new_with_signer(executable, sha256, None, allow_loopback_http, surface_host)
    }

    pub fn new_with_signer(
        executable: impl Into<PathBuf>,
        sha256: impl Into<String>,
        signer_sha256: Option<String>,
        allow_loopback_http: bool,
        surface_host: Arc<dyn SurfaceHost>,
    ) -> Result<Self, BackendError> {
        if let Some(signer) = signer_sha256.as_deref() {
            if !valid_sha256(signer) {
                return Err(BackendError::Rejected);
            }
        }
        Ok(Self {
            executable: executable.into(),
            sha256: sha256.into(),
            signer_sha256,
            allow_loopback_http,
            surface_host,
        })
    }
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

struct BackendState {
    runtime: Option<MpvRuntime>,
    surface: Option<VideoSurface>,
    machine: PlayerStateMachine,
    file_id: i64,
    duration_seconds: f64,
    last_position_seconds: f64,
    volume: f64,
    subtitles: Vec<SubtitleState>,
    subtitle_error_code: Option<String>,
}

impl BackendState {
    fn stopped(file_id: i64) -> Self {
        let mut machine = PlayerStateMachine::new();
        machine.stop();
        Self {
            runtime: None,
            surface: None,
            machine,
            file_id,
            duration_seconds: 0.0,
            last_position_seconds: 0.0,
            volume: DEFAULT_VOLUME,
            subtitles: Vec::new(),
            subtitle_error_code: None,
        }
    }

    fn shutdown(&mut self, host: &dyn SurfaceHost) -> (PlaybackView, CleanupReport) {
        let report = self
            .runtime
            .as_mut()
            .map(MpvRuntime::stop)
            .unwrap_or_default();
        self.runtime = None;
        if let Some(surface) = self.surface.take() {
            let _ = host.destroy_surface(surface);
        }
        self.machine.stop();
        self.duration_seconds = 0.0;
        self.last_position_seconds = 0.0;
        self.subtitles.clear();
        self.subtitle_error_code = None;
        let view = self.view();
        (
            PlaybackView {
                paused: true,
                ..view
            },
            report,
        )
    }

    fn is_empty(&self) -> bool {
        self.runtime.is_none() && self.surface.is_none()
    }

    fn view(&self) -> PlaybackView {
        let snapshot = self.machine.snapshot();
        let state = match snapshot.state {
            PlayerState::Stopped => "stopped",
            PlayerState::Starting => "starting",
            PlayerState::Ready => "ready",
            PlayerState::Opening => "opening",
            PlayerState::Playing => "playing",
            PlayerState::Paused => "paused",
            PlayerState::Exited => "stopped",
            PlayerState::Error => "failed",
        };
        PlaybackView {
            state: state.to_owned(),
            file_id: self.file_id,
            position_seconds: if snapshot.state == PlayerState::Error {
                self.last_position_seconds
            } else {
                snapshot.position_seconds.unwrap_or(0.0).max(0.0)
            },
            duration_seconds: snapshot
                .duration_seconds
                .filter(|duration| duration.is_finite() && *duration > 0.0)
                .unwrap_or(self.duration_seconds)
                .max(0.0),
            paused: snapshot.paused.unwrap_or(true),
            volume: snapshot.volume.unwrap_or(self.volume).clamp(0.0, 130.0),
            subtitles: self.subtitles.iter().map(SubtitleState::view).collect(),
            subtitle_error_code: self.subtitle_error_code.clone(),
            media_failed: snapshot.state == PlayerState::Error,
            error_code: snapshot.last_error_code.map(str::to_owned),
        }
    }

    fn read_number(&mut self, property: &str) -> Result<Option<f64>, BackendError> {
        let (value, events) = self
            .runtime
            .as_mut()
            .ok_or(BackendError::Exited)?
            .request_property_with_events(property)
            .map_err(map_runtime_error)?;
        for event in events {
            self.machine.apply_event(event);
        }
        let value = value.and_then(|value| value.as_f64());
        if property == "time-pos" {
            if let Some(position) =
                value.filter(|position| position.is_finite() && *position >= 0.0)
            {
                self.last_position_seconds = position;
            }
        }
        Ok(value)
    }

    fn read_bool(&mut self, property: &str) -> Result<Option<bool>, BackendError> {
        let (value, events) = self
            .runtime
            .as_mut()
            .ok_or(BackendError::Exited)?
            .request_property_with_events(property)
            .map_err(map_runtime_error)?;
        for event in events {
            self.machine.apply_event(event);
        }
        Ok(value.and_then(|value| value.as_bool()))
    }
}

pub struct MpvBackend {
    config: MpvBackendConfig,
    state: Mutex<BackendState>,
    bounds: Mutex<Option<SurfaceBounds>>,
}

impl MpvBackend {
    pub fn new(config: MpvBackendConfig) -> Self {
        Self {
            config,
            state: Mutex::new(BackendState::stopped(0)),
            bounds: Mutex::new(None),
        }
    }

    fn lock_state(&self) -> Result<std::sync::MutexGuard<'_, BackendState>, BackendError> {
        self.state.lock().map_err(|_| BackendError::Rejected)
    }

    fn refresh_metrics(state: &mut BackendState) -> Result<(), BackendError> {
        let position = state.read_number("time-pos")?;
        let duration = state.read_number("duration")?;
        let paused = state.read_bool("pause")?;
        let volume = state.read_number("volume")?;
        state.machine.update_metrics(PlaybackMetrics {
            position_seconds: position,
            duration_seconds: duration,
            paused,
            volume,
        });
        Ok(())
    }

    fn ensure_runtime_alive(state: &mut BackendState) -> Result<(), BackendError> {
        state.read_bool("pause").map(|_| ())
    }
}

impl PlayerBackend for MpvBackend {
    fn open(&self, media: PreparedPlayback) -> Result<PlaybackView, BackendError> {
        let mut state = self.lock_state()?;
        let _ = state.shutdown(self.config.surface_host.as_ref());
        let surface = self
            .config
            .surface_host
            .create_surface()
            .map_err(map_surface_host_error)?;
        let policy = if self.config.allow_loopback_http {
            MediaPolicy::allow_loopback_http()
        } else {
            MediaPolicy::strict()
        };
        let launch = match MpvLaunchConfig::new_with_signer(
            self.config.executable.clone(),
            &self.config.sha256,
            self.config.signer_sha256.as_deref(),
            surface.hwnd(),
        ) {
            Ok(launch) => launch,
            Err(_) => {
                let _ = self.config.surface_host.destroy_surface(surface);
                return Err(BackendError::Rejected);
            }
        };
        let mut runtime = match MpvRuntime::spawn_with_policy(launch, policy) {
            Ok(runtime) => runtime,
            Err(error) => {
                let _ = self.config.surface_host.destroy_surface(surface);
                return Err(map_runtime_error(error));
            }
        };
        let volume = state.volume.clamp(0.0, 130.0);
        state.machine.begin_start();
        state.machine.mark_ready();
        state
            .machine
            .begin_open(now_millis(), media.media().audio().is_some());
        if let Err(error) =
            runtime.command(&[json!("set_property"), json!("volume"), json!(volume)])
        {
            let _ = runtime.stop();
            let _ = self.config.surface_host.destroy_surface(surface);
            return Err(map_runtime_error(error));
        }
        let opened = match runtime.open_media(media.media(), policy) {
            Ok(opened) => opened,
            Err(error) => {
                let _ = runtime.stop();
                let _ = self.config.surface_host.destroy_surface(surface);
                return Err(map_runtime_error(error));
            }
        };
        for event in opened.events() {
            state.machine.apply_event(*event);
        }
        if let Err(error) = runtime.confirm_loaded_tracks(
            media.media().audio().is_some(),
            media.muxed_audio_expected(),
        ) {
            let _ = runtime.stop();
            let _ = self.config.surface_host.destroy_surface(surface);
            return Err(map_track_confirmation_error(error));
        }
        if !state.machine.snapshot().media_loaded {
            let _ = runtime.stop();
            let _ = self.config.surface_host.destroy_surface(surface);
            return Err(BackendError::MediaLoadFailed);
        }
        // Subtitles are an optional enhancement. A capability can expire or
        // fail independently of the verified media and audio roles.
        let mut subtitles = subtitle_states(media.subtitles());
        let selected_subtitle = preferred_subtitle_index(&subtitles);
        let subtitle_error_code = match selected_subtitle {
            Some(index) => attach_subtitle(&mut runtime, &mut subtitles, index).err(),
            None => None,
        };
        state.machine.mark_audio_attached();
        if let Some(position) = media.start_position_seconds() {
            if let Err(error) = runtime.seek_to(position) {
                let _ = runtime.stop();
                let _ = self.config.surface_host.destroy_surface(surface);
                return Err(map_runtime_error(error));
            }
        }
        if let Err(error) = runtime.command(&[json!("set_property"), json!("pause"), json!(false)])
        {
            let _ = runtime.stop();
            let _ = self.config.surface_host.destroy_surface(surface);
            return Err(map_runtime_error(error));
        }
        state.runtime = Some(runtime);
        state.surface = Some(surface);
        state.file_id = media.file_id();
        state.duration_seconds = media.duration_seconds();
        state.volume = volume;
        state.subtitles = subtitles;
        state.subtitle_error_code = subtitle_error_code;
        let requested_bounds = *self.bounds.lock().map_err(|_| BackendError::Rejected)?;
        if let Some(bounds) = requested_bounds {
            let surface = state.surface.as_mut().ok_or(BackendError::Exited)?;
            if let Err(error) = self
                .config
                .surface_host
                .set_surface_bounds(surface, bounds, true)
            {
                let _ = state.shutdown(self.config.surface_host.as_ref());
                return Err(map_surface_host_error(error));
            }
        }
        if let Err(error) = Self::refresh_metrics(&mut state) {
            let _ = state.shutdown(self.config.surface_host.as_ref());
            return Err(error);
        }
        Ok(state.view())
    }

    fn control(
        &self,
        command: PlaybackControlCommand,
        value: Option<f64>,
    ) -> Result<PlaybackView, BackendError> {
        let mut state = self.lock_state()?;
        Self::ensure_runtime_alive(&mut state)?;
        state.runtime.as_mut().ok_or(BackendError::Exited)?;
        let state_command = match command {
            PlaybackControlCommand::Pause => {
                state
                    .runtime
                    .as_mut()
                    .ok_or(BackendError::Exited)?
                    .command(&[json!("set_property"), json!("pause"), json!(true)])
                    .map_err(map_runtime_error)?;
                PlaybackCommand::Pause
            }
            PlaybackControlCommand::Play => {
                state
                    .runtime
                    .as_mut()
                    .ok_or(BackendError::Exited)?
                    .command(&[json!("set_property"), json!("pause"), json!(false)])
                    .map_err(map_runtime_error)?;
                PlaybackCommand::Play
            }
            PlaybackControlCommand::TogglePause => {
                let paused = state.read_bool("pause")?.unwrap_or(false);
                state
                    .runtime
                    .as_mut()
                    .ok_or(BackendError::Exited)?
                    .command(&[json!("set_property"), json!("pause"), json!(!paused)])
                    .map_err(map_runtime_error)?;
                if paused {
                    PlaybackCommand::Play
                } else {
                    PlaybackCommand::Pause
                }
            }
            PlaybackControlCommand::Seek => {
                let current = state.read_number("time-pos")?.unwrap_or(0.0);
                let target = value.ok_or(BackendError::Rejected)?;
                let delta = target - current;
                state
                    .runtime
                    .as_mut()
                    .ok_or(BackendError::Exited)?
                    .command(&[json!("seek"), json!(delta), json!("relative")])
                    .map_err(map_runtime_error)?;
                PlaybackCommand::SeekRelativeMillis((delta * 1000.0).round() as i64)
            }
            PlaybackControlCommand::Volume => {
                let volume = value.ok_or(BackendError::Rejected)?.clamp(0.0, 130.0);
                state
                    .runtime
                    .as_mut()
                    .ok_or(BackendError::Exited)?
                    .command(&[json!("set_property"), json!("volume"), json!(volume)])
                    .map_err(map_runtime_error)?;
                PlaybackCommand::SetVolume(volume.round() as u16)
            }
            PlaybackControlCommand::Subtitle => {
                let Some(value) = value.filter(|value| value.is_finite() && *value >= 0.0) else {
                    state.subtitle_error_code = Some(SUBTITLE_UNAVAILABLE.to_owned());
                    return Ok(state.view());
                };
                if value.fract() != 0.0 {
                    state.subtitle_error_code = Some(SUBTITLE_UNAVAILABLE.to_owned());
                    return Ok(state.view());
                }
                let subtitle_id = value
                    .to_string()
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| index.checked_sub(1));
                let Some(subtitle_id) = subtitle_id else {
                    state
                        .runtime
                        .as_mut()
                        .ok_or(BackendError::Exited)?
                        .command(&[json!("set_property"), json!("sid"), json!("no")])
                        .map_err(map_runtime_error)?;
                    for subtitle in &mut state.subtitles {
                        subtitle.selected = false;
                    }
                    state.subtitle_error_code = None;
                    return Ok(state.view());
                };
                let Some(subtitle) = state.subtitles.get(subtitle_id).cloned() else {
                    state.subtitle_error_code = Some(SUBTITLE_UNAVAILABLE.to_owned());
                    return Ok(state.view());
                };
                let Some(url) = subtitle.url.as_deref() else {
                    state.subtitle_error_code = Some(
                        subtitle
                            .unavailable_code
                            .clone()
                            .unwrap_or_else(|| SUBTITLE_UNAVAILABLE.to_owned()),
                    );
                    return Ok(state.view());
                };
                let command = [json!("sub-add"), json!(url), json!("select")];
                if !crate::player::ipc::command_allowed(&command) {
                    state.subtitle_error_code = Some(SUBTITLE_UNSUPPORTED.to_owned());
                    return Ok(state.view());
                }
                if state
                    .runtime
                    .as_mut()
                    .ok_or(BackendError::Exited)?
                    .command(&[
                        json!("set_property"),
                        json!("http-header-fields"),
                        json!([]),
                    ])
                    .is_err()
                {
                    state.subtitle_error_code = Some(SUBTITLE_LOAD_FAILED.to_owned());
                    return Ok(state.view());
                }
                if state
                    .runtime
                    .as_mut()
                    .ok_or(BackendError::Exited)?
                    .command(&command)
                    .is_err()
                {
                    state.subtitle_error_code = Some(SUBTITLE_LOAD_FAILED.to_owned());
                    return Ok(state.view());
                }
                for (index, candidate) in state.subtitles.iter_mut().enumerate() {
                    candidate.selected = index == subtitle_id;
                }
                state.subtitle_error_code = None;
                PlaybackCommand::SelectSubtitle
            }
        };
        state
            .machine
            .control(state_command)
            .map_err(|_| BackendError::Rejected)?;
        let _ = state.machine.take_pending_seek_millis();
        let _ = state.machine.take_pending_volume();
        Self::refresh_metrics(&mut state)?;
        Ok(state.view())
    }

    fn snapshot(&self) -> PlaybackView {
        let Ok(mut state) = self.lock_state() else {
            return PlaybackView {
                state: "failed".to_owned(),
                file_id: 0,
                position_seconds: 0.0,
                duration_seconds: 0.0,
                paused: true,
                volume: DEFAULT_VOLUME,
                subtitles: Vec::new(),
                subtitle_error_code: None,
                media_failed: true,
                error_code: Some("player_state_unavailable".to_owned()),
            };
        };
        if state.runtime.is_some() {
            if let Err(error) = Self::refresh_metrics(&mut state) {
                // A transient metrics failure is not proof that the process
                // exited. Keep the last known projection unless runtime
                // cleanup has actually removed the process.
                if matches!(error, BackendError::Exited | BackendError::IpcTimeout) {
                    let _ = state.shutdown(self.config.surface_host.as_ref());
                    state
                        .machine
                        .fail(crate::player::state::PlayerError::Exited);
                }
            }
        }
        state.view()
    }

    fn stop(&self) -> Result<PlaybackView, BackendError> {
        let Ok(mut state) = self.lock_state() else {
            return Err(BackendError::StopFailed);
        };
        if state.is_empty() {
            return Ok(state.view());
        }
        let had_runtime = state.runtime.is_some();
        let (view, report) = state.shutdown(self.config.surface_host.as_ref());
        if had_runtime && !report.exit_confirmed {
            // Cleanup was attempted but could not prove that a live child
            // exited. The Job Object remains a last resort, but the WebView
            // must not show a false success.
            return Err(BackendError::StopFailed);
        }
        Ok(view)
    }

    fn set_bounds(&self, x: i32, y: i32, width: i32, height: i32) -> Result<(), BackendError> {
        let bounds = SurfaceBounds {
            x,
            y,
            width,
            height,
        };
        *self.bounds.lock().map_err(|_| BackendError::Rejected)? = Some(bounds);
        let mut state = self.lock_state()?;
        let Some(surface) = state.surface.as_mut() else {
            return Ok(());
        };
        let result = self
            .config
            .surface_host
            .set_surface_bounds(surface, bounds, true)
            .map(|_| ());
        if result.is_err() {
            // The surface host failed, so there is no trustworthy native
            // surface left. Stop the runtime as well: otherwise mpv continues
            // playing without a visible window while the UI reports failure.
            let _ = state.shutdown(self.config.surface_host.as_ref());
        }
        result.map_err(map_surface_host_error)
    }

    fn set_fullscreen(&self, fullscreen: bool) -> Result<(), BackendError> {
        let mut state = self.lock_state()?;
        let requested_bounds = *self.bounds.lock().map_err(|_| BackendError::Rejected)?;
        state.surface.as_ref().ok_or(BackendError::Exited)?;
        if let Err(error) = self.config.surface_host.set_window_fullscreen(fullscreen) {
            let _ = state.shutdown(self.config.surface_host.as_ref());
            return Err(map_surface_host_error(error));
        }
        let surface = state.surface.as_mut().ok_or(BackendError::Exited)?;
        let bounds = if fullscreen {
            match requested_bounds {
                Some(bounds) => bounds,
                None => surface.bounds(),
            }
        } else {
            requested_bounds.unwrap_or(surface.bounds())
        };
        let result = self
            .config
            .surface_host
            .set_surface_bounds(surface, bounds, true)
            .map(|_| ());
        if result.is_err() {
            let _ = state.shutdown(self.config.surface_host.as_ref());
        }
        result.map_err(map_surface_host_error)
    }
}

impl Drop for MpvBackend {
    fn drop(&mut self) {
        if let Ok(state) = self.state.get_mut() {
            let _ = state.shutdown(self.config.surface_host.as_ref());
        }
    }
}

fn map_runtime_error(error: MpvError) -> BackendError {
    match error {
        MpvError::ExecutableMissing | MpvError::InvalidExecutablePath => BackendError::NotInstalled,
        MpvError::MediaOpenTimeout => BackendError::MediaOpenTimeout,
        MpvError::MediaLoadFailed | MpvError::MediaAudioLoadFailed => BackendError::MediaLoadFailed,
        MpvError::Exited => BackendError::Exited,
        MpvError::IpcTimeout => BackendError::IpcTimeout,
        _ => BackendError::Rejected,
    }
}

fn subtitle_states(
    subtitles: &[crate::player::controller::PreparedSubtitle],
) -> Vec<SubtitleState> {
    subtitles
        .iter()
        .map(|subtitle| {
            let unavailable_code = if subtitle.format != crate::models::PlaybackSubtitleFormat::Vtt
                || subtitle.url.is_none()
            {
                Some(SUBTITLE_UNSUPPORTED.to_owned())
            } else {
                None
            };
            SubtitleState {
                id: subtitle.id.clone(),
                language: subtitle.language.clone(),
                label: subtitle.label.clone(),
                url: subtitle.url.clone(),
                default: subtitle.default,
                forced: subtitle.forced,
                unavailable_code,
                selected: false,
            }
        })
        .collect()
}

fn preferred_subtitle_index(subtitles: &[SubtitleState]) -> Option<usize> {
    let usable =
        |subtitle: &&SubtitleState| subtitle.url.is_some() && subtitle.unavailable_code.is_none();
    subtitles
        .iter()
        .enumerate()
        .find(|(_, subtitle)| subtitle.default && usable(subtitle))
        .or_else(|| {
            subtitles
                .iter()
                .enumerate()
                .find(|(_, subtitle)| subtitle.forced && usable(subtitle))
        })
        .or_else(|| {
            subtitles
                .iter()
                .enumerate()
                .find(|(_, subtitle)| usable(subtitle))
        })
        .map(|(index, _)| index)
}

fn attach_subtitle(
    runtime: &mut MpvRuntime,
    subtitles: &mut [SubtitleState],
    index: usize,
) -> Result<(), String> {
    let subtitle = subtitles
        .get_mut(index)
        .ok_or_else(|| SUBTITLE_LOAD_FAILED.to_owned())?;
    let Some(url) = subtitle.url.as_deref() else {
        subtitle.unavailable_code = Some(SUBTITLE_UNSUPPORTED.to_owned());
        return Err(SUBTITLE_UNSUPPORTED.to_owned());
    };
    let command = [json!("sub-add"), json!(url), json!("select")];
    if !crate::player::ipc::command_allowed(&command) {
        subtitle.unavailable_code = Some(SUBTITLE_UNSUPPORTED.to_owned());
        return Err(SUBTITLE_UNSUPPORTED.to_owned());
    }
    runtime
        .command(&[
            json!("set_property"),
            json!("http-header-fields"),
            json!([]),
        ])
        .map_err(|_| {
            subtitle.unavailable_code = Some(SUBTITLE_LOAD_FAILED.to_owned());
            SUBTITLE_LOAD_FAILED.to_owned()
        })?;
    runtime.command(&command).map_err(|_| {
        subtitle.unavailable_code = Some(SUBTITLE_LOAD_FAILED.to_owned());
        SUBTITLE_LOAD_FAILED.to_owned()
    })?;
    subtitle.selected = true;
    Ok(())
}

fn map_track_confirmation_error(error: MpvError) -> BackendError {
    match error {
        MpvError::MediaLoadFailed => BackendError::MediaDecodeFailed,
        MpvError::MediaAudioLoadFailed => BackendError::MediaLoadFailed,
        other => map_runtime_error(other),
    }
}

fn map_surface_host_error(_error: SurfaceHostError) -> BackendError {
    BackendError::Rejected
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::super::surface_host::FakeSurfaceHost;
    use super::*;
    use crate::mpv::runtime::RuntimeTimeouts;
    use crate::player::controller::PreparedSubtitle;
    use crate::player::ipc::IpcReply;

    fn test_backend(host: Arc<FakeSurfaceHost>) -> MpvBackend {
        MpvBackend::new(
            MpvBackendConfig::new("C:\\mpv.exe", "00".repeat(32), false, host)
                .expect("test backend config"),
        )
    }

    struct TestIpc {
        pause: bool,
        fail_command: Option<&'static str>,
        commands: Arc<std::sync::Mutex<Vec<Vec<serde_json::Value>>>>,
        events: Arc<std::sync::Mutex<Vec<crate::player::ipc::MpvEvent>>>,
    }

    impl crate::player::ipc::IpcConnection for TestIpc {
        fn request(
            &mut self,
            _request_id: u64,
            command: &[serde_json::Value],
        ) -> Result<IpcReply, crate::player::ipc::IpcError> {
            self.commands
                .lock()
                .expect("commands")
                .push(command.to_vec());
            if command.first().and_then(serde_json::Value::as_str) == self.fail_command {
                return Err(crate::player::ipc::IpcError::Rejected);
            }
            let data = match command.first().and_then(serde_json::Value::as_str) {
                Some("get_property") => match command.get(1).and_then(serde_json::Value::as_str) {
                    Some("pause") => Some(serde_json::Value::Bool(self.pause)),
                    Some("time-pos") => Some(serde_json::json!(12.0)),
                    Some("duration") => Some(serde_json::json!(120.0)),
                    Some("volume") => Some(serde_json::json!(100.0)),
                    _ => None,
                },
                _ => None,
            };
            Ok(IpcReply {
                data,
                events: std::mem::take(&mut *self.events.lock().expect("events")),
            })
        }

        fn notify(
            &mut self,
            _command: &[serde_json::Value],
        ) -> Result<(), crate::player::ipc::IpcError> {
            Ok(())
        }
    }

    fn running_backend_with_subtitles(
        subtitles: Vec<SubtitleState>,
        fail_command: Option<&'static str>,
    ) -> (
        MpvBackend,
        Arc<std::sync::Mutex<Vec<Vec<serde_json::Value>>>>,
    ) {
        running_backend_with_subtitles_and_events(subtitles, fail_command, Vec::new())
    }

    fn running_backend_with_subtitles_and_events(
        subtitles: Vec<SubtitleState>,
        fail_command: Option<&'static str>,
        events: Vec<crate::player::ipc::MpvEvent>,
    ) -> (
        MpvBackend,
        Arc<std::sync::Mutex<Vec<Vec<serde_json::Value>>>>,
    ) {
        let backend = test_backend(Arc::new(FakeSurfaceHost::new()));
        let commands = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut state = backend.state.lock().expect("state");
        state.machine.begin_open(0, false);
        state
            .machine
            .apply_event(crate::player::ipc::MpvEvent::StartFile);
        state
            .machine
            .apply_event(crate::player::ipc::MpvEvent::FileLoaded);
        state.machine.update_metrics(PlaybackMetrics {
            position_seconds: Some(12.0),
            duration_seconds: Some(120.0),
            paused: Some(false),
            volume: Some(100.0),
        });
        state.subtitles = subtitles;
        state.runtime = Some(MpvRuntime::from_test_parts(
            Box::new(super::super::runtime::tests::FakeChild {
                exited: false,
                kills: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                kill_fails: false,
                exits_after: None,
                requested_at: None,
            }),
            Box::new(TestIpc {
                pause: false,
                fail_command,
                commands: commands.clone(),
                events: Arc::new(std::sync::Mutex::new(events)),
            }),
            RuntimeTimeouts {
                startup: std::time::Duration::from_millis(10),
                request: std::time::Duration::from_millis(50),
                media_open: std::time::Duration::from_millis(10),
                graceful_exit: std::time::Duration::from_millis(10),
                forced_exit: std::time::Duration::from_millis(10),
            },
        ));
        drop(state);
        (backend, commands)
    }

    fn test_subtitle(url: Option<&str>) -> SubtitleState {
        SubtitleState {
            id: "sub_1".to_owned(),
            language: "zh".to_owned(),
            label: "Chinese".to_owned(),
            url: url.map(str::to_owned),
            default: false,
            forced: false,
            unavailable_code: url.is_none().then(|| SUBTITLE_UNSUPPORTED.to_owned()),
            selected: false,
        }
    }

    #[test]
    fn preferred_subtitle_skips_unusable_defaults_and_prefers_forced() {
        let subtitles = vec![
            SubtitleState {
                default: true,
                ..test_subtitle(None)
            },
            SubtitleState {
                forced: true,
                ..test_subtitle(Some("https://media.example.invalid/forced.vtt"))
            },
            test_subtitle(Some("https://media.example.invalid/ticket-order.vtt")),
        ];

        assert_eq!(preferred_subtitle_index(&subtitles), Some(1));
    }

    #[test]
    fn preferred_subtitle_falls_back_to_ticket_order_and_rejects_all_unusable() {
        let usable = vec![
            test_subtitle(Some("https://media.example.invalid/first.vtt")),
            test_subtitle(Some("https://media.example.invalid/second.vtt")),
        ];
        assert_eq!(preferred_subtitle_index(&usable), Some(0));

        let unusable = vec![
            SubtitleState {
                default: true,
                ..test_subtitle(None)
            },
            SubtitleState {
                forced: true,
                ..test_subtitle(None)
            },
        ];
        assert_eq!(preferred_subtitle_index(&unusable), None);
    }

    #[test]
    fn stopped_state_has_stable_projection() {
        let state = BackendState::stopped(7);
        let view = state.view();
        assert_eq!(view.state, "stopped");
        assert_eq!(view.file_id, 7);
        assert_eq!(view.volume, 100.0);
        assert!(view.error_code.is_none());
    }

    #[test]
    fn runtime_errors_map_to_fixed_view_codes() {
        assert_eq!(
            map_runtime_error(MpvError::ExecutableMissing),
            BackendError::NotInstalled
        );
        assert_eq!(
            map_runtime_error(MpvError::MediaOpenTimeout),
            BackendError::MediaOpenTimeout
        );
        assert_eq!(
            map_runtime_error(MpvError::IpcTimeout),
            BackendError::IpcTimeout
        );
        assert_ne!(
            BackendError::IpcTimeout.code(),
            BackendError::MediaOpenTimeout.code()
        );
        assert_eq!(map_runtime_error(MpvError::Exited), BackendError::Exited);
        assert_eq!(
            map_track_confirmation_error(MpvError::MediaLoadFailed),
            BackendError::MediaDecodeFailed
        );
        assert_eq!(
            map_track_confirmation_error(MpvError::MediaAudioLoadFailed),
            BackendError::MediaLoadFailed
        );
        assert_eq!(
            map_track_confirmation_error(MpvError::Exited),
            BackendError::Exited
        );
    }

    #[test]
    fn bounds_are_cached_without_an_active_surface() {
        let backend = test_backend(Arc::new(FakeSurfaceHost::new()));
        assert_eq!(backend.set_bounds(0, 0, 10, 10), Ok(()));
        assert_eq!(
            *backend.bounds.lock().expect("bounds"),
            Some(SurfaceBounds {
                x: 0,
                y: 0,
                width: 10,
                height: 10,
            })
        );
    }

    #[test]
    fn snapshot_is_total_and_does_not_panic_without_runtime() {
        let backend = test_backend(Arc::new(FakeSurfaceHost::new()));
        let view = backend.snapshot();
        assert_eq!(view.state, "stopped");
        assert_eq!(view.volume, 100.0);
    }

    #[test]
    fn fullscreen_and_bounds_are_routed_through_the_surface_host() {
        let host = Arc::new(FakeSurfaceHost::new());
        let backend = test_backend(host.clone());
        backend.state.lock().expect("state").surface = Some(VideoSurface::test_handle(1, 100));

        backend.set_fullscreen(true).expect("route fullscreen");

        assert_eq!(host.fullscreen.load(Ordering::SeqCst), 1);
        assert_eq!(host.bounds.load(Ordering::SeqCst), 1);
        assert_eq!(host.destroyed.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn stop_destroys_the_surface_exactly_once() {
        let host = Arc::new(FakeSurfaceHost::new());
        let backend = test_backend(host.clone());
        backend.state.lock().expect("state").surface = Some(VideoSurface::test_handle(1, 100));

        assert_eq!(backend.stop().expect("idle stop").state, "stopped");
        assert_eq!(backend.stop().expect("idempotent stop").state, "stopped");

        assert_eq!(host.destroyed.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn failed_surface_create_never_leaks_a_surface() {
        let host = Arc::new(FakeSurfaceHost::new());
        host.fail_create.store(true, Ordering::SeqCst);
        let backend = test_backend(host.clone());
        let media = PreparedPlayback::from_test_parts(
            7,
            crate::models::PlaybackTransportKind::DirectHttp,
            crate::player::media::validate_media(
                crate::player::media::MediaLoadRequest {
                    url: "https://media.example.invalid/video.mp4".to_owned(),
                    headers: std::collections::BTreeMap::new(),
                    audio: None,
                },
                crate::player::media::MediaPolicy::strict(),
            )
            .expect("valid media"),
            60.0,
            Vec::new(),
            None,
        );

        assert_eq!(backend.open(media), Err(BackendError::Rejected));
        assert_eq!(host.created.load(Ordering::SeqCst), 0);
        assert_eq!(host.destroyed.load(Ordering::SeqCst), 0);
        assert!(backend.state.lock().expect("state").surface.is_none());
    }

    #[test]
    fn bounds_failure_invalidates_the_owned_surface() {
        let host = Arc::new(FakeSurfaceHost::new());
        let backend = test_backend(host.clone());
        backend.state.lock().expect("state").surface = Some(VideoSurface::test_handle(1, 100));
        host.fail_bounds.store(true, Ordering::SeqCst);

        assert_eq!(
            backend.set_bounds(10, 20, 800, 450),
            Err(BackendError::Rejected)
        );

        assert!(backend.state.lock().expect("state").surface.is_none());
        assert_eq!(host.destroyed.load(Ordering::SeqCst), 1);
        assert_eq!(
            backend.stop().expect("failed surface stop").state,
            "stopped"
        );
    }

    #[test]
    fn subtitle_metadata_marks_unsupported_tracks_without_hiding_them() {
        let subtitles = vec![
            PreparedSubtitle {
                id: "sub_external".to_owned(),
                language: "zh".to_owned(),
                label: "External".to_owned(),
                format: crate::models::PlaybackSubtitleFormat::Vtt,
                url: Some(
                    "https://media.example.invalid/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/subtitle.vtt"
                        .to_owned(),
                ),
                default: false,
                forced: false,
            },
            PreparedSubtitle {
                id: "sub_forced".to_owned(),
                language: "zh".to_owned(),
                label: "Forced".to_owned(),
                format: crate::models::PlaybackSubtitleFormat::Vtt,
                url: Some(
                    "https://media.example.invalid/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/subtitle.vtt"
                        .to_owned(),
                ),
                default: false,
                forced: true,
            },
            PreparedSubtitle {
                id: "sub_default".to_owned(),
                language: "zh".to_owned(),
                label: "Default".to_owned(),
                format: crate::models::PlaybackSubtitleFormat::Vtt,
                url: Some(
                    "https://media.example.invalid/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/subtitle.vtt"
                        .to_owned(),
                ),
                default: true,
                forced: false,
            },
            PreparedSubtitle {
                id: "sub_pgs".to_owned(),
                language: "zh".to_owned(),
                label: "PGS".to_owned(),
                format: crate::models::PlaybackSubtitleFormat::Pgs,
                url: Some(
                    "https://media.example.invalid/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/subtitle.vtt"
                        .to_owned(),
                ),
                default: false,
                forced: false,
            },
        ];

        let states = subtitle_states(&subtitles);
        assert_eq!(states.iter().filter(|subtitle| subtitle.default).count(), 1);
        assert_eq!(states.len(), 4);
        assert_eq!(
            states[3].unavailable_code.as_deref(),
            Some(SUBTITLE_UNSUPPORTED)
        );
        assert_eq!(states[0].unavailable_code, None);
        assert_eq!(states[1].unavailable_code, None);
    }

    #[test]
    fn subtitle_selection_returns_a_non_fatal_error_for_unknown_and_unavailable_tracks() {
        let (backend, commands) = running_backend_with_subtitles(vec![test_subtitle(None)], None);
        let unknown = backend
            .control(PlaybackControlCommand::Subtitle, Some(2.0))
            .expect("unknown subtitle is a partial failure");
        assert_eq!(
            unknown.subtitle_error_code.as_deref(),
            Some(SUBTITLE_UNAVAILABLE)
        );
        assert!(!unknown.paused);
        let negative = backend
            .control(PlaybackControlCommand::Subtitle, Some(-1.0))
            .expect("negative subtitle value is a partial failure");
        assert_eq!(
            negative.subtitle_error_code.as_deref(),
            Some(SUBTITLE_UNAVAILABLE)
        );
        assert!(!negative.paused);
        let unavailable = backend
            .control(PlaybackControlCommand::Subtitle, Some(1.0))
            .expect("unavailable subtitle is a partial failure");
        assert_eq!(
            unavailable.subtitle_error_code.as_deref(),
            Some(SUBTITLE_UNSUPPORTED)
        );
        assert!(!unavailable.paused);
        let commands = commands.lock().expect("commands").clone();
        assert!(!commands.iter().any(|command| {
            command.first().and_then(serde_json::Value::as_str) == Some("sub-add")
        }));
    }

    #[test]
    fn successful_subtitle_selection_updates_the_non_secret_projection() {
        let (backend, commands) = running_backend_with_subtitles(
            vec![test_subtitle(Some(
                "https://media.example.invalid/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/subtitle.vtt",
            ))],
            None,
        );

        let selected = backend
            .control(PlaybackControlCommand::Subtitle, Some(1.0))
            .expect("select subtitle");
        assert!(selected.subtitles[0].selected);
        assert!(selected.subtitle_error_code.is_none());
        assert!(!selected.paused);
        let serialized = serde_json::to_value(&selected).expect("serialize view");
        assert!(!serialized.to_string().contains("subtitle-sessions"));

        let commands = commands.lock().expect("commands");
        let clear_index = commands
            .iter()
            .position(|command| {
                command
                    == &vec![
                        serde_json::json!("set_property"),
                        serde_json::json!("http-header-fields"),
                        serde_json::json!([]),
                    ]
            })
            .expect("subtitle must clear inherited stream headers");
        let sub_add_index = commands
            .iter()
            .position(|command| {
                command
                    == &vec![
                        serde_json::json!("sub-add"),
                        serde_json::json!(
                            "https://media.example.invalid/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/subtitle.vtt"
                        ),
                        serde_json::json!("select"),
                    ]
            })
            .expect("sub-add command");
        assert!(clear_index < sub_add_index);
        assert!(commands.iter().any(|command| {
            command == &vec![
                serde_json::json!("sub-add"),
                serde_json::json!(
                    "https://media.example.invalid/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/subtitle.vtt"
                ),
                serde_json::json!("select"),
            ]
        }));
    }

    #[test]
    fn disabling_subtitles_sends_only_the_safe_sid_command() {
        let (backend, commands) = running_backend_with_subtitles(
            vec![SubtitleState {
                selected: true,
                ..test_subtitle(Some(
                    "https://media.example.invalid/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/subtitle.vtt",
                ))
            }],
            None,
        );

        let disabled = backend
            .control(PlaybackControlCommand::Subtitle, Some(0.0))
            .expect("disable subtitle");
        assert!(!disabled.subtitles[0].selected);
        assert!(disabled.subtitle_error_code.is_none());
        let commands = commands.lock().expect("commands");
        assert!(!commands.iter().any(|command| {
            command.first().and_then(serde_json::Value::as_str) == Some("sub-add")
        }));
        assert!(commands.iter().any(|command| {
            command
                == &vec![
                    serde_json::json!("set_property"),
                    serde_json::json!("sid"),
                    serde_json::json!("no"),
                ]
        }));
    }

    #[test]
    fn subtitle_load_failure_keeps_the_media_projection_playable() {
        let (backend, commands) = running_backend_with_subtitles(
            vec![test_subtitle(Some(
                "https://media.example.invalid/api/v1/playback/subtitle-sessions/ss_abcdefghijklmnopqrstuv/subtitle.vtt",
            ))],
            Some("sub-add"),
        );

        let view = backend
            .control(PlaybackControlCommand::Subtitle, Some(1.0))
            .expect("subtitle failure is partial");
        assert_eq!(
            view.subtitle_error_code.as_deref(),
            Some(SUBTITLE_LOAD_FAILED)
        );
        assert_ne!(view.state, "failed");
        assert!(!view.paused);
        assert!(backend.state.lock().expect("state").runtime.is_some());
        assert_eq!(backend.snapshot().state, view.state);
        assert!(commands.lock().expect("commands").iter().any(|command| {
            command.first().and_then(serde_json::Value::as_str) == Some("sub-add")
        }));
    }

    #[test]
    fn snapshot_applies_async_media_errors_for_one_shot_recovery() {
        let (backend, _) = running_backend_with_subtitles_and_events(
            Vec::new(),
            None,
            vec![crate::player::ipc::MpvEvent::EndFile(
                crate::player::ipc::EndFileReason::Error,
            )],
        );

        let view = backend.snapshot();
        assert_eq!(view.state, "failed");
        assert!(view.media_failed);
        assert_eq!(view.position_seconds, 12.0);
        assert_eq!(
            view.error_code.as_deref(),
            Some(crate::player::state::PlayerError::MediaLoadFailed.code())
        );
    }

    #[test]
    fn cached_surface_bounds_survive_idempotent_stop() {
        let host = Arc::new(FakeSurfaceHost::new());
        let backend = test_backend(host);
        backend
            .set_bounds(10, 20, 800, 450)
            .expect("cache initial bounds");
        assert_eq!(backend.stop().expect("idle stop").state, "stopped");
        assert_eq!(backend.stop().expect("idempotent stop").state, "stopped");
        assert_eq!(
            *backend.bounds.lock().expect("bounds"),
            Some(SurfaceBounds {
                x: 10,
                y: 20,
                width: 800,
                height: 450,
            })
        );
    }
}
