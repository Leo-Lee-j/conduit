//! Filesystem boundary helpers. On Windows, all ancestors are held without
//! FILE_SHARE_DELETE/WRITE while used, and final opens never follow reparse points.
use super::DesignResult;
use std::{
    fs::{self, File, Metadata, OpenOptions},
    path::{Component, Path, PathBuf},
};

pub(super) struct DirectoryGuard {
    pub path: PathBuf,
    _handles: Vec<File>,
}

pub(super) fn io_error(context: &str, path: &Path, error: impl std::fmt::Display) -> String {
    format!("{context} '{}': {error}", path.display())
}

pub(super) fn relative(path: &Path) -> DesignResult<PathBuf> {
    let text = path
        .to_str()
        .ok_or("Artwork paths must be valid Unicode.")?;
    if text.is_empty() || text.len() > 4096 || text.starts_with(['/', '\\']) {
        return Err("Entry/file path must be a nonempty relative path.".into());
    }
    // Validate both separator spellings, even when loading a manifest on Unix.
    let normalized = text.replace('\\', "/");
    for part in normalized.split('/') {
        let stem = part.split('.').next().unwrap_or("").to_ascii_uppercase();
        let reserved = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str())
            || (stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && matches!(stem.as_bytes()[3], b'1'..=b'9'));
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.ends_with(['.', ' '])
            || part
                .chars()
                .any(|c| c.is_control() || "<>:\"|?*".contains(c))
            || reserved
        {
            return Err(
                "Artwork path contains traversal, an alternate stream or an unsupported filename."
                    .into(),
            );
        }
    }
    Ok(PathBuf::from(normalized))
}

pub(super) fn ignored(name: &std::ffi::OsStr) -> bool {
    name.to_str().is_some_and(|name| {
        [
            ".git",
            ".hg",
            ".svn",
            "node_modules",
            "target",
            ".next",
            ".nuxt",
            ".cache",
            ".turbo",
            ".venv",
            "venv",
            "__pycache__",
            ".codegraph",
            ".zvec-grep",
        ]
        .iter()
        .any(|ignored| name.eq_ignore_ascii_case(ignored))
    })
}

pub(super) fn metadata(path: &Path) -> DesignResult<Metadata> {
    let metadata = fs::symlink_metadata(path).map_err(|e| io_error("Cannot inspect", path, e))?;
    reject_link(&metadata)?;
    Ok(metadata)
}

fn reject_link(metadata: &Metadata) -> DesignResult<()> {
    if metadata.file_type().is_symlink() {
        return Err("Symbolic links are not allowed in design snapshots.".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err("Reparse points/junctions are not allowed in design snapshots.".into());
        }
    }
    Ok(())
}

fn options(directory: bool) -> OpenOptions {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // OPEN_REPARSE_POINT + (for directories) BACKUP_SEMANTICS.
        options
            .share_mode(1)
            .custom_flags(0x0020_0000 | if directory { 0x0200_0000 } else { 0 });
        if directory {
            // Attribute-only handles pin identity without treating a parent as
            // a read-data stream, which would block child directory renames.
            options.access_mode(0x80); // FILE_READ_ATTRIBUTES
        }
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NOFOLLOW prevents a leaf-link swap, O_NONBLOCK prevents FIFO blocking.
        options.custom_flags(0x20000 | 0x800 | if directory { 0x10000 } else { 0 });
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(0x100 | 0x4 | if directory { 0x100000 } else { 0 });
    }
    options
}

pub(super) fn open_directory(path: &Path) -> DesignResult<File> {
    if !metadata(path)?.is_dir() {
        return Err("Design directory is not a directory.".into());
    }
    let file = options(true)
        .open(path)
        .map_err(|e| io_error("Cannot lock directory", path, e))?;
    let info = file
        .metadata()
        .map_err(|e| io_error("Cannot inspect directory", path, e))?;
    reject_link(&info)?;
    if !info.is_dir() {
        return Err("Design directory changed during capture.".into());
    }
    Ok(file)
}

/// Existing ancestors must be real directories, including those before root.
/// create=true creates only missing ordinary directories, one component at a time.
pub(super) fn directory(path: &Path, create: bool) -> DesignResult<DirectoryGuard> {
    if !path.is_absolute() {
        return Err("Design directories must be absolute paths.".into());
    }
    let mut current = PathBuf::new();
    let mut handles = Vec::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => {
                current.push(component.as_os_str());
            }
            Component::Normal(name) => {
                current.push(name);
                if create {
                    match fs::create_dir(&current) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                        Err(e) => return Err(io_error("Cannot create directory", &current, e)),
                    }
                }
                handles.push(open_directory(&current)?);
            }
            _ => return Err("Design directories cannot contain '.' or '..'.".into()),
        }
    }
    if handles.is_empty() {
        handles.push(open_directory(&current)?);
    }
    let canonical = fs::canonicalize(&current)
        .map_err(|e| io_error("Cannot resolve directory", &current, e))?;
    Ok(DirectoryGuard {
        path: canonical,
        _handles: handles,
    })
}

pub(super) fn open_file(path: &Path) -> DesignResult<File> {
    if !metadata(path)?.is_file() {
        return Err("Only ordinary files can enter a design snapshot.".into());
    }
    let file = options(false)
        .open(path)
        .map_err(|e| io_error("Cannot lock file", path, e))?;
    let info = file
        .metadata()
        .map_err(|e| io_error("Cannot inspect file", path, e))?;
    reject_link(&info)?;
    if !info.is_file() {
        return Err("Design source file changed type.".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
        };
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io_error(
                "Cannot inspect file links",
                path,
                std::io::Error::last_os_error(),
            ));
        }
        if info.nNumberOfLinks != 1 {
            return Err("Hard-linked files are not allowed in design snapshots.".into());
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if info.nlink() != 1 {
            return Err("Hard-linked files are not allowed in design snapshots.".into());
        }
    }
    Ok(file)
}

pub(super) fn contained(root: &Path, path: &Path) -> DesignResult<()> {
    // Check symlink metadata first to avoid TOCTOU where the path is replaced
    // with a symlink between metadata() and canonicalize().
    let metadata = fs::symlink_metadata(path)
        .map_err(|e| io_error("Cannot read artwork path metadata", path, e))?;
    if metadata.is_symlink() {
        return Err("Symbolic links are not allowed in design snapshots.".into());
    }
    let actual =
        fs::canonicalize(path).map_err(|e| io_error("Cannot resolve artwork path", path, e))?;
    if !actual.starts_with(root) {
        return Err("Artwork path escapes the selected directory.".into());
    }
    Ok(())
}
