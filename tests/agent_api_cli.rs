//! Headless CLI contract tests (SPEC-agent-api FR-760..FR-764).
//!
//! Every test runs the real binary against a temporary workspace, state dir
//! and config dir, so the user's own dmuxai config is never read.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;

struct Sandbox {
    _dir: tempfile::TempDir,
    root: PathBuf,
    workspace: PathBuf,
}

impl Sandbox {
    fn new(config: &str) -> Self {
        let sandbox = Self::bare();
        let config = format!(
            "{}{}",
            dmuxai::settings::WORKFLOW_SPEC_FIRST_OFF_TOML,
            config
        );
        std::fs::write(sandbox.workspace.join("dmuxai.toml"), config).unwrap();
        sandbox
    }

    /// A fresh install: empty HOME and config dir, no `dmuxai.toml` anywhere.
    fn bare() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_path_buf();
        let workspace = root.join("ws");
        for sub in ["ws", "state", "cfg", "home"] {
            std::fs::create_dir_all(root.join(sub)).unwrap();
        }
        Self {
            _dir: dir,
            root,
            workspace,
        }
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with_stdin(args, None)
    }

    fn run_with_stdin(&self, args: &[&str], stdin: Option<&str>) -> Output {
        self.run_in_env(args, stdin, &[])
    }

    /// Runs the binary with `env` overrides (for example a custom `PATH`).
    fn run_in_env(&self, args: &[&str], stdin: Option<&str>, env: &[(&str, OsString)]) -> Output {
        use std::io::Write;
        let mut child = self
            .command(args, env)
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("execute dmuxai");
        if let Some(text) = stdin {
            let mut pipe = child.stdin.take().unwrap();
            pipe.write_all(text.as_bytes()).unwrap();
        }
        child.wait_with_output().expect("wait for dmuxai")
    }

    /// Common Command setup shared by `run_in_env` and `spawn_in_env`.
    fn command(&self, args: &[&str], env: &[(&str, OsString)]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_dmuxai"));
        cmd.args(args)
            .current_dir(&self.workspace)
            .env("DMUXAI_WORKSPACE", &self.workspace)
            .env("DMUXAI_STATE_DIR", self.root.join("state"))
            .env("XDG_CONFIG_HOME", self.root.join("cfg"))
            .env("APPDATA", self.root.join("cfg"))
            .env("HOME", self.root.join("home"))
            .env("DMUXAI_TRUST_WORKSPACE_CONFIG", "1")
            .env_remove("DMUXAI_WEB_TOKEN")
            .env_remove("DMUXAI_OPENCODE_BIN")
            .env_remove("DMUXAI_GROK_BIN")
            .env_remove("DMUXAI_CURSOR_SANDBOX");
        cmd.envs(env.iter().map(|(key, value)| (*key, value.clone())));
        cmd
    }

    /// Spawns the binary with environment overrides, returning the child process.
    fn spawn_in_env(&self, args: &[&str], env: &[(&str, OsString)]) -> std::process::Child {
        self.command(args, env)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("execute dmuxai")
    }
}

fn stdout_json(output: &Output) -> Value {
    let stdout = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "stdout is not one JSON document ({e}): {stdout}\nstderr: {}",
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

/// Writes a fake `opencode` script into `<root>/bin` and returns that directory.
/// `opencode models` lists one free and one paid model.
#[cfg(unix)]
fn fake_opencode(root: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = bin.join("opencode");
    std::fs::write(
        &script,
        "#!/bin/sh\nif [ \"$1\" = models ]; then echo opencode/glm-5-free; echo opencode/paid; fi\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

/// Writes a fake `opencode` that reports both its actual cwd and the `PWD` it
/// inherited from the DmuxAI parent. It reads `/proc/$$/environ` because POSIX
/// shells overwrite a mismatched `PWD` during startup.
#[cfg(target_os = "linux")]
fn fake_opencode_reporting_inherited_pwd(root: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = root.join("bin-pwd-probe");
    std::fs::create_dir_all(&bin).unwrap();
    let script = bin.join("opencode");
    std::fs::write(
        &script,
        "#!/bin/sh\n\
if [ \"$1\" = models ]; then echo opencode/glm-5-free; exit 0; fi\n\
inherited_pwd=$(tr '\\0' '\\n' </proc/$$/environ | sed -n 's/^PWD=//p')\n\
printf '{\"type\":\"text\",\"sessionID\":\"ses_1\",\"part\":{\"text\":\"pwd=%s env=%s\"}}\\n' \"$(pwd)\" \"$inherited_pwd\"\n\
printf '{\"type\":\"step_finish\",\"sessionID\":\"ses_1\",\"part\":{\"type\":\"step-finish\",\"reason\":\"stop\"}}\\n'\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

/// `PATH` with `dir` first, so the fake opencode wins the lookup.
#[cfg(unix)]
fn path_with(dir: &Path) -> OsString {
    let mut paths = vec![dir.to_path_buf()];
    if let Some(existing) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&existing));
    }
    std::env::join_paths(paths).unwrap()
}

#[cfg(unix)]
fn git_init_quiet(workspace: &Path) {
    let status = Command::new("git")
        .args(["init", "-q"])
        .current_dir(workspace)
        .status()
        .expect("git init");
    assert!(status.success(), "git init failed");
}

fn fake_agent_config(behavior: &str, allowed: Option<&str>) -> String {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("fake-agent.sh");
    let allowed = allowed
        .map(|list| format!("allowed_runners = [{list}]\n"))
        .unwrap_or_default();
    format!(
        r#"[graph]
enabled = false
{allowed}
[[agents.custom]]
name = "fake"
command = ["sh", "{fixture}", "{behavior}", "{{prompt}}"]
prompt_via = "arg"
output = "jsonl"
text_path = "/part/text"
text_when = {{ path = "/type", equals = "text" }}
error_path = "/error/message"
timeout_secs = 30
"#,
        fixture = fixture.display().to_string().replace('\\', "/"),
    )
}

// TC-2541 / FR-2540: headless `--read-only` fails when a stub runner writes the workspace.
#[cfg(unix)]
#[test]
fn tc_2541_headless_read_only_detects_workspace_write() {
    let sandbox = Sandbox::new(&fake_agent_config("readonly_write", None));
    git_init_quiet(&sandbox.workspace);
    let output = sandbox.run(&["run", "hello", "--agent", "fake", "--read-only", "--json"]);
    let json = stdout_json(&output);
    assert_eq!(output.status.code(), Some(1), "{json}");
    assert_eq!(json["ok"], false);
    assert_eq!(json["error_kind"], "policy");
    assert!(
        json["error"]
            .as_str()
            .is_some_and(|e| e.contains("read-only run changed workspace files")),
        "unexpected error: {:?}",
        json["error"]
    );
    assert!(sandbox.workspace.join("SQA_WRITE.txt").is_file());
}

// TC-2317 / FR-2317: headless --model reaches the runner's real argv and the
// JSON/triage model reports the same value.
#[cfg(unix)]
#[test]
fn tc_2317_headless_model_flag_reaches_runner() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("fake-agent.sh");
    let config = format!(
        r#"[graph]
enabled = false

[[agents.custom]]
name = "fake"
command = ["sh", "{fixture}", "argv", "-m", "{{model}}", "{{prompt}}"]
prompt_via = "arg"
output = "jsonl"
text_path = "/part/text"
text_when = {{ path = "/type", equals = "text" }}
allowed_models = "^fake/.*$"
timeout_secs = 30
"#,
        fixture = fixture.display().to_string().replace('\\', "/"),
    );
    let sandbox = Sandbox::new(&config);
    let argv_file = sandbox.root.join("runner-argv.txt");
    let env = [("FAKE_AGENT_ARGV", argv_file.as_os_str().to_os_string())];

    let output = sandbox.run_in_env(
        &[
            "run",
            "hello",
            "--agent",
            "fake",
            "--model",
            "fake/model-two",
            "--json",
        ],
        None,
        &env,
    );
    let json = stdout_json(&output);
    assert_eq!(output.status.code(), Some(0), "{json}");
    assert_eq!(json["ok"], true);
    assert_eq!(json["triage"]["model"], "fake/model-two");

    let argv = std::fs::read_to_string(&argv_file).expect("runner argv log");
    assert!(
        argv.lines().any(|arg| arg == "fake/model-two"),
        "runner argv did not carry the --model value: {argv}"
    );
}

// TC-211 / FR-1731, FR-2317: a configured Cursor model reaches cursor-agent's
// real argv and triage, and an explicit --model still wins.
#[cfg(unix)]
#[test]
fn tc_211_cursor_config_model_reaches_runner() {
    use std::os::unix::fs::PermissionsExt;

    let sandbox = Sandbox::new(
        r#"[graph]
enabled = false

[cursor]
protocol = "legacy"

[runners.cursor]
model = "claude-sonnet-5-5-high"
"#,
    );
    let bin = sandbox.root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script_path = bin.join("cursor-agent");
    let argv_log = sandbox.root.join("cursor-argv.log");
    let script = r#"#!/bin/sh
SESS="sess-211-$$"
printf '%s\n' "$*" >> "__LOG__"
if read -r line; then
    echo '{"type":"assistant","session_id":"'"$SESS"'","message":{"content":[{"type":"text","text":"OK"}]}}'
    echo '{"type":"result","subtype":"success","is_error":false,"result":"OK","session_id":"'"$SESS"'"}'
    exit 0
fi
exit 1
"#
    .replace("__LOG__", &argv_log.display().to_string());
    std::fs::write(&script_path, script).unwrap();
    std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let env = [("DMUXAI_CURSOR_BIN", script_path.as_os_str().to_os_string())];

    let configured =
        sandbox.run_in_env(&["run", "hello", "--agent", "cursor", "--json"], None, &env);
    let json = stdout_json(&configured);
    assert_eq!(configured.status.code(), Some(0), "{json}");
    assert_eq!(json["ok"], true);
    assert_eq!(json["triage"]["model"], "claude-sonnet-5-5-high");

    let argv = std::fs::read_to_string(&argv_log).expect("cursor argv log");
    assert!(
        argv.split_whitespace()
            .collect::<Vec<_>>()
            .windows(2)
            .any(|args| args == ["--model", "claude-sonnet-5-5-high"]),
        "configured model did not reach cursor argv: {argv}"
    );

    let explicit = sandbox.run_in_env(
        &[
            "run", "hello", "--agent", "cursor", "--model", "grok-4.7", "--json",
        ],
        None,
        &env,
    );
    let json = stdout_json(&explicit);
    assert_eq!(explicit.status.code(), Some(0), "{json}");
    assert_eq!(json["triage"]["model"], "grok-4.7");

    let argv = std::fs::read_to_string(&argv_log).expect("cursor argv log");
    let last = argv.lines().last().unwrap_or_default();
    assert!(
        last.split_whitespace()
            .collect::<Vec<_>>()
            .windows(2)
            .any(|args| args == ["--model", "grok-4.7"]),
        "--model did not override the configured Cursor model: {argv}"
    );
}

// TC-761 / FR-761, NFR-760, TC-1813 / FR-1813: a headless run prints exactly one JSON object
// with the agent text and exits 0; a failing agent exits 1 with ok=false.
#[cfg(unix)]
#[test]
fn tc_1813_headless_run_json_success_and_failure() {
    let ok = Sandbox::new(&fake_agent_config("jsonl", None));
    let output = ok.run(&["run", "hello", "world", "--agent", "fake", "--json"]);
    let json = stdout_json(&output);
    assert_eq!(output.status.code(), Some(0), "{json}");
    assert_eq!(json["ok"], true);
    assert_eq!(json["exit_code"], 0);
    assert_eq!(json["agent"], "fake");
    assert!(
        json["text"].as_str().unwrap().contains("echo:hello world"),
        "{json}"
    );
    assert!(
        json["events"]["last_seq"].as_u64().unwrap()
            >= json["events"]["first_seq"].as_u64().unwrap()
    );

    // Plain mode prints the text only.
    let plain = ok.run(&["run", "again", "--agent", "fake"]);
    assert_eq!(plain.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&plain.stdout).contains("echo:again"));

    // `run -` reads the prompt from stdin; empty stdin is a usage error.
    let piped = ok.run_with_stdin(
        &["run", "-", "--agent", "fake", "--json"],
        Some("from stdin\n"),
    );
    let json = stdout_json(&piped);
    assert_eq!(piped.status.code(), Some(0), "{json}");
    assert!(
        json["text"].as_str().unwrap().contains("echo:from stdin"),
        "{json}"
    );
    let empty = ok.run_with_stdin(&["run", "-", "--agent", "fake", "--json"], Some(""));
    assert_eq!(empty.status.code(), Some(2));

    let failing = Sandbox::new(&fake_agent_config("error", None));
    let output = failing.run(&["run", "x", "--agent", "fake", "--json"]);
    let json = stdout_json(&output);
    assert_eq!(output.status.code(), Some(1), "{json}");
    assert_eq!(json["ok"], false);
    assert!(
        json["error"].as_str().is_some_and(|e| !e.is_empty()),
        "{json}"
    );
}

/// Two custom fake agents in one workspace config: `first` fails with a
/// provider error that triggers the runner fallback, `second` answers.
/// `[runners.first]` names the handover target.
fn fallback_agent_config() -> String {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("fake-agent.sh");
    let fixture = fixture.display().to_string().replace('\\', "/");
    format!(
        r#"[graph]
enabled = false
[[agents.custom]]
name = "first"
command = ["sh", "{fixture}", "rate-limit", "{{prompt}}"]
prompt_via = "arg"
output = "jsonl"
text_path = "/part/text"
text_when = {{ path = "/type", equals = "text" }}
error_path = "/error/message"
timeout_secs = 30
[[agents.custom]]
name = "second"
command = ["sh", "{fixture}", "jsonl", "{{prompt}}"]
prompt_via = "arg"
output = "jsonl"
text_path = "/part/text"
text_when = {{ path = "/type", equals = "text" }}
error_path = "/error/message"
timeout_secs = 30
[runners.first]
fallback = ["second"]
"#,
        fixture = fixture,
    )
}

// TC-2136 / FR-2119, FR-2134: a headless run whose runner fails with a
// provider error hands the turn to the next runner of the chain. The JSON
// output has one fallback record, and the text is the second runner's answer
// only (the failed runner's partial output stays in `messages`).
#[cfg(unix)]
#[test]
fn tc_2136_cli_fallback_handover_uses_the_second_agent() {
    let sandbox = Sandbox::new(&fallback_agent_config());
    let output = sandbox.run(&["run", "hi", "--agent", "first", "--json"]);
    let json = stdout_json(&output);
    assert_eq!(output.status.code(), Some(0), "{json}");
    assert_eq!(json["ok"], true, "{json}");

    let fallbacks = json["fallbacks"]
        .as_array()
        .unwrap_or_else(|| panic!("fallbacks array missing: {json}"));
    assert_eq!(fallbacks.len(), 1, "{json}");
    assert_eq!(fallbacks[0]["from_runner"], "first", "{json}");
    assert_eq!(fallbacks[0]["to_runner"], "second", "{json}");

    let text = json["text"].as_str().unwrap_or_default();
    assert!(
        text.contains("echo:"),
        "the answer must come from the second runner: {json}"
    );
    assert!(
        !text.contains("partial from the failed runner"),
        "the failed runner's partial output must not be the answer: {json}"
    );
}

// TC-762 / FR-761, NFR-762: allowed_runners is enforced and unknown agents
// are reported with their own exit codes.
#[test]
fn headless_run_respects_allowed_runners() {
    let sandbox = Sandbox::new(&fake_agent_config("jsonl", Some(r#""fake""#)));
    let output = sandbox.run(&["run", "x", "--agent", "agy", "--json"]);
    let json = stdout_json(&output);
    assert_eq!(output.status.code(), Some(5), "{json}");
    assert_eq!(json["ok"], false);
    assert!(json["error"].as_str().unwrap().contains("allowed_runners"));

    let output = sandbox.run(&["run", "x", "--agent", "nobody", "--json"]);
    let json = stdout_json(&output);
    assert_eq!(output.status.code(), Some(3), "{json}");

    let usage = sandbox.run(&["run", "x", "--agent", "fake", "--graph"]);
    assert_eq!(usage.status.code(), Some(2));
}

// TC-1768 / FR-1768: explicit --agent CLI run emits only agent events, no graph or node events.
#[cfg(unix)]
#[test]
fn tc_1768_cli_run_agent_emits_no_graph_events() {
    let sandbox = Sandbox::new(&fake_agent_config("jsonl", None));
    let output = sandbox.run(&["run", "hi", "--agent", "fake", "--json"]);
    let json = stdout_json(&output);
    assert_eq!(output.status.code(), Some(0), "{json}");
    assert!(
        json["graph_id"].is_null(),
        "graph_id must be null for direct agent run, got: {json}"
    );
    assert_eq!(json["ok"], true);

    let events_output = sandbox.run(&["events", "--json"]);
    assert_eq!(events_output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&events_output.stdout);
    let mut saw_agent_event = false;
    for line in stdout.lines() {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
            let kind = v["kind"].as_str().unwrap_or_default();
            assert_ne!(kind, "graph", "unexpected graph event: {line}");
            assert_ne!(kind, "node", "unexpected node event: {line}");
            if kind == "agent" {
                saw_agent_event = true;
            }
        }
    }
    assert!(
        saw_agent_event,
        "expected at least one agent event in: {stdout}"
    );
}

// TC-1777 / FR-1777: dmuxai run hi --agent fake --json --progress -> stderr has
// at least a started and a completed progress JSON line, stdout is exactly one
// JSON object; without --progress stderr has no progress lines.
#[cfg(unix)]
#[test]
fn tc_1777_cli_progress_lines_before_final_json() {
    let sandbox = Sandbox::new(&fake_agent_config("jsonl", None));
    let output = sandbox.run(&["run", "hi", "--agent", "fake", "--json", "--progress"]);
    assert_eq!(output.status.code(), Some(0));

    // stdout is exactly one JSON object
    let json = stdout_json(&output);
    assert_eq!(json["ok"], true);
    assert_eq!(json["agent"], "fake");

    // stderr has at least started and completed progress lines
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut saw_started = false;
    let mut saw_completed = false;
    for line in stderr.lines() {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(line)
            && v["type"] == "progress"
        {
            if v["kind"] == "started" {
                saw_started = true;
            }
            if v["kind"] == "completed" {
                saw_completed = true;
            }
        }
    }
    assert!(
        saw_started,
        "expected started progress line in stderr: {stderr}"
    );
    assert!(
        saw_completed,
        "expected completed progress line in stderr: {stderr}"
    );

    // Without --progress stderr has no progress lines
    let plain_output = sandbox.run(&["run", "hi", "--agent", "fake", "--json"]);
    assert_eq!(plain_output.status.code(), Some(0));
    let plain_stderr = String::from_utf8_lossy(&plain_output.stderr);
    for line in plain_stderr.lines() {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
            assert_ne!(
                v["type"], "progress",
                "unexpected progress line without --progress: {line}"
            );
        }
    }
}

// TC-2430 / FR-2430: a JSONL custom runner that prints a tool line produces a
// `tool` progress line besides started/completed.
#[cfg(unix)]
#[test]
fn tc_2430_cli_progress_emits_tool_line_for_jsonl_runner() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("fake-agent.sh");
    let config = format!(
        r#"[graph]
enabled = false

[[agents.custom]]
name = "fake"
command = ["sh", "{fixture}", "jsonl_tool", "{{prompt}}"]
prompt_via = "arg"
output = "jsonl"
text_path = "/part/text"
text_when = {{ path = "/type", equals = "text" }}
error_path = "/error/message"
tool_when = {{ path = "/type", equals = "tool_use" }}
tool_name_path = "/part/tool"
tool_title_path = "/part/state/title"
timeout_secs = 30
"#,
        fixture = fixture.display().to_string().replace('\\', "/"),
    );
    let sandbox = Sandbox::new(&config);
    let output = sandbox.run(&["run", "hi", "--agent", "fake", "--json", "--progress"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout_json(&output)["ok"], true);

    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut saw_tool = false;
    for line in stderr.lines() {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(line)
            && v["type"] == "progress"
            && v["kind"] == "tool"
        {
            saw_tool = true;
            let summary = v["summary"].as_str().unwrap_or_default();
            assert!(summary.contains("read"), "tool summary: {summary}");
        }
    }
    assert!(
        saw_tool,
        "expected at least one tool progress line in stderr: {stderr}"
    );
}

// TC-763 / FR-762 / TC-1811 / FR-1811: todo add, list and run without a TUI.
// The fixture is a POSIX shell script (same as src/agent/custom.rs tests).
#[cfg(unix)]
#[test]
fn tc_763_1811_todo_cli_add_list_run() {
    let sandbox = Sandbox::new(&fake_agent_config("jsonl", None));
    let added = sandbox.run(&[
        "todo",
        "add",
        "Write",
        "the",
        "docs",
        "--body",
        "API section",
        "--json",
    ]);
    assert_eq!(added.status.code(), Some(0));
    let todo = stdout_json(&added);
    assert_eq!(todo["title"], "Write the docs");
    assert_eq!(todo["body"], "API section");
    assert_eq!(todo["status"], "open");

    // The fake agent echoes its prompt inside a JSON string, so the to-do it
    // runs has a single-line prompt (no body).
    let runnable = stdout_json(&sandbox.run(&["todo", "add", "Echo", "me", "--json"]));
    let id = runnable["id"].as_str().unwrap().to_owned();

    let listed = sandbox.run(&["todo", "list", "--status", "open", "--json"]);
    assert_eq!(listed.status.code(), Some(0));
    let list = stdout_json(&listed);
    assert_eq!(list.as_array().unwrap().len(), 2);

    let missing = sandbox.run(&["todo", "run", "no-such-id", "--agent", "fake", "--json"]);
    assert_eq!(
        missing.status.code(),
        Some(3),
        "{}",
        String::from_utf8_lossy(&missing.stdout)
    );

    let empty = sandbox.run(&["todo", "add", "--json"]);
    assert_eq!(empty.status.code(), Some(2));

    if cfg!(unix) {
        let ran = sandbox.run(&["todo", "run", &id, "--agent", "fake", "--json"]);
        let json = stdout_json(&ran);
        assert_eq!(ran.status.code(), Some(0), "{json}");
        assert_eq!(json["todo"]["status"], "done", "{json}");
        let done = stdout_json(&sandbox.run(&["todo", "list", "--status", "done", "--json"]));
        assert_eq!(done.as_array().unwrap().len(), 1);
    }
}

// TC-764 / FR-763 / TC-1812 / FR-1812: status JSON carries every contract key.
#[test]
fn tc_764_1812_status_json_has_contract_keys() {
    let sandbox = Sandbox::new(&fake_agent_config("jsonl", Some(r#""fake", "agy""#)));
    let output = sandbox.run(&["status", "--json"]);
    assert_eq!(output.status.code(), Some(0));
    let json = stdout_json(&output);
    for key in [
        "workspace",
        "version",
        "agents",
        "allowed_runners",
        "graph_enabled",
        "todos",
        "last_graph",
        "events",
        "dashboard",
        "warnings",
    ] {
        assert!(json.get(key).is_some(), "missing {key}: {json}");
    }
    let agents = json["agents"].as_array().unwrap();
    let fake = agents.iter().find(|a| a["id"] == "fake").unwrap();
    assert_eq!(fake["allowed"], true);
    let cursor = agents
        .iter()
        .find(|a| a["id"] == dmuxai::runner_id::CURSOR_RUNNER_ID)
        .unwrap();
    assert_eq!(cursor["allowed"], false);
    assert_eq!(json["events"]["last_seq"], 0);
    assert!(json["dashboard"].is_null());
}

// TC-765 / FR-764, NFR-760: events --since prints later events as JSON lines
// and skips malformed lines.
#[test]
fn events_cli_since_json() {
    let sandbox = Sandbox::new("[graph]\nenabled = false\n");
    let dir = sandbox.workspace.join(".dmuxai");
    std::fs::create_dir_all(&dir).unwrap();
    let line = |seq: u64, to: &str| {
        format!(
            r#"{{"v":1,"seq":{seq},"ts":"2026-10-17T00:00:00.000Z","ts_ms":0,"workspace":"/w","kind":"agent","task":null,"todo":null,"node":null,"runner":"fake","model":null,"from_state":null,"to_state":"{to}","message":null}}"#
        )
    };
    let contents = format!(
        "{}\n{}\nnot json\n{}\n",
        line(1, "pending"),
        line(2, "started"),
        line(3, "completed")
    );
    std::fs::write(dir.join("events.jsonl"), contents).unwrap();

    let output = sandbox.run(&["events", "--since", "1", "--json"]);
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let seqs: Vec<u64> = stdout
        .lines()
        .map(|l| {
            serde_json::from_str::<Value>(l).unwrap()["seq"]
                .as_u64()
                .unwrap()
        })
        .collect();
    assert_eq!(seqs, [2, 3]);

    let limited = sandbox.run(&["events", "--limit", "1", "--json"]);
    assert_eq!(String::from_utf8_lossy(&limited.stdout).lines().count(), 1);

    let status = stdout_json(&sandbox.run(&["status", "--json"]));
    assert_eq!(status["events"]["last_seq"], 3);
}

// TC-811 / FR-810, FR-813: a fresh install (no dmuxai.toml) with opencode on
// PATH lists the built-in opencode runner, and it is not in the graph runner
// set while allowed_runners is unset. Without opencode it is not listed.
#[cfg(unix)]
#[test]
fn tc_811_fresh_install_lists_opencode() {
    let sandbox = Sandbox::bare();
    let bin = fake_opencode(&sandbox.root);
    let with_opencode = [("PATH", path_with(&bin))];
    let output = sandbox.run_in_env(&["status", "--json"], None, &with_opencode);
    assert_eq!(output.status.code(), Some(0));
    let json = stdout_json(&output);
    assert_eq!(json["allowed_runners"], Value::Null, "{json}");
    let agents = json["agents"].as_array().unwrap();
    let opencode = agents
        .iter()
        .find(|agent| agent["id"] == "opencode")
        .unwrap_or_else(|| panic!("opencode missing: {json}"));
    assert_eq!(opencode["allowed"], true, "{json}");
    assert_eq!(opencode["graph_allowed"], false, "{json}");
    let cursor = agents
        .iter()
        .find(|agent| agent["id"] == dmuxai::runner_id::CURSOR_RUNNER_ID)
        .unwrap();
    assert_eq!(cursor["allowed"], true);

    let empty_path = [("PATH", OsString::new())];
    let json = stdout_json(&sandbox.run_in_env(&["status", "--json"], None, &empty_path));
    let agents = json["agents"].as_array().unwrap();
    assert!(
        agents.iter().all(|agent| agent["id"] != "opencode"),
        "{json}"
    );
}

// TC-2450 / FR-2450, FR-2451: `-C <target>` makes the built-in opencode runner
// run with the target workspace as both its actual cwd and its inherited PWD.
// The caller cwd (Sandbox::workspace) differs from the target on purpose.
#[cfg(target_os = "linux")]
#[test]
fn tc_2450_opencode_run_uses_the_workspace_cwd_and_pwd() {
    let sandbox = Sandbox::bare();
    let target = sandbox.root.join("target-ws");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(
        target.join("dmuxai.toml"),
        dmuxai::settings::WORKFLOW_SPEC_FIRST_OFF_TOML,
    )
    .unwrap();
    let target_arg = target.to_str().unwrap();
    let target_canonical = std::fs::canonicalize(&target).unwrap();
    let expected = target_canonical.display().to_string();

    let bin = fake_opencode_reporting_inherited_pwd(&sandbox.root);
    let env = [("PATH", path_with(&bin))];
    let output = sandbox.run_in_env(
        &[
            "-C", target_arg, "run", "hi", "--agent", "opencode", "--json",
        ],
        None,
        &env,
    );
    let json = stdout_json(&output);
    assert_eq!(output.status.code(), Some(0), "{json}");
    let text = json["text"].as_str().unwrap_or_default();
    assert!(
        text.contains(&format!("pwd={expected}")),
        "opencode cwd was not the target workspace: {json}"
    );
    assert!(
        text.contains(&format!("env={expected}")),
        "opencode inherited PWD was not the target workspace: {json}"
    );
}

// TC-891 / FR-890, FR-899: a fresh install with grok on PATH lists it and marks
// it not graph-allowed. An empty PATH and a home without ~/.grok/bin/grok drops it.
#[cfg(unix)]
#[test]
fn tc_891_fresh_install_lists_grok() {
    let sandbox = Sandbox::bare();
    let bin = fake_grok(&sandbox.root);
    let with_grok = [("PATH", path_with(&bin))];
    let output = sandbox.run_in_env(&["status", "--json"], None, &with_grok);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = stdout_json(&output);
    let agents = json["agents"].as_array().unwrap();
    let grok = agents
        .iter()
        .find(|agent| agent["id"] == "grok")
        .unwrap_or_else(|| panic!("grok missing: {json}"));
    assert_eq!(grok["allowed"], true, "{json}");
    assert_eq!(grok["graph_allowed"], false, "{json}");
    let cursor = agents
        .iter()
        .find(|agent| agent["id"] == dmuxai::runner_id::CURSOR_RUNNER_ID)
        .unwrap();
    assert_eq!(cursor["allowed"], true);

    let empty_path = [("PATH", OsString::new())];
    let json = stdout_json(&sandbox.run_in_env(&["status", "--json"], None, &empty_path));
    let agents = json["agents"].as_array().unwrap();
    assert!(agents.iter().all(|agent| agent["id"] != "grok"), "{json}");
}

// TC-2839 / FR-2838: status allowed matches headless run admission, graph_allowed reflects graph policy (CLI)
#[cfg(unix)]
#[test]
fn tc_2839_status_allowed_matches_headless_run_cli() {
    // 1. Unset allowed_runners (no config)
    let sandbox = Sandbox::bare();
    let json = stdout_json(&sandbox.run(&["status", "--json"]));
    assert_eq!(json["allowed_runners"], Value::Null);
    let agents = json["agents"].as_array().unwrap();
    for agent in agents {
        assert_eq!(
            agent["allowed"], true,
            "all runners allowed when unset: {agent}"
        );
    }
    let cursor = agents
        .iter()
        .find(|a| a["id"] == dmuxai::runner_id::CURSOR_RUNNER_ID)
        .unwrap();
    assert_eq!(cursor["allowed"], true);
    assert_eq!(cursor["graph_allowed"], true);
    let agy = agents.iter().find(|a| a["id"] == "agy").unwrap();
    assert_eq!(agy["allowed"], true);
    assert_eq!(agy["graph_allowed"], true);

    // 2. Set allowed_runners = ["agy"]
    let sandbox_agy = Sandbox::bare();
    std::fs::write(
        sandbox_agy.workspace.join("dmuxai.toml"),
        "[graph]\nallowed_runners = [\"agy\"]\n",
    )
    .unwrap();
    let json_agy = stdout_json(&sandbox_agy.run(&["status", "--json"]));
    let agents_agy = json_agy["agents"].as_array().unwrap();
    let cursor_agy = agents_agy
        .iter()
        .find(|a| a["id"] == dmuxai::runner_id::CURSOR_RUNNER_ID)
        .unwrap();
    assert_eq!(cursor_agy["allowed"], false);
    assert_eq!(cursor_agy["graph_allowed"], false);
    let agy_agy = agents_agy.iter().find(|a| a["id"] == "agy").unwrap();
    assert_eq!(agy_agy["allowed"], true);
    assert_eq!(agy_agy["graph_allowed"], true);

    // 3. Empty allowed_runners = []
    let sandbox_empty = Sandbox::bare();
    std::fs::write(
        sandbox_empty.workspace.join("dmuxai.toml"),
        "[graph]\nallowed_runners = []\n",
    )
    .unwrap();
    let json_empty = stdout_json(&sandbox_empty.run(&["status", "--json"]));
    let agents_empty = json_empty["agents"].as_array().unwrap();
    for agent in agents_empty {
        assert_eq!(agent["allowed"], false);
        assert_eq!(agent["graph_allowed"], false);
    }
    let cursor_empty = agents_empty
        .iter()
        .find(|a| a["id"] == dmuxai::runner_id::CURSOR_RUNNER_ID)
        .unwrap();
    assert_eq!(cursor_empty["allowed"], false);
    assert_eq!(cursor_empty["graph_allowed"], false);
    let agy_empty = agents_empty.iter().find(|a| a["id"] == "agy").unwrap();
    assert_eq!(agy_empty["allowed"], false);
    assert_eq!(agy_empty["graph_allowed"], false);
}

/// Writes a fake `grok` executable. Registration only checks that the file exists.
#[cfg(unix)]
fn fake_grok(root: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = bin.join("grok");
    std::fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

// TC-813 / FR-814: `init` writes the starter file, the file parses cleanly, a
// second run is refused without --force, and --workspace writes the workspace.
#[cfg(unix)]
#[test]
fn tc_813_init_writes_starter_config() {
    let sandbox = Sandbox::bare();
    let bin = fake_opencode(&sandbox.root);
    let env = [("PATH", path_with(&bin))];
    let user_config = sandbox.root.join("cfg").join("dmuxai").join("dmuxai.toml");

    let first = sandbox.run_in_env(&["init"], None, &env);
    let stderr = String::from_utf8_lossy(&first.stderr).into_owned();
    assert_eq!(first.status.code(), Some(0), "{stderr}");
    let stdout = String::from_utf8_lossy(&first.stdout).into_owned();
    assert!(
        stdout.contains(&user_config.display().to_string()),
        "{stdout}"
    );
    assert!(stdout.contains("opencode"), "detected runners: {stdout}");

    let text = std::fs::read_to_string(&user_config).unwrap();
    for key in [
        "[theme]",
        "[routing]",
        "[graph]",
        "[cursor]",
        "[agents]",
        "builtin_opencode",
        "# [[agents.custom]]",
    ] {
        assert!(text.contains(key), "missing {key}");
    }
    // The starter parses cleanly: no config warnings, and the built-in runner
    // is still registered from PATH. Cursor sandbox may add its own warning
    // when enforcement is unverified (FR-5052).
    let status = stdout_json(&sandbox.run_in_env(&["status", "--json"], None, &env));
    let warnings = status["warnings"].as_array().expect("warnings");
    assert!(
        warnings.iter().all(|item| item
            .as_str()
            .is_some_and(|text| text.contains("Cursor sandbox"))),
        "{status}"
    );
    let listed = status["agents"]
        .as_array()
        .unwrap()
        .iter()
        .any(|agent| agent["id"] == "opencode");
    assert!(listed, "{status}");

    let again = sandbox.run_in_env(&["init"], None, &env);
    assert_ne!(again.status.code(), Some(0));
    let refusal = String::from_utf8_lossy(&again.stderr);
    assert!(refusal.contains("--force"), "{refusal}");

    let forced = sandbox.run_in_env(&["init", "--force"], None, &env);
    assert_eq!(forced.status.code(), Some(0));

    let workspace = sandbox.run_in_env(&["init", "--workspace"], None, &env);
    assert_eq!(workspace.status.code(), Some(0));
    assert!(sandbox.workspace.join("dmuxai.toml").is_file());
}

// TC-1675 / FR-1675: --config and DMUXAI_CONFIG select the config file.
#[cfg(unix)]
#[test]
fn tc_1675_config_flag_and_env_select_config_file() {
    let off = dmuxai::settings::WORKFLOW_SPEC_FIRST_OFF_TOML;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let flag_cfg = root.join("flag.toml");
    let env_cfg = root.join("env.toml");
    std::fs::write(
        &flag_cfg,
        format!(
            r#"{off}[[agents.custom]]
name = "fakeflag"
command = ["sh", "-c", "cat >/dev/null; echo ok"]
prompt_via = "stdin"
"#,
            off = off
        ),
    )
    .unwrap();
    std::fs::write(
        &env_cfg,
        format!(
            r#"{off}[[agents.custom]]
name = "fakeenv"
command = ["sh", "-c", "cat >/dev/null; echo ok"]
prompt_via = "stdin"
"#,
            off = off
        ),
    )
    .unwrap();

    // Each sub-case uses a fresh sandbox (workspace and state dir).
    // Reusing state across configs that define different agents triggers a known bug
    // (#145: restoring conversation referencing a no-longer-configured custom agent panics).

    // Sub-case 1: --config flag selects the file (XDG_CONFIG_HOME stays empty).
    let sandbox_flag = Sandbox::bare();
    let out = sandbox_flag.run_in_env(
        &[
            "--config",
            flag_cfg.to_str().unwrap(),
            "run",
            "--agent",
            "fakeflag",
            "--json",
            "hi",
        ],
        None,
        &[("DMUXAI_CONFIG", std::ffi::OsString::new())],
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}\nstdout: {}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    let json = stdout_json(&out);
    assert_eq!(json["agent"], "fakeflag");
    assert!(json["text"].as_str().unwrap().contains("ok"));

    // Sub-case 2: DMUXAI_CONFIG env var alone selects the file.
    let sandbox_env = Sandbox::bare();
    let out = sandbox_env.run_in_env(
        &["run", "--agent", "fakeenv", "--json", "hi"],
        None,
        &[("DMUXAI_CONFIG", env_cfg.clone().into_os_string())],
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}\nstdout: {}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    let json = stdout_json(&out);
    assert_eq!(json["agent"], "fakeenv");
    assert!(json["text"].as_str().unwrap().contains("ok"));

    // Sub-case 3: --config wins over DMUXAI_CONFIG when both are set.
    let sandbox_both = Sandbox::bare();
    let out = sandbox_both.run_in_env(
        &[
            "--config",
            flag_cfg.to_str().unwrap(),
            "run",
            "--agent",
            "fakeflag",
            "--json",
            "hi",
        ],
        None,
        &[("DMUXAI_CONFIG", env_cfg.into_os_string())],
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}\nstdout: {}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    let json = stdout_json(&out);
    assert_eq!(json["agent"], "fakeflag");
}

// TC-1676 / FR-1676: missing config file exits 2.
#[cfg(unix)]
#[test]
fn tc_1676_missing_config_file_exits_2() {
    let sandbox = Sandbox::bare();

    let out = sandbox.run_in_env(
        &["--config", "/nonexistent/x.toml", "status"],
        None,
        &[("DMUXAI_CONFIG", std::ffi::OsString::new())],
    );
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("config file not found"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let out = sandbox.run_in_env(
        &["status"],
        None,
        &[(
            "DMUXAI_CONFIG",
            std::ffi::OsString::from("/nonexistent/x.toml"),
        )],
    );
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("config file not found"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

// TC-1677 / FR-1677: child env policy snapshot.
#[cfg(unix)]
#[test]
fn tc_1677_child_env_policy_snapshot() {
    let off = dmuxai::settings::WORKFLOW_SPEC_FIRST_OFF_TOML;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cfg = root.join("env.toml");
    std::fs::write(
        &cfg,
        format!(
            r#"{off}[[agents.custom]]
name = "envprobe"
command = ["sh", "-c", "env"]
"#,
            off = off
        ),
    )
    .unwrap();
    let xdg = root.join("xdg");
    let home = root.join("home");
    std::fs::create_dir_all(&xdg).unwrap();
    std::fs::create_dir_all(&home).unwrap();

    let sandbox = Sandbox::bare();
    let out = sandbox.run_in_env(
        &[
            "--config",
            cfg.to_str().unwrap(),
            "run",
            "--agent",
            "envprobe",
            "--json",
            "hi",
        ],
        None,
        &[
            ("DMUXAI_CONFIG", std::ffi::OsString::new()),
            ("DMUXAI_WEB_TOKEN", std::ffi::OsString::from("secret-x")),
            (
                "DMUXAI_MCP_CONFIG",
                std::ffi::OsString::from("/tmp/leak.json"),
            ),
            ("XDG_CONFIG_HOME", xdg.clone().into_os_string()),
            ("HOME", home.clone().into_os_string()),
        ],
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json = stdout_json(&out);
    let text = json["text"].as_str().unwrap();
    assert!(!text.contains("DMUXAI_WEB_TOKEN"), "{text}");
    assert!(!text.contains("DMUXAI_MCP_CONFIG"), "{text}");
    assert!(!text.contains("DMUXAI_CONFIG"), "{text}");
    assert!(
        text.contains(&format!("XDG_CONFIG_HOME={}", xdg.display())),
        "{text}"
    );
    assert!(text.contains(&format!("HOME={}", home.display())), "{text}");
}

#[cfg(unix)]
fn pid_alive(pid: u32) -> bool {
    let alive = std::process::Command::new("kill")
        .arg("-0")
        .arg(pid.to_string())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !alive {
        return false;
    }
    #[cfg(target_os = "linux")]
    if let Ok(content) = std::fs::read_to_string(format!("/proc/{pid}/status"))
        && content.lines().any(|l| l.starts_with("State:\tZ"))
    {
        return false;
    }
    true
}

#[cfg(unix)]
fn assert_stop_signal_cancels_run(signal: &str) {
    use std::io::Read;
    use std::time::{Duration, Instant};

    let sandbox = Sandbox::new(&fake_agent_config("pidsleep", None));
    let pidfile = sandbox.root.join("pids.txt");
    let env_refs: Vec<(&str, OsString)> =
        vec![("FAKE_AGENT_PIDFILE", pidfile.as_os_str().to_os_string())];
    let mut child = sandbox.spawn_in_env(&["run", "hello", "--agent", "fake", "--json"], &env_refs);
    let stdout_pipe = child.stdout.take().unwrap();
    let dmuxai_pid = child.id();

    // Poll until pidfile has 2 pids.
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut pids: Vec<u32> = Vec::new();
    while Instant::now() < deadline {
        if let Ok(content) = std::fs::read_to_string(&pidfile) {
            let parsed: Vec<u32> = content
                .lines()
                .filter_map(|l| l.trim().parse::<u32>().ok())
                .collect();
            if parsed.len() >= 2 {
                pids = parsed;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(pids.len() >= 2, "pidfile did not contain 2 pids: {pids:?}");

    // Send signal.
    let _ = std::process::Command::new("kill")
        .arg(signal)
        .arg(dmuxai_pid.to_string())
        .status();

    // Wait with 30s deadline.
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() < Duration::from_secs(30) => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("dmuxai did not exit within 30s");
            }
            Err(e) => panic!("wait error: {e}"),
        }
    };
    assert_eq!(status.code(), Some(130));

    // Read stdout.
    let mut buf = String::new();
    let mut stdout_pipe = stdout_pipe;
    let _ = stdout_pipe.read_to_string(&mut buf);
    let json: Value = serde_json::from_str(buf.trim())
        .unwrap_or_else(|e| panic!("stdout not one JSON object ({e}): {buf}"));
    assert_eq!(json["exit_code"], 130);

    // events.jsonl contains cancelled.
    let events_path = sandbox.workspace.join(".dmuxai").join("events.jsonl");
    let mut saw_cancelled = false;
    if let Ok(content) = std::fs::read_to_string(&events_path) {
        for line in content.lines() {
            if let Ok(v) = serde_json::from_str::<Value>(line)
                && (v["to_state"] == "cancelled" || v["kind"] == "cancelled")
            {
                saw_cancelled = true;
            }
        }
    }
    assert!(saw_cancelled, "no cancelled event in events.jsonl");

    // Both pids gone within 5s.
    for pid in pids {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if !pid_alive(pid) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(!pid_alive(pid), "pid {pid} still alive");
    }
}

#[cfg(unix)]
#[test]
fn tc_1790_sigterm_cancels_headless_run_and_reaps_runner() {
    assert_stop_signal_cancels_run("-TERM");
}

#[cfg(unix)]
#[test]
fn tc_1791_sighup_cancels_headless_run_and_reaps_runner() {
    assert_stop_signal_cancels_run("-HUP");
}

// TC-2832 / FR-2832: models --agent nope --json exits 3 with structured JSON error
#[cfg(unix)]
#[test]
fn tc_2832_models_unknown_agent_exits_3() {
    let sandbox = Sandbox::bare();
    let output = sandbox.run(&["models", "--agent", "nope", "--json"]);
    assert_eq!(output.status.code(), Some(3));
    let json = stdout_json(&output);
    assert_eq!(json["ok"], false);
    assert_eq!(json["exit_code"], 3);
    assert!(
        json["error"]
            .as_str()
            .is_some_and(|e| e.contains("unknown agent 'nope'") && e.contains("cursor-agent"))
    );
    assert_eq!(json["error_kind"], Value::Null);
}

// TC-2831 / FR-2831: runners --json does not spawn provider processes
#[cfg(unix)]
#[test]
fn tc_2831_runners_spawns_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::bare();
    let bin = sandbox.root.join("fake-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let marker = sandbox.root.join("marker.txt");
    let script_content = format!("#!/bin/sh\ntouch \"{}\"\nexit 0\n", marker.display());

    for name in ["agy", "grok"] {
        let path = bin.join(name);
        std::fs::write(&path, &script_content).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let env = [("PATH", path_with(&bin))];
    let output = sandbox.run_in_env(&["runners", "--json"], None, &env);
    assert_eq!(output.status.code(), Some(0));
    assert!(
        !marker.exists(),
        "runners command must not spawn provider processes"
    );

    let runners_json = stdout_json(&output);
    assert_eq!(runners_json["ok"], true);
    let runners = runners_json["runners"].as_array().expect("runners array");

    let status_output = sandbox.run_in_env(&["status", "--json"], None, &env);
    let status_json = stdout_json(&status_output);
    let agents = status_json["agents"].as_array().expect("agents array");

    let runners_order: Vec<&str> = runners.iter().map(|r| r["id"].as_str().unwrap()).collect();
    let status_order: Vec<&str> = agents.iter().map(|a| a["id"].as_str().unwrap()).collect();
    assert_eq!(
        runners_order, status_order,
        "agents order must match status --json"
    );

    let agy = runners
        .iter()
        .find(|r| r["id"] == "agy")
        .expect("agy runner");
    assert_eq!(
        agy["installed"], true,
        "fake agy on PATH must report installed: true"
    );
}

// TC-5053 / FR-5052: CLI runners and status show Cursor sandbox status.
#[test]
fn tc_5053_cli_runners_and_status_show_cursor_sandbox() {
    let sandbox = Sandbox::bare();
    let env = [(
        "DMUXAI_CURSOR_SANDBOX",
        std::ffi::OsString::from("degraded"),
    )];
    let runners = sandbox.run_in_env(&["runners", "--json"], None, &env);
    assert_eq!(runners.status.code(), Some(0));
    let runners_json = stdout_json(&runners);
    let cursor = runners_json["runners"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "cursor-agent")
        .expect("cursor-agent");
    assert_eq!(cursor["sandbox"], "degraded");
    assert!(
        cursor["sandbox_warning"]
            .as_str()
            .is_some_and(|text| text.contains("Cursor sandbox"))
    );

    let status_rows = sandbox.run_in_env(&["runners", "status", "--json"], None, &env);
    assert_eq!(status_rows.status.code(), Some(0));
    let status_json = stdout_json(&status_rows);
    let cursor_status = status_json["runners"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "cursor-agent")
        .expect("cursor-agent status");
    assert_eq!(cursor_status["sandbox"], "degraded");

    let workspace_status = sandbox.run_in_env(&["status", "--json"], None, &env);
    assert_eq!(workspace_status.status.code(), Some(0));
    let workspace_json = stdout_json(&workspace_status);
    let warnings = workspace_json["warnings"].as_array().expect("warnings");
    assert!(
        warnings.iter().any(|item| item
            .as_str()
            .is_some_and(|text| text.contains("Cursor sandbox"))),
        "{warnings:?}"
    );
}

// TC-5060 / FR-5050, FR-5052: default host probe never reports enforced.
#[test]
fn tc_5060_cli_default_cursor_sandbox_is_not_enforced() {
    let sandbox = Sandbox::bare();
    let runners = sandbox.run(&["runners", "--json"]);
    assert_eq!(runners.status.code(), Some(0));
    let runners_json = stdout_json(&runners);
    let cursor = runners_json["runners"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "cursor-agent")
        .expect("cursor-agent");
    let sandbox_status = cursor["sandbox"].as_str().expect("sandbox");
    assert_ne!(sandbox_status, "enforced", "{cursor}");
    assert!(
        cursor["sandbox_warning"]
            .as_str()
            .is_some_and(|text| text.contains("Cursor sandbox")),
        "{cursor}"
    );

    let workspace_status = sandbox.run(&["status", "--json"]);
    assert_eq!(workspace_status.status.code(), Some(0));
    let workspace_json = stdout_json(&workspace_status);
    let warnings = workspace_json["warnings"].as_array().expect("warnings");
    assert!(
        warnings.iter().any(|item| item
            .as_str()
            .is_some_and(|text| text.contains("Cursor sandbox"))),
        "{warnings:?}"
    );
}
