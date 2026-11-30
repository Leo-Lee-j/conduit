//! Windows process launch data shared by manual shells and configured runs.
use anyhow::{Result, ensure};
use std::{
    cmp::Ordering,
    ffi::{OsStr, OsString, c_void},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    ptr::null,
};
use windows_sys::Win32::{
    Globalization::{CSTR_EQUAL, CSTR_LESS_THAN, CompareStringOrdinal},
    System::SystemInformation::GetSystemDirectoryW,
};

#[derive(Clone)]
pub(crate) struct Command {
    pub exe: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
}

pub(super) struct Prepared {
    pub exe: PathBuf,
    pub cwd: PathBuf,
    pub command_line: String,
    environment: Vec<u16>,
}

impl Prepared {
    pub fn environment(&self) -> *const c_void {
        if self.environment.is_empty() {
            null()
        } else {
            self.environment.as_ptr().cast()
        }
    }
}

impl Command {
    pub(super) fn prepare(self) -> Result<Prepared> {
        let cwd = crate::child::normalized_dir(&self.cwd);
        let exe = crate::child::normalized_dir(&self.exe);
        ensure!(
            exe.is_absolute(),
            conduit::i18n::text("terminal.command.absolute_program")
        );
        let batch = exe
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"));
        let (exe, command_line) = if batch {
            let script = exe.to_str().ok_or_else(batch_error)?;
            // cmd silently substitutes a different working directory for UNC paths.
            ensure!(
                !cwd.as_os_str().to_string_lossy().starts_with(r"\\"),
                conduit::i18n::text("terminal.command.batch_unc_directory")
            );
            let tail = batch_tail(script, &self.args)?;
            let cmd = system_cmd()?;
            let line = format!("{} {tail}", crate::child::quote_arg(&cmd.to_string_lossy()));
            (cmd, line)
        } else {
            let mut line = crate::child::quote_arg(&exe.to_string_lossy());
            for arg in &self.args {
                line.push(' ');
                line.push_str(&crate::child::quote_arg(arg));
            }
            (exe, line)
        };
        let limit = if batch { 8191 } else { 32766 };
        ensure!(
            command_line.encode_utf16().count() <= limit,
            conduit::i18n::text("terminal.command.command_too_long")
        );
        Ok(Prepared {
            exe,
            cwd,
            command_line,
            environment: environment_block(&self.env)?,
        })
    }
}

fn system_cmd() -> Result<PathBuf> {
    let mut path = vec![0; 260];
    let mut len = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
    if len >= path.len() {
        path.resize(len, 0);
        len = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
    }
    ensure!(
        len != 0 && len < path.len(),
        conduit::i18n::text("terminal.shell.cmd_exe_not_found")
    );
    Ok(PathBuf::from(OsString::from_wide(&path[..len])).join("cmd.exe"))
}

fn batch_error() -> anyhow::Error {
    anyhow::anyhow!(conduit::i18n::text(
        "terminal.command.unsafe_batch_argument"
    ))
}

fn batch_tail(script: &str, args: &[String]) -> Result<String> {
    // /s removes only the outer quotes. Each following item has its own cmd
    // quotes. Reject expansion/control characters which wrappers may reparse.
    let mut tail = String::from("/d /v:off /s /c \"");
    for (index, value) in std::iter::once(script)
        .chain(args.iter().map(String::as_str))
        .enumerate()
    {
        if value
            .chars()
            .any(|c| c.is_control() || "%!^&|<>\"".contains(c) || (index != 0 && "()".contains(c)))
        {
            return Err(batch_error());
        }
        if index != 0 {
            tail.push(' ');
        }
        tail.push('"');
        tail.push_str(value);
        tail.push('"');
    }
    tail.push('"');
    Ok(tail)
}

fn compare_keys(left: &[u16], right: &[u16]) -> Ordering {
    match unsafe {
        CompareStringOrdinal(
            left.as_ptr(),
            left.len() as i32,
            right.as_ptr(),
            right.len() as i32,
            1,
        )
    } {
        CSTR_LESS_THAN => Ordering::Less,
        CSTR_EQUAL => Ordering::Equal,
        _ => Ordering::Greater,
    }
}

fn environment_block(overrides: &[(String, String)]) -> Result<Vec<u16>> {
    if overrides.is_empty() {
        return Ok(Vec::new());
    }
    let mut entries: Vec<(Vec<u16>, Vec<u16>)> = std::env::vars_os()
        .map(|(key, value)| (key.encode_wide().collect(), value.encode_wide().collect()))
        .collect();
    entries.sort_by(|(left, _), (right, _)| compare_keys(left, right));
    entries.dedup_by(|(left, _), (right, _)| compare_keys(left, right).is_eq());
    for (key, value) in overrides {
        ensure!(
            !key.is_empty() && !key.contains(['=', '\0']) && !value.contains('\0'),
            conduit::i18n::text("terminal.command.invalid_environment_variable")
        );
        let key: Vec<_> = key.encode_utf16().collect();
        let value: Vec<_> = value.encode_utf16().collect();
        match entries.binary_search_by(|(name, _)| compare_keys(name, &key)) {
            Ok(index) => entries[index] = (key, value),
            Err(index) => entries.insert(index, (key, value)),
        }
    }
    let mut block = Vec::new();
    for (key, value) in entries {
        block.extend(key);
        block.push(b'=' as u16);
        block.extend(value);
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_uses_case_insensitive_keys_and_utf16() {
        let block = environment_block(&[
            ("CONDUIT_Ä".into(), "old".into()),
            ("conduit_ä".into(), "中文".into()),
        ])
        .unwrap();
        assert!(block.ends_with(&[0, 0]));
        let entries = block
            .split(|c| *c == 0)
            .map(String::from_utf16_lossy)
            .collect::<Vec<_>>();
        assert!(entries.iter().any(|entry| entry == "conduit_ä=中文"));
        assert!(!entries.iter().any(|entry| entry == "CONDUIT_Ä=old"));
        assert!(environment_block(&[("INVALID=KEY".into(), "x".into())]).is_err());
    }

    #[test]
    fn batch_quotes_spaces_and_rejects_expansion_and_control_characters() {
        assert_eq!(
            batch_tail(
                r"C:\运行 工具\npm.cmd",
                &["run".into(), "hello world".into()]
            )
            .unwrap(),
            r#"/d /v:off /s /c ""C:\运行 工具\npm.cmd" "run" "hello world"""#
        );
        for character in ['%', '!', '^', '&', '|', '<', '>', '"', '(', ')', '\n', '\0'] {
            assert!(batch_tail(r"C:\npm.cmd", &[format!("bad{character}arg")]).is_err());
        }
    }
}
