//! `plugin new` and `plugin check` (SPEC-plugins PR 2b, FR-4554, FR-4556, FR-4551).
//!
//! Check reuses the PR 2a snapshot copy, cleared environment, and output caps.
//! It does not record trust, edit config, or launch a hook/service runtime.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use super::manifest::{
    self, Manifest, WINDOWS_DRIVE_MESSAGE, core_version, is_reserved_name, path_on_windows_drive,
    valid_plugin_name,
};
use super::spawn::{self, CaptureLimits, Captured};
use super::trust;
use super::{MAX_MANIFEST_BYTES, PluginError, read_limited, resolve_exec};

/// Printed once when `plugin check --run` is about to execute the plugin.
pub const CHECK_RUN_RIGHTS_LINE: &str = "plugin check --run executes this plugin with your user rights. dmuxai does not sandbox plugins in this version.";

/// `plugin new --kind service` and `plugin check --run` on a service (before PR 5).
pub const SERVICES_NOT_AVAILABLE: &str = "services are not yet available to third-party plugins";

/// Fake token placed in a hook fixture event and masked before the plugin reads it.
pub const CHECK_HOOK_SECRET: &str = "sk-abcdefghijklmnopqrstuvwxyz";

/// Fixed interpreter path for `plugin check --run`. Not the parent environment.
const CHECK_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

static CHECK_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Pass,
    Fail,
    Warn,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Warn => "warn",
        }
    }
}

struct Item {
    name: String,
    status: Status,
    detail: String,
}

impl Item {
    fn new(name: &str, status: Status, detail: impl Into<String>) -> Self {
        Self {
            name: name.to_owned(),
            status,
            detail: detail.into(),
        }
    }

    fn pass(name: &str, detail: impl Into<String>) -> Self {
        Self::new(name, Status::Pass, detail)
    }

    fn fail(name: &str, detail: impl Into<String>) -> Self {
        Self::new(name, Status::Fail, detail)
    }

    fn warn(name: &str, detail: impl Into<String>) -> Self {
        Self::new(name, Status::Warn, detail)
    }
}

pub struct CheckReport {
    pub ok: bool,
    pub text: String,
    pub json: String,
    pub rights_line: Option<String>,
}

struct TempTree {
    root: PathBuf,
}

impl TempTree {
    fn new() -> Self {
        let n = CHECK_SEQ.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("dmuxai-plugin-check-{}-{}", std::process::id(), n));
        Self { root }
    }
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

pub fn scaffold_plugin(
    plugin_root: &Path,
    parent: &Path,
    name: &str,
    kind: &str,
    lang: &str,
) -> Result<PathBuf, PluginError> {
    let name = name.trim();
    let kind = kind.trim();
    let lang = lang.trim();
    match kind {
        "command" | "hook" => {}
        "service" => return Err(PluginError::usage(SERVICES_NOT_AVAILABLE)),
        _ => {
            return Err(PluginError::usage(
                "plugin new --kind must be command, hook, or service",
            ));
        }
    }
    match lang {
        "sh" | "python" => {}
        _ => {
            return Err(PluginError::usage("plugin new --lang must be sh or python"));
        }
    }
    if !valid_plugin_name(name) {
        return Err(PluginError::usage(format!(
            "name '{name}' must match [a-z][a-z0-9-]{{0,31}}"
        )));
    }
    if is_reserved_name(name) {
        return Err(PluginError::usage(format!("name '{name}' is reserved")));
    }
    if !parent.is_dir() {
        return Err(PluginError::usage(format!(
            "directory does not exist: {}",
            parent.display()
        )));
    }
    let dest = parent.join(name);
    if path_on_windows_drive(parent) || path_on_windows_drive(&dest) {
        return Err(PluginError::usage(WINDOWS_DRIVE_MESSAGE));
    }
    if inside_dir(&dest, plugin_root) || inside_dir(parent, plugin_root) {
        return Err(PluginError::usage(
            "refuses to write into the plugin directory",
        ));
    }
    if dest.exists() && !dest.is_dir() {
        return Err(PluginError::usage(
            "refuses to overwrite a non-empty directory",
        ));
    }
    if dest.is_dir() {
        let mut entries = fs::read_dir(&dest).map_err(|error| {
            PluginError::failed(format!("failed to read {}: {error}", dest.display()))
        })?;
        if entries.next().is_some() {
            return Err(PluginError::usage(
                "refuses to overwrite a non-empty directory",
            ));
        }
    }
    let created = !dest.exists();
    fs::create_dir_all(&dest).map_err(|error| {
        PluginError::failed(format!("failed to create {}: {error}", dest.display()))
    })?;
    let result = write_skeleton(&dest, name, kind, lang);
    if result.is_err() {
        // A pre-existing empty directory stays; only the files this call wrote.
        remove_authored_files(&dest);
        if created {
            let _ = fs::remove_dir_all(&dest);
        }
    }
    result.map(|()| dest)
}

fn remove_authored_files(dest: &Path) {
    for name in [
        "plugin.toml",
        "plugin.sh",
        "plugin.py",
        "README.md",
        "tests/smoke.sh",
    ] {
        let _ = fs::remove_file(dest.join(name));
    }
    let _ = fs::remove_dir(dest.join("tests"));
}

fn write_skeleton(dest: &Path, name: &str, kind: &str, lang: &str) -> Result<(), PluginError> {
    let script_name = if lang == "python" {
        "plugin.py"
    } else {
        "plugin.sh"
    };
    let body = match (kind, lang) {
        ("hook", "python") => python_hook(),
        ("hook", _) => shell_hook(),
        (_, "python") => python_command(name),
        _ => shell_command(name),
    };
    let toml = manifest_toml(name, kind, script_name, &core_range());
    fs::write(dest.join("plugin.toml"), toml).map_err(io_error)?;
    // Test seam: fail after a partial write into a pre-existing empty directory.
    if std::env::var("DMUXAI_TEST_PLUGIN_NEW_FAIL_AFTER")
        .ok()
        .as_deref()
        == Some("plugin.toml")
    {
        return Err(PluginError::failed(
            "injected write failure after plugin.toml",
        ));
    }
    let script = dest.join(script_name);
    fs::write(&script, body).map_err(io_error)?;
    set_executable(&script).map_err(PluginError::failed)?;
    fs::write(dest.join("README.md"), readme(name, kind)).map_err(io_error)?;
    let tests = dest.join("tests");
    fs::create_dir_all(&tests).map_err(io_error)?;
    let smoke = tests.join("smoke.sh");
    fs::write(&smoke, "#!/bin/sh\nexit 0\n").map_err(io_error)?;
    set_executable(&smoke).map_err(PluginError::failed)?;
    Ok(())
}

fn io_error(error: std::io::Error) -> PluginError {
    PluginError::failed(error.to_string())
}

fn core_range() -> String {
    let version = core_version();
    let next_minor = version.minor.saturating_add(1);
    format!(">={version}, <{}.{next_minor}.0", version.major)
}

fn manifest_toml(name: &str, kind: &str, script: &str, range: &str) -> String {
    let timeout = if kind == "hook" {
        "timeout_secs = 5\n"
    } else {
        ""
    };
    let events = if kind == "hook" {
        "events = [\"completed\", \"failed\"]\n"
    } else {
        ""
    };
    format!(
        "\
protocol = 1
name = \"{name}\"
version = \"0.1.0\"
description = \"Skeleton {kind} plugin\"
dmuxai = \"{range}\"

[exec]
command = [\"./{script}\"]
{timeout}
[[provides]]
kind = \"{kind}\"
name = \"{name}\"
{events}"
    )
}

fn shell_command(name: &str) -> String {
    format!(
        r#"#!/bin/sh
if [ "${{1:-}}" = "--help" ]; then
  printf '%s\n' "{name}: skeleton command"
  exit 0
fi
printf '%s\n' "hello from {name}"
exit 0
"#
    )
}

fn shell_hook() -> String {
    r#"#!/bin/sh
while IFS= read -r line || [ -n "$line" ]; do
  [ -z "$line" ] && continue
  printf 'hook: %s\n' "$line"
done
exit 0
"#
    .to_owned()
}

fn python_command(name: &str) -> String {
    format!(
        r#"#!/usr/bin/env python3
import sys

def main() -> int:
    if len(sys.argv) > 1 and sys.argv[1] == "--help":
        print("{name}: skeleton command")
        return 0
    print("hello from {name}")
    return 0

if __name__ == "__main__":
    raise SystemExit(main())
"#
    )
}

fn python_hook() -> String {
    r#"#!/usr/bin/env python3
import sys

def main() -> int:
    for line in sys.stdin:
        text = line.strip()
        if text:
            print(f"hook: {text}", flush=True)
    return 0

if __name__ == "__main__":
    raise SystemExit(main())
"#
    .to_owned()
}

fn readme(name: &str, kind: &str) -> String {
    format!(
        r#"# {name}

Skeleton {kind} plugin for dmuxai protocol 1.

Check it with `dmuxai plugin check {name}`.

Third-party plugin: it runs with your user rights. dmuxai does not sandbox plugins in this version.
"#
    )
}

pub fn check_path(path: &Path, run: bool, dmuxai_bin: &Path) -> Result<CheckReport, PluginError> {
    if path_on_windows_drive(path) {
        return Ok(finish(
            vec![Item::fail("platform", WINDOWS_DRIVE_MESSAGE)],
            None,
        ));
    }
    if !path.is_dir() {
        return Ok(finish(
            vec![Item::fail(
                "manifest",
                format!("not a plugin directory: {}", path.display()),
            )],
            None,
        ));
    }
    let manifest_path = path.join("plugin.toml");
    if !manifest_path.is_file() {
        return Ok(finish(
            vec![Item::fail("manifest", "missing plugin.toml")],
            None,
        ));
    }
    let text = match read_limited(&manifest_path, MAX_MANIFEST_BYTES) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) => return Ok(finish(vec![Item::fail("manifest", error)], None)),
    };
    let parsed = manifest::parse_manifest(&text);
    let mut items = static_checks(path, &parsed);
    let static_ok = items.iter().all(|item| item.status != Status::Fail);
    let mut rights = None;
    if run
        && static_ok
        && let Some(manifest) = parsed.manifest.as_ref()
        && run_plugin(path, manifest, dmuxai_bin, &mut items)
    {
        rights = Some(CHECK_RUN_RIGHTS_LINE.to_owned());
    }
    Ok(finish(items, rights))
}

fn static_checks(dir: &Path, parsed: &manifest::ManifestParse) -> Vec<Item> {
    let mut manifest = Item::pass("manifest", "");
    let mut protocol = Item::pass("protocol", "");
    let mut name = Item::pass("name", "");
    let mut grants = Item::pass("grants", "");
    let mut shell = Item::pass("shell", "");
    let mut executable = Item::pass("executable", "");

    for error in &parsed.errors {
        if is_shell(error) {
            fail_item(&mut shell, error);
        } else if error.contains("approvals.forward") {
            fail_item(&mut grants, error);
        } else if is_name_error(error) {
            fail_item(&mut name, error);
        } else if error.contains("protocol") {
            fail_item(&mut protocol, error);
        } else {
            fail_item(&mut manifest, error);
        }
    }
    for reason in &parsed.incompatible {
        fail_item(&mut protocol, reason);
    }
    if let Some(parsed_manifest) = &parsed.manifest {
        if is_reserved_name(&parsed_manifest.name) {
            fail_item(
                &mut name,
                &format!("name '{}' is reserved", parsed_manifest.name),
            );
        }
        for provide in &parsed_manifest.provides {
            if provide.kind == "command" && is_reserved_name(&provide.name) {
                fail_item(
                    &mut name,
                    &format!("command name '{}' is reserved", provide.name),
                );
            }
            if provide.kind == "command" && !valid_plugin_name(&provide.name) {
                fail_item(
                    &mut name,
                    &format!(
                        "command name '{}' must match [a-z][a-z0-9-]{{0,31}}",
                        provide.name
                    ),
                );
            }
        }
        if parsed_manifest.command.is_empty() {
            fail_item(&mut executable, "exec.command is empty");
        } else if let Err(error) = resolve_exec(dir, &parsed_manifest.command[0]) {
            fail_item(&mut executable, &error);
        }
    } else if manifest.status == Status::Pass {
        fail_item(&mut manifest, "plugin.toml could not be read");
    }

    let mut items = vec![manifest, protocol, name, grants, shell, executable];
    let deprecated: Vec<_> = parsed
        .warnings
        .iter()
        .filter(|warning| warning.contains("deprecated"))
        .cloned()
        .collect();
    let other: Vec<_> = parsed
        .warnings
        .iter()
        .filter(|warning| !warning.contains("deprecated"))
        .cloned()
        .collect();
    if deprecated.is_empty() {
        items.push(Item::pass("deprecated", "no deprecated element"));
    } else {
        items.push(Item::warn("deprecated", deprecated.join("; ")));
    }
    if !other.is_empty() {
        items.push(Item::warn("warnings", other.join("; ")));
    }
    items
}

fn is_shell(error: &str) -> bool {
    error.contains("shell")
        || error.contains("metacharacter")
        || error.contains("must not contain '..'")
}

fn is_name_error(error: &str) -> bool {
    error.contains("must match [a-z]")
        || error.contains("is reserved")
        || error.contains("name is required")
        || error.contains("command name")
}

fn fail_item(item: &mut Item, detail: &str) {
    if item.status != Status::Fail {
        item.status = Status::Fail;
        item.detail = detail.to_owned();
        return;
    }
    if item.detail.is_empty() {
        item.detail = detail.to_owned();
    } else {
        item.detail.push_str("; ");
        item.detail.push_str(detail);
    }
}

fn run_plugin(dir: &Path, manifest: &Manifest, dmuxai_bin: &Path, items: &mut Vec<Item>) -> bool {
    let has_service = manifest.provides.iter().any(|item| item.kind == "service");
    let has_command = manifest.provides.iter().any(|item| item.kind == "command");
    let has_hook = manifest.provides.iter().any(|item| item.kind == "hook");
    if has_service {
        items.push(Item::fail("run-service", SERVICES_NOT_AVAILABLE));
    }
    if !has_command && !has_hook {
        return false;
    }
    let temp = TempTree::new();
    let snapshot = temp.root.join("snapshot");
    let state = temp.root.join("state");
    let workspace = temp.root.join("workspace");
    if let Err(error) = fs::create_dir_all(&temp.root) {
        items.push(Item::fail("snapshot", error.to_string()));
        return false;
    }
    if let Err(error) = trust::copy_tree(dir, &snapshot) {
        items.push(Item::fail("snapshot", error));
        return false;
    }
    if let Err(error) = fs::create_dir_all(&state).and_then(|_| fs::create_dir_all(&workspace)) {
        items.push(Item::fail("snapshot", error.to_string()));
        return false;
    }
    let ids = spawn::PluginIds {
        protocol: manifest.protocol.to_string(),
        name: manifest.name.clone(),
        dir: snapshot.display().to_string(),
        workspace: workspace.display().to_string(),
        bin: dmuxai_bin.display().to_string(),
    };
    let mut env = spawn::plugin_child_env(&[], &[], &ids);
    set_env(&mut env, "PATH", CHECK_PATH);
    set_env(&mut env, "DMUXAI_STATE_DIR", &state.display().to_string());
    set_env(&mut env, "TMPDIR", &state.display().to_string());
    let granted = manifest.permissions.host_api.clone();
    let mut timed_out = false;
    {
        let mut ctx = Invocation {
            snapshot: &snapshot,
            manifest,
            env: &env,
            granted: &granted,
            items,
        };
        if has_command {
            timed_out = run_once(
                &mut ctx,
                &["--help"],
                None,
                "run-help",
                Duration::from_secs(5),
                "command timed out",
            );
            if !timed_out {
                timed_out = run_once(
                    &mut ctx,
                    &["sample"],
                    None,
                    "run-sample",
                    Duration::from_secs(5),
                    "command timed out",
                );
            }
        }
        if has_hook && !timed_out {
            match hook_fixture() {
                Ok(bytes) => {
                    let timeout =
                        Duration::from_secs(manifest.timeout_secs.unwrap_or(5).clamp(1, 30));
                    timed_out = run_once(
                        &mut ctx,
                        &[],
                        Some(&bytes),
                        "run-hook",
                        timeout,
                        "hook timed out",
                    );
                }
                Err(error) => ctx.items.push(Item::fail("run-hook", error)),
            }
        }
    }
    if !timed_out {
        run_tests(&snapshot, &env, &granted, items);
    }
    true
}

struct Invocation<'a> {
    snapshot: &'a Path,
    manifest: &'a Manifest,
    env: &'a [(String, String)],
    granted: &'a [String],
    items: &'a mut Vec<Item>,
}

fn run_tests(snapshot: &Path, env: &[(String, String)], granted: &[String], items: &mut Vec<Item>) {
    let tests_dir = snapshot.join("tests");
    if !tests_dir.is_dir() {
        return;
    }
    let entries = match fs::read_dir(&tests_dir) {
        Ok(entries) => entries,
        Err(error) => {
            items.push(Item::fail("tests", error.to_string()));
            return;
        }
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .collect();
    files.sort();
    for path in files {
        if !path.is_file() || !crate::settings::is_executable_file(&path) {
            continue;
        }
        let name = path
            .file_name()
            .map(|file| file.to_string_lossy().into_owned())
            .unwrap_or_else(|| "test".to_owned());
        let label = format!("tests/{name}");
        let limits = limits_for(Duration::from_secs(5));
        match spawn::capture(&path, &[], snapshot, env, &limits) {
            Ok(captured) => {
                push_captured(&label, &captured, granted, "command timed out", items);
            }
            Err(error) => items.push(Item::fail(&label, error)),
        }
    }
}

fn run_once(
    ctx: &mut Invocation<'_>,
    extra: &[&str],
    stdin: Option<&[u8]>,
    label: &str,
    timeout: Duration,
    timeout_detail: &str,
) -> bool {
    let Some(program) = ctx.manifest.command.first() else {
        ctx.items.push(Item::fail(label, "exec.command is empty"));
        return false;
    };
    let resolved = match resolve_exec(ctx.snapshot, program) {
        Ok(path) => path,
        Err(error) => {
            ctx.items.push(Item::fail(label, error));
            return false;
        }
    };
    let mut args = ctx
        .manifest
        .command
        .iter()
        .skip(1)
        .cloned()
        .collect::<Vec<_>>();
    args.extend(extra.iter().map(|arg| (*arg).to_owned()));
    let limits = limits_for(timeout);
    let captured = match stdin {
        Some(bytes) => spawn::capture_with_stdin(
            &resolved,
            &args,
            ctx.snapshot,
            ctx.env,
            &limits,
            Some(bytes),
        ),
        None => spawn::capture(&resolved, &args, ctx.snapshot, ctx.env, &limits),
    };
    match captured {
        Ok(captured) => {
            let timed_out = captured.timed_out;
            push_captured(label, &captured, ctx.granted, timeout_detail, ctx.items);
            timed_out
        }
        Err(error) => {
            ctx.items.push(Item::fail(label, error));
            false
        }
    }
}

fn push_captured(
    label: &str,
    captured: &Captured,
    granted: &[String],
    timeout_detail: &str,
    items: &mut Vec<Item>,
) {
    if captured.timed_out {
        items.push(Item::fail(label, timeout_detail));
        return;
    }
    // Scan raw retained stderr and the masked copy. Masking strips ANSI and
    // control characters, so a `host_api_call` wrapped in escapes is valid JSON
    // only on the masked text. A hit in either fails the check (FR-4556).
    // The route may come from raw stderr, so mask and clip it before printing.
    if let Some(route) = forbidden_route(
        &captured.stdout,
        &captured.stderr_raw,
        &captured.stderr,
        granted,
    ) {
        let shown = clip_limit(&spawn::mask_text(&route), 120);
        items.push(Item::fail(
            label,
            format!("forbidden Host API call: {shown}"),
        ));
        return;
    }
    if captured.stdout_truncated
        || captured.line_truncated
        || captured.stderr_truncated
        || stderr_line_exceeds(&captured.stderr_raw)
    {
        items.push(Item::fail(label, "output exceeded the cap"));
        return;
    }
    if captured.exit_code != Some(0) {
        let code = captured
            .exit_code
            .map(|code| code.to_string())
            .unwrap_or_else(|| "signal".to_owned());
        let detail = clip(&captured.stderr);
        if detail.is_empty() {
            items.push(Item::fail(label, format!("exit {code}")));
        } else {
            items.push(Item::fail(label, format!("exit {code}: {detail}")));
        }
        return;
    }
    items.push(Item::pass(label, clip(&captured.stdout)));
}

fn forbidden_route(
    stdout: &str,
    stderr_raw: &str,
    stderr_masked: &str,
    granted: &[String],
) -> Option<String> {
    for text in [stdout, stderr_raw, stderr_masked] {
        for line in text.lines() {
            let Ok(value) = serde_json::from_str::<serde_json::Value>(line.trim()) else {
                continue;
            };
            let Some(route) = value.get("host_api_call").and_then(|item| item.as_str()) else {
                continue;
            };
            if route == "approvals.forward" || !granted.iter().any(|item| item == route) {
                return Some(route.to_owned());
            }
        }
    }
    None
}

fn hook_fixture() -> Result<Vec<u8>, String> {
    let events = [
        serde_json::json!({
            "v": 1,
            "seq": 1,
            "ts": "2026-01-01T00:00:00Z",
            "kind": "node",
            "task": "plugin-check",
            "node": "sample",
            "runner": "none",
            "model": "",
            "from_state": "running",
            "to_state": "completed",
            "message": null
        }),
        serde_json::json!({
            "v": 1,
            "seq": 2,
            "ts": "2026-01-01T00:00:01Z",
            "kind": "node",
            "task": "plugin-check",
            "node": "sample",
            "runner": "none",
            "model": "",
            "from_state": "running",
            "to_state": "failed",
            "message": null,
            "api_key": CHECK_HOOK_SECRET
        }),
    ];
    let mut out = Vec::new();
    for event in events {
        let line = serde_json::to_string(&event)
            .map_err(|error| format!("failed to encode hook fixture: {error}"))?;
        let masked = spawn::mask_outbound(&line);
        if masked.contains(CHECK_HOOK_SECRET) {
            return Err("hook fixture secret was not masked".to_owned());
        }
        out.extend_from_slice(masked.as_bytes());
        out.push(b'\n');
    }
    Ok(out)
}

fn limits_for(timeout: Duration) -> CaptureLimits {
    CaptureLimits {
        timeout: Some(timeout),
        // Keep stderr up to the same total cap as stdout so a `host_api_call`
        // still inside the raw tail is scanned. Overflow is `stderr_truncated`
        // on the raw bytes, not the masked length (FR-4556).
        stderr_tail: spawn::STDOUT_CAP,
        ..CaptureLimits::default()
    }
}

fn stderr_line_exceeds(stderr: &str) -> bool {
    stderr.split('\n').any(|line| line.len() > spawn::LINE_CAP)
}

fn set_env(env: &mut Vec<(String, String)>, key: &str, value: &str) {
    env.retain(|(existing, _)| existing != key);
    env.push((key.to_owned(), value.to_owned()));
}

fn clip(text: &str) -> String {
    clip_limit(text, 400)
}

fn clip_limit(text: &str, limit: usize) -> String {
    let trimmed = text.trim();
    let mut out = String::new();
    for (index, ch) in trimmed.chars().enumerate() {
        if index >= limit {
            out.push_str("...");
            break;
        }
        out.push(ch);
    }
    out
}

fn finish(items: Vec<Item>, rights: Option<String>) -> CheckReport {
    let ok = items.iter().all(|item| item.status != Status::Fail);
    let text = render_text(&items);
    let json = render_json(ok, rights.as_deref(), &items);
    CheckReport {
        ok,
        text,
        json,
        rights_line: rights,
    }
}

fn render_text(items: &[Item]) -> String {
    let mut out = String::new();
    for item in items {
        if item.detail.is_empty() {
            out.push_str(&format!("{} {}\n", item.status.as_str(), item.name));
        } else {
            out.push_str(&format!(
                "{} {}: {}\n",
                item.status.as_str(),
                item.name,
                item.detail
            ));
        }
    }
    out
}

fn render_json(ok: bool, rights: Option<&str>, items: &[Item]) -> String {
    let checks: Vec<_> = items
        .iter()
        .map(|item| {
            serde_json::json!({
                "name": item.name,
                "status": item.status.as_str(),
                "detail": item.detail,
            })
        })
        .collect();
    serde_json::to_string(&serde_json::json!({
        "ok": ok,
        "rights": rights,
        "checks": checks,
    }))
    .unwrap_or_else(|_| "{}".to_owned())
}

fn set_executable(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)
            .map_err(|error| format!("failed to stat {}: {error}", path.display()))?
            .permissions();
        perms.set_mode(0o755);
        fs::set_permissions(path, perms)
            .map_err(|error| format!("failed to set permissions on {}: {error}", path.display()))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

fn inside_dir(path: &Path, root: &Path) -> bool {
    if root.as_os_str().is_empty() {
        return false;
    }
    let path = absolute(path);
    let root = absolute(root);
    path == root || path.starts_with(&root)
}

fn absolute(path: &Path) -> PathBuf {
    if let Ok(canon) = path.canonicalize() {
        return canon;
    }
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    let mut out = PathBuf::new();
    for component in joined.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}
