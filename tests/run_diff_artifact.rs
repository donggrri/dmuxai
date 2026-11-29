//! Per-run diff artifact tests (SPEC-run-diff-artifact TC-4300..TC-4309).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use dmuxai::run_diff::{self, GitCaptureOptions, RunDiff};
use dmuxai::run_journal::JournalStore;
use serde_json::Value;
use tempfile::TempDir;

struct GitSandbox {
    _dir: TempDir,
    root: PathBuf,
    workspace: PathBuf,
    home: PathBuf,
    data_home: PathBuf,
}

impl GitSandbox {
    fn new() -> Self {
        let dir = TempDir::new().expect("tempdir");
        let root = dir.path().to_path_buf();
        let workspace = root.join("ws");
        let home = root.join("home");
        let data_home = root.join("data");
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&data_home).unwrap();
        Self {
            _dir: dir,
            root,
            workspace,
            home,
            data_home,
        }
    }

    fn git(&self, args: &[&str]) -> Output {
        let mut cmd = Command::new("git");
        cmd.args(args)
            .current_dir(&self.workspace)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", &self.home)
            .stdin(Stdio::null())
            .output()
            .expect("git")
    }

    fn init_repo(&self) {
        assert!(self.git(&["init"]).status.success());
        assert!(
            self.git(&["config", "user.email", "t@example.com"])
                .status
                .success()
        );
        assert!(self.git(&["config", "user.name", "test"]).status.success());
    }

    fn capture_opts(&self) -> GitCaptureOptions {
        GitCaptureOptions::default()
    }

    fn dmux_cmd(&self, args: &[&str], extra_env: &[(&str, &str)]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_dmuxai"));
        cmd.args(args)
            .current_dir(&self.workspace)
            .env("DMUXAI_WORKSPACE", &self.workspace)
            .env("XDG_DATA_HOME", &self.data_home)
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_CONFIG_HOME", self.root.join("cfg"))
            .env("HOME", &self.home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("DMUXAI_TRUST_WORKSPACE_CONFIG", "1")
            .env_remove("DMUXAI_STATE_DIR");
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        cmd
    }

    fn repo_runs_dir(&self) -> PathBuf {
        let key = dmuxai::state_path::repo_key(&self.workspace).expect("repo_key");
        self.data_home
            .join("dmuxai")
            .join("repos")
            .join(key)
            .join("runs")
    }
}

fn fake_agent_config() -> String {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("fake-agent.sh");
    format!(
        r#"{base}
[graph]
enabled = false

[[agents.custom]]
name = "fake"
command = ["sh", "{fixture}", "jsonl", "{{prompt}}"]
prompt_via = "arg"
output = "jsonl"
text_path = "/part/text"
text_when = {{ path = "/type", equals = "text" }}
error_path = "/error/message"
timeout_secs = 30
"#,
        base = dmuxai::settings::WORKFLOW_SPEC_FIRST_OFF_TOML,
        fixture = fixture.display().to_string().replace('\\', "/"),
    )
}

fn index_bytes(workspace: &Path, home: &Path) -> Vec<u8> {
    let out = Command::new("git")
        .args(["rev-parse", "--git-dir"])
        .current_dir(workspace)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", home)
        .output()
        .expect("git-dir");
    let git_dir = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let git_dir = if git_dir.is_absolute() {
        git_dir
    } else {
        workspace.join(git_dir)
    };
    fs::read(git_dir.join("index")).expect("index bytes")
}

// TC-4300 / FR-4300
#[test]
fn tc_4300_start_snapshot_is_non_destructive() {
    let sb = GitSandbox::new();
    sb.init_repo();
    fs::write(sb.workspace.join("tracked.txt"), "base").unwrap();
    assert!(sb.git(&["add", "tracked.txt"]).status.success());
    assert!(sb.git(&["commit", "-m", "init"]).status.success());
    fs::write(sb.workspace.join("tracked.txt"), "dirty").unwrap();
    fs::write(sb.workspace.join("staged.txt"), "staged").unwrap();
    assert!(sb.git(&["add", "staged.txt"]).status.success());
    assert!(
        sb.git(&["stash", "push", "-m", "stashme", "tracked.txt"])
            .status
            .success()
    );

    let index_before = index_bytes(&sb.workspace, &sb.home);
    let head_before = String::from_utf8_lossy(&sb.git(&["rev-parse", "HEAD"]).stdout)
        .trim()
        .to_owned();
    let stash_list_before = sb.git(&["stash", "list"]);
    let stash_before = String::from_utf8_lossy(&stash_list_before.stdout).to_string();
    let tracked_before = fs::read(sb.workspace.join("tracked.txt")).unwrap();

    let diff = run_diff::capture_start(&sb.workspace, &sb.capture_opts());
    assert!(diff.start_tree.is_some(), "diff: {:?}", diff);
    assert_eq!(diff.base_head.as_deref(), Some(head_before.as_str()));

    let index_after = index_bytes(&sb.workspace, &sb.home);
    let head_after = String::from_utf8_lossy(&sb.git(&["rev-parse", "HEAD"]).stdout)
        .trim()
        .to_owned();
    let stash_list_after = sb.git(&["stash", "list"]);
    let stash_after = String::from_utf8_lossy(&stash_list_after.stdout).to_string();
    let tracked_after = fs::read(sb.workspace.join("tracked.txt")).unwrap();

    assert_eq!(index_before, index_after);
    assert_eq!(head_before, head_after);
    assert_eq!(stash_before, stash_after);
    assert_eq!(tracked_before, tracked_after);

    let tree = diff.start_tree.as_deref().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&sb.git(&["cat-file", "-t", tree]).stdout,).trim(),
        "tree"
    );

    let no_git = TempDir::new().unwrap();
    let ng = no_git.path().join("plain");
    fs::create_dir_all(&ng).unwrap();
    let skipped = run_diff::capture_start(&ng, &sb.capture_opts());
    assert_eq!(skipped.skipped_reason.as_deref(), Some("not_git"));
}

// TC-4300 / FR-4300: fresh repo with no index yet — snapshot from empty temp index.
#[test]
fn tc_4300_fresh_repo_untracked_only() {
    let dir = TempDir::new().expect("tempdir");
    let root = dir.path().to_path_buf();
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(&root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", &home)
            .output()
            .expect("git")
    };
    assert!(git(&["init"]).status.success());
    assert!(
        git(&["config", "user.email", "t@example.com"])
            .status
            .success()
    );
    assert!(git(&["config", "user.name", "test"]).status.success());
    fs::write(root.join("only.txt"), "hello").unwrap();

    let opts = GitCaptureOptions::default();
    let start = run_diff::capture_start(&root, &opts);
    assert!(
        start.start_tree.is_some(),
        "fresh repo start snapshot: {:?}",
        start
    );

    fs::write(root.join("added.txt"), "new file").unwrap();
    let store = JournalStore::new(root.join(".runs"));
    let finished = run_diff::capture_finish(&root, &store, "0123456789abcdef", start, 0, &opts);
    assert_eq!(finished.files, 1);
    let paths: Vec<_> = finished.file_list.iter().map(|e| e.path.as_str()).collect();
    assert!(paths.contains(&"added.txt"));
    assert!(
        finished
            .file_list
            .iter()
            .any(|e| e.status == "added" && e.path == "added.txt")
    );
}

// TC-4301 / FR-4301
#[test]
fn tc_4301_end_snapshot_records_only_run_changes() {
    let sb = GitSandbox::new();
    sb.init_repo();
    fs::write(sb.workspace.join("A.txt"), "pre-existing dirty").unwrap();
    fs::write(sb.workspace.join("B.txt"), "b0").unwrap();
    fs::write(sb.workspace.join("C.txt"), "c0").unwrap();
    assert!(sb.git(&["add", "B.txt", "C.txt"]).status.success());
    assert!(sb.git(&["commit", "-m", "seed"]).status.success());
    fs::write(sb.workspace.join(".gitignore"), "E.txt\n").unwrap();
    fs::write(sb.workspace.join("E.txt"), "ignored").unwrap();

    let start = run_diff::capture_start(&sb.workspace, &sb.capture_opts());
    fs::write(sb.workspace.join("B.txt"), "b1").unwrap();
    let _ = fs::remove_file(sb.workspace.join("C.txt"));
    fs::write(sb.workspace.join("D.txt"), "new").unwrap();
    fs::write(sb.workspace.join("E.txt"), "ignored-edit").unwrap();

    let store = JournalStore::new(sb.workspace.join(".runs"));
    let run_id = "0123456789abcdef";
    let finished =
        run_diff::capture_finish(&sb.workspace, &store, run_id, start, 0, &sb.capture_opts());
    assert!(finished.end_tree.is_some());
    let paths: Vec<_> = finished.file_list.iter().map(|e| e.path.as_str()).collect();
    assert!(paths.iter().any(|p| p.ends_with("B.txt")));
    assert!(paths.iter().any(|p| p.ends_with("C.txt")));
    assert!(paths.iter().any(|p| p.ends_with("D.txt")));
    assert!(!paths.iter().any(|p| p.ends_with("A.txt")));
    assert!(!paths.iter().any(|p| p.ends_with("E.txt")));

    let no_change = run_diff::capture_start(&sb.workspace, &sb.capture_opts());
    let no_change_end = run_diff::capture_finish(
        &sb.workspace,
        &store,
        "fedcba9876543210",
        no_change,
        0,
        &sb.capture_opts(),
    );
    assert_eq!(no_change_end.files, 0);
    assert!(
        !store
            .root()
            .join("fedcba9876543210")
            .join("diff.patch")
            .exists()
    );
}

// TC-4301 / FR-4301: workspace is a repo subdirectory; paths stay repo-relative.
#[test]
fn tc_4301_subdirectory_workspace_repo_relative_paths() {
    let dir = TempDir::new().expect("tempdir");
    let root = dir.path();
    let pkg = root.join("pkg");
    fs::create_dir_all(&pkg).unwrap();
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();
    let git = |cwd: &Path, args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", &home)
            .output()
            .expect("git")
    };
    assert!(git(root, &["init"]).status.success());
    assert!(
        git(root, &["config", "user.email", "t@example.com"])
            .status
            .success()
    );
    assert!(git(root, &["config", "user.name", "test"]).status.success());
    fs::write(root.join("root-only.txt"), "r0").unwrap();
    fs::write(pkg.join("in-pkg.txt"), "p0").unwrap();
    assert!(git(root, &["add", "-A"]).status.success());
    assert!(git(root, &["commit", "-m", "seed"]).status.success());

    let opts = GitCaptureOptions::default();
    let start = run_diff::capture_start(&pkg, &opts);
    assert!(start.start_tree.is_some());

    fs::write(root.join("root-only.txt"), "r1").unwrap();
    fs::write(pkg.join("in-pkg.txt"), "p1").unwrap();

    let store = JournalStore::new(root.join(".runs"));
    let finished = run_diff::capture_finish(&pkg, &store, "0123456789abcdef", start, 0, &opts);
    let paths: Vec<_> = finished.file_list.iter().map(|e| e.path.as_str()).collect();
    assert!(
        paths.contains(&"root-only.txt"),
        "expected repo-root path, got: {paths:?}"
    );
    assert!(
        paths.contains(&"pkg/in-pkg.txt"),
        "expected pkg-relative path, got: {paths:?}"
    );
}

// TC-4302 / FR-4302
#[test]
fn tc_4302_patch_and_file_list_bounds() {
    let sb = GitSandbox::new();
    sb.init_repo();
    for i in 0..20 {
        fs::write(
            sb.workspace.join(format!("base{i:02}.txt")),
            format!("content {i}"),
        )
        .unwrap();
    }
    assert!(sb.git(&["add", "-A"]).status.success());
    assert!(sb.git(&["commit", "-m", "base"]).status.success());

    let start = run_diff::capture_start(&sb.workspace, &sb.capture_opts());
    for i in 0..510 {
        fs::write(
            sb.workspace.join(format!("delta{i:04}.txt")),
            format!("content {i}"),
        )
        .unwrap();
    }
    let store = JournalStore::new(sb.workspace.join(".runs"));
    let finished = run_diff::capture_finish(
        &sb.workspace,
        &store,
        "0123456789abcdef",
        start,
        0,
        &sb.capture_opts(),
    );
    assert!(finished.file_list_truncated);
    assert_eq!(finished.file_list.len(), 500);
    assert!(finished.files >= 1);
    let patch = store
        .load_diff_patch("0123456789abcdef")
        .unwrap()
        .unwrap_or_default();
    assert!(patch.len() <= run_diff::PATCH_MAX_BYTES + 1);
    let manifest = serde_json::to_vec(&finished).unwrap();
    assert!(manifest.len() <= dmuxai::run_journal::MAX_MANIFEST_READ_BYTES as usize);
}

// TC-4303 / FR-4303
#[test]
fn tc_4303_patch_is_masked() {
    let sb = GitSandbox::new();
    sb.init_repo();
    fs::write(sb.workspace.join("secret.env"), "plain").unwrap();
    assert!(sb.git(&["add", "secret.env"]).status.success());
    assert!(sb.git(&["commit", "-m", "s"]).status.success());
    let start = run_diff::capture_start(&sb.workspace, &sb.capture_opts());
    fs::write(sb.workspace.join("secret.env"), r#"{"api_key": "abc123"}"#).unwrap();
    let store = JournalStore::new(sb.workspace.join(".runs"));
    let finished = run_diff::capture_finish(
        &sb.workspace,
        &store,
        "0123456789abcdef",
        start,
        0,
        &sb.capture_opts(),
    );
    assert!(finished.masked_count >= 1);
    let patch = store.load_diff_patch("0123456789abcdef").unwrap().unwrap();
    assert!(patch.contains("[REDACTED]"));
    assert!(!patch.contains("abc123"));
}

// TC-4304 / FR-4304
#[cfg(unix)]
#[test]
fn tc_4304_disabled_and_read_only_skip_capture() {
    let sb = GitSandbox::new();
    sb.init_repo();
    fs::write(sb.workspace.join("f.txt"), "x").unwrap();
    assert!(sb.git(&["add", "f.txt"]).status.success());
    assert!(sb.git(&["commit", "-m", "c"]).status.success());
    fs::create_dir_all(sb.root.join("cfg")).unwrap();
    fs::create_dir_all(sb.root.join("state")).unwrap();

    let objects_before = count_git_objects(&sb.workspace, &sb.home);

    fs::write(
        sb.workspace.join("dmuxai.toml"),
        format!(
            "{}{}",
            fake_agent_config(),
            "\n[runs]\ncapture_diff = false\n"
        ),
    )
    .unwrap();

    let out = sb
        .dmux_cmd(&["run", "hi", "--agent", "fake", "--json"], &[])
        .stdin(Stdio::null())
        .output()
        .expect("run disabled");
    assert_eq!(out.status.code(), Some(0));
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    let run_id = json["run_id"].as_str().unwrap();
    let manifest: Value = serde_json::from_slice(
        &fs::read(sb.repo_runs_dir().join(run_id).join("manifest.json")).unwrap(),
    )
    .unwrap();
    assert!(manifest["diff"].is_null());
    assert_eq!(count_git_objects(&sb.workspace, &sb.home), objects_before);

    fs::write(sb.workspace.join("dmuxai.toml"), fake_agent_config()).unwrap();
    let ro = sb
        .dmux_cmd(
            &["run", "hi", "--agent", "fake", "--read-only", "--json"],
            &[],
        )
        .stdin(Stdio::null())
        .output()
        .expect("read-only run");
    let json: Value = serde_json::from_slice(&ro.stdout).unwrap();
    let run_id = json["run_id"].as_str().expect("run_id");
    let manifest: Value = serde_json::from_slice(
        &fs::read(sb.repo_runs_dir().join(run_id).join("manifest.json")).unwrap(),
    )
    .unwrap();
    assert!(manifest["diff"].is_null());
}

fn count_git_objects(workspace: &Path, home: &Path) -> usize {
    let out = Command::new("git")
        .args(["rev-parse", "--git-dir"])
        .current_dir(workspace)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", home)
        .output()
        .expect("git-dir");
    let git_dir = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let git_dir = if git_dir.is_absolute() {
        git_dir
    } else {
        workspace.join(git_dir)
    };
    let objects = git_dir.join("objects");
    if !objects.exists() {
        return 0;
    }
    let mut n = 0usize;
    for entry in walkdir_objects(&objects) {
        let lossy = entry.to_string_lossy();
        if lossy.contains("/info/") || lossy.contains("/pack/") {
            continue;
        }
        if entry.is_file() {
            n += 1;
        }
    }
    n
}

fn walkdir_objects(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(path) = stack.pop() {
        if let Ok(read) = fs::read_dir(&path) {
            for e in read.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    out.push(p);
                }
            }
        }
    }
    out
}

// TC-4305 / FR-4305
#[test]
fn tc_4305_runs_show_changes_and_patch() {
    let sb = GitSandbox::new();
    let run_id = "0123456789abcdef";
    let runs = sb.repo_runs_dir();
    fs::create_dir_all(&runs).unwrap();
    let run_dir = runs.join(run_id);
    fs::create_dir_all(&run_dir).unwrap();
    let diff = RunDiff {
        base_head: Some("abc".into()),
        start_tree: Some("tree1".into()),
        end_tree: Some("tree2".into()),
        files: 1,
        insertions: 2,
        deletions: 1,
        file_list: vec![run_diff::DiffFileEntry {
            path: "src/main.rs".into(),
            status: "modified".into(),
            insertions: 2,
            deletions: 1,
            binary: false,
        }],
        patch_bytes: 12,
        ..RunDiff::default()
    };
    let manifest = serde_json::json!({
        "schema_version": 1,
        "run_id": run_id,
        "origin": "cli_headless",
        "status": "completed",
        "created_at_ms": 1,
        "completed_at_ms": 2,
        "duration_ms": 1,
        "requested_runner": "fake",
        "resolved_runner": "fake",
        "requested_model": null,
        "resolved_model": null,
        "dmuxai_version": "0.5.0",
        "build_commit": null,
        "dmuxai_exit_code": 0,
        "child_exit_code": null,
        "child_signal": null,
        "error_kind": null,
        "error_summary": null,
        "links": { "conversation_id": null, "turn_id": null, "graph_id": null, "node_id": null, "attempt_index": null },
        "diagnostics": { "stderr_bytes": 0, "tail_sample": null },
        "end_summary": null,
        "workspace_root": sb.workspace.display().to_string(),
        "diff": diff,
    });
    fs::write(run_dir.join("manifest.json"), manifest.to_string()).unwrap();
    fs::write(run_dir.join("diff.patch"), "@@ patch line\n").unwrap();

    fs::create_dir_all(&sb.workspace).unwrap();
    fs::create_dir_all(sb.root.join("state")).unwrap();
    fs::create_dir_all(sb.root.join("cfg")).unwrap();

    let text = sb
        .dmux_cmd(&["runs", "show", run_id], &[])
        .output()
        .expect("show");
    assert_eq!(text.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&text.stdout);
    assert!(stdout.contains("Changes:"));
    assert!(stdout.contains("modified src/main.rs"));

    let json = sb
        .dmux_cmd(&["runs", "show", run_id, "--json"], &[])
        .output()
        .expect("json");
    let parsed: Value = serde_json::from_slice(&json.stdout).unwrap();
    assert!(parsed.get("diff").is_some() || parsed["manifest"]["diff"].is_object());

    let patch = sb
        .dmux_cmd(&["runs", "show", run_id, "--patch"], &[])
        .output()
        .expect("patch");
    assert_eq!(patch.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&patch.stdout).contains("patch line"));

    let both = sb
        .dmux_cmd(&["runs", "show", run_id, "--patch", "--json"], &[])
        .output()
        .expect("both");
    assert_ne!(both.status.code(), Some(0));
}

// TC-4308 / FR-4308
#[test]
fn tc_4308_retention_and_symlink_for_patch() {
    let tmp = TempDir::new().unwrap();
    let store = JournalStore::new(tmp.path().join("runs"));
    let id = "0123456789abcdef";
    let run_dir = store.root().join(id);
    fs::create_dir_all(&run_dir).unwrap();
    let mut manifest = serde_json::json!({
        "schema_version": 1,
        "run_id": id,
        "origin": "cli_headless",
        "status": "completed",
        "created_at_ms": 1,
        "completed_at_ms": 2,
        "duration_ms": 1,
        "requested_runner": null,
        "resolved_runner": null,
        "requested_model": null,
        "resolved_model": null,
        "dmuxai_version": null,
        "build_commit": null,
        "dmuxai_exit_code": 0,
        "child_exit_code": null,
        "child_signal": null,
        "error_kind": null,
        "error_summary": null,
        "links": {},
        "diagnostics": { "stderr_bytes": 0 },
        "end_summary": null,
    });
    fs::write(
        run_dir.join("manifest.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();
    fs::write(run_dir.join("diff.patch"), "x".repeat(200_000)).unwrap();

    let cfg = dmuxai::run_journal::JournalConfig {
        max_age_ms: 0,
        max_total_bytes: 1,
        ..Default::default()
    };
    let report = store.prune(&cfg, 10_000).expect("prune");
    assert!(report.deleted_runs >= 1);
    assert!(!run_dir.exists());

    let sym_id = "fedcba9876543210";
    let sym_dir = store.root().join(sym_id);
    fs::create_dir_all(&sym_dir).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink("/etc/passwd", sym_dir.join("diff.patch")).unwrap();
        manifest["run_id"] = serde_json::Value::String(sym_id.to_owned());
        fs::write(
            sym_dir.join("manifest.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();
        let err = store.load_diff_patch(sym_id).unwrap_err();
        assert!(err.to_string().contains("symlink"));
    }
}

// TC-4309 / NFR-4300
#[test]
fn tc_4309_capture_overhead_and_timeout() {
    let sb = GitSandbox::new();
    sb.init_repo();
    for i in 0..200 {
        fs::write(sb.workspace.join(format!("t{i}.txt")), "v").unwrap();
    }
    assert!(sb.git(&["add", "-A"]).status.success());
    assert!(sb.git(&["commit", "-m", "many"]).status.success());

    let slack: f64 = std::env::var("DMUXAI_PERF_SLACK")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1.0);
    let budget = Duration::from_millis((500.0 * slack) as u64);

    let start = Instant::now();
    let snap = run_diff::capture_start(&sb.workspace, &sb.capture_opts());
    let elapsed = start.elapsed();
    assert!(
        elapsed <= budget,
        "capture took {:?}, budget {:?}",
        elapsed,
        budget
    );
    assert!(snap.start_tree.is_some());

    for i in 0..4000 {
        fs::write(
            sb.workspace.join(format!("timeout_bulk{i:04}.txt")),
            format!("bulk payload {i}"),
        )
        .unwrap();
    }
    unsafe { std::env::set_var("DMUXAI_TEST_GIT_DELAY_MS", "50") };
    let tiny = GitCaptureOptions {
        cmd_timeout: Some(Duration::from_millis(5)),
    };
    let timed = run_diff::capture_start(&sb.workspace, &tiny);
    unsafe { std::env::remove_var("DMUXAI_TEST_GIT_DELAY_MS") };
    assert_eq!(timed.skipped_reason.as_deref(), Some("timeout"));
}
