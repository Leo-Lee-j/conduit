//! Per-document image navigation, independent of text and pane scrolling.
use super::*;

const MIN_ZOOM: f32 = 0.1;
const MAX_ZOOM: f32 = 16.;
const ZOOM_STEP: f32 = 1.25;

pub(super) struct ImagePreview {
    image: Arc<RenderImage>,
    viewport: Bounds<Pixels>,
    zoom: f32,
    pan: Point<Pixels>,
    drag: Option<(Point<Pixels>, Point<Pixels>)>,
}

impl ImagePreview {
    pub(super) fn new(image: Arc<RenderImage>) -> Self {
        Self {
            image,
            viewport: Bounds::default(),
            zoom: 1.,
            pan: Point::default(),
            drag: None,
        }
    }

    pub(super) fn set_image(&mut self, image: Arc<RenderImage>, cx: &mut Context<Self>) {
        self.image = image;
        self.drag = None;
        cx.notify();
    }

    fn image_bounds(&self) -> Bounds<Pixels> {
        let image = self.image.size(0);
        let width = i32::from(image.width) as f32;
        let height = i32::from(image.height) as f32;
        let scale = (f32::from(self.viewport.size.width) / width)
            .min(f32::from(self.viewport.size.height) / height)
            * self.zoom;
        let size = size(px(width * scale), px(height * scale));
        Bounds::new(
            self.viewport.center() - point(size.width / 2., size.height / 2.) + self.pan,
            size,
        )
    }

    fn pan_to(&mut self, pan: Point<Pixels>) {
        let image = self.image_bounds().size;
        let limit = |image: Pixels, viewport: Pixels| {
            // Keep a recoverable part of the image visible, even when zoomed out.
            let visible = image.min(viewport).min(px(32.));
            ((image + viewport) / 2. - visible).max(px(0.))
        };
        let x = limit(image.width, self.viewport.size.width);
        let y = limit(image.height, self.viewport.size.height);
        self.pan = point(pan.x.clamp(-x, x), pan.y.clamp(-y, y));
    }

    fn zoom_at(&mut self, zoom: f32, anchor: Point<Pixels>) {
        let zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let ratio = zoom / self.zoom;
        let offset = anchor - self.viewport.center();
        let pan = offset - (offset - self.pan) * ratio;
        self.zoom = zoom;
        self.drag = None;
        self.pan_to(pan);
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            cx.notify();
        }
    }
}

impl Render for ImagePreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let image = self.image.clone();
        div()
            .id("file-image-preview")
            .debug_selector(|| "file-image-preview".into())
            .w_full()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(rgb(palette().canvas))
            .cursor(if self.drag.is_some() {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .tooltip(|window, cx| {
                Tooltip::new(conduit::i18n::text_static("files.image_navigation_hint"))
                    .build(window, cx)
            })
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _, cx| {
                if !event.modifiers.control {
                    return;
                }
                let delta = event.delta.pixel_delta(px(24.));
                let factor = ZOOM_STEP.powf((f32::from(delta.y) / 80.).clamp(-4., 4.));
                this.zoom_at(this.zoom * factor, event.position);
                cx.stop_propagation();
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.drag = Some((event.position, this.pan));
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button != Some(MouseButton::Right) {
                    this.end_drag(cx);
                    return;
                }
                if let Some((start, pan)) = this.drag {
                    this.pan_to(pan + event.position - start);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| this.end_drag(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| this.end_drag(cx)),
            )
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    this.zoom = 1.;
                    this.pan = Point::default();
                    this.drag = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(
                canvas(
                    move |bounds, _, cx| {
                        view.update(cx, |this, _| {
                            this.viewport = bounds;
                            this.pan_to(this.pan);
                            this.image_bounds()
                        })
                    },
                    move |bounds, image_bounds, window, _| {
                        let _ = window.paint_image(
                            bounds,
                            image_bounds,
                            Corners::default(),
                            image.clone(),
                            0,
                            false,
                        );
                    },
                )
                .size_full(),
            )
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests;
