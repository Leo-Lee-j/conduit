use super::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::design::{DesignBoard, DesignProject};

#[derive(Clone)]
pub(super) struct Board {
    pub(super) root: Option<PathBuf>,
    pub(super) source: DesignBoard,
    host: String,
    url: Option<String>,
}

pub(super) struct Surface {
    pub(super) boards: Vec<Board>,
    pub(super) snapshot: bool,
    selected: usize,
    dark: bool,
    mobile: bool,
}

fn directory(root: &Path, entry: &Path) -> std::result::Result<PathBuf, String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let file = root.join(entry).canonicalize().map_err(|e| e.to_string())?;
    if !file.starts_with(&root) || !file.is_file() {
        return Err("Preview entry is outside its design directory or unavailable.".into());
    }
    Ok(root)
}

impl Board {
    fn new(source: DesignBoard, required: bool) -> std::result::Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let host = format!("b{serial}.conduit-design.invalid");
        let url = super::super::local_url(&source.entry)?;
        let root = directory(&source.root, &source.entry);
        let root = if required { Some(root?) } else { root.ok() };
        let url = root
            .as_ref()
            .map(|_| url.replacen("conduit-design.invalid", &host, 1));
        Ok(Self {
            root,
            source,
            host,
            url,
        })
    }

    pub(super) fn specs(boards: &[Self]) -> Vec<serde_json::Value> {
        boards
            .iter()
            .map(|b| serde_json::json!({"name":b.source.name, "url":b.url}))
            .collect()
    }

    // A new sibling may lengthen a label, but must never change an existing frame's origin.
    pub(super) fn append(current: &[Self], sources: Vec<DesignBoard>) -> Option<Vec<Self>> {
        if sources.len() <= current.len() {
            return None;
        }
        let mut next = current.to_vec();
        for (i, source) in sources.into_iter().enumerate() {
            if let Some(board) = next.get_mut(i) {
                if board.source.root != source.root || board.source.entry != source.entry {
                    return None;
                }
                board.source.name = source.name;
            } else {
                next.push(Self::new(source, true).ok()?);
            }
        }
        Some(next)
    }

    pub(super) unsafe fn map(
        boards: &[Self],
        mapped: &ICoreWebView2_3,
    ) -> windows::core::Result<()> {
        for board in boards {
            if let Some(root) = &board.root {
                unsafe {
                    mapped.SetVirtualHostNameToFolderMapping(
                        &HSTRING::from(&board.host),
                        &HSTRING::from(crate::workspace_files::display_path(root)),
                        COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_DENY_CORS,
                    )?;
                }
            }
        }
        Ok(())
    }
}

impl Surface {
    pub(super) fn new(
        project: &DesignProject,
        mobile: bool,
        dark: bool,
    ) -> std::result::Result<Self, String> {
        let snapshot = project.viewed_revision.is_some();
        let boards = if snapshot {
            let revision = project.viewed().ok_or("Missing design revision.")?;
            let source = DesignBoard {
                name: revision.entry.to_string_lossy().into_owned(),
                root: revision.snapshot_root.join("files"),
                entry: revision.entry.clone(),
            };
            vec![Board::new(source, true)?]
        } else {
            project
                .artboards()
                .into_iter()
                .map(|source| Board::new(source, false))
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        if boards.is_empty() {
            return Err("Choose a local HTML file to open the design canvas.".into());
        }
        Ok(Self {
            selected: project.selected_artboard().min(boards.len() - 1),
            boards,
            snapshot,
            dark,
            mobile,
        })
    }

    pub(super) unsafe fn restrict_navigation(
        owner: &Weak<RefCell<State>>,
        view: &ICoreWebView2,
        token: &mut i64,
    ) -> windows::core::Result<()> {
        for frame in [false, true] {
            let owner = owner.clone();
            let handler = NavigationStartingEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    unsafe {
                        let mut uri = PWSTR::null();
                        args.Uri(&mut uri)?;
                        let uri = CoTaskMemPWSTR::from(uri).to_string();
                        let permitted = uri == "about:blank"
                            || (frame
                                && owner.upgrade().is_some_and(|state| {
                                    state.borrow().boards.iter().any(|b| {
                                        b.url.is_some()
                                            && uri.starts_with(&format!("https://{}/", b.host))
                                    })
                                }));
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
        // Disable cache for both snapshot and canvas modes to prevent stale resources.
        unsafe {
            let callback =
                CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
            let _ = view.CallDevToolsProtocolMethod(
                &HSTRING::from("Network.setCacheDisabled"),
                &HSTRING::from(r#"{"cacheDisabled":true}"#),
                &callback,
            );
        }
        let config = serde_json::json!({
            "boards": Board::specs(&self.boards), "selected": self.selected,
            "lang": if conduit::i18n::locale().as_str().starts_with("zh") { "zh" } else { "en" },
            "dark": self.dark, "mobile": self.mobile, "snapshot": self.snapshot,
        });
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
        let script = HSTRING::from(format!(
            "document.open();document.write({html});document.close()"
        ));
        let gate = state.clone();
        let completed = NavigationCompletedEventHandler::create(Box::new(move |view, args| {
            if let (Some(view), Some(args), Some(owner)) = (view, args, gate.upgrade())
                && !owner.borrow().closed
            {
                let mut ok = windows::core::BOOL::default();
                unsafe { args.IsSuccess(&mut ok)? };
                if ok.as_bool() {
                    let error_handle = gate.clone();
                    let script_copy = script.clone();
                    let callback =
                        ExecuteScriptCompletedHandler::create(Box::new(move |result, _| {
                            if let Err(e) = result {
                                failure(&error_handle, e)
                            }
                            Ok(())
                        }));
                    unsafe { view.ExecuteScript(&script_copy, &callback)? };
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
                    && let Err(error) = result
                        .and_then(|_| unsafe { target.Navigate(&HSTRING::from("about:blank")) })
                {
                    failure(&handle, error)
                }
                Ok(())
            },
        ));
        unsafe { view.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(runtime), &done) }
    }
}
