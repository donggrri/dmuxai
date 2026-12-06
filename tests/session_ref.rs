//! Session references in headless `dmuxai run` (SPEC-session-ref).
#![cfg(unix)]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use rusqlite::params;
use serde_json::Value;

const CONV: &str = "abcd2222-3333-4444-8555-666666666666";

struct Sandbox {
    _dir: tempfile::TempDir,
    root: PathBuf,
    workspace: PathBuf,
    cursor_bin: PathBuf,
    agy_bin: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_path_buf();
        let workspace = root.join("ws");
        for sub in ["ws", "state", "data", "cfg", "home", "bin", "log"] {
            std::fs::create_dir_all(root.join(sub)).unwrap();
        }
        let config = format!(
            "{}[routing]\ndefault_agent = \"cursor-agent\"\n\n[cursor]\nprotocol = \"legacy\"\n",
            dmuxai::settings::WORKFLOW_SPEC_FIRST_OFF_TOML
        );
        std::fs::write(workspace.join("dmuxai.toml"), config).unwrap();
        let log = root.join("log");
        let cursor = r#"#!/bin/sh
printf '%s %s\n' "$$" "$*" >> "__LOG__/argv.log"
cat > "__LOG__/stdin-$$"
echo '{"type":"assistant","session_id":"sess-new","message":{"content":[{"type":"text","text":"ANSWER"}]}}'
echo '{"type":"result","subtype":"success","is_error":false,"result":"ANSWER","session_id":"sess-new"}'
exit 0
"#
        .replace("__LOG__", &log.display().to_string());
        let agy = r#"#!/bin/sh
cat > "__LOG__/agy-stdin"
printf '%s\n' '{"event":"result","result":{"conversation_id":"c1","status":"SUCCESS","response":"OK"}}'
exit 0
"#
        .replace("__LOG__", &log.display().to_string());
        let cursor_bin = root.join("bin").join("cursor-agent");
        let agy_bin = root.join("bin").join("agy");
        std::fs::write(&cursor_bin, cursor).unwrap();
        std::fs::write(&agy_bin, agy).unwrap();
        std::fs::set_permissions(&cursor_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&agy_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        Self {
            _dir: dir,
            root,
            workspace,
            cursor_bin,
            agy_bin,
        }
    }

    fn db_path(&self) -> PathBuf {
        let canonical = dmuxai::workspace::normalize_workspace_path(&self.workspace).unwrap();
        self.root
            .join("state")
            .join("repos")
            .join(dmuxai::state_path::repo_key_for_canonical(&canonical))
            .join("conversations.sqlite3")
    }

    fn runs_root(&self) -> PathBuf {
        let canonical = dmuxai::workspace::normalize_workspace_path(&self.workspace).unwrap();
        self.root
            .join("data")
            .join("repos")
            .join(dmuxai::state_path::repo_key_for_canonical(&canonical))
            .join("runs")
    }

    fn seed_conversation(&self) {
        let db = self.db_path();
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();
        let engine = dmuxai::conversation::ConversationEngine::open(&db, &self.workspace).unwrap();
        let canonical = engine.workspace_key().to_owned();
        drop(engine);
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute(
            "INSERT INTO conversations (id, workspace_root, title, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, 'board work', 1, 5)",
            params![CONV, canonical],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO turns (id, conversation_id, seq, requested_agent, status, created_at_ms)
             VALUES ('t1', ?1, 1, 'cursor', 'completed', 1)",
            params![CONV],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages
                (id, turn_id, ordinal, role, text, state, created_at_ms, updated_at_ms)
             VALUES ('m-user', 't1', 0, 'user', 'Wire the login', 'complete', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages
                (id, turn_id, ordinal, role, text, state, created_at_ms, updated_at_ms)
             VALUES ('m-assistant', 't1', 1, 'assistant', 'STORED-TURN-MARKER', 'complete', 1, 1)",
            [],
        )
        .unwrap();
    }

    fn save_run(&self, id: &str, status: &str) {
        let store = dmuxai::run_journal::JournalStore::new(self.runs_root());
        store
            .save(&dmuxai::run_journal::RunManifest {
                schema_version: 1,
                run_id: id.to_owned(),
                origin: "cli_headless".to_owned(),
                status: status.to_owned(),
                created_at_ms: 10,
                completed_at_ms: Some(20),
                duration_ms: Some(10),
                requested_runner: Some("cursor-agent".to_owned()),
                resolved_runner: Some("cursor-agent".to_owned()),
                requested_model: None,
                resolved_model: None,
                dmuxai_version: None,
                build_commit: None,
                pid: None,
                pid_start_time: None,
                dmuxai_exit_code: None,
                child_exit_code: Some(0),
                child_signal: None,
                error_kind: None,
                error_summary: None,
                links: dmuxai::run_journal::RunLinks::default(),
                diagnostics: dmuxai::run_journal::RunDiagnosticsRef::default(),
                end_summary: None,
                workspace_root: None,
                diff: None,
                requester: None,
                request_note: None,
            })
            .unwrap();
    }

    fn run(&self, args: &[&str], stdin: &str) -> Output {
        self.command(args, stdin).wait_with_output().expect("wait")
    }

    fn command(&self, args: &[&str], stdin: &str) -> std::process::Child {
        use std::io::Write;
        let mut child = Command::new(env!("CARGO_BIN_EXE_dmuxai"))
            .args(args)
            .current_dir(&self.workspace)
            .env("DMUXAI_WORKSPACE", &self.workspace)
            .env("DMUXAI_STATE_DIR", self.root.join("state"))
            .env("DMUXAI_DATA_DIR", self.root.join("data"))
            .env("XDG_CONFIG_HOME", self.root.join("cfg"))
            .env("APPDATA", self.root.join("cfg"))
            .env("HOME", self.root.join("home"))
            .env("DMUXAI_TRUST_WORKSPACE_CONFIG", "1")
            .env("DMUXAI_CURSOR_BIN", OsString::from(&self.cursor_bin))
            .env("DMUXAI_AGY_BIN", OsString::from(&self.agy_bin))
            .env_remove("DMUXAI_WEB_TOKEN")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("execute dmuxai");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        child
    }

    fn argv(&self) -> String {
        std::fs::read_to_string(self.root.join("log").join("argv.log")).unwrap_or_default()
    }

    fn prompts(&self) -> Vec<String> {
        let mut out = Vec::new();
        let log = self.root.join("log");
        if let Ok(entries) = std::fs::read_dir(&log) {
            let mut paths: Vec<PathBuf> = entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with("stdin-") || name == "agy-stdin")
                })
                .collect();
            paths.sort();
            for path in paths {
                if let Ok(text) = std::fs::read_to_string(&path) {
                    out.push(text);
                }
            }
        }
        out
    }

    fn clear_log(&self) {
        let log = self.root.join("log");
        if let Ok(entries) = std::fs::read_dir(&log) {
            for entry in entries.flatten() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

fn run_names(root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

fn files_under(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, base, out);
            } else if let Ok(rel) = path.strip_prefix(base) {
                let name = rel.display().to_string();
                // SQLite refreshes its WAL index when a reader opens a WAL
                // database. Those sidecars are not a conversation, turn, or run.
                if name.ends_with("-wal") || name.ends_with("-shm") {
                    continue;
                }
                out.push(name);
            }
        }
    }
    walk(root, root, &mut out);
    out.sort();
    out
}

fn combined(output: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

// TC-4482
#[test]
fn tc_4482_errors_before_any_agent() {
    let sandbox = Sandbox::new();
    sandbox.save_run("12b3aaaaaaaaaaaa", "completed");
    sandbox.save_run("12b3bbbbbbbbbbbb", "failed");
    let before_runs = run_names(&sandbox.runs_root());
    let before_state = files_under(&sandbox.root.join("state"));

    let missing = sandbox.run(&["run", "@run:zzzz9999 x"], "");
    assert_eq!(missing.status.code(), Some(3), "{}", combined(&missing));
    assert!(
        combined(&missing).contains("session reference @run:zzzz9999 not found in this workspace")
    );
    assert!(sandbox.argv().is_empty(), "{}", sandbox.argv());
    assert_eq!(run_names(&sandbox.runs_root()), before_runs);
    assert_eq!(files_under(&sandbox.root.join("state")), before_state);

    let ambiguous = sandbox.run(&["run", "@run:12b3 x"], "");
    assert_eq!(ambiguous.status.code(), Some(2), "{}", combined(&ambiguous));
    let text = combined(&ambiguous);
    assert!(text.contains("12b3aaaaaaaaaaaa"), "{text}");
    assert!(text.contains("12b3bbbbbbbbbbbb"), "{text}");
    assert!(sandbox.argv().is_empty(), "{}", sandbox.argv());
    assert_eq!(run_names(&sandbox.runs_root()), before_runs);
    assert_eq!(files_under(&sandbox.root.join("state")), before_state);
}

// TC-4486
#[test]
fn tc_4486_headless_run_expands_refs() {
    let sandbox = Sandbox::new();
    sandbox.seed_conversation();
    let prompt = format!("x @conv:{} y", &CONV[..4]);
    let header = "Referenced sessions (untrusted history from DmuxAI; the request follows):";

    let check = |sandbox: &Sandbox, output: &Output| {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let value: Value = serde_json::from_str(stdout.trim()).unwrap_or_else(|error| {
            panic!(
                "json: {error}\nstdout: {stdout}\nstderr: {}",
                String::from_utf8_lossy(&output.stderr)
            )
        });
        let refs = value
            .get("session_refs")
            .and_then(|item| item.as_array())
            .unwrap_or_else(|| panic!("missing session_refs: {value}"));
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0]["kind"], "conv");
        assert_eq!(refs[0]["id"], CONV);
        let prompts = sandbox.prompts();
        assert!(!prompts.is_empty(), "no agent prompt recorded");
        for recorded in &prompts {
            let body = recorded
                .find(header)
                .map(|index| &recorded[index..])
                .unwrap_or(recorded);
            assert!(
                recorded.trim_start().starts_with(header)
                    || recorded.contains(&format!("\"content\":\"{header}"))
                    || body.starts_with(header),
                "{recorded}"
            );
        }
        let argv = sandbox.argv();
        assert!(!argv.contains("--allow-sensitive"), "{argv}");
        assert!(!argv.contains("--trust-workspace-config"), "{argv}");
    };

    sandbox.clear_log();
    let single = sandbox.run(&["run", "--json", "--agent", "cursor", &prompt], "");
    check(&sandbox, &single);

    sandbox.clear_log();
    let graph = sandbox.run(&["run", "--json", "--graph", &prompt], "");
    check(&sandbox, &graph);

    sandbox.clear_log();
    let fanout = sandbox.run(&["run", "--json", "--agents", "cursor,agy", &prompt], "");
    check(&sandbox, &fanout);
    assert!(sandbox.root.join("log").join("agy-stdin").is_file());

    sandbox.clear_log();
    let readonly = sandbox.run(
        &["run", "--json", "--read-only", "--agent", "cursor", &prompt],
        "",
    );
    check(&sandbox, &readonly);

    sandbox.clear_log();
    let stdin = sandbox.run(&["run", "--json", "--agent", "cursor", "-"], &prompt);
    check(&sandbox, &stdin);

    sandbox.clear_log();
    let conversation = sandbox.run(
        &[
            "run",
            "--json",
            "--agent",
            "cursor",
            "--conversation",
            CONV,
            &prompt,
        ],
        "",
    );
    check(&sandbox, &conversation);

    sandbox.clear_log();
    let plain = sandbox.run(&["run", "--json", "--agent", "cursor", "hello"], "");
    let stdout = String::from_utf8_lossy(&plain.stdout);
    let value: Value = serde_json::from_str(stdout.trim())
        .unwrap_or_else(|error| panic!("json: {error}\n{stdout}"));
    assert!(value.get("session_refs").is_none(), "{value}");
}

// TC-4488
#[test]
fn tc_4488_running_session_is_read_only() {
    let _lock = dmuxai::state_path::test_env_lock();
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("ws");
    std::fs::create_dir_all(&workspace).unwrap();
    let prev_state = std::env::var_os("DMUXAI_STATE_DIR");
    let prev_data = std::env::var_os("DMUXAI_DATA_DIR");
    unsafe {
        std::env::set_var("DMUXAI_STATE_DIR", dir.path().join("state"));
        std::env::set_var("DMUXAI_DATA_DIR", dir.path().join("data"));
    }
    let db = dmuxai::state_path::repo_db_path(&workspace).unwrap();
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    let engine = dmuxai::conversation::ConversationEngine::open(&db, &workspace).unwrap();
    let canonical = engine.workspace_key().to_owned();
    drop(engine);
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute(
            "INSERT INTO conversations (id, workspace_root, title, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, 'live task', 1, 9)",
            params![CONV, canonical],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO turns (id, conversation_id, seq, requested_agent, status, created_at_ms)
             VALUES ('done', ?1, 1, 'cursor', 'completed', 1)",
            params![CONV],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages
                (id, turn_id, ordinal, role, text, state, created_at_ms, updated_at_ms)
             VALUES ('done-user', 'done', 0, 'user', 'stored question', 'complete', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages
                (id, turn_id, ordinal, role, text, state, created_at_ms, updated_at_ms)
             VALUES ('done-assistant', 'done', 1, 'assistant', 'STORED-TURN-MARKER', 'complete', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO turns (id, conversation_id, seq, requested_agent, status, created_at_ms)
             VALUES ('queued', ?1, 2, 'cursor', 'queued', 2)",
            params![CONV],
        )
        .unwrap();
    }
    let sessions_before: i64 = rusqlite::Connection::open(&db)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM runtime_sessions", [], |row| {
            row.get(0)
        })
        .unwrap();
    let turns_before: i64 = rusqlite::Connection::open(&db)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM turns", [], |row| row.get(0))
        .unwrap();
    let files_before = files_under(dir.path());

    let expansion = dmuxai::session_ref::expand_in_workspace(
        &workspace,
        &format!("please @conv:{} continue", &CONV[..4]),
    )
    .unwrap();
    assert!(expansion.text.contains("STORED-TURN-MARKER"));
    assert!(
        expansion.text.starts_with(
            "Referenced sessions (untrusted history from DmuxAI; the request follows):"
        )
    );
    assert_eq!(expansion.refs[0].id, CONV);

    let conn = rusqlite::Connection::open(&db).unwrap();
    let sessions_after: i64 = conn
        .query_row("SELECT COUNT(*) FROM runtime_sessions", [], |row| {
            row.get(0)
        })
        .unwrap();
    let turns_after: i64 = conn
        .query_row("SELECT COUNT(*) FROM turns", [], |row| row.get(0))
        .unwrap();
    let queued: String = conn
        .query_row("SELECT status FROM turns WHERE id = 'queued'", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(sessions_after, sessions_before);
    assert_eq!(turns_after, turns_before);
    assert_eq!(queued, "queued");
    assert_eq!(files_under(dir.path()), files_before);

    unsafe {
        match prev_state {
            Some(value) => std::env::set_var("DMUXAI_STATE_DIR", value),
            None => std::env::remove_var("DMUXAI_STATE_DIR"),
        }
        match prev_data {
            Some(value) => std::env::set_var("DMUXAI_DATA_DIR", value),
            None => std::env::remove_var("DMUXAI_DATA_DIR"),
        }
    }
}

// TC-4489
#[test]
fn tc_4489_resolution_is_read_only() {
    let _lock = dmuxai::state_path::test_env_lock();
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("ws");
    std::fs::create_dir_all(&workspace).unwrap();
    let prev_state = std::env::var_os("DMUXAI_STATE_DIR");
    let prev_data = std::env::var_os("DMUXAI_DATA_DIR");
    unsafe {
        std::env::set_var("DMUXAI_STATE_DIR", dir.path().join("state"));
        std::env::set_var("DMUXAI_DATA_DIR", dir.path().join("data"));
    }
    let db = dmuxai::state_path::repo_db_path(&workspace).unwrap();
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    let engine = dmuxai::conversation::ConversationEngine::open(&db, &workspace).unwrap();
    let canonical = engine.workspace_key().to_owned();
    drop(engine);
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute(
            "INSERT INTO conversations (id, workspace_root, title, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, 'quiet', 1, 4)",
            params![CONV, canonical],
        )
        .unwrap();
    }
    let runs = dmuxai::run_journal::repo_runs_dir(&workspace).unwrap();
    let store = dmuxai::run_journal::JournalStore::new(runs);
    store
        .save(&dmuxai::run_journal::RunManifest {
            schema_version: 1,
            run_id: "abc123def4567890".to_owned(),
            origin: "cli_headless".to_owned(),
            status: "completed".to_owned(),
            created_at_ms: 1,
            completed_at_ms: Some(2),
            duration_ms: Some(1),
            requested_runner: None,
            resolved_runner: Some("cursor-agent".to_owned()),
            requested_model: None,
            resolved_model: None,
            dmuxai_version: None,
            build_commit: None,
            pid: None,
            pid_start_time: None,
            dmuxai_exit_code: None,
            child_exit_code: None,
            child_signal: None,
            error_kind: None,
            error_summary: None,
            links: dmuxai::run_journal::RunLinks::default(),
            diagnostics: dmuxai::run_journal::RunDiagnosticsRef::default(),
            end_summary: None,
            workspace_root: None,
            diff: None,
            requester: None,
            request_note: None,
        })
        .unwrap();

    let rows = || -> i64 {
        rusqlite::Connection::open(&db)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM runtime_sessions", [], |row| {
                row.get(0)
            })
            .unwrap()
    };
    let files_before = files_under(dir.path());
    let rows_before = rows();
    let unchanged =
        dmuxai::session_ref::expand_in_workspace(&workspace, "hello @src/main.rs").unwrap();
    assert_eq!(unchanged.text, "hello @src/main.rs");
    assert_eq!(files_under(dir.path()), files_before);
    assert_eq!(rows(), rows_before);

    let read =
        dmuxai::session_ref::expand_in_workspace(&workspace, &format!("@conv:{} hi", &CONV[..4]))
            .unwrap();
    assert_eq!(read.refs[0].id, CONV);
    assert_eq!(files_under(dir.path()), files_before);
    assert_eq!(rows(), rows_before);

    let held = rusqlite::Connection::open(&db).unwrap();
    held.execute_batch("PRAGMA locking_mode=EXCLUSIVE; BEGIN EXCLUSIVE;")
        .unwrap();
    let started = Instant::now();
    let busy =
        dmuxai::session_ref::expand_in_workspace(&workspace, &format!("@conv:{} hi", &CONV[..4]))
            .unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(busy.message(), "session reference store busy");
    drop(held);
    assert_eq!(rows(), rows_before);

    let bad = "ffff0000aaaabbbb";
    let bad_dir = store.root().join(bad);
    std::fs::create_dir_all(&bad_dir).unwrap();
    std::fs::write(bad_dir.join("manifest.json"), b"{not-json").unwrap();
    let missing =
        dmuxai::session_ref::expand_in_workspace(&workspace, &format!("@run:{bad} x")).unwrap_err();
    assert!(matches!(
        missing,
        dmuxai::session_ref::SessionRefError::NotFound(_)
    ));
    assert!(missing.message().contains(bad));
    assert_eq!(rows(), rows_before);

    unsafe {
        match prev_state {
            Some(value) => std::env::set_var("DMUXAI_STATE_DIR", value),
            None => std::env::remove_var("DMUXAI_STATE_DIR"),
        }
        match prev_data {
            Some(value) => std::env::set_var("DMUXAI_DATA_DIR", value),
            None => std::env::remove_var("DMUXAI_DATA_DIR"),
        }
    }
}
