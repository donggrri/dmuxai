//! Browser tests for the Runs view (SPEC-headless-runs-dashboard FR-2811..FR-2814).

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use filetime::{FileTime, set_file_mtime};
use serde_json::{Value, json};

struct ChildGuard(Option<Child>);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn find_chrome_binary() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("CHROME_BIN") {
        let p = PathBuf::from(path);
        if p.exists() {
            return Some(p);
        }
    }
    for candidate in [
        "/opt/google/chrome/chrome",
        "google-chrome",
        "chromium",
        "chromium-browser",
        "chrome",
    ] {
        let p = Path::new(candidate);
        if p.is_absolute() {
            if p.exists() {
                return Some(p.to_path_buf());
            }
        } else if let Ok(output) = Command::new("which").arg(candidate).output()
            && output.status.success()
        {
            let found = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if !found.is_empty() {
                return Some(PathBuf::from(found));
            }
        }
    }
    None
}

struct ServeFixture {
    _workspace: tempfile::TempDir,
    workspace: PathBuf,
    data_home: PathBuf,
    dashboard_url: String,
    _guard: ChildGuard,
}

impl ServeFixture {
    fn new() -> Self {
        let workspace = tempfile::tempdir().expect("temp workspace");
        let root = workspace.path();
        let data_home = root.join("data");
        let state_home = root.join("state");
        let cfg_home = root.join("cfg");
        let home = root.join("home");
        fs::create_dir_all(&data_home).expect("data home");
        fs::create_dir_all(&state_home).expect("state home");
        fs::create_dir_all(&cfg_home).expect("cfg home");
        fs::create_dir_all(&home).expect("home");
        let ws_path = root.to_path_buf();
        let dmuxai_dir = ws_path.join(".dmuxai");
        fs::create_dir_all(&dmuxai_dir).expect(".dmuxai");
        fs::write(dmuxai_dir.join("events.jsonl"), "").expect("events");

        let mut child = Command::new(env!("CARGO_BIN_EXE_dmuxai"))
            .args(["serve", "--port", "0"])
            .current_dir(&ws_path)
            .env_remove("DMUXAI_WORKSPACE")
            .env("XDG_DATA_HOME", &data_home)
            .env("XDG_STATE_HOME", &state_home)
            .env("XDG_CONFIG_HOME", &cfg_home)
            .env("HOME", &home)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn dmuxai serve");

        let stdout = child.stdout.take().expect("stdout piped");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            let res = reader.read_line(&mut line).map(|_| line);
            let _ = tx.send(res);
        });

        let first_line = rx
            .recv_timeout(Duration::from_secs(20))
            .expect("recv first stdout line within 20s timeout")
            .expect("read dashboard url line");

        let url = first_line
            .trim()
            .strip_prefix("dmuxai dashboard: ")
            .unwrap_or_else(|| panic!("unexpected stdout: {first_line:?}"));

        Self {
            _workspace: workspace,
            workspace: ws_path,
            data_home,
            dashboard_url: url.to_string(),
            _guard: ChildGuard(Some(child)),
        }
    }

    fn runs_dir(&self) -> PathBuf {
        let key = dmuxai::state_path::repo_key(&self.workspace).expect("repo_key");
        self.data_home
            .join("dmuxai")
            .join("repos")
            .join(key)
            .join("runs")
    }
}

fn base_manifest(run_id: &str, created_at_ms: u64, status: &str) -> Value {
    json!({
        "schema_version": 1,
        "run_id": run_id,
        "origin": "cli_headless",
        "status": status,
        "created_at_ms": created_at_ms,
        "completed_at_ms": null,
        "duration_ms": null,
        "requested_runner": "codex",
        "resolved_runner": "codex",
        "requested_model": "composer-2.5",
        "resolved_model": null,
        "dmuxai_version": "0.0.0",
        "build_commit": null,
        "pid": null,
        "dmuxai_exit_code": null,
        "child_exit_code": null,
        "child_signal": null,
        "error_kind": null,
        "error_summary": null,
        "links": {
            "conversation_id": null,
            "turn_id": null,
            "graph_id": null,
            "node_id": null,
            "attempt_index": null
        },
        "diagnostics": { "stderr_bytes": 0, "tail_sample": null },
        "end_summary": null
    })
}

fn write_manifest(run_dir: &Path, manifest: &Value) {
    fs::create_dir_all(run_dir).expect("run dir");
    let target = run_dir.join("manifest.json");
    let tmp = run_dir.join("manifest.json.tmp");
    fs::write(
        &tmp,
        serde_json::to_vec_pretty(manifest).expect("serialize manifest"),
    )
    .expect("write manifest tmp");
    fs::rename(&tmp, &target).expect("rename manifest");
}

fn write_graph_fixture(workspace: &Path, graph_id: &str) {
    let graphs = workspace.join(".dmuxai").join("graphs");
    fs::create_dir_all(&graphs).expect("graphs dir");
    let run = json!({
        "plan": {
            "schema": "dmuxai.graph/v1",
            "id": "serve-run",
            "orchestrator_model": "gpt-4o",
            "user_prompt": "serve graph",
            "limits": { "max_parallel": 2, "max_retries": 2 },
            "nodes": [{
                "id": "a", "role": "plan", "job": "root task",
                "runner": "codex", "model_id": "m", "skill": null,
                "requires_gate": false, "status": "completed", "attempt": 1
            }],
            "edges": []
        },
        "conversation_id": "conv-1",
        "phase": "active",
        "waiting_gate_node": null
    });
    fs::write(
        graphs.join(format!("{graph_id}.json")),
        serde_json::to_vec_pretty(&run).expect("graph json"),
    )
    .expect("write graph");
}

fn http_get_json(authority: &str, path: &str) -> std::io::Result<serde_json::Value> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut stream = TcpStream::connect(authority)?;
    stream.set_read_timeout(Some(Duration::from_millis(500)))?;
    let req = format!("GET {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes())?;
    let mut buf = Vec::new();
    let mut temp = [0u8; 4096];
    let mut content_length: Option<usize> = None;

    while Instant::now() < deadline {
        match stream.read(&mut temp) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&temp[..n]);
                let text = String::from_utf8_lossy(&buf);
                if content_length.is_none()
                    && let Some(pos) = text.find("\r\n\r\n")
                {
                    let header_part = &text[..pos];
                    for line in header_part.lines() {
                        if let Some(val) = line.to_ascii_lowercase().strip_prefix("content-length:")
                            && let Ok(len) = val.trim().parse::<usize>()
                        {
                            content_length = Some(len);
                            break;
                        }
                    }
                }
                if let Some(len) = content_length
                    && let Some(pos) = text.find("\r\n\r\n")
                    && buf.len() >= pos + 4 + len
                {
                    let body = &text[pos + 4..pos + 4 + len];
                    return serde_json::from_str(body)
                        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e));
                }
            }
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(e),
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let body = text.split("\r\n\r\n").nth(1).unwrap_or("").trim();
    serde_json::from_str(body).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

struct CdpClient {
    stream: TcpStream,
    msg_id: u64,
}

impl CdpClient {
    fn connect(authority: &str, path: &str) -> std::io::Result<Self> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut stream = TcpStream::connect(authority)?;
        stream.set_read_timeout(Some(Duration::from_millis(500)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {authority}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(request.as_bytes())?;
        let mut response = [0u8; 1024];
        let mut n = 0;
        while Instant::now() < deadline {
            match stream.read(&mut response) {
                Ok(bytes) => {
                    n = bytes;
                    break;
                }
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => return Err(e),
            }
        }
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "timed out waiting for WebSocket handshake",
            ));
        }
        let resp_str = String::from_utf8_lossy(&response[..n]);
        if !resp_str.contains("101") {
            return Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionRefused,
                format!("WebSocket handshake failed: {resp_str}"),
            ));
        }
        Ok(Self { stream, msg_id: 0 })
    }

    fn send(&mut self, msg: &str) -> std::io::Result<()> {
        let payload = msg.as_bytes();
        let len = payload.len();
        let mut frame = Vec::new();
        frame.push(0x81);
        if len < 126 {
            frame.push(0x80 | (len as u8));
        } else if len <= 0xffff {
            frame.push(0x80 | 126);
            frame.push(((len >> 8) & 0xff) as u8);
            frame.push((len & 0xff) as u8);
        } else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "payload too large",
            ));
        }
        frame.extend_from_slice(&[0, 0, 0, 0]);
        frame.extend_from_slice(payload);
        self.stream.write_all(&frame)?;
        self.stream.flush()
    }

    fn eval(&mut self, expr: &str) -> Result<serde_json::Value, String> {
        self.msg_id += 1;
        let id = self.msg_id;
        let msg = serde_json::json!({
            "id": id,
            "method": "Runtime.evaluate",
            "params": {
                "expression": expr,
                "returnByValue": true,
                "awaitPromise": true
            }
        })
        .to_string();
        self.send(&msg).map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        let mut temp = [0u8; 4096];
        let target_str = format!("\"id\":{id}");
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            match self.stream.read(&mut temp) {
                Ok(0) => return Err("connection closed".to_string()),
                Ok(n) => {
                    buf.extend_from_slice(&temp[..n]);
                    let text = String::from_utf8_lossy(&buf);
                    if text.contains(&target_str)
                        && let Some(start) = text.find(&format!("{{\"id\":{id}"))
                        && let Some(end) = text[start..].rfind('}')
                    {
                        let slice = &text[start..start + end + 1];
                        if let Ok(val) = serde_json::from_str::<serde_json::Value>(slice)
                            && val.get("id").and_then(|v| v.as_u64()) == Some(id)
                        {
                            return Ok(val["result"]["result"]["value"].clone());
                        }
                    }
                }
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => return Err(e.to_string()),
            }
        }
        Err(format!("timed out waiting for response to message {id}"))
    }
}

struct ChromeSession {
    _user_data_dir: tempfile::TempDir,
    _chrome: ChildGuard,
    cdp: CdpClient,
}

fn open_dashboard_in_chrome(url: &str) -> Option<ChromeSession> {
    let chrome_bin = find_chrome_binary()?;
    let cdp_port = {
        let listener = TcpListener::bind("127.0.0.1:0").ok()?;
        listener.local_addr().ok()?.port()
    };
    let user_data_dir = tempfile::tempdir().ok()?;
    let chrome_child = Command::new(&chrome_bin)
        .args([
            "--headless=new",
            "--no-sandbox",
            "--disable-gpu",
            &format!("--remote-debugging-port={cdp_port}"),
            &format!("--user-data-dir={}", user_data_dir.path().display()),
            "--window-size=1280,800",
            url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;

    let mut page_ws_url = None;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(pages) = http_get_json(&format!("127.0.0.1:{cdp_port}"), "/json/list")
            && let Some(arr) = pages.as_array()
        {
            for page in arr {
                if page.get("type").and_then(|t| t.as_str()) == Some("page")
                    && let Some(ws) = page.get("webSocketDebuggerUrl").and_then(|w| w.as_str())
                {
                    page_ws_url = Some(ws.to_owned());
                    break;
                }
            }
        }
        if page_ws_url.is_some() {
            break;
        }
    }
    let page_ws_url = page_ws_url?;
    let ws_path = page_ws_url
        .split(&format!("{cdp_port}"))
        .nth(1)?
        .to_string();
    let cdp = CdpClient::connect(&format!("127.0.0.1:{cdp_port}"), &ws_path).ok()?;
    Some(ChromeSession {
        _user_data_dir: user_data_dir,
        _chrome: ChildGuard(Some(chrome_child)),
        cdp,
    })
}

fn runs_panel_open(session: &mut ChromeSession) -> bool {
    session
        .cdp
        .eval(
            "(() => { const p = document.querySelector('#runs'); return !!(p && !p.hidden && p.classList.contains('open')); })()",
        )
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn runs_default_settled(session: &mut ChromeSession) -> bool {
    session
        .cdp
        .eval(
            "(() => { const p = document.querySelector('#runs'); return !!(p && p.getAttribute('data-default-settled') === '1'); })()",
        )
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn wait_for_runs_open(session: &mut ChromeSession) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if runs_panel_open(session) {
            return;
        }
    }
    panic!("timed out waiting for Runs view to open");
}

fn chat_toggle_active(session: &mut ChromeSession) -> bool {
    session
        .cdp
        .eval(
            "(() => { const b = document.querySelector('#chat-toggle'); return !!(b && b.classList.contains('active')); })()",
        )
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn wait_for_chat_default(session: &mut ChromeSession) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if runs_default_settled(session) && !runs_panel_open(session) && chat_toggle_active(session)
        {
            return;
        }
    }
    panic!(
        "timed out waiting for chat default (initial runs snapshot settled, Runs closed, chat active)"
    );
}

/// Opens Runs when a workspace graph blocks the serve default (FR-2811).
fn open_runs_view(session: &mut ChromeSession) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if runs_panel_open(session) {
            return;
        }
        let _ = session.cdp.eval(
            "(() => { const b = document.querySelector('#runs-toggle'); if (b) { b.click(); } })()",
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("timed out opening Runs view");
}

// TC-2811 / FR-2811: under serve, Runs toggle exists and view is open by default.
#[test]
#[ignore]
fn tc_2811_runs_view_default_under_serve() {
    let chrome_bin = find_chrome_binary();
    if chrome_bin.is_none() {
        println!("skipping tc_2811: chrome binary not found");
        return;
    }

    let fixture = ServeFixture::new();
    let run_id = "aaaaaaaaaaaaaaaa";
    let run_dir = fixture.runs_dir().join(run_id);
    let manifest = base_manifest(run_id, 1_700_000_000_000, "completed");
    write_manifest(&run_dir, &manifest);

    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");

    wait_for_runs_open(&mut session);

    let toggle = session
        .cdp
        .eval("!!document.querySelector('#runs-toggle')")
        .expect("eval toggle");
    assert_eq!(toggle.as_bool(), Some(true), "runs toggle must exist");

    let visible = session
        .cdp
        .eval(
            "(() => { const p = document.querySelector('#runs'); return p && !p.hidden && p.classList.contains('open'); })()",
        )
        .expect("eval runs panel");
    assert_eq!(
        visible.as_bool(),
        Some(true),
        "Runs panel must be visible without clicking"
    );
}

// TC-2811 / FR-2811: serve workspace without headless runs keeps chat as default.
#[test]
#[ignore]
fn tc_2811_no_runs_keeps_chat_default() {
    let chrome_bin = find_chrome_binary();
    if chrome_bin.is_none() {
        println!("skipping tc_2811_no_runs_keeps_chat_default: chrome binary not found");
        return;
    }

    let fixture = ServeFixture::new();
    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");
    wait_for_chat_default(&mut session);

    let runs_open = session
        .cdp
        .eval(
            "(() => { const p = document.querySelector('#runs'); return !!(p && !p.hidden && p.classList.contains('open')); })()",
        )
        .expect("eval runs panel");
    assert_eq!(
        runs_open.as_bool(),
        Some(false),
        "Runs panel must stay closed when there are no headless runs"
    );

    assert!(
        chat_toggle_active(&mut session),
        "chat toggle must be active when no runs default applies"
    );
}

// TC-2811 / FR-2811: soft default Runs view yields when a conversation snapshot arrives.
#[test]
#[ignore]
fn tc_2811_runs_default_yields_to_conversation() {
    let chrome_bin = find_chrome_binary();
    if chrome_bin.is_none() {
        println!("skipping tc_2811_runs_default_yields_to_conversation: chrome binary not found");
        return;
    }

    let fixture = ServeFixture::new();
    let run_id = "bbbbbbbbbbbbbbbb";
    let run_dir = fixture.runs_dir().join(run_id);
    let manifest = base_manifest(run_id, 1_700_000_000_001, "completed");
    write_manifest(&run_dir, &manifest);

    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");
    wait_for_runs_open(&mut session);

    let snap = json!({
        "source": "tui",
        "workspace": fixture.workspace.display().to_string(),
        "agents": [],
        "session": {
            "conversation_id": "c1",
            "conversation_title": "t",
            "selected_agent": "demo",
            "details_expanded": false,
            "agents": [{
                "id": "demo",
                "label": "demo",
                "allowed": true,
                "busy": false,
                "modes": ["ask"],
                "mode": "ask",
                "models": [],
                "model": null,
                "effort": null,
                "models_loading": false
            }],
            "conversations": [],
            "transcript_omitted": 0,
            "transcript": [{
                "id": "c1:0",
                "role": "user",
                "agent": null,
                "content": "hello",
                "streaming": false
            }]
        }
    });
    let snap_js = serde_json::to_string(&snap).expect("snap json");
    session
        .cdp
        .eval(&format!(
            "document.dispatchEvent(new CustomEvent('dmuxai:snapshot', {{detail: {snap_js}}}))"
        ))
        .expect("dispatch conversation snapshot");

    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(val) = session.cdp.eval(
            "(() => { const p = document.querySelector('#runs'); return !(p && !p.hidden && p.classList.contains('open')); })()",
        ) && val.as_bool() == Some(true)
        {
            return;
        }
    }
    panic!("Runs view still open after conversation snapshot");
}

// TC-2811 / FR-2811: Runs view opens by default even when headless runs wrote a transcript and graph.
#[test]
#[ignore]
fn tc_2811_runs_default_with_headless_transcript() {
    let chrome_bin = find_chrome_binary();
    if chrome_bin.is_none() {
        println!("skipping tc_2811_runs_default_with_headless_transcript: chrome binary not found");
        return;
    }

    let fixture = ServeFixture::new();
    // Simulate a headless run having created a graph fixture and run manifest.
    write_graph_fixture(&fixture.workspace, "headless-graph");
    let run_id = "ffffffffffffffff";
    let run_dir = fixture.runs_dir().join(run_id);
    let mut manifest = base_manifest(run_id, 1_700_000_000_000, "active");
    manifest["links"]["graph_id"] = json!("headless-graph");
    write_manifest(&run_dir, &manifest);

    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");

    // Runs panel should open by default.
    wait_for_runs_open(&mut session);

    let visible = session
        .cdp
        .eval(
            "(() => { const p = document.querySelector('#runs'); return p && !p.hidden && p.classList.contains('open'); })()",
        )
        .expect("eval runs panel");
    assert_eq!(
        visible.as_bool(),
        Some(true),
        "Runs panel must be visible by default even when headless graph/transcript exists"
    );
}

// TC-2812 / FR-2812: list rows with status, origin, runner/model, stale flag.
#[test]
#[ignore]
fn tc_2812_runs_list_rows() {
    let chrome_bin = find_chrome_binary();
    if chrome_bin.is_none() {
        println!("skipping tc_2812: chrome binary not found");
        return;
    }

    let fixture = ServeFixture::new();
    let runs = fixture.runs_dir();
    fs::create_dir_all(&runs).expect("runs root");

    let completed = "cccccccccccccccc";
    let failed = "dddddddddddddddd";
    let active = "eeeeeeeeeeeeeeee";

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("time")
        .as_millis() as u64;

    let mut m_done = base_manifest(completed, 3_000, "completed");
    m_done["completed_at_ms"] = json!(3_100);
    m_done["duration_ms"] = json!(100);
    write_manifest(&runs.join(completed), &m_done);

    let mut m_fail = base_manifest(failed, 2_000, "failed");
    m_fail["completed_at_ms"] = json!(2_100);
    m_fail["duration_ms"] = json!(100);
    m_fail["dmuxai_exit_code"] = json!(1);
    write_manifest(&runs.join(failed), &m_fail);

    let stalled_id = "ffffffffffffffff";
    let mut m_active = base_manifest(active, now + 1_000, "active");
    m_active["pid"] = json!(999_999);
    write_manifest(&runs.join(active), &m_active);

    let mut m_stalled = base_manifest(stalled_id, 6_000, "active");
    m_stalled["pid"] = json!(std::process::id());
    write_manifest(&runs.join(stalled_id), &m_stalled);
    let stalled_progress = runs.join(stalled_id).join("progress.jsonl");
    fs::write(
        &stalled_progress,
        "{\"type\":\"progress\",\"ts_ms\":6000,\"kind\":\"started\",\"summary\":\"old\"}\n",
    )
    .expect("stalled progress");
    let old = FileTime::from_unix_time(
        (std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_secs() as i64)
            - 120,
        0,
    );
    set_file_mtime(&stalled_progress, old).expect("stale progress mtime");

    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");
    wait_for_runs_open(&mut session);

    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(n) = session
            .cdp
            .eval("document.querySelectorAll('.runs-row').length")
            && n.as_u64() == Some(4)
        {
            break;
        }
    }
    let row_count = session
        .cdp
        .eval("document.querySelectorAll('.runs-row').length")
        .expect("row count")
        .as_u64()
        .unwrap_or(0);
    assert_eq!(row_count, 4, "expected 4 run rows");

    let stale = session
        .cdp
        .eval("!!document.querySelector('[data-run-id=\"eeeeeeeeeeeeeeee\"] .runs-flag-stale')")
        .expect("stale badge");
    #[cfg(target_os = "linux")]
    assert_eq!(stale.as_bool(), Some(true), "stale badge on dead pid row");

    let classes = session
        .cdp
        .eval(
            "Array.from(document.querySelectorAll('.run-status')).map(el => el.className).join('|')",
        )
        .expect("status classes")
        .as_str()
        .unwrap_or("")
        .to_owned();
    assert!(classes.contains("run-status-completed"), "{classes}");
    assert!(classes.contains("run-status-failed"), "{classes}");
    assert!(classes.contains("run-status-active"), "{classes}");

    let runner_text = session
        .cdp
        .eval("document.querySelector('.runs-col-runner') && document.querySelector('.runs-col-runner').innerText")
        .expect("runner col")
        .as_str()
        .unwrap_or("")
        .to_owned();
    assert!(
        runner_text.contains("codex"),
        "expected runner text: {runner_text}"
    );

    let origins = session
        .cdp
        .eval(
            "Array.from(document.querySelectorAll('.runs-col-origin')).map(el => el.innerText).join('|')",
        )
        .expect("origins")
        .as_str()
        .unwrap_or("")
        .to_owned();
    assert!(
        origins.split('|').all(|o| o == "cli"),
        "expected cli origin labels: {origins}"
    );

    let stalled = session
        .cdp
        .eval(&format!(
            "!!document.querySelector('[data-run-id=\"{stalled_id}\"] .runs-flag-stalled')"
        ))
        .expect("stalled badge");
    assert_eq!(stalled.as_bool(), Some(true), "stalled badge on quiet run");

    let elapsed_before = session
        .cdp
        .eval(&format!(
            "document.querySelector('[data-run-id=\"{stalled_id}\"] .runs-col-elapsed') && document.querySelector('[data-run-id=\"{stalled_id}\"] .runs-col-elapsed').innerText"
        ))
        .expect("elapsed before")
        .as_str()
        .unwrap_or("")
        .to_owned();
    assert!(
        elapsed_before.contains(':'),
        "elapsed column must show M:SS: {elapsed_before}"
    );

    let tick_deadline = Instant::now() + Duration::from_secs(3);
    let mut elapsed_after = elapsed_before.clone();
    while Instant::now() < tick_deadline {
        std::thread::sleep(Duration::from_millis(150));
        if let Ok(text) = session.cdp.eval(&format!(
            "document.querySelector('[data-run-id=\"{stalled_id}\"] .runs-col-elapsed').innerText"
        )) {
            let t = text.as_str().unwrap_or("").to_owned();
            if t != elapsed_before {
                elapsed_after = t;
                break;
            }
        }
    }
    assert_ne!(
        elapsed_before, elapsed_after,
        "active run elapsed should tick"
    );

    let late_id = "1111111111111111";
    let mut m_late = base_manifest(late_id, 7_000, "completed");
    m_late["completed_at_ms"] = json!(7_100);
    m_late["duration_ms"] = json!(100);
    write_manifest(&runs.join(late_id), &m_late);

    let poll_deadline = Instant::now() + Duration::from_secs(15);
    let mut saw_fifth = false;
    while Instant::now() < poll_deadline {
        std::thread::sleep(Duration::from_millis(150));
        if let Ok(n) = session
            .cdp
            .eval("document.querySelectorAll('.runs-row').length")
            && n.as_u64() == Some(5)
        {
            saw_fifth = true;
            break;
        }
    }
    assert!(
        saw_fifth,
        "poll should pick up a new run (2 s poll, 15 s deadline)"
    );
}

// TC-2813 / FR-2813: live stream, approval banner, graph nodes, exit code.
#[test]
#[ignore]
fn tc_2813_run_detail_live_and_approval() {
    let chrome_bin = find_chrome_binary();
    if chrome_bin.is_none() {
        println!("skipping tc_2813: chrome binary not found");
        return;
    }

    let fixture = ServeFixture::new();
    write_graph_fixture(&fixture.workspace, "g1");
    let runs = fixture.runs_dir();
    let run_id = "aaaaaaaaaaaaaaaa";
    let mut manifest = base_manifest(run_id, 5_000, "active");
    manifest["pid"] = json!(std::process::id());
    write_manifest(&runs.join(run_id), &manifest);
    let progress_path = runs.join(run_id).join("progress.jsonl");
    fs::write(
        &progress_path,
        "{\"type\":\"progress\",\"ts_ms\":5000,\"kind\":\"started\",\"summary\":\"boot\"}\n",
    )
    .expect("progress");

    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");
    open_runs_view(&mut session);

    let mut saw_row = false;
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(exists) = session.cdp.eval(&format!(
            "!!document.querySelector('[data-run-id=\"{run_id}\"]')"
        )) && exists.as_bool() == Some(true)
        {
            saw_row = true;
            break;
        }
    }
    assert!(saw_row, "run row {run_id} did not appear");

    // Select only when not already auto-selected so we do not needlessly reopen
    // the SSE stream right as initial events are arriving.
    session
        .cdp
        .eval(&format!(
            "(() => {{ const r = document.querySelector('[data-run-id=\"{run_id}\"]'); if (r && !r.classList.contains('runs-row-selected')) {{ r.click(); }} }})()"
        ))
        .expect("select row");

    let mut saw_boot = false;
    let boot_deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < boot_deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(text) = session.cdp.eval(
            "document.querySelector('#runs-stream') && document.querySelector('#runs-stream').innerText",
        ) && text.as_str().unwrap_or("").contains("boot")
        {
            saw_boot = true;
            break;
        }
    }
    assert!(saw_boot, "initial boot progress line did not arrive");

    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&progress_path)
        .expect("open progress")
        .write_all(
            br#"{"type":"progress","ts_ms":6000,"kind":"tool","summary":"live line"}
"#,
        )
        .expect("append progress");

    let mut saw_live = false;
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(150));
        if let Ok(text) = session.cdp.eval(
            "document.querySelector('#runs-stream') && document.querySelector('#runs-stream').innerText",
        ) {
            let t = text.as_str().unwrap_or("");
            if t.contains("live line") {
                saw_live = true;
                break;
            }
        }
    }
    assert!(saw_live, "expected live progress line in stream");

    let mut manifest = base_manifest(run_id, 5_000, "awaiting_approval");
    manifest["links"]["graph_id"] = json!("g1");
    manifest["completed_at_ms"] = json!(5_500);
    manifest["duration_ms"] = json!(500);
    manifest["dmuxai_exit_code"] = json!(7);
    manifest["end_summary"] = json!({ "plan_hash": "deadbeefdeadbeef" });
    write_manifest(&runs.join(run_id), &manifest);

    let mut detail_state = serde_json::Value::Null;
    let mut saw_approval = false;
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
        if let Ok(val) = session.cdp.eval(
            "(() => { \
                const b = document.querySelector('#runs-approval-banner'); \
                const hdr = document.querySelector('#runs-detail-header'); \
                return { \
                    bannerVisible: !!(b && !b.hidden), \
                    bannerText: b ? b.innerText : '', \
                    nodes: document.querySelectorAll('#runs-graph-nodes li').length, \
                    headerText: hdr ? hdr.innerText : '' \
                }; \
            })()",
        ) && val.is_object()
        {
            let banner_ok = val.get("bannerVisible").and_then(|v| v.as_bool()) == Some(true)
                && val
                    .get("bannerText")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .contains("--approve-plan-id");
            let nodes_ok = val.get("nodes").and_then(|v| v.as_u64()).unwrap_or(0) >= 1;
            let exit_ok = val
                .get("headerText")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .contains("Exit code: 7");
            detail_state = val;
            if banner_ok && nodes_ok && exit_ok {
                saw_approval = true;
                break;
            }
        }
    }
    assert!(
        saw_approval,
        "approval banner, graph nodes, and exit code 7 did not settle: {detail_state}"
    );
}

// TC-2814 / FR-2814: payload text is not interpreted as HTML.
#[test]
#[ignore]
fn tc_2814_run_text_is_not_html() {
    let chrome_bin = find_chrome_binary();
    if chrome_bin.is_none() {
        println!("skipping tc_2814: chrome binary not found");
        return;
    }

    let xss = "<img src=x onerror=window.__pwned=1>";
    let fixture = ServeFixture::new();
    let runs = fixture.runs_dir();
    let run_id = "bbbbbbbbbbbbbbbb";
    let mut manifest = base_manifest(run_id, 1_000, "failed");
    manifest["completed_at_ms"] = json!(1_100);
    manifest["duration_ms"] = json!(100);
    manifest["dmuxai_exit_code"] = json!(1);
    manifest["error_summary"] = json!(xss);
    write_manifest(&runs.join(run_id), &manifest);
    let progress_path = runs.join(run_id).join("progress.jsonl");
    fs::create_dir_all(runs.join(run_id)).expect("run dir");
    fs::write(
        progress_path,
        format!(
            "{{\"type\":\"progress\",\"ts_ms\":1000,\"kind\":\"text\",\"summary\":{}}}\n",
            serde_json::to_string(xss).unwrap()
        ),
    )
    .expect("progress");

    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");
    wait_for_runs_open(&mut session);

    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(n) = session
            .cdp
            .eval("document.querySelectorAll('.runs-row').length")
            && n.as_u64().unwrap_or(0) >= 1
        {
            break;
        }
    }

    session
        .cdp
        .eval(&format!(
            "document.querySelector('[data-run-id=\"{run_id}\"]').click()"
        ))
        .expect("select row");

    let text_deadline = Instant::now() + Duration::from_secs(10);
    let mut saw_payload = false;
    while Instant::now() < text_deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(text) = session.cdp.eval(
            "document.querySelector('#runs-stream') && document.querySelector('#runs-stream').innerText",
        ) && text.as_str().unwrap_or("").contains(xss)
        {
            saw_payload = true;
            break;
        }
    }
    assert!(saw_payload, "stream must show literal payload text");

    let img = session
        .cdp
        .eval("document.querySelector('#runs img')")
        .expect("img query");
    assert!(img.is_null(), "must not inject img elements");

    let pwned = session.cdp.eval("window.__pwned").expect("pwned flag");
    assert!(pwned.is_null(), "onerror must not run");

    let body_text = session
        .cdp
        .eval("document.querySelector('#runs').innerText")
        .expect("runs text")
        .as_str()
        .unwrap_or("")
        .to_owned();
    assert!(
        body_text.contains(xss),
        "literal payload text must be visible"
    );
}

// TC-2817 / FR-2817: live graph metadata while active; approved continuation link.
#[test]
#[ignore]
fn tc_2817_live_graph_and_approved_link() {
    let chrome_bin = find_chrome_binary();
    if chrome_bin.is_none() {
        println!("skipping tc_2817: chrome binary not found");
        return;
    }

    let fixture = ServeFixture::new();
    let runs = fixture.runs_dir();
    let active_id = "cccccccccccccccc";
    let continue_id = "dddddddddddddddd";
    let approved_id = "eeeeeeeeeeeeeeee";

    let mut manifest = base_manifest(active_id, 10_000, "active");
    manifest["pid"] = json!(std::process::id());
    manifest["resolved_runner"] = json!(null);
    manifest["resolved_model"] = json!(null);
    write_manifest(&runs.join(active_id), &manifest);

    let mut cont = base_manifest(continue_id, 12_000, "active");
    cont["pid"] = json!(std::process::id());
    write_manifest(&runs.join(continue_id), &cont);

    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");
    open_runs_view(&mut session);

    let list_deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < list_deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(n) = session
            .cdp
            .eval("document.querySelectorAll('.runs-row').length")
            && n.as_u64().unwrap_or(0) >= 2
        {
            break;
        }
    }

    session
        .cdp
        .eval(&format!(
            "document.querySelector('[data-run-id=\"{active_id}\"]').click()"
        ))
        .expect("select active run");

    let stream_deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < stream_deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(n) = session
            .cdp
            .eval("document.querySelectorAll('#runs-stream li').length")
            && n.as_u64().unwrap_or(0) >= 1
        {
            break;
        }
    }

    write_graph_fixture(&fixture.workspace, "g-live");
    let mut updated = base_manifest(active_id, 10_000, "active");
    updated["pid"] = json!(std::process::id());
    updated["resolved_runner"] = json!("cursor");
    updated["resolved_model"] = json!("composer-2.5");
    updated["links"]["graph_id"] = json!("g-live");
    write_manifest(&runs.join(active_id), &updated);

    let mut saw_graph = false;
    let graph_deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < graph_deadline {
        std::thread::sleep(Duration::from_millis(150));
        if let Ok(n) = session
            .cdp
            .eval("document.querySelectorAll('#runs-graph-nodes li').length")
            && n.as_u64().unwrap_or(0) >= 1
        {
            saw_graph = true;
            break;
        }
    }
    assert!(saw_graph, "graph nodes should appear without reselecting");

    let header = session
        .cdp
        .eval("document.querySelector('#runs-detail-header').innerText")
        .expect("detail header")
        .as_str()
        .unwrap_or("")
        .to_owned();
    assert!(
        header.contains("cursor-agent") && header.contains("composer-2.5"),
        "resolved runner/model in header: {header}"
    );

    let selected_val = session
        .cdp
        .eval("document.querySelector('.runs-row-selected')?.getAttribute('data-run-id')")
        .expect("selected row");
    let selected = selected_val.as_str().unwrap_or("");
    assert_eq!(selected, active_id, "selection must stay on active run");

    let mut approved = base_manifest(approved_id, 11_000, "approved");
    approved["completed_at_ms"] = json!(11_500);
    approved["duration_ms"] = json!(500);
    approved["dmuxai_exit_code"] = json!(7);
    approved["end_summary"] = json!({
        "plan_hash": "cafebabecafebabe",
        "approved_by_run_id": continue_id
    });
    write_manifest(&runs.join(approved_id), &approved);

    let mut saw_approved_row = false;
    let poll_deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < poll_deadline {
        std::thread::sleep(Duration::from_millis(200));
        if let Ok(text) = session.cdp.eval(&format!(
            "document.querySelector('[data-run-id=\"{approved_id}\"] .run-status')?.textContent"
        )) && text.as_str().unwrap_or("") == "Approved"
        {
            saw_approved_row = true;
            break;
        }
    }
    assert!(saw_approved_row, "approved status pill in list");

    session
        .cdp
        .eval(&format!(
            "document.querySelector('[data-run-id=\"{approved_id}\"]').click()"
        ))
        .expect("select approved run");

    let mut saw_continue = false;
    let approve_deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < approve_deadline {
        std::thread::sleep(Duration::from_millis(150));
        if let Ok(hidden) = session
            .cdp
            .eval("document.querySelector('#runs-approval-banner')?.hidden")
            && hidden.as_bool() == Some(false)
            && let Ok(text) = session
                .cdp
                .eval("document.querySelector('#runs-approval-banner').innerText")
        {
            let t = text.as_str().unwrap_or("");
            if t.contains("continued in run")
                && !t.contains("--approve-plan")
                && !t.contains("Waiting for approval")
            {
                saw_continue = true;
                break;
            }
        }
    }
    assert!(
        saw_continue,
        "approved continuation text, not approval hint"
    );

    let short = &continue_id[..8];
    session
        .cdp
        .eval("document.querySelector('.runs-approved-link')?.click()")
        .expect("click continuation link");

    let mut linked = false;
    let link_deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < link_deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(sel) = session
            .cdp
            .eval("document.querySelector('.runs-row-selected')?.getAttribute('data-run-id')")
            && sel.as_str() == Some(continue_id)
        {
            linked = true;
            break;
        }
    }
    assert!(linked, "continuation link selects run {short}");
}

// TC-2826 / FR-2826: the Runs button indicator shows the active-run count
// (accessible label) and is hidden when no runs are active. The Runs view is
// closed here, so the count refreshes from the reuse of GET /api/runs at most
// every 2 s.
#[test]
#[ignore]
fn tc_2826_runs_indicator() {
    let chrome_bin = find_chrome_binary();
    if chrome_bin.is_none() {
        println!("skipping tc_2826_runs_indicator: chrome binary not found");
        return;
    }

    let fixture = ServeFixture::new();
    let runs = fixture.runs_dir();
    fs::create_dir_all(&runs).expect("runs root");
    let run_id = "2222222222222222";

    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");
    wait_for_chat_default(&mut session);

    // No runs: indicator hidden with the plain accessible label.
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(hidden) = session
            .cdp
            .eval("document.getElementById('runs-indicator')?.hidden")
            && hidden.as_bool() == Some(true)
            && let Ok(label) = session
                .cdp
                .eval("document.getElementById('runs-toggle').getAttribute('aria-label')")
        {
            assert_eq!(label.as_str(), Some("Runs"));
            break;
        }
    }

    // An active run appears: indicator becomes visible with the count within
    // the 2 s closed-view refresh window.
    let mut manifest = base_manifest(run_id, 1_000, "active");
    manifest["pid"] = json!(std::process::id());
    write_manifest(&runs.join(run_id), &manifest);

    let deadline = Instant::now() + Duration::from_secs(15);
    let mut saw_active = false;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(150));
        if let Ok(expr_val) = session.cdp.eval(
            "(() => { const ind = document.getElementById('runs-indicator'); const t = document.getElementById('runs-toggle'); \
               return ind && t ? {hidden: ind.hidden, text: ind.textContent, label: t.getAttribute('aria-label')} : null; })()",
        ) {
            let hidden = expr_val.get("hidden").and_then(|v| v.as_bool());
            let text = expr_val.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let label = expr_val.get("label").and_then(|v| v.as_str()).unwrap_or("");
            if hidden == Some(false) && text == "1" && label == "Runs, 1 active" {
                saw_active = true;
                break;
            }
        }
    }
    assert!(
        saw_active,
        "indicator must show the active count while the Runs view is closed"
    );

    // The run completes: the indicator hides again.
    let mut manifest = base_manifest(run_id, 1_000, "completed");
    manifest["completed_at_ms"] = json!(1_100);
    manifest["duration_ms"] = json!(100);
    write_manifest(&runs.join(run_id), &manifest);

    let deadline = Instant::now() + Duration::from_secs(15);
    let mut saw_hidden = false;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(150));
        if let Ok(expr_val) = session.cdp.eval(
            "(() => { const ind = document.getElementById('runs-indicator'); const t = document.getElementById('runs-toggle'); \
               return ind && t ? {hidden: ind.hidden, label: t.getAttribute('aria-label')} : null; })()",
        ) {
            let hidden = expr_val.get("hidden").and_then(|v| v.as_bool());
            let label = expr_val.get("label").and_then(|v| v.as_str()).unwrap_or("");
            if hidden == Some(true) && label == "Runs" {
                saw_hidden = true;
                break;
            }
        }
    }
    assert!(saw_hidden, "indicator must hide when no runs are active");
}

// TC-2823 / FR-2823: Runs detail renders the read-only swimlane diagram and a
// "Full graph" button when a run has a graph, and hides both when it does not.
#[test]
#[ignore]
fn tc_2823_runs_detail_graph_and_full_graph() {
    let chrome_bin = find_chrome_binary();
    if chrome_bin.is_none() {
        println!("skipping tc_2823_runs_detail_graph_and_full_graph: chrome binary not found");
        return;
    }

    let fixture = ServeFixture::new();
    let runs = fixture.runs_dir();
    fs::create_dir_all(&runs).expect("runs root");

    let graph_run_id = "3333333333333333";
    let plain_run_id = "4444444444444444";
    let graph_id = "g-2823";

    // Write graph fixture with plan.id matching graph_id.
    let graphs = fixture.workspace.join(".dmuxai").join("graphs");
    fs::create_dir_all(&graphs).expect("graphs dir");
    let graph_json = json!({
        "plan": {
            "schema": "dmuxai.graph/v1",
            "id": graph_id,
            "orchestrator_model": "gpt-4o",
            "user_prompt": "run 2823 graph",
            "limits": { "max_parallel": 2, "max_retries": 2 },
            "nodes": [
                {
                    "id": "plan", "role": "plan", "job": "draft plan",
                    "runner": "codex", "model_id": "m", "skill": null,
                    "requires_gate": false, "status": "completed", "attempt": 1
                },
                {
                    "id": "impl", "role": "implement", "job": "implement",
                    "runner": "codex", "model_id": "m", "skill": null,
                    "requires_gate": false, "status": "completed", "attempt": 1
                }
            ],
            "edges": [{ "from": "plan", "to": "impl" }]
        },
        "conversation_id": "conv-2823",
        "phase": "completed",
        "waiting_gate_node": null
    });
    fs::write(
        graphs.join(format!("{graph_id}.json")),
        serde_json::to_vec_pretty(&graph_json).expect("graph json"),
    )
    .expect("write graph");

    let mut with_graph = base_manifest(graph_run_id, 20_000, "completed");
    with_graph["completed_at_ms"] = json!(21_000);
    with_graph["duration_ms"] = json!(1_000);
    with_graph["links"]["graph_id"] = json!(graph_id);
    write_manifest(&runs.join(graph_run_id), &with_graph);

    let mut without_graph = base_manifest(plain_run_id, 10_000, "completed");
    without_graph["completed_at_ms"] = json!(11_000);
    without_graph["duration_ms"] = json!(1_000);
    write_manifest(&runs.join(plain_run_id), &without_graph);

    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");
    wait_for_runs_open(&mut session);

    // Run with graph: diagram SVG (read-only) and "Full graph" button appear.
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut saw_diagram = false;
    let mut last_diag = serde_json::Value::Null;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(150));
        if let Ok(val) = session.cdp.eval(
            "(() => { \
                const sec = document.getElementById('runs-graph-section'); \
                const svg = document.querySelector('#runs-graph-canvas svg.graph-svg'); \
                const nodes = document.querySelectorAll('#runs-graph-canvas svg.graph-svg g.node[data-id]'); \
                const liCount = document.querySelectorAll('#runs-graph-nodes li').length; \
                const btn = document.getElementById('runs-full-graph'); \
                const interactive = Array.from(nodes).some(n => n.hasAttribute('tabindex') || n.getAttribute('role') === 'button'); \
                return { \
                    secHidden: sec ? sec.hidden : null, \
                    hasSvg: !!svg, \
                    nodeCount: nodes.length, \
                    liCount, \
                    btnHidden: btn ? btn.hidden : null, \
                    btnText: btn ? btn.textContent.trim() : null, \
                    interactive \
                }; \
            })()",
        ) && val.is_object()
        {
            let ok = val.get("secHidden").and_then(|v| v.as_bool()) == Some(false)
                && val.get("hasSvg").and_then(|v| v.as_bool()) == Some(true)
                && val.get("nodeCount").and_then(|v| v.as_u64()) == Some(2)
                && val.get("btnHidden").and_then(|v| v.as_bool()) == Some(false);
            last_diag = val.clone();
            if ok {
                assert_eq!(
                    val.get("interactive").and_then(|v| v.as_bool()),
                    Some(false),
                    "Runs detail diagram must be read-only"
                );
                assert_eq!(
                    val.get("btnText").and_then(|v| v.as_str()),
                    Some("Full graph")
                );
                saw_diagram = true;
                break;
            }
        }
    }
    assert!(
        saw_diagram,
        "Runs detail must render swimlane diagram and Full graph button: {last_diag}"
    );

    // Select run without graph: section, diagram, and button are hidden.
    session
        .cdp
        .eval(&format!(
            "document.querySelector('[data-run-id=\"{plain_run_id}\"]').click()"
        ))
        .expect("select plain run");
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut saw_hidden = false;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(ok) = session.cdp.eval(
            "(() => { \
                const hdr = document.getElementById('runs-detail-header'); \
                const sec = document.getElementById('runs-graph-section'); \
                const btn = document.getElementById('runs-full-graph'); \
                const svg = document.querySelector('#runs-graph-canvas svg'); \
                return !!(hdr && hdr.getAttribute('data-run-id') === '4444444444444444' \
                    && sec && sec.hidden && btn && btn.hidden && !svg); \
            })()",
        ) && ok.as_bool() == Some(true)
        {
            saw_hidden = true;
            break;
        }
    }
    assert!(
        saw_hidden,
        "run without graph must hide diagram and Full graph button"
    );

    // Re-select run with graph and click "Full graph".
    session
        .cdp
        .eval(&format!(
            "document.querySelector('[data-run-id=\"{graph_run_id}\"]').click()"
        ))
        .expect("reselect graph run");
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut ready = false;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(ok) = session.cdp.eval(
            "(() => { const b = document.getElementById('runs-full-graph'); return !!(b && !b.hidden); })()",
        ) && ok.as_bool() == Some(true)
        {
            ready = true;
            break;
        }
    }
    assert!(ready, "Full graph button visible after reselecting run");

    session
        .cdp
        .eval("document.getElementById('runs-full-graph').click()")
        .expect("click Full graph");

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut opened_full = false;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(ok) = session.cdp.eval(&format!(
            "(() => {{ \
                const g = document.getElementById('graph'); \
                const body = document.getElementById('graph-body'); \
                const id = document.getElementById('graph-id'); \
                const svg = document.querySelector('#graph-canvas svg.graph-svg'); \
                return !!(g && !g.hidden && g.classList.contains('open') \
                    && body && !body.hidden && id && id.textContent === '{graph_id}' && svg); \
            }})()"
        )) && ok.as_bool() == Some(true)
        {
            opened_full = true;
            break;
        }
    }
    assert!(
        opened_full,
        "Full graph button must open large Graph view focused on {graph_id}"
    );

    let snap = json!({
        "source": "tui",
        "workspace": fixture.workspace.display().to_string(),
        "agents": [],
        "graph": {
            "id": "snap-only",
            "phase": "running",
            "layers": 1,
            "nodes": [{
                "id": "solo",
                "role": "plan",
                "job": "solo",
                "runner": "codex",
                "status": "running"
            }],
            "edges": []
        },
        "session": null,
        "revision": 1
    });
    let snap_js = serde_json::to_string(&snap).expect("snap json");
    session
        .cdp
        .eval(&format!(
            "document.dispatchEvent(new CustomEvent('dmuxai:snapshot', {{detail: {snap_js}}}))"
        ))
        .expect("inject single-layer snapshot graph");

    session
        .cdp
        .eval("document.getElementById('runs-full-graph').click()")
        .expect("reopen full graph from run");

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut swimlane_ok = false;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(ok) = session.cdp.eval(
            "(() => { \
                const stage = document.getElementById('graph-stage'); \
                const svg = document.querySelector('#graph-canvas svg.graph-svg'); \
                const gid = document.getElementById('graph-id'); \
                return !!(stage && !stage.hidden && svg && gid && gid.textContent === 'g-2823'); \
            })()",
        ) && ok.as_bool() == Some(true)
        {
            swimlane_ok = true;
            break;
        }
    }
    assert!(
        swimlane_ok,
        "non-snapshot run graph must open as swimlane in #graph-canvas"
    );

    session
        .cdp
        .eval("window.dmuxaiFocusGraphNode('plan')")
        .expect("select node in full graph");
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut selection_ok = false;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(ok) = session.cdp.eval(
            "(() => { \
                const main = document.querySelectorAll('#graph-canvas g.node-selected').length; \
                const runs = document.querySelectorAll('#runs-graph-canvas g.node-selected').length; \
                return main >= 1 && runs === 0; \
            })()",
        ) && ok.as_bool() == Some(true)
        {
            selection_ok = true;
            break;
        }
    }
    assert!(
        selection_ok,
        "node-selected must apply only to #graph-canvas, not the Runs detail diagram"
    );
}

fn write_event_line(
    fixture: &ServeFixture,
    seq: u64,
    ts_ms: u64,
    kind: &str,
    to_state: &str,
    message: Option<&str>,
    run_id: &str,
) {
    let events_path = fixture.workspace.join(".dmuxai").join("events.jsonl");
    let rec = json!({
        "v": 1,
        "seq": seq,
        "ts": "2026-11-18T00:00:00.000Z",
        "ts_ms": ts_ms,
        "workspace": fixture.workspace.display().to_string(),
        "kind": kind,
        "to_state": to_state,
        "message": message,
        "run_id": run_id
    });
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(events_path)
        .expect("open events.jsonl");
    writeln!(file, "{}", serde_json::to_string(&rec).unwrap()).expect("write event line");
}

// TC-2840 / FR-2840: top status pill reflects live, awaiting_approval, and failed headless runs.
#[test]
#[ignore]
fn tc_2840_status_pill_headless_runs() {
    let chrome_bin = find_chrome_binary();
    if chrome_bin.is_none() {
        println!("skipping tc_2840_status_pill_headless_runs: chrome binary not found");
        return;
    }

    let fixture = ServeFixture::new();
    let runs = fixture.runs_dir();
    let run_id = "2840aaaaaaaaaaaa";
    let mut m_active = base_manifest(run_id, 10_000, "active");
    m_active["pid"] = json!(std::process::id());
    write_manifest(&runs.join(run_id), &m_active);

    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");
    wait_for_runs_open(&mut session);

    let mut saw_running = false;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(val) = session.cdp.eval(
            "(() => { \
                const p = document.getElementById('run-status'); \
                const c = document.getElementById('conn'); \
                return p && c ? { text: p.textContent, cls: p.className, spin: !!p.querySelector('.spinner'), conn: c.textContent } : null; \
            })()",
        ) && val.is_object()
        {
            let text = val.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let cls = val.get("cls").and_then(|v| v.as_str()).unwrap_or("");
            let spin = val.get("spin").and_then(|v| v.as_bool()).unwrap_or(false);
            let conn = val.get("conn").and_then(|v| v.as_str()).unwrap_or("");
            if text == "Running · 1 headless run"
                && cls.contains("run-status-running")
                && spin
            {
                assert!(
                    matches!(conn, "live" | "polling" | "connecting"),
                    "conn must remain a connection word: {conn}"
                );
                saw_running = true;
                break;
            }
        }
    }
    assert!(saw_running, "pill must show Running · 1 headless run");

    let mut m_wait = base_manifest(run_id, 10_000, "awaiting_approval");
    m_wait["completed_at_ms"] = json!(10_500);
    m_wait["duration_ms"] = json!(500);
    write_manifest(&runs.join(run_id), &m_wait);

    let mut saw_wait = false;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(val) = session.cdp.eval(
            "(() => { const p = document.getElementById('run-status'); return p ? { text: p.textContent, cls: p.className } : null; })()",
        ) && val.is_object()
        {
            let text = val.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let cls = val.get("cls").and_then(|v| v.as_str()).unwrap_or("");
            if text == "Awaiting approval" && cls.contains("run-status-awaiting-approval") {
                saw_wait = true;
                break;
            }
        }
    }
    assert!(saw_wait, "pill must show Awaiting approval");

    let fail_id = "2840bbbbbbbbbbbb";
    let mut m_fail = base_manifest(fail_id, 20_000, "failed");
    m_fail["completed_at_ms"] = json!(20_500);
    m_fail["duration_ms"] = json!(500);
    m_fail["dmuxai_exit_code"] = json!(1);
    write_manifest(&runs.join(fail_id), &m_fail);

    let mut saw_fail = false;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(val) = session.cdp.eval(
            "(() => { \
                const p = document.getElementById('run-status'); \
                const c = document.getElementById('conn'); \
                return p && c ? { text: p.textContent, cls: p.className, conn: c.textContent } : null; \
            })()",
        ) && val.is_object()
        {
            let text = val.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let cls = val.get("cls").and_then(|v| v.as_str()).unwrap_or("");
            let conn = val.get("conn").and_then(|v| v.as_str()).unwrap_or("");
            if text == "✗ Failed" && cls.contains("run-status-failed") {
                assert!(
                    matches!(conn, "live" | "polling" | "connecting"),
                    "conn must remain a connection word: {conn}"
                );
                saw_fail = true;
                break;
            }
        }
    }
    assert!(saw_fail, "pill must show ✗ Failed for newest failed run");
}

// TC-2841 / FR-2841: Graph section and Full graph button are computed display:none without a graph.
#[test]
#[ignore]
fn tc_2841_no_graph_section_hidden() {
    let chrome_bin = find_chrome_binary();
    if chrome_bin.is_none() {
        println!("skipping tc_2841_no_graph_section_hidden: chrome binary not found");
        return;
    }

    let fixture = ServeFixture::new();
    let runs = fixture.runs_dir();
    let run_id = "2841aaaaaaaaaaaa";
    let mut manifest = base_manifest(run_id, 10_000, "completed");
    manifest["completed_at_ms"] = json!(10_500);
    manifest["duration_ms"] = json!(500);
    write_manifest(&runs.join(run_id), &manifest);

    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");
    wait_for_runs_open(&mut session);

    let mut ok = false;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(val) = session.cdp.eval(&format!(
            "(() => {{ \
                const hdr = document.getElementById('runs-detail-header'); \
                const sec = document.getElementById('runs-graph-section'); \
                const btn = document.getElementById('runs-full-graph'); \
                const wrap = document.getElementById('runs-stream-wrap'); \
                if (!hdr || hdr.getAttribute('data-run-id') !== '{run_id}' || !sec || !btn || !wrap) {{ return null; }} \
                const secDisplay = getComputedStyle(sec).display; \
                const btnDisplay = getComputedStyle(btn).display; \
                const hdrBottom = hdr.getBoundingClientRect().bottom; \
                const wrapTop = wrap.getBoundingClientRect().top; \
                return {{ secDisplay, btnDisplay, gap: wrapTop - hdrBottom }}; \
            }})()"
        )) && val.is_object()
        {
            let sec_display = val.get("secDisplay").and_then(|v| v.as_str());
            let btn_display = val.get("btnDisplay").and_then(|v| v.as_str());
            let gap = val.get("gap").and_then(|v| v.as_f64()).unwrap_or(999.0);
            assert_eq!(sec_display, Some("none"), "graph section must be display:none");
            assert_eq!(btn_display, Some("none"), "full graph btn must be display:none");
            assert!(
                (0.0..=24.0).contains(&gap),
                "stream wrap must sit directly below header, gap={gap}"
            );
            ok = true;
            break;
        }
    }
    assert!(ok, "runs detail did not render run {run_id}");
}

// TC-2842 / FR-2842: stream drops empty agent state transitions and has no trailing ' · '.
#[test]
#[ignore]
fn tc_2842_stream_drops_empty_agent_lines() {
    let chrome_bin = find_chrome_binary();
    if chrome_bin.is_none() {
        println!("skipping tc_2842_stream_drops_empty_agent_lines: chrome binary not found");
        return;
    }

    let fixture = ServeFixture::new();
    let runs = fixture.runs_dir();
    let run_id = "2842aaaaaaaaaaaa";
    let mut manifest = base_manifest(run_id, 10_000, "completed");
    manifest["completed_at_ms"] = json!(10_500);
    manifest["duration_ms"] = json!(500);
    write_manifest(&runs.join(run_id), &manifest);

    write_event_line(&fixture, 1, 10_000, "agent", "pending", None, run_id);
    write_event_line(&fixture, 2, 10_100, "agent", "started", Some(""), run_id);
    write_event_line(
        &fixture,
        3,
        10_200,
        "agent",
        "running",
        Some("starting"),
        run_id,
    );

    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");
    wait_for_runs_open(&mut session);

    let mut lines: Vec<String> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(val) = session.cdp.eval(
            "Array.from(document.querySelectorAll('#runs-stream li')).map(li => li.innerText)",
        ) && let Some(arr) = val.as_array()
            && !arr.is_empty()
        {
            lines = arr
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
            if lines.iter().any(|l| l.contains("starting")) {
                break;
            }
        }
    }
    assert!(!lines.is_empty(), "expected starting line in stream");
    for l in &lines {
        assert!(
            !l.contains("pending"),
            "empty pending line must be dropped: {l}"
        );
        assert!(
            !l.contains("started"),
            "empty started line must be dropped: {l}"
        );
        assert!(!l.ends_with(" · "), "no trailing separator: {l}");
    }
    assert!(
        lines
            .iter()
            .any(|l| l.contains("Running") && l.contains("starting")),
        "running/starting line must render: {lines:?}"
    );
}

// TC-2843 / FR-2843: activity/output heartbeat lines matching text progress are deduped in both orders.
#[test]
#[ignore]
fn tc_2843_stream_dedupes_output_heartbeat() {
    let chrome_bin = find_chrome_binary();
    if chrome_bin.is_none() {
        println!("skipping tc_2843_stream_dedupes_output_heartbeat: chrome binary not found");
        return;
    }

    let fixture = ServeFixture::new();
    let runs = fixture.runs_dir();
    let run_id = "2843aaaaaaaaaaaa";
    let mut manifest = base_manifest(run_id, 10_000, "active");
    manifest["pid"] = json!(std::process::id());
    write_manifest(&runs.join(run_id), &manifest);

    write_event_line(
        &fixture,
        1,
        10_000,
        "activity",
        "output",
        Some("matched output text"),
        run_id,
    );
    write_event_line(
        &fixture,
        2,
        10_500,
        "activity",
        "output",
        Some("unmatched output text"),
        run_id,
    );

    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");
    wait_for_runs_open(&mut session);

    let mut saw_initial = false;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(val) = session
            .cdp
            .eval("document.querySelectorAll('#runs-stream li').length")
            && val.as_u64() == Some(2)
        {
            saw_initial = true;
            break;
        }
    }
    assert!(saw_initial, "expected initial 2 activity/output lines");

    let progress_path = runs.join(run_id).join("progress.jsonl");
    fs::write(
        &progress_path,
        "{\"type\":\"progress\",\"ts_ms\":10100,\"kind\":\"text\",\"summary\":\"prefix matched output text suffix\"}\n",
    )
    .expect("write progress");
    write_event_line(
        &fixture,
        3,
        10_200,
        "activity",
        "output",
        Some("matched output text"),
        run_id,
    );

    let mut deduped = false;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(150));
        if let Ok(val) = session.cdp.eval(
            "Array.from(document.querySelectorAll('#runs-stream li')).map(li => ({ \
                kind: li.querySelector('.runs-stream-kind')?.textContent || '', \
                text: li.querySelector('.runs-stream-text')?.textContent || '' \
            }))",
        ) && let Some(arr) = val.as_array()
        {
            let has_text_progress = arr.iter().any(|x| {
                x.get("kind").and_then(|v| v.as_str()) == Some("text")
                    && x.get("text").and_then(|v| v.as_str())
                        == Some("prefix matched output text suffix")
            });
            let has_matched_output = arr.iter().any(|x| {
                x.get("kind").and_then(|v| v.as_str()) == Some("output")
                    && x.get("text").and_then(|v| v.as_str()) == Some("matched output text")
            });
            let has_unmatched_output = arr.iter().any(|x| {
                x.get("kind").and_then(|v| v.as_str()) == Some("output")
                    && x.get("text").and_then(|v| v.as_str()) == Some("unmatched output text")
            });
            if has_text_progress && !has_matched_output && has_unmatched_output {
                deduped = true;
                break;
            }
        }
    }
    assert!(
        deduped,
        "matched activity/output must be removed/suppressed while unmatched stays visible"
    );
}

// TC-2844 / FR-2844: stream lines are ordered by ts_ms and laid out in three columns.
#[test]
#[ignore]
fn tc_2844_stream_time_order_and_columns() {
    let chrome_bin = find_chrome_binary();
    if chrome_bin.is_none() {
        println!("skipping tc_2844_stream_time_order_and_columns: chrome binary not found");
        return;
    }

    let fixture = ServeFixture::new();
    let runs = fixture.runs_dir();
    let run_id = "2844aaaaaaaaaaaa";
    let mut manifest = base_manifest(run_id, 10_000, "completed");
    manifest["completed_at_ms"] = json!(40_000);
    manifest["duration_ms"] = json!(30_000);
    write_manifest(&runs.join(run_id), &manifest);

    let progress_path = runs.join(run_id).join("progress.jsonl");
    fs::write(
        &progress_path,
        concat!(
            "{\"type\":\"progress\",\"ts_ms\":10000,\"kind\":\"text\",\"summary\":\"line A\"}\n",
            "{\"type\":\"progress\",\"ts_ms\":30000,\"kind\":\"text\",\"summary\":\"line C\"}\n",
            "{\"type\":\"progress\",\"kind\":\"text\",\"summary\":\"line no-ts\"}\n"
        ),
    )
    .expect("write progress");
    write_event_line(
        &fixture,
        1,
        20_000,
        "activity",
        "tool",
        Some("line B"),
        run_id,
    );

    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");
    wait_for_runs_open(&mut session);

    let mut items: Vec<Value> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(val) = session.cdp.eval(
            "Array.from(document.querySelectorAll('#runs-stream li')).map(li => { \
                const t = li.querySelector('.runs-stream-time'); \
                const k = li.querySelector('.runs-stream-kind'); \
                const x = li.querySelector('.runs-stream-text'); \
                return { \
                    hasCols: !!(t && k && x), \
                    text: x ? x.textContent : '', \
                    timeRight: t ? t.getBoundingClientRect().right : 0, \
                    textLeft: x ? x.getBoundingClientRect().left : 0 \
                }; \
            })",
        ) && let Some(arr) = val.as_array()
            && arr.len() == 4
        {
            items = arr.clone();
            break;
        }
    }
    assert_eq!(items.len(), 4, "expected 4 stream lines, got {items:?}");
    let texts: Vec<&str> = items
        .iter()
        .filter_map(|v| v.get("text").and_then(|s| s.as_str()))
        .collect();
    assert_eq!(texts, vec!["line A", "line B", "line C", "line no-ts"]);
    for item in &items {
        assert_eq!(item.get("hasCols").and_then(|v| v.as_bool()), Some(true));
        let time_right = item
            .get("timeRight")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let text_left = item.get("textLeft").and_then(|v| v.as_f64()).unwrap_or(0.0);
        assert!(
            text_left > time_right,
            "text column must sit to the right of time column: {item:?}"
        );
    }
}

// TC-2845 / FR-2845: human-readable status, flag, and error_kind labels with raw data-status.
#[test]
#[ignore]
fn tc_2845_human_status_labels() {
    let chrome_bin = find_chrome_binary();
    if chrome_bin.is_none() {
        println!("skipping tc_2845_human_status_labels: chrome binary not found");
        return;
    }

    let fixture = ServeFixture::new();
    let runs = fixture.runs_dir();
    let wait_id = "2845aaaaaaaaaaaa";
    let fail_id = "2845bbbbbbbbbbbb";

    let mut m_wait = base_manifest(wait_id, 20_000, "awaiting_approval");
    m_wait["completed_at_ms"] = json!(20_500);
    m_wait["duration_ms"] = json!(500);
    m_wait["end_summary"] = json!({ "plan_hash": "deadbeefdeadbeef" });
    write_manifest(&runs.join(wait_id), &m_wait);

    let mut m_fail = base_manifest(fail_id, 10_000, "failed");
    m_fail["completed_at_ms"] = json!(10_500);
    m_fail["duration_ms"] = json!(500);
    m_fail["dmuxai_exit_code"] = json!(1);
    m_fail["error_kind"] = json!("process_exit");
    write_manifest(&runs.join(fail_id), &m_fail);

    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");
    wait_for_runs_open(&mut session);

    let mut badge_ok = false;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(val) = session.cdp.eval(&format!(
            "(() => {{ \
                const b = document.querySelector('[data-run-id=\"{wait_id}\"] .run-status'); \
                return b ? {{ text: b.textContent, inner: b.innerText, cls: b.className, raw: b.getAttribute('data-status') }} : null; \
            }})()"
        )) && val.is_object()
        {
            assert_eq!(val.get("text").and_then(|v| v.as_str()), Some("Awaiting approval"));
            assert_eq!(val.get("inner").and_then(|v| v.as_str()), Some("Awaiting approval"));
            assert_eq!(val.get("raw").and_then(|v| v.as_str()), Some("awaiting_approval"));
            assert!(
                val.get("cls")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .contains("run-status-awaiting_approval")
            );
            badge_ok = true;
            break;
        }
    }
    assert!(badge_ok, "awaiting_approval badge must show display label");

    session
        .cdp
        .eval(&format!(
            "document.querySelector('[data-run-id=\"{fail_id}\"]').click()"
        ))
        .expect("select failed run");

    let mut detail_ok = false;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(val) = session.cdp.eval(&format!(
            "(() => {{ \
                const hdr = document.getElementById('runs-detail-header'); \
                return hdr && hdr.getAttribute('data-run-id') === '{fail_id}' ? hdr.innerText : null; \
            }})()"
        )) && let Some(text) = val.as_str()
        {
            assert!(text.contains("Failed"), "detail title must show Failed: {text}");
            assert!(
                text.contains("Error kind: Process exit"),
                "detail must show Error kind: Process exit: {text}"
            );
            detail_ok = true;
            break;
        }
    }
    assert!(
        detail_ok,
        "failed run detail must show human-readable error_kind"
    );
}

// TC-2846 / FR-2846: stale active runs are excluded from indicator/pill and elapsed does not tick.
#[test]
#[ignore]
fn tc_2846_stale_runs_not_live() {
    let chrome_bin = find_chrome_binary();
    if chrome_bin.is_none() {
        println!("skipping tc_2846_stale_runs_not_live: chrome binary not found");
        return;
    }

    let fixture = ServeFixture::new();
    let runs = fixture.runs_dir();
    let stale_id = "2846aaaaaaaaaaaa";
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("time")
        .as_millis() as u64;
    let mut m_stale = base_manifest(stale_id, now, "active");
    m_stale["pid"] = json!(999_999);
    write_manifest(&runs.join(stale_id), &m_stale);

    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");
    wait_for_runs_open(&mut session);

    let mut initial = serde_json::Value::Null;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(val) = session.cdp.eval(&format!(
            "(() => {{ \
                const row = document.querySelector('[data-run-id=\"{stale_id}\"]'); \
                const cell = document.querySelector('[data-run-id=\"{stale_id}\"] .runs-col-elapsed'); \
                const flag = document.querySelector('[data-run-id=\"{stale_id}\"] .runs-flag-stale'); \
                const ind = document.getElementById('runs-indicator'); \
                const pill = document.getElementById('run-status'); \
                const hdr = document.getElementById('runs-detail-header'); \
                if (!row || !cell || !flag || !ind || !pill || !hdr || hdr.getAttribute('data-run-id') !== '{stale_id}') {{ return null; }} \
                return {{ \
                    indHidden: ind.hidden, \
                    pillText: pill.textContent, \
                    flagText: flag.textContent, \
                    activeAttr: cell.getAttribute('data-active'), \
                    cellElapsed: cell.textContent \
                }}; \
            }})()"
        )) && val.is_object()
        {
            initial = val;
            break;
        }
    }
    assert!(initial.is_object(), "stale run row did not render");
    assert_eq!(
        initial.get("indHidden").and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(
        initial.get("flagText").and_then(|v| v.as_str()),
        Some("Stale")
    );
    assert_eq!(
        initial.get("activeAttr").and_then(|v| v.as_str()),
        Some("0")
    );
    assert!(
        !initial
            .get("pillText")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .contains("Running"),
        "stale run must not make pill Running: {initial:?}"
    );
    let elapsed_before = initial
        .get("cellElapsed")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_owned();
    assert!(
        elapsed_before.contains(':'),
        "stale elapsed must render M:SS: {elapsed_before}"
    );

    // Over > 1 s (longer than RUNS_TICK_MS = 1000 ms), client ticking must never
    // advance the cell or detail elapsed line past the server-reported data-elapsed value.
    for _ in 0..8 {
        std::thread::sleep(Duration::from_millis(200));
        let check = session
            .cdp
            .eval(&format!(
                "(() => {{ \
                    const cell = document.querySelector('[data-run-id=\"{stale_id}\"] .runs-col-elapsed'); \
                    const hdr = document.getElementById('runs-detail-header'); \
                    if (!cell || !hdr) return null; \
                    const ms = Number(cell.getAttribute('data-elapsed') || 0); \
                    const totalSec = Math.floor(ms / 1000); \
                    const m = Math.floor(totalSec / 60); \
                    const s = totalSec % 60; \
                    const expected = m + ':' + (s < 10 ? '0' : '') + s; \
                    return {{ active: cell.getAttribute('data-active'), text: cell.textContent, expected, hdr: hdr.innerText }}; \
                }})()"
            ))
            .expect("poll stale cell");
        assert_eq!(check.get("active").and_then(|v| v.as_str()), Some("0"));
        assert_eq!(
            check.get("text").and_then(|v| v.as_str()),
            check.get("expected").and_then(|v| v.as_str()),
            "stale run elapsed must stay at server elapsed_ms: {check:?}"
        );
        let expected_detail = format!(
            "Elapsed: {}",
            check.get("expected").and_then(|v| v.as_str()).unwrap_or("")
        );
        assert!(
            check
                .get("hdr")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .contains(&expected_detail),
            "stale detail elapsed must stay at server elapsed_ms: {check:?}"
        );
    }
}

// TC-4783 / FR-4783: consecutive Run detail heartbeat rows collapse to the latest text.
#[test]
#[ignore]
fn tc_4783_run_detail_collapses_consecutive_heartbeats() {
    let chrome_bin = find_chrome_binary();
    if chrome_bin.is_none() {
        println!(
            "skipping tc_4783_run_detail_collapses_consecutive_heartbeats: chrome binary not found"
        );
        return;
    }

    let fixture = ServeFixture::new();
    let runs = fixture.runs_dir();
    let run_id = "4783aaaaaaaaaaaa";
    let manifest = base_manifest(run_id, 10_000, "completed");
    write_manifest(&runs.join(run_id), &manifest);

    let mut progress = String::new();
    for i in 1..=12 {
        progress.push_str(&format!(
            "{{\"type\":\"progress\",\"ts_ms\":{},\"kind\":\"heartbeat\",\"summary\":\"running {i}s; last output 30s ago\"}}\n",
            10_000 + i * 1_000
        ));
    }
    progress.push_str(
        "{\"type\":\"progress\",\"ts_ms\":25000,\"kind\":\"heartbeat\",\"summary\":\"running 13s; last output 1s ago\"}\n",
    );
    progress.push_str(
        "{\"type\":\"progress\",\"ts_ms\":26000,\"kind\":\"heartbeat\",\"summary\":\"running 14s; last output 1s ago\"}\n",
    );
    progress.push_str(
        "{\"type\":\"progress\",\"ts_ms\":27000,\"kind\":\"text\",\"summary\":\"keep me\"}\n",
    );
    progress.push_str(
        "{\"type\":\"progress\",\"ts_ms\":28000,\"kind\":\"heartbeat\",\"summary\":\"running 15s; last output 0s ago\"}\n",
    );
    fs::write(runs.join(run_id).join("progress.jsonl"), progress).expect("write progress");
    write_event_line(
        &fixture,
        1,
        23_000,
        "activity",
        "activity",
        Some("cargo test"),
        run_id,
    );
    write_event_line(
        &fixture,
        2,
        24_000,
        "agent",
        "stalled",
        Some("no runner output for 600s"),
        run_id,
    );

    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");
    wait_for_runs_open(&mut session);

    let mut rows: Vec<Value> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(150));
        if let Ok(val) = session.cdp.eval(
            "Array.from(document.querySelectorAll('#runs-stream li:not([hidden])')).map(li => ({ \
                kind: li.querySelector('.runs-stream-kind')?.textContent || '', \
                text: li.querySelector('.runs-stream-text')?.textContent || '' \
            }))",
        ) && let Some(arr) = val.as_array()
            && arr.len() == 6
            && arr
                .first()
                .and_then(|row| row.get("kind"))
                .and_then(|v| v.as_str())
                == Some("heartbeat ×12")
        {
            rows = arr.clone();
            break;
        }
    }
    assert_eq!(
        rows.len(),
        6,
        "expected six visible stream rows, got {rows:?}"
    );
    let cell = |row: &Value, key: &str| -> String {
        row.get(key)
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .to_owned()
    };
    assert_eq!(cell(&rows[0], "kind"), "heartbeat ×12");
    assert_eq!(cell(&rows[0], "text"), "running 12s; last output 30s ago");
    assert_eq!(cell(&rows[1], "kind"), "activity");
    assert_eq!(cell(&rows[1], "text"), "cargo test");
    assert_eq!(cell(&rows[2], "kind"), "Stalled");
    assert_eq!(cell(&rows[2], "text"), "no runner output for 600s");
    assert_eq!(cell(&rows[3], "kind"), "heartbeat ×2");
    assert_eq!(cell(&rows[3], "text"), "running 14s; last output 1s ago");
    assert_eq!(cell(&rows[4], "kind"), "text");
    assert_eq!(cell(&rows[4], "text"), "keep me");
    assert_eq!(cell(&rows[5], "kind"), "heartbeat");
    assert_eq!(cell(&rows[5], "text"), "running 15s; last output 0s ago");
    assert!(
        rows.iter().all(|row| cell(row, "kind") != "heartbeat ×1"),
        "a single heartbeat must not show ×1: {rows:?}"
    );
}
