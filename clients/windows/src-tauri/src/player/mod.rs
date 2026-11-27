//! Playback logic for the production Windows client.
//!
//! Ticket acquisition and the Tauri command view are wired now. The mpv
//! process runtime, Win32 surface and system integration remain separate
//! follow-up slices.

pub mod controller;
pub mod ipc;
pub mod media;
pub mod state;
pub mod system_integration;

use serde_json::{json, Value};

use self::ipc::{command_allowed_with_policy, IpcError};
use self::media::ValidatedMedia;

/// The order in which a runtime must install a media generation. Headers are
/// always sent, including empty arrays, so a previous load cannot leak them
/// into the next URL. Pausing first prevents an audible or visible frame from
/// the previous generation while the new main and auxiliary tracks attach.
///
/// mpv has one global `http-header-fields` property. The video value is loaded
/// before `loadfile`; the audio value is installed after the primary
/// `file-loaded` event and immediately before `audio-add`, and remains in
/// place because later audio Range requests inherit it too.
pub fn load_commands(media: &ValidatedMedia) -> LoadCommands {
    let headers = json!(["set_property", "http-header-fields", media.header_fields()]);
    let pause = json!(["set_property", "pause", true]);
    let load = json!(["loadfile", media.url()]);
    let audio = media.audio().map(|stream| {
        (
            json!(["set_property", "http-header-fields", stream.header_fields()]),
            json!(["audio-add", stream.url(), "select"]),
        )
    });
    LoadCommands {
        headers,
        pause,
        load,
        audio,
    }
}

pub struct LoadCommands {
    headers: Value,
    pause: Value,
    load: Value,
    audio: Option<(Value, Value)>,
}

impl LoadCommands {
    pub fn headers(&self) -> &Value {
        &self.headers
    }

    pub fn pause(&self) -> &Value {
        &self.pause
    }

    pub fn load(&self) -> &Value {
        &self.load
    }

    pub fn audio(&self) -> Option<(&Value, &Value)> {
        self.audio.as_ref().map(|(headers, audio)| (headers, audio))
    }
}

pub fn seek_command(position_seconds: f64) -> Option<Value> {
    if !position_seconds.is_finite() || position_seconds < 0.0 || position_seconds > 86_400.0 {
        return None;
    }
    Some(json!(["seek", position_seconds, "absolute+exact"]))
}

/// The complete ordered command plan for a media generation. Headers are
/// installed first so mpv cannot inherit them from the previous load.
pub struct MediaCommandPlan {
    commands: Vec<Value>,
}

impl MediaCommandPlan {
    pub fn commands(&self) -> &[Value] {
        &self.commands
    }
}

pub fn media_command_plan(media: &ValidatedMedia) -> MediaCommandPlan {
    let plan = load_commands(media);
    let mut commands = vec![plan.headers.clone(), plan.pause.clone(), plan.load.clone()];
    if let Some((audio_headers, audio)) = plan.audio {
        commands.push(audio_headers);
        commands.push(audio);
    }
    MediaCommandPlan { commands }
}

/// Re-checks every command just before it crosses the IPC boundary. This is
/// intentionally shared by the runtime adapter and tests rather than trusting
/// a caller-built JSON value.
pub fn media_commands_allowed(
    media: &ValidatedMedia,
    policy: media::MediaPolicy,
) -> Result<(), IpcError> {
    let plan = media_command_plan(media);
    if plan
        .commands()
        .iter()
        .all(|command| command_allowed_with_policy(command_array(command), policy))
    {
        Ok(())
    } else {
        Err(IpcError::Rejected)
    }
}

#[cfg(test)]
pub fn diagnostic_command_allowed(command: &[Value], policy: media::MediaPolicy) -> bool {
    ipc::command_allowed_with_diagnostics(command, policy)
}

fn command_array(command: &Value) -> &[Value] {
    command.as_array().map(Vec::as_slice).unwrap_or_default()
}

#[cfg(test)]
mod tests;
