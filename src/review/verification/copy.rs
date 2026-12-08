use super::*;

#[derive(Serialize)]
struct Input {
    path: String,
    digest: Option<String>,
    bytes: u64,
}

pub(super) struct Copy {
    pub root: PathBuf,
    inputs: Vec<Input>,
    remove_on_drop: bool,
}

fn reparse(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes() & 0x400 != 0
}

impl Copy {
    pub fn new(source: &Path) -> anyhow::Result<Self> {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let parent = std::env::temp_dir().canonicalize()?;
        anyhow::ensure!(
            !parent.starts_with(source),
            label("review.snapshot_outside")
        );
        let root = parent.join(format!(
            "conduit-verify-{}-{}-{}",
            std::process::id(),
            now(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        // Exclusive creation: never overwrite or clean a pre-existing directory.
        fs::create_dir(&root)?;
        let copy = Self {
            root,
            inputs: Vec::new(),
            remove_on_drop: true,
        };
        // A deliberately invalid gitfile prevents discovery of an unrelated
        // ancestor repository when TEMP happens to live inside one.
        fs::write(
            copy.root.join(".git"),
            b"Conduit verification copy; Git metadata is unavailable.\n",
        )?;
        Ok(copy)
    }

    pub fn materialize(
        &mut self,
        frozen: observation::Frozen,
        cwd: &Path,
        cancel: &AtomicBool,
    ) -> anyhow::Result<()> {
        let start = Instant::now();
        for (name, bytes) in frozen.files {
            anyhow::ensure!(
                !cancel.load(Ordering::Acquire),
                label("review.controlled_cancelled")
            );
            anyhow::ensure!(
                start.elapsed() < Duration::from_secs(10),
                label("review.snapshot_limit")
            );
            let path = self.root.join(&name);
            let input = Input {
                path: name,
                digest: bytes.as_ref().map(|b| digest(b)),
                bytes: bytes.as_ref().map_or(0, |b| b.len() as u64),
            };
            if let Some(bytes) = bytes {
                fs::create_dir_all(path.parent().unwrap())?;
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)?;
                file.write_all(&bytes)?;
            }
            self.inputs.push(input);
        }
        fs::create_dir_all(self.root.join(cwd))?;
        anyhow::ensure!(self.unchanged()?, label("review.snapshot_unstable"));
        Ok(())
    }

    pub fn fingerprint(&self) -> String {
        // Versioned, ordered path/content manifest; no source root or timestamps.
        digest(&serde_json::to_vec(&(1, &self.inputs)).expect("serializable input manifest"))
    }

    pub fn unchanged(&self) -> anyhow::Result<bool> {
        let start = Instant::now();
        anyhow::ensure!(
            !reparse(&fs::symlink_metadata(&self.root)?),
            label("review.snapshot_unsupported")
        );
        for input in &self.inputs {
            anyhow::ensure!(
                start.elapsed() < Duration::from_secs(5),
                label("review.snapshot_limit")
            );
            let mut path = self.root.clone();
            let mut missing = false;
            for part in Path::new(&input.path).components() {
                path.push(part);
                match fs::symlink_metadata(&path) {
                    Ok(meta) => {
                        anyhow::ensure!(!reparse(&meta), label("review.snapshot_unsupported"))
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        missing = true;
                        break;
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            if missing {
                if input.digest.is_some() {
                    return Ok(false);
                }
                continue;
            }
            let Some(expected) = &input.digest else {
                return Ok(false);
            };
            let meta = fs::symlink_metadata(&path)?;
            if !meta.is_file() || meta.len() != input.bytes {
                return Ok(false);
            }
            let mut content = Vec::new();
            File::open(&path)?
                .take(input.bytes + 1)
                .read_to_end(&mut content)?;
            if content.len() as u64 != input.bytes || digest(&content) != *expected {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub fn preserve(mut self) {
        self.remove_on_drop = false;
    }

    pub fn cleanup(mut self) -> anyhow::Result<()> {
        self.remove_on_drop = false;
        // Only our exclusively created root. remove_dir_all unlinks reparse
        // points rather than traversing them; refuse replacement of the root.
        let until = Instant::now() + Duration::from_secs(2);
        loop {
            let metadata = match fs::symlink_metadata(&self.root) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(error) => return Err(error.into()),
            };
            anyhow::ensure!(!reparse(&metadata), label("review.snapshot_unsupported"));
            match fs::remove_dir_all(&self.root) {
                Ok(()) => return Ok(()),
                // Process termination and background scanners can briefly hold
                // Windows file handles after the Job reports no active process.
                Err(error)
                    if matches!(error.raw_os_error(), Some(5 | 32 | 145))
                        && Instant::now() < until =>
                {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(error) => return Err(error.into()),
            }
        }
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        if self.remove_on_drop && fs::symlink_metadata(&self.root).is_ok_and(|m| !reparse(&m)) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}
