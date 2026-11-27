use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

use tauri::{AppHandle, Manager, WebviewWindow};

use super::video_surface::{self, SurfaceBounds, VideoSurface};

const SURFACE_HOST_TIMEOUT: Duration = Duration::from_secs(3);
const DISPATCH_PENDING: u8 = 0;
const DISPATCH_RUNNING: u8 = 1;
const DISPATCH_CANCELLED: u8 = 2;

/// A queued main-thread operation may not start before the caller's deadline.
/// The caller and the event-loop closure race to claim this ticket; only one
/// can win, so a late closure becomes a no-op instead of touching a surface
/// that belongs to the next playback generation.
#[derive(Clone, Debug)]
struct DispatchTicket {
    state: Arc<AtomicU8>,
}

impl DispatchTicket {
    fn new() -> Self {
        Self {
            state: Arc::new(AtomicU8::new(DISPATCH_PENDING)),
        }
    }

    fn begin(&self) -> bool {
        self.state
            .compare_exchange(
                DISPATCH_PENDING,
                DISPATCH_RUNNING,
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .is_ok()
    }

    fn cancel(&self) -> bool {
        self.state
            .compare_exchange(
                DISPATCH_PENDING,
                DISPATCH_CANCELLED,
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .is_ok()
    }
}

/// Small test seam around the Tauri main-thread dispatcher. The backend never
/// calls Win32 directly; this host owns creation, presentation and destruction
/// and marshals them to the WebView window's event-loop thread.
pub trait SurfaceHost: Send + Sync {
    fn create_surface(&self) -> Result<VideoSurface, SurfaceHostError>;
    fn set_surface_bounds(
        &self,
        surface: &mut VideoSurface,
        bounds: SurfaceBounds,
        visible: bool,
    ) -> Result<bool, SurfaceHostError>;
    fn set_window_fullscreen(&self, fullscreen: bool) -> Result<(), SurfaceHostError>;
    fn destroy_surface(&self, surface: VideoSurface) -> Result<(), SurfaceHostError>;
}

#[cfg(test)]
pub(crate) struct FakeSurfaceHost {
    pub created: std::sync::atomic::AtomicUsize,
    pub destroyed: std::sync::atomic::AtomicUsize,
    pub fullscreen: std::sync::atomic::AtomicUsize,
    pub bounds: std::sync::atomic::AtomicUsize,
    pub fail_bounds: std::sync::atomic::AtomicBool,
    pub fail_create: std::sync::atomic::AtomicBool,
    next_hwnd: std::sync::atomic::AtomicUsize,
}

#[cfg(test)]
impl FakeSurfaceHost {
    pub(crate) fn new() -> Self {
        use std::sync::atomic::{AtomicBool, AtomicUsize};

        Self {
            created: AtomicUsize::new(0),
            destroyed: AtomicUsize::new(0),
            fullscreen: AtomicUsize::new(0),
            bounds: AtomicUsize::new(0),
            fail_bounds: AtomicBool::new(false),
            fail_create: AtomicBool::new(false),
            next_hwnd: AtomicUsize::new(100),
        }
    }
}

#[cfg(test)]
impl SurfaceHost for FakeSurfaceHost {
    fn create_surface(&self) -> Result<VideoSurface, SurfaceHostError> {
        use std::sync::atomic::Ordering;

        if self.fail_create.load(Ordering::SeqCst) {
            return Err(SurfaceHostError);
        }
        self.created.fetch_add(1, Ordering::SeqCst);
        let hwnd = self.next_hwnd.fetch_add(1, Ordering::SeqCst) as isize;
        Ok(VideoSurface::test_handle(1, hwnd))
    }

    fn set_surface_bounds(
        &self,
        surface: &mut VideoSurface,
        bounds: SurfaceBounds,
        visible: bool,
    ) -> Result<bool, SurfaceHostError> {
        use std::sync::atomic::Ordering;

        self.bounds.fetch_add(1, Ordering::SeqCst);
        if self.fail_bounds.load(Ordering::SeqCst) {
            return Err(SurfaceHostError);
        }
        surface.update_cached_bounds(bounds, visible);
        Ok(true)
    }

    fn set_window_fullscreen(&self, _fullscreen: bool) -> Result<(), SurfaceHostError> {
        use std::sync::atomic::Ordering;

        self.fullscreen.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn destroy_surface(&self, _surface: VideoSurface) -> Result<(), SurfaceHostError> {
        use std::sync::atomic::Ordering;

        self.destroyed.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SurfaceHostError;

/// Production host. Every method captures the WebviewWindow and dispatches the
/// operation to Tauri's main thread, joining on a bounded channel.
#[derive(Debug)]
pub struct TauriSurfaceHost {
    window: WebviewWindow,
}

impl TauriSurfaceHost {
    pub fn new(window: WebviewWindow) -> Self {
        Self { window }
    }

    fn dispatch<T, F>(
        &self,
        cancel_after_timeout: bool,
        operation: F,
    ) -> Result<T, SurfaceHostError>
    where
        T: Send + 'static,
        F: FnOnce(&AppHandle, &WebviewWindow) -> Result<T, SurfaceHostError> + Send + 'static,
    {
        let window = self.window.clone();
        let callback_window = window.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let ticket = DispatchTicket::new();
        let callback_ticket = ticket.clone();
        window
            .run_on_main_thread(move || {
                if !callback_ticket.begin() {
                    return;
                }
                let app = callback_window.app_handle().clone();
                let result = operation(&app, &callback_window);
                let _ = sender.send(result);
            })
            .map_err(|_| SurfaceHostError)?;
        match receiver.recv_timeout(SURFACE_HOST_TIMEOUT) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                if cancel_after_timeout {
                    ticket.cancel();
                }
                Err(SurfaceHostError)
            }
        }
    }

    fn parent_hwnd(window: &WebviewWindow) -> Result<isize, SurfaceHostError> {
        window
            .hwnd()
            .map(|handle| handle.0 as isize)
            .map_err(|_| SurfaceHostError)
    }
}

impl SurfaceHost for TauriSurfaceHost {
    fn create_surface(&self) -> Result<VideoSurface, SurfaceHostError> {
        self.dispatch(true, |_, window| {
            let parent_hwnd = Self::parent_hwnd(window)?;
            video_surface::create(parent_hwnd).map_err(|_| SurfaceHostError)
        })
    }

    fn set_surface_bounds(
        &self,
        surface: &mut VideoSurface,
        bounds: SurfaceBounds,
        visible: bool,
    ) -> Result<bool, SurfaceHostError> {
        // Copy the scalar handle metadata before crossing the thread boundary.
        // The child HWND operation itself is executed only on the main thread.
        let hwnd = surface.hwnd();
        let parent_hwnd = surface.parent_hwnd();
        let next = self.dispatch(true, move |_, _| {
            if !video_surface::is_valid_handles(parent_hwnd, hwnd) {
                return Err(SurfaceHostError);
            }
            video_surface::set_bounds_handles(parent_hwnd, hwnd, bounds, visible)
                .map_err(|_| SurfaceHostError)
        })?;
        surface.update_cached_bounds(next.0, visible);
        Ok(true)
    }

    fn set_window_fullscreen(&self, fullscreen: bool) -> Result<(), SurfaceHostError> {
        self.dispatch(true, move |_, window| {
            if window.is_fullscreen().map_err(|_| SurfaceHostError)? != fullscreen {
                window
                    .set_fullscreen(fullscreen)
                    .map_err(|_| SurfaceHostError)?;
            }
            Ok(())
        })
    }

    fn destroy_surface(&self, surface: VideoSurface) -> Result<(), SurfaceHostError> {
        // A late destroy is safe and desirable: it revalidates the parent/child
        // relationship before destroying exactly this owned HWND. Do not turn
        // a cleanup callback into a permanent leak after a timeout.
        self.dispatch(false, move |_, _| {
            surface.destroy().map_err(|_| SurfaceHostError)
        })
    }
}

#[cfg(test)]
mod dispatch_ticket_tests {
    use std::sync::{Arc, Barrier};

    use super::DispatchTicket;

    #[test]
    fn cancel_before_the_callback_starts_makes_it_a_no_op() {
        let ticket = DispatchTicket::new();
        assert!(ticket.cancel());
        assert!(!ticket.begin());
    }

    #[test]
    fn a_started_callback_cannot_be_reclassified_as_cancelled() {
        let ticket = DispatchTicket::new();
        assert!(ticket.begin());
        assert!(!ticket.cancel());
    }

    #[test]
    fn cancellation_and_start_race_has_exactly_one_winner() {
        for _ in 0..64 {
            let ticket = DispatchTicket::new();
            let barrier = Arc::new(Barrier::new(2));
            let start_barrier = Arc::clone(&barrier);
            let start_ticket = ticket.clone();
            let start = std::thread::spawn(move || {
                start_barrier.wait();
                start_ticket.begin()
            });
            let cancel_barrier = Arc::clone(&barrier);
            let cancel_ticket = ticket.clone();
            let cancel = std::thread::spawn(move || {
                cancel_barrier.wait();
                cancel_ticket.cancel()
            });
            assert_ne!(
                start.join().expect("start thread"),
                cancel.join().expect("cancel thread")
            );
        }
    }
}
