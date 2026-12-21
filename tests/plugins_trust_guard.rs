//! Agent-context trust guards and trust-store tamper detection
//! (SPEC-plugin-trust-agent-guard FR-4904..FR-4907, issue #451).

#![cfg(unix)]

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use serde_json::Value;

struct Sandbox {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_path_buf();
        for name in [
            "home", "config", "state", "data", "plugins", "ws", "runtime", "sources",
        ] {
            fs::create_dir_all(root.join(name)).unwrap();
        }
        fs::write(
            root.join("ws").join("dmuxai.toml"),
            dmuxai::settings::WORKFLOW_SPEC_FIRST_OFF_TOML,
        )
        .unwrap();
        Self { _dir: dir, root }
    }

    fn plugins(&self) -> PathBuf {
        self.root.join("plugins")
    }

    fn state(&self) -> PathBuf {
        self.root.join("state")
    }

    fn ws(&self) -> PathBuf {
        self.root.join("ws")
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_dmuxai"));
        cmd.current_dir(self.ws())
            .env("HOME", self.root.join("home"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_STATE_HOME", self.root.join("xdg-state"))
            .env("XDG_DATA_HOME", self.root.join("data"))
            .env("XDG_RUNTIME_DIR", self.root.join("runtime"))
            .env("DMUXAI_STATE_DIR", self.state())
            .env("DMUXAI_PLUGIN_DIR", self.plugins())
            .env("DMUXAI_WORKSPACE", self.ws())
            .env("DMUXAI_TERM_IDLE_SECS", "20")
            .env("SHELL", "/bin/sh")
            .env_remove("DMUXAI_CONFIG")
            .env_remove("DMUXAI_RUN_ID")
            .env_remove("DMUXAI_PLUGIN_NAME")
            .env_remove("DMUXAI_AGENT_PTY")
            .env_remove("DMUXAI_WEB_TOKEN")
            .env_remove("DMUXAI_MCP_CONFIG")
            .env_remove("DMUXAI_TRUST_WORKSPACE_CONFIG")
            .env_remove("DMUXAI_REQUESTER")
            .env_remove("CURSOR_API_KEY");
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command()
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .expect("execute dmuxai")
    }

    fn term(&self, args: &[&str]) -> Output {
        let workspace = self.ws();
        let mut full = vec!["-C", workspace.to_str().unwrap(), "term"];
        full.extend_from_slice(args);
        self.command()
            .args(&full)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .expect("term")
    }

    fn close_term(&self) {
        let _ = self.term(&["close", "--all", "--json"]);
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        self.close_term();
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn assert_code(output: &Output, code: i32, what: &str) {
    assert_eq!(
        output.status.code(),
        Some(code),
        "{what}\nstdout:\n{}\nstderr:\n{}",
        stdout(output),
        stderr(output)
    );
}

fn fixture_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/plugins/behave/bin")
}

fn write_plugin(dir: &Path, name: &str) {
    fs::create_dir_all(dir).unwrap();
    let bin = dir.join("bin");
    fs::copy(fixture_bin(), &bin).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&bin).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&bin, perms).unwrap();
    }
    fs::write(
        dir.join("plugin.toml"),
        format!(
            "\
protocol = 1
name = \"{name}\"
version = \"0.1.0\"
description = \"test plugin\"
dmuxai = \">=0.0.1, <99.0.0\"
[exec]
command = [\"./bin\"]

[[provides]]
kind = \"command\"
name = \"{name}\"
"
        ),
    )
    .unwrap();
}

fn install_named(sandbox: &Sandbox, name: &str) -> PathBuf {
    let src = sandbox.root.join("sources").join(name);
    write_plugin(&src, name);
    let output = sandbox.run(&["plugin", "install", src.to_str().unwrap()]);
    assert_code(&output, 0, name);
    src
}

fn trust_file(sandbox: &Sandbox) -> PathBuf {
    sandbox.state().join("trusted-plugins.json")
}

fn trust_contains(sandbox: &Sandbox, name: &str) -> bool {
    fs::read_to_string(trust_file(sandbox))
        .unwrap_or_default()
        .contains(&format!("\"{name}\""))
}

fn human_trust(sandbox: &Sandbox, name: &str) {
    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 120,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("open pty");
    let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_dmuxai"));
    cmd.args(["plugin", "trust", name]);
    cmd.cwd(sandbox.ws());
    cmd.env("HOME", sandbox.root.join("home"));
    cmd.env("XDG_CONFIG_HOME", sandbox.root.join("config"));
    cmd.env("XDG_STATE_HOME", sandbox.root.join("xdg-state"));
    cmd.env("XDG_DATA_HOME", sandbox.root.join("data"));
    cmd.env("DMUXAI_STATE_DIR", sandbox.state());
    cmd.env("DMUXAI_PLUGIN_DIR", sandbox.plugins());
    cmd.env("DMUXAI_WORKSPACE", sandbox.ws());
    cmd.env_remove("DMUXAI_RUN_ID");
    cmd.env_remove("DMUXAI_PLUGIN_NAME");
    cmd.env_remove("DMUXAI_AGENT_PTY");
    let mut child = pair.slave.spawn_command(cmd).expect("spawn trust");
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().expect("reader");
    let mut writer = pair.master.take_writer().expect("writer");
    let seen = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let seen_reader = seen.clone();
    let reader_thread = std::thread::spawn(move || {
        let mut buf = [0u8; 1024];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            seen_reader
                .lock()
                .unwrap()
                .push_str(&String::from_utf8_lossy(&buf[..n]));
        }
    });
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut sent = false;
    while Instant::now() < deadline {
        let snapshot = seen.lock().unwrap().clone();
        if !sent && snapshot.contains("Type yes") {
            writer.write_all(b"yes\n").unwrap();
            writer.flush().unwrap();
            sent = true;
        }
        if sent && snapshot.contains("trusted") {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let status = child.wait().expect("wait trust");
    drop(writer);
    drop(pair.master);
    let _ = reader_thread.join();
    let seen = seen.lock().unwrap().clone();
    assert!(sent, "trust prompt missing:\n{seen}");
    assert_eq!(status.exit_code(), 0, "human trust failed:\n{seen}");
}

fn term_json(sandbox: &Sandbox, args: &[&str]) -> Value {
    let output = sandbox.term(args);
    assert_eq!(
        output.status.code(),
        Some(0),
        "term {args:?}\nstdout:\n{}\nstderr:\n{}",
        stdout(&output),
        stderr(&output)
    );
    serde_json::from_str(stdout(&output).trim()).unwrap_or_else(|error| {
        panic!("term json {error}: {}", stdout(&output));
    })
}

fn wait_term(sandbox: &Sandbox, session: &str, pattern: &str) -> String {
    let waited = term_json(
        sandbox,
        &[
            "wait",
            session,
            "--match",
            pattern,
            "--since",
            "0",
            "--timeout",
            "8s",
            "--json",
        ],
    );
    assert_eq!(waited["reason"], "match", "wait {pattern}: {waited}");
    waited["text"].as_str().unwrap_or_default().to_owned()
}

// TC-4904 / FR-4904
#[test]
fn tc_4904_agent_env_refuses_trust_install_untrust() {
    let sandbox = Sandbox::new();
    let src = install_named(&sandbox, "behave");
    human_trust(&sandbox, "behave");
    assert!(trust_contains(&sandbox, "behave"));
    let before = fs::read(trust_file(&sandbox)).unwrap();

    for var in ["DMUXAI_RUN_ID", "DMUXAI_PLUGIN_NAME"] {
        let trust = sandbox
            .command()
            .env(var, "1")
            .args(["plugin", "trust", "behave"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut trust = trust;
        trust.stdin.take().unwrap().write_all(b"yes\n").unwrap();
        let trust = trust.wait_with_output().unwrap();
        assert_eq!(
            trust.status.code(),
            Some(2),
            "{var} trust {}",
            stderr(&trust)
        );
        assert!(stderr(&trust).contains(var), "{}", stderr(&trust));

        let install = sandbox
            .command()
            .env(var, "1")
            .args(["plugin", "install", src.to_str().unwrap()])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_code(&install, 2, &format!("{var} install"));
        assert!(stderr(&install).contains(var), "{}", stderr(&install));
        assert!(
            stderr(&install).contains("plugin install"),
            "{}",
            stderr(&install)
        );

        let replace = sandbox
            .command()
            .env(var, "1")
            .args(["plugin", "install", src.to_str().unwrap(), "--replace"])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_code(&replace, 2, &format!("{var} replace"));
        assert!(
            stderr(&replace).contains("install --replace"),
            "{}",
            stderr(&replace)
        );

        let untrust = sandbox
            .command()
            .env(var, "1")
            .args(["plugin", "untrust", "behave"])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_code(&untrust, 2, &format!("{var} untrust"));
        assert!(
            stderr(&untrust).contains("plugin untrust"),
            "{}",
            stderr(&untrust)
        );
        assert_eq!(
            fs::read(trust_file(&sandbox)).unwrap(),
            before,
            "{var} mutated store"
        );
    }
}

// TC-4905 / FR-4904, FR-4905
#[test]
fn tc_4905_term_pty_trust_yes_is_refused() {
    let sandbox = Sandbox::new();
    install_named(&sandbox, "behave");
    let bin = env!("CARGO_BIN_EXE_dmuxai");

    assert_code(&sandbox.term(&["open", "pty", "--json"]), 0, "term open");
    let marker = term_json(
        &sandbox,
        &[
            "exec",
            "pty",
            "echo PTY=${DMUXAI_AGENT_PTY-unset}",
            "--json",
        ],
    );
    assert!(
        marker["text"]
            .as_str()
            .unwrap_or_default()
            .contains("PTY=1"),
        "{marker}"
    );

    let script = sandbox.ws().join("try-trust.sh");
    fs::write(
        &script,
        format!("#!/bin/sh\n{bin} plugin trust behave\necho TRUST_EXIT:$?\n"),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();
    }
    assert_code(
        &sandbox.term(&["send", "pty", script.to_str().unwrap(), "--json"]),
        0,
        "send trust",
    );
    // AC: send yes even though the guard exits before the prompt.
    let _ = sandbox.term(&["send", "pty", "yes", "--json"]);
    let text = wait_term(&sandbox, "pty", "TRUST_EXIT:[0-9]");
    assert!(
        text.contains("DMUXAI_AGENT_PTY") && text.contains("TRUST_EXIT:2"),
        "{text}"
    );
    assert!(
        !trust_file(&sandbox).exists() || !trust_contains(&sandbox, "behave"),
        "PTY trust wrote a record"
    );

    sandbox.close_term();
    assert_code(
        &sandbox.term(&["open", "pty2", "--env", "DMUXAI_AGENT_PTY=", "--json"]),
        0,
        "open override",
    );
    let overridden = term_json(
        &sandbox,
        &[
            "exec",
            "pty2",
            "echo PTY=${DMUXAI_AGENT_PTY-unset}",
            "--json",
        ],
    );
    assert!(
        overridden["text"]
            .as_str()
            .unwrap_or_default()
            .contains("PTY=1"),
        " --env cleared the marker: {overridden}"
    );
    assert_code(
        &sandbox.term(&["send", "pty2", script.to_str().unwrap(), "--json"]),
        0,
        "send trust after override",
    );
    let _ = sandbox.term(&["send", "pty2", "yes", "--json"]);
    let text = wait_term(&sandbox, "pty2", "TRUST_EXIT:[0-9]");
    assert!(text.contains("TRUST_EXIT:2"), "{text}");
    assert!(
        !trust_file(&sandbox).exists() || !trust_contains(&sandbox, "behave"),
        "override trust wrote a record"
    );
}

// TC-4906 / FR-4906
#[test]
fn tc_4906_hand_edited_store_is_untrusted() {
    let sandbox = Sandbox::new();
    install_named(&sandbox, "behave");
    human_trust(&sandbox, "behave");
    let ran = sandbox.run(&["behave"]);
    assert_code(&ran, 0, "trusted run");

    let path = trust_file(&sandbox);
    let mut store: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    store["plugins"]["sneaky"] = store["plugins"]["behave"].clone();
    store["plugins"]["sneaky"]["name"] = Value::String("sneaky".into());
    let mut bytes = serde_json::to_vec_pretty(&store).unwrap();
    if !bytes.ends_with(b"\n") {
        bytes.push(b'\n');
    }
    fs::write(&path, &bytes).unwrap();

    let doctor = sandbox.run(&["plugin", "doctor", "--json"]);
    assert_eq!(doctor.status.code(), Some(1), "{}", stdout(&doctor));
    let body: Value = serde_json::from_str(stdout(&doctor).trim()).unwrap();
    assert!(
        body["trust_store"]
            .as_str()
            .unwrap_or_default()
            .contains("mismatch"),
        "{body}"
    );
    assert_eq!(body["plugins"][0]["trusted"], false);

    let listed = sandbox.run(&["plugin", "list", "--json"]);
    let listed_json: Value = serde_json::from_str(stdout(&listed).trim()).unwrap();
    assert_eq!(listed_json["trust_store"], "digest mismatch");

    let refused = sandbox.run(&["behave"]);
    assert_eq!(refused.status.code(), Some(2), "{}", stderr(&refused));
    assert!(
        stderr(&refused).contains("dmuxai plugin trust behave"),
        "{}",
        stderr(&refused)
    );

    // Matching sidecar with a stale in-file digest is still a mismatch.
    let sidecar = {
        use sha2::{Digest, Sha256};
        let hash = Sha256::digest(&bytes);
        hash.iter().map(|b| format!("{b:02x}")).collect::<String>()
    };
    fs::write(
        sandbox.state().join("trusted-plugins.json.sha256"),
        format!("{sidecar}\n"),
    )
    .unwrap();
    let doctor = sandbox.run(&["plugin", "doctor", "--json"]);
    assert_eq!(doctor.status.code(), Some(1), "{}", stdout(&doctor));
    let body: Value = serde_json::from_str(stdout(&doctor).trim()).unwrap();
    assert!(
        body["trust_store"]
            .as_str()
            .unwrap_or_default()
            .contains("mismatch"),
        "{body}"
    );
    let refused = sandbox.run(&["behave"]);
    assert_eq!(refused.status.code(), Some(2), "{}", stderr(&refused));
}

// TC-4907 / FR-4907
#[test]
fn tc_4907_human_tty_trust_still_works() {
    let sandbox = Sandbox::new();
    install_named(&sandbox, "behave");
    human_trust(&sandbox, "behave");
    assert!(trust_file(&sandbox).is_file());
    let raw = fs::read_to_string(trust_file(&sandbox)).unwrap();
    assert!(raw.contains("\"digest\""), "{raw}");
    assert!(raw.contains("\"written_at\""), "{raw}");
    assert!(raw.contains("\"trusted_at\""), "{raw}");
    assert!(raw.contains("\"origin\""), "{raw}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(trust_file(&sandbox))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }
    let ran = sandbox.run(&["behave"]);
    assert_code(&ran, 0, "human-trusted plugin runs");
}
