use super::*;
use crate::run_configs::cargo::{CargoConfig, CargoTarget};
use crate::run_configs::{NodeManager, PyTarget, Template, parse_env};

#[cfg(all(test, feature = "ui-tests"))]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Command,
    Node,
    CargoBin,
    CargoExample,
    Maven,
    Gradle,
    Jar,
    PythonScript,
    PythonModule,
    PythonEntry,
}

impl Kind {
    const ALL: [Self; 10] = [
        Self::Command,
        Self::Node,
        Self::CargoBin,
        Self::CargoExample,
        Self::Maven,
        Self::Gradle,
        Self::Jar,
        Self::PythonScript,
        Self::PythonModule,
        Self::PythonEntry,
    ];

    fn label(self) -> &'static str {
        label(match self {
            Self::Command => "run_configs.command",
            Self::Node => "run_configs.node",
            Self::CargoBin => "run_configs.cargo_bin",
            Self::CargoExample => "run_configs.cargo_example",
            Self::Maven => "run_configs.maven",
            Self::Gradle => "run_configs.gradle",
            Self::Jar => "run_configs.jar",
            Self::PythonScript => "run_configs.python_script",
            Self::PythonModule => "run_configs.python_module",
            Self::PythonEntry => "run_configs.python_entry",
        })
    }

    fn target(self) -> &'static str {
        label(match self {
            Self::Command => "run_configs.program",
            Self::Node => "run_configs.script",
            Self::CargoBin | Self::CargoExample => "run_configs.cargo_target",
            Self::Maven => "run_configs.goals",
            Self::Gradle => "run_configs.task",
            Self::Jar => "run_configs.jar_path",
            Self::PythonScript => "run_configs.script_path",
            Self::PythonModule => "run_configs.module",
            Self::PythonEntry => "run_configs.entry_point",
        })
    }

    fn java(self) -> bool {
        matches!(self, Self::Maven | Self::Gradle | Self::Jar)
    }
    fn cargo(self) -> bool {
        matches!(self, Self::CargoBin | Self::CargoExample)
    }
    fn python(self) -> bool {
        matches!(
            self,
            Self::PythonScript | Self::PythonModule | Self::PythonEntry
        )
    }
}

pub(super) fn new_config(workspace: PathBuf) -> RunConfig {
    RunConfig {
        id: 0,
        workspace,
        name: String::new(),
        cwd: String::new(),
        env: Vec::new(),
        ready: None,
        template: Template::Command {
            program: String::new(),
            args: Vec::new(),
        },
    }
}

struct Editor {
    app: WeakEntity<ConduitApp>,
    workspace: PathBuf,
    id: u64,
    candidate_key: Option<Key>,
    kind: Kind,
    manager: NodeManager,
    name: Entity<InputState>,
    target: Entity<InputState>,
    cwd: Entity<InputState>,
    app_cwd: Entity<InputState>,
    interpreter: Entity<InputState>,
    cargo_manifest: Entity<InputState>,
    cargo_package: Entity<InputState>,
    cargo_features: Entity<InputState>,
    cargo_profile: Entity<InputState>,
    cargo_no_defaults: bool,
    ready: Entity<InputState>,
    profiles: Entity<InputState>,
    args: Entity<TextareaState>,
    jvm: Entity<TextareaState>,
    env: Entity<TextareaState>,
    original_env: Vec<(String, String)>,
    suggested_profiles: Vec<String>,
    advanced: bool,
    error: Option<String>,
}

impl ConduitApp {
    pub(super) fn open_run_editor(
        &mut self,
        config: RunConfig,
        profiles: Vec<String>,
        candidate_key: Option<Key>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.run_scope(&config.workspace) {
            return;
        }
        let title = label(if config.id == 0 {
            "run_configs.add"
        } else {
            "run_configs.edit"
        });
        let app = cx.entity().downgrade();
        let delete = (config.id != 0).then(|| (config.workspace.clone(), config.id));
        let editor =
            cx.new(|cx| Editor::new(app.clone(), config, profiles, candidate_key, window, cx));
        let save = editor.clone();
        window.open_dialog(cx, move |dialog, window, _| {
            let save = save.clone();
            let editor = editor.clone();
            let app = app.clone();
            dialog
                .title(title)
                .overlay_closable(false)
                .w(px(
                    (f32::from(window.viewport_size().width) - 48.).clamp(280., 600.)
                ))
                .footer(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .when_some(delete.clone(), |row, (workspace, id)| {
                            row.child(
                                Button::new("run-editor-delete")
                                    .ghost()
                                    .label(label("run_configs.delete"))
                                    .on_click(move |_, window, cx| {
                                        if let Some(app) = app.upgrade() {
                                            app.update(cx, |app, cx| {
                                                app.confirm_delete_run(
                                                    &workspace, id, true, window, cx,
                                                )
                                            });
                                        }
                                    }),
                            )
                        })
                        .child(
                            Button::new("run-editor-cancel")
                                .outline()
                                .label(label("run_configs.cancel"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("run-editor-save")
                                .primary()
                                .label(label("run_configs.save"))
                                .debug_selector(|| "run-editor-save".into())
                                .on_click(move |_, window, cx| {
                                    if save.update(cx, |editor, cx| editor.save(cx)) {
                                        window.close_dialog(cx);
                                    }
                                }),
                        ),
                )
                .content(move |content, _, _| content.child(editor.clone()))
        });
    }
}

impl Editor {
    fn new(
        app: WeakEntity<ConduitApp>,
        config: RunConfig,
        suggested_profiles: Vec<String>,
        candidate_key: Option<Key>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut manager = NodeManager::default();
        let mut interpreter = String::new();
        let mut jvm = Vec::new();
        let mut profiles = Vec::new();
        let mut advanced = false;
        let mut app_cwd = None;
        let mut cargo_manifest = "Cargo.toml".to_owned();
        let mut cargo_package = String::new();
        let mut cargo_features = Vec::new();
        let mut cargo_profile = String::new();
        let mut cargo_no_defaults = false;
        let (kind, target, args) = match config.template {
            Template::Cargo(config) => {
                cargo_manifest = config.manifest;
                cargo_package = config.package.unwrap_or_default();
                cargo_features = config.features;
                cargo_profile = config.profile.unwrap_or_default();
                cargo_no_defaults = config.no_default_features;
                let (kind, target) = match config.target {
                    CargoTarget::Bin(name) => (Kind::CargoBin, name),
                    CargoTarget::Example(name) => (Kind::CargoExample, name),
                };
                (kind, target, config.args)
            }
            Template::Command { program, args } => (Kind::Command, program, args),
            Template::NodeScript {
                manager: saved,
                script,
                args,
            } => {
                manager = saved;
                (Kind::Node, script, args)
            }
            Template::Maven {
                goals,
                jvm_args,
                profiles: saved,
                app_args,
                app_cwd: saved_cwd,
            } => {
                jvm = jvm_args;
                profiles = saved;
                advanced = saved_cwd.is_some();
                app_cwd = saved_cwd;
                (Kind::Maven, goals.join(" "), app_args)
            }
            Template::Gradle {
                task,
                jvm_args,
                profiles: saved,
                app_args,
            } => {
                jvm = jvm_args;
                profiles = saved;
                (Kind::Gradle, task, app_args)
            }
            Template::JavaJar {
                jar,
                jvm_args,
                profiles: saved,
                app_args,
            } => {
                jvm = jvm_args;
                profiles = saved;
                (Kind::Jar, jar, app_args)
            }
            Template::Python {
                interpreter: saved,
                target,
                args,
            } => {
                interpreter = saved.unwrap_or_default();
                let (kind, value) = match target {
                    PyTarget::Script(value) => (Kind::PythonScript, value),
                    PyTarget::Module(value) => (Kind::PythonModule, value),
                    PyTarget::EntryPoint(value) => (Kind::PythonEntry, value),
                };
                (kind, value, args)
            }
        };
        if config.id != 0 {
            advanced = !config.cwd.is_empty();
        }
        let mut line = |value: String| {
            let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
            cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify())
                .detach();
            input
        };
        let name = line(config.name);
        let target = line(target);
        let cwd = line(config.cwd);
        let interpreter = line(interpreter);
        let app_cwd = line(app_cwd.unwrap_or_default());
        let ready = line(config.ready.unwrap_or_default());
        let profiles = line(profiles.join(","));
        let cargo_manifest = line(cargo_manifest);
        let cargo_package = line(cargo_package);
        let cargo_features = line(cargo_features.join(", "));
        let cargo_profile = line(cargo_profile);
        let mut area = |value: String| {
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .default_value(value)
                    .auto_grow(2, 4)
            });
            cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify())
                .detach();
            input
        };
        let args = area(args.join("\n"));
        let jvm = area(jvm.join("\n"));
        let env = area(env_text(&config.env));
        Self {
            app,
            workspace: config.workspace,
            id: config.id,
            candidate_key,
            kind,
            manager,
            name,
            target,
            cwd,
            app_cwd,
            interpreter,
            cargo_manifest,
            cargo_package,
            cargo_features,
            cargo_profile,
            cargo_no_defaults,
            ready,
            profiles,
            args,
            jvm,
            env,
            original_env: config.env,
            suggested_profiles,
            advanced,
            error: None,
        }
    }

    fn draft(&self, cx: &App) -> anyhow::Result<RunConfig> {
        let target = self.target.read(cx).value().trim().to_owned();
        let args = || {
            self.args
                .read(cx)
                .value()
                .lines()
                .map(str::to_owned)
                .collect()
        };
        let jvm = || {
            self.jvm
                .read(cx)
                .value()
                .lines()
                .map(str::to_owned)
                .collect()
        };
        let profiles = || {
            self.profiles
                .read(cx)
                .value()
                .split(',')
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .collect()
        };
        let template = match self.kind {
            Kind::CargoBin | Kind::CargoExample => Template::Cargo(CargoConfig {
                manifest: self.cargo_manifest.read(cx).value().trim().to_owned(),
                target: if self.kind == Kind::CargoBin {
                    CargoTarget::Bin(target)
                } else {
                    CargoTarget::Example(target)
                },
                package: optional(self.cargo_package.read(cx).value().as_str()),
                features: self
                    .cargo_features
                    .read(cx)
                    .value()
                    .split(|c: char| c == ',' || c.is_whitespace())
                    .filter(|feature| !feature.is_empty())
                    .map(str::to_owned)
                    .collect(),
                profile: optional(self.cargo_profile.read(cx).value().as_str()),
                no_default_features: self.cargo_no_defaults,
                args: args(),
            }),
            Kind::Command => Template::Command {
                program: target,
                args: args(),
            },
            Kind::Node => Template::NodeScript {
                manager: self.manager,
                script: target,
                args: args(),
            },
            Kind::Maven => Template::Maven {
                goals: target.split_whitespace().map(str::to_owned).collect(),
                jvm_args: jvm(),
                profiles: profiles(),
                app_args: args(),
                app_cwd: optional(self.app_cwd.read(cx).value().as_str()),
            },
            Kind::Gradle => Template::Gradle {
                task: target,
                jvm_args: jvm(),
                profiles: profiles(),
                app_args: args(),
            },
            Kind::Jar => Template::JavaJar {
                jar: target,
                jvm_args: jvm(),
                profiles: profiles(),
                app_args: args(),
            },
            Kind::PythonScript | Kind::PythonModule | Kind::PythonEntry => Template::Python {
                interpreter: optional(self.interpreter.read(cx).value().as_str()),
                target: match self.kind {
                    Kind::PythonModule => PyTarget::Module(target),
                    Kind::PythonEntry => PyTarget::EntryPoint(target),
                    _ => PyTarget::Script(target),
                },
                args: args(),
            },
        };
        let env = self.env.read(cx).value();
        let env = if env.as_str() == env_text(&self.original_env) {
            self.original_env.clone()
        } else {
            parse_env(env.as_str())?
        };
        Ok(RunConfig {
            id: self.id,
            workspace: self.workspace.clone(),
            name: self.name.read(cx).value().trim().to_owned(),
            cwd: self.cwd.read(cx).value().trim().to_owned(),
            env,
            ready: optional(self.ready.read(cx).value().as_str()),
            template,
        })
    }

    fn save(&mut self, cx: &mut Context<Self>) -> bool {
        let result = (|| {
            let config = self.draft(cx).map_err(|error| error.to_string())?;
            let app = self
                .app
                .upgrade()
                .ok_or_else(|| conduit::i18n::text("workflow.unavailable"))?;
            app.update(cx, |app, cx| {
                if !app.run_scope(&config.workspace) {
                    return Err(conduit::i18n::text("workflow.unavailable"));
                }
                let workspace = config.workspace.clone();
                let name = config.name.clone();
                let id = app.store.workflow.save_run_config(config)?;
                if let Some(prior) = &self.candidate_key {
                    app.adopt_run_terminal(&workspace, prior, id, name);
                }
                if let Some(state) = &mut app.plugins.run_configs {
                    state.selected.insert(workspace, Key::Saved(id));
                    state.error = None;
                }
                app.persist();
                cx.notify();
                Ok(())
            })
        })();
        self.error = result.err();
        cx.notify();
        self.error.is_none()
    }
}

fn env_text(env: &[(String, String)]) -> String {
    env.iter()
        .map(|(key, value)| format!("{key}=\"{value}\""))
        .collect::<Vec<_>>()
        .join("\n")
}

fn optional(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}
fn field(title: &'static str, child: impl IntoElement) -> impl IntoElement {
    v_flex().gap_1().child(caption(title)).child(child)
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let kind = self.kind;
        let manager = self.manager;
        let entity = cx.entity();
        let manager_editor = entity.clone();
        let kind_picker = Button::new("run-editor-template")
            .outline()
            .label(kind.label())
            .dropdown_menu(move |mut menu, _, _| {
                for item in Kind::ALL {
                    let editor = entity.clone();
                    menu = menu.item(
                        PopupMenuItem::new(item.label())
                            .checked(kind == item)
                            .on_click(move |_, window, cx| {
                                editor.update(cx, |editor, cx| {
                                    if editor.kind != item {
                                        editor.kind = item;
                                        editor.target.update(cx, |input, cx| {
                                            input.set_value("", window, cx)
                                        });
                                        editor.error = None;
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                }
                menu
            });
        let mut content =
            v_flex()
                .id("run-editor")
                .w_full()
                .max_h(px(
                    (f32::from(window.viewport_size().height) - 185.).max(160.)
                ))
                .overflow_y_scroll()
                .gap_2()
                .child(field(label("run_configs.name"), Input::new(&self.name)))
                .child(field(label("run_configs.template"), kind_picker))
                .when(kind == Kind::Node, |body| {
                    body.child(field(
                        label("run_configs.manager"),
                        Button::new("run-editor-manager")
                            .outline()
                            .label(manager.program())
                            .dropdown_menu(move |mut menu, _, _| {
                                for item in NodeManager::ALL {
                                    let editor = manager_editor.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new(item.program())
                                            .checked(manager.program() == item.program())
                                            .on_click(move |_, _, cx| {
                                                editor.update(cx, |editor, cx| {
                                                    editor.manager = item;
                                                    cx.notify();
                                                });
                                            }),
                                    );
                                }
                                menu
                            }),
                    ))
                })
                .child(field(kind.target(), Input::new(&self.target)))
                .when(kind.cargo(), |body| {
                    body.child(field(
                        label("run_configs.cargo_package"),
                        Input::new(&self.cargo_package),
                    ))
                    .child(field(
                        label("run_configs.cargo_features"),
                        Input::new(&self.cargo_features),
                    ))
                })
                .child(field(label("run_configs.args"), Textarea::new(&self.args)))
                .when(kind.java(), |body| {
                    body.child(field(
                        label("run_configs.jvm_args"),
                        Textarea::new(&self.jvm),
                    ))
                    .child(field(
                        label("run_configs.profiles"),
                        Input::new(&self.profiles),
                    ))
                })
                .when(kind.java() && !self.suggested_profiles.is_empty(), |body| {
                    let active = self.profiles.read(cx).value();
                    body.child(h_flex().gap_1().flex_wrap().children(
                        self.suggested_profiles.iter().take(20).enumerate().map(
                            |(index, value)| {
                                let selected =
                                    active.split(',').any(|profile| profile.trim() == value);
                                let value = value.clone();
                                Button::new(("run-profile", index))
                                    .small()
                                    .ghost()
                                    .label(if selected {
                                        format!("✓ {value}")
                                    } else {
                                        value.clone()
                                    })
                                    .on_click(cx.listener(move |editor, _, window, cx| {
                                        let current = editor.profiles.read(cx).value();
                                        let mut profiles = current
                                            .split(',')
                                            .map(str::trim)
                                            .filter(|profile| {
                                                !profile.is_empty() && *profile != value
                                            })
                                            .collect::<Vec<_>>();
                                        if !selected {
                                            profiles.push(&value);
                                        }
                                        editor.profiles.update(cx, |input, cx| {
                                            input.set_value(profiles.join(","), window, cx)
                                        });
                                        cx.notify();
                                    }))
                            },
                        ),
                    ))
                })
                .child(field(label("run_configs.env"), Textarea::new(&self.env)))
                .child(
                    Button::new("run-editor-advanced")
                        .small()
                        .ghost()
                        .label(label(if self.advanced {
                            "run_configs.hide_advanced"
                        } else {
                            "run_configs.advanced"
                        }))
                        .on_click(cx.listener(|editor, _, _, cx| {
                            editor.advanced = !editor.advanced;
                            cx.notify();
                        })),
                )
                .when(self.advanced, |body| {
                    body.child(field(label("run_configs.cwd"), Input::new(&self.cwd)))
                        .when(kind.cargo(), |body| {
                            body.child(field(
                                label("run_configs.cargo_manifest"),
                                Input::new(&self.cargo_manifest),
                            ))
                            .child(field(
                                label("run_configs.cargo_profile"),
                                Input::new(&self.cargo_profile),
                            ))
                            .child(
                                gpui_kit::component::checkbox::Checkbox::new(
                                    "run-editor-cargo-no-defaults",
                                )
                                .label(label("run_configs.cargo_no_defaults"))
                                .checked(self.cargo_no_defaults)
                                .on_click(cx.listener(
                                    |editor, checked: &bool, _, cx| {
                                        editor.cargo_no_defaults = *checked;
                                        cx.notify();
                                    },
                                )),
                            )
                        })
                        .when(kind == Kind::Maven, |body| {
                            body.child(field(
                                label("run_configs.app_cwd"),
                                Input::new(&self.app_cwd),
                            ))
                        })
                        .when(kind.python(), |body| {
                            body.child(field(
                                label("run_configs.interpreter"),
                                Input::new(&self.interpreter),
                            ))
                        })
                        .child(field(
                            label("run_configs.ready_regex"),
                            Input::new(&self.ready),
                        ))
                });
        if let Ok(preview) = self.draft(cx).and_then(|draft| draft.preview()) {
            content = content.child(field(
                label("run_configs.preview"),
                div().text_size(ui_text_size(12.)).child(preview),
            ));
        }
        if let Some(error) = &self.error {
            content = content.child(
                div()
                    .text_color(rgb(palette().error_text))
                    .child(error.clone()),
            );
        }
        content
    }
}
