//! One native subscription per explicitly opened working-copy preview.
use notify::{
    Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher,
    event::{AccessKind, AccessMode, ModifyKind},
};
use std::{
    fs, io,
    path::{Component, Path},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const QUIET: Duration = Duration::from_millis(150);
const MAX_DELAY: Duration = Duration::from_millis(800);

pub(super) struct LiveWatch {
    _watcher: RecommendedWatcher,
    pending: Arc<Mutex<Pending>>,
}

impl LiveWatch {
    /// Blocking registration. Pass the absolute working-copy selection on a worker.
    pub(super) fn new(root: &Path) -> io::Result<Self> {
        if !root.is_absolute()
            || root.file_name().is_none()
            || root.components().any(|part| part == Component::ParentDir)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected an absolute prototype directory",
            ));
        }
        #[cfg(windows)]
        let _registration_guards = pin_root(root)?;
        #[cfg(not(windows))]
        for ancestor in root.ancestors() {
            if !fs::symlink_metadata(ancestor)?.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Expected a directory without symlinks",
                ));
            }
        }

        let root = fs::canonicalize(root)?;
        let selected = root.clone();
        let pending = Arc::new(Mutex::new(Pending::default()));
        let signal = Arc::downgrade(&pending);
        let mut watcher = RecommendedWatcher::new(
            move |result: notify::Result<Event>| {
                if let Ok(event) = result
                    && relevant(&selected, &event)
                    && let Some(pending) = signal.upgrade()
                {
                    let mut pending = pending.lock().unwrap_or_else(|e| e.into_inner());
                    pending.mark(Instant::now());
                    pending.all |= event.need_rescan();
                    for path in event
                        .paths
                        .iter()
                        .filter_map(|p| p.strip_prefix(&selected).ok())
                        .filter(|p| prototype_asset(p))
                    {
                        if pending.paths.len() >= 128 {
                            pending.all = true;
                            break;
                        }
                        pending
                            .paths
                            .insert(path.to_string_lossy().replace('\\', "/"));
                    }
                }
            },
            Config::default().with_follow_symlinks(false),
        )
        .map_err(io::Error::other)?;
        watcher
            .watch(&root, RecursiveMode::Recursive)
            .map_err(io::Error::other)?;
        Ok(Self {
            _watcher: watcher,
            pending,
        })
    }

    pub(super) fn take_paths(&mut self) -> Option<Option<Vec<String>>> {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if !pending.take(Instant::now()) {
            return None;
        }
        let paths = std::mem::take(&mut pending.paths);
        Some((!std::mem::take(&mut pending.all)).then(|| paths.into_iter().collect()))
    }

    /// Consume one coalesced change from the preview's UI tick. No filesystem I/O.
    #[cfg(test)]
    pub(super) fn take_ready(&mut self) -> bool {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take(Instant::now())
    }
}

// Pin each ancestor before opening the next, as in design::paths::directory. Keeping
// them only during registration avoids blocking ordinary renames while the preview is open.
#[cfg(windows)]
fn pin_root(root: &Path) -> io::Result<Vec<fs::File>> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
    };
    let ancestors: Vec<_> = root
        .ancestors()
        .filter(|p| p.file_name().is_some())
        .collect();
    let mut pins = Vec::with_capacity(ancestors.len());
    for ancestor in ancestors.into_iter().rev() {
        let pin = fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(ancestor)?;
        let info = pin.metadata()?;
        if !info.is_dir() || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected a directory without reparse points",
            ));
        }
        pins.push(pin);
    }
    Ok(pins)
}

#[derive(Default)]
struct Pending {
    burst: Option<(Instant, Instant)>,
    paths: std::collections::BTreeSet<String>,
    all: bool,
}

impl Pending {
    fn mark(&mut self, now: Instant) {
        self.burst.get_or_insert((now, now)).1 = now;
    }

    fn take(&mut self, now: Instant) -> bool {
        if self.burst.is_some_and(|(first, last)| {
            now.duration_since(last) >= QUIET || now.duration_since(first) >= MAX_DELAY
        }) {
            self.burst = None;
            return true;
        }
        false
    }
}

fn relevant(root: &Path, event: &Event) -> bool {
    if event.need_rescan() {
        return true;
    }
    matches!(
        event.kind,
        EventKind::Create(_)
            | EventKind::Remove(_)
            | EventKind::Any
            | EventKind::Modify(ModifyKind::Any | ModifyKind::Data(_) | ModifyKind::Name(_))
            | EventKind::Access(AccessKind::Close(AccessMode::Write))
    ) && event
        .paths
        .iter()
        .any(|p| p.strip_prefix(root).is_ok_and(prototype_asset))
}

fn prototype_asset(relative: &Path) -> bool {
    if relative == Path::new(crate::design::board_manifest::NAME) {
        return true;
    }
    let Some(ext) = relative.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    if !matches!(
        ext.to_ascii_lowercase().as_str(),
        "html"
            | "htm"
            | "xhtml"
            | "css"
            | "js"
            | "mjs"
            | "cjs"
            | "json"
            | "webmanifest"
            | "svg"
            | "svgz"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "ico"
            | "bmp"
            | "avif"
            | "woff"
            | "woff2"
            | "ttf"
            | "otf"
            | "eot"
            | "wasm"
            | "xml"
            | "txt"
            | "csv"
            | "mp4"
            | "webm"
            | "mp3"
            | "ogg"
            | "wav"
            | "vtt"
            | "pdf"
    ) {
        return false;
    }
    relative.components().all(|part| {
        let Component::Normal(name) = part else {
            return false;
        };
        let name = name.as_encoded_bytes();
        !name.starts_with(b".")
            && !name.starts_with(b"~")
            && !name.starts_with(b"#")
            && ![
                "node_modules",
                "target",
                "dist",
                "build",
                "out",
                "coverage",
                "venv",
                "__pycache__",
                "package.json",
                "package-lock.json",
                "tsconfig.json",
            ]
            .iter()
            .any(|skip| name.eq_ignore_ascii_case(skip.as_bytes()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{CreateKind, DataChange, MetadataKind, RenameMode};
    use std::{path::PathBuf, thread, time::SystemTime};

    #[test]
    fn debounce_consumes_each_burst_once_and_bounds_continuous_writes() {
        let now = Instant::now();
        let mut pending = Pending::default();
        assert!(!pending.take(now));
        pending.mark(now);
        pending.mark(now + QUIET / 2);
        assert!(!pending.take(now + QUIET));
        assert!(pending.take(now + QUIET + QUIET / 2));
        assert!(!pending.take(now + MAX_DELAY));
        let start = now + MAX_DELAY;
        for i in 0..8 {
            let tick = start + Duration::from_millis(100 * i);
            pending.mark(tick);
            assert!(!pending.take(tick));
        }
        pending.mark(start + MAX_DELAY);
        assert!(pending.take(start + MAX_DELAY));
    }

    #[test]
    fn filters_relative_to_selection_and_checks_both_rename_paths() {
        // A build output explicitly chosen as the prototype is itself a valid root.
        let root = Path::new("sites/dist");
        let tmp = root.join("safe-write.tmp");
        let asset = root.join("pages/页面.HtMl");
        let rename = Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)));
        assert!(relevant(
            root,
            &rename.clone().add_path(tmp.clone()).add_path(asset.clone())
        ));
        assert!(relevant(
            root,
            &rename.add_path(asset.clone()).add_path(tmp)
        ));
        for kind in [
            EventKind::Access(AccessKind::Read),
            EventKind::Modify(ModifyKind::Metadata(MetadataKind::Permissions)),
        ] {
            assert!(!relevant(root, &Event::new(kind).add_path(asset.clone())));
        }
        let write = Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Any)));
        for path in [
            ".git/data.js",
            "assets/Node_Modules/pkg/main.css",
            "target/page.html",
            "build/bundle.js",
            "index.html~",
            "package-lock.json",
            "notes.md",
            "../outside.css",
        ] {
            assert!(
                !relevant(root, &write.clone().add_path(root.join(path))),
                "{path}"
            );
        }
        assert!(!relevant(
            root,
            &write.add_path(PathBuf::from("sites/dist-other/app.js"))
        ));
        assert!(!relevant(
            root,
            &Event::new(EventKind::Create(CreateKind::File))
        ));
    }

    struct Directory(PathBuf);

    impl Directory {
        fn new() -> Self {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let nonce = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "conduit-design-watch-{}-{nonce}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(fs::canonicalize(path).unwrap())
        }
    }

    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn await_dirty(watch: &mut LiveWatch) {
        let start = Instant::now();
        while !watch.take_ready() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "no native save event"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn native_saves_replacement_ignored_noise_and_release() {
        let dir = Directory::new();
        let root = dir.0.join("prototype");
        let assets = root.join("assets");
        let build = root.join("node_modules");
        fs::create_dir_all(&assets).unwrap();
        fs::create_dir(&build).unwrap();
        let page = assets.join("设计.html");
        fs::write(&page, "old").unwrap();
        let mut watch = LiveWatch::new(&root).unwrap();
        fs::read(&page).unwrap();
        fs::write(dir.0.join("sibling.html"), "outside").unwrap();
        fs::write(build.join("script.js"), "dependency").unwrap();
        fs::write(assets.join("notes.md"), "noise").unwrap();
        thread::sleep(QUIET * 3);
        assert!(!watch.take_ready());
        fs::write(&page, "new").unwrap();
        await_dirty(&mut watch);
        let tmp = assets.join("editor.tmp");
        fs::write(&tmp, "replacement").unwrap();
        fs::rename(tmp, &page).unwrap();
        await_dirty(&mut watch);
        thread::sleep(QUIET * 2);
        assert!(!watch.take_ready());
        let old = Arc::downgrade(&watch.pending);
        drop(watch);
        assert!(old.upgrade().is_none());
        fs::rename(&root, dir.0.join("released")).unwrap();
    }

    #[test]
    fn rejects_files_missing_and_implicit_roots() {
        let dir = Directory::new();
        let file = dir.0.join("index.html");
        fs::write(&file, "page").unwrap();
        for root in [
            file,
            dir.0.join("missing"),
            PathBuf::from("."),
            dir.0.join("../elsewhere"),
        ] {
            assert!(LiveWatch::new(&root).is_err(), "{}", root.display());
        }
    }
}
