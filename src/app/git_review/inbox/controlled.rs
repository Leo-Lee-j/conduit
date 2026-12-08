use super::*;

impl ReviewInbox {
    pub(super) fn controlled_records(
        &self,
        ledger: &review::verification::Ledger,
        writable: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let records: Vec<_> = ledger
            .records()
            .iter()
            .rev()
            .filter(|r| r.workspace == self.workspace)
            .collect();
        if records.is_empty() {
            return div().into_any_element();
        }
        let mut body = v_flex().gap_2().child(
            div()
                .text_size(ui_text_size(12.))
                .child(label("review.controlled_open")),
        );
        for record in records {
            let id = record.id.clone();
            let disclosure = format!("controlled-{id}");
            let expanded = self.expanded_commands.contains(&disclosure);
            let title = format!(
                "{} · {}",
                record.name,
                record
                    .result
                    .as_ref()
                    .map(|r| r.outcome.label())
                    .unwrap_or_else(|| label("review.controlled_pending").into())
            );
            body = body.child(
                v_flex()
                    .gap_1()
                    .p_2()
                    .border_1()
                    .border_color(rgb(palette().border))
                    .rounded_md()
                    .child(
                        Button::new(SharedString::from(format!("controlled-expand-{id}")))
                            .small()
                            .ghost()
                            .label(title)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.expanded_commands.remove(&disclosure) {
                                    this.expanded_commands.insert(disclosure.clone());
                                }
                                cx.notify();
                            })),
                    )
                    .when(expanded, |body| {
                        body.child(
                            div()
                                .text_size(ui_text_size(11.))
                                .child(label("review.controlled_hint")),
                        )
                        .child(
                            div()
                                .text_size(ui_text_size(11.))
                                .child(super::super::verification::details(record)),
                        )
                        .child(
                            Button::new(SharedString::from(format!("controlled-remove-{id}")))
                                .small()
                                .ghost()
                                .label(label("review.controlled_remove"))
                                .disabled(!writable || ledger.active(&id))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(host) = this.host.upgrade() {
                                        host.update(cx, |app, cx| {
                                            if app.writable
                                                && !app.closing
                                                && app
                                                    .store
                                                    .reviews
                                                    .verifications
                                                    .remove(&this.workspace, &id)
                                            {
                                                app.persist();
                                                cx.notify();
                                            }
                                        });
                                    }
                                })),
                        )
                    }),
            );
        }
        body.into_any_element()
    }
}
