use super::*;
use chrono::{Datelike, NaiveDate};
use gpui_kit::component::stepper::{Stepper, StepperItem};

const WEEKS: usize = 13;
const CELL: f32 = 20.;
const GAP: f32 = 4.;
const LABEL_WIDTH: f32 = 24.;

/// Pad the rolling activity window to calendar weeks without counting padding
/// as inactive days or shifting the weekday labels.
struct ActivityCalendar {
    start: NaiveDate,
    leading: usize,
    counts: Vec<u32>,
}

impl ActivityCalendar {
    fn new(today: NaiveDate, counts: Vec<u32>) -> Self {
        let first = today - chrono::Duration::days(counts.len().saturating_sub(1) as i64);
        let leading = first.weekday().num_days_from_monday() as usize;
        Self {
            start: first - chrono::Duration::days(leading as i64),
            leading,
            counts,
        }
    }

    fn columns(&self) -> usize {
        (self.leading + self.counts.len()).div_ceil(7)
    }

    fn width(&self) -> f32 {
        LABEL_WIDTH + GAP + self.columns() as f32 * (CELL + GAP) - GAP
    }

    fn day(&self, index: usize) -> Option<(NaiveDate, u32)> {
        let offset = index.checked_sub(self.leading)?;
        let count = *self.counts.get(offset)?;
        Some((self.start + chrono::Duration::days(index as i64), count))
    }
}

fn activity_color(level: usize) -> u32 {
    let base = palette().surface_hover;
    let accent = palette().focus;
    let amount = [0., 0.25, 0.45, 0.7, 1.][level];
    let channel = |shift: u32| {
        let a = (base >> shift & 0xff_u32) as f32;
        let b = (accent >> shift & 0xff_u32) as f32;
        (a + (b - a) * amount).round() as u32
    };
    channel(16) << 16 | channel(8) << 8 | channel(0)
}

fn caption(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(ui_text_size(12.))
        .line_height(ui_text_size(18.))
        .text_color(rgb(palette().muted))
        .child(text.into())
}

fn activity_chart(calendar: &ActivityCalendar, today: NaiveDate) -> AnyElement {
    let max = calendar.counts.iter().copied().max().unwrap_or(0);
    let columns = calendar.columns();
    let mut months = h_flex()
        .gap(px(GAP))
        .ml(px(LABEL_WIDTH + GAP))
        .h(ui_text_size(24.));
    let mut month_starts = Vec::new();
    for week in 0..columns {
        let day = (calendar.start + chrono::Duration::days((week * 7 + 6) as i64)).min(today);
        if month_starts
            .last()
            .is_none_or(|&(_, month)| month != day.month())
        {
            month_starts.push((week, day.month()));
        }
    }
    for week in 0..columns {
        let mut slot = div().relative().flex_1().min_w_0().h_full();
        if let Some(index) = month_starts.iter().position(|&(start, _)| start == week) {
            // A short first month must not collide with the next month's label.
            if month_starts
                .get(index + 1)
                .is_none_or(|&(next, _)| next - week >= 2)
            {
                slot = slot.child(
                    caption(conduit::i18n::format(
                        "sessions.activity_month",
                        &[("month", month_starts[index].1.to_string())],
                    ))
                    .absolute()
                    .w(ui_text_size(32.))
                    .when(week + 1 == columns, |label| label.right_0().text_right())
                    .when(week + 1 != columns, |label| label.left_0()),
                );
            }
        }
        months = months.child(slot);
    }
    let mut grid = h_flex().flex_1().min_w_0().items_start().gap(px(GAP));
    for week in 0..columns {
        let mut column = v_flex().flex_1().min_w_0().gap(px(GAP));
        for weekday in 0..7 {
            let index = week * 7 + weekday;
            let Some((day, count)) = calendar.day(index) else {
                column = column.child(div().w_full().aspect_ratio(1.).flex_shrink_0());
                continue;
            };
            let level = if count == 0 {
                0
            } else {
                (count as f32 / max as f32 * 4.).ceil() as usize
            };
            let color = activity_color(level);
            let tooltip: SharedString = conduit::i18n::format(
                "sessions.sessions",
                &[
                    ("arg0", day.format("%Y-%m-%d").to_string()),
                    ("arg1", count.to_string()),
                ],
            )
            .into();
            column = column.child(
                div()
                    .id(("heatmap-cell", index))
                    .w_full()
                    .aspect_ratio(1.)
                    .flex_shrink_0()
                    .rounded(px(4.))
                    .bg(rgb(color))
                    .border_1()
                    .border_color(rgb(if day == today {
                        palette().text
                    } else if count == 0 {
                        palette().border
                    } else {
                        color
                    }))
                    .hover(|cell| cell.border_color(rgb(palette().text)))
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(tooltip.clone())
                            .build(window, cx)
                    }),
            );
        }
        grid = grid.child(column);
    }

    let mut weekdays = v_flex().w(px(LABEL_WIDTH)).flex_shrink_0().gap(px(GAP));
    for day in 0..7 {
        let key = match day {
            0 => Some("sessions.mon"),
            2 => Some("sessions.wed"),
            4 => Some("sessions.fri"),
            _ => None,
        };
        weekdays = weekdays.child(
            h_flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .children(key.map(|key| caption(conduit::i18n::text_static(key)))),
        );
    }

    let legend = h_flex()
        .items_center()
        .gap(px(GAP))
        .child(caption(conduit::i18n::text_static(
            "sessions.activity_less",
        )))
        .children((0..=4).map(|level| {
            div()
                .size(px(8.))
                .rounded(px(2.))
                .bg(rgb(activity_color(level)))
        }))
        .child(caption(conduit::i18n::text_static(
            "sessions.activity_more",
        )));

    v_flex()
        .id("welcome-activity-chart")
        .debug_selector(|| "welcome-activity-chart".into())
        .w_full()
        .min_w_0()
        .gap_3()
        .child(
            v_flex().child(months).child(
                h_flex()
                    .items_stretch()
                    .gap(px(GAP))
                    .child(weekdays)
                    .child(grid),
            ),
        )
        .child(
            h_flex()
                .items_center()
                .flex_wrap()
                .gap_2()
                .justify_between()
                .child(caption(conduit::i18n::text_static(
                    "sessions.activity_today",
                )))
                .child(legend),
        )
        .into_any_element()
}

impl ConduitApp {
    pub(in crate::app) fn workspace_welcome(&self, cx: &mut Context<Self>) -> AnyElement {
        let (today, counts) = self.session_activity(WEEKS);
        let total: u32 = counts.iter().sum();
        let active_days = counts.iter().filter(|&&count| count > 0).count();
        let calendar = ActivityCalendar::new(today, counts);
        let mut activity = v_flex()
            .w_full()
            .pt_6()
            .gap_4()
            .border_t_1()
            .border_color(rgb(palette().border))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        caption(conduit::i18n::text_static("sessions.recent_activity"))
                            .text_size(ui_text_size(13.))
                            .font_medium()
                            .text_color(rgb(palette().text)),
                    )
                    .child(caption(conduit::i18n::format(
                        "sessions.activity_weeks",
                        &[("weeks", WEEKS.to_string())],
                    ))),
            );
        if total > 0 {
            activity = activity
                .child(
                    h_flex()
                        .items_baseline()
                        .gap_2()
                        .child(
                            div()
                                .text_size(ui_text_size(28.))
                                .line_height(ui_text_size(32.))
                                .font_semibold()
                                .text_color(rgb(palette().text))
                                .child(total.to_string()),
                        )
                        .child(
                            caption(conduit::i18n::format(
                                "sessions.activity_summary",
                                &[("days", active_days.to_string())],
                            ))
                            .text_size(ui_text_size(13.)),
                        ),
                )
                .child(activity_chart(&calendar, today));
        } else {
            activity = activity.child(caption(conduit::i18n::text_static(
                "sessions.activity_empty",
            )));
        }

        v_flex()
            .id("workspace-welcome")
            .debug_selector(|| "workspace-welcome".into())
            .flex_1()
            .flex_shrink_0()
            .w_full()
            .min_w_0()
            .items_center()
            .justify_center()
            .px_4()
            .py_12()
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .max_w(px(calendar.width()))
                    .gap_8()
                    .child(
                        v_flex()
                            .gap_5()
                            .child(
                                h_flex().items_center().gap_2().child(app_icon(20.)).child(
                                    caption("Conduit")
                                        .text_size(ui_text_size(13.))
                                        .font_medium(),
                                ),
                            )
                            .child(
                                v_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_size(ui_text_size(24.))
                                            .line_height(ui_text_size(32.))
                                            .font_semibold()
                                            .text_color(rgb(palette().text))
                                            .child(conduit::i18n::text_static(
                                                "sessions.connect_a_local_workspace",
                                            )),
                                    )
                                    .child(
                                        caption(conduit::i18n::text_static(
                                            if self.store.workspaces.is_empty() {
                                                "sessions.welcome_description"
                                            } else {
                                                "sessions.welcome_existing_workspaces"
                                            },
                                        ))
                                        .text_size(ui_text_size(14.))
                                        .line_height(ui_text_size(22.)),
                                    ),
                            )
                            .children(self.onboarding_steps(cx))
                            .when(self.onboarding_progress().is_none(), |this| {
                                this.child(
                                h_flex()
                                    .gap_3()
                                    .flex_wrap()
                                    .child(
                                        Button::new("welcome-add-workspace")
                                            .debug_selector(|| "welcome-add-workspace".into())
                                            .label(conduit::i18n::text_static(
                                                "sessions.add_workspace",
                                            ))
                                            .tooltip(conduit::i18n::text_static(
                                                "sessions.the_selected_directory_is_used_as_the",
                                            ))
                                            .icon(FullIconName::FolderOpen)
                                            .primary()
                                            .h(px(36.))
                                            .px_4()
                                            .disabled(!self.writable || self.closing)
                                            .on_click(cx.listener(Self::add_workspace)),
                                    )
                                    .child(
                                        Button::new("welcome-engine-settings")
                                            .label(conduit::i18n::text_static(
                                                "sessions.check_ai_engines",
                                            ))
                                            .ghost()
                                            .h(px(36.))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.open_engine_settings(window, cx)
                                            })),
                                    ),
                            )
                            }),
                    )
                    .child(activity),
            )
            .into_any_element()
    }
}

const ONBOARDING_STEPS: [&str; 3] = [
    "sessions.onboarding_install_assistant",
    "sessions.onboarding_add_service",
    "sessions.onboarding_add_workspace",
];

impl ConduitApp {
    fn onboarding_engine(&self) -> Option<Provider> {
        Provider::ALL.into_iter().find(|provider| {
            self.store.cli.enabled(*provider)
                && crate::cli::resolve(*provider, &self.store.cli).is_ok()
        })
    }

    /// First unfinished setup step; `None` once an assistant is installed, an
    /// API service exists and a workspace has been added.
    pub(in crate::app) fn onboarding_progress(&self) -> Option<usize> {
        [
            self.onboarding_engine().is_some(),
            !self.store.providers.is_empty(),
            !self.store.workspaces.is_empty(),
        ]
        .iter()
        .position(|done| !done)
    }

    fn onboarding_steps(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let step = self.onboarding_progress()?;
        let stepper = Stepper::new("welcome-onboarding")
            .selected_index(step)
            .items(
                ONBOARDING_STEPS
                    .iter()
                    .map(|key| StepperItem::new().child(conduit::i18n::text_static(key))),
            );
        let action = match step {
            0 => Button::new("welcome-onboarding-assistant")
                .label(conduit::i18n::text_static(
                    "sessions.onboarding_view_assistants",
                ))
                .icon(FullIconName::SquareTerminal)
                .on_click(cx.listener(|this, _, window, cx| this.open_engine_settings(window, cx))),
            1 => Button::new("welcome-onboarding-service")
                .label(conduit::i18n::text_static(
                    "sessions.onboarding_add_service",
                ))
                .icon(FullIconName::Plus)
                .on_click(cx.listener(|this, _, window, cx| {
                    if let Some(engine) = this.onboarding_engine() {
                        this.connection_settings.engine = engine;
                    }
                    this.open_provider_editor(None, window, cx)
                })),
            _ => Button::new("welcome-onboarding-workspace")
                .label(conduit::i18n::text_static("sessions.add_workspace"))
                .icon(FullIconName::FolderOpen)
                .on_click(cx.listener(Self::add_workspace)),
        };
        Some(
            v_flex()
                .debug_selector(|| "welcome-onboarding".into())
                .w_full()
                .gap_5()
                .child(stepper)
                .child(
                    h_flex().child(
                        action
                            .primary()
                            .h(px(36.))
                            .px_4()
                            .disabled(!self.writable || self.closing),
                    ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::ActivityCalendar;
    use chrono::{Datelike, NaiveDate};

    #[test]
    fn calendar_keeps_rolling_counts_on_their_actual_weekdays() {
        for today in [
            (2026, 12, 4),
            (2026, 12, 6),
            (2026, 12, 7),
            (2027, 1, 1),
            (2028, 2, 29),
        ] {
            let today = NaiveDate::from_ymd_opt(today.0, today.1, today.2).unwrap();
            let counts: Vec<_> = (1..=91).collect();
            let calendar = ActivityCalendar::new(today, counts.clone());
            let mut actual = Vec::new();
            for index in 0..calendar.columns() * 7 {
                if let Some((date, count)) = calendar.day(index) {
                    assert_eq!(
                        date.weekday().num_days_from_monday() as usize,
                        index % 7,
                        "{date}"
                    );
                    assert!(date <= today);
                    actual.push((date, count));
                }
            }
            assert_eq!(actual.len(), 91, "{today}");
            assert_eq!(actual[0].0, today - chrono::Duration::days(90));
            assert_eq!(actual.last(), Some(&(today, 91)));
            assert_eq!(
                actual.iter().map(|(_, count)| *count).collect::<Vec<_>>(),
                counts
            );
        }
    }
}
