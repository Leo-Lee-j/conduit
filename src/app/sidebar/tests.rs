use super::{ConduitApp, TaskState, cache};
use gpui_kit::{Modifiers, MouseButton, TestAppContext, VisualTestContext, px, size};

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
}

#[gpui_kit::test]
fn workspace_title_opens_and_expands_then_collapses_without_switching_chat(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    for (nested, automatic) in [(false, false), (false, true), (true, false), (true, true)] {
        let (app, cx, root) = crate::app::queue::tests::fixture(
            cx,
            &format!("sidebar-workspace-activation-{nested}-{automatic}"),
        );
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.startup = None;
                app.writable = false;
                app.store.ui.auto_sort_workspaces = false;
                app.store.ui.auto_collapse_inactive_workspaces = automatic;
                app.store.ui.sessions_per_workspace = 1;
                if nested {
                    app.store.workspaces[0].path = root.join("project");
                    app.store.workspaces[1].path = root.join("project-2");
                }
                let workspace = &mut app.store.workspaces[1];
                workspace.sessions[0].created_at = 1;
                workspace.sessions[0].pinned = true;
                for id in [3, 4] {
                    let mut session = crate::app::tests::session();
                    session.id = id;
                    session.created_at = 10 - id;
                    workspace.sessions.push(session);
                }
                let path = workspace.path.clone();
                if !automatic {
                    app.set_workspace_collapsed(&path, true);
                }
                app.input
                    .update(cx, |input, cx| input.set_value("first draft", window, cx));
                app.refresh_sidebar();
                assert!(app.workspace_collapsed(&path));
                cx.notify();
            });
        });
        cx.simulate_resize(size(px(1000.), px(800.)));
        draw(cx);
        let click = |cx: &mut VisualTestContext, selector: &'static str| {
            let point = cx.debug_bounds(selector).unwrap().center();
            cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
            draw(cx);
        };
        click(cx, "workspace-name-1");
        assert!(cx.debug_bounds("session-row-2").is_some());
        assert!(cx.debug_bounds("session-row-3").is_some());
        assert!(cx.debug_bounds("session-row-4").is_none());
        cx.update(|_, cx| {
            let app = app.read(cx);
            assert_eq!(app.selected_workspace, Some(1));
            assert_eq!(app.selected_session, Some(2));
            assert!(!app.workspace_collapsed(&app.store.workspaces[1].path));
            assert!(
                !app.expanded_workspaces.contains(&1),
                "keep the normal session limit"
            );
            assert_eq!(app.drafts.get(&1).map(String::as_str), Some("first draft"));
        });
        click(cx, "session-title-3");
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.input
                    .update(cx, |input, cx| input.set_value("current draft", window, cx));
            });
        });
        click(cx, "workspace-name-1");
        assert!(cx.debug_bounds("session-row-3").is_none());
        cx.update(|_, cx| {
            let app = app.read(cx);
            assert!(app.workspace_collapsed(&app.store.workspaces[1].path));
            assert_eq!(
                app.selected_session,
                Some(3),
                "collapse must not reopen the default session"
            );
            assert_eq!(app.input.read(cx).value(), "current draft");
        });
        cx.simulate_keystrokes("enter");
        draw(cx);
        assert!(cx.debug_bounds("session-row-2").is_some());
        cx.update(|_, cx| {
            let app = app.read(cx);
            assert_eq!(app.selected_session, Some(2));
            assert!(!app.workspace_collapsed(&app.store.workspaces[1].path));
            assert_eq!(
                app.drafts.get(&3).map(String::as_str),
                Some("current draft")
            );
        });
        cx.simulate_keystrokes("enter");
        draw(cx);
        assert!(cx.debug_bounds("session-row-2").is_none());
        cx.update(|_, cx| assert_eq!(app.read(cx).selected_session, Some(2)));
    }
}

#[gpui_kit::test]
fn project_workspace_toggle_preserves_session_limits_and_selection(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "sidebar-project-toggle");
    let base = root.join("jupiter");
    let copy = root.join("jupiter-2");
    let outside = root.join("unrelated");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.writable = false;
            app.store.ui.auto_collapse_inactive_workspaces = false;
            app.store.ui.auto_sort_workspaces = false;
            app.store.ui.sessions_per_workspace = 2;
            app.expanded_workspaces.clear();
            app.store.workspaces[0].path = base.clone();
            app.store.workspaces[1].path = copy.clone();
            app.store.workspaces[0].sessions[0].pinned = true;
            for id in 3..=6 {
                let mut session = crate::app::tests::session();
                session.id = id;
                app.store.workspaces[0].sessions.push(session);
            }
            app.store.workspaces.push(crate::app::Workspace {
                path: outside.clone(),
                sessions: vec![],
            });
            app.input.update(cx, |input, cx| {
                input.set_value("keep my draft", window, cx);
            });
            app.refresh_sidebar();
            app.set_workspace_collapsed(&copy, true);
            app.set_workspace_collapsed(&outside, true);
            app.set_sidebar_project_expanded(&base, false, window, cx);
        });
    });
    cx.simulate_resize(size(px(1000.), px(800.)));
    draw(cx);
    let click = |cx: &mut VisualTestContext, selector: &'static str| {
        let point = cx.debug_bounds(selector).unwrap().center();
        cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
        draw(cx);
    };
    let visible = |app: &ConduitApp, path: &std::path::Path| {
        app.sidebar
            .rows
            .iter()
            .filter(|row| matches!(row, cache::Row::Session { path: p, .. } if p == path))
            .count()
    };
    click(cx, "project-expand-workspaces-0");
    assert!(cx.debug_bounds("project-collapse-workspaces-0").is_some());
    assert!(cx.debug_bounds("project-count-0").is_none());
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert!(app.sidebar.expanded_projects.contains(&base));
        assert!(!app.workspace_collapsed(&base));
        assert!(!app.workspace_collapsed(&copy));
        assert!(app.workspace_collapsed(&outside));
        assert_eq!(
            visible(app, &base),
            3,
            "pinned plus the normal recent limit"
        );
        assert_eq!(visible(app, &copy), 1);
        assert!(app.expanded_workspaces.is_empty());
        assert_eq!(app.selected_session, Some(1));
        assert_eq!(app.input.read(cx).value().to_string(), "keep my draft");
    });
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.set_sidebar_sessions_expanded(&base, true, window, cx);
        });
    });
    draw(cx);
    click(cx, "project-collapse-workspaces-0");
    assert!(cx.debug_bounds("project-expand-workspaces-0").is_some());
    assert!(cx.debug_bounds("workspace-item-0").is_some());
    assert!(cx.debug_bounds("workspace-item-1").is_some());
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert!(app.sidebar.expanded_projects.contains(&base));
        assert!(app.workspace_collapsed(&base));
        assert!(app.workspace_collapsed(&copy));
        assert_eq!(visible(app, &base), 0);
        assert_eq!(visible(app, &copy), 0);
        assert!(app.expanded_workspaces.contains(&0));
    });
    click(cx, "workspace-project-0");
    assert!(cx.debug_bounds("workspace-item-0").is_none());
    click(cx, "project-expand-workspaces-0");
    assert!(cx.debug_bounds("project-collapse-workspaces-0").is_some());
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert_eq!(
            visible(app, &base),
            5,
            "preserve an existing show-more choice"
        );
        assert_eq!(visible(app, &copy), 1);
        assert!(app.workspace_collapsed(&outside));
        assert_eq!(app.selected_workspace, Some(0));
        assert_eq!(app.selected_session, Some(1));
        assert_eq!(app.input.read(cx).value().to_string(), "keep my draft");
    });
}

#[gpui_kit::test]
fn project_groups_keep_nested_guides_and_keyboard_navigation_connected(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "sidebar-project-tree");
    let base = root.join("jupiter");
    let copy = root.join("jupiter-2");
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.writable = false;
            app.store.ui.auto_collapse_inactive_workspaces = false;
            app.store.ui.auto_sort_workspaces = false;
            for (workspace, path) in app.store.workspaces.iter_mut().zip([&base, &copy]) {
                workspace.path = path.clone();
                workspace.sessions[0].created_at = super::unix_now() - 100;
            }
            app.refresh_sidebar();
            assert!(matches!(
                &app.sidebar.rows[0],
                cache::Row::Project {
                    copies: 2,
                    count: 2,
                    ..
                }
            ));
            app.sidebar.scroll.set_offset(gpui_kit::point(px(0.), px(-4.)));
            assert!(matches!(app.sidebar.sticky_workspace(), Some((cache::Row::Project { .. }, _))));
            let workspace_offset = app.sidebar.rows[0].list_height(app.sidebar.rows.get(1)) + 4.;
            app.sidebar.scroll.set_offset(gpui_kit::point(px(0.), px(-workspace_offset)));
            assert!(matches!(app.sidebar.sticky_workspace(), Some((cache::Row::Workspace { path, .. }, _)) if path == base));
            app.sidebar.scroll.set_offset(gpui_kit::point(px(0.), px(0.)));
            cx.notify();
        })
    });
    cx.simulate_resize(size(px(1000.), px(800.)));
    draw(cx);
    let folder = cx.debug_bounds("project-folder-0").unwrap();
    let outer = [
        "project-guide-workspace-0",
        "project-guide-0-Day",
        "project-guide-session-1",
        "project-guide-workspace-1",
        "project-guide-1-Day",
        "project-guide-session-2",
    ]
    .map(|id| cx.debug_bounds(id).unwrap());
    for guide in outer {
        assert_eq!(guide.left(), folder.center().x);
    }
    for pair in outer.windows(2) {
        assert_eq!(pair[0].bottom(), pair[1].top());
    }
    let inner = cx.debug_bounds("session-guide-1").unwrap();
    assert_eq!(inner.left(), outer[0].left() + px(26.));
    assert_eq!(
        cx.debug_bounds("workspace-guide-0-Day").unwrap().bottom(),
        inner.top()
    );
    assert_eq!(
        cx.debug_bounds("session-title-1").unwrap().left(),
        cx.debug_bounds("workspace-name-0").unwrap().left()
    );
    assert_eq!(
        cx.debug_bounds("session-cli-1").unwrap().center().x,
        inner.left()
    );
    let workspace_folder = cx.debug_bounds("workspace-folder-0").unwrap();
    assert_eq!(workspace_folder.center().x, inner.left());
    assert_eq!(
        cx.debug_bounds("workspace-item-1").unwrap().top()
            - cx.debug_bounds("session-row-1").unwrap().bottom(),
        px(6.),
        "expanded workspace blocks get 4px of extra separation"
    );
    let point = workspace_folder.center();
    cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
    draw(cx);
    assert!(cx.debug_bounds("session-row-1").is_none());
    assert!(cx.debug_bounds("session-row-2").is_some());
    assert_eq!(
        cx.debug_bounds("workspace-item-1").unwrap().top()
            - cx.debug_bounds("workspace-item-0").unwrap().bottom(),
        px(2.),
        "collapsed workspaces retain compact spacing"
    );
    cx.update(|_, cx| assert_eq!(app.read(cx).selected_session, Some(1)));
    cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
    draw(cx);
    assert!(cx.debug_bounds("session-row-1").is_some());

    let header = cx.debug_bounds("project-folder-0").unwrap().center();
    cx.simulate_mouse_down(header, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(header, MouseButton::Left, Modifiers::default());
    draw(cx);
    assert!(cx.debug_bounds("session-row-1").is_none());
    cx.update(|_, cx| assert_eq!(app.read(cx).selected_session, Some(1)));
    cx.simulate_keystrokes("right");
    draw(cx);
    cx.simulate_keystrokes("right");
    cx.update(|_, cx| assert!(matches!(&app.read(cx).sidebar.keyboard_row, Some(cache::Row::Workspace { path, .. }) if path == &base)));
    cx.simulate_keystrokes("left");
    cx.simulate_keystrokes("left");
    cx.update(|_, cx| {
        assert!(matches!(
            &app.read(cx).sidebar.keyboard_row,
            Some(cache::Row::Project { .. })
        ))
    });
    cx.simulate_keystrokes("left");
    draw(cx);
    assert!(cx.debug_bounds("workspace-item-0").is_none());
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert!(cx.debug_bounds("workspace-item-0").is_some());
    assert!(
        cx.debug_bounds("session-row-1").is_none(),
        "child collapse is preserved"
    );
}

#[gpui_kit::test]
fn collapsed_projects_refresh_activity_and_reveal_task_selection(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "sidebar-project-activity");
    let base = root.join("jupiter");
    let copy = root.join("jupiter-2");
    std::fs::create_dir_all(&base).unwrap();
    std::fs::create_dir_all(&copy).unwrap();
    let sender = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.writable = false;
            app.store.ui.auto_collapse_inactive_workspaces = false;
            app.store.ui.auto_sort_workspaces = false;
            app.store.workspaces[0].path = base.clone();
            app.store.workspaces[1].path = copy.clone();
            app.input
                .update(cx, |input, cx| input.set_value("keep my draft", window, cx));
            app.refresh_sidebar();
            app.set_sidebar_project_expanded(&base, false, window, cx);
            app.set_workspace_collapsed(&copy, true);
            app.session_control.unread_completed.insert(2);
            assert!(app.refresh_sidebar());
            assert!(matches!(
                &app.sidebar.rows[0],
                cache::Row::Project {
                    activity: Some((2, false)),
                    ..
                }
            ));
            let sender = crate::app::queue::tests::running(app, 2);
            app.refresh_sidebar();
            assert!(matches!(
                &app.sidebar.rows[0],
                cache::Row::Project {
                    activity: Some((2, true)),
                    ..
                }
            ));
            assert_eq!(app.sidebar.rows.len(), 1);
            cx.notify();
            sender
        })
    });
    draw(cx);
    let card = cx.debug_bounds("workspace-active-task-2").unwrap().center();
    cx.simulate_mouse_down(card, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(card, MouseButton::Left, Modifiers::default());
    draw(cx);
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            assert_eq!(app.selected_session, Some(2));
            assert_eq!(
                app.drafts.get(&1).map(String::as_str),
                Some("keep my draft")
            );
            assert!(app.sidebar.expanded_projects.contains(&base));
            assert!(
                app.sidebar
                    .rows
                    .iter()
                    .any(|row| matches!(row, cache::Row::Session { id: 2, .. }))
            );
            app.set_sidebar_project_expanded(&base, false, window, cx);
            app.session_control.runs.clear();
            app.session_control.unread_completed.clear();
            app.refresh_sidebar();
            assert!(matches!(
                &app.sidebar.rows[0],
                cache::Row::Project { activity: None, .. }
            ));
            app.store.workspaces[0].path = root.join("unrelated");
            app.refresh_sidebar();
            assert!(
                !app.sidebar
                    .rows
                    .iter()
                    .any(|row| matches!(row, cache::Row::Project { .. }))
            );
            assert!(app.sidebar.expanded_projects.is_empty());
            assert!(app.sidebar.keyboard_row.as_ref().is_none_or(|focused| {
                app.sidebar
                    .rows
                    .iter()
                    .any(|row| row.same_identity(focused))
            }));
            cx.notify();
        })
    });
    drop(sender);
}

#[gpui_kit::test]
fn conversation_titles_stay_on_one_line_and_guides_join_through_expanded_content(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "sidebar-time-guides");
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let now = super::unix_now();
            app.startup = None;
            app.writable = false;
            app.store.ui.auto_collapse_inactive_workspaces = false;
            app.store.ui.auto_sort_workspaces = false;
            app.store.ui.sessions_per_workspace = 3;
            app.store.workspaces[0].sessions = (1..=12)
                .filter(|id| *id != 2)
                .map(|id| {
                    let mut session = crate::app::tests::session();
                    session.id = id;
                    session.title = if id == 1 {
                        "提交所有变更并推送，检查工作空间会话在单行标题下的时间对齐与长文本截断"
                            .repeat(3)
                    } else {
                        format!("会话 {id}")
                    };
                    session.created_at = if id <= 3 {
                        now - 22 * 3600 - id * 60
                    } else {
                        now - 3 * 24 * 3600 - id * 60
                    };
                    session
                })
                .collect();
            app.refresh_sidebar();
            cx.notify();
        })
    });
    for width in [850., 1280.] {
        cx.simulate_resize(size(px(width), px(750.)));
        draw(cx);
        let title = cx.debug_bounds("session-title-1").unwrap();
        let age = cx.debug_bounds("session-age-1").unwrap();
        let row = cx.debug_bounds("session-row-1").unwrap();
        assert_eq!(title.size.height, px(16.), "long titles stay on one line");
        assert_eq!(
            row.size.height,
            px(super::ROW_HEIGHT),
            "session rows stay compact"
        );
        assert_eq!(
            title.top(),
            age.top(),
            "time aligns with the single title line"
        );
        assert!(
            title.top() >= row.top() + px(2.) && title.bottom() <= row.bottom() - px(2.),
            "single-line titles keep vertical padding inside compact rows"
        );
        assert_eq!(age.size.height, px(16.), "relative time stays on one line");
        assert_eq!(age.right(), row.right() - px(8.));
        let short_title = cx.debug_bounds("session-title-3").unwrap();
        let short_age = cx.debug_bounds("session-age-3").unwrap();
        assert_eq!(short_title.top(), short_age.top());
        assert_eq!(age.right(), short_age.right());

        let folder = cx.debug_bounds("workspace-folder-0").unwrap();
        let mark = cx.debug_bounds("session-cli-1").unwrap();
        assert_eq!(
            mark.center().x,
            folder.center().x,
            "CLI mark sits on the folder axis"
        );
        assert_eq!(
            mark.top(),
            title.top(),
            "CLI mark aligns with the single title line"
        );
        assert_eq!(
            title.left(),
            cx.debug_bounds("workspace-name-0").unwrap().left()
        );
        let guides = [
            "workspace-guide-0-header",
            "workspace-guide-0-Day",
            "session-guide-1",
            "session-guide-3",
            "workspace-guide-0-Week",
            "session-guide-4",
            "workspace-guide-0-more",
        ]
        .map(|selector| cx.debug_bounds(selector).unwrap());
        assert_eq!(guides[0].top(), folder.bottom());
        for guide in guides {
            assert_eq!(
                guide.left(),
                folder.center().x,
                "guide follows the folder axis"
            );
            assert_eq!(guide.size.width, px(1.));
        }
        for pair in guides.windows(2) {
            assert_eq!(
                pair[0].bottom(),
                pair[1].top(),
                "guide crosses row and group gaps"
            );
        }
        let more = cx.debug_bounds("workspace-more-node-0").unwrap();
        assert_eq!(more.center().x, folder.center().x);
        assert_eq!(
            guides.last().unwrap().bottom(),
            more.top(),
            "guide ends at the hollow node rim"
        );
        assert_eq!(
            cx.debug_bounds("workspace-more-label-0").unwrap().left(),
            title.left()
        );
        assert!(
            guides.last().unwrap().bottom() < cx.debug_bounds("workspace-item-1").unwrap().top()
        );
        assert_eq!(
            cx.debug_bounds("workspace-item-1").unwrap().top()
                - cx.debug_bounds("workspace-more-0").unwrap().bottom(),
            px(6.),
            "show-more footers also separate expanded workspace blocks"
        );
    }

    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.set_sidebar_sessions_expanded(&root, true, window, cx);
            let index = app
                .sidebar
                .rows
                .iter()
                .position(|row| matches!(row, cache::Row::Session { id: 9, .. }))
                .unwrap();
            let y: f32 = app.sidebar.rows[..index]
                .iter()
                .enumerate()
                .map(|(index, row)| row.list_height(app.sidebar.rows.get(index + 1)))
                .sum();
            app.sidebar
                .scroll
                .set_offset(gpui_kit::point(px(0.), px(-y)));
            cx.notify();
        })
    });
    draw(cx);
    let ninth = cx.debug_bounds("session-guide-9").unwrap();
    let tenth = cx.debug_bounds("session-guide-10").unwrap();
    assert_eq!(
        ninth.bottom(),
        tenth.top(),
        "guide remains joined after virtual scrolling"
    );

    let folder = cx.debug_bounds("workspace-folder-0").unwrap().center();
    cx.simulate_mouse_down(folder, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(folder, MouseButton::Left, Modifiers::default());
    draw(cx);
    assert!(cx.debug_bounds("session-guide-9").is_none());
    assert!(cx.debug_bounds("workspace-guide-0-Day").is_none());
    assert_eq!(
        cx.debug_bounds("workspace-item-1").unwrap().top()
            - cx.debug_bounds("workspace-item-0").unwrap().bottom(),
        px(2.)
    );
    cx.update(|_, cx| assert_eq!(app.read(cx).selected_session, Some(1)));
}

#[gpui_kit::test]
fn activity_cards_refresh_status_switch_sessions_and_leave_room_for_projects(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = crate::app::queue::tests::fixture(cx, "sidebar-activity");
    let senders = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.writable = false;
            app.input.update(cx, |input, cx| {
                input.set_value("unfinished draft", window, cx)
            });
            let mut senders = Vec::new();
            for id in 1..=7 {
                if id > 2 {
                    let mut session = crate::app::tests::session();
                    session.id = id;
                    session.title = format!("Background conversation {id}");
                    app.store.workspaces[0].sessions.push(session);
                }
                senders.push(crate::app::queue::tests::running(app, id));
            }
            cx.notify();
            senders
        })
    });
    cx.simulate_resize(size(px(850.), px(500.)));
    draw(cx);
    let panel = cx.debug_bounds("sidebar-active-tasks").unwrap();
    assert!(panel.size.height <= px(250.));
    assert!(panel.bottom() < cx.debug_bounds("sidebar").unwrap().bottom() - px(100.));

    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.session_control.runs.retain(|id, _| *id <= 2);
            assert!(app.refresh_sidebar());
            let run = app.session_control.runs.get_mut(&2).unwrap();
            run.approvals.push(crate::protocol::Approval {
                id: "sidebar-approval".into(),
                title: "Run a command".into(),
                detail: String::new(),
                wire_id: serde_json::json!(1),
                input: serde_json::json!({}),
                allow_once: true,
                kind: crate::protocol::ApprovalKind::ClaudeTool,
            });
            assert_eq!(
                TaskState::new(&app.session_control.runs[&2]),
                TaskState::Approval
            );
            assert!(
                app.refresh_sidebar(),
                "approval changes invalidate the sidebar without transcript edits"
            );
            cx.notify();
        })
    });
    draw(cx);
    let card = cx.debug_bounds("workspace-active-task-2").unwrap();
    let click = card.center();
    cx.simulate_mouse_down(click, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(click, MouseButton::Left, Modifiers::default());
    draw(cx);
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert_eq!(app.selected_session, Some(2));
        assert_eq!(
            app.drafts.get(&1).map(String::as_str),
            Some("unfinished draft")
        );
    });
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.switch_sidebar_session(1, window, cx);
            senders[1]
                .send(crate::protocol::Event::Finished {
                    error: None,
                    cancelled: false,
                })
                .unwrap();
            app.poll_streams(window, cx);
            assert!(!app.session_control.runs.contains_key(&2));
            assert!(app.session_control.unread_completed.contains(&2));
            cx.notify();
        })
    });
    draw(cx);
    assert!(cx.debug_bounds("workspace-active-task-1").is_some());
    assert!(cx.debug_bounds("workspace-active-task-2").is_some());

    // The card stays visible even when the last running task has finished.
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            senders[0]
                .send(crate::protocol::Event::Finished {
                    error: None,
                    cancelled: false,
                })
                .unwrap();
            app.poll_streams(window, cx);
            assert!(app.session_control.runs.is_empty());
            assert!(!app.session_control.unread_completed.contains(&1));
            assert!(app.session_control.unread_completed.contains(&2));
        })
    });
    draw(cx);
    assert!(cx.debug_bounds("workspace-active-task-1").is_none());
    let card = cx.debug_bounds("workspace-active-task-2").unwrap().center();
    cx.simulate_mouse_down(card, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(card, MouseButton::Left, Modifiers::default());
    draw(cx);
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert_eq!(app.selected_session, Some(2));
        assert!(!app.session_control.unread_completed.contains(&2));
        assert!(
            app.session(2).is_some(),
            "reading only removes the card entry"
        );
        assert_eq!(
            app.drafts.get(&1).map(String::as_str),
            Some("unfinished draft")
        );
    });
    assert!(cx.debug_bounds("workspace-active-task-2").is_none());
    assert!(cx.debug_bounds("sidebar-active-tasks").is_none());
    assert!(cx.debug_bounds("sort-projects-by-activity").is_some());
    drop(senders);
}

#[gpui_kit::test]
fn time_groups_preserve_pinned_limits_and_roll_over_without_new_messages(cx: &mut TestAppContext) {
    use cache::{Row, SessionGroup};
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = crate::app::queue::tests::fixture(cx, "sidebar-groups");
    cx.update(|_, cx| {
        app.update(cx, |app, _| {
            let now = 10_000_020;
            let day = 24 * 60 * 60;
            app.startup = None;
            app.writable = false;
            app.store.ui.auto_collapse_inactive_workspaces = false;
            app.store.ui.sessions_per_workspace = 2;
            app.store.workspaces[0].sessions = [
                (1, now - 30 * day, true),
                (3, now - day + 30, false),
                (4, now - 3 * day, false),
                (5, now - 8 * day, false),
            ]
            .into_iter()
            .map(|(id, activity, pinned)| {
                let mut session = crate::app::tests::session();
                session.id = id;
                session.created_at = activity;
                session.pinned = pinned;
                session
            })
            .collect();
            let refresh = |app: &mut ConduitApp, time| {
                let inputs = cache::Inputs::new(app).at_time(time);
                app.sidebar
                    .refresh(&app.store, &app.session_control, &app.search_ui, inputs);
            };
            refresh(app, now);
            let path = app.store.workspaces[0].path.clone();
            let visible = |app: &ConduitApp| {
                app.sidebar
                    .rows
                    .iter()
                    .filter_map(|row| match row {
                        Row::Session { path: p, id } if p == &path => Some(*id),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            };
            let groups = |app: &ConduitApp| {
                app.sidebar
                    .rows
                    .iter()
                    .filter_map(|row| match row {
                        Row::Group { path: p, group } if p == &path => Some(*group),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(visible(app), vec![1, 3, 4]);
            assert_eq!(
                groups(app),
                vec![SessionGroup::Pinned, SessionGroup::Day, SessionGroup::Week]
            );
            app.expanded_workspaces.insert(0);
            refresh(app, now);
            assert_eq!(visible(app), vec![1, 3, 4, 5]);
            assert_eq!(
                groups(app),
                vec![
                    SessionGroup::Pinned,
                    SessionGroup::Day,
                    SessionGroup::Week,
                    SessionGroup::Older
                ]
            );
            refresh(app, now + 60);
            assert_eq!(
                groups(app),
                vec![
                    SessionGroup::Pinned,
                    SessionGroup::Week,
                    SessionGroup::Older
                ]
            );
            assert_eq!(visible(app), vec![1, 3, 4, 5]);
        })
    });
}

#[test]
fn workspace_background_keeps_tint_but_has_no_transparent_stops() {
    for base in [0x17212b, 0xf6f8fa] {
        let base = gpui_kit::rgb(base);
        for color in [0xff0000ff, 0xff008080, 0xff000000] {
            for opacity in [0.18, 0.24] {
                let tint = super::workspace_tint(Some(color), opacity).unwrap();
                let background = super::opaque_fading_background(tint, base);
                let value = serde_json::to_value(background).unwrap();
                assert_eq!(value["gradient_angle_or_pattern_height"], 90.);
                let [start, end]: [gpui_kit::LinearColorStop; 2] =
                    serde_json::from_value(value["colors"].clone()).unwrap();
                assert_eq!(start.color.a, 1.);
                assert_eq!(end.color.a, 1.);
                assert_eq!(start.percentage, 0.);
                assert_eq!(end.percentage, 1.);
                let expected: gpui_kit::Hsla = serde_json::from_value(
                    serde_json::to_value(gpui_kit::Hsla::from(base.blend(tint))).unwrap(),
                )
                .unwrap();
                let expected_base: gpui_kit::Hsla = serde_json::from_value(
                    serde_json::to_value(gpui_kit::Hsla::from(base)).unwrap(),
                )
                .unwrap();
                assert_eq!(start.color, expected);
                assert_eq!(end.color, expected_base);
            }
        }
    }
}

#[gpui_kit::test]
fn workspace_highlights_cover_guides_in_normal_and_sticky_headers(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "sidebar-opaque-workspace");
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.writable = false;
            app.store.ui.auto_collapse_inactive_workspaces = false;
            app.store.ui.auto_sort_workspaces = false;
            for (workspace, name) in app
                .store
                .workspaces
                .iter_mut()
                .zip(["project", "project-2"])
            {
                workspace.path = root.join(name);
                workspace.sessions[0].created_at = super::unix_now() - 100;
            }
            // Ensure there is real overflow so the virtual list keeps the sticky offset.
            app.store.workspaces[0].sessions.extend((3..=30).map(|id| {
                let mut session = crate::app::tests::session();
                session.id = id;
                session.created_at = super::unix_now() - 100;
                session
            }));
            app.expanded_workspaces.insert(0);
            app.refresh_sidebar();
            cx.notify();
        });
    });
    cx.simulate_resize(size(px(1000.), px(800.)));
    for mode in [
        gpui_kit::component::ThemeMode::Light,
        gpui_kit::component::ThemeMode::Dark,
    ] {
        cx.update(|_, cx| crate::app::apply_theme(mode, "Conduit Light", "Conduit Dark", cx));
        for color in [0xff0000ff, 0xff008080] {
            for sticky in [false, true] {
                cx.update(|_, cx| {
                    app.update(cx, |app, cx| {
                        let path = app.store.workspaces[0].path.clone();
                        app.store.ui.workspace_colors.insert(path, color);
                        let offset = if sticky {
                            app.sidebar.rows[0].list_height(app.sidebar.rows.get(1)) + 4.
                        } else {
                            0.
                        };
                        app.sidebar
                            .scroll
                            .set_offset(gpui_kit::point(px(0.), px(-offset)));
                        app.sidebar_view.update(cx, |_, cx| cx.notify());
                        cx.notify();
                    });
                });
                draw(cx);
                for hovered in [false, true] {
                    let row = cx.debug_bounds("workspace-item-0").unwrap();
                    let mouse = if hovered {
                        row.center()
                    } else {
                        gpui_kit::point(px(900.), px(700.))
                    };
                    cx.simulate_mouse_move(mouse, None, Modifiers::default());
                    draw(cx);
                    let row = cx.debug_bounds("workspace-item-0").unwrap();
                    let guide_ids: &[&str] = if sticky {
                        &["sticky-project-guide"]
                    } else {
                        &["workspace-guide-0-header", "project-guide-workspace-0"]
                    };
                    let guides: Vec<_> = guide_ids
                        .iter()
                        .map(|id| cx.debug_bounds(id).unwrap())
                        .collect();
                    cx.update(|window, _| {
                        let quads = window.painted_quads();
                        let scale = window.scale_factor();
                        // GPUI snaps painted edges to device pixels, unlike debug layout bounds.
                        let same_bounds = |painted: gpui_kit::Bounds<gpui_kit::ScaledPixels>, layout: gpui_kit::Bounds<gpui_kit::Pixels>| {
                            let layout = layout.scale(scale);
                            [(painted.left(), layout.left()), (painted.top(), layout.top()),
                             (painted.right(), layout.right()), (painted.bottom(), layout.bottom())]
                                .into_iter().all(|(a, b)| (a.0 - b.0).abs() <= 0.5)
                        };
                        let tint =
                            super::workspace_tint(Some(color), if hovered { 0.24 } else { 0.18 })
                                .unwrap();
                        let expected = super::opaque_fading_background(
                            tint,
                            gpui_kit::rgb(super::palette().sidebar_bg),
                        );
                        let row_quad = quads
                            .iter()
                            .position(|quad| {
                                same_bounds(quad.bounds, row) && quad.background == expected
                            })
                            .unwrap_or_else(|| panic!("workspace gradient is painted: mode={mode:?}, color={color:#x}, sticky={sticky}, hovered={hovered}"));
                        let value = serde_json::to_value(quads[row_quad].background).unwrap();
                        let stops: [gpui_kit::LinearColorStop; 2] =
                            serde_json::from_value(value["colors"].clone()).unwrap();
                        assert!(
                            stops.iter().all(|stop| stop.color.a == 1.),
                            "header must mask underlying guides"
                        );
                        for guide in guides {
                            let guide_quad = quads
                                .iter()
                                .position(|quad| same_bounds(quad.bounds, guide))
                                .expect("tree guide is still painted");
                            assert!(
                                guide_quad < row_quad,
                                "tree guides must be behind workspace highlights"
                            );
                        }
                    });
                }
            }
        }
    }
}
