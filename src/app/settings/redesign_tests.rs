//! Native settings redesign regressions: navigation must not mutate session state,
//! migrated search results must reveal real controls, and UI reset stays scoped.
//! Bounds are used only to deliver clicks, never as layout expectations.
// Explicit imports keep the GPUI test attribute out of the unqualified `test`
// namespace: its generated #[test] must resolve to Rust's built-in attribute.
use super::{navigation, search};
use crate::{
    app::ConduitApp,
    domain::Provider,
    providers::ModelChannel,
    store::{DEFAULT_UI_FONT_SIZE, Store},
};
use gpui_kit::Focusable;
use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, ElementId, Entity, Modifiers, MouseButton, Role, TestAppContext,
    VisualTestContext,
    base::test_support::{ElementSnapshot, snapshots},
    px, size,
};
use serde_json::Value;

fn fixture(cx: &mut TestAppContext, store: Store) -> (Entity<ConduitApp>, &mut VisualTestContext) {
    cx.update(gpui_kit::init);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let output = slot.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let mut app = ConduitApp::coding_fixture(window, cx, Ok(store), false, false);
            app.startup = None;
            app.writable = false;
            // Browsing this fixture must not discover installed CLIs or services.
            app.connection_settings.syncing = true;
            app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
            app
        });
        *output.borrow_mut() = Some(app.clone());
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = slot.borrow().as_ref().unwrap().clone();
    cx.simulate_resize(size(px(1400.), px(900.)));
    cx.update(|window, cx| app.update(cx, |app, cx| app.open_settings(window, cx)));
    draw(cx);
    (app, cx)
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
        // The pinned test platform has no frame loop. Deliver callbacks in
        // the same post-render order as Windows, including focus repair.
        if window.simulate_next_frame(cx) > 0 {
            let _ = window.draw(cx);
        }
    });
}

fn elements(cx: &mut VisualTestContext) -> Vec<ElementSnapshot> {
    cx.update(|window, _| snapshots(window))
}

fn control(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> ElementSnapshot {
    let id = id.into();
    cx.update(|window, _| window.find(id))
}

const NAV_SELECTORS: [&str; 12] = [
    "settings-nav-0",
    "settings-nav-1",
    "settings-nav-2",
    "settings-nav-3",
    "settings-nav-4",
    "settings-nav-5",
    "settings-nav-6",
    "settings-nav-7",
    "settings-nav-8",
    "settings-nav-9",
    "settings-nav-10",
    "settings-nav-11",
];
const DEFAULT_CHANNEL_SELECTORS: [&str; Provider::ALL.len()] = [
    "default-channel-0",
    "default-channel-1",
    "default-channel-2",
    "default-channel-3",
    "default-channel-4",
];

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    open_engine_picker_if_needed(cx, selector);
    let center = cx.debug_bounds(selector).expect(selector).center();
    cx.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(center, MouseButton::Left, Modifiers::default());
    draw(cx);
}

pub(in crate::app) fn open_engine_picker_if_needed(
    cx: &mut VisualTestContext,
    selector: &'static str,
) {
    if (selector.starts_with("settings-engine-") || selector.starts_with("extensions-engine-"))
        && cx.debug_bounds(selector).is_none()
        && let Some(picker) = cx.debug_bounds("management-engine-picker")
    {
        cx.simulate_mouse_down(picker.center(), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(picker.center(), MouseButton::Left, Modifiers::default());
        draw(cx);
    }
}

fn select_page(app: &Entity<ConduitApp>, cx: &mut VisualTestContext, page: usize) {
    cx.update(|window, cx| {
        app.update(cx, |app, cx| app.select_settings_page(page, window, cx));
    });
    draw(cx);
}

#[cfg(feature = "remote")]
#[gpui_kit::test]
fn network_settings_find_both_remote_roles_and_open_one_manager(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx) = fixture(cx, Store::default());
    let page = navigation::SettingsRoute::Network.index();
    select_page(&app, cx, page);
    assert!(cx.debug_bounds("network-proxy-configure").is_some());
    assert!(cx.debug_bounds("remote-manage-connections").is_some());
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            for query in ["Web 远控", "远程主机", "Tailscale"] {
                let result = app
                    .settings_search_matches(query)
                    .into_iter()
                    .find(|entry| entry.page == page && entry.group == Some(1))
                    .expect(query);
                app.open_settings_result(result, window, cx);
            }
            app.writable = true;
            cx.notify();
        });
    });
    draw(cx);
    assert!(cx.debug_bounds("network-proxy-configure").is_none());
    click(cx, "remote-manage-connections");
    assert!(cx.debug_bounds("remote-host-add").is_some());
    assert!(cx.debug_bounds("remote-tab-access").is_some());
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(cx.debug_bounds("remote-manage-connections").is_some());
}

fn query(app: &Entity<ConduitApp>, cx: &mut VisualTestContext, text: &str) {
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.settings_ui.search.update(cx, |input, cx| {
                input.set_value("", window, cx);
                input.focus(window, cx);
            });
            cx.notify();
        });
    });
    cx.simulate_input(text);
    draw(cx);
}

fn business_state(app: &Entity<ConduitApp>, cx: &mut VisualTestContext) -> Value {
    cx.update(|_, cx| {
        let app = app.read(cx);
        serde_json::json!({
            "store": serde_json::to_value(&app.store).unwrap(),
            "management_engine": app.connection_settings.engine,
            "new_session_engine": app.new_session_provider,
            "selected_workspace": app.selected_workspace,
            "selected_session": app.selected_session,
            "current_engine": app.selected_session
                .and_then(|id| app.session(id)).map(|session| session.provider),
            "pending_permission": app.pending_permission,
            "composer_draft": app.input.read(cx).value().to_string(),
        })
    })
}

/// Exercise real tab traversal, Button activation and native popup search.
/// Search highlights the first match, which is the matching parent category.
pub(in crate::app) fn keyboard_category(cx: &mut VisualTestContext, page: usize) {
    assert!(cx.debug_bounds("settings-category-selector").is_some());
    let mut focused = false;
    for _ in 0..64 {
        let button = control(cx, "settings-category-selector");
        assert!(
            button.visible(),
            "the text category selector must be available"
        );
        assert_ne!(
            button.disabled(),
            Some(true),
            "read-only mode may not disable browsing"
        );
        assert!(button.label().is_some_and(|label| !label.trim().is_empty()));
        if button.focused() == Some(true) {
            focused = true;
            break;
        }
        cx.simulate_keystrokes("tab");
        draw(cx);
    }
    assert!(
        focused,
        "the compact text category selector must be keyboard reachable"
    );
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert_eq!(
        control(cx, "settings-category-selector").expanded(),
        Some(true)
    );
    let title = conduit::i18n::source(navigation::PAGES[page].1);
    cx.simulate_input(title);
    draw(cx);
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert_eq!(
        control(cx, "settings-category-selector").expanded(),
        Some(false)
    );
}

#[gpui_kit::test]
fn settings_tree_children_and_breadcrumbs_preserve_business_state(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx) = fixture(cx, Store::default());
    select_page(&app, cx, 3);
    let before = business_state(&app, cx);
    // One flat list of pages: no expand toggles or child rows in the sidebar.
    assert!(cx.debug_bounds("settings-nav-8").is_some());
    assert!(cx.debug_bounds("settings-nav-expand-3").is_none());
    assert!(cx.debug_bounds("settings-nav-3-2").is_none());
    // Engine maintenance is part of the CLI page itself.
    assert!(cx.debug_bounds("settings-check-updates-0").is_some());
    // A direct link still focuses one section and offers the way back.
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.settings_ui.group = Some(2);
            cx.notify();
        })
    });
    draw(cx);
    assert!(cx.debug_bounds("settings-page-header").is_some());
    click(cx, "settings-breadcrumb-parent");
    assert_eq!(app.read_with(cx, |app, _| app.settings_ui.group), None);
    assert_eq!(business_state(&app, cx), before);

    // Former plugin sub-items are reachable from the plugin page.
    select_page(&app, cx, 11);
    assert!(control(cx, "run-configs-plugin-toggle").visible());
    assert_eq!(
        control(cx, "run-configs-plugin-toggle").disabled(),
        Some(true)
    );
    click(cx, "plugins-open-encourager");
    assert_eq!(app.read_with(cx, |app, _| app.settings_ui.group), Some(1));
    click(cx, "settings-breadcrumb-parent");
    assert_eq!(app.read_with(cx, |app, _| app.settings_ui.group), None);
    assert_eq!(business_state(&app, cx), before);
}

fn assert_target(cx: &mut VisualTestContext, page: usize, group: usize) {
    match (page, group) {
        (0, 2) => {
            let label = conduit::i18n::text_static("settings.appearance.auto_sort_workspaces");
            assert!(elements(cx).iter().any(|element| element.visible()
                && element.role() == Some(Role::Switch)
                && element.label() == Some(label)));
        }
        (10, 1) => {
            let permission = control(cx, "default-session-permission");
            assert!(
                permission.visible(),
                "permission search must reveal its actual picker"
            );
        }
        (10, 2) => {
            for key in [
                "settings.general.show_tool_calls",
                "settings.general.show_reasoning",
                "settings.general.collapse_reasoning",
                "settings.general.auto_collapse_question_history",
            ] {
                let label = conduit::i18n::text_static(key);
                assert!(
                    elements(cx).iter().any(|element| {
                        element.visible()
                            && element.role() == Some(Role::Switch)
                            && element.label() == Some(label)
                    }),
                    "display search must reveal the actual switch: {label}"
                );
            }
        }
        (10, 3) => {
            // An expanded native picker must exist. Its initial viewport position
            // depends on font size and is intentionally not a layout assertion.
            let model = control(cx, "naming-model-trigger");
            assert_eq!(model.role(), Some(Role::ComboBox));
            assert_eq!(
                model.disabled(),
                Some(true),
                "naming search must retain read-only guards"
            );
        }

        (1, 1) => {
            for selector in [
                "appearance-property-ui_font_family",
                "appearance-property-ui_font_size",
                "appearance-property-chat_font_size",
                "appearance-property-code_font_size",
            ] {
                assert!(
                    cx.debug_bounds(selector).is_some(),
                    "font search must reveal the actual typography control: {selector}"
                );
            }
            let font_picker = elements(cx)
                .into_iter()
                .find(|element| {
                    element.role() == Some(Role::ComboBox)
                        && element.label()
                            == Some(conduit::i18n::text_static(
                                "settings.appearance.application_interface_font",
                            ))
                })
                .expect("font search exposes the interface font picker");
            assert_eq!(font_picker.disabled(), Some(true));
        }
        _ => panic!("unrecognized regression target {page}/{group}"),
    }
}

#[gpui_kit::test]
fn settings_redesign_compact_readonly_categories_and_search_work_with_keyboard(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx) = fixture(cx, Store::default());
    let before = business_state(&app, cx);
    cx.simulate_resize(size(px(640.), px(500.)));
    draw(cx);
    keyboard_category(cx, 1);
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert_eq!(app.settings_ui.page, 1);
        assert!(!app.writable);
    });

    query(&app, cx, "自动命名");
    let result = control(cx, ("settings-search-result", 0_usize));
    assert_eq!(result.role(), Some(Role::Button));
    assert!(
        result
            .label()
            .is_some_and(|label| label.contains("自动命名")),
        "a search result with custom content must expose its localized target name"
    );
    assert!(cx.debug_bounds("settings-search-result-0").is_some());
    cx.simulate_keystrokes("enter");
    draw(cx);
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert_eq!(app.settings_ui.page, 10);
        assert_eq!(app.settings_ui.group, Some(3));
        assert!(app.settings_ui.naming_expanded);
        assert!(app.settings_ui.search.read(cx).value().is_empty());
        assert!(app.settings_ui.open && !app.writable);
    });
    assert_target(cx, 10, 3);
    assert_eq!(
        business_state(&app, cx),
        before,
        "read-only category/search navigation must not mutate preferences or sessions"
    );
}

#[gpui_kit::test]
fn settings_connection_tasks_keep_defaults_together_and_preferences_global(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx) = fixture(cx, Store::default());
    cx.update(|_, cx| {
        app.update(cx, |app, _| {
            app.writable = true;
            app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
        })
    });
    let before = business_state(&app, cx);
    click(cx, "settings-nav-3");
    let model_menu_label = "\u{6a21}\u{578b}\u{4e0e}\u{670d}\u{52a1}";
    assert!(
        cx.update(|window, _| snapshots(window).into_iter().any(|element| {
            element.visible()
                && element.role() == Some(Role::Button)
                && element.label() == Some(model_menu_label)
        })),
        "navigation must expose the Models and services page"
    );
    let engine = app.read_with(cx, |app, _| app.connection_settings.engine);
    assert!(control(cx, ("default-channel", engine as usize)).visible());
    assert!(cx.debug_bounds("settings-nav-8").is_some());
    assert!(!app.read_with(cx, |app, _| app.connection_settings.advanced));

    click(cx, "settings-add-service");
    cx.update(|window, cx| assert_eq!(window.active_dialog_count(cx), 2));
    cx.simulate_keystrokes("escape");
    draw(cx);
    cx.update(|window, cx| assert_eq!(window.active_dialog_count(cx), 1));
    assert!(control(cx, ("default-channel", engine as usize)).visible());

    click(cx, "settings-nav-8");
    app.read_with(cx, |app, _| {
        assert_eq!((app.settings_ui.page, app.settings_ui.group), (8, None));
        assert_eq!(
            navigation::SettingsRoute::from_index(app.settings_ui.page)
                .unwrap()
                .navigation_index(),
            8,
            "service management is its own page"
        );
    });
    assert!(cx.debug_bounds("service-default-summary").is_none());
    assert!(cx.debug_bounds("service-workbench").is_some());
    click(cx, "settings-nav-3");
    app.read_with(cx, |app, _| {
        assert_eq!((app.settings_ui.page, app.settings_ui.group), (3, None));
        assert_eq!(app.connection_settings.engine, engine);
    });
    assert!(control(cx, ("default-channel", engine as usize)).visible());

    click(cx, "settings-nav-10");
    assert!(control(cx, "default-session-permission").visible());
    for selector in [
        "settings-nav-10-1",
        "settings-nav-10-2",
        "settings-nav-10-3",
        "settings-nav-10-4",
        "settings-nav-10-5",
    ] {
        assert!(cx.debug_bounds(selector).is_none());
    }
    assert!(cx.debug_bounds("management-engines").is_none());
    assert!(cx.debug_bounds("management-engine-picker").is_none());
    for selector in DEFAULT_CHANNEL_SELECTORS {
        assert!(
            cx.debug_bounds(selector).is_none(),
            "global usage preferences do not duplicate connection defaults"
        );
    }
    assert_eq!(
        business_state(&app, cx),
        before,
        "browsing setup tasks must not change defaults or session state"
    );
}

#[gpui_kit::test]
fn settings_redesign_legacy_naming_route_and_migrated_search_reveal_real_targets(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx) = fixture(cx, Store::default());
    let before = business_state(&app, cx);
    // Numeric identities and visible-category mapping are separate contracts.
    // Button selection styling is not a pixel/snapshot expectation.
    for index in 0..navigation::PAGES.len() {
        let route = navigation::SettingsRoute::from_index(index).unwrap();
        assert_eq!(route.index(), index);
        assert_eq!(
            route.navigation_index(),
            match index {
                5 => 10,
                _ => index,
            }
        );
    }
    assert!(navigation::SettingsRoute::from_index(navigation::PAGES.len()).is_none());
    select_page(&app, cx, 5);
    assert!(
        cx.debug_bounds("settings-nav-5").is_none(),
        "legacy route 5 is not a visible category"
    );
    assert!(cx.debug_bounds("settings-nav-10").is_some());
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert_eq!(
            app.settings_ui.page, 5,
            "numeric route identity must stay compatible"
        );
        assert_eq!(
            navigation::SettingsRoute::from_index(app.settings_ui.page)
                .unwrap()
                .navigation_index(),
            10
        );
        assert!(app.settings_ui.group.is_none());
    });
    assert!(
        elements(cx).iter().any(|element| {
            element.visible()
                && element.role() == Some(Role::Switch)
                && element.label()
                    == Some(conduit::i18n::text_static(
                        "settings.defaults.automatic_naming",
                    ))
        }),
        "legacy route 5 must still render automatic naming, not session defaults"
    );

    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.settings_ui.naming_expanded = false;
            app.open_settings_result(
                search::SettingsResult {
                    page: 5,
                    group: Some(1),
                    title: "legacy naming model link".into(),
                    description: String::new(),
                    engine: None,
                    target: None,
                },
                window,
                cx,
            );
            assert_eq!((app.settings_ui.page, app.settings_ui.group), (10, Some(3)));
            assert!(
                app.settings_ui.naming_expanded,
                "a retained legacy naming search target must open the real disclosure"
            );
        });
    });
    draw(cx);
    assert_target(cx, 10, 3);

    for (text, page, group) in [
        ("自动将活跃工作空间排到前面", 0, 2),
        ("自动折叠非活跃工作空间", 0, 2),
        ("默认会话权限", 10, 1),
        ("工具调用", 10, 2),
        ("show_tool_calls", 10, 2),
        ("思考", 10, 2),
        ("问答", 10, 2),
        ("自动命名", 10, 3),
        ("重命名 标题", 10, 3),
        ("font", 1, 1),
        // Existing preview search entries must still reveal the typography controls.
        ("文字预览与恢复默认", 1, 1),
        ("预览界面 聊天 代码", 1, 1),
        ("reset 预览", 1, 1),
    ] {
        cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                // A prior disclosure may not hide a newly opened search target.
                app.settings_ui.naming_expanded = false;
                cx.notify();
            });
        });
        query(&app, cx, text);
        cx.update(|_, cx| {
            let app = app.read(cx);
            let result = app
                .settings_search_matches(text)
                .into_iter()
                .next()
                .unwrap_or_else(|| panic!("legacy search alias {text:?} stopped matching"));
            assert_eq!(
                (result.page, result.group),
                (page, Some(group)),
                "the first result for {text:?} must point at the migrated group"
            );
        });
        click(cx, "settings-search-result-0");
        cx.update(|_, cx| {
            let app = app.read(cx);
            assert_eq!(
                (app.settings_ui.page, app.settings_ui.group),
                (page, Some(group))
            );
            assert!(app.settings_ui.search.read(cx).value().is_empty());
        });
        assert_target(cx, page, group);
    }
    assert_eq!(
        business_state(&app, cx),
        before,
        "compatibility routes and unqualified search may change navigation, never business state"
    );

    // Qualified default-engine search intentionally changes only the management
    // browsing engine. It must not rewrite defaults or the current session engine.
    for engine in Provider::ALL {
        let text = cx.update(|_, cx| {
            app.read(cx)
                .settings_search_matches(engine.label())
                .into_iter()
                .find(|result| {
                    result.page == 10 && result.group == Some(0) && result.engine == Some(engine)
                })
                .unwrap_or_else(|| panic!("missing explicit {engine:?} defaults search target"))
                .title
        });
        query(&app, cx, &text);
        cx.update(|_, cx| {
            let result = app
                .read(cx)
                .settings_search_matches(&text)
                .into_iter()
                .next()
                .unwrap();
            assert_eq!(
                (result.page, result.group, result.engine),
                (10, Some(0), Some(engine))
            );
        });
        click(cx, "settings-search-result-0");
        cx.update(|_, cx| {
            let app = app.read(cx);
            assert_eq!((app.settings_ui.page, app.settings_ui.group), (10, Some(0)));
            assert_eq!(app.connection_settings.engine, engine);
        });
        let channel = control(cx, ("default-channel", engine as usize));
        assert!(
            channel.visible(),
            "engine search must reveal the actual default-service picker"
        );
        for other in Provider::ALL {
            let present = cx
                .debug_bounds(DEFAULT_CHANNEL_SELECTORS[other as usize])
                .is_some();
            assert_eq!(
                present,
                other == engine,
                "group 0 shows only the selected engine's defaults"
            );
        }
        let mut expected = before.clone();
        expected["management_engine"] = serde_json::json!(engine);
        assert_eq!(
            business_state(&app, cx),
            expected,
            "explicit engine search is browsing, not a default/current-session mutation"
        );
    }
}

#[gpui_kit::test]
fn settings_redesign_resize_and_categories_preserve_engines_and_pending_draft_entities(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let mut store = Store::default();
    let mut session = crate::app::tests::session();
    session.provider = Provider::Claude;
    session.model = Some("current-session-model".into());
    store.workspaces.push(crate::domain::Workspace {
        path: std::env::temp_dir(),
        sessions: vec![session],
    });
    for engine in Provider::ALL {
        store.session_defaults.insert(
            engine,
            crate::store::SessionDefaults {
                channel: ModelChannel::Cli,
                model: Some(format!("engine-{}-new-session-default", engine as usize)),
            },
        );
    }
    let (app, cx) = fixture(cx, store);
    let (input, search) = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.connection_settings.engine = Provider::Codex;
            app.new_session_provider = Provider::OpenCode;
            app.selected_workspace = Some(0);
            app.selected_session = Some(1);
            assert_eq!(app.session(1).unwrap().provider, Provider::Claude);
            app.input.update(cx, |input, cx| {
                input.set_value("unsent settings QA draft", window, cx)
            });
            cx.notify();
            (app.input.clone(), app.settings_ui.search.clone())
        })
    });
    draw(cx);
    let before = business_state(&app, cx);

    for (width, height, page, compact) in [
        (640., 500., 10, true),
        (1400., 900., 1, false),
        (640., 500., 3, true),
        (1400., 900., 10, false),
    ] {
        cx.simulate_resize(size(px(width), px(height)));
        draw(cx);
        if compact {
            keyboard_category(cx, page);
        } else {
            click(cx, NAV_SELECTORS[page]);
        }
        cx.update(|_, cx| {
            let app = app.read(cx);
            assert_eq!(app.settings_ui.page, page);
            assert_eq!(
                app.input.entity_id(),
                input.entity_id(),
                "responsive navigation may not replace an input with an in-progress draft"
            );
            assert_eq!(
                app.settings_ui.search.entity_id(),
                search.entity_id(),
                "responsive navigation must retain the search input entity"
            );
        });
        assert_eq!(
            business_state(&app, cx),
            before,
            "resizing and category navigation must preserve current/default engines and drafts"
        );
    }

    query(&app, cx, "自动命名");
    let search_range = cx.update(|_, cx| app.read(cx).settings_ui.search.read(cx).selected_range());
    for (width, height) in [(1400., 900.), (640., 500.), (1400., 900.)] {
        cx.simulate_resize(size(px(width), px(height)));
        draw(cx);
        cx.update(|window, cx| {
            let app = app.read(cx);
            assert_eq!(app.settings_ui.search.entity_id(), search.entity_id());
            assert!(
                app.settings_ui
                    .search
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window),
                "a retained search editor may not lose focus during reflow"
            );
            assert_eq!(
                app.settings_ui.search.read(cx).selected_range(),
                search_range
            );
            assert_eq!(
                app.settings_ui.search.read(cx).value().as_str(),
                "自动命名",
                "a layout change must not discard a search in progress"
            );
        });
        assert!(cx.debug_bounds("settings-search-result-0").is_some());
        assert_eq!(business_state(&app, cx), before);
    }

    // Browsing a different engine must carry across management pages while
    // preserving saved defaults, the active session, and the unsent draft.
    select_page(&app, cx, 3);
    click(cx, "settings-engine-2");
    let mut browsed = before.clone();
    browsed["management_engine"] = serde_json::to_value(Provider::OpenCode).unwrap();
    for page in [8, 10, 4, 9] {
        select_page(&app, cx, page);
        app.read_with(cx, |app, _| {
            assert_eq!(app.connection_settings.engine, Provider::OpenCode);
            assert_eq!(app.extensions_ui.engine, Provider::OpenCode);
        });
        assert_eq!(business_state(&app, cx), browsed);
    }
    click(cx, "extensions-engine-1");
    for page in [4, 3, 8, 10] {
        select_page(&app, cx, page);
        app.read_with(cx, |app, _| {
            assert_eq!(app.connection_settings.engine, Provider::Codex);
            assert_eq!(app.extensions_ui.engine, Provider::Codex);
        });
        assert_eq!(business_state(&app, cx), before);
    }
}

#[gpui_kit::test]
fn settings_redesign_ui_font_reset_does_not_reset_chat_or_code_preferences(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx) = fixture(cx, Store::default());
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.store.ui.ui_font_family = Some("Segoe UI".into());
            app.store.ui.ui_font_size = DEFAULT_UI_FONT_SIZE + 4.;
            app.store.ui.chat_font_family = Some("Segoe UI".into());
            app.store.ui.chat_font_size = 18.;
            app.store.ui.chat_line_height = 1.8;
            app.store.ui.code_font_family = Some("Consolas".into());
            app.store.ui.code_font_size = 16.;
            app.store.ui.code_copy_button = false;
            app.store.ui.code_syntax_highlight = false;
            app.store.ui.code_line_numbers = true;
            app.select_settings_page(1, window, cx);
            app.settings_ui.group = Some(1);
            cx.notify();
        });
    });
    draw(cx);
    let readonly = business_state(&app, cx);
    click(cx, "appearance-reset-group-1");
    assert_eq!(
        business_state(&app, cx),
        readonly,
        "read-only UI reset must remain guarded"
    );
    let before = cx.update(|_, cx| serde_json::to_value(&app.read(cx).store.ui).unwrap());
    let mut expected = before;
    expected["ui_font_family"] = Value::Null;
    expected["ui_font_size"] = serde_json::json!(DEFAULT_UI_FONT_SIZE);
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.writable = true;
            cx.notify();
        })
    });
    draw(cx);
    click(cx, "appearance-reset-group-1");
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert_eq!(
            serde_json::to_value(&app.store.ui).unwrap(),
            expected,
            "Interface group reset must preserve chat/code typography"
        );
    });
}

#[gpui_kit::test]
fn settings_usage_preferences_reveal_secondary_tasks_and_save_visible_switches(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx) = fixture(cx, Store::default());
    cx.update(|_, cx| cx.set_reduce_motion(true));
    select_page(&app, cx, 10);
    assert!(control(cx, "preferences-show-tools").visible());
    assert_eq!(control(cx, "preferences-show-tools").disabled(), Some(true));
    let before = business_state(&app, cx);
    // Naming lives on the same page instead of behind a navigation child.
    assert!(cx.debug_bounds("settings-nav-10-3").is_none());
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.settings_ui.group = Some(3);
            cx.notify();
        })
    });
    draw(cx);
    assert!(control(cx, "preferences-auto-rename").visible());
    assert_eq!(
        control(cx, "preferences-auto-rename").disabled(),
        Some(true)
    );
    assert_eq!(business_state(&app, cx), before);
    click(cx, "settings-breadcrumb-parent");

    let was_visible = app.read_with(cx, |app, _| app.store.ui.show_tool_calls);
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.writable = true;
            cx.notify();
        });
    });
    draw(cx);
    let switch = control(cx, "preferences-show-tools");
    assert!(!switch.disabled().unwrap_or(false));
    cx.simulate_mouse_down(
        switch.bounds().center(),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_up(
        switch.bounds().center(),
        MouseButton::Left,
        Modifiers::default(),
    );
    draw(cx);
    assert_eq!(
        app.read_with(cx, |app, _| app.store.ui.show_tool_calls),
        !was_visible
    );

    // Legacy search groups bypass the collapsed overview and reveal real fields.
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.open_settings_result(
                search::SettingsResult {
                    page: 10,
                    group: Some(5),
                    title: "archive policy".into(),
                    description: String::new(),
                    engine: None,
                    target: None,
                },
                window,
                cx,
            );
        });
    });
    draw(cx);
    assert!(control(cx, "session-auto-archive-enabled").visible());
    assert!(control(cx, "session-auto-archive-days").visible());
    assert!(cx.debug_bounds("preferences-archive-heading").is_none());
}
