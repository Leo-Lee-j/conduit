use super::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) struct Board {
    pub(super) root: Option<PathBuf>,
    pub(super) source: PathBuf,
    host: String,
    url: Option<String>,
    name: String,
}

pub(super) enum Surface {
    Snapshot {
        directory: PathBuf,
        url: String,
    },
    Canvas {
        boards: Vec<Board>,
        selected: usize,
        dark: bool,
        mobile: bool,
    },
}

fn directory(root: &Path, entry: &Path) -> std::result::Result<PathBuf, String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let file = root.join(entry).canonicalize().map_err(|e| e.to_string())?;
    if !file.starts_with(&root) || !file.is_file() {
        return Err("Preview entry is outside its design directory or unavailable.".into());
    }
    Ok(root)
}

impl Surface {
    pub(super) fn new(
        project: &crate::design::DesignProject,
        mobile: bool,
        dark: bool,
    ) -> std::result::Result<Self, String> {
        if let Some(revision) = project.viewed() {
            return Ok(Self::Snapshot {
                url: super::super::local_url(&revision.entry)?,
                directory: directory(&revision.snapshot_root.join("files"), &revision.entry)?,
            });
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut boards = Vec::new();
        let sources: Vec<crate::design::DesignBoard> = project.artboards();
        for (index, board) in sources.into_iter().enumerate() {
            let host = format!("b{index}-p{}-s{serial}.conduit-design.invalid", project.id);
            let url = super::super::local_url(&board.entry)?;
            let root = directory(&board.root, &board.entry).ok();
            boards.push(Board {
                source: board.root,
                url: root
                    .as_ref()
                    .map(|_| url.replacen("conduit-design.invalid", &host, 1)),
                root,
                name: board.name,
                host,
            });
        }
        if boards.is_empty() {
            return Err("Choose a local HTML file to open the design canvas.".into());
        }
        Ok(Self::Canvas {
            selected: project.selected_artboard().min(boards.len() - 1),
            boards,
            dark,
            mobile,
        })
    }

    pub(super) unsafe fn map(&self, mapped: &ICoreWebView2_3) -> windows::core::Result<()> {
        let map = |host: &str, root: &Path| unsafe {
            mapped.SetVirtualHostNameToFolderMapping(
                &HSTRING::from(host),
                &HSTRING::from(crate::workspace_files::display_path(root)),
                COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_DENY_CORS,
            )
        };
        match self {
            Self::Snapshot { directory, .. } => map("conduit-design.invalid", directory)?,
            Self::Canvas { boards, .. } => {
                for board in boards {
                    if let Some(root) = &board.root {
                        map(&board.host, root)?;
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) unsafe fn restrict_navigation(
        &self,
        view: &ICoreWebView2,
        token: &mut i64,
    ) -> windows::core::Result<()> {
        let canvas = matches!(self, Self::Canvas { .. });
        let allowed: Vec<String> = match self {
            Self::Snapshot { .. } => vec!["https://conduit-design.invalid/".into()],
            Self::Canvas { boards, .. } => boards
                .iter()
                .filter(|b| b.url.is_some())
                .map(|b| format!("https://{}/", b.host))
                .collect(),
        };
        for frame in [false, true] {
            let allowed = allowed.clone();
            let handler = NavigationStartingEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    unsafe {
                        let mut uri = PWSTR::null();
                        args.Uri(&mut uri)?;
                        let uri = CoTaskMemPWSTR::from(uri).to_string();
                        let permitted = (canvas && uri == "about:blank")
                            || ((frame || !canvas)
                                && allowed.iter().any(|prefix| uri.starts_with(prefix)));
                        if !permitted {
                            args.SetCancel(true)?;
                        }
                    }
                }
                Ok(())
            }));
            unsafe {
                if frame {
                    view.add_FrameNavigationStarting(&handler, token)?
                } else {
                    view.add_NavigationStarting(&handler, token)?
                }
            }
        }
        Ok(())
    }

    pub(super) unsafe fn navigate(
        &self,
        view: &ICoreWebView2,
        state: &Weak<RefCell<State>>,
    ) -> windows::core::Result<()> {
        match self {
            Self::Snapshot { url, .. } => unsafe { view.Navigate(&HSTRING::from(url)) },
            Self::Canvas {
                boards,
                selected,
                dark,
                mobile,
            } => {
                let config = serde_json::json!({"boards": boards.iter().map(|b| serde_json::json!({"name": b.name,"url":b.url})).collect::<Vec<_>>(),"selected":selected,"lang":if conduit::i18n::locale().as_str().starts_with("zh") {"zh"} else {"en"},"dark":dark,"mobile":mobile});
                let shell = include_str!("../boards.html")
                    .replace("/*CONDUIT_LIVE*/null", "null")
                    .replacen(
                        "/*CONDUIT_CONFIG*/null",
                        &config.to_string().replace('<', "\\u003c"),
                        1,
                    );
                let runtime = include_str!("../board-frame.js").replacen(
                    "/*CONDUIT_LIVE*/null",
                    include_str!("../live.js"),
                    1,
                );
                // Give the trusted shell a fixed top-level identity. NavigateToString
                // navigates via a data: URL, which the local-navigation policy rejects.
                let html = serde_json::to_string(&shell).expect("serializing shell HTML");
                let script = RefCell::new(Some(HSTRING::from(format!(
                    "document.open();document.write({html});document.close()"
                ))));
                let gate = state.clone();
                let completed =
                    NavigationCompletedEventHandler::create(Box::new(move |view, args| {
                        if let (Some(view), Some(args), Some(owner)) = (view, args, gate.upgrade())
                            && !owner.borrow().closed
                        {
                            let mut ok = windows::core::BOOL::default();
                            unsafe { args.IsSuccess(&mut ok)? };
                            if ok.as_bool()
                                && let Some(script) = script.borrow_mut().take()
                            {
                                let error_handle = gate.clone();
                                let callback = ExecuteScriptCompletedHandler::create(Box::new(
                                    move |result, _| {
                                        if let Err(e) = result {
                                            failure(&error_handle, e)
                                        }
                                        Ok(())
                                    },
                                ));
                                unsafe { view.ExecuteScript(&script, &callback)? };
                            }
                        }
                        Ok(())
                    }));
                unsafe { view.add_NavigationCompleted(&completed, &mut 0)? };
                let handle = state.clone();
                let target = view.clone();
                let done = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(
                    move |result, _| {
                        if handle.upgrade().is_some_and(|s| !s.borrow().closed)
                            && let Err(error) = result.and_then(|_| unsafe {
                                target.Navigate(&HSTRING::from("about:blank"))
                            })
                        {
                            failure(&handle, error)
                        }
                        Ok(())
                    },
                ));
                unsafe {
                    let callback =
                        CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
                    let _ = view.CallDevToolsProtocolMethod(
                        &HSTRING::from("Network.setCacheDisabled"),
                        &HSTRING::from(r#"{"cacheDisabled":true}"#),
                        &callback,
                    );
                    view.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(runtime), &done)
                }
            }
        }
    }
}

pub(super) fn trusted_sender(canvas: bool, source: &str) -> bool {
    if canvas {
        source == "about:blank"
    } else {
        source.starts_with("https://conduit-design.invalid/")
    }
}
