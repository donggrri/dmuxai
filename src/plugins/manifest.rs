//! `plugin.toml` (protocol 1): names, semver ranges, and manifest parsing.
//!
//! SPEC-plugins FR-4500, FR-4501, FR-4502, FR-4550, FR-4553.

use std::cell::RefCell;

use serde::{Deserialize, Serialize};

/// Plugin protocol majors this core accepts. v1 ships major 1 only; a previous
/// major is added here for the support window (FR-4550) when one exists.
pub const SUPPORTED_PROTOCOL_MAJORS: &[u32] = &[1];

pub const HOST_API_V1: &str = "dmuxai.host/v1";

/// Shown on the trust prompt, in `plugin list` / `plugin info`, and in the README.
pub const THIRD_PARTY_WARNING: &str = "Third-party plugin: it runs with your user rights. dmuxai does not sandbox plugins in this version.";

/// One-line limit disclosure (FR-4517). Not an OS sandbox.
pub const NO_SANDBOX_LINE: &str = "Permissions are not an OS sandbox and this version has no CPU or memory limits: a trusted plugin runs with your privileges and can read your files.";

/// Requested `[permissions]` are shown and pinned, not enforced (FR-4517, #452).
pub const PERMISSIONS_INFORMATIONAL_LINE: &str = "Permissions are informational in this version: they are shown and pinned, not enforced; a plugin can also read core data through the dmuxai ... --json CLI, which is not limited by [permissions].";

pub const WINDOWS_DRIVE_MESSAGE: &str = "plugins on Windows drives are not supported (exec bits and symlinks are unreliable); move it under your Linux home";

/// Directory names and command names: `[a-z][a-z0-9-]{0,31}`.
pub fn valid_plugin_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=32).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes[1..]
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

/// Built-in subcommands plus `plugin`, `dashboard`, and `help` (FR-4504, FR-4553).
pub fn reserved_names() -> &'static [&'static str] {
    &[
        "__mock-mcp",
        "board",
        "dashboard",
        "events",
        "fanout",
        "help",
        "init",
        "interview",
        "mcp",
        "mcp-memory",
        "memory",
        "models",
        "plugin",
        "run",
        "runners",
        "runs",
        "self-update",
        "serve",
        "skills",
        "spec-review",
        "status",
        "term",
        "todo",
        "trust",
    ]
}

pub fn is_reserved_name(name: &str) -> bool {
    reserved_names().contains(&name)
}

/// Where a plugin came from. v1 discovers only third-party plugins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceClass {
    Builtin,
    Official,
    ThirdParty,
}

impl SourceClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::Official => "official",
            Self::ThirdParty => "third-party",
        }
    }
}

/// Official plugins may keep trust across an update when permissions are unchanged
/// (FR-4546). Third-party plugins never do. Self-update itself is a later phase.
pub fn trust_carries_across_update(class: SourceClass, permissions_unchanged: bool) -> bool {
    class == SourceClass::Official && permissions_unchanged
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Permissions {
    #[serde(default)]
    pub host_api: Vec<String>,
    #[serde(default)]
    pub net: Vec<String>,
    #[serde(default)]
    pub fs: Vec<String>,
    #[serde(default)]
    pub env: Vec<String>,
}

impl Permissions {
    pub fn requests_approval_forward(&self) -> bool {
        self.host_api
            .iter()
            .any(|scope| scope == "approvals.forward")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provide {
    pub kind: String,
    pub name: String,
    pub events: Vec<String>,
    pub aliases: Vec<String>,
    pub context: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub protocol: u32,
    pub name: String,
    pub version: String,
    pub description: String,
    pub dmuxai: String,
    pub host_api: Option<String>,
    pub command: Vec<String>,
    pub timeout_secs: Option<u64>,
    pub provides: Vec<Provide>,
    pub permissions: Permissions,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestParse {
    pub manifest: Option<Manifest>,
    /// Structural problems: the plugin is `invalid` and never runs.
    pub errors: Vec<String>,
    /// Protocol, host API, or core-range problems: listed, never run.
    pub incompatible: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy)]
pub struct ProtocolDeprecation {
    pub key: &'static str,
    pub removal_version: &'static str,
}

/// Protocol elements deprecated in this core. Empty until the first deprecation.
pub fn protocol_deprecations() -> &'static [ProtocolDeprecation] {
    &[]
}

thread_local! {
    static DEPRECATION_OVERRIDE: RefCell<Option<&'static [ProtocolDeprecation]>> =
        const { RefCell::new(None) };
}

/// Restores the previous deprecation list when dropped. For tests: no protocol
/// element is deprecated yet, so `plugin check` and `doctor` are exercised with
/// a stand-in list on this thread only.
pub struct DeprecationOverride {
    previous: Option<&'static [ProtocolDeprecation]>,
}

impl Drop for DeprecationOverride {
    fn drop(&mut self) {
        let previous = self.previous;
        DEPRECATION_OVERRIDE.with(|cell| {
            *cell.borrow_mut() = previous;
        });
    }
}

pub fn override_deprecations_for_test(
    items: &'static [ProtocolDeprecation],
) -> DeprecationOverride {
    let previous = DEPRECATION_OVERRIDE.with(|cell| cell.replace(Some(items)));
    DeprecationOverride { previous }
}

fn current_deprecations() -> Vec<(String, String)> {
    let overridden = DEPRECATION_OVERRIDE.with(|cell| {
        cell.borrow().map(|items| {
            items
                .iter()
                .map(|item| (item.key.to_owned(), item.removal_version.to_owned()))
                .collect::<Vec<_>>()
        })
    });
    if let Some(items) = overridden {
        return items;
    }
    let mut items: Vec<(String, String)> = protocol_deprecations()
        .iter()
        .map(|item| (item.key.to_owned(), item.removal_version.to_owned()))
        .collect();
    // Debug builds only: lets `plugin check` and `doctor` show a removal version
    // while `protocol_deprecations()` is still empty. Release builds ignore it.
    #[cfg(debug_assertions)]
    if let Ok(spec) = std::env::var("DMUXAI_TEST_DEPRECATION")
        && let Some((key, version)) = spec.split_once('=')
        && !key.is_empty()
        && !version.is_empty()
        && !items.iter().any(|(existing, _)| existing == key)
    {
        items.push((key.to_owned(), version.to_owned()));
    }
    items
}

pub fn deprecation_warnings_for(keys: &[String], registry: &[ProtocolDeprecation]) -> Vec<String> {
    let mut out = Vec::new();
    for key in keys {
        if let Some(item) = registry.iter().find(|item| item.key == *key) {
            out.push(format!(
                "manifest key '{key}' is deprecated and will be removed in {}; it still works",
                item.removal_version
            ));
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl SemVer {
    pub fn parse_lenient(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        if raw.is_empty() {
            return None;
        }
        let core = raw.split_once('-').map(|(head, _)| head).unwrap_or(raw);
        let core = core.split_once('+').map(|(head, _)| head).unwrap_or(core);
        let mut parts = core.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next().unwrap_or("0").parse().ok()?;
        let patch = parts.next().unwrap_or("0").parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
        })
    }

    /// Manifest `version` must be MAJOR.MINOR.PATCH (a pre-release suffix is allowed).
    pub fn parse_strict(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        let core = raw.split_once('-').map(|(head, _)| head).unwrap_or(raw);
        let core = core.split_once('+').map(|(head, _)| head).unwrap_or(core);
        let mut parts = core.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
        })
    }
}

impl std::fmt::Display for SemVer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CmpOp {
    Eq,
    Gt,
    Gte,
    Lt,
    Lte,
}

/// `core` satisfies `requirement` (comma-separated comparators, AND).
/// Pre-release versions are compared as their release (FR-4502).
pub fn version_satisfies(core: SemVer, requirement: &str) -> Result<bool, String> {
    let clauses = parse_requirement(requirement)?;
    Ok(clauses.iter().all(|(op, required)| match op {
        CmpOp::Eq => core == *required,
        CmpOp::Gt => core > *required,
        CmpOp::Gte => core >= *required,
        CmpOp::Lt => core < *required,
        CmpOp::Lte => core <= *required,
    }))
}

pub fn core_version() -> SemVer {
    SemVer::parse_lenient(env!("CARGO_PKG_VERSION")).expect("CARGO_PKG_VERSION is semver")
}

/// Which side must change so `core` satisfies `requirement`.
pub fn compat_explanation(core: SemVer, requirement: &str) -> Result<Option<String>, String> {
    if version_satisfies(core, requirement)? {
        return Ok(None);
    }
    let clauses = parse_requirement(requirement)?;
    let mut update_core = false;
    let mut update_plugin = false;
    for (op, required) in clauses {
        let ok = match op {
            CmpOp::Eq => core == required,
            CmpOp::Gt => core > required,
            CmpOp::Gte => core >= required,
            CmpOp::Lt => core < required,
            CmpOp::Lte => core <= required,
        };
        if ok {
            continue;
        }
        match op {
            CmpOp::Gt | CmpOp::Gte => update_core = true,
            CmpOp::Lt | CmpOp::Lte => update_plugin = true,
            CmpOp::Eq => {
                if core < required {
                    update_core = true;
                } else {
                    update_plugin = true;
                }
            }
        }
    }
    let side = match (update_core, update_plugin) {
        (true, false) => "update dmuxai",
        (false, true) => "update the plugin",
        _ => "update dmuxai or the plugin",
    };
    Ok(Some(format!(
        "plugin requires dmuxai {requirement}; this dmuxai is {core}; {side}"
    )))
}

fn parse_requirement(requirement: &str) -> Result<Vec<(CmpOp, SemVer)>, String> {
    let mut clauses = Vec::new();
    for part in requirement.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (op, rest) = if let Some(rest) = part.strip_prefix(">=") {
            (CmpOp::Gte, rest)
        } else if let Some(rest) = part.strip_prefix("<=") {
            (CmpOp::Lte, rest)
        } else if let Some(rest) = part.strip_prefix('>') {
            (CmpOp::Gt, rest)
        } else if let Some(rest) = part.strip_prefix('<') {
            (CmpOp::Lt, rest)
        } else if let Some(rest) = part.strip_prefix("==") {
            (CmpOp::Eq, rest)
        } else if let Some(rest) = part.strip_prefix('=') {
            (CmpOp::Eq, rest)
        } else {
            (CmpOp::Eq, part)
        };
        let version = SemVer::parse_lenient(rest.trim())
            .ok_or_else(|| format!("invalid dmuxai version requirement '{requirement}'"))?;
        clauses.push((op, version));
    }
    if clauses.is_empty() {
        return Err("dmuxai compatibility requirement is empty".to_owned());
    }
    Ok(clauses)
}

pub fn protocol_supported(major: u32) -> bool {
    SUPPORTED_PROTOCOL_MAJORS.contains(&major)
}

pub fn parse_manifest(text: &str) -> ManifestParse {
    let mut errors = Vec::new();
    let mut incompatible = Vec::new();
    let mut warnings = Vec::new();
    let value: toml::Value = match toml::from_str(text) {
        Ok(value) => value,
        Err(error) => {
            return ManifestParse {
                manifest: None,
                errors: vec![format!("plugin.toml is not valid TOML: {error}")],
                incompatible,
                warnings,
            };
        }
    };
    let Some(table) = value.as_table() else {
        return ManifestParse {
            manifest: None,
            errors: vec!["plugin.toml must be a table".to_owned()],
            incompatible,
            warnings,
        };
    };
    collect_unknown_keys(table, "", &mut warnings);

    let protocol = match table.get("protocol") {
        Some(toml::Value::Integer(value)) if (0..=u32::MAX as i64).contains(value) => *value as u32,
        Some(_) => {
            errors.push("protocol must be an integer".to_owned());
            0
        }
        None => {
            errors.push("protocol is required".to_owned());
            0
        }
    };
    if table.contains_key("protocol") && !protocol_supported(protocol) {
        incompatible.push(format!(
            "protocol {protocol} is not supported; this core supports protocol {}",
            SUPPORTED_PROTOCOL_MAJORS
                .iter()
                .map(|major| major.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    let name = match table.get("name").and_then(toml::Value::as_str) {
        Some(name) if valid_plugin_name(name) => name.to_owned(),
        Some(name) => {
            errors.push(format!("name '{name}' must match [a-z][a-z0-9-]{{0,31}}"));
            name.to_owned()
        }
        None => {
            errors.push("name is required".to_owned());
            String::new()
        }
    };
    let version = match table.get("version").and_then(toml::Value::as_str) {
        Some(version) if SemVer::parse_strict(version).is_some() => version.to_owned(),
        Some(version) => {
            errors.push(format!("version '{version}' must be MAJOR.MINOR.PATCH"));
            version.to_owned()
        }
        None => {
            errors.push("version is required".to_owned());
            String::new()
        }
    };
    let description = table
        .get("description")
        .and_then(toml::Value::as_str)
        .unwrap_or("")
        .to_owned();
    let dmuxai_req = match table.get("dmuxai").and_then(toml::Value::as_str) {
        Some(requirement) => match compat_explanation(core_version(), requirement) {
            Ok(Some(reason)) => {
                incompatible.push(reason);
                requirement.to_owned()
            }
            Ok(None) => requirement.to_owned(),
            Err(error) => {
                errors.push(error);
                requirement.to_owned()
            }
        },
        None => {
            errors.push("dmuxai compatibility requirement is required".to_owned());
            String::new()
        }
    };
    let host_api = match table.get("host_api") {
        None => None,
        Some(toml::Value::String(value)) => Some(value.clone()),
        Some(_) => {
            errors.push("host_api must be a string".to_owned());
            None
        }
    };
    if let Some(api) = host_api.as_deref()
        && api != HOST_API_V1
    {
        incompatible.push(format!(
            "host_api {api} is not supported; this core supports {HOST_API_V1}"
        ));
    }

    let command = match table.get("exec").and_then(|exec| exec.get("command")) {
        Some(toml::Value::String(shell)) => {
            errors.push(format!(
                "exec.command must be an argv array, not a shell string ({shell})"
            ));
            Vec::new()
        }
        Some(toml::Value::Array(items)) => parse_command(items, &mut errors),
        Some(_) => {
            errors.push("exec.command must be an argv array".to_owned());
            Vec::new()
        }
        None => {
            errors.push("exec.command is required".to_owned());
            Vec::new()
        }
    };
    let timeout_secs = table
        .get("exec")
        .and_then(|exec| exec.get("timeout_secs"))
        .and_then(toml::Value::as_integer)
        .and_then(|value| u64::try_from(value).ok());
    if timeout_secs.is_some_and(|secs| secs > 30) {
        warnings.push("exec.timeout_secs is above 30; hooks cap it at 30".to_owned());
    }

    let provides = match table.get("provides") {
        Some(toml::Value::Array(items)) if !items.is_empty() => {
            parse_provides(items, &mut errors, &mut warnings)
        }
        Some(_) => {
            errors.push("provides must be an array of tables".to_owned());
            Vec::new()
        }
        None => {
            errors.push("at least one [[provides]] entry is required".to_owned());
            Vec::new()
        }
    };
    if provides.is_empty()
        && table.get("provides").is_some()
        && errors.iter().all(|e| !e.contains("provides"))
    {
        errors.push("at least one [[provides]] entry is required".to_owned());
    }
    let has_service = provides.iter().any(|item| item.kind == "service");
    if has_service && host_api.is_none() {
        incompatible.push(format!(
            "service plugins require host_api = \"{HOST_API_V1}\""
        ));
    }
    let permissions = parse_permissions(table.get("permissions"), &mut errors, &mut warnings);
    if permissions.requests_approval_forward() {
        errors.push(
            "third-party plugins cannot request approvals.forward (dashboard builtin/official only)"
                .to_owned(),
        );
    }
    for name in &permissions.env {
        if !valid_env_name(name) {
            errors.push(format!(
                "permissions.env name '{name}' is not an environment variable"
            ));
        }
    }

    // A named manifest is returned even when it is incompatible, so list can show it.
    let manifest = if name.is_empty() {
        None
    } else {
        Some(Manifest {
            protocol,
            name,
            version,
            description,
            dmuxai: dmuxai_req,
            host_api,
            command,
            timeout_secs,
            provides,
            permissions,
            warnings: warnings.clone(),
        })
    };
    ManifestParse {
        manifest,
        errors,
        incompatible,
        warnings,
    }
}

fn parse_command(items: &[toml::Value], errors: &mut Vec<String>) -> Vec<String> {
    if items.is_empty() {
        errors.push("exec.command must not be empty".to_owned());
        return Vec::new();
    }
    let mut command = Vec::new();
    for item in items {
        let Some(text) = item.as_str() else {
            errors.push("exec.command entries must be strings".to_owned());
            return Vec::new();
        };
        if text.is_empty() {
            errors.push("exec.command entries must not be empty".to_owned());
            return Vec::new();
        }
        if text.chars().any(|ch| {
            matches!(
                ch,
                ';' | '|' | '&' | '$' | '`' | '<' | '>' | '\n' | '\r' | '(' | ')' | '{' | '}'
            )
        }) {
            errors.push(
                "exec.command contains shell metacharacters; pass an argv array, not a shell string"
                    .to_owned(),
            );
            return Vec::new();
        }
        if std::path::Path::new(text)
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
        {
            errors.push("exec.command must not contain '..'".to_owned());
            return Vec::new();
        }
        command.push(text.to_owned());
    }
    command
}

fn parse_provides(
    items: &[toml::Value],
    errors: &mut Vec<String>,
    warnings: &mut Vec<String>,
) -> Vec<Provide> {
    let mut provides = Vec::new();
    for item in items {
        let Some(table) = item.as_table() else {
            errors.push("each [[provides]] entry must be a table".to_owned());
            continue;
        };
        let kind = table
            .get("kind")
            .and_then(toml::Value::as_str)
            .unwrap_or("")
            .to_owned();
        let name = table
            .get("name")
            .and_then(toml::Value::as_str)
            .unwrap_or("")
            .to_owned();
        if kind.is_empty() || name.is_empty() {
            errors.push("each [[provides]] entry needs kind and name".to_owned());
            continue;
        }
        if !matches!(kind.as_str(), "command" | "hook" | "service") {
            warnings.push(format!("provides kind '{kind}' is not a known kind"));
        }
        if kind == "command" && !valid_plugin_name(&name) {
            errors.push(format!(
                "command name '{name}' must match [a-z][a-z0-9-]{{0,31}}"
            ));
        }
        if kind == "hook" || kind == "service" {
            warnings.push(format!(
                "{kind} '{name}' is not yet runnable in this version"
            ));
        }
        let context = table
            .get("context")
            .and_then(toml::Value::as_bool)
            .unwrap_or(false);
        if context {
            warnings
                .push("provides.context is unsupported in this version and is not run".to_owned());
        }
        provides.push(Provide {
            kind,
            name,
            events: string_list(table.get("events")),
            aliases: string_list(table.get("aliases")),
            context,
        });
    }
    provides
}

fn parse_permissions(
    value: Option<&toml::Value>,
    errors: &mut Vec<String>,
    _warnings: &mut Vec<String>,
) -> Permissions {
    let Some(value) = value else {
        return Permissions::default();
    };
    let Some(table) = value.as_table() else {
        errors.push("[permissions] must be a table".to_owned());
        return Permissions::default();
    };
    Permissions {
        host_api: string_list(table.get("host_api")),
        net: string_list(table.get("net")),
        fs: string_list(table.get("fs")),
        env: string_list(table.get("env")),
    }
}

fn string_list(value: Option<&toml::Value>) -> Vec<String> {
    value
        .and_then(toml::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(toml::Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn collect_unknown_keys(
    table: &toml::map::Map<String, toml::Value>,
    prefix: &str,
    warnings: &mut Vec<String>,
) {
    const TOP: &[&str] = &[
        "protocol",
        "name",
        "version",
        "description",
        "dmuxai",
        "host_api",
        "exec",
        "provides",
        "permissions",
    ];
    const EXEC: &[&str] = &["command", "timeout_secs"];
    const PROVIDE: &[&str] = &["kind", "name", "aliases", "events", "context"];
    const PERMS: &[&str] = &["host_api", "net", "fs", "env"];
    let allowed: &[&str] = if prefix.is_empty() {
        TOP
    } else if prefix == "exec" {
        EXEC
    } else if prefix == "permissions" {
        PERMS
    } else {
        PROVIDE
    };
    for (key, value) in table {
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        if !allowed.contains(&key.as_str()) {
            warnings.push(format!("unknown manifest key '{path}'"));
            continue;
        }
        if (key == "exec" || key == "permissions")
            && let Some(child) = value.as_table()
        {
            collect_unknown_keys(child, key, warnings);
        }
        if key == "provides"
            && let Some(items) = value.as_array()
        {
            for item in items {
                if let Some(child) = item.as_table() {
                    collect_unknown_keys(child, "provides", warnings);
                }
            }
        }
    }
    let deprecated = current_deprecations();
    for key in keys_of(table) {
        if let Some((_, removal)) = deprecated.iter().find(|(name, _)| name == &key) {
            warnings.push(format!(
                "manifest key '{key}' is deprecated and will be removed in {removal}; it still works"
            ));
        }
    }
}

fn keys_of(table: &toml::map::Map<String, toml::Value>) -> Vec<String> {
    let mut keys: Vec<String> = table.keys().cloned().collect();
    if let Some(exec) = table.get("exec").and_then(toml::Value::as_table) {
        for key in exec.keys() {
            keys.push(format!("exec.{key}"));
        }
    }
    keys
}

pub fn valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

/// `*TOKEN*`, `*KEY*`, `*SECRET*`, `*PASSWORD*` (FR-4513).
pub fn is_secret_env_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper.contains("TOKEN")
        || upper.contains("KEY")
        || upper.contains("SECRET")
        || upper.contains("PASSWORD")
}

/// Cursor credentials checked in `runner_status` (`CURSOR_API_KEY`,
/// `CURSOR_AUTH_TOKEN`) and the grok adapter credential `XAI_API_KEY`.
/// `OPENROUTER_API_KEY` is named explicitly because a plugin may list it.
const RUNNER_CREDENTIAL_ENV: &[&str] = &[
    "CURSOR_API_KEY",
    "CURSOR_AUTH_TOKEN",
    "OPENROUTER_API_KEY",
    "XAI_API_KEY",
];

/// Vendor prefixes whose environment variables are runner credentials.
/// These cover names that do not end in `_API_KEY` or `_API_TOKEN`.
const RUNNER_CREDENTIAL_PREFIXES: &[&str] = &[
    "ANTHROPIC_",
    "CURSOR_",
    "GEMINI_",
    "GOOGLE_",
    "OPENAI_",
    "XAI_",
];

/// Names the core never passes, even when listed (FR-4513, FR-4519).
///
/// Every `DMUXAI_*` name is reserved for the core (including the plugin ids).
/// `ACTIONS_*` carries GitHub Actions runtime tokens. Runner credentials
/// (`CURSOR_*` including `CURSOR_AUTH_TOKEN`, `ANTHROPIC_*`, `OPENAI_*`,
/// `GEMINI_*`, `GOOGLE_*`, `XAI_*`, `OPENROUTER_API_KEY`, and OpenCode auth
/// names) are never passed. CI key material includes `*_API_KEY`,
/// `*_API_TOKEN`, and the bare names `API_KEY` and `API_TOKEN`. Other
/// secret-like names stay passable after the second trust confirmation.
pub fn is_never_passed_env(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper.starts_with("DMUXAI_")
        || upper.starts_with("ACTIONS_")
        || is_runner_credential_env(&upper)
        || matches!(
            upper.as_str(),
            "GITHUB_TOKEN" | "GH_TOKEN" | "API_KEY" | "API_TOKEN"
        )
        || (upper.starts_with("CI_") && upper.contains("TOKEN"))
        || upper.ends_with("_API_KEY")
        || upper.ends_with("_API_TOKEN")
}

fn is_runner_credential_env(upper: &str) -> bool {
    RUNNER_CREDENTIAL_ENV.contains(&upper)
        || RUNNER_CREDENTIAL_PREFIXES
            .iter()
            .any(|prefix| upper.starts_with(prefix))
        || is_opencode_auth_env(upper)
}

/// OpenCode auth names only. `OPENCODE_CONFIG` and `OPENCODE_DB` stay passable.
fn is_opencode_auth_env(upper: &str) -> bool {
    let Some(rest) = upper.strip_prefix("OPENCODE_") else {
        return false;
    };
    rest.contains("AUTH")
        || rest.contains("TOKEN")
        || rest.contains("KEY")
        || rest.contains("SECRET")
        || rest.contains("PASSWORD")
        || rest.contains("CREDENTIAL")
}

pub fn permission_diff(before: &Permissions, after: &Permissions) -> String {
    let mut lines = Vec::new();
    diff_list("host_api", &before.host_api, &after.host_api, &mut lines);
    diff_list("net", &before.net, &after.net, &mut lines);
    diff_list("fs", &before.fs, &after.fs, &mut lines);
    diff_list("env", &before.env, &after.env, &mut lines);
    if lines.is_empty() {
        "permissions are unchanged".to_owned()
    } else {
        lines.join("\n")
    }
}

fn diff_list(label: &str, before: &[String], after: &[String], lines: &mut Vec<String>) {
    for name in after {
        if !before.iter().any(|item| item == name) {
            lines.push(format!("{label}: +{name}"));
        }
    }
    for name in before {
        if !after.iter().any(|item| item == name) {
            lines.push(format!("{label}: -{name}"));
        }
    }
}

/// `/mnt/<letter>/...` (FR-4509). Path text only; no WSL detection.
pub fn path_on_windows_drive(path: &std::path::Path) -> bool {
    let text = path.to_string_lossy();
    let Some(rest) = text.strip_prefix("/mnt/") else {
        return false;
    };
    let mut chars = rest.chars();
    let Some(letter) = chars.next() else {
        return false;
    };
    if !letter.is_ascii_alphabetic() {
        return false;
    }
    matches!(chars.next(), None | Some('/'))
}
