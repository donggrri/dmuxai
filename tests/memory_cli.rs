//! `dmuxai memory` CLI (SPEC-grokbot-panel FR-4459..FR-4463).
//!
//! Every test uses a temp vault and a temp `XDG_CONFIG_HOME`. Spawned processes
//! drop `DMUXAI_RUN_ID` and `DMUXAI_REQUESTER` unless the case sets them.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

struct Sandbox {
    _dir: tempfile::TempDir,
    root: PathBuf,
    workspace: PathBuf,
    vault: PathBuf,
}

impl Sandbox {
    fn new(trusted: Option<&str>, workspace_toml: Option<&str>) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_path_buf();
        let workspace = root.join("ws");
        let vault = root.join("vault");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&vault).unwrap();
        std::fs::create_dir_all(root.join("cfg").join("dmuxai")).unwrap();
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("state")).unwrap();
        let sandbox = Self {
            _dir: dir,
            root,
            workspace,
            vault,
        };
        sandbox.write_configs(trusted, workspace_toml);
        sandbox
    }

    fn memory_root(&self) -> PathBuf {
        self.vault.join("memory")
    }

    fn write_configs(&self, trusted: Option<&str>, workspace_toml: Option<&str>) {
        let mut user = format!(
            "[memory]\nvault = \"{}\"\ndir = \"memory\"\nproject = \"demo\"\ninject = true\n",
            self.vault.display()
        );
        if let Some(trusted) = trusted {
            user.push_str(trusted);
            if !trusted.ends_with('\n') {
                user.push('\n');
            }
        }
        std::fs::write(
            self.root.join("cfg").join("dmuxai").join("dmuxai.toml"),
            user,
        )
        .unwrap();
        let workspace_file = self.workspace.join("dmuxai.toml");
        if let Some(toml) = workspace_toml {
            std::fs::write(workspace_file, toml).unwrap();
        } else if workspace_file.exists() {
            std::fs::remove_file(workspace_file).unwrap();
        }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_dmuxai"));
        cmd.current_dir(&self.workspace)
            .env("DMUXAI_WORKSPACE", &self.workspace)
            .env("XDG_CONFIG_HOME", self.root.join("cfg"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_DATA_HOME", self.root.join("data"))
            .env("HOME", self.root.join("home"))
            .env("DMUXAI_TRUST_WORKSPACE_CONFIG", "1")
            .env_remove("DMUXAI_CONFIG")
            .env_remove("DMUXAI_STATE_DIR")
            .env_remove("DMUXAI_RUN_ID")
            .env_remove("DMUXAI_REQUESTER")
            .env_remove("DMUXAI_REQUEST_NOTE")
            .env_remove("DMUXAI_WEB_TOKEN");
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().expect("execute dmuxai")
    }

    fn run_env(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let mut cmd = self.command();
        cmd.args(args);
        for (key, value) in env {
            cmd.env(key, value);
        }
        cmd.output().expect("execute dmuxai")
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn code(output: &Output) -> i32 {
    output.status.code().unwrap_or(-1)
}

fn assert_code(output: &Output, expected: i32) {
    assert_eq!(
        code(output),
        expected,
        "stdout:\n{}\nstderr:\n{}",
        text(&output.stdout),
        text(&output.stderr)
    );
}

fn json_stdout(output: &Output) -> Value {
    serde_json::from_str(text(&output.stdout).trim()).unwrap_or_else(|error| {
        panic!(
            "stdout is not JSON ({error}): {}\nstderr: {}",
            text(&output.stdout),
            text(&output.stderr)
        )
    })
}

fn seed_entry(sandbox: &Sandbox, line: &str) {
    let projects = sandbox.memory_root().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    std::fs::write(projects.join("demo.md"), format!("{line}\n")).unwrap();
}

// TC-4459 / FR-4459: read verbs, propose, and the refusal cases.
#[tokio::test]
async fn tc_4459_memory_cli_read_and_propose() {
    let sandbox = Sandbox::new(None, None);
    let line = "- [2026-12-01] prefer rg over grep <!-- src: dmuxai/demo -->";
    seed_entry(&sandbox, line);
    let id = dmuxai::memory::entry_id("projects/demo.md", line);

    let listed = sandbox.run(&["memory", "list"]);
    assert_code(&listed, 0);
    let row = text(&listed.stdout);
    assert_eq!(
        row.trim(),
        format!("{id}\tprojects/demo.md\t2026-12-01\tprefer rg over grep")
    );
    let listed_json = sandbox.run(&["memory", "list", "--json"]);
    assert_code(&listed_json, 0);
    let listed_json = json_stdout(&listed_json);
    assert_eq!(listed_json["entries"][0]["id"], id);
    assert_eq!(listed_json["entries"][0]["target"], "projects/demo.md");
    assert_eq!(listed_json["entries"][0]["date"], "2026-12-01");
    assert_eq!(listed_json["entries"][0]["text"], "prefer rg over grep");

    let found = sandbox.run(&["memory", "search", "rg", "--limit", "5", "--json"]);
    assert_code(&found, 0);
    let found = json_stdout(&found);
    assert_eq!(found["hits"][0]["id"], id);
    assert_eq!(found["hits"][0]["target"], "projects/demo.md");
    assert!(
        found["hits"][0]["entry"]
            .as_str()
            .unwrap()
            .contains("prefer rg over grep")
    );

    let context = sandbox.run(&["memory", "context", "--project", "demo"]);
    assert_code(&context, 0);
    assert!(text(&context.stdout).contains("prefer rg over grep"));
    let context_json = sandbox.run(&["memory", "context", "--json"]);
    assert_code(&context_json, 0);
    assert_eq!(json_stdout(&context_json)["project"], "demo");

    let pending = sandbox.run(&["memory", "pending", "--json"]);
    assert_code(&pending, 0);
    assert_eq!(
        json_stdout(&pending)["pending"].as_array().unwrap().len(),
        0
    );

    let proposed = sandbox.run(&[
        "memory",
        "propose",
        "--text",
        "use semver internally",
        "--requester",
        "grok",
    ]);
    assert_code(&proposed, 0);
    let from_env = sandbox.run_env(
        &[
            "memory",
            "propose",
            "--text",
            "env requester note",
            "--json",
        ],
        &[("DMUXAI_REQUESTER", "ci")],
    );
    assert_code(&from_env, 0);
    assert_eq!(json_stdout(&from_env)["proposedBy"], "requester:ci");
    let flag_wins = sandbox.run_env(
        &[
            "memory",
            "propose",
            "--text",
            "flag beats env",
            "--requester",
            "grok",
            "--json",
        ],
        &[("DMUXAI_REQUESTER", "ci")],
    );
    assert_code(&flag_wins, 0);
    assert_eq!(json_stdout(&flag_wins)["proposedBy"], "requester:grok");
    let from_cli = sandbox.run(&["memory", "propose", "--text", "plain cli note", "--json"]);
    assert_code(&from_cli, 0);
    assert_eq!(json_stdout(&from_cli)["proposedBy"], "cli");

    let pending = json_stdout(&sandbox.run(&["memory", "pending", "--json"]));
    let by: Vec<_> = pending["pending"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["proposedBy"].as_str().unwrap().to_owned())
        .collect();
    assert!(by.contains(&"requester:grok".to_owned()));
    assert!(by.contains(&"requester:ci".to_owned()));
    assert!(by.contains(&"cli".to_owned()));
    let pending_text = text(&sandbox.run(&["memory", "pending"]).stdout);
    assert!(pending_text.contains("requester:grok"));
    assert!(pending_text.contains("use semver internally"));

    let stored = std::fs::read_to_string(sandbox.memory_root().join("projects/demo.md")).unwrap();
    assert!(!stored.contains("use semver internally"));
    assert!(!stored.contains("plain cli note"));

    let api = api_memory(&sandbox.memory_root()).await;
    let api_by: Vec<_> = api["pending"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["proposedBy"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(api_by, by);
    assert_eq!(api["enabled"], true);

    let elsewhere = sandbox.root.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let via_flag = sandbox
        .command()
        .current_dir(&elsewhere)
        .env_remove("DMUXAI_WORKSPACE")
        .args([
            "-C",
            sandbox.workspace.to_str().unwrap(),
            "memory",
            "list",
            "--json",
        ])
        .output()
        .unwrap();
    assert_code(&via_flag, 0);
    assert_eq!(json_stdout(&via_flag)["entries"][0]["id"], id);

    let bad_target = sandbox.run(&["memory", "list", "--target", "../secret.md"]);
    assert_code(&bad_target, 2);
    let unknown_flag = sandbox.run(&["memory", "list", "--bogus"]);
    assert_code(&unknown_flag, 2);
    let owner = sandbox.run(&[
        "memory",
        "propose",
        "--text",
        "nope",
        "--requester",
        "owner",
    ]);
    assert_code(&owner, 2);
    assert!(text(&owner.stderr).contains("reserved"));
    let bad_name = sandbox.run(&["memory", "propose", "--text", "nope", "--requester", "Bad"]);
    assert_code(&bad_name, 2);
    let secret = sandbox.run(&["memory", "propose", "--text", "my password is hunter2"]);
    assert_code(&secret, 2);
    assert!(text(&secret.stderr).contains("looks like a secret"));
    let approve = sandbox.run(&["memory", "approve", "abc"]);
    assert_code(&approve, 2);
    assert!(text(&approve.stderr).contains("unknown memory subcommand"));
    let reject = sandbox.run(&["memory", "reject", "abc"]);
    assert_code(&reject, 2);

    let bare = Sandbox::new(None, None);
    bare.write_configs(None, None);
    // A config with no vault: overwrite the user file.
    std::fs::write(
        bare.root.join("cfg").join("dmuxai").join("dmuxai.toml"),
        "[memory]\ndir = \"memory\"\n",
    )
    .unwrap();
    let missing = bare.run(&["memory", "pending"]);
    assert_code(&missing, 3);
    assert!(
        text(&missing.stderr)
            .contains("memory is not configured: set [memory] vault in dmuxai.toml")
    );
}

async fn api_memory(root: &Path) -> Value {
    use dmuxai::memory::{MemoryConfig, MemoryHandle};
    use dmuxai::web::{DashboardHub, DashboardServices, SnapshotSource, build_router_with};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let handle = MemoryHandle::from_config(
        &MemoryConfig {
            root: root.to_path_buf(),
            dir: "memory".to_owned(),
            project: Some("demo".to_owned()),
            inject: true,
            trusted_requesters: Vec::new(),
        },
        Path::new("/workspace"),
    );
    let token = "memory-cli-token".to_owned();
    let router = build_router_with(
        DashboardHub::new(SnapshotSource::Files, "/workspace".to_owned()),
        token.clone(),
        Some(vec!["localhost:7420".to_owned()]),
        DashboardServices {
            memory: Some(handle),
            ..DashboardServices::default()
        },
    );
    let request = axum::http::Request::builder()
        .uri("/api/memory")
        .header("host", "localhost:7420")
        .header("origin", "http://localhost:7420")
        .header("authorization", format!("Bearer {token}"))
        .body(axum::body::Body::empty())
        .unwrap();
    let response = router.oneshot(request).await.unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

// TC-4460 / FR-4460: trusted add, edit, and remove, plus the refusal exits.
#[test]
fn tc_4460_write_lane() {
    let sandbox = Sandbox::new(Some("trusted_requesters = [\"grok\"]"), None);
    std::fs::write(sandbox.memory_root().join("index.md"), "# index\n").ok();
    std::fs::create_dir_all(sandbox.memory_root()).unwrap();
    std::fs::write(sandbox.memory_root().join("index.md"), "# index\n").unwrap();

    let added = sandbox.run(&[
        "memory",
        "add",
        "--text",
        "prefer cargo fmt",
        "--requester",
        "grok",
    ]);
    assert_code(&added, 0);
    let id = text(&added.stdout).trim().to_owned();
    let path = sandbox.memory_root().join("projects").join("demo.md");
    let raw = std::fs::read_to_string(&path).unwrap();
    assert!(raw.contains("---\ntype: projects\nname: demo\n---"));
    assert!(raw.contains("prefer cargo fmt <!-- src: requester:grok -->"));
    let stored = raw.lines().find(|line| line.starts_with("- [")).unwrap();
    assert_eq!(id, dmuxai::memory::entry_id("projects/demo.md", stored));
    let index = std::fs::read_to_string(sandbox.memory_root().join("index.md")).unwrap();
    assert!(index.contains("- [[projects/demo]]"));
    let listed = json_stdout(&sandbox.run(&["memory", "list", "--json"]));
    assert_eq!(listed["entries"][0]["id"], id);

    let log = std::fs::read_to_string(sandbox.memory_root().join("queue").join("lane-log.jsonl"))
        .unwrap();
    assert!(!log.contains("prefer cargo fmt"));
    let record: Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
    assert_eq!(record["requester"], "grok");
    assert_eq!(record["op"], "add");
    assert_eq!(record["target"], "projects/demo.md");
    assert_eq!(record["id"], id);
    assert!(record["ts"].as_str().unwrap().ends_with('Z'));
    assert!(record.get("text").is_none());

    let flag_wins = sandbox.run_env(
        &[
            "memory",
            "add",
            "--text",
            "flag wins over env",
            "--target",
            "decisions/demo.md",
            "--requester",
            "grok",
        ],
        &[("DMUXAI_REQUESTER", "other")],
    );
    assert_code(&flag_wins, 0);
    let decision =
        std::fs::read_to_string(sandbox.memory_root().join("decisions/demo.md")).unwrap();
    assert!(decision.contains("<!-- src: requester:grok -->"));

    let edited = sandbox.run(&[
        "memory",
        "edit",
        "--id",
        &id,
        "--text",
        "prefer cargo fmt always",
        "--requester",
        "grok",
    ]);
    assert_code(&edited, 0);
    let new_id = text(&edited.stdout).trim().to_owned();
    assert_ne!(new_id, id);
    let raw = std::fs::read_to_string(&path).unwrap();
    assert!(raw.contains("prefer cargo fmt always <!-- src: requester:grok -->"));
    assert!(!raw.contains("] prefer cargo fmt <!--"));
    let today = dmuxai::memory::today_utc();
    assert!(raw.contains(&format!("- [{today}] prefer cargo fmt always")));
    let listed =
        json_stdout(&sandbox.run(&["memory", "list", "--target", "projects/demo.md", "--json"]));
    assert_eq!(listed["entries"][0]["id"], new_id);

    let removed = sandbox.run(&["memory", "remove", "--id", &new_id, "--requester", "grok"]);
    assert_code(&removed, 0);
    assert!(text(&removed.stdout).trim().is_empty());
    let raw = std::fs::read_to_string(&path).unwrap();
    assert!(!raw.contains("prefer cargo fmt"));
    let log = std::fs::read_to_string(sandbox.memory_root().join("queue").join("lane-log.jsonl"))
        .unwrap();
    assert!(log.contains("\"op\":\"remove\""));
    assert!(!log.contains("prefer cargo fmt always"));

    let again = sandbox.run(&[
        "memory",
        "add",
        "--text",
        "unique lane fact",
        "--requester",
        "grok",
    ]);
    assert_code(&again, 0);
    let dup = sandbox.run(&[
        "memory",
        "add",
        "--text",
        "unique lane fact",
        "--requester",
        "grok",
    ]);
    assert_code(&dup, 4);
    let other = sandbox.run(&[
        "memory",
        "add",
        "--text",
        "second lane fact",
        "--requester",
        "grok",
    ]);
    assert_code(&other, 0);
    let first_id = json_stdout(&sandbox.run(&["memory", "list", "--json"]))["entries"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let edit_dup = sandbox.run(&[
        "memory",
        "edit",
        "--id",
        &first_id,
        "--text",
        "second lane fact",
        "--requester",
        "grok",
    ]);
    assert_code(&edit_dup, 4);
    let unknown = sandbox.run(&[
        "memory",
        "remove",
        "--id",
        "e00000000",
        "--requester",
        "grok",
    ]);
    assert_code(&unknown, 3);

    let human_line = "- [2026-01-01] human note <!-- src: human -->";
    std::fs::write(
        sandbox.memory_root().join("human.md"),
        format!("{human_line}\n"),
    )
    .unwrap();
    let human_before = std::fs::read(sandbox.memory_root().join("human.md")).unwrap();
    let human_add = sandbox.run(&[
        "memory",
        "add",
        "--text",
        "do not touch human",
        "--target",
        "human.md",
        "--requester",
        "grok",
    ]);
    assert_code(&human_add, 2);
    let human_id = dmuxai::memory::entry_id("human.md", human_line);
    let human_edit = sandbox.run(&[
        "memory",
        "edit",
        "--id",
        &human_id,
        "--text",
        "changed human",
        "--requester",
        "grok",
    ]);
    assert_code(&human_edit, 2);
    assert_eq!(
        std::fs::read(sandbox.memory_root().join("human.md")).unwrap(),
        human_before
    );

    let untrusted = sandbox.run(&[
        "memory",
        "add",
        "--text",
        "not allowed",
        "--requester",
        "other",
    ]);
    assert_code(&untrusted, 5);
    assert!(text(&untrusted.stderr).contains("memory propose"));
    let missing_requester = sandbox.run(&["memory", "add", "--text", "not allowed"]);
    assert_code(&missing_requester, 5);
    assert!(text(&missing_requester.stderr).contains("memory propose"));
    assert!(
        !std::fs::read_to_string(&path)
            .unwrap()
            .contains("not allowed")
    );

    let before = std::fs::read(&path).unwrap();
    let log_path = sandbox.memory_root().join("queue").join("lane-log.jsonl");
    std::fs::remove_file(&log_path).unwrap();
    std::fs::create_dir(&log_path).unwrap();
    let blocked = sandbox.run(&[
        "memory",
        "add",
        "--text",
        "log must fail",
        "--requester",
        "grok",
    ]);
    assert_code(&blocked, 1);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert!(!text(&std::fs::read(&path).unwrap()).contains("log must fail"));
    let temps: Vec<_> = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(".lane-"))
        .collect();
    assert!(temps.is_empty(), "{temps:?}");
}

// TC-4461 / FR-4461: the lane refuses run children and workspace-only trust.
#[test]
fn tc_4461_lane_refusals() {
    let sandbox = Sandbox::new(Some("trusted_requesters = [\"grok\"]"), None);
    let running = sandbox.run_env(
        &[
            "memory",
            "add",
            "--text",
            "from a run",
            "--requester",
            "grok",
        ],
        &[("DMUXAI_RUN_ID", "run-4459")],
    );
    assert_code(&running, 5);
    assert!(text(&running.stderr).contains("memory propose"));
    assert!(!sandbox.memory_root().join("projects").exists());

    let workspace_only = Sandbox::new(None, Some("[memory]\ntrusted_requesters = [\"grok\"]\n"));
    let refused = workspace_only.run(&[
        "memory",
        "add",
        "--text",
        "workspace trust",
        "--requester",
        "grok",
    ]);
    assert_code(&refused, 5);
    assert!(text(&refused.stderr).contains(
        "[memory] trusted_requesters in workspace dmuxai.toml is ignored (user config only)"
    ));
    assert!(text(&refused.stderr).contains("memory propose"));
    assert!(!workspace_only.memory_root().join("projects").exists());

    let empty = Sandbox::new(Some("trusted_requesters = []"), None);
    let empty_run = empty.run(&[
        "memory",
        "remove",
        "--id",
        "e00000000",
        "--requester",
        "grok",
    ]);
    assert_code(&empty_run, 5);
    assert!(!empty.memory_root().join("queue").exists());

    let absent = Sandbox::new(None, None);
    let absent_run = absent.run_env(
        &["memory", "edit", "--id", "e00000000", "--text", "x"],
        &[("DMUXAI_REQUESTER", "grok")],
    );
    assert_code(&absent_run, 5);
    assert!(!absent.memory_root().exists() || !absent.memory_root().join("projects").exists());
}

// TC-4462 / FR-4462: rejected text does not write, and help states the policy.
#[test]
fn tc_4462_policy_and_help() {
    let sandbox = Sandbox::new(Some("trusted_requesters = [\"grok\"]"), None);
    let added = sandbox.run(&[
        "memory",
        "add",
        "--text",
        "baseline fact",
        "--requester",
        "grok",
    ]);
    assert_code(&added, 0);
    let id = text(&added.stdout).trim().to_owned();
    let path = sandbox.memory_root().join("projects").join("demo.md");
    let before = std::fs::read(&path).unwrap();
    let log_before =
        std::fs::read(sandbox.memory_root().join("queue").join("lane-log.jsonl")).unwrap();
    let samples = [
        "my password is x",
        "a secret note",
        "pass the token here",
        "the api key is missing",
        "bearer eyJhbGciOi",
        "sk-1234567890abcdef",
        "ghp_1234567890abcdef",
    ];
    for text_value in samples {
        let output = sandbox.run(&["memory", "add", "--text", text_value, "--requester", "grok"]);
        assert_code(&output, 2);
        assert!(
            text(&output.stderr).contains("looks like a secret"),
            "{text_value}"
        );
        let proposed = sandbox.run(&["memory", "propose", "--text", text_value]);
        assert_code(&proposed, 2);
        let edited = sandbox.run(&[
            "memory",
            "edit",
            "--id",
            &id,
            "--text",
            text_value,
            "--requester",
            "grok",
        ]);
        assert_code(&edited, 2);
    }
    let long = "c".repeat(201);
    for args in [
        vec![
            "memory",
            "add",
            "--text",
            long.as_str(),
            "--requester",
            "grok",
        ],
        vec![
            "memory",
            "edit",
            "--id",
            id.as_str(),
            "--text",
            long.as_str(),
            "--requester",
            "grok",
        ],
        vec!["memory", "propose", "--text", long.as_str()],
    ] {
        let output = sandbox.run(&args);
        assert_code(&output, 2);
        assert!(text(&output.stderr).contains("too long"));
    }
    for args in [
        vec!["memory", "add", "--text", "one\ntwo", "--requester", "grok"],
        vec![
            "memory",
            "edit",
            "--id",
            id.as_str(),
            "--text",
            "one\ntwo",
            "--requester",
            "grok",
        ],
        vec!["memory", "propose", "--text", "one\ntwo"],
    ] {
        let output = sandbox.run(&args);
        assert_code(&output, 2);
        assert!(text(&output.stderr).contains("multi-line"));
    }
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(
        std::fs::read(sandbox.memory_root().join("queue").join("lane-log.jsonl")).unwrap(),
        log_before
    );
    assert!(
        !sandbox
            .memory_root()
            .join("queue")
            .join("proposals.json")
            .exists()
    );

    let help = sandbox.run(&["memory", "--help"]);
    assert_code(&help, 0);
    let help = text(&help.stdout);
    for phrase in [
        "repo conventions",
        "decisions with the reason",
        "gotchas",
        "durable repo facts",
        "one-line handoff facts",
        "secrets",
        "tokens",
        "passwords",
        "API keys",
        "private keys",
        "customer or company data",
        "personal data",
        "private chat content",
        "raw logs",
        "long code",
        "keyword check, not DLP",
    ] {
        assert!(help.contains(phrase), "help missing {phrase}");
    }
    let root = sandbox.run(&["--help"]);
    assert_code(&root, 0);
    assert!(
        text(&root.stdout)
            .contains("dmuxai memory context|search|list|pending|propose|add|edit|remove")
    );
}
