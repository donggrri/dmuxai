//! Per-run git diff artifact capture (SPEC-run-diff-artifact FR-4300..FR-4303, NFR-4300).

use std::collections::HashSet;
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
    // Drain the pipes on other threads. Reading only after `try_wait` reports
    // exit deadlocks once git's output fills the pipe (a turn patch can).
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_handle = stdout.map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            io::Read::read_to_end(&mut pipe, &mut buf).map(|_| buf)
        })
    });
    let err_handle = stderr.map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            io::Read::read_to_end(&mut pipe, &mut buf).map(|_| buf)
        })
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(GitRunError::Timeout);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => break Err(GitRunError::Failed(e.to_string())),
        }
    };
    let out_buf = join_pipe(out_handle)?;
    let err_buf = join_pipe(err_handle)?;
    let status = status?;
    if status.success() {
        return String::from_utf8(out_buf).map_err(|e| GitRunError::Failed(e.to_string()));
    }
    let msg = String::from_utf8_lossy(&err_buf).trim().to_string();
    Err(GitRunError::Failed(if msg.is_empty() {
        format!("git {} failed ({})", args.join(" "), status)
    } else {
        msg
    }))
}

fn join_pipe(
    handle: Option<std::thread::JoinHandle<io::Result<Vec<u8>>>>,
) -> Result<Vec<u8>, GitRunError> {
    match handle {
        Some(handle) => handle
            .join()
            .unwrap_or_else(|_| Err(io::Error::other("git pipe reader panicked")))
            .map_err(|e| GitRunError::Failed(e.to_string())),
        None => Ok(Vec::new()),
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

/// Per-turn patch cap (FR-4802). Same byte budget as the MCP patch payload.
pub const TURN_PATCH_MAX_BYTES: usize = 256 * 1024;

/// One path in a turn diff (FR-4800, FR-4801).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnFileDiff {
    pub path: String,
    pub insertions: u32,
    pub deletions: u32,
    pub binary: bool,
}

/// Workspace-relative turn diff between two tree snapshots (FR-4800, FR-4802).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnDiff {
    pub files: Vec<TurnFileDiff>,
    pub patch: String,
    pub patch_truncated: bool,
}

/// Side-effect-free start (or end) tree id for a turn (FR-4800).
///
/// `None` when `workspace` is not a git work tree, or git errors or times out.
/// The real index, HEAD, refs and working tree are not modified.
pub fn turn_snapshot_tree(workspace: &Path) -> Option<String> {
    let opts = GitCaptureOptions::default();
    match is_git_worktree(workspace, &opts) {
        Ok(true) => snapshot_tree(workspace, &opts).ok(),
        _ => None,
    }
}

/// `git diff` between `start` and `end`, limited to `workspace` (FR-4800, FR-4802).
///
/// Paths are relative to `workspace` (`--relative` from that directory), so a
/// workspace that is a subdirectory of the repository excludes paths outside
/// it. The patch is masked, binary files contribute no text, and the result
/// is cut at 256 KiB on a line boundary. `None` on git error or timeout.
pub fn turn_diff(workspace: &Path, start: &str, end: &str) -> Option<TurnDiff> {
    if start.is_empty() || end.is_empty() {
        return None;
    }
    let opts = GitCaptureOptions::default();
    let numstat = run_git(
        workspace,
        &[],
        &[
            "diff-tree",
            "--no-commit-id",
            "--numstat",
            "-r",
            "--relative",
            start,
            end,
        ],
        &opts,
    )
    .ok()?;
    let mut files = Vec::new();
    let mut binary_paths = HashSet::new();
    for line in numstat.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let Some((ins, del, raw_path, binary)) = parse_numstat_line(line) else {
            continue;
        };
        let path = normalize_numstat_path(&raw_path);
        if path.is_empty() {
            continue;
        }
        if binary {
            binary_paths.insert(path.clone());
        }
        files.push(TurnFileDiff {
            path,
            insertions: ins,
            deletions: del,
            binary,
        });
    }
    let raw = run_git(
        workspace,
        &[],
        &[
            "diff",
            "--no-ext-diff",
            "--no-color",
            "--relative",
            start,
            end,
        ],
        &opts,
    )
    .ok()?;
    let stripped = strip_binary_sections(&raw, &binary_paths);
    let (capped, truncated_cap) = truncate_patch_on_line_boundary(&stripped, TURN_PATCH_MAX_BYTES);
    let masked = mask_sensitive_tokens(&capped);
    let (patch, truncated_mask) = if masked.len() > TURN_PATCH_MAX_BYTES {
        truncate_patch_on_line_boundary(&masked, TURN_PATCH_MAX_BYTES)
    } else {
        (masked, false)
    };
    Some(TurnDiff {
        files,
        patch,
        patch_truncated: truncated_cap || truncated_mask,
    })
}

fn normalize_numstat_path(path: &str) -> String {
    path.trim().trim_matches('"').to_owned()
}

fn strip_diff_prefix(token: &str) -> String {
    token
        .strip_prefix("a/")
        .or_else(|| token.strip_prefix("b/"))
        .unwrap_or(token)
        .to_owned()
}

fn take_git_token(input: &str) -> Option<(String, &str)> {
    let s = input.trim_start();
    if s.is_empty() {
        return None;
    }
    let bytes = s.as_bytes();
    if bytes[0] == b'"' {
        let mut out = String::new();
        let mut i = 1usize;
        while i < bytes.len() {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                out.push(bytes[i + 1] as char);
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                return Some((out, s[i + 1..].trim_start()));
            }
            out.push(bytes[i] as char);
            i += 1;
        }
        return None;
    }
    let end = s.find(char::is_whitespace).unwrap_or(s.len());
    Some((s[..end].to_owned(), s[end..].trim_start()))
}

pub(crate) fn diff_header_paths(line: &str) -> Option<(String, String)> {
    let line = line.trim_end_matches(['\n', '\r']);
    let rest = line.strip_prefix("diff --git ")?;
    let (left, rest) = take_git_token(rest)?;
    let (right, _) = take_git_token(rest)?;
    Some((strip_diff_prefix(&left), strip_diff_prefix(&right)))
}

fn strip_binary_sections(patch: &str, binary_paths: &HashSet<String>) -> String {
    if binary_paths.is_empty() || patch.is_empty() {
        return patch.to_owned();
    }
    let mut out = String::with_capacity(patch.len());
    let mut skip = false;
    for line in patch.split_inclusive('\n') {
        if line.starts_with("diff --git ") {
            skip = diff_header_paths(line).is_some_and(|(left, right)| {
                binary_paths.contains(&left) || binary_paths.contains(&right)
            });
        }
        if !skip {
            out.push_str(line);
        }
    }
    out
}

/// The `diff --git` section for `path`, from its header through the line before
/// the next file header (FR-4803).
pub(crate) fn patch_file_section(patch: &str, path: &str) -> Option<String> {
    if patch.is_empty() || path.is_empty() {
        return None;
    }
    let mut out = String::new();
    let mut active = false;
    let mut found = false;
    for line in patch.split_inclusive('\n') {
        if line.starts_with("diff --git ") {
            if active {
                break;
            }
            active =
                diff_header_paths(line).is_some_and(|(left, right)| left == path || right == path);
            if active {
                found = true;
            }
        }
        if active {
            out.push_str(line);
        }
    }
    found.then_some(out)
}

pub(crate) fn patch_section_is_tail(patch: &str, section: &str) -> bool {
    !section.is_empty() && patch.ends_with(section)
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

    fn git_ok() -> bool {
        Command::new("git")
            .arg("--version")
            .output()
            .map(|out| out.status.success())
            .unwrap_or(false)
    }

    fn git(dir: &Path, args: &[&str]) {
        let output = Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .unwrap_or_else(|err| panic!("spawn git {args:?}: {err}"));
        assert!(
            output.status.success(),
            "git {args:?} in {}: {}",
            dir.display(),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn init_repo(dir: &Path) {
        git(dir, &["init", "-q"]);
        git(dir, &["config", "user.name", "t"]);
        git(dir, &["config", "user.email", "t@example.com"]);
        git(dir, &["config", "commit.gpgsign", "false"]);
        git(dir, &["config", "core.autocrlf", "false"]);
    }

    fn commit_all(dir: &Path, message: &str) {
        git(dir, &["add", "."]);
        git(dir, &["commit", "-q", "-m", message]);
    }

    fn index_bytes(dir: &Path) -> Vec<u8> {
        let output = Command::new("git")
            .args(["rev-parse", "--git-path", "index"])
            .current_dir(dir)
            .output()
            .expect("git path");
        assert!(output.status.success());
        let rel = String::from_utf8(output.stdout).unwrap();
        let path = PathBuf::from(rel.trim());
        let path = if path.is_absolute() {
            path
        } else {
            dir.join(path)
        };
        fs::read(&path).unwrap_or_default()
    }

    fn head_and_status(dir: &Path) -> (String, String) {
        let head = Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(dir)
            .output()
            .expect("HEAD");
        let status = Command::new("git")
            .args(["status", "--porcelain"])
            .current_dir(dir)
            .output()
            .expect("status");
        assert!(head.status.success() && status.status.success());
        (
            String::from_utf8(head.stdout).unwrap(),
            String::from_utf8(status.stdout).unwrap(),
        )
    }

    // TC-4800 / FR-4800, FR-4801: turn counts exclude a pre-existing edit,
    // include an untracked file, and leave the real index, HEAD and status alone.
    #[test]
    fn tc_4800_turn_diff_counts_and_isolation() {
        if !git_ok() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        init_repo(root);
        fs::write(root.join("tracked.txt"), "one\n").unwrap();
        fs::write(root.join("pre.txt"), "old\n").unwrap();
        commit_all(root, "init");
        fs::write(root.join("pre.txt"), "old\nextra\n").unwrap();
        let index_at_start = index_bytes(root);
        let state_at_start = head_and_status(root);
        let start = turn_snapshot_tree(root).expect("start snapshot");
        assert_eq!(index_bytes(root), index_at_start);
        assert_eq!(head_and_status(root), state_at_start);

        fs::write(root.join("tracked.txt"), "two\nthree\n").unwrap();
        fs::write(root.join("notes.md"), "a\nb\nc\n").unwrap();
        let index_before = index_bytes(root);
        let state_before = head_and_status(root);
        let end = turn_snapshot_tree(root).expect("end snapshot");
        let diff = turn_diff(root, &start, &end).expect("turn diff");
        assert_eq!(index_bytes(root), index_before, "real index bytes changed");
        assert_eq!(
            head_and_status(root),
            state_before,
            "HEAD or status changed"
        );

        let by: std::collections::HashMap<&str, &TurnFileDiff> = diff
            .files
            .iter()
            .map(|file| (file.path.as_str(), file))
            .collect();
        assert!(
            !by.contains_key("pre.txt"),
            "pre-existing edit counted: {:?}",
            diff.files
        );
        assert_eq!(by["tracked.txt"].insertions, 2);
        assert_eq!(by["tracked.txt"].deletions, 1);
        assert!(!by["tracked.txt"].binary);
        assert_eq!(by["notes.md"].insertions, 3);
        assert_eq!(by["notes.md"].deletions, 0);
        assert!(!diff.patch.contains("diff --git a/pre.txt"));
        assert!(diff.patch.contains("diff --git a/notes.md"));
        assert!(!diff.patch_truncated);
    }

    // TC-4801 / FR-4800: subdirectory workspace is relative; a non-git dir yields None.
    #[test]
    fn tc_4801_turn_diff_workspace_relative_and_non_git() {
        if !git_ok() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        init_repo(root);
        fs::create_dir(root.join("pkg")).unwrap();
        fs::write(root.join("outside.txt"), "out\n").unwrap();
        fs::write(root.join("pkg/inside.txt"), "in\n").unwrap();
        commit_all(root, "init");
        let pkg = root.join("pkg");
        let start = turn_snapshot_tree(&pkg).expect("start");
        fs::write(root.join("outside.txt"), "out\nchanged\n").unwrap();
        fs::write(pkg.join("inside.txt"), "in\nchanged\n").unwrap();
        fs::write(pkg.join("new.txt"), "hi\n").unwrap();
        let end = turn_snapshot_tree(&pkg).expect("end");
        let diff = turn_diff(&pkg, &start, &end).expect("diff");
        let paths: Vec<&str> = diff.files.iter().map(|file| file.path.as_str()).collect();
        assert!(paths.contains(&"inside.txt"), "{paths:?}");
        assert!(paths.contains(&"new.txt"), "{paths:?}");
        assert!(
            paths
                .iter()
                .all(|path| !path.contains("outside") && !path.starts_with("pkg/")),
            "{paths:?}"
        );
        assert!(diff.patch.contains("diff --git a/inside.txt"));
        assert!(!diff.patch.contains("outside.txt"));

        let bare = tempfile::tempdir().unwrap();
        assert!(turn_snapshot_tree(bare.path()).is_none());
        assert!(turn_diff(bare.path(), "abc", "def").is_none());
    }

    // TC-4802 / FR-4802: 256 KiB line-boundary cap, secret masking, binary has no patch text.
    #[test]
    fn tc_4802_turn_patch_cap_mask_binary() {
        if !git_ok() {
            return;
        }
        // Built at runtime so the fixture is not a literal key-like string (gitleaks).
        let secret = format!("sk-{}", "abcdefghij".repeat(3));
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        init_repo(root);
        fs::write(root.join("keep.txt"), "base\n").unwrap();
        commit_all(root, "init");
        let start = turn_snapshot_tree(root).expect("start");
        let mut huge = String::new();
        for index in 0..4000 {
            huge.push_str(&format!("line {index} {}\n", "x".repeat(70)));
        }
        fs::write(root.join("huge.txt"), huge).unwrap();
        // Sorts before huge.txt so the token stays inside the kept prefix.
        fs::write(root.join("a-secret.txt"), format!("token {secret} end\n")).unwrap();
        fs::write(root.join("blob.bin"), [0u8, 1, 2, 0, 255]).unwrap();
        let end = turn_snapshot_tree(root).expect("end");
        let diff = turn_diff(root, &start, &end).expect("diff");
        assert!(diff.patch_truncated, "expected the patch to hit 256 KiB");
        assert!(diff.patch.len() <= TURN_PATCH_MAX_BYTES);
        assert!(diff.patch.ends_with('\n'));
        assert!(!diff.patch.contains(&secret));
        assert!(diff.patch.contains("[REDACTED]"));
        let blob = diff
            .files
            .iter()
            .find(|file| file.path == "blob.bin")
            .expect("binary file");
        assert!(blob.binary);
        assert_eq!(blob.insertions, 0);
        assert_eq!(blob.deletions, 0);
        assert!(!diff.patch.contains("blob.bin"));
        assert!(!diff.patch.contains("Binary files"));
    }
}
