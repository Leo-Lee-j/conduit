//! Recorded tool changes only: paths are labels, never filesystem requests.
use serde::{Deserialize, Serialize};

pub(crate) const MAX_INPUT_BYTES: usize = 512 * 1024;
pub(crate) const MAX_FILES: usize = 16;
pub(crate) const MAX_LINES: usize = 400;
pub(crate) const MAX_FILE_BYTES: usize = 64 * 1024;
pub(crate) const MAX_PATH_BYTES: usize = 2048;
pub(crate) const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

pub(crate) struct Target {
    pub session: u64,
    pub message: String,
    pub revision: String,
    pub epoch: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Snapshot {
    pub version: u8,
    pub host_epoch: String,
    pub session_id: String,
    pub message_id: String,
    pub revision: String,
    pub files: Vec<File>,
    pub truncated: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct File {
    pub path: String,
    pub added: usize,
    pub removed: usize,
    pub lines: Vec<Line>,
    pub truncated: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Line {
    pub kind: Kind,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    Add,
    Remove,
    Context,
    Hunk,
}

impl Snapshot {
    pub(crate) fn valid(&self, epoch: &str, session: &str, message: &str, revision: &str) -> bool {
        self.version == 1
            && self.host_epoch == epoch
            && self.session_id == session
            && self.message_id == message
            && self.revision == revision
            && self.files.len() <= MAX_FILES
            && self.files.iter().all(|file| {
                file.path.len() <= MAX_PATH_BYTES
                    && !file.path.contains(['\n', '\r'])
                    && file.lines.len() <= MAX_LINES
                    && file.lines.iter().map(|line| line.text.len()).sum::<usize>()
                        <= MAX_FILE_BYTES
                    && file
                        .lines
                        .iter()
                        .all(|line| !line.text.contains(['\n', '\r']))
            })
            && serde_json::to_vec(self).is_ok_and(|bytes| bytes.len() <= MAX_RESPONSE_BYTES)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incoming_diff_rejects_wrong_identity_excess_files_and_oversized_lines() {
        let mut snapshot = Snapshot {
            version: 1,
            host_epoch: "epoch".into(),
            session_id: "42".into(),
            message_id: "t".into(),
            revision: "a".repeat(64),
            files: vec![],
            truncated: false,
        };
        assert!(snapshot.valid("epoch", "42", "t", &"a".repeat(64)));
        assert!(!snapshot.valid("new-epoch", "42", "t", &"a".repeat(64)));
        assert!(!snapshot.valid("epoch", "other", "t", &"a".repeat(64)));
        assert!(!snapshot.valid("epoch", "42", "other", &"a".repeat(64)));
        let file = File {
            path: "file".into(),
            added: 1,
            removed: 0,
            truncated: false,
            lines: vec![Line {
                kind: Kind::Add,
                text: "line".into(),
            }],
        };
        snapshot.files = vec![file.clone(); MAX_FILES + 1];
        assert!(!snapshot.valid("epoch", "42", "t", &"a".repeat(64)));
        snapshot.files = vec![file];
        snapshot.files[0].lines[0].text = "x".repeat(MAX_FILE_BYTES + 1);
        assert!(!snapshot.valid("epoch", "42", "t", &"a".repeat(64)));
        snapshot.files[0].lines[0].text = "one\ntwo".into();
        assert!(!snapshot.valid("epoch", "42", "t", &"a".repeat(64)));
    }
}
