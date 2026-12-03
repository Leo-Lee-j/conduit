//! A native WebView paints above GPUI popovers. Keep its last frame in GPUI
//! until the popover closes, without destroying/reloading the WebView.
use super::*;
use base64::Engine as _;
use gpui_kit::{App, AppContext as _, Corners, Entity, RenderImage};
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Overlay {
    active: bool,
    generation: u64,
    attempted: bool,
    image: Option<Arc<RenderImage>>,
    image_owner: Option<Entity<ImageOwner>>,
    pub(super) painted: bool,
}

struct ImageOwner(Arc<RenderImage>);

impl Overlay {
    fn set_active(&mut self, active: bool) {
        if self.active == active {
            return;
        }
        self.active = active;
        self.generation = self.generation.wrapping_add(1);
        self.attempted = false;
        self.painted = false;
        self.image = None;
        self.image_owner = None;
    }

    fn accepts(&self, generation: u64) -> bool {
        self.active && self.generation == generation
    }
}

impl Preview {
    pub fn paint(
        &self,
        bounds: Bounds<Pixels>,
        visible: bool,
        overlay: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.0.borrow_mut().overlay.set_active(visible && overlay);
        self.capture_overlay();
        let image = self.0.borrow().overlay.image.clone();
        if let Some(image) = image {
            if self.0.borrow().overlay.image_owner.is_none() {
                let image = image.clone();
                self.0.borrow_mut().overlay.image_owner = Some(cx.new(|cx| {
                    cx.on_release(|owner: &mut ImageOwner, cx| {
                        let image = owner.0.clone();
                        cx.defer(move |cx| {
                            cx.drop_image(image, None);
                        });
                    })
                    .detach();
                    ImageOwner(image)
                }));
            }
            // Hide only AFTER this replacement frame has entered the GPUI scene.
            // While capture is pending (or fails), retain the live native view.
            if window
                .paint_image(bounds, bounds, Corners::default(), image, 0, false)
                .is_ok()
            {
                self.0.borrow_mut().overlay.painted = true;
            }
        }
        self.layout(bounds, window.scale_factor(), visible);
    }

    fn capture_overlay(&self) {
        let (controller, generation) = {
            let mut state = self.0.borrow_mut();
            if state.closed || !state.overlay.active || state.overlay.attempted {
                return;
            }
            let Some(controller) = state.controller.clone() else {
                return;
            };
            state.overlay.attempted = true;
            (controller, state.overlay.generation)
        };
        let weak = Rc::downgrade(&self.0);
        let callback =
            CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, json| {
                let Some(state) = weak.upgrade() else {
                    return Ok(());
                };
                if result.is_err()
                    || state.borrow().closed
                    || !state.borrow().overlay.accepts(generation)
                {
                    return Ok(());
                }
                // Decode on STA callback thread. Consider moving to background if profiling
                // shows blocking, but would need message passing back to main thread.
                if let Some(image) = decode_frame(&json) {
                    let mut state = state.borrow_mut();
                    state.overlay.image = Some(image);
                    state.changed = true;
                }
                Ok(())
            }));
        unsafe {
            if let Ok(view) = controller.CoreWebView2() {
                let _ = view.CallDevToolsProtocolMethod(
                    &HSTRING::from("Page.captureScreenshot"),
                    &HSTRING::from(r#"{"format":"png","captureBeyondViewport":false}"#),
                    &callback,
                );
            }
        }
    }
}

fn decode_frame(json: &str) -> Option<Arc<RenderImage>> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let encoded = value.get("data")?.as_str()?;
    if encoded.len() > 32 * 1024 * 1024 {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()?;
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let mut pixels = reader.decode().ok()?.to_rgba8();
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn design_overlay_rejects_late_capture_after_dismiss_and_reopen() {
        let mut overlay = Overlay::default();
        overlay.set_active(true);
        let first = overlay.generation;
        assert!(overlay.accepts(first));
        assert!(!overlay.painted);
        overlay.set_active(false);
        assert!(!overlay.accepts(first));
        overlay.set_active(true);
        assert!(!overlay.accepts(first));
        assert!(!overlay.painted);
    }

    #[test]
    fn design_overlay_decodes_real_png_and_rejects_invalid_capture() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(3, 2, image::Rgba([20, 40, 80, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let json = serde_json::json!({"data": base64::engine::general_purpose::STANDARD.encode(png.into_inner())});
        let image = decode_frame(&json.to_string()).unwrap();
        assert_eq!(image.size(0).width.0, 3);
        assert_eq!(image.size(0).height.0, 2);
        assert!(decode_frame(r#"{"data":"invalid"}"#).is_none());
        assert!(decode_frame("{}").is_none());
    }
}
