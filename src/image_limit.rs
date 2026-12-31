//! Codex stores tool images in the rollout, so a rejected image survives retries.
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{
    ImageEncoder, ImageReader,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use serde_json::Value;
use std::{
    fs::{self, File, OpenOptions},
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
};

pub const ASTRA_LIMIT: usize = 1024 * 1024;
const MAX_ROLLOUT: u64 = 128 * 1024 * 1024;
const MAX_IMAGE: usize = 16 * 1024 * 1024;

/// Prefer lossless recompression. Preserve transparency even when resizing.
pub fn fit_png(bytes: &[u8], limit: usize) -> Result<Vec<u8>> {
    ensure!(bytes.len() <= MAX_IMAGE && limit > 0);
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(12_000);
    limits.max_image_height = Some(12_000);
    limits.max_alloc = Some(192 * 1024 * 1024);
    reader.limits(limits);
    let decoder = reader.into_decoder()?;
    let (w, h) = image::ImageDecoder::dimensions(&decoder);
    ensure!(u64::from(w) * u64::from(h) <= 32 * 1024 * 1024);
    let mut image = image::DynamicImage::from_decoder(decoder)?;
    loop {
        let mut png = Vec::new();
        PngEncoder::new_with_quality(&mut png, CompressionType::Best, FilterType::Adaptive)
            .write_image(
                image.as_bytes(),
                image.width(),
                image.height(),
                image.color().into(),
            )?;
        if png.len() <= limit {
            return Ok(png);
        }
        ensure!(
            image.width() > 1 || image.height() > 1,
            "image limit too small"
        );
        let scale = (limit as f64 / png.len() as f64).sqrt() * 0.94;
        image = image.resize(
            ((image.width() as f64 * scale) as u32).max(1),
            ((image.height() as f64 * scale) as u32).max(1),
            image::imageops::FilterType::Triangle,
        );
    }
}

fn repair_item(item: &mut Value, limit: usize, changes: &mut Vec<(usize, usize)>) -> Result<()> {
    let field = match item["type"].as_str() {
        Some("function_call_output" | "custom_tool_call_output") => "output",
        Some("message") if item["role"] == "user" => "content",
        _ => return Ok(()),
    };
    let Some(parts) = item.get_mut(field).and_then(Value::as_array_mut) else {
        return Ok(());
    };
    for part in parts {
        if part["type"] != "input_image" {
            continue;
        }
        let Some((mime, data)) = part["image_url"]
            .as_str()
            .and_then(|url| url.strip_prefix("data:image/"))
            .and_then(|s| s.split_once(";base64,"))
        else {
            continue;
        };
        if !matches!(mime, "png" | "jpeg" | "jpg" | "webp" | "bmp") || data.len() / 4 * 3 <= limit {
            continue;
        }
        ensure!(data.len() <= MAX_IMAGE.div_ceil(3) * 4);
        let bytes = STANDARD.decode(data)?;
        if bytes.len() <= limit {
            continue;
        }
        let png = fit_png(&bytes, limit)?;
        changes.push((bytes.len(), png.len()));
        part["image_url"] =
            Value::String(format!("data:image/png;base64,{}", STANDARD.encode(png)));
    }
    Ok(())
}

fn rewrite(source: &str, id: &str, limit: usize) -> Result<(String, Vec<(usize, usize)>)> {
    let meta: Value = serde_json::from_str(source.lines().next().context("empty rollout")?)?;
    ensure!(
        meta["type"] == "session_meta" && meta["payload"]["id"] == id,
        "wrong session"
    );
    let mut changes = Vec::new();
    let mut output = String::with_capacity(source.len());
    for line in source.split_inclusive('\n') {
        let mut entry: Value = serde_json::from_str(line)?;
        let before = changes.len();
        match entry["type"].as_str() {
            Some("response_item") => repair_item(&mut entry["payload"], limit, &mut changes)?,
            Some("compacted") => {
                if let Some(items) = entry
                    .pointer_mut("/payload/replacement_history")
                    .and_then(Value::as_array_mut)
                {
                    for item in items {
                        repair_item(item, limit, &mut changes)?;
                    }
                }
            }
            _ => {}
        }
        if changes.len() == before {
            output.push_str(line);
        } else {
            output.push_str(&serde_json::to_string(&entry)?);
            output.push_str(&line[line.trim_end_matches(['\r', '\n']).len()..]);
        }
    }
    Ok((output, changes))
}

pub struct Repair {
    pub changes: Vec<(usize, usize)>,
    pub backup: Option<PathBuf>,
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    if let Err(err) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(err.into());
    }
    Ok(())
}

/// Refuse ambiguous matches and links. Never take a file path from an error message.
pub fn find_rollout(home: &Path, id: &str) -> Result<PathBuf> {
    ensure!(
        id.len() == 36
            && id
                .bytes()
                .enumerate()
                .all(|(i, b)| if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                })
    );
    let root = home.canonicalize()?.join("sessions");
    ensure!(root.canonicalize()? == root);
    let mut found = None;
    let suffix = format!("-{id}.jsonl");
    for entry in ignore::WalkBuilder::new(&root)
        .standard_filters(false)
        .max_depth(Some(4))
        .build()
    {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy();
        if entry.depth() == 4 && name.starts_with("rollout-") && name.ends_with(&suffix) {
            ensure!(entry.file_type().is_some_and(|t| t.is_file()) && found.is_none());
            let path = entry.path().canonicalize()?;
            ensure!(path.starts_with(&root));
            found = Some(path);
        }
    }
    found.context("session rollout not found")
}

/// Writer exclusion covers the read, backup and atomic replacement on Windows.
pub fn repair(path: &Path, id: &str, limit: usize, apply: bool) -> Result<Repair> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        if apply {
            options.share_mode(
                windows_sys::Win32::Storage::FileSystem::FILE_SHARE_DELETE
                    | windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ,
            );
        }
    }
    let mut file = options.open(path)?;
    ensure!(file.metadata()?.len() <= MAX_ROLLOUT);
    let mut source = String::new();
    (&mut file)
        .take(MAX_ROLLOUT + 1)
        .read_to_string(&mut source)?;
    ensure!(source.len() as u64 <= MAX_ROLLOUT);
    let (output, changes) = rewrite(&source, id, limit)?;
    if !apply || changes.is_empty() {
        return Ok(Repair {
            changes,
            backup: None,
        });
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let backup = path.with_extension(format!("jsonl.{stamp}.bak"));
    let temp = path.with_extension(format!("jsonl.{stamp}.tmp"));
    write_new(&backup, source.as_bytes())?;
    write_new(&temp, output.as_bytes())?;
    let result = (|| -> Result<()> {
        ensure!(
            fs::read(path)? == source.as_bytes(),
            "session changed during repair"
        );
        fs::rename(&temp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result?;
    Ok(Repair {
        changes,
        backup: Some(backup),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> (String, usize) {
        let mut bytes = Vec::new();
        let pixels: Vec<u8> = (0..128 * 128)
            .map(|v| ((v * 109) ^ (v / 41)) as u8)
            .collect();
        PngEncoder::new(&mut bytes)
            .write_image(&pixels, 128, 128, image::ExtendedColorType::L8)
            .unwrap();
        let url = format!("data:image/png;base64,{}", STANDARD.encode(&bytes));
        let item = json!({"type":"function_call_output", "call_id":"abc", "output":[
            {"type":"input_text","text":url}, {"type":"input_image","image_url":url,"detail":"high"}]});
        let lines = [
            json!({"type":"session_meta","payload":{"id":"test"}}),
            json!({"type":"response_item","payload":item}),
            json!({"type":"compacted","payload":{"replacement_history":[item]}}),
        ];
        (lines.map(|v| v.to_string()).join("\r\n"), bytes.len())
    }

    #[test]
    fn image_limit_only_changes_structured_images_above_limit() {
        let (source, size) = fixture();
        assert_eq!(
            rewrite(&source, "test", size).unwrap(),
            (source.clone(), vec![])
        );
        let (output, changes) = rewrite(&source, "test", 512).unwrap();
        assert_eq!(changes.len(), 2);
        assert!(
            changes
                .iter()
                .all(|&(before, after)| before == size && after <= 512)
        );
        let item = |text: &str| {
            serde_json::from_str::<Value>(text.lines().nth(1).unwrap()).unwrap()["payload"].clone()
        };
        let mut original = item(&source);
        let edited = item(&output);
        original["output"][1]["image_url"] = edited["output"][1]["image_url"].clone();
        assert_eq!(original, edited);
        assert_eq!(rewrite(&output, "test", 512).unwrap(), (output, vec![]));
    }

    #[test]
    fn image_limit_repair_is_backed_up_and_fails_closed() {
        let dir = std::env::temp_dir().join(format!(
            "image-repair-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("test.jsonl");
        let (source, _) = fixture();
        fs::write(&path, format!("{source}\n{{")).unwrap();
        assert!(repair(&path, "test", 512, true).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), format!("{source}\n{{"));
        fs::write(&path, &source).unwrap();
        assert!(repair(&path, "other", 512, true).is_err());
        assert!(repair(&path, "test", 512, false).unwrap().backup.is_none());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        let backup = repair(&path, "test", 512, true).unwrap().backup.unwrap();
        assert_eq!(fs::read_to_string(&backup).unwrap(), source);
        assert!(repair(&path, "test", 512, true).unwrap().backup.is_none());
        fs::remove_file(path).unwrap();
        fs::remove_file(backup).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
