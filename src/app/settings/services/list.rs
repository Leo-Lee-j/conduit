use super::*;

pub(super) fn service_badge(label: &'static str) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .px_2()
        .py_0p5()
        .rounded_md()
        .text_size(ui_text_size(12.))
        .font_medium()
        .text_color(rgb(palette().activity_running))
        .bg(gpui_kit::rgba((palette().activity_running << 8) | 0x16))
        .child(label)
}

impl ConduitApp {
    pub(super) fn selected_service_channel(&self, engine: Provider) -> ModelChannel {
        let valid = |channel: &ModelChannel| match channel {
            ModelChannel::Cli => true,
            ModelChannel::Ccs(_) => false,
            ModelChannel::Provider(id) => self
                .store
                .providers
                .iter()
                .any(|p| p.engine == engine && p.id == *id),
        };
        if let Some((selected_engine, channel)) = &self.connection_settings.service_selection
            && *selected_engine == engine
            && valid(channel)
        {
            return channel.clone();
        }
        let defaults = self.default_selection(engine);
        if matches!(defaults.channel, ModelChannel::Provider(_)) && valid(&defaults.channel) {
            return defaults.channel;
        }
        self.store
            .providers
            .iter()
            .find(|p| p.engine == engine)
            .map(|p| ModelChannel::Provider(p.id.clone()))
            .unwrap_or(ModelChannel::Cli)
    }

    pub(super) fn service_list(
        &self,
        engine: Provider,
        selected: &ModelChannel,
        view: Entity<Self>,
    ) -> AnyElement {
        let defaults = self.default_selection(engine);
        let providers: Vec<_> = self
            .store
            .providers
            .iter()
            .filter(|p| p.engine == engine)
            .enumerate()
            .collect();
        let mut rows = vec![];
        let row = |id: SharedString,
                   selector: String,
                   title: String,
                   description: Option<String>,
                   current: bool,
                   channel: ModelChannel| {
            let open = view.clone();
            settings_list_row()
                .id(id)
                .debug_selector(move || selector.clone())
                .cursor_pointer()
                .hover(|row| row.bg(rgb(palette().surface_hover)))
                .when(selected == &channel, |row| {
                    row.bg(gpui_kit::rgba((palette().activity_running << 8) | 0x0c))
                })
                .child(settings_row_text(title, description.map(Into::into)))
                .when(current, |row| {
                    row.child(service_badge(service_text(
                        "settings.services.current_default",
                    )))
                })
                .child(
                    Icon::new(FullIconName::ChevronRight)
                        .small()
                        .text_color(rgb(palette().muted)),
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
                    })
                })
                .into_any_element()
        };
        for (index, provider) in &providers {
            let channel = ModelChannel::Provider(provider.id.clone());
            rows.push(row(
                SharedString::from(format!("service-row-{}", provider.id)),
                format!("service-row-{index}"),
                provider.name.clone(),
                Some(provider.base_url.clone()).filter(|url| !url.is_empty()),
                defaults.channel == channel,
                channel,
            ));
        }
        rows.push(row(
            "service-native-row".into(),
            "service-native-row".into(),
            service_text("settings.defaults.native_cli_configuration").into(),
            None,
            defaults.channel == ModelChannel::Cli,
            ModelChannel::Cli,
        ));
        if providers.is_empty() {
            let add = view.clone();
            rows.insert(
                0,
                settings_list_row()
                    .child(settings_row_text(
                        service_text("settings.models.no_model_services_yet_add_endpoints_and"),
                        None,
                    ))
                    .child(
                        Button::new("service-empty-add")
                            .debug_selector(|| "service-empty-add".into())
                            .settings_control()
                            .outline()
                            .icon(FullIconName::Plus)
                            .label(service_text("settings.connections.add_service"))
                            .disabled(
                                !self.writable || self.closing || self.connection_settings.saving,
                            )
                            .on_click(move |_, window, cx| {
                                add.update(cx, |app, cx| app.open_provider_editor(None, window, cx))
                            }),
                    )
                    .into_any_element(),
            );
        }
        settings_list(rows)
            .id("service-list")
            .test_support()
            .debug_selector(|| "service-list".into())
            .into_any_element()
    }
}
