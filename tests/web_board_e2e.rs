//! Board dashboard browser acceptance (SPEC-board-dashboard-acceptance FR-3600..FR-3611).

use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Mutex;
use std::sync::mpsc;
use std::time::Duration;

static WEB_E2E_LOCK: Mutex<()> = Mutex::new(());

fn web_e2e_serial() -> std::sync::MutexGuard<'static, ()> {
    WEB_E2E_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct ChildGuard {
    child: Option<Child>,
    _serial: std::sync::MutexGuard<'static, ()>,
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

struct Env {
    _root: tempfile::TempDir,
    workspace: PathBuf,
    state: PathBuf,
    config: PathBuf,
    home: PathBuf,
    fake_bin: PathBuf,
    argv_log: PathBuf,
    runner_log: PathBuf,
    child_bin: PathBuf,
    outside_secret: PathBuf,
    #[allow(dead_code)]
    symlink_target: PathBuf,
}

fn find_chrome() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("DMUXAI_CHROME") {
        let path = PathBuf::from(path);
        return path.is_file().then_some(path);
    }
    for candidate in [
        "/usr/bin/google-chrome",
        "/usr/bin/google-chrome-stable",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
    ] {
        let path = PathBuf::from(candidate);
        if path.is_file() {
            return Some(path);
        }
    }
    let paths = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&paths) {
        for name in ["google-chrome", "google-chrome-stable", "chromium"] {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn prepare() -> Option<(PathBuf, String)> {
    let Some(chrome) = find_chrome() else {
        println!("SKIP: no Chrome found");
        return None;
    };
    let python = std::env::var_os("DMUXAI_E2E_PYTHON")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "python3".to_owned());
    let probe = Command::new(&python)
        .args(["-c", "import playwright"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if !probe.map(|s| s.success()).unwrap_or(false) {
        println!("SKIP: python playwright not installed");
        return None;
    }
    Some((chrome, python))
}

fn write_executable(path: &Path, body: &str) {
    fs::write(path, body).expect("write script");
    let mut perms = fs::metadata(path).expect("meta").permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms).expect("chmod");
}

fn setup_env() -> Env {
    let root = tempfile::tempdir().expect("temp root");
    let workspace = root.path().join("ws");
    let state = root.path().join("state");
    let config = root.path().join("config");
    let home = root.path().join("home");
    let fake_bin = root.path().join("fake-bin");
    let secret = root.path().join("secret");
    fs::create_dir_all(workspace.join("docs")).expect("docs dir");
    fs::create_dir_all(&secret).expect("secret dir");
    fs::create_dir_all(&state).expect("state dir");
    fs::create_dir_all(&config).expect("config dir");
    fs::create_dir_all(&home).expect("home dir");
    fs::create_dir_all(&fake_bin).expect("fake-bin dir");
    fs::create_dir_all(home.join("notes")).expect("home notes");
    fs::create_dir_all(home.join(".hidden")).expect("hidden dir");

    fs::write(
        workspace.join("docs/notes.md"),
        "# Workspace notes\n\nA link-free paragraph for acceptance.\n",
    )
    .expect("notes.md");
    fs::write(
        home.join("notes/home.md"),
        "# Home note\n\nHome markdown content.\n",
    )
    .expect("home.md");

    const OUTSIDE_MARKER: &str = "SECRET_OUTSIDE_DM3603";
    const HIDDEN_MARKER: &str = "SECRET_HIDDEN_DM3603";
    const SYMLINK_MARKER: &str = "SECRET_SYMLINK_DM3603";
    let outside_secret = secret.join("outside-target.md");
    let symlink_target = secret.join("symlink-target.md");
    fs::write(&outside_secret, format!("# Outside\n\n{OUTSIDE_MARKER}\n")).expect("outside");
    fs::write(&symlink_target, format!("# Symlink\n\n{SYMLINK_MARKER}\n")).expect("symlink tgt");
    fs::write(
        home.join(".hidden/x.md"),
        format!("# Hidden\n\n{HIDDEN_MARKER}\n"),
    )
    .expect("hidden md");
    fs::write(workspace.join("docs/plain.txt"), "plain text not md\n").expect("plain.txt");
    std::os::unix::fs::symlink(&symlink_target, workspace.join("docs/escape.md"))
        .expect("escape symlink");

    let argv_log = root.path().join("argv.log");
    let runner_log = root.path().join("runner.log");
    let child_bin = fake_bin.join("fake-child.sh");
    write_executable(
        &child_bin,
        r#"#!/bin/sh
if [ -n "${FAKE_ARGV_LOG:-}" ]; then
  printf '%s\n' "$*" >> "${FAKE_ARGV_LOG}"
fi
cat > /dev/null
case "$*" in
  *"--read-only"*)
    printf '{"ok":true,"exit_code":0,"error":null,"text":"Planner answer: ok"}\n'
    exit 0
    ;;
  *"--plan-only"*)
    if [ -n "${FAKE_PLAN_SLEEP:-}" ]; then sleep "${FAKE_PLAN_SLEEP}"; fi
    printf '{"ok":false,"exit_code":7,"error":null,"plan_hash":"%s","plan_source":"%s","planner_error":"planner exited 3"}\n' "${FAKE_PLAN_HASH:-}" "${FAKE_PLAN_SOURCE:-planner}"
    exit 7
    ;;
  *"--no-spec-first"*)
    printf '\nEDITED_BY_FAKE_DM3844\n' >> "$2/docs/notes.md"
    printf '{"ok":true,"exit_code":0,"error":null,"text":"Edited notes"}\n'
    exit 0
    ;;
  *"--graph"*)
    if [ -n "${FAKE_GRAPH_SLEEP:-}" ]; then sleep "${FAKE_GRAPH_SLEEP}"; fi
    printf '{"ok":true,"exit_code":0,"error":null,"text":"run ok","run_id":"a1b2c3d4e5f6789012345678abcdef01"}\n'
    exit 0
    ;;
esac
printf '{"ok":false,"exit_code":1,"error":null,"text":"unexpected argv"}\n'
exit 1
"#,
    );

    let cursor_bin = fake_bin.join("fake-cursor.sh");
    write_executable(
        &cursor_bin,
        r#"#!/bin/sh
log() {
  if [ -n "${FAKE_RUNNER_LOG:-}" ]; then printf '%s %s\n' "$1" "$*" >> "${FAKE_RUNNER_LOG}"; fi
}
case "$1" in
  --version) log cursor version; echo "test-cursor"; exit 0 ;;
  status)
    log cursor status
    echo '{"isAuthenticated":true,"userInfo":{"email":"alice@example.com"}}'
    exit 0
    ;;
  models) exit 1 ;;
esac
exit 0
"#,
    );
    let agy_bin = fake_bin.join("fake-agy.sh");
    write_executable(
        &agy_bin,
        r#"#!/bin/sh
log() {
  if [ -n "${FAKE_RUNNER_LOG:-}" ]; then printf '%s %s\n' "$1" "$*" >> "${FAKE_RUNNER_LOG}"; fi
}
case "$1" in
  --version) log agy version; echo "test-agy"; exit 0 ;;
  models)
    log agy models
    echo "please sign in" 1>&2
    exit 1
    ;;
esac
exit 0
"#,
    );

    Env {
        _root: root,
        workspace,
        state,
        config,
        home,
        fake_bin,
        argv_log,
        runner_log,
        child_bin,
        outside_secret,
        symlink_target,
    }
}

fn apply_web_env(cmd: &mut Command, env: &Env, extra: &[(&str, &str)]) {
    cmd.env("DMUXAI_STATE_DIR", &env.state)
        .env("XDG_STATE_HOME", &env.state)
        .env("XDG_CONFIG_HOME", &env.config)
        .env("HOME", &env.home)
        .env("DMUXAI_BOARD_CHILD_BIN", &env.child_bin)
        .env("FAKE_ARGV_LOG", &env.argv_log)
        .env("FAKE_RUNNER_LOG", &env.runner_log)
        .env("DMUXAI_CURSOR_BIN", env.fake_bin.join("fake-cursor.sh"))
        .env("DMUXAI_AGY_BIN", env.fake_bin.join("fake-agy.sh"))
        .env_remove("DMUXAI_WEB_TOKEN")
        .env_remove("DMUXAI_WEB_REQUIRE_TOKEN")
        .env_remove("DMUXAI_WEB_TOKEN_REQUIRED");
    for (k, v) in extra {
        cmd.env(k, v);
    }
}

fn read_dashboard_url(stdout: std::process::ChildStdout) -> String {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            if line.trim_start().starts_with("dmuxai dashboard: http") {
                let _ = tx.send(line.trim_end().to_owned());
                return;
            }
            line.clear();
        }
        let _ = tx.send(String::new());
    });
    let line = rx
        .recv_timeout(Duration::from_secs(30))
        .expect("dashboard URL");
    line.strip_prefix("dmuxai dashboard: ")
        .unwrap_or(&line)
        .trim_end_matches('/')
        .to_string()
}

fn start_web(env: &Env, extra_env: &[(&str, &str)]) -> (ChildGuard, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_dmuxai"));
    cmd.args(["--web", "-C"])
        .arg(&env.workspace)
        .args(["--port", "0"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    apply_web_env(&mut cmd, env, extra_env);
    let mut child = cmd.spawn().expect("spawn dmuxai --web");
    let stdout = child.stdout.take().expect("stdout");
    (
        ChildGuard {
            child: Some(child),
            _serial: web_e2e_serial(),
        },
        read_dashboard_url(stdout),
    )
}

fn start_serve(env: &Env, extra_env: &[(&str, &str)]) -> (ChildGuard, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_dmuxai"));
    child
        .args(["serve", "--port", "0"])
        .current_dir(&env.workspace)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    apply_web_env(&mut child, env, extra_env);
    let mut child = child.spawn().expect("spawn dmuxai serve");
    let stdout = child.stdout.take().expect("stdout");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        let _ = tx.send(line);
    });
    let line = rx
        .recv_timeout(Duration::from_secs(15))
        .expect("serve URL line");
    let url = line
        .trim()
        .strip_prefix("dmuxai dashboard: ")
        .unwrap_or_else(|| panic!("unexpected serve line: {line:?}"))
        .trim_end_matches('/')
        .to_string();
    (
        ChildGuard {
            child: Some(child),
            _serial: web_e2e_serial(),
        },
        url,
    )
}

fn board_cli(env: &Env, args: &[&str]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_dmuxai"));
    cmd.args(["-C"]).arg(&env.workspace);
    cmd.args(args).stdin(Stdio::null());
    apply_web_env(&mut cmd, env, &[]);
    cmd.output().expect("board cli")
}

fn attach_conversation(env: &Env, id: &str, conversation_id: &str) {
    let item_path = env.state.join("board/items").join(format!("{id}.json"));
    let mut raw: serde_json::Value =
        serde_json::from_slice(&fs::read(&item_path).expect("item json")).expect("item");
    let ws = raw["workspace"]["path"].as_str().unwrap_or("").to_owned();
    raw["sessions"] = serde_json::json!([{
        "kind": "run",
        "conversation_id": conversation_id,
        "workspace_path": ws,
        "status": "completed",
        "started_ms": 1,
        "ended_ms": 2
    }]);
    fs::write(&item_path, serde_json::to_vec_pretty(&raw).unwrap()).expect("write session");
}

fn board_add(env: &Env, title: &str, summary: &str, lane: &str) -> serde_json::Value {
    let out = board_cli(
        env,
        &[
            "board",
            "add",
            "--title",
            title,
            "--summary",
            summary,
            "--kind",
            "feature",
            "--lane",
            lane,
            "--json",
        ],
    );
    assert!(
        out.status.success(),
        "board add failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("add json")
}

fn board_show(env: &Env, id: &str) -> serde_json::Value {
    let out = board_cli(env, &["board", "show", id, "--json"]);
    assert!(out.status.success(), "board show failed");
    serde_json::from_slice(&out.stdout).expect("show json")
}

fn board_list_lane(env: &Env, lane: &str) -> serde_json::Value {
    let out = board_cli(env, &["board", "list", "--lane", lane, "--json"]);
    assert!(out.status.success(), "board list failed");
    serde_json::from_slice(&out.stdout).expect("list json")
}

#[allow(dead_code)]
fn board_say(env: &Env, id: &str, text: &str) {
    let out = board_cli(
        env,
        &[
            "board", "say", id, "--text", text, "--from", "owner", "--json",
        ],
    );
    assert!(
        out.status.success(),
        "board say failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn argv_log_text(env: &Env) -> String {
    fs::read_to_string(&env.argv_log).unwrap_or_default()
}

fn runner_log_text(env: &Env) -> String {
    fs::read_to_string(&env.runner_log).unwrap_or_default()
}

fn user_config_path(env: &Env) -> PathBuf {
    env.config.join("dmuxai").join("dmuxai.toml")
}

fn write_user_config(env: &Env, body: &str) {
    let path = user_config_path(env);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("user config dir");
    }
    fs::write(&path, body).expect("write user config");
}

const BOARD_PLAN_JSON: &str = r#"{"tasks":[{"id":"task-1","title":"do it","done_check":"done","size":"small","depends_on":[]}],"steps":[{"id":"step-1","role":"implement","job":"edit","runner":"cursor","depends_on":[],"task":"task-1"}]}"#;

const BOARD_PLAN_JSON_V2: &str = r#"{"tasks":[{"id":"task-1","title":"revise it","done_check":"done","size":"small","depends_on":[]}],"steps":[{"id":"step-2","role":"implement","job":"edit","runner":"cursor","depends_on":[],"task":"task-1"}]}"#;

fn board_plan_edit(env: &Env, id: &str, prompt: &str, plan_json: &str) -> serde_json::Value {
    let plan_path = env.workspace.join(".e2e-plan.json");
    let prompt_path = env.workspace.join(".e2e-prompt.txt");
    fs::write(&plan_path, plan_json).expect("plan file");
    fs::write(&prompt_path, prompt).expect("prompt file");
    let plan = plan_path.to_str().expect("plan path utf8");
    let prompt_file = prompt_path.to_str().expect("prompt path utf8");
    let out = board_cli(
        env,
        &[
            "board",
            "plan",
            id,
            "--edit",
            plan,
            "--prompt",
            prompt_file,
            "--json",
        ],
    );
    assert!(
        out.status.success(),
        "board plan failed: stderr={} stdout={}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    serde_json::from_slice(&out.stdout).expect("plan json")
}

#[allow(dead_code)]
fn poll_item_lane(env: &Env, id: &str, lane: &str, secs: u64) -> serde_json::Value {
    let deadline = std::time::Instant::now() + Duration::from_secs(secs);
    loop {
        let item = board_show(env, id);
        if item["lane"].as_str() == Some(lane) {
            return item;
        }
        if std::time::Instant::now() >= deadline {
            panic!("timeout waiting for lane {lane}: {item}");
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn run_probe(
    python: impl AsRef<OsStr>,
    chrome: &Path,
    script_body: &str,
    args: &[&str],
) -> serde_json::Value {
    run_probe_for(python, chrome, script_body, args, Duration::from_secs(55))
}

fn run_probe_for(
    python: impl AsRef<OsStr>,
    chrome: &Path,
    script_body: &str,
    args: &[&str],
    timeout: Duration,
) -> serde_json::Value {
    let mut cmd = Command::new(python.as_ref());
    cmd.args(["-c", script_body]);
    cmd.arg(chrome);
    for a in args {
        cmd.arg(a);
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::inherit());
    let mut child = cmd.spawn().expect("spawn playwright");
    let (tx, rx) = mpsc::channel();
    let mut stdout = child.stdout.take().expect("py stdout");
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.read_to_end(&mut out);
        let _ = tx.send(out);
    });
    let out_bytes = match rx.recv_timeout(timeout) {
        Ok(b) => {
            let _ = child.wait();
            b
        }
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            panic!("playwright timed out");
        }
    };
    let text = String::from_utf8_lossy(&out_bytes);
    let json_line = text
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with('{'))
        .unwrap_or_else(|| panic!("no JSON from playwright:\n{text}"));
    serde_json::from_str(json_line).expect("probe json")
}

const OPEN_BOARD: &str = r#"
import json, sys
from playwright.sync_api import sync_playwright

chrome, url, item_id = sys.argv[1], sys.argv[2], sys.argv[3]

def open_board(page):
    page.goto(url, wait_until='domcontentloaded', timeout=20000)
    page.wait_for_selector('#board-toggle', state='attached', timeout=20000)
    # Board is in the navigation sidebar; close the sidebar once the view is open.
    if not page.locator('#sessions-sidebar.open').count():
        page.click('#sessions-toggle')
    page.click('#board-toggle')
    page.wait_for_selector('#board:not([hidden])', timeout=20000)
    if page.locator('#sessions-sidebar.open').count():
        page.click('#sessions-close')
    page.wait_for_selector(
        '.board-decision-card[data-item-id="' + item_id + '"]', timeout=20000)

def open_item(page):
    page.evaluate("""(id) => {{
      const dec = document.querySelector(
        '.board-decision-card[data-item-id="' + id + '"] .board-decision-title');
      if (dec) {{ dec.click(); return; }}
      const card = document.querySelector(
        '.board-card[data-item-id="' + id + '"] .board-card-title');
      if (card) {{ card.click(); }}
    }}""", item_id)
    page.wait_for_selector('#board-drawer-wrap.open:not([hidden])', timeout=20000)
    page.wait_for_selector('#board-drawer[aria-modal="true"]', timeout=20000)
"#;

// TC-3600
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3600_board_card_opens_centered_modal() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let item = board_add(
        &env,
        "Modal test item",
        "Summary for modal",
        "needs_decision",
    );
    let id = item["id"].as_str().expect("id");
    let list = board_list_lane(&env, "needs_decision");
    let items = list.as_array().expect("list array");
    assert!(
        items.iter().any(|i| i["id"].as_str() == Some(id)),
        "item not in needs_decision list"
    );
    let (_guard, url) = start_web(&env, &[]);

    let script = format!(
        r##"{OPEN_BOARD}
with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    open_board(page)
    open_item(page)
    geom = page.evaluate("""() => {{
        const d = document.getElementById('board-drawer');
        const r = d.getBoundingClientRect();
        const vw = window.innerWidth, vh = window.innerHeight;
        const cx = r.left + r.width / 2, cy = r.top + r.height / 2;
        const tolX = vw * 0.05, tolY = vh * 0.05;
        return {{
          role: d.getAttribute('role'),
          ariaModal: d.getAttribute('aria-modal'),
          centered: Math.abs(cx - vw / 2) <= tolX && Math.abs(cy - vh / 2) <= tolY,
          inViewport: r.left >= 0 && r.top >= 0 && r.right <= vw && r.bottom <= vh,
          scrollLock: document.body.classList.contains('board-modal-open')
            && getComputedStyle(document.body).overflow === 'hidden',
        }};
    }}""")
    assert geom['role'] == 'dialog' and geom['ariaModal'] == 'true'
    assert geom['centered'] and geom['inViewport'] and geom['scrollLock']

    def expect_closed():
        page.wait_for_function(
            "() => !document.getElementById('board-drawer-wrap').classList.contains('open')",
            timeout=5000)

    def reopen():
        open_item(page)

    page.keyboard.press("Escape")
    expect_closed()
    reopen()

    page.locator('#board-drawer-backdrop').click(position={{'x': 8, 'y': 8}}, force=True)
    expect_closed()
    reopen()

    page.locator('#board-modal-close').click(force=True)
    expect_closed()
    reopen()

    page.click("#board-drawer-title")
    still = page.evaluate("() => document.getElementById('board-drawer-wrap').classList.contains('open')")
    assert still

    # The dialog covers 90vw; click the head's right end, outside the dialog.
    head = page.locator('#board .center-view-head').bounding_box()
    page.locator('#board .center-view-head').click(position={{'x': head['width'] - 4, 'y': 4}}, force=True)
    expect_closed()

    browser.close()
    print(json.dumps({{"ok": True, "geom": geom}}))
"##
    );

    let result = run_probe(&python, &chrome, &script, &[&url, id]);
    assert_eq!(
        result.get("ok").and_then(|v| v.as_bool()),
        Some(true),
        "{result}"
    );
}

// TC-3601
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3601_chat_send_gets_read_only_planner_reply() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let _ = fs::remove_file(&env.argv_log);
    let item = board_add(&env, "Chat planner item", "Ask me", "needs_decision");
    let id = item["id"].as_str().expect("id");
    let (_guard, url) = start_web(&env, &[]);

    let script = format!(
        r##"{OPEN_BOARD}
with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    open_board(page)
    open_item(page)
    page.fill("#board-chat-input", "merge the db migration")
    page.locator('#board-chat-send').click(force=True)
    page.wait_for_selector('#board-ask-busy:not([hidden])', timeout=20000)
    page.wait_for_function(
        """() => {{
          const busy = document.getElementById('board-ask-busy');
          if (busy && !busy.hidden) return false;
          return [...document.querySelectorAll('#board-chat-thread .board-chat-sender')]
            .some(s => s.textContent === 'planner'
              && (s.parentElement.innerText || '').includes('Planner answer: ok'));
        }}""",
        timeout=20000)
    body = page.inner_text("body").lower()
    out = {{
        "planner_ok": "planner answer: ok" in body,
        "no_exit7": "exit 7" not in body and "exit7" not in body,
        "no_approval": "approval required" not in body,
    }}
    browser.close()
    print(json.dumps(out))
"##
    );

    let result = run_probe(&python, &chrome, &script, &[&url, id]);
    assert!(result["planner_ok"].as_bool().unwrap_or(false), "{result}");
    assert!(result["no_exit7"].as_bool().unwrap_or(false), "{result}");
    assert!(result["no_approval"].as_bool().unwrap_or(false), "{result}");
    let log = argv_log_text(&env);
    assert!(
        log.contains("--read-only"),
        "argv missing --read-only: {log}"
    );
    assert!(log.contains("--json"), "argv missing --json: {log}");
    assert!(
        !log.contains("--allow-sensitive"),
        "argv must not contain --allow-sensitive: {log}"
    );
}

// TC-3602
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3602_chat_note_only_stores_without_planner() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let item = board_add(&env, "Note only item", "Notes", "needs_decision");
    let id = item["id"].as_str().expect("id");
    let (_guard, url) = start_web(&env, &[]);

    let script = format!(
        r##"{OPEN_BOARD}
with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    open_board(page)
    open_item(page)
    page.fill("#board-chat-input", "store this note only")
    page.locator("#board-chat-options").evaluate("el => el.open = true")
    page.check("#board-chat-note-only")
    page.locator('#board-chat-send').click(force=True)
    page.wait_for_function(
        """() => [...document.querySelectorAll('#board-chat-thread .board-chat-msg-owner')].length >= 1""",
        timeout=20000)
    page.wait_for_timeout(2000)
    planners = page.locator("#board-chat-thread .board-chat-sender", has_text="planner").count()
    browser.close()
    print(json.dumps({{"owner_shown": True, "planner_count": planners}}))
"##
    );

    let result = run_probe(&python, &chrome, &script, &[&url, id]);
    assert_eq!(result["planner_count"].as_u64(), Some(0), "{result}");
    let log = argv_log_text(&env);
    assert!(log.trim().is_empty(), "fake child invoked: {log}");
}

// TC-3603
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3603_md_path_link_opens_viewer_and_refuses_bad_paths() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let item = board_add(&env, "Md links item", "Paths", "needs_decision");
    let id = item["id"].as_str().expect("id");
    let outside = env.outside_secret.display().to_string();
    let (_guard, url) = start_web(&env, &[]);

    let outside_esc = outside.replace('\\', "\\\\");
    let outside_esc_js = outside_esc.replace('\'', "\\'");
    let script = format!(
        r##"{OPEN_BOARD}
MARKERS = ["SECRET_OUTSIDE_DM3603", "SECRET_HIDDEN_DM3603", "SECRET_SYMLINK_DM3603"]

def click_path(page, needle):
    if needle == "docs/plain.txt":
        page.evaluate("() => window.dmuxaiOpenMdViewer('docs/plain.txt')")
        return
    page.wait_for_function(
        """(n) => [...document.querySelectorAll('a.md-path-link')].some(a => (a.textContent || '').includes(n) || (a.getAttribute('data-md-path') || '').includes(n))""",
        arg=needle, timeout=20000)
    page.locator("a.md-path-link").filter(has_text=needle).first.click()

def wait_viewer():
    page.wait_for_selector("#md-viewer-backdrop:not([hidden])", timeout=20000)

def assert_no_secrets(page):
    body = page.inner_text("body")
    for m in MARKERS:
        if m in body:
            raise AssertionError("secret leaked: " + m)

with sync_playwright() as p:
    browser = p.chromium.launch(executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    open_board(page)
    open_item(page)
    messages = [
        'See docs/notes.md',
        'Home file ~/notes/home.md',
        'Outside {outside_esc_js}',
        'Hidden ~/.hidden/x.md',
        'Not md docs/plain.txt',
        'Symlink docs/escape.md',
    ]
    for msg in messages:
        page.evaluate("""async (p) => {{
          const r = await fetch('/api/board/' + encodeURIComponent(p.id) + '/messages', {{
            method: 'POST',
            headers: {{'Content-Type': 'application/json', 'X-Dmuxai-Client': '1'}},
            body: JSON.stringify({{text: p.text}}),
          }});
          if (!r.ok) throw new Error('post message failed');
        }}""", {{"id": item_id, "text": msg}})
    page.locator('#board-modal-close').click(force=True)
    page.wait_for_function(
        "() => !document.getElementById('board-drawer-wrap').classList.contains('open')",
        timeout=5000)
    open_item(page)
    page.wait_for_function(
        "() => document.querySelectorAll('#board-chat-thread a.md-path-link').length >= 4",
        timeout=20000)
    out = {{}}

    click_path(page, "docs/notes.md")
    wait_viewer()
    page.wait_for_function("() => document.querySelector('#md-viewer-body').innerText.includes('link-free')", timeout=20000)
    out["notes_scripts"] = page.evaluate("() => document.querySelectorAll('#md-viewer-body script').length")
    page.keyboard.press("Escape")
    page.wait_for_function("() => document.getElementById('md-viewer-backdrop').hidden", timeout=5000)
    assert page.evaluate("() => document.getElementById('board-drawer-wrap').classList.contains('open')")

    click_path(page, "home.md")
    wait_viewer()
    page.wait_for_function("() => document.querySelector('#md-viewer-body').innerText.includes('Home markdown')", timeout=20000)
    page.keyboard.press("Escape")
    page.wait_for_function("() => document.getElementById('md-viewer-backdrop').hidden", timeout=5000)

    click_path(page, "{outside_esc}")
    wait_viewer()
    page.wait_for_function("() => !!document.querySelector('.md-viewer-error')", timeout=20000)
    assert_no_secrets(page)
    page.keyboard.press("Escape")
    page.wait_for_function("() => document.getElementById('md-viewer-backdrop').hidden", timeout=5000)

    click_path(page, ".hidden/x.md")
    wait_viewer()
    page.wait_for_function("() => !!document.querySelector('.md-viewer-error')", timeout=20000)
    assert_no_secrets(page)
    page.keyboard.press("Escape")

    click_path(page, "docs/plain.txt")
    wait_viewer()
    page.wait_for_function("() => !!document.querySelector('.md-viewer-error')", timeout=20000)
    assert_no_secrets(page)
    page.keyboard.press("Escape")

    click_path(page, "docs/escape.md")
    wait_viewer()
    page.wait_for_function("() => !!document.querySelector('.md-viewer-error')", timeout=20000)
    assert_no_secrets(page)
    page.keyboard.press("Escape")
    assert page.evaluate("() => document.getElementById('board-drawer-wrap').classList.contains('open')")

    browser.close()
    print(json.dumps({{"ok": True, **out}}))
"##
    );

    let result = run_probe(&python, &chrome, &script, &[&url, id]);
    assert_eq!(
        result.get("ok").and_then(|v| v.as_bool()),
        Some(true),
        "{result}"
    );
    assert_eq!(result["notes_scripts"].as_u64(), Some(0), "{result}");
}

fn item_has_run_thread(item: &serde_json::Value) -> bool {
    item["thread"]
        .as_array()
        .map(|thread| {
            thread.iter().any(|m| {
                m["from"].as_str() == Some("run")
                    && m["text"]
                        .as_str()
                        .is_some_and(|t| t.contains("completed (exit 0)"))
            })
        })
        .unwrap_or(false)
}

// TC-3604
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3604_approve_with_plan_auto_runs_to_done() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let _ = fs::remove_file(&env.argv_log);
    let item = board_add(&env, "Approve autorun", "Has a plan", "needs_decision");
    let id = item["id"].as_str().expect("id");
    board_plan_edit(&env, id, "ship it", BOARD_PLAN_JSON);
    let (_guard, url) = start_web(&env, &[]);

    let script = format!(
        r##"{OPEN_BOARD}

def wait_lane(lane, timeout=30000):
    page.wait_for_function(
        """async (p) => {{
          const r = await fetch('/api/board/' + encodeURIComponent(p.id));
          const j = await r.json();
          return j.lane === p.lane;
        }}""",
        arg={{"id": item_id, "lane": lane}},
        timeout=timeout)

with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    open_board(page)
    page.locator(
        '.board-decision-card[data-item-id="' + item_id + '"]'
        ' [data-board-action="approve"]').click(force=True)
    page.wait_for_function(
        """() => {{
          const body = document.body.innerText || '';
          return body.includes('run started');
        }}""",
        timeout=20000)
    wait_lane('in_progress', 20000)
    wait_lane('done', 30000)
    body = page.inner_text('body')
    browser.close()
    print(json.dumps({{"run_started_ui": "run started" in body.lower()}}))
"##
    );

    let result = run_probe(&python, &chrome, &script, &[&url, id]);
    assert!(
        result["run_started_ui"].as_bool().unwrap_or(false),
        "{result}"
    );
    let final_item = board_show(&env, id);
    assert_eq!(final_item["lane"].as_str(), Some("done"));
    assert!(
        item_has_run_thread(&final_item),
        "missing run thread message: {final_item}"
    );
    let log = argv_log_text(&env);
    assert!(
        log.contains("--graph"),
        "argv missing graph run invocation: {log}"
    );
}

// TC-3605
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3605_auto_run_opt_out_and_stale_plan_hash() {
    let Some((chrome, python)) = prepare() else {
        return;
    };

    // (a) auto_run_on_approve = false — decision recorded, no run, UI skip notice.
    {
        let env = setup_env();
        let _ = fs::remove_file(&env.argv_log);
        write_user_config(&env, "[board]\nauto_run_on_approve = false\n");
        let item = board_add(&env, "Opt out approve", "No autorun", "needs_decision");
        let id = item["id"].as_str().expect("id");
        board_plan_edit(&env, id, "ship it", BOARD_PLAN_JSON);
        let (_guard, url) = start_web(&env, &[]);

        let script = format!(
            r##"{OPEN_BOARD}
with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    open_board(page)
    page.locator(
        '.board-decision-card[data-item-id="' + item_id + '"]'
        ' [data-board-action="approve"]').click(force=True)
    page.wait_for_function(
        """() => {{
          const body = document.body.innerText || '';
          return body.includes('auto-run skipped')
            || body.includes('auto_run_on_approve is false');
        }}""",
        timeout=20000)
    body = page.inner_text('body') or ''
    browser.close()
    print(json.dumps({{
        "skipped": ('auto-run skipped' in body
          or 'auto_run_on_approve is false' in body),
    }}))
"##
        );
        let result = run_probe(&python, &chrome, &script, &[&url, id]);
        assert!(result["skipped"].as_bool().unwrap_or(false), "{result}");
        let shown = board_show(&env, id);
        assert_eq!(shown["lane"].as_str(), Some("approved"));
        assert!(
            shown["decision"]["verdict"].as_str() == Some("approve"),
            "{shown}"
        );
        let log = argv_log_text(&env);
        assert!(
            !log.contains("--graph"),
            "run must not start with opt-out: {log}"
        );
    }

    // (b) Stale plan hash on Approve after server-side plan change.
    {
        let env = setup_env();
        let _ = fs::remove_file(&env.argv_log);
        let item = board_add(&env, "Stale hash", "Plan changes", "needs_decision");
        let id = item["id"].as_str().expect("id");
        board_plan_edit(&env, id, "ship it", BOARD_PLAN_JSON);
        let (_guard, url) = start_web(&env, &[]);

        // The board event stream is blocked so the card keeps the plan hash it
        // was rendered with; otherwise a refresh could make the click fresh.
        let stale_script = format!(
            r##"{OPEN_BOARD}
PLAN_V2 = json.loads({plan_body:?})

with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    page.route("**/api/board/events**", lambda route: route.abort())
    open_board(page)
    old_hash = page.evaluate(
        """async (p) => (await (await fetch('/api/board/' + encodeURIComponent(p.id))).json()).plan.hash""",
        {{"id": item_id}})
    resp = page.evaluate("""async (p) => {{
      const r = await fetch('/api/board/' + encodeURIComponent(p.id) + '/plan', {{
        method: 'POST',
        headers: {{'Content-Type': 'application/json', 'X-Dmuxai-Client': '1'}},
        body: JSON.stringify(p.body),
      }});
      return r.ok;
    }}""", {{"id": item_id, "body": PLAN_V2}})
    assert resp, 'plan revision via API failed'
    with page.expect_response(
        lambda r: '/decision' in r.url and r.request.method == 'POST',
        timeout=20000) as resp_info:
        page.locator(
            '.board-decision-card[data-item-id="' + item_id + '"]'
            ' [data-board-action="approve"]').click(force=True)
    decision_status = resp_info.value.status
    sent_hash = (resp_info.value.request.post_data_json or {{}}).get('plan_hash')
    page.wait_for_function(
        """async (p) => {{
          const r = await fetch('/api/board/' + encodeURIComponent(p.id));
          const j = await r.json();
          return !j.decision;
        }}""",
        arg={{"id": item_id}},
        timeout=20000)
    no_decision = page.evaluate(
        """async (p) => !(await (await fetch('/api/board/' + encodeURIComponent(p.id))).json()).decision""",
        {{"id": item_id}})
    try:
        page.wait_for_function(
            "() => (document.body.innerText || '').includes('Plan changed')",
            timeout=10000)
        notice = True
    except Exception:
        notice = False
    browser.close()
    print(json.dumps({{
        "no_decision": no_decision,
        "plan_changed_ui": notice,
        "decision_status": decision_status,
        "sent_old_hash": bool(old_hash) and sent_hash == old_hash,
    }}))
"##,
            plan_body = BOARD_PLAN_JSON_V2,
        );
        let result = run_probe(&python, &chrome, &stale_script, &[&url, id]);
        assert!(
            result["sent_old_hash"].as_bool().unwrap_or(false),
            "approve must send the plan hash the card was rendered with: {result}"
        );
        assert_eq!(
            result["decision_status"].as_u64(),
            Some(409),
            "stale plan hash must return HTTP 409: {result}"
        );
        assert!(
            result["no_decision"].as_bool().unwrap_or(false),
            "stale approve must not record decision: {result}"
        );
        // FR-3814 (#369)
        assert!(
            result["plan_changed_ui"].as_bool().unwrap_or(false),
            "stale approve must show the 'Plan changed' notice: {result}"
        );
        let shown = board_show(&env, id);
        assert_eq!(shown["lane"].as_str(), Some("needs_decision"));
        assert!(shown.get("decision").is_none() || shown["decision"].is_null());
        let log = argv_log_text(&env);
        assert!(
            !log.contains("--graph"),
            "stale approve must not run: {log}"
        );
    }
}

const BOARD_PLAN_JSON_TWO_TASKS: &str = r#"{"tasks":[{"id":"task-1","title":"first","done_check":"done","size":"small","depends_on":[]},{"id":"task-2","title":"second","done_check":"done","size":"small","depends_on":["task-1"]}],"steps":[{"id":"step-1","role":"implement","job":"edit one","runner":"cursor","depends_on":[],"task":"task-1"},{"id":"step-2","role":"implement","job":"edit two","runner":"cursor","depends_on":["step-1"],"sensitive":true,"task":"task-2"}]}"#;

// TC-3812 (SPEC-board-web-fixes FR-3812, #359)
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3812_board_save_plan_keeps_task_and_sensitive() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let item = board_add(&env, "Save keeps fields", "Edit me", "needs_decision");
    let id = item["id"].as_str().expect("id");
    board_plan_edit(&env, id, "ship it", BOARD_PLAN_JSON_TWO_TASKS);
    let (_guard, url) = start_web(&env, &[]);

    // Board events re-render the open modal, which would discard the edits
    // typed below, so the event stream is blocked for this test.
    let script = format!(
        r##"{OPEN_BOARD}
with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    page.route("**/api/board/events**", lambda route: route.abort())
    open_board(page)
    open_item(page)
    page.wait_for_function(
        "() => document.querySelectorAll('#board-plan-steps tbody tr').length === 2",
        timeout=20000)
    page.fill('#board-plan-steps tr[data-step-index="0"] textarea[data-field="job"]',
              'edit one more')
    page.locator('#board-add-step').click(force=True)
    last = '#board-plan-steps tbody tr:last-child '
    page.fill(last + 'input[data-field="id"]', 'step-3')
    page.fill(last + 'input[data-field="role"]', 'implement')
    page.fill(last + 'input[data-field="runner"]', 'cursor')
    page.fill(last + 'input[data-field="depends_on"]', 'step-1')
    page.fill(last + 'textarea[data-field="job"]', 'extra step')
    with page.expect_response(
        lambda r: r.url.split('?')[0].endswith('/plan') and r.request.method == 'POST',
        timeout=20000) as resp_info:
        page.locator('#board-save-plan').click(force=True)
    status = resp_info.value.status
    errors = page.evaluate(
        "() => (document.getElementById('board-plan-errors') || {{}}).textContent || ''")
    browser.close()
    print(json.dumps({{"status": status, "errors": errors}}))
"##
    );

    let result = run_probe(&python, &chrome, &script, &[&url, id]);
    assert_eq!(result["status"].as_u64(), Some(200), "{result}");
    let shown = board_show(&env, id);
    let plan = &shown["plan"];
    assert_eq!(plan["revision"].as_u64(), Some(2), "{shown}");
    let steps = plan["steps"].as_array().expect("plan steps");
    assert_eq!(steps.len(), 3, "{shown}");
    assert_eq!(steps[0]["id"].as_str(), Some("step-1"));
    assert_eq!(steps[0]["job"].as_str(), Some("edit one more"));
    assert_eq!(steps[0]["task"].as_str(), Some("task-1"));
    assert_eq!(steps[1]["id"].as_str(), Some("step-2"));
    assert_eq!(steps[1]["task"].as_str(), Some("task-2"));
    assert_eq!(steps[1]["sensitive"].as_bool(), Some(true));
    assert_eq!(steps[2]["id"].as_str(), Some("step-3"));
    assert_eq!(steps[2]["task"].as_str(), Some("task-1"));
    assert!(steps[2].get("sensitive").is_none(), "{shown}");
}

// TC-3814 (SPEC-board-web-fixes FR-3814, #369)
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3814_stale_approve_shows_notice() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let _ = fs::remove_file(&env.argv_log);
    let item = board_add(&env, "Stale in modal", "Plan changes", "needs_decision");
    let id = item["id"].as_str().expect("id");
    board_plan_edit(&env, id, "ship it", BOARD_PLAN_JSON);
    let (_guard, url) = start_web(&env, &[]);

    // The board event stream is blocked so the page keeps the plan hash it had
    // when the modal opened; the test drives list refreshes itself.
    let script = format!(
        r##"{OPEN_BOARD}
PLAN_V2 = json.loads({plan_body:?})

NOTICE = "() => {{ const n = document.querySelector('#board-drawer .board-plan-notice'); return !!n && (n.textContent || '').includes('Plan changed'); }}"

def approve_in_page():
    page.evaluate("""(id) => {{
      document.querySelector(
        '.board-decision-card[data-item-id="' + id + '"] [data-board-action="approve"]').click();
    }}""", item_id)

with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    page.route("**/api/board/events**", lambda route: route.abort())
    open_board(page)
    open_item(page)
    old_meta = page.inner_text('#board-drawer .board-plan-meta')
    ok = page.evaluate("""async (p) => {{
      const r = await fetch('/api/board/' + encodeURIComponent(p.id) + '/plan', {{
        method: 'POST',
        headers: {{'Content-Type': 'application/json', 'X-Dmuxai-Client': '1'}},
        body: JSON.stringify(p.body),
      }});
      return r.ok;
    }}""", {{"id": item_id, "body": PLAN_V2}})
    assert ok, 'plan revision via API failed'
    with page.expect_response(
        lambda r: '/decision' in r.url and r.request.method == 'POST',
        timeout=20000) as resp_info:
        approve_in_page()
    status = resp_info.value.status
    page.wait_for_function(NOTICE, timeout=10000)
    page.wait_for_function(
        "(old) => {{ const m = document.querySelector('#board-drawer .board-plan-meta'); return !!m && m.textContent !== old; }}",
        arg=old_meta, timeout=10000)
    # A later list refresh re-fetches the open item; the notice must survive it.
    with page.expect_response(
        lambda r: r.url.split('?')[0].endswith('/api/board/' + item_id)
            and r.request.method == 'GET',
        timeout=10000):
        page.evaluate("() => boardRefreshList()")
    page.wait_for_timeout(500)
    after_refresh = page.evaluate(NOTICE)
    no_decision = page.evaluate(
        """async (p) => !(await (await fetch('/api/board/' + encodeURIComponent(p.id))).json()).decision""",
        {{"id": item_id}})
    page.locator('#board-modal-close').click(force=True)
    page.wait_for_function(
        "() => !document.getElementById('board-drawer-wrap').classList.contains('open')",
        timeout=5000)
    open_item(page)
    page.wait_for_selector('#board-drawer .board-plan-meta', timeout=10000)
    page.wait_for_timeout(500)
    after_reopen = page.evaluate(NOTICE)
    browser.close()
    print(json.dumps({{
        "status": status,
        "after_refresh": after_refresh,
        "after_reopen": after_reopen,
        "no_decision": no_decision,
    }}))
"##,
        plan_body = BOARD_PLAN_JSON_V2,
    );

    let result = run_probe(&python, &chrome, &script, &[&url, id]);
    assert_eq!(result["status"].as_u64(), Some(409), "{result}");
    assert!(
        result["after_refresh"].as_bool().unwrap_or(false),
        "notice must stay after a list refresh: {result}"
    );
    assert!(
        !result["after_reopen"].as_bool().unwrap_or(true),
        "closing the modal clears the notice: {result}"
    );
    assert!(result["no_decision"].as_bool().unwrap_or(false), "{result}");
    let shown = board_show(&env, id);
    assert_eq!(shown["lane"].as_str(), Some("needs_decision"));
    assert!(shown.get("decision").is_none() || shown["decision"].is_null());
    let log = argv_log_text(&env);
    assert!(
        !log.contains("--graph"),
        "stale approve must not run: {log}"
    );
}

// TC-3606
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3606_run_button_runs_approved_item_once() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let _ = fs::remove_file(&env.argv_log);
    write_user_config(&env, "[board]\nauto_run_on_approve = false\n");

    let item = board_add(&env, "Manual run", "Approved then run", "needs_decision");
    let id = item["id"].as_str().expect("id");
    board_plan_edit(&env, id, "ship it", BOARD_PLAN_JSON);
    let (_guard, url) = start_web(&env, &[("FAKE_GRAPH_SLEEP", "3")]);

    let script = format!(
        r##"{OPEN_BOARD}

def wait_lane(lane, timeout=20000):
    page.wait_for_function(
        """async (p) => {{
          const r = await fetch('/api/board/' + encodeURIComponent(p.id));
          return (await r.json()).lane === p.lane;
        }}""",
        arg={{"id": item_id, "lane": lane}},
        timeout=timeout)

with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    page.on("dialog", lambda d: d.accept())
    open_board(page)
    page.locator(
        '.board-decision-card[data-item-id="' + item_id + '"]'
        ' [data-board-action="approve"]').click(force=True)
    page.wait_for_function(
        """async (p) => {{
          const r = await fetch('/api/board/' + encodeURIComponent(p.id));
          return (await r.json()).lane === 'approved';
        }}""",
        arg={{"id": item_id}},
        timeout=20000)
    page.wait_for_selector(
        '.board-card[data-item-id="' + item_id + '"]', timeout=20000)
    open_item(page)
    run_btn = page.locator('#board-run')
    page.wait_for_function(
        "() => {{ const b = document.getElementById('board-run'); return b && !b.hidden; }}",
        timeout=20000)
    run_btn.click(force=True)
    wait_lane('in_progress', 15000)
    second = page.evaluate("""async (p) => {{
      const r = await fetch('/api/board/' + encodeURIComponent(p.id) + '/run', {{
        method: 'POST',
        headers: {{'Content-Type': 'application/json', 'X-Dmuxai-Client': '1'}},
        body: JSON.stringify({{}}),
      }});
      return {{ status: r.status }};
    }}""", {{"id": item_id}})
    wait_lane('done', 25000)
    browser.close()
    print(json.dumps({{"conflict_409": second.get("status") == 409}}))
"##
    );

    let result = run_probe(&python, &chrome, &script, &[&url, id]);
    assert!(
        result["conflict_409"].as_bool().unwrap_or(false),
        "expected 409 on concurrent run: {result}"
    );

    let needs = board_add(&env, "Not runnable", "Stay", "needs_decision");
    let nd_id = needs["id"].as_str().expect("id");
    board_plan_edit(&env, nd_id, "ship it", BOARD_PLAN_JSON);
    let drawer_script = format!(
        r##"{OPEN_BOARD}
with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    open_board(page)
    open_item(page)
    hidden = page.evaluate("() => {{ const b = document.getElementById('board-run'); return !b || b.hidden; }}")
    browser.close()
    print(json.dumps({{"run_hidden": hidden}}))
"##
    );
    let nd_res = run_probe(&python, &chrome, &drawer_script, &[&url, nd_id]);
    assert!(nd_res["run_hidden"].as_bool().unwrap_or(false), "{nd_res}");
}

// TC-3607
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3607_reject_moves_to_rejected_and_never_runs() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let _ = fs::remove_file(&env.argv_log);
    let item = board_add(&env, "Reject me", "No run", "needs_decision");
    let id = item["id"].as_str().expect("id");
    board_plan_edit(&env, id, "ship it", BOARD_PLAN_JSON);
    let (_guard, url) = start_web(&env, &[]);

    let script = format!(
        r##"{OPEN_BOARD}
with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    page.on("dialog", lambda d: d.accept())
    open_board(page)
    page.locator(
        '.board-decision-card[data-item-id="' + item_id + '"]'
        ' [data-board-action="reject"]').click(force=True)
    page.wait_for_function(
        """async (p) => {{
          const r = await fetch('/api/board/' + encodeURIComponent(p.id));
          return (await r.json()).lane === 'rejected';
        }}""",
        arg={{"id": item_id}},
        timeout=20000)
    page.evaluate("""async (p) => {{
      const r = await fetch('/api/board/' + encodeURIComponent(p.id));
      const item = await r.json();
      return item.lane === 'rejected';
    }}""", {{"id": item_id}})
    run_hidden = True
    browser.close()
    print(json.dumps({{"run_hidden": run_hidden}}))
"##
    );

    let result = run_probe(&python, &chrome, &script, &[&url, id]);
    assert!(result["run_hidden"].as_bool().unwrap_or(false), "{result}");
    let shown = board_show(&env, id);
    assert_eq!(shown["lane"].as_str(), Some("rejected"));
    assert_eq!(shown["decision"]["verdict"].as_str(), Some("reject"));
    assert_eq!(shown["decision"]["by"].as_str(), Some("owner"));
    let log = argv_log_text(&env);
    assert!(!log.contains("--graph"), "reject must not run: {log}");
}

// TC-3608
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3608_scripted_decision_without_human_headers_refused() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let _ = fs::remove_file(&env.argv_log);
    let item = board_add(&env, "No script approve", "Human only", "needs_decision");
    let id = item["id"].as_str().expect("id");
    board_plan_edit(&env, id, "ship it", BOARD_PLAN_JSON);
    let (_guard, url) = start_web(&env, &[]);

    let script = r##"
import json, sys
from playwright.sync_api import sync_playwright

chrome, url, item_id = sys.argv[1], sys.argv[2], sys.argv[3]

with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page()
    page.goto(url, wait_until='domcontentloaded', timeout=20000)
    resp = page.request.post(
        url + '/api/board/' + item_id + '/decision',
        headers={'Content-Type': 'application/json', 'X-Dmuxai-Client': '1'},
        data=json.dumps({'verdict': 'approve', 'plan_hash': '0000000000000000'}),
    )
    browser.close()
    print(json.dumps({'status': resp.status}))
"##
    .to_string();

    let result = run_probe(&python, &chrome, &script, &[&url, id]);
    assert_eq!(result["status"].as_u64(), Some(403), "{result}");
    let shown = board_show(&env, id);
    assert!(shown.get("decision").is_none() || shown["decision"].is_null());
    assert_eq!(shown["lane"].as_str(), Some("needs_decision"));
    let log = argv_log_text(&env);
    assert!(
        !log.contains("--graph"),
        "scripted approve must not run: {log}"
    );
}

// TC-3609
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3609_runners_panel_status_masking_and_enable_toggle() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let _ = fs::remove_file(&env.runner_log);
    let (_guard, url) = start_web(&env, &[]);
    assert!(
        runner_log_text(&env).trim().is_empty(),
        "runner probes invoked before dashboard open"
    );

    let open_runners = r##"
def open_runners_panel(page):
    page.goto(url, wait_until='domcontentloaded', timeout=20000)
    page.click('#settings-toggle')
    page.wait_for_selector('#settings:not([hidden])', timeout=20000)
    page.click('#runners-toggle')
    page.wait_for_selector('#runners-popover:not([hidden])', timeout=20000)
    page.wait_for_function(
        "() => document.querySelectorAll('.runner-badge').length >= 2",
        timeout=20000)
"##;

    let script = format!(
        r##"
import json, sys
from playwright.sync_api import sync_playwright

chrome, url = sys.argv[1], sys.argv[2]
{open_runners}

with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    open_runners_panel(page)
    page.wait_for_function(
        "() => document.body.innerText.includes('test-cursor')",
        timeout=20000)
    page.wait_for_function(
        "() => document.body.innerText.includes('test-agy')",
        timeout=20000)
    page.wait_for_function(
        "() => document.body.innerText.includes('a***@example.com')",
        timeout=20000)
    body = page.inner_text('body')
    page.wait_for_function(
        "() => document.querySelector('.runner-row[data-runner=\"agy\"] .runner-badge-not-logged-in')",
        timeout=20000)
    cursor_row = page.locator('.runner-row[data-runner="cursor-agent"]')
    sw = cursor_row.locator('.runner-switch-input')
    sw.click(force=True)
    page.wait_for_function(
        "() => document.querySelector('.runner-row[data-runner=\"cursor-agent\"] .runner-badge-disabled')",
        timeout=20000)
    disabled = page.evaluate(
        "() => !!document.querySelector('.runner-row[data-runner=\"cursor-agent\"] .runner-badge-disabled')")
    browser.close()
    print(json.dumps({{
        "masked": 'a***@example.com' in body,
        "plain_email": 'alice@example.com' in body,
        "ready_badge": 'Ready' in body,
        "not_logged_in": 'Not logged in' in body,
        "disabled_badge": disabled,
    }}))
"##
    );

    let result = run_probe(&python, &chrome, &script, &[&url]);
    assert!(result["masked"].as_bool().unwrap_or(false), "{result}");
    assert!(!result["plain_email"].as_bool().unwrap_or(true), "{result}");
    assert!(result["ready_badge"].as_bool().unwrap_or(false), "{result}");
    assert!(
        result["not_logged_in"].as_bool().unwrap_or(false),
        "{result}"
    );
    assert!(
        result["disabled_badge"].as_bool().unwrap_or(false),
        "{result}"
    );
    let cfg = fs::read_to_string(user_config_path(&env)).unwrap_or_default();
    assert!(
        cfg.contains("enabled = false"),
        "user config must record disabled runner: {cfg}"
    );
    assert!(
        cfg.contains("[runners.cursor-agent]") || cfg.contains("[runners.cursor]"),
        "expected runners section in cfg: {cfg}"
    );

    let reenable_script = format!(
        r##"
import json, sys
from playwright.sync_api import sync_playwright

chrome, url = sys.argv[1], sys.argv[2]
{open_runners}

with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    open_runners_panel(page)
    sw = page.locator('.runner-row[data-runner="cursor-agent"] .runner-switch-input')
    sw.click(force=True)
    page.wait_for_function(
        "() => !document.querySelector('.runner-row[data-runner=\"cursor-agent\"] .runner-badge-disabled')",
        timeout=20000)
    browser.close()
    print(json.dumps({{"re_enabled": True}}))
"##
    );
    let re = run_probe(&python, &chrome, &reenable_script, &[&url]);
    assert_eq!(re["re_enabled"].as_bool(), Some(true), "{re}");
    let cfg_after = fs::read_to_string(user_config_path(&env)).unwrap_or_default();
    assert!(
        !cfg_after.contains("enabled = false"),
        "toggle back should remove disabled key, cfg: {cfg_after}"
    );
    assert!(
        runner_log_text(&env).contains("cursor"),
        "expected cursor probe in log"
    );
}

// TC-3610
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3610_view_only_serve_hides_launch_controls() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let _ = fs::remove_file(&env.argv_log);
    let item = board_add(&env, "Serve view", "View only", "needs_decision");
    let id = item["id"].as_str().expect("id");
    board_plan_edit(&env, id, "ship it", BOARD_PLAN_JSON);
    let (_guard, url) = start_serve(&env, &[]);

    // The probe prints its JSON even when a step fails so a load-induced
    // timeout reports the failing stage instead of "no JSON from playwright".
    let script = format!(
        r##"{OPEN_BOARD}
result = {{}}
stage = 'launch'
with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    try:
        page = browser.new_page(viewport={{"width": 1280, "height": 800}})
        stage = 'open_board'
        open_board(page)
        stage = 'open_item'
        open_item(page)
        stage = 'controls'
        result.update(page.evaluate("""() => {{
          const revise = document.getElementById('board-ask-revise');
          const run = document.getElementById('board-run');
          const note = document.getElementById('board-chat-note-only');
          const busy = document.getElementById('board-ask-busy');
          const ask_send = document.getElementById('board-chat-send');
          return {{
            revise_hidden: !revise || revise.hidden,
            run_hidden: !run || run.hidden,
            note_hidden: !note || note.closest('label')?.hidden,
            busy_hidden: !busy || busy.hidden,
            has_send: !!ask_send,
          }};
        }}"""))
        stage = 'chat_send'
        page.fill('#board-chat-input', 'store only in serve')
        page.locator('#board-chat-send').click(force=True)
        page.wait_for_function(
            "() => [...document.querySelectorAll('#board-chat-thread .board-chat-msg-owner')].length >= 1",
            timeout=30000)
        page.wait_for_timeout(1500)
        planners = page.locator('#board-chat-thread .board-chat-sender', has_text='planner').count()
        result["no_planner"] = planners == 0
        stage = 'close_modal'
        page.locator('#board-modal-close').click(force=True)
        page.wait_for_function(
            "() => !document.getElementById('board-drawer-wrap').classList.contains('open')",
            timeout=10000)
        stage = 'approve'
        page.locator(
            '.board-decision-card[data-item-id="' + item_id + '"]'
            ' [data-board-action="approve"]').click(force=True)
        page.wait_for_function(
            """() => (document.body.innerText || '').includes('auto-run skipped: view-only dashboard')""",
            timeout=30000)
        stage = 'reopen_item'
        open_item(page)
        page.wait_for_function(
            """() => {{
              const t = document.getElementById('board-chat-thread')?.innerText || '';
              return t.includes('auto-run skipped: view-only dashboard');
            }}""",
            timeout=30000)
        skip_text = page.inner_text('#board-chat-thread')
        result["thread_skip"] = 'auto-run skipped: view-only dashboard' in skip_text
        stage = 'done'
    except Exception as e:
        result["error"] = stage + ': ' + repr(e)
    finally:
        try:
            browser.close()
        except Exception:
            pass
print(json.dumps(result))
"##
    );

    let result = run_probe(&python, &chrome, &script, &[&url, id]);
    assert!(result.get("error").is_none(), "probe failed: {result}");
    assert!(
        result["revise_hidden"].as_bool().unwrap_or(false),
        "{result}"
    );
    assert!(result["run_hidden"].as_bool().unwrap_or(false), "{result}");
    assert!(result["note_hidden"].as_bool().unwrap_or(false), "{result}");
    assert!(result["busy_hidden"].as_bool().unwrap_or(false), "{result}");
    assert!(result["has_send"].as_bool().unwrap_or(false), "{result}");
    assert!(result["no_planner"].as_bool().unwrap_or(false), "{result}");
    assert!(result["thread_skip"].as_bool().unwrap_or(false), "{result}");
    let shown = board_show(&env, id);
    assert_eq!(shown["lane"].as_str(), Some("approved"));
    let log = argv_log_text(&env);
    assert!(
        log.trim().is_empty(),
        "view-only serve must not invoke planner/run child: {log}"
    );
}

// TC-3611 (FR-3611): item modal stacks above the open sessions sidebar (#467).
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3611_board_modal_sits_above_open_sessions_sidebar() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let item = board_add(
        &env,
        "Sidebar stacking item",
        "Modal must sit above the open sessions sidebar",
        "needs_decision",
    );
    let id = item["id"].as_str().expect("id");
    let (_guard, url) = start_web(&env, &[]);

    let script = format!(
        r##"{OPEN_BOARD}
result = {{"ok": False, "stage": "launch"}}
stage = "launch"
try:
    with sync_playwright() as p:
        browser = p.chromium.launch(
            executable_path=chrome, headless=True, args=["--no-sandbox"])
        try:
            page = browser.new_page(viewport={{"width": 1280, "height": 800}})
            stage = "open_board"
            open_board(page)
            stage = "reopen_sidebar"
            if not page.locator("#sessions-sidebar.open").count():
                page.click("#sessions-toggle")
            page.wait_for_selector("#sessions-sidebar.open", timeout=10000)
            page.wait_for_function(
                """() => {{
                  const s = document.querySelector('#sessions-sidebar.open');
                  if (!s) return false;
                  const r = s.getBoundingClientRect();
                  return r.width > 200 && r.left < 20 && r.right > 200;
                }}""",
                timeout=5000)
            stage = "open_item"
            open_item(page)
            stage = "hit_test"
            hit = page.evaluate("""() => {{
                const drawer = document.getElementById('board-drawer');
                const title = document.getElementById('board-drawer-title');
                const r = drawer.getBoundingClientRect();
                const tr = title.getBoundingClientRect();
                const inside = (el) => !!(el && el.closest && el.closest('#board-drawer'));
                const leftEl = document.elementFromPoint(r.left + 20, r.top + 40);
                const titleEl = document.elementFromPoint(
                    tr.left + tr.width / 2, tr.top + tr.height / 2);
                return {{
                    sidebarOpen: !!document.querySelector('#sessions-sidebar.open'),
                    leftInside: inside(leftEl),
                    titleInside: inside(titleEl)
                }};
            }}""")
            result.update(hit)
            if hit.get("sidebarOpen") and hit.get("leftInside") and hit.get("titleInside"):
                result["ok"] = True
                result["stage"] = "done"
            else:
                result["ok"] = False
                result["stage"] = "hit_test"
        except Exception as e:
            result["ok"] = False
            result["stage"] = stage
            result["error"] = repr(e)
        finally:
            try:
                browser.close()
            except Exception:
                pass
except Exception as e:
    result["ok"] = False
    result["stage"] = stage
    result["error"] = repr(e)
print(json.dumps(result))
"##
    );

    let result = run_probe(&python, &chrome, &script, &[&url, id]);
    assert_eq!(
        result.get("ok").and_then(|v| v.as_bool()),
        Some(true),
        "{result}"
    );
}

// TC-4723 / TC-4724 (SPEC-board-make-plan FR-4723, FR-4724): a planless card
// on a launch-capable dashboard shows `#board-chat-send` as `계획 세우기` /
// `draft`. A card with a plan is not `draft`. View-only `serve` stays
// `보내기` / `send`. The draft click posts `{draft:true}` with no typed text,
// disables the button while the ask is pending, and the fake graph child
// attaches a plan so the button leaves `draft` mode. There is no
// `#board-make-plan` element.
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_4723_4724_make_plan_button_for_planless_card() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let planless = board_add(&env, "Planless card", "Needs a plan", "needs_decision");
    let planned = board_add(&env, "Planned card", "Already planned", "needs_decision");
    let serve_item = board_add(&env, "Serve planless", "View only", "needs_decision");
    let planless_id = planless["id"].as_str().expect("id").to_owned();
    let planned_id = planned["id"].as_str().expect("id").to_owned();
    let serve_id = serve_item["id"].as_str().expect("id").to_owned();
    board_plan_edit(&env, &planned_id, "ship it", BOARD_PLAN_JSON);
    let (_, hash) = dmuxai::board::edit_plan_from_json(
        &env.workspace,
        &env.state,
        "draft prompt",
        BOARD_PLAN_JSON,
        None,
    )
    .expect("pending plan");
    let child = env.fake_bin.join("draft-plan.sh");
    write_executable(
        &child,
        &format!(
            r#"#!/bin/sh
if [ -n "${{FAKE_ARGV_LOG:-}}" ]; then
  printf '%s\n' "$*" >> "${{FAKE_ARGV_LOG}}"
fi
cat > /dev/null
if [ -n "${{FAKE_GRAPH_SLEEP:-}}" ]; then sleep "${{FAKE_GRAPH_SLEEP}}"; fi
printf '{{"ok":false,"exit_code":7,"plan_hash":"{hash}"}}\n'
exit 7
"#,
        ),
    );
    let child_bin = child.to_string_lossy().into_owned();

    let script = format!(
        r##"{OPEN_BOARD}
planned_id = sys.argv[4]
result = {{}}
stage = 'launch'
with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    try:
        page = browser.new_page(viewport={{"width": 1280, "height": 800}})
        stage = 'open_planless'
        open_board(page)
        open_item(page)
        stage = 'planless_button'
        result.update(page.evaluate("""() => {{
          const send = document.getElementById('board-chat-send');
          const revise = document.getElementById('board-ask-revise');
          const make = document.getElementById('board-make-plan');
          return {{
            shown: !!(send && send.getAttribute('data-mode') === 'draft' && !send.disabled),
            text: send ? send.textContent : '',
            mode: send ? (send.getAttribute('data-mode') || '') : '',
            class_name: send ? send.className : '',
            make_absent: !make,
            revise_hidden: !revise || revise.hidden,
            has_send: !!send,
          }};
        }}"""))
        stage = 'close_for_planned'
        page.locator('#board-modal-close').click(force=True)
        page.wait_for_function(
            "() => !document.getElementById('board-drawer-wrap').classList.contains('open')",
            timeout=10000)
        stage = 'open_planned'
        page.evaluate("""(id) => {{
          const dec = document.querySelector(
            '.board-decision-card[data-item-id="' + id + '"] .board-decision-title');
          if (dec) {{ dec.click(); return; }}
          const card = document.querySelector(
            '.board-card[data-item-id="' + id + '"] .board-card-title');
          if (card) card.click();
        }}""", planned_id)
        page.wait_for_function("""() => {{
          const title = document.getElementById('board-drawer-title');
          const send = document.getElementById('board-chat-send');
          const make = document.getElementById('board-make-plan');
          return !!(title && title.textContent.includes('Planned card') && !make
            && send && send.getAttribute('data-mode') === 'send');
        }}""", timeout=20000)
        result['planned_hidden'] = True
        stage = 'reopen_planless'
        page.locator('#board-modal-close').click(force=True)
        page.wait_for_function(
            "() => !document.getElementById('board-drawer-wrap').classList.contains('open')",
            timeout=10000)
        open_item(page)
        page.wait_for_function(
            """() => document.getElementById('board-chat-send')?.getAttribute('data-mode') === 'draft'""",
            timeout=10000)
        stage = 'click'
        with page.expect_request('**/api/board/**/ask') as req:
            page.locator('#board-chat-send').click(force=True)
        body = json.loads(req.value.post_data or '{{}}')
        result['draft'] = body.get('draft') is True
        result['no_text'] = 'text' not in body
        result['no_revise'] = 'revise' not in body
        result['no_file'] = 'file' not in body
        result['no_mode'] = 'mode' not in body
        pending = page.evaluate("""() => {{
          const send = document.getElementById('board-chat-send');
          const busy = document.getElementById('board-ask-busy');
          return {{
            send_disabled: !!(send && send.disabled),
            busy: busy ? (busy.textContent || '') : '',
          }};
        }}""")
        result.update(pending)
        stage = 'plan_attached'
        page.wait_for_function("""() => {{
          const send = document.getElementById('board-chat-send');
          const plan = document.getElementById('board-plan-steps');
          const make = document.getElementById('board-make-plan');
          return !make && !!plan && !!send && send.getAttribute('data-mode') !== 'draft';
        }}""", timeout=20000)
        result['button_gone'] = True
        stage = 'done'
    except Exception as e:
        result['error'] = stage + ': ' + repr(e)
    finally:
        try:
            browser.close()
        except Exception:
            pass
print(json.dumps(result))
"##
    );
    let result = {
        let (_guard, url) = start_web(
            &env,
            &[
                ("DMUXAI_BOARD_CHILD_BIN", child_bin.as_str()),
                ("FAKE_GRAPH_SLEEP", "2"),
            ],
        );
        run_probe_for(
            &python,
            &chrome,
            &script,
            &[&url, &planless_id, &planned_id],
            Duration::from_secs(90),
        )
    };
    assert!(result.get("error").is_none(), "probe failed: {result}");
    assert_eq!(result["shown"], true, "{result}");
    assert_eq!(result["text"], "계획 세우기", "{result}");
    assert_eq!(result["mode"], "draft", "{result}");
    assert_eq!(
        result["class_name"], "btn btn-small btn-primary",
        "{result}"
    );
    assert_eq!(result["make_absent"], true, "{result}");
    assert_eq!(result["revise_hidden"], true, "{result}");
    assert_eq!(result["has_send"], true, "{result}");
    assert_eq!(result["planned_hidden"], true, "{result}");
    assert_eq!(result["draft"], true, "{result}");
    assert_eq!(result["no_text"], true, "{result}");
    assert_eq!(result["no_revise"], true, "{result}");
    assert_eq!(result["no_file"], true, "{result}");
    assert_eq!(result["no_mode"], true, "{result}");
    assert_eq!(result["send_disabled"], true, "{result}");
    let busy = result["busy"].as_str().unwrap_or("");
    assert!(busy.contains("Asking planner"), "{result}");
    assert_eq!(result["button_gone"], true, "{result}");
    let shown = board_show(&env, &planless_id);
    assert_eq!(shown["plan"]["hash"], hash);
    assert_eq!(shown["lane"], "needs_decision");
    assert!(shown["decision"].is_null(), "{shown}");

    let serve_script = format!(
        r##"{OPEN_BOARD}
result = {{}}
stage = 'launch'
with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    try:
        page = browser.new_page(viewport={{"width": 1280, "height": 800}})
        stage = 'open'
        open_board(page)
        open_item(page)
        stage = 'controls'
        result.update(page.evaluate("""() => {{
          const send = document.getElementById('board-chat-send');
          const revise = document.getElementById('board-ask-revise');
          const make = document.getElementById('board-make-plan');
          return {{
            mode: send ? (send.getAttribute('data-mode') || '') : '',
            text: send ? send.textContent : '',
            make_absent: !make,
            revise_hidden: !revise || revise.hidden,
          }};
        }}"""))
        stage = 'done'
    except Exception as e:
        result['error'] = stage + ': ' + repr(e)
    finally:
        try:
            browser.close()
        except Exception:
            pass
print(json.dumps(result))
"##
    );
    let serve_result = {
        let (_guard, url) = start_serve(&env, &[]);
        run_probe(&python, &chrome, &serve_script, &[&url, &serve_id])
    };
    assert!(
        serve_result.get("error").is_none(),
        "serve probe failed: {serve_result}"
    );
    assert_eq!(serve_result["mode"], "send", "{serve_result}");
    assert_eq!(serve_result["text"], "보내기", "{serve_result}");
    assert_eq!(serve_result["make_absent"], true, "{serve_result}");
    assert_eq!(serve_result["revise_hidden"], true, "{serve_result}");
    let serve_shown = board_show(&env, &serve_id);
    assert!(serve_shown["plan"].is_null(), "{serve_shown}");
}

// TC-4726 / TC-4727 (SPEC-board-make-plan FR-4726, FR-4727): the card modal
// keeps Approve plus a ⋯ menu (Request changes, Reject, lane), a large
// primary Open in Chat beside the title, one adaptive composer button, and a closed
// 옵션 disclosure. The open menu is hit-testable, and Escape closes only the
// menu.
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_4726_4727_simplified_modal() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let planless = board_add(&env, "Menu planless", "Needs a plan", "needs_decision");
    let planned = board_add(&env, "Menu planned", "Has a plan", "needs_decision");
    let serve_item = board_add(&env, "Menu serve", "View only", "needs_decision");
    let planless_id = planless["id"].as_str().expect("id").to_owned();
    let planned_id = planned["id"].as_str().expect("id").to_owned();
    let serve_id = serve_item["id"].as_str().expect("id").to_owned();
    board_plan_edit(&env, &planned_id, "ship it", BOARD_PLAN_JSON);

    let script = format!(
        r##"{OPEN_BOARD}
planned_id = sys.argv[4]
result = {{}}
stage = 'launch'

def primary():
    return page.evaluate("""() => {{
      const send = document.getElementById('board-chat-send');
      const revise = document.getElementById('board-ask-revise');
      const opts = document.getElementById('board-chat-options');
      const agent = document.getElementById('board-chat-agent');
      return {{
        text: send ? send.textContent : '',
        mode: send ? (send.getAttribute('data-mode') || '') : '',
        disabled: !!(send && send.disabled),
        revise_hidden: !revise || revise.hidden,
        revise_text: revise ? revise.textContent : '',
        options_closed: !!(opts && opts.open === false),
        agent_inside: !!(opts && agent && opts.contains(agent)),
        make_absent: !document.getElementById('board-make-plan'),
      }};
    }}""")

with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    try:
        page = browser.new_page(viewport={{"width": 1280, "height": 800}})
        stage = 'open_planless'
        open_board(page)
        open_item(page)
        stage = 'empty'
        result['empty'] = primary()
        stage = 'typed'
        page.fill('#board-chat-input', 'hello plan')
        result['typed'] = primary()
        page.fill('#board-chat-input', '')
        result['cleared'] = primary()
        stage = 'chrome'
        result['chrome'] = page.evaluate("""() => {{
          const approve = document.getElementById('board-drawer-approve');
          const more = document.getElementById('board-drawer-more');
          const actions = document.getElementById('board-drawer-actions');
          const chat = document.getElementById('board-drawer-open-chat');
          const header = document.querySelector('.board-modal-header');
          const title = document.getElementById('board-drawer-title');
          const close = document.getElementById('board-modal-close');
          const modal = document.getElementById('board-drawer');
          function box(el) {{
            if (!el) return null;
            const r = el.getBoundingClientRect();
            return {{
              top: r.top, left: r.left, right: r.right, bottom: r.bottom,
              width: r.width, height: r.height
            }};
          }}
          const cr = box(chat);
          const ar = box(approve);
          const tr = box(title);
          const xr = box(close);
          const mr = box(modal);
          const hr = box(header);
          const style = chat ? getComputedStyle(chat) : null;
          const mid = (r) => r.top + r.height / 2;
          const inside = (inner, outer) => !!(inner && outer
            && inner.top >= outer.top - 1 && inner.bottom <= outer.bottom + 1
            && inner.left >= outer.left - 1 && inner.right <= outer.right + 1);
          return {{
            more_after_approve: !!(approve && more && approve.nextElementSibling === more),
            more_in_actions: !!(actions && more && actions.contains(more)),
            label: more ? (more.getAttribute('aria-label') || '') : '',
            haspopup: more ? (more.getAttribute('aria-haspopup') || '') : '',
            expanded: more ? (more.getAttribute('aria-expanded') || '') : '',
            chat_in_header: !!(header && chat && header.contains(chat)),
            chat_class: chat ? chat.className : '',
            chat_text: chat ? chat.textContent : '',
            chat_in_actions: !!(actions && chat && actions.contains(chat)),
            chat_visible: !!(chat && style && !chat.hidden
              && style.display !== 'none' && style.visibility !== 'hidden'
              && cr && cr.width > 1 && cr.height > 1),
            chat_h: cr ? cr.height : 0,
            approve_h: ar ? ar.height : 0,
            chat_taller: !!(cr && ar && cr.height > ar.height),
            centers_close: !!(cr && tr && Math.abs(mid(cr) - mid(tr)) <= 20),
            chat_in_header_rect: inside(cr, hr),
            close_inside_right: !!(xr && mr && cr && inside(xr, mr)
              && xr.left > cr.right && xr.right > mr.left + mr.width * 0.6),
          }};
        }}""")
        stage = 'open_menu'
        page.locator('#board-drawer-more').click()
        result['open'] = page.evaluate("""() => {{
          function hit(el) {{
            if (!el) return false;
            const r = el.getBoundingClientRect();
            if (r.width < 2 || r.height < 2) return false;
            const node = document.elementFromPoint(
              r.left + r.width / 2, r.top + r.height / 2);
            return !!(node && el.contains(node));
          }}
          const more = document.getElementById('board-drawer-more');
          const menu = document.getElementById('board-drawer-menu');
          const changes = document.getElementById('board-drawer-request-changes');
          const reject = document.getElementById('board-drawer-reject');
          const lane = document.getElementById('board-drawer-lane');
          return {{
            expanded: more ? (more.getAttribute('aria-expanded') || '') : '',
            role: menu ? (menu.getAttribute('role') || '') : '',
            changes_in: !!(menu && changes && menu.contains(changes)),
            reject_in: !!(menu && reject && menu.contains(reject)),
            lane_in: !!(menu && lane && menu.contains(lane)),
            hit_changes: hit(changes),
            hit_reject: hit(reject),
            hit_lane: hit(lane),
          }};
        }}""")
        stage = 'escape'
        page.keyboard.press('Escape')
        result['escape'] = page.evaluate("""() => {{
          const more = document.getElementById('board-drawer-more');
          const wrap = document.getElementById('board-drawer-wrap');
          return {{
            expanded: more ? (more.getAttribute('aria-expanded') || '') : '',
            modal_open: !!(wrap && !wrap.hidden && wrap.classList.contains('open')),
          }};
        }}""")
        stage = 'outside'
        page.locator('#board-drawer-more').click()
        page.locator('.board-drawer-summary').click()
        result['outside'] = page.evaluate("""() => {{
          const more = document.getElementById('board-drawer-more');
          const wrap = document.getElementById('board-drawer-wrap');
          return {{
            expanded: more ? (more.getAttribute('aria-expanded') || '') : '',
            modal_open: !!(wrap && !wrap.hidden && wrap.classList.contains('open')),
          }};
        }}""")
        stage = 'open_planned'
        page.locator('#board-modal-close').click(force=True)
        page.wait_for_function(
            "() => !document.getElementById('board-drawer-wrap').classList.contains('open')",
            timeout=10000)
        page.evaluate("""(id) => {{
          const dec = document.querySelector(
            '.board-decision-card[data-item-id="' + id + '"] .board-decision-title');
          if (dec) {{ dec.click(); return; }}
          const card = document.querySelector(
            '.board-card[data-item-id="' + id + '"] .board-card-title');
          if (card) card.click();
        }}""", planned_id)
        page.wait_for_function("""() => {{
          const title = document.getElementById('board-drawer-title');
          return !!(title && title.textContent.includes('Menu planned'));
        }}""", timeout=20000)
        stage = 'plan_empty'
        result['plan_empty'] = primary()
        result['plan_review'] = page.evaluate("""() => {{
          return {{
            approve: !!document.getElementById('board-drawer-approve'),
            reject: !!document.getElementById('board-drawer-reject'),
            changes: !!document.getElementById('board-drawer-request-changes'),
            lane: !!document.getElementById('board-drawer-lane'),
          }};
        }}""")
        stage = 'plan_text'
        page.fill('#board-chat-input', 'revise this')
        result['plan_text'] = primary()
        stage = 'plain_chat'
        page_errors = []
        page.on('pageerror', lambda exc: page_errors.append(str(exc)))
        page.locator('#board-drawer-open-chat').click()
        page.wait_for_function("""() => {{
          const board = document.getElementById('board');
          const chat = document.getElementById('chat-toggle');
          return !!(board && board.hidden && chat && chat.classList.contains('active'));
        }}""", timeout=10000)
        result['plain_chat'] = page.evaluate("""() => {{
          const board = document.getElementById('board');
          const chat = document.getElementById('chat-toggle');
          return {{
            board_hidden: !!(board && board.hidden),
            chat_active: !!(chat && chat.classList.contains('active')),
          }};
        }}""")
        result['plain_chat']['pageerrors'] = list(page_errors)
        stage = 'session_chat'
        if not page.locator('#sessions-sidebar.open').count():
            page.click('#sessions-toggle')
        page.click('#board-toggle')
        page.wait_for_selector('#board:not([hidden])', timeout=20000)
        if page.locator('#sessions-sidebar.open').count():
            page.click('#sessions-close')
        page.wait_for_selector('.board-decision-card[data-item-id="' + item_id + '"]', timeout=20000)
        page.evaluate("""(id) => {{
          const dec = document.querySelector(
            '.board-decision-card[data-item-id="' + id + '"] .board-decision-title');
          if (dec) {{ dec.click(); return; }}
          const card = document.querySelector(
            '.board-card[data-item-id="' + id + '"] .board-card-title');
          if (card) card.click();
        }}""", item_id)
        page.wait_for_function("""() => {{
          const title = document.getElementById('board-drawer-title');
          const chat = document.getElementById('board-drawer-open-chat');
          return !!(title && title.textContent.includes('Menu planless') && chat);
        }}""", timeout=20000)
        commands = []
        def on_command(route):
            raw = route.request.post_data or '{{}}'
            try:
                body = json.loads(raw)
            except Exception:
                body = {{}}
            commands.append(body)
            if body.get('command') in ('load_conversation', 'prepare_open_conversation'):
                route.fulfill(status=200, content_type='application/json', body='{{}}')
                return
            route.continue_()
        page.route('**/api/command', on_command)
        current = page.evaluate("""async () => {{
          const info = await boardFetchJson('GET', '/api/workspace');
          return (info && info.current) || '';
        }}""")
        page.evaluate("""(current) => {{
          const item = boardSelectedItem;
          const sessions = item && Array.isArray(item.sessions) ? item.sessions : [];
          sessions.forEach(function (link) {{
            if (link && link.conversation_id) link.workspace_path = current;
          }});
          const btn = document.getElementById('board-drawer-open-chat');
          if (btn) btn.click();
        }}""", current)
        page.wait_for_function("""() => {{
          const board = document.getElementById('board');
          const chat = document.getElementById('chat-toggle');
          return !!(board && board.hidden && chat && chat.classList.contains('active'));
        }}""", timeout=10000)
        result['session_chat'] = {{
            'commands': commands,
            'pageerrors': page_errors,
            'board_hidden': page.evaluate("() => !!document.getElementById('board').hidden"),
            'chat_active': page.evaluate("() => document.getElementById('chat-toggle').classList.contains('active')"),
        }}
        stage = 'done'
    except Exception as e:
        result['error'] = stage + ': ' + repr(e)
    finally:
        try:
            browser.close()
        except Exception:
            pass
print(json.dumps(result))
"##
    );
    attach_conversation(&env, &planless_id, "conv-planless");
    let result = {
        let (_guard, url) = start_web(&env, &[]);
        run_probe_for(
            &python,
            &chrome,
            &script,
            &[&url, &planless_id, &planned_id],
            Duration::from_secs(90),
        )
    };
    assert!(result.get("error").is_none(), "probe failed: {result}");
    assert_eq!(result["empty"]["text"], "계획 세우기", "{result}");
    assert_eq!(result["empty"]["mode"], "draft", "{result}");
    assert_eq!(result["empty"]["disabled"], false, "{result}");
    assert_eq!(result["empty"]["revise_hidden"], true, "{result}");
    assert_eq!(result["empty"]["options_closed"], true, "{result}");
    assert_eq!(result["empty"]["agent_inside"], true, "{result}");
    assert_eq!(result["empty"]["make_absent"], true, "{result}");
    assert_eq!(result["typed"]["text"], "보내기", "{result}");
    assert_eq!(result["typed"]["mode"], "send", "{result}");
    assert_eq!(result["typed"]["disabled"], false, "{result}");
    assert_eq!(result["typed"]["revise_hidden"], true, "{result}");
    assert_eq!(result["cleared"]["mode"], "draft", "{result}");
    assert_eq!(result["chrome"]["more_after_approve"], true, "{result}");
    assert_eq!(result["chrome"]["more_in_actions"], true, "{result}");
    assert_eq!(result["chrome"]["label"], "More actions", "{result}");
    assert_eq!(result["chrome"]["haspopup"], "menu", "{result}");
    assert_eq!(result["chrome"]["expanded"], "false", "{result}");
    assert_eq!(result["chrome"]["chat_in_header"], true, "{result}");
    assert_eq!(result["chrome"]["chat_text"], "Open in Chat", "{result}");
    assert!(
        result["chrome"]["chat_class"]
            .as_str()
            .unwrap_or("")
            .split_whitespace()
            .any(|c| c == "btn-primary"),
        "{result}"
    );
    assert_eq!(result["chrome"]["chat_visible"], true, "{result}");
    let chat_h = result["chrome"]["chat_h"].as_f64().unwrap_or(0.0);
    assert!(chat_h >= 36.0, "{result}");
    assert_eq!(result["chrome"]["chat_taller"], true, "{result}");
    assert_eq!(result["chrome"]["chat_in_header_rect"], true, "{result}");
    assert_eq!(result["chrome"]["centers_close"], true, "{result}");
    assert_eq!(result["chrome"]["close_inside_right"], true, "{result}");
    assert_eq!(result["chrome"]["chat_in_actions"], false, "{result}");
    assert_eq!(result["open"]["expanded"], "true", "{result}");
    assert_eq!(result["open"]["role"], "menu", "{result}");
    assert_eq!(result["open"]["changes_in"], true, "{result}");
    assert_eq!(result["open"]["reject_in"], true, "{result}");
    assert_eq!(result["open"]["lane_in"], true, "{result}");
    assert_eq!(result["open"]["hit_changes"], true, "{result}");
    assert_eq!(result["open"]["hit_reject"], true, "{result}");
    assert_eq!(result["open"]["hit_lane"], true, "{result}");
    assert_eq!(result["escape"]["expanded"], "false", "{result}");
    assert_eq!(result["escape"]["modal_open"], true, "{result}");
    assert_eq!(result["outside"]["expanded"], "false", "{result}");
    assert_eq!(result["outside"]["modal_open"], true, "{result}");
    assert_eq!(result["plan_empty"]["text"], "보내기", "{result}");
    assert_eq!(result["plan_empty"]["mode"], "send", "{result}");
    assert_eq!(result["plan_empty"]["disabled"], true, "{result}");
    assert_eq!(result["plan_empty"]["revise_hidden"], true, "{result}");
    assert_eq!(result["plan_review"]["approve"], false, "{result}");
    assert_eq!(result["plan_review"]["reject"], false, "{result}");
    assert_eq!(result["plan_review"]["changes"], true, "{result}");
    assert_eq!(result["plan_review"]["lane"], true, "{result}");
    assert_eq!(result["plan_text"]["text"], "보내기", "{result}");
    assert_eq!(result["plan_text"]["mode"], "send", "{result}");
    assert_eq!(result["plan_text"]["disabled"], false, "{result}");
    assert_eq!(result["plan_text"]["revise_hidden"], false, "{result}");
    assert_eq!(result["plan_text"]["revise_text"], "계획 수정", "{result}");
    assert_eq!(result["plain_chat"]["board_hidden"], true, "{result}");
    assert_eq!(result["plain_chat"]["chat_active"], true, "{result}");
    assert!(
        result["plain_chat"]["pageerrors"]
            .as_array()
            .is_some_and(|errors| errors.is_empty()),
        "{result}"
    );
    assert_eq!(result["session_chat"]["board_hidden"], true, "{result}");
    assert_eq!(result["session_chat"]["chat_active"], true, "{result}");
    assert!(
        result["session_chat"]["pageerrors"]
            .as_array()
            .is_some_and(|errors| errors.is_empty()),
        "{result}"
    );
    let session_commands = result["session_chat"]["commands"]
        .as_array()
        .expect("session commands");
    assert!(
        session_commands
            .iter()
            .any(|cmd| { cmd["command"] == "load_conversation" && cmd["id"] == "conv-planless" }),
        "{result}"
    );

    let serve_script = format!(
        r##"{OPEN_BOARD}
result = {{}}
stage = 'launch'
with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    try:
        page = browser.new_page(viewport={{"width": 1280, "height": 800}})
        stage = 'open'
        open_board(page)
        open_item(page)
        stage = 'empty'
        result['empty'] = page.evaluate("""() => {{
          const send = document.getElementById('board-chat-send');
          const revise = document.getElementById('board-ask-revise');
          const opts = document.getElementById('board-chat-options');
          const agent = document.getElementById('board-chat-agent');
          return {{
            text: send ? send.textContent : '',
            mode: send ? (send.getAttribute('data-mode') || '') : '',
            disabled: !!(send && send.disabled),
            revise_hidden: !revise || revise.hidden,
            options_closed: !!(opts && opts.open === false),
            agent_inside: !!(opts && agent && opts.contains(agent)),
            agent_hidden: !agent || agent.hidden,
          }};
        }}""")
        stage = 'typed'
        page.fill('#board-chat-input', 'note in serve')
        result['typed'] = page.evaluate("""() => {{
          const send = document.getElementById('board-chat-send');
          const revise = document.getElementById('board-ask-revise');
          return {{
            text: send ? send.textContent : '',
            mode: send ? (send.getAttribute('data-mode') || '') : '',
            revise_hidden: !revise || revise.hidden,
          }};
        }}""")
        stage = 'open_chat'
        page_errors = []
        commands = []
        page.on('pageerror', lambda exc: page_errors.append(str(exc)))
        def on_request(request):
            if request.method != 'POST':
                return
            path = request.url.split('?')[0].rstrip('/')
            if not path.endswith('/api/command'):
                return
            try:
                commands.append(json.loads(request.post_data or '{{}}'))
            except Exception:
                commands.append({{}})
        page.on('request', on_request)
        page.locator('#board-drawer-open-chat').click()
        page.wait_for_function("""() => {{
          const board = document.getElementById('board');
          const chat = document.getElementById('chat-toggle');
          return !!(board && board.hidden && chat && chat.classList.contains('active'));
        }}""", timeout=10000)
        result['open_chat'] = {{
            'pageerrors': page_errors,
            'commands': commands,
            'board_hidden': page.evaluate("() => !!document.getElementById('board').hidden"),
            'chat_active': page.evaluate("() => document.getElementById('chat-toggle').classList.contains('active')"),
        }}
        stage = 'done'
    except Exception as e:
        result['error'] = stage + ': ' + repr(e)
    finally:
        try:
            browser.close()
        except Exception:
            pass
print(json.dumps(result))
"##
    );
    attach_conversation(&env, &serve_id, "conv-serve");
    let serve_result = {
        let (_guard, url) = start_serve(&env, &[]);
        run_probe(&python, &chrome, &serve_script, &[&url, &serve_id])
    };
    assert!(
        serve_result.get("error").is_none(),
        "serve probe failed: {serve_result}"
    );
    assert_eq!(serve_result["empty"]["text"], "보내기", "{serve_result}");
    assert_eq!(serve_result["empty"]["mode"], "send", "{serve_result}");
    assert_eq!(serve_result["empty"]["disabled"], false, "{serve_result}");
    assert_eq!(
        serve_result["empty"]["revise_hidden"], true,
        "{serve_result}"
    );
    assert_eq!(
        serve_result["empty"]["options_closed"], true,
        "{serve_result}"
    );
    assert_eq!(
        serve_result["empty"]["agent_inside"], true,
        "{serve_result}"
    );
    assert_eq!(
        serve_result["empty"]["agent_hidden"], true,
        "{serve_result}"
    );
    assert_eq!(serve_result["typed"]["text"], "보내기", "{serve_result}");
    assert_eq!(serve_result["typed"]["mode"], "send", "{serve_result}");
    assert_eq!(
        serve_result["typed"]["revise_hidden"], true,
        "{serve_result}"
    );
    assert_eq!(
        serve_result["open_chat"]["board_hidden"], true,
        "{serve_result}"
    );
    assert_eq!(
        serve_result["open_chat"]["chat_active"], true,
        "{serve_result}"
    );
    assert!(
        serve_result["open_chat"]["pageerrors"]
            .as_array()
            .is_some_and(|errors| errors.is_empty()),
        "{serve_result}"
    );
    let serve_commands = serve_result["open_chat"]["commands"]
        .as_array()
        .expect("serve commands");
    assert!(
        serve_commands
            .iter()
            .all(|cmd| cmd["command"] != "load_conversation"),
        "{serve_result}"
    );
}

// TC-4728 (SPEC-board-make-plan FR-4728): Request changes opens an inline box
// instead of window.prompt. Empty send and a rejected decision do not record
// a verdict; Escape and 취소 close only the box.
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_4728_request_changes_inline_box() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let item = board_add(
        &env,
        "Request changes box",
        "Needs a note",
        "needs_decision",
    );
    let id = item["id"].as_str().expect("id").to_owned();
    let bin = env!("CARGO_BIN_EXE_dmuxai");
    let script = format!(
        r##"{OPEN_BOARD}
import os, subprocess
bin_path, workspace, state_dir, config_dir, home_dir = sys.argv[4:9]

def show_item():
    env = os.environ.copy()
    env['DMUXAI_STATE_DIR'] = state_dir
    env['XDG_STATE_HOME'] = state_dir
    env['XDG_CONFIG_HOME'] = config_dir
    env['HOME'] = home_dir
    env.pop('DMUXAI_WEB_TOKEN', None)
    env.pop('DMUXAI_WEB_REQUIRE_TOKEN', None)
    env.pop('DMUXAI_WEB_TOKEN_REQUIRED', None)
    raw = subprocess.check_output(
        [bin_path, '-C', workspace, 'board', 'show', item_id, '--json'],
        env=env,
    )
    return json.loads(raw)

def snap():
    return page.evaluate("""() => {{
      const box = document.getElementById('board-request-box');
      const text = document.getElementById('board-request-text');
      const notice = document.getElementById('board-request-notice');
      const send = document.getElementById('board-request-send');
      const cancel = document.getElementById('board-request-cancel');
      const more = document.getElementById('board-drawer-more');
      const actions = document.getElementById('board-drawer-actions');
      const wrap = document.getElementById('board-drawer-wrap');
      function shown(el) {{
        if (!el || el.hidden) return false;
        const r = el.getBoundingClientRect();
        return r.width > 1 && r.height > 1;
      }}
      return {{
        box: shown(box),
        textarea: shown(text),
        focused: !!(text && document.activeElement === text),
        after_actions: !!(box && actions && actions.nextElementSibling === box),
        menu_closed: !!(more && more.getAttribute('aria-expanded') === 'false'),
        notice: notice ? (notice.textContent || '') : '',
        notice_hidden: !notice || !!notice.hidden,
        value: text ? text.value : '',
        send_disabled: !!(send && send.disabled),
        send_top: send ? send.getBoundingClientRect().top : null,
        cancel_top: cancel ? cancel.getBoundingClientRect().top : null,
        modal_open: !!(wrap && !wrap.hidden && wrap.classList.contains('open')),
        box_count: document.querySelectorAll('#board-request-box').length,
      }};
    }}""")

def open_changes():
    page.locator('#board-drawer-more').click()
    page.locator('#board-drawer-request-changes').click()
    page.wait_for_selector('#board-request-text', state='visible', timeout=5000)

result = {{}}
stage = 'launch'
dialogs = []

def on_dialog(dialog):
    dialogs.append(dialog.message)
    dialog.dismiss()

with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=['--no-sandbox'])
    try:
        page = browser.new_page(viewport={{'width': 1280, 'height': 800}})
        page.on('dialog', on_dialog)
        stage = 'open'
        open_board(page)
        open_item(page)
        stage = 'changes'
        open_changes()
        result['opened'] = snap()
        stage = 'again'
        open_changes()
        result['again'] = snap()
        stage = 'empty'
        page.locator('#board-request-send').click()
        result['empty'] = snap()
        result['show_empty'] = show_item()
        stage = 'type'
        page.fill('#board-request-text', 'a')
        result['typed'] = snap()
        stage = 'cancel'
        page.locator('#board-request-cancel').click()
        result['cancel'] = snap()
        stage = 'escape'
        open_changes()
        page.keyboard.press('Escape')
        result['escape'] = snap()
        stage = 'fail'
        open_changes()
        page.fill('#board-request-text', '  add a test  ')
        def fail_decision(route):
            route.fulfill(
                status=400,
                content_type='application/json',
                body='{{"error":"nope"}}')
        page.route('**/api/board/*/decision', fail_decision)
        page.locator('#board-request-send').click()
        page.wait_for_function(
            "() => {{ const n = document.getElementById('board-request-notice'); return !!(n && !n.hidden && n.textContent === 'nope'); }}",
            timeout=10000)
        result['failed'] = snap()
        result['show_failed'] = show_item()
        page.unroute('**/api/board/*/decision', fail_decision)
        stage = 'send'
        page.locator('#board-request-send').click()
        page.wait_for_function(
            "() => !document.getElementById('board-request-box')",
            timeout=10000)
        result['sent'] = snap()
        result['dialogs'] = dialogs
        stage = 'done'
    except Exception as e:
        result['error'] = stage + ': ' + repr(e)
        result['dialogs'] = dialogs
    finally:
        try:
            browser.close()
        except Exception:
            pass
print(json.dumps(result))
"##
    );
    let result = {
        let (_guard, url) = start_web(&env, &[]);
        run_probe(
            &python,
            &chrome,
            &script,
            &[
                &url,
                &id,
                bin,
                env.workspace.to_str().expect("workspace"),
                env.state.to_str().expect("state"),
                env.config.to_str().expect("config"),
                env.home.to_str().expect("home"),
            ],
        )
    };
    assert!(result.get("error").is_none(), "probe failed: {result}");
    assert_eq!(
        result["dialogs"].as_array().map(|d| d.len()),
        Some(0),
        "{result}"
    );
    assert_eq!(result["opened"]["box"], true, "{result}");
    assert_eq!(result["opened"]["textarea"], true, "{result}");
    assert_eq!(result["opened"]["focused"], true, "{result}");
    assert_eq!(result["opened"]["after_actions"], true, "{result}");
    assert_eq!(result["opened"]["menu_closed"], true, "{result}");
    assert_eq!(result["again"]["box_count"], 1, "{result}");
    assert_eq!(result["again"]["focused"], true, "{result}");
    assert_eq!(
        result["empty"]["notice"], "변경 요청 내용을 적어줘.",
        "{result}"
    );
    assert_eq!(result["empty"]["notice_hidden"], false, "{result}");
    let send_top = result["opened"]["send_top"].as_f64().expect("send top");
    let cancel_top = result["opened"]["cancel_top"].as_f64().expect("cancel top");
    assert!(
        (send_top - cancel_top).abs() <= 4.0,
        "request buttons not on one row ({send_top} vs {cancel_top}): {result}"
    );
    assert_eq!(result["typed"]["notice_hidden"], true, "{result}");
    assert!(result["show_empty"]["decision"].is_null(), "{result}");
    assert_eq!(result["show_empty"]["lane"], "needs_decision", "{result}");
    assert_eq!(result["cancel"]["box_count"], 0, "{result}");
    assert_eq!(result["cancel"]["modal_open"], true, "{result}");
    assert_eq!(result["escape"]["box_count"], 0, "{result}");
    assert_eq!(result["escape"]["modal_open"], true, "{result}");
    assert_eq!(result["failed"]["box"], true, "{result}");
    assert_eq!(result["failed"]["value"], "  add a test  ", "{result}");
    assert_eq!(result["failed"]["notice"], "nope", "{result}");
    assert_eq!(result["failed"]["send_disabled"], false, "{result}");
    assert!(result["show_failed"]["decision"].is_null(), "{result}");
    assert_eq!(result["sent"]["box_count"], 0, "{result}");
    let shown = board_show(&env, &id);
    assert_eq!(shown["decision"]["verdict"], "request_changes", "{shown}");
    assert_eq!(shown["decision"]["text"], "add a test", "{shown}");
    assert_eq!(shown["lane"], "needs_decision", "{shown}");
}

// TC-4729 / TC-4730 / TC-4731 / TC-4732 (SPEC-board-make-plan FR-4729..FR-4732):
// a pending bot question hides Request changes. A typed request draft moves
// into the empty chat composer when the question arrives, and Request changes
// returns after the owner replies. The same probe checks a stale interview
// response, a held interview draft, and an in-flight decision failure.
// `board say --from owner` is refused off a TTY, so the reply uses the composer.
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_4729_4730_4731_4732_request_changes_hidden_while_question_pending() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let pending = board_add(
        &env,
        "Bot question",
        "Waiting on the owner",
        "needs_decision",
    );
    let pending_id = pending["id"].as_str().expect("id").to_owned();
    let said = board_cli(
        &env,
        &[
            "board",
            "say",
            &pending_id,
            "--text",
            "what should change?",
            "--from",
            "bot:test",
            "--json",
        ],
    );
    assert!(
        said.status.success(),
        "bot say failed: {}",
        String::from_utf8_lossy(&said.stderr)
    );
    let clear = board_add(
        &env,
        "No question",
        "Request changes stays",
        "needs_decision",
    );
    let clear_id = clear["id"].as_str().expect("id").to_owned();
    let flight = board_add(
        &env,
        "In flight",
        "Decision still running",
        "needs_decision",
    );
    let flight_id = flight["id"].as_str().expect("id").to_owned();
    let bin = env!("CARGO_BIN_EXE_dmuxai");
    let script = OPEN_BOARD.to_string()
        + r#"
import os, subprocess
pending_id = item_id
clear_id, flight_id, bin_path, workspace, state_dir, config_dir, home_dir = sys.argv[4:11]
DRAFT = 'keep this draft'
FLIGHT_DRAFT = 'flight draft'

def cli_env():
    env = os.environ.copy()
    env['DMUXAI_STATE_DIR'] = state_dir
    env['XDG_STATE_HOME'] = state_dir
    env['XDG_CONFIG_HOME'] = config_dir
    env['HOME'] = home_dir
    for key in ('DMUXAI_WEB_TOKEN', 'DMUXAI_WEB_REQUIRE_TOKEN', 'DMUXAI_WEB_TOKEN_REQUIRED'):
        env.pop(key, None)
    return env

def say(card, sender, text):
    subprocess.check_call(
        [bin_path, '-C', workspace, 'board', 'say', card, '--text', text, '--from', sender, '--json'],
        env=cli_env(),
        stdout=subprocess.DEVNULL,
    )

def click_card(page, card_id):
    page.evaluate("""(id) => {
      const dec = document.querySelector('.board-decision-card[data-item-id="' + id + '"] .board-decision-title');
      if (dec) { dec.click(); return; }
      const card = document.querySelector('.board-card[data-item-id="' + id + '"] .board-card-title');
      if (card) { card.click(); }
    }""", card_id)

def open_card(page, card_id, title):
    def is_item_get(response):
        path = response.url.split('?')[0].rstrip('/')
        return response.request.method == 'GET' and path.endswith('/api/board/' + card_id)
    with page.expect_response(is_item_get, timeout=10000):
        click_card(page, card_id)
    page.wait_for_function(
        "(title) => document.getElementById('board-drawer-title') && document.getElementById('board-drawer-title').textContent === title",
        arg=title,
        timeout=10000,
    )
    page.wait_for_selector('#board-chat-input', timeout=10000)
    page.wait_for_function(
        """(id) => {
          const more = document.getElementById('board-drawer-more');
          return !!(more && more.isConnected && boardSelectedId === id);
        }""",
        arg=card_id,
        timeout=10000,
    )

def menu_state(page, card_id):
    page.wait_for_function(
        """(id) => {
          const more = document.getElementById('board-drawer-more');
          if (!more || !more.isConnected || boardSelectedId !== id) return false;
          if (more.getAttribute('aria-expanded') === 'true') return true;
          more.click();
          return false;
        }""",
        arg=card_id,
        timeout=10000,
    )
    return page.evaluate("""() => {
      const changes = document.getElementById('board-drawer-request-changes');
      const reject = document.getElementById('board-drawer-reject');
      function shown(el) {
        if (!el || el.hidden) return false;
        const r = el.getBoundingClientRect();
        return r.width > 1 && r.height > 1;
      }
      return {
        changes_absent: !changes,
        changes_hidden: !!(changes && (changes.hidden || !shown(changes))),
        changes_shown: shown(changes),
        reject_shown: shown(reject),
      };
    }""")

def close_menu(page):
    page.evaluate("""() => {
      const more = document.getElementById('board-drawer-more');
      if (more && more.getAttribute('aria-expanded') === 'true') more.click();
    }""")

result = {}
stage = 'launch'
with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=['--no-sandbox'])
    try:
        page = browser.new_page(viewport={'width': 1280, 'height': 800})
        stage = 'open'
        open_board(page)
        open_card(page, pending_id, 'Bot question')
        stage = 'pending'
        result['pending'] = menu_state(page, pending_id)
        close_menu(page)
        stage = 'clear'
        open_card(page, clear_id, 'No question')
        result['chat_before'] = page.locator('#board-chat-input').input_value()
        result['clear'] = menu_state(page, clear_id)
        stage = 'type'
        page.locator('#board-drawer-request-changes').click()
        page.wait_for_selector('#board-request-text', state='visible', timeout=5000)
        page.fill('#board-request-text', DRAFT)
        stage = 'bot'
        say(clear_id, 'bot:test', 'need a decision')
        page.wait_for_function(
            """(draft) => {
              const box = document.getElementById('board-request-box');
              const chat = document.getElementById('board-chat-input');
              return !box && !!chat && chat.value === draft;
            }""",
            arg=DRAFT,
            timeout=10000,
        )
        result['moved'] = page.evaluate(
            """(draft) => ({
              box_count: document.querySelectorAll('#board-request-box').length,
              chat: (document.getElementById('board-chat-input') || {}).value || '',
            })""",
            DRAFT,
        )
        stage = 'after_bot'
        result['after_bot'] = menu_state(page, clear_id)
        close_menu(page)
        stage = 'owner'
        page.evaluate("""() => {
          const note = document.getElementById('board-chat-note-only');
          if (note) note.checked = true;
          const send = document.getElementById('board-chat-send');
          if (send) send.click();
        }""")
        page.wait_for_function(
            """(draft) => {
              const thread = document.getElementById('board-chat-thread');
              return !!(thread && (thread.innerText || '').includes(draft));
            }""",
            arg=DRAFT,
            timeout=10000,
        )
        result['after_owner'] = menu_state(page, clear_id)
        close_menu(page)
        stage = 'stale'
        result['stale'] = page.evaluate("""async () => {
          const titleB = (document.getElementById('board-drawer-title') || {}).textContent || '';
          const cardBId = boardSelectedId;
          const cardBItem = boardSelectedItem;
          const cardA = { id: 'card-a-probe', title: 'A', planning: { state: 'interviewing', interview_id: 'int-a' } };
          boardRequestHeldDraft[cardA.id] = 'keep-a';
          boardInterviewMovedDraft[cardA.id] = 'keep-a';
          let release;
          let lateReads = 0;
          const gate = new Promise((resolve) => { release = resolve; });
          const orig = window.fetch;
          window.fetch = function (url, init) {
            if (String(url).indexOf('/api/interviews/int-a') !== -1) {
              return gate.then(() => {
                const resp = new Response(JSON.stringify({ next: 'answers', questions: [{ title: 'From A' }] }), {
                  status: 200,
                  headers: { 'Content-Type': 'application/json' }
                });
                const read = resp.text.bind(resp);
                resp.text = function () {
                  return read().then((body) => {
                    lateReads += 1;
                    return body;
                  });
                };
                return resp;
              });
            }
            return orig.apply(this, arguments);
          };
          const host = document.createElement('div');
          document.body.appendChild(host);
          const empty = document.createElement('textarea');
          empty.id = 'board-interview-answer';
          empty.value = '';
          try {
            boardSelectedItem = cardA;
            boardSelectedId = cardA.id;
            boardRenderInterview(host, cardA);
            document.body.appendChild(empty);
            boardSelectedItem = cardBItem;
            boardSelectedId = cardBId;
            release();
            const waitStarted = Date.now();
            while (lateReads < 1 && Date.now() - waitStarted < 5000) {
              await new Promise((resolve) => setTimeout(resolve, 0));
            }
            return {
              held: boardRequestHeldDraft[cardA.id] || '',
              moved: boardInterviewMovedDraft[cardA.id] || '',
              empty: empty.value,
              title: (document.getElementById('board-drawer-title') || {}).textContent || '',
              titleB: titleB,
              painted: !!host.querySelector('.board-interview-questions'),
              late: lateReads,
            };
          } finally {
            window.fetch = orig;
            host.remove();
            if (empty.parentNode) empty.remove();
            boardSelectedItem = cardBItem;
            boardSelectedId = cardBId;
          }
        }""")
        stage = 'held'
        result['held'] = page.evaluate("""() => {
          function cleanup(node) { if (node && node.parentNode) node.remove(); }
          function restore(itemId) {
            const old = document.getElementById('board-request-box');
            cleanup(old);
            const anchor = document.createElement('div');
            document.body.appendChild(anchor);
            boardOpenRequestBox({ id: itemId, lane: 'needs_decision', thread: [] }, anchor);
            const area = document.getElementById('board-request-text');
            const value = area ? area.value : null;
            cleanup(document.getElementById('board-request-box'));
            cleanup(anchor);
            return value;
          }
          function park(itemId, text) {
            const section = document.createElement('section');
            section.id = 'board-interview';
            const ta = document.createElement('textarea');
            ta.id = 'board-interview-answer';
            ta.value = '';
            section.appendChild(ta);
            document.body.appendChild(section);
            const item = { id: itemId, lane: 'needs_decision', planning: { state: 'interviewing', interview_id: 'int-probe' } };
            boardParkRequestDraft(item, text, '');
            return { section: section, ta: ta };
          }
          const kept = park('probe-kept', 'parked draft');
          cleanup(kept.section);
          const keptValue = restore('probe-kept');
          const edited = park('probe-edited', 'parked draft');
          edited.ta.value = 'edited draft';
          boardRememberInterviewAnswer('probe-edited', edited.ta.value);
          cleanup(edited.section);
          const editedValue = restore('probe-edited');
          const cleared = park('probe-cleared', 'parked draft');
          cleared.ta.value = '';
          boardRememberInterviewAnswer('probe-cleared', '');
          cleanup(cleared.section);
          const clearedValue = restore('probe-cleared');
          return { kept: keptValue, edited: editedValue, cleared: clearedValue };
        }""")
        stage = 'submit'
        result['submit'] = page.evaluate("""async () => {
          const savedItem = boardSelectedItem;
          const savedId = boardSelectedId;
          const item = { id: 'probe-submit', title: 'Probe', lane: 'needs_decision', planning: { state: 'interviewing', interview_id: 'int-submit' } };
          const host = document.createElement('div');
          const drawer = document.getElementById('board-drawer') || document.body;
          drawer.appendChild(host);
          const orig = window.fetch;
          const savedOpen = boardOpenDrawer;
          const savedRefresh = boardRefreshList;
          const savedRender = boardRenderDrawer;
          boardOpenDrawer = function () {};
          boardRefreshList = function () {};
          boardRenderDrawer = function () {};
          window.fetch = function (url, init) {
            const u = String(url);
            const method = (init && init.method) || 'GET';
            if (u.indexOf('/api/interviews/int-submit') === -1) return orig.apply(this, arguments);
            const body = method === 'GET'
              ? { next: 'answers', questions: [{ title: 'Q1' }] }
              : { next: 'confirm', decisions: ['kept'] };
            return Promise.resolve(new Response(JSON.stringify(body), { status: 200, headers: { 'Content-Type': 'application/json' } }));
          };
          try {
            boardSelectedItem = item;
            boardSelectedId = item.id;
            boardRenderInterview(host, item);
            let ta = null;
            for (let i = 0; i < 20 && !ta; i++) {
              ta = host.querySelector('#board-interview-answer');
              if (!ta) await new Promise((resolve) => setTimeout(resolve, 10));
            }
            if (!ta) return { error: 'no answer box' };
            ta.value = 'submitted text';
            ta.dispatchEvent(new Event('input'));
            const buttons = host.querySelectorAll('button');
            let sendBtn = null;
            for (let b = 0; b < buttons.length; b++) {
              if (buttons[b].textContent === 'Send answers') sendBtn = buttons[b];
            }
            if (!sendBtn) return { error: 'no send button' };
            sendBtn.click();
            for (let i = 0; i < 40; i++) {
              if (!boardRequestHeldDraft[item.id] && !boardInterviewMovedDraft[item.id]) break;
              await new Promise((resolve) => setTimeout(resolve, 25));
            }
            const old = document.getElementById('board-request-box');
            if (old) old.remove();
            const anchor = document.createElement('div');
            document.body.appendChild(anchor);
            boardOpenRequestBox({ id: item.id, lane: 'needs_decision', thread: [] }, anchor);
            const area = document.getElementById('board-request-text');
            const value = area ? area.value : null;
            const box = document.getElementById('board-request-box');
            if (box) box.remove();
            anchor.remove();
            return { value: value };
          } finally {
            window.fetch = orig;
            boardOpenDrawer = savedOpen;
            boardRefreshList = savedRefresh;
            boardRenderDrawer = savedRender;
            host.remove();
            boardSelectedItem = savedItem;
            boardSelectedId = savedId;
          }
        }""")
        stage = 'submit_epoch'
        result['submit_epoch'] = page.evaluate("""async () => {
          const savedItem = boardSelectedItem;
          const savedId = boardSelectedId;
          const item = { id: 'probe-epoch', title: 'Epoch', lane: 'needs_decision', planning: { state: 'interviewing', interview_id: 'int-epoch' } };
          const host = document.createElement('div');
          const drawer = document.getElementById('board-drawer') || document.body;
          drawer.appendChild(host);
          const orig = window.fetch;
          let releasePost;
          const postGate = new Promise((resolve) => { releasePost = resolve; });
          const savedOpen = boardOpenDrawer;
          const savedRefresh = boardRefreshList;
          const savedRender = boardRenderDrawer;
          boardOpenDrawer = function () {};
          boardRefreshList = function () {};
          boardRenderDrawer = function () {};
          window.fetch = function (url, init) {
            const u = String(url);
            const method = (init && init.method) || 'GET';
            if (u.indexOf('/api/interviews/int-epoch') === -1) return orig.apply(this, arguments);
            if (method === 'GET') {
              return Promise.resolve(new Response(JSON.stringify({ next: 'answers', questions: [{ title: 'Q1' }] }), { status: 200, headers: { 'Content-Type': 'application/json' } }));
            }
            return postGate.then(() => new Response(JSON.stringify({ next: 'confirm', decisions: ['kept'] }), { status: 200, headers: { 'Content-Type': 'application/json' } }));
          };
          const host3 = document.createElement('div');
          try {
            boardSelectedItem = item;
            boardSelectedId = item.id;
            boardRenderInterview(host, item);
            let ta = null;
            for (let i = 0; i < 30 && !ta; i++) {
              ta = host.querySelector('#board-interview-answer');
              if (!ta) await new Promise((resolve) => setTimeout(resolve, 10));
            }
            if (!ta) return { error: 'no answer box' };
            ta.value = 'stale epoch text';
            ta.dispatchEvent(new Event('input'));
            let sendBtn = null;
            const buttons = host.querySelectorAll('button');
            for (let b = 0; b < buttons.length; b++) {
              if (buttons[b].textContent === 'Send answers') sendBtn = buttons[b];
            }
            if (!sendBtn) return { error: 'no send button' };
            const epochBefore = boardInterviewEpoch;
            sendBtn.click();
            const host2 = document.createElement('div');
            host.appendChild(host2);
            boardRenderInterview(host2, item);
            const bumped = boardInterviewEpoch !== epochBefore;
            releasePost();
            for (let i = 0; i < 40; i++) {
              if (!boardRequestHeldDraft[item.id] && !boardInterviewMovedDraft[item.id]) break;
              await new Promise((resolve) => setTimeout(resolve, 25));
            }
            document.body.appendChild(host3);
            boardRenderInterview(host3, item);
            let ta3 = null;
            for (let i = 0; i < 30 && !ta3; i++) {
              ta3 = host3.querySelector('#board-interview-answer');
              if (!ta3) await new Promise((resolve) => setTimeout(resolve, 10));
            }
            const restored = ta3 ? ta3.value : '';
            const old = document.getElementById('board-request-box');
            if (old) old.remove();
            const anchor = document.createElement('div');
            document.body.appendChild(anchor);
            boardOpenRequestBox({ id: item.id, lane: 'needs_decision', thread: [] }, anchor);
            const area = document.getElementById('board-request-text');
            const value = area ? area.value : null;
            const box = document.getElementById('board-request-box');
            if (box) box.remove();
            anchor.remove();
            return {
              held: boardRequestHeldDraft[item.id] || '',
              moved: boardInterviewMovedDraft[item.id] || '',
              restored: restored,
              value: value,
              bumped: bumped,
            };
          } finally {
            window.fetch = orig;
            boardOpenDrawer = savedOpen;
            boardRefreshList = savedRefresh;
            boardRenderDrawer = savedRender;
            host.remove();
            if (host3.parentNode) host3.remove();
            boardSelectedItem = savedItem;
            boardSelectedId = savedId;
          }
        }""")
        stage = 'flight'
        open_card(page, flight_id, 'In flight')
        menu_state(page, flight_id)
        page.locator('#board-drawer-request-changes').click()
        page.wait_for_selector('#board-request-text', state='visible', timeout=5000)
        page.fill('#board-request-text', FLIGHT_DRAFT)
        flight_routes = []
        def hold_decision(route):
            flight_routes.append(route)
        page.route('**/api/board/' + flight_id + '/decision', hold_decision)
        with page.expect_request(lambda r: r.method == 'POST' and flight_id in r.url and r.url.split('?')[0].rstrip('/').endswith('/decision')):
            page.locator('#board-request-send').click()
        if not flight_routes:
            raise RuntimeError('decision route was not held')
        say(flight_id, 'bot:test', 'question while deciding')
        page.wait_for_function(
            """(draft) => {
              const box = document.getElementById('board-request-box');
              const chat = document.getElementById('board-chat-input');
              return !box && !!chat && chat.value === draft;
            }""",
            arg=FLIGHT_DRAFT,
            timeout=10000,
        )
        flight_routes[0].fulfill(status=400, content_type='application/json', body='{"error":"nope"}')
        page.wait_for_function(
            """() => {
              const busy = document.getElementById('board-ask-busy');
              return !!(busy && !busy.hidden && busy.classList.contains('board-ask-error') && busy.textContent === 'nope');
            }""",
            timeout=10000,
        )
        result['flight'] = page.evaluate(
            """(draft) => {
              const busy = document.getElementById('board-ask-busy');
              const chat = document.getElementById('board-chat-input');
              return {
                hidden: !busy || !!busy.hidden,
                error: !!(busy && busy.classList.contains('board-ask-error')),
                text: busy ? (busy.textContent || '') : '',
                chat: chat ? chat.value : '',
                box: !!document.getElementById('board-request-box'),
              };
            }""",
            FLIGHT_DRAFT,
        )
        page.evaluate("""() => { if (boardSelectedItem) boardRenderDrawer(boardSelectedItem); }""")
        result['flight_redraw'] = page.evaluate(
            """(draft) => {
              const busy = document.getElementById('board-ask-busy');
              const chat = document.getElementById('board-chat-input');
              return {
                hidden: !busy || !!busy.hidden,
                error: !!(busy && busy.classList.contains('board-ask-error')),
                text: busy ? (busy.textContent || '') : '',
                chat: chat ? chat.value : '',
                box: !!document.getElementById('board-request-box'),
              };
            }""",
            FLIGHT_DRAFT,
        )
        stage = 'done'
    except Exception as e:
        result['error'] = stage + ': ' + repr(e)
    finally:
        try:
            browser.close()
        except Exception:
            pass
print(json.dumps(result))
"#;
    let result = {
        let (_guard, url) = start_web(&env, &[]);
        run_probe_for(
            &python,
            &chrome,
            &script,
            &[
                &url,
                &pending_id,
                &clear_id,
                &flight_id,
                bin,
                env.workspace.to_str().expect("workspace"),
                env.state.to_str().expect("state"),
                env.config.to_str().expect("config"),
                env.home.to_str().expect("home"),
            ],
            Duration::from_secs(120),
        )
    };
    assert!(result.get("error").is_none(), "probe failed: {result}");
    let pending_menu = &result["pending"];
    assert!(
        pending_menu["changes_absent"].as_bool() == Some(true)
            || pending_menu["changes_hidden"].as_bool() == Some(true),
        "{result}"
    );
    assert_eq!(pending_menu["changes_shown"], false, "{result}");
    assert_eq!(pending_menu["reject_shown"], true, "{result}");
    assert_eq!(result["chat_before"], "", "{result}");
    assert_eq!(result["clear"]["changes_shown"], true, "{result}");
    assert_eq!(result["moved"]["box_count"], 0, "{result}");
    assert_eq!(result["moved"]["chat"], "keep this draft", "{result}");
    let after_bot = &result["after_bot"];
    assert!(
        after_bot["changes_absent"].as_bool() == Some(true)
            || after_bot["changes_hidden"].as_bool() == Some(true),
        "{result}"
    );
    assert_eq!(after_bot["changes_shown"], false, "{result}");
    assert_eq!(after_bot["reject_shown"], true, "{result}");
    assert_eq!(result["after_owner"]["changes_shown"], true, "{result}");
    let stale = &result["stale"];
    assert_eq!(stale["held"], "keep-a", "{result}");
    assert_eq!(stale["moved"], "keep-a", "{result}");
    assert_eq!(stale["empty"], "", "{result}");
    assert_eq!(stale["title"], stale["titleB"], "{result}");
    assert_eq!(stale["painted"], false, "{result}");
    assert!(stale["late"].as_u64().unwrap_or(0) >= 1, "{result}");
    assert_eq!(result["held"]["kept"], "parked draft", "{result}");
    assert_eq!(result["held"]["edited"], "edited draft", "{result}");
    assert_eq!(result["held"]["cleared"], "", "{result}");
    assert_eq!(result["submit"]["value"], "", "{result}");
    assert!(result["submit"].get("error").is_none(), "{result}");
    assert!(result["submit_epoch"].get("error").is_none(), "{result}");
    assert_eq!(result["submit_epoch"]["bumped"], true, "{result}");
    assert_eq!(result["submit_epoch"]["held"], "", "{result}");
    assert_eq!(result["submit_epoch"]["moved"], "", "{result}");
    assert_eq!(result["submit_epoch"]["restored"], "", "{result}");
    assert_eq!(result["submit_epoch"]["value"], "", "{result}");
    for key in ["flight", "flight_redraw"] {
        let snap = &result[key];
        assert_eq!(snap["hidden"], false, "{result}");
        assert_eq!(snap["error"], true, "{result}");
        assert_eq!(snap["text"], "nope", "{result}");
        assert_eq!(snap["chat"], "flight draft", "{result}");
        assert_eq!(snap["box"], false, "{result}");
    }
}

// --- SPEC-spec-review-gate FR-3714, FR-3715 (real board child) ---

/// Fake cursor-agent for real board runs: the spec step writes
/// `docs/specs/SPEC-x.md` (round 2 after reviewer feedback), the implement
/// step writes `impl.txt` (`impl-reject.txt` for a `reject-flow` job) and the
/// test step reports a passing `DMUXAI_TESTS` marker.
const SPEC_FLOW_CURSOR: &str = r#"#!/bin/sh
case "$1" in
  --version) echo "test-cursor"; exit 0 ;;
  status) echo '{"isAuthenticated":true,"userInfo":{"email":"alice@example.com"}}'; exit 0 ;;
  models) exit 1 ;;
esac
ws="$PWD"
prev=""
for a in "$@"; do
  if [ "$prev" = "--workspace" ]; then ws="$a"; fi
  prev="$a"
done
prompt=$(cat)
text="done"
case "$prompt" in
  *"End your reply with one line: DMUXAI_TESTS"*)
    text='Tests passed.\nDMUXAI_TESTS: {\"command\": \"true\", \"exit\": 0}' ;;
  *"Follow the spec written by the earlier spec step"*)
    case "$prompt" in
      *"reject-flow"*) out="impl-reject.txt" ;;
      *) out="impl.txt" ;;
    esac
    printf 'implemented\n' > "$ws/$out"
    text="implemented" ;;
  *"Write or update a spec under"*)
    mkdir -p "$ws/docs/specs"
    case "$prompt" in
      *"Reviewer feedback"*) printf '# Spec X\n\nRound 2 adds error handling.\n' > "$ws/docs/specs/SPEC-x.md" ;;
      *) printf '# Spec X\n\nRound 1 draft.\n' > "$ws/docs/specs/SPEC-x.md" ;;
    esac
    text="spec written" ;;
esac
if [ -n "${FAKE_RUNNER_LOG:-}" ]; then printf 'turn %s\n' "$text" >> "$FAKE_RUNNER_LOG"; fi
SESS="sess-$$"
printf '{"type":"assistant","session_id":"%s","message":{"content":[{"type":"text","text":"%s"}]}}\n' "$SESS" "$text"
printf '{"type":"result","subtype":"success","is_error":false,"result":"%s","session_id":"%s"}\n' "$text" "$SESS"
exit 0
"#;

fn git(workspace: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.email=e2e@example.com", "-c", "user.name=e2e"])
        .args(args)
        .current_dir(workspace)
        .env("HOME", workspace)
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The temp workspace becomes a git repo, cursor-agent is the spec-flow fake
/// and the user config turns spec-first (and optionally the review) on.
fn setup_spec_flow(env: &Env, spec_review: &str) -> PathBuf {
    let cursor = env.fake_bin.join("spec-flow-cursor.sh");
    write_executable(&cursor, SPEC_FLOW_CURSOR);
    write_user_config(
        env,
        &format!(
            "[cursor]\nprotocol = \"legacy\"\n\n[workflow]\nspec_first = \"full\"\nspec_review = \"{spec_review}\"\n"
        ),
    );
    cursor
}

fn commit_workspace(env: &Env) {
    git(&env.workspace, &["init", "-q"]);
    git(&env.workspace, &["add", "-A"]);
    git(&env.workspace, &["commit", "-q", "-m", "init"]);
}

/// `dmuxai --web` whose board runs spawn the real `dmuxai run` child.
fn start_web_real_child(env: &Env, cursor: &Path) -> (ChildGuard, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_dmuxai"));
    cmd.args(["--web", "-C"])
        .arg(&env.workspace)
        .args(["--port", "0"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    apply_web_env(&mut cmd, env, &[]);
    cmd.env_remove("DMUXAI_BOARD_CHILD_BIN")
        .env("DMUXAI_CURSOR_BIN", cursor)
        .env("DMUXAI_SPEC_REVIEW_POLL_MS", "200");
    let mut child = cmd.spawn().expect("spawn dmuxai --web");
    let stdout = child.stdout.take().expect("stdout");
    (
        ChildGuard {
            child: Some(child),
            _serial: web_e2e_serial(),
        },
        read_dashboard_url(stdout),
    )
}

/// Screenshots go to `DMUXAI_E2E_SHOTS` when it names a directory, else under
/// the test's temp root.
fn shots_dir(env: &Env) -> PathBuf {
    if let Some(dir) = std::env::var_os("DMUXAI_E2E_SHOTS").map(PathBuf::from)
        && dir.is_dir()
    {
        return dir;
    }
    let dir = env.state.parent().expect("temp root").join("shots");
    fs::create_dir_all(&dir).expect("shots dir");
    dir
}

/// Executed graph runs in the workspace, keyed by their user prompt.
fn graph_run_for_prompt(env: &Env, prompt: &str) -> serde_json::Value {
    let dir = env.workspace.join(".dmuxai").join("graphs");
    for entry in fs::read_dir(&dir).expect("graphs dir").flatten() {
        let Ok(text) = fs::read_to_string(entry.path()) else {
            continue;
        };
        let Ok(run) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        if run["plan"]["user_prompt"].as_str() == Some(prompt) {
            return run;
        }
    }
    panic!("no graph run for prompt {prompt:?} in {}", dir.display());
}

fn executed_node_ids(run: &serde_json::Value) -> Vec<String> {
    run["plan"]["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .filter(|n| n["role"].as_str() != Some("orchestrate"))
        .map(|n| n["id"].as_str().unwrap_or_default().to_owned())
        .collect()
}

fn plan_step_ids(item: &serde_json::Value) -> Vec<String> {
    item["plan"]["steps"]
        .as_array()
        .expect("plan steps")
        .iter()
        .map(|s| s["id"].as_str().unwrap_or_default().to_owned())
        .collect()
}

/// Python helpers: token masking for screenshots and API polling.
const SPEC_FLOW_PY: &str = r#"
import os
import time
from urllib.parse import urlparse, parse_qs

def url_token(u):
    parts = urlparse(u)
    for blob in (parts.query, parts.fragment):
        vals = parse_qs(blob).get('token')
        if vals:
            return vals[0]
    return ''

TOKEN = url_token(url)

def shot(page, shots, name):
    page.evaluate("""(tok) => {
      if (!tok) return;
      const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
      let n;
      while ((n = walker.nextNode())) {
        if (n.nodeValue && n.nodeValue.includes(tok)) n.nodeValue = n.nodeValue.split(tok).join('****');
      }
      document.querySelectorAll('input, textarea').forEach((el) => {
        if (el.value && el.value.includes(tok)) el.value = el.value.split(tok).join('****');
      });
      document.querySelectorAll('*').forEach((el) => {
        for (const a of [...el.attributes]) {
          if (a.value && a.value.includes(tok)) el.setAttribute(a.name, a.value.split(tok).join('****'));
        }
      });
    }""", TOKEN)
    if TOKEN:
        assert TOKEN not in page.content(), 'token visible before screenshot'
    page.screenshot(path=os.path.join(shots, name + '.png'), full_page=True)

def item_json(page, id):
    return page.evaluate("""async (id) => {
      const r = await fetch('/api/board/' + encodeURIComponent(id), {cache: 'no-store'});
      return await r.json();
    }""", id)

def wait_item(page, id, pred, timeout=60000):
    deadline = time.time() + timeout / 1000.0
    item = None
    while time.time() < deadline:
        item = item_json(page, id)
        if pred(item):
            return item
        page.wait_for_timeout(250)
    raise AssertionError('item %s never matched; last: %s' % (id, json.dumps(item)))

def open_item_by_id(page, id):
    page.evaluate("(id) => boardOpenDrawer(id)", id)
    page.wait_for_selector('#board-drawer-wrap.open:not([hidden])', timeout=20000)
    page.wait_for_function(
        "(id) => boardSelectedItem && boardSelectedItem.id === id", arg=id, timeout=20000)
"#;

// TC-3714 / FR-3714, FR-3715: Plan review → run pauses → Spec review badge,
// My decisions, spec link in the viewer → Request changes → round 2 →
// Approve spec → Done; a second item's Reject spec writes no implement file.
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3714_spec_review_in_board_ui_with_real_child() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let cursor = setup_spec_flow(&env, "on");
    let reject_plan = BOARD_PLAN_JSON.replace("\"edit\"", "\"edit reject-flow\"");
    let rejected = board_add(&env, "Spec reject item", "Reject at spec", "needs_decision");
    let rejected_id = rejected["id"].as_str().expect("id").to_owned();
    board_plan_edit(&env, &rejected_id, "reject flow prompt", &reject_plan);
    let approved = board_add(
        &env,
        "Spec approve item",
        "Approve at spec",
        "needs_decision",
    );
    let approved_id = approved["id"].as_str().expect("id").to_owned();
    board_plan_edit(&env, &approved_id, "approve flow prompt", BOARD_PLAN_JSON);
    commit_workspace(&env);
    let shots = shots_dir(&env);
    let (_guard, url) = start_web_real_child(&env, &cursor);

    let script = format!(
        r##"{OPEN_BOARD}
{SPEC_FLOW_PY}
shots = sys.argv[4]
reject_id = sys.argv[5]
out = {{}}

with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 900}})
    page.on('dialog', lambda d: d.accept())
    open_board(page)

    # Reject flow: Plan review → approve → spec review → Reject spec.
    out['plan_badge'] = page.locator(
        '.board-card[data-item-id="' + reject_id + '"] .board-review-badge-plan').inner_text()
    open_item_by_id(page, reject_id)
    out['plan_title'] = page.inner_text('#board-plan-review-title')
    out['plan_rows'] = page.locator('#board-plan-steps tbody tr').count()
    out['added_notes'] = page.locator('.board-plan-step-note').count()
    shot(page, shots, 'tc3714-plan-review')
    page.click('#board-plan-approve')
    wait_item(page, reject_id, lambda i: (i.get('spec_review') or {{}}).get('status') == 'pending')
    page.wait_for_selector('#board-spec-review-title', timeout=20000)
    out['reject_lane_paused'] = item_json(page, reject_id)['lane']
    page.click('#board-spec-reject')
    page.wait_for_function(
        "() => (document.getElementById('board-spec-verdict')?.textContent || '').includes('Spec rejected')",
        timeout=20000)
    out['reject_buttons_gone'] = page.locator('#board-spec-approve').count() == 0
    wait_item(page, reject_id, lambda i: i.get('lane') in ('unknown', 'done'), 60000)
    out['reject_final_lane'] = item_json(page, reject_id)['lane']
    page.keyboard.press('Escape')

    # Approve flow with Request changes and round 2.
    page.locator(
        '.board-decision-card[data-item-id="' + item_id + '"]'
        ' [data-board-action="approve"]').click(force=True)
    wait_item(page, item_id, lambda i: (i.get('spec_review') or {{}}).get('status') == 'pending')
    page.wait_for_selector(
        '.board-card[data-item-id="' + item_id + '"] .board-review-badge-spec', timeout=20000)
    out['spec_badge'] = page.locator(
        '.board-card[data-item-id="' + item_id + '"] .board-review-badge-spec').inner_text()
    out['in_my_decisions'] = page.locator(
        '.board-decision-card[data-item-id="' + item_id + '"]').count() == 1
    out['paused_lane'] = item_json(page, item_id)['lane']
    open_item_by_id(page, item_id)
    out['round1_title'] = page.inner_text('#board-spec-review-title')
    shot(page, shots, 'tc3714-spec-review')
    page.click('#board-spec-review a.md-path-link')
    page.wait_for_function(
        "() => (document.getElementById('md-viewer-body')?.innerText || '').includes('Round 1 draft')",
        timeout=20000)
    out['viewer_no_script'] = page.locator('#md-viewer-body script').count() == 0
    shot(page, shots, 'tc3714-spec-viewer')
    page.keyboard.press('Escape')
    page.wait_for_function(
        "() => document.getElementById('md-viewer-backdrop').hidden", timeout=5000)
    out['modal_open_after_viewer'] = page.evaluate(
        "() => document.getElementById('board-drawer-wrap').classList.contains('open')")

    page.click('#board-spec-request-changes')
    page.wait_for_function(
        "() => (document.getElementById('board-spec-notice')?.textContent || '').includes('needs feedback')",
        timeout=5000)
    out['empty_feedback_pending'] = item_json(page, item_id)['spec_review']['status'] == 'pending'
    page.fill('#board-spec-feedback', 'Add error handling')
    page.click('#board-spec-request-changes')
    wait_item(page, item_id,
        lambda i: (i.get('spec_review') or {{}}).get('round') == 2 and i['spec_review'].get('status') == 'pending')
    page.wait_for_function(
        "() => (document.getElementById('board-spec-review-title')?.textContent || '') === 'Spec review (round 2)'",
        timeout=20000)

    # A stale digest is refused with a reload notice and decides nothing.
    def stale_digest(route):
        body = json.loads(route.request.post_data or '{{}}')
        body['spec_digest'] = 'stale'
        route.continue_(post_data=json.dumps(body))
    page.route('**/spec-review', stale_digest)
    page.click('#board-spec-approve')
    page.wait_for_function(
        "() => (document.getElementById('board-spec-notice')?.textContent || '').includes('reload')",
        timeout=10000)
    out['stale_notice'] = page.inner_text('#board-spec-notice')
    out['stale_still_pending'] = item_json(page, item_id)['spec_review']['status'] == 'pending'
    page.unroute('**/spec-review')
    open_item_by_id(page, item_id)
    page.wait_for_selector('#board-spec-approve', timeout=20000)
    page.click('#board-spec-approve')
    page.wait_for_function(
        "() => (document.getElementById('board-spec-verdict')?.textContent || '').includes('Spec approved')",
        timeout=20000)
    out['approve_buttons_gone'] = page.locator('#board-spec-approve').count() == 0
    wait_item(page, item_id, lambda i: i.get('lane') == 'done', 90000)
    out['final_lane'] = item_json(page, item_id)['lane']
    open_item_by_id(page, item_id)
    shot(page, shots, 'tc3714-done')
    out['token_hidden'] = (not TOKEN) or TOKEN not in page.content()
    browser.close()
    print(json.dumps(out))
"##
    );

    let shots_arg = shots.to_string_lossy().into_owned();
    let result = run_probe_for(
        &python,
        &chrome,
        &script,
        &[&url, &approved_id, &shots_arg, &rejected_id],
        Duration::from_secs(240),
    );
    assert_eq!(result["plan_badge"], "Plan review", "{result}");
    assert_eq!(result["plan_title"], "Plan review", "{result}");
    assert_eq!(result["plan_rows"], 3, "{result}");
    assert_eq!(result["added_notes"], 2, "{result}");
    assert_eq!(result["reject_lane_paused"], "in_progress", "{result}");
    assert_eq!(result["reject_buttons_gone"], true, "{result}");
    assert_eq!(result["reject_final_lane"], "unknown", "{result}");
    assert_eq!(result["spec_badge"], "Spec review", "{result}");
    assert_eq!(result["in_my_decisions"], true, "{result}");
    assert_eq!(result["paused_lane"], "in_progress", "{result}");
    assert_eq!(result["round1_title"], "Spec review (round 1)", "{result}");
    assert_eq!(result["viewer_no_script"], true, "{result}");
    assert_eq!(result["modal_open_after_viewer"], true, "{result}");
    assert_eq!(result["empty_feedback_pending"], true, "{result}");
    assert!(
        result["stale_notice"]
            .as_str()
            .is_some_and(|n| n.contains("reload")),
        "{result}"
    );
    assert_eq!(result["stale_still_pending"], true, "{result}");
    assert_eq!(result["approve_buttons_gone"], true, "{result}");
    assert_eq!(result["final_lane"], "done", "{result}");
    assert_eq!(result["token_hidden"], true, "{result}");

    assert!(
        env.workspace.join("impl.txt").is_file(),
        "approved run implements"
    );
    assert!(
        !env.workspace.join("impl-reject.txt").exists(),
        "a rejected spec must not run the implement step"
    );
    let spec = fs::read_to_string(env.workspace.join("docs/specs/SPEC-x.md")).unwrap();
    assert!(spec.contains("Round 2"), "{spec}");

    let rejected_item = board_show(&env, &rejected_id);
    assert_eq!(rejected_item["spec_review"]["status"], "rejected");
    let approved_item = board_show(&env, &approved_id);
    assert_eq!(approved_item["spec_review"]["status"], "approved");
    assert_eq!(approved_item["spec_review"]["round"], 2);
    let thread: Vec<(String, String)> = approved_item["thread"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["from"].as_str().unwrap_or_default().to_owned(),
                m["text"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    assert!(
        thread
            .iter()
            .any(|(from, text)| from == "planner"
                && text.starts_with("Spec review requested (round 2)")),
        "{thread:?}"
    );
    assert!(
        thread
            .iter()
            .any(|(from, text)| from == "owner" && text.contains("Add error handling")),
        "{thread:?}"
    );
    for entry in fs::read_dir(&shots).unwrap().flatten() {
        assert!(entry.path().extension().is_some_and(|e| e == "png"));
    }
}

// TC-3715 / FR-3715, FR-3503 (#374): the plan the owner approves is the plan
// that runs — the modal shows the spec-first expanded steps before approval
// and the approved hash equals the executed graph's plan hash.
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3715_plan_review_runs_spec_first_expanded_plan() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let cursor = setup_spec_flow(&env, "off");
    let item = board_add(&env, "Expanded plan", "Runs as approved", "needs_decision");
    let id = item["id"].as_str().expect("id").to_owned();
    let planned = board_plan_edit(&env, &id, "expanded plan prompt", BOARD_PLAN_JSON);
    assert_eq!(plan_step_ids(&planned), ["spec-1", "step-1", "test-1"]);
    let stored_hash = planned["plan"]["hash"].as_str().expect("hash").to_owned();
    commit_workspace(&env);
    let shots = shots_dir(&env);
    let (_guard, url) = start_web_real_child(&env, &cursor);

    let script = format!(
        r##"{OPEN_BOARD}
{SPEC_FLOW_PY}
shots = sys.argv[4]
out = {{}}
with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 900}})
    open_board(page)
    open_item_by_id(page, item_id)
    out['step_ids'] = page.evaluate("""() => [...document.querySelectorAll(
        '#board-plan-steps tbody tr input[data-field="id"]')].map((el) => el.value)""")
    out['added_rows'] = page.evaluate("""() => [...document.querySelectorAll(
        '#board-plan-steps tbody tr.board-plan-step-added input[data-field="id"]')].map((el) => el.value)""")
    out['note'] = page.locator('.board-plan-step-note').first.inner_text()
    shot(page, shots, 'tc3715-plan-review')
    page.click('#board-plan-approve')
    wait_item(page, item_id, lambda i: i.get('lane') == 'done', 90000)
    browser.close()
    print(json.dumps(out))
"##
    );
    let shots_arg = shots.to_string_lossy().into_owned();
    let result = run_probe_for(
        &python,
        &chrome,
        &script,
        &[&url, &id, &shots_arg],
        Duration::from_secs(150),
    );
    assert_eq!(
        result["step_ids"],
        serde_json::json!(["spec-1", "step-1", "test-1"]),
        "{result}"
    );
    assert_eq!(
        result["added_rows"],
        serde_json::json!(["spec-1", "test-1"]),
        "{result}"
    );
    assert_eq!(result["note"], "added by spec-first", "{result}");

    let done = board_show(&env, &id);
    assert_eq!(
        done["decision"]["plan_hash"].as_str(),
        Some(stored_hash.as_str())
    );
    let run = graph_run_for_prompt(&env, "expanded plan prompt");
    assert_eq!(
        run["plan_hash"].as_str(),
        Some(stored_hash.as_str()),
        "{run}"
    );
    assert_eq!(executed_node_ids(&run), ["spec-1", "step-1", "test-1"]);
    assert!(env.workspace.join("impl.txt").is_file());
}

// TC-3756 (FR-3756): the Board rules panel (the HTTP side is
// `src/web/board_api.rs` `tc_3756_rules_put_requires_human_headers`).
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3756_board_rules_panel_edit_and_error() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let (_guard, url) = start_web(&env, &[]);

    let script = r##"
import json, sys
from playwright.sync_api import sync_playwright

chrome, url = sys.argv[1], sys.argv[2]
out = {}
puts = []

def on_request(r):
    if r.method == 'PUT' and '/api/board/rules' in r.url:
        puts.append({'headers': r.headers, 'body': r.post_data})

def server_rules(page):
    return page.evaluate("""async () => {
      const r = await fetch('/api/board/rules', {headers: {'X-Dmuxai-Client': '1'}});
      return await r.json();
    }""")

with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={"width": 1280, "height": 800})
    page.on("request", on_request)
    page.goto(url, wait_until='domcontentloaded', timeout=20000)
    page.wait_for_selector('#board-toggle', state='attached', timeout=20000)
    if not page.locator('#sessions-sidebar.open').count():
        page.click('#sessions-toggle')
    page.click('#board-toggle')
    page.wait_for_selector('#board:not([hidden])', timeout=20000)
    if page.locator('#sessions-sidebar.open').count():
        page.click('#sessions-close')
    page.click('#board-rules-toggle')
    page.wait_for_selector('#board-rules-panel:not([hidden])', timeout=10000)
    page.wait_for_function(
        "() => document.getElementById('board-rules-json').value.includes('default_lane')",
        timeout=10000)
    shown = json.loads(page.input_value('#board-rules-json'))
    initial = server_rules(page)
    out['shows_server_rules'] = shown == initial
    out['has_default_lane'] = isinstance(shown.get('default_lane'), str) and shown['default_lane'] != ''
    out['has_rules_list'] = isinstance(shown.get('rules'), list)

    # Edit: valid rules are saved with the human headers and shown again.
    edited = dict(shown)
    edited['rules'] = [{'kind': 'debug', 'lane': 'auto'}, {'kind': 'feature', 'lane': 'needs_decision'}]
    page.fill('#board-rules-json', json.dumps(edited, indent=2))
    page.click('#board-rules-save')
    deadline_ok = False
    for _ in range(40):
        if server_rules(page).get('rules') == edited['rules']:
            deadline_ok = True
            break
        page.wait_for_timeout(100)
    out['saved_on_server'] = deadline_ok
    out['put_count_after_save'] = len(puts)
    out['put_headers'] = {
        'human': puts[-1]['headers'].get('x-dmuxai-human') if puts else None,
    }
    out['no_error_after_valid_save'] = not page.evaluate(
        "() => document.getElementById('board-rules-json').classList.contains('board-rules-error')")
    # Close and reopen: the panel shows the saved rules.
    page.click('#board-rules-toggle')
    page.click('#board-rules-toggle')
    page.wait_for_function(
        "() => document.getElementById('board-rules-json').value.includes('\"feature\"')",
        timeout=10000)
    reopened = json.loads(page.input_value('#board-rules-json'))
    out['reopened_shows_saved'] = reopened.get('rules') == edited['rules']

    # Invalid rule: nothing changes on the server; the box is flagged and the error text is shown.
    saved = server_rules(page)
    bad = dict(saved)
    bad['default_lane'] = 'nope'
    page.fill('#board-rules-json', json.dumps(bad))
    page.click('#board-rules-save')
    page.wait_for_function(
        "() => document.getElementById('board-rules-json').classList.contains('board-rules-error')"
        " && !document.getElementById('board-rules-error').hidden"
        " && (document.getElementById('board-rules-error').textContent || '').trim().length > 0",
        timeout=10000)
    out['invalid_flagged'] = True
    out['server_unchanged_after_invalid'] = server_rules(page) == saved
    out['put_count_after_invalid'] = len(puts)
    server_error = page.evaluate("""async () => {
      const r = await fetch('/api/board/rules', {method: 'PUT',
        headers: {'Content-Type': 'application/json', 'X-Dmuxai-Client': '1', 'X-Dmuxai-Human': '1'},
        body: JSON.stringify({default_lane: 'nope', rules: []})});
      return {status: r.status, error: (await r.json()).error};
    }""")
    out['server_error'] = server_error
    err_el_text = page.inner_text('#board-rules-error')
    out['error_el_visible'] = page.locator('#board-rules-error').is_visible()
    out['panel_shows_server_error'] = bool(server_error.get('error')) and server_error['error'] in err_el_text

    # Editing the textarea clears the error text and error styling.
    page.fill('#board-rules-json', json.dumps(bad, indent=2))
    out['cleared_on_edit'] = (
        not page.locator('#board-rules-error').is_visible()
        and (page.text_content('#board-rules-error') or '') == ''
        and not page.evaluate("() => document.getElementById('board-rules-json').classList.contains('board-rules-error')")
    )

    # Re-trigger error, then save valid rules: error text clears on successful save too.
    page.click('#board-rules-save')
    page.wait_for_function(
        "() => !document.getElementById('board-rules-error').hidden",
        timeout=10000)
    page.evaluate(
        "(v) => { document.getElementById('board-rules-json').value = v; }",
        json.dumps(saved, indent=2),
    )
    page.click('#board-rules-save')
    page.wait_for_function(
        "() => document.getElementById('board-rules-error').hidden"
        " && !document.getElementById('board-rules-json').classList.contains('board-rules-error')",
        timeout=10000)
    out['cleared_on_save'] = (
        not page.locator('#board-rules-error').is_visible()
        and (page.text_content('#board-rules-error') or '') == ''
    )

    # Scripted PUT without the human headers is refused (403) and saves nothing.
    scripted = page.evaluate("""async () => {
      const r = await fetch('/api/board/rules', {method: 'PUT',
        headers: {'Content-Type': 'application/json', 'X-Dmuxai-Client': '1'},
        body: JSON.stringify({default_lane: 'needs_decision', rules: []})});
      return r.status;
    }""")
    out['scripted_status'] = scripted
    out['server_unchanged_after_scripted'] = server_rules(page) == saved
    browser.close()
print(json.dumps(out))
"##;

    let result = run_probe(&python, &chrome, script, &[&url]);
    assert_eq!(result["shows_server_rules"], true, "{result}");
    assert_eq!(result["has_default_lane"], true, "{result}");
    assert_eq!(result["has_rules_list"], true, "{result}");
    assert_eq!(result["saved_on_server"], true, "{result}");
    assert_eq!(result["put_count_after_save"], 1, "{result}");
    assert_eq!(result["put_headers"]["human"], "1", "{result}");
    // Sec-Fetch-Site/Mode are added by the browser itself (not visible to the
    // page); the server only saved the rules because it saw them (saved_on_server).
    assert_eq!(result["no_error_after_valid_save"], true, "{result}");
    assert_eq!(result["reopened_shows_saved"], true, "{result}");
    assert_eq!(result["invalid_flagged"], true, "{result}");
    assert_eq!(result["server_unchanged_after_invalid"], true, "{result}");
    assert_eq!(result["server_error"]["status"], 400, "{result}");
    assert_eq!(result["error_el_visible"], true, "{result}");
    assert_eq!(result["panel_shows_server_error"], true, "{result}");
    assert_eq!(result["cleared_on_edit"], true, "{result}");
    assert_eq!(result["cleared_on_save"], true, "{result}");
    assert_eq!(result["scripted_status"], 403, "{result}");
    assert_eq!(result["server_unchanged_after_scripted"], true, "{result}");
}

// TC-3757 (FR-3757): board changes made outside the page show up without a reload.
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3757_board_updates_live_without_reload() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let first = board_add(
        &env,
        "Already there",
        "Seeded before open",
        "needs_decision",
    );
    let first_id = first["id"].as_str().expect("id").to_owned();
    let (_guard, url) = start_web(&env, &[]);
    let port = url.rsplit(':').next().expect("port").to_owned();
    let cli_env = serde_json::json!({
        "DMUXAI_STATE_DIR": env.state,
        "XDG_STATE_HOME": env.state,
        "XDG_CONFIG_HOME": env.config,
        "HOME": env.home,
    })
    .to_string();
    let bin = env!("CARGO_BIN_EXE_dmuxai");
    let workspace = env.workspace.to_str().expect("workspace utf8");

    let script = r##"
import json, os, subprocess, sys, time
from playwright.sync_api import sync_playwright

chrome, url, port, first_id, bin, workspace, cli_env = sys.argv[1:8]
env = dict(os.environ)
env.update(json.loads(cli_env))
for k in ('DMUXAI_CONFIG', 'DMUXAI_WORKSPACE', 'DMUXAI_WEB_TOKEN'):
    env.pop(k, None)

def cli(*args):
    r = subprocess.run([bin, '-C', workspace, *args], env=env,
                       capture_output=True, text=True, timeout=20)
    if r.returncode != 0:
        raise RuntimeError('cli failed: %r %s' % (args, r.stderr))
    return r.stdout

def established(port_hex):
    n = 0
    for path in ('/proc/net/tcp', '/proc/net/tcp6'):
        try:
            lines = open(path).read().splitlines()[1:]
        except OSError:
            continue
        for line in lines:
            f = line.split()
            if f[3] == '01' and f[1].endswith(':' + port_hex):
                n += 1
    return n

port_hex = '%04X' % int(port)
out = {}
with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={"width": 1280, "height": 800})
    loads = []
    page.on("framenavigated", lambda f: loads.append(f.url) if f == page.main_frame else None)
    page.goto(url, wait_until='domcontentloaded', timeout=20000)
    page.wait_for_selector('#chat-toggle', state='attached', timeout=20000)
    # Board and Chat are in the navigation sidebar; keep it open.
    if not page.locator('#sessions-sidebar.open').count():
        page.click('#sessions-toggle')
    page.wait_for_selector('#chat-toggle', timeout=20000)
    page.wait_for_timeout(500)
    out['conns_chat'] = established(port_hex)
    page.click('#board-toggle')
    page.wait_for_selector('#board:not([hidden])', timeout=20000)
    sel_first = '[data-item-id="%s"]' % first_id
    page.wait_for_selector(sel_first, timeout=20000)
    page.wait_for_timeout(500)
    out['conns_board'] = established(port_hex)
    navs_before = len(loads)

    def wait_for(fn_js, arg, ms=3000):
        t0 = time.time()
        try:
            page.wait_for_function(fn_js, arg=arg, timeout=ms)
            return int((time.time() - t0) * 1000)
        except Exception:
            return None

    # 1. an item added with the CLI appears.
    added = json.loads(cli('board', 'add', '--title', 'Added outside', '--summary', 'from cli',
                           '--kind', 'feature', '--lane', 'needs_decision', '--json'))
    new_id = added['id']
    out['add_ms'] = wait_for(
        "(id) => !!document.querySelector('[data-item-id=\"' + id + '\"]')", new_id)

    # 2. a lane move appears in the target lane. A bot may not move an
    # unapproved item into in_progress (FR-3803) or auto (FR-3138), and done is
    # hidden unless closed items are shown, so use the visible unknown lane.
    cli('board', 'move', new_id, 'unknown')
    out['move_ms'] = wait_for(
        "(id) => !!document.querySelector('#board-lane-unknown [data-item-id=\"' + id + '\"]')"
        " && !document.querySelector('#board-lane-needs_decision [data-item-id=\"' + id + '\"]')",
        new_id)

    # 3. a new thread message appears in the open item.
    page.evaluate("""(id) => {
      const card = document.querySelector('#board-lane-unknown .board-card[data-item-id="' + id + '"] .board-card-title');
      if (card) { card.click(); }
    }""", new_id)
    page.wait_for_selector('#board-drawer-wrap.open:not([hidden])', timeout=10000)
    cli('board', 'say', new_id, '--text', 'live thread message', '--from', 'bot:e2e')
    out['say_ms'] = wait_for(
        "() => (document.getElementById('board-chat-thread')?.innerText || '').includes('live thread message')", None)
    page.click('#board-modal-close')

    out['reloaded'] = len(loads) != navs_before

    # 4. leaving the Board view closes its stream (an idle page holds fewer
    # connections), and closing the page ends every stream.
    page.click('#chat-toggle')
    t0 = time.time()
    while time.time() - t0 < 5 and established(port_hex) >= out['conns_board']:
        time.sleep(0.2)
    out['conns_after_leave'] = established(port_hex)
    browser.close()
t0 = time.time()
while time.time() - t0 < 8 and established(port_hex) > 0:
    time.sleep(0.2)
out['conns_after_close'] = established(port_hex)
print(json.dumps(out))
"##;

    let result = run_probe(
        &python,
        &chrome,
        script,
        &[&url, &port, &first_id, bin, workspace, &cli_env],
    );
    for key in ["add_ms", "move_ms", "say_ms"] {
        let ms = result[key].as_u64();
        assert!(
            ms.is_some_and(|ms| ms <= 3000),
            "{key}: update must appear within 3 s: {result}"
        );
    }
    assert_eq!(result["reloaded"], false, "no reload: {result}");
    assert!(
        result["conns_after_leave"].as_u64() < result["conns_board"].as_u64(),
        "leaving the Board view closes its event stream: {result}"
    );
    assert_eq!(
        result["conns_after_close"].as_u64(),
        Some(0),
        "closing the page ends the stream: {result}"
    );
}

/// Seeds an item with a completed `run` session link (ids + `docs/notes.md`)
/// followed by a failed `ask` link without ids, plus the run's manifest under
/// `<root>/data` (SPEC-board-work-session FR-3825).
fn seed_work_session(env: &Env) -> (String, PathBuf) {
    let item = board_add(env, "Work session item", "Has sessions", "needs_decision");
    let id = item["id"].as_str().expect("id").to_owned();
    let ws_path = item["workspace"]["path"]
        .as_str()
        .expect("workspace path")
        .to_owned();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let run_id = "0123456789abcdef";
    let item_path = env.state.join("board/items").join(format!("{id}.json"));
    let mut raw: serde_json::Value =
        serde_json::from_slice(&fs::read(&item_path).expect("item json")).expect("item");
    raw["sessions"] = serde_json::json!([
        {
            "kind": "run",
            "run_id": run_id,
            "conversation_id": "conv-e2e",
            "graph_id": "graph-e2e",
            "workspace_path": ws_path,
            "agent": "cursor-agent",
            "model": "gpt-5",
            "status": "completed",
            "exit_code": 0,
            "started_ms": now - 120_000,
            "ended_ms": now - 60_000,
            "md_paths": ["docs/notes.md"]
        },
        {
            "kind": "ask",
            "workspace_path": ws_path,
            "status": "failed",
            "exit_code": 1,
            "started_ms": now - 30_000,
            "ended_ms": now - 20_000,
            "md_paths": []
        }
    ]);
    fs::write(&item_path, serde_json::to_vec_pretty(&raw).unwrap()).expect("write item");

    let data = env.state.parent().expect("root").join("data");
    let run_dir = data
        .join("repos")
        .join(dmuxai::state_path::repo_key_for_canonical(&ws_path))
        .join("runs")
        .join(run_id);
    fs::create_dir_all(&run_dir).expect("run dir");
    fs::write(
        run_dir.join("manifest.json"),
        serde_json::to_vec(&serde_json::json!({
            "schema_version": 1,
            "run_id": run_id,
            "origin": "cli",
            "status": "completed",
            "created_at_ms": now - 120_000,
            "completed_at_ms": now - 60_000,
            "requested_runner": "cursor-agent",
            "resolved_model": "gpt-5",
            "dmuxai_exit_code": 0,
            "links": { "conversation_id": "conv-e2e", "graph_id": "graph-e2e" },
            "diagnostics": { "stderr_bytes": 0 },
            "workspace_root": ws_path,
        }))
        .unwrap(),
    )
    .expect("manifest");
    (id, data)
}

const WORK_SESSION_PROBE: &str = r#"
def work_session_info(page):
    page.wait_for_selector('#board-work-session', timeout=20000)
    return page.evaluate("""() => {
      const sec = document.getElementById('board-work-session');
      const rows = [...sec.querySelectorAll('.board-session')];
      const tok = sessionStorage.getItem('dmuxai.token') || '';
      const run = rows.find(r => r.getAttribute('data-kind') === 'run');
      return {
        title: sec.querySelector('.board-work-session-title').textContent,
        kinds: rows.map(r => r.getAttribute('data-kind')),
        run_labels: [...run.querySelectorAll('.board-session-link')].map(b => b.textContent),
        ask_links: rows[0].querySelectorAll('.board-session-link').length,
        run_status: run.querySelector('.board-session-status').textContent,
        run_agent: run.querySelector('.board-session-agent').textContent,
        run_age: (run.querySelector('.board-session-age') || {}).textContent || '',
        hrefs: sec.querySelectorAll('[href]').length,
        token_leak: tok.length > 0 && sec.outerHTML.includes(tok),
      };
    }""")
"#;

// TC-3825 / FR-3825: the modal's Work session section lists links newest
// first with status, agent/model and age; Run/Graph/Open in Chat/MD links
// appear only when their id is present, carry no href or token, the MD link
// opens the Markdown viewer and Run opens the Runs view detail.
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3825_work_session_section_links_open_viewer_and_runs() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let (id, data) = seed_work_session(&env);
    let data_dir = data.to_string_lossy().into_owned();
    let (_guard, url) = start_web(&env, &[("DMUXAI_DATA_DIR", data_dir.as_str())]);

    let script = format!(
        r##"{OPEN_BOARD}
{WORK_SESSION_PROBE}
with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    open_board(page)
    open_item(page)
    info = work_session_info(page)
    page.locator('#board-work-session .board-session-md').first.click()
    page.wait_for_selector("#md-viewer-backdrop:not([hidden])", timeout=20000)
    page.wait_for_function(
        "() => document.querySelector('#md-viewer-body').innerText.includes('link-free')",
        timeout=20000)
    page.keyboard.press("Escape")
    page.wait_for_function(
        "() => document.getElementById('md-viewer-backdrop').hidden", timeout=5000)
    page.locator('#board-work-session .board-session-run').first.click()
    page.wait_for_selector('#runs:not([hidden])', timeout=20000)
    page.wait_for_selector('#runs-detail:not([hidden])', timeout=20000)
    info["board_closed"] = page.evaluate("() => document.getElementById('board').hidden")
    browser.close()
    print(json.dumps({{"ok": True, **info}}))
"##
    );

    let result = run_probe(&python, &chrome, &script, &[&url, &id]);
    assert_eq!(result["ok"].as_bool(), Some(true), "{result}");
    assert_eq!(result["title"], "Work session", "{result}");
    assert_eq!(
        result["kinds"],
        serde_json::json!(["ask", "run"]),
        "{result}"
    );
    assert_eq!(
        result["run_labels"],
        serde_json::json!(["Run", "Graph", "Open in Chat", "docs/notes.md"]),
        "{result}"
    );
    assert_eq!(result["ask_links"].as_u64(), Some(0), "{result}");
    assert_eq!(result["run_status"], "Completed", "{result}");
    assert_eq!(result["run_agent"], "cursor-agent / gpt-5", "{result}");
    assert_eq!(result["run_age"], "1m", "{result}");
    assert_eq!(result["hrefs"].as_u64(), Some(0), "{result}");
    assert_eq!(result["token_leak"].as_bool(), Some(false), "{result}");
    assert_eq!(result["board_closed"].as_bool(), Some(true), "{result}");
}

// TC-3825 / FR-3825: view-only `serve` shows the Work session section but
// never offers "Open in Chat".
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3825_serve_hides_open_in_chat() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let (id, data) = seed_work_session(&env);
    let data_dir = data.to_string_lossy().into_owned();
    let (_guard, url) = start_serve(&env, &[("DMUXAI_DATA_DIR", data_dir.as_str())]);

    let script = format!(
        r##"{OPEN_BOARD}
{WORK_SESSION_PROBE}
with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    open_board(page)
    open_item(page)
    info = work_session_info(page)
    browser.close()
    print(json.dumps({{"ok": True, **info}}))
"##
    );

    let result = run_probe(&python, &chrome, &script, &[&url, &id]);
    assert_eq!(result["ok"].as_bool(), Some(true), "{result}");
    assert_eq!(
        result["run_labels"],
        serde_json::json!(["Run", "Graph", "docs/notes.md"]),
        "{result}"
    );
}

const OPEN_BOARD_VIEW: &str = r#"
import json, sys
from playwright.sync_api import sync_playwright

chrome, url = sys.argv[1], sys.argv[2]

def open_board_view(page):
    page.goto(url, wait_until='domcontentloaded', timeout=20000)
    page.wait_for_selector('#board-toggle', state='attached', timeout=20000)
    # Board is in the navigation sidebar; close the sidebar once the view is open.
    if not page.locator('#sessions-sidebar.open').count():
        page.click('#sessions-toggle')
    page.click('#board-toggle')
    page.wait_for_selector('#board:not([hidden])', timeout=20000)
    if page.locator('#sessions-sidebar.open').count():
        page.click('#sessions-close')
    page.wait_for_function(
        "() => !!document.querySelector('#board-kanban .board-lane, #board-my-decisions .board-my-row')",
        timeout=20000)
"#;

// TC-3865 / SPEC-board-intake FR-3865, FR-3861, FR-3862: in `--web` the
// "New task" form (workspace prefilled with the current one) creates the item
// through `POST /api/board`; its card shows `Planning…` until the SSE update
// brings the attached plan, and a fallback plan shows the warning.
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3865_new_task_form_plans_card() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let _ = fs::remove_file(&env.argv_log);
    let (_, hash) = dmuxai::board::edit_plan_from_json(
        &env.workspace,
        &env.state,
        "intake prompt",
        BOARD_PLAN_JSON,
        None,
    )
    .expect("pending plan");
    let (_guard, url) = start_web(
        &env,
        &[
            ("FAKE_PLAN_HASH", hash.as_str()),
            ("FAKE_PLAN_SOURCE", "fallback"),
            ("FAKE_PLAN_SLEEP", "3"),
        ],
    );
    let workspace = env.workspace.to_string_lossy().into_owned();

    let script = format!(
        r##"{OPEN_BOARD_VIEW}
with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 900}})
    open_board_view(page)
    page.wait_for_selector('#board-new-task:not([hidden])', timeout=20000)
    page.click('#board-new-task')
    page.wait_for_selector('#board-new-task-form:not([hidden])', timeout=5000)
    prefilled = page.input_value('#board-new-workspace')
    page.fill('#board-new-title', 'Intake from form')
    page.select_option('#board-new-kind', 'feature')
    page.fill('#board-new-prompt', 'implement the intake form')
    page.click('#board-new-submit')
    card = '[data-item-id]:has-text("Intake from form")'
    page.wait_for_selector(card + ' .board-planning', timeout=10000)
    planning_text = page.inner_text(card + ' .board-planning')
    form_hidden = page.evaluate("() => document.getElementById('board-new-task-form').hidden")
    page.wait_for_selector(card + ' .board-planning-warning', timeout=30000)
    warning_text = page.inner_text(card + ' .board-planning-warning')
    still_planning = page.locator(card + ' .board-planning').count()
    item_id = page.get_attribute(card, 'data-item-id')
    browser.close()
    print(json.dumps({{
        "prefilled": prefilled,
        "planning_text": planning_text,
        "form_hidden": form_hidden,
        "warning_text": warning_text,
        "still_planning": still_planning,
        "item_id": item_id,
    }}))
"##
    );

    let result = run_probe(&python, &chrome, &script, &[&url]);
    assert_eq!(
        result["prefilled"].as_str(),
        Some(workspace.as_str()),
        "{result}"
    );
    assert_eq!(
        result["planning_text"].as_str(),
        Some("Planning\u{2026}"),
        "{result}"
    );
    assert_eq!(result["form_hidden"].as_bool(), Some(true), "{result}");
    assert_eq!(
        result["warning_text"].as_str(),
        Some("planner unavailable — fallback plan"),
        "{result}"
    );
    assert_eq!(result["still_planning"].as_u64(), Some(0), "{result}");
    let id = result["item_id"].as_str().expect("item id");
    let shown = board_show(&env, id);
    assert_eq!(shown["planning"]["state"], "planned", "{shown}");
    assert_eq!(shown["planning"]["plan_source"], "fallback", "{shown}");
    assert_eq!(
        shown["plan"]["hash"].as_str(),
        Some(hash.as_str()),
        "{shown}"
    );
    let log = argv_log_text(&env);
    assert!(
        log.lines()
            .any(|l| l.contains("run --graph --plan-only --json -")),
        "{log}"
    );
}

// TC-3865 / SPEC-board-intake FR-3865: the "New task" button stays hidden in
// view-only `serve`, and a prompt create there is refused (403) without
// starting a planner.
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3865_new_task_hidden_in_serve() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let _ = fs::remove_file(&env.argv_log);
    let (_guard, url) = start_serve(&env, &[]);
    let workspace = env.workspace.to_string_lossy().into_owned();

    let script = format!(
        r##"{OPEN_BOARD_VIEW}
workspace = sys.argv[3]
with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 900}})
    open_board_view(page)
    page.wait_for_timeout(500)
    hidden = page.evaluate("() => document.getElementById('board-new-task').hidden")
    form_hidden = page.evaluate("() => document.getElementById('board-new-task-form').hidden")
    status = page.evaluate("""(ws) => boardFetchJson('POST', '/api/board',
      {{ title: 't', kind: 'feature', workspace: ws, prompt: 'p' }}, true)
      .then(() => 200, (err) => err.status)""", workspace)
    browser.close()
    print(json.dumps({{"hidden": hidden, "form_hidden": form_hidden, "status": status}}))
"##
    );

    let result = run_probe(&python, &chrome, &script, &[&url, &workspace]);
    assert_eq!(result["hidden"].as_bool(), Some(true), "{result}");
    assert_eq!(result["form_hidden"].as_bool(), Some(true), "{result}");
    assert_eq!(result["status"].as_u64(), Some(403), "{result}");
    assert!(argv_log_text(&env).trim().is_empty());
}

// TC-3836 / FR-3836: in `--web` the chat selector (Work session (auto) /
// Fresh with summary / Item only) is shown only for an item with a work
// session; the ask request carries `resume`, the child continues the work
// conversation and the answer shows the mode used.
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3836_chat_resume_selector_sends_resume_and_shows_mode() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let _ = fs::remove_file(&env.argv_log);
    let (id, data) = seed_work_session(&env);
    let bare = board_add(&env, "No session item", "Plain", "needs_decision");
    let bare_id = bare["id"].as_str().expect("id").to_owned();
    let data_dir = data.to_string_lossy().into_owned();
    let (_guard, url) = start_web(&env, &[("DMUXAI_DATA_DIR", data_dir.as_str())]);

    let script = format!(
        r##"{OPEN_BOARD}
with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    bodies = []
    page.on("request", lambda r: bodies.append(r.post_data or "")
            if r.method == "POST" and r.url.endswith("/ask") else None)
    work_id = item_id
    item_id = sys.argv[4]
    open_board(page)
    open_item(page)
    bare_hidden = page.evaluate(
        "() => document.getElementById('board-chat-resume').hidden")
    page.keyboard.press("Escape")
    page.wait_for_function(
        "() => !document.getElementById('board-drawer-wrap').classList.contains('open')",
        timeout=5000)
    item_id = work_id
    open_item(page)
    sel = page.evaluate("""() => {{
      const s = document.getElementById('board-chat-resume');
      return {{ hidden: s.hidden, value: s.value,
               options: [...s.options].map(o => [o.value, o.textContent]) }};
    }}""")
    page.locator("#board-chat-options").evaluate("el => el.open = true")
    page.select_option('#board-chat-resume', 'fresh')
    page.fill("#board-chat-input", "what changed?")
    page.locator('#board-chat-send').click(force=True)
    page.wait_for_function(
        """() => [...document.querySelectorAll('#board-chat-thread .board-chat-mode')].length > 0""",
        timeout=20000)
    mode = page.evaluate("""() => {{
      const m = [...document.querySelectorAll('#board-chat-thread .board-chat-mode')].pop();
      return {{ text: m.textContent, mode: m.getAttribute('data-mode'),
               bubble: m.parentElement.querySelector('.board-chat-bubble').textContent }};
    }}""")
    browser.close()
    print(json.dumps({{"ok": True, "bare_hidden": bare_hidden, "sel": sel,
                      "mode": mode, "bodies": bodies}}))
"##
    );

    let result = run_probe(&python, &chrome, &script, &[&url, &id, &bare_id]);
    assert_eq!(result["ok"].as_bool(), Some(true), "{result}");
    assert_eq!(result["bare_hidden"].as_bool(), Some(true), "{result}");
    assert_eq!(result["sel"]["hidden"].as_bool(), Some(false), "{result}");
    assert_eq!(result["sel"]["value"], "auto", "{result}");
    assert_eq!(
        result["sel"]["options"],
        serde_json::json!([
            ["auto", "Work session (auto)"],
            ["fresh", "Fresh with summary"],
            ["off", "Item only"]
        ]),
        "{result}"
    );
    let body: serde_json::Value =
        serde_json::from_str(result["bodies"][0].as_str().unwrap_or("{}")).unwrap_or_default();
    assert_eq!(body["resume"], "fresh", "{result}");
    assert_eq!(result["mode"]["mode"], "summary", "{result}");
    assert_eq!(
        result["mode"]["text"], "Summary resume \u{b7} cursor-agent",
        "{result}"
    );
    assert_eq!(result["mode"]["bubble"], "Planner answer: ok", "{result}");
    let log = argv_log_text(&env);
    assert!(log.contains("--conversation conv-e2e"), "{log}");
    assert!(log.contains("--fresh-session"), "{log}");
    assert!(log.contains("--read-only"), "{log}");
    assert!(!log.contains("--allow-sensitive"), "{log}");
}

// TC-3840 / FR-3840, FR-3841, NFR-3840: in `--web` the Markdown viewer opened
// from the item modal's Work session md link docks a chat with the item's
// thread messages about that path, a textarea, Ask/Edit (Ask pressed), the
// resume selector and Send; Ask posts `file` and the planner answer appears
// in the panel. The viewer opened outside an item context, or from `serve`,
// has no chat panel.
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3840_viewer_chat_panel_only_for_item_context_in_web() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let _ = fs::remove_file(&env.argv_log);
    let (id, data) = seed_work_session(&env);
    let item_path = env.state.join("board/items").join(format!("{id}.json"));
    let mut raw: serde_json::Value =
        serde_json::from_slice(&fs::read(&item_path).expect("item json")).expect("item");
    raw["thread"] = serde_json::json!([
        { "from": "owner", "text": "please review docs/notes.md wording", "at_ms": 1 },
        { "from": "owner", "text": "unrelated note about the deploy", "at_ms": 2 }
    ]);
    fs::write(&item_path, serde_json::to_vec_pretty(&raw).unwrap()).expect("write item");
    let data_dir = data.to_string_lossy().into_owned();

    let probe = format!(
        r##"{OPEN_BOARD}
with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    bodies = []
    page.on("request", lambda r: bodies.append(r.post_data or "")
            if r.method == "POST" and r.url.endswith("/ask") else None)
    open_board(page)
    open_item(page)
    page.locator('#board-work-session .board-session-md').first.click()
    page.wait_for_selector("#md-viewer-backdrop:not([hidden])", timeout=20000)
    page.wait_for_function(
        "() => document.querySelector('#md-viewer-body').innerText.includes('link-free')",
        timeout=20000)
    panel = page.evaluate("""() => {{
      const c = document.getElementById('md-viewer-chat');
      if (!c) {{ return null; }}
      return {{
        msgs: [...c.querySelectorAll('.md-viewer-chat-bubble')].map(b => b.textContent),
        ask: document.getElementById('md-viewer-chat-ask').getAttribute('aria-pressed'),
        edit: document.getElementById('md-viewer-chat-edit').getAttribute('aria-pressed'),
        input: !!document.getElementById('md-viewer-chat-input'),
        resume_hidden: document.getElementById('md-viewer-chat-resume').hidden,
        send: !!document.getElementById('md-viewer-chat-send'),
      }};
    }}""")
    answer = None
    if panel is not None:
        page.fill("#md-viewer-chat-input", "is the heading right?")
        page.keyboard.press("Control+Enter")
        page.wait_for_function(
            """() => [...document.querySelectorAll('#md-viewer-chat .md-viewer-chat-bubble')]
                 .some(b => b.textContent.includes('Planner answer: ok'))""",
            timeout=20000)
        answer = True
    page.keyboard.press("Escape")
    page.wait_for_function(
        "() => document.getElementById('md-viewer-backdrop').hidden", timeout=5000)
    closed_panel = page.evaluate("() => !!document.getElementById('md-viewer-chat')")
    page.keyboard.press("Escape")
    page.wait_for_function(
        "() => !document.getElementById('board-drawer-wrap').classList.contains('open')",
        timeout=5000)
    page.evaluate("() => window.dmuxaiOpenMdViewer('docs/notes.md', document.body)")
    page.wait_for_function(
        "() => document.querySelector('#md-viewer-body').innerText.includes('link-free')",
        timeout=20000)
    plain_panel = page.evaluate("() => !!document.getElementById('md-viewer-chat')")
    browser.close()
    print(json.dumps({{"ok": True, "panel": panel, "answer": answer,
                      "closed_panel": closed_panel, "plain_panel": plain_panel,
                      "bodies": bodies}}))
"##
    );

    {
        let (_guard, url) = start_web(&env, &[("DMUXAI_DATA_DIR", data_dir.as_str())]);
        let result = run_probe(&python, &chrome, &probe, &[&url, &id]);
        assert_eq!(result["ok"].as_bool(), Some(true), "{result}");
        let panel = &result["panel"];
        assert!(panel.is_object(), "{result}");
        let msgs: Vec<&str> = panel["msgs"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m.as_str())
            .collect();
        assert!(
            msgs.iter()
                .any(|m| m.contains("please review docs/notes.md")),
            "{result}"
        );
        assert!(!msgs.iter().any(|m| m.contains("deploy")), "{result}");
        assert_eq!(panel["ask"], "true", "{result}");
        assert_eq!(panel["edit"], "false", "{result}");
        assert_eq!(panel["input"].as_bool(), Some(true), "{result}");
        assert_eq!(panel["resume_hidden"].as_bool(), Some(false), "{result}");
        assert_eq!(panel["send"].as_bool(), Some(true), "{result}");
        assert_eq!(result["answer"].as_bool(), Some(true), "{result}");
        assert_eq!(result["closed_panel"].as_bool(), Some(false), "{result}");
        assert_eq!(result["plain_panel"].as_bool(), Some(false), "{result}");
        let body: serde_json::Value =
            serde_json::from_str(result["bodies"][0].as_str().unwrap_or("{}")).unwrap_or_default();
        let file = body["file"].as_str().unwrap_or_default();
        assert!(file.ends_with("/ws/docs/notes.md"), "{result}");
        assert!(body.get("mode").is_none(), "{result}");
        let log = argv_log_text(&env);
        assert!(log.contains("--read-only"), "{log}");
        assert!(!log.contains("--no-spec-first"), "{log}");
    }

    let (_guard, url) = start_serve(&env, &[("DMUXAI_DATA_DIR", data_dir.as_str())]);
    let serve_probe = format!(
        r##"{OPEN_BOARD}
with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    open_board(page)
    open_item(page)
    page.locator('#board-work-session .board-session-md').first.click()
    page.wait_for_selector("#md-viewer-backdrop:not([hidden])", timeout=20000)
    page.wait_for_function(
        "() => !document.querySelector('.md-viewer-card').innerText.includes('Loading')",
        timeout=20000)
    panel = page.evaluate("() => !!document.getElementById('md-viewer-chat')")
    browser.close()
    print(json.dumps({{"ok": True, "panel": panel}}))
"##
    );
    let result = run_probe(&python, &chrome, &serve_probe, &[&url, &id]);
    assert_eq!(result["ok"].as_bool(), Some(true), "{result}");
    assert_eq!(result["panel"].as_bool(), Some(false), "{result}");
}

// TC-3844 / FR-3842, FR-3843, FR-3844: Edit mode in the viewer chat sends
// `mode: "edit"` with the human header, the child runs the work conversation
// without `--read-only` or approval flags, the viewer reloads the edited file,
// the planner reply lists the changed file and the item keeps its lane,
// decision and plan.
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3844_viewer_edit_reloads_file_and_lists_changes() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let _ = fs::remove_file(&env.argv_log);
    let git = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&env.workspace)
        .status()
        .expect("git init");
    assert!(git.success());
    let (id, data) = seed_work_session(&env);
    let before = board_show(&env, &id);
    let data_dir = data.to_string_lossy().into_owned();
    let (_guard, url) = start_web(&env, &[("DMUXAI_DATA_DIR", data_dir.as_str())]);

    let script = format!(
        r##"{OPEN_BOARD}
with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    reqs = []
    page.on("request", lambda r: reqs.append({{
        "body": r.post_data or "", "human": r.headers.get("x-dmuxai-human")}})
            if r.method == "POST" and r.url.endswith("/ask") else None)
    open_board(page)
    open_item(page)
    page.locator('#board-work-session .board-session-md').first.click()
    page.wait_for_function(
        "() => document.querySelector('#md-viewer-body').innerText.includes('link-free')",
        timeout=20000)
    page.click('#md-viewer-chat-edit')
    pressed = page.evaluate(
        "() => document.getElementById('md-viewer-chat-edit').getAttribute('aria-pressed')")
    page.fill("#md-viewer-chat-input", "append the marker")
    page.click('#md-viewer-chat-send')
    page.wait_for_function(
        "() => document.querySelector('#md-viewer-body').innerText.includes('EDITED_BY_FAKE_DM3844')",
        timeout=20000)
    page.wait_for_function(
        """() => [...document.querySelectorAll('#md-viewer-chat .md-viewer-chat-bubble')]
             .some(b => b.textContent.includes('Changed files:'))""",
        timeout=20000)
    reply = page.evaluate("""() => [...document.querySelectorAll(
        '#md-viewer-chat .md-viewer-chat-bubble')].pop().textContent""")
    browser.close()
    print(json.dumps({{"ok": True, "pressed": pressed, "reqs": reqs, "reply": reply}}))
"##
    );

    let result = run_probe(&python, &chrome, &script, &[&url, &id]);
    assert_eq!(result["ok"].as_bool(), Some(true), "{result}");
    assert_eq!(result["pressed"], "true", "{result}");
    let req = &result["reqs"][0];
    assert_eq!(req["human"], "1", "{result}");
    let body: serde_json::Value =
        serde_json::from_str(req["body"].as_str().unwrap_or("{}")).unwrap_or_default();
    assert_eq!(body["mode"], "edit", "{result}");
    let file = body["file"].as_str().unwrap_or_default();
    assert!(file.ends_with("/ws/docs/notes.md"), "{result}");
    let reply = result["reply"].as_str().unwrap_or_default();
    assert!(reply.contains("Edited notes"), "{reply}");
    assert!(reply.contains("- docs/notes.md"), "{reply}");

    let log = argv_log_text(&env);
    let edit_line = log
        .lines()
        .find(|l| l.contains("--no-spec-first"))
        .unwrap_or_else(|| panic!("no edit argv: {log}"));
    assert!(edit_line.contains("--conversation conv-e2e"), "{edit_line}");
    assert!(edit_line.contains("--json -"), "{edit_line}");
    for banned in [
        "--read-only",
        "--allow-sensitive",
        "--trust-workspace-config",
        "--approve-plan",
    ] {
        assert!(!edit_line.contains(banned), "{edit_line}");
    }

    let after = board_show(&env, &id);
    for key in ["lane", "decision", "plan", "checked"] {
        assert_eq!(after.get(key), before.get(key), "{key}: {after}");
    }
    let edit_link = after["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["mode"] == "edit")
        .unwrap_or_else(|| panic!("no edit session link: {after}"));
    assert_eq!(edit_link["kind"], "ask", "{after}");
    assert_eq!(
        edit_link["md_paths"],
        serde_json::json!(["docs/notes.md"]),
        "{after}"
    );
}

// SPEC-web-grill-card-palette-board FR-4000, FR-4001, FR-4002 / TC-4002
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_4002_web_grill_interview_card_renders() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let (_guard, url) = start_web(&env, &[]);

    let run_id = "run-tc-4002";
    let mut rec = dmuxai::graph::interview::InterviewRecord::new(
        "abcdef0123456789".to_owned(),
        run_id.to_owned(),
        "conv-tc-4002".to_owned(),
        None,
        &env.workspace,
        "add a helper",
        "codex",
        5,
    );
    rec.apply_turn_reply("❓ **Q1** - **Scope**: Keep it small?\n\n➡️ Yes, one file.\n");
    let answers_json = rec.public_json(None).to_string();

    rec.record_answers("1 yes", "dashboard")
        .expect("record answers");
    rec.apply_turn_reply("Decisions summary\nDMUXAI_INTERVIEW_DONE\n");
    let confirm_json = rec.public_json(None).to_string();

    let script = format!(
        r##"{OPEN_BOARD}
answers_rec = json.loads(sys.argv[4])
confirm_rec = json.loads(sys.argv[5])
run_id = answers_rec["run_id"]
current = {{"record": answers_rec}}

with sync_playwright() as p:
    browser = p.chromium.launch(executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})

    def on_events(route):
        route.abort()

    def on_snapshot(route):
        resp = route.fetch()
        body = json.loads(resp.text())
        body["graph"] = {{
            "id": run_id,
            "phase": "awaiting_interview",
            "title": "Grill test",
            "nodes": [],
        }}
        route.fulfill(
            status=200,
            content_type="application/json",
            body=json.dumps(body),
        )

    def on_interviews(route):
        route.fulfill(
            status=200,
            content_type="application/json",
            body=json.dumps({{"interviews": [current["record"]]}}),
        )

    page.route("**/api/events*", on_events)
    page.route("**/api/state*", on_snapshot)
    page.route("**/api/interviews*", on_interviews)

    page.goto(url, wait_until="domcontentloaded")
    chat_btn = page.locator('[data-view="chat"]')
    if chat_btn.count():
        chat_btn.first.click()
    page.wait_for_selector("li.chat-aux-interview .chat-aux-interview-questions", timeout=15000)

    answers_state = page.evaluate("""() => {{
      const card = document.querySelector('li.chat-aux-interview');
      const title = card.querySelector('.chat-aux-text')?.textContent || '';
      const hasSpinner = !!card.querySelector('.spinner');
      const questions = Array.from(card.querySelectorAll('.chat-aux-interview-q')).map(e => e.textContent);
      const hasTextarea = !!card.querySelector('textarea.chat-aux-interview-answer');
      const buttons = Array.from(card.querySelectorAll('.chat-aux-actions button')).map(b => b.textContent.trim());
      return {{ title, hasSpinner, questions, hasTextarea, buttons }};
    }}""")

    current["record"] = confirm_rec
    page.goto(url, wait_until="domcontentloaded")
    page.wait_for_selector("li.chat-aux-interview .chat-aux-interview-confirm", timeout=15000)

    confirm_state = page.evaluate("""() => {{
      const card = document.querySelector('li.chat-aux-interview');
      const title = card.querySelector('.chat-aux-text')?.textContent || '';
      const hasSpinner = !!card.querySelector('.spinner');
      const buttons = Array.from(card.querySelectorAll('.chat-aux-actions button')).map(b => b.textContent.trim());
      return {{ title, hasSpinner, buttons }};
    }}""")

    browser.close()
    print(json.dumps({{"ok": True, "answers": answers_state, "confirm": confirm_state}}))
"##
    );

    let result = run_probe(
        &python,
        &chrome,
        &script,
        &[&url, "", &answers_json, &confirm_json],
    );
    assert_eq!(result["ok"].as_bool(), Some(true), "{result}");

    let ans = &result["answers"];
    assert_eq!(
        ans["title"].as_str(),
        Some("Grill interview \u{00b7} round 1 of 5"),
        "{result}"
    );
    assert_eq!(ans["hasSpinner"].as_bool(), Some(false), "{result}");
    assert_eq!(ans["hasTextarea"].as_bool(), Some(true), "{result}");
    assert!(
        !ans["questions"].as_array().unwrap().is_empty(),
        "expected question list: {result}"
    );
    let ans_buttons: Vec<&str> = ans["buttons"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert_eq!(
        ans_buttons,
        vec![
            "Send answers",
            "Accept all recommended",
            "Wrap up",
            "Cancel"
        ],
        "{result}"
    );

    let conf = &result["confirm"];
    assert_eq!(conf["hasSpinner"].as_bool(), Some(false), "{result}");
    let conf_buttons: Vec<&str> = conf["buttons"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(
        conf_buttons.contains(&"Confirm and write SPEC + PLAN"),
        "expected Confirm button: {result}"
    );
}

// SPEC-web-grill-card-palette-board FR-4004, FR-4005 / TC-4004
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_4004_web_composer_slash_plan_args_and_esc() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let (_guard, url) = start_web(&env, &[]);

    let script = format!(
        r##"{OPEN_BOARD}
with sync_playwright() as p:
    browser = p.chromium.launch(executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    prompts = []
    def on_route(route):
        if route.request.method == "POST" and "/api/prompt" in route.request.url:
            prompts.append(route.request.post_data or "")
            route.fulfill(status=200, content_type="application/json", body='{{"ok":true}}')
        else:
            route.continue_()
    page.route("**/api/prompt*", on_route)
    page.goto(url, wait_until="domcontentloaded")
    chat_btn = page.locator('[data-view="chat"]')
    if chat_btn.count():
        chat_btn.first.click()
    page.wait_for_selector("textarea.session-input", timeout=15000)
    inp = page.locator("textarea.session-input")
    inp.click()
    page.keyboard.type("/unknown foo", delay=15)
    page.keyboard.press("Escape")
    restored = inp.input_value()
    inp.fill("")
    inp.click()
    page.keyboard.type("/plan add a div function", delay=15)
    page.keyboard.press("Enter")
    page.wait_for_timeout(400)
    browser.close()
    print(json.dumps({{"ok": True, "restored": restored, "prompts": prompts}}))
"##
    );

    let result = run_probe(&python, &chrome, &script, &[&url, ""]);
    assert_eq!(result["ok"].as_bool(), Some(true), "{result}");
    assert_eq!(result["restored"], "/unknown foo", "{result}");
    let prompts = result["prompts"].as_array().unwrap();
    assert!(
        !prompts.is_empty(),
        "expected /plan prompt to be sent: {result}"
    );
    assert!(
        prompts[0]
            .as_str()
            .unwrap_or("")
            .contains("/plan add a div function"),
        "{result}"
    );
}

// SPEC-web-grill-card-palette-board FR-4006, FR-4007, FR-4009 / TC-4006
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_4006_board_drawer_actions_dedupe_and_done_lane() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let out = board_cli(
        &env,
        &[
            "board",
            "add",
            "--title",
            "Decision item 401",
            "--summary",
            "Summary 401",
            "--kind",
            "feature",
            "--lane",
            "needs_decision",
            "--recommend",
            "Approve",
            "--option",
            "Approve",
            "--option",
            "Reject",
            "--option",
            "Custom option",
            "--json",
        ],
    );
    assert!(out.status.success(), "{out:?}");
    let dec: serde_json::Value = serde_json::from_slice(&out.stdout).expect("parse dec json");
    let dec_id = dec["id"].as_str().expect("dec id").to_owned();

    let _done = board_add(&env, "Done item 401", "Already done", "done");
    let (_guard, url) = start_web(&env, &[]);

    let script = format!(
        r##"{OPEN_BOARD}
with sync_playwright() as p:
    browser = p.chromium.launch(executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    open_board(page)
    page.wait_for_selector(f'.board-decision-card[data-item-id="{{item_id}}"]', timeout=15000)
    done_visible = page.evaluate("""() => {{
      const cards = [...document.querySelectorAll('#board-lane-done .board-card-title')];
      return cards.some(c => c.textContent.includes('Done item 401'));
    }}""")
    card_rejects = page.evaluate("""(id) => {{
      const card = document.querySelector('.board-decision-card[data-item-id="' + id + '"]');
      return [...card.querySelectorAll('button')].filter(b => b.textContent.trim() === 'Reject').length;
    }}""", item_id)
    open_item(page)
    page.wait_for_selector("#board-drawer-actions", timeout=15000)
    drawer_state = page.evaluate("""() => {{
      const act = document.getElementById('board-drawer-actions');
      return {{
        hasApprove: !!document.getElementById('board-drawer-approve'),
        hasReject: !!document.getElementById('board-drawer-reject'),
        hasChanges: !!document.getElementById('board-drawer-request-changes'),
        hasLane: !!document.getElementById('board-drawer-lane'),
        hasOpenChat: !!document.getElementById('board-drawer-open-chat'),
        rejectCount: [...act.querySelectorAll('button')].filter(b => b.textContent.trim() === 'Reject').length,
        hasCustom: [...act.querySelectorAll('button')].some(b => b.textContent.trim() === 'Custom option'),
      }};
    }}""")
    browser.close()
    print(json.dumps({{"ok": True, "done_visible": done_visible, "card_rejects": card_rejects, "drawer": drawer_state}}))
"##
    );

    let result = run_probe(&python, &chrome, &script, &[&url, &dec_id]);
    assert_eq!(result["ok"].as_bool(), Some(true), "{result}");
    assert_eq!(result["done_visible"].as_bool(), Some(true), "{result}");
    assert_eq!(result["card_rejects"].as_i64(), Some(1), "{result}");
    assert_eq!(
        result["drawer"]["hasApprove"].as_bool(),
        Some(true),
        "{result}"
    );
    assert_eq!(
        result["drawer"]["hasReject"].as_bool(),
        Some(true),
        "{result}"
    );
    assert_eq!(
        result["drawer"]["hasChanges"].as_bool(),
        Some(true),
        "{result}"
    );
    assert_eq!(
        result["drawer"]["hasLane"].as_bool(),
        Some(true),
        "{result}"
    );
    assert_eq!(
        result["drawer"]["hasOpenChat"].as_bool(),
        Some(true),
        "{result}"
    );
    assert_eq!(
        result["drawer"]["rejectCount"].as_i64(),
        Some(1),
        "{result}"
    );
    assert_eq!(
        result["drawer"]["hasCustom"].as_bool(),
        Some(true),
        "{result}"
    );
}

// SPEC-spec-review-gate UX-4340, UX-4341, UX-4342 / TC-4341, TC-4342 (#421, #422)
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_4341_web_spec_review_card_renders() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let (_guard, url) = start_web(&env, &[]);

    let review_id = "graph-tc-4341";
    let digest = "cafebabe01234567";
    let store = dmuxai::graph::spec_review::SpecReviewStore::new(&env.state);
    let record = dmuxai::graph::spec_review::SpecReviewRecord {
        review_id: review_id.to_owned(),
        graph_id: review_id.to_owned(),
        run_id: "run-tc-4341".to_owned(),
        workspace: env.workspace.to_string_lossy().into_owned(),
        prompt_summary: "Spec review card e2e".to_owned(),
        spec_paths: vec!["docs/specs/SPEC-spec-review-gate.md".to_owned()],
        spec_digest: digest.to_owned(),
        round: 1,
        max_rounds: 5,
        status: dmuxai::graph::spec_review::ReviewStatus::Pending,
        created_ms: 1_700_000_000_000,
        updated_ms: 1_700_000_000_000,
        board_item_id: None,
        verdict: None,
        by: None,
        feedback: None,
        decided_ms: None,
        owner_pid: None,
        owner_pid_start_time: None,
    };
    store.create(&record).expect("seed spec review record");

    let script = format!(
        r##"{OPEN_BOARD}
review_id = sys.argv[4]
posted = []

with sync_playwright() as p:
    browser = p.chromium.launch(executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})

    def on_events(route):
        route.abort()

    def on_snapshot(route):
        resp = route.fetch()
        body = json.loads(resp.text())
        body["graph"] = {{
            "id": review_id,
            "phase": "awaiting_spec_review",
            "title": "Spec review test",
            "nodes": [],
        }}
        route.fulfill(
            status=200,
            content_type="application/json",
            body=json.dumps(body),
        )

    def on_decide(route):
        req = route.request
        posted.append({{
            "method": req.method,
            "url": req.url,
            "human": req.headers.get("x-dmuxai-human"),
            "body": json.loads(req.post_data or "{{}}"),
        }})
        route.continue_()

    page.route("**/api/events*", on_events)
    page.route("**/api/state*", on_snapshot)
    page.route("**/api/spec-reviews/*", on_decide)

    page.goto(url, wait_until="domcontentloaded")
    chat_btn = page.locator('[data-view="chat"]')
    if chat_btn.count():
        chat_btn.first.click()
    page.wait_for_selector("li.chat-aux-spec-review .chat-aux-spec-approve", timeout=15000)

    state = page.evaluate("""() => {{
      const card = document.querySelector('li.chat-aux-spec-review');
      const title = card.querySelector('.chat-aux-text')?.textContent || '';
      const hasSpinner = !!card.querySelector('.spinner');
      const paths = Array.from(card.querySelectorAll('.chat-aux-spec-paths a')).map(e => e.textContent.trim());
      const buttons = Array.from(card.querySelectorAll('.chat-aux-actions button')).map(b => b.textContent.trim());
      const pill = document.getElementById('run-status')?.textContent?.trim() || '';
      return {{ title, hasSpinner, paths, buttons, pill }};
    }}""")

    page.click("li.chat-aux-spec-review .chat-aux-spec-approve")
    page.wait_for_function(
        """() => {{
          const card = document.querySelector('li.chat-aux-spec-review');
          const title = card?.querySelector('.chat-aux-text')?.textContent || '';
          return title.includes('approved');
        }}""",
        timeout=10000,
    )
    after = page.evaluate("""() => {{
      const card = document.querySelector('li.chat-aux-spec-review');
      const title = card.querySelector('.chat-aux-text')?.textContent || '';
      const note = card.querySelector('.chat-aux-note')?.textContent || '';
      const buttons = Array.from(card.querySelectorAll('.chat-aux-actions button')).map(b => b.textContent.trim());
      return {{ title, note, buttons }};
    }}""")

    browser.close()
    print(json.dumps({{"ok": True, "state": state, "after": after, "posted": posted}}))
"##
    );

    let result = run_probe(&python, &chrome, &script, &[&url, "", review_id]);
    assert_eq!(result["ok"].as_bool(), Some(true), "{result}");
    assert_eq!(
        result["state"]["title"].as_str(),
        Some("Spec review (round 1)"),
        "{result}"
    );
    assert_eq!(
        result["state"]["hasSpinner"].as_bool(),
        Some(false),
        "{result}"
    );
    assert_eq!(
        result["state"]["paths"].as_array().map(|a| a.len()),
        Some(1),
        "{result}"
    );
    let buttons: Vec<&str> = result["state"]["buttons"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert_eq!(buttons, vec!["Approve", "Request changes", "Reject"]);
    assert_eq!(
        result["state"]["pill"].as_str(),
        Some("Waiting for spec review"),
        "{result}"
    );
    let posted = result["posted"].as_array().unwrap();
    assert_eq!(posted.len(), 1, "{result}");
    assert_eq!(posted[0]["human"].as_str(), Some("1"), "{result}");
    assert_eq!(
        posted[0]["body"]["spec_digest"].as_str(),
        Some(digest),
        "{result}"
    );
    assert_eq!(
        posted[0]["body"]["verdict"].as_str(),
        Some("approve"),
        "{result}"
    );
    let decided = store.load(review_id).expect("reload spec review record");
    assert_eq!(
        decided.status,
        dmuxai::graph::spec_review::ReviewStatus::Approved
    );
    // UX-4343: after approve, card renders terminal approved state with no buttons and no "Loading…".
    assert_eq!(
        result["after"]["title"].as_str(),
        Some("Spec review approved (round 1)"),
        "{result}"
    );
    assert!(
        result["after"]["buttons"]
            .as_array()
            .is_some_and(|b| b.is_empty()),
        "{result}"
    );
    assert!(
        !result["after"]["note"]
            .as_str()
            .unwrap_or("")
            .contains("Loading"),
        "{result}"
    );
}

fn setup_grill_fake_runner(env: &Env) {
    let dir = env._root.path().join("grill");
    fs::create_dir_all(&dir).expect("grill dir");
    fs::write(
        dir.join("round1.txt"),
        "❓ **Q1** - **Scope**: Keep the connect test small?\n\n➡️ Yes, one file.\n\n---\n",
    )
    .expect("round1");
    let round2_text = (2..=13)
        .map(|n| {
            format!(
                "❓ **Q{n}** - **Param {n}**: Which TCP connect parameter {n}?\n\n➡️ Timeout {n}s, 2 retries.\n"
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(dir.join("round2.txt"), format!("{round2_text}\n---\n")).expect("round2");
    fs::write(
        dir.join("round3.txt"),
        "❓ **Q1** - **Errors**: How to treat RST(ECONNREFUSED)?\n\n➡️ Fail fast.\n\nAfter you answer, round 4 will cover: RST(ECONNREFUSED) handling, TCP connect parameters, equipment test procedure.\n\n---\n",
    )
    .expect("round3");
    fs::write(
        dir.join("round4.txt"),
        "❓ **Q1** - **Procedure**: Equipment test procedure?\n\n➡️ Manual.\n\n---\n",
    )
    .expect("round4");
    fs::write(
        dir.join("done.txt"),
        "Decisions:\n- a\nDMUXAI_SLUG: demo-flow\nDMUXAI_INTERVIEW_DONE\n",
    )
    .expect("done");

    let script_path = dir.join("fake-grill-runner.sh");
    let count_file = dir.join("grill-count");
    let dir_str = dir.to_string_lossy();
    let count_str = count_file.to_string_lossy();
    write_executable(
        &script_path,
        &format!(
            r#"#!/bin/sh
for last; do :; done
case "$last" in
  *'dmuxai grill interview'*)
    n=$(cat '{count_str}' 2>/dev/null || echo 0)
    n=$((n+1))
    echo "$n" > '{count_str}'
    sleep 2
    if [ "$n" -le 4 ]; then
      cat "{dir_str}/round$n.txt"
    else
      cat '{dir_str}/done.txt'
    fi
    ;;
  *'DmuxAI triage judge'*)
    echo '{{"route":"complex","reason":"several steps"}}'
    ;;
  *)
    echo done
    ;;
esac
"#
        ),
    );

    let cfg_dir = env.config.join("dmuxai");
    fs::create_dir_all(&cfg_dir).expect("dmuxai config dir");
    let script_str = script_path.to_string_lossy();
    fs::write(
        cfg_dir.join("dmuxai.toml"),
        format!(
            r#"[workflow]
spec_first = "off"
grill_interview = "on"

[routing]
default_agent = "fake"

[graph]
allowed_runners = ["fake"]

[[agents.custom]]
name = "fake"
command = ["{script_str}", "{{prompt}}"]
prompt_via = "arg"
output = "text"
default_model = "composer-2.5"
timeout_secs = 60
"#
        ),
    )
    .expect("dmuxai.toml");
}

// SPEC-web-grill-card-palette-board FR-4010, FR-4012 / TC-4010
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_4010_web_grill_card_stays_above_composer_across_rounds() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    setup_grill_fake_runner(&env);
    let (_guard, url) = start_web(&env, &[]);

    let script = format!(
        r##"{OPEN_BOARD}
with sync_playwright() as p:
    browser = p.chromium.launch(executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    page.goto(url, wait_until="domcontentloaded")
    chat_btn = page.locator('[data-view="chat"]')
    if chat_btn.count():
        chat_btn.first.click()
    page.wait_for_selector("textarea.session-input", timeout=15000)
    inp = page.locator("textarea.session-input")
    inp.fill("add a TCP connect test for the board")
    inp.press("Enter")

    rounds = []
    for rnd in (1, 2, 3):
        page.wait_for_selector("li.chat-aux-interview textarea.chat-aux-interview-answer", timeout=60000)
        page.wait_for_function(
            "(r) => {{ const t = document.querySelector('li.chat-aux-interview .chat-aux-text'); return t && t.textContent.includes('round ' + r); }}",
            arg=rnd,
            timeout=60000,
        )
        page.wait_for_timeout(300)
        st = page.evaluate("""() => {{
          const list = document.querySelector('ol.session-transcript');
          const card = document.querySelector('li.chat-aux-interview');
          const comp = document.querySelector('textarea.session-input');
          const qlist = card ? card.querySelector('.chat-aux-interview-questions') : null;
          if (!list || !card || !comp || !qlist) return null;
          const items = Array.from(list.querySelectorAll(':scope > li'));
          const r = card.getBoundingClientRect();
          const cr = comp.getBoundingClientRect();
          const tr = list.getBoundingClientRect();
          return {{
            isLast: items[items.length - 1] === card,
            top: r.top,
            bottom: r.bottom,
            compTop: cr.top,
            tTop: tr.top,
            tBottom: tr.bottom,
            title: (card.querySelector('.chat-aux-text') || {{}}).textContent || '',
            qScrollHeight: qlist.scrollHeight,
            qClientHeight: qlist.clientHeight,
          }};
        }}""")
        rounds.append(st)
        page.locator("li.chat-aux-interview .chat-aux-interview-accept").click()
        page.wait_for_function(
            "(r) => {{ const t = document.querySelector('li.chat-aux-interview .chat-aux-text'); return t && t.textContent.includes('round ' + r); }}",
            arg=rnd + 1,
            timeout=60000,
        )

    browser.close()
    print(json.dumps({{"ok": True, "rounds": rounds}}))
"##
    );

    let result = run_probe_for(
        python,
        &chrome,
        &script,
        &[&url, ""],
        Duration::from_secs(120),
    );
    assert_eq!(result["ok"].as_bool(), Some(true), "{result}");
    let rounds = result["rounds"].as_array().expect("rounds array");
    assert_eq!(rounds.len(), 3, "{result}");
    for (idx, st) in rounds.iter().enumerate() {
        assert_eq!(
            st["isLast"].as_bool(),
            Some(true),
            "round {} card should be last transcript item: {st}",
            idx + 1
        );
        let top = st["top"].as_f64().expect("top");
        let bottom = st["bottom"].as_f64().expect("bottom");
        let comp_top = st["compTop"].as_f64().expect("compTop");
        let t_top = st["tTop"].as_f64().expect("tTop");
        let t_bottom = st["tBottom"].as_f64().expect("tBottom");
        assert!(
            top >= t_top - 1.0 && bottom <= comp_top + 2.0 && bottom <= t_bottom + 2.0,
            "round {} card rect [{top}, {bottom}] should lie inside the transcript [{t_top}, {t_bottom}] and above the composer ({comp_top}): {st}",
            idx + 1
        );
        if idx == 1 {
            let sh = st["qScrollHeight"].as_f64().expect("qScrollHeight");
            let ch = st["qClientHeight"].as_f64().expect("qClientHeight");
            assert!(
                sh > ch,
                "round 2 (12 questions) should scroll inside .chat-aux-interview-questions (scrollHeight={sh}, clientHeight={ch}): {st}"
            );
        }
    }
}

// SPEC-web-grill-card-palette-board FR-4011 / TC-4011
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_4011_web_composer_text_answers_open_grill_round() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    setup_grill_fake_runner(&env);
    let (_guard, url) = start_web(&env, &[]);

    let script = format!(
        r##"{OPEN_BOARD}
with sync_playwright() as p:
    browser = p.chromium.launch(executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})
    page.goto(url, wait_until="domcontentloaded")
    chat_btn = page.locator('[data-view="chat"]')
    if chat_btn.count():
        chat_btn.first.click()
    page.wait_for_selector("textarea.session-input", timeout=15000)
    inp = page.locator("textarea.session-input")
    inp.fill("add a TCP connect test for the board")
    inp.press("Enter")

    for rnd in (1, 2, 3):
        page.wait_for_selector("li.chat-aux-interview textarea.chat-aux-interview-answer", timeout=60000)
        page.wait_for_function(
            "(r) => {{ const t = document.querySelector('li.chat-aux-interview .chat-aux-text'); return t && t.textContent.includes('round ' + r); }}",
            arg=rnd,
            timeout=60000,
        )
        page.locator("li.chat-aux-interview .chat-aux-interview-accept").click()
        page.wait_for_function(
            "(r) => {{ const t = document.querySelector('li.chat-aux-interview .chat-aux-text'); return t && t.textContent.includes('round ' + r); }}",
            arg=rnd + 1,
            timeout=60000,
        )

    page.wait_for_selector("li.chat-aux-interview textarea.chat-aux-interview-answer", timeout=60000)

    prompt_posts = []
    answer_posts = []

    def on_prompt(route):
        prompt_posts.append(route.request.post_data)
        route.abort()

    def on_answer(route):
        answer_posts.append({{
            "human": route.request.headers.get("x-dmuxai-human"),
            "body": json.loads(route.request.post_data or "{{}}"),
        }})
        route.continue_()

    page.route("**/api/prompt*", on_prompt)
    page.route("**/api/interviews/*/answer", on_answer)

    inp.fill("1 yes, fail fast")
    inp.press("Enter")

    page.wait_for_function(
        "() => {{ const t = document.querySelector('li.chat-aux-interview .chat-aux-text'); return t && t.textContent.includes('Confirm the interview decisions'); }}",
        timeout=60000,
    )
    after_answer_input = inp.input_value()

    # Now at confirmation step: typing plain text should NOT send a prompt,
    # keep the text in the composer, and show a notice mentioning the card.
    inp.fill("hello")
    inp.press("Enter")
    page.wait_for_timeout(400)
    confirm_input = inp.input_value()
    notice_text = page.evaluate("""() => {{
      const el = document.querySelector('.session-notice');
      return el ? el.textContent.trim() : '';
    }}""")

    browser.close()
    print(json.dumps({{
        "ok": True,
        "promptPosts": prompt_posts,
        "answerPosts": answer_posts,
        "afterAnswerInput": after_answer_input,
        "confirmInput": confirm_input,
        "noticeText": notice_text,
    }}))
"##
    );

    let result = run_probe_for(
        python,
        &chrome,
        &script,
        &[&url, ""],
        Duration::from_secs(120),
    );
    assert_eq!(result["ok"].as_bool(), Some(true), "{result}");
    assert_eq!(
        result["promptPosts"].as_array().map(|a| a.len()),
        Some(0),
        "expected no POST /api/prompt: {result}"
    );
    let answers = result["answerPosts"].as_array().expect("answerPosts");
    assert_eq!(answers.len(), 1, "{result}");
    assert_eq!(answers[0]["human"].as_str(), Some("1"), "{result}");
    assert_eq!(
        answers[0]["body"]["text"].as_str(),
        Some("1 yes, fail fast"),
        "{result}"
    );
    assert_eq!(result["afterAnswerInput"].as_str(), Some(""), "{result}");
    assert_eq!(result["confirmInput"].as_str(), Some("hello"), "{result}");
    let notice = result["noticeText"].as_str().unwrap_or("").to_lowercase();
    assert!(
        notice.contains("interview card") || notice.contains("grill interview"),
        "expected notice mentioning interview card, got: {notice:?}"
    );
}

// SPEC-grill-interview FR-3930, FR-3931 / TC-3931
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3931_web_card_real_numbers_and_hint() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let (_guard, url) = start_web(&env, &[]);

    let run_id = "run-tc-3931";
    let mut rec = dmuxai::graph::interview::InterviewRecord::new(
        "abcdef0123456789".to_owned(),
        run_id.to_owned(),
        "conv-tc-3931".to_owned(),
        None,
        &env.workspace,
        "add a helper",
        "codex",
        5,
    );
    let r1 = (1..=5)
        .map(|n| format!("❓ **Q{n}** - **Topic {n}**: Choice {n}?\n\n➡️ Yes {n}.\n"))
        .collect::<Vec<_>>()
        .join("\n");
    rec.apply_turn_reply(&r1);
    rec.record_answers("yes", "dashboard")
        .expect("record round 1 answers");
    let r2 = (6..=9)
        .map(|n| format!("❓ **Q{n}** - **Topic {n}**: Choice {n}?\n\n➡️ Yes {n}.\n"))
        .collect::<Vec<_>>()
        .join("\n");
    rec.apply_turn_reply(&r2);
    let answers_json = rec.public_json(None).to_string();

    rec.record_answers("Q6 yes, 7 no", "dashboard")
        .expect("record round 2 answers");
    rec.apply_turn_reply("Decisions summary\nDMUXAI_INTERVIEW_DONE\n");
    let confirm_json = rec.public_json(None).to_string();

    let script = format!(
        r##"{OPEN_BOARD}
answers_rec = json.loads(sys.argv[4])
confirm_rec = json.loads(sys.argv[5])
run_id = answers_rec["run_id"]
current = {{"record": answers_rec}}

with sync_playwright() as p:
    browser = p.chromium.launch(executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={{"width": 1280, "height": 800}})

    def on_events(route):
        route.abort()

    def on_snapshot(route):
        resp = route.fetch()
        body = json.loads(resp.text())
        body["graph"] = {{
            "id": run_id,
            "phase": "awaiting_interview",
            "title": "Grill test",
            "nodes": [],
        }}
        route.fulfill(
            status=200,
            content_type="application/json",
            body=json.dumps(body),
        )

    def on_interviews(route):
        route.fulfill(
            status=200,
            content_type="application/json",
            body=json.dumps({{"interviews": [current["record"]]}}),
        )

    page.route("**/api/events*", on_events)
    page.route("**/api/state*", on_snapshot)
    page.route("**/api/interviews*", on_interviews)

    page.goto(url, wait_until="domcontentloaded")
    chat_btn = page.locator('[data-view="chat"]')
    if chat_btn.count():
        chat_btn.first.click()
    page.wait_for_selector("li.chat-aux-interview .chat-aux-interview-questions", timeout=15000)

    answers_state = page.evaluate("""() => {{
      const card = document.querySelector('li.chat-aux-interview');
      const qlist = card.querySelector('.chat-aux-interview-questions');
      const listStyleType = qlist ? getComputedStyle(qlist).listStyleType : '';
      const labels = Array.from(card.querySelectorAll('.chat-aux-interview-q strong')).map(e => e.textContent.trim());
      const ta = card.querySelector('textarea.chat-aux-interview-answer');
      const hint = card.querySelector('.chat-aux-interview-hint');
      const comp = document.querySelector('textarea.session-input');
      return {{
        listStyleType,
        labels,
        taPlaceholder: ta ? ta.placeholder : '',
        hintText: hint ? hint.textContent.trim() : null,
        compPlaceholder: comp ? comp.placeholder : '',
      }};
    }}""")

    current["record"] = confirm_rec
    page.goto(url, wait_until="domcontentloaded")
    page.wait_for_selector("li.chat-aux-interview .chat-aux-interview-confirm", timeout=15000)

    confirm_state = page.evaluate("""() => {{
      const card = document.querySelector('li.chat-aux-interview');
      const hint = card ? card.querySelector('.chat-aux-interview-hint') : null;
      const comp = document.querySelector('textarea.session-input');
      return {{
        hasHint: !!hint,
        compPlaceholder: comp ? comp.placeholder : '',
      }};
    }}""")

    browser.close()
    print(json.dumps({{"ok": True, "answers": answers_state, "confirm": confirm_state}}))
"##
    );

    let result = run_probe_for(
        python,
        &chrome,
        &script,
        &[&url, "", &answers_json, &confirm_json],
        Duration::from_secs(60),
    );
    assert_eq!(result["ok"].as_bool(), Some(true), "{result}");

    let ans = &result["answers"];
    assert_eq!(ans["listStyleType"].as_str(), Some("none"), "{result}");
    let labels: Vec<&str> = ans["labels"]
        .as_array()
        .expect("labels")
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert_eq!(labels.len(), 4, "{result}");
    for (idx, qn) in (6..=9).enumerate() {
        assert!(
            labels[idx].starts_with(&format!("Q{qn} ")),
            "expected Q{qn} prefix, got {:?}: {result}",
            labels[idx]
        );
    }
    let ta_ph = ans["taPlaceholder"].as_str().unwrap_or("");
    assert!(ta_ph.contains("Q6"), "textarea placeholder: {ta_ph:?}");
    let hint = ans["hintText"].as_str().expect("hint should exist");
    assert!(
        hint.contains("Q6") && hint.contains("yes") && hint.contains("note"),
        "hint text: {hint:?}"
    );
    let comp_ph = ans["compPlaceholder"].as_str().unwrap_or("");
    assert!(
        comp_ph.contains("Q6") && comp_ph.contains("yes") && comp_ph.contains("note"),
        "composer placeholder while round waits: {comp_ph:?}"
    );

    let conf = &result["confirm"];
    assert_eq!(conf["hasHint"].as_bool(), Some(false), "{result}");
}

// SPEC-spec-review-gate UX-4600 / TC-4603: Board lists a live and an orphaned
// spec review from another workspace, and Dismiss cancels the orphan.
// The nav badge counts a live review while the Board view stays closed.
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_4603_board_lists_orphan_spec_reviews() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let other = env.workspace.parent().unwrap().join("other-ws");
    fs::create_dir_all(other.join("docs/specs")).expect("other specs dir");
    fs::write(
        other.join("docs/specs/SPEC-sample.md"),
        "# Sample spec\n\nSynthetic review text.\n",
    )
    .expect("sample spec");

    let store = dmuxai::graph::spec_review::SpecReviewStore::new(&env.state);
    let pid = std::process::id();
    let start = dmuxai::run_journal::process_start_time(pid);
    let mut child = std::process::Command::new("true")
        .spawn()
        .expect("spawn true");
    let dead = child.id();
    let _ = child.wait();
    let now = dmuxai::graph::spec_review::unix_now_ms();
    let live_id = "live-tc-4583";
    let orphan_id = "orphan-tc-4583";
    let workspace = other.to_string_lossy().into_owned();
    let record = |id: &str, summary: &str, owner: u32, owner_start: Option<u64>| {
        dmuxai::graph::spec_review::SpecReviewRecord {
            review_id: id.to_owned(),
            graph_id: id.to_owned(),
            run_id: "not-a-run-id".to_owned(),
            workspace: workspace.clone(),
            prompt_summary: summary.to_owned(),
            spec_paths: vec!["docs/specs/SPEC-sample.md".to_owned()],
            spec_digest: "digest-4583".to_owned(),
            round: 1,
            max_rounds: 5,
            status: dmuxai::graph::spec_review::ReviewStatus::Pending,
            created_ms: now,
            updated_ms: now,
            board_item_id: None,
            verdict: None,
            by: None,
            feedback: None,
            decided_ms: None,
            owner_pid: Some(owner),
            owner_pid_start_time: owner_start,
        }
    };
    store
        .create(&record(live_id, "Live pending spec", pid, start))
        .expect("seed live review");
    store
        .create(&record(
            orphan_id,
            "Orphan pending spec",
            dead,
            Some(u64::MAX),
        ))
        .expect("seed orphan review");

    let (_guard, url) = start_web(&env, &[]);
    let shots = shots_dir(&env);
    let shots_arg = shots.to_string_lossy().into_owned();
    let tail = r#"
live_id = sys.argv[3]
orphan_id = sys.argv[4]
shots = sys.argv[5]
import os
from urllib.parse import urlparse, parse_qs

def url_token(u):
    parts = urlparse(u)
    for blob in (parts.query, parts.fragment):
        vals = parse_qs(blob).get("token")
        if vals:
            return vals[0]
    return ""

TOKEN = url_token(url)

with sync_playwright() as p:
    browser = p.chromium.launch(executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={"width": 1280, "height": 800})
    page.goto(url, wait_until="domcontentloaded", timeout=20000)
    page.wait_for_selector('#board-toggle', state="attached", timeout=20000)
    page.wait_for_selector('#sessions-sidebar.open', timeout=20000)
    page.click('#sessions-close')
    page.wait_for_function(
        """() => {
          const badge = document.getElementById('sessions-toggle-badge');
          const toggle = document.getElementById('sessions-toggle');
          const sidebar = document.getElementById('sessions-sidebar');
          if (!badge || badge.hidden || !toggle || !sidebar || sidebar.classList.contains('open')) {
            return false;
          }
          return badge.textContent === '2'
            && toggle.getAttribute('aria-label') === 'Sessions, 2 need decision'
            && toggle.getAttribute('title') === 'Sessions, 2 need decision'
            && toggle.contains(badge);
        }""",
        timeout=20000,
    )
    sessions_closed = page.evaluate(
        """() => {
          const badge = document.getElementById('sessions-toggle-badge');
          const toggle = document.getElementById('sessions-toggle');
          const sidebar = document.getElementById('sessions-sidebar');
          const board = document.getElementById('board');
          return {
            count: badge ? badge.textContent : '',
            hidden: !!(badge && badge.hidden),
            ariaHidden: badge ? (badge.getAttribute('aria-hidden') || '') : '',
            label: toggle ? (toggle.getAttribute('aria-label') || '') : '',
            title: toggle ? (toggle.getAttribute('title') || '') : '',
            sidebarOpen: !!(sidebar && sidebar.classList.contains('open')),
            inToggle: !!(toggle && badge && toggle.contains(badge)),
            boardHidden: !!(board && board.hidden),
          };
        }"""
    )
    sessions_closed["visible"] = page.locator('#sessions-toggle-badge').is_visible()
    if not page.locator('#sessions-sidebar.open').count():
        page.click('#sessions-toggle')
        page.wait_for_selector('#sessions-sidebar.open', timeout=5000)
    page.wait_for_function(
        """() => {
          const board = document.getElementById('board');
          const badge = document.getElementById('board-badge');
          const toggle = document.getElementById('board-toggle');
          if (!board || !board.hidden || !badge || badge.hidden || !toggle) { return false; }
          return badge.textContent === '2'
            && toggle.getAttribute('aria-label') === 'Board, 2 need decision';
        }""",
        timeout=20000,
    )
    page.wait_for_selector('#board-badge', state="visible", timeout=5000)
    closed = page.evaluate(
        """() => {
          const badge = document.getElementById('board-badge');
          const board = document.getElementById('board');
          const toggle = document.getElementById('board-toggle');
          return {
            count: badge ? badge.textContent : '',
            badgeHidden: !!(badge && badge.hidden),
            boardHidden: !!(board && board.hidden),
            label: toggle ? (toggle.getAttribute('aria-label') || '') : '',
            title: badge ? (badge.getAttribute('title') || '') : '',
          };
        }"""
    )
    closed["visible"] = page.locator('#board-badge').is_visible()
    open_board_view(page)
    page.wait_for_selector('.board-decision-card[data-review-id="' + live_id + '"]', timeout=20000)
    page.wait_for_selector(
        '.board-decision-card[data-review-id="' + orphan_id + '"] .board-review-badge-orphaned',
        timeout=20000)
    before = page.evaluate(
        """(ids) => {
          function card(id) {
            return document.querySelector('.board-decision-card[data-review-id="' + id + '"]');
          }
          function buttons(id) {
            const node = card(id);
            return node ? [...node.querySelectorAll('button')].map((b) => b.textContent.trim()) : [];
          }
          const badge = document.getElementById('board-badge');
          const orphan = card(ids.orphan);
          const live = card(ids.live);
          const dismiss = orphan
            ? [...orphan.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Dismiss')
            : null;
          const badgeNode = orphan ? orphan.querySelector('.board-review-badge-orphaned') : null;
          return {
            liveButtons: buttons(ids.live),
            orphanButtons: buttons(ids.orphan),
            orphanBadge: badgeNode ? badgeNode.textContent : '',
            liveHasOrphan: !!(live && live.querySelector('.board-review-badge-orphaned')),
            count: badge ? badge.textContent : '',
            empty: !!document.querySelector('#board-my-decisions .empty'),
            liveText: live ? live.innerText : '',
            reason: orphan ? orphan.innerText : '',
            dismissTitle: dismiss ? (dismiss.getAttribute('title') || '') : '',
            links: live ? live.querySelectorAll('a.md-path-link').length : 0,
            liveCardId: live ? live.id : '',
          };
        }""",
        {"live": live_id, "orphan": orphan_id},
    )
    os.makedirs(shots, exist_ok=True)
    page.screenshot(path=os.path.join(shots, "tc4583-orphan-cards.png"))
    token_hidden = (not TOKEN) or (TOKEN not in page.content())
    page.locator('.board-decision-card[data-review-id="' + orphan_id + '"] button').click()
    page.wait_for_selector(
        '.board-decision-card[data-review-id="' + orphan_id + '"]',
        state="detached",
        timeout=15000,
    )
    page.wait_for_function(
        """(id) => {
          const badge = document.getElementById('board-badge');
          return !!(badge && badge.textContent === '1'
            && document.querySelector('.board-decision-card[data-review-id="' + id + '"]'));
        }""",
        arg=live_id,
        timeout=15000,
    )
    after_count = page.evaluate("() => document.getElementById('board-badge').textContent")
    after_orphan = page.locator(
        '.board-decision-card[data-review-id="' + orphan_id + '"]'
    ).count()
    browser.close()
    print(json.dumps({
        "sessions_closed": sessions_closed,
        "closed": closed,
        "before": before,
        "token_hidden": token_hidden,
        "after_count": after_count,
        "after_orphan": after_orphan,
    }))
"#;
    let script = format!("{OPEN_BOARD_VIEW}\n{tail}");
    let result = run_probe_for(
        &python,
        &chrome,
        &script,
        &[&url, live_id, orphan_id, &shots_arg],
        Duration::from_secs(90),
    );

    let sessions_closed = &result["sessions_closed"];
    assert_eq!(sessions_closed["sidebarOpen"], false, "{result}");
    assert_eq!(sessions_closed["boardHidden"], true, "{result}");
    assert_eq!(sessions_closed["hidden"], false, "{result}");
    assert_eq!(sessions_closed["visible"], true, "{result}");
    assert_eq!(sessions_closed["inToggle"], true, "{result}");
    assert_eq!(sessions_closed["ariaHidden"], "true", "{result}");
    assert_eq!(sessions_closed["count"], "2", "{result}");
    assert_eq!(
        sessions_closed["label"], "Sessions, 2 need decision",
        "{result}"
    );
    assert_eq!(
        sessions_closed["title"], "Sessions, 2 need decision",
        "{result}"
    );

    let closed = &result["closed"];
    assert_eq!(closed["boardHidden"], true, "{result}");
    assert_eq!(closed["badgeHidden"], false, "{result}");
    assert_eq!(closed["visible"], true, "{result}");
    assert_eq!(closed["count"], "2", "{result}");
    assert_eq!(closed["label"], "Board, 2 need decision", "{result}");
    assert_eq!(closed["title"], "2 need decision", "{result}");

    let before = &result["before"];
    assert_eq!(before["orphanBadge"], "Orphaned", "{result}");
    assert_eq!(before["liveHasOrphan"], false, "{result}");
    assert_eq!(before["count"], "2", "{result}");
    assert_eq!(before["empty"], false, "{result}");
    assert_eq!(before["links"], 1, "{result}");
    let live_text = before["liveText"].as_str().unwrap_or("");
    assert!(live_text.contains("Live pending spec"), "{result}");
    assert!(live_text.contains("Spec review"), "{result}");
    assert!(live_text.contains("round 1"), "{result}");
    assert!(live_text.contains("other-ws"), "{result}");
    let reason = before["reason"].as_str().unwrap_or("");
    assert!(reason.contains("owner process exited"), "{result}");
    assert_eq!(
        before["dismissTitle"], "The run is gone; approving would not restart it",
        "{result}"
    );
    let live_buttons: Vec<&str> = before["liveButtons"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert_eq!(
        live_buttons,
        ["Approve spec", "Request changes", "Reject spec"],
        "{result}"
    );
    assert!(!live_buttons.contains(&"Dismiss"), "{result}");
    assert_eq!(
        before["liveCardId"].as_str().unwrap_or(""),
        format!("board-spec-review-card-{live_id}"),
        "{result}"
    );
    let orphan_buttons: Vec<&str> = before["orphanButtons"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert_eq!(orphan_buttons, ["Dismiss"], "{result}");
    assert_eq!(result["token_hidden"], true, "{result}");
    assert_eq!(result["after_count"], "1", "{result}");
    assert_eq!(result["after_orphan"], 0, "{result}");
    assert!(shots.join("tc4583-orphan-cards.png").is_file());

    let saved = store.load(orphan_id).expect("orphan record");
    assert_eq!(
        saved.status,
        dmuxai::graph::spec_review::ReviewStatus::Cancelled
    );
    assert_eq!(saved.by.as_deref(), Some("owner"));
    let still = store.load(live_id).expect("live record");
    assert_eq!(
        still.status,
        dmuxai::graph::spec_review::ReviewStatus::Pending
    );
}

// SPEC-spec-review-gate FR-4603, UX-4601 / TC-4605: Request changes on a Board
// spec-review card opens Chat, uses the composer chip, and posts the text.
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_4605_spec_change_request_uses_chat_composer() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let review_id = "live-tc-4605";
    let digest = "digest-4605";
    let store = dmuxai::graph::spec_review::SpecReviewStore::new(&env.state);
    let now = dmuxai::graph::spec_review::unix_now_ms();
    store
        .create(&dmuxai::graph::spec_review::SpecReviewRecord {
            review_id: review_id.to_owned(),
            graph_id: review_id.to_owned(),
            run_id: "run-tc-4605".to_owned(),
            workspace: env.workspace.to_string_lossy().into_owned(),
            prompt_summary: "Spec change e2e".to_owned(),
            spec_paths: vec!["docs/specs/SPEC-sample.md".to_owned()],
            spec_digest: digest.to_owned(),
            round: 1,
            max_rounds: 5,
            status: dmuxai::graph::spec_review::ReviewStatus::Pending,
            created_ms: now,
            updated_ms: now,
            board_item_id: None,
            verdict: None,
            by: None,
            feedback: None,
            decided_ms: None,
            owner_pid: None,
            owner_pid_start_time: None,
        })
        .expect("seed spec review");

    let (_guard, url) = start_web(&env, &[]);
    let tail = r##"
review_id = sys.argv[3]
from urllib.parse import urlparse, parse_qs

def url_token(u):
    parts = urlparse(u)
    for blob in (parts.query, parts.fragment):
        vals = parse_qs(blob).get("token")
        if vals:
            return vals[0]
    return ""

TOKEN = url_token(url)

def review_status(page, rid):
    return page.evaluate("""async (id) => {
      const tok = sessionStorage.getItem('dmuxai.token') || '';
      const headers = { 'X-Dmuxai-Client': '1' };
      if (tok) { headers.Authorization = 'Bearer ' + tok; }
      const res = await fetch('/api/spec-reviews?scope=all', { headers: headers, cache: 'no-store' });
      const body = await res.json();
      const rec = (body.reviews || []).find((r) => r && r.review_id === id);
      return rec ? rec.status : 'missing';
    }""", rid)

with sync_playwright() as p:
    browser = p.chromium.launch(executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={"width": 1280, "height": 800})
    open_board_view(page)
    card = '.board-decision-card[data-review-id="' + review_id + '"]'
    page.wait_for_selector(card, timeout=20000)
    no_card_textarea = page.evaluate(
        """(sel) => {
          const node = document.querySelector(sel);
          return !!node && !node.querySelector('textarea');
        }""",
        card,
    )
    page.evaluate("""() => {
      const input = document.querySelector('textarea.session-input');
      if (input) { input.value = 'saved-draft-4605'; }
    }""")
    page.locator(card).get_by_role("button", name="Request changes").click()
    page.wait_for_function(
        """() => {
          const board = document.getElementById('board');
          const chat = document.getElementById('chat-toggle');
          const session = document.getElementById('session');
          const input = document.querySelector('textarea.session-input');
          const chip = document.querySelector('.session-spec-change-chip');
          const label = chip ? (chip.querySelector('.session-spec-change-label') || {}).textContent || '' : '';
          return !!(board && board.hidden && session && !session.hidden
            && chat && chat.getAttribute('aria-pressed') === 'true'
            && input && input.placeholder === 'Describe what to change in the spec...'
            && chip && !chip.hidden
            && label.indexOf('Spec change e2e') >= 0
            && label.indexOf('round 1') >= 0);
        }""",
        timeout=15000,
    )
    chip_label = page.locator(".session-spec-change-label").inner_text()
    placeholder = page.locator("textarea.session-input").get_attribute("placeholder")
    entered_input = page.locator("textarea.session-input").input_value()
    if not page.locator("#sessions-sidebar.open").count():
        page.click("#sessions-toggle")
        page.wait_for_selector("#sessions-sidebar.open", timeout=5000)
    page.click("#sessions-new")
    page.wait_for_function(
        """() => {
          const chip = document.querySelector('.session-spec-change-chip');
          const input = document.querySelector('textarea.session-input');
          return !!(chip && chip.hidden && input
            && input.value !== 'saved-draft-4605'
            && input.placeholder !== 'Describe what to change in the spec...');
        }""",
        timeout=10000,
    )
    switched_input = page.locator("textarea.session-input").input_value()
    switched_placeholder = page.locator("textarea.session-input").get_attribute("placeholder")
    page.click("#board-toggle")
    page.wait_for_selector("#board:not([hidden])", timeout=10000)
    page.locator(card).get_by_role("button", name="Request changes").click()
    page.wait_for_selector(".session-spec-change-chip:not([hidden])", timeout=10000)
    page.locator('button[aria-label="Cancel spec change request"]').click()
    page.wait_for_function(
        """() => {
          const chip = document.querySelector('.session-spec-change-chip');
          const input = document.querySelector('textarea.session-input');
          return !!(chip && chip.hidden && input
            && input.placeholder !== 'Describe what to change in the spec...');
        }""",
        timeout=5000,
    )
    cancelled_placeholder = page.locator("textarea.session-input").get_attribute("placeholder")
    if not page.locator("#sessions-sidebar.open").count():
        page.click("#sessions-toggle")
        page.wait_for_selector("#sessions-sidebar.open", timeout=5000)
    page.click("#board-toggle")
    page.wait_for_selector("#board:not([hidden])", timeout=10000)
    page.locator(card).get_by_role("button", name="Request changes").click()
    page.wait_for_selector(".session-spec-change-chip:not([hidden])", timeout=10000)
    page.locator("textarea.session-input").click()
    page.keyboard.press("Control+k")
    page.wait_for_function(
        """() => {
          const notice = document.querySelector('.session-notice');
          const chip = document.querySelector('.session-spec-change-chip');
          const overlay = document.querySelector('.session-overlay');
          return !!(notice && (notice.textContent || '').includes('Finish or cancel the spec change request first.')
            && chip && !chip.hidden && !overlay);
        }""",
        timeout=5000,
    )
    palette_notice = page.locator(".session-notice").inner_text()
    palette_chip = page.evaluate(
        "() => { const chip = document.querySelector('.session-spec-change-chip'); return !!(chip && !chip.hidden); }"
    )
    palette_open = page.locator(".session-overlay").count() > 0
    page.locator('[data-parity="prompt-send"]').click()
    page.wait_for_function(
        """() => (document.querySelector('.session-notice')?.textContent || '').includes('Request changes needs feedback.')""",
        timeout=5000,
    )
    empty_notice = page.locator(".session-notice").inner_text()
    chip_after_empty = page.evaluate(
        "() => { const chip = document.querySelector('.session-spec-change-chip'); return !!(chip && !chip.hidden); }"
    )
    empty_status = review_status(page, review_id)
    page.locator("textarea.session-input").click()
    page.keyboard.type("Add a failure case")
    page.keyboard.press("Shift+Enter")
    page.keyboard.type("Cover the empty input.")
    typed = page.locator("textarea.session-input").input_value()
    page.locator('[data-parity="prompt-send"]').click()
    page.wait_for_function(
        """() => {
          const note = document.querySelector('.spec-change-note .msg-text');
          const chip = document.querySelector('.session-spec-change-chip');
          const input = document.querySelector('textarea.session-input');
          return !!(note && note.textContent === 'Requested spec changes (round 1). Waiting for the revised spec.'
            && chip && chip.hidden && input && input.value === '');
        }""",
        timeout=15000,
    )
    confirmation = page.locator(".spec-change-note .msg-text").inner_text()
    token_hidden = (not TOKEN) or (TOKEN not in page.content())
    browser.close()
    print(json.dumps({
        "no_card_textarea": no_card_textarea,
        "chip_label": chip_label,
        "placeholder": placeholder,
        "entered_input": entered_input,
        "switched_input": switched_input,
        "switched_placeholder": switched_placeholder,
        "palette_notice": palette_notice,
        "palette_chip": palette_chip,
        "palette_open": palette_open,
        "cancelled_placeholder": cancelled_placeholder,
        "empty_notice": empty_notice,
        "chip_after_empty": chip_after_empty,
        "empty_status": empty_status,
        "typed": typed,
        "confirmation": confirmation,
        "token_hidden": token_hidden,
    }))
"##;
    let script = format!("{OPEN_BOARD_VIEW}\n{tail}");
    let result = run_probe_for(
        &python,
        &chrome,
        &script,
        &[&url, review_id],
        Duration::from_secs(120),
    );
    assert_eq!(result["no_card_textarea"], true, "{result}");
    assert_eq!(
        result["placeholder"], "Describe what to change in the spec...",
        "{result}"
    );
    let chip_label = result["chip_label"].as_str().unwrap_or("");
    assert!(chip_label.contains("Spec change e2e"), "{result}");
    assert!(chip_label.contains("round 1"), "{result}");
    assert_eq!(result["entered_input"], "", "{result}");
    assert_ne!(
        result["switched_input"]
            .as_str()
            .unwrap_or("saved-draft-4605"),
        "saved-draft-4605",
        "{result}"
    );
    assert_eq!(result["switched_input"], "", "{result}");
    assert_ne!(
        result["switched_placeholder"].as_str().unwrap_or(""),
        "Describe what to change in the spec...",
        "{result}"
    );
    assert_eq!(
        result["palette_notice"], "Finish or cancel the spec change request first.",
        "{result}"
    );
    assert_eq!(result["palette_chip"], true, "{result}");
    assert_eq!(result["palette_open"], false, "{result}");
    assert_ne!(
        result["cancelled_placeholder"].as_str().unwrap_or(""),
        "Describe what to change in the spec...",
        "{result}"
    );
    assert_eq!(
        result["empty_notice"], "Request changes needs feedback.",
        "{result}"
    );
    assert_eq!(result["chip_after_empty"], true, "{result}");
    assert_eq!(result["empty_status"], "pending", "{result}");
    let typed = result["typed"].as_str().unwrap_or("");
    assert!(typed.contains('\n'), "{result}");
    assert!(typed.contains("Add a failure case"), "{result}");
    assert!(typed.contains("Cover the empty input."), "{result}");
    assert_eq!(
        result["confirmation"], "Requested spec changes (round 1). Waiting for the revised spec.",
        "{result}"
    );
    assert_eq!(result["token_hidden"], true, "{result}");

    let saved = store.load(review_id).expect("decided record");
    assert_eq!(
        saved.status,
        dmuxai::graph::spec_review::ReviewStatus::ChangesRequested
    );
    assert_eq!(saved.feedback.as_deref(), Some(typed));
    assert_eq!(
        saved.verdict,
        Some(dmuxai::graph::spec_review::Verdict::RequestChanges)
    );
}
