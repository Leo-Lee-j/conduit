//! A timestamp is an observation, not a causal edge. Keep ties and undated failures.
use super::*;

pub(super) struct Candidate {
    pub(super) entry: usize,
    pub(super) edit: Option<(usize, String)>,
}

pub(super) fn candidates(
    app: &ConduitApp,
    session: &SessionRecord,
    start: usize,
    entries: &[Entry],
) -> Vec<Candidate> {
    let earliest = entries
        .iter()
        .filter(|e| e.failed && e.time > 0)
        .map(|e| e.time / 1000)
        .min();
    let mut previous = None;
    let mut preceding = HashMap::new();
    for (offset, item) in session.messages[start..].iter().enumerate() {
        if let Some((path, _, _)) = app
            .tool_analysis
            .completed_edits(session.id, std::slice::from_ref(item))
            .next()
        {
            previous = Some((start + offset, path));
        } else if let Some(edit) = previous
            && matches!(item.kind, ItemKind::Tool | ItemKind::Error)
        {
            preceding.insert(start + offset, edit);
        }
    }
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            entry.failed && (entry.time == 0 || Some(entry.time / 1000) == earliest)
        })
        .map(|(entry, e)| {
            let edit = if let Source::Message(index) = e.source {
                preceding.get(&index).map(|(i, path)| (*i, short(path)))
            } else {
                None
            };
            Candidate { entry, edit }
        })
        .collect()
}

impl Trace {
    fn recover_at(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.host.upgrade() else {
            return;
        };
        let ok = host.update(cx, |app, cx| {
            let Some(session) = self.current(app) else {
                return false;
            };
            if let Some(index) = index {
                if index < self.start || index >= session.messages.len() {
                    return false;
                }
                window.close_dialog(cx);
                app.open_handoff_at(self.session, index, window, cx);
            } else {
                let Some(reply) = previous_reply(session, self.start) else {
                    return false;
                };
                window.close_dialog(cx);
                app.branch_from_message(self.session, reply, window, cx);
            }
            true
        });
        if !ok {
            self.error = Some(label("review.preparation_changed").into());
            cx.notify();
        }
    }
    pub(super) fn diagnosis(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut body = v_flex()
            .gap_1()
            .w_full()
            .min_w_0()
            .child(div().font_semibold().child(label("workflow.trace_first")))
            .child(label("workflow.trace_first_hint"));
        for candidate in &self.suspects {
            let entry = &self.entries[candidate.entry];
            let source = entry.source.clone();
            let mut actions = h_flex().flex_wrap().gap_1().child(
                Button::new(("suspect-source", candidate.entry))
                    .small()
                    .ghost()
                    .label(label("workflow.trace_source"))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.navigate(&source, window, cx)),
                    ),
            );
            if let Some((index, path)) = &candidate.edit {
                let index = *index;
                actions = actions.child(
                    Button::new(("suspect-edit", candidate.entry))
                        .small()
                        .ghost()
                        .label(conduit::i18n::format(
                            "workflow.trace_prior",
                            &[("index", (index + 1).to_string()), ("path", path.clone())],
                        ))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.navigate(&Source::Message(index), window, cx)
                        })),
                );
            }
            if let Source::Message(index) = entry.source {
                actions = actions.child(
                    Button::new(("suspect-handoff", candidate.entry))
                        .small()
                        .ghost()
                        .label(label("workflow.handoff_here"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.recover_at(Some(index), window, cx)
                        })),
                );
            }
            body = body
                .child(div().text_color(rgb(palette().danger_text)).child(format!(
                    "{} · {}",
                    timestamp(entry.time),
                    entry.title
                )))
                .child(actions);
        }
        if self.host.upgrade().is_some_and(|host| {
            let app = host.read(cx);
            app.writable
                && self
                    .current(app)
                    .and_then(|s| previous_reply(s, self.start))
                    .is_some()
        }) {
            body = body.child(
                Button::new("suspect-fork")
                    .small()
                    .label(label("workflow.trace_fork"))
                    .on_click(cx.listener(|this, _, window, cx| this.recover_at(None, window, cx))),
            );
        }
        body.into_any_element()
    }
}
fn previous_reply(session: &SessionRecord, start: usize) -> Option<usize> {
    let reply = session
        .messages
        .get(..start)?
        .iter()
        .rposition(|m| m.kind == ItemKind::Assistant)?;
    let point = crate::branching::point_for_reply(session, reply).ok()?;
    (point.through == start).then_some(reply)
}
