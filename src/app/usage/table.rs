//! A bounded page of display values, rendered independently from the dashboard.
use super::{
    dashboard::{TableTab, count, first_response_value, status_label, token_value},
    *,
};
use gpui_kit::component::table::{Column, TableDelegate, TableState};
use std::ops::Range;

pub(super) struct Page {
    pub index: usize,
    pub count: usize,
    pub range: Range<usize>,
}

impl Page {
    pub fn new(index: usize, size: usize, total: usize) -> Self {
        let count = total.div_ceil(size).max(1);
        let index = index.min(count - 1);
        let start = index * size;
        Self {
            index,
            count,
            range: start..start.saturating_add(size).min(total),
        }
    }
}

#[derive(PartialEq)]
enum Action {
    Session {
        id: u64,
        available: bool,
        provider: Provider,
        outcome: Option<ApiRequestOutcome>,
    },
    Group {
        key: String,
        selected: bool,
        expanded: bool,
    },
}

#[derive(PartialEq)]
pub(super) struct Row {
    index: usize,
    cells: Vec<SharedString>,
    action: Action,
}

pub(super) struct UsageTable {
    owner: WeakEntity<UsagePanel>,
    host: WeakEntity<ConduitApp>,
    pub tab: TableTab,
    pub rows: Vec<Row>,
    pub page: usize,
    pub locale: conduit::i18n::Locale,
    pub viewport_width: Pixels,
}

impl UsageTable {
    pub fn new(owner: WeakEntity<UsagePanel>, host: WeakEntity<ConduitApp>) -> Self {
        Self {
            owner,
            host,
            tab: TableTab::Records,
            rows: Vec::new(),
            page: 0,
            locale: conduit::i18n::locale(),
            viewport_width: px(0.),
        }
    }

    fn columns(&self) -> &[(&'static str, Option<f32>, bool)] {
        match self.tab {
            TableTab::Records => &[
                ("usage.time", None, false),
                ("usage.engine", None, false),
                ("usage.provider", None, false),
                ("usage.model", None, false),
                ("usage.ordinary_input", Some(86.), true),
                ("usage.cache_short", Some(86.), true),
                ("usage.cache_write_short", Some(86.), true),
                ("usage.output_short", Some(74.), true),
                ("usage.first_response", Some(100.), true),
                ("usage.elapsed", Some(80.), true),
                ("usage.status", None, false),
                ("usage.open_session", Some(48.), false),
            ],
            TableTab::Providers | TableTab::Models => &[
                ("usage.model", None, false),
                ("usage.turns_short", Some(78.), true),
                ("usage.total_tokens", Some(102.), true),
                ("usage.ordinary_input", Some(95.), true),
                ("usage.cache_short", Some(95.), true),
                ("usage.cache_write_short", Some(95.), true),
                ("usage.output_short", Some(85.), true),
                ("usage.usage_share", Some(85.), true),
                ("usage.filter", Some(96.), false),
            ],
        }
    }

    fn auto_width(&self, col: usize, key: &'static str) -> f32 {
        fn text_width(value: &str) -> f32 {
            value
                .chars()
                .map(|character| {
                    if character.is_ascii() {
                        if character.is_ascii_uppercase() {
                            7.5
                        } else {
                            6.5
                        }
                    } else {
                        12.
                    }
                })
                .sum::<f32>()
                + 28.
        }

        let key = if self.tab == TableTab::Providers && col == 0 {
            "usage.provider"
        } else {
            key
        };
        let header = text_width(label(key));
        self.rows
            .iter()
            .filter_map(|row| row.cells.get(col))
            .map(|value| text_width(value.as_ref()))
            .fold(header, f32::max)
            .clamp(64., 180.)
    }

    fn column_width(&self, col: usize) -> f32 {
        let columns = self.columns();
        let (key, width, _) = columns[col];
        let width = width.unwrap_or_else(|| self.auto_width(col, key));
        if !matches!(key, "usage.provider" | "usage.model") {
            return width;
        }

        // Give spare space to names while retaining readable widths and
        // horizontal scrolling when the viewport is narrower than the table.
        let natural_width: f32 = columns
            .iter()
            .enumerate()
            .map(|(col, (key, width, _))| width.unwrap_or_else(|| self.auto_width(col, key)))
            .sum();
        let flexible_columns = columns
            .iter()
            .filter(|(key, _, _)| matches!(*key, "usage.provider" | "usage.model"))
            .count();
        width + (f32::from(self.viewport_width) - natural_width).max(0.) / flexible_columns as f32
    }
}

impl TableDelegate for UsageTable {
    fn render_last_empty_col(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        h_flex().h_full().flex_grow_1()
    }

    fn columns_count(&self, _: &App) -> usize {
        self.columns().len()
    }
    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col: usize, _: &App) -> Column {
        let (mut key, _, numeric) = self.columns()[col];
        if self.tab == TableTab::Providers && col == 0 {
            key = "usage.provider";
        }
        Column::new(
            key,
            if col + 1 == self.columns().len() {
                ""
            } else {
                label(key)
            },
        )
        .width(px(self.column_width(col)))
        .min_width(px(48.))
        .movable(false)
        .when(numeric, |column| column.text_right())
    }

    fn render_th(
        &mut self,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div()
            .id(("usage-header", col))
            .w_full()
            .truncate()
            .child(self.column(col, cx).name)
            .when(self.columns()[col].0 == "usage.ordinary_input", |cell| {
                cell.tooltip(|window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(label("usage.ordinary_input_note"))
                        .build(window, cx)
                })
            })
            .when(self.columns()[col].0 == "usage.first_response", |cell| {
                cell.tooltip(|window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(label("usage.first_response_note"))
                        .build(window, cx)
                })
            })
            .when(self.columns()[col].0 == "usage.cache_write_short", |cell| {
                cell.tooltip(|window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(label("usage.cache_write_note"))
                        .build(window, cx)
                })
            })
    }

    fn render_tr(
        &mut self,
        row: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> gpui_kit::Stateful<Div> {
        let index = self.rows[row].index;
        div()
            .id(("usage-row", index))
            .debug_selector(move || format!("usage-table-row-{index}"))
            .text_size(ui_text_size(12.))
    }

    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let column_key = self.columns()[col].0;
        let columns_count = self.columns().len();
        let row = &self.rows[row];
        let index = row.index;
        let value = row.cells[col].clone();
        match &row.action {
            Action::Session { provider, .. } if col == 1 => {
                return h_flex()
                    .gap_1()
                    .items_center()
                    .child(provider_icon(*provider))
                    .child(value)
                    .into_any_element();
            }
            Action::Session { id, available, .. } if column_key == "usage.open_session" => {
                let host = self.host.clone();
                let id = *id;
                return Button::new(("usage-record-open", index))
                    .debug_selector(move || format!("usage-record-open-{index}"))
                    .small()
                    .compact()
                    .ghost()
                    .icon(FullIconName::ArrowUpRight)
                    .accessibility_label(label("usage.open_session"))
                    .tooltip(label("usage.open_session"))
                    .disabled(!available)
                    .on_click(move |_, window, cx| {
                        let _ = host.update(cx, |app, cx| {
                            app.select_document(files::DocumentTab::Chat(id), window, cx)
                        });
                    })
                    .into_any_element();
            }
            Action::Group {
                key,
                selected,
                expanded,
            } if column_key == "usage.filter" => {
                let owner = self.owner.clone();
                let key = key.clone();
                let selected = *selected;
                let providers = self.tab == TableTab::Providers;
                return Button::new(("usage-group-action", index))
                    .debug_selector(move || format!("usage-provider-{index}"))
                    .small()
                    .compact()
                    .ghost()
                    .label(label(if providers {
                        if selected {
                            "usage.clear_filter"
                        } else {
                            "usage.filter"
                        }
                    } else if *expanded {
                        "usage.collapse_short"
                    } else {
                        "usage.expand_short"
                    }))
                    .on_click(move |_, _, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            if providers {
                                this.table_tab = TableTab::Models;
                                this.select_service(
                                    if selected { None } else { Some(key.clone()) },
                                    cx,
                                );
                            } else {
                                if !this.model_details.remove(&key) {
                                    this.model_details.insert(key.clone());
                                }
                                cx.notify();
                            }
                        });
                    })
                    .into_any_element();
            }
            _ => {}
        }
        let mut cell = div()
            .id(("usage-cell", index * columns_count + col))
            .w_full()
            .truncate()
            .child(value.clone());
        if let Action::Session { outcome, .. } = row.action {
            if column_key == "usage.status" {
                cell = cell.text_color(rgb(match outcome {
                    Some(ApiRequestOutcome::Failed) => palette().danger_text,
                    Some(ApiRequestOutcome::Cancelled) => palette().warning_text,
                    _ => palette().muted,
                }));
            }
            if column_key == "usage.first_response" {
                return cell
                    .debug_selector(move || format!("usage-record-first-response-{index}"))
                    .tooltip(|window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(label(
                            "usage.first_response_note",
                        ))
                        .build(window, cx)
                    })
                    .into_any_element();
            }
        }
        cell.tooltip(move |window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(value.clone()).build(window, cx)
        })
        .into_any_element()
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_2()
            .child(caption(label("usage.no_matching_records")))
            .child(caption(label("usage.try_filters")))
    }
}

impl UsagePanel {
    pub(super) fn table_rows(
        &self,
        snapshot: &cache::Snapshot,
        app: &ConduitApp,
        range: Range<usize>,
    ) -> Vec<Row> {
        let report = snapshot.report();
        range
            .map(|index| {
                if self.table_tab == TableTab::Records {
                    let record = &app.store.usage_ledger.observations[snapshot.records[index]];
                    let time = chrono::DateTime::from_timestamp(
                        i64::try_from(record.finished_at).unwrap_or(i64::MAX),
                        0,
                    )
                    .map(|date| {
                        date.with_timezone(&Local)
                            .format("%m-%d %H:%M:%S")
                            .to_string()
                    })
                    .unwrap_or_else(|| "—".into());
                    let key = report::service_key(record.provider, &record.service);
                    let service = report
                        .services
                        .iter()
                        .find(|service| service.key == key)
                        .map(service_title)
                        .unwrap_or_else(|| label("usage.unavailable_provider").into());
                    let ordinary_input = crate::domain::ordinary_input_tokens(
                        record.input,
                        record.cached,
                        record.cache_write,
                    );
                    Row {
                        index,
                        cells: vec![
                            time,
                            record.provider.label().into(),
                            service,
                            record.model.clone().unwrap_or_else(|| "—".into()),
                            token_value(ordinary_input),
                            token_value(record.cached),
                            token_value(record.cache_write),
                            token_value(record.output),
                            first_response_value(record.api_first_response_ms),
                            format!("{:.1}s", record.elapsed_ms as f64 / 1000.),
                            record
                                .api_request_outcome
                                .map(|status| status_label(Some(status)))
                                .unwrap_or("—")
                                .into(),
                            String::new(),
                        ]
                        .into_iter()
                        .map(Into::into)
                        .collect(),
                        action: Action::Session {
                            id: record.session,
                            available: app
                                .session(record.session)
                                .is_some_and(|session| !session.archived),
                            provider: record.provider,
                            outcome: record.api_request_outcome,
                        },
                    }
                } else {
                    let (key, name, totals, scope) = if self.table_tab == TableTab::Providers {
                        let service = &report.services[index];
                        (
                            service.key.clone(),
                            service_title(service),
                            &service.totals,
                            report.services.iter().fold(0u64, |sum, service| {
                                sum.saturating_add(service.totals.tokens())
                            }),
                        )
                    } else {
                        let (model, totals) = &report.models[index];
                        (
                            format!("model:{}", model.as_deref().unwrap_or("")),
                            model
                                .clone()
                                .unwrap_or_else(|| label("usage.unknown_model").into()),
                            totals,
                            report.filtered.tokens(),
                        )
                    };
                    Row {
                        index,
                        cells: vec![
                            name,
                            count(totals.turns),
                            format_tokens(totals.tokens()),
                            token_value(totals.ordinary_input),
                            token_value((totals.cached_records > 0).then_some(totals.cached)),
                            token_value(
                                (totals.cache_write_records > 0).then_some(totals.cache_write),
                            ),
                            token_value((totals.output_records > 0).then_some(totals.output)),
                            share(totals.tokens(), scope),
                            String::new(),
                        ]
                        .into_iter()
                        .map(Into::into)
                        .collect(),
                        action: Action::Group {
                            selected: self.selected_service.as_ref() == Some(&key),
                            expanded: self.model_details.contains(&key),
                            key,
                        },
                    }
                }
            })
            .collect()
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::{Observation, Provider, Row, TableTab, unix_now};
    use gpui_kit::TestAppContext;

    #[gpui_kit::test]
    fn usage_tables_show_disjoint_categories_and_unknown_group_input(cx: &mut TestAppContext) {
        let _locale = crate::test_support::chinese();
        let (host, cx, root) = super::super::super::queue::tests::fixture(cx, "usage-categories");
        cx.update(|window, cx| {
            host.update(cx, |app, cx| {
                app.startup = None;
                for (index, written) in [Some(200), None].into_iter().enumerate() {
                    app.store.usage_ledger.record(Observation {
                        key: format!("categories-{index}"),
                        session: 1,
                        workspace: root.clone(),
                        provider: Provider::Claude,
                        service: "cli".into(),
                        service_name: None,
                        model: Some(format!("model-{index}")),
                        finished_at: unix_now() - index as u64,
                        input: Some(800),
                        cached: Some(500),
                        cache_write: written,
                        output: Some(50),
                        elapsed_ms: 1_000,
                        incomplete: false,
                        api_first_response_ms: None,
                        api_request_outcome: None,
                    });
                }
                app.open_usage(window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            let app = host.read(cx);
            let panel = app.usage_ui.panels[&app.usage_ui.active.unwrap()].clone();
            panel.update(cx, |panel, cx| {
                let app = host.read(cx);
                let snapshot = panel.cache.snapshot().clone();
                let rows = panel.table_rows(&snapshot, app, 0..2);
                let categories = |row: &Row, start| {
                    row.cells[start..start + 4]
                        .iter()
                        .map(|cell| cell.to_string())
                        .collect::<Vec<_>>()
                };
                assert_eq!(categories(&rows[0], 4), ["100", "500", "200", "50"]);
                assert_eq!(categories(&rows[1], 4), ["—", "500", "—", "50"]);
                let table = panel.table.read(cx).delegate();
                assert_eq!(table.columns()[4].0, "usage.ordinary_input");
                assert_eq!(table.columns()[7].0, "usage.output_short");
                panel.table_tab = TableTab::Providers;
                let rows = panel.table_rows(&snapshot, app, 0..1);
                assert_eq!(categories(&rows[0], 3), ["—", "1.0K", "200", "100"]);
                assert_eq!(rows[0].cells[2].as_ref(), "1.7K");
                panel.table_tab = TableTab::Models;
                let rows = panel.table_rows(&snapshot, app, 0..2);
                let known = rows
                    .iter()
                    .find(|row| row.cells[0].as_ref() == "model-0")
                    .unwrap();
                assert_eq!(categories(known, 3), ["100", "500", "200", "50"]);
            });
        });
    }
}
