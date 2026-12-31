use super::*;
use crate::extensions::{Catalog, Kind, Probe};

pub(super) struct Fields {
    pub(super) skills: Entity<InputState>,
    pub(super) mcp: Entity<InputState>,
    pub(super) editing: Option<u64>,
    pub(super) sync_route: bool,
    catalogs: HashMap<Provider, Option<Catalog>>,
    scans: HashMap<Provider, Task<()>>,
}

impl Fields {
    pub(super) fn new(window: &mut Window, cx: &mut Context<WorkflowPanel>) -> Self {
        Self {
            skills: cx.new(|cx| {
                InputState::new(window, cx).placeholder(label("workflow.preset_skills_placeholder"))
            }),
            mcp: cx.new(|cx| {
                InputState::new(window, cx).placeholder(label("workflow.preset_mcp_placeholder"))
            }),
            editing: None,
            sync_route: false,
            catalogs: HashMap::new(),
            scans: HashMap::new(),
        }
    }
}

fn is_native(provider: Provider) -> bool {
    matches!(provider, Provider::Gemini | Provider::Qoder)
}

impl WorkflowPanel {
    pub(super) fn find_preset<'a>(
        &self,
        app: &'a ConduitApp,
        id: u64,
    ) -> Result<&'a Preset, String> {
        app.store
            .workflow
            .presets
            .iter()
            .find(|p| p.id == id && p.workspace == self.workspace && !p.archived)
            .ok_or_else(|| label("workflow.missing").to_owned())
    }

    pub(super) fn edited_route(
        &self,
        app: &ConduitApp,
    ) -> (Provider, Option<String>, PermissionLevel) {
        let saved = self
            .preset_extensions
            .editing
            .and_then(|id| self.find_preset(app, id).ok());
        if let Some(saved) = saved.filter(|_| !self.preset_extensions.sync_route) {
            return (saved.provider, saved.model.clone(), saved.permission);
        }
        let (selection, permission) = self.preset_configuration(app);
        (selection.engine, selection.model, permission)
    }

    pub(super) fn edit_preset(
        &mut self,
        id: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let preset = match id {
            Some(id) => match self
                .host()
                .and_then(|host| self.find_preset(host.read(cx), id).cloned())
            {
                Ok(preset) => Some(preset),
                Err(error) => return self.result(Err::<(), _>(error), cx),
            },
            None => None,
        };
        self.preset_extensions.editing = id;
        self.preset_extensions.sync_route = false;
        self.error = None;
        self.preset_name.update(cx, |input, cx| {
            input.set_value(
                preset.as_ref().map(|p| p.name.clone()).unwrap_or_default(),
                window,
                cx,
            )
        });
        self.preset_prompt.update(cx, |input, cx| {
            input.set_value(
                preset
                    .as_ref()
                    .map(|p| p.prompt.clone())
                    .unwrap_or_default(),
                window,
                cx,
            )
        });
        for (input, kind) in [
            (&self.preset_extensions.skills, Kind::Skill),
            (&self.preset_extensions.mcp, Kind::Mcp),
        ] {
            input.update(cx, |input, cx| {
                let value = preset
                    .as_ref()
                    .map(|p| match kind {
                        Kind::Skill => p.skills.join(", "),
                        Kind::Mcp => p.mcp_servers.join(", "),
                    })
                    .unwrap_or_default();
                input.set_value(value, window, cx);
            });
        }
        cx.notify();
    }

    pub(super) fn scan_preset_extensions(
        &mut self,
        provider: Provider,
        refresh: bool,
        cx: &mut Context<Self>,
    ) {
        self.load_preset_extensions(provider, refresh, Probe::start, cx);
    }

    pub(super) fn load_preset_extensions(
        &mut self,
        provider: Provider,
        refresh: bool,
        start: impl FnOnce(crate::extensions::Context) -> Probe,
        cx: &mut Context<Self>,
    ) {
        if is_native(provider) || (!refresh && self.preset_extensions.scans.contains_key(&provider))
        {
            return;
        }
        let probe = start(crate::extensions::Context {
            engine: provider,
            workspace: Some(self.workspace.clone()),
            cli_path: None,
        });
        self.preset_extensions.catalogs.remove(&provider);
        let task = cx.spawn(async move |this, cx| {
            let catalog = loop {
                match probe.events.try_recv() {
                    Ok(catalog) => break Some(catalog),
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => break None,
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(50))
                            .await;
                    }
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.preset_extensions.catalogs.insert(provider, catalog);
                cx.notify();
            });
        });
        self.preset_extensions.scans.insert(provider, task);
    }

    pub(super) fn preset_extension_warning(&self, preset: &Preset) -> Option<String> {
        self.preset_extensions
            .catalogs
            .get(&preset.provider)?
            .as_ref()
            .and_then(|catalog| preset.extension_warning(catalog))
    }

    pub(super) fn preset_extension_fields(
        &self,
        provider: Provider,
        writable: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let catalog = self.preset_extensions.catalogs.get(&provider);
        let mut fields = v_flex().gap_2();
        for (input, kind, key, picker) in [
            (
                &self.preset_extensions.skills,
                Kind::Skill,
                "workflow.preset_skills_label",
                "preset-skill-picker",
            ),
            (
                &self.preset_extensions.mcp,
                Kind::Mcp,
                "workflow.preset_mcp_label",
                "preset-mcp-picker",
            ),
        ] {
            let mut names = catalog
                .and_then(Option::as_ref)
                .into_iter()
                .flat_map(|c| &c.entries)
                .filter(|e| {
                    e.kind == kind && !e.disabled && workflow::valid_extension_name(&e.name)
                })
                .map(|e| e.name.clone())
                .collect::<Vec<_>>();
            names.sort_unstable();
            names.dedup();
            fields = fields
                .child(label(key))
                .child(Input::new(input).disabled(!writable));
            if !names.is_empty() {
                let input = input.downgrade();
                fields = fields.child(
                    ChoicePicker::new(picker)
                        .small()
                        .label(label("workflow.preset_extension_pick"))
                        .disabled(!writable)
                        .choices(move |mut menu, _, _| {
                            for name in &names {
                                let (input, name) = (input.clone(), name.clone());
                                menu = menu.item(ChoiceItem::new(name.clone()).on_select(
                                    move |window, cx| {
                                        let _ = input.update(cx, |input, cx| {
                                            let mut names =
                                                workflow::parse_extension_names(&input.value());
                                            if !names.contains(&name) {
                                                names.push(name.clone());
                                                input.set_value(names.join(", "), window, cx);
                                            }
                                        });
                                    },
                                ));
                            }
                            menu
                        }),
                );
            }
        }
        if is_native(provider) {
            return fields.child(conduit::i18n::format(
                "workflow.preset_extensions_native",
                &[("engine", provider.label().to_owned())],
            ));
        }
        fields = match catalog {
            None => fields.child(label("workflow.preset_extensions_loading")),
            Some(None) => fields.child(label("workflow.preset_extensions_failed")),
            Some(Some(catalog)) if !catalog.entries.iter().any(|e| !e.disabled) => {
                fields.child(conduit::i18n::format(
                    "workflow.preset_extensions_empty",
                    &[("engine", provider.label().to_owned())],
                ))
            }
            _ => fields,
        };
        fields.child(
            Button::new("preset-refresh-extensions")
                .small()
                .ghost()
                .label(label("workflow.preset_extensions_refresh"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.scan_preset_extensions(provider, true, cx);
                    cx.notify();
                })),
        )
    }
}
