//! Read-only observation of Codex turns owned outside this desktop process.
//! An absent local ActiveRun is not evidence that a native conversation is idle.
use serde_json::Value;
use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Idle,
    Running,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Observation {
    pub status: Status,
    pub started_at: Option<u64>,
    pub checked_at: u64,
}

impl Observation {
    pub fn unknown(now: u64) -> Self {
        Self {
            status: Status::Unknown,
            started_at: None,
            checked_at: now,
        }
    }
    pub fn state(&self, now: u64) -> &'static str {
        if now.saturating_sub(self.checked_at) > 10 {
            return "external_unknown";
        }
        match self.status {
            Status::Idle => "idle",
            Status::Running => "external_running",
            Status::Unknown => "external_unknown",
        }
    }
}

#[derive(Default)]
struct Turn {
    native_id: Option<String>,
    turn_id: Option<String>,
    started_at: Option<u64>,
    last_event: u64,
    ended: bool,
    known: bool,
}

impl Turn {
    fn accept(&mut self, value: &Value) {
        let timestamp = value["timestamp"]
            .as_str()
            .and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok())
            .map(|date| date.timestamp().max(0) as u64)
            .unwrap_or(0);
        self.last_event = self.last_event.max(timestamp);
        let payload = &value["payload"];
        if value["type"] == "session_meta" {
            self.native_id = payload["id"].as_str().map(str::to_owned);
        }
        if value["type"] != "event_msg" {
            return;
        }
        match payload["type"].as_str() {
            Some("task_started") => {
                self.turn_id = payload["turn_id"].as_str().map(str::to_owned);
                self.started_at = Some(timestamp);
                self.known = true;
                self.ended = false;
            }
            Some("task_complete" | "task_completed" | "turn_aborted") => {
                let id = payload["turn_id"].as_str();
                if id.is_none() || self.turn_id.is_none() || id == self.turn_id.as_deref() {
                    self.ended = true;
                    self.known = true;
                }
            }
            _ => {}
        }
    }
    fn observation(&self, id: &str, now: u64, complete: bool) -> Observation {
        let valid = self.native_id.as_deref() == Some(id) && complete && self.known;
        let status = if !valid {
            Status::Unknown
        } else if self.ended {
            Status::Idle
        } else if now.saturating_sub(self.last_event) <= 120 && self.last_event <= now + 5 {
            Status::Running
        } else {
            Status::Unknown
        };
        Observation {
            status,
            started_at: self.started_at,
            checked_at: now,
        }
    }
}

#[derive(Default)]
pub(crate) struct Reader {
    paths: HashMap<String, PathBuf>,
    files: HashMap<String, (u64, Option<SystemTime>, Turn, bool)>,
    discovered_at: u64,
}

impl Reader {
    pub fn scan(&mut self, ids: &[String], now: u64) -> HashMap<String, Observation> {
        let mut roots = Vec::new();
        if let Some(root) = std::env::var_os("CODEX_HOME") {
            roots.push(PathBuf::from(root).join("sessions"));
        }
        if let Some(root) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
            roots.push(PathBuf::from(root).join(".codex/sessions"));
        }
        if self.paths.is_empty()
            || (ids.iter().any(|id| !self.paths.contains_key(id))
                && now.saturating_sub(self.discovered_at) >= 5)
        {
            for root in roots {
                discover(&root, 0, &mut self.paths);
            }
            self.discovered_at = now;
        }
        ids.iter()
            .map(|id| (id.clone(), self.read(id, now)))
            .collect()
    }

    fn read(&mut self, id: &str, now: u64) -> Observation {
        let Some(path) = self.paths.get(id) else {
            return Observation::unknown(now);
        };
        let Ok(meta) = std::fs::metadata(path) else {
            self.files.remove(id);
            return Observation::unknown(now);
        };
        let stamp = (meta.len(), meta.modified().ok());
        if let Some((len, modified, turn, complete)) = self.files.get(id) {
            if (*len, *modified) == stamp {
                return turn.observation(id, now, *complete);
            }
        }
        // The parser is off the UI thread, bounded, and never keeps message bodies.
        let Ok(file) = File::open(path) else {
            return Observation::unknown(now);
        };
        let mut reader = BufReader::new(file.take(64 * 1024 * 1024));
        let mut turn = Turn::default();
        let mut complete = stamp.0 <= 64 * 1024 * 1024;
        loop {
            let mut line = Vec::new();
            match reader
                .by_ref()
                .take(8 * 1024 * 1024 + 1)
                .read_until(b'\n', &mut line)
            {
                Ok(0) => break,
                Ok(n) if n <= 8 * 1024 * 1024 => match serde_json::from_slice::<Value>(&line) {
                    Ok(value) => turn.accept(&value),
                    Err(_) => complete = false,
                },
                _ => {
                    complete = false;
                    break;
                }
            }
        }
        // A file changed while reading is observed again before reporting idle.
        complete &= std::fs::metadata(path)
            .is_ok_and(|after| (after.len(), after.modified().ok()) == stamp);
        let result = turn.observation(id, now, complete);
        self.files
            .insert(id.to_owned(), (stamp.0, stamp.1, turn, complete));
        result
    }
}

fn discover(path: &Path, depth: usize, paths: &mut HashMap<String, PathBuf>) {
    if depth > 3 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            discover(&entry.path(), depth + 1, paths);
        } else if kind.is_file() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if let Some(stem) = name.strip_suffix(".jsonl") {
                if let Some(id) = stem.get(stem.len().saturating_sub(36)..).filter(|id| {
                    id.len() == 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
                }) {
                    paths.entry(id.to_owned()).or_insert_with(|| entry.path());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn event(kind: &str, id: &str, time: u64) -> Value {
        json!({"type":"event_msg","timestamp":chrono::DateTime::from_timestamp(time as i64,0).unwrap().to_rfc3339(),"payload":{"type":kind,"turn_id":id}})
    }
    #[test]
    fn native_turn_lifecycle_never_equates_missing_or_stale_state_with_idle() {
        let mut turn = Turn::default();
        assert_eq!(
            turn.observation("native", 1000, true).status,
            Status::Unknown
        );
        turn.accept(&json!({"type":"session_meta","payload":{"id":"native"}}));
        turn.accept(&event("task_started", "first", 1000));
        assert_eq!(
            turn.observation("native", 1010, true).status,
            Status::Running
        );
        assert_eq!(
            turn.observation("native", 1201, true).status,
            Status::Unknown
        );
        turn.accept(&event("task_started", "second", 1202));
        turn.accept(&event("task_complete", "first", 1203));
        assert_eq!(
            turn.observation("native", 1204, true).status,
            Status::Running
        );
        turn.accept(&event("task_complete", "second", 1205));
        assert_eq!(turn.observation("native", 1206, true).status, Status::Idle);
        assert_eq!(
            turn.observation("native", 1206, false).status,
            Status::Unknown
        );
        assert_eq!(
            turn.observation("different", 1206, true).status,
            Status::Unknown
        );
        assert_eq!(
            turn.observation("native", 1206, true).state(1217),
            "external_unknown"
        );
    }

    #[test]
    fn file_observation_tracks_append_completion_and_rejects_partial_or_wrong_logs() {
        use std::io::Write;
        let path = std::env::temp_dir().join(format!(
            "conduit-remote-activity-{}-{}.jsonl",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut reader = Reader::default();
        reader.paths.insert("native".into(), path.clone());
        assert_eq!(reader.read("native", 1000).status, Status::Unknown);
        let header = json!({"type":"session_meta","payload":{"id":"native"}});
        std::fs::write(
            &path,
            format!("{header}\n{}\n", event("task_started", "turn", 1000)),
        )
        .unwrap();
        assert_eq!(reader.read("native", 1001).status, Status::Running);
        assert_eq!(reader.read("native", 1002).state(1002), "external_running");
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(file, "{}", event("task_complete", "turn", 1003)).unwrap();
        file.flush().unwrap();
        assert_eq!(reader.read("native", 1004).status, Status::Idle);
        write!(file, "{{\"type\":\"event_msg\",\"payload\":").unwrap();
        file.flush().unwrap();
        assert_eq!(reader.read("native", 1005).status, Status::Unknown);
        drop(file);
        std::fs::write(
            &path,
            format!("{header}\n{}\n", event("task_started", "next", 1006)),
        )
        .unwrap();
        assert_eq!(reader.read("native", 1007).status, Status::Running);
        reader.paths.insert("wrong".into(), path.clone());
        assert_eq!(reader.read("wrong", 1007).status, Status::Unknown);
        assert_eq!(reader.read("native", 1207).status, Status::Unknown);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(reader.read("native", 1208).status, Status::Unknown);
    }
}
