use super::*;

impl ConduitApp {
    fn remote_pairing_scope(&self) -> WorkspaceScope {
        self.remote
            .server
            .as_ref()
            .filter(|server| server.host.active())
            .map_or_else(
                || self.remote.pairing_scope.clone(),
                |server| server.host.pairing_scope(),
            )
    }

    fn set_remote_pairing_scope(
        &mut self,
        epoch: Option<&str>,
        expected: &WorkspaceScope,
        scope: WorkspaceScope,
        cx: &mut Context<Self>,
    ) {
        let host = self
            .remote
            .server
            .as_ref()
            .map(|server| &server.host)
            .filter(|host| host.active());
        if host.map(Host::epoch) != epoch
            || &self.remote_pairing_scope() != expected
            || expected == &scope
            || !scope.valid()
        {
            return;
        }
        if let Some(host) = host
            && !host.set_pairing_scope(expected, scope.clone())
        {
            return;
        }
        self.remote.pairing_scope = scope;
        self.remote.pairing_qr = None;
        self.remote.error = epoch.map(|_| self.remote_settings_text("pair_scope_changed"));
        cx.notify();
    }

    pub(in crate::app::remote) fn remote_pairing_scope_panel(&self, view: Entity<Self>) -> Div {
        let scope = self.remote_pairing_scope();
        let epoch = self
            .remote
            .server
            .as_ref()
            .filter(|s| s.host.active())
            .map(|s| s.host.epoch().to_owned());
        let selected = matches!(scope, WorkspaceScope::Selected { .. });
        v_flex()
            .gap_1()
            .min_w_0()
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        div()
                            .text_xs()
                            .child(self.remote_settings_text("pair_scope")),
                    )
                    .children([false, true].into_iter().map(|choose| {
                        let view = view.clone();
                        let epoch = epoch.clone();
                        let before = scope.clone();
                        let id = if choose {
                            "remote-scope-selected"
                        } else {
                            "remote-scope-all"
                        };
                        Button::new(id)
                            .debug_selector(move || id.into())
                            .small()
                            .selected(choose == selected)
                            .label(self.remote_settings_text(if choose {
                                "selected_workspaces"
                            } else {
                                "all_workspaces"
                            }))
                            .on_click(move |_, _, cx| {
                                view.update(cx, |app, cx| {
                                    let after = if choose {
                                        if matches!(before, WorkspaceScope::Selected { .. }) {
                                            before.clone()
                                        } else {
                                            WorkspaceScope::Selected { ids: Vec::new() }
                                        }
                                    } else {
                                        WorkspaceScope::All {}
                                    };
                                    app.set_remote_pairing_scope(
                                        epoch.as_deref(),
                                        &before,
                                        after,
                                        cx,
                                    );
                                })
                            })
                    })),
            )
            .when(selected, |panel| {
                panel
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(palette().muted))
                            .whitespace_normal()
                            .child(self.remote_settings_text(if scope.empty() {
                                "scope_choose_workspace"
                            } else {
                                "scope_fixed_hint"
                            })),
                    )
                    .child(
                        v_flex()
                            .id("remote-scope-workspaces")
                            .max_h(px(100.))
                            .overflow_y_scroll()
                            .gap_1()
                            .children(self.store.workspaces.iter().enumerate().map(
                                |(index, workspace)| {
                                    let key = workspace_key(&workspace.path);
                                    let allowed = scope.allows(&key);
                                    let before = scope.clone();
                                    let view = view.clone();
                                    let epoch = epoch.clone();
                                    let id = format!("remote-scope-workspace-{index}");
                                    let path = workspace.path.to_string_lossy().to_string();
                                    Button::new(SharedString::from(id.clone()))
                                        .debug_selector(move || id.clone())
                                        .small()
                                        .selected(allowed)
                                        .label(SharedString::from(workspace.name()))
                                        .tooltip(path)
                                        .on_click(move |_, _, cx| {
                                            view.update(cx, |app, cx| {
                                                // A removed row must not grant a different workspace after reordering.
                                                if !app
                                                    .store
                                                    .workspaces
                                                    .iter()
                                                    .any(|w| workspace_key(&w.path) == key)
                                                {
                                                    return;
                                                }
                                                let WorkspaceScope::Selected { mut ids } =
                                                    before.clone()
                                                else {
                                                    return;
                                                };
                                                if allowed {
                                                    ids.retain(|id| id != &key);
                                                } else {
                                                    ids.push(key.clone());
                                                }
                                                ids.sort();
                                                app.set_remote_pairing_scope(
                                                    epoch.as_deref(),
                                                    &before,
                                                    WorkspaceScope::Selected { ids },
                                                    cx,
                                                );
                                            })
                                        })
                                },
                            )),
                    )
            })
    }

    pub(in crate::app::remote) fn remote_device_scope_text(
        &self,
        scope: &WorkspaceScope,
    ) -> String {
        match scope {
            WorkspaceScope::All {} => self.remote_settings_text("all_workspaces"),
            WorkspaceScope::Selected { ids } => {
                let names = ids
                    .iter()
                    .map(|id| {
                        self.store
                            .workspaces
                            .iter()
                            .find(|w| workspace_key(&w.path) == *id)
                            .map(|w| w.name())
                            .unwrap_or_else(|| self.remote_settings_text("scope_missing_workspace"))
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                format!(
                    "{}: {names}",
                    self.remote_settings_text("selected_workspaces")
                )
            }
        }
    }

    pub(in crate::app::remote) fn remote_device_scope_editor(
        &self,
        view: Entity<Self>,
        edit: DeviceScopeEdit,
    ) -> Div {
        let scope = edit.draft.clone();
        let selected = matches!(scope, WorkspaceScope::Selected { .. });
        let selector = |name: &str| format!("remote-device-scope-{name}-{}", edit.device);
        let missing = match &scope {
            WorkspaceScope::All {} => Vec::new(),
            WorkspaceScope::Selected { ids } => ids
                .iter()
                .filter(|id| {
                    !self
                        .store
                        .workspaces
                        .iter()
                        .any(|workspace| workspace_key(&workspace.path) == id.as_str())
                })
                .cloned()
                .collect::<Vec<_>>(),
        };
        v_flex()
            .gap_1()
            .min_w_0()
            .pl_2()
            .child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .children([false, true].into_iter().map(|choose| {
                        let view = view.clone();
                        let epoch = edit.epoch.clone();
                        let id = edit.device.clone();
                        let before = scope.clone();
                        let selector = selector(if choose { "selected" } else { "all" });
                        let debug_selector = selector.clone();
                        Button::new(SharedString::from(selector))
                            .debug_selector(move || debug_selector.clone())
                            .small()
                            .selected(choose == selected)
                            .label(self.remote_settings_text(if choose {
                                "selected_workspaces"
                            } else {
                                "all_workspaces"
                            }))
                            .on_click(move |_, _, cx| {
                                view.update(cx, |app, cx| {
                                    let after = if choose {
                                        if matches!(before, WorkspaceScope::Selected { .. }) {
                                            before.clone()
                                        } else {
                                            WorkspaceScope::Selected { ids: Vec::new() }
                                        }
                                    } else {
                                        WorkspaceScope::All {}
                                    };
                                    app.set_remote_device_scope_draft(
                                        &epoch, &id, &before, after, cx,
                                    );
                                })
                            })
                    })),
            )
            .when(selected, |panel| {
                panel
                    .when(scope.empty(), |panel| {
                        panel.child(
                            div()
                                .text_xs()
                                .text_color(rgb(palette().muted))
                                .child(self.remote_settings_text("scope_choose_workspace")),
                        )
                    })
                    .child(
                        v_flex()
                            .max_h(px(96.))
                            .overflow_y_scrollbar()
                            .gap_1()
                            .children(self.store.workspaces.iter().enumerate().map(
                                |(index, workspace)| {
                                    let key = workspace_key(&workspace.path);
                                    let allowed = scope.allows(&key);
                                    let before = scope.clone();
                                    let view = view.clone();
                                    let epoch = edit.epoch.clone();
                                    let device = edit.device.clone();
                                    let selector = selector(&format!("workspace-{index}"));
                                    let debug_selector = selector.clone();
                                    let path = workspace.path.to_string_lossy().to_string();
                                    Button::new(SharedString::from(selector))
                                        .debug_selector(move || debug_selector.clone())
                                        .small()
                                        .selected(allowed)
                                        .label(SharedString::from(workspace.name()))
                                        .tooltip(path)
                                        .on_click(move |_, _, cx| {
                                            view.update(cx, |app, cx| {
                                                if !app.store.workspaces.iter().any(|workspace| {
                                                    workspace_key(&workspace.path) == key
                                                }) {
                                                    return;
                                                }
                                                let WorkspaceScope::Selected { mut ids } =
                                                    before.clone()
                                                else {
                                                    return;
                                                };
                                                if allowed {
                                                    ids.retain(|id| id != &key);
                                                } else {
                                                    ids.push(key.clone());
                                                }
                                                ids.sort();
                                                app.set_remote_device_scope_draft(
                                                    &epoch,
                                                    &device,
                                                    &before,
                                                    WorkspaceScope::Selected { ids },
                                                    cx,
                                                );
                                            })
                                        })
                                },
                            ))
                            .children(missing.into_iter().enumerate().map(|(index, key)| {
                                let before = scope.clone();
                                let view = view.clone();
                                let epoch = edit.epoch.clone();
                                let device = edit.device.clone();
                                let selector = selector(&format!("missing-{index}"));
                                let debug_selector = selector.clone();
                                Button::new(SharedString::from(selector))
                                    .debug_selector(move || debug_selector.clone())
                                    .small()
                                    .selected(true)
                                    .label(format!(
                                        "{} {}",
                                        self.remote_settings_text("scope_missing_workspace"),
                                        key.chars().take(10).collect::<String>()
                                    ))
                                    .on_click(move |_, _, cx| {
                                        view.update(cx, |app, cx| {
                                            let WorkspaceScope::Selected { mut ids } =
                                                before.clone()
                                            else {
                                                return;
                                            };
                                            ids.retain(|id| id != &key);
                                            app.set_remote_device_scope_draft(
                                                &epoch,
                                                &device,
                                                &before,
                                                WorkspaceScope::Selected { ids },
                                                cx,
                                            );
                                        })
                                    })
                            })),
                    )
            })
            .child(
                h_flex()
                    .gap_1()
                    .children([true, false].into_iter().map(|save| {
                        let view = view.clone();
                        let epoch = edit.epoch.clone();
                        let device = edit.device.clone();
                        let selector = selector(if save { "save" } else { "cancel" });
                        let debug_selector = selector.clone();
                        Button::new(SharedString::from(selector))
                            .debug_selector(move || debug_selector.clone())
                            .small()
                            .disabled(save && (scope == edit.original || scope.empty()))
                            .label(self.remote_settings_text(if save {
                                "save_device_scope"
                            } else {
                                "cancel"
                            }))
                            .on_click(move |_, _, cx| {
                                view.update(cx, |app, cx| {
                                    if save {
                                        app.save_remote_device_scope(&epoch, &device, cx);
                                    } else {
                                        app.cancel_remote_device_scope_edit(&epoch, &device, cx);
                                    }
                                })
                            })
                    })),
            )
    }
}

#[cfg(test)]
mod tests;
