//! Offline repair for a closed Codex conversation. Dry run unless --apply is explicit.
use anyhow::{Context, Result, ensure};
use conduit::image_limit::{ASTRA_LIMIT, find_rollout, repair};
use std::{env, path::PathBuf};

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let id = args
        .next()
        .context("usage: repair_codex_images SESSION_UUID [--apply]")?;
    let mode = args.next();
    ensure!(mode.as_deref().is_none_or(|arg| arg == "--apply") && args.next().is_none());
    let home = env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("USERPROFILE")
                .or_else(|| env::var_os("HOME"))
                .map(|p| PathBuf::from(p).join(".codex"))
        })
        .context("Codex home not found")?;
    let path = find_rollout(&home, &id)?;
    let result = repair(&path, &id, ASTRA_LIMIT, mode.is_some())?;
    println!(
        "{}: {:?} (bytes before, after)",
        path.display(),
        result.changes
    );
    if let Some(backup) = result.backup {
        println!("Repaired. Backup: {}", backup.display());
    } else {
        println!("No files changed.");
    }
    Ok(())
}
