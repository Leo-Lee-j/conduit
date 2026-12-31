use super::{Asset, Job, Kind};
use crate::design::{CaptureLimits, capture, paths};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    path::Path,
};

pub(super) const LIMIT: u64 = 128 * 1024 * 1024;

// Check top-level container boundaries, not codec support or playability.
fn mp4(mut data: &[u8]) -> Option<()> {
    let mut movie = false;
    let mut media = false;
    if data.get(4..8)? != b"ftyp" {
        return None;
    }
    while !data.is_empty() {
        let size = u32::from_be_bytes(data.get(..4)?.try_into().ok()?);
        let (size, header) = match size {
            0 => (data.len(), 8),
            1 => (
                usize::try_from(u64::from_be_bytes(data.get(8..16)?.try_into().ok()?)).ok()?,
                16,
            ),
            n => (n as usize, 8),
        };
        let payload = size.checked_sub(header)?;
        match data.get(4..8)? {
            b"ftyp" if payload < 8 => return None,
            b"moov" => movie |= payload >= 8,
            b"mdat" => media |= payload > 0,
            _ => {}
        }
        data = data.get(size..)?;
    }
    (movie && media).then_some(())
}

fn extension(kind: Kind, bytes: &[u8]) -> Option<&'static str> {
    if kind == Kind::Video {
        return mp4(bytes).map(|()| "mp4");
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let ext = match reader.format()? {
        image::ImageFormat::Png => "png",
        image::ImageFormat::Jpeg => "jpg",
        image::ImageFormat::WebP => "webp",
        _ => return None,
    };
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(LIMIT);
    reader.limits(limits);
    reader.decode().ok()?;
    Some(ext)
}

pub(super) fn store(working: &Path, job: &Job, bytes: &[u8]) -> Option<Asset> {
    if bytes.len() as u64 > LIMIT {
        return None;
    }
    let extension = extension(job.kind, bytes)?.to_owned();
    let asset = Asset {
        sha256: format!("{:x}", Sha256::digest(bytes)),
        extension,
        bytes: bytes.len() as u64,
    };
    let root = paths::directory(&working.parent()?.join("media"), true).ok()?;
    let file = root
        .path
        .join(format!("conduit-{}.{}", job.id, asset.extension));
    write_new(&file.with_extension("part"), &file, bytes)?;
    Some(asset)
}

fn write_new(temp: &Path, dest: &Path, bytes: &[u8]) -> Option<()> {
    let mut output = std::fs::File::create_new(temp).ok()?;
    let saved = output.write_all(bytes).and_then(|_| output.sync_all());
    drop(output);
    if saved.is_err() || capture::publish(temp, dest).is_err() {
        let _ = std::fs::remove_file(temp);
        return None;
    }
    Some(())
}

pub(crate) fn publish(working: &Path, job: &Job) -> Option<()> {
    if job.stage != super::Stage::Ready {
        return None;
    }
    let asset = job.asset.as_ref()?;
    let limits = CaptureLimits::default();
    if asset.bytes > limits.max_file_bytes {
        return None;
    }
    let filename = job.filename()?;
    let root = paths::directory(working, false).ok()?;
    let board = paths::directory(&job.board, false).ok()?;
    paths::contained(&root.path, &board.path).ok()?;
    let entry = paths::relative(&job.entry).ok()?;
    let target = paths::directory(&board.path.join(entry.parent()?), false).ok()?;
    let media = paths::directory(&working.parent()?.join("media"), false).ok()?;
    let mut bytes = Vec::new();
    paths::open_file(&media.path.join(&filename))
        .ok()?
        .take(asset.bytes + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 != asset.bytes || format!("{:x}", Sha256::digest(&bytes)) != asset.sha256
    {
        return None;
    }
    let files = capture::source_files(&board.path, limits).ok()?;
    if files.len() >= limits.max_files
        || files.iter().map(|f| f.bytes).sum::<u64>() + asset.bytes > limits.max_total_bytes
    {
        return None;
    }
    let dest = target.path.join(&filename);
    let temp = media.path.join(format!("{filename}.staging"));
    write_new(&temp, &dest, &bytes)
}
