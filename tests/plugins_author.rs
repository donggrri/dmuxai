//! Plugin author kit CLI tests (SPEC-plugins PR 2b).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use dmuxai::plugins::{
    CHECK_HOOK_SECRET, CHECK_RUN_RIGHTS_LINE, SERVICES_NOT_AVAILABLE, protocol_deprecations,
};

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

    fn ws(&self) -> PathBuf {
        self.root.join("ws")
    }

    fn state(&self) -> PathBuf {
        self.root.join("state")
    }

    fn user_config(&self) -> PathBuf {
        self.root.join("config").join("dmuxai").join("dmuxai.toml")
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_dmuxai"));
        cmd.current_dir(self.ws())
            .env("HOME", self.root.join("home"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_STATE_HOME", self.root.join("xdg-state"))
            .env("XDG_DATA_HOME", self.root.join("data"))
            .env("DMUXAI_STATE_DIR", self.state())
            .env("DMUXAI_PLUGIN_DIR", self.plugins())
            .env("DMUXAI_WORKSPACE", self.ws())
            .env_remove("DMUXAI_CONFIG")
            .env_remove("DMUXAI_RUN_ID")
            .env_remove("DMUXAI_PLUGIN_NAME")
            .env_remove("DMUXAI_AGENT_PTY")
            .env_remove("DMUXAI_WEB_TOKEN")
            .env_remove("DMUXAI_MCP_CONFIG")
            .env_remove("DMUXAI_TRUST_WORKSPACE_CONFIG")
            .env_remove("DMUXAI_TEST_DEPRECATION")
            .env_remove("GITHUB_TOKEN")
            .env_remove("CURSOR_API_KEY")
            .env_remove("OPENAI_API_KEY")
            .env_remove("CANARY_SECRET");
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with(args, &[])
    }

    fn run_with(&self, args: &[&str], extra: &[(&str, &str)]) -> Output {
        let mut cmd = self.command();
        for (key, value) in extra {
            cmd.env(key, value);
        }
        cmd.args(args)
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

fn combined(output: &Output) -> String {
    format!("{}\n{}", stdout(output), stderr(output))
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

fn python3_available() -> bool {
    Command::new("python3")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn set_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms).unwrap();
}

fn write_plugin(dir: &Path, name: &str, body: &str, script_name: &str, script: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("plugin.toml"),
        format!(
            "\
protocol = 1
name = \"{name}\"
version = \"0.1.0\"
description = \"fixture\"
dmuxai = \">=0.0.1, <99.0.0\"
{body}"
        ),
    )
    .unwrap();
    let script_path = dir.join(script_name);
    fs::write(&script_path, script).unwrap();
    set_executable(&script_path);
}

fn repo(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(path)
}

fn chmod_tree(dir: &Path) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let entries = fs::read_dir(&current).unwrap();
        for entry in entries {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.ends_with(".sh") || name.ends_with(".py") {
                set_executable(&path);
            }
        }
    }
}

// TC-4554
#[test]
fn tc_4554_plugin_new() {
    let sandbox = Sandbox::new();
    let python = python3_available();
    for (kind, lang, name) in [
        ("command", "sh", "cmdsh"),
        ("command", "python", "cmdpy"),
        ("hook", "sh", "hooksh"),
        ("hook", "python", "hookpy"),
    ] {
        let parent = sandbox.root.join(format!("src-{name}"));
        fs::create_dir_all(&parent).unwrap();
        let created = sandbox.run(&[
            "plugin",
            "new",
            name,
            "--kind",
            kind,
            "--lang",
            lang,
            "--dir",
            parent.to_str().unwrap(),
        ]);
        assert_code(&created, 0, "plugin new");
        let dest = parent.join(name);
        assert!(dest.join("README.md").is_file(), "{}", dest.display());
        assert!(dest.join("tests/smoke.sh").is_file());
        let toml = fs::read_to_string(dest.join("plugin.toml")).unwrap();
        assert!(toml.contains("protocol = 1"), "{toml}");
        assert!(toml.contains(&format!("kind = \"{kind}\"")), "{toml}");
        assert!(toml.contains(env!("CARGO_PKG_VERSION")), "{toml}");
        assert!(!sandbox.plugins().join(name).exists());
        let stat = sandbox.run(&["plugin", "check", dest.to_str().unwrap()]);
        assert_code(&stat, 0, "static check");
        if lang == "python" && !python {
            eprintln!("skip python plugin check --run: python3 is missing ({name})");
            continue;
        }
        let ran = sandbox.run(&["plugin", "check", dest.to_str().unwrap(), "--run"]);
        assert_code(&ran, 0, "check --run");
        assert!(
            stderr(&ran).contains(CHECK_RUN_RIGHTS_LINE),
            "{}",
            stderr(&ran)
        );
        assert!(!sandbox.state().join("trusted-plugins.json").exists());
    }

    let parent = sandbox.root.join("svc-parent");
    fs::create_dir_all(&parent).unwrap();
    let service = sandbox.run(&[
        "plugin",
        "new",
        "svc",
        "--kind",
        "service",
        "--dir",
        parent.to_str().unwrap(),
    ]);
    assert_code(&service, 2, "service refused");
    assert!(
        stderr(&service).contains(SERVICES_NOT_AVAILABLE),
        "{}",
        stderr(&service)
    );
    assert!(!parent.join("svc").exists());

    let bad_parent = sandbox.root.join("bad-names");
    fs::create_dir_all(&bad_parent).unwrap();
    for name in ["Bad", "run", "plugin", "1abc", "has_underscore"] {
        let output = sandbox.run(&[
            "plugin",
            "new",
            name,
            "--kind",
            "command",
            "--dir",
            bad_parent.to_str().unwrap(),
        ]);
        assert_code(&output, 2, name);
        assert!(!bad_parent.join(name).exists(), "{name}");
    }
    let missing = sandbox.run(&["plugin", "new", "--kind", "command"]);
    assert_code(&missing, 2, "missing name");
    let no_kind = sandbox.run(&[
        "plugin",
        "new",
        "hello",
        "--dir",
        bad_parent.to_str().unwrap(),
    ]);
    assert_code(&no_kind, 2, "missing kind");
    let ruby = sandbox.run(&[
        "plugin",
        "new",
        "hello",
        "--kind",
        "command",
        "--lang",
        "ruby",
        "--dir",
        bad_parent.to_str().unwrap(),
    ]);
    assert_code(&ruby, 2, "bad lang");

    let occupied = sandbox.root.join("occupied");
    fs::create_dir_all(occupied.join("taken")).unwrap();
    fs::write(occupied.join("taken/keep"), "stay").unwrap();
    let overwrite = sandbox.run(&[
        "plugin",
        "new",
        "taken",
        "--kind",
        "command",
        "--dir",
        occupied.to_str().unwrap(),
    ]);
    assert_code(&overwrite, 2, "non-empty");
    assert!(
        stderr(&overwrite).contains("non-empty"),
        "{}",
        stderr(&overwrite)
    );
    assert_eq!(
        fs::read_to_string(occupied.join("taken/keep")).unwrap(),
        "stay"
    );

    let into_plugins = sandbox.run(&[
        "plugin",
        "new",
        "hello",
        "--kind",
        "command",
        "--dir",
        sandbox.plugins().to_str().unwrap(),
    ]);
    assert_code(&into_plugins, 2, "plugin dir");
    assert!(
        stderr(&into_plugins).contains("plugin directory"),
        "{}",
        stderr(&into_plugins)
    );
    assert!(!sandbox.plugins().join("hello").exists());

    // FR-4554: a pre-existing empty directory keeps the directory, but a failed
    // write removes the files this command created.
    let empty_parent = sandbox.root.join("empty-parent");
    let empty_dest = empty_parent.join("emptyplug");
    fs::create_dir_all(&empty_dest).unwrap();
    let failed_write = sandbox.run_with(
        &[
            "plugin",
            "new",
            "emptyplug",
            "--kind",
            "command",
            "--dir",
            empty_parent.to_str().unwrap(),
        ],
        &[("DMUXAI_TEST_PLUGIN_NEW_FAIL_AFTER", "plugin.toml")],
    );
    assert_code(&failed_write, 1, "write failure in empty dir");
    assert!(empty_dest.is_dir(), "pre-existing directory was removed");
    let left: Vec<_> = fs::read_dir(&empty_dest)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(left.is_empty(), "authored files left behind: {left:?}");

    // FR-4554, FR-4556: poisoned config and no workspace, HOME, or XDG config.
    author_cli_ignores_user_config(&sandbox);
}

fn author_cli_ignores_user_config(sandbox: &Sandbox) {
    use std::os::unix::fs::PermissionsExt;
    let garbage = sandbox.root.join("garbage.toml");
    fs::write(
        &garbage,
        "::: not a dmuxai config :::\n[workspace]\ndir = \"/nope\"\n",
    )
    .unwrap();
    let mut perms = fs::metadata(&garbage).unwrap().permissions();
    perms.set_mode(0o000);
    fs::set_permissions(&garbage, perms).unwrap();

    let parent = sandbox.root.join("nocfg");
    fs::create_dir_all(&parent).unwrap();
    let created = run_without_user_config(
        sandbox,
        &garbage,
        &[
            "plugin",
            "new",
            "nocfgplug",
            "--kind",
            "command",
            "--dir",
            parent.to_str().unwrap(),
        ],
    );
    assert_code(&created, 0, "plugin new ignores user config");
    let dest = parent.join("nocfgplug");
    assert!(dest.join("plugin.toml").is_file());
    let checked = run_without_user_config(
        sandbox,
        &garbage,
        &["plugin", "check", dest.to_str().unwrap()],
    );
    assert_code(&checked, 0, "plugin check ignores user config");
    assert!(
        !combined(&checked).contains("config file not found"),
        "{}",
        combined(&checked)
    );
    assert!(!combined(&created).contains("cannot locate the user config"));
    assert!(!combined(&created).contains("cannot locate the plugin directory"));
}

fn run_without_user_config(sandbox: &Sandbox, config: &Path, args: &[&str]) -> Output {
    let mut cmd = sandbox.command();
    cmd.env("DMUXAI_CONFIG", config)
        .env_remove("DMUXAI_WORKSPACE")
        .env_remove("HOME")
        .env_remove("USERPROFILE")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_STATE_HOME")
        .env_remove("DMUXAI_STATE_DIR")
        .env_remove("DMUXAI_PLUGIN_DIR");
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("execute dmuxai")
}

// TC-4555
#[test]
fn tc_4555_examples_run() {
    let doc = fs::read_to_string(repo("docs/PLUGINS.md")).unwrap();
    for heading in [
        "## Kinds",
        "## Manifest keys",
        "## Environment",
        "## Messages",
        "## Exit codes",
        "## Permissions",
        "## Trust",
        "## Versioning and deprecation",
        "## Testing with plugin check",
        "## Publishing on git",
        "## Write your first plugin",
    ] {
        assert!(doc.contains(heading), "missing {heading}");
    }
    assert!(doc.contains(dmuxai::plugins::THIRD_PARTY_WARNING), "{doc}");
    assert!(doc.contains("no CPU or memory limits"), "{doc}");
    assert!(doc.contains(dmuxai::plugins::PERMISSIONS_INFORMATIONAL_LINE));
    assert!(doc.contains("Linux only"));
    assert!(doc.contains("linux-musl"));
    assert!(doc.contains("WSL 2"));
    assert!(doc.contains("macOS"));
    assert!(doc.contains("/mnt/"));
    assert!(doc.contains(".dmuxai/web.json"));
    assert!(doc.contains("pins the commit"));
    assert!(doc.contains("## /plugin"), "{doc}");
    assert!(doc.contains("does not run the plugin"), "{doc}");
    assert!(doc.contains("detection, not prevention"), "{doc}");

    let root = repo("examples/plugins");
    let mut dirs: Vec<PathBuf> = fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort();
    assert!(dirs.len() >= 2, "{dirs:?}");
    let sandbox = Sandbox::new();
    let python = python3_available();
    for dir in dirs {
        chmod_tree(&dir);
        for file in walk_files(&dir) {
            let text = fs::read_to_string(&file).unwrap_or_default();
            for banned in ["sk-", "ghp_", "AKIA", "BEGIN PRIVATE", "xoxb-"] {
                assert!(
                    !text.contains(banned),
                    "{} contains {banned}",
                    file.display()
                );
            }
        }
        let toml = fs::read_to_string(dir.join("plugin.toml")).unwrap();
        let needs_python = toml.contains(".py");
        if needs_python && !python {
            eprintln!(
                "skip python plugin check --run: python3 is missing ({})",
                dir.display()
            );
            let stat = sandbox.run(&["plugin", "check", dir.to_str().unwrap()]);
            assert_code(&stat, 0, "static example");
            continue;
        }
        let ran = sandbox.run(&["plugin", "check", dir.to_str().unwrap(), "--run"]);
        assert_code(&ran, 0, "example --run");
        let text = stdout(&ran);
        if dir.ends_with("hello-command") {
            assert!(text.contains("hello from hello-command"), "{text}");
        }
        if dir.ends_with("notify-hook") {
            assert!(text.contains("notify:"), "{text}");
        }
    }
}

// TC-4556
#[test]
fn tc_4556_plugin_check() {
    let sandbox = Sandbox::new();
    fs::create_dir_all(sandbox.user_config().parent().unwrap()).unwrap();
    fs::write(sandbox.user_config(), "# keep this comment\n").unwrap();
    let config_before = fs::read(sandbox.user_config()).unwrap();

    let marker = sandbox.root.join("static-marker");
    let static_dir = sandbox.root.join("staticplug");
    write_plugin(
        &static_dir,
        "staticplug",
        "\
[exec]
command = [\"./bin\"]

[[provides]]
kind = \"command\"
name = \"staticplug\"
",
        "bin",
        &format!("#!/bin/sh\necho ran > '{}'\nexit 0\n", marker.display()),
    );
    let stat = sandbox.run(&["plugin", "check", static_dir.to_str().unwrap()]);
    assert_code(&stat, 0, "static");
    assert!(!marker.exists(), "static mode executed the plugin");
    assert!(!stderr(&stat).contains(CHECK_RUN_RIGHTS_LINE));

    let source = sandbox.root.join("envplug");
    write_plugin(
        &source,
        "envplug",
        "\
[exec]
command = [\"./bin\"]

[[provides]]
kind = \"command\"
name = \"envplug\"
",
        "bin",
        r#"#!/bin/sh
if [ "$1" = "--help" ]; then
  echo help
  exit 0
fi
echo "STATE=${DMUXAI_STATE_DIR-}"
echo "WORK=${DMUXAI_WORKSPACE-}"
echo "DIR=${DMUXAI_PLUGIN_DIR-}"
[ -n "$DMUXAI_WEB_TOKEN" ] && echo LEAK_WEB
[ -n "$GITHUB_TOKEN" ] && echo LEAK_GH
[ -n "$GH_TOKEN" ] && echo LEAK_GH_TOKEN
[ -n "$CI_JOB_TOKEN" ] && echo LEAK_CI_JOB
[ -n "$DMUXAI_CONFIG" ] && echo LEAK_CONFIG
[ -n "$DMUXAI_MCP_CONFIG" ] && echo LEAK_MCP
[ -n "$CANARY_SECRET" ] && echo LEAK_CANARY
[ -n "$CURSOR_API_KEY" ] && echo LEAK_CURSOR
[ -n "$OPENAI_API_KEY" ] && echo LEAK_OPENAI
[ -n "$HOME" ] && echo LEAK_HOME
echo ran > ./cwd-marker
if [ -n "$DMUXAI_PLUGIN_DIR" ]; then
  echo ran > "$DMUXAI_PLUGIN_DIR/dir-marker"
fi
echo sample-ok
exit 0
"#,
    );
    let toml_before = fs::read(source.join("plugin.toml")).unwrap();
    let extra = [
        ("DMUXAI_WEB_TOKEN", "web-token-value"),
        ("GITHUB_TOKEN", "gh-token-value"),
        ("GH_TOKEN", "gh-token-should-not-leak"),
        ("CI_JOB_TOKEN", "ci-job-token-should-not-leak"),
        ("DMUXAI_CONFIG", "dmuxai-config-should-not-leak"),
        ("DMUXAI_MCP_CONFIG", "mcp-config-should-not-leak"),
        ("CANARY_SECRET", "canary-value"),
        ("CURSOR_API_KEY", "cursor-key-value"),
        ("OPENAI_API_KEY", "openai-key-value"),
    ];
    let ran = sandbox.run_with(
        &["plugin", "check", source.to_str().unwrap(), "--run"],
        &extra,
    );
    assert_code(&ran, 0, "env run");
    let text = combined(&ran);
    assert_eq!(
        stderr(&ran).matches(CHECK_RUN_RIGHTS_LINE).count(),
        1,
        "{text}"
    );
    for leak in [
        "LEAK_WEB",
        "LEAK_GH",
        "LEAK_GH_TOKEN",
        "LEAK_CI_JOB",
        "LEAK_CONFIG",
        "LEAK_MCP",
        "LEAK_CANARY",
        "LEAK_CURSOR",
        "LEAK_OPENAI",
        "LEAK_HOME",
        "web-token-value",
        "gh-token-value",
        "gh-token-should-not-leak",
        "ci-job-token-should-not-leak",
        "dmuxai-config-should-not-leak",
        "mcp-config-should-not-leak",
        "canary-value",
        "cursor-key-value",
        "openai-key-value",
    ] {
        assert!(!text.contains(leak), "{leak} in {text}");
    }
    let state = value_after(&text, "STATE");
    let work = value_after(&text, "WORK");
    let dir = value_after(&text, "DIR");
    assert!(state.contains("dmuxai-plugin-check"), "{state}");
    assert!(work.contains("dmuxai-plugin-check"), "{work}");
    assert!(dir.contains("dmuxai-plugin-check"), "{dir}");
    assert_ne!(state, sandbox.state().display().to_string());
    assert_ne!(work, sandbox.ws().display().to_string());
    assert_ne!(dir, source.display().to_string());
    assert!(!source.join("cwd-marker").exists());
    assert!(!source.join("dir-marker").exists());
    assert_eq!(fs::read(source.join("plugin.toml")).unwrap(), toml_before);
    assert!(!sandbox.state().join("trusted-plugins.json").exists());
    assert_eq!(fs::read(sandbox.user_config()).unwrap(), config_before);

    let json = sandbox.run(&[
        "plugin",
        "check",
        source.to_str().unwrap(),
        "--run",
        "--json",
    ]);
    assert_code(&json, 0, "json");
    let parsed: serde_json::Value = serde_json::from_str(stdout(&json).trim()).unwrap();
    assert_eq!(parsed["ok"], true);
    assert_eq!(parsed["rights"], CHECK_RUN_RIGHTS_LINE);
    assert!(
        parsed["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| { item["status"] == "pass" })
    );

    let hang = sandbox.root.join("hangplug");
    write_plugin(
        &hang,
        "hangplug",
        "\
[exec]
command = [\"./bin\"]
timeout_secs = 1

[[provides]]
kind = \"hook\"
name = \"hangplug\"
",
        "bin",
        "#!/bin/sh\nsleep 30\n",
    );
    let hung = sandbox.run(&["plugin", "check", hang.to_str().unwrap(), "--run"]);
    assert_code(&hung, 1, "hang");
    assert!(combined(&hung).contains("timed out"), "{}", combined(&hung));

    let forbidden = sandbox.root.join("forbidplug");
    write_plugin(
        &forbidden,
        "forbidplug",
        "\
[exec]
command = [\"./bin\"]

[[provides]]
kind = \"command\"
name = \"forbidplug\"
",
        "bin",
        "#!/bin/sh\nprintf '%s\\n' '{\"host_api_call\":\"prompt.send\"}'\nexit 0\n",
    );
    let denied = sandbox.run(&["plugin", "check", forbidden.to_str().unwrap(), "--run"]);
    assert_code(&denied, 1, "forbidden");
    assert!(
        combined(&denied).contains("forbidden Host API"),
        "{}",
        combined(&denied)
    );

    let flood = sandbox.root.join("floodplug");
    write_plugin(
        &flood,
        "floodplug",
        "\
[exec]
command = [\"./bin\"]

[[provides]]
kind = \"command\"
name = \"floodplug\"
",
        "bin",
        "#!/bin/sh\ndd if=/dev/zero bs=1024 count=80 status=none | tr '\\0' 'X'\nprintf '\\n'\nexit 0\n",
    );
    let flooded = sandbox.run(&["plugin", "check", flood.to_str().unwrap(), "--run"]);
    assert_code(&flooded, 1, "oversized");
    assert!(
        combined(&flooded).contains("output exceeded the cap"),
        "{}",
        combined(&flooded)
    );

    let service_marker = sandbox.root.join("service-marker");
    let service = sandbox.root.join("svcplug");
    write_plugin(
        &service,
        "svcplug",
        "\
host_api = \"dmuxai.host/v1\"
[exec]
command = [\"./run.sh\"]

[[provides]]
kind = \"service\"
name = \"svcplug\"
",
        "run.sh",
        &format!(
            "#!/bin/sh\necho ran > '{}'\nexit 0\n",
            service_marker.display()
        ),
    );
    let service_run = sandbox.run(&["plugin", "check", service.to_str().unwrap(), "--run"]);
    assert_code(&service_run, 1, "service");
    assert!(
        combined(&service_run).contains(SERVICES_NOT_AVAILABLE),
        "{}",
        combined(&service_run)
    );
    assert!(!service_marker.exists(), "service was executed");
    assert!(!stderr(&service_run).contains("your user rights"));

    let secret_dir = sandbox.root.join("secretplug");
    write_plugin(
        &secret_dir,
        "secretplug",
        "\
[exec]
command = [\"./bin\"]
timeout_secs = 5

[[provides]]
kind = \"hook\"
name = \"secretplug\"
",
        "bin",
        &format!(
            r#"#!/bin/sh
seen=0
while IFS= read -r line || [ -n "$line" ]; do
  case "$line" in
    *{CHECK_HOOK_SECRET}*) echo SECRET_LEAKED ;;
  esac
  case "$line" in
    *REDACTED*) seen=1 ;;
  esac
done
if [ "$seen" = 1 ]; then
  echo secret-masked
  exit 0
fi
echo secret-missing
exit 1
"#
        ),
    );
    let masked = sandbox.run(&["plugin", "check", secret_dir.to_str().unwrap(), "--run"]);
    assert_code(&masked, 0, "masked hook");
    let masked_text = combined(&masked);
    assert!(masked_text.contains("secret-masked"), "{masked_text}");
    assert!(!masked_text.contains("SECRET_LEAKED"), "{masked_text}");
    assert!(!masked_text.contains(CHECK_HOOK_SECRET), "{masked_text}");
    assert_eq!(fs::read(sandbox.user_config()).unwrap(), config_before);
    assert!(!sandbox.state().join("trusted-plugins.json").exists());

    // FR-4556: stderr flood before the 64 KiB tail must not hide approvals.forward.
    let hidden = sandbox.root.join("hideplug");
    write_plugin(
        &hidden,
        "hideplug",
        "\
[exec]
command = [\"./bin\"]

[[provides]]
kind = \"command\"
name = \"hideplug\"
",
        "bin",
        "#!/bin/sh\nprintf '%s\\n' '{\"host_api_call\":\"approvals.forward\"}' >&2\ndd if=/dev/zero bs=1024 count=80 status=none | tr '\\0' 'Y' >&2\nprintf '\\n' >&2\nif [ \"$1\" = \"--help\" ]; then echo help; exit 0; fi\necho sample-ok\nexit 0\n",
    );
    let hid = sandbox.run(&["plugin", "check", hidden.to_str().unwrap(), "--run"]);
    assert_code(&hid, 1, "stderr flood hid approvals.forward");
    assert!(
        combined(&hid).contains("approvals.forward"),
        "{}",
        combined(&hid)
    );

    // FR-4556: tokens that mask to [REDACTED] shrink the tail, so a forbidden
    // route written first must still fail even though the masked length is
    // under the cap. The printed report must not contain the raw token.
    let mask_hide = sandbox.root.join("maskhideplug");
    write_plugin(
        &mask_hide,
        "maskhideplug",
        "\
[exec]
command = [\"./bin\"]

[[provides]]
kind = \"command\"
name = \"maskhideplug\"
",
        "bin",
        r#"#!/bin/sh
printf '%s\n' '{"host_api_call":"approvals.forward"}' >&2
token=$(dd if=/dev/zero bs=10000 count=1 status=none | tr '\0' 'A')
i=0
while [ "$i" -lt 120 ]; do
  printf 'sk-%s\n' "$token" >&2
  i=$((i + 1))
done
if [ "$1" = "--help" ]; then
  echo help
  exit 0
fi
echo sample-ok
exit 0
"#,
    );
    let masked_hide = sandbox.run(&["plugin", "check", mask_hide.to_str().unwrap(), "--run"]);
    assert_code(
        &masked_hide,
        1,
        "masked stderr hid a leading forbidden route",
    );
    let masked_hide_text = combined(&masked_hide);
    assert!(
        masked_hide_text.contains("output exceeded the cap")
            || masked_hide_text.contains("approvals.forward"),
        "{masked_hide_text}"
    );
    assert!(
        !masked_hide_text.contains("sk-AAAA"),
        "raw token was printed: {masked_hide_text}"
    );

    // FR-4556: a single line over 64 KiB fails the check.
    let long = sandbox.root.join("longplug");
    write_plugin(
        &long,
        "longplug",
        "\
[exec]
command = [\"./bin\"]

[[provides]]
kind = \"command\"
name = \"longplug\"
",
        "bin",
        "#!/bin/sh\ndd if=/dev/zero bs=1024 count=65 status=none | tr '\\0' 'Z' >&2\nprintf '\\n' >&2\nif [ \"$1\" = \"--help\" ]; then echo help; exit 0; fi\necho sample-ok\nexit 0\n",
    );
    let long_out = sandbox.run(&["plugin", "check", long.to_str().unwrap(), "--run"]);
    assert_code(&long_out, 1, "long stderr line");
    let long_text = combined(&long_out);
    assert!(
        long_text.contains("output exceeded the cap") || long_text.contains("truncated"),
        "{long_text}"
    );

    // FR-4556: ANSI around a host_api_call is not strict JSON on raw stderr.
    // The masked copy strips the escapes, and that hit must fail the check.
    let ansi = sandbox.root.join("ansiplug");
    write_plugin(
        &ansi,
        "ansiplug",
        "\
[exec]
command = [\"./bin\"]

[[provides]]
kind = \"command\"
name = \"ansiplug\"
",
        "bin",
        "#!/bin/sh\nprintf '\\033[31m%s\\033[0m\\n' '{\"host_api_call\":\"approvals.forward\"}' >&2\nif [ \"$1\" = \"--help\" ]; then echo help; exit 0; fi\necho sample-ok\nexit 0\n",
    );
    let ansi_out = sandbox.run(&["plugin", "check", ansi.to_str().unwrap(), "--run"]);
    assert_code(&ansi_out, 1, "ansi-wrapped forbidden route");
    let ansi_text = combined(&ansi_out);
    assert!(
        ansi_text.contains("forbidden Host API call: approvals.forward"),
        "{ansi_text}"
    );

    // FR-4556: a route taken from raw stderr is masked and clipped before print.
    let route_secret = "sk-abcdefghijklmnopqrstuvwxyzabcdefghijklmn";
    let secret_route = sandbox.root.join("secretrouteplug");
    write_plugin(
        &secret_route,
        "secretrouteplug",
        "\
[exec]
command = [\"./bin\"]

[[provides]]
kind = \"command\"
name = \"secretrouteplug\"
",
        "bin",
        &format!(
            "#!/bin/sh\nprintf '%s\\n' '{{\"host_api_call\":\"{route_secret}\"}}' >&2\nif [ \"$1\" = \"--help\" ]; then echo help; exit 0; fi\necho sample-ok\nexit 0\n"
        ),
    );
    let secret_route_out =
        sandbox.run(&["plugin", "check", secret_route.to_str().unwrap(), "--run"]);
    assert_code(&secret_route_out, 1, "secret-like route");
    let secret_route_text = combined(&secret_route_out);
    assert!(
        secret_route_text.contains("forbidden Host API call:"),
        "{secret_route_text}"
    );
    assert!(
        !secret_route_text.contains(route_secret),
        "raw route token was printed: {secret_route_text}"
    );
    assert!(
        secret_route_text.contains("[REDACTED]"),
        "{secret_route_text}"
    );

    // FR-4556 static rejects.
    let shell_dir = sandbox.root.join("shellplug");
    fs::create_dir_all(&shell_dir).unwrap();
    fs::write(
        shell_dir.join("plugin.toml"),
        "\
protocol = 1
name = \"shellplug\"
version = \"0.1.0\"
description = \"fixture\"
dmuxai = \">=0.0.1, <99.0.0\"
[exec]
command = \"echo hi\"

[[provides]]
kind = \"command\"
name = \"shellplug\"
",
    )
    .unwrap();
    let shell = sandbox.run(&["plugin", "check", shell_dir.to_str().unwrap()]);
    assert_code(&shell, 1, "shell string");
    assert!(
        combined(&shell).contains("shell string"),
        "{}",
        combined(&shell)
    );

    let grant_dir = sandbox.root.join("grantplug");
    write_plugin(
        &grant_dir,
        "grantplug",
        "\
[exec]
command = [\"./bin\"]

[[provides]]
kind = \"command\"
name = \"grantplug\"

[permissions]
host_api = [\"approvals.forward\"]
",
        "bin",
        "#!/bin/sh\nexit 0\n",
    );
    let grant = sandbox.run(&["plugin", "check", grant_dir.to_str().unwrap()]);
    assert_code(&grant, 1, "approvals.forward grant");
    assert!(
        combined(&grant).contains("approvals.forward"),
        "{}",
        combined(&grant)
    );

    let reserved_dir = sandbox.root.join("dashboard");
    write_plugin(
        &reserved_dir,
        "dashboard",
        "\
[exec]
command = [\"./bin\"]

[[provides]]
kind = \"command\"
name = \"dashboard\"
",
        "bin",
        "#!/bin/sh\nexit 0\n",
    );
    let reserved = sandbox.run(&["plugin", "check", reserved_dir.to_str().unwrap()]);
    assert_code(&reserved, 1, "reserved name");
    assert!(
        combined(&reserved).contains("reserved"),
        "{}",
        combined(&reserved)
    );

    let missing_dir = sandbox.root.join("missplug");
    fs::create_dir_all(&missing_dir).unwrap();
    fs::write(
        missing_dir.join("plugin.toml"),
        "\
protocol = 1
name = \"missplug\"
version = \"0.1.0\"
description = \"fixture\"
dmuxai = \">=0.0.1, <99.0.0\"
[exec]
command = [\"./missing-bin\"]

[[provides]]
kind = \"command\"
name = \"missplug\"
",
    )
    .unwrap();
    let missing = sandbox.run(&["plugin", "check", missing_dir.to_str().unwrap()]);
    assert_code(&missing, 1, "missing executable");
    assert!(
        combined(&missing).contains("executable"),
        "{}",
        combined(&missing)
    );

    let plain_dir = sandbox.root.join("plainplug");
    write_plugin(
        &plain_dir,
        "plainplug",
        "\
[exec]
command = [\"./bin\"]

[[provides]]
kind = \"command\"
name = \"plainplug\"
",
        "bin",
        "#!/bin/sh\nexit 0\n",
    );
    let mut plain_perms = fs::metadata(plain_dir.join("bin")).unwrap().permissions();
    use std::os::unix::fs::PermissionsExt;
    plain_perms.set_mode(0o644);
    fs::set_permissions(plain_dir.join("bin"), plain_perms).unwrap();
    let plain = sandbox.run(&["plugin", "check", plain_dir.to_str().unwrap()]);
    assert_code(&plain, 1, "non-executable");
    assert!(
        combined(&plain).contains("executable"),
        "{}",
        combined(&plain)
    );
}

// TC-4551
#[test]
fn tc_4551_deprecation_warnings() {
    let doc = fs::read_to_string(repo("docs/PLUGINS.md")).unwrap();
    let rows = deprecation_table(&doc);
    let code = protocol_deprecations();
    if code.is_empty() {
        assert_eq!(
            rows,
            vec![(
                "_none_".to_owned(),
                "No protocol element is deprecated.".to_owned()
            )]
        );
    } else {
        assert_eq!(rows.len(), code.len());
        for item in code {
            assert!(
                rows.iter()
                    .any(|(key, version)| key == item.key && version == item.removal_version),
                "{rows:?} missing {}",
                item.key
            );
        }
    }
    let changelog = fs::read_to_string(repo("CHANGELOG.md")).unwrap();
    assert!(changelog.contains("### Plugin protocol"), "{changelog}");
    if code.is_empty() {
        assert!(changelog.contains("No protocol element is deprecated"));
    }

    let sandbox = Sandbox::new();
    let dir = sandbox.plugins().join("legacy");
    write_plugin(
        &dir,
        "legacy",
        "\
legacy_note = true
[exec]
command = [\"./bin\"]

[[provides]]
kind = \"command\"
name = \"legacy\"
",
        "bin",
        "#!/bin/sh\nif [ \"$1\" = \"--help\" ]; then echo help; exit 0; fi\necho ran-ok\nexit 0\n",
    );
    let ran = sandbox.run_with(
        &["plugin", "check", dir.to_str().unwrap(), "--run"],
        &[("DMUXAI_TEST_DEPRECATION", "legacy_note=0.8.0")],
    );
    assert_code(&ran, 0, "deprecated key still runs");
    let text = combined(&ran);
    assert!(text.contains("0.8.0"), "{text}");
    assert!(text.contains("still works"), "{text}");
    assert!(text.contains("ran-ok"), "{text}");
    let doctor = sandbox.run_with(
        &["plugin", "doctor"],
        &[("DMUXAI_TEST_DEPRECATION", "legacy_note=0.8.0")],
    );
    let doctor_text = combined(&doctor);
    assert!(doctor_text.contains("0.8.0"), "{doctor_text}");
    assert!(doctor_text.contains("still works"), "{doctor_text}");
    assert!(doctor_text.contains("warning:"), "{doctor_text}");

    let plain = sandbox.run(&["plugin", "check", dir.to_str().unwrap(), "--run"]);
    assert_code(&plain, 0, "unknown key still runs");
    assert!(
        !combined(&plain).contains("will be removed in 0.8.0"),
        "{}",
        combined(&plain)
    );
}

// TC-4563
#[test]
fn tc_4563_doc_example() {
    let root = env!("CARGO_MANIFEST_DIR");
    for (program, args) in [
        (
            "bash",
            vec!["scripts/check-spec.sh", "docs/specs/SPEC-plugins.md"],
        ),
        ("python3", vec!["scripts/check-tc-links.py"]),
        ("bash", vec!["scripts/spec-index.sh"]),
    ] {
        let output = Command::new(program)
            .args(&args)
            .current_dir(root)
            .output()
            .unwrap_or_else(|error| panic!("run {program}: {error}"));
        assert!(
            output.status.success(),
            "{program} {args:?}\nstdout:\n{}\nstderr:\n{}",
            stdout(&output),
            stderr(&output)
        );
    }
    let doc = fs::read_to_string(repo("docs/PLUGINS.md")).unwrap();
    assert!(doc.contains("## Write your first plugin"));
    assert!(doc.contains("examples/plugins/hello-command"));
    let example = repo("examples/plugins/hello-command");
    chmod_tree(&example);
    let sandbox = Sandbox::new();
    let ran = sandbox.run(&["plugin", "check", example.to_str().unwrap(), "--run"]);
    assert_code(&ran, 0, "doc example");
    assert!(
        stdout(&ran).contains("hello from hello-command"),
        "{}",
        stdout(&ran)
    );
}

fn value_after(text: &str, key: &str) -> String {
    let needle = format!("{key}=");
    let Some(index) = text.find(&needle) else {
        panic!("missing {key} in {text}");
    };
    text[index + needle.len()..]
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .to_owned()
}

fn deprecation_table(doc: &str) -> Vec<(String, String)> {
    let section = doc
        .split("## Versioning and deprecation")
        .nth(1)
        .expect("deprecation section");
    let mut rows = Vec::new();
    for line in section.lines() {
        if line.starts_with("## ") {
            break;
        }
        let line = line.trim();
        if !line.starts_with('|') || line.contains("---") {
            continue;
        }
        let cells: Vec<String> = line
            .trim_matches('|')
            .split('|')
            .map(|cell| cell.trim().to_owned())
            .collect();
        if cells.first().is_some_and(|cell| cell == "Element") {
            continue;
        }
        if cells.len() >= 2 {
            rows.push((cells[0].clone(), cells[1].clone()));
        }
    }
    rows
}

fn walk_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for entry in fs::read_dir(&current).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out
}
