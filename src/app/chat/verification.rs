//! Suggestions open the same preview as a local Git diff; they never start a command.
use super::*;
use crate::review::verification::candidates;
use conduit::i18n::text_static as label;

impl ConduitApp {
    pub(super) fn turn_verification_menu(
        &self,
        id: u64,
        user: String,
        items: &[ChatItem],
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if !self.composer_is_main()
            || !self.writable
            || self.closing
            || self.selected_session != Some(id)
            || self.session_busy(id)
            || self.composer_read_only()
            || self.store.workflow.run_configs.is_empty()
        {
            return None;
        }
        let session = self.session(id)?;
        if session.archived || session.interrupted || !session.transcript.loaded || user.is_empty()
        {
            return None;
        }
        let workspace = self.selected_workspace_path()?;
        let suggestions = candidates::for_turn(
            &workspace,
            self.tool_analysis.completed_edits(id, items),
            &self.store.workflow.run_configs,
        );
        if suggestions.is_empty() {
            return None;
        }
        let count = suggestions.len();
        let options: Vec<_> = suggestions
            .into_iter()
            .map(|s| {
                let files = conduit::i18n::format(
                    "workflow.turn_verify_count",
                    &[("count", s.count.to_string())],
                );
                let cwd = if s.config.cwd.is_empty() {
                    "."
                } else {
                    &s.config.cwd
                };
                let reason = s
                    .reason
                    .map_or_else(String::new, |r| format!(" · {}", r.label()));
                let history = if self
                    .store
                    .reviews
                    .verifications
                    .records()
                    .iter()
                    .any(|r| r.workspace == workspace && r.config_id == Some(s.config.id))
                {
                    format!(" · {}", label("workflow.check_previous"))
                } else {
                    String::new()
                };
                (
                    s.config.id,
                    format!("{} · {cwd} · {files}{reason}{history}", s.config.name),
                )
            })
            .collect();
        let host = cx.weak_entity();
        Some(
            Button::new("turn-verification")
                .debug_selector(|| "turn-verification".into())
                .small()
                .ghost()
                .label(conduit::i18n::format(
                    "workflow.turn_verify",
                    &[("count", count.to_string())],
                ))
                .tooltip(label("workflow.turn_verify_hint"))
                .dropdown_menu(move |mut menu, _, _| {
                    menu = menu.item(
                        PopupMenuItem::new(label("workflow.turn_verify_scope")).disabled(true),
                    );
                    for (key, title) in &options {
                        let (key, host, workspace, user) =
                            (*key, host.clone(), workspace.clone(), user.clone());
                        menu = menu.item(PopupMenuItem::new(title.clone()).on_click(
                            move |_, window, cx| {
                                let _ = host.update(cx, |app, cx| {
                                    if app.selected_session != Some(id)
                                        || app.selected_workspace_path().as_ref()
                                            != Some(&workspace)
                                        || app.session_busy(id)
                                        || app.composer_read_only()
                                    {
                                        return;
                                    }
                                    let Some(session) = app.session(id).filter(|s| {
                                        !s.archived && !s.interrupted && s.transcript.loaded
                                    }) else {
                                        return;
                                    };
                                    let Some(start) = session
                                        .messages
                                        .iter()
                                        .rposition(|m| m.kind == ItemKind::User)
                                    else {
                                        return;
                                    };
                                    if session.messages[start].key != user {
                                        return;
                                    }
                                    let current = candidates::for_turn(
                                        &workspace,
                                        app.tool_analysis
                                            .completed_edits(id, &session.messages[start..]),
                                        &app.store.workflow.run_configs,
                                    );
                                    if let Some(config) = current
                                        .into_iter()
                                        .find(|s| s.config.id == key)
                                        .map(|s| s.config.clone())
                                    {
                                        app.open_controlled_verification(config, window, cx);
                                    }
                                });
                            },
                        ));
                    }
                    menu
                })
                .into_any_element(),
        )
    }
}
