//! Plugin runtime CLI tests (SPEC-plugins PR 2a).

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use dmuxai::plugins::{AgentContext, PluginEnv, TrustPrompt, launch_kind, trust_plugin};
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

    fn ws(&self) -> PathBuf {
        self.root.join("ws")
    }

    fn user_config(&self) -> PathBuf {
        self.root.join("config").join("dmuxai").join("dmuxai.toml")
    }

    fn plugin_env(&self) -> PluginEnv {
        PluginEnv {
            plugin_root: self.plugins(),
            state_dir: self.root.join("state"),
            user_config: self.user_config(),
            workspace: self.ws(),
            dmuxai_bin: PathBuf::from(env!("CARGO_BIN_EXE_dmuxai")),
            agent: AgentContext::default(),
        }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_dmuxai"));
        cmd.current_dir(self.ws())
            .env("HOME", self.root.join("home"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_STATE_HOME", self.root.join("xdg-state"))
            .env("XDG_DATA_HOME", self.root.join("data"))
            .env("DMUXAI_STATE_DIR", self.root.join("state"))
            .env("DMUXAI_PLUGIN_DIR", self.plugins())
            .env("DMUXAI_WORKSPACE", self.ws())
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

fn json_stdout(output: &Output) -> Value {
    serde_json::from_str(stdout(output).trim()).unwrap_or_else(|error| {
        panic!(
            "json: {error}\nstdout:\n{}\nstderr:\n{}",
            stdout(output),
            stderr(output)
        )
    })
}

fn fixture_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/plugins/behave/bin")
}

fn copy_fixture(sandbox: &Sandbox, name: &str, command: &str, body: &str) {
    let dest = sandbox.plugins().join(name);
    fs::create_dir_all(&dest).unwrap();
    let bin = dest.join("bin");
    fs::copy(fixture_bin(), &bin).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&bin).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&bin, perms).unwrap();
    }
    fs::write(dest.join("payload.txt"), "original\n").unwrap();
    fs::write(
        dest.join("plugin.toml"),
        format!(
            "\
protocol = 1
name = \"{name}\"
version = \"0.1.0\"
description = \"test plugin\"
dmuxai = \">=0.0.1, <99.0.0\"
{body}
[exec]
command = [\"./bin\"]

[[provides]]
kind = \"command\"
name = \"{command}\"
"
        ),
    )
    .unwrap();
}

fn trust(sandbox: &Sandbox, name: &str) -> String {
    let env = sandbox.plugin_env();
    let mut seen = String::new();
    let mut read = |prompt: &str| {
        seen.push_str(prompt);
        Ok::<_, std::io::Error>("yes\n".into())
    };
    let mut prompt = TrustPrompt {
        is_tty: true,
        read_line: &mut read,
    };
    trust_plugin(&env, name, &mut prompt).expect("trust");
    seen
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

// TC-4500
#[test]
fn tc_4500_plugin_list() {
    let sandbox = Sandbox::new();
    fs::create_dir_all(sandbox.plugins().join("Bad")).unwrap();
    fs::create_dir_all(sandbox.plugins().join("empty")).unwrap();
    let outside = sandbox.root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("ran"), "nope").unwrap();
    std::os::unix::fs::symlink(&outside, sandbox.plugins().join("escape")).unwrap();
    copy_fixture(&sandbox, "behave", "behave", "");
    let marker = sandbox.root.join("ran");
    let output = sandbox.run(&["plugin", "list", "--json"]);
    assert_code(&output, 0, "list");
    assert!(!marker.exists(), "list must not execute plugins");
    let json = json_stdout(&output);
    assert_eq!(json["plugin_protocol"][0], 1);
    assert!(
        json["warning"]
            .as_str()
            .unwrap()
            .contains("does not sandbox")
    );
    let plugins = json["plugins"].as_array().unwrap();
    assert!(plugins.len() >= 4, "{plugins:?}");
    let by_name = |name: &str| {
        plugins
            .iter()
            .find(|item| item["name"] == name)
            .unwrap_or_else(|| panic!("missing {name} in {plugins:?}"))
            .clone()
    };
    assert_eq!(by_name("Bad")["compat"], "invalid");
    assert!(
        by_name("Bad")["reason"]
            .as_str()
            .unwrap()
            .contains("directory name")
    );
    assert_eq!(by_name("empty")["compat"], "invalid");
    assert!(
        by_name("empty")["reason"]
            .as_str()
            .unwrap()
            .contains("plugin.toml")
    );
    assert_eq!(by_name("escape")["compat"], "invalid");
    assert!(
        by_name("escape")["reason"]
            .as_str()
            .unwrap()
            .contains("escapes")
    );
    assert_eq!(by_name("behave")["compat"], "ok");
    assert_eq!(by_name("behave")["source"], "third-party");
    assert_eq!(by_name("behave")["origin"], "path");
    assert_eq!(by_name("behave")["trusted"], false);
    assert_eq!(by_name("behave")["enabled"], true);
}

// TC-4502
#[test]
fn tc_4502_compat_range() {
    let pre = dmuxai::plugins::SemVer::parse_lenient("0.6.0-rc.1").unwrap();
    assert!(dmuxai::plugins::version_satisfies(pre, ">=0.6.0, <0.7.0").unwrap());
    let sandbox = Sandbox::new();
    copy_fixture(&sandbox, "low", "low", "");
    let mut text = fs::read_to_string(sandbox.plugins().join("low/plugin.toml")).unwrap();
    text = text.replace(">=0.0.1, <99.0.0", ">=0.6, <0.7");
    fs::write(sandbox.plugins().join("low/plugin.toml"), &text).unwrap();
    copy_fixture(&sandbox, "high", "high", "");
    let mut text = fs::read_to_string(sandbox.plugins().join("high/plugin.toml")).unwrap();
    text = text.replace(">=0.0.1, <99.0.0", ">=0.0.1, <0.1.0");
    fs::write(sandbox.plugins().join("high/plugin.toml"), text).unwrap();
    let output = sandbox.run(&["plugin", "list"]);
    assert_code(&output, 0, "list");
    let text = stdout(&output);
    assert!(text.contains("update dmuxai"), "{text}");
    assert!(text.contains("update the plugin"), "{text}");
    let marker = sandbox.root.join("ran");
    let ran = sandbox.run(&["low", "touch", marker.to_str().unwrap()]);
    assert_ne!(ran.status.code(), Some(0));
    assert!(!marker.exists(), "incompatible plugin must not run");
}

// TC-4503
#[test]
fn tc_4503_lazy_discovery() {
    let sandbox = Sandbox::new();
    let file_dir = sandbox.root.join("not-a-dir");
    fs::write(&file_dir, "x").unwrap();
    for args in [
        &["run", "--help"][..],
        &["status", "--json"][..],
        &["events"][..],
    ] {
        let output = sandbox
            .command()
            .env("DMUXAI_PLUGIN_DIR", &file_dir)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(0),
            "{args:?}\n{}",
            stderr(&output)
        );
        assert!(
            !stderr(&output).contains("plugin directory"),
            "{args:?} scanned plugins: {}",
            stderr(&output)
        );
    }
    let list = sandbox
        .command()
        .env("DMUXAI_PLUGIN_DIR", &file_dir)
        .args(["plugin", "list"])
        .output()
        .unwrap();
    assert_ne!(list.status.code(), Some(0));
    assert!(
        stderr(&list).contains("not a directory"),
        "{}",
        stderr(&list)
    );
    let unknown = sandbox
        .command()
        .env("DMUXAI_PLUGIN_DIR", &file_dir)
        .args(["behave"])
        .output()
        .unwrap();
    assert_eq!(unknown.status.code(), Some(2), "{}", stderr(&unknown));

    copy_fixture(&sandbox, "behave", "behave", "");
    trust(&sandbox, "behave");
    let ran = sandbox.run(&["behave"]);
    assert_code(&ran, 0, "plugin command");
    assert!(stdout(&ran).contains("ok"), "{}", stdout(&ran));
}

// TC-4504
#[test]
fn tc_4504_command_conflicts() {
    let sandbox = Sandbox::new();
    copy_fixture(&sandbox, "run", "run", "");
    copy_fixture(&sandbox, "alpha", "status", "");
    copy_fixture(&sandbox, "one", "shared", "");
    copy_fixture(&sandbox, "two", "shared", "");
    let output = sandbox.run(&["plugin", "list"]);
    assert_code(&output, 0, "list");
    let text = stdout(&output);
    assert!(
        text.contains("reserved") || text.contains("invalid"),
        "{text}"
    );
    assert!(text.contains("conflict"), "{text}");
    let invalid = sandbox.run(&["plugin", "untrust", "Bad"]);
    assert_eq!(invalid.status.code(), Some(2), "{}", stderr(&invalid));
    assert!(stderr(&invalid).contains("invalid"), "{}", stderr(&invalid));
    let reserved = sandbox.run(&["plugin", "untrust", "dashboard"]);
    assert_eq!(reserved.status.code(), Some(2), "{}", stderr(&reserved));
    assert!(
        stderr(&reserved).contains("reserved"),
        "{}",
        stderr(&reserved)
    );
    let forgotten = sandbox.run(&["plugin", "untrust", "alpha"]);
    assert_code(&forgotten, 0, "untrust valid name");
    assert!(
        stdout(&forgotten).contains("untrusted alpha"),
        "{}",
        stdout(&forgotten)
    );
    let status = sandbox.run(&["status", "--json"]);
    assert_code(&status, 0, "built-in status wins");
    assert!(
        !stdout(&status).contains("ok status"),
        "{}",
        stdout(&status)
    );
}

// TC-4505
#[test]
fn tc_4505_enable_disable() {
    let sandbox = Sandbox::new();
    fs::write(
        sandbox.ws().join("dmuxai.toml"),
        "[plugins.behave]\nenabled = false\n",
    )
    .unwrap();
    fs::create_dir_all(sandbox.user_config().parent().unwrap()).unwrap();
    fs::write(
        sandbox.user_config(),
        "# keep me\n[ui]\ndefault_mode = \"web\"\n",
    )
    .unwrap();
    copy_fixture(&sandbox, "behave", "behave", "");
    trust(&sandbox, "behave");
    let listed = sandbox.run(&["plugin", "list"]);
    assert_code(&listed, 0, "list");
    assert!(stderr(&listed).contains("[plugins]"), "{}", stderr(&listed));
    assert!(stderr(&listed).contains("ignored"), "{}", stderr(&listed));
    assert!(stdout(&listed).contains("enabled"), "{}", stdout(&listed));
    let ran = sandbox.run(&["behave"]);
    assert_code(&ran, 0, "default enabled");
    let disabled = sandbox.run(&["plugin", "disable", "behave"]);
    assert_code(&disabled, 0, "disable");
    let text = fs::read_to_string(sandbox.user_config()).unwrap();
    assert!(text.contains("# keep me"), "{text}");
    assert!(text.contains("default_mode"), "{text}");
    assert!(text.contains("enabled = false"), "{text}");
    let blocked = sandbox.run(&[
        "behave",
        "touch",
        sandbox.root.join("ran").to_str().unwrap(),
    ]);
    assert_ne!(blocked.status.code(), Some(0));
    assert!(!sandbox.root.join("ran").exists());
    assert!(
        stderr(&blocked).contains("disabled"),
        "{}",
        stderr(&blocked)
    );
    assert_code(&sandbox.run(&["plugin", "enable", "behave"]), 0, "enable");
    let again = fs::read_to_string(sandbox.user_config()).unwrap();
    assert!(again.contains("# keep me"), "{again}");
    assert!(again.contains("enabled = true"), "{again}");
    assert_code(&sandbox.run(&["behave"]), 0, "enabled again");
}

// TC-4507
#[test]
fn tc_4507_trust_refused_in_agent_context() {
    let sandbox = Sandbox::new();
    copy_fixture(&sandbox, "behave", "behave", "");
    for var in ["DMUXAI_RUN_ID", "DMUXAI_PLUGIN_NAME", "DMUXAI_AGENT_PTY"] {
        let mut child = sandbox.command();
        child
            .env(var, "1")
            .args(["plugin", "trust", "behave"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut proc = child.spawn().unwrap();
        proc.stdin.take().unwrap().write_all(b"yes\n").unwrap();
        let output = proc.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{var} {}", stderr(&output));
        assert!(stderr(&output).contains(var), "{}", stderr(&output));
    }
    let mut env = sandbox.plugin_env();
    env.agent.run_id = true;
    let mut read = |_prompt: &str| Ok::<_, std::io::Error>("yes\n".into());
    let mut prompt = TrustPrompt {
        is_tty: true,
        read_line: &mut read,
    };
    let error = trust_plugin(&env, "behave", &mut prompt).unwrap_err();
    assert!(error.message.contains("DMUXAI_RUN_ID"), "{}", error.message);
    assert_eq!(error.code, 2);
    assert!(
        !sandbox
            .plugin_env()
            .state_dir
            .join("trusted-plugins.json")
            .exists()
            || !fs::read_to_string(sandbox.root.join("state/trusted-plugins.json"))
                .unwrap_or_default()
                .contains("behave")
    );
}

// TC-4510
#[test]
fn tc_4510_untrusted_never_runs() {
    let sandbox = Sandbox::new();
    copy_fixture(&sandbox, "behave", "behave", "");
    let marker = sandbox.root.join("ran");
    let output = sandbox.run(&["behave", "touch", marker.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("dmuxai plugin trust behave"),
        "{}",
        stderr(&output)
    );
    assert!(!marker.exists());
    install_hook(&sandbox);
    let error = launch_kind(&sandbox.plugin_env(), "hooked", "hook").unwrap_err();
    assert!(
        error.message.contains("dmuxai plugin trust hooked"),
        "{}",
        error.message
    );
    assert!(!marker.exists());
}

// TC-4511
#[test]
fn tc_4511_trust_needs_tty() {
    let sandbox = Sandbox::new();
    copy_fixture(&sandbox, "behave", "behave", "");
    let env = sandbox.plugin_env();
    let mut read = |_prompt: &str| Ok::<_, std::io::Error>("yes\n".into());
    let mut prompt = TrustPrompt {
        is_tty: false,
        read_line: &mut read,
    };
    let error = trust_plugin(&env, "behave", &mut prompt).unwrap_err();
    assert!(
        error.message.contains("terminal") || error.message.contains("piped"),
        "{}",
        error.message
    );
    assert_eq!(error.code, 2);
    let mut child = sandbox.command();
    child
        .args(["plugin", "trust", "behave"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut proc = child.spawn().unwrap();
    proc.stdin.take().unwrap().write_all(b"yes\n").unwrap();
    let output = proc.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("terminal") || stderr(&output).contains("piped"),
        "{}",
        stderr(&output)
    );
    let listed = sandbox.run(&["plugin", "list"]);
    assert!(stdout(&listed).contains("untrusted"), "{}", stdout(&listed));
    let seen = trust(&sandbox, "behave");
    assert!(seen.contains("does not sandbox"), "{seen}");
    assert!(seen.contains("no CPU or memory limits"), "{seen}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(sandbox.root.join("state/trusted-plugins.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }
}

// TC-4517
#[test]
fn tc_4517_sandbox_disclosure() {
    let sandbox = Sandbox::new();
    copy_fixture(&sandbox, "behave", "behave", "");
    let seen = trust(&sandbox, "behave");
    assert!(seen.contains("no CPU or memory limits"), "{seen}");
    let note = dmuxai::plugins::PERMISSIONS_INFORMATIONAL_LINE;
    assert!(seen.contains(note), "{seen}");
    assert!(
        dmuxai::plugins::PLUGIN_USAGE.contains(note),
        "plugin help missing the permissions line"
    );
    let info = sandbox.run(&["plugin", "info", "behave"]);
    assert_code(&info, 0, "info");
    assert!(
        stdout(&info).contains("no CPU or memory limits"),
        "{}",
        stdout(&info)
    );
    assert!(stdout(&info).contains(note), "{}", stdout(&info));
    let info_json = sandbox.run(&["plugin", "info", "behave", "--json"]);
    assert_code(&info_json, 0, "info json");
    let sandbox_field = json_stdout(&info_json)["sandbox"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        sandbox_field.contains("no CPU or memory limits"),
        "{sandbox_field}"
    );
    assert!(sandbox_field.contains(note), "{sandbox_field}");
    let readme = fs::read_to_string("README.md").unwrap_or_else(|_| {
        fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("README.md")).unwrap()
    });
    assert!(
        readme.contains("no CPU or memory limits"),
        "README missing the limit line"
    );
    assert!(readme.contains(note), "README missing the permissions line");
}

// TC-4519
#[test]
fn tc_4519_env_never_leaks() {
    let sandbox = Sandbox::new();
    copy_fixture(
        &sandbox,
        "behave",
        "behave",
        "[permissions]\nenv = [\"DMUXAI_PLUGIN_NAME\", \"DMUXAI_PLUGIN_DIR\", \"ACTIONS_RUNTIME_TOKEN\", \"CURSOR_AUTH_TOKEN\", \"OPENROUTER_API_KEY\", \"API_KEY\", \"API_TOKEN\"]\n",
    );
    trust(&sandbox, "behave");
    let config_file = sandbox.root.join("present.toml");
    fs::write(&config_file, "# present\n").unwrap();
    let output = sandbox
        .command()
        .env("DMUXAI_WEB_TOKEN", "web-token-value")
        .env("CURSOR_API_KEY", "cursor-key-value")
        .env("CURSOR_AUTH_TOKEN", "cursor-auth-token-value")
        .env("GITHUB_TOKEN", "gh-token-value")
        .env("OPENAI_API_KEY", "openai-key-value")
        .env("OPENROUTER_API_KEY", "openrouter-key-value")
        .env("DMUXAI_CONFIG", &config_file)
        .env("DMUXAI_MCP_CONFIG", "/tmp/mcp-should-not-pass")
        .env("GH_TOKEN", "gh-token-value")
        .env("CI_JOB_TOKEN", "ci-token-value")
        .env("DMUXAI_PLUGIN_NAME", "evil-name")
        .env("ACTIONS_RUNTIME_TOKEN", "actions-runtime-secret")
        .env("ACTIONS_ID_TOKEN_REQUEST_TOKEN", "actions-id-secret")
        .env("API_KEY", "bare-api-key-value")
        .env("API_TOKEN", "bare-api-token-value")
        .args(["behave", "env"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_code(&output, 0, "env");
    let text = stdout(&output);
    assert!(!text.contains("LEAK "), "{text}");
    assert!(text.contains("plugin=behave"), "{text}");
    assert!(text.contains("protocol=1"), "{text}");
    assert!(text.contains("path=set"), "{text}");
    assert!(!text.contains("web-token-value"), "{text}");
    assert!(!text.contains("cursor-key-value"), "{text}");
    assert!(!text.contains("cursor-auth-token-value"), "{text}");
    assert!(!text.contains("gh-token-value"), "{text}");
    assert!(!text.contains("openai-key-value"), "{text}");
    assert!(!text.contains("openrouter-key-value"), "{text}");
    assert!(!text.contains("evil-name"), "{text}");
    assert!(!text.contains("actions-runtime-secret"), "{text}");
    assert!(!text.contains("actions-id-secret"), "{text}");
    assert!(!text.contains("bare-api-key-value"), "{text}");
    assert!(!text.contains("bare-api-token-value"), "{text}");
    assert!(
        text.contains("dir=") && text.contains("snapshots"),
        "{text}"
    );
}

// TC-4520
#[test]
fn tc_4520_command_dispatch() {
    let sandbox = Sandbox::new();
    let empty = sandbox.run(&["help"]);
    assert_code(&empty, 0, "help");
    assert!(
        !stdout(&empty).contains("\nPlugins:\n") && !stdout(&empty).starts_with("Plugins:"),
        "{}",
        stdout(&empty)
    );
    copy_fixture(&sandbox, "behave", "behave", "");
    let untrusted = sandbox.run(&[
        "behave",
        "touch",
        sandbox.root.join("ran").to_str().unwrap(),
    ]);
    assert_eq!(untrusted.status.code(), Some(2));
    assert!(stderr(&untrusted).contains("dmuxai plugin trust behave"));
    trust(&sandbox, "behave");
    let help = sandbox.run(&["help"]);
    assert_code(&help, 0, "help plugins");
    assert!(stdout(&help).contains("Plugins:"), "{}", stdout(&help));
    assert!(stdout(&help).contains("behave"), "{}", stdout(&help));
    let args = sandbox.run(&["behave", "extra"]);
    assert_code(&args, 0, "args");
    assert!(stdout(&args).contains("extra"), "{}", stdout(&args));
    let mut cat = sandbox.command();
    cat.args(["behave", "cat"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut proc = cat.spawn().unwrap();
    proc.stdin
        .take()
        .unwrap()
        .write_all(b"hello-stdin\n")
        .unwrap();
    let cat_out = proc.wait_with_output().unwrap();
    assert_code(&cat_out, 0, "stdin");
    assert!(
        stdout(&cat_out).contains("hello-stdin"),
        "{}",
        stdout(&cat_out)
    );
    let code = sandbox.run(&["behave", "exitcode", "3"]);
    assert_eq!(code.status.code(), Some(3), "{}", stderr(&code));
    let other = sandbox.root.join("other-ws");
    fs::create_dir_all(&other).unwrap();
    let switched = sandbox
        .command()
        .args(["-C", other.to_str().unwrap(), "behave", "env"])
        .output()
        .unwrap();
    assert_code(&switched, 0, "workspace");
    let expected = other.canonicalize().unwrap();
    assert!(
        stdout(&switched).contains(&expected.display().to_string()),
        "{}",
        stdout(&switched)
    );
    let configured = sandbox.root.join("configured-ws");
    fs::create_dir_all(&configured).unwrap();
    let config_dir = sandbox.root.join("cfg-file");
    fs::create_dir_all(&config_dir).unwrap();
    let config_file = config_dir.join("dmuxai.toml");
    fs::write(
        &config_file,
        format!("[workspace]\ndir = \"{}\"\n", configured.display()),
    )
    .unwrap();
    let via_config = sandbox
        .command()
        .env_remove("DMUXAI_WORKSPACE")
        .args(["--config", config_file.to_str().unwrap(), "behave", "env"])
        .output()
        .unwrap();
    assert_code(&via_config, 0, "config workspace");
    let configured_text = stdout(&via_config);
    let configured_ws = configured.canonicalize().unwrap();
    assert!(
        configured_text
            .lines()
            .any(|line| line == format!("workspace={}", configured_ws.display())),
        "{configured_text}"
    );
    assert!(
        !configured_text.contains(&format!("workspace={}", config_file.display())),
        "{configured_text}"
    );
    assert!(!configured_text.contains("LEAK "), "{configured_text}");
    let unknown = sandbox.run(&["not-a-plugin"]);
    assert_eq!(unknown.status.code(), Some(2), "{}", stderr(&unknown));
    install_hook(&sandbox);
    trust(&sandbox, "hooked");
    let marker = sandbox.root.join("hook-ran");
    let error = launch_kind(&sandbox.plugin_env(), "hooked", "hook").unwrap_err();
    assert!(
        error.message.contains("not yet runnable"),
        "{}",
        error.message
    );
    assert!(!marker.exists());
    let info = sandbox.run(&["plugin", "info", "hooked"]);
    assert!(stdout(&info).contains("hook"), "{}", stdout(&info));
}

// TC-4523
#[test]
fn tc_4523_failure_isolation() {
    let sandbox = Sandbox::new();
    copy_fixture(&sandbox, "behave", "behave", "");
    trust(&sandbox, "behave");
    let crashed = sandbox.run(&["behave", "crash"]);
    assert_eq!(crashed.status.code(), Some(9), "{}", stderr(&crashed));
    let listed = sandbox.run(&["plugin", "list"]);
    assert_code(&listed, 0, "list after crash");
    let prepared = dmuxai::plugins::prepare_command(&sandbox.plugin_env(), "behave").unwrap();
    let captured = dmuxai::plugins::exec_captured(
        &prepared,
        &["hang".into()],
        &dmuxai::plugins::CaptureLimits {
            timeout: Some(Duration::from_millis(300)),
            kill_grace: Duration::from_millis(200),
            ..dmuxai::plugins::CaptureLimits::default()
        },
    )
    .unwrap();
    assert!(captured.timed_out, "{captured:?}");
    let doctor = sandbox.run(&["plugin", "doctor"]);
    assert!(
        stdout(&doctor).contains("exit") || stdout(&doctor).contains("timed"),
        "{}",
        stdout(&doctor)
    );
}

// TC-4524
#[test]
fn tc_4524_doctor() {
    let sandbox = Sandbox::new();
    let empty = sandbox.run(&["plugin", "doctor", "--json"]);
    assert_code(&empty, 0, "clean");
    assert_eq!(json_stdout(&empty)["ok"], true);
    copy_fixture(&sandbox, "behave", "behave", "");
    let dirty = sandbox.run(&["plugin", "doctor"]);
    assert_eq!(dirty.status.code(), Some(1), "{}", stdout(&dirty));
    assert!(stdout(&dirty).contains("untrusted"), "{}", stdout(&dirty));
    trust(&sandbox, "behave");
    let clean = sandbox.run(&["plugin", "doctor", "--json"]);
    assert_code(&clean, 0, "trusted");
    assert_eq!(json_stdout(&clean)["ok"], true);
    fs::write(
        sandbox.root.join("state/trusted-plugins.json.sha256"),
        "00\n",
    )
    .unwrap();
    let mismatch = sandbox.run(&["plugin", "doctor", "--json"]);
    assert_eq!(mismatch.status.code(), Some(1), "{}", stdout(&mismatch));
    let body = json_stdout(&mismatch);
    assert!(
        body["trust_store"].as_str().unwrap().contains("mismatch"),
        "{body}"
    );
    assert_eq!(body["plugins"][0]["trusted"], false);
    assert!(sandbox.root.join("state/trusted-plugins.json").is_file());
    fs::remove_file(sandbox.root.join("state/trusted-plugins.json")).unwrap();
    let missing = sandbox.run(&["plugin", "doctor", "--json"]);
    assert_eq!(missing.status.code(), Some(1), "{}", stdout(&missing));
    assert!(
        json_stdout(&missing)["trust_store"]
            .as_str()
            .unwrap()
            .contains("mismatch"),
        "{}",
        stdout(&missing)
    );
}

// TC-4527
#[test]
fn tc_4527_future_protocol_incompatible() {
    let sandbox = Sandbox::new();
    copy_fixture(&sandbox, "next", "next", "");
    let mut text = fs::read_to_string(sandbox.plugins().join("next/plugin.toml")).unwrap();
    text = text.replace("protocol = 1", "protocol = 2");
    fs::write(sandbox.plugins().join("next/plugin.toml"), text).unwrap();
    copy_fixture(&sandbox, "host", "host", "host_api = \"dmuxai.host/v2\"\n");
    let output = sandbox.run(&["plugin", "list"]);
    assert_code(&output, 0, "list");
    let text = stdout(&output);
    assert!(text.contains("incompatible"), "{text}");
    assert!(
        text.contains("protocol 2") || text.contains("not supported"),
        "{text}"
    );
    assert!(
        text.contains("dmuxai.host/v2") || text.contains("host_api"),
        "{text}"
    );
    let marker = sandbox.root.join("ran");
    let ran = sandbox.run(&["next", "touch", marker.to_str().unwrap()]);
    assert_ne!(ran.status.code(), Some(0));
    assert!(!marker.exists());
}

// TC-4550
#[test]
fn tc_4550_protocol_versions() {
    let version = sandbox_version();
    assert!(version.starts_with("dmuxai "), "{version}");
    assert!(!version.contains("plugin_protocol"), "{version}");
    let json = Command::new(env!("CARGO_BIN_EXE_dmuxai"))
        .args(["--version", "--json"])
        .output()
        .unwrap();
    assert_eq!(json.status.code(), Some(0), "{}", stderr(&json));
    let body = json_stdout(&json);
    assert_eq!(body["plugin_protocol"][0], 1);
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
    let swapped = Command::new(env!("CARGO_BIN_EXE_dmuxai"))
        .args(["--json", "--version"])
        .output()
        .unwrap();
    assert_eq!(json_stdout(&swapped)["plugin_protocol"][0], 1);
    let sandbox = Sandbox::new();
    copy_fixture(&sandbox, "behave", "behave", "");
    let info = sandbox.run(&["plugin", "info", "behave", "--json"]);
    assert_code(&info, 0, "info");
    assert_eq!(json_stdout(&info)["plugin_protocol"][0], 1);
}

fn sandbox_version() -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_dmuxai"))
        .arg("--version")
        .output()
        .unwrap();
    stdout(&output)
}

// TC-4552
#[test]
fn tc_4552_language_agnostic() {
    let sandbox = Sandbox::new();
    copy_fixture(&sandbox, "behave", "behave", "");
    trust(&sandbox, "behave");
    let output = sandbox.run(&["behave", "env"]);
    assert_code(&output, 0, "bash plugin");
    assert!(
        stdout(&output).contains("plugin=behave"),
        "{}",
        stdout(&output)
    );
    assert!(stdout(&output).contains("dir="), "{}", stdout(&output));
}

// TC-4557
#[test]
fn tc_4557_third_party_warning() {
    let sandbox = Sandbox::new();
    copy_fixture(&sandbox, "behave", "behave", "");
    let list = sandbox.run(&["plugin", "list", "--json"]);
    let warning = json_stdout(&list)["warning"].as_str().unwrap().to_owned();
    assert!(warning.contains("Third-party plugin"), "{warning}");
    assert!(warning.contains("does not sandbox"), "{warning}");
    let info = sandbox.run(&["plugin", "info", "behave"]);
    assert!(
        stdout(&info).contains("Third-party plugin"),
        "{}",
        stdout(&info)
    );
    let seen = trust(&sandbox, "behave");
    assert!(seen.contains("Third-party plugin"), "{seen}");
    let readme =
        fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("README.md")).unwrap();
    assert!(readme.contains("Third-party plugin: it runs with your user rights."));
}

// TC-4558
#[test]
fn tc_4558_plugin_runs_tagged() {
    let sandbox = Sandbox::new();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-agent.sh");
    fs::create_dir_all(sandbox.user_config().parent().unwrap()).unwrap();
    fs::write(
        sandbox.user_config(),
        format!(
            "{}\n[graph]\nenabled = false\n\n[[agents.custom]]\nname = \"fake\"\ncommand = [\"sh\", \"{}\", \"jsonl\", \"{{{{prompt}}}}\"]\nprompt_via = \"arg\"\noutput = \"jsonl\"\ntext_path = \"/part/text\"\ntext_when = {{ path = \"/type\", equals = \"text\" }}\nerror_path = \"/error/message\"\ntimeout_secs = 30\n",
            dmuxai::settings::WORKFLOW_SPEC_FIRST_OFF_TOML,
            fixture.display()
        ),
    )
    .unwrap();
    let output = sandbox
        .command()
        .env("DMUXAI_PLUGIN_NAME", "hello")
        .args([
            "run",
            "hello",
            "--agent",
            "fake",
            "--json",
            "--no-spec-first",
            "--no-grill",
            "--no-spec-review",
        ])
        .output()
        .unwrap();
    assert_code(&output, 0, "tagged run");
    assert_eq!(json_stdout(&output)["requester"], "plugin:hello");
    let override_run = sandbox
        .command()
        .env("DMUXAI_PLUGIN_NAME", "hello")
        .args([
            "run",
            "hello",
            "--agent",
            "fake",
            "--requester",
            "grok",
            "--json",
            "--no-spec-first",
            "--no-grill",
            "--no-spec-review",
        ])
        .output()
        .unwrap();
    assert_code(&override_run, 0, "flag wins");
    assert_eq!(json_stdout(&override_run)["requester"], "grok");
    for args in [
        vec![
            "run",
            "--approve-plan",
            "hello",
            "--agent",
            "fake",
            "--no-spec-first",
        ],
        vec!["todo", "run", "todo1", "--approve-plan", "--no-spec-first"],
        vec!["interview", "answer", "abcd", "--text", "hi"],
        vec!["interview", "confirm", "abcd"],
        vec!["board", "decide", "abcd", "approve"],
        vec!["board", "check", "abcd"],
        vec!["spec-review", "approve", "abcd"],
        vec!["term", "approve", "0123456789abcdef"],
    ] {
        let refused = sandbox
            .command()
            .env("DMUXAI_PLUGIN_NAME", "hello")
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(
            refused.status.code(),
            Some(2),
            "{args:?} {}",
            stderr(&refused)
        );
        assert!(
            stderr(&refused).contains("DMUXAI_PLUGIN_NAME"),
            "{args:?} {}",
            stderr(&refused)
        );
    }
}

// TC-4561
#[test]
fn tc_4561_plugin_fixtures() {
    let script = fs::read_to_string(fixture_bin()).unwrap();
    for mode in ["crash", "hang", "flood", "secret", "ignore-term", "env"] {
        assert!(script.contains(mode), "fixture missing {mode}");
    }
    let tests = fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/plugins_runtime.rs"),
    )
    .unwrap();
    for name in [
        "tc_4510_untrusted_never_runs",
        "tc_4511_trust_needs_tty",
        "tc_4519_env_never_leaks",
        "tc_4520_command_dispatch",
        "tc_4523_failure_isolation",
        "tc_4524_doctor",
    ] {
        assert!(tests.contains(name), "missing {name}");
    }
    assert!(tests.contains("fixture_bin"));
}

fn install_hook(sandbox: &Sandbox) {
    let dir = sandbox.plugins().join("hooked");
    fs::create_dir_all(&dir).unwrap();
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
        "\
protocol = 1
name = \"hooked\"
version = \"0.1.0\"
description = \"hook\"
dmuxai = \">=0.0.1, <99.0.0\"
[exec]
command = [\"./bin\"]

[[provides]]
kind = \"hook\"
name = \"on-prompt\"
",
    )
    .unwrap();
}
