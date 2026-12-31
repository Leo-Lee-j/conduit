//! Conversation preferences grouped by their scope of effect.

use super::*;
use gpui_kit::component::switch::Switch;

/// Use the same label, supporting copy and trailing control as other settings.
fn preference_toggle(
    id: &'static str,
    label: &'static str,
    hint: Option<&'static str>,
    disabled: bool,
    view: Entity<ConduitApp>,
    get: fn(&ConduitApp) -> bool,
    set: fn(&mut ConduitApp, bool, &mut Context<ConduitApp>),
) -> SettingItem {
    let field = SettingField::render(move |_, _, cx| {
        let checked = get(view.read(cx));
        let view = view.clone();
        Switch::new(id)
            .small()
            .accessibility_label(conduit::i18n::text_static(label))
            .checked(checked)
            .disabled(disabled)
            .on_click(move |value, _, cx| {
                view.update(cx, |app, cx| {
                    if !app.writable || app.closing {
                        return;
                    }
                    set(app, *value, cx);
                });
            })
    });
    let item = SettingItem::new(conduit::i18n::text_static(label), field).disabled(disabled);
    if let Some(hint) = hint {
        item.description(settings_description(conduit::i18n::text_static(hint)))
    } else {
        item
    }
}

fn preference_section(title: &'static str) -> SettingGroup {
    settings_section(conduit::i18n::text_static(title)).w_full()
}

impl ConduitApp {
    /// Keep legacy group indices for search and deep links. The full preferences
    /// page omits connection defaults, which are configured in CLI settings.
    pub(in crate::app) fn settings_conversation_page(
        &self,
        disabled: bool,
        view: Entity<Self>,
    ) -> SettingPage {
        let mut page = self.settings_defaults_page(disabled, view.clone());
        page.page = page
            .page
            .title(conduit::i18n::text_static("settings.sessions.title"))
            .icon(FullIconName::MessageSquare);
        let naming: Vec<_> = self
            .settings_automatic_naming_items(disabled, view.clone())
            .into_iter()
            .chain(self.settings_naming_model_items(disabled, view.clone()))
            .collect();
        let cleanup = self.settings_empty_session_cleanup_items(disabled, view.clone());
        let archive = self.settings_auto_archive_items(disabled, view.clone());
        if self.settings_ui.group.is_none() {
            page.groups.clear();
            return page.groups([
                self.settings_conversation_display_group(disabled, view.clone()),
                self.settings_conversation_permission_group(disabled, view.clone()),
                preference_section("settings.preferences.naming").items(naming),
                preference_section("settings.sessions.empty_cleanup").items(cleanup),
                preference_section("settings.sessions.auto_archive").items(archive),
            ]);
        }
        page.groups([
            self.settings_conversation_permission_group(disabled, view.clone()),
            self.settings_conversation_display_group(disabled, view.clone()),
            preference_section("settings.preferences.naming").items(naming),
            preference_section("settings.sessions.empty_cleanup").items(cleanup),
            preference_section("settings.sessions.auto_archive").items(archive),
        ])
    }

    fn settings_auto_archive_items(&self, disabled: bool, view: Entity<Self>) -> Vec<SettingItem> {
        let enabled = preference_toggle(
            "session-auto-archive-enabled",
            "settings.sessions.auto_archive_enabled",
            Some("settings.sessions.auto_archive_description"),
            disabled,
            view.clone(),
            |app| app.store.ui.auto_archive.enabled,
            ConduitApp::set_auto_archive_enabled,
        );
        let keep_recent = preference_toggle(
            "session-auto-archive-keep-recent",
            "settings.sessions.auto_archive_keep_recent",
            Some("settings.sessions.auto_archive_keep_recent_description"),
            disabled,
            view.clone(),
            |app| app.store.ui.auto_archive.keep_recent,
            ConduitApp::set_auto_archive_keep_recent,
        );
        let period_view = view.clone();
        let period = SettingField::render(move |_, _, cx| {
            let view = period_view.clone();
            let policy = &view.read(cx).store.ui.auto_archive;
            let selected = policy.after;
            settings_choice("session-auto-archive-days")
                .debug_selector(|| "session-auto-archive-days".into())
                .w(ui_text_size(224.))
                .label(selected.label())
                .accessibility_label(conduit::i18n::text_static(
                    "settings.sessions.auto_archive_after",
                ))
                .disabled(disabled)
                .choices(move |mut menu, _, _| {
                    for after in crate::store::AutoArchiveDays::ALL {
                        let view = view.clone();
                        menu = menu.item(
                            ChoiceItem::new(after.label())
                                .checked(after == selected)
                                .on_select(move |_, cx| {
                                    view.update(cx, |app, cx| app.set_auto_archive_days(after, cx));
                                }),
                        );
                    }
                    menu
                })
        });
        vec![
            enabled,
            SettingItem::new(
                conduit::i18n::text_static("settings.sessions.auto_archive_after"),
                period,
            )
            .layout(gpui_kit::Axis::Horizontal)
            .disabled(disabled),
            keep_recent,
        ]
    }

    fn settings_empty_session_cleanup_items(
        &self,
        disabled: bool,
        view: Entity<Self>,
    ) -> Vec<SettingItem> {
        let cleanup = preference_toggle(
            "session-cleanup-empty",
            "settings.sessions.auto_cleanup_empty_sessions",
            None,
            disabled,
            view.clone(),
            |app| app.store.ui.auto_cleanup_empty_sessions,
            |app, value, cx| {
                app.store.ui.auto_cleanup_empty_sessions = value;
                if value {
                    app.cleanup_stale_empty_sessions(cx);
                }
                app.persist();
                cx.notify();
            },
        );
        vec![cleanup]
    }

    fn settings_conversation_permission_group(
        &self,
        disabled: bool,
        view: Entity<Self>,
    ) -> SettingGroup {
        let permission_view = view.clone();
        let permission = self.store.ui.default_session_permission;
        let permission_field = SettingField::render(move |_, _, _| {
            let view = permission_view.clone();
            settings_choice("default-session-permission")
                .w(ui_text_size(224.))
                .menu_width(ui_text_size(280.))
                .label(permission.label())
                .disabled(disabled)
                .choices(move |mut menu, _, _| {
                    for option in [
                        PermissionLevel::ReadOnly,
                        PermissionLevel::WorkspaceWrite,
                        PermissionLevel::FullAccess,
                    ] {
                        let view = view.clone();
                        menu = menu.item(
                            ChoiceItem::new(option.label())
                                .checked(option == permission)
                                .description(option.description())
                                .render(move |_, _| {
                                    Self::permission_option_content(option, false)
                                        .into_any_element()
                                })
                                .on_select(move |_, cx| {
                                    view.update(cx, |app, cx| {
                                        if !app.writable || app.closing {
                                            return;
                                        }
                                        app.store.ui.default_session_permission = option;
                                        app.pending_permission = option;
                                        app.persist();
                                        cx.notify();
                                    });
                                }),
                        );
                    }
                    menu
                })
        });
        let item = SettingItem::new(
            conduit::i18n::text_static("settings.general.default_session_permission"),
            permission_field,
        )
        .layout(gpui_kit::Axis::Horizontal)
        .disabled(disabled);
        // Only the full-access risk is worth a line of copy.
        let item = if permission == PermissionLevel::FullAccess {
            item.description(settings_description(conduit::i18n::text_static(
                "settings.sessions.permission_risk",
            )))
        } else {
            item
        };
        preference_section("settings.preferences.permissions").item(item)
    }

    fn settings_conversation_display_group(
        &self,
        disabled: bool,
        view: Entity<Self>,
    ) -> SettingGroup {
        preference_section("settings.preferences.display").items([
            preference_toggle(
                "preferences-show-tools",
                "settings.general.show_tool_calls",
                Some("settings.general.show_tool_calls_description"),
                disabled,
                view.clone(),
                |app| app.store.ui.show_tool_calls,
                |app, value, cx| {
                    app.set_tool_calls_visible(value);
                    app.persist();
                    cx.notify();
                },
            ),
            preference_toggle(
                "preferences-show-reasoning",
                "settings.general.show_reasoning",
                Some("settings.general.show_reasoning_description"),
                disabled,
                view.clone(),
                |app| app.store.ui.show_reasoning,
                |app, value, cx| {
                    app.set_reasoning_visible(value);
                    app.persist();
                    cx.notify();
                },
            ),
            preference_toggle(
                "preferences-collapse-reasoning",
                "settings.general.collapse_reasoning",
                None,
                disabled || !self.store.ui.show_reasoning,
                view.clone(),
                |app| app.store.ui.collapse_reasoning,
                |app, value, cx| {
                    app.set_reasoning_collapsed(value);
                    app.persist();
                    cx.notify();
                },
            ),
            preference_toggle(
                "preferences-collapse-questions",
                "settings.general.auto_collapse_question_history",
                None,
                disabled,
                view,
                |app| app.store.ui.auto_collapse_question_history,
                |app, value, cx| {
                    app.set_question_history_collapsed(value);
                    app.persist();
                    cx.notify();
                },
            ),
        ])
    }

    /// Compatibility route 5 retains group 0 for the switch/trigger and group 1
    /// for naming engine/service/model. Route 10 composes both into group 3.
    pub(in crate::app) fn settings_session_page(
        &self,
        disabled: bool,
        view: Entity<Self>,
    ) -> SettingPage {
        settings_page(
            conduit::i18n::text_static("settings.defaults.automatic_naming"),
            FullIconName::Pencil,
        )
        .groups([
            settings_section(conduit::i18n::text_static(
                "settings.general.session_naming",
            ))
            .items(self.settings_automatic_naming_items(disabled, view.clone())),
            settings_section(conduit::i18n::text_static("settings.general.naming_model"))
                .items(self.settings_naming_model_items(disabled, view.clone())),
        ])
    }

    fn settings_automatic_naming_items(
        &self,
        disabled: bool,
        view: Entity<Self>,
    ) -> Vec<SettingItem> {
        let auto_rename = preference_toggle(
            "preferences-auto-rename",
            "settings.defaults.automatic_naming",
            Some("settings.general.manual_ai_renaming_remains_available_when_disabled"),
            disabled,
            view.clone(),
            |app| app.store.ui.auto_rename,
            |app, value, cx| {
                app.store.ui.auto_rename = value;
                if !value {
                    app.session_control.namings.retain(|_, naming| {
                        if naming.automatic {
                            naming.runtime.cancel();
                            false
                        } else {
                            true
                        }
                    });
                }
                app.persist();
                cx.notify();
            },
        );
        let mode_view = view.clone();
        let mode = SettingField::render(move |_, _, cx| {
            let auto_rename = mode_view.read(cx).store.ui.auto_rename;
            mode_view
                .read(cx)
                .naming_mode_picker(mode_view.clone(), disabled || !auto_rename)
        });
        vec![
            auto_rename,
            SettingItem::new(conduit::i18n::text_static("settings.general.trigger"), mode)
                .layout(gpui_kit::Axis::Horizontal)
                .disabled(disabled || !self.store.ui.auto_rename),
        ]
    }

    fn settings_naming_model_items(&self, disabled: bool, view: Entity<Self>) -> Vec<SettingItem> {
        let provider_view = view.clone();
        let provider = SettingField::render(move |_, _, cx| {
            provider_view
                .read(cx)
                .naming_provider_picker(provider_view.clone(), disabled)
        });
        let channel_view = view.clone();
        let channel = SettingField::render(move |_, _, cx| {
            channel_view
                .read(cx)
                .naming_channel_picker(channel_view.clone(), disabled)
        });
        let model_view = view.clone();
        let model = SettingField::render(move |_, _, cx| {
            model_view
                .read(cx)
                .naming_model_picker(model_view.clone(), disabled)
        });
        // The pickers also serve manual renaming when automatic naming is off.
        vec![self.generation_disclosure(
            true,
            view,
            vec![
                SettingItem::new(
                    conduit::i18n::text_static("settings.general.naming_engine"),
                    provider,
                )
                .layout(gpui_kit::Axis::Horizontal)
                .disabled(disabled),
                SettingItem::new(
                    conduit::i18n::text_static("settings.general.naming_service"),
                    channel,
                )
                .layout(gpui_kit::Axis::Horizontal)
                .disabled(disabled),
                SettingItem::new(
                    conduit::i18n::text_static("settings.general.naming_model"),
                    model,
                )
                .layout(gpui_kit::Axis::Horizontal)
                .disabled(disabled),
],
        )]
    }
}
