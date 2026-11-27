use serde::Serialize;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SurfaceBounds {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug)]
pub(crate) struct VideoSurface {
    parent_hwnd: isize,
    hwnd: isize,
    bounds: SurfaceBounds,
}

impl VideoSurface {
    pub fn parent_hwnd(&self) -> isize {
        self.parent_hwnd
    }

    pub fn hwnd(&self) -> isize {
        self.hwnd
    }

    pub fn bounds(&self) -> SurfaceBounds {
        self.bounds
    }

    pub fn update_cached_bounds(&mut self, bounds: SurfaceBounds, visible: bool) {
        if visible && bounds.width > 0 && bounds.height > 0 {
            self.bounds = bounds;
        }
    }

    /// Explicit, idempotent destruction. The surface host calls this only from
    /// the window's creating/main thread; this type intentionally has no Drop
    /// implementation that could run DestroyWindow on a blocking worker.
    pub fn destroy(self) -> Result<(), SurfaceError> {
        platform::destroy_handles(self.parent_hwnd, self.hwnd)
    }

    #[cfg(test)]
    pub fn test_handle(parent_hwnd: isize, hwnd: isize) -> Self {
        Self {
            parent_hwnd,
            hwnd,
            bounds: SurfaceBounds::default(),
        }
    }
}

/// Clips an already-converted physical rectangle to the parent's physical
/// client area. This is shared with unit tests so the Win32 path itself stays
/// a thin call to the platform layer.
pub(crate) fn physical_bounds(
    bounds: SurfaceBounds,
    client_width: i32,
    client_height: i32,
) -> SurfaceBounds {
    let client_width = client_width.max(0);
    let client_height = client_height.max(0);
    if bounds.width <= 0 || bounds.height <= 0 {
        return SurfaceBounds::default();
    }
    let x = bounds.x.clamp(0, client_width);
    let y = bounds.y.clamp(0, client_height);
    let width = bounds.width.min(client_width.saturating_sub(x));
    let height = bounds.height.min(client_height.saturating_sub(y));
    if width < 2 || height < 2 {
        return SurfaceBounds::default();
    }
    SurfaceBounds {
        x,
        y,
        width,
        height,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SurfaceError;

impl std::fmt::Display for SurfaceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("native video surface operation failed")
    }
}

impl std::error::Error for SurfaceError {}

pub fn create(parent_hwnd: isize) -> Result<VideoSurface, SurfaceError> {
    platform::create(parent_hwnd)
}

pub fn is_valid_handles(parent_hwnd: isize, hwnd: isize) -> bool {
    platform::is_valid_handles(parent_hwnd, hwnd)
}

pub fn set_bounds_handles(
    parent_hwnd: isize,
    hwnd: isize,
    bounds: SurfaceBounds,
    visible: bool,
) -> Result<(SurfaceBounds, bool), SurfaceError> {
    platform::set_bounds_handles(parent_hwnd, hwnd, bounds, visible)
}

#[cfg(windows)]
mod platform {
    use std::ptr;

    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::Graphics::Gdi::{GetStockObject, BLACK_BRUSH};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetParent,
        GetWindowThreadProcessId, IsWindow, LoadCursorW, RegisterClassW, SetWindowPos, ShowWindow,
        CS_HREDRAW, CS_VREDRAW, HWND_TOP, IDC_ARROW, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE,
        SW_SHOWNOACTIVATE, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
    };

    use super::{SurfaceBounds, SurfaceError, VideoSurface};

    const SURFACE_CLASS_NAME: &[u16] = &[
        b'D' as u16,
        b'o' as u16,
        b'r' as u16,
        b'i' as u16,
        b'y' as u16,
        b'a' as u16,
        b'W' as u16,
        b'0' as u16,
        b'M' as u16,
        b'p' as u16,
        b'v' as u16,
        b'S' as u16,
        b'u' as u16,
        b'r' as u16,
        b'f' as u16,
        b'a' as u16,
        b'c' as u16,
        b'e' as u16,
        0,
    ];

    fn hwnd(value: isize) -> HWND {
        value as HWND
    }

    fn client_size(parent: HWND) -> Result<(i32, i32), SurfaceError> {
        let mut client = RECT::default();
        // SAFETY: `parent` is a live Tauri window and `client` is writable.
        if unsafe { GetClientRect(parent, &mut client) } == 0 {
            return Err(SurfaceError);
        }
        Ok((
            (client.right - client.left).max(0),
            (client.bottom - client.top).max(0),
        ))
    }

    fn clamp_bounds(parent: HWND, bounds: SurfaceBounds) -> Result<SurfaceBounds, SurfaceError> {
        let (client_width, client_height) = client_size(parent)?;
        Ok(super::physical_bounds(bounds, client_width, client_height))
    }

    fn register_surface_class() -> Result<(), SurfaceError> {
        // SAFETY: The class name is NUL-terminated and all handles are either
        // process-owned or valid stock handles.
        let instance = unsafe { GetModuleHandleW(ptr::null()) };
        if instance.is_null() {
            return Err(SurfaceError);
        }
        let window_class = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(DefWindowProcW),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: ptr::null_mut(),
            // SAFETY: IDC_ARROW is an integer resource identifier.
            hCursor: unsafe { LoadCursorW(ptr::null_mut(), IDC_ARROW) },
            // SAFETY: BLACK_BRUSH is a documented stock object identifier.
            hbrBackground: unsafe { GetStockObject(BLACK_BRUSH) },
            lpszMenuName: ptr::null(),
            lpszClassName: SURFACE_CLASS_NAME.as_ptr(),
        };
        // SAFETY: `window_class` remains valid for the duration of the call.
        let atom = unsafe { RegisterClassW(&window_class) };
        if atom == 0 {
            // A second registration in the same process is harmless; window
            // creation below is the authoritative availability check.
        }
        Ok(())
    }

    pub(super) fn create(parent_hwnd: isize) -> Result<VideoSurface, SurfaceError> {
        if parent_hwnd == 0 {
            return Err(SurfaceError);
        }
        register_surface_class()?;
        let parent = hwnd(parent_hwnd);
        // SAFETY: This is a side-effect-free validity check for a borrowed handle.
        if unsafe { IsWindow(parent) } == 0 {
            return Err(SurfaceError);
        }
        let instance = unsafe { GetModuleHandleW(ptr::null()) };
        if instance.is_null() {
            return Err(SurfaceError);
        }
        // SAFETY: The parent HWND belongs to Tauri's main window, the class is
        // registered above, and the empty title is a static NUL-terminated
        // string. The child starts hidden until the WebView reports bounds.
        let surface = unsafe {
            CreateWindowExW(
                0,
                SURFACE_CLASS_NAME.as_ptr(),
                SURFACE_CLASS_NAME.as_ptr(),
                WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                0,
                0,
                0,
                0,
                parent,
                ptr::null_mut(),
                instance,
                ptr::null(),
            )
        };
        if surface.is_null() {
            return Err(SurfaceError);
        }
        Ok(VideoSurface {
            parent_hwnd,
            hwnd: surface as isize,
            bounds: SurfaceBounds::default(),
        })
    }

    pub(super) fn set_bounds_handles(
        parent_hwnd: isize,
        child_hwnd: isize,
        bounds: SurfaceBounds,
        visible: bool,
    ) -> Result<(SurfaceBounds, bool), SurfaceError> {
        let parent = hwnd(parent_hwnd);
        let child = hwnd(child_hwnd);
        // SAFETY: Both calls only validate borrowed handles.
        if unsafe { IsWindow(parent) } == 0 || unsafe { IsWindow(child) } == 0 {
            return Err(SurfaceError);
        }
        let bounds = clamp_bounds(parent, bounds)?;
        let visible = visible && bounds.width > 0 && bounds.height > 0;
        if !visible {
            // SAFETY: Both handles are owned by the Tauri process.
            unsafe {
                ShowWindow(child, SW_HIDE);
            }
            return Ok((bounds, false));
        }
        // SAFETY: The handles are live; HWND_TOP affects sibling z-order only.
        let updated = unsafe {
            SetWindowPos(
                child,
                HWND_TOP,
                bounds.x,
                bounds.y,
                bounds.width,
                bounds.height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        };
        if updated == 0 {
            return Err(SurfaceError);
        }
        // SAFETY: The handles are live and the call does not move or resize.
        unsafe {
            ShowWindow(child, SW_SHOWNOACTIVATE);
        }
        Ok((bounds, false))
    }

    pub(super) fn is_valid_handles(parent_hwnd: isize, child_hwnd: isize) -> bool {
        let parent = hwnd(parent_hwnd);
        let child = hwnd(child_hwnd);
        // SAFETY: All calls validate or inspect borrowed handles without
        // changing their state.
        if unsafe { IsWindow(parent) } == 0
            || unsafe { IsWindow(child) } == 0
            || unsafe { GetParent(child) } != parent
        {
            return false;
        }
        let mut parent_owner = 0;
        let mut child_owner = 0;
        unsafe {
            GetWindowThreadProcessId(parent, &mut parent_owner);
            GetWindowThreadProcessId(child, &mut child_owner);
        }
        let current_process = unsafe { GetCurrentProcessId() };
        parent_owner == current_process && child_owner == current_process
    }

    pub(super) fn destroy_handles(
        parent_hwnd: isize,
        child_hwnd: isize,
    ) -> Result<(), SurfaceError> {
        let parent = hwnd(parent_hwnd);
        let child = hwnd(child_hwnd);
        if parent_hwnd == 0
            || child_hwnd == 0
            || unsafe { IsWindow(parent) } == 0
            || unsafe { IsWindow(child) } == 0
        {
            return Ok(());
        }
        if unsafe { GetParent(child) } != parent {
            return Ok(());
        }
        // SAFETY: This host runs on the creating/main thread, and the child is
        // a live child of the validated parent.
        if unsafe { DestroyWindow(child) } == 0 {
            return Err(SurfaceError);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{physical_bounds, SurfaceBounds};

    #[test]
    fn physical_bounds_clip_each_edge_to_the_client_area() {
        assert_eq!(
            physical_bounds(
                SurfaceBounds {
                    x: -40,
                    y: -20,
                    width: 1_000,
                    height: 600,
                },
                1_280,
                720,
            ),
            SurfaceBounds {
                x: 0,
                y: 0,
                width: 1_000,
                height: 600,
            }
        );
        assert_eq!(
            physical_bounds(
                SurfaceBounds {
                    x: 1_200,
                    y: 680,
                    width: 400,
                    height: 200,
                },
                1_280,
                720,
            ),
            SurfaceBounds {
                x: 1_200,
                y: 680,
                width: 80,
                height: 40,
            }
        );
    }

    #[test]
    fn physical_bounds_reject_empty_or_tiny_surfaces() {
        assert_eq!(
            physical_bounds(
                SurfaceBounds {
                    x: 20,
                    y: 20,
                    width: 0,
                    height: 300,
                },
                1_920,
                1_080,
            ),
            SurfaceBounds::default()
        );
        assert_eq!(
            physical_bounds(
                SurfaceBounds {
                    x: 1_919,
                    y: 1_079,
                    width: 20,
                    height: 20,
                },
                1_920,
                1_080,
            ),
            SurfaceBounds::default()
        );
    }
}

#[cfg(not(windows))]
mod platform {
    use super::{SurfaceBounds, SurfaceError, VideoSurface};

    pub(super) fn create(_parent_hwnd: isize) -> Result<VideoSurface, SurfaceError> {
        Err(SurfaceError)
    }

    pub(super) fn set_bounds_handles(
        _parent_hwnd: isize,
        _child_hwnd: isize,
        _bounds: SurfaceBounds,
        _visible: bool,
    ) -> Result<(SurfaceBounds, bool), SurfaceError> {
        Err(SurfaceError)
    }

    pub(super) fn is_valid_handles(_parent_hwnd: isize, _child_hwnd: isize) -> bool {
        false
    }

    pub(super) fn destroy_handles(
        _parent_hwnd: isize,
        _child_hwnd: isize,
    ) -> Result<(), SurfaceError> {
        Ok(())
    }
}
