//! Browser tests for SPEC-dashboard-tab-trim (FR-2822, FR-2824, FR-2825, FR-2828),
//! SPEC-dashboard-settings-sidebar (FR-4320–FR-4324, FR-4326, FR-4580–FR-4584) and
//! SPEC-chat-toolbar-move (FR-4330, FR-4331, FR-4333).
//! Needs Chrome/Chromium (and python Playwright for the TC-433x tests), so the
//! tests are `#[ignore]`d. Every wait is bounded.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[cfg(unix)]
mod common;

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
    fn new_with_config(config: &str) -> Self {
        Self::launch(config, false)
    }

    /// Writable `dmuxai --web`. TC-4581 needs it: view-only `serve` never opens
    /// the command palette, so Ctrl+K cannot be checked there.
    fn web() -> Self {
        Self::launch("", true)
    }

    fn launch(config: &str, web: bool) -> Self {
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
        if !config.is_empty() {
            fs::write(ws_path.join("dmuxai.toml"), config).expect("dmuxai.toml");
        }

        let mut cmd = Command::new(env!("CARGO_BIN_EXE_dmuxai"));
        if web {
            cmd.args(["--web", "-C"])
                .arg(&ws_path)
                .args(["--port", "0"]);
        } else {
            cmd.args(["serve", "--port", "0"]).current_dir(&ws_path);
        }
        let mut child = cmd
            .env_remove("DMUXAI_WORKSPACE")
            .env("XDG_DATA_HOME", &data_home)
            .env("XDG_STATE_HOME", &state_home)
            .env("XDG_CONFIG_HOME", &cfg_home)
            .env("HOME", &home)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn dmuxai");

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

    fn dispatch_mouse_click(&mut self, x: f64, y: f64) -> Result<(), String> {
        for event_type in ["mousePressed", "mouseReleased"] {
            self.msg_id += 1;
            let id = self.msg_id;
            let msg = serde_json::json!({
                "id": id,
                "method": "Input.dispatchMouseEvent",
                "params": {
                    "type": event_type,
                    "x": x,
                    "y": y,
                    "buttons": 1,
                    "button": "left",
                    "clickCount": 1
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
                        if text.contains(&target_str) {
                            break;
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
        }
        Ok(())
    }
}

struct ChromeSession {
    _user_data_dir: tempfile::TempDir,
    _chrome: ChildGuard,
    cdp: CdpClient,
}

fn open_dashboard_in_chrome(url: &str) -> Option<ChromeSession> {
    open_dashboard_in_chrome_sized(url, 1280, 800)
}

fn open_dashboard_in_chrome_sized(url: &str, width: u32, height: u32) -> Option<ChromeSession> {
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
            &format!("--window-size={width},{height}"),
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

fn wait_for_truthy(session: &mut ChromeSession, expr: &str, what: &str, secs: u64) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(v) = session.cdp.eval(expr)
            && v.as_bool() == Some(true)
        {
            return;
        }
    }
    panic!("timed out waiting for {what}");
}

fn click_until_truthy(
    session: &mut ChromeSession,
    click_js: &str,
    cond_js: &str,
    what: &str,
    secs: u64,
) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        let _ = session.cdp.eval(click_js);
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(v) = session.cdp.eval(cond_js)
            && v.as_bool() == Some(true)
        {
            return;
        }
    }
    panic!("timed out waiting for {what}");
}

// TC-2825 / FR-2825: Reset layout restores the snapshot accent and the sidebar
// width and open/closed defaults (the same as double-clicking each handle).
#[test]
#[ignore]
fn tc_2825_reset_layout() {
    let chrome_bin = find_chrome_binary();
    if chrome_bin.is_none() {
        println!("skipping tc_2825_reset_layout: chrome binary not found");
        return;
    }

    let fixture = ServeFixture::new_with_config("[web]\naccent = \"#3366ff\"\n");
    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");

    wait_for_truthy(
        &mut session,
        "!!document.getElementById('accent-reset')",
        "top bar reset button",
        10,
    );
    // The configured accent arrives with the snapshot.
    wait_for_truthy(
        &mut session,
        "getComputedStyle(document.documentElement).getPropertyValue('--accent').trim() === '#3366ff'",
        "snapshot accent applied",
        10,
    );

    // Change accent and sidebar layout away from defaults (persist width via
    // storage so reload picks it up; CDP synthetic drags are unreliable).
    session
        .cdp
        .eval("setAccentChoice('#ff0000')")
        .expect("set accent");
    session
        .cdp
        .eval(
            "(() => { localStorage.setItem('dmuxai.sidebar.width.left', '480'); location.reload(); })()",
        )
        .expect("persist wider left sidebar");
    wait_for_truthy(
        &mut session,
        "!!document.getElementById('accent-reset')",
        "dashboard after reload",
        15,
    );
    wait_for_truthy(
        &mut session,
        "document.body.classList.contains('left-sidebar-open')",
        "sessions sidebar open after reload",
        10,
    );
    click_until_truthy(
        &mut session,
        "(() => { if (document.body.classList.contains('left-sidebar-open')) document.getElementById('sessions-close').click(); })()",
        "!document.body.classList.contains('left-sidebar-open')",
        "sessions sidebar closed",
        20,
    );
    click_until_truthy(
        &mut session,
        "(() => { if (!document.body.classList.contains('sidebar-open')) document.getElementById('workspace-toggle').click(); })()",
        "document.body.classList.contains('sidebar-open')",
        "files sidebar open",
        20,
    );
    wait_for_truthy(
        &mut session,
        "(() => { const v = getComputedStyle(document.documentElement).getPropertyValue('--left-sidebar-width').trim(); \
           return v !== '320px' && !document.body.classList.contains('left-sidebar-open') && document.body.classList.contains('sidebar-open'); })()",
        "layout changed away from defaults",
        10,
    );
    wait_for_truthy(
        &mut session,
        "getComputedStyle(document.documentElement).getPropertyValue('--accent').trim() === '#ff0000'",
        "override accent applied",
        5,
    );

    // Reset layout lives in Settings > General (FR-4324).
    click_until_truthy(
        &mut session,
        "(() => { if (!document.body.classList.contains('left-sidebar-open')) document.getElementById('sessions-toggle').click(); \
           const s = document.getElementById('settings'); if (s && s.hidden) document.getElementById('settings-toggle').click(); \
           const g = document.getElementById('settings-tab-general'); if (g) g.click(); })()",
        "(() => { const b = document.getElementById('accent-reset'); return !!b && b.offsetParent !== null; })()",
        "Settings General with Reset layout",
        20,
    );
    click_until_truthy(
        &mut session,
        "(() => { const b = document.getElementById('accent-reset'); if (b) b.click(); })()",
        "(() => localStorage.getItem('dmuxai.accent') === null && getComputedStyle(document.documentElement).getPropertyValue('--accent').trim() === '#3366ff')()",
        "accent reset",
        20,
    );

    // Accent back to the configured (snapshot) accent...
    // ...sidebar widths and open/closed back to the defaults.
    wait_for_truthy(
        &mut session,
        "(() => { const l = getComputedStyle(document.documentElement).getPropertyValue('--left-sidebar-width').trim(); \
           const r = getComputedStyle(document.documentElement).getPropertyValue('--right-sidebar-width').trim(); \
           return l === '320px' && r === '320px' \
             && document.body.classList.contains('left-sidebar-open') \
             && !document.body.classList.contains('sidebar-open'); })()",
        "layout reset",
        10,
    );
    let stored = session
        .cdp
        .eval("localStorage.getItem('dmuxai.sidebar.width.left')")
        .expect("stored left width");
    assert!(
        stored.is_null(),
        "stored left width must be cleared after reset"
    );
}

const TC_2828_TAIL: &str = "__TC2828_SECRET_TAIL_BEYOND_PREVIEW__";

fn tc_2828_full_prompt() -> String {
    let mut full = "Current rules prefix for TC-2828.".to_string();
    while full.len() < 240 {
        full.push('x');
    }
    full.push_str(TC_2828_TAIL);
    full
}

// TC-2828 / FR-2828: configured prompt shows preview in placeholder, not value.
#[test]
#[ignore]
fn tc_2828_system_prompt_preview_placeholder() {
    let chrome_bin = find_chrome_binary();
    if chrome_bin.is_none() {
        println!("skipping tc_2828_system_prompt_preview_placeholder: chrome binary not found");
        return;
    }

    let full_prompt = tc_2828_full_prompt();
    let preview_200: String = full_prompt.chars().take(200).collect();
    let escaped = full_prompt.replace('\\', "\\\\").replace('\"', "\\\"");
    let config = format!("[runners.codex]\nsystem_prompt = \"{escaped}\"\n");
    let fixture = ServeFixture::new_with_config(&config);
    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");

    click_until_truthy(
        &mut session,
        "(() => { const s = document.getElementById('settings'); if (s && s.hidden) document.getElementById('settings-toggle').click(); const b = document.getElementById('agent-prompts-toggle'); if (b) b.click(); })()",
        "(() => { const p = document.getElementById('agent-prompts-popover'); return !!p && !p.hidden; })()",
        "system prompts popover",
        20,
    );
    wait_for_truthy(
        &mut session,
        "!!document.querySelector('.agent-prompt-row[data-runner=\"codex\"][data-set=\"true\"]')",
        "codex prompt row",
        15,
    );

    let value = session
        .cdp
        .eval("document.querySelector('.agent-prompt-row[data-runner=\"codex\"] textarea').value")
        .expect("textarea value");
    assert_eq!(value.as_str().unwrap_or(""), "", "textarea must stay empty");

    let placeholder = session
        .cdp
        .eval(
            "document.querySelector('.agent-prompt-row[data-runner=\"codex\"] textarea').placeholder",
        )
        .expect("textarea placeholder");
    let ph = placeholder.as_str().unwrap_or("");
    assert!(
        ph.contains("Current:"),
        "placeholder must show Current: prefix, got {ph:?}"
    );
    assert!(
        ph.contains(&preview_200),
        "placeholder must include API preview, got {ph:?}"
    );

    let preview_in_dom = session
        .cdp
        .eval(
            "document.querySelector('.agent-prompt-row[data-runner=\"codex\"] .agent-prompt-preview').textContent",
        )
        .expect("preview span");
    assert_eq!(
        preview_in_dom.as_str().unwrap_or(""),
        preview_200,
        "preview field matches truncated prompt"
    );
    let tail_in_dom = session
        .cdp
        .eval(&format!(
            "(() => {{ const row = document.querySelector('.agent-prompt-row[data-runner=\"codex\"]'); \
              const pop = document.getElementById('agent-prompts-popover'); \
              const hay = (row && row.innerText ? row.innerText : '') + (pop && pop.innerText ? pop.innerText : ''); \
              return hay.includes({tail:?}); }})()",
            tail = TC_2828_TAIL
        ))
        .expect("tail dom scan");
    assert_eq!(
        tail_in_dom.as_bool(),
        Some(false),
        "full prompt tail must not appear in the System prompts UI"
    );
}

// TC-2822 / FR-2822: Workspace opens the sidebar with Files/To-dos tabs and badge.
#[test]
#[ignore]
fn tc_2822_workspace_button() {
    let chrome_bin = find_chrome_binary();
    if chrome_bin.is_none() {
        println!("skipping tc_2822_workspace_button: chrome binary not found");
        return;
    }

    let workspace = tempfile::tempdir().expect("temp workspace");
    let ws = workspace.path();
    let data_home = ws.join("data");
    let state_home = ws.join("state");
    let cfg_home = ws.join("cfg");
    let home = ws.join("home");
    for dir in [&data_home, &state_home, &cfg_home, &home] {
        fs::create_dir_all(dir).expect("dir");
    }
    fs::create_dir_all(ws.join(".dmuxai")).expect(".dmuxai");
    fs::write(ws.join(".dmuxai/events.jsonl"), "").expect("events");
    for title in ["Alpha todo", "Beta todo"] {
        let status = Command::new(env!("CARGO_BIN_EXE_dmuxai"))
            .args(["todo", "add", title])
            .current_dir(ws)
            .env("HOME", &home)
            .env("XDG_DATA_HOME", &data_home)
            .env("XDG_STATE_HOME", &state_home)
            .env("XDG_CONFIG_HOME", &cfg_home)
            .env_remove("DMUXAI_WORKSPACE")
            .stdout(std::process::Stdio::null())
            .status()
            .expect("todo add");
        assert!(status.success());
    }

    let mut child = Command::new(env!("CARGO_BIN_EXE_dmuxai"))
        .args(["serve", "--port", "0"])
        .current_dir(ws)
        .env_remove("DMUXAI_WORKSPACE")
        .env("XDG_DATA_HOME", &data_home)
        .env("XDG_STATE_HOME", &state_home)
        .env("XDG_CONFIG_HOME", &cfg_home)
        .env("HOME", &home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn serve");
    let stdout = child.stdout.take().expect("stdout");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        let _ = tx.send(line);
    });
    let first_line = rx.recv_timeout(Duration::from_secs(20)).expect("url line");
    let dashboard_url = first_line
        .trim()
        .strip_prefix("dmuxai dashboard: ")
        .unwrap()
        .to_string();
    let _serve_guard = ChildGuard(Some(child));

    let mut session = open_dashboard_in_chrome(&dashboard_url).expect("open chrome");
    wait_for_truthy(
        &mut session,
        "document.getElementById('todos-count').textContent === '2'",
        "todo badge",
        20,
    );

    click_until_truthy(
        &mut session,
        "(() => { const s = document.getElementById('sidebar'); if (s && !s.classList.contains('open')) document.getElementById('workspace-toggle').click(); })()",
        "document.getElementById('sidebar').classList.contains('open')",
        "sidebar open",
        20,
    );
    wait_for_truthy(
        &mut session,
        "!!document.getElementById('tab-files') && !!document.getElementById('tab-todos')",
        "sidebar tabs",
        5,
    );
    let label = session
        .cdp
        .eval("document.getElementById('workspace-toggle').getAttribute('aria-label')")
        .expect("label");
    assert_eq!(
        label.as_str(),
        Some("Workspace, 2 open to-dos"),
        "badge in accessible name"
    );
}

// TC-2824 / FR-2824 / OQ-2820: Chat "Open in Graph" and plan-awaiting-approval
// auto-open target Runs (selecting the matching run) when the graph belongs to
// a headless run in Runs, and open the large Graph view otherwise (and always
// under --web for plan approvals).
#[test]
#[ignore]
fn tc_2824_open_in_graph_retarget() {
    let chrome_bin = find_chrome_binary();
    if chrome_bin.is_none() {
        println!("skipping tc_2824_open_in_graph_retarget: chrome binary not found");
        return;
    }

    let fixture = ServeFixture::new_with_config("");
    let runs = fixture.runs_dir();
    let run_id = "cccccccccccccccc";
    let headless_graph_id = "headless-g-2824";
    let plain_graph_id = "chat-g-2824";

    // Write a headless run manifest linked to `headless_graph_id` and its graph file.
    fs::create_dir_all(runs.join(run_id)).expect("run dir");
    let manifest = serde_json::json!({
        "schema_version": 1,
        "run_id": run_id,
        "origin": "cli_headless",
        "status": "completed",
        "created_at_ms": 1_700_000_000_000u64,
        "completed_at_ms": 1_700_000_001_000u64,
        "duration_ms": 1_000u64,
        "requested_runner": "codex",
        "resolved_runner": "codex",
        "requested_model": "composer-2.5",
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
            "graph_id": headless_graph_id,
            "node_id": null,
            "attempt_index": null
        },
        "diagnostics": { "stderr_bytes": 0, "tail_sample": null },
        "end_summary": null
    });
    fs::write(
        runs.join(run_id).join("manifest.json"),
        serde_json::to_vec_pretty(&manifest).expect("manifest"),
    )
    .expect("write manifest");

    let graphs = fixture.workspace.join(".dmuxai").join("graphs");
    fs::create_dir_all(&graphs).expect("graphs dir");
    let graph_file = serde_json::json!({
        "plan": {
            "schema": "dmuxai.graph/v1",
            "id": headless_graph_id,
            "orchestrator_model": "gpt-4o",
            "user_prompt": "headless 2824",
            "limits": { "max_parallel": 2, "max_retries": 2 },
            "nodes": [{
                "id": "step1", "role": "plan", "job": "plan task",
                "runner": "codex", "model_id": "m", "skill": null,
                "requires_gate": false, "status": "completed", "attempt": 1
            }],
            "edges": []
        },
        "conversation_id": "conv-2824",
        "phase": "completed",
        "waiting_gate_node": null
    });
    fs::write(
        graphs.join(format!("{headless_graph_id}.json")),
        serde_json::to_vec_pretty(&graph_file).expect("graph file"),
    )
    .expect("write graph file");

    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");
    wait_for_truthy(
        &mut session,
        "typeof applySnapshot === 'function' && snapshot !== null && document.getElementById('runs').classList.contains('open')",
        "dashboard ready with initial runs default",
        15,
    );

    let make_snap =
        |source: &str, graph_id: &str, phase: &str, rev: u64, approval_rev: Option<u64>| {
            let approval = approval_rev.map(|r| {
                serde_json::json!({
                    "rev": r,
                    "prompt": "approve?",
                    "plan_hash": "cafebabe"
                })
            });
            serde_json::json!({
                "schema": "dmuxai.dashboard/v1",
                "revision": rev,
                "generated_at_ms": 1_700_000_002_000u64,
                "source": source,
                "workspace": fixture.workspace.display().to_string(),
                "agents": [],
                "graph": {
                    "id": graph_id,
                    "phase": phase,
                    "orchestrator_model": "gpt-4o",
                    "user_prompt": "test prompt",
                    "approval": approval,
                    "nodes": [{
                        "id": "step1", "role": "plan", "job": "plan task",
                        "runner": "codex", "model_id": "m", "status": "completed", "attempt": 1
                    }],
                    "edges": []
                },
                "session": {
                    "conversation_id": "c-2824",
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
                        "id": "c-2824:0",
                        "role": "user",
                        "agent": null,
                        "content": "hello",
                        "streaming": false
                    }]
                }
            })
        };

    // 1. Non-headless graph "Open in Graph" opens the large Graph view.
    click_until_truthy(
        &mut session,
        "(() => { const s = document.getElementById('session'); if (s && s.hidden) document.getElementById('chat-toggle').click(); })()",
        "(() => { const s = document.getElementById('session'); return !!s && !s.hidden; })()",
        "chat view open",
        20,
    );
    let snap1 = serde_json::to_string(&make_snap("files", plain_graph_id, "completed", 10, None))
        .expect("snap1");
    session
        .cdp
        .eval(&format!("applySnapshot({snap1})"))
        .expect("apply snap1");
    click_until_truthy(
        &mut session,
        &format!(
            "(() => {{ const b = document.querySelector('.chat-aux-open-run[data-run-id=\"{plain_graph_id}\"]'); if (b) b.click(); }})()"
        ),
        "(() => { const g = document.getElementById('graph'); return !!(g && !g.hidden && g.classList.contains('open')); })()",
        "large Graph view opens for non-headless graph",
        20,
    );

    // 2. Headless-run graph "Open in Graph" opens Runs and selects that run.
    session
        .cdp
        .eval("document.getElementById('chat-toggle').click()")
        .expect("back to chat");
    let snap2 = serde_json::to_string(&make_snap(
        "files",
        headless_graph_id,
        "completed",
        11,
        None,
    ))
    .expect("snap2");
    session
        .cdp
        .eval(&format!("applySnapshot({snap2})"))
        .expect("apply snap2");
    click_until_truthy(
        &mut session,
        &format!(
            "(() => {{ const b = document.querySelector('.chat-aux-open-run[data-run-id=\"{headless_graph_id}\"]'); if (b) b.click(); }})()"
        ),
        &format!(
            "(() => {{ \
                const r = document.getElementById('runs'); \
                const sel = document.querySelector('.runs-row-selected'); \
                const btn = document.getElementById('runs-full-graph'); \
                return !!(r && !r.hidden && r.classList.contains('open') \
                    && sel && sel.getAttribute('data-run-id') === '{run_id}' \
                    && btn && !btn.hidden); \
            }})()"
        ),
        "Runs opens and selects headless run with Full graph button",
        20,
    );

    // 3. OQ-2820: Under --web (source !== 'files'), pending plan auto-open still
    // opens the large Graph view with approval controls even if graph_id matches a run.
    session
        .cdp
        .eval("document.getElementById('chat-toggle').click()")
        .expect("back to chat for web approval");
    let snap3 = serde_json::to_string(&make_snap(
        "tui",
        headless_graph_id,
        "awaiting_approval",
        12,
        Some(1),
    ))
    .expect("snap3");
    session
        .cdp
        .eval(&format!("applySnapshot({snap3})"))
        .expect("apply snap3");
    wait_for_truthy(
        &mut session,
        "(() => { \
            const g = document.getElementById('graph'); \
            const ap = document.getElementById('graph-approval'); \
            return !!(g && !g.hidden && g.classList.contains('open') && ap && !ap.hidden); \
        })()",
        "large Graph view with approval controls opens under --web",
        10,
    );

    // 4. Under serve (source === 'files'), pending plan auto-open for a headless
    // run's graph selects that run in Runs instead.
    session
        .cdp
        .eval("document.getElementById('chat-toggle').click()")
        .expect("back to chat for serve approval");
    let snap4 = serde_json::to_string(&make_snap(
        "files",
        headless_graph_id,
        "awaiting_approval",
        13,
        Some(2),
    ))
    .expect("snap4");
    session
        .cdp
        .eval(&format!("applySnapshot({snap4})"))
        .expect("apply snap4");
    wait_for_truthy(
        &mut session,
        &format!(
            "(() => {{ \
                const r = document.getElementById('runs'); \
                const sel = document.querySelector('.runs-row-selected'); \
                return !!(r && !r.hidden && r.classList.contains('open') \
                    && sel && sel.getAttribute('data-run-id') === '{run_id}'); \
            }})()"
        ),
        "Runs opens and selects headless run on serve approval auto-open",
        10,
    );
}

fn eval_json(session: &mut ChromeSession, expr: &str) -> serde_json::Value {
    session
        .cdp
        .eval(expr)
        .unwrap_or_else(|e| panic!("eval {expr}: {e}"))
}

/// Clicks a button with a real pointer event at its center, after checking the
/// point hits it (not covered, not inert).
fn pointer_click(session: &mut ChromeSession, id: &str) {
    let probe = eval_json(
        session,
        &format!(
            "(() => {{ const b = document.getElementById('{id}'); const r = b.getBoundingClientRect(); \
               const x = r.left + r.width / 2, y = r.top + r.height / 2; \
               const hit = document.elementFromPoint(x, y); \
               return {{ x, y, hits: !!hit && !!hit.closest && hit.closest('button') === b }}; }})()"
        ),
    );
    assert_eq!(probe["hits"], true, "pointer reaches #{id}: {probe}");
    session
        .cdp
        .dispatch_mouse_click(
            probe["x"].as_f64().expect("x"),
            probe["y"].as_f64().expect("y"),
        )
        .expect("pointer click");
}

fn open_settings_view(session: &mut ChromeSession) {
    click_until_truthy(
        session,
        "(() => { const s = document.getElementById('settings'); if (s && s.hidden) document.getElementById('settings-toggle').click(); })()",
        "(() => { const s = document.getElementById('settings'); return !!s && !s.hidden && s.classList.contains('open'); })()",
        "Settings view open",
        20,
    );
}

// TC-4320 / FR-4320 amended by FR-4580: the top bar holds the brand, the
// sidebar toggle and Workspace. Settings and the status strip are not in it.
#[test]
#[ignore]
fn tc_4320_top_bar_has_sidebar_workspace_settings() {
    if find_chrome_binary().is_none() {
        println!(
            "skipping tc_4320_top_bar_has_sidebar_workspace_settings: chrome binary not found"
        );
        return;
    }
    let fixture = ServeFixture::new_with_config("");
    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");
    wait_for_truthy(
        &mut session,
        "typeof applySnapshot === 'function' && snapshot !== null",
        "dashboard ready",
        15,
    );

    let top = eval_json(
        &mut session,
        "(() => { const q = id => document.getElementById(id); \
           const header = document.querySelector('header.top'); \
           const s = q('sessions-toggle'), w = q('workspace-toggle'); \
           const brand = header.querySelector('h1.brand'); \
           return { \
             ids: [...header.querySelectorAll('nav.top-views > *')].map(e => e.id), \
             brand: brand ? brand.textContent.replace(/\\s+/g, ' ').trim() : '', \
             sidebar_text: s.textContent.trim(), sidebar_label: s.getAttribute('aria-label'), \
             sidebar_expanded: s.getAttribute('aria-expanded'), \
             workspace_label: w.getAttribute('aria-label'), \
             settings_in_header: !!header.querySelector('#settings-toggle'), \
             status_in_header: !!header.querySelector('#status') || !!header.querySelector('#run-status'), \
             more: !!q('more-toggle') || !!q('more-menu') \
           }; })()",
    );
    assert_eq!(
        top["ids"],
        serde_json::json!(["sessions-toggle", "workspace-toggle"]),
        "{top}"
    );
    assert!(
        top["brand"].as_str().unwrap_or("").starts_with("DmuxAI"),
        "{top}"
    );
    assert_eq!(top["sidebar_text"], "☰", "{top}");
    assert_eq!(top["sidebar_label"], "Sidebar", "{top}");
    assert!(top["sidebar_expanded"].is_string(), "{top}");
    assert!(
        top["workspace_label"]
            .as_str()
            .unwrap_or("")
            .starts_with("Workspace, "),
        "{top}"
    );
    assert_eq!(top["settings_in_header"], false, "{top}");
    assert_eq!(top["status_in_header"], false, "{top}");
    assert_eq!(top["more"], false, "{top}");
}

// TC-4321 / FR-4321: the navigation sidebar lists Chat, Board, Graph, Runs,
// Diff, All projects above Sessions; each opens its view and is marked active.
#[test]
#[ignore]
fn tc_4321_sidebar_nav_opens_views() {
    if find_chrome_binary().is_none() {
        println!("skipping tc_4321_sidebar_nav_opens_views: chrome binary not found");
        return;
    }
    let fixture = ServeFixture::new_with_config("");
    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");
    wait_for_truthy(
        &mut session,
        "typeof applySnapshot === 'function' && snapshot !== null",
        "dashboard ready",
        15,
    );

    let nav = eval_json(
        &mut session,
        "(() => { const nav = document.querySelector('#sessions-sidebar nav.sidebar-nav'); \
           const heading = document.querySelector('#sessions-sidebar .sessions-heading'); \
           return { \
             label: nav.getAttribute('aria-label'), \
             sidebar_label: document.getElementById('sessions-sidebar').getAttribute('aria-label'), \
             ids: [...nav.querySelectorAll(':scope > button')].map(b => b.id), \
             graph_text: document.getElementById('graph-toggle').firstChild.textContent.trim(), \
             above_sessions: !!(nav.compareDocumentPosition(heading) & Node.DOCUMENT_POSITION_FOLLOWING), \
             list_below: !!document.querySelector('#sessions-sidebar #sessions-list') \
           }; })()",
    );
    assert_eq!(
        nav["ids"],
        serde_json::json!([
            "chat-toggle",
            "board-toggle",
            "graph-toggle",
            "runs-toggle",
            "diff-toggle",
            "all-projects-toggle"
        ]),
        "{nav}"
    );
    assert_eq!(nav["label"], "Dashboard views", "{nav}");
    assert_eq!(nav["sidebar_label"], "Navigation", "{nav}");
    assert_eq!(nav["graph_text"], "Graph", "{nav}");
    assert_eq!(nav["above_sessions"], true, "{nav}");
    assert_eq!(nav["list_below"], true, "{nav}");

    // Fresh storage at 1280px: the sidebar is open (FR-4322) and its buttons take clicks.
    wait_for_truthy(
        &mut session,
        "document.body.classList.contains('left-sidebar-open')",
        "navigation sidebar open",
        10,
    );
    std::thread::sleep(Duration::from_millis(400));
    for (toggle, panel) in [
        ("board-toggle", "board"),
        ("graph-toggle", "graph"),
        ("runs-toggle", "runs"),
        ("diff-toggle", "docs"),
        ("all-projects-toggle", "all-projects"),
    ] {
        // Start from Chat so every click opens (not toggles off) its view.
        session
            .cdp
            .eval("window.dmuxaiShowChat()")
            .expect("show chat");
        wait_for_truthy(
            &mut session,
            "document.getElementById('chat-toggle').classList.contains('active')",
            "chat active",
            5,
        );
        pointer_click(&mut session, toggle);
        wait_for_truthy(
            &mut session,
            &format!(
                "(() => {{ const p = document.getElementById('{panel}'); const b = document.getElementById('{toggle}'); \
                   const c = document.getElementById('chat-toggle'); \
                   return !p.hidden && p.classList.contains('open') && b.classList.contains('active') \
                     && b.getAttribute('aria-pressed') === 'true' && !c.classList.contains('active') \
                     && document.querySelectorAll('#sessions-sidebar .sidebar-nav-item.active').length === 1; }})()"
            ),
            &format!("{toggle} opens #{panel} and is active"),
            10,
        );
    }
    pointer_click(&mut session, "chat-toggle");
    wait_for_truthy(
        &mut session,
        "(() => { const c = document.getElementById('chat-toggle'); \
           return c.classList.contains('active') && c.getAttribute('aria-pressed') === 'true' \
             && !document.body.classList.contains('center-view-open'); })()",
        "Chat returns to the conversation and is active",
        10,
    );
}

// TC-4322 / FR-4322: with no stored state the navigation sidebar is open at
// 1280px and closed at 800px; a stored closed state wins; on narrow screens a
// nav pick closes the sidebar.
#[test]
#[ignore]
fn tc_4322_sidebar_default_open_on_wide_viewport() {
    if find_chrome_binary().is_none() {
        println!("skipping tc_4322_sidebar_default_open_on_wide_viewport: chrome binary not found");
        return;
    }
    let fixture = ServeFixture::new_with_config("");
    let ready = "typeof applySnapshot === 'function' && snapshot !== null";
    let open = "document.body.classList.contains('left-sidebar-open') \
        && document.getElementById('sessions-sidebar').classList.contains('open') \
        && document.getElementById('sessions-toggle').getAttribute('aria-expanded') === 'true'";
    let closed = "!document.body.classList.contains('left-sidebar-open') \
        && !document.getElementById('sessions-sidebar').classList.contains('open') \
        && document.getElementById('sessions-toggle').getAttribute('aria-expanded') === 'false'";

    // Wide, fresh profile: open.
    let mut wide =
        open_dashboard_in_chrome_sized(&fixture.dashboard_url, 1280, 800).expect("open chrome");
    wait_for_truthy(&mut wide, ready, "dashboard ready (wide)", 15);
    wait_for_truthy(&mut wide, open, "sidebar open at 1280px", 10);
    let stored = eval_json(
        &mut wide,
        "Object.keys(localStorage).filter(k => k.startsWith('dmuxai.sessions.pin.')).length",
    );
    assert_eq!(stored, 0, "default open stores nothing");

    // A stored closed state wins at 1280px after a reload.
    click_until_truthy(
        &mut wide,
        "(() => { if (document.body.classList.contains('left-sidebar-open')) document.getElementById('sessions-close').click(); })()",
        closed,
        "sidebar closed by the user",
        10,
    );
    wide.cdp.eval("location.reload()").expect("reload");
    std::thread::sleep(Duration::from_millis(500));
    wait_for_truthy(&mut wide, ready, "dashboard ready after reload", 15);
    wait_for_truthy(&mut wide, closed, "stored closed state wins", 10);
    std::thread::sleep(Duration::from_millis(1000));
    let still_closed = eval_json(&mut wide, &format!("(() => {closed})()"));
    assert_eq!(still_closed, true, "sidebar stays closed after reload");
    drop(wide);

    // Narrow, fresh profile: closed; a nav pick closes the opened overlay.
    let mut narrow =
        open_dashboard_in_chrome_sized(&fixture.dashboard_url, 800, 800).expect("open chrome");
    wait_for_truthy(&mut narrow, ready, "dashboard ready (narrow)", 15);
    wait_for_truthy(&mut narrow, closed, "sidebar closed at 800px", 10);
    std::thread::sleep(Duration::from_millis(500));
    let still_closed = eval_json(&mut narrow, &format!("(() => {closed})()"));
    assert_eq!(still_closed, true, "sidebar stays closed at 800px");
    narrow
        .cdp
        .eval("window.dmuxaiShowChat()")
        .expect("show chat");
    click_until_truthy(
        &mut narrow,
        "(() => { if (!document.body.classList.contains('left-sidebar-open')) document.getElementById('sessions-toggle').click(); })()",
        open,
        "sidebar opened by the toggle",
        10,
    );
    std::thread::sleep(Duration::from_millis(400));
    pointer_click(&mut narrow, "board-toggle");
    wait_for_truthy(
        &mut narrow,
        &format!(
            "(() => {{ const b = document.getElementById('board'); return !b.hidden && b.classList.contains('open') && ({closed}); }})()"
        ),
        "nav pick opens Board and closes the narrow sidebar",
        10,
    );
}

// TC-4323 / FR-4323, FR-4324: Settings opens the center view with ARIA tabs;
// General holds Theme, Accent and Reset layout; one panel at a time; the last
// tab survives a reload; Esc closes the view.
#[test]
#[ignore]
fn tc_4323_settings_view_tabs_and_general() {
    if find_chrome_binary().is_none() {
        println!("skipping tc_4323_settings_view_tabs_and_general: chrome binary not found");
        return;
    }
    let fixture = ServeFixture::new_with_config("");
    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");
    wait_for_truthy(
        &mut session,
        "typeof applySnapshot === 'function' && snapshot !== null",
        "dashboard ready",
        15,
    );
    open_settings_view(&mut session);

    let tabs_js = "(() => { const tabs = [...document.querySelectorAll('#settings [role=\"tablist\"] [role=\"tab\"]')]; \
        return { \
          names: tabs.map(t => t.firstChild.textContent.trim()), \
          ids: tabs.map(t => t.id), \
          selected: tabs.map(t => t.getAttribute('aria-selected')), \
          panels_ok: tabs.every(t => { const p = document.getElementById(t.getAttribute('aria-controls')); \
            return !!p && p.getAttribute('role') === 'tabpanel' && p.hidden === (t.getAttribute('aria-selected') !== 'true'); }), \
          shown: [...document.querySelectorAll('#settings [role=\"tabpanel\"]')].filter(p => !p.hidden).map(p => p.id), \
          stored: localStorage.getItem('dmuxai.settingsTab'), \
          view: sessionStorage.getItem('dmuxai.centerView') \
        }; })()";
    let first = eval_json(&mut session, tabs_js);
    assert_eq!(
        first["names"],
        serde_json::json!([
            "General",
            "Agent picks",
            "Runners",
            "Memory",
            "Skills",
            "System prompts"
        ]),
        "{first}"
    );
    assert_eq!(
        first["ids"],
        serde_json::json!([
            "settings-tab-general",
            "settings-tab-agent-picks",
            "runners-toggle",
            "memory-toggle",
            "skills-toggle",
            "agent-prompts-toggle"
        ]),
        "{first}"
    );
    assert_eq!(
        first["selected"][0], "true",
        "General is the default: {first}"
    );
    assert_eq!(first["panels_ok"], true, "{first}");
    assert_eq!(
        first["shown"],
        serde_json::json!(["settings-panel-general"]),
        "{first}"
    );
    assert_eq!(first["view"], "settings", "{first}");

    let general = eval_json(
        &mut session,
        "(() => { const p = document.getElementById('settings-panel-general'); \
           const inRow = id => !!p.querySelector('.settings-group .settings-row #' + id); \
           return { theme: inRow('theme-select'), accent: inRow('accent-picker'), reset: inRow('accent-reset'), \
             theme_label: !!p.querySelector('label[for=\"theme-select\"]') }; })()",
    );
    assert_eq!(
        general,
        serde_json::json!({"theme": true, "accent": true, "reset": true, "theme_label": true}),
        "{general}"
    );
    // Theme behaviour unchanged (FR-2825 / SPEC-theme-colors).
    session
        .cdp
        .eval(
            "(() => { const s = document.getElementById('theme-select'); s.value = 'light'; \
               s.dispatchEvent(new Event('change', { bubbles: true })); })()",
        )
        .expect("pick light theme");
    wait_for_truthy(
        &mut session,
        "document.documentElement.dataset.theme === 'light' && localStorage.getItem('dmuxai.theme') === 'light'",
        "theme applied from Settings",
        5,
    );

    pointer_click(&mut session, "skills-toggle");
    wait_for_truthy(
        &mut session,
        "!document.getElementById('skills-popover').hidden",
        "Skills panel shown",
        10,
    );
    let skills = eval_json(&mut session, tabs_js);
    assert_eq!(
        skills["selected"],
        serde_json::json!(["false", "false", "false", "false", "true", "false"]),
        "{skills}"
    );
    assert_eq!(
        skills["shown"],
        serde_json::json!(["settings-panel-skills"]),
        "{skills}"
    );
    assert_eq!(skills["panels_ok"], true, "{skills}");
    assert_eq!(skills["stored"], "skills", "{skills}");

    session.cdp.eval("location.reload()").expect("reload");
    std::thread::sleep(Duration::from_millis(500));
    wait_for_truthy(
        &mut session,
        "(() => { const s = document.getElementById('settings'); const t = document.getElementById('skills-toggle'); \
           return !!s && !s.hidden && t.getAttribute('aria-selected') === 'true' \
             && !document.getElementById('skills-popover').hidden; })()",
        "Settings reopens on the Skills tab after reload",
        15,
    );

    session
        .cdp
        .eval(
            "document.dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true}))",
        )
        .expect("esc");
    wait_for_truthy(
        &mut session,
        "(() => { const s = document.getElementById('settings'); \
           return s.hidden && document.getElementById('settings-toggle').getAttribute('aria-pressed') === 'false' \
             && document.getElementById('skills-popover').hidden; })()",
        "Esc closes Settings",
        5,
    );
}

// TC-4326 / FR-4326: Agent picks lists the saved dmuxai.askAgent.* keys and
// Clear removes one; empty state text.
#[test]
#[ignore]
fn tc_4326_agent_picks_list_and_clear() {
    if find_chrome_binary().is_none() {
        println!("skipping tc_4326_agent_picks_list_and_clear: chrome binary not found");
        return;
    }
    let fixture = ServeFixture::new_with_config("");
    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");
    wait_for_truthy(
        &mut session,
        "typeof applySnapshot === 'function' && snapshot !== null",
        "dashboard ready",
        15,
    );
    open_settings_view(&mut session);
    let rows_js = "(() => { const root = document.getElementById('settings-agent-picks'); \
        return { text: root.innerText.trim(), \
          rows: [...root.querySelectorAll('.agent-pick-row')].map(r => ({ \
            key: r.getAttribute('data-key'), \
            workspace: r.querySelector('.agent-pick-workspace').textContent, \
            agent: r.querySelector('.agent-pick-agent').textContent, \
            model: r.querySelector('.agent-pick-model').textContent, \
            clear: r.querySelector('button').textContent })) }; })()";

    click_until_truthy(
        &mut session,
        "document.getElementById('settings-tab-agent-picks').click()",
        "!document.getElementById('settings-panel-agent-picks').hidden",
        "Agent picks tab shown",
        10,
    );
    let empty = eval_json(&mut session, rows_js);
    assert_eq!(empty["text"], "No saved agent picks.", "{empty}");

    // Seed picks as board.js / md-viewer.js store them, then re-show the tab.
    session
        .cdp
        .eval(
            "(() => { localStorage.setItem('dmuxai.askAgent.demo', JSON.stringify({agent: 'codex', model: 'gpt-5'})); \
               localStorage.setItem('dmuxai.askAgent.other', JSON.stringify({agent: '', model: ''})); \
               localStorage.setItem('dmuxai.unrelated', 'x'); \
               document.getElementById('settings-tab-general').click(); \
               document.getElementById('settings-tab-agent-picks').click(); })()",
        )
        .expect("seed picks");
    let listed = eval_json(&mut session, rows_js);
    assert_eq!(
        listed["rows"],
        serde_json::json!([
            {"key": "dmuxai.askAgent.demo", "workspace": "demo", "agent": "codex", "model": "gpt-5", "clear": "Clear"},
            {"key": "dmuxai.askAgent.other", "workspace": "other", "agent": "Planner (default)", "model": "default", "clear": "Clear"}
        ]),
        "{listed}"
    );

    session
        .cdp
        .eval("document.querySelector('.agent-pick-row[data-key=\"dmuxai.askAgent.demo\"] button').click()")
        .expect("clear demo");
    let after = eval_json(
        &mut session,
        &format!(
            "(() => {{ const r = {rows_js}; r.demo = localStorage.getItem('dmuxai.askAgent.demo'); \
               r.other = localStorage.getItem('dmuxai.askAgent.other'); r.unrelated = localStorage.getItem('dmuxai.unrelated'); return r; }})()"
        ),
    );
    assert!(after["demo"].is_null(), "Clear removes the key: {after}");
    assert!(after["other"].is_string(), "other pick kept: {after}");
    assert_eq!(after["unrelated"], "x", "{after}");
    assert_eq!(after["rows"].as_array().map(Vec::len), Some(1), "{after}");

    session
        .cdp
        .eval("document.querySelector('.agent-pick-row button').click()")
        .expect("clear other");
    let cleared = eval_json(&mut session, rows_js);
    assert_eq!(cleared["text"], "No saved agent picks.", "{cleared}");
}

const SIDEBAR_OPEN: &str = "document.body.classList.contains('left-sidebar-open') \
    && document.getElementById('sessions-sidebar').classList.contains('open') \
    && document.getElementById('sessions-toggle').getAttribute('aria-expanded') === 'true'";

const SIDEBAR_CLOSED: &str = "!document.body.classList.contains('left-sidebar-open') \
    && !document.getElementById('sessions-sidebar').classList.contains('open') \
    && document.getElementById('sessions-toggle').getAttribute('aria-expanded') === 'false'";

fn dashboard_ready(session: &mut ChromeSession) {
    wait_for_truthy(
        session,
        "typeof applySnapshot === 'function' && snapshot !== null",
        "dashboard ready",
        15,
    );
}

fn wait_sidebar_settled(session: &mut ChromeSession) {
    wait_for_truthy(
        session,
        "(() => { const s = document.getElementById('sessions-sidebar'); \
           if (!s || !s.classList.contains('open')) return false; \
           const r = s.getBoundingClientRect(); \
           return r.width > 200 && r.left > -2 && r.left < 30 \
             && r.bottom > window.innerHeight - 8; })()",
        "sidebar settled open",
        10,
    );
}

fn controls_hit(session: &mut ChromeSession) -> serde_json::Value {
    eval_json(
        session,
        r#"(() => {
          const hit = (id) => {
            const b = document.getElementById(id);
            if (!b) return false;
            const r = b.getBoundingClientRect();
            if (r.width < 2 || r.height < 2) return false;
            const x = r.left + r.width / 2;
            const y = r.top + r.height / 2;
            if (x < 0 || y < 0 || x >= window.innerWidth || y >= window.innerHeight) return false;
            const el = document.elementFromPoint(x, y);
            return !!(el && (el === b || b.contains(el)));
          };
          return {
            sessions: hit('sessions-toggle'),
            workspace: hit('workspace-toggle'),
            settings: hit('settings-toggle'),
            status: hit('ws-info-toggle')
          };
        })()"#,
    )
}

fn assert_controls_hit(session: &mut ChromeSession) {
    let hit = controls_hit(session);
    assert_eq!(
        hit["sessions"], true,
        "header sidebar toggle covered: {hit}"
    );
    assert_eq!(hit["workspace"], true, "header Workspace covered: {hit}");
    assert_eq!(hit["settings"], true, "sidebar Settings covered: {hit}");
    assert_eq!(hit["status"], true, "sidebar status button covered: {hit}");
}

fn open_layout_card(session: &mut ChromeSession) {
    pointer_click(session, "board-toggle");
    wait_for_truthy(
        session,
        &format!(
            "(() => {{ const b = document.getElementById('board'); \
               return !!b && !b.hidden && ({SIDEBAR_OPEN}); }})()"
        ),
        "Board open and sidebar pinned",
        10,
    );
    click_until_truthy(
        session,
        "(() => { const t = document.querySelector('.board-card .board-card-title'); if (t) t.click(); })()",
        "(() => { const t = document.getElementById('board-drawer-title'); \
           const w = document.getElementById('board-drawer-wrap'); \
           return !!t && t.getBoundingClientRect().width > 0 && !!w && !w.hidden \
             && w.classList.contains('open'); })()",
        "board card modal",
        15,
    );
}

fn modal_above_sidebar(session: &mut ChromeSession) -> serde_json::Value {
    eval_json(
        session,
        r#"(() => {
          const side = document.getElementById('sessions-sidebar').getBoundingClientRect();
          const title = document.getElementById('board-drawer-title');
          const tr = title.getBoundingClientRect();
          const hit = document.elementFromPoint(tr.left + tr.width / 2, tr.top + tr.height / 2);
          const inModal = !!(hit && hit.closest && hit.closest('#board-drawer'));
          return {
            inModal,
            overlap: tr.left < side.right - 4,
            sidebar: document.body.classList.contains('left-sidebar-open'),
            hit: hit ? (hit.id || hit.className || hit.tagName) : null
          };
        })()"#,
    )
}

fn add_layout_card(fixture: &ServeFixture) {
    let out = Command::new(env!("CARGO_BIN_EXE_dmuxai"))
        .args([
            "board",
            "add",
            "--title",
            "Pin sidebar card",
            "--summary",
            "layout",
            "--kind",
            "feature",
            "--lane",
            "in_progress",
            "--json",
        ])
        .current_dir(&fixture.workspace)
        .env_remove("DMUXAI_WORKSPACE")
        .env("XDG_DATA_HOME", &fixture.data_home)
        .env("XDG_STATE_HOME", fixture.workspace.join("state"))
        .env("XDG_CONFIG_HOME", fixture.workspace.join("cfg"))
        .env("HOME", fixture.workspace.join("home"))
        .output()
        .expect("board add");
    assert!(
        out.status.success(),
        "board add failed: {}{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
}

// TC-4580 / FR-4580, FR-4581, FR-4584: Settings and the run status live in the
// sidebar footer. View-only `serve` uses the same layout and adds no write control.
#[test]
#[ignore]
fn tc_4580_settings_and_status_live_in_sidebar_footer() {
    if find_chrome_binary().is_none() {
        println!(
            "skipping tc_4580_settings_and_status_live_in_sidebar_footer: chrome binary not found"
        );
        return;
    }
    let fixture = ServeFixture::new_with_config("");
    let mut session =
        open_dashboard_in_chrome_sized(&fixture.dashboard_url, 1280, 800).expect("open chrome");
    dashboard_ready(&mut session);
    wait_for_truthy(&mut session, SIDEBAR_OPEN, "sidebar open at 1280", 10);
    wait_sidebar_settled(&mut session);

    let layout = eval_json(
        &mut session,
        r#"(() => {
          const header = document.querySelector('header.top');
          const footer = document.querySelector('#sessions-sidebar .sidebar-footer');
          const info = document.getElementById('ws-info');
          const toggle = document.getElementById('ws-info-toggle');
          const pill = document.getElementById('run-status');
          const list = document.getElementById('sessions-list');
          return {
            settings_in_header: !!header.querySelector('#settings-toggle'),
            status_nav: !!header.querySelector('#status'),
            settings_text: document.getElementById('settings-toggle').textContent.trim(),
            settings_controls: document.getElementById('settings-toggle').getAttribute('aria-controls'),
            settings_in_footer: footer.contains(document.getElementById('settings-toggle')),
            toggle_in_footer: footer.contains(toggle),
            info_hidden: info.hidden,
            expanded: toggle.getAttribute('aria-expanded'),
            pill_inside: toggle.contains(pill),
            pill_text: pill.textContent.trim(),
            toggle_shows_pill: toggle.textContent.indexOf(pill.textContent.trim()) >= 0,
            pill_class: pill.className,
            list_before_footer: !!(list.compareDocumentPosition(footer) & Node.DOCUMENT_POSITION_FOLLOWING),
            buttons: [...footer.querySelectorAll('button')].map(b => b.id)
          };
        })()"#,
    );
    assert_eq!(layout["settings_in_header"], false, "{layout}");
    assert_eq!(layout["status_nav"], false, "{layout}");
    assert_eq!(layout["settings_text"], "Settings", "{layout}");
    assert_eq!(layout["settings_controls"], "settings", "{layout}");
    assert_eq!(layout["settings_in_footer"], true, "{layout}");
    assert_eq!(layout["toggle_in_footer"], true, "{layout}");
    assert_eq!(layout["info_hidden"], true, "{layout}");
    assert_eq!(layout["expanded"], "false", "{layout}");
    assert_eq!(layout["pill_inside"], true, "{layout}");
    assert_eq!(layout["toggle_shows_pill"], true, "{layout}");
    assert!(
        layout["pill_class"]
            .as_str()
            .unwrap_or("")
            .contains("run-status-"),
        "{layout}"
    );
    assert_eq!(layout["list_before_footer"], true, "{layout}");
    assert_eq!(
        layout["buttons"],
        serde_json::json!([
            "settings-toggle",
            "ws-info-toggle",
            "workspace-button",
            "ws-path-toggle"
        ]),
        "footer adds no write control: {layout}"
    );

    pointer_click(&mut session, "settings-toggle");
    wait_for_truthy(
        &mut session,
        "(() => { const s = document.getElementById('settings'); \
           return !!s && !s.hidden && s.classList.contains('open') \
             && document.getElementById('settings-toggle').getAttribute('aria-pressed') === 'true'; })()",
        "Settings opens from the footer",
        10,
    );
    pointer_click(&mut session, "settings-toggle");
    wait_for_truthy(
        &mut session,
        "(() => { const s = document.getElementById('settings'); \
           return !!s && s.hidden \
             && document.getElementById('settings-toggle').getAttribute('aria-pressed') === 'false'; })()",
        "Settings closes from the footer",
        10,
    );

    pointer_click(&mut session, "ws-info-toggle");
    wait_for_truthy(
        &mut session,
        "(() => { const info = document.getElementById('ws-info'); \
           const ids = ['workspace-button', 'source', 'revision', 'conn', 'ws-path-toggle']; \
           return !info.hidden \
             && document.getElementById('ws-info-toggle').getAttribute('aria-expanded') === 'true' \
             && ids.every(id => info.contains(document.getElementById(id))) \
             && document.getElementById('ws-info-toggle').contains(document.getElementById('run-status')); })()",
        "workspace info expands under the status button",
        10,
    );
}

fn path_state(session: &mut ChromeSession) -> serde_json::Value {
    eval_json(
        session,
        r#"(() => {
          const b = document.getElementById('workspace-button');
          const full = String((snapshot && snapshot.workspace) || '');
          const title = b.getAttribute('title') || '';
          const text = (b.textContent || '').trim();
          const leaf = full.replace(/[\\/]+$/, '').split(/[\\/]/).pop() || '';
          return {
            full, text, title, leaf,
            hidden: !!full && full !== leaf && text === leaf && title === '',
            shown: !!full && text === full && title === full
          };
        })()"#,
    )
}

fn dispatch_alt_w(session: &mut ChromeSession, on_prompt: bool) {
    let expr = if on_prompt {
        r#"(() => { const t = document.querySelector('#session textarea.session-input');
          t.dispatchEvent(new KeyboardEvent('keydown', { code: 'KeyW', key: 'w', altKey: true, bubbles: true, cancelable: true }));
          return true; })()"#
    } else {
        r#"(() => { document.dispatchEvent(new KeyboardEvent('keydown', { code: 'KeyW', key: 'w', altKey: true, bubbles: true, cancelable: true }));
          return true; })()"#
    };
    session.cdp.eval(expr).expect("Alt+W");
}

// TC-4581 / FR-4582: the workspace path stays hidden until Alt+W or the path button.
#[test]
#[ignore]
fn tc_4581_workspace_path_hidden_until_shortcut() {
    if find_chrome_binary().is_none() {
        println!("skipping tc_4581_workspace_path_hidden_until_shortcut: chrome binary not found");
        return;
    }
    let fixture = ServeFixture::web();
    let mut session = open_dashboard_in_chrome(&fixture.dashboard_url).expect("open chrome");
    dashboard_ready(&mut session);
    wait_for_truthy(&mut session, SIDEBAR_OPEN, "sidebar open", 10);
    wait_for_truthy(
        &mut session,
        "(() => { const b = document.getElementById('workspace-button'); \
           const full = String((snapshot && snapshot.workspace) || ''); \
           const leaf = full.replace(/[\\\\/]+$/, '').split(/[\\\\/]/).pop() || ''; \
           return full.length > 1 && full !== leaf && !!b \
             && (b.textContent || '').trim() === leaf \
             && (b.getAttribute('title') || '') === ''; })()",
        "workspace folder name painted",
        10,
    );

    let hidden = path_state(&mut session);
    assert_eq!(hidden["hidden"], true, "path hidden on load: {hidden}");
    let full = hidden["full"].as_str().unwrap_or("").to_string();
    assert!(
        !hidden["text"].as_str().unwrap_or("").contains(&full),
        "{hidden}"
    );
    assert!(
        !hidden["title"].as_str().unwrap_or("").contains(&full),
        "{hidden}"
    );

    dispatch_alt_w(&mut session, false);
    let shown = path_state(&mut session);
    assert_eq!(shown["shown"], true, "Alt+W reveals the path: {shown}");
    let info_open = eval_json(
        &mut session,
        r#"(() => {
          const info = document.getElementById('ws-info');
          const b = document.getElementById('workspace-button');
          return {
            hidden: info.hidden,
            expanded: document.getElementById('ws-info-toggle').getAttribute('aria-expanded'),
            text: (b.textContent || '').trim()
          };
        })()"#,
    );
    assert_eq!(
        info_open["hidden"], false,
        "Alt+W shows #ws-info: {info_open}"
    );
    assert_eq!(info_open["expanded"], "true", "{info_open}");
    assert_eq!(
        info_open["text"], shown["full"],
        "Alt+W shows the full path: {info_open} {shown}"
    );
    dispatch_alt_w(&mut session, false);
    let again = path_state(&mut session);
    assert_eq!(again["hidden"], true, "Alt+W hides the path: {again}");

    // Hiding the path leaves #ws-info open, so do not toggle it shut.
    wait_for_truthy(
        &mut session,
        "!document.getElementById('ws-info').hidden \
           && document.getElementById('ws-info-toggle').getAttribute('aria-expanded') === 'true'",
        "workspace info stays open after hiding the path",
        5,
    );
    pointer_click(&mut session, "ws-path-toggle");
    let by_button = path_state(&mut session);
    assert_eq!(
        by_button["shown"], true,
        "#ws-path-toggle reveals: {by_button}"
    );
    pointer_click(&mut session, "ws-path-toggle");
    let hidden_again = path_state(&mut session);
    assert_eq!(
        hidden_again["hidden"], true,
        "#ws-path-toggle hides: {hidden_again}"
    );

    let titles = eval_json(
        &mut session,
        r#"(() => ({
          info: document.getElementById('ws-info-toggle').getAttribute('title') || '',
          path: document.getElementById('ws-path-toggle').getAttribute('title') || ''
        }))()"#,
    );
    assert!(
        titles["info"].as_str().unwrap_or("").contains("Alt+W"),
        "{titles}"
    );
    assert!(
        titles["path"].as_str().unwrap_or("").contains("Alt+W"),
        "{titles}"
    );

    dispatch_alt_w(&mut session, true);
    let typed = path_state(&mut session);
    assert_eq!(
        typed["hidden"], true,
        "Alt+W in the prompt does nothing: {typed}"
    );

    session
        .cdp
        .eval(
            "document.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', ctrlKey: true, bubbles: true, cancelable: true }))",
        )
        .expect("Ctrl+K");
    wait_for_truthy(
        &mut session,
        "!!document.querySelector('.session-overlay')",
        "Ctrl+K still opens the command palette",
        5,
    );
}

// TC-4582 / FR-4583: the navigation sidebar stays open on a wide screen, Esc and
// navigation do not close it, and the board modal paints above it.
#[test]
#[ignore]
fn tc_4582_sidebar_pinned_open_by_default() {
    if find_chrome_binary().is_none() {
        println!("skipping tc_4582_sidebar_pinned_open_by_default: chrome binary not found");
        return;
    }
    let fixture = ServeFixture::new_with_config("");
    add_layout_card(&fixture);

    let mut wide =
        open_dashboard_in_chrome_sized(&fixture.dashboard_url, 1280, 800).expect("open chrome");
    dashboard_ready(&mut wide);
    wait_for_truthy(&mut wide, SIDEBAR_OPEN, "sidebar open at 1280", 10);
    wait_sidebar_settled(&mut wide);
    assert_controls_hit(&mut wide);

    for (toggle, panel) in [
        ("board-toggle", "board"),
        ("graph-toggle", "graph"),
        ("runs-toggle", "runs"),
    ] {
        pointer_click(&mut wide, toggle);
        wait_for_truthy(
            &mut wide,
            &format!(
                "(() => {{ const p = document.getElementById('{panel}'); \
                   return !!p && !p.hidden && ({SIDEBAR_OPEN}); }})()"
            ),
            &format!("{toggle} leaves the sidebar open"),
            10,
        );
    }
    wide.cdp
        .eval("document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))")
        .expect("esc");
    wait_for_truthy(&mut wide, SIDEBAR_OPEN, "Esc leaves the sidebar open", 5);

    open_layout_card(&mut wide);
    wait_for_truthy(
        &mut wide,
        SIDEBAR_OPEN,
        "opening a card leaves the sidebar open",
        5,
    );
    let modal = modal_above_sidebar(&mut wide);
    assert_eq!(modal["sidebar"], true, "{modal}");
    assert_eq!(
        modal["overlap"], true,
        "modal title overlaps the sidebar: {modal}"
    );
    assert_eq!(
        modal["inModal"], true,
        "modal title is not under the sidebar: {modal}"
    );

    wide.cdp
        .eval("document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))")
        .expect("esc modal");
    wait_for_truthy(
        &mut wide,
        SIDEBAR_OPEN,
        "Esc closes the modal and leaves the sidebar open",
        5,
    );

    click_until_truthy(
        &mut wide,
        "document.getElementById('sessions-close').click()",
        SIDEBAR_CLOSED,
        "close button shuts the sidebar",
        10,
    );
    let stored = eval_json(
        &mut wide,
        r#"(() => {
          const ws = snapshot.workspace;
          const key = 'dmuxai.sessions.pin.' + ws;
          return {
            key,
            value: localStorage.getItem(key),
            legacy: localStorage.getItem('dmuxai.sessions.open.' + ws)
          };
        })()"#,
    );
    assert_eq!(stored["value"], "0", "{stored}");
    assert!(
        stored["legacy"].is_null(),
        "close does not write the legacy key: {stored}"
    );
    wide.cdp.eval("location.reload()").expect("reload");
    std::thread::sleep(Duration::from_millis(500));
    dashboard_ready(&mut wide);
    wait_for_truthy(
        &mut wide,
        SIDEBAR_CLOSED,
        "pinned closed survives reload",
        10,
    );

    wide.cdp
        .eval(
            r#"(() => {
              const ws = snapshot.workspace;
              localStorage.removeItem('dmuxai.sessions.pin.' + ws);
              localStorage.setItem('dmuxai.sessions.open.' + ws, '0');
              location.reload();
            })()"#,
        )
        .expect("plant legacy key");
    std::thread::sleep(Duration::from_millis(500));
    dashboard_ready(&mut wide);
    wait_for_truthy(
        &mut wide,
        SIDEBAR_OPEN,
        "legacy sessions-open key is ignored",
        10,
    );
    let ignored = eval_json(
        &mut wide,
        "localStorage.getItem('dmuxai.sessions.pin.' + snapshot.workspace)",
    );
    assert!(
        ignored.is_null(),
        "legacy key must not be copied: {ignored}"
    );
    drop(wide);

    let mut hd =
        open_dashboard_in_chrome_sized(&fixture.dashboard_url, 1920, 1080).expect("open chrome");
    dashboard_ready(&mut hd);
    wait_for_truthy(&mut hd, SIDEBAR_OPEN, "sidebar open at 1920", 10);
    wait_sidebar_settled(&mut hd);
    assert_controls_hit(&mut hd);
    open_layout_card(&mut hd);
    let hd_modal = modal_above_sidebar(&mut hd);
    assert_eq!(hd_modal["sidebar"], true, "{hd_modal}");
    assert_eq!(hd_modal["overlap"], true, "{hd_modal}");
    assert_eq!(hd_modal["inModal"], true, "{hd_modal}");
    drop(hd);

    let mut narrow =
        open_dashboard_in_chrome_sized(&fixture.dashboard_url, 800, 800).expect("open chrome");
    dashboard_ready(&mut narrow);
    wait_for_truthy(
        &mut narrow,
        SIDEBAR_CLOSED,
        "overlay sidebar starts closed",
        10,
    );
    click_until_truthy(
        &mut narrow,
        "document.getElementById('sessions-toggle').click()",
        SIDEBAR_OPEN,
        "overlay sidebar opens",
        10,
    );
    wait_sidebar_settled(&mut narrow);
    let footer = controls_hit(&mut narrow);
    assert_eq!(
        footer["settings"], true,
        "footer Settings reachable: {footer}"
    );
    assert_eq!(footer["status"], true, "footer status reachable: {footer}");

    let pin_before = eval_json(
        &mut narrow,
        "localStorage.getItem('dmuxai.sessions.pin.' + snapshot.workspace)",
    );
    pointer_click(&mut narrow, "settings-toggle");
    wait_for_truthy(
        &mut narrow,
        &format!(
            "(() => {{ const s = document.getElementById('settings'); \
               return !!s && !s.hidden && s.classList.contains('open') \
                 && document.getElementById('settings-toggle').getAttribute('aria-pressed') === 'true' \
                 && ({SIDEBAR_CLOSED}); }})()"
        ),
        "Settings at 800px closes the overlay and opens",
        10,
    );
    let pin_after = eval_json(
        &mut narrow,
        "localStorage.getItem('dmuxai.sessions.pin.' + snapshot.workspace)",
    );
    assert_eq!(
        pin_after, pin_before,
        "overlay close keeps the stored pin: before {pin_before} after {pin_after}"
    );
}

#[cfg(unix)]
const TOOLBAR_PROBE_COMMON: &str = r##"
import json, sys
from playwright.sync_api import sync_playwright

chrome, url = sys.argv[1], sys.argv[2]

def open_page(p):
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={"width": 1400, "height": 900})
    page.goto(url, wait_until='domcontentloaded', timeout=20000)
    page.wait_for_selector('#session textarea.session-input', timeout=20000)
    page.wait_for_function(
        "() => { const b = document.querySelector('#session-more-menu [data-parity=\"status\"]'); return !!b && !b.disabled; }",
        timeout=20000)
    return browser, page
"##;

// TC-4330 / FR-4330, FR-4331: the chat header row holds only Cancel (hidden
// while idle) and ⋯; ⋯ opens a menu with Status, Details, Share, Commands;
// Esc, a second click, a click outside and choosing an item close it;
// Details toggles its on state and Commands opens the palette.
#[cfg(unix)]
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_4330_chat_header_more_menu() {
    let Some((chrome, python)) = common::prepare() else {
        return;
    };
    let env = common::setup_env();
    env.write_chat_agents_config("");
    let (_guard, url) = common::start_web(&env, &[]);

    let script = format!(
        r##"{TOOLBAR_PROBE_COMMON}
STATE = """() => {{
  const row = document.querySelector('.session-bar .session-actions');
  const more = document.getElementById('session-more');
  const menu = document.getElementById('session-more-menu');
  const details = menu.querySelector('[data-parity="details"]');
  return {{
    row: [...row.querySelectorAll('button')].filter(b => !menu.contains(b)).map(b => ({{
      text: b.textContent.trim(), parity: b.getAttribute('data-parity'), id: b.id, hidden: b.hidden }})),
    more_label: more.getAttribute('aria-label'),
    more_popup: more.getAttribute('aria-haspopup'),
    expanded: more.getAttribute('aria-expanded'),
    menu_role: menu.getAttribute('role'),
    menu_open: !menu.hidden && getComputedStyle(menu).display !== 'none',
    items: [...menu.querySelectorAll('[role="menuitem"]')].map(b => [b.textContent.trim(), b.getAttribute('data-parity')]),
    details_on: details.classList.contains('btn-on'),
    focus_more: document.activeElement === more,
    palette: !!document.querySelector('.session-overlay[aria-label="Commands"]'),
  }};
}}"""

out = {{}}
with sync_playwright() as p:
    browser, page = open_page(p)
    out['idle'] = page.evaluate(STATE)
    page.click('#session-more')
    page.wait_for_selector('#session-more-menu:not([hidden])', timeout=5000)
    out['opened'] = page.evaluate(STATE)
    page.keyboard.press('Escape')
    page.wait_for_selector('#session-more-menu[hidden]', state='attached', timeout=5000)
    out['after_esc'] = page.evaluate(STATE)
    page.click('#session-more')
    page.click('#session-more')
    out['after_second_click'] = page.evaluate(STATE)
    page.click('#session-more')
    page.click('.session-head .panel-title')
    out['after_outside'] = page.evaluate(STATE)
    page.click('#session-more')
    page.click('#session-more-menu [data-parity="details"]')
    page.wait_for_function(
        "() => document.querySelector('#session-more-menu [data-parity=\"details\"]').classList.contains('btn-on')",
        timeout=10000)
    out['after_details'] = page.evaluate(STATE)
    page.click('#session-more')
    page.click('#session-more-menu [role="menuitem"]:has-text("Commands")')
    page.wait_for_selector('.session-overlay[aria-label="Commands"]', timeout=5000)
    out['after_commands'] = page.evaluate(STATE)
    browser.close()
print(json.dumps(out))
"##
    );
    let v = common::run_probe(&python, &chrome, &script, &[&url]);

    let idle = &v["idle"];
    assert_eq!(
        idle["row"],
        serde_json::json!([
            {"text": "Cancel", "parity": "cancel", "id": "", "hidden": true},
            {"text": "⋯", "parity": null, "id": "session-more", "hidden": false}
        ]),
        "{v}"
    );
    assert_eq!(idle["more_label"], "More chat actions", "{v}");
    assert_eq!(idle["more_popup"], "menu", "{v}");
    assert_eq!(idle["expanded"], "false", "{v}");
    assert_eq!(idle["menu_role"], "menu", "{v}");
    assert_eq!(idle["menu_open"], false, "{v}");
    assert_eq!(idle["details_on"], false, "{v}");

    let opened = &v["opened"];
    assert_eq!(opened["menu_open"], true, "{v}");
    assert_eq!(opened["expanded"], "true", "{v}");
    assert_eq!(
        opened["items"],
        serde_json::json!([
            ["Status", "status"],
            ["Details", "details"],
            ["Share", "share"],
            ["Commands (Ctrl+K)", null]
        ]),
        "{v}"
    );

    for key in ["after_esc", "after_second_click", "after_outside"] {
        assert_eq!(v[key]["menu_open"], false, "{key}: {v}");
        assert_eq!(v[key]["expanded"], "false", "{key}: {v}");
    }
    assert_eq!(v["after_esc"]["focus_more"], true, "{v}");
    assert_eq!(v["after_details"]["menu_open"], false, "{v}");
    assert_eq!(v["after_details"]["details_on"], true, "{v}");
    assert_eq!(v["after_commands"]["menu_open"], false, "{v}");
    assert_eq!(v["after_commands"]["palette"], true, "{v}");
}

// TC-4333 / FR-4333: Settings › General shows the Quit dmuxai row; clicking
// #settings-quit shows the same confirm dialog and, when dismissed, sends no
// `quit` command.
#[cfg(unix)]
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_4333_settings_general_quit_confirms() {
    let Some((chrome, python)) = common::prepare() else {
        return;
    };
    let env = common::setup_env();
    env.write_chat_agents_config("");
    let (_guard, url) = common::start_web(&env, &[]);

    let script = format!(
        r##"{TOOLBAR_PROBE_COMMON}
out = {{'dialogs': [], 'commands': []}}

def on_dialog(d):
    out['dialogs'].append({{'type': d.type, 'message': d.message}})
    d.dismiss()

def on_request(r):
    if r.method == 'POST' and '/api/command' in r.url:
        out['commands'].append(r.post_data or '')

with sync_playwright() as p:
    browser, page = open_page(p)
    page.on('dialog', on_dialog)
    page.on('request', on_request)
    page.click('#settings-toggle')
    page.wait_for_selector('#settings:not([hidden])', timeout=5000)
    out['row'] = page.evaluate("""() => {{
      const b = document.querySelector('#settings-panel-general .settings-group .settings-row #settings-quit');
      if (!b) {{ return null; }}
      const row = b.closest('.settings-row');
      return {{ text: b.textContent.trim(), parity: b.getAttribute('data-parity'),
        danger: b.classList.contains('btn-danger'), disabled: b.disabled,
        label: row.querySelector('.settings-row-label').textContent.trim(),
        visible: b.getBoundingClientRect().width > 0 }};
    }}""")
    page.click('#settings-quit')
    for _ in range(50):
        if out['dialogs']:
            break
        page.wait_for_timeout(100)
    page.wait_for_timeout(700)
    out['commands_after_quit'] = list(out['commands'])
    # The request listener does see commands: Status from the ⋯ menu.
    page.keyboard.press('Escape')
    page.wait_for_selector('#settings', state='hidden', timeout=5000)
    page.click('#session-more')
    page.click('#session-more-menu [data-parity="status"]')
    for _ in range(50):
        if any('"status"' in c for c in out['commands']):
            break
        page.wait_for_timeout(100)
    browser.close()
print(json.dumps(out))
"##
    );
    let v = common::run_probe(&python, &chrome, &script, &[&url]);

    assert_eq!(
        v["row"],
        serde_json::json!({
            "text": "Quit", "parity": "quit", "danger": true, "disabled": false,
            "label": "Quit dmuxai", "visible": true
        }),
        "{v}"
    );
    let dialogs = v["dialogs"].as_array().expect("dialogs");
    assert_eq!(dialogs.len(), 1, "{v}");
    assert_eq!(dialogs[0]["type"], "confirm", "{v}");
    assert_eq!(
        dialogs[0]["message"], "Quit dmuxai? This stops the TUI and the dashboard.",
        "{v}"
    );
    let has = |key: &str, needle: &str| {
        v[key]
            .as_array()
            .expect(key)
            .iter()
            .any(|body| body.as_str().unwrap_or("").contains(needle))
    };
    assert!(
        !has("commands_after_quit", "\"quit\""),
        "dismissed confirm must not send quit: {v}"
    );
    assert!(!has("commands", "\"quit\""), "{v}");
    assert!(
        has("commands", "\"status\""),
        "the request listener records commands: {v}"
    );
}
