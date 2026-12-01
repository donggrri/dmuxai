//! TC-863 (SPEC-session-sidebar FR-861..FR-863, UX-860): the left `Sessions`
//! sidebar lists conversations with last agent and relative time, marks the
//! active conversation first with `aria-current="true"`, switches conversations
//! on row click, creates a new conversation via `New`, and persists its
//! collapsed state across reloads. Needs Chrome/Chromium and python Playwright,
//! so it is `#[ignore]`d; run with
//! `cargo test --test web_session_sidebar -- --ignored`.

#![cfg(unix)]

mod common;

use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

fn find_chrome() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("DMUXAI_CHROME") {
        let path = PathBuf::from(path);
        return path.is_file().then_some(path);
    }
    let names = [
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
        "chrome.exe",
        "msedge.exe",
    ];
    let paths = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&paths) {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

// TC-863: session_sidebar_renders_in_headless_chrome (FR-861..FR-863, UX-860)
#[test]
#[ignore = "needs Chrome/Chromium; run with --ignored"]
fn tc_863_session_sidebar_renders_in_headless_chrome() {
    let Some(chrome) = find_chrome() else {
        println!("SKIP: no Chrome/Chromium found (set DMUXAI_CHROME)");
        return;
    };
    let python = "python3";
    let probe = Command::new(python)
        .args(["-c", "import playwright"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if !probe.map(|status| status.success()).unwrap_or(false) {
        println!("SKIP: python playwright not installed");
        return;
    }

    let workspace = tempfile::tempdir().expect("temp workspace");
    let home = tempfile::tempdir().expect("temp home");
    let config_home = tempfile::tempdir().expect("temp config");
    let state = tempfile::tempdir().expect("temp state");
    let data_home = tempfile::tempdir().expect("temp data");
    let config = format!(
        "{}{}",
        dmuxai::settings::WORKFLOW_SPEC_FIRST_OFF_TOML,
        r#"[graph]
enabled = false

[routing]
default_agent = "fake"

[[agents.custom]]
name = "fake"
label = "demo-agent"
command = ["sh", "-c", "echo done", "sh", "{prompt}"]
prompt_via = "arg"
"#
    );
    std::fs::write(workspace.path().join("dmuxai.toml"), config).expect("write dmuxai.toml");

    let bin = env!("CARGO_BIN_EXE_dmuxai");
    for prompt in ["First seeded session", "Second seeded session"] {
        // The workspace dmuxai.toml defines a custom agent; opt in to workspace config trust.
        let status = Command::new(bin)
            .args(["run", prompt, "--agent", "fake"])
            .current_dir(workspace.path())
            .env("HOME", home.path())
            .env("XDG_CONFIG_HOME", config_home.path())
            .env("XDG_STATE_HOME", state.path())
            .env("XDG_DATA_HOME", data_home.path())
            .env("DMUXAI_STATE_DIR", state.path())
            .env("DMUXAI_DATA_DIR", data_home.path())
            .env("DMUXAI_TRUST_WORKSPACE_CONFIG", "1")
            .env_remove("DMUXAI_CONFIG")
            .env_remove("DMUXAI_WORKSPACE")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("dmuxai run seed");
        assert!(status.success(), "dmuxai run failed for {prompt}");
        std::thread::sleep(Duration::from_millis(20));
    }

    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind free port");
        listener.local_addr().expect("local addr").port()
    };
    let token = "0123456789abcdef0123456789abcdef01234567";
    let screenshot_file = workspace.path().join("session_sidebar.png");

    let script = r##"
import sys, os, pty, time, json, signal, struct, fcntl, termios, threading, urllib.request
from playwright.sync_api import sync_playwright

chrome_bin = sys.argv[1]
dmuxai_bin = sys.argv[2]
workspace_dir = sys.argv[3]
home_dir = sys.argv[4]
config_home = sys.argv[5]
state_dir = sys.argv[6]
data_home = sys.argv[7]
port = int(sys.argv[8])
token = sys.argv[9]
screenshot_path = sys.argv[10]

pid, master_fd = pty.fork()
if pid == 0:
    os.chdir(workspace_dir)
    os.environ["HOME"] = home_dir
    os.environ["XDG_CONFIG_HOME"] = config_home
    os.environ["XDG_STATE_HOME"] = state_dir
    os.environ["XDG_DATA_HOME"] = data_home
    os.environ["DMUXAI_STATE_DIR"] = state_dir
    os.environ["DMUXAI_DATA_DIR"] = data_home
    os.environ["TERM"] = "xterm-256color"
    os.environ["DMUXAI_WEB_TOKEN"] = token
    os.environ.pop("DMUXAI_CONFIG", None)
    os.environ.pop("DMUXAI_WORKSPACE", None)
    os.environ.pop("DMUXAI_WEB_REQUIRE_TOKEN", None)
    os.environ.pop("DMUXAI_WEB_TOKEN_REQUIRED", None)
    winsize = struct.pack("HHHH", 40, 120, 0, 0)
    try:
        fcntl.ioctl(sys.stdout.fileno(), termios.TIOCSWINSZ, winsize)
    except Exception:
        pass
    os.execv(dmuxai_bin, [dmuxai_bin, "--web", "--port", str(port)])

winsize = struct.pack("HHHH", 40, 120, 0, 0)
try:
    fcntl.ioctl(master_fd, termios.TIOCSWINSZ, winsize)
except Exception:
    pass

pty_chunks = []
def drain_pty(fd):
    try:
        while True:
            data = os.read(fd, 4096)
            if not data:
                break
            if b"\x1b[6n" in data:
                try:
                    os.write(fd, b"\x1b[1;1R")
                except OSError:
                    pass
            if len(pty_chunks) < 50:
                pty_chunks.append(data.decode("utf-8", errors="replace"))
    except OSError:
        pass

t = threading.Thread(target=drain_pty, args=(master_fd,), daemon=True)
t.start()

base_url = f"http://127.0.0.1:{port}"
state_url = f"{base_url}/api/state"
dash_url = f"{base_url}/?token={token}"

def wait_for_server():
    deadline = time.time() + 20.0
    while time.time() < deadline:
        try:
            req = urllib.request.Request(state_url, headers={"Authorization": f"Bearer {token}"})
            with urllib.request.urlopen(req, timeout=1.0) as resp:
                body = json.loads(resp.read().decode("utf-8"))
                if body.get("session") and len(body["session"].get("conversations", [])) >= 2:
                    return
        except Exception:
            pass
        time.sleep(0.1)
    raise RuntimeError("timed out waiting for dmuxai --web server; pty=" + "".join(pty_chunks))

# SPEC-dashboard-fullwidth FR-1226: a group shows 3 rows plus "More"
# (whose title says how many are hidden), so count both.
TOTAL_ROWS = ("(document.querySelectorAll('#sessions-list .sessions-row').length + "
              "[...document.querySelectorAll('#sessions-list .sessions-more-btn')]"
              ".reduce((n, b) => n + (parseInt(b.title, 10) || 0), 0))")

def rows_snapshot(pg):
    return pg.eval_on_selector_all(
        "#sessions-list .sessions-row",
        """els => els.map(e => ({
            id: e.getAttribute('data-id'),
            ariaCurrent: e.getAttribute('aria-current'),
            title: e.querySelector('.sessions-row-title')?.textContent || '',
            agent: e.querySelector('.sessions-row-agent')?.textContent || '',
            time: e.querySelector('.sessions-row-time')?.textContent || '',
            timeTitle: e.querySelector('.sessions-row-time')?.getAttribute('title') || ''
        }))"""
    )

out = {}
try:
    wait_for_server()
    with sync_playwright() as p:
        b = p.chromium.launch(executable_path=chrome_bin, args=["--no-sandbox"])
        pg = b.new_page(viewport={"width": 1400, "height": 900}, bypass_csp=True)
        pg.goto(dash_url)
        pg.wait_for_function(
            "document.querySelectorAll('#sessions-list .sessions-row').length >= 2",
            timeout=15000,
        )

        out["initial_open"] = pg.eval_on_selector("#sessions-sidebar", "e => e.classList.contains('open')")
        out["initial_body_dock"] = pg.eval_on_selector("body", "e => e.classList.contains('left-sidebar-open')")
        out["initial_expanded"] = pg.get_attribute("#sessions-toggle", "aria-expanded")
        initial_rows = rows_snapshot(pg)
        out["initial_rows"] = initial_rows

        second_id = initial_rows[1]["id"]
        pg.locator(f'#sessions-list .sessions-row[data-id="{second_id}"]').click()
        try:
            pg.wait_for_function(
                """expectedId => {
                    // SPEC-dashboard-fullwidth FR-1226: rows are newest first,
                    // so the opened row is found by id, not position.
                    const row = document.querySelector(`#sessions-list .sessions-row[data-id="${expectedId}"]`);
                    return row && row.getAttribute('aria-current') === 'true';
                }""",
                arg=second_id,
                timeout=15000,
            )
        except Exception as err:
            notice = pg.eval_on_selector(".session-notice", "e => e.textContent")
            rows_now = rows_snapshot(pg)
            raise RuntimeError(f"switch failed: notice={notice!r} rows={rows_now!r} pty={''.join(pty_chunks)!r}") from err
        out["after_switch_rows"] = rows_snapshot(pg)

        prev_count = len(out["after_switch_rows"])
        pg.locator("#sessions-new").click()
        pg.wait_for_function(
            f"{TOTAL_ROWS} === {prev_count + 1}",
            timeout=15000,
        )
        more_btn = pg.locator("#sessions-list .sessions-more-btn[aria-expanded='false']")
        if more_btn.count() > 0:
            more_btn.first.click()
            pg.wait_for_function(
                f"document.querySelectorAll('#sessions-list .sessions-row').length === {prev_count + 1}",
                timeout=15000,
            )
        out["after_new_rows"] = rows_snapshot(pg)

        pg.screenshot(path=screenshot_path)

        pg.locator("#sessions-close").click()
        pg.wait_for_function(
            "!document.querySelector('#sessions-sidebar').classList.contains('open')",
            timeout=15000,
        )
        out["closed_before_reload"] = pg.eval_on_selector("#sessions-sidebar", "e => e.classList.contains('open')")

        pg.reload()
        pg.wait_for_function(
            f"{TOTAL_ROWS} >= {prev_count + 1}",
            timeout=15000,
        )
        out["open_after_reload"] = pg.eval_on_selector("#sessions-sidebar", "e => e.classList.contains('open')")
        out["expanded_after_reload"] = pg.get_attribute("#sessions-toggle", "aria-expanded")
        b.close()
finally:
    try:
        os.kill(pid, signal.SIGKILL)
        os.waitpid(pid, 0)
    except Exception:
        pass
    try:
        os.close(master_fd)
    except Exception:
        pass

print(json.dumps(out))
"##;

    let mut py_child = Command::new(python)
        .args(["-c", script])
        .arg(&chrome)
        .arg(bin)
        .arg(workspace.path())
        .arg(home.path())
        .arg(config_home.path())
        .arg(state.path())
        .arg(data_home.path())
        .arg(port.to_string())
        .arg(token)
        .arg(&screenshot_file)
        .env("DMUXAI_TRUST_WORKSPACE_CONFIG", "1")
        .env("XDG_CONFIG_HOME", config_home.path())
        .env("XDG_STATE_HOME", state.path())
        .env("XDG_DATA_HOME", data_home.path())
        .env("DMUXAI_STATE_DIR", state.path())
        .env("DMUXAI_DATA_DIR", data_home.path())
        .env_remove("DMUXAI_CONFIG")
        .env_remove("DMUXAI_WORKSPACE")
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("spawn playwright");
    let (tx_out, rx_out) = mpsc::channel();
    let mut py_stdout = py_child.stdout.take().expect("py stdout");
    std::thread::spawn(move || {
        use std::io::Read;
        let mut out = Vec::new();
        let _ = py_stdout.read_to_end(&mut out);
        let _ = tx_out.send(out);
    });
    let out_bytes = match rx_out.recv_timeout(Duration::from_secs(60)) {
        Ok(b) => {
            let _ = py_child.wait();
            b
        }
        Err(_) => {
            let _ = py_child.kill();
            let _ = py_child.wait();
            panic!("playwright execution timed out after 60s");
        }
    };
    let text = String::from_utf8_lossy(&out_bytes);
    let json_line = text
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with('{'))
        .unwrap_or_else(|| panic!("no JSON result from playwright:\n{text}"));
    let v: serde_json::Value = serde_json::from_str(json_line).expect("json result");

    assert_eq!(v["initial_open"], true, "{v}");
    assert_eq!(v["initial_body_dock"], true, "{v}");
    assert_eq!(v["initial_expanded"], "true", "{v}");

    let initial_rows = v["initial_rows"].as_array().expect("initial_rows array");
    assert!(initial_rows.len() >= 2, "{v}");
    assert_eq!(initial_rows[0]["ariaCurrent"], "true", "{v}");
    assert!(initial_rows[1]["ariaCurrent"].is_null(), "{v}");
    let seeded_rows: Vec<_> = initial_rows
        .iter()
        .filter(|row| row["agent"] == "demo-agent")
        .collect();
    assert_eq!(seeded_rows.len(), 2, "{v}");
    for row in initial_rows {
        // SPEC-dashboard-fullwidth FR-1226: compact relative time ("2m").
        let time_str = row["time"].as_str().unwrap_or("");
        assert!(
            time_str.len() >= 2
                && time_str[..time_str.len() - 1]
                    .chars()
                    .all(|c| c.is_ascii_digit())
                && time_str.ends_with(['s', 'm', 'h', 'd', 'w', 'y']),
            "expected compact relative time in {row}"
        );
        let time_title = row["timeTitle"].as_str().unwrap_or("");
        assert!(
            time_title.contains('T'),
            "expected ISO timestamp title in {row}"
        );
    }

    let second_id = initial_rows[1]["id"].as_str().expect("second row id");
    let after_switch = v["after_switch_rows"]
        .as_array()
        .expect("after_switch_rows array");
    // Rows stay newest first (FR-1226); the opened one is the only active row.
    let active: Vec<_> = after_switch
        .iter()
        .filter(|row| row["ariaCurrent"] == "true")
        .collect();
    assert_eq!(active.len(), 1, "{v}");
    assert_eq!(active[0]["id"], second_id, "{v}");

    let after_new = v["after_new_rows"]
        .as_array()
        .expect("after_new_rows array");
    assert_eq!(after_new.len(), after_switch.len() + 1, "{v}");
    assert_eq!(after_new[0]["ariaCurrent"], "true", "{v}");
    assert_ne!(after_new[0]["id"], second_id, "{v}");

    assert_eq!(v["closed_before_reload"], false, "{v}");
    assert_eq!(v["open_after_reload"], false, "{v}");
    assert_eq!(v["expanded_after_reload"], "false", "{v}");
    assert!(screenshot_file.exists(), "screenshot was not captured");
}

// TC-3759 (FR-3759): switching conversations in the sidebar keeps each
// conversation's own messages and run rows; switching to a conversation that is
// still streaming shows its live text growing and then the final reply.
// Run rows come from graph turns (also covered with mocked turn bands by
// `web_dashboard_fullwidth` TC-1218).
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3759_switch_conversations_keeps_history_and_live_stream() {
    let Some((chrome, python)) = common::prepare() else {
        return;
    };
    let env = common::setup_env();
    env.write_chat_agents_config_with_graph("");
    let (_guard, url) = common::start_web(&env, &[]);

    let script = r##"
import json, sys
from playwright.sync_api import sync_playwright

chrome, url = sys.argv[1], sys.argv[2]
out = {}

TRANSCRIPT = """() => {
  const t = document.querySelector('.session-transcript');
  return {
    text: t ? t.innerText : '',
    rows: t ? [...t.querySelectorAll(':scope > li.chat-aux-run')].map(li => li.getAttribute('data-run-id')) : [],
    working: !!(t && t.querySelector('.msg-working, .chat-aux-live, .spinner')),
  };
}"""

def send(page, text, expect):
    page.fill('#session textarea.session-input', text)
    page.press('#session textarea.session-input', 'Enter')
    page.wait_for_function(
        "(e) => (document.querySelector('.session-transcript')?.innerText || '').includes(e)",
        arg=expect, timeout=20000)

def open_row(page, title):
    page.locator('#sessions-list .sessions-row', has_text=title).first.click()
    page.wait_for_function(
        "(t) => document.querySelector('#sessions-list .sessions-row-active .sessions-row-title')?.textContent.includes(t)",
        arg=title, timeout=15000)

with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={"width": 1400, "height": 900})
    page.goto(url, wait_until='domcontentloaded', timeout=20000)
    page.wait_for_selector('#session textarea.session-input', timeout=20000)
    if not page.locator('#sessions-sidebar.open').count():
        page.click('#sessions-toggle')
        page.wait_for_selector('#sessions-sidebar.open', timeout=5000)

    send(page, 'alpha question', 'reply to alpha question')
    page.wait_for_function("() => !document.querySelector('.session-transcript .msg-working, .session-transcript .chat-aux-live')", timeout=20000)
    out['a_first'] = page.evaluate(TRANSCRIPT)

    page.click('#sessions-new')
    page.wait_for_function(
        "() => !(document.querySelector('.session-transcript')?.innerText || '').includes('alpha question')",
        timeout=15000)
    send(page, 'beta question', 'reply to beta question')
    page.wait_for_function("() => !document.querySelector('.session-transcript .msg-working, .session-transcript .chat-aux-live')", timeout=20000)
    out['b_first'] = page.evaluate(TRANSCRIPT)

    open_row(page, 'alpha question')
    page.wait_for_function(
        "() => (document.querySelector('.session-transcript')?.innerText || '').includes('reply to alpha question')",
        timeout=15000)
    out['a_again'] = page.evaluate(TRANSCRIPT)
    open_row(page, 'beta question')
    page.wait_for_function(
        "() => (document.querySelector('.session-transcript')?.innerText || '').includes('reply to beta question')",
        timeout=15000)
    out['b_again'] = page.evaluate(TRANSCRIPT)

    # Streaming: start a slow turn in a new conversation C, leave it, come back.
    page.click('#sessions-new')
    page.wait_for_function(
        "() => !(document.querySelector('.session-transcript')?.innerText || '').includes('beta question')",
        timeout=15000)
    page.fill('#session textarea.session-input', 'slow gamma')
    page.press('#session textarea.session-input', 'Enter')
    page.wait_for_function(
        "() => (document.querySelector('.session-transcript')?.innerText || '').includes('part1 for slow gamma')",
        timeout=20000)
    out['live_first'] = page.evaluate(TRANSCRIPT)
    open_row(page, 'alpha question')
    page.wait_for_function(
        "() => !(document.querySelector('.session-transcript')?.innerText || '').includes('slow gamma')",
        timeout=15000)
    out['during_other'] = page.evaluate(TRANSCRIPT)
    open_row(page, 'slow gamma')
    page.wait_for_function(
        "() => (document.querySelector('.session-transcript')?.innerText || '').includes('part1 for slow gamma')",
        timeout=15000)
    out['live_back'] = page.evaluate(TRANSCRIPT)
    page.wait_for_function(
        "() => (document.querySelector('.session-transcript')?.innerText || '').includes('part2-final for slow gamma')",
        timeout=20000)
    page.wait_for_function("() => !document.querySelector('.session-transcript .msg-working, .session-transcript .chat-aux-live, .session-transcript .spinner')", timeout=20000)
    out['live_done'] = page.evaluate(TRANSCRIPT)
    browser.close()
print(json.dumps(out))
"##;
    let result = common::run_probe(&python, &chrome, script, &[&url]);
    let text = |key: &str| result[key]["text"].as_str().unwrap_or("").to_owned();
    let rows = |key: &str| result[key]["rows"].clone();

    // A -> B -> A: each conversation shows only its own messages and run rows.
    for key in ["a_first", "a_again"] {
        assert!(text(key).contains("alpha question"), "{key}: {result}");
        assert!(
            text(key).contains("reply to alpha question"),
            "{key}: {result}"
        );
        assert!(!text(key).contains("beta question"), "{key}: {result}");
    }
    for key in ["b_first", "b_again"] {
        assert!(
            text(key).contains("reply to beta question"),
            "{key}: {result}"
        );
        assert!(!text(key).contains("alpha question"), "{key}: {result}");
    }
    assert_eq!(
        rows("a_first"),
        rows("a_again"),
        "A keeps its run rows: {result}"
    );
    assert_eq!(
        rows("b_first"),
        rows("b_again"),
        "B keeps its run rows: {result}"
    );
    let (a_rows, b_rows) = (rows("a_again"), rows("b_again"));
    for run in a_rows.as_array().unwrap() {
        assert!(
            !b_rows.as_array().unwrap().contains(run),
            "run rows of A must not appear in B: {result}"
        );
    }
    // Streaming conversation: live text first, other conversation untouched,
    // then the final reply after switching back.
    assert!(
        text("live_first").contains("part1 for slow gamma"),
        "{result}"
    );
    assert!(!text("live_first").contains("part2-final"), "{result}");
    assert!(!text("during_other").contains("part1"), "{result}");
    assert!(
        text("live_back").contains("part1 for slow gamma"),
        "{result}"
    );
    assert!(
        !text("live_back").contains("part2-final"),
        "the slow turn must still be running when switching back: {result}"
    );
    assert!(
        text("live_done").contains("part2-final for slow gamma"),
        "{result}"
    );
    assert_eq!(result["live_done"]["working"], false, "{result}");
    assert_eq!(
        a_rows.as_array().unwrap().len(),
        1,
        "A has its own run row: {result}"
    );
    assert_eq!(
        b_rows.as_array().unwrap().len(),
        1,
        "B has its own run row: {result}"
    );
}

// TC-4332 / FR-4332 (SPEC-chat-toolbar-move): `#sessions-new` reads
// "+ New conversation", sits under the Sessions heading above the filter at
// full width, is the only New conversation control, and starts a new
// conversation.
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_4332_sidebar_new_conversation_button() {
    let Some((chrome, python)) = common::prepare() else {
        return;
    };
    let env = common::setup_env();
    env.write_chat_agents_config("");
    let (_guard, url) = common::start_web(&env, &[]);

    let script = r##"
import json, sys
from playwright.sync_api import sync_playwright

chrome, url = sys.argv[1], sys.argv[2]
out = {'commands': []}

def on_request(r):
    if r.method == 'POST' and '/api/command' in r.url:
        out['commands'].append(r.post_data or '')

with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={"width": 1400, "height": 900})
    page.on('request', on_request)
    page.goto(url, wait_until='domcontentloaded', timeout=20000)
    page.wait_for_selector('#session textarea.session-input', timeout=20000)
    if not page.locator('#sessions-sidebar.open').count():
        page.click('#sessions-toggle')
    page.wait_for_selector('#sessions-sidebar.open', timeout=5000)
    page.wait_for_function("() => !document.getElementById('sessions-new').disabled", timeout=20000)
    page.wait_for_timeout(400)
    out['layout'] = page.evaluate("""() => {
      const b = document.getElementById('sessions-new');
      const heading = document.querySelector('#sessions-sidebar .sessions-heading');
      const filter = document.getElementById('sessions-filter');
      const list = document.getElementById('sessions-list');
      const sidebar = document.getElementById('sessions-sidebar');
      const r = b.getBoundingClientRect(), h = heading.getBoundingClientRect(), f = filter.getBoundingClientRect();
      return {
        text: b.textContent.trim(), parity: b.getAttribute('data-parity'),
        below_heading: r.top >= h.bottom - 1,
        above_filter: r.bottom <= f.top + 1,
        dom_order: !!(heading.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING)
          && !!(b.compareDocumentPosition(filter) & Node.DOCUMENT_POSITION_FOLLOWING)
          && !!(b.compareDocumentPosition(list) & Node.DOCUMENT_POSITION_FOLLOWING),
        full_width: r.width >= sidebar.clientWidth - 40,
        new_controls: document.querySelectorAll('[data-parity="new"]').length,
        bar_new: [...document.querySelectorAll('.session-bar button')].some(x => /^New$/.test(x.textContent.trim())),
      };
    }""")

    page.fill('#session textarea.session-input', 'alpha question')
    page.press('#session textarea.session-input', 'Enter')
    page.wait_for_function(
        "() => (document.querySelector('.session-transcript')?.innerText || '').includes('reply to alpha question')",
        timeout=20000)
    before = page.evaluate("() => document.querySelector('#sessions-list .sessions-row[aria-current=\"true\"]')?.getAttribute('data-id') || ''")
    page.click('#sessions-new')
    page.wait_for_function(
        "() => !(document.querySelector('.session-transcript')?.innerText || '').includes('alpha question')",
        timeout=15000)
    out['before'] = before
    out['after'] = page.evaluate("() => document.querySelector('#sessions-list .sessions-row[aria-current=\"true\"]')?.getAttribute('data-id') || ''")
    browser.close()
print(json.dumps(out))
"##;
    let v = common::run_probe(&python, &chrome, script, &[&url]);

    assert_eq!(
        v["layout"],
        serde_json::json!({
            "text": "+ New conversation", "parity": "new",
            "below_heading": true, "above_filter": true, "dom_order": true,
            "full_width": true, "new_controls": 1, "bar_new": false
        }),
        "{v}"
    );
    let commands = v["commands"].as_array().expect("commands");
    assert!(
        commands
            .iter()
            .any(|body| body.as_str().unwrap_or("").contains("new_conversation")),
        "{v}"
    );
    assert_ne!(v["before"], v["after"], "{v}");
}
