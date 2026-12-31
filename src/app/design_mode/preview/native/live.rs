//! One directory watcher can serve several boards. Only frames using a changed resource reload.
use super::surface::Board;
use super::*;
use crate::app::design_mode::preview::watch::LiveWatch;
use std::{collections::BTreeMap, path::PathBuf, sync::mpsc, thread};

struct Group {
    indices: Vec<usize>,
    watch: LiveWatch,
    source: PathBuf,
    manifest: Option<mpsc::Receiver<std::result::Result<Vec<PathBuf>, String>>>,
    rescan: bool,
}

struct Registration {
    groups: Vec<Group>,
    errors: Vec<String>,
}

pub(super) struct Live {
    starting: Option<mpsc::Receiver<Registration>>,
    groups: Vec<Group>,
}

impl Live {
    pub(super) fn extend(slot: &mut Option<Self>, boards: &[Board], start: usize) {
        if let Some(live) = slot
            && live.starting.is_none()
        {
            for (index, board) in boards.iter().enumerate().skip(start) {
                let Some(group) = live
                    .groups
                    .iter_mut()
                    .find(|g| g.source == board.source.root)
                else {
                    *slot = Self::open(boards);
                    return;
                };
                group.indices.push(index);
            }
        } else {
            *slot = Self::open(boards);
        }
    }

    pub(super) fn open(boards: &[Board]) -> Option<Self> {
        let mut roots = BTreeMap::<PathBuf, (PathBuf, Vec<usize>)>::new();
        for (index, board) in boards.iter().enumerate() {
            if let Some(root) = &board.root {
                roots
                    .entry(root.clone())
                    .or_insert_with(|| (board.source.root.clone(), vec![]))
                    .1
                    .push(index);
            }
        }
        if roots.is_empty() {
            return None;
        }
        let (send, recv) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("design-board-watch".into())
            .spawn(move || {
                let mut registration = Registration {
                    groups: Vec::new(),
                    errors: Vec::new(),
                };
                for (root, (source, indices)) in roots {
                    match LiveWatch::new(&root) {
                        Ok(watch) => registration.groups.push(Group {
                            source,
                            indices,
                            watch,
                            manifest: None,
                            rescan: true,
                        }),
                        Err(error) => registration
                            .errors
                            .push(format!("{}: {error}", source.display())),
                    }
                }
                let _ = send.send(registration);
            })
            .ok()?;
        Some(Self {
            starting: Some(recv),
            groups: Vec::new(),
        })
    }
}

impl Preview {
    pub fn live_enabled(&self) -> bool {
        self.0
            .borrow()
            .live
            .as_ref()
            .is_some_and(|live| !live.groups.is_empty())
    }

    pub fn poll_live(&self) {
        let mut updates = vec![];
        let mut discovered = vec![];
        let mut error = None;
        {
            let mut state = self.0.borrow_mut();
            let visible = state.visible && state.controller.is_some() && state.canvas_ready;
            let Some(live) = &mut state.live else { return };
            let mut registered = false;
            if let Some(starting) = &live.starting {
                match starting.try_recv() {
                    Ok(registration) => {
                        live.groups = registration.groups;
                        if !registration.errors.is_empty() {
                            error = Some(registration.errors.join("\n"));
                        }
                        live.starting = None;
                        registered = true;
                    }
                    Err(mpsc::TryRecvError::Empty) => return,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        live.starting = None;
                    }
                }
            }
            if visible {
                for group in &mut live.groups {
                    let paths = group.watch.take_paths();
                    // Only refresh when the watcher detects actual changes.
                    if let Some(paths) = paths {
                        group.rescan |= paths.as_ref().is_none_or(|p| {
                            p.iter().any(|p| {
                                p == crate::design::board_manifest::NAME
                                    || p.to_ascii_lowercase().ends_with(".html")
                                    || p.to_ascii_lowercase().ends_with(".htm")
                            })
                        });
                        updates.push((group.indices.clone(), paths));
                    }
                    if let Some(rx) = &group.manifest {
                        match rx.try_recv() {
                            Ok(result) => {
                                group.manifest = None;
                                match result {
                                    Ok(files) => discovered.extend(files),
                                    Err(e) => {
                                        error = Some(format!(
                                            "{}: {e}",
                                            crate::design::board_manifest::NAME
                                        ))
                                    }
                                }
                            }
                            Err(mpsc::TryRecvError::Disconnected) => group.manifest = None,
                            Err(mpsc::TryRecvError::Empty) => {}
                        }
                    }
                    if group.rescan && group.manifest.is_none() {
                        group.rescan = false;
                        let (send, recv) = mpsc::sync_channel(1);
                        let root = group.source.clone();
                        if thread::Builder::new()
                            .name("design-board-manifest".into())
                            .spawn(move || {
                                let _ = send.send(crate::design::board_manifest::entries(&root));
                            })
                            .is_ok()
                        {
                            group.manifest = Some(recv);
                        }
                    }
                }
            }
            if !discovered.is_empty() {
                state.discovered.extend(discovered);
                state.changed = true;
            }
            if let Some(error) = error {
                state.error = Some(error);
                state.changed = true;
            }
            state.changed |= registered;
        }
        for (indices, paths) in updates {
            let args = serde_json::json!([indices, paths]);
            self.script(&format!("window.conduitBoards?.refresh(...{args})"));
        }
    }
}
