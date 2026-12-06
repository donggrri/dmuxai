//! `plugin install` and `plugin remove`.
//!
//! SPEC-plugins FR-4548, FR-4508, FR-4507 (`--replace`), FR-4509.
//! Git URL install is isolated at the bottom of this file.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use super::manifest::{self, valid_plugin_name};
use super::trust::{self, TrustPrompt};
use super::{PluginEnv, PluginError};

const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const MAX_LISTING_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallOptions {
    pub source: String,
    pub rev: Option<String>,
    pub sha256: Option<String>,
    pub name: Option<String>,
    pub replace: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallReport {
    pub name: String,
    pub origin: String,
    pub trusted: bool,
    pub next_step: String,
}

pub fn install_plugin(
    env: &PluginEnv,
    options: &InstallOptions,
    prompt: &mut TrustPrompt<'_>,
) -> Result<InstallReport, PluginError> {
    if options.replace
        && let Some(message) = env.agent.blocked_because("plugin install --replace")
    {
        return Err(usage(message));
    }
    if manifest::path_on_windows_drive(&env.plugin_root) {
        return Err(usage(manifest::WINDOWS_DRIVE_MESSAGE));
    }
    if let Some(name) = options
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        && !valid_plugin_name(name)
    {
        return Err(usage(format!("invalid plugin name '{name}'")));
    }
    match classify(&options.source)? {
        SourceClass::Git(url) => install_from_git(env, &url, options, prompt),
        SourceClass::Directory(path) => {
            reject_git_only_flags(options, false)?;
            let tree = canonicalize_source(&path)?;
            let hint = tree
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned);
            let origin = format!("path:{}", tree.display());
            stage_and_commit(env, &tree, &origin, hint.as_deref(), options, prompt, false)
        }
        SourceClass::Tarball(path) => install_tarball(env, &path, options, prompt),
    }
}

pub fn remove_plugin(env: &PluginEnv, name: &str) -> Result<(), PluginError> {
    if !valid_plugin_name(name) {
        return Err(usage(format!("invalid plugin name '{name}'")));
    }
    if manifest::path_on_windows_drive(&env.plugin_root) {
        return Err(usage(manifest::WINDOWS_DRIVE_MESSAGE));
    }
    let dest = env.plugin_root.join(name);
    let had_dir = fs::symlink_metadata(&dest).is_ok();
    let had_origin = recorded_origins(&env.state_dir).contains_key(name);
    let had_trust = trust_contains(&env.state_dir, name);
    let had_config = config_contains(&env.user_config, name);
    if !had_dir && !had_origin && !had_trust && !had_config {
        return Err(usage(format!("unknown plugin '{name}'")));
    }
    if had_dir {
        remove_plugin_path(&dest)?;
    }
    remove_origin_entry(&env.state_dir, name)?;
    trust::remove_record(&env.state_dir, name).map_err(PluginError::io)?;
    super::config::remove_plugin_table(&env.user_config, name).map_err(PluginError::usage)?;
    Ok(())
}

enum SourceClass {
    Git(String),
    Directory(PathBuf),
    Tarball(PathBuf),
}

fn classify(source: &str) -> Result<SourceClass, PluginError> {
    let source = source.trim();
    if source.is_empty() {
        return Err(usage("plugin install needs a path, tarball, or git URL"));
    }
    if looks_like_git(source) {
        validate_git_url(source).map_err(usage)?;
        return Ok(SourceClass::Git(source.to_owned()));
    }
    let path = PathBuf::from(source);
    if manifest::path_on_windows_drive(&path) {
        return Err(usage(manifest::WINDOWS_DRIVE_MESSAGE));
    }
    let meta = fs::symlink_metadata(&path)
        .map_err(|_| usage(format!("cannot read install source {}", path.display())))?;
    let resolved = if meta.file_type().is_symlink() {
        path.canonicalize()
            .map_err(|error| failed(format!("failed to resolve {}: {error}", path.display())))?
    } else {
        path
    };
    if manifest::path_on_windows_drive(&resolved) {
        return Err(usage(manifest::WINDOWS_DRIVE_MESSAGE));
    }
    let meta = fs::symlink_metadata(&resolved)
        .map_err(|error| failed(format!("failed to stat {}: {error}", resolved.display())))?;
    if meta.is_dir() {
        return Ok(SourceClass::Directory(resolved));
    }
    if meta.is_file() && is_tarball_name(&resolved) {
        return Ok(SourceClass::Tarball(resolved));
    }
    Err(usage(
        "install source must be a directory, a .tar/.tar.gz/.tgz archive, or a git URL",
    ))
}

fn is_tarball_name(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".tar.gz") || lower.ends_with(".tgz") || lower.ends_with(".tar")
}

fn reject_git_only_flags(options: &InstallOptions, tarball: bool) -> Result<(), PluginError> {
    if options.rev.is_some() {
        return Err(usage("--rev applies to a git URL"));
    }
    if options.sha256.is_some() && !tarball {
        return Err(usage("--sha256 applies to a tarball"));
    }
    Ok(())
}

fn canonicalize_source(path: &Path) -> Result<PathBuf, PluginError> {
    path.canonicalize()
        .map_err(|error| failed(format!("failed to resolve {}: {error}", path.display())))
}

fn install_tarball(
    env: &PluginEnv,
    path: &Path,
    options: &InstallOptions,
    prompt: &mut TrustPrompt<'_>,
) -> Result<InstallReport, PluginError> {
    if options.rev.is_some() {
        return Err(usage("--rev applies to a git URL"));
    }
    let archive = canonicalize_source(path)?;
    if manifest::path_on_windows_drive(&archive) {
        return Err(usage(manifest::WINDOWS_DRIVE_MESSAGE));
    }
    if let Some(expected) = options.sha256.as_deref() {
        let expected = normalize_sha256(expected)?;
        let actual = trust::sha256_file(&archive).map_err(failed)?;
        if actual != expected {
            return Err(usage(format!(
                "tarball sha256 does not match --sha256 (got {actual})"
            )));
        }
    }
    reject_tarball_listing(&archive)?;
    let unpack = env.state_dir.join(format!(
        "plugin-unpack-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&unpack)
        .map_err(|error| failed(format!("failed to create {}: {error}", unpack.display())))?;
    let guard = DirGuard::new(unpack.clone());
    extract_tarball(&archive, &unpack)?;
    let content = content_root(&unpack)?;
    let hint = wrapper_hint(&content, &unpack);
    let origin = format!("tarball:{}", archive.display());
    let report = stage_and_commit(
        env,
        &content,
        &origin,
        hint.as_deref(),
        options,
        prompt,
        false,
    )?;
    drop(guard);
    Ok(report)
}

fn stage_and_commit(
    env: &PluginEnv,
    tree: &Path,
    origin: &str,
    hint: Option<&str>,
    options: &InstallOptions,
    prompt: &mut TrustPrompt<'_>,
    skip_git: bool,
) -> Result<InstallReport, PluginError> {
    ensure_plugin_root(env)?;
    ensure_not_overlapping(tree, &env.plugin_root)?;
    let staging = env.plugin_root.join(format!(
        ".dmuxai-install-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let guard = DirGuard::new(staging.clone());
    copy_tree(tree, &staging, skip_git)?;
    let name = choose_name(options.name.as_deref(), hint, &staging)?;
    check_manifest(&staging, &name)?;
    let dest = env.plugin_root.join(&name);
    if fs::symlink_metadata(&dest).is_ok() && !options.replace {
        return Err(usage(format!(
            "plugin '{name}' is already installed; pass --replace"
        )));
    }
    let backup = swap_in(&env.plugin_root, &name, &staging)?;
    publish(env, &name, origin, &dest, backup)?;
    drop(guard);
    let next_step = format!("dmuxai plugin trust {name}");
    let mut report = InstallReport {
        name: name.clone(),
        origin: origin.to_owned(),
        trusted: false,
        next_step: next_step.clone(),
    };
    if prompt.is_tty {
        if let Err(error) = super::trust_plugin(env, &name, prompt) {
            return Err(PluginError {
                code: error.code,
                message: format!(
                    "installed {name} (untrusted): {}\n{next_step}",
                    error.message
                ),
                not_found: false,
            });
        }
        report.trusted = true;
    }
    Ok(report)
}

fn publish(
    env: &PluginEnv,
    name: &str,
    origin: &str,
    dest: &Path,
    backup: Option<PathBuf>,
) -> Result<(), PluginError> {
    let previous = match write_origin(&env.state_dir, name, origin) {
        Ok(previous) => previous,
        Err(error) => {
            restore(dest, backup);
            return Err(error);
        }
    };
    if let Err(error) = trust::remove_record(&env.state_dir, name).map_err(PluginError::io) {
        restore(dest, backup);
        restore_origin(&env.state_dir, name, previous);
        return Err(error);
    }
    if let Some(backup) = backup {
        let _ = remove_plugin_path(&backup);
    }
    Ok(())
}

fn restore(dest: &Path, backup: Option<PathBuf>) {
    if let Some(backup) = backup {
        let _ = remove_plugin_path(dest);
        let _ = fs::rename(&backup, dest);
    } else {
        let _ = remove_plugin_path(dest);
    }
}

fn ensure_plugin_root(env: &PluginEnv) -> Result<(), PluginError> {
    if manifest::path_on_windows_drive(&env.plugin_root) {
        return Err(usage(manifest::WINDOWS_DRIVE_MESSAGE));
    }
    if env.plugin_root.exists() && !env.plugin_root.is_dir() {
        return Err(failed(format!(
            "plugin directory is not a directory: {}",
            env.plugin_root.display()
        )));
    }
    fs::create_dir_all(&env.plugin_root).map_err(|error| {
        failed(format!(
            "failed to create {}: {error}",
            env.plugin_root.display()
        ))
    })
}

fn ensure_not_overlapping(src: &Path, root: &Path) -> Result<(), PluginError> {
    let Ok(src) = src.canonicalize() else {
        return Ok(());
    };
    let Ok(root) = root.canonicalize() else {
        return Ok(());
    };
    if src.starts_with(&root) || root.starts_with(&src) {
        return Err(usage(
            "install source must not be the plugin directory or a parent of it",
        ));
    }
    Ok(())
}

fn swap_in(root: &Path, name: &str, staging: &Path) -> Result<Option<PathBuf>, PluginError> {
    let dest = root.join(name);
    if fs::symlink_metadata(&dest).is_ok() {
        let backup = root.join(format!(
            ".dmuxai-backup-{name}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        fs::rename(&dest, &backup)
            .map_err(|error| failed(format!("failed to move {}: {error}", dest.display())))?;
        if let Err(error) = fs::rename(staging, &dest) {
            let _ = fs::rename(&backup, &dest);
            return Err(failed(format!(
                "failed to install {}: {error}",
                dest.display()
            )));
        }
        Ok(Some(backup))
    } else {
        fs::rename(staging, &dest)
            .map_err(|error| failed(format!("failed to install {}: {error}", dest.display())))?;
        Ok(None)
    }
}

fn content_root(tree: &Path) -> Result<PathBuf, PluginError> {
    if tree.join("plugin.toml").is_file() {
        return Ok(tree.to_path_buf());
    }
    let mut children = Vec::new();
    let entries = fs::read_dir(tree)
        .map_err(|error| failed(format!("failed to read {}: {error}", tree.display())))?;
    for entry in entries {
        let entry =
            entry.map_err(|error| failed(format!("failed to read {}: {error}", tree.display())))?;
        let name = entry.file_name();
        if name == "." || name == ".." || name == ".git" {
            continue;
        }
        children.push(entry.path());
    }
    if children.len() == 1 {
        let only = &children[0];
        if only.is_dir() && only.join("plugin.toml").is_file() {
            return Ok(only.clone());
        }
    }
    Err(usage("install source has no plugin.toml"))
}

fn wrapper_hint(content: &Path, tree: &Path) -> Option<String> {
    if content == tree {
        return None;
    }
    content
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
}

fn choose_name(
    requested: Option<&str>,
    hint: Option<&str>,
    tree: &Path,
) -> Result<String, PluginError> {
    if let Some(name) = requested.map(str::trim).filter(|name| !name.is_empty()) {
        if !valid_plugin_name(name) {
            return Err(usage(format!("invalid plugin name '{name}'")));
        }
        return Ok(name.to_owned());
    }
    if let Some(name) = hint {
        if !valid_plugin_name(name) {
            return Err(usage(format!(
                "directory name '{name}' must match [a-z][a-z0-9-]{{0,31}}; pass --name"
            )));
        }
        return Ok(name.to_owned());
    }
    let text = read_manifest_text(tree)?;
    let parsed = manifest::parse_manifest(&text);
    let Some(parsed_manifest) = parsed.manifest else {
        return Err(usage(
            parsed
                .errors
                .first()
                .cloned()
                .unwrap_or_else(|| "missing plugin name".to_owned()),
        ));
    };
    if !valid_plugin_name(&parsed_manifest.name) {
        return Err(usage(format!(
            "invalid plugin name '{}'",
            parsed_manifest.name
        )));
    }
    Ok(parsed_manifest.name)
}

fn check_manifest(tree: &Path, dir_name: &str) -> Result<(), PluginError> {
    let text = read_manifest_text(tree)?;
    let parsed = manifest::parse_manifest(&text);
    let Some(parsed_manifest) = parsed.manifest else {
        return Err(usage(
            parsed
                .errors
                .first()
                .cloned()
                .unwrap_or_else(|| "missing plugin name".to_owned()),
        ));
    };
    if parsed_manifest.name != dir_name {
        return Err(usage(format!(
            "manifest name '{}' does not match --name/dir name '{dir_name}'",
            parsed_manifest.name
        )));
    }
    if manifest::is_reserved_name(&parsed_manifest.name) {
        return Err(usage(format!(
            "name '{}' is reserved; remove it to install",
            parsed_manifest.name
        )));
    }
    if parsed_manifest.permissions.requests_approval_forward() {
        return Err(usage(
            "third-party plugins cannot request approvals.forward (dashboard builtin/official only); remove it to install",
        ));
    }
    if !parsed_manifest.command.is_empty() {
        ensure_exec_inside(tree, &parsed_manifest.command)?;
    }
    Ok(())
}

fn read_manifest_text(tree: &Path) -> Result<String, PluginError> {
    let path = tree.join("plugin.toml");
    let meta = fs::symlink_metadata(&path).map_err(|_| usage("missing plugin.toml"))?;
    if meta.file_type().is_symlink() {
        symlink_chain(tree, &path, true).map_err(usage)?;
    }
    if !meta.is_file() && !path.is_file() {
        return Err(usage("missing plugin.toml"));
    }
    let followed = fs::metadata(&path).map_err(|_| usage("missing plugin.toml"))?;
    if followed.len() > MAX_MANIFEST_BYTES {
        return Err(usage("plugin.toml is larger than 65536 bytes"));
    }
    let bytes = fs::read(&path)
        .map_err(|error| failed(format!("failed to read {}: {error}", path.display())))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn ensure_exec_inside(root: &Path, command: &[String]) -> Result<(), PluginError> {
    let Some(program) = command.first() else {
        return Ok(());
    };
    if program.is_empty() {
        return Err(usage("exec.command[0] is empty"));
    }
    let path = Path::new(program);
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(usage("exec.command[0] must not contain '..'"));
    }
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    symlink_chain(root, &joined, true).map_err(|error| usage(format!("exec.command[0] {error}")))
}

fn copy_tree(src: &Path, dst: &Path, skip_git: bool) -> Result<(), PluginError> {
    if dst.exists() {
        return Err(failed(format!(
            "install staging path already exists: {}",
            dst.display()
        )));
    }
    fs::create_dir(dst)
        .map_err(|error| failed(format!("failed to create {}: {error}", dst.display())))?;
    set_mode(dst, 0o700)?;
    let mut budget = Budget { files: 0, bytes: 0 };
    copy_children(src, dst, src, skip_git, &mut budget)
}

struct Budget {
    files: usize,
    bytes: u64,
}

fn copy_children(
    root: &Path,
    dst_root: &Path,
    dir: &Path,
    skip_git: bool,
    budget: &mut Budget,
) -> Result<(), PluginError> {
    let mut entries = fs::read_dir(dir)
        .map_err(|error| failed(format!("failed to read {}: {error}", dir.display())))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| failed(format!("failed to read {}: {error}", dir.display())))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name();
        if skip_git && name == ".git" {
            continue;
        }
        let path = entry.path();
        let rel = path
            .strip_prefix(root)
            .map_err(|_| usage(format!("path {} is outside the plugin", path.display())))?;
        if rel
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::Prefix(_)))
            || rel.is_absolute()
        {
            return Err(usage(format!(
                "path {} contains '..' or is absolute",
                path.display()
            )));
        }
        budget.files += 1;
        if budget.files > trust::MAX_TREE_FILES {
            return Err(usage(format!(
                "plugin tree has more than {} entries",
                trust::MAX_TREE_FILES
            )));
        }
        let dest = dst_root.join(rel);
        let meta = fs::symlink_metadata(&path)
            .map_err(|error| failed(format!("failed to stat {}: {error}", path.display())))?;
        let file_type = meta.file_type();
        if file_type.is_symlink() {
            symlink_chain(root, &path, false).map_err(usage)?;
            let target = fs::read_link(&path).map_err(|error| {
                failed(format!("failed to read link {}: {error}", path.display()))
            })?;
            std::os::unix::fs::symlink(&target, &dest).map_err(|error| {
                failed(format!("failed to copy link {}: {error}", path.display()))
            })?;
        } else if file_type.is_dir() {
            fs::create_dir(&dest)
                .map_err(|error| failed(format!("failed to create {}: {error}", dest.display())))?;
            set_mode(&dest, 0o700)?;
            copy_children(root, dst_root, &path, skip_git, budget)?;
        } else if file_type.is_file() {
            reject_file_metadata(&path, &meta)?;
            budget.bytes += meta.len();
            if budget.bytes > trust::MAX_TREE_BYTES {
                return Err(usage(format!(
                    "plugin tree is larger than {} bytes",
                    trust::MAX_TREE_BYTES
                )));
            }
            fs::copy(&path, &dest)
                .map_err(|error| failed(format!("failed to copy {}: {error}", path.display())))?;
            let mode = {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    meta.permissions().mode() & 0o777
                }
                #[cfg(not(unix))]
                {
                    0o644
                }
            };
            set_mode(&dest, mode)?;
        } else {
            return Err(usage(special_file_message(&path, &file_type)));
        }
    }
    Ok(())
}

fn reject_file_metadata(path: &Path, meta: &fs::Metadata) -> Result<(), PluginError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if meta.nlink() > 1 {
            return Err(usage(format!("refusing hardlink {}", path.display())));
        }
        if meta.permissions().mode() & 0o6000 != 0 {
            return Err(usage(format!(
                "refusing setuid/setgid file {}",
                path.display()
            )));
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (path, meta);
        return Err(usage("plugins are supported on Linux only"));
    }
    Ok(())
}

fn special_file_message(path: &Path, file_type: &std::fs::FileType) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        if file_type.is_fifo() {
            return format!("refusing fifo {}", path.display());
        }
        if file_type.is_socket() {
            return format!("refusing socket {}", path.display());
        }
        if file_type.is_block_device() || file_type.is_char_device() {
            return format!("refusing device file {}", path.display());
        }
    }
    let _ = file_type;
    format!("unsupported file type at {}", path.display())
}

fn symlink_chain(root: &Path, start: &Path, require_target: bool) -> Result<(), String> {
    let root_canon = root
        .canonicalize()
        .map_err(|error| format!("failed to resolve {}: {error}", root.display()))?;
    let mut current = start.to_path_buf();
    for _ in 0..32 {
        let meta = match fs::symlink_metadata(&current) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if require_target {
                    return Err(format!(
                        "is missing or resolves outside the plugin tree ({})",
                        current.display()
                    ));
                }
                return Ok(());
            }
            Err(error) => {
                return Err(format!("cannot stat {}: {error}", current.display()));
            }
        };
        if !meta.file_type().is_symlink() {
            let canon = current
                .canonicalize()
                .map_err(|error| format!("cannot resolve {}: {error}", current.display()))?;
            if canon.starts_with(&root_canon) {
                return Ok(());
            }
            return Err("resolves outside the plugin tree".to_owned());
        }
        let target = fs::read_link(&current)
            .map_err(|error| format!("cannot read symlink {}: {error}", current.display()))?;
        if trust::symlink_escapes(root, &current, &target) {
            return Err(format!(
                "symlink {} resolves outside the plugin tree",
                current.display()
            ));
        }
        current = if target.is_absolute() {
            target
        } else {
            current.parent().unwrap_or(root).join(target)
        };
    }
    Err("symlink chain is too long".to_owned())
}

fn reject_tarball_listing(archive: &Path) -> Result<(), PluginError> {
    let output = run_tar(&["-tvf".to_owned(), archive.display().to_string()])?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if let Err(error) = audit_tar_listing(&stdout, &stderr) {
        return Err(usage(error));
    }
    if !output.status.success() {
        return Err(failed(format!(
            "tar listing failed: {}",
            output_tail(&output.stderr)
        )));
    }
    Ok(())
}

fn extract_tarball(archive: &Path, dest: &Path) -> Result<(), PluginError> {
    let output = run_tar(&[
        "-x".to_owned(),
        "-f".to_owned(),
        archive.display().to_string(),
        "-C".to_owned(),
        dest.display().to_string(),
        "--no-same-owner".to_owned(),
    ])?;
    if !output.status.success() {
        return Err(failed(format!(
            "tar extract failed: {}",
            output_tail(&output.stderr)
        )));
    }
    Ok(())
}

fn run_tar(args: &[String]) -> Result<std::process::Output, PluginError> {
    let mut cmd = Command::new("tar");
    cmd.args(args)
        .env_clear()
        .env("LC_ALL", "C")
        .stdin(Stdio::null());
    if let Some(path) = std::env::var_os("PATH") {
        cmd.env("PATH", path);
    }
    cmd.output()
        .map_err(|error| failed(format!("tar: {error}")))
}

fn audit_tar_listing(stdout: &str, stderr: &str) -> Result<(), String> {
    if stdout.len() > MAX_LISTING_BYTES {
        return Err("tarball listing is too large".to_owned());
    }
    if stderr.contains("Removing leading") {
        if stderr.contains("..") || stdout.contains("..") {
            return Err("tarball entry contains '..'".to_owned());
        }
        return Err("tarball entry is an absolute path".to_owned());
    }
    if stdout.trim().is_empty() {
        return Err("tarball is empty".to_owned());
    }
    let mut files = 0usize;
    let mut bytes = 0u64;
    for line in stdout.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let member = parse_tar_verbose_line(line)?;
        let name = normalize_member(&member.name);
        if name.is_empty() || name == "." {
            continue;
        }
        if let Some(problem) = member_problem(name) {
            return Err(problem);
        }
        files += 1;
        if files > trust::MAX_TREE_FILES {
            return Err(format!(
                "tarball has more than {} entries",
                trust::MAX_TREE_FILES
            ));
        }
        match member.kind {
            TarKind::File => {
                if mode_has_setid(&member.mode) {
                    return Err(format!("tarball entry {name} has setuid/setgid bits"));
                }
                bytes = bytes.saturating_add(member.size);
                if bytes > trust::MAX_TREE_BYTES {
                    return Err(format!(
                        "tarball is larger than {} bytes",
                        trust::MAX_TREE_BYTES
                    ));
                }
            }
            TarKind::Dir => {}
            TarKind::Symlink(target) => {
                if listing_symlink_escapes(name, &target) {
                    return Err(format!(
                        "tarball symlink {name} resolves outside the plugin tree"
                    ));
                }
            }
            TarKind::Hardlink => {
                return Err(format!("tarball entry {name} is a hardlink"));
            }
            TarKind::Fifo => return Err(format!("tarball entry {name} is a fifo")),
            TarKind::Socket => return Err(format!("tarball entry {name} is a socket")),
            TarKind::Device => return Err(format!("tarball entry {name} is a device file")),
            TarKind::Other(kind) => {
                return Err(format!(
                    "tarball entry {name} has unsupported type '{kind}'"
                ));
            }
        }
    }
    if files == 0 {
        return Err("tarball is empty".to_owned());
    }
    Ok(())
}

struct TarMember {
    kind: TarKind,
    mode: String,
    size: u64,
    name: String,
}

enum TarKind {
    File,
    Dir,
    Symlink(String),
    Hardlink,
    Fifo,
    Socket,
    Device,
    Other(char),
}

fn parse_tar_verbose_line(line: &str) -> Result<TarMember, String> {
    let line = line.trim_end();
    if line.len() < 10 {
        return Err(format!(
            "unrecognized tar listing line: {}",
            clip_line(line)
        ));
    }
    let type_char = line.as_bytes()[0] as char;
    let mode = line[1..10].to_owned();
    let after_size = skip_owner_and_size(&line[10..])
        .ok_or_else(|| format!("unrecognized tar listing line: {}", clip_line(line)))?;
    let rest = take_date(after_size)
        .map_err(|_| format!("unrecognized tar listing line: {}", clip_line(line)))?;
    let name_field = rest.trim_start();
    if name_field.is_empty() {
        return Err(format!(
            "unrecognized tar listing line: {}",
            clip_line(line)
        ));
    }
    let (name, kind) = match type_char {
        '-' => (name_field.to_owned(), TarKind::File),
        'd' => (name_field.to_owned(), TarKind::Dir),
        'l' => {
            let Some((name, target)) = name_field.split_once(" -> ") else {
                return Err(format!(
                    "tarball symlink listing has no target: {}",
                    clip_line(line)
                ));
            };
            if target.is_empty() {
                return Err(format!("tarball symlink {name} has an empty target"));
            }
            (name.to_owned(), TarKind::Symlink(target.to_owned()))
        }
        'h' => {
            let name = name_field
                .split_once(" link to ")
                .map(|(name, _)| name)
                .unwrap_or(name_field);
            (name.to_owned(), TarKind::Hardlink)
        }
        'p' => (name_field.to_owned(), TarKind::Fifo),
        's' => (name_field.to_owned(), TarKind::Socket),
        'b' | 'c' => (name_field.to_owned(), TarKind::Device),
        other => (name_field.to_owned(), TarKind::Other(other)),
    };
    let size = tar_size(line)?;
    Ok(TarMember {
        kind,
        mode,
        size,
        name,
    })
}

fn tar_size(line: &str) -> Result<u64, String> {
    let rest = line[10..].trim_start();
    let mut tokens = rest.split_whitespace();
    let _owner = tokens.next();
    let Some(size) = tokens.next() else {
        return Err(format!(
            "unrecognized tar listing line: {}",
            clip_line(line)
        ));
    };
    size.parse::<u64>()
        .map_err(|_| format!("unrecognized tar listing line: {}", clip_line(line)))
}

fn skip_owner_and_size(input: &str) -> Option<&str> {
    let (_owner, rest) = take_token(input)?;
    let (_size, rest) = take_token(rest)?;
    Some(rest)
}

fn take_date(input: &str) -> Result<&str, ()> {
    let (first, rest) = take_token(input).ok_or(())?;
    let (_second, rest) = take_token(rest).ok_or(())?;
    if first.len() == 10 && first.as_bytes().get(4) == Some(&b'-') {
        return Ok(rest);
    }
    let (_third, rest) = take_token(rest).ok_or(())?;
    Ok(rest)
}

fn take_token(input: &str) -> Option<(&str, &str)> {
    let input = input.trim_start();
    if input.is_empty() {
        return None;
    }
    let end = input
        .find(|ch: char| ch.is_whitespace())
        .unwrap_or(input.len());
    Some((&input[..end], &input[end..]))
}

fn normalize_member(name: &str) -> &str {
    let trimmed = name.trim_end_matches('/');
    trimmed.strip_prefix("./").unwrap_or(trimmed)
}

fn member_problem(name: &str) -> Option<String> {
    if name.contains('\0') {
        return Some(format!("tarball entry {name} is invalid"));
    }
    let path = Path::new(name);
    if path.is_absolute() {
        return Some(format!("tarball entry {name} is an absolute path"));
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir | Component::Prefix(_)))
    {
        return Some(format!("tarball entry {name} contains '..'"));
    }
    None
}

fn listing_symlink_escapes(name: &str, target: &str) -> bool {
    if target.contains('\0') {
        return true;
    }
    let root = Path::new("/plugin-root");
    let rel = if name.is_empty() { "." } else { name };
    let link = root.join(rel);
    trust::symlink_escapes(root, &link, Path::new(target))
}

fn mode_has_setid(mode: &str) -> bool {
    let bytes = mode.as_bytes();
    bytes.len() == 9
        && (bytes[2] == b's' || bytes[2] == b'S' || bytes[5] == b's' || bytes[5] == b'S')
}

fn clip_line(line: &str) -> String {
    let mut clipped: String = line.chars().take(180).collect();
    if line.chars().count() > 180 {
        clipped.push_str("...");
    }
    clipped
}

fn normalize_sha256(hex: &str) -> Result<String, PluginError> {
    let hex = hex.trim().to_ascii_lowercase();
    if hex.len() != 64 || !hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Err(usage("--sha256 must be 64 hex characters"));
    }
    Ok(hex)
}

#[derive(Serialize, Deserialize)]
struct OriginFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    plugins: BTreeMap<String, String>,
}

fn origins_path(state_dir: &Path) -> PathBuf {
    state_dir.join("plugin-origins.json")
}

pub(super) fn recorded_origins(state_dir: &Path) -> BTreeMap<String, String> {
    let Ok(bytes) = fs::read(origins_path(state_dir)) else {
        return BTreeMap::new();
    };
    serde_json::from_slice::<OriginFile>(&bytes)
        .map(|file| file.plugins)
        .unwrap_or_default()
}

fn write_origin(state_dir: &Path, name: &str, origin: &str) -> Result<Option<String>, PluginError> {
    fs::create_dir_all(state_dir)
        .map_err(|error| failed(format!("failed to create {}: {error}", state_dir.display())))?;
    let path = origins_path(state_dir);
    let mut file = if path.exists() {
        let bytes = fs::read(&path)
            .map_err(|error| failed(format!("failed to read {}: {error}", path.display())))?;
        serde_json::from_slice::<OriginFile>(&bytes)
            .map_err(|error| failed(format!("plugin-origins.json is not valid JSON: {error}")))?
    } else {
        OriginFile {
            version: 1,
            plugins: BTreeMap::new(),
        }
    };
    file.version = 1;
    let previous = file.plugins.insert(name.to_owned(), origin.to_owned());
    let mut bytes = serde_json::to_vec_pretty(&file)
        .map_err(|error| failed(format!("failed to encode plugin origins: {error}")))?;
    if !bytes.ends_with(b"\n") {
        bytes.push(b'\n');
    }
    write_private(&path, &bytes)?;
    Ok(previous)
}

fn restore_origin(state_dir: &Path, name: &str, previous: Option<String>) {
    if let Some(previous) = previous {
        let _ = write_origin(state_dir, name, &previous);
    } else {
        let _ = remove_origin_entry(state_dir, name);
    }
}

fn remove_origin_entry(state_dir: &Path, name: &str) -> Result<(), PluginError> {
    let path = origins_path(state_dir);
    if !path.exists() {
        return Ok(());
    }
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            return Err(failed(format!(
                "failed to read {}: {error}",
                path.display()
            )));
        }
    };
    let mut file: OriginFile = match serde_json::from_slice(&bytes) {
        Ok(file) => file,
        Err(_) => return Ok(()),
    };
    if file.plugins.remove(name).is_none() {
        return Ok(());
    }
    file.version = 1;
    let mut encoded = serde_json::to_vec_pretty(&file)
        .map_err(|error| failed(format!("failed to encode plugin origins: {error}")))?;
    if !encoded.ends_with(b"\n") {
        encoded.push(b'\n');
    }
    write_private(&path, &encoded)
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<(), PluginError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|error| failed(format!("failed to create {}: {error}", parent.display())))?;
    let temp = parent.join(format!(
        ".dmuxai-origin.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let result = (|| -> Result<(), PluginError> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&temp)
            .map_err(|error| failed(format!("failed to create {}: {error}", temp.display())))?;
        file.write_all(bytes)
            .map_err(|error| failed(format!("failed to write {}: {error}", temp.display())))?;
        file.sync_all()
            .map_err(|error| failed(format!("failed to sync {}: {error}", temp.display())))?;
        drop(file);
        fs::rename(&temp, path)
            .map_err(|error| failed(format!("failed to replace {}: {error}", path.display())))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn trust_contains(state_dir: &Path, name: &str) -> bool {
    let Ok(bytes) = fs::read(state_dir.join(trust::TRUST_FILE)) else {
        return false;
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return false;
    };
    value
        .get("plugins")
        .and_then(|plugins| plugins.get(name))
        .is_some()
}

fn config_contains(path: &Path, name: &str) -> bool {
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    let header = format!("[plugins.{name}]");
    text.lines().any(|line| {
        let code = line.split('#').next().unwrap_or(line).trim();
        code == header
    })
}

fn remove_plugin_path(path: &Path) -> Result<(), PluginError> {
    let meta = fs::symlink_metadata(path)
        .map_err(|error| failed(format!("failed to stat {}: {error}", path.display())))?;
    if meta.file_type().is_symlink() || meta.is_file() {
        fs::remove_file(path)
            .map_err(|error| failed(format!("failed to remove {}: {error}", path.display())))
    } else {
        fs::remove_dir_all(path)
            .map_err(|error| failed(format!("failed to remove {}: {error}", path.display())))
    }
}

fn set_mode(path: &Path, mode: u32) -> Result<(), PluginError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)
            .map_err(|error| failed(format!("failed to stat {}: {error}", path.display())))?
            .permissions();
        perms.set_mode(mode);
        fs::set_permissions(path, perms).map_err(|error| {
            failed(format!(
                "failed to set permissions on {}: {error}",
                path.display()
            ))
        })?;
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
    }
    Ok(())
}

struct DirGuard(Option<PathBuf>);

impl DirGuard {
    fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }
}

impl Drop for DirGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take()
            && let Ok(meta) = fs::symlink_metadata(&path)
        {
            if meta.file_type().is_symlink() || meta.is_file() {
                let _ = fs::remove_file(&path);
            } else {
                let _ = fs::remove_dir_all(&path);
            }
        }
    }
}

fn output_tail(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim();
    if text.chars().count() > 2000 {
        text.chars().skip(text.chars().count() - 2000).collect()
    } else {
        text.to_owned()
    }
}

fn usage(message: impl Into<String>) -> PluginError {
    PluginError::usage(message)
}

fn failed(message: impl Into<String>) -> PluginError {
    PluginError::failed(message)
}

/// Git URL install (FR-4548, FR-4508). Kept separate from path and tarball copy.
fn install_from_git(
    env: &PluginEnv,
    url: &str,
    options: &InstallOptions,
    prompt: &mut TrustPrompt<'_>,
) -> Result<InstallReport, PluginError> {
    if options.sha256.is_some() {
        return Err(usage("--sha256 applies to a tarball"));
    }
    let parent = env.state_dir.join("plugin-clones");
    fs::create_dir_all(&parent)
        .map_err(|error| failed(format!("failed to create {}: {error}", parent.display())))?;
    let dest = parent.join(format!("{}-{}", std::process::id(), uuid::Uuid::new_v4()));
    let args = git_clone_args(url, options.rev.as_deref(), &dest).map_err(usage)?;
    let output = run_git(&args)?;
    let guard = DirGuard::new(dest.clone());
    if !output.status.success() {
        return Err(failed(format!(
            "git clone failed: {}",
            output_tail(&output.stderr)
        )));
    }
    let commit = read_commit(&dest)?;
    let origin = git_origin(url, &commit);
    let content = content_root(&dest)?;
    let hint = wrapper_hint(&content, &dest);
    let report = stage_and_commit(
        env,
        &content,
        &origin,
        hint.as_deref(),
        options,
        prompt,
        true,
    )?;
    drop(guard);
    Ok(report)
}

fn read_commit(dest: &Path) -> Result<String, PluginError> {
    let output = run_git(&git_rev_parse_args(dest))?;
    if !output.status.success() {
        return Err(failed(format!(
            "git rev-parse failed: {}",
            output_tail(&output.stderr)
        )));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let commit = text.lines().next().unwrap_or("").trim();
    if (commit.len() == 40 || commit.len() == 64) && commit.chars().all(|ch| ch.is_ascii_hexdigit())
    {
        Ok(commit.to_ascii_lowercase())
    } else {
        Err(failed("git did not report a commit hash"))
    }
}

fn git_rev_parse_args(dest: &Path) -> Vec<String> {
    vec![
        "-c".to_owned(),
        "core.hooksPath=/dev/null".to_owned(),
        "-C".to_owned(),
        dest.display().to_string(),
        "rev-parse".to_owned(),
        "HEAD".to_owned(),
    ]
}

fn run_git(args: &[String]) -> Result<std::process::Output, PluginError> {
    let mut cmd = Command::new("git");
    cmd.args(args)
        .env_clear()
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null());
    if let Some(path) = std::env::var_os("PATH") {
        cmd.env("PATH", path);
    }
    if let Some(home) = std::env::var_os("HOME") {
        cmd.env("HOME", home);
    }
    cmd.output()
        .map_err(|error| failed(format!("git: {error}")))
}

pub fn git_origin(url: &str, commit: &str) -> String {
    format!("git:{url}@{commit}")
}

pub fn validate_git_url(url: &str) -> Result<(), String> {
    if url.is_empty() || url.chars().any(|ch| ch.is_whitespace() || ch == '\0') {
        return Err("git URL is empty or contains whitespace".to_owned());
    }
    if url.starts_with('-') {
        return Err("git URL must not start with '-'".to_owned());
    }
    let lower = url.to_ascii_lowercase();
    if lower.contains("ext::") {
        return Err("git URL scheme ext:: is not allowed".to_owned());
    }
    if lower.starts_with("file://") {
        return Err("git URL scheme file:// is not allowed".to_owned());
    }
    if lower.starts_with("https://") || lower.starts_with("ssh://") {
        return Ok(());
    }
    if is_scp_form(url) {
        return Ok(());
    }
    Err("git URL must be https://, ssh://, or scp form".to_owned())
}

fn looks_like_git(source: &str) -> bool {
    if source.starts_with('-') {
        return true;
    }
    let lower = source.to_ascii_lowercase();
    if lower.contains("://") || lower.contains("ext::") {
        return true;
    }
    is_scp_form(source)
}

fn is_scp_form(url: &str) -> bool {
    if url.contains("://") || url.contains('\\') {
        return false;
    }
    let Some((host, path)) = url.split_once(':') else {
        return false;
    };
    if host.is_empty() || path.is_empty() || host.contains('/') {
        return false;
    }
    let host_only = host.rsplit_once('@').map(|(_, host)| host).unwrap_or(host);
    !host_only.is_empty()
        && !host_only.starts_with('-')
        && !host_only.contains(':')
        && host_only.chars().all(|ch| !ch.is_whitespace())
}

fn validate_rev(rev: &str) -> Result<(), String> {
    if rev.is_empty()
        || rev.starts_with('-')
        || rev.contains("..")
        || rev.chars().any(|ch| ch.is_whitespace() || ch == '\0')
    {
        return Err("--rev must be a branch, tag, or commit without a leading '-'".to_owned());
    }
    Ok(())
}

/// Argv for `git clone`. The URL is a single argument after `--`.
pub fn git_clone_args(url: &str, rev: Option<&str>, dest: &Path) -> Result<Vec<String>, String> {
    validate_git_url(url)?;
    if let Some(rev) = rev {
        validate_rev(rev)?;
    }
    let mut args = vec![
        "-c".to_owned(),
        "core.hooksPath=/dev/null".to_owned(),
        "-c".to_owned(),
        "protocol.allow=never".to_owned(),
        "-c".to_owned(),
        "protocol.https.allow=always".to_owned(),
        "-c".to_owned(),
        "protocol.ssh.allow=always".to_owned(),
        "clone".to_owned(),
        "--depth".to_owned(),
        "1".to_owned(),
        "--no-recurse-submodules".to_owned(),
    ];
    if let Some(rev) = rev {
        args.push("--branch".to_owned());
        args.push(rev.to_owned());
    }
    args.push("--".to_owned());
    args.push(url.to_owned());
    args.push(dest.display().to_string());
    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    // TC-4508
    #[test]
    fn tc_4508_git_argv_and_urls() {
        let dest = Path::new("/tmp/plugin-checkout");
        let url = "https://example.com/plugin.git";
        let args = git_clone_args(url, Some("main"), dest).unwrap();
        assert_eq!(
            args,
            vec![
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "protocol.allow=never",
                "-c",
                "protocol.https.allow=always",
                "-c",
                "protocol.ssh.allow=always",
                "clone",
                "--depth",
                "1",
                "--no-recurse-submodules",
                "--branch",
                "main",
                "--",
                url,
                "/tmp/plugin-checkout",
            ]
        );
        let plain = git_clone_args(url, None, dest).unwrap();
        let dash = plain.iter().position(|arg| arg == "--").unwrap();
        assert_eq!(plain[dash + 1], url);
        assert!(!plain.iter().any(|arg| arg == "--branch"));
        assert!(validate_git_url("ssh://git@github.com/acme/plugin.git").is_ok());
        assert!(validate_git_url("git@github.com:acme/plugin.git").is_ok());
        assert!(validate_git_url("-https://example.com/plugin.git").is_err());
        assert!(validate_git_url("file:///tmp/repo.git").is_err());
        assert!(validate_git_url("ext::sh -c true").is_err());
        assert!(validate_git_url("http://example.com/a.git").is_err());
        assert!(validate_git_url("git://example.com/a.git").is_err());
        assert!(git_clone_args(url, Some("--evil"), dest).is_err());
        let commit = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(git_origin(url, commit), format!("git:{url}@{commit}"));
    }

    // TC-4508
    #[test]
    fn tc_4508_tar_listing_rules() {
        let good = "\
-rw-r--r-- 0/0 10 1970-01-01 09:00 plugin.toml
-rwxr-xr-x 0/0 20 1970-01-01 09:00 bin
";
        assert!(audit_tar_listing(good, "").is_ok(), "{good}");
        let dotdot = "-rw-r--r-- 0/0 1 1970-01-01 09:00 ../evil\n";
        let err = audit_tar_listing(dotdot, "tar: Removing leading `../' from member names\n");
        assert!(err.unwrap_err().contains(".."));
        let absolute = "-rw-r--r-- 0/0 1 1970-01-01 09:00 /tmp/evil\n";
        let err = audit_tar_listing(absolute, "tar: Removing leading `/' from member names\n");
        assert!(err.unwrap_err().contains("absolute"));
        let link = "lrwxrwxrwx 0/0 0 1970-01-01 09:00 link -> ../outside\n";
        assert!(audit_tar_listing(link, "").unwrap_err().contains("outside"));
        let hard = "hrw-r--r-- 0/0 0 1970-01-01 09:00 file link to ./other\n";
        assert!(
            audit_tar_listing(hard, "")
                .unwrap_err()
                .contains("hardlink")
        );
        let fifo = "prw-r--r-- 0/0 0 1970-01-01 09:00 fifo\n";
        assert!(audit_tar_listing(fifo, "").unwrap_err().contains("fifo"));
        let socket = "srw-r--r-- 0/0 0 1970-01-01 09:00 sock\n";
        assert!(
            audit_tar_listing(socket, "")
                .unwrap_err()
                .contains("socket")
        );
        let device = "brw-r--r-- 0/0 0 1970-01-01 09:00 dev\n";
        assert!(
            audit_tar_listing(device, "")
                .unwrap_err()
                .contains("device")
        );
        let suid = "-rwsr-xr-x 0/0 2 1970-01-01 09:00 suid\n";
        assert!(audit_tar_listing(suid, "").unwrap_err().contains("setuid"));
        let huge = format!(
            "-rw-r--r-- 0/0 {} 1970-01-01 09:00 big\n",
            trust::MAX_TREE_BYTES + 1
        );
        assert!(audit_tar_listing(&huge, "").unwrap_err().contains("larger"));
        let mut many = String::new();
        for index in 0..=trust::MAX_TREE_FILES {
            many.push_str(&format!("-rw-r--r-- 0/0 1 1970-01-01 09:00 f{index}\n"));
        }
        assert!(audit_tar_listing(&many, "").unwrap_err().contains("4096"));
    }
}
