//! Transcript rows, message actions, and turn statistics.

use super::*;
use std::borrow::Cow;

pub(super) fn image_attachment_hover_card<E>(
    id: impl Into<ElementId>,
    path: PathBuf,
    trigger: E,
) -> AnyElement
where
    E: IntoElement + 'static,
{
    if !crate::workspace_files::is_image(&path) {
        return trigger.into_any_element();
    }

    gpui_kit::component::hover_card::HoverCard::new(id)
        .trigger(trigger)
        .content(move |_, _, cx| cx.new(|cx| ImageAttachmentPreview::new(path.clone(), cx)))
        .into_any_element()
}

struct ImageAttachmentPreview {
    path: PathBuf,
    image: Option<Arc<RenderImage>>,
    loading: bool,
    _task: Task<()>,
}

impl ImageAttachmentPreview {
    fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut preview = Self {
            path: path.clone(),
            image: None,
            loading: true,
            _task: Task::ready(()),
        };
        preview._task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let (workspace, filename) = path
                        .parent()
                        .zip(path.file_name())
                        .ok_or_else(|| "invalid image path".to_owned())?;
                    let file =
                        crate::workspace_files::read_image(&crate::workspace_files::FileKey {
                            workspace: workspace.to_path_buf(),
                            relative: PathBuf::from(filename),
                        })?;
                    let mut pixels = image::imageops::thumbnail(&file.pixels, 640, 480);
                    for pixel in pixels.pixels_mut() {
                        // GPUI's RenderImage consumes BGRA pixel data.
                        pixel.0.swap(0, 2);
                    }
                    Ok::<_, String>(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.image = result.ok();
                this.loading = false;
                cx.notify();
            });
        });
        preview
    }
}

impl Render for ImageAttachmentPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mut card = v_flex().items_center().gap_2();
        if let Some(image) = self.image.clone() {
            card = card.child(img(image).max_w(px(420.)).max_h(px(320.)));
            card = card.child(
                div()
                    .max_w(px(420.))
                    .truncate()
                    .text_size(px(11.))
                    .text_color(rgb(palette().muted))
                    .child(crate::workspace_files::display_path(&self.path)),
            );
        } else if self.loading {
            card = card.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(palette().muted))
                    .child(conduit::i18n::text_static("catalog.loading")),
            );
        } else {
            card = card.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(palette().muted))
                    .child(conduit::i18n::text_static(
                        "workspace_files.invalid_or_unsupported_image",
                    )),
            );
        }
        card
    }
}

pub(super) fn activates_link(event: &ClickEvent) -> bool {
    match event {
        ClickEvent::Mouse(click) => {
            matches!(click.up.button, MouseButton::Left | MouseButton::Middle)
        }
        ClickEvent::Keyboard(_) => true,
        ClickEvent::Touch(click) => !click.long_press,
    }
}

fn reveal_message_action(button: Button, group: SharedString) -> Button {
    button
        .opacity(0.)
        .group_hover(group, |style| style.opacity(1.))
        .focus_visible(|style| style.opacity(1.))
}

// Live status and completed reply actions share one message-footer rhythm.
fn message_footer() -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .min_h(px(24.))
        .justify_start()
        .items_center()
        .gap(px(8.))
        .text_size(px(10.))
        .text_color(rgb(palette().faint))
}

mod edit_group;
#[cfg(all(test, feature = "ui-tests", conduit_shell_desktop))]
pub(in crate::app) mod profiling;
mod reference;
pub(super) mod rows;
mod turn_diff;
mod turn_evidence;
mod verification;
mod visibility;
pub(in crate::app) use reference::ReferenceChatView;
pub(in crate::app) use visibility::Visibility;

#[cfg(all(test, feature = "ui-tests"))]
mod reasoning_tests;

// Keep transcript rows, composer content, and prompt surfaces on one spacing scale.
pub(super) const CHAT_CONTENT_GUTTER: f32 = 24.;
pub(super) const CHAT_CONTENT_MAX_WIDTH: f32 = 840.;
pub(super) const CHAT_CARD_INSET_X: f32 = 12.;
pub(super) const CHAT_CARD_INSET_Y: f32 = 8.;
pub(super) const CHAT_BLOCK_GAP: f32 = 12.;

/// Presentation only. Both layouts use the same editor, runtime and transcript rows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum ChatLayout {
    Coding,
    Design,
}

impl ChatLayout {
    pub(in crate::app) fn gutter(self) -> f32 {
        match self {
            Self::Coding => CHAT_CONTENT_GUTTER,
            Self::Design => 12.,
        }
    }

    pub(in crate::app) fn block_gap(self) -> f32 {
        match self {
            Self::Coding => CHAT_BLOCK_GAP,
            Self::Design => 6.,
        }
    }
}

#[derive(Clone, Copy)]
pub(in crate::app) struct MessageRow {
    session_id: u64,
    index: usize,
    group: Option<rows::Group>,
    last: bool,
    layout: ChatLayout,
}

impl MessageRow {
    pub(in crate::app) fn at(
        session_id: u64,
        rows: &rows::Rows,
        row: usize,
        layout: ChatLayout,
    ) -> Self {
        let index = rows.message(row);
        Self {
            session_id,
            index,
            group: rows.group(index),
            last: row + 1 == rows.rows.len(),
            layout,
        }
    }
}

const ACTIVITY_ROW_HEIGHT: f32 = 28.;
const ACTIVITY_ROW_INSET: f32 = 0.;
const ACTIVITY_MARKER_SIZE: f32 = 14.;
const ACTIVITY_MARKER_SLOT_SIZE: f32 = 18.;
const ACTIVITY_LABEL_GAP: f32 = 8.;
const MESSAGE_CARD_BORDER: f32 = 1.;

fn activity_container(
    content: AnyElement,
    group: Option<(usize, usize)>,
    session_id: u64,
    index: usize,
) -> AnyElement {
    let wrapper = v_flex().relative().w_full().min_w_0().pb(px(2.));
    let wrapper = if let Some((start, end)) = group {
        let guide_width = 1.;
        let guide_left = ACTIVITY_ROW_INSET + (ACTIVITY_MARKER_SLOT_SIZE - guide_width) / 2.;
        let marker_top = (ACTIVITY_ROW_HEIGHT - ACTIVITY_MARKER_SIZE) / 2.;
        let marker_bottom = marker_top + ACTIVITY_MARKER_SIZE;
        // Each virtualized message has its own border. Bridge those borders
        // so adjacent guide segments meet without changing row spacing.
        let top_extension = if index > start {
            MESSAGE_CARD_BORDER
        } else {
            0.
        };
        let bottom_extension = if index + 1 < end {
            MESSAGE_CARD_BORDER
        } else {
            0.
        };
        let guide = || {
            div()
                .absolute()
                .left(px(guide_left))
                .w(px(guide_width))
                .bg(rgb(palette().border))
        };
        // Leave a gap for the status icon, including on translucent backgrounds.
        wrapper
            .child(
                guide()
                    .debug_selector(move || format!("activity-guide-top-{session_id}-{index}"))
                    .top(px(-top_extension))
                    .h(px(marker_top + top_extension)),
            )
            .child(
                guide()
                    .debug_selector(move || format!("activity-guide-bottom-{session_id}-{index}"))
                    .top(px(marker_bottom))
                    .bottom(px(-bottom_extension)),
            )
    } else {
        wrapper
    };
    wrapper.child(content).into_any_element()
}

/// A short provider heading belongs on the disclosure line. Keep its body on
/// one stable Markdown surface, rather than parsing/painting the title twice.
fn reasoning_parts(text: &str) -> (Option<&str>, &str) {
    let source = text.trim_start_matches(['\r', '\n']);
    let (line, remaining) = source.split_once('\n').unwrap_or((source, ""));
    if line.starts_with("    ") || line.starts_with('\t') {
        return (None, text);
    }
    let line = line.trim();
    let heading = line.strip_prefix("**").and_then(|title| {
        let title = if let Some(title) = title.strip_suffix("**") {
            title
        } else if remaining.is_empty() {
            title
        } else {
            return None;
        };
        (!title.trim().is_empty() && !title.contains("**") && title.chars().count() <= 160)
            .then_some(title.trim())
    });
    match heading {
        Some(title) => (Some(title), remaining.trim_start_matches(['\r', '\n'])),
        None => (None, text),
    }
}

pub(super) fn message_markdown(item: &ChatItem, provider: Provider) -> Cow<'_, str> {
    if item.kind == ItemKind::Reasoning {
        let body = reasoning_body(item, provider);
        if provider == Provider::Codex {
            reasoning_markdown(body)
        } else {
            Cow::Borrowed(body)
        }
    } else {
        Cow::Borrowed(&item.text)
    }
}

pub(super) fn should_render_message_item(item: &ChatItem, provider: Provider) -> bool {
    if is_empty_chat_placeholder(item) {
        return false;
    }
    if item.kind != ItemKind::Reasoning
        || provider != Provider::Codex
        || item.reasoning_summary == Some(false)
    {
        return true;
    }
    // Codex summaries (including legacy records without a source marker) can
    // consist entirely of headings. Wait for prose before allocating a row;
    // do not use length or the summary marker itself to discard readable text.
    let mut lines = item.text.lines().peekable();
    while let Some(line) = lines.next() {
        if line.trim().is_empty() {
            continue;
        }
        let pending = tool_running(item) && lines.peek().is_none() && !item.text.ends_with('\n');
        if pending && matches!(line, "*" | "**") {
            continue;
        }
        let (heading, _) = reasoning_parts(line);
        if heading.is_none() || (!line.trim_end().ends_with("**") && !pending) {
            return true;
        }
    }
    false
}

fn reasoning_body(item: &ChatItem, provider: Provider) -> &str {
    let (_, body) = reasoning_parts(&item.text);
    // A summary's sections are peer updates, not a title followed by details.
    // Keep every section in the disclosure; a single heading stays compact.
    if provider == Provider::Codex
        && item.reasoning_summary.unwrap_or(true)
        && !body.trim().is_empty()
    {
        &item.text
    } else {
        body
    }
}

fn reasoning_preview(text: &str) -> &str {
    text.lines()
        .rev()
        .map(str::trim)
        .filter(|line| !line.starts_with("<!--"))
        .map(|line| line.trim_matches(['*', '#', '`', ' ']))
        .find(|line| !line.is_empty())
        .unwrap_or_default()
}

/// Older Codex transcripts joined standalone summary headings with soft newlines.
/// Restore their paragraph boundaries for display, leaving stored text and normal
/// Markdown (including indented code and detailed summaries) unchanged.
fn reasoning_markdown(text: &str) -> Cow<'_, str> {
    let mut previous_heading = false;
    let mut adjacent_headings = false;
    for line in text.lines() {
        if line.trim().is_empty() {
            previous_heading = false;
            continue;
        }
        let Some(heading) = line
            .strip_prefix("**")
            .and_then(|line| line.strip_suffix("**"))
        else {
            return Cow::Borrowed(text);
        };
        if heading.trim().is_empty() || heading.contains("**") {
            return Cow::Borrowed(text);
        }
        adjacent_headings |= previous_heading;
        previous_heading = true;
    }
    if !adjacent_headings {
        return Cow::Borrowed(text);
    }
    Cow::Owned(
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"),
    )
}

/// Text segments separated by tools still belong to one user-facing reply.
/// Derive the bounds from user messages so imported histories work as well.
pub(super) fn assistant_reply_range(
    session: &SessionRecord,
    index: usize,
) -> std::ops::Range<usize> {
    let start = session.messages[..index]
        .iter()
        .rposition(|item| item.kind == ItemKind::User)
        .map_or(0, |position| position + 1);
    let end = session.messages[index..]
        .iter()
        .position(|item| item.kind == ItemKind::User)
        .map_or(session.messages.len(), |position| index + position);
    start..end
}

pub(super) fn assistant_reply_text(session: &SessionRecord, index: usize) -> String {
    session.messages[assistant_reply_range(session, index)]
        .iter()
        .filter(|item| item.kind == ItemKind::Assistant && !item.text.trim().is_empty())
        .map(|item| item.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Describe the provider's published source, including legacy Codex summaries.
fn reasoning_label_key(item: &ChatItem, codex: bool, running: bool) -> &'static str {
    if item.reasoning_summary.unwrap_or(codex) {
        "chat.reasoning_summary"
    } else if running {
        "chat.thinking"
    } else {
        "chat.reasoning"
    }
}

/// Keep short counters in seconds and longer turns readable as minutes/seconds.
pub(super) fn format_elapsed(elapsed: Duration, precise: bool) -> String {
    if elapsed > Duration::from_secs(60) {
        let seconds = elapsed.as_secs();
        conduit::i18n::format(
            "chat.m_s",
            &[
                ("arg0", format!("{}", seconds / 60)),
                ("arg1", format!("{:02}", seconds % 60)),
            ],
        )
    } else if precise {
        format!("{:.1} s", elapsed.as_secs_f64())
    } else {
        format!("{} s", elapsed.as_secs())
    }
}

/// Old histories have only message timestamps, which measure time to the last
/// visible reply rather than CLI completion. Keep that fallback visibly approximate.
pub(super) fn reply_elapsed_label(
    session: &SessionRecord,
    index: usize,
    live: bool,
) -> Option<String> {
    let range = assistant_reply_range(session, index);
    if let Some(elapsed) = session.messages[range.clone()]
        .iter()
        .filter(|item| item.kind == ItemKind::Assistant)
        .find_map(|item| item.elapsed_ms)
    {
        return Some(conduit::i18n::format(
            "chat.duration",
            &[(
                "arg0",
                format_elapsed(Duration::from_millis(elapsed), true).to_string(),
            )],
        ));
    }
    if live && range.end == session.messages.len() {
        return None;
    }
    let start = range
        .start
        .checked_sub(1)
        .and_then(|position| session.messages.get(position))?;
    let end = session.messages[range]
        .iter()
        .rev()
        .find(|item| item.kind == ItemKind::Assistant && !item.text.trim().is_empty())?;
    if start.created_at == 0 || end.created_at == 0 {
        return None;
    }
    let elapsed = end.created_at.checked_sub(start.created_at)?;
    Some(conduit::i18n::format(
        "chat.approx_duration",
        &[(
            "arg0",
            format_elapsed(Duration::from_secs(elapsed), false).to_string(),
        )],
    ))
}

impl ConduitApp {
    /// Shows the copied check mark on `id` for a short moment. Each call gets a
    /// fresh generation so a previous timer cannot hide newer feedback.
    pub(super) fn show_copied(
        &mut self,
        id: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.copied_action_seq = self.copied_action_seq.wrapping_add(1);
        let seq = self.copied_action_seq;
        self.copied_action = Some(id);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update_in(cx, |this, _window, cx| {
                if this.copied_action_seq == seq {
                    this.copied_action = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Live footer on the last visible row of the turn. Once the run ends,
    /// the final reply's hover actions and metadata take over the same space.
    pub(in crate::app) fn turn_activity_footer(&self, session_id: u64) -> Option<AnyElement> {
        let session = self.session(session_id)?;
        let run = self.session_control.runs.get(&session_id)?;
        let activity = run.activity_label();
        // Tool titles can contain entire multiline shell commands. Keep the
        // status compact while preserving the original text in the tooltip.
        let activity_preview = activity.split_whitespace().collect::<Vec<_>>().join(" ");
        let model = run
            .model
            .as_deref()
            .map(|model| {
                self.catalogs
                    .get(&session.provider)
                    .map_or_else(|| model.to_string(), |catalog| catalog.label(model))
            })
            .unwrap_or_else(|| conduit::i18n::text_static("chat.cli_default_model").into());
        let effort = if matches!(
            session.provider,
            Provider::OpenCode | Provider::Qoder | Provider::Gemini
        ) {
            run.acp_variant
                .clone()
                .unwrap_or_else(|| conduit::i18n::text_static("chat.default").into())
        } else {
            run.reasoning_effort.label().to_owned()
        };
        let effort = conduit::i18n::format("chat.reasoning_effort", &[("effort", effort)]);
        Some(
            message_footer()
                .id("engine-activity")
                .debug_selector(|| "engine-activity".into())
                .child(
                    h_flex()
                        .id("engine-activity-spinner")
                        .debug_selector(|| "engine-activity-spinner".into())
                        .size(px(ACTIVITY_MARKER_SLOT_SIZE))
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .child(Spinner::new().small().color(rgb(palette().loading).into())),
                )
                .child(
                    div()
                        .id("engine-activity-text")
                        .debug_selector(|| "engine-activity-text".into())
                        // Natural width keeps metadata next to the status. Long
                        // commands can shrink without moving it to the far edge.
                        .flex_shrink_1()
                        .min_w_0()
                        .max_w(px(320.))
                        .truncate()
                        .tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(activity.clone())
                                .build(window, cx)
                        })
                        .child(activity_preview),
                )
                .child(
                    div()
                        .debug_selector(|| "engine-elapsed".into())
                        .flex_shrink_0()
                        .child(format_elapsed(run.turn_started.elapsed(), false)),
                )
                .child(
                    div()
                        .id("engine-model")
                        .debug_selector(|| "engine-model".into())
                        .min_w_0()
                        .max_w(px(240.))
                        .flex_shrink_1()
                        .truncate()
                        .tooltip({
                            let model = model.clone();
                            move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(model.clone())
                                    .build(window, cx)
                            }
                        })
                        .child(model),
                )
                .child(
                    div()
                        .id("engine-reasoning-effort")
                        .debug_selector(|| "engine-reasoning-effort".into())
                        .min_w_0()
                        .flex_shrink_1()
                        .truncate()
                        .tooltip({
                            let effort = effort.clone();
                            move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(effort.clone())
                                    .build(window, cx)
                            }
                        })
                        .child(effort),
                )
                .into_any_element(),
        )
    }

    /// Step progress for the latest turn, docked above the composer's top-right
    /// corner. Clicking opens the steps; clicking outside closes the panel.
    pub(super) fn turn_stats_tags(
        &mut self,
        session_id: u64,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session = self.session(session_id)?;
        let saved_plan = session
            .task_list
            .as_ref()
            .and_then(|list| list.visible(session))
            .map(<[_]>::to_vec);
        let start = session
            .messages
            .iter()
            .rposition(|m| m.kind == ItemKind::User)
            .unwrap_or(0);
        let items: Vec<_> = session.messages[start..]
            .iter()
            .filter(|m| m.kind == ItemKind::Tool)
            .cloned()
            .collect();
        let user = session
            .messages
            .get(start)
            .filter(|m| m.kind == ItemKind::User)
            .map(|m| m.key.clone());
        let (stats, historical_plan) = self.tool_analysis.turn(session_id, &items, cx);
        let plan = saved_plan.unwrap_or(historical_plan);
        let checks = user
            .filter(|_| !stats.files.is_empty())
            .and_then(|user| self.turn_verification_menu(session_id, user, &items, cx));
        if plan.is_empty() {
            return checks;
        }
        let live = self.session_control.runs.contains_key(&session_id);
        let completed = plan
            .iter()
            .filter(|step| step.status == PlanStatus::Completed)
            .count();
        let total = plan.len();
        let mut tags = h_flex()
            .id("turn-stats")
            .test_support()
            .debug_selector(|| "turn-stats".into())
            .items_center()
            .gap(px(6.));
        if total > 0 {
            let done = completed == total;
            tags =
                tags.child(
                    stat_tag()
                        .child(
                            Icon::new(if done {
                                FullIconName::CircleCheck
                            } else {
                                FullIconName::CircleDashed
                            })
                            .size(px(11.))
                            .text_color(rgb(if done {
                                palette().diff_add_text
                            } else {
                                palette().faint
                            })),
                        )
                        .child(div().text_color(rgb(palette().muted)).child(
                            conduit::i18n::format(
                                "chat.step",
                                &[
                                    ("completed", format!("{}", completed)),
                                    ("total", format!("{}", total)),
                                ],
                            ),
                        )),
                );
        }
        let trigger = Button::new(SharedString::from(format!(
            "turn-stats-trigger-{session_id}"
        )))
        .ghost()
        .h(px(24.))
        .px(px(0.))
        .rounded(px(8.))
        .cursor_pointer()
        .accessibility_label(conduit::i18n::text_static("chat.view_steps"))
        .child(tags);
        let panel_plan = plan;
        let steps = Popover::new(SharedString::from(format!("turn-stats-{session_id}")))
            .anchor(Anchor::BottomRight)
            .offset(px(8.))
            .appearance(false)
            .trigger(trigger)
            .content(move |_, window, _| turn_stats_details(&panel_plan, live, window));
        Some(
            h_flex()
                .gap_1()
                .flex_wrap()
                .when_some(checks, |row, button| row.child(button))
                .child(steps)
                .into_any_element(),
        )
    }
}

fn stat_tag() -> Div {
    h_flex()
        .h(px(24.))
        .px(px(8.))
        .gap(px(5.))
        .items_center()
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(palette().border))
        .bg(rgb(palette().surface_strong))
        .text_size(px(11.))
        .line_height(px(15.))
}

/// Steps of the latest turn, shown in a popover above the composer.
fn turn_stats_details(plan: &[PlanStep], live: bool, window: &Window) -> AnyElement {
    let mut rows = v_flex()
        .id("turn-stats-details")
        .test_support()
        .debug_selector(|| "turn-stats-details".into())
        .w(px(
            (f32::from(window.viewport_size().width) - 32.).clamp(200., 380.)
        ))
        .max_h(px(
            (f32::from(window.viewport_size().height) - 100.).clamp(120., 320.)
        ))
        .overflow_y_scroll()
        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
        .p_3()
        .gap_1()
        .rounded(px(12.))
        .border_1()
        .border_color(rgb(palette().border))
        .bg(rgb(palette().surface))
        .shadow_sm();
    for (index, step) in plan.iter().enumerate() {
        let metadata = task_metadata(step, plan);
        let details = [
            step.label(),
            step.description.clone(),
            step.active_form.clone(),
            metadata.clone(),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
        let icon = match step.status {
            PlanStatus::Completed => Icon::new(IconName::CircleCheck)
                .size(px(13.))
                .text_color(rgb(palette().diff_add_text))
                .into_any_element(),
            PlanStatus::InProgress if live => Spinner::new()
                .small()
                .color(rgb(palette().muted).into())
                .into_any_element(),
            PlanStatus::InProgress => Icon::new(FullIconName::CircleDot)
                .size(px(13.))
                .text_color(rgb(palette().warning_text))
                .into_any_element(),
            PlanStatus::Pending => Icon::new(FullIconName::CircleDashed)
                .size(px(13.))
                .text_color(rgb(palette().faint))
                .into_any_element(),
        };
        rows = rows.child(
            h_flex()
                .id(SharedString::from(format!("task-row-{index}")))
                .test_support()
                .debug_selector(move || format!("task-row-{index}"))
                .role(gpui_kit::Role::Group)
                .aria_label(format!("{} {}", step.label(), metadata).trim().to_owned())
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(details.clone()).build(window, cx)
                })
                .w_full()
                .min_w_0()
                .items_start()
                .gap_2()
                .child(icon)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(px(12.))
                        .text_color(rgb(match step.status {
                            PlanStatus::Completed => palette().faint,
                            PlanStatus::InProgress => palette().text,
                            PlanStatus::Pending => palette().muted,
                        }))
                        .child(step.label())
                        .when(!metadata.is_empty(), |row| {
                            row.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette().muted))
                                    .child(metadata),
                            )
                        }),
                ),
        );
    }
    rows.into_any_element()
}

pub(in crate::app) fn task_metadata(step: &PlanStep, plan: &[PlanStep]) -> String {
    let mut details = Vec::new();
    if !step.owner.is_empty() {
        details.push(conduit::i18n::format(
            "tasks.owner",
            &[("owner", step.owner.clone())],
        ));
    }
    let blocked = step
        .blocked_by
        .iter()
        .filter(|id| {
            plan.iter()
                .find(|task| task.id == **id)
                .is_none_or(|task| task.status != PlanStatus::Completed)
        })
        .map(|id| format!("#{id}"))
        .collect::<Vec<_>>();
    if step.status != PlanStatus::Completed && !blocked.is_empty() {
        details.push(conduit::i18n::format(
            "tasks.blocked_by",
            &[("tasks", blocked.join(", "))],
        ));
    }
    details.join(" · ")
}

impl ConduitApp {
    pub(super) fn set_reasoning_collapsed(&mut self, collapsed: bool) {
        self.store.ui.collapse_reasoning = collapsed;
        self.chat_rows.invalidate();
        self.scroll.remeasure_items(0..self.scroll.item_count());
    }

    fn reasoning_running(&self, session_id: u64, item: &ChatItem) -> bool {
        tool_running(item)
            && self
                .session_control
                .runs
                .get(&session_id)
                .is_some_and(|run| !run.runtime.is_cancelled())
    }

    fn reasoning_expanded(&self, session_id: u64, item: &ChatItem) -> bool {
        self.reasoning_expansion
            .get(&(session_id, item.key.clone()))
            .copied()
            .unwrap_or_else(|| {
                self.reasoning_running(session_id, item) || !self.store.ui.collapse_reasoning
            })
    }

    pub(super) fn tool_group_header(
        &self,
        session_id: u64,
        start: usize,
        _end: usize,
        group_key: String,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group = self
            .session_message_group(session_id, start, cx)
            .unwrap_or_default();
        let count = group.count;
        let failures = group.failures;
        let running = group.running;
        let label = if running {
            format!(
                "{} · {}",
                conduit::i18n::text_static("events.running"),
                conduit::i18n::format("chat.tool_calls", &[("count", count.to_string())]),
            )
        } else if failures > 0 {
            conduit::i18n::format(
                "chat.tool_calls_failed",
                &[
                    ("count", format!("{}", count)),
                    ("failures", format!("{}", failures)),
                ],
            )
        } else {
            conduit::i18n::format("chat.tool_calls", &[("count", format!("{}", count))])
        };
        let toggle_key = group_key.clone();
        Button::new(SharedString::from(format!(
            "tool-group-{session_id}-{start}"
        )))
        .ghost()
        .debug_selector(move || format!("tool-group-header-{session_id}-{start}"))
        .w_full()
        .h(px(ACTIVITY_ROW_HEIGHT))
        .px(px(ACTIVITY_ROW_INSET))
        .rounded(px(6.))
        .cursor_pointer()
        .focus_ring(true)
        .accessibility_label(format!(
            "{}：{label}",
            if expanded {
                conduit::i18n::text_static("chat.collapse")
            } else {
                conduit::i18n::text_static("chat.expand")
            }
        ))
        .on_click(cx.listener(move |this, _, _, cx| {
            let generation = this
                .tool_group_motion_generation
                .entry((session_id, toggle_key.clone()))
                .or_insert((0, Instant::now()));
            generation.0 = generation.0.wrapping_add(1);
            generation.1 = Instant::now();
            this.tool_group_expansion
                .insert((session_id, toggle_key.clone()), !expanded);
            if this.selected_session == Some(session_id) {
                this.sync_chat_rows();
                this.remeasure_message(start);
            }
            cx.notify();
        }))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(ACTIVITY_LABEL_GAP))
                .child(
                    h_flex()
                        .size(px(ACTIVITY_MARKER_SLOT_SIZE))
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .rounded(px(5.))
                        .border_1()
                        .border_color(rgb(palette().border))
                        .child(
                            Icon::new(if expanded {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .small()
                            .text_color(rgb(palette().faint)),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_left()
                        .text_size(px(12.))
                        .text_color(rgb(palette().muted))
                        .truncate()
                        .child(label),
                ),
        )
        .into_any_element()
    }

    fn render_collapsed_tool_group(
        &self,
        row: MessageRow,
        start: usize,
        end: usize,
        group_key: String,
        footer: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let MessageRow {
            session_id, layout, ..
        } = row;
        let motion_generation = self
            .tool_group_motion_generation
            .get(&(session_id, group_key.clone()))
            .copied()
            .filter(|(_, started)| started.elapsed() < Duration::from_millis(140));
        let row = div()
            .w_full()
            .px(px(layout.gutter()))
            .pb(px(layout.block_gap()))
            .child(
                v_flex()
                    .id(SharedString::from(format!(
                        "tool-group-row-{session_id}-{start}"
                    )))
                    .w_full()
                    .min_w_0()
                    .when(!self.store.ui.full_width_content, |row| {
                        row.max_w(px(CHAT_CONTENT_MAX_WIDTH)).mx_auto()
                    })
                    .border(px(MESSAGE_CARD_BORDER))
                    .border_color(transparent_black())
                    .child(self.tool_group_header(session_id, start, end, group_key, false, cx))
                    .when_some(footer, |row, footer| row.child(div().pt_1().child(footer))),
            );
        if let Some((generation, _)) = motion_generation {
            row.with_animation(
                SharedString::from(format!(
                    "tool-group-collapse-{session_id}-{start}-{generation}"
                )),
                Animation::new(Duration::from_millis(140)),
                |row, progress| row.opacity(progress),
            )
            .into_any_element()
        } else {
            row.into_any_element()
        }
    }

    pub(in crate::app) fn reasoning_header(
        &self,
        session_id: u64,
        index: usize,
        item: &ChatItem,
        provider: Provider,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = (session_id, item.key.clone());
        let (heading, _) = reasoning_parts(&item.text);
        let expanded = self.reasoning_expanded(session_id, item);
        let run = self.session_control.runs.get(&session_id);
        let live_elapsed = run.and_then(|run| {
            run.message_index
                .reasoning_elapsed(&item.key, Instant::now())
        });
        let running = self.reasoning_running(session_id, item);
        let codex = provider == Provider::Codex;
        let summary = codex && item.reasoning_summary.unwrap_or(true);
        let has_body = !reasoning_body(item, provider).trim().is_empty();
        let preview = if summary {
            reasoning_preview(&item.text).to_owned()
        } else {
            heading
                .map(str::to_owned)
                .unwrap_or_else(|| first_line(&item.text))
                .trim_matches(['*', '#', '`', ' '])
                .to_owned()
        };
        // Older Codex records timed summary delivery, not the underlying phase.
        let elapsed = live_elapsed.or_else(|| {
            item.elapsed_ms
                .filter(|_| !codex || item.reasoning_summary.is_some())
                .map(Duration::from_millis)
        });
        let label = conduit::i18n::text_static(reasoning_label_key(item, codex, running));
        Button::new(SharedString::from(format!(
            "reasoning-toggle-{session_id}-{}",
            item.key
        )))
        .ghost()
        .debug_selector(move || format!("activity-{session_id}-{index}"))
        .w_full()
        .h(px(32.))
        .px(px(ACTIVITY_ROW_INSET))
        .focus_ring(has_body)
        .when(has_body, |button| button.cursor_pointer())
        .accessibility_label(if has_body {
            format!(
                "{}{}",
                conduit::i18n::text_static(if expanded {
                    "chat.collapse"
                } else {
                    "chat.expand"
                }),
                label,
            )
        } else {
            format!("{label}: {preview}")
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            if !has_body {
                return;
            }
            this.reasoning_expansion.insert(key.clone(), !expanded);
            this.remeasure_session_message(session_id, index, cx);
            cx.notify();
        }))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(px(ACTIVITY_LABEL_GAP))
                .child(
                    h_flex()
                        .size(px(ACTIVITY_MARKER_SLOT_SIZE))
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .child(
                            Icon::new(FullIconName::Lightbulb)
                                .size(px(15.))
                                .text_color(rgb(palette().highlight_text)),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(12.))
                        .text_color(rgb(palette().muted))
                        .child(label),
                )
                .when_some(elapsed, |row, elapsed| {
                    row.child(
                        div()
                            .debug_selector(move || {
                                format!("reasoning-elapsed-{session_id}-{index}")
                            })
                            .flex_shrink_0()
                            .text_size(px(11.))
                            .text_color(rgb(palette().muted))
                            .child(format_elapsed(elapsed, !running)),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_left()
                        .text_size(px(12.))
                        .text_color(rgb(palette().muted))
                        .when(
                            !expanded || !has_body || (!summary && heading.is_some()),
                            |row| row.child(preview),
                        ),
                )
                .when(running, |row| {
                    row.child(Spinner::new().small().color(rgb(palette().muted).into()))
                })
                .when(has_body, |row| {
                    row.child(
                        Icon::new(if expanded {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .small()
                        .text_color(rgb(palette().muted)),
                    )
                }),
        )
        .into_any_element()
    }

    pub(in crate::app) fn render_reasoning_item(
        &self,
        session_id: u64,
        index: usize,
        item: &ChatItem,
        provider: Provider,
        markdown: Option<&Entity<gpui_kit::base::text::TextViewState>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let expanded = self.reasoning_expanded(session_id, item);
        let has_body = !reasoning_body(item, provider).trim().is_empty();
        let typography = self.chat_typography();
        let mut content = v_flex()
            .debug_selector(move || format!("reasoning-quote-{session_id}-{index}"))
            .w_full()
            .min_w_0()
            .child(self.reasoning_header(session_id, index, item, provider, cx));
        if expanded && has_body {
            content = content.child(
                div()
                    .debug_selector(move || format!("reasoning-body-{session_id}-{index}"))
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .border_l_2()
                    .border_color(rgb(palette().border))
                    .rounded(px(6.))
                    .bg(rgb(palette().surface))
                    .px_3()
                    .pt_3()
                    .pb_3()
                    .text_color(rgb(palette().muted))
                    .child(
                        styled_markdown_view(
                            TextView::new(markdown.expect("expanded reasoning Markdown state")),
                            &typography,
                            &format!("reasoning-copy-{session_id}-{}", item.key),
                            true,
                            None,
                        )
                        .on_link_click({
                            let app = cx.entity().downgrade();
                            move |url, event, window, cx| {
                                if !activates_link(event) {
                                    return;
                                }
                                let _ = app.update(cx, |this, cx| {
                                    this.open_chat_link(session_id, url, window, cx);
                                });
                            }
                        }),
                    ),
            );
        }
        content.into_any_element()
    }

    /// One-line tool activity inside "执行工具" groups.
    pub(super) fn activity_row(
        &self,
        session_id: u64,
        index: usize,
        item: &ChatItem,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let detail_key = (session_id, item.key.clone());
        let expanded = self.expanded_tools.contains(&detail_key);
        let waiting = tool_waiting_for_approval(item);
        let running = !waiting && tool_running(item);
        let failed = !waiting && !running && tool_failed(item);
        let category = tool_category(item);
        let summary = tool_summary(item);
        let show_summary = !summary.is_empty();
        let toggle_key = detail_key.clone();
        Button::new(SharedString::from(format!(
            "activity-{session_id}-{}",
            item.key
        )))
        .ghost()
        .debug_selector(move || format!("activity-{session_id}-{index}"))
        .w_full()
        .h(px(ACTIVITY_ROW_HEIGHT))
        .px(px(ACTIVITY_ROW_INSET))
        .rounded(px(6.))
        .cursor_pointer()
        .accessibility_label(format!(
            "{}{}",
            if expanded {
                conduit::i18n::text_static("chat.collapse")
            } else {
                conduit::i18n::text_static("chat.expand")
            },
            category
        ))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.remeasure_session_message(session_id, index, cx);
            if !this.expanded_tools.remove(&toggle_key) {
                this.expanded_tools.insert(toggle_key.clone());
            }
            cx.notify();
        }))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(px(ACTIVITY_LABEL_GAP))
                .child(
                    h_flex()
                        .debug_selector(move || format!("activity-marker-{session_id}-{index}"))
                        .w(px(ACTIVITY_MARKER_SLOT_SIZE))
                        .h(px(ACTIVITY_MARKER_SIZE))
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .child(if running {
                            Spinner::new()
                                .with_size(px(ACTIVITY_MARKER_SIZE))
                                .color(rgb(palette().muted).into())
                                .into_any_element()
                        } else if failed {
                            Icon::new(IconName::CircleX)
                                .size(px(ACTIVITY_MARKER_SIZE))
                                .text_color(rgb(palette().danger_text))
                                .into_any_element()
                        } else if tool_succeeded(item) {
                            Icon::new(IconName::CircleCheck)
                                .size(px(ACTIVITY_MARKER_SIZE))
                                .text_color(rgb(palette().diff_add_text))
                                .into_any_element()
                        } else {
                            Icon::new(FullIconName::CircleDashed)
                                .size(px(ACTIVITY_MARKER_SIZE))
                                .text_color(rgb(palette().muted))
                                .into_any_element()
                        }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(12.))
                        .text_color(rgb(palette().text))
                        .debug_selector(move || format!("activity-category-{session_id}-{index}"))
                        .child(category),
                )
                .when_some(item.approval.as_ref(), |row, approval| {
                    row.child(
                        div()
                            .debug_selector(move || {
                                format!("activity-approval-{session_id}-{index}")
                            })
                            .flex_shrink_0()
                            .text_size(px(11.))
                            .text_color(rgb(palette().muted))
                            .child(approval.status.label().to_string()),
                    )
                })
                .when(running, |row| {
                    row.child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette().faint))
                                    .child(conduit::i18n::text_static("chat.elapsed")),
                            )
                            .child(
                                Icon::new(FullIconName::Clock3)
                                    .size(px(11.))
                                    .text_color(rgb(palette().faint)),
                            ),
                    )
                })
                .when(failed, |row| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.))
                            .text_color(rgb(palette().danger_text))
                            .child(conduit::i18n::text_static("chat.failed")),
                    )
                })
                .when(show_summary, |row| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.))
                            .text_color(rgb(palette().faint))
                            .child("·"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(rgb(palette().muted))
                            .child(summary),
                    )
                }),
        )
        .into_any_element()
    }

    pub(super) fn render_message(
        &mut self,
        row: usize,
        layout: ChatLayout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (
        AnyElement,
        Option<Entity<gpui_kit::base::text::TextViewState>>,
    ) {
        let started = Instant::now();
        let index = self.chat_rows.message(row);
        let (element, markdown) = self.selected_session.map_or_else(
            || (div().into_any_element(), None),
            |session| {
                self.render_session_message(
                    MessageRow::at(session, &self.chat_rows, row, layout),
                    window,
                    cx,
                )
            },
        );
        #[cfg(all(test, feature = "ui-tests", conduit_shell_desktop))]
        profiling::record("row_build", started.elapsed());
        if self.store.ui.performance_monitor {
            self.performance.update(cx, |monitor, _| {
                monitor.record_message_render(index, started.elapsed());
            });
        }
        (element, markdown)
    }

    pub(in crate::app) fn render_session_message(
        &mut self,
        row: MessageRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (
        AnyElement,
        Option<Entity<gpui_kit::base::text::TextViewState>>,
    ) {
        let MessageRow {
            session_id, index, ..
        } = row;
        // Keep the Markdown state in the row's namespace even when it is only
        // measured as overdraw. Scroll layout can then wait for the parser
        // instead of treating a long reply's empty first frame as its height.
        let markdown = self.session(session_id).and_then(|session| {
            let item = session.messages.get(index)?;
            (Visibility::from(&self.store.ui).includes(item, session.provider)
                && (item.kind == ItemKind::Assistant
                    || (item.kind == ItemKind::Reasoning
                        && self.reasoning_expanded(session.id, item)
                        && !reasoning_body(item, session.provider).trim().is_empty())))
            .then(|| {
                let text = message_markdown(item, session.provider);
                let state = window.use_keyed_state(
                    SharedString::from(format!("chat-markdown-{}-{}", session.id, item.key)),
                    cx,
                    |_, cx| {
                        gpui_kit::base::text::TextViewState::markdown(text.as_ref(), cx).motion(
                            gpui_kit::base::TextViewMotion::default()
                                .with_stream_fade(Duration::from_millis(180))
                                .with_stream_fade_stagger(Duration::from_millis(8)),
                        )
                    },
                );
                state.update(cx, |state, cx| state.set_text(text.as_ref(), cx));
                state
            })
        });
        // Use the display row, not the last raw message: empty placeholders and
        // collapsed tool groups must not hide or duplicate the live footer.
        let footer = row
            .last
            .then(|| self.turn_activity_footer(session_id))
            .flatten();
        let element = self.render_message_content(row, markdown.as_ref(), footer, cx);
        (element, markdown)
    }

    fn render_message_content(
        &mut self,
        row: MessageRow,
        markdown: Option<&Entity<gpui_kit::base::text::TextViewState>>,
        footer: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let MessageRow {
            session_id,
            index,
            group,
            layout,
            ..
        } = row;
        let Some(session) = self.session(session_id) else {
            return div().into_any_element();
        };
        let Some(item) = session.messages.get(index) else {
            return div().into_any_element();
        };
        if item.kind == ItemKind::Error && crate::failure::recovered(&session.messages, index) {
            return div()
                .debug_selector(move || format!("recovered-error-{index}"))
                .h(px(0.))
                .into_any_element();
        }
        if !Visibility::from(&self.store.ui).includes(item, session.provider) {
            return div()
                .debug_selector(move || format!("empty-message-{index}"))
                .h(px(0.))
                .into_any_element();
        }
        // Keep the shared item alive while tool rows update the app's render caches.
        let item = &item.clone();
        let remote = session_id >= REMOTE_MIRROR_BASE;
        let provider = session.provider;
        let edit_group = group.filter(|group| group.edits);
        let group = group.filter(|group| !group.edits);
        let tool_group = group.map(|group| (group.start, group.end));
        let tool_group_expanded = group.is_some_and(|group| group.expanded);
        if let Some((start, end)) = tool_group
            && !tool_group_expanded
        {
            if index != start {
                return div().h(px(0.)).into_any_element();
            }
            return self.render_collapsed_tool_group(
                row,
                start,
                end,
                session.messages[start].key.clone(),
                footer,
                cx,
            );
        }
        let group_key = group.map(|group| session.messages[group.start].key.clone());
        let typography = self.chat_typography();
        let timestamp = message_timestamp(item.created_at.max(session.created_at));
        let composer_binding = if remote {
            None
        } else {
            self.chat_composer_binding(session_id)
        };
        let regenerable = composer_binding.is_some()
            && item.kind == ItemKind::Assistant
            && self.writable
            && !self.closing
            && !self.session_control.runs.contains_key(&session_id)
            && session.messages[..index]
                .iter()
                .any(|message| message.kind == ItemKind::User)
            && !session.messages[index + 1..]
                .iter()
                .any(|message| matches!(message.kind, ItemKind::User | ItemKind::Assistant));
        let mut element = match item.kind {
            ItemKind::User => {
                let (message_text, references) = file_ref::split_prompt(&item.text);
                let workspace = self.store.workspaces.iter().find(|workspace| {
                    workspace
                        .sessions
                        .iter()
                        .any(|session| session.id == session_id)
                });
                let attachments = h_flex()
                    .id(("user-attachments", index))
                    .debug_selector(|| format!("user-attachments-{index}"))
                    .w_full()
                    .min_w_0()
                    .flex_row_reverse()
                    .flex_wrap()
                    .justify_start()
                    .gap_1()
                    .children(references.iter().enumerate().map(|(file_index, mention)| {
                        let path = Path::new(mention);
                        let link = mention.to_string();
                        let preview_path = if path.is_absolute() {
                            path.to_path_buf()
                        } else {
                            workspace
                                .map(|workspace| workspace.path.join(path))
                                .unwrap_or_else(|| path.to_path_buf())
                        };
                        let name = path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_string();
                        let full_path = if path.is_absolute() {
                            display_path(path)
                        } else {
                            workspace
                                .map(|workspace| display_path(&workspace.path.join(path)))
                                .unwrap_or_else(|| mention.to_string())
                        };
                        let chip = Button::new(SharedString::from(format!(
                            "user-file-{index}-{file_index}"
                        )))
                        .ghost()
                        .small()
                        .accessibility_label(full_path.clone())
                        .debug_selector(|| format!("user-file-{index}-{file_index}"))
                        .max_w(px(200.))
                        .h(px(24.))
                        .flex_shrink_0()
                        .min_w_0()
                        .items_center()
                        .gap_1()
                        .px_2()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(rgb(palette().border))
                        .bg(rgb(palette().surface_strong))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_chat_file(session_id, &link, window, cx);
                        }))
                        .tooltip(full_path)
                        .child(
                            Icon::new(file_ref::icon_for(path))
                                .small()
                                .text_color(rgb(palette().muted)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_shrink_1()
                                .truncate()
                                .text_size(px(11.))
                                .text_color(rgb(palette().muted))
                                .child(name),
                        );
                        // A remote path must never resolve to a same-named local image.
                        if remote {
                            return chip.disabled(true).into_any_element();
                        }
                        image_attachment_hover_card(
                            SharedString::from(format!("user-file-preview-{index}-{file_index}")),
                            preview_path,
                            chip,
                        )
                    }));
                let copy_id = SharedString::from(format!("user-copy-{}-{}", session_id, item.key));
                let copied = self.copied_action.as_ref() == Some(&copy_id);
                let copy_icon = if copied {
                    Icon::new(IconName::Check).text_color(rgb(palette().diff_add_text))
                } else {
                    Icon::new(IconName::Copy)
                };
                let message_group =
                    SharedString::from(format!("user-message-{}-{}", session_id, item.key));
                // Keep user prose literal and selectable; generated file references
                // render below it inside the same bubble without changing the prompt.
                let body = div()
                    .debug_selector(|| format!("user-body-{index}"))
                    // SelectableText does not subscribe this view to its selection
                    // state, so request a repaint as the pointer moves during drag.
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                        if event.pressed_button == Some(MouseButton::Left) {
                            this.timeline.update(cx, |_, cx| cx.notify());
                            cx.notify();
                        }
                    }))
                    // SelectableText registers drag selection but does not set the
                    // native text cursor like TextView's text renderer does.
                    .cursor_text()
                    .child(gpui_kit::base::SelectableText::new(
                        SharedString::from(format!("user-text-{}-{}", session_id, item.key)),
                        message_text.to_string(),
                    ));
                v_flex()
                    .w_full()
                    .debug_selector(|| format!("user-message-{index}"))
                    .items_end()
                    .gap_1()
                    .group(message_group.clone())
                    .child(
                        v_flex()
                            .id(("user-bubble", index))
                            .debug_selector(|| format!("user-bubble-{index}"))
                            .max_w(px(680.))
                            .min_w_0()
                            .gap_2()
                            .rounded(px(8.))
                            .px(px(CHAT_CARD_INSET_X))
                            .py(px(CHAT_CARD_INSET_Y))
                            // A restrained prompt surface distinguishes the user
                            // without turning each turn into a separate card.
                            .bg(rgb(palette().surface_hover))
                            .text_size(px(typography.body_size))
                            .line_height(relative(typography.line_height))
                            .when_some(typography.body_font.clone(), |bubble, family| {
                                bubble.font_family(family)
                            })
                            .text_color(rgb(palette().text))
                            .when(!message_text.is_empty(), |bubble| bubble.child(body))
                            .when(!references.is_empty(), |bubble| bubble.child(attachments)),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                h_flex().gap(px(2.)).child(
                                    message_action_button(
                                        copy_id.clone(),
                                        copy_icon,
                                        if copied {
                                            conduit::i18n::text_static("chat.copied")
                                        } else {
                                            conduit::i18n::text_static("chat.copy_message")
                                        },
                                    )
                                    .map(|button| {
                                        reveal_message_action(button, message_group.clone())
                                    })
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            let Some(text) = this
                                                .session(session_id)
                                                .and_then(|session| session.messages.get(index))
                                                .map(|item| item.text.clone())
                                            else {
                                                return;
                                            };
                                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                                            this.show_copied(copy_id.clone(), window, cx);
                                        },
                                    )),
                                ),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(palette().faint))
                                    .opacity(0.)
                                    .group_hover(message_group, |this| this.opacity(1.))
                                    .child(timestamp.clone()),
                            ),
                    )
                    .into_any_element()
            }
            ItemKind::Assistant => {
                let link_app = cx.entity().downgrade();
                let reply_range = assistant_reply_range(session, index);
                let reply_in_progress = reply_range.end == session.messages.len()
                    && (self.session_control.runs.contains_key(&session_id) || session.interrupted);
                let show_actions = !reply_in_progress
                    && !session.messages[index + 1..reply_range.end]
                        .iter()
                        .any(|item| {
                            item.kind == ItemKind::Assistant && !item.text.trim().is_empty()
                        });
                let catalog = self.catalogs.get(&provider);
                let model_id = item
                    .model
                    .as_deref()
                    .or(session.model.as_deref())
                    .or_else(|| catalog.and_then(|catalog| catalog.current.as_deref()));
                let model_label = model_id
                    .map(|id| {
                        catalog
                            .map(|catalog| catalog.label(id))
                            .unwrap_or_else(|| id.into())
                    })
                    .unwrap_or_else(|| conduit::i18n::text_static("chat.cli_default_model").into());
                let copy_id = SharedString::from(format!("reply-copy-{}-{}", session_id, item.key));
                let copied = self.copied_action.as_ref() == Some(&copy_id);
                let copy_icon = if copied {
                    Icon::new(IconName::Check).text_color(rgb(palette().diff_add_text))
                } else {
                    Icon::new(IconName::Copy)
                };
                let message_group =
                    SharedString::from(format!("reply-message-{}-{}", session_id, item.key));
                let mut controls = h_flex()
                    .debug_selector(move || format!("reply-controls-{index}"))
                    // Each 24px action adds 26px with the gap; copy is pulled 5px left.
                    .w(px(if remote {
                        45.
                    } else if regenerable {
                        97.
                    } else {
                        71.
                    }))
                    .flex_shrink_0()
                    .gap(px(2.))
                    .child(
                        message_action_button(
                            copy_id.clone(),
                            copy_icon,
                            if copied {
                                conduit::i18n::text_static("chat.copied")
                            } else {
                                conduit::i18n::text_static("chat.copy_message")
                            },
                        )
                        .map(|button| reveal_message_action(button, message_group.clone()))
                        .debug_selector(move || format!("reply-copy-button-{index}"))
                        // The 14px glyph sits centered in a 24px hit target.
                        // Align the glyph with prose while keeping that hit target.
                        .ml(px(-5.))
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                let Some(session) = this.session(session_id) else {
                                    return;
                                };
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    assistant_reply_text(session, index),
                                ));
                                this.show_copied(copy_id.clone(), window, cx);
                            },
                        )),
                    )
                    .child(
                        self.reply_card_button(session_id, index, &item.key, cx)
                            .map(|button| reveal_message_action(button, message_group.clone()))
                            .debug_selector(move || format!("reply-card-button-{index}")),
                    );
                if !remote {
                    let can_branch = crate::branching::point_for_reply(session, index).is_ok();
                    controls = controls.child(
                        message_action_button(
                            SharedString::from(format!("reply-branch-{session_id}-{index}")),
                            Icon::new(FullIconName::GitFork),
                            conduit::i18n::text_static(if can_branch {
                                "workflow.branch_here"
                            } else {
                                "workflow.handoff_here"
                            }),
                        )
                        .map(|button| reveal_message_action(button, message_group.clone()))
                        .debug_selector(move || format!("reply-branch-button-{index}"))
                        .disabled(
                            can_branch
                                && (!self.writable
                                    || self.closing
                                    || self.session_busy(session_id)
                                    || self.composer_save_pending()),
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                if can_branch {
                                    this.branch_from_message(session_id, index, window, cx);
                                } else {
                                    this.open_handoff_at(session_id, index, window, cx);
                                }
                            },
                        )),
                    );
                }
                if regenerable {
                    controls = controls.child(
                        message_action_button(
                            SharedString::from(format!(
                                "reply-regenerate-{}-{}",
                                session_id, item.key
                            )),
                            Icon::new(IconName::RefreshCw),
                            conduit::i18n::text_static("chat.regenerate"),
                        )
                        .map(|button| reveal_message_action(button, message_group.clone()))
                        .debug_selector(move || format!("reply-retry-button-{index}"))
                        .on_click(cx.listener({
                            let binding = composer_binding.clone();
                            move |this, _, window, cx| {
                                if let Some(binding) = &binding {
                                    this.with_composer(binding.clone(), cx, |this, cx| {
                                        this.regenerate(index, window, cx)
                                    });
                                }
                            }
                        })),
                    );
                }
                let model_meta = h_flex()
                    .debug_selector(move || format!("reply-model-{index}"))
                    .min_w_0()
                    .max_w(px(240.))
                    // Keep short model names at their natural width so the timestamp
                    // follows the label; long names can still shrink and truncate.
                    .flex_shrink_1()
                    .items_center()
                    .gap_1()
                    .opacity(0.)
                    .group_hover(message_group.clone(), |this| this.opacity(1.))
                    .child(model_mark(provider, model_id).text_color(rgb(palette().faint)))
                    .child(div().min_w_0().truncate().child(model_label));
                let timestamp_meta = div()
                    .debug_selector(move || format!("reply-timestamp-{index}"))
                    .flex_shrink_0()
                    .opacity(0.)
                    .group_hover(message_group.clone(), |this| this.opacity(1.))
                    .child(timestamp.clone());
                let actions = message_footer()
                    .debug_selector(move || format!("reply-actions-{index}"))
                    .child(controls)
                    .child(model_meta)
                    .child(timestamp_meta)
                    .when_some(
                        reply_elapsed_label(
                            session,
                            index,
                            self.session_control.runs.contains_key(&session_id),
                        ),
                        |row, label| {
                            row.child(
                                div()
                                    .debug_selector(move || format!("reply-elapsed-{index}"))
                                    .flex_shrink_0()
                                    .opacity(0.)
                                    .group_hover(message_group.clone(), |style| style.opacity(1.))
                                    .child(label),
                            )
                        },
                    );
                v_flex()
                    .debug_selector(move || format!("assistant-message-{index}"))
                    .w_full()
                    .gap_1()
                    .group(message_group)
                    .child(
                        styled_markdown_view(
                            TextView::new(markdown.expect("assistant Markdown state")),
                            &typography,
                            &format!("code-copy-{}-{}", session_id, item.key),
                            true,
                            None,
                        )
                        .on_link_click(move |url, event, window, cx| {
                            if !activates_link(event) {
                                return;
                            }
                            let _ = link_app.update(cx, |this, cx| {
                                this.open_chat_link(session_id, url, window, cx);
                            });
                        })
                        .map(|view| {
                            #[cfg(all(test, feature = "ui-tests", conduit_shell_desktop))]
                            {
                                if profiling::enabled() {
                                    return profiling::MeasuredMarkdown(view).into_any_element();
                                }
                                view.into_any_element()
                            }
                            #[cfg(not(all(test, feature = "ui-tests", conduit_shell_desktop)))]
                            {
                                view
                            }
                        }),
                    )
                    .when(show_actions, |message| message.child(actions))
                    .into_any_element()
            }
            ItemKind::Reasoning => {
                self.render_reasoning_item(session_id, index, item, session.provider, markdown, cx)
            }
            ItemKind::Tool if is_compact_tool(item) => {
                let detail_key = (session_id, item.key.clone());
                let expanded = self.expanded_tools.contains(&detail_key);
                let mut content = v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .child(self.activity_row(session_id, index, item, cx));
                if expanded {
                    let tool_scroll = self
                        .tool_scrolls
                        .entry((session_id, item.key.clone()))
                        .or_default()
                        .clone();
                    let panel = tool_detail_panel(
                        &detail_key,
                        item,
                        &tool_scroll,
                        &typography,
                        &mut self.tool_diffs,
                        &mut self.tool_analysis,
                        cx,
                    );
                    content = if tool_group.is_some() {
                        content.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .pl(px(ACTIVITY_ROW_INSET
                                    + ACTIVITY_MARKER_SLOT_SIZE
                                    + ACTIVITY_LABEL_GAP))
                                .child(panel),
                        )
                    } else {
                        content.child(panel)
                    };
                }
                activity_container(content.into_any_element(), tool_group, session_id, index)
            }
            ItemKind::Tool if edit_group.is_some() => {
                let group = edit_group.unwrap();
                let edits = session.messages[group.start..group.end].to_vec();
                edit_group::card(
                    session_id,
                    group,
                    &edits,
                    &typography,
                    (&mut self.tool_diffs, &mut self.tool_analysis),
                    cx,
                )
            }
            ItemKind::Tool => {
                let detail_key = (session_id, item.key.clone());
                let question_history = super::user_input::history(item).is_some();
                let default_expanded = question_history
                    && !self.store.ui.auto_collapse_question_history
                    && item.approval.as_ref().is_some_and(|approval| {
                        approval.status != crate::message_status::ApprovalStatus::Waiting
                    });
                let expanded = if question_history {
                    self.question_expansion
                        .get(&detail_key)
                        .copied()
                        .unwrap_or(default_expanded)
                } else {
                    self.expanded_tools.contains(&detail_key)
                };
                let tool_id = format!("tool-{}-{}", session_id, item.key);
                let edit = is_tool_edit(item);
                let edit_paths = if edit {
                    self.tool_analysis
                        .get(item, cx)
                        .map(|value| {
                            value
                                .files
                                .iter()
                                .map(|diff| diff.path.clone())
                                .chain(value.writes.iter().flat_map(|e| e.paths.iter().cloned()))
                                .take(8)
                                .collect()
                        })
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                let title = if edit {
                    conduit::i18n::text_static("chat.edit_file").to_string()
                } else {
                    first_line(&item.text)
                };
                let header = Button::new(SharedString::from(format!("{tool_id}-toggle")))
                    .ghost()
                    .w_full()
                    .h(px(36.))
                    .px_3()
                    .cursor_pointer()
                    .accessibility_label(conduit::i18n::format(
                        "chat.tool_call",
                        &[
                            (
                                "arg0",
                                (if expanded {
                                    conduit::i18n::text_static("chat.collapse")
                                } else {
                                    conduit::i18n::text_static("chat.expand")
                                })
                                .to_string(),
                            ),
                            ("arg1", item.text.to_string()),
                        ],
                    ))
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .when_some(item.approval.as_ref(), |header, approval| {
                                header.child(
                                    div()
                                        .flex_shrink_0()
                                        .px_2()
                                        .py_1()
                                        .rounded(px(5.))
                                        .bg(rgb(palette().surface_strong))
                                        .text_size(px(11.))
                                        .text_color(rgb(match approval.status {
                                            crate::message_status::ApprovalStatus::Allowed => {
                                                palette().diff_add_text
                                            }
                                            crate::message_status::ApprovalStatus::Denied => {
                                                palette().diff_remove_text
                                            }
                                            _ => palette().muted,
                                        }))
                                        .child(approval.status.label().to_string()),
                                )
                            })
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap_2()
                                    .when(!question_history, |row| {
                                        row.child(
                                            div()
                                                .min_w_0()
                                                .flex_1()
                                                .debug_selector(move || {
                                                    format!("tool-title-{session_id}-{index}")
                                                })
                                                .text_left()
                                                .text_size(px(13.))
                                                .truncate()
                                                .child(title),
                                        )
                                    })
                                    .children(edit_paths.iter().take(2).enumerate().map(
                                        |(file_index, path)| {
                                            edit_file_badge(
                                                format!(
                                                    "edit-preview-{session_id}-{index}-{file_index}"
                                                )
                                                .into(),
                                                session_id,
                                                path,
                                                cx.entity().downgrade(),
                                            )
                                        },
                                    ))
                                    .when(edit_paths.len() > 2, |row| {
                                        row.child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(px(10.))
                                                .text_color(rgb(palette().faint))
                                                .child(format!("+{}", edit_paths.len() - 2)),
                                        )
                                    }),
                            )
                            .when(!tool_waiting_for_approval(item), |header| {
                                header.child(
                                    div()
                                        .debug_selector(move || {
                                            format!("tool-status-{session_id}-{index}")
                                        })
                                        .flex_shrink_0()
                                        .text_size(px(11.))
                                        .text_color(rgb(palette().faint))
                                        .child(item.status.label().to_string()),
                                )
                            })
                            .when(question_history, |header| {
                                let dock_key = item.key.clone();
                                header
                                    .child(
                                        Button::new(SharedString::from(format!("{tool_id}-dock")))
                                            .ghost()
                                            .small()
                                            .compact()
                                            .icon(IconName::PanelRight)
                                            .tooltip(conduit::i18n::text_static(
                                                "tools.view_tool_details_on_the_right",
                                            ))
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.open_tool_details(
                                                    session_id, &dock_key, window, cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new(SharedString::from(format!("{tool_id}-copy")))
                                            .ghost()
                                            .small()
                                            .compact()
                                            .icon(IconName::Copy)
                                            .tooltip(conduit::i18n::text_static(
                                                "tools.copy_input_and_output",
                                            ))
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                if let Some(approval) = this
                                                    .session(session_id)
                                                    .and_then(|session| session.messages.get(index))
                                                    .and_then(super::user_input::history)
                                                {
                                                    cx.write_to_clipboard(
                                                        ClipboardItem::new_string(
                                                            super::user_input::history_text(
                                                                approval,
                                                            ),
                                                        ),
                                                    );
                                                }
                                            })),
                                    )
                            })
                            .child(
                                Icon::new(if expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .small()
                                .flex_shrink_0()
                                .text_color(rgb(palette().faint)),
                            ),
                    )
                    .on_click(cx.listener({
                        let detail_key = detail_key.clone();
                        move |this, _, _, cx| {
                            this.remeasure_session_message(session_id, index, cx);
                            if question_history {
                                this.question_expansion
                                    .insert(detail_key.clone(), !expanded);
                            } else if !this.expanded_tools.remove(&detail_key) {
                                this.expanded_tools.insert(detail_key.clone());
                            }
                            cx.notify();
                        }
                    }));
                let mut card = v_flex()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette().border))
                    .bg(rgb(palette().surface))
                    .child(header);
                if expanded {
                    let content = if let Some(approval) = super::user_input::history(item) {
                        super::user_input::history_content(&tool_id, approval)
                    } else {
                        let tool_scroll = self
                            .tool_scrolls
                            .entry(detail_key.clone())
                            .or_default()
                            .clone();
                        tool_detail_panel(
                            &detail_key,
                            item,
                            &tool_scroll,
                            &typography,
                            &mut self.tool_diffs,
                            &mut self.tool_analysis,
                            cx,
                        )
                    };
                    card = card.child(content);
                }
                card.into_any_element()
            }
            ItemKind::Notice if crate::failure::retry_activity(&item.text).is_none() => div()
                .text_size(px(11.))
                .text_color(rgb(palette().muted))
                .child(item.text.clone())
                .into_any_element(),
            ItemKind::Error | ItemKind::Notice => {
                use super::runtime::GeminiRetry;
                let raw_error = if item.detail.trim().is_empty() {
                    item.text.clone()
                } else {
                    item.detail.clone()
                };
                let repeats = failure_repeats(item);
                let active = self
                    .session_control
                    .runs
                    .get(&session_id)
                    .is_some_and(|run| item.key.starts_with(&format!("{}-", run.prefix)));
                let recovered = crate::failure::recovered(&session.messages, index);
                let gemini = GeminiRetry::for_error(session, index);
                let retry_activity = (active && !recovered)
                    .then(|| crate::failure::retry_activity(&raw_error))
                    .flatten();
                let title = if let Some(label) = &retry_activity {
                    label.as_str()
                } else if recovered {
                    conduit::i18n::text_static("chat.the_engine_encountered_a_problem_then_resumed")
                } else if active {
                    conduit::i18n::text_static("chat.the_engine_encountered_a_problem_the_task")
                } else if let Some(action) = gemini {
                    conduit::i18n::text_static(match action {
                        GeminiRetry::WorkspaceWrite => "gemini.untrusted_title",
                        GeminiRetry::NewSession => "gemini.first_failure_title",
                    })
                } else {
                    failure_title(&raw_error)
                }
                .to_string();
                let guidance = if retry_activity.is_some() {
                    conduit::i18n::text_static("failure.retry_in_progress_guidance")
                } else if recovered {
                    conduit::i18n::text_static("failure.recovered_guidance")
                } else if active {
                    conduit::i18n::text_static("chat.wait_for_the_current_task_to_finish")
                } else if let Some(action) = gemini {
                    conduit::i18n::text_static(match action {
                        GeminiRetry::WorkspaceWrite => "gemini.trust_guidance",
                        GeminiRetry::NewSession => "gemini.first_failure_guidance",
                    })
                } else {
                    failure_guidance(&raw_error)
                };
                let summary = if gemini.is_some() {
                    conduit::i18n::retained(&raw_error).to_owned()
                } else {
                    failure_summary(&raw_error)
                };
                let error_key = (session_id, item.key.clone());
                let expanded = self.expanded_errors.contains(&error_key);
                let copy_text = raw_error.clone();
                let copy_id = SharedString::from(format!("error-copy-{}-{}", session_id, item.key));
                let copied = self.copied_action.as_ref() == Some(&copy_id);
                let can_retry = composer_binding.is_some()
                    && self.writable
                    && !self.closing
                    && !self.session_busy(session_id)
                    && super::runtime::error_retry_prompt(session, index).is_some();
                let repair_images = can_retry
                    && !recovered
                    && session.provider == Provider::Codex
                    && session.native_id.is_some()
                    && !session.archived
                    && !session.is_subagent
                    && session_id < crate::app::REMOTE_MIRROR_BASE
                    && self.store.design.conversation_owner(session_id).is_none()
                    && crate::failure::image_limit(&raw_error).is_some();
                let recovery = gemini.filter(|action| {
                    can_retry
                        && !recovered
                        && session_id < crate::app::REMOTE_MIRROR_BASE
                        && self.store.design.conversation_owner(session_id).is_none()
                        && (*action != GeminiRetry::WorkspaceWrite
                            || session.permission == PermissionLevel::FullAccess)
                });
                let mut actions = h_flex().flex_shrink_0().items_center().gap(px(4.));
                actions = actions.child(
                    message_action_button(
                        copy_id.clone(),
                        Icon::new(if copied {
                            IconName::Check
                        } else {
                            IconName::Copy
                        }),
                        if copied {
                            conduit::i18n::text_static("chat.copied")
                        } else {
                            conduit::i18n::text_static("chat.copy_error_details")
                        },
                    )
                    .debug_selector(|| format!("cli-error-copy-{index}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                        this.show_copied(copy_id.clone(), window, cx);
                    })),
                );
                if can_retry {
                    actions = actions.child(
                        Button::new(SharedString::from(format!(
                            "error-retry-{}-{}",
                            session_id, item.key
                        )))
                        .ghost()
                        .small()
                        .compact()
                        .cursor_pointer()
                        .child(conduit::i18n::text_static("chat.retry"))
                        .on_click(cx.listener({
                            let binding = composer_binding.clone();
                            move |this, _, window, cx| {
                                if let Some(binding) = &binding {
                                    this.with_composer(binding.clone(), cx, |this, cx| {
                                        this.retry_error(index, window, cx)
                                    });
                                }
                            }
                        })),
                    );
                }
                v_flex()
                    .id(("cli-error", index))
                    .debug_selector(|| format!("cli-error-{index}"))
                    .w_full()
                    .gap_2()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette().border))
                    .bg(rgb(palette().surface))
                    .p_3()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Icon::new(if recovered {
                                    IconName::Check
                                } else if retry_activity.is_some() {
                                    IconName::RefreshCw
                                } else {
                                    IconName::TriangleAlert
                                })
                                .small()
                                .text_color(rgb(if recovered {
                                    palette().diff_add_text
                                } else if retry_activity.is_some() {
                                    palette().muted
                                } else {
                                    palette().error_text
                                })),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.))
                                    .font_semibold()
                                    .text_color(rgb(palette().text))
                                    .child(title),
                            )
                            .when(repeats > 1 && retry_activity.is_none(), |row| {
                                row.child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(rgb(palette().muted))
                                        .child(conduit::i18n::format(
                                            "chat.repeated_times",
                                            &[("repeats", format!("{}", repeats))],
                                        )),
                                )
                            })
                            .child(actions),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(relative(1.5))
                            .text_color(rgb(palette().muted))
                            .child(summary),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .line_height(relative(1.4))
                            .text_color(rgb(palette().faint))
                            .child(guidance),
                    )
                    .when(repair_images, |card| {
                        let key = item.key.clone();
                        card.child(
                            h_flex().child(
                                Button::new(SharedString::from(format!(
                                    "repair-images-{session_id}-{index}"
                                )))
                                .small()
                                .cursor_pointer()
                                .label(conduit::i18n::text_static("failure.image_repair"))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.repair_chat_images(session_id, index, &key, cx)
                                    },
                                )),
                            ),
                        )
                    })
                    .when_some(recovery, |card, action| {
                        let binding = composer_binding.clone();
                        card.child(
                            h_flex().child(
                                Button::new(SharedString::from(format!(
                                    "gemini-retry-{session_id}-{index}"
                                )))
                                .debug_selector(|| format!("gemini-retry-{index}"))
                                .small()
                                .cursor_pointer()
                                .label(action.label())
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        if let Some(binding) = &binding {
                                            this.with_composer(binding.clone(), cx, |this, cx| {
                                                if this.composer_session() == Some(session_id) {
                                                    this.retry_error_with(
                                                        index,
                                                        Some(action),
                                                        window,
                                                        cx,
                                                    );
                                                }
                                            });
                                        }
                                    },
                                )),
                            ),
                        )
                    })
                    .child(
                        h_flex().child(
                            Button::new(SharedString::from(format!(
                                "error-details-{session_id}-{}",
                                item.key
                            )))
                            .debug_selector(|| format!("cli-error-toggle-{index}"))
                            .ghost()
                            .small()
                            .compact()
                            .cursor_pointer()
                            .icon(if expanded {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .label(if expanded {
                                conduit::i18n::text_static("chat.hide_details")
                            } else {
                                conduit::i18n::text_static("chat.view_details")
                            })
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if !this.expanded_errors.insert(error_key.clone()) {
                                        this.expanded_errors.remove(&error_key);
                                    }
                                    this.remeasure_session_message(session_id, index, cx);
                                    cx.notify();
                                },
                            )),
                        ),
                    )
                    .when(expanded, |card| {
                        card.child(
                            div()
                                .id(("cli-error-details", index))
                                .debug_selector(|| format!("cli-error-details-{index}"))
                                .max_h(px(200.))
                                .overflow_y_scroll()
                                .rounded(px(6.))
                                .p_3()
                                .bg(rgb(palette().surface_strong))
                                .font_family(typography.code_font.clone())
                                .text_size(px(11.))
                                .line_height(relative(1.5))
                                .text_color(rgb(palette().muted))
                                .cursor_text()
                                .on_mouse_move(cx.listener(|_, event: &MouseMoveEvent, _, cx| {
                                    if event.pressed_button == Some(MouseButton::Left) {
                                        cx.notify();
                                    }
                                }))
                                .child(gpui_kit::base::SelectableText::new(
                                    SharedString::from(format!(
                                        "error-text-{session_id}-{}",
                                        item.key
                                    )),
                                    raw_error,
                                )),
                        )
                    })
                    .into_any_element()
            }
        };
        if let (Some((start, end)), Some(key)) = (tool_group, &group_key)
            && tool_group_expanded
            && index == start
        {
            let header = self.tool_group_header(session_id, start, end, key.clone(), true, cx);
            element = v_flex()
                .w_full()
                .gap_1()
                .child(header)
                .child(element)
                .into_any_element();
        }
        let highlighted = self
            .message_focus
            .as_ref()
            .is_some_and(|(id, key, _)| *id == session_id && key == &item.key);
        let compact_activity = is_compact_tool(item);
        // Follow the column spacing between blocks and keep rows dense inside
        // an expanded tool group. `activity_container` already contributes 2px.
        let row = div()
            .debug_selector(move || format!("message-row-{index}"))
            .w_full()
            .px(px(layout.gutter()))
            .when(compact_activity, |row| {
                row.pb(if tool_group.is_some_and(|(_, end)| index + 1 < end) {
                    px(0.)
                } else {
                    px(layout.block_gap() - 2.)
                })
            })
            .when(!compact_activity, |row| row.pb(px(layout.block_gap())))
            .child(
                v_flex()
                    .id(SharedString::from(format!(
                        "message-{}-{}",
                        session_id, item.key
                    )))
                    .w_full()
                    .min_w_0()
                    .when(!self.store.ui.full_width_content, |card| {
                        card.max_w(px(CHAT_CONTENT_MAX_WIDTH)).mx_auto()
                    })
                    .rounded(px(12.))
                    .border(px(MESSAGE_CARD_BORDER))
                    .border_color(if highlighted {
                        rgb(palette().focus).into()
                    } else {
                        transparent_black()
                    })
                    .when(highlighted, |row| row.bg(rgb(palette().surface_hover)))
                    .child(element)
                    .when_some(footer, |card, footer| {
                        card.child(div().pt_1().child(footer))
                    })
                    .map(|card| {
                        // Observe actual paint in both dev and release probes. This
                        // transparent wrapper has no production layout/state cost.
                        #[cfg(all(test, feature = "ui-tests", conduit_shell_desktop))]
                        {
                            use gpui_kit::TestSupportExt;
                            card.test_support()
                        }
                        #[cfg(not(all(test, feature = "ui-tests", conduit_shell_desktop)))]
                        {
                            card
                        }
                    }),
            );
        if let (Some(group), Some(group_key)) = (group, group_key)
            && let Some((generation, _)) = self
                .tool_group_motion_generation
                .get(&(session_id, group_key))
                .copied()
                .filter(|(_, started)| started.elapsed() < Duration::from_millis(160))
        {
            return row
                .with_animation(
                    SharedString::from(format!(
                        "tool-group-expand-{session_id}-{}-{}-{generation}",
                        group.start, item.key
                    )),
                    Animation::new(Duration::from_millis(160)),
                    |row, progress| row.opacity(progress),
                )
                .into_any_element();
        }
        row.into_any_element()
    }
}
