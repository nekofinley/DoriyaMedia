//! Windows system integration for the native playback session.
//!
//! This module deliberately exposes only fixed playback commands to SMTC. It
//! never gives the shell a ticket, stream URL, header, cookie, or local path.

use tauri::WebviewWindow;

use crate::manager::ClientManager;
use crate::models::{PlaybackControlCommand, PlaybackView};

const RECOVERY_DEBOUNCE: std::time::Duration = std::time::Duration::from_secs(3);
const MEDIA_APP_ID: &str = "media.doriya.windows";
const MEDIA_TITLE: &str = "DoriyaMedia";

#[derive(Default)]
pub struct SystemIntegration {
    #[cfg(windows)]
    media: Option<platform::MediaControls>,
}

impl SystemIntegration {
    pub fn install(window: WebviewWindow, manager: ClientManager) -> Self {
        #[cfg(windows)]
        {
            if !env_flag("DORIYA_DISABLE_SYSTEM_RECOVERY") {
                let _ = platform::RecoveryWake::install(manager.clone());
            }
            let media = if env_flag("DORIYA_DISABLE_SMTC") {
                None
            } else {
                match platform::MediaControls::install(window, manager) {
                    Ok(media) => Some(media),
                    Err(error) => {
                        // Playback must remain usable when shell integration is
                        // unavailable (for example on a stripped-down server SKU).
                        log::warn!("system media controls are unavailable: {error}");
                        None
                    }
                }
            };
            Self { media }
        }
        #[cfg(not(windows))]
        {
            let _ = (window, manager);
            Self {}
        }
    }

    /// Keeps the taskbar/transport controls aligned with the sanitized view
    /// returned by the native backend.
    pub fn sync_playback(&self, view: &PlaybackView) {
        #[cfg(windows)]
        if let Some(media) = &self.media {
            media.sync(view);
        }
        #[cfg(not(windows))]
        let _ = view;
    }
}

#[cfg(windows)]
fn env_flag(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| !value.is_empty())
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use tauri::WebviewWindow;
    use windows::core::{factory, HSTRING};
    use windows::Foundation::{TimeSpan, TypedEventHandler};
    use windows::Media::{
        MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs,
        SystemMediaTransportControls, SystemMediaTransportControlsButton,
        SystemMediaTransportControlsButtonPressedEventArgs,
        SystemMediaTransportControlsTimelineProperties,
    };
    use windows::Win32::Foundation::{ERROR_SUCCESS, E_FAIL, HANDLE, HWND};
    use windows::Win32::NetworkManagement::IpHelper::{
        NotifyIpInterfaceChange, MIB_IPINTERFACE_ROW,
    };
    use windows::Win32::Networking::WinSock::AF_UNSPEC;
    use windows::Win32::System::Power::{
        PowerRegisterSuspendResumeNotification, DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS,
    };
    use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
    use windows::Win32::UI::WindowsAndMessaging::{
        DEVICE_NOTIFY_CALLBACK, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND,
    };

    use super::{
        ClientManager, PlaybackControlCommand, PlaybackView, MEDIA_APP_ID, MEDIA_TITLE,
        RECOVERY_DEBOUNCE,
    };

    pub struct MediaControls {
        inner: Arc<MediaControlsInner>,
    }

    struct MediaControlsInner {
        controls: Mutex<Option<SystemMediaTransportControls>>,
    }

    impl MediaControls {
        pub fn install(
            window: WebviewWindow,
            manager: ClientManager,
        ) -> windows::core::Result<Self> {
            let hwnd = HWND(
                window
                    .hwnd()
                    .map_err(|_| windows::core::Error::from(E_FAIL))?
                    .0,
            );
            // SAFETY: `hwnd` belongs to the Tauri window on this UI thread and
            // the interop factory is a process-wide WinRT class factory.
            let interop: ISystemMediaTransportControlsInterop =
                factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
            let controls = unsafe { interop.GetForWindow::<SystemMediaTransportControls>(hwnd)? };

            controls.SetIsEnabled(true)?;
            controls.SetIsPlayEnabled(true)?;
            controls.SetIsPauseEnabled(true)?;
            controls.SetIsStopEnabled(true)?;
            controls.SetIsNextEnabled(false)?;
            controls.SetIsPreviousEnabled(false)?;
            controls.SetPlaybackStatus(MediaPlaybackStatus::Stopped)?;

            let updater = controls.DisplayUpdater()?;
            updater.SetType(MediaPlaybackType::Video)?;
            updater.SetAppMediaId(&HSTRING::from(MEDIA_APP_ID))?;
            updater
                .VideoProperties()?
                .SetTitle(&HSTRING::from(MEDIA_TITLE))?;
            updater.Update()?;

            let inner = Arc::new(MediaControlsInner {
                controls: Mutex::new(Some(controls.clone())),
            });
            Self::install_button_handler(&controls, Arc::clone(&inner), manager.clone())?;
            Self::install_position_handler(&controls, Arc::clone(&inner), manager)?;

            Ok(Self { inner })
        }

        fn install_button_handler(
            controls: &SystemMediaTransportControls,
            inner: Arc<MediaControlsInner>,
            manager: ClientManager,
        ) -> windows::core::Result<()> {
            let handler = TypedEventHandler::<
                SystemMediaTransportControls,
                SystemMediaTransportControlsButtonPressedEventArgs,
            >::new(move |_sender, args| {
                let button = args.ok()?.Button()?;
                let inner = Arc::clone(&inner);
                let manager = manager.clone();
                tauri::async_runtime::spawn(async move {
                    let result = match button {
                        SystemMediaTransportControlsButton::Play => {
                            manager
                                .playback_control(PlaybackControlCommand::Play, None)
                                .await
                        }
                        SystemMediaTransportControlsButton::Pause => {
                            manager
                                .playback_control(PlaybackControlCommand::Pause, None)
                                .await
                        }
                        SystemMediaTransportControlsButton::Stop => manager.playback_stop().await,
                        _ => return,
                    };
                    match result {
                        Ok(view) => inner.sync(&view),
                        Err(error) => {
                            log::warn!("system media control failed: {}", error.code);
                        }
                    }
                });
                Ok(())
            });
            controls.ButtonPressed(&handler)?;
            Ok(())
        }

        fn install_position_handler(
            controls: &SystemMediaTransportControls,
            inner: Arc<MediaControlsInner>,
            manager: ClientManager,
        ) -> windows::core::Result<()> {
            let handler = TypedEventHandler::<
                SystemMediaTransportControls,
                PlaybackPositionChangeRequestedEventArgs,
            >::new(move |_sender, args| {
                let position =
                    args.ok()?.RequestedPlaybackPosition()?.Duration as f64 / 10_000_000.0;
                let inner = Arc::clone(&inner);
                let manager = manager.clone();
                tauri::async_runtime::spawn(async move {
                    match manager
                        .playback_control(PlaybackControlCommand::Seek, Some(position))
                        .await
                    {
                        Ok(view) => inner.sync(&view),
                        Err(error) => {
                            log::warn!("system media seek failed: {}", error.code);
                        }
                    }
                });
                Ok(())
            });
            controls.PlaybackPositionChangeRequested(&handler)?;
            Ok(())
        }

        pub fn sync(&self, view: &PlaybackView) {
            self.inner.sync(view);
        }
    }

    impl MediaControlsInner {
        fn sync(&self, view: &PlaybackView) {
            let Ok(guard) = self.controls.lock() else {
                return;
            };
            let Some(controls) = guard.as_ref() else {
                return;
            };
            let active = !matches!(view.state.as_str(), "stopped" | "failed" | "error");
            let status = if !active {
                MediaPlaybackStatus::Stopped
            } else if matches!(view.state.as_str(), "starting" | "ready" | "opening") {
                MediaPlaybackStatus::Changing
            } else if view.paused {
                MediaPlaybackStatus::Paused
            } else {
                MediaPlaybackStatus::Playing
            };
            if controls.SetPlaybackStatus(status).is_err() {
                return;
            }
            let _ = controls.SetIsPlayEnabled(active && view.paused);
            let _ = controls.SetIsPauseEnabled(active && !view.paused);
            let _ = controls.SetIsStopEnabled(active);
            if let Ok(timeline) = SystemMediaTransportControlsTimelineProperties::new() {
                let duration = view.duration_seconds.clamp(0.0, 86_400.0);
                let position = view.position_seconds.clamp(0.0, duration.max(0.0));
                let span = |seconds: f64| TimeSpan {
                    Duration: (seconds * 10_000_000.0).round() as i64,
                };
                if timeline.SetStartTime(span(0.0)).is_ok()
                    && timeline.SetEndTime(span(duration)).is_ok()
                    && timeline.SetMinSeekTime(span(0.0)).is_ok()
                    && timeline.SetMaxSeekTime(span(duration)).is_ok()
                    && timeline.SetPosition(span(position)).is_ok()
                {
                    let _ = controls.UpdateTimelineProperties(&timeline);
                }
            }
        }
    }

    pub struct RecoveryWake {
        manager: ClientManager,
        suspended: AtomicBool,
        pending: AtomicBool,
        running: AtomicBool,
    }

    impl RecoveryWake {
        pub fn install(manager: ClientManager) -> Option<Arc<Self>> {
            let wake = Arc::new(Self {
                manager,
                suspended: AtomicBool::new(false),
                pending: AtomicBool::new(false),
                running: AtomicBool::new(false),
            });
            if !register_power_notifications(Arc::clone(&wake)) {
                log::warn!("power resume notifications are unavailable");
            }
            if !register_network_notifications(Arc::clone(&wake)) {
                log::warn!("network recovery notifications are unavailable");
            }
            Some(wake)
        }

        fn mark_suspended(&self) {
            self.suspended.store(true, Ordering::SeqCst);
        }

        fn mark_resumed(self: &Arc<Self>) {
            self.suspended.store(false, Ordering::SeqCst);
            self.schedule();
        }

        fn schedule(self: &Arc<Self>) {
            self.pending.store(true, Ordering::SeqCst);
            if self.suspended.load(Ordering::SeqCst)
                || self
                    .running
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                    .is_err()
            {
                return;
            }
            let wake = Arc::clone(self);
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::time::sleep(RECOVERY_DEBOUNCE).await;
                    if wake.suspended.load(Ordering::SeqCst) {
                        wake.running.store(false, Ordering::SeqCst);
                        return;
                    }
                    if !wake.pending.swap(false, Ordering::SeqCst) {
                        break;
                    }
                    let _ = wake.manager.playback_recover_after_system_event().await;
                }
                wake.running.store(false, Ordering::SeqCst);
                // An event can arrive between the final pending check and the
                // running reset. Re-arm exactly once in that case.
                if wake.pending.load(Ordering::SeqCst) && !wake.suspended.load(Ordering::SeqCst) {
                    wake.schedule();
                }
            });
        }

        fn on_power_event(self: &Arc<Self>, event: u32) {
            match event {
                PBT_APMSUSPEND => self.mark_suspended(),
                PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => self.mark_resumed(),
                _ => {}
            }
        }
    }

    unsafe extern "system" fn power_callback(
        context: *const c_void,
        event: u32,
        _setting: *const c_void,
    ) -> u32 {
        if context.is_null() {
            return 0;
        }
        // SAFETY: registration owns a leaked Arc pointer for the process
        // lifetime, so this reference remains valid across callbacks.
        let wake = unsafe { &*(context as *const Arc<RecoveryWake>) };
        wake.on_power_event(event);
        0
    }

    unsafe extern "system" fn network_callback(
        context: *const c_void,
        _row: *const MIB_IPINTERFACE_ROW,
        _notification_type: windows::Win32::NetworkManagement::IpHelper::MIB_NOTIFICATION_TYPE,
    ) {
        if context.is_null() {
            return;
        }
        // SAFETY: registration owns a leaked Arc pointer for the process
        // lifetime, so this reference remains valid across callbacks.
        let wake = unsafe { &*(context as *const Arc<RecoveryWake>) };
        wake.schedule();
    }

    fn register_power_notifications(wake: Arc<RecoveryWake>) -> bool {
        let context = Arc::into_raw(wake) as *const c_void;
        let parameters = Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(power_callback),
            Context: context as *mut c_void,
        });
        let parameters = Box::into_raw(parameters);
        let mut registration = ptr::null_mut();
        // SAFETY: the recipient is a live callback parameter block retained for
        // the process lifetime; the registration handle is process-owned.
        let status = unsafe {
            PowerRegisterSuspendResumeNotification(
                DEVICE_NOTIFY_CALLBACK,
                HANDLE(parameters.cast()),
                &mut registration,
            )
        };
        if status == ERROR_SUCCESS {
            true
        } else {
            // Reclaim on registration failure; callbacks cannot start after a
            // failed registration.
            unsafe {
                drop(Box::from_raw(parameters));
                drop(Arc::from_raw(context as *const RecoveryWake));
            }
            false
        }
    }

    fn register_network_notifications(wake: Arc<RecoveryWake>) -> bool {
        let context = Arc::into_raw(wake) as *const c_void;
        let mut registration = HANDLE(ptr::null_mut());
        // SAFETY: the context is a leaked Arc retained for the process
        // lifetime and the callback has the matching extern "system" ABI.
        let status = unsafe {
            NotifyIpInterfaceChange(
                AF_UNSPEC,
                Some(network_callback),
                Some(context),
                false,
                &mut registration,
            )
        };
        if status == ERROR_SUCCESS {
            true
        } else {
            unsafe {
                drop(Arc::from_raw(context as *const RecoveryWake));
            }
            false
        }
    }

    // These callback registrations intentionally live until process exit. The
    // OS owns the notification handles; unregistering them during Tauri state
    // teardown risks racing an in-flight callback.
}
