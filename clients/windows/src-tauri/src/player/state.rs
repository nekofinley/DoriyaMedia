//! Pure playback state machine and status projection.
//!
//! The runtime process and IPC are deliberately outside this module. `tick`
//! only evaluates a caller-supplied monotonic time, which makes every state
//! transition deterministic and testable without spawning mpv.

use serde::{Deserialize, Serialize};

use crate::player::ipc::{EndFileReason, MpvEvent};

pub const MEDIA_OPEN_TIMEOUT_MILLIS: u64 = 30_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerLimits {
    pub max_seek_millis: u64,
    pub max_volume: u16,
}

impl Default for PlayerLimits {
    fn default() -> Self {
        Self {
            max_seek_millis: 86_400_000,
            max_volume: 130,
        }
    }
}

impl PlayerLimits {
    pub(crate) fn command_allowed(self, command: PlaybackCommand) -> bool {
        match command {
            PlaybackCommand::SeekRelativeMillis(delta) => {
                delta.unsigned_abs() <= self.max_seek_millis
            }
            PlaybackCommand::SetVolume(volume) => volume <= self.max_volume,
            PlaybackCommand::Play | PlaybackCommand::Pause | PlaybackCommand::SelectSubtitle => {
                true
            }
            #[cfg(test)]
            PlaybackCommand::TogglePause => true,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PlayerState {
    Stopped,
    Starting,
    Ready,
    Opening,
    Playing,
    Paused,
    Exited,
    Error,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlayerError {
    #[cfg(test)]
    MediaOpenTimeout,
    MediaLoadFailed,
    MediaAudioLoadFailed,
    InvalidCommand,
    Exited,
}

impl PlayerError {
    pub const fn code(self) -> &'static str {
        match self {
            #[cfg(test)]
            Self::MediaOpenTimeout => "mpv_media_open_timeout",
            Self::MediaLoadFailed => "mpv_media_load_failed",
            Self::MediaAudioLoadFailed => "mpv_media_audio_load_failed",
            Self::InvalidCommand => "invalid_command",
            Self::Exited => "mpv_exited",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlaybackCommand {
    Play,
    Pause,
    #[cfg(test)]
    TogglePause,
    SeekRelativeMillis(i64),
    SetVolume(u16),
    SelectSubtitle,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlaybackMetrics {
    pub position_seconds: Option<f64>,
    pub duration_seconds: Option<f64>,
    pub paused: Option<bool>,
    pub volume: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerSnapshot {
    pub state: PlayerState,
    pub process_alive: bool,
    pub media_loaded: bool,
    pub position_seconds: Option<f64>,
    pub duration_seconds: Option<f64>,
    pub paused: Option<bool>,
    pub volume: Option<f64>,
    pub last_error_code: Option<&'static str>,
}

#[derive(Clone, Debug)]
pub struct PlayerStateMachine {
    state: PlayerState,
    process_alive: bool,
    media_loaded: bool,
    pending_open_deadline_millis: Option<u64>,
    saw_start_file: bool,
    audio_attach_pending: bool,
    metrics: PlaybackMetrics,
    pending_seek_delta_millis: Option<i64>,
    pending_volume: Option<u16>,
    last_error: Option<PlayerError>,
    limits: PlayerLimits,
}

impl Default for PlayerStateMachine {
    fn default() -> Self {
        Self {
            state: PlayerState::Stopped,
            process_alive: false,
            media_loaded: false,
            pending_open_deadline_millis: None,
            saw_start_file: false,
            audio_attach_pending: false,
            metrics: PlaybackMetrics::default(),
            pending_seek_delta_millis: None,
            pending_volume: None,
            last_error: None,
            limits: PlayerLimits::default(),
        }
    }
}

impl PlayerStateMachine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn snapshot(&self) -> PlayerSnapshot {
        PlayerSnapshot {
            state: self.state,
            process_alive: self.process_alive,
            media_loaded: self.media_loaded,
            position_seconds: self.metrics.position_seconds,
            duration_seconds: self.metrics.duration_seconds,
            paused: self.metrics.paused,
            volume: self.metrics.volume,
            last_error_code: self.last_error.map(PlayerError::code),
        }
    }

    pub fn begin_start(&mut self) {
        self.state = PlayerState::Starting;
        self.process_alive = false;
        self.media_loaded = false;
        self.pending_open_deadline_millis = None;
        self.saw_start_file = false;
        self.audio_attach_pending = false;
        self.metrics = PlaybackMetrics::default();
        self.pending_seek_delta_millis = None;
        self.pending_volume = None;
        self.last_error = None;
    }

    pub fn mark_ready(&mut self) {
        self.state = PlayerState::Ready;
        self.process_alive = true;
        self.media_loaded = false;
        self.pending_open_deadline_millis = None;
        self.saw_start_file = false;
        self.audio_attach_pending = false;
        self.metrics = PlaybackMetrics::default();
        self.pending_seek_delta_millis = None;
        self.pending_volume = None;
        self.last_error = None;
    }

    pub fn begin_open(&mut self, now_millis: u64, audio_requested: bool) {
        self.state = PlayerState::Opening;
        self.media_loaded = false;
        self.pending_open_deadline_millis =
            Some(now_millis.saturating_add(MEDIA_OPEN_TIMEOUT_MILLIS));
        self.saw_start_file = false;
        self.audio_attach_pending = audio_requested;
        self.metrics = PlaybackMetrics::default();
        self.pending_seek_delta_millis = None;
        self.pending_volume = None;
        self.last_error = None;
    }

    #[cfg(test)]
    fn begin_audio_attach(&mut self) {
        self.audio_attach_pending = true;
    }

    pub fn mark_audio_attached(&mut self) {
        self.audio_attach_pending = false;
    }

    pub fn apply_event(&mut self, event: MpvEvent) {
        match event {
            MpvEvent::StartFile => {
                if self.pending_open_deadline_millis.is_some() {
                    self.saw_start_file = true;
                    self.media_loaded = false;
                    self.metrics = PlaybackMetrics::default();
                    self.state = PlayerState::Opening;
                    self.last_error = None;
                }
            }
            MpvEvent::FileLoaded => {
                if self.saw_start_file {
                    self.media_loaded = true;
                    self.last_error = None;
                    self.state = PlayerState::Opening;
                }
            }
            MpvEvent::EndFile(reason) => self.apply_end_file(reason),
        }
    }

    fn apply_end_file(&mut self, reason: EndFileReason) {
        if !self.saw_start_file {
            return;
        }

        match reason {
            EndFileReason::Redirect => {
                self.saw_start_file = false;
                self.media_loaded = false;
                self.state = PlayerState::Opening;
            }
            EndFileReason::Error | EndFileReason::Unknown => {
                let error = if self.audio_attach_pending {
                    PlayerError::MediaAudioLoadFailed
                } else {
                    PlayerError::MediaLoadFailed
                };
                self.fail(error);
            }
            EndFileReason::Eof | EndFileReason::Stop | EndFileReason::Quit => {
                self.process_alive = false;
                self.media_loaded = false;
                self.pending_open_deadline_millis = None;
                self.saw_start_file = false;
                self.audio_attach_pending = false;
                self.metrics = PlaybackMetrics::default();
                self.pending_seek_delta_millis = None;
                self.pending_volume = None;
                self.state = PlayerState::Exited;
                self.last_error = Some(PlayerError::Exited);
            }
        }
    }

    #[cfg(test)]
    fn mark_process_exited(&mut self) {
        self.process_alive = false;
        self.media_loaded = false;
        self.pending_open_deadline_millis = None;
        self.saw_start_file = false;
        self.audio_attach_pending = false;
        self.metrics = PlaybackMetrics::default();
        self.pending_seek_delta_millis = None;
        self.pending_volume = None;
        self.state = PlayerState::Exited;
        self.last_error = Some(PlayerError::Exited);
    }

    pub fn control(&mut self, command: PlaybackCommand) -> Result<PlayerSnapshot, PlayerError> {
        if !self.limits.command_allowed(command) {
            return Err(PlayerError::InvalidCommand);
        }
        if !self.media_loaded
            || matches!(
                self.state,
                PlayerState::Stopped
                    | PlayerState::Starting
                    | PlayerState::Exited
                    | PlayerState::Error
            )
        {
            return Err(PlayerError::InvalidCommand);
        }

        match command {
            PlaybackCommand::Play => {
                self.state = PlayerState::Playing;
                self.metrics.paused = Some(false);
            }
            PlaybackCommand::Pause => {
                self.state = PlayerState::Paused;
                self.metrics.paused = Some(true);
            }
            #[cfg(test)]
            PlaybackCommand::TogglePause => {
                let paused = self.metrics.paused.unwrap_or(false);
                let next = !paused;
                self.metrics.paused = Some(next);
                self.state = if next {
                    PlayerState::Paused
                } else {
                    PlayerState::Playing
                };
            }
            PlaybackCommand::SeekRelativeMillis(delta) => {
                self.pending_seek_delta_millis = Some(delta);
                self.state = if self.metrics.paused == Some(true) {
                    PlayerState::Paused
                } else {
                    PlayerState::Playing
                };
            }
            PlaybackCommand::SetVolume(volume) => {
                self.pending_volume = Some(volume);
            }
            PlaybackCommand::SelectSubtitle => {}
        }

        Ok(self.snapshot())
    }

    pub fn update_metrics(&mut self, metrics: PlaybackMetrics) {
        if !self.media_loaded {
            return;
        }
        self.metrics = metrics;
        self.pending_seek_delta_millis = None;
        self.pending_volume = None;
        self.state = if self.metrics.paused == Some(true) {
            PlayerState::Paused
        } else {
            PlayerState::Playing
        };
    }

    /// Returns and clears the pending seek delta that the runtime must send to
    /// mpv before treating the command as applied.
    pub fn take_pending_seek_millis(&mut self) -> Option<i64> {
        self.pending_seek_delta_millis.take()
    }

    /// Returns and clears the pending volume value for the runtime command.
    pub fn take_pending_volume(&mut self) -> Option<u16> {
        self.pending_volume.take()
    }

    #[cfg(test)]
    pub(crate) fn tick(&mut self, now_millis: u64) -> PlayerSnapshot {
        if let Some(deadline) = self.pending_open_deadline_millis {
            if !self.media_loaded && now_millis >= deadline {
                self.fail(PlayerError::MediaOpenTimeout);
                return self.snapshot();
            }
        }

        if self.media_loaded {
            self.state = if self.metrics.paused == Some(true) {
                PlayerState::Paused
            } else {
                PlayerState::Playing
            };
        } else if self.pending_open_deadline_millis.is_some() {
            self.state = PlayerState::Opening;
        } else if self.process_alive {
            self.state = PlayerState::Ready;
        }

        self.snapshot()
    }

    pub fn stop(&mut self) -> PlayerSnapshot {
        self.state = PlayerState::Stopped;
        self.process_alive = false;
        self.media_loaded = false;
        self.pending_open_deadline_millis = None;
        self.saw_start_file = false;
        self.audio_attach_pending = false;
        self.metrics = PlaybackMetrics::default();
        self.pending_seek_delta_millis = None;
        self.pending_volume = None;
        self.last_error = None;
        self.snapshot()
    }

    pub fn fail(&mut self, error: PlayerError) -> PlayerSnapshot {
        self.process_alive = false;
        self.media_loaded = false;
        self.pending_open_deadline_millis = None;
        self.saw_start_file = false;
        self.audio_attach_pending = false;
        self.metrics = PlaybackMetrics::default();
        self.pending_seek_delta_millis = None;
        self.pending_volume = None;
        self.state = if error == PlayerError::Exited {
            PlayerState::Exited
        } else {
            PlayerState::Error
        };
        self.last_error = Some(error);
        self.snapshot()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opening_machine() -> PlayerStateMachine {
        let mut machine = PlayerStateMachine::new();
        machine.begin_start();
        machine.mark_ready();
        machine.begin_open(1_000, false);
        machine
    }

    #[test]
    fn loadfile_success_without_file_loaded_stays_opening() {
        let machine = opening_machine();
        assert_eq!(machine.snapshot().state, PlayerState::Opening);
        assert!(!machine.snapshot().media_loaded);
    }

    #[test]
    fn start_and_file_loaded_do_not_claim_media_before_both_events() {
        let mut machine = opening_machine();
        machine.apply_event(MpvEvent::FileLoaded);
        assert!(!machine.snapshot().media_loaded);
        assert_eq!(machine.snapshot().state, PlayerState::Opening);

        machine.apply_event(MpvEvent::StartFile);
        assert!(!machine.snapshot().media_loaded);
        machine.apply_event(MpvEvent::FileLoaded);
        assert!(machine.snapshot().media_loaded);
        assert_eq!(machine.snapshot().state, PlayerState::Opening);
    }

    #[test]
    fn opening_deadline_is_deterministic_and_marks_error() {
        let mut machine = opening_machine();
        assert_eq!(
            machine.tick(1_000 + MEDIA_OPEN_TIMEOUT_MILLIS - 1).state,
            PlayerState::Opening
        );
        let timed_out = machine.tick(1_000 + MEDIA_OPEN_TIMEOUT_MILLIS);
        assert_eq!(timed_out.state, PlayerState::Error);
        assert_eq!(
            timed_out.last_error_code,
            Some(PlayerError::MediaOpenTimeout.code())
        );
        assert!(!timed_out.process_alive);
    }

    #[test]
    fn file_loaded_and_metrics_project_playing_or_paused() {
        let mut machine = opening_machine();
        machine.apply_event(MpvEvent::StartFile);
        machine.apply_event(MpvEvent::FileLoaded);
        machine.update_metrics(PlaybackMetrics {
            position_seconds: Some(12.0),
            duration_seconds: Some(100.0),
            paused: Some(false),
            volume: Some(80.0),
        });
        assert_eq!(machine.snapshot().state, PlayerState::Playing);
        assert_eq!(machine.snapshot().position_seconds, Some(12.0));

        machine.control(PlaybackCommand::Pause).expect("pause");
        assert_eq!(machine.snapshot().state, PlayerState::Paused);
        assert_eq!(machine.snapshot().paused, Some(true));
        machine
            .control(PlaybackCommand::TogglePause)
            .expect("toggle");
        assert_eq!(machine.snapshot().state, PlayerState::Playing);
    }

    #[test]
    fn control_is_rejected_before_media_is_loaded() {
        let mut machine = opening_machine();
        assert_eq!(
            machine.control(PlaybackCommand::Play),
            Err(PlayerError::InvalidCommand)
        );
    }

    #[test]
    fn seek_and_volume_are_bounded() {
        let mut machine = opening_machine();
        machine.apply_event(MpvEvent::StartFile);
        machine.apply_event(MpvEvent::FileLoaded);
        machine
            .control(PlaybackCommand::SeekRelativeMillis(2_500))
            .expect("valid seek");
        assert_eq!(machine.take_pending_seek_millis(), Some(2_500));
        assert_eq!(machine.take_pending_seek_millis(), None);
        machine
            .control(PlaybackCommand::SetVolume(80))
            .expect("valid volume");
        assert_eq!(machine.take_pending_volume(), Some(80));
        assert_eq!(
            machine.control(PlaybackCommand::SeekRelativeMillis(86_400_001)),
            Err(PlayerError::InvalidCommand)
        );
        assert_eq!(
            machine.control(PlaybackCommand::SetVolume(131)),
            Err(PlayerError::InvalidCommand)
        );
    }

    #[test]
    fn primary_error_before_audio_attach_is_media_load_error() {
        let mut machine = opening_machine();
        machine.apply_event(MpvEvent::StartFile);
        machine.apply_event(MpvEvent::EndFile(EndFileReason::Error));
        let snapshot = machine.snapshot();
        assert_eq!(snapshot.state, PlayerState::Error);
        assert_eq!(
            snapshot.last_error_code,
            Some(PlayerError::MediaLoadFailed.code())
        );
    }

    #[test]
    fn audio_error_while_attaching_is_reported_separately() {
        let mut machine = opening_machine();
        machine.apply_event(MpvEvent::StartFile);
        machine.begin_audio_attach();
        machine.apply_event(MpvEvent::EndFile(EndFileReason::Error));
        assert_eq!(
            machine.snapshot().last_error_code,
            Some(PlayerError::MediaAudioLoadFailed.code())
        );
    }

    #[test]
    fn stale_events_before_a_new_start_file_do_not_poison_reopen() {
        let mut machine = opening_machine();
        machine.apply_event(MpvEvent::StartFile);
        machine.apply_event(MpvEvent::FileLoaded);
        machine.begin_open(2_000, false);
        machine.apply_event(MpvEvent::FileLoaded);
        machine.apply_event(MpvEvent::EndFile(EndFileReason::Error));
        assert_eq!(machine.snapshot().state, PlayerState::Opening);
        assert_eq!(machine.snapshot().last_error_code, None);

        machine.apply_event(MpvEvent::StartFile);
        machine.apply_event(MpvEvent::FileLoaded);
        assert!(machine.snapshot().media_loaded);
    }

    #[test]
    fn redirect_requires_a_new_start_file() {
        let mut machine = opening_machine();
        machine.apply_event(MpvEvent::StartFile);
        machine.apply_event(MpvEvent::EndFile(EndFileReason::Redirect));
        machine.apply_event(MpvEvent::FileLoaded);
        assert!(!machine.snapshot().media_loaded);
        machine.apply_event(MpvEvent::StartFile);
        machine.apply_event(MpvEvent::FileLoaded);
        assert!(machine.snapshot().media_loaded);
    }

    #[test]
    fn eof_and_process_exit_project_terminal_states_without_stale_metrics() {
        let mut machine = opening_machine();
        machine.apply_event(MpvEvent::StartFile);
        machine.apply_event(MpvEvent::FileLoaded);
        machine.update_metrics(PlaybackMetrics {
            position_seconds: Some(30.0),
            duration_seconds: Some(90.0),
            paused: Some(false),
            ..Default::default()
        });
        machine.apply_event(MpvEvent::EndFile(EndFileReason::Eof));
        let snapshot = machine.snapshot();
        assert_eq!(snapshot.state, PlayerState::Exited);
        assert!(!snapshot.process_alive);
        assert!(!snapshot.media_loaded);
        assert_eq!(snapshot.position_seconds, None);
        assert_eq!(snapshot.last_error_code, Some(PlayerError::Exited.code()));

        let mut crashed = opening_machine();
        crashed.mark_process_exited();
        assert_eq!(crashed.snapshot().state, PlayerState::Exited);
    }

    #[test]
    fn stop_clears_all_transient_state() {
        let mut machine = opening_machine();
        machine.apply_event(MpvEvent::StartFile);
        machine.apply_event(MpvEvent::FileLoaded);
        machine.update_metrics(PlaybackMetrics {
            position_seconds: Some(7.0),
            paused: Some(true),
            ..Default::default()
        });
        let snapshot = machine.stop();
        assert_eq!(snapshot.state, PlayerState::Stopped);
        assert_eq!(snapshot.position_seconds, None);
        assert_eq!(snapshot.last_error_code, None);
    }
}
