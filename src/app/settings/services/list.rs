use super::*;

pub(super) fn service_badge(label: &'static str) -> impl IntoElement {
    management_badge(label, true)
}

impl ConduitApp {
    pub(in crate::app::settings) fn selected_service_channel(
        &self,
        engine: Provider,
    ) -> Option<&ModelChannel> {
        let (selected_engine, channel) = self.connection_settings.service_selection.as_ref()?;
        if !engine.descriptor().capabilities.model_services
            || !self.connection_settings.service_detail_open
            || *selected_engine != engine
        {
            return None;
        }
        match channel {
            ModelChannel::Cli => Some(channel),
            ModelChannel::Provider(id) => self
                .store
                .providers
                .iter()
                .any(|p| p.engine == engine && p.id == *id)
                .then_some(channel),
            ModelChannel::Ccs(_) => None,
        }
    }

    pub(super) fn service_list(
        &self,
        engine: Provider,
        width: f32,
        view: Entity<Self>,
    ) -> AnyElement {
        let defaults = self.displayed_service_defaults(engine);
        let compact = width < 680. * (self.store.ui.ui_font_size / DEFAULT_UI_FONT_SIZE);
        let mut rows = vec![];
        let row = |id: SharedString,
                   selector: String,
                   title: String,
                   endpoint: Option<String>,
                   source: &'static str,
                   model_count: usize,
                   channel: ModelChannel| {
            let open = view.clone();
            let current = defaults.channel == channel;
            let sessions = self.service_session_count(engine, &channel);
            let counts = conduit::i18n::format(
                "settings.services.list_counts",
                &[
                    ("models", model_count.to_string()),
                    ("sessions", sessions.to_string()),
                ],
            );
            let details = [
                title.as_str(),
                source,
                counts.as_str(),
                if current {
                    service_text("settings.services.current_default")
                } else {
                    ""
                },
            ]
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
            let title = div()
                .min_w_0()
                .truncate()
                .text_size(ui_text_size(14.))
                .font_semibold()
                .child(title);
            let endpoint = endpoint.map(|endpoint| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(palette().muted))
                    .child(endpoint)
            });
            let metadata = h_flex()
                .debug_selector({
                    let selector = selector.clone();
                    move || format!("{selector}-metadata")
                })
                .min_w_0()
                .flex_wrap()
                .gap_2()
                .text_color(rgb(palette().muted))
                .child(div().child(source))
                .child(div().child(counts))
                .when(current, |row| {
                    row.child(service_badge(service_text(
                        "settings.services.current_default",
                    )))
                });
            let (inline, trailing) = if compact {
                (Some(metadata), None)
            } else {
                (None, Some(metadata))
            };
            let content = h_flex()
                .w_full()
                .min_w_0()
                .gap_3()
                .text_size(ui_text_size(12.))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(title)
                        .children(endpoint)
                        .children(inline),
                )
                .children(trailing);
            // Keep the same button across layouts so focus survives a resize.
            Button::new(id)
                .debug_selector(move || selector.clone())
                .accessibility_label(details)
                .ghost()
                .small()
                .w_full()
                .h_auto()
                .min_h(ui_text_size(56.))
                .px_4()
                .py_3()
                .rounded(px(4.))
                .cursor_pointer()
                .child(
                    content.child(
                        Icon::new(FullIconName::ChevronRight)
                            .small()
                            .flex_shrink_0()
                            .text_color(rgb(palette().muted)),
                    ),
                )
                .on_click(move |_, window, cx| {
                    open.update(cx, |app, cx| {
                        app.open_service_details(
                            engine,
                            channel.clone(),
                            DetailTab::Overview,
                            window,
                            cx,
                        );
                        app.settings_ui.focus.focus(window, cx);
                    })
                })
                .into_any_element()
        };
        for (index, provider) in self
            .store
            .providers
            .iter()
            .filter(|p| p.engine == engine)
            .enumerate()
        {
            rows.push(row(
                SharedString::from(format!("service-row-{}", provider.id)),
                format!("service-row-{index}"),
                provider.name.clone(),
                Some(provider.base_url.clone()).filter(|url| !url.is_empty()),
                if provider.source.is_local() {
                    service_text("settings.services.local")
                } else {
                    "cc-switch"
                },
                provider.catalog().len(),
                ModelChannel::Provider(provider.id.clone()),
            ));
        }
        if rows.is_empty() {
            rows.push(settings_list_note(service_text(
                "settings.services.empty_custom",
            )));
        }
        rows.push(row(
            "service-native-row".into(),
            "service-native-row".into(),
            service_text("settings.defaults.native_cli_configuration").into(),
            None,
            service_text("settings.services.native_source"),
            self.managed_native_models(engine, true).len(),
            ModelChannel::Cli,
        ));
        settings_list(rows)
            .id("service-list")
            .test_support()
            .debug_selector(|| "service-list".into())
            .into_any_element()
    }
}
