//! Discover design-chat variants only inside an already opened prototype directory.
use super::{DesignResult, artboards::MAX_ARTBOARDS, paths};
use serde::Deserialize;
use std::{
    io::Read,
    path::{Path, PathBuf},
};

pub(crate) const NAME: &str = ".conduit-artboards.json";
const LIMIT: u64 = 16 * 1024;

#[derive(Deserialize)]
struct Manifest {
    entries: Vec<String>,
}

pub(crate) fn entries(root: &Path) -> DesignResult<Vec<PathBuf>> {
    let guard = paths::directory(root, false)?;
    let path = guard.path.join(NAME);
    if !path.try_exists().map_err(|e| e.to_string())? {
        return Ok(Vec::new());
    }
    let file = paths::open_file(&path)?;
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > LIMIT {
        return Err("Artboard manifest exceeds 16 KiB.".into());
    }
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if manifest.entries.len() > MAX_ARTBOARDS {
        return Err("Too many entries in artboard manifest.".into());
    }
    let mut selected = Vec::new();
    for entry in manifest.entries {
        let relative = paths::relative(Path::new(&entry))?;
        if !relative
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("html") || s.eq_ignore_ascii_case("htm"))
            || relative.iter().any(paths::ignored)
        {
            return Err("Expected a local HTML artboard.".into());
        }
        let file = guard.path.join(&relative);
        let _parents = paths::directory(file.parent().expect("entry below root"), false)?;
        let _file = paths::open_file(&file)?;
        paths::contained(&guard.path, &file)?;
        selected.push(root.join(relative));
    }
    Ok(selected)
}
