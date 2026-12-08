//! TC-4806 (SPEC-chat-turn-diff FR-4804, FR-4805): the chat document card shows
//! GitHub-style line counts and an inline coloured diff. Needs Chrome/Chromium
//! and python Playwright, so it is `#[ignore]`d; run with
//! `cargo test --test web_chat_turn_diff -- --ignored`.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

struct ChildGuard(Option<Child>);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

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

fn prepare() -> Option<(PathBuf, &'static str)> {
    let Some(chrome) = find_chrome() else {
        println!("SKIP: no Chrome/Chromium found (set DMUXAI_CHROME)");
        return None;
    };
    let python = "python3";
    let probe = Command::new(python)
        .args(["-c", "import playwright"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if !probe.map(|status| status.success()).unwrap_or(false) {
        println!("SKIP: python playwright not installed");
        return None;
    }
    Some((chrome, python))
}

fn start_serve(workspace: &Path, home: &Path) -> (ChildGuard, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_dmuxai"))
        .args(["serve", "--port", "0"])
        .current_dir(workspace)
        .env("HOME", home)
        .env_remove("DMUXAI_WORKSPACE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn dmuxai serve");
    let stdout = child.stdout.take().expect("stdout is piped");
    let guard = ChildGuard(Some(child));
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        let _ = tx.send(line);
    });
    let line = rx
        .recv_timeout(Duration::from_secs(15))
        .expect("dashboard URL line");
    let url = line
        .trim()
        .strip_prefix("dmuxai dashboard: ")
        .unwrap_or_else(|| panic!("unexpected first stdout line: {line:?}"))
        .to_owned();
    (guard, url)
}

fn run_probe(python: &str, chrome: &Path, url: &str, script: &str) -> serde_json::Value {
    let mut py_child = Command::new(python)
        .args(["-c", script])
        .arg(chrome)
        .arg(url)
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
    let out_bytes = match rx_out.recv_timeout(Duration::from_secs(90)) {
        Ok(b) => {
            let _ = py_child.wait();
            b
        }
        Err(_) => {
            let _ = py_child.kill();
            let _ = py_child.wait();
            panic!("playwright execution timed out after 90s");
        }
    };
    let text = String::from_utf8_lossy(&out_bytes);
    let json_line = text
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with('{'))
        .unwrap_or_else(|| panic!("no JSON result from playwright:\n{text}"));
    serde_json::from_str(json_line).expect("json result")
}

fn channel(rgb: &serde_json::Value, name: &str) -> i64 {
    rgb[name]
        .as_i64()
        .unwrap_or_else(|| panic!("missing {name}: {rgb}"))
}

// TC-4806: chat card line diff in headless Chrome at 1280px.
#[test]
#[ignore = "needs Chrome/Chromium; run with --ignored"]
fn tc_4806_chat_card_line_diff() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let workspace = tempfile::tempdir().expect("temp workspace");
    let home = tempfile::tempdir().expect("temp home");
    std::fs::write(workspace.path().join("README.md"), "# turn diff\n").expect("write doc");
    let (_guard, url) = start_serve(workspace.path(), home.path());

    let script = r##"
import sys, json
from urllib.parse import urlparse, parse_qs
from playwright.sync_api import sync_playwright

TURNS = {"turns": [
    {"id": "t1", "agent": "demo", "graph_id": None, "node_id": None, "started_ms": 1, "finished_ms": 2,
     "files": [
        {"path": "src/a.rs", "change": "modified", "insertions": 2, "deletions": 1},
        {"path": "pic.bin", "change": "created", "insertions": 0, "deletions": 0, "binary": True},
        {"path": "huge.txt", "change": "modified", "insertions": 1, "deletions": 1},
        {"path": "retry.txt", "change": "modified", "insertions": 1, "deletions": 0},
     ],
     "truncated": False, "output_tail": ["edited files"], "links": [], "message_id": "c1:1",
     "insertions": 4, "deletions": 2, "patch_truncated": True},
    {"id": "t2", "agent": "demo", "graph_id": None, "node_id": None, "started_ms": 3, "finished_ms": 4,
     "files": [{"path": "plain.md", "change": "modified"}],
     "truncated": False, "output_tail": ["no counts"], "links": [], "message_id": "c1:3"},
], "working_tree": []}
PATCHES = {
    "src/a.rs": {"path": "src/a.rs", "truncated": False, "binary": False, "patch":
        "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,2 +1,3 @@\n ctx\n-old line\n----x\n+new one\n+new two\n"},
    "pic.bin": {"path": "pic.bin", "truncated": False, "binary": True, "patch": ""},
    "huge.txt": {"path": "huge.txt", "truncated": True, "binary": False, "patch":
        "diff --git a/huge.txt b/huge.txt\n--- a/huge.txt\n+++ b/huge.txt\n@@ -1 +1 @@\n-old\n+kept\n"},
    "retry.txt": {"path": "retry.txt", "truncated": False, "binary": False, "patch":
        "diff --git a/retry.txt b/retry.txt\n--- a/retry.txt\n+++ b/retry.txt\n@@ -1 +1 @@\n-old\n+new\n"},
}
SNAP = {"source": "tui", "workspace": "/tmp/x", "agents": [], "session": {
    "conversation_id": "c1", "conversation_title": "t", "selected_agent": "demo", "details_expanded": False,
    "agents": [{"id": "demo", "label": "demo", "allowed": True, "busy": False, "modes": ["ask"], "mode": "ask",
                "models": [], "model": None, "effort": None, "models_loading": False}],
    "conversations": [], "transcript_omitted": 0,
    "transcript": [
        {"id": "c1:0", "role": "user", "agent": None, "content": "edit the files", "streaming": False},
        {"id": "c1:1", "role": "agent", "agent": "demo", "content": "edited files", "streaming": False},
        {"id": "c1:2", "role": "user", "agent": None, "content": "again", "streaming": False},
        {"id": "c1:3", "role": "agent", "agent": "demo", "content": "no counts", "streaming": False},
    ]}}
hits = {}
retry_hits = {"n": 0}

def rgb_of(page, selector):
    return page.evaluate("""(sel) => {
        const el = document.querySelector(sel);
        if (!el) return null;
        const m = getComputedStyle(el).color.match(/rgba?\\((\\d+),\\s*(\\d+),\\s*(\\d+)/);
        return m ? {r: +m[1], g: +m[2], b: +m[3]} : null;
    }""", selector)

out = {}
with sync_playwright() as p:
    b = p.chromium.launch(executable_path=sys.argv[1], args=["--no-sandbox"])
    pg = b.new_page(viewport={"width": 1280, "height": 800}, bypass_csp=True)
    pg.on("pageerror", lambda e: print("PAGEERROR", e, file=sys.stderr))
    def handle(route):
        url = route.request.url
        if "/api/docs/changes/patch" in url:
            path = parse_qs(urlparse(url).query).get("path", [""])[0]
            hits[path] = hits.get(path, 0) + 1
            if path == "retry.txt":
                retry_hits["n"] += 1
                if retry_hits["n"] == 1:
                    route.fulfill(status=500, content_type="application/json", body='{"error":"temporary"}')
                    return
            body = PATCHES.get(path)
            if body is None:
                route.fulfill(status=404, content_type="application/json", body='{"error":"unknown path"}')
            else:
                route.fulfill(status=200, content_type="application/json", body=json.dumps(body))
            return
        route.fulfill(status=200, content_type="application/json", body=json.dumps(TURNS))
    # '*' does not cross '/', so the patch path needs its own '**'.
    pg.route("**/api/docs/changes**", handle)
    pg.goto(sys.argv[2])
    pg.wait_for_selector("#session:not([hidden]) .session-prompt", timeout=15000)
    pg.evaluate("snap => document.dispatchEvent(new CustomEvent('dmuxai:snapshot', {detail: snap}))", SNAP)
    pg.wait_for_selector('li.msg[data-msg-id="c1:1"] .msg-doc-card-summary', timeout=15000)
    pg.wait_for_selector('li.msg[data-msg-id="c1:3"] .msg-doc-card', timeout=15000)
    out["cards"] = pg.evaluate("""() => {
        const counted = document.querySelector('li.msg[data-msg-id="c1:1"] .msg-doc-card');
        const plain = document.querySelector('li.msg[data-msg-id="c1:3"] .msg-doc-card');
        const btn = (card, path) => [...card.querySelectorAll('.msg-doc-card-file-btn')].find(b => (b.innerText || '').indexOf(path) >= 0);
        return {
            summary: counted.querySelector('.msg-doc-card-summary').innerText,
            file: btn(counted, 'src/a.rs').innerText,
            binary: btn(counted, 'pic.bin').innerText,
            plain: plain.innerText,
            plain_summary: !!plain.querySelector('.msg-doc-card-summary'),
            plain_toggles: plain.querySelectorAll('.msg-doc-card-diff-toggle').length,
            toggle_label: counted.querySelector('.msg-doc-card-diff-toggle').getAttribute('aria-label'),
            toggle_expanded: counted.querySelector('.msg-doc-card-diff-toggle').getAttribute('aria-expanded'),
        };
    }""")
    out["summary_add"] = rgb_of(pg, 'li.msg[data-msg-id="c1:1"] .msg-doc-card-summary .msg-diff-add')
    out["summary_del"] = rgb_of(pg, 'li.msg[data-msg-id="c1:1"] .msg-doc-card-summary .msg-diff-del')
    pg.click('li.msg[data-msg-id="c1:1"] .msg-doc-card-diff-toggle[aria-label="Show diff for src/a.rs"]')
    pg.wait_for_selector('li.msg[data-msg-id="c1:1"] .msg-turn-diff .msg-diff-add', timeout=5000)
    out["open"] = pg.evaluate("""() => {
        const card = document.querySelector('li.msg[data-msg-id="c1:1"]');
        const add = card.querySelector('.msg-turn-diff .msg-diff-add');
        const del = card.querySelector('.msg-turn-diff .msg-diff-del');
        const hunk = card.querySelector('.msg-turn-diff .msg-diff-hunk');
        const toggle = card.querySelector('.msg-doc-card-diff-toggle[aria-label="Show diff for src/a.rs"]');
        const spans = [...card.querySelectorAll('.msg-turn-diff span')];
        const dash = spans.find(n => n.textContent === '----x');
        const meta = spans.find(n => n.textContent.indexOf('--- ') === 0);
        const rgb = (el) => {
            if (!el) return null;
            const m = getComputedStyle(el).color.match(/rgba?\\((\\d+),\\s*(\\d+),\\s*(\\d+)/);
            return m ? {r: +m[1], g: +m[2], b: +m[3], className: el.className} : {className: el.className};
        };
        return {
            expanded: toggle.getAttribute('aria-expanded'),
            add: add.textContent,
            del: del.textContent,
            hunk: hunk ? hunk.textContent : '',
            hidden: card.querySelector('.msg-doc-card-diff').hidden,
            dash: rgb(dash),
            metaClass: meta ? meta.className : '',
        };
    }""")
    out["line_add"] = rgb_of(pg, 'li.msg[data-msg-id="c1:1"] .msg-turn-diff .msg-diff-add')
    out["line_del"] = rgb_of(pg, 'li.msg[data-msg-id="c1:1"] .msg-turn-diff .msg-diff-del')
    pg.click('li.msg[data-msg-id="c1:1"] .msg-doc-card-diff-toggle[aria-label="Show diff for src/a.rs"]')
    pg.click('li.msg[data-msg-id="c1:1"] .msg-doc-card-diff-toggle[aria-label="Show diff for src/a.rs"]')
    pg.wait_for_function("""() => {
        const card = document.querySelector('li.msg[data-msg-id="c1:1"]');
        const block = card.querySelector('.msg-doc-card-diff');
        const toggle = card.querySelector('.msg-doc-card-diff-toggle[aria-label="Show diff for src/a.rs"]');
        return block && !block.hidden && toggle.getAttribute('aria-expanded') === 'true';
    }""", timeout=5000)
    out["reopen_hidden"] = pg.evaluate("""() => {
        const card = document.querySelector('li.msg[data-msg-id="c1:1"]');
        return card.querySelector('.msg-doc-card-diff').hidden;
    }""")
    pg.click('li.msg[data-msg-id="c1:1"] .msg-doc-card-diff-toggle[aria-label="Show diff for src/a.rs"]')
    pg.wait_for_function("""() => {
        const card = document.querySelector('li.msg[data-msg-id="c1:1"]');
        const block = card.querySelector('.msg-doc-card-diff');
        return block && block.hidden;
    }""", timeout=5000)
    out["collapsed"] = pg.evaluate("""() => {
        const card = document.querySelector('li.msg[data-msg-id="c1:1"]');
        const toggle = card.querySelector('.msg-doc-card-diff-toggle[aria-label="Show diff for src/a.rs"]');
        const block = card.querySelector('.msg-doc-card-diff');
        return {expanded: toggle.getAttribute('aria-expanded'), hidden: block.hidden};
    }""")
    pg.click('li.msg[data-msg-id="c1:1"] .msg-doc-card-diff-toggle[aria-label="Show diff for huge.txt"]')
    pg.wait_for_selector('li.msg[data-msg-id="c1:1"] .msg-doc-card-diff-note', timeout=5000)
    pg.click('li.msg[data-msg-id="c1:1"] .msg-doc-card-diff-toggle[aria-label="Show diff for pic.bin"]')
    pg.wait_for_function("""() => {
        const notes = [...document.querySelectorAll('li.msg[data-msg-id="c1:1"] .msg-doc-card-diff-note')].map(n => n.textContent);
        return notes.some(t => t.indexOf('Binary file') >= 0) && notes.some(t => t.indexOf('truncated') >= 0);
    }""", timeout=5000)
    out["notes"] = pg.evaluate("""() => [...document.querySelectorAll('li.msg[data-msg-id="c1:1"] .msg-doc-card-diff-note')].map(n => n.textContent)""")
    pg.click('li.msg[data-msg-id="c1:1"] .msg-doc-card-diff-toggle[aria-label="Show diff for retry.txt"]')
    pg.wait_for_selector('li.msg[data-msg-id="c1:1"] .msg-doc-card-diff-error', timeout=5000)
    out["retry_error"] = pg.evaluate("""() => document.querySelector('li.msg[data-msg-id="c1:1"] .msg-doc-card-diff-error').textContent""")
    pg.click('li.msg[data-msg-id="c1:1"] .msg-doc-card-diff-toggle[aria-label="Show diff for retry.txt"]')
    pg.click('li.msg[data-msg-id="c1:1"] .msg-doc-card-diff-toggle[aria-label="Show diff for retry.txt"]')
    pg.wait_for_function("""() => {
        const li = [...document.querySelectorAll('li.msg[data-msg-id="c1:1"] .msg-doc-card-file')].find(el => (el.innerText || '').indexOf('retry.txt') >= 0);
        return li && li.querySelector('.msg-turn-diff .msg-diff-add') && !li.querySelector('.msg-doc-card-diff-error');
    }""", timeout=5000)
    out["retry_add"] = pg.evaluate("""() => {
        const li = [...document.querySelectorAll('li.msg[data-msg-id="c1:1"] .msg-doc-card-file')].find(el => (el.innerText || '').indexOf('retry.txt') >= 0);
        return li.querySelector('.msg-turn-diff .msg-diff-add').textContent;
    }""")
    out["retry_hits"] = retry_hits["n"]
    out["hits"] = hits
    print(json.dumps(out))
    b.close()
"##;
    let v = run_probe(python, &chrome, &url, script);
    let cards = &v["cards"];
    let summary = cards["summary"].as_str().unwrap();
    assert!(summary.contains("4 files changed"), "{v}");
    assert!(summary.contains("+4"), "{v}");
    assert!(summary.contains('\u{2212}'), "{v}");
    assert!(summary.contains('2'), "{v}");
    let file = cards["file"].as_str().unwrap();
    assert!(file.contains("src/a.rs"), "{v}");
    assert!(file.contains("+2"), "{v}");
    assert!(file.contains('\u{2212}'), "{v}");
    assert!(cards["binary"].as_str().unwrap().contains("binary"), "{v}");
    assert!(!cards["plain_summary"].as_bool().unwrap(), "{v}");
    assert_eq!(cards["plain_toggles"].as_i64(), Some(0), "{v}");
    let plain = cards["plain"].as_str().unwrap();
    assert!(plain.contains("Edited"), "{v}");
    assert!(plain.contains("plain.md"), "{v}");
    assert!(!plain.contains('+'), "{v}");
    assert!(!plain.contains('\u{2212}'), "{v}");
    assert_eq!(cards["toggle_label"], "Show diff for src/a.rs", "{v}");
    assert_eq!(cards["toggle_expanded"], "false", "{v}");

    for key in ["summary_add", "line_add"] {
        let rgb = &v[key];
        assert!(
            channel(rgb, "g") > channel(rgb, "r"),
            "{key} should be green: {v}"
        );
    }
    for key in ["summary_del", "line_del"] {
        let rgb = &v[key];
        assert!(
            channel(rgb, "r") > channel(rgb, "g"),
            "{key} should be red: {v}"
        );
    }
    assert_eq!(v["open"]["expanded"], "true", "{v}");
    assert_eq!(v["open"]["hidden"].as_bool(), Some(false), "{v}");
    assert!(v["open"]["add"].as_str().unwrap().starts_with('+'), "{v}");
    assert!(v["open"]["del"].as_str().unwrap().starts_with('-'), "{v}");
    assert!(v["open"]["hunk"].as_str().unwrap().starts_with("@@"), "{v}");
    assert_eq!(v["open"]["dash"]["className"], "msg-diff-del", "{v}");
    assert!(
        channel(&v["open"]["dash"], "r") > channel(&v["open"]["dash"], "g"),
        "----x should be red: {v}"
    );
    assert_eq!(v["open"]["metaClass"], "msg-diff-meta", "{v}");
    assert_eq!(v["reopen_hidden"].as_bool(), Some(false), "{v}");
    assert_eq!(v["collapsed"]["expanded"], "false", "{v}");
    assert_eq!(v["collapsed"]["hidden"].as_bool(), Some(true), "{v}");
    assert_eq!(v["hits"]["src/a.rs"].as_i64(), Some(1), "{v}");
    let notes = v["notes"].as_array().unwrap();
    let joined = notes
        .iter()
        .filter_map(|n| n.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        joined.contains("Diff truncated (256 KiB limit). Open in Diff for the full file."),
        "{v}"
    );
    assert!(joined.contains("Binary file, no diff shown."), "{v}");
    assert!(
        v["retry_error"].as_str().unwrap().contains("temporary"),
        "{v}"
    );
    assert_eq!(v["retry_hits"].as_i64(), Some(2), "{v}");
    assert!(v["retry_add"].as_str().unwrap().starts_with('+'), "{v}");
}
