use super::*;
use std::io::Write;

struct Fixture {
    root: PathBuf,
    workspace: PathBuf,
    index: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "conduit-history-tests-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        Self {
            workspace: root.join("workspace"),
            index: root.join("history.sqlite3"),
            root,
        }
    }
    fn file(&self, provider: Provider, name: &str) -> PathBuf {
        let directory = self.root.join(match provider {
            Provider::Claude => ".claude/projects/project",
            _ => ".codex/sessions/2026/11/04",
        });
        std::fs::create_dir_all(&directory).unwrap();
        directory.join(format!("{name}.jsonl"))
    }
    fn scanner(&self) -> Scanner {
        Scanner::open(
            Some(&self.root),
            vec![self.workspace.clone()],
            Vec::new(),
            &self.index,
            Some(&self.opencode_path()),
            &AtomicBool::new(false),
        )
    }
    fn scan(&self) -> Batch {
        let mut scanner = self.scanner();
        let cancel = AtomicBool::new(false);
        let mut batch = scanner.next(&cancel);
        while !batch.done {
            let next = scanner.next(&cancel);
            batch.merge_read_metrics(&next);
            batch.sessions[0].extend(next.sessions.into_iter().next().unwrap());
            batch.warnings.extend(next.warnings);
            batch.completed = next.completed;
            batch.done = next.done;
        }
        batch
    }
    fn claude(&self, id: &str, text: &str) -> String {
        format!(
            "{}\n",
            serde_json::json!({"type":"user", "sessionId":id, "cwd":self.workspace, "promptSource":"sdk", "message":{"content":text}})
        )
    }
    fn codex_meta(&self) -> String {
        format!(
            "{}\n",
            serde_json::json!({"type":"session_meta", "payload":{"id":"native-codex", "cwd":self.workspace, "timestamp":"2026-11-04T00:00:00Z"}})
        )
    }

    fn opencode_path(&self) -> PathBuf {
        self.root.join(".local/share/opencode/opencode.db")
    }

    fn opencode(&self) -> rusqlite::Connection {
        let path = self.opencode_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let connection = rusqlite::Connection::open(path).unwrap();
        connection.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE session (id TEXT PRIMARY KEY, directory TEXT, title TEXT,
                parent_id TEXT, time_archived INTEGER, time_created INTEGER, time_updated INTEGER);
             CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, data TEXT);
             CREATE TABLE part (id TEXT PRIMARY KEY, message_id TEXT, session_id TEXT,
                time_created INTEGER, data TEXT);
             CREATE INDEX message_session ON message(session_id,time_created,id);
             CREATE INDEX part_message ON part(message_id,id);"
        ).unwrap();
        connection
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert_eq!(
            self.root.parent(),
            Some(std::env::temp_dir().canonicalize().unwrap().as_path())
        );
        assert!(
            self.root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("conduit-history-tests-")
        );
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn parser_upgrade_restores_usage_even_when_old_history_stamps_match() {
    let fixture = Fixture::new();
    let path = fixture.file(Provider::Codex, "usage");
    std::fs::write(
        &path,
        super::usage_tests::codex_lines(&fixture.workspace, 1000, 100),
    )
    .unwrap();
    let first = fixture.scan();
    assert_eq!(first.sessions[0][0].usage.context_tokens, Some(105));
    {
        let connection = rusqlite::Connection::open(&fixture.index).unwrap();
        connection
            .execute(
                "UPDATE history_files SET metadata = json_set(metadata, '$.version', 9)",
                [],
            )
            .unwrap();
    }
    let mut scanner = Scanner::open(
        Some(&fixture.root),
        vec![fixture.workspace.clone()],
        first.file_stamps,
        &fixture.index,
        None,
        &AtomicBool::new(false),
    );
    let mut imported = Vec::new();
    loop {
        let batch = scanner.next(&AtomicBool::new(false));
        assert!(batch.warnings.is_empty());
        imported.extend(batch.sessions.into_iter().flatten());
        if batch.done {
            break;
        }
    }
    assert_eq!(imported.len(), 1);
    assert_eq!(imported[0].usage.context_tokens, Some(105));
    assert_eq!(imported[0].usage.input_tokens, 1000);
}
fn append(path: &Path, text: &str) {
    File::options()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
}
fn messages(batch: &Batch) -> Value {
    serde_json::to_value(&batch.sessions[0][0].messages).unwrap()
}

fn opencode_session(connection: &rusqlite::Connection, fixture: &Fixture, id: &str) {
    connection.execute(
        "INSERT INTO session VALUES (?1, ?2, '历史会话', NULL, NULL, 1791619301308, 1791619301308)",
        rusqlite::params![id, fixture.workspace.to_string_lossy()],
    ).unwrap();
    connection.execute(
        "INSERT INTO message VALUES (?1, ?2, 1791619301389, ?3)",
        rusqlite::params![format!("{id}-user"), id, serde_json::json!({"role":"user", "model":{"providerID":"local", "modelID":"test-model"}}).to_string()],
    ).unwrap();
    opencode_part(
        connection,
        id,
        &format!("{id}-user"),
        "0",
        serde_json::json!({"type":"text", "text":"检查导入"}),
    );
}

fn opencode_part(
    connection: &rusqlite::Connection,
    session: &str,
    message: &str,
    id: &str,
    data: Value,
) {
    connection
        .execute(
            "INSERT INTO part VALUES (?1, ?2, ?3, 1791619301389, ?4)",
            rusqlite::params![
                format!("{session}-{id}"),
                message,
                session,
                data.to_string()
            ],
        )
        .unwrap();
}

#[test]
fn opencode_usage_is_not_multiplied_by_message_parts_or_repeated_scans() {
    let fixture = Fixture::new();
    let connection = fixture.opencode();
    opencode_session(&connection, &fixture, "usage");
    connection
        .execute(
            "INSERT INTO message VALUES ('reply', 'usage', 1791619301390, ?1)",
            [serde_json::json!({"role":"assistant","tokens":{
                "input":10,"output":5,"reasoning":3,"cache":{"read":80,"write":10}
            }})
            .to_string()],
        )
        .unwrap();
    for index in 1..=150 {
        opencode_part(
            &connection,
            "usage",
            "reply",
            &index.to_string(),
            serde_json::json!({"type":"text","text":"part"}),
        );
    }
    for _ in 0..2 {
        let batch = fixture.scan();
        assert!(batch.warnings.is_empty());
        let usage = batch.sessions[0][0].usage;
        assert_eq!(usage.input_tokens, 100);
        assert_eq!(usage.output_tokens, 8);
        assert_eq!(usage.total_tokens, 108);
        assert_eq!(usage.history.unwrap().output, Some(8));
        assert_eq!(usage.history.unwrap().cached, Some(80));
        assert_eq!(usage.context_tokens, Some(108));
    }
}

#[test]
fn opencode_history_joins_cli_imports_without_duplicates_or_source_writes() {
    let fixture = Fixture::new();
    std::fs::create_dir_all(&fixture.workspace).unwrap();
    std::fs::write(
        fixture.file(Provider::Claude, "claude"),
        fixture.claude("claude", "Claude question"),
    )
    .unwrap();
    std::fs::write(fixture.file(Provider::Codex, "codex"), fixture.codex_meta() +
        &format!("{}\n", serde_json::json!({"type":"response_item", "payload":{"type":"message", "role":"user", "content":[{"type":"input_text", "text":"Codex question"}]}}))).unwrap();
    let connection = fixture.opencode();
    // Native ids must remain independent across providers.
    let id = "native-codex";
    opencode_session(&connection, &fixture, id);
    let workspace_text = fixture.workspace.to_string_lossy();
    let cwd = workspace_text
        .strip_prefix(r"\\?\")
        .unwrap_or(&workspace_text)
        .replace('\\', "/");
    connection
        .execute("UPDATE session SET directory=?1", [cwd])
        .unwrap();
    connection.execute("INSERT INTO message VALUES ('answer', ?1, 1791619301400, '{\"role\":\"assistant\",\"providerID\":\"local\",\"modelID\":\"test-model\"}')", [id]).unwrap();
    for (part_id, data) in [
        (
            "1",
            serde_json::json!({"type":"reasoning", "text":"先检查目录"}),
        ),
        (
            "2",
            serde_json::json!({"type":"tool", "tool":"read", "state":{"status":"completed", "input":{"filePath":"README.md"}, "output":"file contents"}}),
        ),
        ("3", serde_json::json!({"type":"text", "text":"检查完成"})),
        ("4", serde_json::json!({"type":"step-finish"})),
    ] {
        opencode_part(&connection, id, "answer", part_id, data);
    }
    for (part_id, data) in [
        (
            "file",
            serde_json::json!({"type":"file", "filename":"example.png", "url":"data:image/png;base64,secret"}),
        ),
        (
            "hidden",
            serde_json::json!({"type":"text", "text":"hidden", "ignored":true}),
        ),
        (
            "synthetic",
            serde_json::json!({"type":"text", "text":"injected", "synthetic":true}),
        ),
    ] {
        opencode_part(&connection, id, &format!("{id}-user"), part_id, data);
    }
    for excluded in ["child", "archived", "foreign"] {
        opencode_session(&connection, &fixture, excluded);
    }
    connection
        .execute_batch(
            "UPDATE session SET parent_id='native-codex' WHERE id='child';
        UPDATE session SET time_archived=1 WHERE id='archived';
        UPDATE session SET directory='unrelated-workspace' WHERE id='foreign';
        PRAGMA wal_checkpoint(TRUNCATE);",
        )
        .unwrap();
    let original = std::fs::read(fixture.opencode_path()).unwrap();
    let cold = fixture.scan();
    assert!(cold.warnings.is_empty(), "{:?}", cold.warnings);
    assert!(cold.opencode_bytes > 0);
    assert_eq!(
        cold.bytes_read,
        cold.claude_parse_bytes
            + cold.codex_parse_bytes
            + cold.codex_probe_bytes
            + cold.opencode_bytes
    );
    assert_eq!(
        cold.sessions[0].len(),
        3,
        "total={}, completed={}, sessions={:?}",
        cold.total,
        cold.completed,
        cold.sessions[0]
            .iter()
            .map(|s| (s.provider, &s.native_id))
            .collect::<Vec<_>>()
    );
    assert_eq!(cold.completed, cold.total);
    let imported = cold.sessions[0]
        .iter()
        .find(|s| s.provider == Provider::OpenCode)
        .unwrap();
    assert_eq!(imported.native_id, id);
    assert_eq!(imported.title, "历史会话");
    assert_eq!(imported.created_at, 1_791_619_301);
    assert_eq!(imported.model.as_deref(), Some("local/test-model"));
    assert_eq!(
        imported
            .messages
            .iter()
            .map(|m| m.kind.clone())
            .collect::<Vec<_>>(),
        vec![
            ItemKind::User,
            ItemKind::User,
            ItemKind::Reasoning,
            ItemKind::Tool,
            ItemKind::Assistant
        ]
    );
    assert_eq!(imported.messages[1].text, "@example.png");
    assert_eq!(imported.messages[3].detail, "file contents");
    assert_eq!(
        imported.messages[3].status,
        crate::message_status::ToolStatus::Completed
    );
    assert!(
        !serde_json::to_string(&imported.messages)
            .unwrap()
            .contains("secret")
    );
    let mut workspace = crate::domain::Workspace {
        path: fixture.workspace.clone(),
        sessions: vec![],
    };
    let mut next_id = 1;
    assert_eq!(
        merge_imported(
            &mut workspace,
            &mut next_id,
            cold.sessions.into_iter().next().unwrap()
        ),
        3
    );
    let warm = fixture.scan();
    assert!(warm.warnings.is_empty());
    assert_eq!(
        merge_imported(
            &mut workspace,
            &mut next_id,
            warm.sessions.into_iter().next().unwrap()
        ),
        0
    );
    assert_eq!(workspace.sessions.len(), 3);
    assert_eq!(std::fs::read(fixture.opencode_path()).unwrap(), original);
}

#[test]
fn opencode_batches_continue_past_a_corrupt_session_and_an_unavailable_database() {
    let fixture = Fixture::new();
    let connection = fixture.opencode();
    for number in 0..BATCH_FILES + 4 {
        opencode_session(&connection, &fixture, &format!("session-{number:02}"));
    }
    opencode_session(&connection, &fixture, "broken");
    connection
        .execute("UPDATE part SET data='{' WHERE session_id='broken'", [])
        .unwrap();
    let mut scanner = fixture.scanner();
    let cancel = AtomicBool::new(false);
    let mut imported = Vec::new();
    let mut warnings = Vec::new();
    let mut completed = 0;
    loop {
        let batch = scanner.next(&cancel);
        assert!(batch.completed - completed <= BATCH_FILES);
        completed = batch.completed;
        imported.extend(batch.sessions.into_iter().next().unwrap());
        warnings.extend(batch.warnings);
        if batch.done {
            break;
        }
    }
    assert_eq!(imported.len(), BATCH_FILES + 4);
    assert_eq!(completed, BATCH_FILES + 5);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("broken"));
    drop(scanner);
    connection.execute_batch("DROP TABLE session").unwrap();
    std::fs::write(
        fixture.file(Provider::Claude, "fallback"),
        fixture.claude("fallback", "still imported"),
    )
    .unwrap();
    let batch = fixture.scan();
    assert_eq!(batch.sessions[0].len(), 1);
    assert_eq!(batch.sessions[0][0].provider, Provider::Claude);
    assert_eq!(batch.warnings.len(), 1);
    assert!(batch.warnings[0].contains("opencode.db"));
}

#[test]
fn opencode_large_session_keeps_a_snapshot_across_batches_and_cancels_without_partial_import() {
    let fixture = Fixture::new();
    let connection = fixture.opencode();
    opencode_session(&connection, &fixture, "large");
    for n in 1..180 {
        opencode_part(
            &connection,
            "large",
            "large-user",
            &format!("{n:03}"),
            serde_json::json!({"type":"text", "text":format!("message {n}")}),
        );
    }
    let cancel = AtomicBool::new(false);
    let mut scanner = fixture.scanner();
    let first = scanner.next(&cancel);
    assert!(!first.done);
    assert!(first.sessions[0].is_empty());
    assert_eq!(first.completed, 0);
    opencode_part(
        &connection,
        "large",
        "large-user",
        "999",
        serde_json::json!({"type":"text", "text":"appended while importing"}),
    );
    let imported = loop {
        let batch = scanner.next(&cancel);
        if batch.done {
            break batch;
        }
        assert!(batch.sessions[0].is_empty());
    };
    assert_eq!(imported.sessions[0][0].messages.len(), 180);
    drop(scanner);
    let mut scanner = fixture.scanner();
    assert!(!scanner.next(&cancel).done);
    cancel.store(true, Ordering::Release);
    let cancelled = scanner.next(&cancel);
    assert!(cancelled.done);
    assert!(cancelled.sessions[0].is_empty());
    assert_eq!(cancelled.completed, 0);
    drop(scanner);
    let fresh = fixture.scan();
    assert_eq!(fresh.sessions[0][0].messages.len(), 181);
    assert_eq!(
        fresh.sessions[0][0].messages.last().unwrap().text,
        "appended while importing"
    );
}

#[test]
fn codex_subagents_stay_excluded_across_cache_rebuilds_and_appends() {
    let fixture = Fixture::new();
    let prompt = format!(
        "{}\n",
        serde_json::json!({"type":"response_item", "payload":{"type":"message", "role":"user", "content":[{"type":"input_text", "text":"question"}]}})
    );
    let parent_agent = format!(
        "{}\n",
        serde_json::json!({
            "type":"event_msg",
            "payload":{
                "type":"item_completed",
                "turn_id":"parent-turn",
                "item":{
                    "type":"CollabAgentToolCall",
                    "id":"spawn-1",
                    "tool":"spawn_agent",
                    "prompt":"Review this change",
                    "receiver_thread_ids":["child"],
                    "receiver_agents":[{"thread_id":"child","agent_nickname":"Reviewer"}]
                }
            }
        })
    );
    std::fs::write(
        fixture.file(Provider::Codex, "main"),
        fixture.codex_meta() + &parent_agent + &prompt,
    )
    .unwrap();
    let child = fixture.file(Provider::Codex, "child");
    let text = format!(
        "{}\n{}\n{}\n{prompt}",
        serde_json::json!({"type":"session_meta", "payload":{"id":"child", "cwd":fixture.workspace, "thread_source":"subagent", "parent_thread_id":"native-codex"}}),
        serde_json::json!({"type":"event_msg", "timestamp":"2026-11-04T00:00:01Z", "payload":{"type":"task_started", "turn_id":"child-turn", "turn_attribution":{"parent_turn_id":"parent-turn"}}}),
        serde_json::json!({"type":"event_msg", "timestamp":"2026-11-04T00:00:05Z", "payload":{"type":"task_complete", "turn_id":"child-turn"}})
    );
    std::fs::write(&child, &text).unwrap();
    let mut workspace = crate::domain::Workspace {
        path: fixture.workspace.clone(),
        sessions: vec![],
    };
    let mut next_id = 1;
    for batch in [fixture.scan(), fixture.scan()] {
        assert!(batch.warnings.is_empty(), "{:?}", batch.warnings);
        assert_eq!(batch.sessions[0].len(), 2);
        assert!(
            batch.sessions[0]
                .iter()
                .any(|s| s.native_id == "child" && s.is_subagent)
        );
        merge_imported(
            &mut workspace,
            &mut next_id,
            batch.sessions.into_iter().next().unwrap(),
        );
        assert_eq!(workspace.sessions.len(), 1);
        assert_eq!(
            workspace.sessions[0].native_id.as_deref(),
            Some("native-codex")
        );
        assert_eq!(workspace.sessions[0].subagents.len(), 1);
        assert_eq!(
            workspace.sessions[0].subagents[0].status,
            crate::subagents::Status::Completed
        );
    }
    let mut index = Index::open(&fixture.index).unwrap();
    let mut metadata = index.metadata(&child).unwrap();
    // Reproduce an index written before source classification was introduced.
    metadata.version = 4;
    index
        .save(
            &child,
            &metadata,
            &Parser::Codex(Box::new(CodexState {
                native_id: Some("child".into()),
                cwd: fixture.workspace.to_string_lossy().into_owned(),
                ..Default::default()
            })),
        )
        .unwrap();
    drop(index);
    let rebuilt = fixture.scan();
    assert!(rebuilt.bytes_read >= text.len() as u64);
    assert!(
        rebuilt.sessions[0]
            .iter()
            .any(|s| s.native_id == "child" && s.is_subagent)
    );
    assert_eq!(std::fs::read_to_string(&child).unwrap(), text);
    append(&child, &prompt);
    let appended = fixture.scan();
    assert_eq!(appended.bytes_read, prompt.len() as u64);
    assert!(
        appended.sessions[0]
            .iter()
            .any(|s| s.native_id == "child" && s.is_subagent && s.messages.is_empty())
    );
    assert_eq!(next_id, 2);
}

#[test]
fn reclassifying_an_existing_subagent_preserves_metadata_and_cold_body_without_io() {
    let fixture = Fixture::new();
    let previous: crate::domain::SessionRecord = serde_json::from_value(serde_json::json!({
        "id":7, "provider":"Codex", "created_at":42, "exit_code":null,
        "native_id":"child", "title":"Manual title", "pinned":true, "archived":true,
        "messages":[{"key":"local-reply", "kind":"Assistant", "text":"Locally preserved reply", "elapsed_ms":1234}]
    })).unwrap();
    let incoming = ImportedSession {
        branch_points: Vec::new(),
        usage: Default::default(),
        task_list: None,
        is_subagent: true,
        provider: Provider::Codex,
        native_id: "child".into(),
        created_at: 0,
        title: String::new(),
        model: None,
        subagents: Vec::new(),
        messages: vec![],
    };
    let directory = fixture.root.join("must-not-be-created");
    for loaded in [true, false] {
        let mut previous = previous.clone();
        previous.transcript.loaded = loaded;
        let workspace = crate::domain::Workspace {
            path: fixture.workspace.clone(),
            sessions: vec![previous.clone()],
        };
        let (mut records, warnings) =
            prepare_imported(&workspace, vec![incoming.clone()], &directory);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(records.len(), 1);
        let record = records.pop().unwrap();
        assert!(record.is_subagent);
        assert_eq!(record.id, previous.id);
        assert_eq!(record.title, previous.title);
        assert!(record.pinned && record.archived);
        assert_eq!(record.created_at, previous.created_at);
        assert_eq!(record.transcript.loaded, loaded);
        assert_eq!(
            serde_json::to_value(record.messages).unwrap(),
            serde_json::to_value(&previous.messages).unwrap()
        );
        assert!(!directory.exists());
    }
    let workspace = crate::domain::Workspace {
        path: fixture.workspace.clone(),
        sessions: vec![],
    };
    let (records, warnings) = prepare_imported(&workspace, vec![incoming], &directory);
    assert!(records.is_empty() && warnings.is_empty());
    assert!(!directory.exists());
}

#[test]
fn persistent_cache_and_append_match_a_fresh_claude_parse() {
    let _locale = crate::test_support::chinese();
    let fixture = Fixture::new();
    let path = fixture.file(Provider::Claude, "native");
    let first = fixture.claude("native", "first");
    std::fs::write(&path, &first).unwrap();
    let cold = fixture.scan();
    assert!(cold.warnings.is_empty(), "{:?}", cold.warnings);
    assert_eq!(cold.bytes_read, first.len() as u64);
    assert_eq!(cold.claude_parse_bytes, first.len() as u64);
    assert_eq!(cold.codex_parse_bytes, 0);
    let warm = fixture.scan();
    assert_eq!(warm.bytes_read, 0);
    assert_eq!(warm.verified_bytes, 0);
    assert_eq!(warm.cache_hits, 1);
    assert_eq!(warm.claude_cache_hits, 1);
    assert_eq!(warm.codex_cache_hits, 0);
    assert_eq!(messages(&cold), messages(&warm));
    let suffix = fixture.claude("native", "second");
    append(&path, &suffix);
    let incremental = fixture.scan();
    assert_eq!(incremental.bytes_read, suffix.len() as u64);
    assert_eq!(incremental.verified_bytes, first.len() as u64);
    assert_eq!(incremental.claude_verified_bytes, first.len() as u64);
    assert_eq!(incremental.codex_verified_bytes, 0);
    let expected = parse_claude_lines((first + &suffix).lines().map(str::to_owned))
        .unwrap()
        .1;
    assert_eq!(
        messages(&incremental),
        serde_json::to_value(expected.messages).unwrap()
    );
}

#[test]
fn codex_incremental_state_preserves_fallback_dedup_and_turn_timing() {
    let _locale = crate::test_support::chinese();
    let fixture = Fixture::new();
    let path = fixture.file(Provider::Codex, "native");
    let first = fixture.codex_meta() + &[
        serde_json::json!({"type":"turn_context","payload":{"model":"model-a"}}),
        serde_json::json!({"type":"event_msg","timestamp":"2026-11-04T00:00:00Z","payload":{"type":"task_started","turn_id":"turn"}}),
        serde_json::json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"question"}]}}),
        serde_json::json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"answer"}]}}),
    ].iter().map(|value| format!("{value}\n")).collect::<String>();
    std::fs::write(&path, &first).unwrap();
    let initial = fixture.scan();
    assert_eq!(initial.sessions[0][0].messages.len(), 2);
    assert!(initial.sessions[0][0].branch_points.is_empty());
    assert_eq!(initial.codex_parse_bytes, first.len() as u64);
    assert_eq!(initial.codex_probe_bytes, first.len() as u64);
    assert_eq!(initial.claude_parse_bytes, 0);
    let warm = fixture.scan();
    assert_eq!(warm.codex_cache_hits, 1);
    assert_eq!(warm.bytes_read, 0);
    let suffix = [
        serde_json::json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"AgentMessage","id":"answer","text":"answer"}}}),
        serde_json::json!({"type":"event_msg","timestamp":"2026-11-04T00:00:02Z","payload":{"type":"task_complete","turn_id":"turn"}}),
    ].iter().map(|value| format!("{value}\n")).collect::<String>();
    append(&path, &suffix);
    let batch = fixture.scan();
    assert_eq!(batch.bytes_read, suffix.len() as u64);
    let expected = parse_codex_lines((first + &suffix).lines().map(str::to_owned), None)
        .unwrap()
        .1;
    assert_eq!(
        messages(&batch),
        serde_json::to_value(expected.messages).unwrap()
    );
    assert_eq!(batch.sessions[0][0].messages.len(), 2);
    assert_eq!(batch.sessions[0][0].messages[1].elapsed_ms, Some(2000));
    assert_eq!(batch.sessions[0][0].branch_points, expected.branch_points);
    assert_eq!(expected.branch_points.len(), 1);
    assert_eq!(expected.branch_points[0].through, 2);
    assert_eq!(expected.branch_points[0].request.last_turn_id, "turn");
    assert_eq!(
        fixture.scan().sessions[0][0].branch_points,
        expected.branch_points
    );
}

#[test]
fn parser_upgrade_restores_branch_points_even_when_old_history_stamps_match() {
    let fixture = Fixture::new();
    let path = fixture.file(Provider::Codex, "branches");
    let text = fixture.codex_meta() + &[
        serde_json::json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"first"}}),
        serde_json::json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"question"}]}}),
        serde_json::json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"answer"}]}}),
        serde_json::json!({"type":"event_msg","payload":{"type":"task_complete","turn_id":"first"}}),
    ].iter().map(|value| format!("{value}\n")).collect::<String>();
    std::fs::write(&path, &text).unwrap();
    let first = fixture.scan();
    let connection = rusqlite::Connection::open(&fixture.index).unwrap();
    connection
        .execute(
            "UPDATE history_files SET metadata = json_set(metadata, '$.version', 10)",
            [],
        )
        .unwrap();
    let cancel = AtomicBool::new(false);
    let mut scanner = Scanner::open(
        Some(&fixture.root),
        vec![fixture.workspace.clone()],
        first.file_stamps,
        &fixture.index,
        None,
        &cancel,
    );
    let mut imported = Vec::new();
    loop {
        let batch = scanner.next(&cancel);
        assert!(batch.warnings.is_empty(), "{:?}", batch.warnings);
        imported.extend(batch.sessions.into_iter().flatten());
        if batch.done {
            break;
        }
    }
    assert_eq!(imported.len(), 1);
    assert_eq!(imported[0].branch_points.len(), 1);
    assert_eq!(imported[0].branch_points[0].request.last_turn_id, "first");
}

#[test]
fn incomplete_tail_is_replayed_without_duplicates_after_append() {
    let _locale = crate::test_support::chinese();
    let fixture = Fixture::new();
    let path = fixture.file(Provider::Claude, "tail");
    let first = fixture.claude("tail", "first");
    let suffix = fixture.claude("tail", "中文 continuation");
    let split = suffix.find("中文").unwrap() + 1;
    let mut initial = first.as_bytes().to_vec();
    initial.extend_from_slice(&suffix.as_bytes()[..split]);
    std::fs::write(&path, initial).unwrap();
    let batch = fixture.scan();
    assert!(batch.warnings.is_empty());
    assert_eq!(batch.sessions[0][0].messages.len(), 1);
    File::options()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(&suffix.as_bytes()[split..])
        .unwrap();
    let batch = fixture.scan();
    assert_eq!(batch.bytes_read, suffix.len() as u64);
    assert_eq!(batch.sessions[0][0].messages.len(), 2);
    assert_eq!(batch.sessions[0][0].messages[1].text, "中文 continuation");
}

#[test]
fn truncation_growing_rewrite_version_change_and_corrupt_state_rebuild() {
    let _locale = crate::test_support::chinese();
    let fixture = Fixture::new();
    let path = fixture.file(Provider::Claude, "rewrite");
    std::fs::write(&path, fixture.claude("rewrite", "original long text")).unwrap();
    fixture.scan();
    std::fs::write(&path, fixture.claude("rewrite", "short")).unwrap();
    let shortened = fixture.scan();
    assert_eq!(shortened.sessions[0][0].messages[0].text, "short");
    let longer = fixture.claude(
        "rewrite",
        "a completely different and much longer replacement",
    );
    std::fs::write(&path, &longer).unwrap();
    let rewritten = fixture.scan();
    assert_eq!(rewritten.bytes_read, longer.len() as u64);
    assert_eq!(rewritten.sessions[0][0].messages.len(), 1);
    let connection = rusqlite::Connection::open(&fixture.index).unwrap();
    connection
        .execute("UPDATE history_files SET state=x'ff'", [])
        .unwrap();
    assert_eq!(fixture.scan().bytes_read, longer.len() as u64);
    let mut metadata = Index::open(&fixture.index)
        .unwrap()
        .metadata(&path)
        .unwrap();
    metadata.version += 1;
    connection
        .execute(
            "UPDATE history_files SET metadata=?1",
            [serde_json::to_string(&metadata).unwrap()],
        )
        .unwrap();
    assert_eq!(fixture.scan().bytes_read, longer.len() as u64);
}

#[test]
fn workspace_index_filters_foreign_sessions_but_allows_later_workspace_import() {
    let _locale = crate::test_support::chinese();
    let fixture = Fixture::new();
    let path = fixture.file(Provider::Codex, "foreign");
    let text = fixture.codex_meta()
        + &format!(
            "{}\n",
            serde_json::json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"hello"}]}})
        );
    std::fs::write(path, text).unwrap();
    let cancel = AtomicBool::new(false);
    let mut other = Scanner::open(
        Some(&fixture.root),
        vec![fixture.root.join("other")],
        Vec::new(),
        &fixture.index,
        None,
        &cancel,
    );
    assert!(other.next(&cancel).sessions[0].is_empty());
    drop(other);
    let mut other = Scanner::open(
        Some(&fixture.root),
        vec![fixture.root.join("other")],
        Vec::new(),
        &fixture.index,
        None,
        &cancel,
    );
    assert_eq!(other.next(&cancel).total, 0);
    drop(other);
    assert_eq!(fixture.scan().sessions[0][0].messages[0].text, "hello");
}

#[test]
fn batches_resume_until_every_file_is_imported_and_cancellation_is_safe() {
    let _locale = crate::test_support::chinese();
    let fixture = Fixture::new();
    for number in 0..(BATCH_FILES + 4) {
        let name = format!("session-{number}");
        std::fs::write(
            fixture.file(Provider::Claude, &name),
            fixture.claude(&name, "hello"),
        )
        .unwrap();
    }
    let mut scanner = fixture.scanner();
    let cancel = AtomicBool::new(false);
    let first = scanner.next(&cancel);
    assert!(!first.done);
    assert!(first.completed <= BATCH_FILES);
    let mut count = first.sessions[0].len();
    loop {
        let batch = scanner.next(&cancel);
        count += batch.sessions[0].len();
        assert!(batch.warnings.is_empty());
        if batch.done {
            assert_eq!(batch.completed, batch.total);
            break;
        }
    }
    assert_eq!(count, BATCH_FILES + 4);
    cancel.store(true, Ordering::Release);
    let batch = scanner.next(&cancel);
    assert!(batch.sessions[0].is_empty());
    assert_eq!(fixture.scan().cache_hits, BATCH_FILES + 4);
}

#[test]
fn large_files_stream_while_oversized_lines_preserve_previous_checkpoint() {
    let _locale = crate::test_support::chinese();
    let fixture = Fixture::new();
    let path = fixture.file(Provider::Claude, "large");
    let mut file = std::io::BufWriter::new(File::create(&path).unwrap());
    file.write_all(fixture.claude("large", "hello").as_bytes())
        .unwrap();
    let padding = format!("{{\"padding\":\"{}\"}}\n", "x".repeat(4096));
    for _ in 0..8300 {
        file.write_all(padding.as_bytes()).unwrap();
    }
    file.flush().unwrap();
    drop(file);
    let batch = fixture.scan();
    assert!(batch.bytes_read > 32 * 1024 * 1024);
    assert!(batch.warnings.is_empty(), "{:?}", batch.warnings);
    assert_eq!(batch.sessions[0][0].messages[0].text, "hello");
    let before = Index::open(&fixture.index)
        .unwrap()
        .metadata(&path)
        .unwrap()
        .offset;
    append(&path, &"x".repeat(MAX_LINE + 1));
    let batch = fixture.scan();
    assert!(batch.sessions[0].is_empty());
    assert!(
        batch
            .warnings
            .iter()
            .any(|warning| warning.contains("单行"))
    );
    assert_eq!(
        Index::open(&fixture.index)
            .unwrap()
            .metadata(&path)
            .unwrap()
            .offset,
        before
    );
}

#[test]
fn unavailable_index_falls_back_to_streaming() {
    let _locale = crate::test_support::chinese();
    let fixture = Fixture::new();
    std::fs::write(
        fixture.file(Provider::Claude, "fallback"),
        fixture.claude("fallback", "hello"),
    )
    .unwrap();
    std::fs::create_dir(&fixture.index).unwrap();
    let batch = fixture.scan();
    assert_eq!(batch.sessions[0][0].messages[0].text, "hello");
    assert!(
        batch
            .warnings
            .iter()
            .any(|warning| warning.contains("索引不可用"))
    );
}

#[test]
fn a_middle_rewrite_followed_by_append_invalidates_the_old_parser() {
    let _locale = crate::test_support::chinese();
    let fixture = Fixture::new();
    let path = fixture.file(Provider::Claude, "middle");
    let padding = format!("{{\"padding\":\"{}\"}}\n", "x".repeat(70 * 1024));
    let original = padding.clone() + &fixture.claude("middle", "original") + &padding;
    std::fs::write(&path, &original).unwrap();
    fixture.scan();
    let replacement =
        original.replace("original", "modified") + &fixture.claude("middle", "appended");
    std::fs::write(&path, &replacement).unwrap();
    let batch = fixture.scan();
    assert_eq!(batch.verified_bytes, original.len() as u64);
    assert_eq!(batch.bytes_read, replacement.len() as u64);
    assert_eq!(batch.sessions[0][0].messages[0].text, "modified");
    assert_eq!(batch.sessions[0][0].messages[1].text, "appended");
}

#[test]
fn valid_json_without_a_final_newline_is_imported_and_rebuilt_on_append() {
    let _locale = crate::test_support::chinese();
    let fixture = Fixture::new();
    let path = fixture.file(Provider::Claude, "unterminated");
    let initial = fixture
        .claude("unterminated", "first")
        .trim_end()
        .to_owned();
    std::fs::write(&path, &initial).unwrap();
    let cold = fixture.scan();
    assert_eq!(cold.sessions[0][0].messages.len(), 1);
    assert!(
        !Index::open(&fixture.index)
            .unwrap()
            .metadata(&path)
            .unwrap()
            .terminated
    );
    assert_eq!(messages(&cold), messages(&fixture.scan()));
    let suffix = "\n".to_owned() + &fixture.claude("unterminated", "second");
    append(&path, &suffix);
    let batch = fixture.scan();
    assert_eq!(batch.bytes_read, (initial.len() + suffix.len()) as u64);
    assert_eq!(batch.verified_bytes, 0);
    assert_eq!(batch.sessions[0][0].messages.len(), 2);
}

#[test]
fn cache_state_must_match_the_metadata_from_discovery() {
    let _locale = crate::test_support::chinese();
    let fixture = Fixture::new();
    let path = fixture.file(Provider::Claude, "concurrent");
    std::fs::write(&path, fixture.claude("concurrent", "first")).unwrap();
    fixture.scan();
    let stale = Index::open(&fixture.index)
        .unwrap()
        .metadata(&path)
        .unwrap();
    let mut scanner = fixture.scanner();
    append(&path, &fixture.claude("concurrent", "second"));
    let fresh = fixture.scan();
    assert!(
        Index::open(&fixture.index)
            .unwrap()
            .state(&path, &stale)
            .is_none()
    );
    let batch = scanner.next(&AtomicBool::new(false));
    assert_eq!(messages(&batch), messages(&fresh));
    assert_eq!(batch.sessions[0][0].messages.len(), 2);
}

#[test]
fn a_single_large_file_resumes_verification_and_parsing_between_batches() {
    let _locale = crate::test_support::chinese();
    let fixture = Fixture::new();
    let path = fixture.file(Provider::Claude, "resumable");
    let mut file = std::io::BufWriter::new(File::create(&path).unwrap());
    file.write_all(fixture.claude("resumable", "first").as_bytes())
        .unwrap();
    let padding = format!("{{\"padding\":\"{}\"}}\n", "x".repeat(4096));
    for _ in 0..8300 {
        file.write_all(padding.as_bytes()).unwrap();
    }
    file.flush().unwrap();
    drop(file);
    let cancel = AtomicBool::new(false);
    let mut scanner = fixture.scanner();
    let first = scanner.next(&cancel);
    assert!(!first.done);
    assert_eq!(first.completed, 0);
    assert!(first.bytes_read <= BATCH_BYTES + padding.len() as u64);
    assert!(first.sessions[0].is_empty());
    assert!(
        Index::open(&fixture.index)
            .unwrap()
            .metadata(&path)
            .is_none()
    );
    loop {
        let batch = scanner.next(&cancel);
        if batch.done {
            assert_eq!(batch.sessions[0][0].messages.len(), 1);
            break;
        }
        assert!(batch.sessions[0].is_empty());
    }
    let previous_size = std::fs::metadata(&path).unwrap().len();
    let suffix = fixture.claude("resumable", "second");
    append(&path, &suffix);
    let mut scanner = fixture.scanner();
    let first = scanner.next(&cancel);
    assert!(!first.done);
    assert_eq!(first.bytes_read, 0);
    assert!(first.verified_bytes > 0 && first.verified_bytes <= BATCH_BYTES);
    let mut verified = first.verified_bytes;
    let mut parsed = 0;
    loop {
        let batch = scanner.next(&cancel);
        verified += batch.verified_bytes;
        parsed += batch.bytes_read;
        if batch.done {
            assert_eq!(batch.sessions[0][0].messages.len(), 2);
            break;
        }
    }
    assert_eq!(verified, previous_size);
    assert_eq!(parsed, suffix.len() as u64);
}

#[test]
fn a_file_changed_between_batches_is_retried_without_publishing_partial_messages() {
    let _locale = crate::test_support::chinese();
    let fixture = Fixture::new();
    let path = fixture.file(Provider::Claude, "changing");
    let padding = format!("{{\"padding\":\"{}\"}}\n", "x".repeat(4096));
    let initial = fixture.claude("changing", "old") + &padding.repeat(4300);
    std::fs::write(&path, initial).unwrap();
    let mut scanner = fixture.scanner();
    let cancel = AtomicBool::new(false);
    assert!(!scanner.next(&cancel).done);
    std::fs::write(&path, fixture.claude("changing", "new")).unwrap();
    let retry = scanner.next(&cancel);
    assert!(!retry.done);
    assert!(retry.sessions[0].is_empty());
    let result = scanner.next(&cancel);
    assert!(result.done);
    assert!(result.warnings.is_empty());
    assert_eq!(result.sessions[0][0].messages[0].text, "new");
}

#[test]
fn skips_unchanged_files_on_second_scan() {
    let _locale = crate::test_support::chinese();
    let fixture = Fixture::new();
    let path = fixture.file(Provider::Claude, "conversation");
    let content = fixture.claude("native-id", "first message");
    std::fs::write(&path, &content).unwrap();

    let first = fixture.scan();
    assert_eq!(first.sessions[0].len(), 1);
    assert_eq!(first.skipped, 0);
    assert!(first.bytes_read > 0);
    assert!(!first.file_stamps[0].is_empty());
    let stamp = first.file_stamps[0].get(&path).cloned().unwrap();

    let mut second_scanner = Scanner::open(
        Some(&fixture.root),
        vec![fixture.workspace.clone()],
        vec![first.file_stamps.into_iter().next().unwrap()],
        &fixture.index,
        Some(&fixture.opencode_path()),
        &AtomicBool::new(false),
    );
    let cancel = AtomicBool::new(false);
    let mut second = second_scanner.next(&cancel);
    while !second.done {
        let next = second_scanner.next(&cancel);
        second.merge_read_metrics(&next);
        second.sessions[0].extend(next.sessions.into_iter().next().unwrap());
        second.warnings.extend(next.warnings);
        second.completed = next.completed;
        second.done = next.done;
    }

    assert_eq!(
        second.sessions[0].len(),
        0,
        "skipped file should not emit sessions"
    );
    assert_eq!(second.skipped, 1);
    assert_eq!(second.bytes_read, 0);
    assert_eq!(second.verified_bytes, 0);
    assert!(
        second.file_stamps[0].is_empty(),
        "skipped files don't write new stamps"
    );

    // Change the file: third scan should reparse.
    std::fs::write(
        &path,
        format!(
            "{}{}",
            content,
            fixture.claude("native-id", "second message")
        ),
    )
    .unwrap();
    let mut third_scanner = Scanner::open(
        Some(&fixture.root),
        vec![fixture.workspace.clone()],
        vec![[(path.clone(), stamp)].into_iter().collect()],
        &fixture.index,
        Some(&fixture.opencode_path()),
        &AtomicBool::new(false),
    );
    let mut third = third_scanner.next(&cancel);
    while !third.done {
        let batch = third_scanner.next(&cancel);
        third.merge_read_metrics(&batch);
        third.sessions[0].extend(batch.sessions.into_iter().next().unwrap());
        third.warnings.extend(batch.warnings);
        third.completed = batch.completed;
        third.done = batch.done;
    }

    assert_eq!(third.sessions[0].len(), 1, "changed file should reparse");
    assert_eq!(third.skipped, 0);
    assert!(third.bytes_read > 0);
    assert!(!third.file_stamps[0].is_empty());
}
