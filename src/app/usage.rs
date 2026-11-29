//! Known usage and advisory token budgets; no inferred monetary billing.
use super::*;
use crate::usage_ledger::{ApiRequestOutcome, Observation, Totals};
use chrono::{Datelike, Days, Months, NaiveDate};
use gpui_kit::component::progress::Progress;
mod cache;
mod dashboard;
#[cfg(all(test, feature = "ui-tests"))]
mod dashboard_tests;
mod insights;
mod render;
mod report;
mod table;
use report::{Report, service_name};

#[derive(Default)]
pub(super) struct UsageUi {
    pub(super) active: Option<u64>,
    pub(super) panels: HashMap<u64, Entity<UsagePanel>>,
    pub(super) roots: HashMap<u64, PathBuf>,
    next_id: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum UsagePeriod {
    #[default]
    Month,
    Year,
}

impl UsagePeriod {
    fn range(self, value: &str) -> Option<(NaiveDate, NaiveDate)> {
        let bytes = value.as_bytes();
        let valid = match self {
            Self::Month => {
                bytes.len() == 7
                    && bytes[4] == b'-'
                    && bytes[..4].iter().all(u8::is_ascii_digit)
                    && bytes[5..].iter().all(u8::is_ascii_digit)
            }
            Self::Year => bytes.len() == 4 && bytes.iter().all(u8::is_ascii_digit),
        };
        if !valid {
            return None;
        }
        let first = match self {
            Self::Month => NaiveDate::parse_from_str(&format!("{value}-01"), "%Y-%m-%d").ok()?,
            Self::Year => NaiveDate::from_ymd_opt(value.parse::<i32>().ok()?, 1, 1)?,
        };
        let end = match self {
            Self::Month => first
                .checked_add_months(Months::new(1))?
                .checked_sub_days(Days::new(1))?,
            Self::Year => NaiveDate::from_ymd_opt(value.parse::<i32>().ok()?, 12, 31)?,
        };
        Some((first, end))
    }
}

fn label(key: &'static str) -> &'static str {
    conduit::i18n::text_static(key)
}

impl ConduitApp {
    pub(super) fn turn_usage_observation(
        &self,
        id: u64,
        run: &ActiveRun,
        incomplete: bool,
    ) -> Option<Observation> {
        if matches!(run.intent, crate::commands::RequestIntent::Discover) {
            return None;
        }
        let session = self.session(id)?;
        let provider = session.provider;
        let workspace = self
            .store
            .workspaces
            .iter()
            .find(|w| w.sessions.iter().any(|s| s.id == id))
            .map(|w| w.path.clone())
            .unwrap_or_else(|| run.worktree.clone());
        let counts = run
            .usage
            .turn_usage(
                (provider == Provider::Codex).then_some(crate::domain::RequestUsage {
                    input: run.usage_input_baseline,
                    cached: run.usage_cached_baseline,
                    cache_write: run.usage_cache_write_baseline,
                    output: None,
                }),
            );
        Some(Observation {
            key: run.usage_key.clone(),
            session: id,
            workspace: workspace.clone(),
            provider,
            service: run.usage_service.clone(),
            service_name: service_name(provider, &run.usage_service, &self.store.providers),
            model: run.model.clone(),
            finished_at: unix_now(),
            input: counts.input,
            cached: counts.cached,
            cache_write: counts.cache_write,
            output: counts.output,
            elapsed_ms: run.turn_started.elapsed().as_millis().min(u64::MAX as u128) as u64,
            incomplete,
            api_first_response_ms: run.api_first_response_ms,
            api_request_outcome: None,
        })
    }

    pub(super) fn record_turn_usage(
        &mut self,
        id: u64,
        run: &ActiveRun,
        incomplete: bool,
        api_outcome: ApiRequestOutcome,
        cx: &mut Context<Self>,
    ) {
        let Some(mut observation) = self.turn_usage_observation(id, run, incomplete) else {
            return;
        };
        if matches!(run.intent, crate::commands::RequestIntent::Message)
            && run.api_request_started.is_some()
        {
            observation.api_request_outcome = Some(api_outcome);
        }
        let workspace = observation.workspace.clone();
        self.store.usage_ledger.record(observation);
        self.check_usage_budget(&workspace, cx);
    }

    fn check_usage_budget(&mut self, workspace: &Path, cx: &mut Context<Self>) {
        let month = Local::now().format("%Y-%m").to_string();
        if let Some((total, limit)) = self.store.usage_ledger.take_alert(workspace, &month) {
            self.notify_user(
                Notice::new(
                    NoticeSource::App,
                    NoticeLevel::Warning,
                    label(if total >= limit {
                        "usage.budget_reached"
                    } else {
                        "usage.budget_near"
                    }),
                    conduit::i18n::format(
                        "usage.budget_message",
                        &[
                            ("workspace", workspace.display().to_string()),
                            ("month", month.clone()),
                            ("total", total.to_string()),
                            ("limit", limit.to_string()),
                        ],
                    ),
                )
                .target(NoticeTarget::Workspace(workspace.to_path_buf()))
                .key(
                    format!("usage/{}/{month}", workspace.display()),
                    if total >= limit {
                        "budget"
                    } else {
                        "budget-near"
                    },
                )
                .presentation(NoticePresentation::Toast),
                cx,
            );
        }
    }

    pub(super) fn usage_button(
        &self,
        cx: &mut Context<Self>,
        popover: Option<WeakEntity<gpui_kit::component::popover::PopoverState>>,
    ) -> Button {
        Button::new("usage-ledger")
            .cursor_pointer()
            .small()
            .compact()
            .ghost()
            .icon(FullIconName::ChartColumn)
            .accessibility_label(label("usage.title"))
            .tooltip(label("usage.title"))
            .disabled(self.selected_workspace_path().is_none())
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(popover) = &popover {
                    let _ = popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                }
                this.open_usage(window, cx);
            }))
    }

    pub(super) fn open_usage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(workspace) = self.selected_workspace_path() else {
            return;
        };
        if let Some(id) = self
            .usage_ui
            .roots
            .iter()
            .find(|(_, root)| **root == workspace)
            .map(|(id, _)| *id)
        {
            self.select_document(files::DocumentTab::Usage(id), window, cx);
            return;
        }
        let budget = self
            .store
            .usage_ledger
            .budgets
            .iter()
            .find(|b| b.workspace == workspace)
            .map_or(0, |b| b.monthly_tokens);
        let host = cx.entity();
        let now = Local::now();
        let panel = cx.new(|cx| {
            let period_input = cx.new(|cx| {
                InputState::new(window, cx).default_value(now.format("%Y-%m").to_string())
            });
            let budget =
                cx.new(|cx| InputState::new(window, cx).default_value(format_budget(budget)));
            let subscriptions = vec![
                cx.subscribe(
                    &budget,
                    |this: &mut UsagePanel, _, event: &InputEvent, cx| {
                        if !matches!(event, InputEvent::Change) {
                            return;
                        }
                        this.error = None;
                        cx.notify();
                    },
                ),
                cx.observe(&host, |_, _, cx| cx.notify()),
                cx.subscribe(
                    &period_input,
                    |this: &mut UsagePanel, _, event: &InputEvent, cx| {
                        if !matches!(event, InputEvent::Change) {
                            return;
                        }
                        if this.period == UsagePeriod::Month
                            && let Some(month) = this
                                .period_input
                                .read(cx)
                                .value()
                                .get(5..7)
                                .and_then(|month| month.parse::<u32>().ok())
                                .filter(|month| (1..=12).contains(month))
                        {
                            this.month_in_year = month;
                        }
                        this.selected_service = None;
                        this.page = 0;
                        this.model_details.clear();
                        cx.notify();
                    },
                ),
            ];
            let owner = cx.entity().downgrade();
            let table = cx.new(|cx| {
                gpui_kit::component::table::TableState::new(
                    table::UsageTable::new(owner, host.downgrade()),
                    window,
                    cx,
                )
                .row_selectable(false)
                .col_selectable(false)
                .col_movable(false)
                .sortable(false)
            });
            UsagePanel {
                host: host.downgrade(),
                workspace: workspace.clone(),
                period_input,
                period: UsagePeriod::Month,
                month_in_year: now.month(),
                budget,
                error: None,
                selected_service: None,
                selected_engine: None,
                log_status: None,
                table_tab: dashboard::TableTab::Records,
                chart_open: true,
                concentration_by_service: false,
                page: 0,
                page_size: 20,
                table,
                cache: cache::Cache::default(),
                model_details: HashSet::new(),
                budget_open: false,
                details_open: false,
                _subscriptions: subscriptions,
            }
        });
        self.usage_ui.next_id += 1;
        let id = self.usage_ui.next_id;
        self.usage_ui.panels.insert(id, panel);
        self.usage_ui.roots.insert(id, workspace);
        self.open_tabs.push(files::DocumentTab::Usage(id));
        self.select_document(files::DocumentTab::Usage(id), window, cx);
    }
}

pub(super) struct UsagePanel {
    host: WeakEntity<ConduitApp>,
    pub(super) workspace: PathBuf,
    period_input: Entity<InputState>,
    period: UsagePeriod,
    month_in_year: u32,
    budget: Entity<InputState>,
    error: Option<String>,
    selected_service: Option<String>,
    selected_engine: Option<Provider>,
    log_status: Option<ApiRequestOutcome>,
    table_tab: dashboard::TableTab,
    chart_open: bool,
    concentration_by_service: bool,
    page: usize,
    page_size: usize,
    table: Entity<gpui_kit::component::table::TableState<table::UsageTable>>,
    cache: cache::Cache,
    model_details: HashSet<String>,
    budget_open: bool,
    details_open: bool,
    _subscriptions: Vec<Subscription>,
}
impl UsagePanel {
    pub(super) fn focus(&self, window: &mut Window, cx: &mut App) {
        self.period_input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    }
    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(host) = self.host.upgrade() else {
            return;
        };
        let Some(limit) = parse_budget(&self.budget.read(cx).value()) else {
            self.error = Some(label("usage.invalid_budget").into());
            cx.notify();
            return;
        };
        host.update(cx, |app, cx| {
            if !app.writable || app.closing {
                return;
            }
            app.store
                .usage_ledger
                .save_budget(self.workspace.clone(), limit);
            app.check_usage_budget(&self.workspace, cx);
            app.persist();
            cx.notify();
        });
        self.error = None;
        cx.notify();
    }

    fn set_period(&mut self, period: UsagePeriod, window: &mut Window, cx: &mut Context<Self>) {
        if self.period == period {
            return;
        }
        let current = self.period_input.read(cx).value().to_string();
        let year = current
            .get(..4)
            .filter(|year| year.chars().all(|c| c.is_ascii_digit()))
            .map(str::to_owned)
            .unwrap_or_else(|| Local::now().format("%Y").to_string());
        if self.period == UsagePeriod::Month {
            self.month_in_year = current
                .get(5..7)
                .and_then(|month| month.parse().ok())
                .filter(|month| (1..=12).contains(month))
                .unwrap_or(self.month_in_year);
        }
        let value = match period {
            UsagePeriod::Month => format!("{year}-{:02}", self.month_in_year),
            UsagePeriod::Year => year,
        };
        self.period = period;
        self.period_input
            .update(cx, |input, cx| input.set_value(value, window, cx));
        self.selected_service = None;
        self.page = 0;
        self.model_details.clear();
        cx.notify();
    }

    fn shift_period(&mut self, amount: i32, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.period_input.read(cx).value().to_string();
        let Some((first, _)) = self.period.range(&current) else {
            return;
        };
        let step = if self.period == UsagePeriod::Year {
            12
        } else {
            1
        };
        let months = Months::new(amount.unsigned_abs().saturating_mul(step));
        let date = if amount < 0 {
            first.checked_sub_months(months)
        } else {
            first.checked_add_months(months)
        };
        let Some(date) = date else { return };
        let value = match self.period {
            UsagePeriod::Month => {
                self.month_in_year = date.month();
                date.format("%Y-%m").to_string()
            }
            UsagePeriod::Year => date.format("%Y").to_string(),
        };
        self.period_input
            .update(cx, |input, cx| input.set_value(value, window, cx));
        self.selected_service = None;
        self.page = 0;
        self.model_details.clear();
        cx.notify();
    }

    fn set_budget(&mut self, value: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.budget.update(cx, |input, cx| {
            input.set_value(format_budget(value), window, cx)
        });
        self.error = None;
        cx.notify();
    }
}

fn format_tokens(value: u64) -> String {
    if value >= 1_000_000 {
        format!("{:.1}M", value as f64 / 1_000_000.)
    } else if value >= 1_000 {
        format!("{:.1}K", value as f64 / 1_000.)
    } else {
        value.to_string()
    }
}
fn format_budget(value: u64) -> String {
    if value == 0 {
        String::new()
    } else {
        format!("{:.6}", value as f64 / 1_000_000.)
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    }
}
fn parse_budget(value: &str) -> Option<u64> {
    let value = value.trim();
    if value.is_empty() {
        return Some(0);
    }
    let millions = value.parse::<f64>().ok()?;
    let tokens = millions * 1_000_000.;
    (millions.is_finite() && millions >= 0. && tokens <= u64::MAX as f64)
        .then(|| tokens.round() as u64)
}

fn card() -> Div {
    v_flex()
        .min_w_0()
        .gap_3()
        .p_4()
        .rounded_lg()
        .border_1()
        .border_color(rgb(palette().border))
        .bg(rgb(palette().surface))
}
fn caption(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(ui_text_size(11.))
        .text_color(rgb(palette().muted))
        .child(text.into())
}

pub(super) fn cache_hit_value(rate: Option<f64>) -> String {
    rate.map_or_else(|| "—".into(), |rate| format!("{rate:.1}%"))
}

pub(super) fn cache_hit_coverage(stats: crate::domain::CacheHitStats) -> String {
    let mut text = stats.coverage().map_or_else(
        || label("usage.cache_input_coverage_unknown").to_owned(),
        |rate| {
            conduit::i18n::format(
                "usage.cache_input_coverage",
                &[("coverage", cache_hit_value(Some(rate)))],
            )
        },
    );
    if stats.has_unknown_input {
        text.push_str(" · ");
        text.push_str(label("usage.cache_input_missing"));
    }
    text
}

fn composition(total: &Totals) -> Div {
    let denominator = if total.incomplete == 0 && total.ordinary_input.is_some() {
        total.tokens()
    } else {
        0
    };
    h_flex()
        .flex_wrap()
        .gap_2()
        .child(composition_metric(
            "usage.ordinary_input",
            total.ordinary_input,
            denominator,
        ))
        .child(composition_metric(
            "usage.cached",
            (total.cached_records > 0).then_some(total.cached),
            denominator,
        ))
        .child(composition_metric(
            "usage.cache_write",
            (total.cache_write_records > 0).then_some(total.cache_write),
            denominator,
        ))
        .child(composition_metric(
            "usage.output",
            (total.output_records > 0).then_some(total.output),
            denominator,
        ))
}
fn composition_metric(title: &'static str, value: Option<u64>, total: u64) -> Div {
    v_flex()
        .gap_1()
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(rgb(palette().border))
        .child(if title == "usage.ordinary_input" {
            render::heading(title, label("usage.ordinary_input_note"))
                .text_size(ui_text_size(11.))
                .text_color(rgb(palette().muted))
        } else {
            caption(label(title))
        })
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child(value.map_or_else(|| "—".into(), format_tokens)),
        )
        .child(caption(
            value.map_or_else(|| "—".into(), |value| share(value, total)),
        ))
}
fn share(value: u64, total: u64) -> String {
    if total == 0 {
        "—".into()
    } else {
        format!("{:.1}%", value as f64 * 100. / total as f64)
    }
}
fn service_title(service: &report::Service) -> String {
    service.name.clone().unwrap_or_else(|| {
        format!(
            "{} · {}",
            service.engine.label(),
            label(if service.cli {
                "usage.unattributed_cli"
            } else {
                "usage.unavailable_provider"
            })
        )
    })
}
#[cfg(test)]
mod cache_hit_tests {
    use super::{cache_hit_coverage, cache_hit_value};
    use crate::domain::CacheHitStats;

    #[test]
    fn cache_hit_labels_keep_precision_and_explain_partial_coverage() {
        let _locale = crate::test_support::chinese();
        assert_eq!(cache_hit_value(Some(99.6)), "99.6%");
        assert_eq!(cache_hit_value(Some(0.)), "0.0%");
        assert_eq!(cache_hit_value(None), "—");
        let mut stats = CacheHitStats::default();
        assert_eq!(cache_hit_coverage(stats), "输入覆盖率未知");
        stats.add(Some(100), Some(80), None);
        assert_eq!(cache_hit_coverage(stats), "覆盖 100.0% 已知输入");
        stats.add(None, None, None);
        assert_eq!(
            cache_hit_coverage(stats),
            "覆盖 100.0% 已知输入 · 另有输入量未知"
        );
        stats.add(Some(900), None, None);
        assert_eq!(
            cache_hit_coverage(stats),
            "覆盖 10.0% 已知输入 · 另有输入量未知"
        );
        let mut unknown = CacheHitStats::default();
        unknown.add(None, None, None);
        assert_eq!(
            cache_hit_coverage(unknown),
            "输入覆盖率未知 · 另有输入量未知"
        );
    }
}

#[cfg(test)]
mod budget_tests {
    use super::{format_budget, parse_budget};

    #[test]
    fn budget_input_uses_millions_and_round_trips_token_counts() {
        for tokens in [0, 1, 12_345, 1_000_000, 30_000_000, u64::MAX] {
            assert_eq!(parse_budget(&format_budget(tokens)), Some(tokens));
        }
        assert_eq!(parse_budget(""), Some(0));
        assert_eq!(parse_budget("0.5"), Some(500_000));
        assert_eq!(parse_budget("-1"), None);
        assert_eq!(parse_budget("NaN"), None);
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::{Observation, Provider, UsagePeriod, files, unix_now};
    use chrono::NaiveDate;
    use gpui_kit::{Modifiers, MouseButton, TestAppContext};

    #[gpui_kit::test]
    fn usage_tabs_reuse_workspace_preserve_inputs_and_close(cx: &mut TestAppContext) {
        let _locale = crate::test_support::chinese();
        let (host, cx, _) = super::super::queue::tests::fixture(cx, "usage-tabs");
        cx.update(|window, cx| {
            // Keep tab-state assertions independent of the settings exit animation.
            cx.set_reduce_motion(true);
            host.update(cx, |app, cx| {
                app.startup = None;
                app.open_usage(window, cx);
                let first = app.usage_ui.active.unwrap();
                let panel = app.usage_ui.panels[&first].clone();
                panel.update(cx, |panel, cx| {
                    panel
                        .period_input
                        .update(cx, |input, cx| input.set_value("2026-01", window, cx));
                    panel
                        .budget
                        .update(cx, |input, cx| input.set_value("0.012345", window, cx));
                });
                app.open_usage(window, cx);
                assert_eq!(app.usage_ui.panels.len(), 1);
                assert_eq!(
                    app.active_document(),
                    Some(files::DocumentTab::Usage(first))
                );
                app.select_document(files::DocumentTab::Chat(2), window, cx);
                assert!(app.usage_ui.active.is_none());
                app.open_usage(window, cx);
                let second = app.usage_ui.active.unwrap();
                assert_ne!(first, second);
                app.select_document(files::DocumentTab::Usage(first), window, cx);
                assert_eq!(app.selected_workspace, Some(0));
                assert_eq!(
                    panel.read(cx).period_input.read(cx).value().as_str(),
                    "2026-01"
                );
                assert_eq!(panel.read(cx).budget.read(cx).value().as_str(), "0.012345");
                app.select_document(files::DocumentTab::Settings, window, cx);
                assert!(app.settings_ui.open);
                assert_eq!(
                    app.active_document(),
                    Some(files::DocumentTab::Usage(first))
                );
                app.close_documents(&[files::DocumentTab::Settings], window, cx);
                assert!(!app.settings_ui.open);
                assert_eq!(
                    app.active_document(),
                    Some(files::DocumentTab::Usage(first))
                );
                app.close_documents(&[files::DocumentTab::Usage(first)], window, cx);
                assert!(!app.usage_ui.panels.contains_key(&first));
                assert_eq!(app.active_document(), Some(files::DocumentTab::Chat(1)));
                app.select_document(files::DocumentTab::Usage(second), window, cx);
                let root = app.usage_ui.roots[&second].clone();
                app.forget_workspace_files(&root);
                assert!(app.usage_ui.active.is_none());
                assert!(app.usage_ui.panels.is_empty());
            });
        });
    }

    #[test]
    fn usage_periods_resolve_calendar_boundaries() {
        assert_eq!(
            UsagePeriod::Month.range("2024-02"),
            Some((
                NaiveDate::from_ymd_opt(2024, 2, 1).unwrap(),
                NaiveDate::from_ymd_opt(2024, 2, 29).unwrap(),
            ))
        );
        assert_eq!(
            UsagePeriod::Year.range("2025"),
            Some((
                NaiveDate::from_ymd_opt(2025, 1, 1).unwrap(),
                NaiveDate::from_ymd_opt(2025, 12, 31).unwrap(),
            ))
        );
        assert!(UsagePeriod::Year.range("2025-01").is_none());
        assert!(UsagePeriod::Month.range("2025-1").is_none());
    }

    #[gpui_kit::test]
    fn changing_usage_month_clears_the_selected_service(cx: &mut TestAppContext) {
        let _locale = crate::test_support::chinese();
        let (host, cx, root) = super::super::queue::tests::fixture(cx, "usage-filter");
        cx.update(|window, cx| {
            host.update(cx, |app, cx| {
                app.startup = None;
                app.store.usage_ledger.record(Observation {
                    key: "usage-filter-turn".into(),
                    session: 1,
                    workspace: root.clone(),
                    provider: Provider::Claude,
                    service: "local".into(),
                    service_name: None,
                    model: None,
                    finished_at: unix_now(),
                    input: Some(1200),
                    cached: Some(800),
                    cache_write: None,
                    output: Some(400),
                    elapsed_ms: 1000,
                    incomplete: false,
                    api_first_response_ms: None,
                    api_request_outcome: None,
                });
                app.open_usage(window, cx);
            })
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let center = cx.debug_bounds("usage-group-provider").unwrap().center();
        cx.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(center, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let center = cx.debug_bounds("usage-provider-0").unwrap().center();
        cx.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(center, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        let panel = cx.update(|_, cx| {
            let app = host.read(cx);
            app.usage_ui.panels[&app.usage_ui.active.unwrap()].clone()
        });
        cx.update(|window, cx| {
            assert!(panel.read(cx).selected_service.is_some());
            panel.update(cx, |panel, cx| {
                panel.period_input.update(cx, |input, cx| {
                    input.set_value("2020-01", window, cx);
                    cx.emit(super::InputEvent::Change);
                })
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| assert!(panel.read(cx).selected_service.is_none()));
    }
}
