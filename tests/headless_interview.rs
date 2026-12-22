//! Headless grill interview tests (SPEC-grill-interview FR-3911, FR-3913,
//! FR-3914, FR-3917 / TC-3912, TC-3913, TC-3919).
//!
//! A fake runner script answers the grill rounds (a frontier round first, the
//! summary with `DMUXAI_INTERVIEW_DONE` after), writes the SPEC and PLAN in the
//! confined doc-write turn and answers it with plan JSON. Answering and
//! confirming need stdin and stdout on a TTY, so those calls run under a
//! pseudo terminal; refusals use plain pipes.

#![cfg(unix)]

use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use serde_json::Value;

const PLAN_JSON: &str = r#"{"tasks":[{"id":"task-1","title":"Implement","done_check":"change applied","areas":[],"size":"small","depends_on":[]}],"steps":[{"id":"step-1","role":"implement","job":"Apply the requested change","runner":"fake","depends_on":[],"task":"task-1"}]}"#;

/// The board-run plan of TC-3919: two implement steps, then a test step.
const BOARD_PLAN_JSON: &str = r#"{"tasks":[{"id":"task-1","title":"Export","done_check":"export works","areas":[],"size":"small","depends_on":[]}],"steps":[{"id":"step-1","role":"implement","job":"Add the export button","runner":"fake","depends_on":[],"task":"task-1"},{"id":"step-2","role":"implement","job":"Add the export endpoint","runner":"fake","depends_on":["step-1"],"task":"task-1"},{"id":"step-3","role":"test","job":"Run the export tests","runner":"fake","depends_on":["step-2"],"task":"task-1"}]}"#;

const ROUND: &str = "❓ **Q1** - **Storage**: Keep the export in CSV?\n\n➡️ Yes, CSV\n\n---\n❓ **Q2** - **Scope**: Only the admin page?\n\n➡️ Yes, admin only\n\n---\n";
const ROUND2: &str = "❓ **Q1** - **Format**: Which file format for large reports?\n\n➡️ CSV, gzip above 10 MB\n\n---\n";
const DONE: &str =
    "Decisions:\n- CSV export\n- admin page only\nDMUXAI_SLUG: demo-flow\nDMUXAI_INTERVIEW_DONE\n";
const PROMPT: &str = "add an export button to the admin report page";

struct Sandbox {
    _dir: tempfile::TempDir,
    root: PathBuf,
    workspace: PathBuf,
    exec_log: PathBuf,
    /// The config lives in the user config (trusted without the workspace
    /// trust variable), with a board notify command capturing payloads.
    user_config: bool,
}

impl Sandbox {
    fn new() -> Self {
        Self::with(1, false)
    }

    /// `rounds` question rounds before the agent reports the frontier empty.
    fn with(rounds: u32, user_config: bool) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_path_buf();
        let workspace = root.join("ws");
        for sub in ["ws", "data", "state", "cfg", "home"] {
            fs::create_dir_all(root.join(sub)).unwrap();
        }
        fs::write(root.join("round1.txt"), ROUND).unwrap();
        fs::write(root.join("round2.txt"), ROUND2).unwrap();
        fs::write(root.join("done.txt"), DONE).unwrap();
        fs::write(root.join("plan.json"), PLAN_JSON).unwrap();
        let exec_log = root.join("executed.log");
        let script = root.join("fake-runner.sh");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\nfor last; do :; done\ncase \"$last\" in\n  *'Write only these files'*) mkdir -p '{ws}/docs/specs' '{ws}/docs/plans'; printf '# SPEC: demo flow\\n\\nFR-1 export\\n' > '{ws}/docs/specs/SPEC-demo-flow.md'; printf '# PLAN: demo flow\\n\\n1. FR-1\\n' > '{ws}/docs/plans/PLAN-demo-flow.md'; cat '{root}/plan.json' ;;\n  *'dmuxai grill interview'*) n=$(cat '{root}/grill-count' 2>/dev/null || echo 0); n=$((n+1)); echo $n > '{root}/grill-count'; if [ $n -le {rounds} ]; then cat \"{root}/round$n.txt\"; else cat '{root}/done.txt'; fi ;;\n  *'DmuxAI triage judge'*) echo '{{\"route\":\"complex\",\"reason\":\"several steps\"}}' ;;\n  *'DmuxAI planner'*) cat '{root}/plan.json' ;;\n  *) printf '%s\\n---\\n' \"$last\" >> '{log}'; if [ -f '{root}/edit-spec-once' ]; then rm -f '{root}/edit-spec-once'; printf 'Edited outside the review.\\n' >> '{ws}/docs/specs/SPEC-demo-flow.md'; fi; echo done ;;\nesac\n",
                ws = workspace.display(),
                root = root.display(),
                log = exec_log.display(),
                rounds = rounds,
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let mut config = format!(
            r#"[workflow]
spec_first = "off"
grill_interview = "on"

[routing]
default_agent = "fake"

[graph]
allowed_runners = ["fake"]

[[agents.custom]]
name = "fake"
command = ["{script}", "{{prompt}}"]
prompt_via = "arg"
output = "text"
default_model = "composer-2.5"
timeout_secs = 60
"#,
            script = script.display(),
        );
        if user_config {
            let notify = root.join("notify.jsonl");
            config.push_str(&format!(
                "\n[board]\nauto_run_on_approve = false\nnotify_command = [\"/bin/sh\", \"-c\", \"cat >> '{notify}'; echo >> '{notify}'\"]\n",
                notify = notify.display()
            ));
            fs::create_dir_all(root.join("cfg/dmuxai")).unwrap();
            fs::write(root.join("cfg/dmuxai/dmuxai.toml"), config).unwrap();
        } else {
            fs::write(workspace.join("dmuxai.toml"), config).unwrap();
        }
        Self {
            _dir: dir,
            root,
            workspace,
            exec_log,
            user_config,
        }
    }

    fn env_pairs(&self) -> Vec<(&'static str, PathBuf)> {
        vec![
            ("DMUXAI_WORKSPACE", self.workspace.clone()),
            ("XDG_DATA_HOME", self.root.join("data")),
            ("XDG_STATE_HOME", self.root.join("state")),
            ("XDG_CONFIG_HOME", self.root.join("cfg")),
            ("HOME", self.root.join("home")),
        ]
    }

    /// Runs the CLI with pipes (stdin/stdout are not a TTY).
    fn run(&self, args: &[&str], stdin: &str, run_id: Option<&str>) -> Output {
        use std::io::Write as _;
        let mut child = self.command(args, run_id).spawn().expect("spawn dmuxai");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        child.wait_with_output().expect("wait dmuxai")
    }

    /// Starts the CLI with pipes and returns at once; the output is collected
    /// on a thread.
    fn spawn(&self, args: &[&str]) -> std::thread::JoinHandle<Output> {
        let mut child = self.command(args, None).spawn().expect("spawn dmuxai");
        drop(child.stdin.take());
        std::thread::spawn(move || child.wait_with_output().expect("wait dmuxai"))
    }

    fn command(&self, args: &[&str], run_id: Option<&str>) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_dmuxai"));
        cmd.args(args).current_dir(&self.workspace);
        for (key, value) in self.env_pairs() {
            cmd.env(key, value);
        }
        if self.user_config {
            cmd.env_remove("DMUXAI_TRUST_WORKSPACE_CONFIG");
        } else {
            cmd.env("DMUXAI_TRUST_WORKSPACE_CONFIG", "1");
        }
        cmd.env_remove("DMUXAI_STATE_DIR")
            .env_remove("DMUXAI_WEB_TOKEN")
            .env_remove("DMUXAI_RUN_ID")
            .env_remove("DMUXAI_BOARD_ITEM_ID")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(run_id) = run_id {
            cmd.env("DMUXAI_RUN_ID", run_id);
        }
        cmd
    }

    /// Runs the CLI on a pseudo terminal; returns the exit code and output.
    fn run_tty(&self, args: &[&str], run_id: Option<&str>) -> (i32, String) {
        self.run_tty_input(args, run_id, None)
    }

    /// [`Self::run_tty`] typing `input` on the terminal (an owner
    /// confirmation prompt).
    fn run_tty_input(
        &self,
        args: &[&str],
        run_id: Option<&str>,
        input: Option<&str>,
    ) -> (i32, String) {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 40,
                cols: 200,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("open pty");
        let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_dmuxai"));
        cmd.args(args);
        cmd.cwd(&self.workspace);
        for (key, value) in self.env_pairs() {
            cmd.env(key, value);
        }
        if self.user_config {
            cmd.env_remove("DMUXAI_TRUST_WORKSPACE_CONFIG");
        } else {
            cmd.env("DMUXAI_TRUST_WORKSPACE_CONFIG", "1");
        }
        cmd.env_remove("DMUXAI_STATE_DIR");
        cmd.env_remove("DMUXAI_WEB_TOKEN");
        cmd.env_remove("DMUXAI_RUN_ID");
        cmd.env_remove("DMUXAI_BOARD_ITEM_ID");
        if let Some(run_id) = run_id {
            cmd.env("DMUXAI_RUN_ID", run_id);
        }
        let mut child = pair.slave.spawn_command(cmd).expect("spawn on pty");
        drop(pair.slave);
        if let Some(input) = input {
            use std::io::Write as _;
            let mut writer = pair.master.take_writer().expect("pty writer");
            writer.write_all(input.as_bytes()).expect("type on the pty");
        }
        let mut reader = pair.master.try_clone_reader().expect("pty reader");
        let output = std::thread::spawn(move || {
            let mut text = String::new();
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                text.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            text
        });
        let status = child.wait().expect("wait child");
        drop(pair.master);
        let text = output.join().unwrap_or_default();
        (status.exit_code() as i32, text)
    }

    fn executed(&self) -> String {
        fs::read_to_string(&self.exec_log).unwrap_or_default()
    }

    fn record(&self, id: &str) -> Value {
        let path = self
            .root
            .join("state/dmuxai/graph-interview")
            .join(format!("{id}.json"));
        let path = if path.is_file() {
            path
        } else {
            find_file(&self.root, &format!("{id}.json")).expect("interview record")
        };
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    /// First `run --graph --plan-only`: exit 8 with the round.
    fn start(&self) -> (String, Value) {
        let out = self.run(
            &["run", "--graph", "--plan-only", "--json", "-"],
            PROMPT,
            None,
        );
        assert_eq!(out.status.code(), Some(8), "{}", describe(&out));
        let json = stdout_json(&out);
        let id = json["interview_id"]
            .as_str()
            .unwrap_or_else(|| panic!("interview_id missing: {json}"))
            .to_owned();
        (id, json)
    }
}

fn find_file(dir: &std::path::Path, name: &str) -> Option<PathBuf> {
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_file(&path, name) {
                return Some(found);
            }
        } else if path.file_name().is_some_and(|n| n == name) {
            return Some(path);
        }
    }
    None
}

fn stdout_json(output: &Output) -> Value {
    let stdout = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "stdout is not JSON: {e}\nstdout:\n{stdout}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

/// The last JSON object printed on a pseudo terminal.
fn tty_json(text: &str) -> Value {
    let start = text
        .find('{')
        .unwrap_or_else(|| panic!("no JSON in: {text}"));
    let end = text
        .rfind('}')
        .unwrap_or_else(|| panic!("no JSON in: {text}"));
    serde_json::from_str(&text[start..=end].replace("\r\n", "\n"))
        .unwrap_or_else(|e| panic!("not JSON: {e}\n{text}"))
}

fn describe(output: &Output) -> String {
    format!(
        "exit={:?}\nstdout:\n{}\nstderr:\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

// TC-3912 / FR-3911: a plan-only run that reaches the grill ends with exit 8,
// `error_kind = interview_required`, the interview id, round, questions and a
// CLI hint (never exit 7). After a TTY answer, `interview continue` asks the
// next round (exit 8 with the confirmation due). The card includes the SPEC
// summary and execution plan (FR-5140). A TTY `interview confirm --strict-review`
// writes SPEC+PLAN and reaches exit 7 with `plan_hash` (FR-5141); a later
// `run --graph --plan-only --interview <id>` returns the same plan without
// re-grilling. The default confirm, without `--strict-review`, is TC-5140.
#[test]
fn tc_3912_exit_8_then_exit_7() {
    let sandbox = Sandbox::new();
    let (id, json) = sandbox.start();
    assert_eq!(json["error_kind"], "interview_required", "{json}");
    assert_eq!(id.len(), 16, "{id}");
    assert_eq!(json["round"], 1, "{json}");
    assert!(json["plan_hash"].is_null(), "no plan yet: {json}");
    let questions = json["questions"].as_array().expect("questions");
    assert_eq!(questions.len(), 2, "{json}");
    assert_eq!(questions[0]["title"], "Storage");
    assert_eq!(questions[0]["recommended"], "Yes, CSV", "{json}");
    let hint = json["hint"].as_str().expect("hint");
    assert!(hint.contains("dmuxai interview"), "{hint}");
    assert!(hint.contains(&id), "{hint}");
    assert!(
        json["interview_path"]
            .as_str()
            .is_some_and(|p| p.ends_with(&format!("graph-interview/{id}.json"))),
        "{json}"
    );
    assert!(
        !sandbox.workspace.join("docs").exists(),
        "no docs before confirm"
    );
    assert!(sandbox.executed().is_empty(), "nothing executed");

    // `interview show` is read-only and works without a TTY.
    let show = sandbox.run(&["interview", "show", &id, "--json"], "", None);
    assert_eq!(show.status.code(), Some(0), "{}", describe(&show));
    assert_eq!(stdout_json(&show)["questions"].as_array().unwrap().len(), 2);

    // The owner answers on a TTY.
    let (code, text) = sandbox.run_tty(
        &[
            "interview",
            "answer",
            &id,
            "--text",
            "1 yes, 2 no, every report page",
        ],
        None,
    );
    assert_eq!(code, 0, "{text}");
    let record = sandbox.record(&id);
    assert!(
        record.to_string().contains("every report page"),
        "answer stored: {record}"
    );

    // The next round: the agent reports the frontier empty; confirmation due.
    let next = sandbox.run(&["interview", "continue", &id, "--json"], "", None);
    assert_eq!(next.status.code(), Some(8), "{}", describe(&next));
    let next_json = stdout_json(&next);
    assert_eq!(next_json["interview_id"], id.as_str());
    assert_eq!(next_json["confirmation_due"], true, "{next_json}");
    let card = next_json["text"].as_str().unwrap_or("");
    assert!(
        card.contains("Execution plan:") && card.contains("SPEC summary:"),
        "confirm card: {card}"
    );
    assert!(
        card.contains("created after Confirm") || card.contains("확정 후 생성"),
        "confirm card marks planned paths pending: {card}"
    );
    assert!(
        !sandbox.workspace.join("docs").exists(),
        "no docs before confirm"
    );

    // Strict review keeps the historical plan gate (exit 7). The default
    // confirm executes instead; see `tc_5140_headless_confirm_executes`.
    let (code, text) = sandbox.run_tty(
        &["interview", "confirm", &id, "--strict-review", "--json"],
        None,
    );
    assert_eq!(code, 7, "{text}");
    let confirmed = tty_json(&text);
    let hash = confirmed["plan_hash"]
        .as_str()
        .unwrap_or_else(|| panic!("plan_hash missing: {confirmed}"))
        .to_owned();
    assert_eq!(hash.len(), 16);
    assert!(
        sandbox
            .workspace
            .join("docs/specs/SPEC-demo-flow.md")
            .is_file()
    );
    assert!(
        sandbox
            .workspace
            .join("docs/plans/PLAN-demo-flow.md")
            .is_file()
    );
    let record = sandbox.record(&id);
    assert_eq!(record["status"], "confirmed", "{record}");
    assert_eq!(record["docs"]["spec_path"], "docs/specs/SPEC-demo-flow.md");
    assert!(sandbox.executed().is_empty(), "plan-only never executes");

    // A later plan-only run with the completed interview: exit 7, same hash,
    // no new grill turn.
    let grills = fs::read_to_string(sandbox.root.join("grill-count")).unwrap();
    let again = sandbox.run(
        &[
            "run",
            "--graph",
            "--plan-only",
            "--interview",
            &id,
            "--json",
            "-",
        ],
        PROMPT,
        None,
    );
    assert_eq!(again.status.code(), Some(7), "{}", describe(&again));
    assert_eq!(stdout_json(&again)["plan_hash"], hash.as_str());
    assert_eq!(
        fs::read_to_string(sandbox.root.join("grill-count")).unwrap(),
        grills,
        "no re-grill"
    );
}

// TC-5140 / FR-5140: a TTY confirm without strict review writes the docs and
// starts the implement step instead of parking at plan approval.
#[test]
fn tc_5140_headless_confirm_executes() {
    let sandbox = Sandbox::new();
    let (id, _) = sandbox.start();
    let (code, text) = sandbox.run_tty(
        &[
            "interview",
            "answer",
            &id,
            "--text",
            "1 yes, 2 no, every report page",
        ],
        None,
    );
    assert_eq!(code, 0, "{text}");
    let next = sandbox.run(&["interview", "continue", &id, "--json"], "", None);
    assert_eq!(next.status.code(), Some(8), "{}", describe(&next));
    let (code, text) = sandbox.run_tty(&["interview", "confirm", &id, "--json"], None);
    assert_ne!(
        code, 7,
        "default confirm does not stop for plan approval: {text}"
    );
    assert_eq!(code, 0, "{text}");
    assert!(
        sandbox
            .workspace
            .join("docs/specs/SPEC-demo-flow.md")
            .is_file()
    );
    assert!(
        text.contains("Execution started without another approval stop"),
        "execution started: {text}"
    );
    assert_ne!(
        tty_json(&text)["error_kind"].as_str(),
        Some("plan_approval_required")
    );
}

// TC-3913 / FR-3911, FR-3913, FR-3914: `--approve-plan` never skips or answers
// the interview (a waiting interview is exit 8; `--no-grill` with
// `--approve-plan` is a usage error); `--plan-only --approve-plan` stays
// exit 2; answers or confirmations without a TTY or from a run-originated
// caller are exit 5 and store nothing; ids are validated (2 / 3); MCP lists
// the read-only `interview_show` and the relay tool (FR-3917), and refuses
// answer/confirm tools.
#[test]
fn tc_3913_no_skip_via_approve_plan() {
    let sandbox = Sandbox::new();
    let approve = sandbox.run(
        &["run", "--graph", "--approve-plan", "--json", "-"],
        PROMPT,
        None,
    );
    assert_eq!(approve.status.code(), Some(8), "{}", describe(&approve));
    let json = stdout_json(&approve);
    assert_eq!(json["error_kind"], "interview_required");
    let id = json["interview_id"].as_str().unwrap().to_owned();
    assert!(
        sandbox.executed().is_empty(),
        "--approve-plan did not execute"
    );

    for args in [
        &[
            "run",
            "--graph",
            "--approve-plan",
            "--no-grill",
            "--json",
            "-",
        ][..],
        &[
            "run",
            "--graph",
            "--plan-only",
            "--approve-plan",
            "--json",
            "-",
        ][..],
        &["run", "--graph", "--interview", "not-an-id", "--json", "-"][..],
    ] {
        let out = sandbox.run(args, PROMPT, None);
        assert_eq!(out.status.code(), Some(2), "{args:?}\n{}", describe(&out));
    }

    let before = sandbox.record(&id);
    // Pipes (no TTY): refused.
    for args in [
        &["interview", "answer", id.as_str(), "--text", "1 yes, 2 yes"][..],
        &["interview", "answer", id.as_str(), "--accept-recommended"][..],
        &["interview", "confirm", id.as_str()][..],
    ] {
        let out = sandbox.run(args, "", None);
        assert_eq!(out.status.code(), Some(5), "{args:?}\n{}", describe(&out));
    }
    // A TTY inside an agent run (DMUXAI_RUN_ID): refused.
    let (code, text) = sandbox.run_tty(
        &["interview", "answer", &id, "--accept-recommended"],
        Some("e3ccb33e4637454a"),
    );
    assert_eq!(code, 5, "{text}");
    let (code, text) = sandbox.run_tty(&["interview", "confirm", &id], Some("e3ccb33e4637454a"));
    assert_eq!(code, 5, "{text}");
    assert_eq!(
        sandbox.record(&id)["rounds"],
        before["rounds"],
        "nothing stored"
    );

    // Malformed id → 2, unknown id → 3.
    let bad = sandbox.run(&["interview", "show", "../etc"], "", None);
    assert_eq!(bad.status.code(), Some(2), "{}", describe(&bad));
    let missing = sandbox.run(&["interview", "show", "0123456789abcdef"], "", None);
    assert_eq!(missing.status.code(), Some(3), "{}", describe(&missing));

    // MCP: only the read-only show; answer/confirm are unknown tools.
    let requests = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#.to_owned(),
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#.to_owned(),
        format!(
            r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"interview_show","arguments":{{"interview_id":"{id}"}}}}}}"#
        ),
        format!(
            r#"{{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{{"name":"interview_answer","arguments":{{"interview_id":"{id}","text":"1 yes"}}}}}}"#
        ),
        format!(
            r#"{{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{{"name":"interview_confirm","arguments":{{"interview_id":"{id}"}}}}}}"#
        ),
    ];
    let mcp = sandbox.run(&["mcp"], &(requests.join("\n") + "\n"), None);
    let lines: Vec<Value> = String::from_utf8_lossy(&mcp.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let by_id = |n: u64| {
        lines
            .iter()
            .find(|v| v["id"] == n)
            .unwrap_or_else(|| panic!("no MCP response {n}: {}", describe(&mcp)))
            .clone()
    };
    let tools: Vec<String> = by_id(2)["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_owned))
        .collect();
    let interview_tools: Vec<&String> = tools
        .iter()
        .filter(|t| t.starts_with("interview_"))
        .collect();
    assert_eq!(
        interview_tools,
        vec!["interview_show", "interview_answer_relay"],
        "{tools:?}"
    );
    assert!(
        !interview_tools
            .iter()
            .any(|t| t.contains("confirm") || t.as_str() == "interview_answer"),
        "{tools:?}"
    );
    let shown = by_id(3);
    assert!(shown["result"]["isError"] != true, "{shown}");
    assert!(shown.to_string().contains(&id), "{shown}");
    for n in [4, 5] {
        let refused = by_id(n);
        assert!(
            refused.get("error").is_some() || refused["result"]["isError"] == true,
            "{refused}"
        );
    }
    assert_eq!(
        sandbox.record(&id)["rounds"],
        before["rounds"],
        "MCP stored nothing"
    );
}

/// Runs one MCP `tools/call` through `dmuxai mcp`; returns the response.
fn mcp_call(sandbox: &Sandbox, name: &str, arguments: Value) -> Value {
    let requests = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#.to_owned(),
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments },
        })
        .to_string(),
    ];
    let out = sandbox.run(&["mcp"], &(requests.join("\n") + "\n"), None);
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|v| v["id"] == 2)
        .unwrap_or_else(|| panic!("no MCP response: {}", describe(&out)))
}

/// The JSON text content of a successful MCP tool result.
fn mcp_result(response: &Value) -> Value {
    assert!(response["result"]["isError"] != true, "{response}");
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("no text content: {response}"));
    serde_json::from_str(text).unwrap_or_else(|e| panic!("not JSON: {e}\n{text}"))
}

fn notifications(sandbox: &Sandbox) -> Vec<Value> {
    fs::read_to_string(sandbox.root.join("notify.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn board_item(sandbox: &Sandbox, item_id: &str) -> Value {
    let out = sandbox.run(&["board", "show", item_id, "--json"], "", None);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    stdout_json(&out)
}

// TC-3919 / FR-3917, FR-3912, FR-3913: the manager-bot path. `board add
// --prompt` reaches the grill: the item is interviewing and
// `interview_requested` (notify payload, board events, `board show`,
// `board pending`, `board wait --any`) carries item_id, interview_id, round
// and the questions with recommended answers. A relayed answer (MCP, then
// CLI) is stored as `relay:<bot>` with its source reference, shows on the
// board thread and asks the next round, notified again. A relay without a
// source, text or round is exit 2, with --accept-recommended or confirm exit
// 5, a stale round exit 4. Only the owner's TTY confirm writes SPEC+PLAN,
// attaches the plan (planned), links the docs and emits
// `interview_confirmed`; nothing executes. Then (FR-3907, FR-3908) `board
// run` is refused before the owner approves Plan review; after it, the run
// waits on the Spec review of the interview SPEC without implementing;
// after the Spec approval implement runs bound to the approved SPEC hash; a
// SPEC edited after the approval fails the next implement start closed and
// re-opens the Spec review; once re-approved, implement and test finish.
#[test]
fn tc_3919_board_intake_grill_end_to_end() {
    let sandbox = Sandbox::with(2, true);
    fs::write(sandbox.root.join("plan.json"), BOARD_PLAN_JSON).unwrap();
    let workspace = sandbox.workspace.to_string_lossy().into_owned();
    let add = sandbox.run(
        &[
            "board",
            "add",
            "--title",
            "Admin export",
            "--kind",
            "feature",
            "--bot",
            "grok",
            "-C",
            &workspace,
            "--prompt",
            "-",
            "--json",
        ],
        PROMPT,
        None,
    );
    assert_eq!(add.status.code(), Some(0), "{}", describe(&add));
    let item = stdout_json(&add);
    let item_id = item["id"].as_str().expect("item id").to_owned();
    let planning = &item["planning"];
    assert_eq!(planning["state"], "interviewing", "{item}");
    let id = planning["interview_id"]
        .as_str()
        .expect("interview_id")
        .to_owned();
    assert_eq!(planning["interview_round"], 1, "{item}");
    let questions = planning["interview_questions"].clone();
    assert_eq!(questions.as_array().map(Vec::len), Some(2), "{item}");
    assert_eq!(questions[0]["title"], "Storage");
    assert_eq!(questions[0]["recommended"], "Yes, CSV");
    assert!(item["plan"].is_null(), "no plan before confirm: {item}");

    // The notification the manager relays to the human.
    let requested: Vec<Value> = notifications(&sandbox)
        .into_iter()
        .filter(|n| n["event"] == "interview_requested")
        .collect();
    assert_eq!(requested.len(), 1, "{requested:?}");
    assert_eq!(
        requested[0]["item_id"],
        item_id.as_str(),
        "{}",
        requested[0]
    );
    assert_eq!(requested[0]["interview_id"], id.as_str());
    assert_eq!(requested[0]["round"], 1);
    assert_eq!(
        requested[0]["questions"][1]["recommended"],
        "Yes, admin only"
    );

    // `board show`, `board pending` and `board wait --any` surface the same.
    assert_eq!(
        board_item(&sandbox, &item_id)["planning"]["interview_questions"],
        questions
    );
    let pending = sandbox.run(&["board", "pending", "--json"], "", None);
    assert_eq!(pending.status.code(), Some(0), "{}", describe(&pending));
    let pending = stdout_json(&pending);
    let entry = pending["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == item_id.as_str())
        .unwrap_or_else(|| panic!("item not pending: {pending}"))
        .clone();
    assert_eq!(entry["reason"], "interview", "{entry}");
    assert_eq!(entry["interview"]["interview_id"], id.as_str());
    assert_eq!(entry["interview"]["questions"], questions);
    let events = sandbox.run(&["board", "events", "--json"], "", None);
    let events = stdout_json(&events);
    let event = events
        .as_array()
        .or_else(|| events["events"].as_array())
        .unwrap()
        .iter()
        .find(|e| e["kind"] == "interview_requested")
        .unwrap_or_else(|| panic!("no interview_requested event: {events}"))
        .clone();
    let seq = event["seq"].as_u64().unwrap();
    let wait = sandbox.run(
        &[
            "board",
            "wait",
            "--any",
            "--since-seq",
            &(seq - 1).to_string(),
            "--for",
            "any",
            "--timeout",
            "1",
            "--json",
        ],
        "",
        None,
    );
    let wait_text = String::from_utf8_lossy(&wait.stdout);
    assert!(
        wait_text.contains("interview_requested"),
        "{}",
        describe(&wait)
    );
    assert!(wait_text.contains("Yes, CSV"), "{}", describe(&wait));

    // Refusals store nothing.
    let before = sandbox.record(&id);
    for (args, stdin, code) in [
        (
            &[
                "interview",
                "answer",
                id.as_str(),
                "--relayed",
                "--text",
                "1 yes",
            ][..],
            "",
            2,
        ),
        (
            &[
                "interview",
                "answer",
                id.as_str(),
                "--relayed",
                "--source-ref",
                "slack:1",
                "--text",
                " ",
            ][..],
            "",
            2,
        ),
        (
            &[
                "interview",
                "answer",
                id.as_str(),
                "--relayed",
                "--source-ref",
                "slack:1",
                "--text",
                "-",
            ][..],
            "\n",
            2,
        ),
        (
            &[
                "interview",
                "answer",
                id.as_str(),
                "--source-ref",
                "slack:1",
                "--text",
                "1 yes",
            ][..],
            "",
            2,
        ),
        // A relay must name the round the human was shown.
        (
            &[
                "interview",
                "answer",
                id.as_str(),
                "--relayed",
                "--source-ref",
                "slack:1",
                "--text",
                "1 yes",
            ][..],
            "",
            2,
        ),
        // A round not asked yet is stale too.
        (
            &[
                "interview",
                "answer",
                id.as_str(),
                "--relayed",
                "--source-ref",
                "slack:1",
                "--round",
                "2",
                "--text",
                "1 yes",
            ][..],
            "",
            4,
        ),
        (
            &[
                "interview",
                "answer",
                id.as_str(),
                "--relayed",
                "--source-ref",
                "slack:1",
                "--accept-recommended",
            ][..],
            "",
            5,
        ),
        (
            &["interview", "confirm", id.as_str(), "--relayed"][..],
            "",
            5,
        ),
        (
            &["interview", "confirm", id.as_str(), "--wrap-up"][..],
            "",
            5,
        ),
    ] {
        let out = sandbox.run(args, stdin, None);
        assert_eq!(
            out.status.code(),
            Some(code),
            "{args:?}\n{}",
            describe(&out)
        );
    }
    let in_run = sandbox.run(
        &[
            "interview",
            "answer",
            &id,
            "--relayed",
            "--source-ref",
            "slack:1",
            "--round",
            "1",
            "--text",
            "1 yes",
        ],
        "",
        Some("e3ccb33e4637454a"),
    );
    assert_eq!(in_run.status.code(), Some(5), "{}", describe(&in_run));
    for arguments in [
        serde_json::json!({ "interview_id": id, "text": "1 yes" }),
        serde_json::json!({ "interview_id": id, "text": "1 yes", "source_ref": "slack:1" }),
        serde_json::json!({ "interview_id": id, "text": "1 yes", "source_ref": "slack:1", "round": 2 }),
        serde_json::json!({ "interview_id": id, "text": "", "source_ref": "slack:1", "round": 1 }),
        serde_json::json!({ "interview_id": id, "text": "1 yes", "source_ref": "slack:1", "accept_recommended": true }),
    ] {
        let refused = mcp_call(&sandbox, "interview_answer_relay", arguments);
        assert_eq!(refused["result"]["isError"], true, "{refused}");
    }
    let confirm = mcp_call(
        &sandbox,
        "interview_confirm",
        serde_json::json!({ "interview_id": id }),
    );
    assert!(confirm.get("error").is_some(), "{confirm}");
    assert_eq!(
        sandbox.record(&id)["rounds"],
        before["rounds"],
        "refusals stored nothing"
    );

    // Round 1 relayed over MCP: stored as relay:mcp, round 2 asked and notified.
    let relayed = mcp_result(&mcp_call(
        &sandbox,
        "interview_answer_relay",
        serde_json::json!({
            "interview_id": id,
            "text": "1 yes, 2 every report page",
            "source_ref": "slack:C1/p100",
            "round": 1,
        }),
    ));
    assert_eq!(
        relayed["continued"]["planning"]["state"], "interviewing",
        "{relayed}"
    );
    assert_eq!(
        relayed["continued"]["planning"]["interview_round"], 2,
        "{relayed}"
    );
    let record = sandbox.record(&id);
    assert_eq!(record["rounds"][0]["answered_by"], "relay:mcp", "{record}");
    assert_eq!(record["rounds"][0]["source_ref"], "slack:C1/p100");
    assert_eq!(
        record["rounds"][0]["raw_answer"],
        "1 yes, 2 every report page"
    );
    let item = board_item(&sandbox, &item_id);
    assert!(
        item["thread"].as_array().unwrap().iter().any(|m| {
            m["text"].as_str().is_some_and(|t| {
                t.contains("Relayed answer for round 1 (relay:mcp, source slack:C1/p100)")
            })
        }),
        "{item}"
    );
    let round2 = notifications(&sandbox)
        .into_iter()
        .find(|n| n["event"] == "interview_requested" && n["round"] == 2)
        .unwrap_or_else(|| panic!("round 2 not notified: {:?}", notifications(&sandbox)));
    assert_eq!(round2["questions"][0]["title"], "Format", "{round2}");
    assert_eq!(
        round2["questions"][0]["recommended"],
        "CSV, gzip above 10 MB"
    );

    // A relay for the answered round is stale (exit 4) and stores nothing.
    let stale = sandbox.run(
        &[
            "interview",
            "answer",
            &id,
            "--relayed",
            "--source-ref",
            "slack:C1/p100",
            "--round",
            "1",
            "--text",
            "1 yes",
        ],
        "",
        None,
    );
    assert_eq!(stale.status.code(), Some(4), "{}", describe(&stale));
    assert!(sandbox.record(&id)["rounds"][1]["answered_by"].is_null());

    // Round 2 relayed over the CLI: the frontier is empty, confirmation due.
    let cli = sandbox.run(
        &[
            "interview",
            "answer",
            &id,
            "--relayed",
            "--source-ref",
            "slack:C1/p101",
            "--round",
            "2",
            "--text",
            "-",
            "--json",
        ],
        "1 plain CSV",
        None,
    );
    assert_eq!(cli.status.code(), Some(8), "{}", describe(&cli));
    let record = sandbox.record(&id);
    assert_eq!(
        record["rounds"][1]["answered_by"], "relay:coordinator",
        "{record}"
    );
    assert_eq!(record["rounds"][1]["source_ref"], "slack:C1/p101");
    assert_eq!(record["confirmation_due"], true, "{record}");
    assert!(
        !sandbox.workspace.join("docs").exists(),
        "no docs before confirm"
    );

    // Only the owner's TTY confirm writes the docs and attaches the plan.
    let (code, text) = sandbox.run_tty(&["interview", "confirm", &id, "--json"], None);
    assert_eq!(code, 7, "{text}");
    assert!(
        sandbox
            .workspace
            .join("docs/specs/SPEC-demo-flow.md")
            .is_file()
    );
    assert!(
        sandbox
            .workspace
            .join("docs/plans/PLAN-demo-flow.md")
            .is_file()
    );
    let item = board_item(&sandbox, &item_id);
    assert_eq!(item["planning"]["state"], "planned", "{item}");
    assert!(
        item["plan"]["hash"].as_str().is_some_and(|h| !h.is_empty()),
        "{item}"
    );
    assert_eq!(
        item["planning"]["interview_docs"]["spec_path"], "docs/specs/SPEC-demo-flow.md",
        "{item}"
    );
    assert!(item["planning"]["interview_questions"].is_null(), "{item}");
    let linked = item.to_string();
    assert!(linked.contains("docs/plans/PLAN-demo-flow.md"), "{item}");
    assert!(
        notifications(&sandbox)
            .iter()
            .any(|n| n["event"] == "interview_confirmed" && n["interview_id"] == id.as_str()),
        "{:?}",
        notifications(&sandbox)
    );
    assert!(
        sandbox.executed().is_empty(),
        "nothing executed before approvals"
    );

    // FR-3917 (4)-(5). Before the owner approves Plan review, `board run`
    // is refused and nothing runs.
    let plan_hash = item["plan"]["hash"].as_str().unwrap().to_owned();
    let spec_path = "docs/specs/SPEC-demo-flow.md";
    let spec_hash = item["planning"]["interview_docs"]["spec_hash"]
        .as_str()
        .expect("spec hash on the item")
        .to_owned();
    let early = sandbox.run(&["board", "run", &item_id, "--by", "bot:grok"], "", None);
    assert_eq!(early.status.code(), Some(4), "{}", describe(&early));
    assert!(
        sandbox.executed().is_empty(),
        "no implement before approvals"
    );

    // The owner approves Plan review for the attached plan hash.
    let (code, text) = sandbox.run_tty_input(
        &[
            "board",
            "decide",
            &item_id,
            "approve",
            "--plan-hash",
            &plan_hash,
            "--json",
        ],
        None,
        Some(&format!("{item_id}\n")),
    );
    assert_eq!(code, 0, "{text}");

    // `board run` executes the approved plan; it stops at the Spec review of
    // the interview SPEC without starting implement.
    fs::write(sandbox.root.join("edit-spec-once"), "").unwrap();
    let run = sandbox.spawn(&["board", "run", &item_id, "--by", "bot:grok", "--json"]);
    let review = wait_for_review(&sandbox, 1);
    let review_id = review["review_id"].as_str().unwrap().to_owned();
    assert_eq!(
        review["spec_paths"],
        serde_json::json!([spec_path]),
        "{review}"
    );
    assert!(
        sandbox.executed().is_empty(),
        "no implement while the Spec review is pending: {}",
        sandbox.executed()
    );
    assert_eq!(
        board_item(&sandbox, &item_id)["spec_review"]["status"],
        "pending"
    );

    // The owner approves the Spec review: implement runs against the
    // approved SPEC. The first implement step edits the SPEC (an edit outside
    // the review), so the next implement start fails closed and re-opens the
    // Spec review instead of running.
    let (code, text) = sandbox.run_tty(&["spec-review", "approve", &review_id], None);
    assert_eq!(code, 0, "{text}");
    wait_for_review(&sandbox, 2);
    let executed = sandbox.executed();
    assert!(executed.contains("Add the export button"), "{executed}");
    assert!(
        executed.contains(&format!(
            "Follow the approved SPEC {spec_path} (sha256 {spec_hash})"
        )),
        "implement is bound to the approved SPEC hash: {executed}"
    );
    assert!(
        !executed.contains("Add the export endpoint") && !executed.contains("Run the export tests"),
        "the edited SPEC blocks the next implement: {executed}"
    );

    // Re-approved: the rest of the plan runs bound to the new hash.
    let (code, text) = sandbox.run_tty(&["spec-review", "approve", &review_id], None);
    assert_eq!(code, 0, "{text}");
    let out = run.join().expect("board run");
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let executed = sandbox.executed();
    let requests: Vec<&str> = executed
        .split("\n---\n")
        .map(|prompt| {
            prompt
                .rsplit_once("Current request:")
                .map_or(prompt, |(_, own)| own)
        })
        .collect();
    let endpoint = requests
        .iter()
        .find(|request| request.contains("Add the export endpoint"))
        .unwrap_or_else(|| panic!("step-2 ran: {executed}"));
    assert!(
        endpoint.contains(&format!("Follow the approved SPEC {spec_path} (sha256 ")),
        "{endpoint}"
    );
    assert!(
        !endpoint.contains(&spec_hash),
        "rebound to the re-approved SPEC: {endpoint}"
    );
    assert!(
        requests
            .iter()
            .any(|request| request.contains("Run the export tests")),
        "{executed}"
    );
    let item = board_item(&sandbox, &item_id);
    assert_eq!(item["spec_review"]["status"], "approved", "{item}");
}

/// Waits until the spec review is pending in `round`; returns its JSON.
fn wait_for_review(sandbox: &Sandbox, round: u64) -> Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let out = sandbox.run(&["spec-review", "list", "--json"], "", None);
        if out.status.code() == Some(0)
            && let Some(review) = stdout_json(&out)["reviews"]
                .as_array()
                .and_then(|list| list.iter().find(|r| r["round"] == round).cloned())
        {
            return review;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no pending spec review round {round}\nexecuted:\n{}",
            sandbox.executed()
        );
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

// SPEC-grill-interview FR-3932 / TC-3932
#[cfg(unix)]
#[test]
fn tc_3932_closed_stdout_pipe_is_quiet() {
    let sandbox = Sandbox::new();
    let (id, _) = sandbox.start();

    for _ in 0..5 {
        let mut child = sandbox
            .command(&["interview", "show", &id], None)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn dmuxai interview show");
        // Drop the read end immediately so stdout writes hit EPIPE.
        drop(child.stdout.take());
        let out = child.wait_with_output().expect("wait dmuxai");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_ne!(
            out.status.code(),
            Some(101),
            "closed stdout pipe must not panic (exit 101): stderr={stderr}"
        );
        assert!(
            !stderr.contains("panicked") && !stderr.contains("Broken pipe"),
            "closed stdout pipe must be quiet: stderr={stderr}"
        );
    }
}

// TC-4701 / FR-4701: a later headless run does not adopt an interview left by
// an earlier process. It starts its own grill for the new prompt.
#[test]
fn tc_4701_second_headless_run_does_not_adopt_interview() {
    let sandbox = Sandbox::new();
    let (id, first) = sandbox.start();
    assert_eq!(first["ok"], false, "{first}");
    assert_eq!(sandbox.record(&id)["status"], "awaiting_interview");
    let prompt = "ship the export as json instead";
    let out = sandbox.run(
        &["run", "--graph", "--plan-only", "--json", "-"],
        prompt,
        None,
    );
    let json = stdout_json(&out);
    assert_eq!(out.status.code(), Some(8), "{}", describe(&out));
    assert_eq!(json["ok"], false, "{json}");
    assert_ne!(json["graph_id"], serde_json::Value::Null, "{json}");
    let new_id = json["interview_id"]
        .as_str()
        .unwrap_or_else(|| panic!("new interview id: {json}"))
        .to_owned();
    assert_ne!(new_id, id, "{json}");
    assert!(
        !json["messages"]
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
            .all(|message| message["content"]
                .as_str()
                .unwrap_or("")
                .contains("A grill interview is open")),
        "must not be a busy no-op: {json}"
    );
    assert_eq!(sandbox.record(&id)["status"], "awaiting_interview");
    assert_eq!(sandbox.record(&new_id)["prompt"], prompt);
}

fn seeded_interview(id: &str, status: &str, workspace: &std::path::Path) -> String {
    serde_json::json!({
        "schema": "dmuxai.interview.v1",
        "interview_id": id,
        "run_id": format!("run-{id}"),
        "conversation_id": format!("conv-{id}"),
        "workspace": workspace.display().to_string(),
        "prompt": "a human is waiting on this interview",
        "language": "en",
        "runner": "fake",
        "round": 1,
        "max_rounds": 3,
        "status": status,
        "confirmation_due": false,
        "rounds": [{
            "round": 1,
            "questions": [{
                "n": 1,
                "title": "Storage",
                "body": "Keep the export in CSV?"
            }],
            "answers": [],
            "asked_ms": 1
        }],
        "created_ms": 1,
        "updated_ms": 1
    })
    .to_string()
}

// TC-4702 / FR-4702: a runner that exits during the interview turn is an agent
// failure (exit 1). The record is not left awaiting_interview, and a retry
// invokes the runner again. A human-waiting interview and a user-cancelled
// interview already on disk stay there.
#[test]
fn tc_4702_failed_interview_turn_exits_1_and_closes() {
    let sandbox = Sandbox::new();
    let dir = sandbox.root.join("state/dmuxai/graph-interview");
    fs::create_dir_all(&dir).unwrap();
    let waiting_id = "a11ce00000000001";
    let cancelled_id = "ca11ce0000000001";
    let waiting_path = dir.join(format!("{waiting_id}.json"));
    let cancelled_path = dir.join(format!("{cancelled_id}.json"));
    fs::write(
        &waiting_path,
        seeded_interview(waiting_id, "awaiting_interview", &sandbox.workspace),
    )
    .unwrap();
    fs::write(
        &cancelled_path,
        seeded_interview(cancelled_id, "cancelled", &sandbox.workspace),
    )
    .unwrap();
    let counter = sandbox.root.join("fail-count");
    let script = sandbox.root.join("fake-runner.sh");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nn=$(cat '{counter}' 2>/dev/null || echo 0)\nn=$((n+1))\necho \"$n\" > '{counter}'\necho boom >&2\nexit 3\n",
            counter = counter.display(),
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

    for _ in 0..2 {
        let out = sandbox.run(
            &["run", "--graph", "--plan-only", "--json", "-"],
            PROMPT,
            None,
        );
        let json = stdout_json(&out);
        assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
        assert_eq!(json["ok"], false, "{json}");
        assert_eq!(json["error_kind"], "process_exit", "{json}");
        let error = json["error"].as_str().unwrap_or("");
        assert!(error.contains("boom"), "{json}");
        assert_ne!(json["error_kind"], "interview_required", "{json}");
        assert!(!error.contains("grill interview paused"), "{json}");
    }
    let count: u32 = fs::read_to_string(&counter)
        .unwrap_or_else(|_| "0".into())
        .trim()
        .parse()
        .unwrap_or(0);
    assert!(
        count >= 2,
        "retry must invoke the runner again, count={count}"
    );

    let waiting: Value =
        serde_json::from_slice(&fs::read(&waiting_path).expect("human-waiting file")).unwrap();
    assert_eq!(
        waiting["status"], "awaiting_interview",
        "a failed headless turn must not delete a human-waiting interview: {waiting}"
    );
    assert_eq!(waiting["interview_id"], waiting_id);
    let cancelled: Value =
        serde_json::from_slice(&fs::read(&cancelled_path).expect("user-cancel file")).unwrap();
    assert_eq!(
        cancelled["status"], "cancelled",
        "a user cancel keeps its interview file: {cancelled}"
    );
    assert_eq!(cancelled["interview_id"], cancelled_id);

    let mut records = Vec::new();
    if dir.is_dir() {
        for entry in fs::read_dir(&dir).expect("interview dir") {
            let path = entry.unwrap().path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            let name = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or_default()
                .to_owned();
            if name == waiting_id || name == cancelled_id {
                continue;
            }
            records.push(serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap());
        }
    }
    assert!(
        records.is_empty(),
        "a failed headless turn must delete its own interview file: {records:?}"
    );
}

// TC-4705 / FR-4705: exit 1 tells the caller to run the same command again.
#[test]
fn tc_4705_failed_interview_turn_hints_retry() {
    let sandbox = Sandbox::new();
    let script = sandbox.root.join("fake-runner.sh");
    fs::write(&script, "#!/bin/sh\necho boom >&2\nexit 3\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

    let json_out = sandbox.run(
        &["run", "--graph", "--plan-only", "--json", "-"],
        PROMPT,
        None,
    );
    let json = stdout_json(&json_out);
    assert_eq!(json_out.status.code(), Some(1), "{}", describe(&json_out));
    assert_eq!(
        json["hint"], "re-running the same command starts a new interview",
        "{json}"
    );
    assert!(
        json["error"].as_str().unwrap_or("").contains("boom"),
        "{json}"
    );

    let plain = sandbox.run(&["run", "--graph", "--plan-only", "-"], PROMPT, None);
    assert_eq!(plain.status.code(), Some(1), "{}", describe(&plain));
    let stderr = String::from_utf8_lossy(&plain.stderr);
    assert!(stderr.contains("error:"), "{stderr}");
    assert!(stderr.contains("boom"), "{stderr}");
    assert!(
        stderr.contains("hint: re-running the same command starts a new interview"),
        "{stderr}"
    );
}

// TC-4706 / FR-4706: exit 8 names other awaiting interviews of this workspace.
#[test]
fn tc_4706_exit_8_names_other_open_interviews() {
    let sandbox = Sandbox::new();
    let (id, first) = sandbox.start();
    let first_hint = first["hint"].as_str().unwrap_or("");
    assert!(
        !first_hint.contains("other open interviews"),
        "the only open interview has no extra note: {first}"
    );
    assert_eq!(sandbox.record(&id)["status"], "awaiting_interview");

    let second = sandbox.run(
        &["run", "--graph", "--plan-only", "--json", "-"],
        "ship the export as json instead",
        None,
    );
    let json = stdout_json(&second);
    assert_eq!(second.status.code(), Some(8), "{}", describe(&second));
    let hint = json["hint"].as_str().unwrap_or("");
    assert!(
        hint.contains("dmuxai interview"),
        "the continue command stays: {json}"
    );
    assert!(
        hint.contains("1 other open interviews; see `dmuxai interview show <id>`"),
        "{json}"
    );
    assert_ne!(json["interview_id"], id.as_str(), "{json}");

    let plain = sandbox.run(
        &["run", "--graph", "--plan-only", "-"],
        "ship the export as markdown instead",
        None,
    );
    assert_eq!(plain.status.code(), Some(8), "{}", describe(&plain));
    let stderr = String::from_utf8_lossy(&plain.stderr);
    assert!(
        stderr.contains("hint: 2 other open interviews; see `dmuxai interview show <id>`"),
        "{stderr}"
    );
}
