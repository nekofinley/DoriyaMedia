//! Non-Windows compile stub. The production client and runtime are Windows-only.

use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MpvError {
    UnsupportedPlatform,
}

impl MpvError {
    pub const fn code(self) -> &'static str {
        "unsupported_platform"
    }
}

#[derive(Clone, Debug)]
pub struct MpvLaunchConfig {
    path: PathBuf,
    sha256: [u8; 32],
    video_target: isize,
}

impl MpvLaunchConfig {
    pub fn new(
        path: impl Into<PathBuf>,
        sha256: [u8; 32],
        video_target: isize,
    ) -> Result<Self, MpvError> {
        Ok(Self {
            path: path.into(),
            sha256,
            video_target,
        })
    }
}

pub const MPV_STARTUP_TIMEOUT: Duration = Duration::from_secs(15);
pub const MPV_IPC_TIMEOUT: Duration = Duration::from_secs(5);
pub const MPV_MEDIA_OPEN_TIMEOUT: Duration = Duration::from_secs(30);

pub struct MpvRuntime;

impl MpvRuntime {
    pub fn spawn(_config: MpvLaunchConfig) -> Result<Self, MpvError> {
        Err(MpvError::UnsupportedPlatform)
    }

    pub fn stop(&mut self) {}
}
