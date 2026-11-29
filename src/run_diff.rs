//! Per-run git diff artifact capture (SPEC-run-diff-artifact FR-4300..FR-4303, NFR-4300).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::process::{apply_child_cwd, apply_child_env_policy};
use crate::run_journal::{JournalStore, mask_sensitive_tokens};

/// Maximum bytes written to `diff.patch`.
pub const PATCH_MAX_BYTES: usize = 2 * 1024 * 1024;

/// Maximum file rows stored in the manifest `file_list`.
pub const FILE_LIST_MAX: usize = 500;

/// Maximum patch bytes returned by MCP `include_patch`.
pub const MCP_PATCH_MAX_BYTES: usize = 256 * 1024;

/// Default wall-clock timeout per git subprocess.
pub const GIT_CMD_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(any(test, feature = "test-fixtures"))]
pub static GIT_CMD_TIMEOUT_OVERRIDE: std::sync::Mutex<Option<Duration>> =
    std::sync::Mutex::new(None);

fn effective_git_timeout(opts: &GitCaptureOptions) -> Duration {
    if let Some(t) = opts.cmd_timeout {
        return t;
    }
    #[cfg(any(test, feature = "test-fixtures"))]
    if let Ok(guard) = GIT_CMD_TIMEOUT_OVERRIDE.lock()
        && let Some(t) = *guard
    {
        return t;
    }
    GIT_CMD_TIMEOUT
}

/// Options for git capture (test hooks may shorten timeouts).
#[derive(Debug, Clone, Copy, Default)]
pub struct GitCaptureOptions {
    pub cmd_timeout: Option<Duration>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiffFileEntry {
    pub path: String,
    pub status: String,
    pub insertions: u32,
    pub deletions: u32,
    #[serde(default)]
    pub binary: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RunDiff {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_head: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_tree: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_tree: Option<String>,
    #[serde(default)]
    pub files: u32,
    #[serde(default)]
    pub insertions: u32,
    #[serde(default)]
    pub deletions: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub file_list: Vec<DiffFileEntry>,
    #[serde(default)]
    pub file_list_truncated: bool,
    #[serde(default)]
    pub patch_bytes: u64,
    #[serde(default)]
    pub patch_truncated: bool,
    #[serde(default)]
    pub masked_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub concurrent_active_runs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug)]
enum GitRunError {
    Timeout,
    Failed(String),
}

fn is_git_worktree(workspace: &Path, opts: &GitCaptureOptions) -> Result<bool, GitRunError> {
    match run_git(
        workspace,
        &[],
        &["rev-parse", "--is-inside-work-tree"],
        opts,
    ) {
        Ok(out) => Ok(out.trim() == "true"),
        Err(GitRunError::Failed(e)) if e.contains("not a git repository") => Ok(false),
        Err(other) => Err(other),
    }
}

fn run_git(
    workspace: &Path,
    extra_env: &[(&str, &str)],
    args: &[&str],
    opts: &GitCaptureOptions,
) -> Result<String, GitRunError> {
    let timeout = effective_git_timeout(opts);
    #[cfg(any(test, feature = "test-fixtures"))]
    if let Ok(ms) = std::env::var("DMUXAI_TEST_GIT_DELAY_MS")
        && let Ok(ms) = ms.parse::<u64>()
        && ms > 0
    {
        std::thread::sleep(Duration::from_millis(ms));
    }
    let mut cmd = Command::new("git");
    apply_child_env_policy(&mut cmd);
    apply_child_cwd(&mut cmd, workspace);
    for (key, value) in extra_env {
        cmd.env(key, value);
    }
    cmd.args(args);
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| GitRunError::Failed(e.to_string()))?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut out_buf = Vec::new();
                let mut err_buf = Vec::new();
                if let Some(mut stdout) = child.stdout.take() {
                    let _ = io::Read::read_to_end(&mut stdout, &mut out_buf);
                }
                if let Some(mut stderr) = child.stderr.take() {
                    let _ = io::Read::read_to_end(&mut stderr, &mut err_buf);
                }
                if status.success() {
                    return String::from_utf8(out_buf)
                        .map_err(|e| GitRunError::Failed(e.to_string()));
                }
                let msg = String::from_utf8_lossy(&err_buf).trim().to_string();
                return Err(GitRunError::Failed(if msg.is_empty() {
                    format!("git {} failed ({})", args.join(" "), status)
                } else {
                    msg
                }));
            }
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(GitRunError::Timeout);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(GitRunError::Failed(e.to_string())),
        }
    }
}

fn resolve_index_path(workspace: &Path, opts: &GitCaptureOptions) -> Result<PathBuf, GitRunError> {
    let rel = run_git(workspace, &[], &["rev-parse", "--git-path", "index"], opts)?;
    let path = PathBuf::from(rel.trim());
    if path.is_absolute() {
        Ok(path)
    } else {
        Ok(workspace.join(path))
    }
}

fn repo_toplevel(workspace: &Path, opts: &GitCaptureOptions) -> Result<PathBuf, GitRunError> {
    let out = run_git(workspace, &[], &["rev-parse", "--show-toplevel"], opts)?;
    Ok(PathBuf::from(out.trim()))
}

fn resolve_git_dir(workspace: &Path, opts: &GitCaptureOptions) -> Result<PathBuf, GitRunError> {
    let out = run_git(workspace, &[], &["rev-parse", "--git-dir"], opts)?;
    let path = PathBuf::from(out.trim());
    if path.is_absolute() {
        Ok(path)
    } else {
        Ok(workspace.join(path))
    }
}

struct TempIndexGuard(PathBuf);

impl Drop for TempIndexGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[cfg(unix)]
fn create_temp_index_at(path: &Path, source_index: Option<&Path>) -> Result<(), GitRunError> {
    use std::fs::OpenOptions;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(src) = source_index {
        fs::copy(src, path).map_err(|e| GitRunError::Failed(e.to_string()))?;
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)
            .map_err(|e| GitRunError::Failed(e.to_string()))?
            .permissions();
        perms.set_mode(0o600);
        fs::set_permissions(path, perms).map_err(|e| GitRunError::Failed(e.to_string()))?;
    } else {
        OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .map_err(|e| GitRunError::Failed(e.to_string()))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn create_temp_index_at(path: &Path, source_index: Option<&Path>) -> Result<(), GitRunError> {
    if let Some(src) = source_index {
        fs::copy(src, path).map_err(|e| GitRunError::Failed(e.to_string()))?;
    } else {
        fs::write(path, &[]).map_err(|e| GitRunError::Failed(e.to_string()))?;
    }
    Ok(())
}

fn snapshot_tree(workspace: &Path, opts: &GitCaptureOptions) -> Result<String, GitRunError> {
    let top = repo_toplevel(workspace, opts)?;
    let git_dir = resolve_git_dir(workspace, opts)?;
    let index_path = resolve_index_path(workspace, opts)?;
    let tmp_index = git_dir.join(format!(
        "dmuxai-index-{}.tmp",
        uuid::Uuid::new_v4().simple()
    ));
    let source = if index_path.is_file() {
        Some(index_path.as_path())
    } else {
        None
    };
    create_temp_index_at(&tmp_index, source)?;
    let _guard = TempIndexGuard(tmp_index.clone());
    let index_key = tmp_index.to_string_lossy();
    let env = [("GIT_INDEX_FILE", index_key.as_ref())];
    if source.is_none() {
        run_git(workspace, &env, &["read-tree", "--empty"], opts)?;
    }
    let add_res = run_git(&top, &env, &["add", "-A"], opts);
    let write_res = add_res.and_then(|_| run_git(&top, &env, &["write-tree"], opts));
    write_res.map(|s| s.trim().to_owned())
}

fn head_sha(workspace: &Path, opts: &GitCaptureOptions) -> Option<String> {
    run_git(workspace, &[], &["rev-parse", "HEAD"], opts)
        .ok()
        .map(|s| s.trim().to_owned())
}

fn skipped(reason: &str) -> RunDiff {
    RunDiff {
        skipped_reason: Some(reason.to_owned()),
        ..RunDiff::default()
    }
}

fn skipped_err(reason: &str, err: &str) -> RunDiff {
    RunDiff {
        skipped_reason: Some(reason.to_owned()),
        error: Some(
            mask_sensitive_tokens(err)
                .lines()
                .next()
                .unwrap_or(err)
                .to_owned(),
        ),
        ..RunDiff::default()
    }
}

/// Records `base_head` and `start_tree` before the agent runs.
pub fn capture_start(workspace: &Path, opts: &GitCaptureOptions) -> RunDiff {
    let started = Instant::now();
    let worktree = match is_git_worktree(workspace, opts) {
        Ok(true) => true,
        Ok(false) => return skipped("not_git"),
        Err(GitRunError::Timeout) => return skipped("timeout"),
        Err(GitRunError::Failed(e)) => return skipped_err("git_error", &e),
    };
    if !worktree {
        return skipped("not_git");
    }
    let base_head = head_sha(workspace, opts);
    match snapshot_tree(workspace, opts) {
        Ok(start_tree) => RunDiff {
            base_head,
            start_tree: Some(start_tree),
            captured_ms: Some(started.elapsed().as_millis() as u64),
            ..RunDiff::default()
        },
        Err(GitRunError::Timeout) => skipped("timeout"),
        Err(GitRunError::Failed(e)) => skipped_err("git_error", &e),
    }
}

#[derive(Debug, Clone)]
struct DiffStat {
    files: u32,
    insertions: u32,
    deletions: u32,
    file_list: Vec<DiffFileEntry>,
    file_list_truncated: bool,
}

fn parse_numstat_line(line: &str) -> Option<(u32, u32, String, bool)> {
    let mut parts = line.splitn(3, '\t');
    let ins_raw = parts.next()?;
    let del_raw = parts.next()?;
    let path = parts.next()?.to_owned();
    let binary = ins_raw == "-" && del_raw == "-";
    let ins = if binary { 0 } else { ins_raw.parse().ok()? };
    let del = if binary { 0 } else { del_raw.parse().ok()? };
    Some((ins, del, path, binary))
}

fn map_status(code: &str) -> &'static str {
    match code.chars().next().unwrap_or('?') {
        'A' => "added",
        'M' => "modified",
        'D' => "deleted",
        'R' => "renamed",
        'T' => "modified",
        _ => "modified",
    }
}

fn collect_diffstat(
    workspace: &Path,
    start: &str,
    end: &str,
    opts: &GitCaptureOptions,
) -> Result<DiffStat, GitRunError> {
    let numstat = run_git(
        workspace,
        &[],
        &["diff-tree", "--no-commit-id", "--numstat", "-r", start, end],
        opts,
    )?;
    let name_status = run_git(
        workspace,
        &[],
        &[
            "diff-tree",
            "--no-commit-id",
            "--name-status",
            "-M",
            "-r",
            start,
            end,
        ],
        opts,
    )?;
    let mut status_by_path: std::collections::BTreeMap<String, String> =
        std::collections::BTreeMap::new();
    for line in name_status.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        let code = cols.first().copied().unwrap_or("");
        let status = map_status(code).to_owned();
        let path = if code.starts_with('R') && cols.len() >= 3 {
            cols[2]
        } else if cols.len() >= 2 {
            cols[1]
        } else {
            continue;
        };
        status_by_path.insert(path.to_owned(), status);
    }
    let mut insertions = 0u32;
    let mut deletions = 0u32;
    let mut entries = Vec::new();
    for line in numstat.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let Some((ins, del, path, binary)) = parse_numstat_line(line) else {
            continue;
        };
        insertions = insertions.saturating_add(ins);
        deletions = deletions.saturating_add(del);
        let status = status_by_path
            .get(&path)
            .cloned()
            .unwrap_or_else(|| "modified".to_owned());
        entries.push(DiffFileEntry {
            path: mask_sensitive_tokens(&path),
            status,
            insertions: ins,
            deletions: del,
            binary,
        });
    }
    let files = entries.len() as u32;
    let file_list_truncated = entries.len() > FILE_LIST_MAX;
    if file_list_truncated {
        entries.truncate(FILE_LIST_MAX);
    }
    Ok(DiffStat {
        files,
        insertions,
        deletions,
        file_list: entries,
        file_list_truncated,
    })
}

fn truncate_patch_on_line_boundary(raw: &str, max_bytes: usize) -> (String, bool) {
    if raw.len() <= max_bytes {
        return (raw.to_owned(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    while end > 0 && raw.as_bytes()[end - 1] != b'\n' {
        end -= 1;
    }
    if end == 0 {
        end = max_bytes;
        while end > 0 && !raw.is_char_boundary(end) {
            end -= 1;
        }
    }
    (raw[..end].to_owned(), true)
}

fn count_masked_lines(before: &str, after: &str) -> u32 {
    let a: Vec<_> = before.lines().collect();
    let b: Vec<_> = after.lines().collect();
    let n = a.len().max(b.len());
    let mut count = 0u32;
    for i in 0..n {
        let left = a.get(i).copied().unwrap_or("");
        let right = b.get(i).copied().unwrap_or("");
        if left != right {
            count += 1;
        }
    }
    count
}

fn collect_patch(
    workspace: &Path,
    start: &str,
    end: &str,
    opts: &GitCaptureOptions,
) -> Result<(String, bool), GitRunError> {
    let raw = run_git(
        workspace,
        &[],
        &["diff", "--no-ext-diff", "--no-color", start, end],
        opts,
    )?;
    Ok(truncate_patch_on_line_boundary(&raw, PATCH_MAX_BYTES))
}

/// Finishes capture: end tree, diffstat, optional `diff.patch` on disk.
pub fn capture_finish(
    workspace: &Path,
    store: &JournalStore,
    run_id: &str,
    mut diff: RunDiff,
    concurrent_active_runs: u32,
    opts: &GitCaptureOptions,
) -> RunDiff {
    let started = Instant::now();
    diff.concurrent_active_runs = Some(concurrent_active_runs);
    let Some(start_tree) = diff.start_tree.clone() else {
        return diff;
    };
    if diff.skipped_reason.is_some() {
        return diff;
    }
    let end_tree = match snapshot_tree(workspace, opts) {
        Ok(t) => t,
        Err(GitRunError::Timeout) => {
            diff.skipped_reason = Some("timeout".to_owned());
            return diff;
        }
        Err(GitRunError::Failed(e)) => {
            diff.skipped_reason = Some("git_error".to_owned());
            diff.error = Some(
                mask_sensitive_tokens(e.lines().next().unwrap_or(&e))
                    .lines()
                    .next()
                    .unwrap_or(&e)
                    .to_owned(),
            );
            return diff;
        }
    };
    diff.end_tree = Some(end_tree.clone());
    if start_tree == end_tree {
        diff.files = 0;
        diff.insertions = 0;
        diff.deletions = 0;
        diff.file_list.clear();
        diff.captured_ms = Some(
            diff.captured_ms
                .unwrap_or(0)
                .saturating_add(started.elapsed().as_millis() as u64),
        );
        return diff;
    }
    let stat = match collect_diffstat(workspace, &start_tree, &end_tree, opts) {
        Ok(s) => s,
        Err(GitRunError::Timeout) => {
            diff.skipped_reason = Some("timeout".to_owned());
            return diff;
        }
        Err(GitRunError::Failed(e)) => {
            diff.skipped_reason = Some("git_error".to_owned());
            diff.error = Some(
                mask_sensitive_tokens(&e)
                    .lines()
                    .next()
                    .unwrap_or(&e)
                    .to_owned(),
            );
            return diff;
        }
    };
    diff.files = stat.files;
    diff.insertions = stat.insertions;
    diff.deletions = stat.deletions;
    diff.file_list = stat.file_list;
    diff.file_list_truncated = stat.file_list_truncated;

    let patch_result = match collect_patch(workspace, &start_tree, &end_tree, opts) {
        Ok(p) => p,
        Err(GitRunError::Timeout) => {
            diff.skipped_reason = Some("timeout".to_owned());
            return diff;
        }
        Err(GitRunError::Failed(e)) => {
            diff.skipped_reason = Some("git_error".to_owned());
            diff.error = Some(
                mask_sensitive_tokens(&e)
                    .lines()
                    .next()
                    .unwrap_or(&e)
                    .to_owned(),
            );
            return diff;
        }
    };
    let (patch_raw, patch_truncated) = patch_result;
    diff.patch_truncated = patch_truncated;
    let masked_patch = mask_sensitive_tokens(&patch_raw);
    diff.masked_count = count_masked_lines(&patch_raw, &masked_patch);
    diff.patch_bytes = masked_patch.len() as u64;
    if !masked_patch.is_empty()
        && let Err(e) = store.write_diff_patch(run_id, &masked_patch, false)
    {
        diff.skipped_reason = Some("git_error".to_owned());
        diff.error = Some(mask_sensitive_tokens(&e.to_string()));
        return diff;
    }
    diff.captured_ms = Some(
        diff.captured_ms
            .unwrap_or(0)
            .saturating_add(started.elapsed().as_millis() as u64),
    );
    diff
}

/// Counts other active manifests in the same runs store (excluding `run_id`).
pub fn count_concurrent_active_runs(store: &JournalStore, run_id: &str) -> u32 {
    let Ok(entries) = fs::read_dir(store.root()) else {
        return 0;
    };
    let mut count = 0u32;
    for entry in entries.flatten() {
        let name_os = entry.file_name();
        let Some(name) = name_os.to_str() else {
            continue;
        };
        if name == run_id || !crate::run_journal::valid_run_id(name) {
            continue;
        }
        if let Ok(m) = store.load(name)
            && (m.status == "active" || m.status == "running")
        {
            count += 1;
        }
    }
    count
}

const CHANGES_SHOW_MAX: usize = 50;

/// Text block for `dmuxai runs show` (FR-4305).
pub fn format_changes_block(diff: &Option<RunDiff>) -> String {
    let Some(diff) = diff else {
        return String::new();
    };
    if let Some(reason) = &diff.skipped_reason {
        return format!("Changes: skipped ({reason})\n");
    }
    if diff.start_tree.is_none() {
        return String::new();
    }
    if diff.files == 0 && diff.file_list.is_empty() {
        return "Changes: none\n".to_owned();
    }
    let mut out = format!(
        "Changes: {} files, +{} -{}\n",
        diff.files, diff.insertions, diff.deletions
    );
    for entry in diff.file_list.iter().take(CHANGES_SHOW_MAX) {
        out.push_str(&format!(
            "  {} {} +{} -{}\n",
            entry.status, entry.path, entry.insertions, entry.deletions
        ));
    }
    if diff.file_list.len() > CHANGES_SHOW_MAX {
        out.push_str(&format!(
            "  ... {} more\n",
            diff.file_list.len() - CHANGES_SHOW_MAX
        ));
    }
    if diff.masked_count > 0 {
        out.push_str("  (patch lines were redacted; stored patch may not apply cleanly)\n");
    }
    out
}

/// MCP/API patch payload cap with truncation flag.
pub fn patch_for_api(patch: &str) -> (String, bool) {
    if patch.len() <= MCP_PATCH_MAX_BYTES {
        return (patch.to_owned(), false);
    }
    let (truncated, flag) = truncate_patch_on_line_boundary(patch, MCP_PATCH_MAX_BYTES);
    (truncated, flag)
}

#[cfg(test)]
mod tests {
    use super::*;

    // TC-4302 / FR-4302: patch is capped on a line boundary at 2 MiB.
    #[test]
    fn tc_4302_patch_truncation_on_line_boundary() {
        let huge = "x".repeat(PATCH_MAX_BYTES + 10_000);
        let lines = format!("{huge}\n");
        let (truncated, flag) = truncate_patch_on_line_boundary(&lines, PATCH_MAX_BYTES);
        assert!(flag);
        assert!(truncated.len() <= PATCH_MAX_BYTES);
        assert!(truncated.ends_with('\n') || truncated.len() < lines.len());
    }
}
