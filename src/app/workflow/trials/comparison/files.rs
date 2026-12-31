//! Read both sides against one baseline, loading patches only for the selected path.
use super::*;

struct Files {
    sides: [Side; 2],
    lists: [Result<git::Comparison, String>; 2],
    paths: Vec<String>,
    selected: usize,
    views: [Option<Entity<GitDiffDialog>>; 2],
}

impl Compare {
    pub(super) fn open_files(
        &mut self,
        kind: git::ComparisonKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = self.host.upgrade() else {
            return;
        };
        let Some(plan) = host
            .read(cx)
            .store
            .workflow
            .trials
            .iter()
            .find(|p| p.id == self.id)
            .cloned()
        else {
            return;
        };
        let requests: [_; 2] = std::array::from_fn(|i| {
            self.data[i]
                .as_ref()
                .ok_or_else(changed)
                .and_then(|r| r.as_ref().map_err(Clone::clone))
                .map(|diff| (plan.sides[i].path.clone(), diff.request(&plan.base, kind)))
        });
        let token = self.cancel.clone();
        let title = label(if kind == git::ComparisonKind::Branches {
            "workflow.trial_commits"
        } else {
            "workflow.trial_files"
        });
        let view = cx.new(|cx| {
            cx.spawn_in(window, async move |this, cx| {
                let cancel = token.clone();
                let lists = cx
                    .background_executor()
                    .spawn(async move {
                        requests.map(|request| {
                            request.and_then(|(path, request)| {
                                git::load_comparison(&path, request, &cancel)
                                    .map_err(|e| e.to_string())
                            })
                        })
                    })
                    .await;
                let _ = this.update_in(cx, |view: &mut Files, window, cx| {
                    view.lists = lists;
                    view.paths = view
                        .lists
                        .iter()
                        .filter_map(|v| v.as_ref().ok())
                        .flat_map(|v| v.files.iter().map(|file| file.path.clone()))
                        .collect::<std::collections::BTreeSet<_>>()
                        .into_iter()
                        .collect();
                    view.select(0, window, cx);
                });
            })
            .detach();
            Files {
                sides: plan.sides,
                lists: std::array::from_fn(|_| Err(label("workflow.trial_loading").into())),
                paths: vec![],
                selected: 0,
                views: [None, None],
            }
        });
        window.open_dialog(cx, move |dialog, window, _| {
            let view = view.clone();
            dialog
                .title(title)
                .w((window.viewport_size().width - px(48.)).clamp(px(0.), px(1650.)))
                .content(move |body, window, _| {
                    body.child(
                        div()
                            .h((window.viewport_size().height - px(180.)).max(px(180.)))
                            .child(view.clone()),
                    )
                })
        });
    }
}

impl Files {
    fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = index;
        self.views = std::array::from_fn(|i| {
            let path = self.paths.get(index)?;
            let list = self.lists[i].as_ref().ok()?;
            let file = list.files.iter().find(|file| &file.path == path)?.clone();
            Some(cx.new(|cx| {
                let mut diff = GitDiffDialog::new_source(
                    self.sides[i].path.clone(),
                    file,
                    Some(list.request.clone()),
                    window,
                    cx,
                );
                diff.embedded = true;
                diff
            }))
        });
        cx.notify();
    }
}

impl Render for Files {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let owner = cx.weak_entity();
        let mut body = v_flex().size_full().gap_2();
        if let Some(current) = self.paths.get(self.selected) {
            let paths = self.paths.clone();
            let selected = self.selected;
            body = body.child(
                ChoicePicker::new("trial-file")
                    .label(format!("{}/{} · {current}", selected + 1, paths.len()))
                    .choices(move |mut menu, _, _| {
                        for (idx, file) in paths.iter().enumerate() {
                            let owner = owner.clone();
                            menu = menu.item(
                                ChoiceItem::new(file.clone())
                                    .checked(idx == selected)
                                    .on_select(move |window, cx| {
                                        let _ = owner
                                            .update(cx, |files, cx| files.select(idx, window, cx));
                                    }),
                            );
                        }
                        menu
                    }),
            );
        }
        let columns = if window.viewport_size().width < px(960.) {
            v_flex()
        } else {
            h_flex()
        };
        body.child(columns.flex_1().min_h_0().gap_2().children((0..2).map(|i| {
            let side = &self.sides[i];
            let mut column = v_flex()
                .id(("trial-diff-column", i))
                .flex_1()
                .min_h_0()
                .min_w_0()
                .gap_1()
                .child(div().font_semibold().child(format!(
                    "{} · {}",
                    side.engine.label(),
                    side.branch
                )));
            if let Some(view) = &self.views[i] {
                column = column.child(div().flex_1().min_h_0().child(view.clone()));
            } else {
                column = column.child(
                    self.lists[i]
                        .as_ref()
                        .err()
                        .cloned()
                        .unwrap_or_else(|| label("workflow.trial_clean").into()),
                );
            }
            column
        })))
    }
}
