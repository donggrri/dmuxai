//! Browser test for Runs detail Changes section (SPEC-run-diff-artifact TC-4307).

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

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
        "completed_at_ms": created_at_ms + 100,
        "duration_ms": 100,
        "requested_runner": "codex",
        "resolved_runner": "codex",
        "requested_model": null,
        "resolved_model": null,
        "dmuxai_version": "0.0.0",
        "build_commit": null,
        "pid": null,
        "dmuxai_exit_code": 0,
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

fn select_run(session: &mut ChromeSession, run_id: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(exists) = session.cdp.eval(&format!(
            "!!document.querySelector('[data-run-id=\"{run_id}\"]')"
        )) && exists.as_bool() == Some(true)
        {
            session
                .cdp
                .eval(&format!(
                    "(() => {{ const r = document.querySelector('[data-run-id=\"{run_id}\"]'); if (r) {{ r.click(); }} }})()"
                ))
                .expect("click row");
            return;
        }
    }
    panic!("run row {run_id} did not appear");
}

fn wait_for_changes_section(session: &mut ChromeSession) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(visible) = session.cdp.eval(
            "(() => { const s = document.querySelector('#runs-changes-section'); return !!(s && !s.hidden); })()",
        ) && visible.as_bool() == Some(true)
        {
            return;
        }
    }
    panic!("timed out waiting for Changes section");
}

// TC-4307 / UX-4307: Runs detail Changes section and patch viewer in headless Chrome.
#[test]
#[ignore = "headless Chrome; follows tests/web_runs_view.rs patterns"]
fn tc_4307_runs_detail_changes_section_in_headless_chrome() {
    let chrome_bin = find_chrome_binary();
    if chrome_bin.is_none() {
        println!("skipping tc_4307: chrome binary not found");
        return;
    }

    let fixture = ServeFixture::new();
    let runs = fixture.runs_dir();
    fs::create_dir_all(&runs).expect("runs root");

    let diff_run_id = "aaaaaaaaaaaaaaaa";
    let mut manifest = base_manifest(diff_run_id, 1_000, "completed");
    manifest["diff"] = json!({
        "start_tree": "abc123",
        "end_tree": "def456",
        "files": 2,
        "insertions": 3,
        "deletions": 1,
        "file_list": [
            {
                "path": "alpha.rs",
                "status": "modified",
                "insertions": 2,
                "deletions": 1,
                "binary": false
            },
            {
                "path": "beta.rs",
                "status": "added",
                "insertions": 1,
                "deletions": 0,
                "binary": false
            }
        ],
        "patch_bytes": 64
    });
    let diff_dir = runs.join(diff_run_id);
    write_manifest(&diff_dir, &manifest);
    fs::write(
        diff_dir.join("diff.patch"),
        "@@ TC4307_PATCH_MARKER @@\n+added line\n",
    )
    .expect("patch file");

    let skip_run_id = "bbbbbbbbbbbbbbbb";
    let mut skip_manifest = base_manifest(skip_run_id, 2_000, "completed");
    skip_manifest["diff"] = json!({
        "skipped_reason": "not_git"
    });
    write_manifest(&runs.join(skip_run_id), &skip_manifest);

    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");
    wait_for_runs_open(&mut session);
    select_run(&mut session, diff_run_id);
    wait_for_changes_section(&mut session);

    let summary = session
        .cdp
        .eval("document.querySelector('#runs-changes-summary') && document.querySelector('#runs-changes-summary').innerText")
        .expect("summary")
        .as_str()
        .unwrap_or("")
        .to_owned();
    assert_eq!(summary, "2 files, +3 -1");

    let files_text = session
        .cdp
        .eval("document.querySelector('#runs-changes-files') && document.querySelector('#runs-changes-files').innerText")
        .expect("files")
        .as_str()
        .unwrap_or("")
        .to_owned();
    assert!(files_text.contains("alpha.rs"), "files list: {files_text}");
    assert!(files_text.contains("beta.rs"), "files list: {files_text}");

    session
        .cdp
        .eval("(() => { const b = document.querySelector('#runs-view-patch'); if (b) { b.click(); } })()")
        .expect("view patch");

    let mut patch_visible = false;
    let patch_deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < patch_deadline {
        std::thread::sleep(Duration::from_millis(150));
        if let Ok(text) = session.cdp.eval(
            "document.querySelector('#runs-patch-pre') && document.querySelector('#runs-patch-pre').innerText",
        ) {
            let t = text.as_str().unwrap_or("");
            if t.contains("TC4307_PATCH_MARKER") {
                patch_visible = true;
                break;
            }
        }
    }
    assert!(
        patch_visible,
        "patch pre must contain a line from diff.patch"
    );

    select_run(&mut session, skip_run_id);
    wait_for_changes_section(&mut session);

    let skip_summary = session
        .cdp
        .eval("document.querySelector('#runs-changes-summary') && document.querySelector('#runs-changes-summary').innerText")
        .expect("skip summary")
        .as_str()
        .unwrap_or("")
        .to_owned();
    assert_eq!(skip_summary, "Skipped: not_git");

    let skip_files = session
        .cdp
        .eval("document.querySelector('#runs-changes-files') && document.querySelector('#runs-changes-files').innerText")
        .expect("skip files")
        .as_str()
        .unwrap_or("")
        .to_owned();
    assert!(
        skip_files.trim().is_empty(),
        "skipped diff must not list files: {skip_files:?}"
    );
}
