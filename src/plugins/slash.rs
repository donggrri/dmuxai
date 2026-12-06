//! `/plugin` slash command (SPEC-plugins PR 2c, FR-4564..FR-4569).
//!
//! Subcommands call the PR 2 / PR 2b library. Chat never trusts, removes, or
//! runs a plugin. `new` and `edit` prepare one confined authoring turn; the
//! app runs that turn on the selected runner.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use super::install::InstallOptions;
use super::manifest::{self, NO_SANDBOX_LINE, Permissions, THIRD_PARTY_WARNING};
use super::trust::{self, TRUST_DIGEST, TRUST_FILE, TrustPrompt};
use super::{
    PluginEnv, check_path, discover, info_stdout, install_plugin, list_stdout, set_enabled,
};

/// FR-4564 / OQ-4521. Headless runs, non-browser dashboard prompts, and
/// follow-up or to-do paths. Headers can be forged locally; trust stays on a TTY.
pub const PLUGIN_INTERACTIVE_ONLY: &str = "`/plugin` is only available in an interactive composer";

pub const PLUGIN_SLASH_USAGE: &str = "\
Usage: /plugin <new|edit|list|info|install|enable|disable|check>
  /plugin new <name> [--kind command|hook] [--lang sh|python] <description>
  /plugin edit <name> <change>
  /plugin list
  /plugin info <name>
  /plugin install <path|tarball|git-url> [--rev REV] [--sha256 HEX] [--name NAME] [--replace]
  /plugin enable <name>
  /plugin disable <name>
  /plugin check <name|path>
Trust, untrust, and remove stay on the CLI (`dmuxai plugin trust <name>`).
/plugin check does not run the plugin. --kind service is refused.
";

const INSTALL_USAGE: &str = "Usage: /plugin install <path|tarball|git-url> [--rev REV] [--sha256 HEX] [--name NAME] [--replace]";

const NEW_USAGE: &str =
    "Usage: /plugin new <name> [--kind command|hook] [--lang sh|python] <description>";

const CHECK_RUN_REFUSED: &str = "`/plugin check` does not run plugins. Use `dmuxai plugin check --run` in a terminal after trusting the plugin.";

const EDIT_RUN_REFUSED: &str = "`/plugin edit` does not accept --run.";

const JSON_REFUSED: &str = "`/plugin` does not support --json.";

const TOO_MANY_FILES: &str = "too many files to verify confinement";

/// Ignored workspace files and `.git` internals are outside the hash and
/// `git status` snapshot. The result card says so (detection, not prevention).
const COVERAGE_NOTE: &str = "Ignored files and .git internals of the workspace are not covered (detection, not prevention).\n";

const TRUST_REFUSED: &str =
    "`/plugin trust` is not available in chat. Run `dmuxai plugin trust <name>` in a terminal.";

const REMOVE_REFUSED: &str =
    "`/plugin remove` is CLI-only. Run `dmuxai plugin remove <name>` in a terminal.";

const PROTOCOL_SUMMARY: &str = "\
Protocol summary:
- plugin.toml is protocol 1. exec.command is an argv array, never a shell string.
- A command plugin receives argv and stdio. A hook plugin reads JSON Lines on stdin (exit 0 keeps the default, exit 2 blocks). Service plugins are not available to third-party authors.
- Permissions are informational: they are shown and pinned, not enforced.
- Write only files inside this plugin directory. Do not read environment variables, config files, tokens, other plugins, or the user's repository.
";

const FILE_CAP: usize = 16 * 1024;
const TOTAL_CAP: usize = 64 * 1024;
const SNAPSHOT_CAP: usize = 4096;

static GIT_HOME_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthorKind {
    New,
    Edit,
}

#[derive(Debug, Clone)]
struct OutsideSnapshot {
    files: BTreeMap<String, String>,
    git_status: String,
}

/// One prepared `/plugin new` or `/plugin edit` turn. The app sends `prompt`
/// with `working_directory` = `source_dir`.
/// Pre-turn copy of `plugin_root/<name>` for `/plugin edit`.
/// Drop deletes the copy; it does not write it back.
#[derive(Debug)]
struct InstalledBackup {
    dest: PathBuf,
    backup: PathBuf,
    /// Fingerprint of `dest` taken before the copy, so a lossy copy is not
    /// treated as a change to the installed tree.
    fingerprint: BTreeMap<String, String>,
}

impl Drop for InstalledBackup {
    fn drop(&mut self) {
        let _ = remove_path(&self.backup);
    }
}

#[derive(Debug)]
pub struct AuthorTurn {
    kind: AuthorKind,
    name: String,
    source_dir: PathBuf,
    snapshot: OutsideSnapshot,
    installed_backup: Option<InstalledBackup>,
    permissions_before: Permissions,
    prompt: String,
    masked: bool,
}

impl AuthorTurn {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn source_dir(&self) -> &Path {
        &self.source_dir
    }

    pub fn prompt(&self) -> &str {
        &self.prompt
    }

    pub fn masked_secret(&self) -> bool {
        self.masked
    }

    pub fn commit_label(&self) -> String {
        match self.kind {
            AuthorKind::New => format!("plugin new {}", self.name),
            AuthorKind::Edit => format!("plugin edit {}", self.name),
        }
    }
}

pub struct AuthorFinish {
    pub message: String,
    pub status: String,
    pub error_summary: Option<String>,
}

/// `$XDG_DATA_HOME/dmuxai/plugin-src`, or `~/.local/share/dmuxai/plugin-src`.
pub fn source_root() -> Result<PathBuf, String> {
    if let Some(base) = std::env::var_os("XDG_DATA_HOME").filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(base).join("dmuxai").join("plugin-src"));
    }
    let home = std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "cannot locate plugin sources (HOME / XDG_DATA_HOME unset)".to_owned())?;
    Ok(PathBuf::from(home)
        .join(".local")
        .join("share")
        .join("dmuxai")
        .join("plugin-src"))
}

pub fn trust_refused() -> &'static str {
    TRUST_REFUSED
}

pub fn remove_refused() -> &'static str {
    REMOVE_REFUSED
}

/// `--json` / `--json=...` on every subcommand, and `--run` on `check` (also
/// `new` and `edit`, so `--run` never becomes the edit change text).
pub fn chat_flag_refusal(command: &str, args: &str) -> Option<String> {
    let tokens: Vec<&str> = args.split_whitespace().collect();
    if has_flag(&tokens, "--json") {
        return Some(JSON_REFUSED.to_owned());
    }
    if has_flag(&tokens, "--run") {
        match command {
            "check" | "new" => return Some(CHECK_RUN_REFUSED.to_owned()),
            "edit" => return Some(EDIT_RUN_REFUSED.to_owned()),
            _ => {}
        }
    }
    None
}

fn has_flag(tokens: &[&str], flag: &str) -> bool {
    let prefix = format!("{flag}=");
    tokens
        .iter()
        .any(|token| *token == flag || token.starts_with(&prefix))
}

pub fn list_message(env: &PluginEnv) -> String {
    match list_stdout(env) {
        Ok(text) => text,
        Err(error) => error.message,
    }
}

pub fn info_message(env: &PluginEnv, args: &str) -> String {
    let name = match one_name(args, "info") {
        Ok(name) => name,
        Err(error) => return error,
    };
    match info_stdout(env, &name) {
        Ok(text) => text,
        Err(error) => error.message,
    }
}

pub fn install_message(env: &PluginEnv, args: &str) -> String {
    let options = match parse_install(args) {
        Ok(options) => options,
        Err(error) => return error,
    };
    let mut read = |_prompt: &str| Ok(String::new());
    let mut prompt = TrustPrompt {
        is_tty: false,
        read_line: &mut read,
    };
    match install_plugin(env, &options, &mut prompt) {
        Ok(report) => {
            if report.trusted {
                format!("installed {}\ntrusted {}\n", report.name, report.name)
            } else {
                format!("installed {}\n{}\n", report.name, report.next_step)
            }
        }
        Err(error) => error.message,
    }
}

pub fn enable_message(env: &PluginEnv, args: &str) -> String {
    let name = match one_name(args, "enable") {
        Ok(name) => name,
        Err(error) => return error,
    };
    if let Err(error) = set_enabled(env, &name, true) {
        return error.message;
    }
    let mut text = format!("enabled {name}\n");
    let untrusted = discover(env).ok().is_some_and(|catalog| {
        catalog
            .plugins
            .iter()
            .any(|plugin| plugin.name == name && !plugin.trusted)
    });
    if untrusted {
        text.push_str(&format!(
            "{name} will not run until trusted. Run `dmuxai plugin trust {name}` in a terminal.\n"
        ));
    }
    text
}

pub fn disable_message(env: &PluginEnv, args: &str) -> String {
    let name = match one_name(args, "disable") {
        Ok(name) => name,
        Err(error) => return error,
    };
    match set_enabled(env, &name, false) {
        Ok(()) => format!("disabled {name}\n"),
        Err(error) => error.message,
    }
}

pub fn check_message(env: &PluginEnv, args: &str) -> String {
    let tokens: Vec<&str> = args.split_whitespace().collect();
    if tokens
        .iter()
        .any(|token| *token == "--run" || token.starts_with("--run="))
    {
        return CHECK_RUN_REFUSED.to_owned();
    }
    if tokens
        .iter()
        .any(|token| *token == "--json" || token.starts_with("--json="))
    {
        return JSON_REFUSED.to_owned();
    }
    let target = args.trim();
    if target.is_empty() {
        return "Usage: /plugin check <name|path>".to_owned();
    }
    let path = match resolve_check_target(env, target) {
        Ok(path) => path,
        Err(error) => return error,
    };
    match check_path(&path, false, &env.dmuxai_bin) {
        Ok(report) => report.text,
        Err(error) => error.message,
    }
}

pub fn prepare_new(env: &PluginEnv, args: &str) -> Result<AuthorTurn, String> {
    let request = parse_new(args)?;
    let root = source_root()?;
    fs::create_dir_all(&root)
        .map_err(|error| format!("failed to create {}: {error}", root.display()))?;
    let source = root.join(&request.name);
    reject_new_source(&source, &request.name)?;
    let installed = env.plugin_root.join(&request.name);
    if fs::symlink_metadata(&installed).is_ok() {
        return Err(format!(
            "{} is already installed; use `/plugin edit {}`",
            request.name, request.name
        ));
    }
    // Fail before scaffolding when the outside trees are too large to verify.
    let snapshot = snapshot_outside(env, &source)?;
    let source = super::scaffold_plugin(
        &env.plugin_root,
        &root,
        &request.name,
        &request.kind,
        &request.lang,
    )
    .map_err(|error| error.message)?;
    if let Err(error) = assert_authored_source(&root, &source) {
        remove_real_dir(&source);
        return Err(error);
    }
    git_init(&source)?;
    let (prompt, masked) = build_prompt(&request.description, &source);
    let permissions_before = permissions_of(&source);
    Ok(AuthorTurn {
        kind: AuthorKind::New,
        name: request.name,
        source_dir: source,
        snapshot,
        installed_backup: None,
        permissions_before,
        prompt,
        masked,
    })
}

pub fn prepare_edit(env: &PluginEnv, args: &str) -> Result<AuthorTurn, String> {
    let (name, change) = parse_edit(args)?;
    if !manifest::valid_plugin_name(&name) {
        return Err(format!("name '{name}' must match [a-z][a-z0-9-]{{0,31}}"));
    }
    if manifest::is_reserved_name(&name) {
        return Err(format!("name '{name}' is reserved"));
    }
    let root = source_root()?;
    let source = root.join(&name);
    reject_editable_source(&root, &source, &name)?;
    let snapshot = snapshot_outside(env, &source)?;
    let installed_backup = backup_installed(env, &name)?;
    git_init(&source)?;
    let (prompt, masked) = build_prompt(&change, &source);
    let installed = env.plugin_root.join(&name);
    let permissions_before = if installed.join("plugin.toml").is_file() {
        permissions_of(&installed)
    } else {
        permissions_of(&source)
    };
    Ok(AuthorTurn {
        kind: AuthorKind::Edit,
        name,
        source_dir: source,
        snapshot,
        installed_backup,
        permissions_before,
        prompt,
        masked,
    })
}

pub fn commit_source(dir: &Path, message: &str) -> Result<(), String> {
    let home = git_home()?;
    git(dir, &home.0, &["init"])?;
    git(dir, &home.0, &["config", "--local", "user.name", "dmuxai"])?;
    git(
        dir,
        &home.0,
        &["config", "--local", "user.email", "dmuxai@localhost"],
    )?;
    git(
        dir,
        &home.0,
        &["config", "--local", "commit.gpgsign", "false"],
    )?;
    git(
        dir,
        &home.0,
        &["config", "--local", "core.hooksPath", "/dev/null"],
    )?;
    git(dir, &home.0, &["add", "-A"])?;
    git(
        dir,
        &home.0,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-m",
            message,
        ],
    )?;
    Ok(())
}

pub fn finish_author(
    env: &PluginEnv,
    turn: &AuthorTurn,
    outcome: Result<(), String>,
) -> AuthorFinish {
    let cancelled = matches!(outcome.as_ref(), Err(error) if error == "cancelled");
    let after = match snapshot_outside(env, &turn.source_dir) {
        Ok(after) => after,
        Err(error) => {
            let _ = commit_source(&turn.source_dir, &turn.commit_label());
            return AuthorFinish {
                message: append_restore(
                    turn,
                    format!("{error}\nNothing was installed.\n{COVERAGE_NOTE}"),
                ),
                status: "failed".to_owned(),
                error_summary: Some(TOO_MANY_FILES.to_owned()),
            };
        }
    };
    let outside = changed_outside(&turn.snapshot, &after);
    if !outside.is_empty() {
        let _ = commit_source(&turn.source_dir, &turn.commit_label());
        return AuthorFinish {
            message: append_restore(turn, confinement_failure(&outside)),
            status: "failed".to_owned(),
            error_summary: Some("changes outside the plugin source folder".to_owned()),
        };
    }
    if let Err(error) = outcome {
        let _ = commit_source(&turn.source_dir, &turn.commit_label());
        let message = if cancelled {
            format!(
                "Authoring {} was cancelled.\nSource folder kept at {}.\nNothing was installed.\n",
                turn.name,
                turn.source_dir.display()
            )
        } else {
            format!(
                "Authoring {} failed: {}.\nSource folder kept at {}.\nNothing was installed.\n",
                turn.name,
                cap_text(&error),
                turn.source_dir.display()
            )
        };
        return AuthorFinish {
            message,
            status: if cancelled {
                "cancelled".to_owned()
            } else {
                "failed".to_owned()
            },
            error_summary: Some(if cancelled {
                "cancelled".to_owned()
            } else {
                "agent turn failed".to_owned()
            }),
        };
    }

    let diff_summary = source_diff_summary(&turn.source_dir);
    if let Err(error) = commit_source(&turn.source_dir, &turn.commit_label()) {
        return AuthorFinish {
            message: format!(
                "Could not commit {}: {error}\nNothing was installed.\n",
                turn.source_dir.display()
            ),
            status: "failed".to_owned(),
            error_summary: Some("git commit failed".to_owned()),
        };
    }
    let report = match check_path(&turn.source_dir, false, &env.dmuxai_bin) {
        Ok(report) => report,
        Err(error) => {
            return AuthorFinish {
                message: format!(
                    "static check failed: {}\nNothing was installed.\n",
                    error.message
                ),
                status: "failed".to_owned(),
                error_summary: Some("static check failed".to_owned()),
            };
        }
    };
    if !report.ok {
        let message = match turn.kind {
            AuthorKind::New => format!(
                "static check failed; nothing was installed.\n{}\nSource folder kept at {}.\n",
                report.text,
                turn.source_dir.display()
            ),
            AuthorKind::Edit => format!(
                "static check failed; the previous installed version was left untouched.\n{}\n",
                report.text
            ),
        };
        return AuthorFinish {
            message,
            status: "failed".to_owned(),
            error_summary: Some("static check failed".to_owned()),
        };
    }

    let mut read = |_prompt: &str| Ok(String::new());
    let mut prompt = TrustPrompt {
        is_tty: false,
        read_line: &mut read,
    };
    let install = install_plugin(
        env,
        &InstallOptions {
            source: turn.source_dir.display().to_string(),
            rev: None,
            sha256: None,
            name: Some(turn.name.clone()),
            replace: true,
            skip_git: true,
        },
        &mut prompt,
    );
    let report_install = match install {
        Ok(report) => report,
        Err(error) => {
            return AuthorFinish {
                message: format!(
                    "install failed: {}\nNothing was installed.\n",
                    error.message
                ),
                status: "failed".to_owned(),
                error_summary: Some("install failed".to_owned()),
            };
        }
    };
    if turn.kind == AuthorKind::New
        && let Err(error) = set_enabled(env, &turn.name, false)
    {
        return AuthorFinish {
            message: format!(
                "installed {} untrusted, but could not write enabled = false: {}\n",
                turn.name, error.message
            ),
            status: "failed".to_owned(),
            error_summary: Some("could not disable the plugin".to_owned()),
        };
    }
    let permissions_after = permissions_of(&turn.source_dir);
    let message = match turn.kind {
        AuthorKind::New => new_result_card(turn, &report.text, &permissions_after),
        AuthorKind::Edit => edit_result_card(
            env,
            turn,
            &report.text,
            &diff_summary,
            &manifest::permission_diff(&turn.permissions_before, &permissions_after),
            &report_install.next_step,
        ),
    };
    AuthorFinish {
        message,
        status: "completed".to_owned(),
        error_summary: None,
    }
}

fn new_result_card(turn: &AuthorTurn, check: &str, permissions: &Permissions) -> String {
    let mut out = format!("Plugin {} authored.\nFiles:\n", turn.name);
    for file in relative_files(&turn.source_dir) {
        out.push_str("- ");
        out.push_str(&file);
        out.push('\n');
    }
    out.push_str("Check:\n");
    out.push_str(check);
    if !check.ends_with('\n') {
        out.push('\n');
    }
    out.push_str("Kinds: ");
    out.push_str(&kinds_of(&turn.source_dir));
    out.push('\n');
    out.push_str("Permissions: ");
    out.push_str(&permissions_line(permissions));
    out.push('\n');
    out.push_str(THIRD_PARTY_WARNING);
    out.push('\n');
    out.push_str(&format!(
        "Next: run `dmuxai plugin trust {}` in a terminal, then `/plugin enable {}`.\n",
        turn.name, turn.name
    ));
    out.push_str("Installed untrusted with enabled = false. Nothing runs until you trust it on a terminal.\n");
    out.push_str(COVERAGE_NOTE);
    out
}

fn edit_result_card(
    env: &PluginEnv,
    turn: &AuthorTurn,
    check: &str,
    diff_summary: &str,
    permission_diff: &str,
    next_step: &str,
) -> String {
    let enabled = super::config::enabled_from_file(&env.user_config)
        .get(&turn.name)
        .copied();
    let enabled_text = match enabled {
        Some(true) => "true",
        Some(false) => "false",
        None => "unset",
    };
    let mut out = format!("Plugin {} edited.\nDiff:\n{diff_summary}\n", turn.name);
    if !diff_summary.ends_with('\n') {
        out.push('\n');
    }
    out.push_str("Permission diff:\n");
    out.push_str(permission_diff);
    out.push('\n');
    out.push_str("Check:\n");
    out.push_str(check);
    if !check.ends_with('\n') {
        out.push('\n');
    }
    out.push_str("Kinds: ");
    out.push_str(&kinds_of(&turn.source_dir));
    out.push('\n');
    out.push_str(THIRD_PARTY_WARNING);
    out.push('\n');
    out.push_str(&format!(
        "The plugin is untrusted again. The enabled flag was kept ({enabled_text}) and will not run until trusted.\n"
    ));
    out.push_str("Next: run `");
    out.push_str(next_step);
    out.push_str("` in a terminal, then `/plugin enable ");
    out.push_str(&turn.name);
    out.push_str("`.\n");
    out.push_str(COVERAGE_NOTE);
    out
}

fn confinement_failure(paths: &[String]) -> String {
    let mut out = format!(
        "Changes outside the plugin source folder were detected. This is detection, not prevention: dmuxai does not sandbox plugins in this version.\n{NO_SANDBOX_LINE}\n"
    );
    for path in paths {
        out.push_str(path);
        out.push('\n');
    }
    out.push_str("Nothing was installed.\n");
    out.push_str(COVERAGE_NOTE);
    out
}

struct NewRequest {
    name: String,
    kind: String,
    lang: String,
    description: String,
}

fn parse_new(args: &str) -> Result<NewRequest, String> {
    let mut tokens: Vec<&str> = args.split_whitespace().collect();
    if tokens.is_empty() {
        return Err(PLUGIN_SLASH_USAGE.to_owned());
    }
    let name = tokens.remove(0).to_owned();
    let mut kind = "command".to_owned();
    let mut lang = "sh".to_owned();
    let mut description = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        let token = tokens[index];
        if token == "--json" || token.starts_with("--json=") {
            return Err(JSON_REFUSED.to_owned());
        }
        if token == "--run" || token.starts_with("--run=") {
            return Err(CHECK_RUN_REFUSED.to_owned());
        }
        if token == "--kind" || token.starts_with("--kind=") {
            kind = take_flag(&tokens, &mut index, "--kind")?;
            continue;
        }
        if token == "--lang" || token.starts_with("--lang=") {
            lang = take_flag(&tokens, &mut index, "--lang")?;
            continue;
        }
        if token.starts_with("--") {
            return Err(format!("unknown flag {token}"));
        }
        description.push(token);
        index += 1;
    }
    let description = description.join(" ");
    if description.is_empty() {
        return Err(NEW_USAGE.to_owned());
    }
    Ok(NewRequest {
        name,
        kind,
        lang,
        description,
    })
}

fn parse_edit(args: &str) -> Result<(String, String), String> {
    let tokens: Vec<&str> = args.split_whitespace().collect();
    if has_flag(&tokens, "--json") {
        return Err(JSON_REFUSED.to_owned());
    }
    if has_flag(&tokens, "--run") {
        return Err(EDIT_RUN_REFUSED.to_owned());
    }
    let mut tokens = tokens.into_iter();
    let Some(name) = tokens.next() else {
        return Err("Usage: /plugin edit <name> <change>".to_owned());
    };
    let change = tokens.collect::<Vec<_>>().join(" ");
    if change.is_empty() {
        return Err("Usage: /plugin edit <name> <change>".to_owned());
    }
    Ok((name.to_owned(), change))
}

fn parse_install(args: &str) -> Result<InstallOptions, String> {
    let tokens: Vec<&str> = args.split_whitespace().collect();
    if tokens.is_empty() {
        return Err(INSTALL_USAGE.to_owned());
    }
    let mut source = None;
    let mut rev = None;
    let mut sha256 = None;
    let mut name = None;
    let mut replace = false;
    let mut index = 0;
    while index < tokens.len() {
        let token = tokens[index];
        if token == "--json" || token.starts_with("--json=") {
            return Err(JSON_REFUSED.to_owned());
        }
        if token == "--run" || token.starts_with("--run=") {
            return Err(CHECK_RUN_REFUSED.to_owned());
        }
        if token == "--replace" {
            replace = true;
            index += 1;
            continue;
        }
        if token == "--rev" || token.starts_with("--rev=") {
            rev = Some(take_flag(&tokens, &mut index, "--rev")?);
            continue;
        }
        if token == "--sha256" || token.starts_with("--sha256=") {
            sha256 = Some(take_flag(&tokens, &mut index, "--sha256")?);
            continue;
        }
        if token == "--name" || token.starts_with("--name=") {
            name = Some(take_flag(&tokens, &mut index, "--name")?);
            continue;
        }
        if token.starts_with("--") {
            return Err(format!("unknown flag {token}"));
        }
        if source.is_some() {
            return Err(INSTALL_USAGE.to_owned());
        }
        source = Some(token.to_owned());
        index += 1;
    }
    let Some(source) = source else {
        return Err("Usage: /plugin install <path>".to_owned());
    };
    Ok(InstallOptions {
        source,
        rev,
        sha256,
        name,
        replace,
        skip_git: false,
    })
}

fn take_flag(tokens: &[&str], index: &mut usize, name: &str) -> Result<String, String> {
    let token = tokens[*index];
    if let Some(value) = token.strip_prefix(&format!("{name}=")) {
        *index += 1;
        if value.is_empty() {
            return Err(format!("{name} needs a value"));
        }
        return Ok(value.to_owned());
    }
    if *index + 1 >= tokens.len() || tokens[*index + 1].starts_with('-') {
        return Err(format!("{name} needs a value"));
    }
    let value = tokens[*index + 1].to_owned();
    *index += 2;
    Ok(value)
}

fn one_name(args: &str, command: &str) -> Result<String, String> {
    let mut tokens = args.split_whitespace();
    let Some(name) = tokens.next() else {
        return Err(format!("Usage: /plugin {command} <name>"));
    };
    if tokens.next().is_some() {
        return Err(format!("Usage: /plugin {command} <name>"));
    }
    Ok(name.to_owned())
}

fn resolve_check_target(env: &PluginEnv, target: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(target);
    if path.is_dir() {
        return Ok(path);
    }
    let installed = env.plugin_root.join(target);
    if installed.is_dir() {
        return Ok(installed);
    }
    if let Ok(root) = source_root() {
        let source = root.join(target);
        if source.is_dir() {
            return Ok(source);
        }
    }
    Err(format!("not a plugin directory: {target}"))
}

fn build_prompt(description: &str, dir: &Path) -> (String, bool) {
    let masked = crate::run_journal::mask_sensitive_tokens(description);
    let secret_masked = masked != description;
    let mut prompt = String::from(
        "Write or update this dmuxai plugin. Change only files in this directory.\n\nDescription:\n",
    );
    prompt.push_str(&masked);
    prompt.push_str("\n\n");
    if secret_masked {
        prompt.push_str("A secret in the description was masked before you saw it.\n\n");
    }
    prompt.push_str(PROTOCOL_SUMMARY);
    prompt.push('\n');
    prompt.push_str(&plugin_files_section(dir));
    (prompt, secret_masked)
}

fn plugin_files_section(dir: &Path) -> String {
    let files = relative_files(dir);
    let mut out = String::from("Plugin files:\n");
    for file in &files {
        out.push_str("- ");
        out.push_str(file);
        out.push('\n');
    }
    out.push('\n');
    let mut budget = TOTAL_CAP;
    for file in &files {
        if budget == 0 {
            out.push_str("(further file contents omitted)\n");
            break;
        }
        let path = dir.join(file);
        let text = fs::read_to_string(&path).unwrap_or_else(|_| "(not utf-8)\n".to_owned());
        let take = text.len().min(FILE_CAP).min(budget);
        let end = floor_char_index(&text, take);
        out.push_str("--- ");
        out.push_str(file);
        out.push_str(" ---\n");
        out.push_str(&text[..end]);
        if end < text.len() {
            out.push_str("\n(truncated)\n");
        }
        if !out.ends_with('\n') {
            out.push('\n');
        }
        budget -= end;
    }
    out
}

fn relative_files(dir: &Path) -> Vec<String> {
    let mut files = Vec::new();
    walk_files(dir, dir, &mut files);
    files.sort();
    files
}

fn walk_files(root: &Path, dir: &Path, files: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(|entry| entry.ok()).collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if entry.file_name() == ".git" {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_dir() {
            walk_files(root, &path, files);
        } else if meta.file_type().is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            files.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

fn permissions_of(dir: &Path) -> Permissions {
    let text = fs::read_to_string(dir.join("plugin.toml")).unwrap_or_default();
    manifest::parse_manifest(&text)
        .manifest
        .map(|manifest| manifest.permissions)
        .unwrap_or_default()
}

fn kinds_of(dir: &Path) -> String {
    let text = fs::read_to_string(dir.join("plugin.toml")).unwrap_or_default();
    let Some(manifest) = manifest::parse_manifest(&text).manifest else {
        return "-".to_owned();
    };
    let mut kinds = Vec::new();
    for provide in manifest.provides {
        if !kinds.contains(&provide.kind) {
            kinds.push(provide.kind);
        }
    }
    if kinds.is_empty() {
        "-".to_owned()
    } else {
        kinds.join(", ")
    }
}

fn permissions_line(permissions: &Permissions) -> String {
    format!(
        "host_api=[{}] net=[{}] fs=[{}] env=[{}]",
        permissions.host_api.join(", "),
        permissions.net.join(", "),
        permissions.fs.join(", "),
        permissions.env.join(", ")
    )
}

fn snapshot_outside(env: &PluginEnv, source_dir: &Path) -> Result<OutsideSnapshot, String> {
    let mut files = BTreeMap::new();
    // Security-critical files first, with no tree cap, so a large plugin tree
    // cannot crowd them out.
    for path in [
        env.state_dir.join(TRUST_FILE),
        env.state_dir.join(TRUST_DIGEST),
        env.state_dir.join("plugin-origins.json"),
        env.user_config.clone(),
        env.workspace.join("dmuxai.toml"),
    ] {
        record_critical(&mut files, &path);
    }
    if let Ok(root) = source_root() {
        let mut cap = SNAPSHOT_CAP;
        record_dir_excluding(&mut files, &root, source_dir, &mut cap)?;
    }
    let mut cap = SNAPSHOT_CAP;
    record_tree(&mut files, &env.plugin_root, &mut cap)?;
    Ok(OutsideSnapshot {
        files,
        git_status: workspace_git_status(&env.workspace),
    })
}

fn changed_outside(before: &OutsideSnapshot, after: &OutsideSnapshot) -> Vec<String> {
    let mut paths = Vec::new();
    let keys: BTreeSet<_> = before
        .files
        .keys()
        .chain(after.files.keys())
        .cloned()
        .collect();
    for key in keys {
        let left = before
            .files
            .get(&key)
            .map(String::as_str)
            .unwrap_or("absent");
        let right = after
            .files
            .get(&key)
            .map(String::as_str)
            .unwrap_or("absent");
        if left != right {
            paths.push(key);
        }
    }
    if before.git_status != after.git_status {
        paths.push(format!("workspace git status:\n{}", after.git_status));
    }
    paths
}

fn record_critical(map: &mut BTreeMap<String, String>, path: &Path) {
    let key = path.display().to_string();
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(_) => {
            map.insert(key, "missing".to_owned());
            return;
        }
    };
    let file_type = meta.file_type();
    if file_type.is_symlink() {
        let target = fs::read_link(path)
            .map(|target| target.display().to_string())
            .unwrap_or_default();
        map.insert(key, format!("link:{target}"));
        return;
    }
    if file_type.is_file() {
        let hash = trust::sha256_file(path).unwrap_or_else(|error| format!("unreadable:{error}"));
        map.insert(key, hash);
        return;
    }
    if file_type.is_dir() {
        map.insert(key, "dir".to_owned());
        return;
    }
    map.insert(key, "special".to_owned());
}

fn record_dir_excluding(
    map: &mut BTreeMap<String, String>,
    dir: &Path,
    skip: &Path,
    cap: &mut usize,
) -> Result<(), String> {
    if fs::symlink_metadata(dir).is_err() {
        return record_tree(map, dir, cap);
    }
    if *cap == 0 {
        return Err(TOO_MANY_FILES.to_owned());
    }
    *cap -= 1;
    map.insert(dir.display().to_string(), "dir".to_owned());
    let Ok(entries) = fs::read_dir(dir) else {
        return Ok(());
    };
    let mut children: Vec<_> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .collect();
    children.sort();
    for child in children {
        if same_path(&child, skip) {
            continue;
        }
        record_tree(map, &child, cap)?;
    }
    Ok(())
}

fn record_tree(
    map: &mut BTreeMap<String, String>,
    path: &Path,
    cap: &mut usize,
) -> Result<(), String> {
    if *cap == 0 {
        return Err(TOO_MANY_FILES.to_owned());
    }
    *cap -= 1;
    let key = path.display().to_string();
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(_) => {
            map.insert(key, "missing".to_owned());
            return Ok(());
        }
    };
    let file_type = meta.file_type();
    if file_type.is_symlink() {
        let target = fs::read_link(path)
            .map(|target| target.display().to_string())
            .unwrap_or_default();
        map.insert(key, format!("link:{target}"));
        return Ok(());
    }
    if file_type.is_dir() {
        map.insert(key.clone(), "dir".to_owned());
        let Ok(entries) = fs::read_dir(path) else {
            map.insert(key, "unreadable-dir".to_owned());
            return Ok(());
        };
        let mut children: Vec<_> = entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .collect();
        children.sort();
        for child in children {
            record_tree(map, &child, cap)?;
        }
        return Ok(());
    }
    if file_type.is_file() {
        let hash = trust::sha256_file(path).unwrap_or_else(|error| format!("unreadable:{error}"));
        map.insert(key, hash);
        return Ok(());
    }
    map.insert(key, "special".to_owned());
    Ok(())
}

fn same_path(left: &Path, right: &Path) -> bool {
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}

fn reject_new_source(source: &Path, name: &str) -> Result<(), String> {
    match fs::symlink_metadata(source) {
        Ok(meta) if meta.file_type().is_symlink() => {
            Err(format!("plugin source {name} is a symlink"))
        }
        Ok(_) => Err(format!(
            "plugin source {name} already exists; use `/plugin edit {name}`"
        )),
        Err(_) => Ok(()),
    }
}

fn reject_editable_source(root: &Path, source: &Path, name: &str) -> Result<(), String> {
    let meta = match fs::symlink_metadata(source) {
        Ok(meta) => meta,
        Err(_) => {
            return Err(format!(
                "only plugins with a source folder can be edited ({name})"
            ));
        }
    };
    if meta.file_type().is_symlink() {
        return Err(format!("plugin source {name} is a symlink"));
    }
    if !meta.is_dir() {
        return Err(format!(
            "only plugins with a source folder can be edited ({name})"
        ));
    }
    ensure_under_source_root(root, source)?;
    reject_gitdir_file(source)
}

fn assert_authored_source(root: &Path, source: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(source)
        .map_err(|error| format!("cannot stat plugin source {}: {error}", source.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!("plugin source {} is a symlink", source.display()));
    }
    if !meta.is_dir() {
        return Err(format!(
            "plugin source {} is not a directory",
            source.display()
        ));
    }
    ensure_under_source_root(root, source)?;
    reject_gitdir_file(source)
}

fn ensure_under_source_root(root: &Path, source: &Path) -> Result<(), String> {
    let root = fs::canonicalize(root).map_err(|error| {
        format!(
            "cannot resolve plugin source folder {}: {error}",
            root.display()
        )
    })?;
    let source = fs::canonicalize(source)
        .map_err(|error| format!("cannot resolve plugin source {}: {error}", source.display()))?;
    if source == root || !source.starts_with(&root) {
        return Err(format!(
            "plugin source {} is outside the plugin source folder",
            source.display()
        ));
    }
    Ok(())
}

fn reject_gitdir_file(source: &Path) -> Result<(), String> {
    let git = source.join(".git");
    if let Ok(meta) = fs::symlink_metadata(&git)
        && !meta.is_dir()
    {
        return Err("plugin source .git must be a directory, not a gitdir file".to_owned());
    }
    Ok(())
}

fn remove_real_dir(path: &Path) {
    if let Ok(meta) = fs::symlink_metadata(path)
        && meta.is_dir()
        && !meta.file_type().is_symlink()
    {
        let _ = fs::remove_dir_all(path);
    }
}

fn backup_installed(env: &PluginEnv, name: &str) -> Result<Option<InstalledBackup>, String> {
    let dest = env.plugin_root.join(name);
    if fs::symlink_metadata(&dest).is_err() {
        return Ok(None);
    }
    let n = GIT_HOME_SEQ.fetch_add(1, Ordering::Relaxed);
    let backup = std::env::temp_dir().join(format!(
        "dmuxai-plugin-edit-{name}-{}-{n}",
        std::process::id()
    ));
    let fingerprint = tree_fingerprint(&dest);
    if let Err(error) = copy_identical(&dest, &backup) {
        let _ = remove_path(&backup);
        return Err(error);
    }
    Ok(Some(InstalledBackup {
        dest,
        backup,
        fingerprint,
    }))
}

/// Restores `plugin_root/<name>` when an edit turn changed it.
/// `Ok(true)` means the tree was replaced from the pre-turn copy.
pub fn restore_installed_tree(turn: &AuthorTurn) -> Result<bool, String> {
    let Some(backup) = &turn.installed_backup else {
        return Ok(false);
    };
    if tree_fingerprint(&backup.dest) == backup.fingerprint {
        return Ok(false);
    }
    replace_tree(&backup.dest, &backup.backup)?;
    Ok(true)
}

fn append_restore(turn: &AuthorTurn, mut message: String) -> String {
    match restore_installed_tree(turn) {
        Ok(true) => message.push_str("Restored the previous installed plugin files.\n"),
        Ok(false) => {}
        Err(error) => message.push_str(&format!(
            "Could not restore the installed plugin: {error}\n"
        )),
    }
    message
}

fn tree_fingerprint(path: &Path) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    if fs::symlink_metadata(path).is_err() {
        map.insert(".".to_owned(), "missing".to_owned());
        return map;
    }
    walk_fingerprint(&mut map, path, path);
    map
}

fn walk_fingerprint(map: &mut BTreeMap<String, String>, root: &Path, path: &Path) {
    let rel = match path.strip_prefix(root) {
        Ok(rel) if rel.as_os_str().is_empty() => ".".to_owned(),
        Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
        Err(_) => path.display().to_string(),
    };
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) => {
            map.insert(rel, format!("unreadable:{error}"));
            return;
        }
    };
    let mode = unix_mode(&meta);
    let file_type = meta.file_type();
    if file_type.is_symlink() {
        let target = fs::read_link(path)
            .map(|target| target.display().to_string())
            .unwrap_or_default();
        map.insert(rel, format!("link:{mode}:{target}"));
        return;
    }
    if file_type.is_dir() {
        map.insert(rel.clone(), format!("dir:{mode}"));
        let Ok(entries) = fs::read_dir(path) else {
            map.insert(format!("{rel}/"), "unreadable-dir".to_owned());
            return;
        };
        let mut children: Vec<_> = entries.filter_map(|entry| entry.ok()).collect();
        children.sort_by_key(|entry| entry.file_name());
        for child in children {
            walk_fingerprint(map, root, &child.path());
        }
        return;
    }
    if file_type.is_file() {
        let hash = trust::sha256_file(path).unwrap_or_else(|error| format!("unreadable:{error}"));
        map.insert(rel, format!("file:{mode}:{hash}"));
        return;
    }
    map.insert(rel, format!("special:{mode}"));
}

fn unix_mode(meta: &fs::Metadata) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode()
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        0
    }
}

fn replace_tree(dest: &Path, backup: &Path) -> Result<(), String> {
    let parent = dest
        .parent()
        .ok_or_else(|| format!("installed plugin has no parent: {}", dest.display()))?;
    let staging = parent.join(format!(
        ".dmuxai-restore-{}-{}",
        dest.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("plugin"),
        std::process::id()
    ));
    remove_path(&staging)?;
    if let Err(error) = copy_identical(backup, &staging) {
        let _ = remove_path(&staging);
        return Err(error);
    }
    remove_path(dest)?;
    if let Err(error) = fs::rename(&staging, dest) {
        let _ = fs::rename(&staging, dest);
        return Err(format!("failed to restore {}: {error}", dest.display()));
    }
    Ok(())
}

fn copy_identical(src: &Path, dst: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(src)
        .map_err(|error| format!("failed to stat {}: {error}", src.display()))?;
    let file_type = meta.file_type();
    if file_type.is_symlink() {
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("failed to create {}: {error}", parent.display()))?;
        }
        let target = fs::read_link(src)
            .map_err(|error| format!("failed to read link {}: {error}", src.display()))?;
        std::os::unix::fs::symlink(&target, dst)
            .map_err(|error| format!("failed to copy link {}: {error}", src.display()))?;
        return Ok(());
    }
    if file_type.is_dir() {
        fs::create_dir_all(dst)
            .map_err(|error| format!("failed to create {}: {error}", dst.display()))?;
        fs::set_permissions(dst, meta.permissions())
            .map_err(|error| format!("failed to set permissions on {}: {error}", dst.display()))?;
        let mut entries = fs::read_dir(src)
            .map_err(|error| format!("failed to read {}: {error}", src.display()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("failed to read {}: {error}", src.display()))?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            copy_identical(&entry.path(), &dst.join(entry.file_name()))?;
        }
        return Ok(());
    }
    if file_type.is_file() {
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("failed to create {}: {error}", parent.display()))?;
        }
        fs::copy(src, dst).map_err(|error| {
            format!(
                "failed to copy {} to {}: {error}",
                src.display(),
                dst.display()
            )
        })?;
        return Ok(());
    }
    Err(format!("cannot back up special file {}", src.display()))
}

fn remove_path(path: &Path) -> Result<(), String> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(format!("failed to stat {}: {error}", path.display()));
        }
    };
    if meta.file_type().is_symlink() || meta.is_file() {
        fs::remove_file(path)
            .map_err(|error| format!("failed to remove {}: {error}", path.display()))
    } else {
        fs::remove_dir_all(path)
            .map_err(|error| format!("failed to remove {}: {error}", path.display()))
    }
}

fn workspace_git_status(workspace: &Path) -> String {
    let Ok(home) = git_home() else {
        return "error: git home".to_owned();
    };
    match git_raw(
        workspace,
        &home.0,
        &["status", "--porcelain", "--untracked-files=all"],
    ) {
        Ok(output) if output.status.success() => String::from_utf8_lossy(&output.stdout)
            .trim_end()
            .to_owned(),
        Ok(output) => format!(
            "exit {}\n{}",
            output.status.code().unwrap_or(1),
            String::from_utf8_lossy(&output.stderr).trim()
        ),
        Err(error) => format!("error: {error}"),
    }
}

fn source_diff_summary(dir: &Path) -> String {
    let Ok(home) = git_home() else {
        return "git unavailable\n".to_owned();
    };
    let status = git_text(
        dir,
        &home.0,
        &["status", "--porcelain", "--untracked-files=all"],
    );
    let stat = git_text(dir, &home.0, &["diff", "--stat"]);
    let mut out = String::new();
    if status.trim().is_empty() && stat.trim().is_empty() {
        out.push_str("no file changes\n");
        return out;
    }
    if !status.trim().is_empty() {
        out.push_str(status.trim_end());
        out.push('\n');
    }
    if !stat.trim().is_empty() {
        out.push_str(stat.trim_end());
        out.push('\n');
    }
    out
}

fn floor_char_index(text: &str, mut index: usize) -> usize {
    if index >= text.len() {
        return text.len();
    }
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn cap_text(text: &str) -> String {
    let masked = crate::run_journal::mask_sensitive_tokens(text);
    let mut out: String = masked.chars().take(300).collect();
    if masked.chars().count() > 300 {
        out.push_str("...");
    }
    out
}

struct GitHome(PathBuf);

impl Drop for GitHome {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn git_home() -> Result<GitHome, String> {
    let n = GIT_HOME_SEQ.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("dmuxai-plugin-git-{}-{n}", std::process::id()));
    fs::create_dir_all(&path).map_err(|error| format!("git home: {error}"))?;
    Ok(GitHome(path))
}

fn git_init(dir: &Path) -> Result<(), String> {
    let home = git_home()?;
    git(dir, &home.0, &["init"])
}

fn git(dir: &Path, home: &Path, args: &[&str]) -> Result<(), String> {
    let output = git_raw(dir, home, args)?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(format!(
        "git {} failed: {}",
        args.first().copied().unwrap_or("git"),
        stderr.trim()
    ))
}

fn git_text(dir: &Path, home: &Path, args: &[&str]) -> String {
    match git_raw(dir, home, args) {
        Ok(output) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).into_owned()
        }
        Ok(output) => format!(
            "exit {}\n{}",
            output.status.code().unwrap_or(1),
            String::from_utf8_lossy(&output.stderr).trim()
        ),
        Err(error) => format!("error: {error}"),
    }
}

fn git_raw(dir: &Path, home: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(args);
    cmd.env_clear()
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("HOME", home)
        .stdin(Stdio::null());
    if let Some(path) = std::env::var_os("PATH") {
        cmd.env("PATH", path);
    }
    cmd.output().map_err(|error| format!("git: {error}"))
}
