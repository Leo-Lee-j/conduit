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
        let mut list = v_flex()
            .id("service-list")
            .test_support()
            .debug_selector(|| "service-list".into())
            .w_full()
            .min_w_0()
            .gap_1()
            .child(
                div()
                    .px_2()
                    .pb_2()
                    .text_size(ui_text_size(12.))
                    .font_medium()
                    .text_color(rgb(palette().muted))
                    .child(service_text("settings.services.browse_services")),
            );
        for (index, provider) in &providers {
            let index = *index;
            let channel = ModelChannel::Provider(provider.id.clone());
            let active = selected == &channel;
            let current = defaults.channel == channel;
            let open = view.clone();
            list = list.child(
                Button::new(SharedString::from(format!("service-row-{}", provider.id)))
                    .debug_selector(move || format!("service-row-{index}"))
                    .accessibility_label(provider.name.clone())
                    .tooltip(provider.base_url.clone())
                    .ghost()
                    .selected(active)
                    .w_full()
                    .min_w_0()
                    .h_auto()
                    .min_h(ui_text_size(40.))
                    .px_2()
                    .py_2()
                    .rounded_md()
                    .when(active, |row| {
                        row.bg(gpui_kit::rgba((palette().activity_running << 8) | 0x0c))
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(ui_text_size(14.))
                                    .font_medium()
                                    .child(provider.name.clone()),
                            )
                            .when(current, |row| {
                                row.child(service_badge(service_text(
                                    "settings.services.current_default",
                                )))
                            })
                            .child(
                                Icon::new(FullIconName::ChevronRight)
                                    .small()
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
                        })
                    }),
            );
        }
        if providers.is_empty() {
            let add = view.clone();
            list = list.child(
                v_flex()
                    .p_3()
                    .gap_3()
                    .items_start()
                    .text_size(ui_text_size(12.))
                    .text_color(rgb(palette().muted))
                    .child(service_text(
                        "settings.models.no_model_services_yet_add_endpoints_and",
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
                    ),
            );
        }
        let native = view;
        list.child(
            Button::new("service-native-row")
                .accessibility_label(service_text("settings.defaults.native_cli_configuration"))
                .debug_selector(|| "service-native-row".into())
                .ghost()
                .w_full()
                .h_auto()
                .min_w_0()
                .min_h(ui_text_size(40.))
                .px_2()
                .py_2()
                .rounded(px(4.))
                .when(*selected == ModelChannel::Cli, |row| {
                    row.bg(gpui_kit::rgba((palette().activity_running << 8) | 0x0c))
                })
                .selected(*selected == ModelChannel::Cli)
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(ui_text_size(14.))
                                .child(service_text("settings.defaults.native_cli_configuration")),
                        )
                        .when(defaults.channel == ModelChannel::Cli, |row| {
                            row.child(service_badge(service_text(
                                "settings.services.current_default",
                            )))
                        }),
                )
                .on_click(move |_, window, cx| {
                    native.update(cx, |app, cx| {
                        app.open_service_details(
                            engine,
                            ModelChannel::Cli,
                            DetailTab::Overview,
                            window,
                            cx,
                        );
                    })
                }),
        )
        .into_any_element()
    }
}
