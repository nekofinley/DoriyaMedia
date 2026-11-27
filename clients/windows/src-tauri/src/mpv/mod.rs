//! Windows-only mpv process runtime and dedicated Win32 video surface.
//!
//! Ticket acquisition and the WebView DTO stay in `player::controller`; this
//! module only accepts already validated media and control values.

#[cfg(windows)]
pub mod authenticode;
#[cfg(windows)]
pub mod backend;
#[cfg(windows)]
pub mod runtime;
#[cfg(windows)]
pub mod surface_host;
#[cfg(windows)]
pub mod video_surface;
#[cfg(windows)]
pub mod windows_security;

#[cfg(not(windows))]
mod unsupported;

#[cfg(not(windows))]
pub use unsupported::*;
