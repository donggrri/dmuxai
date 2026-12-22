//! Dashboard Ctrl+K `/debug` entry (SPEC-palette-debug-command FR-4661 / TC-4661).
//! Needs Chrome/Chromium and python Playwright, so it is `#[ignore]`d; run
//! with `cargo test --test web_debug_command -- --ignored`.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use dmuxai::web::commands::{DashboardCommand, PromptAccepted};
use dmuxai::web::{
    DashboardHub, DashboardServices, ServerConfig, SessionAgent, SessionCommandInfo,
    SessionMessage, SessionView, SnapshotSource, start_server,
};

const BUG: &str = "Save button stays disabled";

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

fn fixture_session() -> SessionView {
    SessionView {
        conversation_id: "conv-1".to_owned(),
        conversation_title: "Debug".to_owned(),
        selected_agent: "cursor".to_owned(),
        agents: vec![SessionAgent {
            id: "cursor".to_owned(),
            label: "Cursor".to_owned(),
            mode: "agent".to_owned(),
            modes: vec!["agent".to_owned()],
            busy: false,
            allowed: true,
            ..Default::default()
        }],
        transcript: vec![SessionMessage {
            id: "conv-1:0".to_owned(),
            role: "system".to_owned(),
            agent: None,
            content: "ready".to_owned(),
            content_html: None,
            streaming: false,
            images: Vec::new(),
            prompt_id: None,
            queued: false,
            node_id: None,
        }],
        commands: vec![SessionCommandInfo {
            name: "/debug".to_owned(),
            description: "Debug a bug: reproduce, root cause, fix, and verify".to_owned(),
        }],
        ..Default::default()
    }
}

// TC-4661 / FR-4661: Ctrl+K lists `/debug`, an empty submit stays open, and
// a bug description posts `/debug <text>` to the prompt endpoint.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs Chrome/Chromium; run with --ignored"]
async fn tc_4661_palette_debug_starts_flow() {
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

    let hub = DashboardHub::new(SnapshotSource::Tui, "/workspace".to_owned());
    hub.publish(Vec::new(), None, None);
    hub.set_session(Some(fixture_session()));
    let (command_tx, mut command_rx) = tokio::sync::mpsc::channel(8);
    let config = ServerConfig::for_tests(
        "127.0.0.1".parse().unwrap(),
        0,
        "test-token-debug-command".to_owned(),
        DashboardServices {
            events_path: None,
            todos: None,
            commands: Some(command_tx),
            mcp: None,
            web_attached: true,
            memory: None,
            docs: None,
            jira: None,
            trust_env: None,
            board_base: None,
        },
    );
    let server = start_server(config, hub).await.expect("start server");
    let url = server.url.clone();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_task = seen.clone();
    tokio::spawn(async move {
        while let Some(command) = command_rx.recv().await {
            let DashboardCommand::SubmitPrompt { text, reply, .. } = command else {
                continue;
            };
            seen_task.lock().unwrap().push(text);
            let _ = reply.send(Ok(PromptAccepted {
                conversation_id: "conv-1".to_owned(),
                agent: "cursor".to_owned(),
                prompt_id: Some(1),
                message_id: None,
                queued: false,
            }));
        }
    });

    let script = r##"
import sys, json, time
from playwright.sync_api import sync_playwright

BUG = sys.argv[3]
out = {"posts": [], "error": None}
try:
    with sync_playwright() as p:
        b = p.chromium.launch(executable_path=sys.argv[1], args=["--no-sandbox"])
        pg = b.new_page(viewport={"width": 1280, "height": 800}, color_scheme="light")
        def on_request(r):
            path = r.url.split("?")[0]
            if r.method == "POST" and path.endswith("/api/prompt"):
                out["posts"].append(r.post_data or "")
        pg.on("request", on_request)
        pg.goto(sys.argv[2])
        pg.wait_for_selector("#session:not([hidden]) .session-input:not([disabled])", timeout=15000)
        out["width"] = pg.evaluate("() => window.innerWidth")
        pg.click(".session-input")
        pg.keyboard.press("Control+k")
        pg.wait_for_selector(".session-overlay .session-option", timeout=5000)
        out["entry"] = pg.evaluate("""() => {
            const li = Array.from(document.querySelectorAll('.session-option')).find(el => {
                const label = el.querySelector('.session-option-label');
                return label && label.textContent === '/debug';
            });
            if (!li) return null;
            const r = li.getBoundingClientRect();
            const cs = getComputedStyle(li);
            return {
                text: li.innerText,
                width: r.width,
                height: r.height,
                display: cs.display,
                visibility: cs.visibility
            };
        }""")
        pg.locator(".session-option", has_text="/debug").click()
        pg.wait_for_selector(".session-dialog h3", timeout=5000)
        out["title"] = pg.locator(".session-dialog h3").inner_text()
        pg.locator(".session-dialog button.btn-primary").click()
        pg.wait_for_timeout(200)
        out["open_after_empty"] = pg.locator(".session-overlay").count() > 0
        out["title_after_empty"] = pg.locator(".session-dialog h3").inner_text()
        pg.fill(".session-dialog input.session-filter", BUG)
        pg.locator(".session-dialog button.btn-primary").click()
        deadline = time.time() + 5
        while time.time() < deadline and not out["posts"]:
            pg.wait_for_timeout(50)
        out["open_after_submit"] = pg.locator(".session-overlay").count()
        b.close()
except Exception as exc:
    out["error"] = str(exc)
print(json.dumps(out))
"##;

    let output = tokio::task::spawn_blocking(move || {
        Command::new(python)
            .args(["-c", script])
            .arg(&chrome)
            .arg(&url)
            .arg(BUG)
            .stderr(Stdio::inherit())
            .output()
            .expect("run playwright")
    })
    .await
    .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let json_line = text
        .lines()
        .rev()
        .find(|line| line.trim_start().starts_with('{'))
        .unwrap_or_else(|| {
            panic!(
                "no JSON result from playwright:\n{text}\nstatus {:?}",
                output.status
            )
        });
    let v: serde_json::Value = serde_json::from_str(json_line).expect("json result");
    assert!(
        v["error"].is_null(),
        "playwright failed: {}\n{v}",
        v["error"]
    );
    assert_eq!(v["width"].as_u64(), Some(1280), "viewport: {v}");
    let entry = &v["entry"];
    assert!(
        entry["text"].as_str().unwrap_or("").contains("/debug"),
        "{v}"
    );
    assert!(
        entry["text"].as_str().unwrap_or("").contains("reproduce"),
        "palette entry text is visible: {v}"
    );
    assert!(entry["width"].as_f64().unwrap_or(0.0) > 0.0, "{v}");
    assert!(entry["height"].as_f64().unwrap_or(0.0) > 0.0, "{v}");
    assert_ne!(entry["display"].as_str(), Some("none"), "{v}");
    assert_ne!(entry["visibility"].as_str(), Some("hidden"), "{v}");
    assert!(
        v["title"]
            .as_str()
            .unwrap_or("")
            .contains("Describe the bug"),
        "{v}"
    );
    assert_eq!(
        v["open_after_empty"], true,
        "empty submit keeps the dialog: {v}"
    );
    assert_eq!(v["title_after_empty"], v["title"], "{v}");
    assert_eq!(v["open_after_submit"].as_u64(), Some(0), "{v}");
    let posts = v["posts"].as_array().expect("posts");
    assert_eq!(posts.len(), 1, "{v}");
    let body: serde_json::Value =
        serde_json::from_str(posts[0].as_str().unwrap()).expect("prompt json");
    let expected = format!("/debug {BUG}");
    assert_eq!(body["text"].as_str(), Some(expected.as_str()), "{body}");
    let recorded = seen.lock().unwrap().clone();
    assert_eq!(recorded, vec![expected]);
}
