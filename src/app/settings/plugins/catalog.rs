use super::*;
use crate::app::plugin_ui::management::CatalogFilter;

impl ConduitApp {
    pub(in crate::app::settings) fn settings_plugins_content(
        &self,
        view: Entity<Self>,
    ) -> SettingsContent {
        if let Some(group @ (0 | 1)) = self.settings_ui.group {
            let body = management_body("settings-plugin-preferences").child(if group == 0 {
                self.settings_run_configs(view)
            } else {
                self.settings_encourager_content(view)
            });
            return SettingsContent::new(body);
        }
        let discover = self.plugins.packages.catalog.discover;
        let installed_view = view.clone();
        let discovery_view = view.clone();
        let tabs = super::super::management::management_mode_tabs("plugin-mode-tabs", discover)
            .child(
                Tab::new()
                    .debug_selector(|| "plugins-installed-tab".into())
                    .label(text("installed_tab"))
                    .on_click(move |_, _, cx| {
                        installed_view.update(cx, |app, cx| {
                            app.plugins.packages.catalog.discover = false;
                            cx.notify();
                        });
                    }),
            )
            .child(
                Tab::new()
                    .debug_selector(|| "plugins-discover-tab".into())
                    .label(text("discover_tab"))
                    .on_click(move |_, window, cx| {
                        discovery_view.update(cx, |app, cx| app.show_plugin_discovery(window, cx));
                    }),
            );
        let toolbar = h_flex()
            .px(settings_content_inset())
            .py_2()
            .w_full()
            .flex_wrap()
            .gap_2()
            .child(tabs)
            .child(caption(text("application_scope")));
        SettingsContent::new(if discover {
            self.settings_plugin_catalog(view)
        } else {
            self.settings_installed_plugins_content(view)
        })
        .with_toolbar(toolbar)
    }
    fn settings_plugin_catalog(&self, view: Entity<Self>) -> AnyElement {
        let state = &self.plugins.packages.catalog;
        let search_view = view.clone();
        let refresh_view = view.clone();
        let mut filters = h_flex().flex_wrap().gap_2();
        for (filter, key) in [
            (CatalogFilter::All, "all_plugins"),
            (CatalogFilter::Official, "official"),
            (CatalogFilter::Community, "community"),
        ] {
            let filter_view = view.clone();
            filters = filters.child(
                resource_button(SharedString::from(format!("plugins-filter-{key}")))
                    .label(text(key))
                    .small()
                    .ghost()
                    .selected(state.filter == filter)
                    .on_click(move |_, _, cx| {
                        filter_view.update(cx, |app, cx| {
                            app.plugins.packages.catalog.filter = filter;
                            cx.notify();
                        });
                    }),
            );
        }
        let mut list = management_body("plugin-catalog-list")
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .gap_2()
                    .when_some(state.input.as_ref(), |row, input| {
                        row.child(
                            div().flex_1().min_w(px(160.)).max_w(px(480.)).child(
                                settings_input(input)
                                    .aria_label(conduit::i18n::text_static(
                                        "settings.plugins.catalog_search",
                                    ))
                                    .prefix(FullIconName::Search)
                                    .cleanable(true),
                            ),
                        )
                    })
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                resource_button("plugin-catalog-search")
                                    .debug_selector(|| "plugin-catalog-search".into())
                                    .label(text("search"))
                                    .disabled(state.loading || self.closing)
                                    .on_click(move |_, _, cx| {
                                        search_view.update(cx, |app, cx| {
                                            app.query_plugin_catalog(false, cx)
                                        })
                                    }),
                            )
                            .child(
                                resource_button("plugin-catalog-refresh")
                                    .label(text("refresh"))
                                    .ghost()
                                    .disabled(state.loading || self.closing)
                                    .on_click(move |_, _, cx| {
                                        refresh_view.update(cx, |app, cx| {
                                            app.query_plugin_catalog(false, cx)
                                        })
                                    }),
                            ),
                    ),
            )
            .child(filters)
            .when(state.loading, |list| {
                list.child(caption(text("catalog_loading")))
            })
            .when(state.cached, |list| {
                list.child(caption(text("cached_results")))
            })
            .when(state.fetched_at > 0, |list| {
                list.child(caption(conduit::i18n::format(
                    "settings.plugins.catalog_updated",
                    &[(
                        "time",
                        chrono::DateTime::from_timestamp(state.fetched_at as i64, 0)
                            .map(|time| {
                                time.with_timezone(&chrono::Local)
                                    .format("%Y-%m-%d %H:%M")
                                    .to_string()
                            })
                            .unwrap_or_default(),
                    )],
                )))
            })
            .when_some(self.plugins.packages.feedback.clone(), |list, feedback| {
                list.child(caption(feedback))
            });
        if !state.errors.is_empty() {
            list = list.child(
                v_flex()
                    .gap_1()
                    .child(caption(text("catalog_failed")))
                    .children(
                        state
                            .errors
                            .iter()
                            .take(4)
                            .map(|error| caption(error.clone())),
                    ),
            );
        }
        let query = state.query.to_lowercase();
        let mut shown = 0;
        let mut resources = resource_list();
        for entry in &state.entries {
            if (state.filter == CatalogFilter::Official && !entry.official())
                || (state.filter == CatalogFilter::Community && entry.official())
            {
                continue;
            }
            if entry.official()
                && !query.contains('/')
                && !query.is_empty()
                && !format!(
                    "{} {} {}",
                    entry.plugin.name, entry.plugin.description, entry.repository
                )
                .to_lowercase()
                .contains(&query)
            {
                continue;
            }
            shown += 1;
            let installed = self
                .plugins
                .packages
                .entries
                .iter()
                .find(|installed| installed.package.manifest.id == entry.plugin.id);
            let compatible = entry.compatible();
            let disabled = !self.writable
                || self.closing
                || self.plugins.packages.busy
                || !compatible
                || installed.is_some();
            let install_view = view.clone();
            let install_entry = entry.clone();
            let source_url = entry.repository_url();
            let key = entry.key();
            let debug_key = entry.plugin.id.clone();
            let details = v_flex()
                .w_full()
                .min_w_0()
                .gap_2()
                .child(caption(entry.plugin.description.clone()))
                .child(caption(format!(
                    "{} · {}",
                    entry.repository, entry.plugin.id
                )))
                .child(caption(format!(
                    "{} · {}",
                    if entry.plugin.kind == "file-icons" {
                        text("file_icons")
                    } else {
                        entry.plugin.kind.clone()
                    },
                    entry
                        .plugin
                        .license
                        .clone()
                        .unwrap_or_else(|| text("license_unspecified"))
                )))
                .when(!compatible, |card| {
                    card.child(caption(text("incompatible")))
                })
                .when(entry.bundled, |card| {
                    card.child(caption(text("bundled_available")))
                })
                .when_some(installed, |card, installed| {
                    card.child(caption(conduit::i18n::format(
                        "settings.plugins.installed_version",
                        &[("version", installed.package.manifest.version.clone())],
                    )))
                })
                .into_any_element();
            let summary = v_flex()
                .w_full()
                .min_w_0()
                .gap_1()
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .flex_wrap()
                        .justify_between()
                        .child(
                            h_flex()
                                .min_w_0()
                                .gap_2()
                                .flex_wrap()
                                .child(
                                    resource_meta(
                                        SharedString::from(format!("resource-title-{}", key)),
                                        entry.plugin.name.clone(),
                                    )
                                    .text_size(ui_text_size(14.))
                                    .text_color(rgb(palette().text))
                                    .font_medium(),
                                )
                                .child(caption(entry.plugin.version.clone()))
                                .child(resource_badge(
                                    text(if entry.official() {
                                        "official"
                                    } else {
                                        "community"
                                    }),
                                    false,
                                )),
                        )
                        .child(
                            h_flex()
                                .flex_wrap()
                                .gap_2()
                                .child(
                                    resource_button("catalog-install")
                                        .debug_selector(move || {
                                            format!("catalog-install-{debug_key}")
                                        })
                                        .label(text(if installed.is_some() {
                                            "already_installed"
                                        } else {
                                            "install_online"
                                        }))
                                        .disabled(disabled)
                                        .on_click(move |_, _, cx| {
                                            install_view.update(cx, |app, cx| {
                                                app.install_catalog_plugin(
                                                    install_entry.clone(),
                                                    cx,
                                                )
                                            });
                                        }),
                                )
                                .child(
                                    resource_button("catalog-source")
                                        .label(text("view_repository"))
                                        .ghost()
                                        .on_click(move |_, _, cx| cx.open_url(&source_url)),
                                ),
                        ),
                )
                .child(resource_meta(
                    SharedString::from(format!("plugin-catalog-source-{key}")),
                    conduit::i18n::format(
                        "settings.extensions.source",
                        &[("arg0", entry.repository.clone())],
                    ),
                ))
                .when(!compatible, |row| row.child(caption(text("incompatible"))))
                .into_any_element();
            resources = resources.child(ResourceDetails {
                id: format!("plugin-catalog-details-{key}").into(),
                name: entry.plugin.name.clone(),
                view: view.clone(),
                summary,
                details,
            });
        }
        if shown > 0 {
            list = list.child(resources);
        }
        if shown == 0 && !state.loading {
            list = list.child(caption(text("catalog_empty")));
        }
        if state.has_more {
            let more_view = view;
            list = list.child(
                resource_button("plugin-catalog-more")
                    .debug_selector(|| "plugin-catalog-more".into())
                    .label(text("load_more"))
                    .disabled(state.loading || self.closing)
                    .on_click(move |_, _, cx| {
                        more_view.update(cx, |app, cx| app.query_plugin_catalog(true, cx))
                    }),
            );
        }
        list.into_any_element()
    }
}
