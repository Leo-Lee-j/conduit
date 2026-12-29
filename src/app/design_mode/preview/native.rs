mod live;
mod overlay;
mod sleep;
mod surface;
use surface::Surface;

use super::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::{
    Win32::Foundation::{HWND, RECT},
    core::{HSTRING, Interface, PCWSTR, PWSTR},
};

#[derive(Default)]
struct State {
    closed: bool,
    parent: Option<HWND>,
    sleep: sleep::Sleep,
    controller: Option<ICoreWebView2Controller>,
    environment: Option<ICoreWebView2Environment>,
    bounds: RECT,
    visible: bool,
    changed: bool,
    error: Option<String>,
    annotation: Option<String>,
    selecting: bool,
    board_count: usize,
    canvas_ready: bool,
    discovered: Vec<std::path::PathBuf>,
    board_request: Option<usize>,
    live: Option<live::Live>,
    overlay: overlay::Overlay,
}

impl State {
    fn close(&mut self) {
        self.closed = true;
        self.live = None;
        self.overlay = overlay::Overlay::default();
        if let Some(controller) = self.controller.take() {
            // Only this controller is owned by Conduit. WebView2 releases its own
            // process group after the final controller/environment is dropped.
            unsafe {
                let _ = controller.Close();
            }
        }
        self.environment = None;
    }
}
impl Drop for State {
    fn drop(&mut self) {
        self.close();
    }
}

#[derive(Clone)]
pub(in crate::app::design_mode) struct Preview(Rc<RefCell<State>>);

fn failure(state: &Weak<RefCell<State>>, error: impl ToString) {
    if let Some(state) = state.upgrade() {
        let mut state = state.borrow_mut();
        if !state.closed {
            state.close();
            state.error = Some(error.to_string());
            state.changed = true;
        }
    }
}

impl Preview {
    #[cfg(all(test, feature = "ui-tests"))]
    pub(in crate::app::design_mode) fn with_annotation(annotation: &str) -> Self {
        let preview = Self(Rc::new(RefCell::new(State::default())));
        preview.0.borrow_mut().annotation = Some(annotation.to_owned());
        preview.0.borrow_mut().changed = true;
        preview
    }

    pub fn open(
        project: &crate::design::DesignProject,
        data: &Path,
        mobile: bool,
        dark: bool,
        window: &Window,
    ) -> std::result::Result<Self, String> {
        project.ensure_supported()?;
        let surface = Surface::new(project, mobile, dark)?;
        let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window)
            .map_err(|e| e.to_string())?
            .as_raw()
        else {
            return Err("A native Windows window is required.".into());
        };
        let parent = HWND(handle.hwnd.get() as *mut _);
        let preview = Self(Rc::new(RefCell::new(State::default())));
        preview.0.borrow_mut().parent = Some(parent);
        if let Surface::Canvas { boards, .. } = &surface {
            let mut state = preview.0.borrow_mut();
            state.board_count = boards.len();
            state.live = live::Live::open(boards);
        }
        let weak = Rc::downgrade(&preview.0);
        let error_state = weak.clone();
        let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
            move |result, environment| {
                let Some(state) = weak.upgrade().filter(|s| !s.borrow().closed) else {
                    return Ok(());
                };
                let environment = match result
                    .and_then(|_| environment.ok_or_else(windows::core::Error::from_win32))
                {
                    Ok(environment) => environment,
                    Err(error) => {
                        failure(&weak, error);
                        return Ok(());
                    }
                };
                state.borrow_mut().environment = Some(environment.clone());
                let controller_state = weak.clone();
                let completed = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
                    move |result, controller| {
                        let Some(state) = controller_state.upgrade().filter(|s| !s.borrow().closed)
                        else {
                            if let Some(controller) = controller {
                                unsafe {
                                    let _ = controller.Close();
                                }
                            }
                            return Ok(());
                        };
                        let controller = match result
                            .and_then(|_| controller.ok_or_else(windows::core::Error::from_win32))
                        {
                            Ok(controller) => controller,
                            Err(error) => {
                                failure(&controller_state, error);
                                return Ok(());
                            }
                        };
                        let configured =
                            unsafe { configure(&controller, &surface, controller_state.clone()) };
                        if let Err(error) = configured {
                            unsafe {
                                let _ = controller.Close();
                            }
                            failure(&controller_state, error);
                            return Ok(());
                        }
                        let mut state = state.borrow_mut();
                        unsafe {
                            let _ = controller.SetBounds(state.bounds);
                            let _ = controller.SetIsVisible(state.visible);
                        }
                        state.controller = Some(controller);
                        state.changed = true;
                        Ok(())
                    },
                ));
                if let Err(error) =
                    unsafe { environment.CreateCoreWebView2Controller(parent, &completed) }
                {
                    failure(&weak, error);
                }
                Ok(())
            },
        ));
        // GPUI's main thread is already an OLE STA. Never block its message pump.
        // The application's per-data-directory single-instance mutex owns this
        // profile. Reuse it across launches to avoid accumulating one cache per PID.
        let profile = data.join("design-preview");
        unsafe {
            CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                &HSTRING::from(profile.to_string_lossy().as_ref()),
                None::<&ICoreWebView2EnvironmentOptions>,
                &handler,
            )
        }
        .map_err(|error| {
            failure(&error_state, &error);
            error.to_string()
        })?;
        Ok(preview)
    }
    pub fn close(&self) {
        self.0.borrow_mut().close();
    }
    pub fn processes(&self) -> Option<Vec<(u32, crate::performance::WebProcess)>> {
        use crate::performance::WebProcess;
        let environment = self.0.borrow().environment.clone()?;
        let environment = environment.cast::<ICoreWebView2Environment8>().ok()?;
        // Read the active environment only. COM objects stay on their UI thread.
        unsafe {
            let list = environment.GetProcessInfos().ok()?;
            let mut count = 0;
            list.Count(&mut count).ok()?;
            let mut processes = Vec::new();
            for index in 0..count {
                let info = list.GetValueAtIndex(index).ok()?;
                let mut pid = 0;
                let mut kind = COREWEBVIEW2_PROCESS_KIND::default();
                info.ProcessId(&mut pid).ok()?;
                info.Kind(&mut kind).ok()?;
                let group = match kind {
                    COREWEBVIEW2_PROCESS_KIND_BROWSER => WebProcess::Browser,
                    COREWEBVIEW2_PROCESS_KIND_RENDERER => WebProcess::Renderer,
                    COREWEBVIEW2_PROCESS_KIND_GPU => WebProcess::Gpu,
                    _ => WebProcess::Other,
                };
                processes.push((u32::try_from(pid).ok()?, group));
            }
            (!processes.is_empty()).then_some(processes)
        }
    }
    pub fn layout(&self, bounds: Bounds<Pixels>, scale: f32, visible: bool) {
        let rect = RECT {
            left: (f32::from(bounds.origin.x) * scale).round() as i32,
            top: (f32::from(bounds.origin.y) * scale).round() as i32,
            right: (f32::from(bounds.right()) * scale).round() as i32,
            bottom: (f32::from(bounds.bottom()) * scale).round() as i32,
        };
        {
            let mut state = self.0.borrow_mut();
            if state.bounds != rect {
                state.bounds = rect;
                if let Some(controller) = &state.controller {
                    unsafe {
                        let _ = controller.SetBounds(rect);
                    }
                }
            }
        }
        self.visible(visible);
    }
    pub fn changed(&self) -> bool {
        std::mem::take(&mut self.0.borrow_mut().changed)
    }
    pub fn error(&self) -> Option<String> {
        self.0.borrow_mut().error.take()
    }
    pub fn annotation(&self) -> Option<String> {
        self.0.borrow_mut().annotation.take()
    }
    pub fn select_element(&self) {
        self.0.borrow_mut().selecting = true;
        if self.0.borrow().board_count > 0 {
            self.script("window.conduitBoards?.annotate()");
        } else {
            self.script(SELECT_ELEMENT);
        }
    }
    pub fn cancel_selection(&self) {
        let cancel = {
            let mut state = self.0.borrow_mut();
            std::mem::take(&mut state.selecting) && state.board_count > 0
        };
        if cancel {
            self.script("window.conduitBoards?.cancelAnnotate()");
        }
    }
    pub fn discovered(&self) -> Vec<std::path::PathBuf> {
        std::mem::take(&mut self.0.borrow_mut().discovered)
    }
    pub fn board_request(&self) -> Option<usize> {
        self.0.borrow_mut().board_request.take()
    }
    pub fn select_board(&self, index: usize) {
        self.0.borrow_mut().selecting = false;
        self.script(&format!("window.conduitBoards?.select({index})"));
    }
    pub fn viewport(&self, mobile: bool) {
        self.0.borrow_mut().selecting = false;
        self.script(&format!("window.conduitBoards?.viewport({mobile})"));
    }
    fn script(&self, script: &str) {
        self.wake_for_script();
        let controller = self.0.borrow().controller.clone();
        if let Some(controller) = controller {
            unsafe {
                if let Ok(webview) = controller.CoreWebView2() {
                    let callback = ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(())));
                    let _ = webview.ExecuteScript(&HSTRING::from(script), &callback);
                }
            }
        }
    }
}

unsafe fn configure(
    controller: &ICoreWebView2Controller,
    surface: &Surface,
    state: Weak<RefCell<State>>,
) -> windows::core::Result<()> {
    unsafe {
        controller.SetIsVisible(false)?;
        let view = controller.CoreWebView2()?;
        let settings = view.Settings()?;
        settings.SetAreDefaultContextMenusEnabled(false)?;
        settings.SetAreDevToolsEnabled(false)?;
        settings.SetAreHostObjectsAllowed(false)?;
        settings.SetIsStatusBarEnabled(false)?;
        settings.SetIsBuiltInErrorPageEnabled(false)?;
        if let Ok(settings3) = settings.cast::<ICoreWebView2Settings3>() {
            settings3.SetAreBrowserAcceleratorKeysEnabled(false)?;
        }
        let mapped: ICoreWebView2_3 = view.cast()?;
        surface.map(&mapped)?;
        let mut token = 0;
        surface.restrict_navigation(&view, &mut token)?;
        view.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args {
                    args.SetHandled(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        view.add_PermissionRequested(
            &PermissionRequestedEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args {
                    args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        if let Ok(downloads) = view.cast::<ICoreWebView2_4>() {
            downloads.add_DownloadStarting(
                &DownloadStartingEventHandler::create(Box::new(|_, args| {
                    if let Some(args) = args {
                        args.SetCancel(true)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }
        let state_for_crash = state.clone();
        view.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                if let Some(state) = state_for_crash.upgrade() {
                    let mut state = state.borrow_mut();
                    if !state.closed {
                        let reason = if let Some(args) = args {
                                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                                if args.ProcessFailedKind(&mut kind).is_ok() {
                                    Some(if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
                                        "Browser process crashed"
                                    } else if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED {
                                        "Render process crashed"
                                    } else if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE {
                                        "Render process unresponsive"
                                    } else {
                                        "WebView2 process failed"
                                    })
                                } else {
                                    None
                                }
                        } else {
                            None
                        };
                        state.error = Some(
                            reason
                                .unwrap_or("WebView2 process failed")
                                .to_string(),
                        );
                        state.changed = true;
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        let state_for_navigation = state.clone();
        let canvas = matches!(surface, Surface::Canvas { .. });
        if !canvas {
            let snapshot_state = state.clone();
            view.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                    if let (Some(state), Some(args)) = (snapshot_state.upgrade(), args) {
                        let mut success = windows::core::BOOL::default();
                        args.IsSuccess(&mut success)?;
                        if success.as_bool() {
                            let mut state = state.borrow_mut();
                            if !state.closed {
                                state.canvas_ready = true;
                            }
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }
        view.add_WebMessageReceived(
            &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                if let (Some(state), Some(args)) = (state.upgrade(), args) {
                    let mut source = PWSTR::null();
                    args.Source(&mut source)?;
                    let source = CoTaskMemPWSTR::from(source).to_string();
                    if !surface::trusted_sender(canvas, &source) {
                        return Ok(());
                    }
                    let mut message = PWSTR::null();
                    if args.TryGetWebMessageAsString(&mut message).is_ok() {
                        let message = CoTaskMemPWSTR::from(message).to_string();
                        if canvas && message == "conduit-canvas-ready" {
                            let mut state = state.borrow_mut();
                            if !state.closed {
                                state.canvas_ready = true;
                                state.changed = true;
                            }
                        }
                        if canvas
                            && let Some(index) = message
                                .strip_prefix("conduit-board:")
                                .and_then(|s| s.parse::<usize>().ok())
                        {
                            let mut state = state.borrow_mut();
                            if !state.closed && index < state.board_count {
                                state.selecting = false;
                                state.annotation = None;
                                state.board_request = Some(index);
                                state.changed = true;
                            }
                        }
                        if let Some(value) = message
                            .strip_prefix("conduit-select:")
                            .filter(|s| s.len() <= 2000)
                        {
                            let mut state = state.borrow_mut();
                            if !state.closed && state.selecting {
                                state.selecting = false;
                                state.annotation = Some(value.to_owned());
                                state.changed = true;
                            }
                        }
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        surface.navigate(&view, &state_for_navigation)?;
        Ok(())
    }
}

const SELECT_ELEMENT: &str = r#"(() => {
 if (window.__conduitSelecting) return;
 window.__conduitSelecting = true;
 const previous = document.documentElement.style.cursor;
 document.documentElement.style.cursor = 'crosshair';
 const stop = () => { window.__conduitSelecting = false; document.documentElement.style.cursor = previous;
   document.removeEventListener('click', pick, true); document.removeEventListener('keydown', cancel, true); };
 const cancel = e => { if (e.key === 'Escape') stop(); };
 const pick = e => { e.preventDefault(); e.stopImmediatePropagation();
   const el = e.target; const name = el.tagName.toLowerCase() + (el.id ? '#' + el.id : '');
   const text = (el.innerText || el.getAttribute('aria-label') || '').trim().slice(0, 300);
   stop(); window.chrome.webview.postMessage('conduit-select:' + name + ': ' + text); };
 document.addEventListener('click', pick, true); document.addEventListener('keydown', cancel, true);
})()"#;
