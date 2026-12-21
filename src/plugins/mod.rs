//! Plugin discovery, trust, command dispatch, and the author kit.
//!
//! SPEC-plugins PR 2a and PR 2b. The core does not deliver hooks or launch
//! services; `plugin check --run` feeds fixture events to a hook executable.

mod author;
mod config;
mod install;
mod manifest;
pub mod slash;
mod spawn;
mod trust;

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{IsTerminal, Read, Seek, Write};
use std::path::{Path, PathBuf};

pub use author::{
    CHECK_HOOK_SECRET, CHECK_RUN_RIGHTS_LINE, CheckReport, SERVICES_NOT_AVAILABLE, check_path,
    scaffold_plugin,
};
pub use install::{
    InstallOptions, InstallReport, git_clone_args, git_origin, install_plugin, remove_plugin,
    validate_git_url,
};
pub use manifest::override_deprecations_for_test;
use manifest::{
    HOST_API_V1, NO_SANDBOX_LINE, WINDOWS_DRIVE_MESSAGE, is_reserved_name, path_on_windows_drive,
    permission_diff, protocol_supported, valid_plugin_name,
};
pub use manifest::{
    PERMISSIONS_INFORMATIONAL_LINE, Permissions, ProtocolDeprecation, SUPPORTED_PROTOCOL_MAJORS,
    SemVer, SourceClass, THIRD_PARTY_WARNING, core_version, deprecation_warnings_for,
    is_never_passed_env, is_secret_env_name, protocol_deprecations, trust_carries_across_update,
    version_satisfies,
};
pub use spawn::{
    CaptureLimits, Captured, KILL_GRACE, LINE_CAP, STDOUT_CAP, TRUNCATED, capture, mask_outbound,
    plugin_child_env,
};
pub use trust::{AgentContext, TrustPrompt, TrustRecord};

pub const PLUGIN_USAGE: &str = "\
Usage: dmuxai plugin list|info|install|remove|trust|untrust|enable|disable|doctor|new|check

Manage third-party plugins. install copies a directory, a .tar/.tar.gz/.tgz
archive, or an https:// or ssh:// git URL into the user plugin directory.
The plugin is installed untrusted.

  list [--json]             List discovered plugins
  info <name> [--json]      Show one plugin
  install <path|tarball|git-url> [--rev REV] [--sha256 HEX] [--name NAME] [--replace]
                            Copy a plugin in and show the trust step
  remove <name>             Delete a plugin, its trust record, and its config
  trust <name>              Trust a plugin (a terminal must type yes)
  untrust <name>            Forget a trust record
  enable <name>             Enable a plugin in the user config
  disable <name>            Disable a plugin in the user config
  doctor [--json]           Report plugins that are not safe to run
  new <name> --kind KIND    Write a skeleton (KIND: command|hook|service)
  check <path> [--run] [--json]
                            Validate a plugin; --run executes a temp copy

Third-party plugin: it runs with your user rights. dmuxai does not sandbox plugins in this version.
Permissions are not an OS sandbox and this version has no CPU or memory limits: a trusted plugin runs with your privileges and can read your files.
Permissions are informational in this version: they are shown and pinned, not enforced; a plugin can also read core data through the dmuxai ... --json CLI, which is not limited by [permissions].
";

const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const MAX_PLUGINS: usize = 64;

#[derive(Debug)]
pub struct PluginError {
    pub code: i32,
    pub message: String,
    pub not_found: bool,
}

impl PluginError {
    fn usage(message: impl Into<String>) -> Self {
        Self {
            code: 2,
            message: message.into(),
            not_found: false,
        }
    }

    fn failed(message: impl Into<String>) -> Self {
        Self {
            code: 1,
            message: message.into(),
            not_found: false,
        }
    }

    fn not_found() -> Self {
        Self {
            code: 2,
            message: String::new(),
            not_found: true,
        }
    }

    fn io(error: String) -> Self {
        Self::failed(error)
    }
}

/// Paths and agent context for one plugin operation. Tests build this directly
/// so they never write the real home directory.
#[derive(Debug, Clone)]
pub struct PluginEnv {
    pub plugin_root: PathBuf,
    pub state_dir: PathBuf,
    pub user_config: PathBuf,
    pub workspace: PathBuf,
    pub dmuxai_bin: PathBuf,
    pub agent: AgentContext,
}

impl PluginEnv {
    pub fn from_process() -> Result<Self, String> {
        let plugin_root = resolve_plugin_root()?;
        let state_dir = crate::state_path::state_base().map_err(|error| error.to_string())?;
        let user_config = crate::settings::default_user_config_path().ok_or_else(|| {
            "cannot locate the user config (HOME / XDG_CONFIG_HOME unset)".to_owned()
        })?;
        let workspace = workspace_from_process();
        let dmuxai_bin = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("dmuxai"));
        Ok(Self {
            plugin_root,
            state_dir,
            user_config,
            workspace,
            dmuxai_bin,
            agent: AgentContext::from_process(),
        })
    }

    /// `plugin new` and `plugin check` (FR-4554, FR-4556).
    ///
    /// Does not read the user config or `DMUXAI_CONFIG`, and does not require
    /// `HOME` or `XDG_CONFIG_HOME`. The workspace is `DMUXAI_WORKSPACE` when
    /// that variable is set, otherwise the current directory.
    pub fn for_author() -> Self {
        let plugin_root = resolve_plugin_root().unwrap_or_default();
        let state_dir = crate::state_path::state_base().unwrap_or_default();
        let workspace = author_workspace();
        let dmuxai_bin = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("dmuxai"));
        Self {
            plugin_root,
            state_dir,
            user_config: PathBuf::new(),
            workspace,
            dmuxai_bin,
            agent: AgentContext::from_process(),
        }
    }
}

fn author_workspace() -> PathBuf {
    if let Some(path) = std::env::var_os("DMUXAI_WORKSPACE").filter(|path| !path.is_empty()) {
        return PathBuf::from(path);
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Workspace passed to a plugin as `DMUXAI_WORKSPACE` (FR-4520).
///
/// `-C` already stores the canonical directory in the environment. `--config`
/// selects the user config, and `[workspace] dir` there is the directory the
/// core would use. The config file path itself is never used.
fn workspace_from_process() -> PathBuf {
    if let Some(path) = std::env::var_os("DMUXAI_WORKSPACE").filter(|path| !path.is_empty()) {
        return PathBuf::from(path);
    }
    let configured = crate::settings::load_user_workspace_settings().dir;
    if let Some(dir) = configured
        .as_deref()
        .map(str::trim)
        .filter(|dir| !dir.is_empty())
    {
        let expanded = crate::settings::expand_home(dir);
        if let Ok(canonical) = crate::workspace::validate_workspace_dir_no_probe(&expanded) {
            return canonical;
        }
        return expanded;
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// FR-4517 lines shown together wherever the no-sandbox disclosure appears.
fn sandbox_notice() -> String {
    format!("{NO_SANDBOX_LINE}\n{PERMISSIONS_INFORMATIONAL_LINE}")
}

pub fn plugin_dir_override_honored() -> bool {
    cfg!(debug_assertions)
}

pub fn resolve_plugin_root_with(
    honor_override: bool,
    override_value: Option<&str>,
    config_home: Option<&Path>,
    home: Option<&Path>,
) -> Result<PathBuf, String> {
    if honor_override
        && let Some(value) = override_value
            .map(str::trim)
            .filter(|value| !value.is_empty())
    {
        return Ok(PathBuf::from(value));
    }
    if let Some(base) = config_home.filter(|path| !path.as_os_str().is_empty()) {
        return Ok(base.join("dmuxai").join("plugins"));
    }
    if let Some(home) = home.filter(|path| !path.as_os_str().is_empty()) {
        return Ok(home.join(".config").join("dmuxai").join("plugins"));
    }
    Err("cannot locate the plugin directory (HOME / XDG_CONFIG_HOME unset)".to_owned())
}

pub fn resolve_plugin_root() -> Result<PathBuf, String> {
    let override_value = std::env::var("DMUXAI_PLUGIN_DIR").ok();
    let config_home = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    resolve_plugin_root_with(
        plugin_dir_override_honored(),
        override_value.as_deref(),
        config_home.as_deref(),
        home.as_deref(),
    )
}

pub fn path_is_windows_drive(path: &Path) -> bool {
    path_on_windows_drive(path)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginCommand {
    List {
        json: bool,
    },
    Info {
        name: String,
        json: bool,
    },
    Trust {
        name: String,
    },
    Untrust {
        name: String,
    },
    Enable {
        name: String,
    },
    Disable {
        name: String,
    },
    Doctor {
        json: bool,
    },
    New {
        name: String,
        kind: String,
        lang: String,
        dir: Option<String>,
    },
    Check {
        path: String,
        run: bool,
        json: bool,
    },
    Install {
        source: String,
        rev: Option<String>,
        sha256: Option<String>,
        name: Option<String>,
        replace: bool,
    },
    Remove {
        name: String,
    },
}

#[derive(Debug, Clone)]
pub struct PluginView {
    pub name: String,
    pub version: String,
    pub description: String,
    pub dir: PathBuf,
    pub kinds: Vec<String>,
    pub declared_commands: Vec<String>,
    pub commands: Vec<String>,
    pub compat: String,
    pub reason: String,
    pub warnings: Vec<String>,
    pub enabled: bool,
    pub trusted: bool,
    pub trust_note: String,
    pub source: String,
    pub origin: String,
    pub permissions: Permissions,
    pub manifest_sha256: String,
    pub exec_sha256: String,
    pub tree_sha256: String,
    pub command: Vec<String>,
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct Catalog {
    pub plugins: Vec<PluginView>,
    pub digest_mismatch: bool,
    pub scan_warning: String,
}

impl Catalog {
    fn by_name(&self, name: &str) -> Option<&PluginView> {
        self.plugins.iter().find(|plugin| plugin.name == name)
    }

    fn claimed(&self, word: &str) -> Option<&PluginView> {
        self.plugins
            .iter()
            .find(|plugin| plugin.commands.iter().any(|command| command == word))
    }

    fn declared(&self, word: &str) -> Option<&PluginView> {
        self.plugins.iter().find(|plugin| {
            plugin
                .declared_commands
                .iter()
                .any(|command| command == word)
        })
    }
}

pub fn discover(env: &PluginEnv) -> Result<Catalog, PluginError> {
    if !env.plugin_root.exists() {
        return Ok(Catalog {
            plugins: Vec::new(),
            digest_mismatch: trust::load(&env.state_dir)
                .map(|store| store.digest_mismatch)
                .unwrap_or(false),
            scan_warning: String::new(),
        });
    }
    if !env.plugin_root.is_dir() {
        return Err(PluginError::failed(format!(
            "plugin directory is not a directory: {}",
            env.plugin_root.display()
        )));
    }
    let store = trust::load(&env.state_dir).map_err(PluginError::io)?;
    let enabled = config::enabled_from_file(&env.user_config);
    let mut entries = fs::read_dir(&env.plugin_root)
        .map_err(|error| {
            PluginError::failed(format!(
                "failed to read {}: {error}",
                env.plugin_root.display()
            ))
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            PluginError::failed(format!(
                "failed to read {}: {error}",
                env.plugin_root.display()
            ))
        })?;
    entries.sort_by_key(|entry| entry.file_name());
    let mut scan_warning = String::new();
    if entries.len() > MAX_PLUGINS {
        scan_warning = format!("plugin scan stopped after {MAX_PLUGINS} directories");
        entries.truncate(MAX_PLUGINS);
    }
    let origins = install::recorded_origins(&env.state_dir);
    let mut plugins = Vec::new();
    for entry in entries {
        plugins.push(inspect_entry(
            &entry.path(),
            env,
            &store,
            &enabled,
            &origins,
        ));
    }
    assign_conflicts(&mut plugins);
    Ok(Catalog {
        plugins,
        digest_mismatch: store.digest_mismatch,
        scan_warning,
    })
}

fn inspect_entry(
    path: &Path,
    env: &PluginEnv,
    store: &trust::TrustStore,
    enabled: &BTreeMap<String, bool>,
    origins: &BTreeMap<String, String>,
) -> PluginView {
    let dir_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut view = PluginView {
        name: dir_name.clone(),
        version: String::new(),
        description: String::new(),
        dir: path.to_path_buf(),
        kinds: Vec::new(),
        declared_commands: Vec::new(),
        commands: Vec::new(),
        compat: "invalid".to_owned(),
        reason: String::new(),
        warnings: Vec::new(),
        enabled: enabled.get(&dir_name).copied().unwrap_or(true),
        trusted: false,
        trust_note: String::new(),
        source: SourceClass::ThirdParty.as_str().to_owned(),
        origin: origins
            .get(&dir_name)
            .cloned()
            .unwrap_or_else(|| "path".to_owned()),
        permissions: Permissions::default(),
        manifest_sha256: String::new(),
        exec_sha256: String::new(),
        tree_sha256: String::new(),
        command: Vec::new(),
        timeout_secs: None,
    };
    if let Ok(meta) = fs::symlink_metadata(path)
        && meta.file_type().is_symlink()
    {
        let target = fs::read_link(path).unwrap_or_default();
        view.reason = if trust::symlink_escapes(&env.plugin_root, path, &target) {
            "symlink target escapes the plugin directory".to_owned()
        } else {
            "plugin directory must not be a symlink".to_owned()
        };
        return view;
    }
    if !path.is_dir() {
        view.reason = "plugin path is not a directory".to_owned();
        return view;
    }
    if !valid_plugin_name(&dir_name) {
        view.reason = format!("directory name '{dir_name}' must match [a-z][a-z0-9-]{{0,31}}");
        return view;
    }
    if is_reserved_name(&dir_name) {
        view.reason = format!("name '{dir_name}' is reserved");
        return view;
    }
    if path_on_windows_drive(path) || path_on_windows_drive(&env.plugin_root) {
        view.compat = "incompatible".to_owned();
        view.reason = WINDOWS_DRIVE_MESSAGE.to_owned();
        return view;
    }
    let manifest_path = path.join("plugin.toml");
    if !manifest_path.is_file() {
        view.reason = "missing plugin.toml".to_owned();
        return view;
    }
    let bytes = match read_limited(&manifest_path, MAX_MANIFEST_BYTES) {
        Ok(bytes) => bytes,
        Err(error) => {
            view.reason = error;
            return view;
        }
    };
    let text = String::from_utf8_lossy(&bytes);
    let parsed = manifest::parse_manifest(&text);
    view.warnings = parsed.warnings;
    let Some(parsed_manifest) = parsed.manifest else {
        view.reason = parsed
            .errors
            .into_iter()
            .chain(parsed.incompatible)
            .collect::<Vec<_>>()
            .join("; ");
        return view;
    };
    if parsed_manifest.name != dir_name {
        view.reason = format!(
            "directory name '{dir_name}' does not match manifest name '{}'",
            parsed_manifest.name
        );
        view.name = dir_name;
        return view;
    }
    view.name = parsed_manifest.name;
    view.version = parsed_manifest.version;
    view.description = parsed_manifest.description;
    view.permissions = parsed_manifest.permissions;
    view.command = parsed_manifest.command;
    view.timeout_secs = parsed_manifest.timeout_secs;
    view.enabled = enabled.get(&view.name).copied().unwrap_or(true);
    for provide in &parsed_manifest.provides {
        view.kinds.push(provide.kind.clone());
        if provide.kind == "command" {
            view.declared_commands.push(provide.name.clone());
        }
    }
    if !parsed.errors.is_empty() {
        view.reason = parsed.errors.join("; ");
        return view;
    }
    if !parsed.incompatible.is_empty() {
        view.compat = "incompatible".to_owned();
        view.reason = parsed.incompatible.join("; ");
        return view;
    }
    if !protocol_supported(parsed_manifest.protocol) {
        view.compat = "incompatible".to_owned();
        view.reason = format!("protocol {} is not supported", parsed_manifest.protocol);
        return view;
    }
    if parsed_manifest
        .host_api
        .as_deref()
        .is_some_and(|api| api != HOST_API_V1)
    {
        view.compat = "incompatible".to_owned();
        view.reason = format!("host_api is not {HOST_API_V1}");
        return view;
    }
    match hash_plugin(path, &view.command) {
        Ok((manifest_sha, exec_sha, tree_sha)) => {
            view.manifest_sha256 = manifest_sha;
            view.exec_sha256 = exec_sha;
            view.tree_sha256 = tree_sha;
        }
        Err(error) => {
            view.reason = error;
            return view;
        }
    }
    view.compat = "ok".to_owned();
    if let Some(record) = store.get(&view.name) {
        let same = record.manifest_sha256 == view.manifest_sha256
            && record.exec_sha256 == view.exec_sha256
            && record.tree_sha256 == view.tree_sha256
            && record.permissions == view.permissions
            && record.origin == view.origin;
        view.trusted = same;
        if !same {
            view.trust_note = untrust_note(record, &view);
        }
    }
    view
}

fn untrust_note(record: &TrustRecord, view: &PluginView) -> String {
    let mut parts = Vec::new();
    if record.manifest_sha256 != view.manifest_sha256 {
        parts.push("manifest changed".to_owned());
    }
    if record.exec_sha256 != view.exec_sha256 {
        parts.push("executable changed".to_owned());
    }
    if record.tree_sha256 != view.tree_sha256 {
        parts.push("plugin files changed".to_owned());
    }
    if record.permissions != view.permissions {
        parts.push(permission_diff(&record.permissions, &view.permissions));
    }
    if record.origin != view.origin {
        parts.push("origin changed".to_owned());
    }
    parts.join("; ")
}

fn hash_plugin(dir: &Path, command: &[String]) -> Result<(String, String, String), String> {
    let manifest = dir.join("plugin.toml");
    let manifest_sha = trust::sha256_file(&manifest)?;
    let program = command
        .first()
        .ok_or_else(|| "exec.command is empty".to_owned())?;
    let resolved = resolve_exec(dir, program)?;
    let exec_sha = trust::sha256_file(&resolved)?;
    let tree_sha = trust::tree_sha256(dir)?;
    Ok((manifest_sha, exec_sha, tree_sha))
}

fn resolve_exec(root: &Path, program: &str) -> Result<PathBuf, String> {
    let path = Path::new(program);
    if path
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err("executable path must not contain '..'".to_owned());
    }
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    let root_canon = root
        .canonicalize()
        .map_err(|error| format!("failed to resolve {}: {error}", root.display()))?;
    let canon = joined
        .canonicalize()
        .map_err(|_| format!("missing executable {}", joined.display()))?;
    if !canon.starts_with(&root_canon) {
        return Err("executable is outside the plugin directory".to_owned());
    }
    if !crate::settings::is_executable_file(&canon) {
        return Err(format!("missing executable {}", joined.display()));
    }
    Ok(canon)
}

fn assign_conflicts(plugins: &mut [PluginView]) {
    let mut claimed: BTreeSet<String> = BTreeSet::new();
    for plugin in plugins.iter_mut() {
        if plugin.compat != "ok" {
            continue;
        }
        let names = plugin.declared_commands.clone();
        let conflict = names.iter().any(|name| is_reserved_name(name))
            || names.iter().any(|name| claimed.contains(name))
            || names
                .iter()
                .enumerate()
                .any(|(index, name)| names.iter().skip(index + 1).any(|other| other == name));
        if conflict {
            plugin.compat = "conflict".to_owned();
            plugin.reason = "command name conflicts with a built-in or another plugin".to_owned();
            plugin.commands.clear();
            plugin.trusted = false;
        } else {
            claimed.extend(names.iter().cloned());
            plugin.commands = names;
        }
    }
}

fn read_limited(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    let file = fs::File::open(path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    let mut buf = Vec::new();
    file.take(max.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    if buf.len() as u64 > max {
        return Err(format!("{} is larger than {max} bytes", path.display()));
    }
    Ok(buf)
}

pub fn help_section(env: &PluginEnv) -> Option<String> {
    let catalog = discover(env).ok()?;
    if catalog.plugins.is_empty() {
        return None;
    }
    let mut lines = vec!["Plugins:".to_owned()];
    let mut any = false;
    for plugin in &catalog.plugins {
        if plugin.commands.is_empty() {
            continue;
        }
        any = true;
        let names = plugin.commands.join(", ");
        let trust = if plugin.trusted {
            "trusted"
        } else {
            "untrusted"
        };
        lines.push(format!("  {names}  {}  {trust}", plugin.name));
    }
    if !any {
        lines.push("  (no plugin commands)".to_owned());
    }
    Some(lines.join("\n"))
}

pub fn help_section_from_process() -> Option<String> {
    let env = PluginEnv::from_process().ok()?;
    help_section(&env).map(|text| format!("{text}\n"))
}

pub fn execute_cli(command: PluginCommand) -> i32 {
    let author = matches!(
        &command,
        PluginCommand::New { .. } | PluginCommand::Check { .. }
    );
    let env = if author {
        PluginEnv::for_author()
    } else {
        match PluginEnv::from_process() {
            Ok(env) => env,
            Err(error) => {
                eprintln!("error: {error}");
                return 2;
            }
        }
    };
    match execute_in(&env, command) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {}", error.message);
            error.code
        }
    }
}

fn execute_in(env: &PluginEnv, command: PluginCommand) -> Result<i32, PluginError> {
    let reads_config = !matches!(
        command,
        PluginCommand::New { .. } | PluginCommand::Check { .. }
    );
    if reads_config {
        print_workspace_plugin_warning();
    }
    match command {
        PluginCommand::List { json } => {
            let catalog = discover(env)?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string(&list_json(&catalog)).unwrap_or_else(|_| "{}".to_owned())
                );
            } else {
                print!("{}", list_text(&catalog));
            }
            Ok(0)
        }
        PluginCommand::Info { name, json } => {
            let catalog = discover(env)?;
            let plugin = catalog
                .by_name(&name)
                .ok_or_else(|| PluginError::usage(format!("unknown plugin '{name}'")))?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string(&info_json(plugin, &catalog))
                        .unwrap_or_else(|_| "{}".to_owned())
                );
            } else {
                print!("{}", info_text(plugin, &catalog));
            }
            Ok(0)
        }
        PluginCommand::Trust { name } => {
            let mut line = String::new();
            let mut read = |prompt: &str| {
                eprint!("{prompt}");
                let _ = std::io::stderr().flush();
                line.clear();
                std::io::stdin().read_line(&mut line)?;
                Ok(line.clone())
            };
            let is_tty = std::io::stdin().is_terminal()
                && std::io::stdout().is_terminal()
                && std::io::stderr().is_terminal();
            let mut prompt = TrustPrompt {
                is_tty,
                read_line: &mut read,
            };
            trust_plugin(env, &name, &mut prompt)?;
            println!("trusted {name}");
            Ok(0)
        }
        PluginCommand::Untrust { name } => {
            untrust_plugin(env, &name)?;
            println!("untrusted {name}");
            Ok(0)
        }
        PluginCommand::Enable { name } => {
            set_enabled(env, &name, true)?;
            println!("enabled {name}");
            Ok(0)
        }
        PluginCommand::Disable { name } => {
            set_enabled(env, &name, false)?;
            println!("disabled {name}");
            Ok(0)
        }
        PluginCommand::Doctor { json } => {
            let catalog = discover(env)?;
            let report = doctor_report(&catalog, env);
            if json {
                println!(
                    "{}",
                    serde_json::to_string(&report).unwrap_or_else(|_| "{}".to_owned())
                );
            } else {
                print!("{}", doctor_text(&report));
            }
            if report.ok { Ok(0) } else { Ok(1) }
        }
        PluginCommand::New {
            name,
            kind,
            lang,
            dir,
        } => {
            let parent = match dir {
                Some(dir) => PathBuf::from(dir),
                None => std::env::current_dir().map_err(|error| {
                    PluginError::usage(format!("cannot read the current directory: {error}"))
                })?,
            };
            let dest = scaffold_plugin(&env.plugin_root, &parent, &name, &kind, &lang)?;
            println!("wrote {}", dest.display());
            println!("dmuxai plugin check {}", dest.display());
            Ok(0)
        }
        PluginCommand::Check { path, run, json } => {
            let report = check_path(Path::new(&path), run, &env.dmuxai_bin)?;
            if let Some(line) = &report.rights_line {
                eprintln!("{line}");
            }
            if json {
                println!("{}", report.json);
            } else {
                print!("{}", report.text);
            }
            if report.ok { Ok(0) } else { Ok(1) }
        }
        PluginCommand::Install {
            source,
            rev,
            sha256,
            name,
            replace,
        } => {
            let mut line = String::new();
            let mut read = |prompt: &str| {
                eprint!("{prompt}");
                let _ = std::io::stderr().flush();
                line.clear();
                std::io::stdin().read_line(&mut line)?;
                Ok(line.clone())
            };
            let is_tty = std::io::stdin().is_terminal()
                && std::io::stdout().is_terminal()
                && std::io::stderr().is_terminal();
            let mut prompt = TrustPrompt {
                is_tty,
                read_line: &mut read,
            };
            let report = install_plugin(
                env,
                &InstallOptions {
                    source,
                    rev,
                    sha256,
                    name,
                    replace,
                    skip_git: false,
                },
                &mut prompt,
            )?;
            println!("installed {}", report.name);
            if report.trusted {
                println!("trusted {}", report.name);
            } else {
                println!("{}", report.next_step);
            }
            Ok(0)
        }
        PluginCommand::Remove { name } => {
            remove_plugin(env, &name)?;
            println!("removed {name}");
            Ok(0)
        }
    }
}

fn print_workspace_plugin_warning() {
    let workspace = std::env::var_os("DMUXAI_WORKSPACE")
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    let settings = crate::settings::DmuxSettings::load(&workspace);
    for warning in &settings.config_warnings {
        if warning.contains("[plugins]") {
            eprintln!("warning: {warning}");
        }
    }
}

fn list_json(catalog: &Catalog) -> serde_json::Value {
    serde_json::json!({
        "plugin_protocol": SUPPORTED_PROTOCOL_MAJORS,
        "warning": THIRD_PARTY_WARNING,
        "trust_store": if catalog.digest_mismatch { "digest mismatch" } else { "ok" },
        "plugins": catalog.plugins.iter().map(plugin_json).collect::<Vec<_>>(),
    })
}

fn info_json(plugin: &PluginView, catalog: &Catalog) -> serde_json::Value {
    let mut value = plugin_json(plugin);
    value["plugin_protocol"] = serde_json::json!(SUPPORTED_PROTOCOL_MAJORS);
    value["sandbox"] = serde_json::json!(sandbox_notice());
    value["trust_store"] = serde_json::json!(if catalog.digest_mismatch {
        "digest mismatch"
    } else {
        "ok"
    });
    value
}

fn plugin_json(plugin: &PluginView) -> serde_json::Value {
    serde_json::json!({
        "name": plugin.name,
        "version": plugin.version,
        "kinds": plugin.kinds,
        "commands": plugin.declared_commands,
        "enabled": plugin.enabled,
        "trusted": plugin.trusted,
        "compat": plugin.compat,
        "source": plugin.source,
        "origin": plugin.origin,
        "path": plugin.dir.display().to_string(),
        "reason": plugin.reason,
        "trust_note": plugin.trust_note,
        "warnings": plugin.warnings,
        "warning": THIRD_PARTY_WARNING,
        "sandbox": sandbox_notice(),
        "permissions": plugin.permissions,
    })
}

fn list_text(catalog: &Catalog) -> String {
    let mut out = String::new();
    out.push_str(THIRD_PARTY_WARNING);
    out.push('\n');
    out.push_str(&sandbox_notice());
    out.push('\n');
    if catalog.digest_mismatch {
        out.push_str("trust store: digest mismatch; treating trusted-plugins.json as empty\n");
    }
    if catalog.plugins.is_empty() {
        out.push_str("no plugins\n");
        return out;
    }
    for plugin in &catalog.plugins {
        out.push_str(&format!(
            "{} {} {} {} {} {}\n",
            plugin.name,
            if plugin.version.is_empty() {
                "-"
            } else {
                &plugin.version
            },
            plugin.source,
            if plugin.trusted {
                "trusted"
            } else {
                "untrusted"
            },
            if plugin.enabled {
                "enabled"
            } else {
                "disabled"
            },
            plugin.compat
        ));
        if !plugin.origin.is_empty() {
            out.push_str(&format!("  origin: {}\n", plugin.origin));
        }
        if !plugin.reason.is_empty() {
            out.push_str(&format!("  {}\n", plugin.reason));
        }
        if !plugin.trust_note.is_empty() {
            out.push_str(&format!("  {}\n", plugin.trust_note));
        }
    }
    out
}

fn info_text(plugin: &PluginView, catalog: &Catalog) -> String {
    let mut out = list_text(&Catalog {
        plugins: vec![plugin.clone()],
        digest_mismatch: catalog.digest_mismatch,
        scan_warning: String::new(),
    });
    out.push_str(&format!("path: {}\n", plugin.dir.display()));
    out.push_str(&format!("origin: {}\n", plugin.origin));
    out.push_str(&format!("kinds: {}\n", plugin.kinds.join(", ")));
    if !plugin.description.is_empty() {
        out.push_str(&format!("description: {}\n", plugin.description));
    }
    out.push_str(&format!(
        "permissions: {}\n",
        permissions_text(&plugin.permissions)
    ));
    for warning in &plugin.warnings {
        out.push_str(&format!("warning: {warning}\n"));
    }
    out
}

fn permissions_text(permissions: &Permissions) -> String {
    format!(
        "host_api=[{}] net=[{}] fs=[{}] env=[{}]",
        permissions.host_api.join(", "),
        permissions.net.join(", "),
        permissions.fs.join(", "),
        permissions.env.join(", ")
    )
}

#[derive(Debug, serde::Serialize)]
struct DoctorReport {
    ok: bool,
    trust_store: String,
    warning: String,
    sandbox: String,
    plugins: Vec<serde_json::Value>,
}

fn doctor_report(catalog: &Catalog, env: &PluginEnv) -> DoctorReport {
    let mut plugins = Vec::new();
    let mut broken = catalog.digest_mismatch;
    for plugin in &catalog.plugins {
        let plugin_broken = plugin.compat != "ok" || (plugin.compat == "ok" && !plugin.trusted);
        if plugin_broken {
            broken = true;
        }
        let mut value = plugin_json(plugin);
        let log = read_log(env, &plugin.name);
        if !log.is_empty() {
            value["log"] = serde_json::Value::String(log);
        }
        plugins.push(value);
    }
    DoctorReport {
        ok: !broken,
        trust_store: if catalog.digest_mismatch {
            "digest mismatch; treating trusted-plugins.json as empty".to_owned()
        } else {
            "ok".to_owned()
        },
        warning: THIRD_PARTY_WARNING.to_owned(),
        sandbox: sandbox_notice(),
        plugins,
    }
}

fn doctor_text(report: &DoctorReport) -> String {
    let mut out = String::new();
    out.push_str(&format!("trust store: {}\n", report.trust_store));
    out.push_str(&format!("{}\n", report.warning));
    out.push_str(&format!("{}\n", report.sandbox));
    if report.plugins.is_empty() {
        out.push_str("no plugins\n");
    }
    for plugin in &report.plugins {
        let name = plugin.get("name").and_then(|v| v.as_str()).unwrap_or("-");
        let compat = plugin.get("compat").and_then(|v| v.as_str()).unwrap_or("-");
        let trusted = plugin
            .get("trusted")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        out.push_str(&format!(
            "{name} {compat} {}\n",
            if trusted { "trusted" } else { "untrusted" }
        ));
        if let Some(reason) = plugin.get("reason").and_then(|v| v.as_str())
            && !reason.is_empty()
        {
            out.push_str(&format!("  {reason}\n"));
        }
        if let Some(note) = plugin.get("trust_note").and_then(|v| v.as_str())
            && !note.is_empty()
        {
            out.push_str(&format!("  {note}\n"));
        }
        if let Some(warnings) = plugin.get("warnings").and_then(|value| value.as_array()) {
            for warning in warnings {
                if let Some(text) = warning.as_str().filter(|text| !text.is_empty()) {
                    out.push_str(&format!("  warning: {text}\n"));
                }
            }
        }
        if let Some(log) = plugin.get("log").and_then(|v| v.as_str())
            && !log.is_empty()
        {
            out.push_str("  log:\n");
            for line in log.lines() {
                out.push_str(&format!("  {line}\n"));
            }
        }
    }
    out.push_str(if report.ok { "ok\n" } else { "broken\n" });
    out
}

pub fn doctor_text_for(env: &PluginEnv) -> Result<String, PluginError> {
    let catalog = discover(env)?;
    Ok(doctor_text(&doctor_report(&catalog, env)))
}

fn read_log(env: &PluginEnv, name: &str) -> String {
    let path = env.state_dir.join("plugins").join(format!("{name}.log"));
    fs::read_to_string(path).unwrap_or_default()
}

pub fn set_enabled(env: &PluginEnv, name: &str, enabled: bool) -> Result<(), PluginError> {
    let catalog = discover(env)?;
    if catalog.by_name(name).is_none() {
        return Err(PluginError::usage(format!("unknown plugin '{name}'")));
    }
    config::set_plugin_enabled(&env.user_config, name, enabled).map_err(PluginError::usage)
}

/// CLI `plugin list` text (FR-4568). Slash output matches this string.
pub fn list_stdout(env: &PluginEnv) -> Result<String, PluginError> {
    Ok(list_text(&discover(env)?))
}

/// CLI `plugin info` text (FR-4568). Slash output matches this string.
pub fn info_stdout(env: &PluginEnv, name: &str) -> Result<String, PluginError> {
    let catalog = discover(env)?;
    let plugin = catalog
        .by_name(name)
        .ok_or_else(|| PluginError::usage(format!("unknown plugin '{name}'")))?;
    Ok(info_text(plugin, &catalog))
}

pub fn trust_plugin(
    env: &PluginEnv,
    name: &str,
    prompt: &mut TrustPrompt<'_>,
) -> Result<(), PluginError> {
    if let Some(message) = env.agent.block_message() {
        return Err(PluginError::usage(message));
    }
    if path_on_windows_drive(&env.plugin_root) {
        return Err(PluginError::usage(WINDOWS_DRIVE_MESSAGE));
    }
    let catalog = discover(env)?;
    let plugin = catalog
        .by_name(name)
        .ok_or_else(|| PluginError::usage(format!("unknown plugin '{name}'")))?;
    if path_on_windows_drive(&plugin.dir) {
        return Err(PluginError::usage(WINDOWS_DRIVE_MESSAGE));
    }
    if plugin.compat != "ok" {
        return Err(PluginError::usage(format!(
            "cannot trust plugin '{name}': {}",
            if plugin.reason.is_empty() {
                plugin.compat.as_str()
            } else {
                plugin.reason.as_str()
            }
        )));
    }
    let store = trust::load(&env.state_dir).map_err(PluginError::io)?;
    let diff = store.get(name).map(|record| {
        if record.permissions == plugin.permissions {
            String::new()
        } else {
            permission_diff(&record.permissions, &plugin.permissions)
        }
    });
    let mut text = format!(
        "Trust plugin {name} ({})?\norigin: {}\npath: {}\nexecutable sha256: {}\nkinds: {}\npermissions: {}\n",
        plugin.source,
        plugin.origin,
        plugin.dir.display(),
        plugin.exec_sha256,
        plugin.kinds.join(", "),
        permissions_text(&plugin.permissions)
    );
    if let Some(diff) = diff.as_deref().filter(|diff| !diff.is_empty()) {
        text.push_str("permission diff:\n");
        text.push_str(diff);
        text.push('\n');
    }
    let blocked = spawn::blocked_env_names(&plugin.permissions.env);
    if !blocked.is_empty() {
        text.push_str(&format!(
            "These names are never passed: {}\n",
            blocked.join(", ")
        ));
    }
    text.push_str(THIRD_PARTY_WARNING);
    text.push('\n');
    text.push_str(&sandbox_notice());
    text.push_str("\nType yes to trust this plugin: ");
    if !prompt.is_tty {
        return Err(PluginError::usage(
            "plugin trust requires an interactive terminal; piped input cannot approve",
        ));
    }
    let answer =
        (prompt.read_line)(&text).map_err(|error| PluginError::failed(error.to_string()))?;
    if !trust::answers_yes(&answer) {
        return Err(PluginError::usage("trust not confirmed; type yes"));
    }
    let secrets = spawn::secret_env_names(&plugin.permissions.env);
    if !secrets.is_empty() {
        let second = format!(
            "These environment names look like secrets: {}\nType yes to allow them: ",
            secrets.join(", ")
        );
        let answer =
            (prompt.read_line)(&second).map_err(|error| PluginError::failed(error.to_string()))?;
        if !trust::answers_yes(&answer) {
            return Err(PluginError::usage(
                "secret environment names were not confirmed",
            ));
        }
    }
    let mut store = trust::load(&env.state_dir).map_err(PluginError::io)?;
    store.digest_mismatch = false;
    store.plugins.insert(
        name.to_owned(),
        TrustRecord {
            name: name.to_owned(),
            manifest_sha256: plugin.manifest_sha256.clone(),
            exec_sha256: plugin.exec_sha256.clone(),
            tree_sha256: plugin.tree_sha256.clone(),
            permissions: plugin.permissions.clone(),
            trusted_at: trust::now_secs(),
            origin: plugin.origin.clone(),
        },
    );
    trust::save(&store).map_err(PluginError::io)?;
    Ok(())
}

fn validate_cli_name(name: &str) -> Result<(), PluginError> {
    if !valid_plugin_name(name) {
        return Err(PluginError::usage(format!("invalid plugin name '{name}'")));
    }
    if is_reserved_name(name) {
        return Err(PluginError::usage(format!("name '{name}' is reserved")));
    }
    Ok(())
}

pub fn untrust_plugin(env: &PluginEnv, name: &str) -> Result<(), PluginError> {
    if let Some(message) = env.agent.blocked_because("plugin untrust") {
        return Err(PluginError::usage(message));
    }
    validate_cli_name(name)?;
    let mut store = trust::load(&env.state_dir).map_err(PluginError::io)?;
    if store.digest_mismatch {
        store.plugins.clear();
    }
    store.digest_mismatch = false;
    store.plugins.remove(name);
    trust::save(&store).map_err(PluginError::io)
}

#[derive(Debug)]
pub struct PreparedRun {
    pub snapshot: PathBuf,
    pub program: PathBuf,
    pub prefix: Vec<String>,
    pub env_vars: Vec<(String, String)>,
    pub name: String,
    pub state_dir: PathBuf,
    exec_sha256: String,
    /// Sealed-snapshot tree hash. Sealing rewrites file modes, which
    /// `tree_sha256` includes, so this is taken after the pre-seal digest
    /// matched the trust record and is compared again immediately before spawn.
    tree_sha256: String,
    owns_snapshot: bool,
}

impl Drop for PreparedRun {
    fn drop(&mut self) {
        if self.owns_snapshot {
            discard_snapshot(&self.snapshot);
        }
    }
}

/// Removes only a snapshot directory this process created under `snapshots/`.
fn discard_snapshot(path: &Path) {
    let owned = path
        .parent()
        .and_then(|parent| parent.file_name())
        .is_some_and(|name| name == "snapshots")
        && path
            .file_name()
            .is_some_and(|name| name != "snapshots" && !name.is_empty())
        && path.is_dir();
    if !owned {
        return;
    }
    let _ = trust::unseal_snapshot(path);
    let _ = fs::remove_dir_all(path);
}

pub fn prepare_command(env: &PluginEnv, name: &str) -> Result<PreparedRun, PluginError> {
    if path_on_windows_drive(&env.plugin_root) {
        return Err(PluginError::usage(WINDOWS_DRIVE_MESSAGE));
    }
    let catalog = discover(env)?;
    let plugin = catalog
        .by_name(name)
        .ok_or_else(|| PluginError::usage(format!("unknown plugin '{name}'")))?;
    ensure_runnable(plugin)?;
    let snapshot = env
        .state_dir
        .join("plugins")
        .join("snapshots")
        .join(uuid::Uuid::new_v4().to_string());
    let built = (|| {
        trust::copy_tree(&plugin.dir, &snapshot).map_err(PluginError::failed)?;
        let copied = trust::tree_sha256(&snapshot).map_err(PluginError::failed)?;
        if copied != plugin.tree_sha256 {
            return Err(PluginError::usage(format!(
                "plugin '{name}' snapshot does not match the trusted tree; run `dmuxai plugin trust {name}`"
            )));
        }
        let program_arg =
            exec_arg_for_snapshot(&plugin.dir, &plugin.command[0]).map_err(PluginError::usage)?;
        let program = resolve_exec(&snapshot, &program_arg).map_err(PluginError::usage)?;
        let exec_sha = trust::sha256_file(&program).map_err(PluginError::failed)?;
        if exec_sha != plugin.exec_sha256 {
            return Err(PluginError::usage(format!(
                "plugin '{name}' executable changed; run `dmuxai plugin trust {name}`"
            )));
        }
        trust::seal_snapshot(&snapshot).map_err(PluginError::failed)?;
        let tree_sha256 = trust::tree_sha256(&snapshot).map_err(PluginError::failed)?;
        let ids = spawn::PluginIds {
            protocol: "1".to_owned(),
            name: plugin.name.clone(),
            dir: snapshot.display().to_string(),
            workspace: env.workspace.display().to_string(),
            bin: env.dmuxai_bin.display().to_string(),
        };
        let env_vars = spawn::plugin_child_env(&spawn::parent_env(), &plugin.permissions.env, &ids);
        let prefix = plugin.command.iter().skip(1).cloned().collect();
        Ok(PreparedRun {
            snapshot: snapshot.clone(),
            program,
            prefix,
            env_vars,
            name: plugin.name.clone(),
            state_dir: env.state_dir.clone(),
            exec_sha256: exec_sha,
            tree_sha256,
            owns_snapshot: true,
        })
    })();
    if built.is_err() {
        discard_snapshot(&snapshot);
    }
    built
}

/// An absolute `exec.command[0]` inside the live plugin tree is rewritten so
/// the snapshot copy runs, not the live file.
fn exec_arg_for_snapshot(live_root: &Path, program: &str) -> Result<String, String> {
    let path = Path::new(program);
    if !path.is_absolute() {
        return Ok(program.to_owned());
    }
    let live = live_root
        .canonicalize()
        .map_err(|error| format!("failed to resolve {}: {error}", live_root.display()))?;
    let canon = path
        .canonicalize()
        .map_err(|_| format!("missing executable {}", path.display()))?;
    if let Ok(rel) = canon.strip_prefix(&live) {
        if rel.as_os_str().is_empty() {
            return Err("executable is outside the plugin directory".to_owned());
        }
        return Ok(rel.to_string_lossy().replace('\\', "/"));
    }
    Ok(program.to_owned())
}

fn ensure_exec_matches(prepared: &PreparedRun) -> Result<(), PluginError> {
    let exec_sha = trust::sha256_file(&prepared.program).map_err(PluginError::failed)?;
    if exec_sha != prepared.exec_sha256 {
        return Err(PluginError::usage(format!(
            "plugin '{}' executable changed; run `dmuxai plugin trust {}`",
            prepared.name, prepared.name
        )));
    }
    let tree_sha = trust::tree_sha256(&prepared.snapshot).map_err(PluginError::failed)?;
    if tree_sha != prepared.tree_sha256 {
        return Err(PluginError::usage(format!(
            "plugin '{}' snapshot does not match the trusted tree; run `dmuxai plugin trust {}`",
            prepared.name, prepared.name
        )));
    }
    Ok(())
}

fn ensure_runnable(plugin: &PluginView) -> Result<(), PluginError> {
    if plugin.compat != "ok" {
        return Err(PluginError::usage(format!(
            "plugin '{}' is not runnable ({})",
            plugin.name,
            if plugin.reason.is_empty() {
                plugin.compat.as_str()
            } else {
                plugin.reason.as_str()
            }
        )));
    }
    if !plugin.enabled {
        return Err(PluginError::usage(format!(
            "plugin '{}' is disabled",
            plugin.name
        )));
    }
    if !plugin.trusted {
        let note = if plugin.trust_note.is_empty() {
            String::new()
        } else {
            format!(" ({})", plugin.trust_note)
        };
        return Err(PluginError::usage(format!(
            "plugin '{}' is not trusted{note}; run `dmuxai plugin trust {}`",
            plugin.name, plugin.name
        )));
    }
    if plugin.command.is_empty() {
        return Err(PluginError::usage(format!(
            "plugin '{}' has no command",
            plugin.name
        )));
    }
    Ok(())
}

pub fn exec_captured(
    prepared: &PreparedRun,
    args: &[String],
    limits: &CaptureLimits,
) -> Result<Captured, PluginError> {
    ensure_exec_matches(prepared)?;
    let mut argv = prepared.prefix.clone();
    argv.extend(args.iter().cloned());
    let captured = capture(
        &prepared.program,
        &argv,
        &prepared.snapshot,
        &prepared.env_vars,
        limits,
    )
    .map_err(PluginError::failed)?;
    if captured.timed_out || captured.exit_code.unwrap_or(0) != 0 {
        let mut note = format!(
            "exit {:?} timed_out={}\n{}",
            captured.exit_code, captured.timed_out, captured.stderr
        );
        spawn::truncate_on_char_boundary(&mut note, STDERR_TAIL);
        append_log(&prepared.state_dir, &prepared.name, &note);
    }
    Ok(captured)
}

const STDERR_TAIL: usize = spawn::STDERR_TAIL;

pub async fn dispatch(env: &PluginEnv, word: &str, args: &[String]) -> Result<i32, PluginError> {
    let catalog = match discover(env) {
        Ok(catalog) => catalog,
        Err(_) => return Err(PluginError::not_found()),
    };
    if let Some(plugin) = catalog.claimed(word) {
        let prepared = prepare_command(env, &plugin.name)?;
        ensure_exec_matches(&prepared)?;
        let mut argv = prepared.prefix.clone();
        argv.extend(args.iter().cloned());
        let code = spawn::run_inherit(
            &prepared.program,
            &argv,
            &prepared.snapshot,
            &prepared.env_vars,
        )
        .await
        .map_err(PluginError::failed)?;
        if code.unwrap_or(1) != 0 {
            append_log(&env.state_dir, &plugin.name, &format!("exit {code:?}"));
        }
        return Ok(code.unwrap_or(1));
    }
    if let Some(plugin) = catalog.declared(word) {
        return Err(PluginError::usage(format!(
            "plugin '{}' is not runnable ({})",
            plugin.name,
            if plugin.reason.is_empty() {
                plugin.compat.as_str()
            } else {
                plugin.reason.as_str()
            }
        )));
    }
    Err(PluginError::not_found())
}

pub async fn dispatch_from_process(word: &str, args: &[String]) -> Option<i32> {
    let env = PluginEnv::from_process().ok()?;
    match dispatch(&env, word, args).await {
        Ok(code) => Some(code),
        Err(error) if error.not_found => None,
        Err(error) => {
            eprintln!("error: {}", error.message);
            Some(error.code)
        }
    }
}

/// Hook and service kinds are never spawned. Untrusted plugins fail the trust
/// check first and do not run (FR-4510).
pub fn launch_kind(env: &PluginEnv, name: &str, kind: &str) -> Result<(), PluginError> {
    let catalog = discover(env)?;
    let plugin = catalog
        .by_name(name)
        .ok_or_else(|| PluginError::usage(format!("unknown plugin '{name}'")))?;
    if !plugin.trusted {
        return Err(PluginError::usage(format!(
            "plugin '{name}' is not trusted; run `dmuxai plugin trust {name}`"
        )));
    }
    if kind == "hook" || kind == "service" {
        return Err(PluginError::failed(format!(
            "{kind} plugins are not yet runnable"
        )));
    }
    Err(PluginError::failed(format!(
        "kind '{kind}' is not runnable"
    )))
}

const PLUGIN_LOG_CAP: u64 = 256 * 1024;

fn append_log(state: &Path, name: &str, text: &str) {
    let dir = state.join("plugins");
    if trust::ensure_private_dir(&dir).is_err() {
        return;
    }
    let path = dir.join(format!("{name}.log"));
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let Ok(mut file) = options.open(&path) else {
        return;
    };
    let _ = writeln!(file, "{}", spawn::mask_text(text));
    drop(file);
    trim_log(&path, PLUGIN_LOG_CAP);
}

fn trim_log(path: &Path, cap: u64) {
    let Ok(meta) = fs::metadata(path) else {
        return;
    };
    if meta.len() <= cap {
        return;
    }
    let Ok(mut input) = fs::File::open(path) else {
        return;
    };
    if input
        .seek(std::io::SeekFrom::Start(meta.len() - cap))
        .is_err()
    {
        return;
    }
    let mut buf = Vec::new();
    if input.read_to_end(&mut buf).is_err() {
        return;
    }
    drop(input);
    let mut skip = 0usize;
    while skip < buf.len() && skip < 3 && buf[skip] & 0b1100_0000 == 0b1000_0000 {
        skip += 1;
    }
    let mut options = OpenOptions::new();
    options.write(true).truncate(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    if let Ok(mut out) = options.open(path) {
        let _ = out.write_all(&buf[skip..]);
    }
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;

    fn temp_env(root: &Path) -> PluginEnv {
        PluginEnv {
            plugin_root: root.join("plugins"),
            state_dir: root.join("state"),
            user_config: root.join("config").join("dmuxai").join("dmuxai.toml"),
            workspace: root.join("ws"),
            dmuxai_bin: PathBuf::from("/usr/bin/dmuxai"),
            agent: AgentContext::default(),
        }
    }

    fn write_plugin(dir: &Path, name: &str, extra: &str) {
        fs::create_dir_all(dir).unwrap();
        let script = dir.join("bin");
        fs::write(&script, "#!/bin/sh\nprintf 'ok\\n'\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&script).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&script, perms).unwrap();
        }
        fs::write(
            dir.join("plugin.toml"),
            format!(
                "\
protocol = 1
name = \"{name}\"
version = \"0.1.0\"
description = \"unit\"
dmuxai = \">=0.0.1, <99.0.0\"
[exec]
command = [\"./bin\"]
[[provides]]
kind = \"command\"
name = \"{name}\"
{extra}
"
            ),
        )
        .unwrap();
    }

    fn yes_prompt(lines: &[&'static str]) -> impl FnMut(&str) -> std::io::Result<String> {
        let mut answers = lines.iter().copied();
        move |_prompt: &str| Ok(answers.next().unwrap_or("no").to_owned())
    }

    // TC-4501
    #[test]
    fn tc_4501_manifest_parse() {
        let ok = super::manifest::parse_manifest(
            r#"
protocol = 1
name = "hello"
version = "1.2.3"
description = "hi"
dmuxai = ">=0.0.1, <99.0.0"
[exec]
command = ["./bin"]
[[provides]]
kind = "command"
name = "hello"
"#,
        );
        assert!(ok.errors.is_empty(), "{:?}", ok.errors);
        assert!(ok.incompatible.is_empty(), "{:?}", ok.incompatible);
        let manifest = ok.manifest.expect("manifest");
        assert_eq!(manifest.name, "hello");
        assert_eq!(manifest.protocol, 1);

        let bad = super::manifest::parse_manifest("protocol = \"no\"\n");
        assert!(!bad.errors.is_empty());

        let shell = super::manifest::parse_manifest(
            r#"
protocol = 1
name = "hello"
version = "1.2.3"
dmuxai = ">=0.0.1"
[exec]
command = "echo hi"
[[provides]]
kind = "command"
name = "hello"
"#,
        );
        assert!(shell.errors.iter().any(|error| error.contains("argv")));
    }

    // TC-4506
    #[test]
    fn tc_4506_tree_hash_and_snapshot() {
        let root = std::env::temp_dir().join(format!("dmuxai-plugin-hash-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let env = temp_env(&root);
        fs::create_dir_all(&env.plugin_root).unwrap();
        let dir = env.plugin_root.join("hello");
        write_plugin(&dir, "hello", "");
        fs::write(
            dir.join("bin"),
            "#!/bin/sh\nprintf '%s\\n' \"$DMUXAI_PLUGIN_DIR\"\ncat \"$DMUXAI_PLUGIN_DIR/payload.txt\"\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(dir.join("bin")).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(dir.join("bin"), perms).unwrap();
        }
        fs::write(dir.join("payload.txt"), "original\n").unwrap();
        let mut read = yes_prompt(&["yes\n"]);
        let mut prompt = TrustPrompt {
            is_tty: true,
            read_line: &mut read,
        };
        trust_plugin(&env, "hello", &mut prompt).unwrap();
        let mut prepared = prepare_command(&env, "hello").unwrap();
        let snap_name = prepared
            .snapshot
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        assert!(
            uuid::Uuid::parse_str(&snap_name).is_ok(),
            "snapshot name is a uuid: {snap_name}"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&prepared.snapshot)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o500, "snapshot dir is read-only");
            let parent_mode = fs::metadata(prepared.snapshot.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(parent_mode, 0o700, "snapshots parent stays private");
            let bin_mode = fs::metadata(&prepared.program)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(bin_mode, 0o500, "executable keeps the exec bit");
            let payload_mode = fs::metadata(prepared.snapshot.join("payload.txt"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(payload_mode, 0o400, "data file is read-only");
            assert!(
                fs::write(prepared.snapshot.join("payload.txt"), "nope\n").is_err(),
                "sealed snapshot must reject writes"
            );
        }
        fs::write(dir.join("payload.txt"), "changed\n").unwrap();
        let again = discover(&env).unwrap();
        let plugin = again.by_name("hello").unwrap();
        assert!(!plugin.trusted, "live tree change must drop trust");
        assert!(
            plugin.trust_note.contains("changed"),
            "{}",
            plugin.trust_note
        );
        let limits = CaptureLimits {
            timeout: Some(Duration::from_secs(2)),
            ..CaptureLimits::default()
        };
        let captured = exec_captured(&prepared, &[], &limits).unwrap();
        assert!(
            captured.stdout.contains("original"),
            "snapshot still runs: {} {}",
            captured.stdout,
            captured.stderr
        );
        assert!(!captured.stdout.contains("changed"), "{}", captured.stdout);
        assert!(
            captured.stdout.contains("snapshots"),
            "ran from snapshot: {}",
            captured.stdout
        );
        assert!(prepared.snapshot.exists());
        let again_run = prepare_command(&env, "hello");
        assert!(
            again_run.is_err(),
            "live tree no longer matches the trust record"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let payload = prepared.snapshot.join("payload.txt");
            let mut payload_perms = fs::metadata(&payload).unwrap().permissions();
            payload_perms.set_mode(payload_perms.mode() | 0o200);
            fs::set_permissions(&payload, payload_perms).unwrap();
            fs::write(&payload, "tampered\n").unwrap();
            let err = exec_captured(&prepared, &[], &limits).unwrap_err();
            assert!(
                err.message
                    .contains("snapshot does not match the trusted tree"),
                "{}",
                err.message
            );
            fs::write(&payload, "original\n").unwrap();
            let mut restored = fs::metadata(&payload).unwrap().permissions();
            restored.set_mode(0o400);
            fs::set_permissions(&payload, restored).unwrap();

            let mut perms = fs::metadata(&prepared.program).unwrap().permissions();
            perms.set_mode(0o700);
            fs::set_permissions(&prepared.program, perms.clone()).unwrap();
            fs::write(&prepared.program, "#!/bin/sh\nprintf 'tampered\\n'\n").unwrap();
            perms.set_mode(0o500);
            fs::set_permissions(&prepared.program, perms).unwrap();
            let err = exec_captured(&prepared, &[], &limits).unwrap_err();
            assert!(
                err.message.contains("executable changed"),
                "{}",
                err.message
            );
        }
        let kept = root
            .join("state")
            .join("plugins")
            .join("snapshots")
            .join("keep-me");
        fs::create_dir_all(&kept).unwrap();
        let snapshot_path = prepared.snapshot.clone();
        prepared.owns_snapshot = false;
        drop(prepared);
        assert!(
            snapshot_path.exists(),
            "drop removes a snapshot only when this run created it"
        );
        let _ = super::trust::unseal_snapshot(&snapshot_path);
        let _ = fs::remove_dir_all(&snapshot_path);
        assert!(kept.exists(), "drop must not remove a sibling directory");

        let abs = env.plugin_root.join("absplug");
        write_plugin(&abs, "absplug", "");
        let bin = abs.join("bin").canonicalize().unwrap();
        let toml = fs::read_to_string(abs.join("plugin.toml")).unwrap();
        fs::write(
            abs.join("plugin.toml"),
            toml.replace("./bin", &bin.display().to_string()),
        )
        .unwrap();
        let mut read = yes_prompt(&["yes\n"]);
        let mut prompt = TrustPrompt {
            is_tty: true,
            read_line: &mut read,
        };
        trust_plugin(&env, "absplug", &mut prompt).unwrap();
        let absolute = prepare_command(&env, "absplug").unwrap();
        assert!(
            absolute.program.starts_with(&absolute.snapshot),
            "absolute exec rewritten into the snapshot: {}",
            absolute.program.display()
        );
        assert_ne!(absolute.program, bin);
        let ran = exec_captured(&absolute, &[], &limits).unwrap();
        assert!(ran.stdout.contains("ok"), "{}", ran.stdout);
        let abs_path = absolute.snapshot.clone();
        drop(absolute);
        assert!(!abs_path.exists(), "drop removes the snapshot it created");
        let _ = fs::remove_dir_all(&kept);
        let _ = fs::remove_dir_all(&root);
    }

    // TC-4509
    #[test]
    fn tc_4509_platform_rules() {
        assert_eq!(plugin_dir_override_honored(), cfg!(debug_assertions));
        let home = Path::new("/home/user");
        let config = Path::new("/xdg");
        let overridden =
            resolve_plugin_root_with(true, Some("/tmp/plugins"), Some(config), Some(home)).unwrap();
        assert_eq!(overridden, PathBuf::from("/tmp/plugins"));
        let ignored =
            resolve_plugin_root_with(false, Some("/tmp/plugins"), Some(config), Some(home))
                .unwrap();
        assert_eq!(ignored, PathBuf::from("/xdg/dmuxai/plugins"));
        let fallback =
            resolve_plugin_root_with(false, Some("/tmp/plugins"), None, Some(home)).unwrap();
        assert_eq!(fallback, PathBuf::from("/home/user/.config/dmuxai/plugins"));
        assert!(path_is_windows_drive(Path::new("/mnt/c/plugins/hello")));
        assert!(path_is_windows_drive(Path::new("/mnt/c")));
        assert!(!path_is_windows_drive(Path::new("/mnt/cd/plugins")));
        assert!(!path_is_windows_drive(Path::new("/home/user/plugins")));
        let blocked = PluginEnv {
            plugin_root: PathBuf::from("/mnt/c/plugins"),
            state_dir: PathBuf::from("/tmp/unused-state"),
            user_config: PathBuf::from("/tmp/unused.toml"),
            workspace: PathBuf::from("/tmp/unused-ws"),
            dmuxai_bin: PathBuf::from("dmuxai"),
            agent: AgentContext::default(),
        };
        let mut read = yes_prompt(&["yes\n"]);
        let mut prompt = TrustPrompt {
            is_tty: true,
            read_line: &mut read,
        };
        let error = trust_plugin(&blocked, "hello", &mut prompt).unwrap_err();
        assert!(
            error.message.contains("Windows drives"),
            "{}",
            error.message
        );
    }

    // TC-4512
    #[test]
    fn tc_4512_hash_change_untrusts() {
        let root =
            std::env::temp_dir().join(format!("dmuxai-plugin-untrust-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let env = temp_env(&root);
        fs::create_dir_all(&env.plugin_root).unwrap();
        let dir = env.plugin_root.join("hello");
        write_plugin(&dir, "hello", "\n[permissions]\nenv = [\"LANG\"]\n");
        let mut read = yes_prompt(&["yes\n"]);
        let mut prompt = TrustPrompt {
            is_tty: true,
            read_line: &mut read,
        };
        trust_plugin(&env, "hello", &mut prompt).unwrap();
        assert!(discover(&env).unwrap().by_name("hello").unwrap().trusted);
        let toml = fs::read_to_string(dir.join("plugin.toml"))
            .unwrap()
            .replace("LANG", "CUSTOM_FLAG");
        fs::write(dir.join("plugin.toml"), toml).unwrap();
        let plugin = discover(&env).unwrap().by_name("hello").unwrap().clone();
        assert!(!plugin.trusted);
        assert!(
            plugin.trust_note.contains("env")
                || plugin.trust_note.contains("manifest")
                || plugin.trust_note.contains("permissions")
                || plugin.trust_note.contains("+CUSTOM_FLAG")
                || plugin.trust_note.contains("changed"),
            "{}",
            plugin.trust_note
        );
        let err = prepare_command(&env, "hello").unwrap_err();
        assert!(
            err.message.contains("dmuxai plugin trust hello"),
            "{}",
            err.message
        );
        assert_eq!(err.code, 2);
        let _ = fs::remove_dir_all(&root);
    }

    // TC-4513
    #[test]
    fn tc_4513_env_allowlist() {
        let parent = vec![
            ("PATH".to_owned(), "/bin".to_owned()),
            ("HOME".to_owned(), "/home/u".to_owned()),
            ("DMUXAI_WEB_TOKEN".to_owned(), "secret-token".to_owned()),
            ("CURSOR_API_KEY".to_owned(), "cursor-secret".to_owned()),
            (
                "CURSOR_AUTH_TOKEN".to_owned(),
                "cursor-auth-secret".to_owned(),
            ),
            ("GITHUB_TOKEN".to_owned(), "gh-secret".to_owned()),
            ("OPENAI_API_KEY".to_owned(), "openai-secret".to_owned()),
            (
                "OPENROUTER_API_KEY".to_owned(),
                "openrouter-secret".to_owned(),
            ),
            ("CUSTOM_FLAG".to_owned(), "1".to_owned()),
            ("MY_SECRET".to_owned(), "hidden".to_owned()),
            ("API_KEY".to_owned(), "bare-api-key".to_owned()),
            ("API_TOKEN".to_owned(), "bare-api-token".to_owned()),
            ("DMUXAI_PLUGIN_NAME".to_owned(), "evil-name".to_owned()),
            ("DMUXAI_PLUGIN_DIR".to_owned(), "/evil".to_owned()),
            (
                "ACTIONS_RUNTIME_TOKEN".to_owned(),
                "actions-runtime-secret".to_owned(),
            ),
            (
                "ACTIONS_ID_TOKEN_REQUEST_TOKEN".to_owned(),
                "actions-id-secret".to_owned(),
            ),
        ];
        let ids = super::spawn::PluginIds {
            protocol: "1".to_owned(),
            name: "hello".to_owned(),
            dir: "/snap".to_owned(),
            workspace: "/ws".to_owned(),
            bin: "/bin/dmuxai".to_owned(),
        };
        let child = plugin_child_env(
            &parent,
            &[
                "CUSTOM_FLAG".to_owned(),
                "MY_SECRET".to_owned(),
                "OPENAI_API_KEY".to_owned(),
                "CURSOR_AUTH_TOKEN".to_owned(),
                "OPENROUTER_API_KEY".to_owned(),
                "DMUXAI_PLUGIN_NAME".to_owned(),
                "DMUXAI_PLUGIN_DIR".to_owned(),
                "ACTIONS_RUNTIME_TOKEN".to_owned(),
                "API_KEY".to_owned(),
                "API_TOKEN".to_owned(),
            ],
            &ids,
        );
        let value = |key: &str| {
            child
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, item)| item.as_str())
        };
        let keys: Vec<_> = child.iter().map(|(key, _)| key.as_str()).collect();
        assert!(keys.contains(&"PATH"));
        assert_eq!(value("DMUXAI_PLUGIN_NAME"), Some("hello"));
        assert_eq!(value("DMUXAI_PLUGIN_DIR"), Some("/snap"));
        assert_eq!(value("DMUXAI_WORKSPACE"), Some("/ws"));
        assert_eq!(value("DMUXAI_BIN"), Some("/bin/dmuxai"));
        assert_eq!(value("DMUXAI_PLUGIN_PROTOCOL"), Some("1"));
        assert!(keys.contains(&"CUSTOM_FLAG"));
        assert!(keys.contains(&"MY_SECRET"));
        assert!(!keys.contains(&"DMUXAI_WEB_TOKEN"));
        assert!(!keys.contains(&"CURSOR_API_KEY"));
        assert!(!keys.contains(&"CURSOR_AUTH_TOKEN"));
        assert!(!keys.contains(&"GITHUB_TOKEN"));
        assert!(!keys.contains(&"OPENAI_API_KEY"));
        assert!(!keys.contains(&"OPENROUTER_API_KEY"));
        assert!(!keys.contains(&"ACTIONS_RUNTIME_TOKEN"));
        assert!(!keys.contains(&"ACTIONS_ID_TOKEN_REQUEST_TOKEN"));
        assert!(!keys.contains(&"API_KEY"));
        assert!(!keys.contains(&"API_TOKEN"));
        assert!(!child.iter().any(|(_, item)| item.contains("bare-api-")));
        assert!(!child.iter().any(|(_, item)| item.contains("actions-")));
        assert!(!child.iter().any(|(_, item)| item.contains("evil")));
        assert!(is_secret_env_name("MY_SECRET"));
        assert!(!is_never_passed_env("MY_SECRET"));
        assert!(is_never_passed_env("OPENAI_API_KEY"));
        assert!(is_never_passed_env("CURSOR_AUTH_TOKEN"));
        assert!(is_never_passed_env("OPENROUTER_API_KEY"));
        assert!(is_never_passed_env("ANTHROPIC_AUTH_TOKEN"));
        assert!(is_never_passed_env("OPENCODE_AUTH_TOKEN"));
        assert!(!is_never_passed_env("OPENCODE_CONFIG"));
        assert!(is_never_passed_env("CI_JOB_TOKEN"));
        assert!(is_never_passed_env("DMUXAI_PLUGIN_NAME"));
        assert!(is_never_passed_env("DMUXAI_WEB_TOKEN"));
        assert!(is_never_passed_env("ACTIONS_RUNTIME_TOKEN"));
        assert!(is_never_passed_env("ACTIONS_ID_TOKEN_REQUEST_TOKEN"));
        assert!(is_never_passed_env("API_KEY"));
        assert!(is_never_passed_env("API_TOKEN"));
        assert!(is_never_passed_env("api_key"));
        assert!(is_never_passed_env("api_token"));
        assert!(!is_never_passed_env("API_KEYS"));

        let root =
            std::env::temp_dir().join(format!("dmuxai-plugin-secret-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let env = temp_env(&root);
        fs::create_dir_all(&env.plugin_root).unwrap();
        write_plugin(
            &env.plugin_root.join("hello"),
            "hello",
            "\n[permissions]\nenv = [\"MY_SECRET\"]\n",
        );
        let mut read = yes_prompt(&["yes\n", "no\n"]);
        let mut prompt = TrustPrompt {
            is_tty: true,
            read_line: &mut read,
        };
        let denied = trust_plugin(&env, "hello", &mut prompt).unwrap_err();
        assert!(denied.message.contains("secret"), "{}", denied.message);
        assert!(!discover(&env).unwrap().by_name("hello").unwrap().trusted);
        let mut read = yes_prompt(&["yes\n", "yes\n"]);
        let mut prompt = TrustPrompt {
            is_tty: true,
            read_line: &mut read,
        };
        trust_plugin(&env, "hello", &mut prompt).unwrap();
        assert!(discover(&env).unwrap().by_name("hello").unwrap().trusted);
        let _ = fs::remove_dir_all(&root);
    }

    // TC-4514
    #[test]
    fn tc_4514_mask_and_caps() {
        let masked =
            super::spawn::mask_text("sk-abcdefghijklmnopqrstuvwxyz API_KEY=supersecretvalue");
        assert!(!masked.contains("supersecretvalue"), "{masked}");
        assert!(
            !masked.contains("sk-abcdefghijklmnopqrstuvwxyz"),
            "{masked}"
        );
        assert!(masked.contains("[REDACTED]") || masked.contains("REDACTED"));
        let pad = "a".repeat(super::spawn::HOOK_PAYLOAD_CAP - 1);
        let multibyte = format!("{pad}한tail");
        let cut = super::spawn::mask_outbound(&multibyte);
        assert!(cut.ends_with(TRUNCATED), "{cut}");
        let body = cut.strip_suffix(TRUNCATED).unwrap();
        assert_eq!(body, pad);
        assert!(body.is_char_boundary(body.len()));
        let mut note = format!("{pad}한");
        super::spawn::truncate_on_char_boundary(&mut note, super::spawn::HOOK_PAYLOAD_CAP);
        assert_eq!(note, pad);
        assert!(std::str::from_utf8(note.as_bytes()).is_ok());

        let root = std::env::temp_dir().join(format!("dmuxai-plugin-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let env = temp_env(&root);
        super::append_log(&env.state_dir, "hello", &"한".repeat(90_000));
        let log = fs::read(env.state_dir.join("plugins").join("hello.log")).unwrap();
        assert!(log.len() <= 256 * 1024, "{}", log.len());
        let text = std::str::from_utf8(&log).unwrap();
        assert!(text.ends_with('\n'), "{text:?}");
        assert!(text.contains('한'));
        let exact = root.join("exact.txt");
        fs::write(&exact, "hello").unwrap();
        assert_eq!(super::read_limited(&exact, 5).unwrap(), b"hello");
        let err = super::read_limited(&exact, 4).unwrap_err();
        assert!(err.contains("larger than 4"), "{err}");
        let state = env.state_dir.clone();
        fs::write(state.join("trusted-plugins.json.sha256"), "abc\n").unwrap();
        let store = super::trust::load(&state).unwrap();
        assert!(store.digest_mismatch);
        assert!(store.plugins.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    // TC-4526
    #[test]
    fn tc_4526_output_limits() {
        assert_eq!(KILL_GRACE, Duration::from_secs(5));
        assert_eq!(STDOUT_CAP, 1024 * 1024);
        assert_eq!(LINE_CAP, 64 * 1024);
        let root = std::env::temp_dir().join(format!("dmuxai-plugin-cap-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let script = root.join("flood.sh");
        fs::write(
            &script,
            r#"#!/bin/sh
mode="$1"
case "$mode" in
flood)
  yes A | head -c 1200000
  ;;
long)
  dd if=/dev/zero bs=1024 count=80 2>/dev/null | tr '\0' 'B'
  ;;
ignore)
  marker="$2"
  trap 'printf "term\n" >> "$marker"' TERM
  printf 'started\n' >> "$marker"
  while true; do sleep 1; done
  ;;
wide)
  cat "$2"
  ;;
orphan)
  marker="$2"
  sh -c 'printf "%s\n" "$$" > "$1"; trap "" TERM; while true; do sleep 1; done' _ "$marker" &
  i=0
  while [ ! -s "$marker" ]; do
    i=$((i + 1))
    if [ "$i" -gt 50 ]; then
      echo "no grandchild" >&2
      exit 1
    fi
    sleep 0.05
  done
  exit 0
  ;;
esac
"#,
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&script).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&script, perms).unwrap();
        }
        let limits = CaptureLimits {
            stdout_cap: STDOUT_CAP,
            line_cap: LINE_CAP,
            stderr_tail: 4096,
            timeout: Some(Duration::from_millis(1500)),
            kill_grace: Duration::from_millis(200),
        };
        let captured = capture(&script, &["flood".to_owned()], &root, &[], &limits).unwrap();
        assert!(
            captured.stdout_truncated,
            "stdout {} stderr {}",
            captured.stdout.len(),
            captured.stderr
        );
        assert!(captured.stdout.contains(TRUNCATED));
        assert!(captured.stdout.len() <= STDOUT_CAP + TRUNCATED.len() + 2);
        let long = capture(&script, &["long".to_owned()], &root, &[], &limits).unwrap();
        assert!(long.line_truncated, "{}", long.stdout.len());
        assert!(long.stdout.contains(TRUNCATED));
        let wide_path = root.join("wide.txt");
        let mut wide_bytes = "가".repeat((LINE_CAP / 3) + 8).into_bytes();
        wide_bytes.extend_from_slice(b"\nafter\n");
        fs::write(&wide_path, wide_bytes).unwrap();
        let wide = capture(
            &script,
            &["wide".to_owned(), wide_path.display().to_string()],
            &root,
            &[],
            &limits,
        )
        .unwrap();
        assert!(wide.line_truncated, "{}", wide.stdout.len());
        assert!(wide.stdout.contains(TRUNCATED), "{}", wide.stdout);
        assert!(wide.stdout.contains("after"), "{}", wide.stdout);
        assert!(
            !wide.stdout.contains('\u{FFFD}'),
            "line cap split a multibyte character: {}",
            wide.stdout
        );
        let kept: String = wide.stdout.chars().take_while(|ch| *ch == '가').collect();
        assert_eq!(
            kept.len(),
            LINE_CAP - (LINE_CAP % "가".len()),
            "{}",
            kept.len()
        );
        let marker = root.join("marker");
        let hung = capture(
            &script,
            &["ignore".to_owned(), marker.display().to_string()],
            &root,
            &[],
            &limits,
        )
        .unwrap();
        assert!(hung.timed_out);
        let text = fs::read_to_string(&marker).unwrap_or_default();
        assert!(text.contains("term"), "{text}");
        let grand = root.join("grandpid");
        let orphan_limits = CaptureLimits {
            timeout: Some(Duration::from_secs(3)),
            kill_grace: Duration::from_millis(300),
            ..limits
        };
        let orphan = capture(
            &script,
            &["orphan".to_owned(), grand.display().to_string()],
            &root,
            &[],
            &orphan_limits,
        )
        .unwrap();
        assert!(!orphan.timed_out, "{orphan:?}");
        assert_eq!(orphan.exit_code, Some(0), "{orphan:?}");
        let pid: i32 = fs::read_to_string(&grand).unwrap().trim().parse().unwrap();
        let mut gone = false;
        for _ in 0..50 {
            if unsafe { libc::kill(pid, 0) } != 0 {
                gone = true;
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        if !gone {
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
        assert!(gone, "grandchild {pid} outlived the captured parent");
        let _ = fs::remove_dir_all(&root);
    }

    // FR-4526: a child that ignores stdin while filling stdout must not deadlock
    // the capture, and a sleeper that never reads stdin is cut by the timeout.
    #[test]
    fn tc_4526_stdin_write_does_not_deadlock() {
        let root = std::env::temp_dir().join(format!("dmuxai-plugin-stdin-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let script = root.join("stdin.sh");
        fs::write(
            &script,
            r#"#!/bin/sh
mode="$1"
case "$mode" in
flood)
  dd if=/dev/zero bs=1024 count=256 status=none | tr '\0' 'Q'
  ;;
sleep)
  printf '%s\n' "$$" > "$2"
  exec sleep 30
  ;;
esac
"#,
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&script).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&script, perms).unwrap();
        }
        let payload = vec![b'Z'; 256 * 1024];
        assert!(payload.len() > 128 * 1024);
        let limits = CaptureLimits {
            stdout_cap: STDOUT_CAP,
            line_cap: LINE_CAP,
            stderr_tail: 4096,
            timeout: Some(Duration::from_secs(3)),
            kill_grace: Duration::from_millis(200),
        };
        let started = Instant::now();
        let flood = super::spawn::capture_with_stdin(
            &script,
            &["flood".to_owned()],
            &root,
            &[],
            &limits,
            Some(&payload),
        )
        .unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "stdin flood hung: {:?}",
            started.elapsed()
        );
        assert!(!flood.timed_out, "{flood:?}");
        assert_eq!(flood.exit_code, Some(0), "{flood:?}");
        assert!(
            flood.line_truncated || flood.stdout_truncated,
            "output was not capped: {}",
            flood.stdout.len()
        );
        assert!(flood.stdout.contains('Q'), "{}", flood.stdout.len());
        assert!(flood.stdout.contains(TRUNCATED), "{}", flood.stdout.len());
        assert!(
            flood.stdout.len() <= STDOUT_CAP + TRUNCATED.len() + 2,
            "{}",
            flood.stdout.len()
        );

        let marker = root.join("sleep-pid");
        let sleep_limits = CaptureLimits {
            timeout: Some(Duration::from_millis(1500)),
            ..limits
        };
        let slept = super::spawn::capture_with_stdin(
            &script,
            &["sleep".to_owned(), marker.display().to_string()],
            &root,
            &[],
            &sleep_limits,
            Some(&payload),
        )
        .unwrap();
        assert!(slept.timed_out, "{slept:?}");
        let pid: i32 = fs::read_to_string(&marker)
            .unwrap_or_default()
            .trim()
            .parse()
            .expect("sleeper pid");
        let mut gone = false;
        for _ in 0..50 {
            if unsafe { libc::kill(pid, 0) } != 0 {
                gone = true;
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        if !gone {
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
        assert!(gone, "sleeper {pid} outlived the timeout");
        let _ = fs::remove_dir_all(&root);
    }

    fn sigkill_pid(pid: i32) {
        if pid <= 1 {
            return;
        }
        unsafe {
            let pgid = libc::getpgid(pid);
            if pgid > 1 {
                libc::kill(-pgid, libc::SIGKILL);
            }
            libc::kill(pid, libc::SIGKILL);
        }
    }

    fn sigkill_pgid_file(path: &Path) {
        let Ok(text) = fs::read_to_string(path) else {
            return;
        };
        let Ok(pgid) = text.trim().parse::<i32>() else {
            return;
        };
        if pgid > 1 {
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
    }

    struct GroupCleanup {
        pid: Option<i32>,
        pgid_file: PathBuf,
    }

    impl Drop for GroupCleanup {
        fn drop(&mut self) {
            if let Some(pid) = self.pid {
                sigkill_pid(pid);
            }
            sigkill_pgid_file(&self.pgid_file);
        }
    }

    struct RemoveDir(PathBuf);

    impl Drop for RemoveDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn executable(script: &Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(script).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(script, perms).unwrap();
        }
        #[cfg(not(unix))]
        {
            let _ = script;
        }
    }

    // TC-4526: dropping an inherited command kills a grandchild still in the group.
    #[tokio::test]
    async fn tc_4526_inherit_drop_kills_grandchild() {
        let root =
            std::env::temp_dir().join(format!("dmuxai-plugin-inherit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let script = root.join("stay.sh");
        fs::write(
            &script,
            r#"#!/bin/sh
marker="$1"
printf '%s\n' "$$" > "${marker}.pgid"
sh -c 'printf "%s\n" "$$" > "$1"; trap "" TERM; while true; do sleep 1; done' _ "$marker" &
i=0
while [ ! -s "$marker" ]; do
  i=$((i + 1))
  if [ "$i" -gt 50 ]; then
    exit 1
  fi
  sleep 0.05
done
sleep 30
"#,
        )
        .unwrap();
        executable(&script);
        let marker = root.join("pid");
        let pgid_file = marker.with_extension("pgid");
        let script_task = script.clone();
        let marker_task = marker.clone();
        let root_task = root.clone();
        let handle = tokio::spawn(async move {
            super::spawn::run_inherit(
                &script_task,
                &[marker_task.display().to_string()],
                &root_task,
                &[],
            )
            .await
        });
        let mut pid = None;
        for _ in 0..50 {
            if let Ok(text) = fs::read_to_string(&marker)
                && let Ok(parsed) = text.trim().parse::<i32>()
            {
                pid = Some(parsed);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let Some(pid) = pid else {
            sigkill_pgid_file(&pgid_file);
            handle.abort();
            let _ = handle.await;
            let _ = fs::remove_dir_all(&root);
            panic!("grandchild pid marker was not written");
        };
        let _cleanup = GroupCleanup {
            pid: Some(pid),
            pgid_file,
        };
        handle.abort();
        let _ = handle.await;
        let mut gone = false;
        for _ in 0..50 {
            if unsafe { libc::kill(pid, 0) } != 0 {
                gone = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let _ = fs::remove_dir_all(&root);
        assert!(gone, "grandchild {pid} survived inherit drop");
    }

    // FR-4526 / TC-4526: a normal inherit exit reaps a grandchild that ignores SIGTERM.
    #[tokio::test]
    async fn tc_4526_inherit_normal_exit_kills_ignoring_grandchild() {
        let root =
            std::env::temp_dir().join(format!("dmuxai-plugin-inherit-exit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let script = root.join("exit.sh");
        fs::write(
            &script,
            r#"#!/bin/sh
marker="$1"
printf '%s\n' "$$" > "${marker}.pgid"
sh -c 'printf "%s\n" "$$" > "$1"; trap "" TERM; while true; do sleep 1; done' _ "$marker" &
i=0
while [ ! -s "$marker" ]; do
  i=$((i + 1))
  if [ "$i" -gt 50 ]; then
    exit 1
  fi
  sleep 0.05
done
exit 0
"#,
        )
        .unwrap();
        executable(&script);
        let marker = root.join("pid");
        let pgid_file = marker.with_extension("pgid");
        let _tree = RemoveDir(root.clone());
        let result =
            super::spawn::run_inherit(&script, &[marker.display().to_string()], &root, &[]).await;
        let pid = fs::read_to_string(&marker)
            .ok()
            .and_then(|text| text.trim().parse::<i32>().ok());
        // Declared after the tree so a panic still SIGKILLs before the dir is removed.
        let _cleanup = GroupCleanup { pid, pgid_file };
        let code = match result {
            Ok(code) => code,
            Err(error) => panic!("run_inherit failed: {error}"),
        };
        assert_eq!(code, Some(0));
        let Some(pid) = pid else {
            panic!("grandchild pid marker was not written");
        };
        let mut gone = false;
        let polls = ((KILL_GRACE + Duration::from_secs(2)).as_millis() / 20) as usize;
        for _ in 0..polls {
            if unsafe { libc::kill(pid, 0) } != 0 {
                gone = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let _ = fs::remove_dir_all(&root);
        assert!(gone, "grandchild {pid} survived a normal inherit exit");
    }

    // TC-4551
    #[test]
    fn tc_4551_deprecation_warnings() {
        assert!(protocol_deprecations().is_empty());
        let warnings = deprecation_warnings_for(
            &["legacy_note".to_owned()],
            &[ProtocolDeprecation {
                key: "legacy_note",
                removal_version: "0.8.0",
            }],
        );
        assert!(warnings[0].contains("0.8.0"));
        assert!(warnings[0].contains("still works"));
        let parsed = super::manifest::parse_manifest(
            r#"
protocol = 1
name = "hello"
version = "0.1.0"
dmuxai = ">=0.0.1, <99.0.0"
future = true
[exec]
command = ["./bin"]
[[provides]]
kind = "command"
name = "hello"
"#,
        );
        assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
        assert!(
            parsed
                .warnings
                .iter()
                .any(|w| w.contains("unknown manifest key"))
        );
        assert!(parsed.incompatible.is_empty(), "{:?}", parsed.incompatible);
    }

    // TC-4553
    #[test]
    fn tc_4553_source_classes() {
        assert_eq!(SourceClass::ThirdParty.as_str(), "third-party");
        assert_eq!(SourceClass::Builtin.as_str(), "builtin");
        assert_eq!(SourceClass::Official.as_str(), "official");
        assert!(trust_carries_across_update(SourceClass::Official, true));
        assert!(!trust_carries_across_update(SourceClass::Official, false));
        assert!(!trust_carries_across_update(SourceClass::ThirdParty, true));
        assert!(!trust_carries_across_update(SourceClass::Builtin, true));
        assert!(super::manifest::is_reserved_name("dashboard"));
        assert!(super::manifest::is_reserved_name("plugin"));
        assert!(super::manifest::is_reserved_name("run"));
        assert!(!super::manifest::valid_plugin_name("Dashboard"));
        assert!(super::manifest::valid_plugin_name("hello"));
        let forward = super::manifest::parse_manifest(
            r#"
protocol = 1
name = "hello"
version = "0.1.0"
dmuxai = ">=0.0.1, <99.0.0"
[exec]
command = ["./bin"]
[[provides]]
kind = "command"
name = "hello"
[permissions]
host_api = ["approvals.forward"]
"#,
        );
        assert!(
            forward
                .errors
                .iter()
                .any(|e| e.contains("approvals.forward"))
        );
    }
}
