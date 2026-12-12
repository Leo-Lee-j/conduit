use crate::app::{ConduitApp, ModelProvider, Provider, ProviderSource, Store, palette};
use gpui_kit::{
    App, AppContext as _, Bounds, Context, Entity, IntoElement, Modifiers, MouseButton,
    ParentElement, Render, Role, Styled, Subscription, TestAppContext, VisualTestContext, Window,
    WindowBounds, WindowOptions, assets::IconName as FullIconName, component::ThemeMode, div,
    point, px, rgb, size,
};
use std::time::Duration;

struct PetSettings {
    app: Entity<ConduitApp>,
    _subscription: Subscription,
}

impl PetSettings {
    fn new(app: Entity<ConduitApp>, cx: &mut Context<Self>) -> Self {
        Self {
            _subscription: cx.observe(&app, |_, _, cx| cx.notify()),
            app,
        }
    }
}

impl Render for PetSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .text_size(px(14.))
            .line_height(gpui_kit::relative(1.5))
            .p(px(16.))
            .bg(rgb(palette().canvas))
            .text_color(rgb(palette().text))
            .child(
                self.app
                    .read(cx)
                    .settings_encourager_content(self.app.clone()),
            )
    }
}

fn sample_store(configured: bool) -> Store {
    let mut store = Store::default();
    store.ui.encourager.enabled = true;
    store.providers.clear();
    if configured {
        store.providers.push(ModelProvider {
            id: "pet-test".into(),
            name: "Development API".into(),
            engine: Provider::Codex,
            base_url: "https://example.invalid/v1".into(),
            api_key_env: String::new(),
            protected_api_key: None,
            models: vec!["sample-chat-model".into(), "sample-chat-model-2".into()],
            source: ProviderSource::Local,
            model_metadata: vec![],
            claude_models: None,
        });
        store.ui.encourager.provider_id = Some("pet-test".into());
        store.ui.encourager.model = Some("sample-chat-model".into());
    }
    store
}

fn create_app(window: &mut Window, cx: &mut App, configured: bool) -> Entity<ConduitApp> {
    cx.new(|cx| {
        let mut app =
            ConduitApp::coding_fixture(window, cx, Ok(sample_store(configured)), false, false);
        // with_store imports cc-switch; keep this fixture independent of local accounts.
        app.store.providers = sample_store(configured).providers;
        app.ccs = Default::default();
        app.startup = None;
        app.writable = true;
        app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
        app
    })
}

fn draw(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.run_until_parked();
        cx.background_executor
            .advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.refresh();
            window.draw(cx).clear(cx);
        });
    }
}

fn click(cx: &mut VisualTestContext, role: Role, label: &str) {
    let center = cx.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|element| {
                element.visible() && element.role() == Some(role) && element.label() == Some(label)
            })
            .expect(label)
            .bounds()
            .center()
    });
    cx.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(center, MouseButton::Left, Modifiers::default());
    draw(cx);
}

fn click_provider(cx: &mut VisualTestContext, id: &'static str) {
    let center = cx.debug_bounds(id).expect(id).center();
    cx.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(center, MouseButton::Left, Modifiers::default());
    draw(cx);
}

#[gpui_kit::test]
fn desktop_pet_settings_fit_and_switches_preserve_configuration(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    cx.update(gpui_kit::init);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let output = slot.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let app = create_app(window, cx, true);
        *output.borrow_mut() = Some(app.clone());
        let content = cx.new(|cx| PetSettings::new(app, cx));
        gpui_kit::component::Root::new(content, window, cx)
    });
    let app = slot.borrow().as_ref().unwrap().clone();
    for width in [1100., 420.] {
        cx.simulate_resize(size(px(width), px(900.)));
        draw(cx);
        let card = cx.debug_bounds("programmer-encourager-settings").unwrap();
        assert_eq!(card.size.width, px(width - 32.));
        assert!(card.right() <= px(width));
        let switches = cx.update(|window, _| gpui_kit::base::test_support::snapshots(window));
        for (id, label) in [
            ("encourager-pet-row", "显示悬浮宠物"),
            ("encourager-context-row", "参考当前会话最近一轮"),
        ] {
            let row = cx.debug_bounds(id).expect(id);
            let toggle = switches
                .iter()
                .find(|element| {
                    element.role() == Some(Role::Switch) && element.label() == Some(label)
                })
                .expect(label)
                .bounds();
            assert_eq!(
                toggle.center().y,
                row.center().y,
                "{id} keeps its switch beside its label"
            );
            assert!(toggle.right() < row.right());
        }
        let mut left = None;
        for id in [
            "encourager-provider",
            "encourager-model",
            "encourager-persona-setting",
            "encourager-verbosity",
        ] {
            let control = cx.debug_bounds(id).expect(id);
            assert!(
                control.size.width <= px(288.),
                "{id} must have a readable width"
            );
            assert!(control.right() <= card.right(), "{id} must fit in the card");
            assert_eq!(control.size.height, px(32.));
            assert_eq!(*left.get_or_insert(control.left()), control.left());
        }
    }
    assert!(cx.debug_bounds("encourager-service-hint").is_none());
    click(cx, Role::Switch, "参考当前会话最近一轮");
    cx.update(|_, cx| assert!(app.read(cx).store.ui.encourager.include_context));
    click(cx, Role::Switch, "启用宠物功能");
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert!(!app.store.ui.encourager.enabled);
        assert_eq!(
            app.store.ui.encourager.provider_id.as_deref(),
            Some("pet-test")
        );
        assert!(app.store.ui.encourager.include_context);
    });
    // The disabled pet switch must not create a window.
    click(cx, Role::Switch, "显示悬浮宠物");
    cx.update(|_, cx| assert!(app.read(cx).encourager_pet_window.is_none()));
    click(cx, Role::Switch, "启用宠物功能");
    cx.update(|_, cx| {
        let app = app.read(cx);
        let choice = app
            .plugins
            .right_choices(false)
            .into_iter()
            .find(|choice| choice.id.as_str() == conduit::plugins::builtins::ENCOURAGER_VIEW)
            .unwrap();
        assert_eq!(choice.icon, FullIconName::Cat);
        assert!(choice.request.is_some());
    });
    cx.update(|_, cx| app.update(cx, |app, _| app.persistence.flush()));
}

// Selecting an existing service must populate models and persist subsequent choices.
#[gpui_kit::test]
fn desktop_pet_selects_existing_provider_and_model(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    cx.update(gpui_kit::init);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let output = slot.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let app = create_app(window, cx, true);
        app.update(cx, |app, _| {
            let mut imported = app.store.providers[0].clone();
            imported.id = "ccs:codex:pet-imported".into();
            imported.name = "Imported API".into();
            imported.models = vec!["imported-model".into()];
            imported.source = ProviderSource::Ccs {
                id: "pet-imported".into(),
                protected_route: None,
            };
            app.store.providers.push(imported);
            let mut claude = app.store.providers[0].clone();
            claude.id = "pet-claude".into();
            claude.engine = Provider::Claude;
            claude.models = vec!["claude-pet-model".into()];
            app.store.providers.push(claude);
            app.store.ui.encourager.provider_id = None;
            app.store.ui.encourager.model = None;
        });
        *output.borrow_mut() = Some(app.clone());
        let content = cx.new(|cx| PetSettings::new(app, cx));
        gpui_kit::component::Root::new(content, window, cx)
    });
    let app = slot.borrow().as_ref().unwrap().clone();
    cx.simulate_resize(size(px(1100.), px(900.)));
    draw(cx);
    click(
        cx,
        Role::ComboBox,
        conduit::i18n::text_static("encourager.setting.service"),
    );
    click_provider(cx, "encourager-provider-option-pet-test");
    cx.update(|_, cx| {
        let settings = &app.read(cx).store.ui.encourager;
        assert_eq!(settings.provider_id.as_deref(), Some("pet-test"));
        assert_eq!(settings.model.as_deref(), Some("sample-chat-model"));
    });
    click(
        cx,
        Role::ComboBox,
        conduit::i18n::text_static("encourager.setting.model"),
    );
    cx.simulate_input("sample-chat-model-2");
    draw(cx);
    cx.simulate_keystrokes("enter");
    draw(cx);
    cx.update(|_, cx| {
        assert_eq!(
            app.read(cx).store.ui.encourager.model.as_deref(),
            Some("sample-chat-model-2")
        );
    });
    // Reopening the same service must preserve the explicitly selected model.
    click(
        cx,
        Role::ComboBox,
        conduit::i18n::text_static("encourager.setting.service"),
    );
    click_provider(cx, "encourager-provider-option-pet-test");
    cx.update(|_, cx| {
        assert_eq!(
            app.read(cx).store.ui.encourager.model.as_deref(),
            Some("sample-chat-model-2")
        )
    });
    click(
        cx,
        Role::ComboBox,
        conduit::i18n::text_static("encourager.setting.service"),
    );
    // Searching the configuration source selects the underlying provider ID.
    cx.simulate_input("CC-SWITCH");
    draw(cx);
    assert!(
        cx.debug_bounds("encourager-provider-option-pet-test")
            .is_none()
    );
    assert!(
        cx.debug_bounds("encourager-provider-option-pet-claude")
            .is_none()
    );
    click_provider(cx, "encourager-provider-option-ccs:codex:pet-imported");
    cx.update(|_, cx| {
        let settings = &app.read(cx).store.ui.encourager;
        assert_eq!(
            settings.provider_id.as_deref(),
            Some("ccs:codex:pet-imported")
        );
        assert_eq!(settings.model.as_deref(), Some("imported-model"));
    });
    click(
        cx,
        Role::ComboBox,
        conduit::i18n::text_static("encourager.setting.model"),
    );
    cx.simulate_keystrokes("enter");
    draw(cx);
    click(
        cx,
        Role::ComboBox,
        conduit::i18n::text_static("encourager.setting.service"),
    );
    click_provider(cx, "encourager-provider-option-pet-test");
    cx.update(|_, cx| {
        assert_eq!(
            app.read(cx).store.ui.encourager.model.as_deref(),
            Some("sample-chat-model")
        );
    });
    click(
        cx,
        Role::ComboBox,
        conduit::i18n::text_static("encourager.setting.service"),
    );
    // A same-name service in another CLI remains independently selectable.
    cx.simulate_input("  cLaUdE development  ");
    draw(cx);
    assert!(
        cx.debug_bounds("encourager-provider-option-pet-test")
            .is_none()
    );
    click_provider(cx, "encourager-provider-option-pet-claude");
    cx.update(|_, cx| {
        let settings = &app.read(cx).store.ui.encourager;
        assert_eq!(settings.provider_id.as_deref(), Some("pet-claude"));
        assert_eq!(settings.model.as_deref(), Some("claude-pet-model"));
    });
    click(
        cx,
        Role::ComboBox,
        conduit::i18n::text_static("encourager.setting.service"),
    );
    cx.simulate_input("missing-service");
    draw(cx);
    assert!(cx.debug_bounds("encourager-provider-empty").is_some());
    cx.simulate_keystrokes("escape");
    draw(cx);
    cx.update(|_, cx| {
        assert_eq!(
            app.read(cx).store.ui.encourager.provider_id.as_deref(),
            Some("pet-claude")
        );
    });
    click(
        cx,
        Role::ComboBox,
        conduit::i18n::text_static("encourager.setting.service"),
    );
    // Escape clears the previous search; a parent refresh must not clear a new one.
    assert!(
        cx.debug_bounds("encourager-provider-option-pet-test")
            .is_some()
    );
    cx.simulate_input("CODEx development");
    draw(cx);
    cx.update(|_, cx| app.update(cx, |_, cx| cx.notify()));
    draw(cx);
    assert!(
        cx.debug_bounds("encourager-provider-option-pet-claude")
            .is_none()
    );
    cx.simulate_keystrokes("enter");
    draw(cx);
    cx.update(|_, cx| {
        let settings = &app.read(cx).store.ui.encourager;
        assert_eq!(settings.provider_id.as_deref(), Some("pet-test"));
        assert_eq!(settings.model.as_deref(), Some("sample-chat-model"));
        app.update(cx, |app, _| app.persistence.flush());
    });
    click(
        cx,
        Role::ComboBox,
        conduit::i18n::text_static("encourager.setting.service"),
    );
    cx.simulate_input("CC-SWITCH");
    draw(cx);
    // A menu opened while writable must not save after the app becomes read-only.
    cx.update(|_, cx| app.update(cx, |app, _| app.writable = false));
    click_provider(cx, "encourager-provider-option-ccs:codex:pet-imported");
    cx.update(|_, cx| {
        let settings = &app.read(cx).store.ui.encourager;
        assert_eq!(settings.provider_id.as_deref(), Some("pet-test"));
        assert_eq!(settings.model.as_deref(), Some("sample-chat-model"));
    });
}

/// Manually run on Windows to inspect the actual shared form with the GPU:
/// cargo test --features ui-tests --bin conduit desktop_pet_settings_native_snapshots -- --ignored --nocapture --test-threads=1
#[test]
#[ignore = "requires a real Windows desktop and GPU"]
fn desktop_pet_settings_native_snapshots() {
    let _locale = crate::test_support::chinese();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(|cx| {
            gpui_kit::init(cx);
            crate::app::install_theme_packs(cx);
            cx.spawn(async move |cx| {
                for (name, width, height, dark, configured) in [
                    ("dark-empty", 1000., 620., true, false),
                    ("dark-configured", 1000., 620., true, true),
                    ("light-configured", 1000., 620., false, true),
                    ("dark-narrow", 420., 800., true, true),
                    ("dark-providers", 1000., 620., true, true),
                    ("light-providers", 1000., 620., false, true),
                    ("narrow-providers", 420., 800., true, true),
                ] {
                    let handle = cx.update(|cx| {
                        cx.open_window(
                            WindowOptions {
                                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                                    point(px(100.), px(100.)),
                                    size(px(width), px(height)),
                                ))),
                                focus: false,
                                ..Default::default()
                            },
                            |window, cx| {
                                let app = create_app(window, cx, configured);
                                if name.ends_with("providers") {
                                    app.update(cx, |app, _| {
                                        let mut claude = app.store.providers[0].clone();
                                        claude.id = "pet-claude".into();
                                        claude.engine = Provider::Claude;
                                        app.store.providers.push(claude);
                                        let mut imported = app.store.providers[0].clone();
                                        imported.id = "ccs:codex:pet-imported".into();
                                        imported.source = ProviderSource::Ccs {
                                            id: "pet-imported".into(),
                                            protected_route: None,
                                        };
                                        app.store.providers.push(imported);
                                    });
                                }
                                // App initialization applies the stored theme;
                                // select this preview's mode afterward.
                                let ui = Store::default().ui;
                                crate::app::apply_theme(
                                    if dark {
                                        ThemeMode::Dark
                                    } else {
                                        ThemeMode::Light
                                    },
                                    &ui.light_theme,
                                    &ui.dark_theme,
                                    cx,
                                );
                                let view = cx.new(|cx| PetSettings::new(app, cx));
                                cx.new(|cx| gpui_kit::component::Root::new(view, window, cx))
                            },
                        )
                        .unwrap()
                    });
                    cx.background_executor()
                        .timer(Duration::from_millis(200))
                        .await;
                    if name.ends_with("providers") {
                        handle
                            .update(cx, |_, window, cx| {
                                window.defer(cx, move |window, cx| {
                                    window.refresh();
                                    window.draw(cx).clear(cx);
                                    let position = gpui_kit::base::test_support::snapshots(window)
                                        .into_iter()
                                        .find(|element| {
                                            element.role() == Some(Role::ComboBox)
                                                && element.label() == Some("模型服务")
                                        })
                                        .expect("provider select")
                                        .bounds()
                                        .center();
                                    window.dispatch_event(
                                        gpui_kit::PlatformInput::MouseDown(
                                            gpui_kit::MouseDownEvent {
                                                position,
                                                button: MouseButton::Left,
                                                click_count: 1,
                                                ..Default::default()
                                            },
                                        ),
                                        cx,
                                    );
                                    window.dispatch_event(
                                        gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                                            position,
                                            button: MouseButton::Left,
                                            click_count: 1,
                                            ..Default::default()
                                        }),
                                        cx,
                                    );
                                    window.draw(cx).clear(cx);
                                });
                            })
                            .unwrap();
                        cx.background_executor()
                            .timer(Duration::from_millis(250))
                            .await;
                    }
                    let saved = std::rc::Rc::new(std::cell::Cell::new(false));
                    let completed = saved.clone();
                    handle
                        .update(cx, |_, window, cx| {
                            // Rendering traverses Root again; release its typed
                            // update lease before drawing the shared settings view.
                            window.defer(cx, move |window, cx| {
                                assert_eq!(
                                    gpui_kit::component::Theme::global(cx).mode.is_dark(),
                                    dark
                                );
                                window.refresh();
                                window.draw(cx).clear(cx);
                                let image = window.render_to_image().unwrap();
                                std::fs::create_dir_all("target/pet-settings").unwrap();
                                image
                                    .save(format!("target/pet-settings/{name}.png"))
                                    .unwrap();
                                println!("saved {name}: {}x{}", image.width(), image.height());
                                completed.set(true);
                            });
                        })
                        .unwrap();
                    // Closing the only window quits GPUI before the next case.
                    // Keep these preview windows alive until every save finishes.
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                    assert!(saved.get(), "snapshot {name} was not saved");
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
}
