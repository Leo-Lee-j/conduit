//! Disposable API-key authentication and disabled hooks, with native history shared.
use super::*;

pub(super) fn prepare(run: &mut RunConfig, home: &Path, paths: &[PathBuf; 4]) -> Result<()> {
    let error = || conduit::i18n::text("gemini.service_authentication");
    // Workspace/system authentication wins over user settings. Respect enforced enterprise
    // authentication rather than attempting to override it through another settings scope.
    for (index, path) in paths.iter().enumerate() {
        let settings = read_settings(path)?;
        if index != 1 {
            // These scopes cannot be rewritten in the disposable user settings. Do not
            // silently relocate a native policy into the temporary home and drop its rules.
            ensure!(
                settings["policyPaths"].as_array().is_none_or(|paths| paths
                    .iter()
                    .filter_map(Value::as_str)
                    .all(|path| native_home_path(path, home).is_none())),
                conduit::i18n::text("gemini.config_failed")
            );
        }
        let auth = settings.pointer("/security/auth");
        ensure!(
            auth.and_then(|a| a.get("enforcedType"))
                .filter(|v| !v.is_null() && *v != "")
                .is_none_or(|v| v == "gemini-api-key")
                && auth.and_then(|a| a.get("useExternal")) != Some(&Value::Bool(true)),
            error()
        );
        if index >= 2 {
            ensure!(
                auth.and_then(|a| a.get("selectedType"))
                    .filter(|v| !v.is_null() && *v != "")
                    .is_none_or(|v| v == "gemini-api-key"),
                error()
            );
        }
    }
    let native = home.join(".gemini");
    let isolated_home = run.directory.join("home");
    let isolated = isolated_home.join(".gemini");
    fs::create_dir_all(&isolated).context(conduit::i18n::text("gemini.config_failed"))?;
    let mut settings = read_settings(&paths[1])?;
    ensure!(
        settings
            .get("security")
            .is_none_or(|v| v.is_null() || v.is_object())
            && settings
                .get("advanced")
                .is_none_or(|v| v.is_null() || v.is_object())
            && settings
                .get("hooksConfig")
                .is_none_or(|v| v.is_null() || v.is_object())
            && settings
                .pointer("/security/auth")
                .is_none_or(|v| v.is_null() || v.is_object()),
        error()
    );
    settings["security"]["auth"]["selectedType"] = json!("gemini-api-key");
    settings["advanced"]["ignoreLocalEnv"] = json!(true);
    // Hooks execute outside ACP approval. Disable them only for this process; keep the
    // original native configuration (and its hook definitions) intact.
    settings["hooksConfig"]["enabled"] = json!(false);
    if let Some(paths) = settings
        .get_mut("policyPaths")
        .and_then(Value::as_array_mut)
    {
        for path in paths {
            if let Some(absolute) = path.as_str().and_then(|path| native_home_path(path, home)) {
                *path = json!(absolute.to_string_lossy());
            }
        }
    }
    fs::write(
        isolated.join("settings.json"),
        serde_json::to_vec(&settings)?,
    )
    .context(conduit::i18n::text("gemini.config_failed"))?;
    // ProjectRegistry can recover identifiers from the shared .project_root markers. Copy
    // its initial mapping as well for histories created by older CLI versions. Never link
    // settings, OAuth credentials, API-key stores, or the original registry file.
    for file in ["projects.json", "GEMINI.md", "trustedFolders.json"] {
        if native.join(file).is_file() {
            fs::copy(native.join(file), isolated.join(file))
                .context(conduit::i18n::text("gemini.config_failed"))?;
        }
    }
    for name in ["tmp", "history", "policies"] {
        let target = native.join(name);
        if name != "policies" || target.exists() {
            fs::create_dir_all(&target).context(conduit::i18n::text("gemini.config_failed"))?;
            let link = isolated.join(name);
            junction(&target, &link).context(conduit::i18n::text("gemini.config_failed"))?;
            run.links.push(link);
        }
    }
    run.environment.insert(
        "GEMINI_CLI_HOME".into(),
        isolated_home.to_string_lossy().into_owned(),
    );
    Ok(())
}

fn native_home_path(path: &str, home: &Path) -> Option<PathBuf> {
    let relative = if path == "~" || path.starts_with("~/") {
        path.get(1..)
    } else if path
        .get(..13)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("%userprofile%"))
    {
        path.get(13..)
    } else {
        None
    }?;
    Some(home.join(relative.trim_start_matches(['/', '\\'])))
}

#[cfg(windows)]
fn junction(target: &Path, link: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, GENERIC_WRITE, INVALID_HANDLE_VALUE},
        Storage::FileSystem::{
            CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        },
        System::IO::DeviceIoControl,
    };
    let target = fs::canonicalize(target)?;
    let display = target.as_os_str().to_string_lossy();
    let substitute = if let Some(rest) = display.strip_prefix(r"\\?\") {
        format!(r"\??\{rest}")
    } else {
        format!(r"\??\{display}")
    };
    let substitute: Vec<u16> = substitute.encode_utf16().collect();
    let print: Vec<u16> = target.as_os_str().encode_wide().collect();
    let data_len = 8 + (substitute.len() + print.len() + 2) * 2;
    if data_len + 8 > 16 * 1024 {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
    }
    let mut buffer = Vec::with_capacity(data_len + 8);
    buffer.extend_from_slice(&0xA0000003u32.to_le_bytes()); // IO_REPARSE_TAG_MOUNT_POINT
    for value in [
        data_len as u16,
        0,
        0,
        (substitute.len() * 2) as u16,
        ((substitute.len() + 1) * 2) as u16,
        (print.len() * 2) as u16,
    ] {
        buffer.extend_from_slice(&value.to_le_bytes());
    }
    for value in substitute.into_iter().chain([0]).chain(print).chain([0]) {
        buffer.extend_from_slice(&value.to_le_bytes());
    }
    fs::create_dir(link)?;
    let path: Vec<u16> = link.as_os_str().encode_wide().chain([0]).collect();
    // The newly created directory belongs to this run. A junction needs no symlink privilege.
    let result = unsafe {
        let handle = CreateFileW(
            path.as_ptr(),
            GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        );
        if handle == INVALID_HANDLE_VALUE {
            Err(std::io::Error::last_os_error())
        } else {
            let mut returned = 0;
            let ok = DeviceIoControl(
                handle,
                0x000900A4,
                buffer.as_ptr().cast(),
                buffer.len() as u32,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
            );
            let result = if ok == 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            };
            CloseHandle(handle);
            result
        }
    };
    if result.is_err() {
        let _ = fs::remove_dir(link);
    }
    result
}

#[cfg(unix)]
fn junction(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}
