//! `plugin install` / `plugin remove` (SPEC-plugins FR-4548, FR-4508, FR-4507, FR-4509).
//!
//! Temp dirs only. Git URLs are validated and the clone argv is checked; nothing is cloned.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use dmuxai::plugins::{AgentContext, InstallOptions, TrustPrompt, install_plugin, trust_plugin};
use serde_json::Value;

struct Sandbox {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_path_buf();
        for name in ["home", "config", "state", "data", "plugins", "ws"] {
            fs::create_dir_all(root.join(name)).unwrap();
        }
        Self { _dir: dir, root }
    }

    fn plugins(&self) -> PathBuf {
        self.root.join("plugins")
    }

    fn state(&self) -> PathBuf {
        self.root.join("state")
    }

    fn user_config(&self) -> PathBuf {
        self.root.join("config").join("dmuxai").join("dmuxai.toml")
    }

    fn plugin_env(&self) -> dmuxai::plugins::PluginEnv {
        dmuxai::plugins::PluginEnv {
            plugin_root: self.plugins(),
            state_dir: self.state(),
            user_config: self.user_config(),
            workspace: self.root.join("ws"),
            dmuxai_bin: PathBuf::from(env!("CARGO_BIN_EXE_dmuxai")),
            agent: dmuxai::plugins::AgentContext::default(),
        }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_dmuxai"));
        cmd.current_dir(self.root.join("ws"))
            .env("HOME", self.root.join("home"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_STATE_HOME", self.root.join("xdg-state"))
            .env("XDG_DATA_HOME", self.root.join("data"))
            .env("DMUXAI_STATE_DIR", self.state())
            .env("DMUXAI_PLUGIN_DIR", self.plugins())
            .env("DMUXAI_WORKSPACE", self.root.join("ws"))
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

fn set_mode(path: &Path, mode: u32) {
    let mut perms = fs::metadata(path).unwrap().permissions();
    perms.set_mode(mode);
    fs::set_permissions(path, perms).unwrap();
}

fn write_plugin(dir: &Path, name: &str, command: &str) {
    fs::create_dir_all(dir).unwrap();
    let bin = dir.join("bin");
    if fs::symlink_metadata(&bin).is_err() {
        fs::write(&bin, "#!/bin/sh\nprintf 'ok\\n'\n").unwrap();
        set_mode(&bin, 0o755);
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
command = [{command}]

[[provides]]
kind = \"command\"
name = \"{name}\"
"
        ),
    )
    .unwrap();
}

fn archive(dir: &Path, out: &Path) {
    let status = Command::new("tar")
        .arg("-cf")
        .arg(out)
        .arg("-C")
        .arg(dir.parent().unwrap())
        .arg(dir.file_name().unwrap())
        .status()
        .expect("tar");
    assert!(status.success(), "tar failed for {}", dir.display());
}

fn sha256_file(path: &Path) -> String {
    let output = Command::new("sha256sum")
        .arg(path)
        .output()
        .expect("sha256sum");
    assert!(output.status.success(), "sha256sum failed");
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned()
}

fn assert_rejected(sandbox: &Sandbox, source: &Path, needle: &str) {
    let source = source.display().to_string();
    let output = sandbox.run(&["plugin", "install", &source]);
    assert_code(&output, 2, "rejected install");
    let err = stderr(&output);
    assert!(err.contains(needle), "expected {needle} in stderr:\n{err}");
}

fn no_staging(sandbox: &Sandbox) {
    let entries = fs::read_dir(sandbox.plugins()).unwrap();
    for entry in entries {
        let name = entry.unwrap().file_name();
        let name = name.to_string_lossy();
        assert!(
            !name.starts_with(".dmuxai-"),
            "leftover install temp {name}"
        );
    }
}

/// POSIX ustar header. `size` is the recorded member size (the body is not written).
fn ustar(name: &str, typeflag: u8, link: &str, size: u64) -> Vec<u8> {
    fn put(header: &mut [u8], offset: usize, width: usize, text: &str) {
        let bytes = text.as_bytes();
        let n = bytes.len().min(width);
        header[offset..offset + n].copy_from_slice(&bytes[..n]);
    }
    let mut header = vec![0u8; 512];
    put(&mut header, 0, 100, name);
    put(&mut header, 100, 8, "0000644\0");
    put(&mut header, 108, 8, "0000000\0");
    put(&mut header, 116, 8, "0000000\0");
    put(&mut header, 124, 12, &format!("{size:011o}\0"));
    put(&mut header, 136, 12, "00000000000\0");
    for byte in &mut header[148..156] {
        *byte = b' ';
    }
    header[156] = typeflag;
    put(&mut header, 157, 100, link);
    put(&mut header, 257, 6, "ustar\0");
    header[263] = b'0';
    header[264] = b'0';
    let sum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
    let checksum = format!("{sum:06o}\0 ");
    header[148..156].copy_from_slice(checksum.as_bytes());
    header
}

fn write_archive(path: &Path, members: &[Vec<u8>]) {
    let mut bytes = Vec::new();
    for member in members {
        bytes.extend_from_slice(member);
    }
    bytes.extend(std::iter::repeat_n(0u8, 1024));
    fs::write(path, bytes).unwrap();
}

// TC-4548
#[test]
fn tc_4548_plugin_install() {
    let sandbox = Sandbox::new();
    let src = sandbox.root.join("sources/hello");
    write_plugin(&src, "hello", "\"./bin\"");
    fs::write(src.join("payload.txt"), "one\n").unwrap();

    let installed = sandbox.run(&["plugin", "install", &src.display().to_string()]);
    assert_code(&installed, 0, "path install");
    let out = stdout(&installed);
    assert!(out.contains("installed hello"), "{out}");
    assert!(
        out.contains("dmuxai plugin trust hello"),
        "next step missing:\n{out}"
    );
    assert!(!out.contains("trusted hello"), "{out}");
    assert_eq!(
        fs::read_to_string(sandbox.plugins().join("hello/payload.txt")).unwrap(),
        "one\n"
    );
    no_staging(&sandbox);

    let listed = sandbox.run(&["plugin", "list", "--json"]);
    assert_code(&listed, 0, "list");
    let json: Value = serde_json::from_str(stdout(&listed).trim()).unwrap();
    let plugin = json["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "hello")
        .unwrap();
    assert_eq!(plugin["trusted"], false);
    let origin = plugin["origin"].as_str().unwrap();
    assert!(origin.starts_with("path:"), "{origin}");
    let info = sandbox.run(&["plugin", "info", "hello"]);
    assert_code(&info, 0, "info");
    assert!(stdout(&info).contains(origin), "{}", stdout(&info));

    let env = sandbox.plugin_env();
    let mut prompt_text = String::new();
    let mut read = |prompt: &str| {
        prompt_text.push_str(prompt);
        Ok::<_, std::io::Error>("yes\n".into())
    };
    let mut prompt = TrustPrompt {
        is_tty: true,
        read_line: &mut read,
    };
    trust_plugin(&env, "hello", &mut prompt).unwrap();
    assert!(prompt_text.contains(origin), "{prompt_text}");
    assert!(prompt_text.contains("does not sandbox"), "{prompt_text}");
    let trust_file = fs::read_to_string(sandbox.state().join("trusted-plugins.json")).unwrap();
    assert!(trust_file.contains(origin), "{trust_file}");
    let listed = sandbox.run(&["plugin", "list", "--json"]);
    let json: Value = serde_json::from_str(stdout(&listed).trim()).unwrap();
    assert_eq!(json["plugins"][0]["trusted"], true);

    let again = sandbox.root.join("sources2/hello");
    write_plugin(&again, "hello", "\"./bin\"");
    fs::write(again.join("payload.txt"), "two\n").unwrap();
    let refused = sandbox.run(&["plugin", "install", &again.display().to_string()]);
    assert_code(&refused, 2, "replace required");
    assert!(
        stderr(&refused).contains("--replace"),
        "{}",
        stderr(&refused)
    );
    assert_eq!(
        fs::read_to_string(sandbox.plugins().join("hello/payload.txt")).unwrap(),
        "one\n"
    );

    for var in ["DMUXAI_RUN_ID", "DMUXAI_PLUGIN_NAME", "DMUXAI_AGENT_PTY"] {
        let output = sandbox
            .command()
            .env(var, "1")
            .args([
                "plugin",
                "install",
                &again.display().to_string(),
                "--replace",
            ])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_code(&output, 2, var);
        let err = stderr(&output);
        assert!(err.contains(var), "{err}");
        assert!(err.contains("install --replace"), "{err}");
        assert_eq!(
            fs::read_to_string(sandbox.plugins().join("hello/payload.txt")).unwrap(),
            "one\n"
        );
        let listed = sandbox.run(&["plugin", "list", "--json"]);
        let json: Value = serde_json::from_str(stdout(&listed).trim()).unwrap();
        assert_eq!(json["plugins"][0]["trusted"], true, "{var}");
    }

    let replaced = sandbox.run(&[
        "plugin",
        "install",
        &again.display().to_string(),
        "--replace",
    ]);
    assert_code(&replaced, 0, "replace");
    assert!(stdout(&replaced).contains("dmuxai plugin trust hello"));
    assert_eq!(
        fs::read_to_string(sandbox.plugins().join("hello/payload.txt")).unwrap(),
        "two\n"
    );
    let listed = sandbox.run(&["plugin", "list", "--json"]);
    let json: Value = serde_json::from_str(stdout(&listed).trim()).unwrap();
    assert_eq!(json["plugins"][0]["trusted"], false);
    let trust_after = fs::read_to_string(sandbox.state().join("trusted-plugins.json")).unwrap();
    let trust_json: Value = serde_json::from_str(&trust_after).unwrap();
    assert!(
        trust_json["plugins"].get("hello").is_none(),
        "{trust_after}"
    );
    no_staging(&sandbox);

    let mut read = |prompt: &str| {
        let _ = prompt;
        Ok::<_, std::io::Error>("yes\n".into())
    };
    let mut prompt = TrustPrompt {
        is_tty: true,
        read_line: &mut read,
    };
    trust_plugin(&sandbox.plugin_env(), "hello", &mut prompt).unwrap();
    fs::create_dir_all(sandbox.user_config().parent().unwrap()).unwrap();
    fs::write(
        sandbox.user_config(),
        "\
# keep-me
[plugins.hello]
enabled = false

[plugins.other]
enabled = true
",
    )
    .unwrap();
    let removed = sandbox.run(&["plugin", "remove", "hello"]);
    assert_code(&removed, 0, "remove");
    assert!(stdout(&removed).contains("removed hello"));
    assert!(!sandbox.plugins().join("hello").exists());
    let trust_after = fs::read_to_string(sandbox.state().join("trusted-plugins.json")).unwrap();
    let trust_json: Value = serde_json::from_str(&trust_after).unwrap();
    assert!(
        trust_json["plugins"].get("hello").is_none(),
        "{trust_after}"
    );
    let config = fs::read_to_string(sandbox.user_config()).unwrap();
    assert!(config.contains("# keep-me"), "{config}");
    assert!(config.contains("[plugins.other]"), "{config}");
    assert!(!config.contains("[plugins.hello]"), "{config}");

    let packed_src = sandbox.root.join("sources/packed");
    write_plugin(&packed_src, "packed", "\"./bin\"");
    let packed = sandbox.root.join("packed.tar.gz");
    let status = Command::new("tar")
        .args(["-czf"])
        .arg(&packed)
        .arg("-C")
        .arg(packed_src.parent().unwrap())
        .arg("packed")
        .status()
        .unwrap();
    assert!(status.success());
    let digest = sha256_file(&packed);
    let bad = sandbox.run(&[
        "plugin",
        "install",
        &packed.display().to_string(),
        "--sha256",
        &"0".repeat(64),
    ]);
    assert_code(&bad, 2, "sha256 mismatch");
    assert!(stderr(&bad).contains("sha256"), "{}", stderr(&bad));
    assert!(!sandbox.plugins().join("packed").exists());
    let good = sandbox.run(&[
        "plugin",
        "install",
        &packed.display().to_string(),
        "--sha256",
        &digest,
    ]);
    assert_code(&good, 0, "tarball install");
    assert!(stdout(&good).contains("dmuxai plugin trust packed"));
    let listed = sandbox.run(&["plugin", "list", "--json"]);
    let json: Value = serde_json::from_str(stdout(&listed).trim()).unwrap();
    let packed_row = json["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "packed")
        .unwrap();
    assert_eq!(packed_row["trusted"], false);
    assert!(
        packed_row["origin"]
            .as_str()
            .unwrap()
            .starts_with("tarball:")
    );

    let mismatch = sandbox.root.join("sources/mismatch");
    write_plugin(&mismatch, "mismatch", "\"./bin\"");
    let wrong = sandbox.run(&[
        "plugin",
        "install",
        &mismatch.display().to_string(),
        "--name",
        "other",
    ]);
    assert_code(&wrong, 2, "name mismatch");
    assert!(
        stderr(&wrong).contains("does not match"),
        "{}",
        stderr(&wrong)
    );
    assert!(!sandbox.plugins().join("other").exists());
    assert!(!sandbox.plugins().join("mismatch").exists());

    let windows = sandbox.run(&["plugin", "install", "/mnt/c/no-such-plugin"]);
    assert_code(&windows, 2, "windows drive");
    assert!(
        stderr(&windows).contains("Windows drives"),
        "{}",
        stderr(&windows)
    );

    for url in [
        "file:///tmp/repo.git",
        "file:/etc",
        "file:.",
        "FILE://tmp/repo.git",
        "ext::helper",
        "hg::https://example.com/repo.git",
    ] {
        let output = sandbox
            .command()
            .env("PATH", "/nonexistent-dmuxai-path")
            .args(["plugin", "install", url])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_code(&output, 2, url);
        let err = stderr(&output);
        assert!(err.contains("file:") || err.contains("::"), "{url}: {err}");
        assert!(!err.contains("git clone failed"), "{err}");
    }

    let hostile = sandbox.root.join("hostile");
    fs::create_dir_all(&hostile).unwrap();
    let cases = [
        ("abs.tar", ustar("/tmp/abs-evil", b'0', "", 1), "absolute"),
        ("dotdot.tar", ustar("../evil", b'0', "", 1), ".."),
        ("link.tar", ustar("link", b'2', "../outside", 0), "outside"),
        (
            "huge.tar",
            ustar("big", b'0', "", 64 * 1024 * 1024 + 1),
            "larger",
        ),
    ];
    for (file, header, needle) in cases {
        let path = hostile.join(file);
        write_archive(&path, &[header]);
        assert_rejected(&sandbox, &path, needle);
    }

    let tty_src = sandbox.root.join("sources/ttyplug");
    write_plugin(&tty_src, "ttyplug", "\"./bin\"");
    let mut seen = String::new();
    let mut read = |prompt: &str| {
        seen.push_str(prompt);
        Ok::<_, std::io::Error>("yes\n".into())
    };
    let mut prompt = TrustPrompt {
        is_tty: true,
        read_line: &mut read,
    };
    let report = install_plugin(
        &sandbox.plugin_env(),
        &InstallOptions {
            source: tty_src.display().to_string(),
            rev: None,
            sha256: None,
            name: None,
            replace: false,
            skip_git: false,
        },
        &mut prompt,
    )
    .unwrap();
    assert!(report.trusted);
    assert!(report.origin.starts_with("path:"), "{}", report.origin);
    assert!(seen.contains(&report.origin), "{seen}");
    assert!(seen.contains("does not sandbox"), "{seen}");
    let trust_file = fs::read_to_string(sandbox.state().join("trusted-plugins.json")).unwrap();
    assert!(trust_file.contains(&report.origin), "{trust_file}");
}

// TC-4508
#[test]
fn tc_4508_install_hardening() {
    use dmuxai::plugins::{git_clone_args, git_origin, validate_git_url};

    let dest = Path::new("/tmp/plugin-checkout");
    let url = "https://example.com/plugin.git";
    let args = git_clone_args(url, Some("main"), dest).unwrap();
    assert_eq!(
        args,
        vec![
            "-c".to_owned(),
            "core.hooksPath=/dev/null".to_owned(),
            "-c".to_owned(),
            "protocol.allow=never".to_owned(),
            "-c".to_owned(),
            "protocol.https.allow=always".to_owned(),
            "-c".to_owned(),
            "protocol.ssh.allow=always".to_owned(),
            "-c".to_owned(),
            "filter.lfs.smudge=".to_owned(),
            "-c".to_owned(),
            "filter.lfs.process=".to_owned(),
            "-c".to_owned(),
            "filter.lfs.required=false".to_owned(),
            "-c".to_owned(),
            "core.fsmonitor=false".to_owned(),
            "-c".to_owned(),
            "core.symlinks=true".to_owned(),
            "clone".to_owned(),
            "--depth".to_owned(),
            "1".to_owned(),
            "--no-recurse-submodules".to_owned(),
            "--branch".to_owned(),
            "main".to_owned(),
            "--".to_owned(),
            url.to_owned(),
            dest.display().to_string(),
        ]
    );
    let dash = args.iter().position(|arg| arg == "--").unwrap();
    assert_eq!(args[dash + 1], url);
    assert!(validate_git_url("ssh://git@github.com/acme/plugin.git").is_ok());
    assert!(validate_git_url("git@github.com:acme/plugin.git").is_ok());
    assert!(validate_git_url("-https://example.com/plugin.git").is_err());
    assert!(validate_git_url("file:///tmp/repo.git").is_err());
    assert!(validate_git_url("file:/etc").is_err());
    assert!(validate_git_url("file:.").is_err());
    assert!(validate_git_url("FILE://tmp/repo.git").is_err());
    assert!(validate_git_url("ext::helper").is_err());
    assert!(validate_git_url("hg::https://example.com/repo.git").is_err());
    assert!(validate_git_url("git@file:repo.git").is_err());
    assert!(git_clone_args(url, Some("--evil"), dest).is_err());
    let commit = "0123456789abcdef0123456789abcdef01234567";
    assert_eq!(git_origin(url, commit), format!("git:{url}@{commit}"));

    let sandbox = Sandbox::new();
    let dash_url = sandbox
        .command()
        .env("PATH", "/nonexistent-dmuxai-path")
        .args(["plugin", "install", "-https://example.com/plugin.git"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_code(&dash_url, 2, "leading dash");
    let err = stderr(&dash_url);
    assert!(err.contains("must not start with '-'"), "{err}");
    assert!(!err.contains("git clone failed"), "{err}");

    let hard = sandbox.root.join("trees/hardplug");
    write_plugin(&hard, "hardplug", "\"./bin\"");
    fs::hard_link(hard.join("bin"), hard.join("alias")).unwrap();
    assert_rejected(&sandbox, &hard, "hardlink");
    assert!(!sandbox.plugins().join("hardplug").exists());
    let hard_tar = sandbox.root.join("hardplug.tar");
    archive(&hard, &hard_tar);
    assert_rejected(&sandbox, &hard_tar, "hardlink");

    let fifo = sandbox.root.join("trees/fifoplug");
    write_plugin(&fifo, "fifoplug", "\"./bin\"");
    let status = Command::new("mkfifo")
        .arg(fifo.join("pipe"))
        .status()
        .unwrap();
    assert!(status.success(), "mkfifo");
    assert_rejected(&sandbox, &fifo, "fifo");
    assert!(!sandbox.plugins().join("fifoplug").exists());
    let fifo_tar = sandbox.root.join("fifoplug.tar");
    archive(&fifo, &fifo_tar);
    assert_rejected(&sandbox, &fifo_tar, "fifo");

    let suid = sandbox.root.join("trees/suidplug");
    write_plugin(&suid, "suidplug", "\"./bin\"");
    let suid_file = suid.join("suid");
    fs::write(&suid_file, "x").unwrap();
    set_mode(&suid_file, 0o4755);
    let mode = fs::metadata(&suid_file).unwrap().permissions().mode();
    assert_ne!(mode & 0o4000, 0, "setuid bit did not stick: {mode:o}");
    assert_rejected(&sandbox, &suid, "setuid");
    assert!(!sandbox.plugins().join("suidplug").exists());
    let suid_tar = sandbox.root.join("suidplug.tar");
    archive(&suid, &suid_tar);
    assert_rejected(&sandbox, &suid_tar, "setuid");

    let sgid = sandbox.root.join("trees/sgidplug");
    write_plugin(&sgid, "sgidplug", "\"./bin\"");
    let sgid_file = sgid.join("sgid");
    fs::write(&sgid_file, "x").unwrap();
    set_mode(&sgid_file, 0o2755);
    let mode = fs::metadata(&sgid_file).unwrap().permissions().mode();
    assert_ne!(mode & 0o2000, 0, "setgid bit did not stick: {mode:o}");
    assert_rejected(&sandbox, &sgid, "setgid");
    let sgid_tar = sandbox.root.join("sgidplug.tar");
    archive(&sgid, &sgid_tar);
    assert_rejected(&sandbox, &sgid_tar, "setgid");

    let sgid_dir = sandbox.root.join("trees/sgiddir");
    write_plugin(&sgid_dir, "sgiddir", "\"./bin\"");
    fs::create_dir(sgid_dir.join("sub")).unwrap();
    set_mode(&sgid_dir.join("sub"), 0o2755);
    let mode = fs::metadata(sgid_dir.join("sub"))
        .unwrap()
        .permissions()
        .mode();
    assert_ne!(mode & 0o2000, 0, "setgid bit did not stick: {mode:o}");
    assert_rejected(&sandbox, &sgid_dir, "setgid");
    assert!(!sandbox.plugins().join("sgiddir").exists());
    let sgid_dir_tar = sandbox.root.join("sgiddir.tar");
    archive(&sgid_dir, &sgid_dir_tar);
    assert_rejected(&sandbox, &sgid_dir_tar, "setgid");

    let link = sandbox.root.join("trees/linkplug");
    fs::create_dir_all(&link).unwrap();
    std::os::unix::fs::symlink("../outside", link.join("bin")).unwrap();
    write_plugin(&link, "linkplug", "\"./bin\"");
    assert_rejected(&sandbox, &link, "outside");
    assert!(!sandbox.plugins().join("linkplug").exists());
    let link_tar = sandbox.root.join("linkplug.tar");
    archive(&link, &link_tar);
    assert_rejected(&sandbox, &link_tar, "outside");

    let absolute = sandbox.root.join("trees/absplug");
    write_plugin(&absolute, "absplug", "\"/bin/true\"");
    assert_rejected(&sandbox, &absolute, "exec.command");
    let err_out = sandbox.run(&["plugin", "install", &absolute.display().to_string()]);
    assert!(stderr(&err_out).contains("outside"), "{}", stderr(&err_out));
    assert!(!sandbox.plugins().join("absplug").exists());
    let abs_tar = sandbox.root.join("absplug.tar");
    archive(&absolute, &abs_tar);
    assert_rejected(&sandbox, &abs_tar, "exec.command");
}

// FR-4508, FR-4548: an absolute symlink whose target lies inside the source
// still points outside the installed plugin tree. A relative in-tree link is copied.
#[test]
fn tc_4508_absolute_symlink_inside_source_is_refused() {
    let sandbox = Sandbox::new();

    let absolute_src = sandbox.root.join("trees/abslink");
    write_plugin(&absolute_src, "abslink", "\"./bin\"");
    let other = absolute_src.join("other.txt");
    fs::write(&other, "kept\n").unwrap();
    let target = fs::canonicalize(&other).unwrap();
    assert!(target.is_absolute());
    assert!(target.starts_with(fs::canonicalize(&absolute_src).unwrap()));
    std::os::unix::fs::symlink(&target, absolute_src.join("data.txt")).unwrap();
    assert_rejected(&sandbox, &absolute_src, "outside the plugin tree");
    assert!(!sandbox.plugins().join("abslink").exists());
    no_staging(&sandbox);

    let relative_src = sandbox.root.join("trees/rellink");
    write_plugin(&relative_src, "rellink", "\"./bin\"");
    fs::write(relative_src.join("notes.txt"), "note\n").unwrap();
    std::os::unix::fs::symlink("notes.txt", relative_src.join("data.txt")).unwrap();
    let installed = sandbox.run(&["plugin", "install", &relative_src.display().to_string()]);
    assert_code(&installed, 0, "relative symlink");
    let link = sandbox.plugins().join("rellink/data.txt");
    let linked = fs::read_link(&link).unwrap();
    assert_eq!(linked, Path::new("notes.txt"));
    assert!(!linked.is_absolute());
    assert_eq!(fs::read_to_string(&link).unwrap(), "note\n");
    no_staging(&sandbox);
}

fn trust_yes(sandbox: &Sandbox, name: &str) {
    let mut read = |_prompt: &str| Ok::<_, std::io::Error>("yes\n".into());
    let mut prompt = TrustPrompt {
        is_tty: true,
        read_line: &mut read,
    };
    trust_plugin(&sandbox.plugin_env(), name, &mut prompt).unwrap();
}

fn install_named(sandbox: &Sandbox, name: &str) -> PathBuf {
    let src = sandbox.root.join("sources").join(name);
    write_plugin(&src, name, "\"./bin\"");
    let output = sandbox.run(&["plugin", "install", &src.display().to_string()]);
    assert_code(&output, 0, name);
    src
}

/// Trust `sneaky`, then rewrite the store so that record is present but the
/// sidecar still matches only `alpha` (FR-4507).
fn plant_hand_added_trust(sandbox: &Sandbox) {
    install_named(sandbox, "alpha");
    install_named(sandbox, "sneaky");
    trust_yes(sandbox, "sneaky");
    let trust_path = sandbox.state().join("trusted-plugins.json");
    let trusted: Value = serde_json::from_str(&fs::read_to_string(&trust_path).unwrap()).unwrap();
    let sneaky_record = trusted["plugins"]["sneaky"].clone();
    assert!(sneaky_record.is_object(), "{trusted}");
    fs::remove_file(&trust_path).unwrap();
    fs::remove_file(sandbox.state().join("trusted-plugins.json.sha256")).unwrap();
    trust_yes(sandbox, "alpha");
    let mut store: Value = serde_json::from_str(&fs::read_to_string(&trust_path).unwrap()).unwrap();
    store["plugins"]["sneaky"] = sneaky_record;
    let mut bytes = serde_json::to_vec_pretty(&store).unwrap();
    if !bytes.ends_with(b"\n") {
        bytes.push(b'\n');
    }
    fs::write(&trust_path, bytes).unwrap();
}

fn assert_trust_not_blessed(sandbox: &Sandbox) {
    let listed = sandbox.run(&["plugin", "list", "--json"]);
    assert_code(&listed, 0, "list after tamper");
    let json: Value = serde_json::from_str(stdout(&listed).trim()).unwrap();
    assert_eq!(json["trust_store"], "digest mismatch", "{json}");
    let sneaky = json["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "sneaky")
        .unwrap();
    assert_eq!(sneaky["trusted"], false, "{sneaky}");
    let path = sandbox.state().join("trusted-plugins.json");
    let digest = sha256_file(&path);
    let sidecar = fs::read_to_string(sandbox.state().join("trusted-plugins.json.sha256")).unwrap();
    assert_ne!(sidecar.trim(), digest, "sidecar was rewritten");
    let raw = fs::read_to_string(&path).unwrap();
    assert!(raw.contains("sneaky"), "{raw}");
}

// TC-4507: a hand-added trust record must not become trusted when another
// plugin is installed or removed.
#[test]
fn tc_4507_hand_added_trust_is_not_blessed() {
    let sandbox = Sandbox::new();
    plant_hand_added_trust(&sandbox);
    assert_trust_not_blessed(&sandbox);

    let gamma = install_named(&sandbox, "gamma");
    let _ = gamma;
    assert_trust_not_blessed(&sandbox);

    let alpha_src = sandbox.root.join("sources/alpha");
    let replaced = sandbox.run(&[
        "plugin",
        "install",
        &alpha_src.display().to_string(),
        "--replace",
    ]);
    assert_code(&replaced, 0, "replace other");
    assert_trust_not_blessed(&sandbox);

    let sandbox = Sandbox::new();
    plant_hand_added_trust(&sandbox);
    let removed = sandbox.run(&["plugin", "remove", "alpha"]);
    assert_code(&removed, 0, "remove other");
    assert!(!sandbox.plugins().join("alpha").exists());
    assert!(sandbox.plugins().join("sneaky").is_dir());
    assert_trust_not_blessed(&sandbox);
}

// TC-4507: agent context refuses install and remove.
#[test]
fn tc_4507_agent_context_skips_trust_and_refuses_remove() {
    let sandbox = Sandbox::new();
    let cases = [
        (
            "runplug",
            AgentContext {
                run_id: true,
                plugin_name: false,
                agent_pty: false,
            },
            "DMUXAI_RUN_ID",
        ),
        (
            "nameplug",
            AgentContext {
                run_id: false,
                plugin_name: true,
                agent_pty: false,
            },
            "DMUXAI_PLUGIN_NAME",
        ),
        (
            "ptyplug",
            AgentContext {
                run_id: false,
                plugin_name: false,
                agent_pty: true,
            },
            "DMUXAI_AGENT_PTY",
        ),
    ];
    for (name, agent, var) in cases {
        let src = sandbox.root.join("sources").join(name);
        write_plugin(&src, name, "\"./bin\"");
        let installed = sandbox.run(&["plugin", "install", src.to_str().unwrap()]);
        assert_code(&installed, 0, name);
        let mut calls = 0u32;
        let mut read = |_prompt: &str| {
            calls += 1;
            Ok::<_, std::io::Error>("yes\n".into())
        };
        let mut prompt = TrustPrompt {
            is_tty: true,
            read_line: &mut read,
        };
        let mut env = sandbox.plugin_env();
        env.agent = agent;
        let error = install_plugin(
            &env,
            &InstallOptions {
                source: src.display().to_string(),
                rev: None,
                sha256: None,
                name: None,
                replace: false,
                skip_git: false,
            },
            &mut prompt,
        )
        .unwrap_err();
        assert_eq!(error.code, 2, "{var}: {}", error.message);
        assert!(error.message.contains(var), "{}", error.message);
        assert!(
            error.message.contains("plugin install"),
            "{}",
            error.message
        );
        assert_eq!(calls, 0, "{var} showed the trust prompt");
        assert!(sandbox.plugins().join(name).is_dir(), "{var}");

        let removed = sandbox
            .command()
            .env(var, "1")
            .args(["plugin", "remove", name])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_code(&removed, 2, var);
        let err = stderr(&removed);
        assert!(err.contains(var), "{err}");
        assert!(err.contains("plugin remove"), "{err}");
        assert!(sandbox.plugins().join(name).is_dir(), "{var}");
    }

    let plain = sandbox.root.join("sources/agentplain");
    write_plugin(&plain, "agentplain", "\"./bin\"");
    let output = sandbox
        .command()
        .env("DMUXAI_RUN_ID", "1")
        .args(["plugin", "install", &plain.display().to_string()])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_code(&output, 2, "agent install refused");
    let err = stderr(&output);
    assert!(err.contains("DMUXAI_RUN_ID"), "{err}");
    assert!(err.contains("plugin install"), "{err}");
    assert!(!sandbox.plugins().join("agentplain").exists());
}
