//! A single preview, started when artwork becomes visible or the user reopens it.
//! No environment exists before `open`.
use gpui_kit::{Bounds, Pixels, Window};
use std::path::Path;

#[cfg(target_os = "windows")]
mod native;
#[cfg(target_os = "windows")]
mod watch;
#[cfg(target_os = "windows")]
pub(super) use native::Preview;

/// Only return focus from a child of this window; never activate another app.
pub(super) fn focus_host_window(window: &Window) {
    #[cfg(target_os = "windows")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::UI::{
            Input::KeyboardAndMouse::{GetFocus, SetFocus},
            WindowsAndMessaging::{GetForegroundWindow, IsChild},
        };
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return;
        };
        let host = handle.hwnd.get() as *mut std::ffi::c_void;
        unsafe {
            let focused = GetFocus();
            if GetForegroundWindow() == host && IsChild(host, focused) != 0 {
                SetFocus(host);
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = window;
}

#[cfg(not(target_os = "windows"))]
#[derive(Clone, Default)]
pub(super) struct Preview;

#[cfg(not(target_os = "windows"))]
impl Preview {
    pub fn open(
        _: &crate::design::DesignProject,
        _: &Path,
        _: bool,
        _: bool,
        _: &Window,
    ) -> Result<Self, String> {
        Err("Embedded design preview is currently available on Windows.".into())
    }
    pub fn close(&self) {}
    pub fn layout(&self, _: Bounds<Pixels>, _: f32, _: bool) {}
    pub fn paint(
        &self,
        bounds: Bounds<Pixels>,
        visible: bool,
        _: bool,
        window: &mut Window,
        _: &mut gpui_kit::App,
    ) {
        self.layout(bounds, window.scale_factor(), visible);
    }
    pub fn visible(&self, _: bool) {}
    pub fn live_enabled(&self) -> bool {
        false
    }
    pub fn poll_live(&self) {}
    pub fn needs_fast_poll(&self) -> bool {
        false
    }
    pub fn sync_boards(&self, _: &crate::design::DesignProject) -> bool {
        true
    }
    pub fn changed(&self) -> bool {
        false
    }
    pub fn error(&self) -> Option<String> {
        None
    }
    pub fn annotation(&self) -> Option<String> {
        None
    }
    pub fn discovered(&self) -> Vec<std::path::PathBuf> {
        vec![]
    }
    pub fn board_request(&self) -> Option<usize> {
        None
    }
    pub fn select_board(&self, _: usize) {}
    pub fn viewport(&self, _: bool) {}
    pub fn select_element(&self) {}
    pub fn cancel_selection(&self) {}
}

fn local_url(entry: &Path) -> Result<String, String> {
    use std::path::Component;
    if entry.as_os_str().is_empty()
        || entry
            .components()
            .any(|p| !matches!(p, Component::Normal(_)))
    {
        return Err("Preview entry must be a relative file inside its design directory.".into());
    }
    let mut url = url::Url::parse("https://conduit-design.invalid/").unwrap();
    {
        let mut segments = url.path_segments_mut().unwrap();
        segments.clear();
        for segment in entry.iter() {
            segments.push(&segment.to_string_lossy());
        }
    }
    Ok(url.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_url_encodes_names_and_rejects_escape() {
        assert_eq!(
            local_url(Path::new("pages/my # design.html")).unwrap(),
            "https://conduit-design.invalid/pages/my%20%23%20design.html"
        );
        assert!(local_url(Path::new("../secret.html")).is_err());
        assert!(local_url(Path::new("C:/secret.html")).is_err());
        assert!(local_url(Path::new("")).is_err());
    }
}
