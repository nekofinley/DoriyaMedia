use url::Url;

use crate::error::{ClientError, ClientResult};
use crate::url_policy::validate_verification_url;

pub async fn open_verification_url(url: Url, allow_loopback_http: bool) -> ClientResult<()> {
    let checked = validate_verification_url(url.as_str(), true, allow_loopback_http)?;
    tokio::task::spawn_blocking(move || platform::open(&checked))
        .await
        .map_err(|_| browser_error())??;
    Ok(())
}

#[cfg(windows)]
mod platform {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    use url::Url;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    use crate::error::{ClientError, ClientResult};

    pub fn open(url: &Url) -> ClientResult<()> {
        let wide: Vec<u16> = std::ffi::OsStr::new(url.as_str())
            .encode_wide()
            .chain([0])
            .collect();
        let result = unsafe {
            ShellExecuteW(
                ptr::null_mut(),
                ptr::null(),
                wide.as_ptr(),
                ptr::null(),
                ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if result as isize <= 32 {
            return Err(ClientError::new(
                "browser_open_failed",
                "The system browser could not be opened.",
            ));
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod platform {
    use url::Url;

    use crate::error::{ClientError, ClientResult};

    pub fn open(_url: &Url) -> ClientResult<()> {
        Err(ClientError::new(
            "browser_open_failed",
            "The system browser could not be opened.",
        ))
    }
}

fn browser_error() -> ClientError {
    ClientError::new(
        "browser_open_failed",
        "The system browser could not be opened.",
    )
}
