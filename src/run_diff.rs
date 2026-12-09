//! Per-run git diff artifact capture (SPEC-run-diff-artifact FR-4300..FR-4303, NFR-4300).

use std::collections::HashSet;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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

/// Full stdout, strict UTF-8. Headless run capture (`capture_start` /
/// `capture_finish`) keeps this and fails closed on non-UTF-8 output.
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

fn read_retry(pipe: &mut impl Read, chunk: &mut [u8]) -> io::Result<usize> {
    loop {
        match pipe.read(chunk) {
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            other => return other,
        }
    }
}

/// `None` reads the whole stream. `Some(limit)` keeps at most `limit` bytes and
/// reports whether stdout continued past that, without storing the rest.
fn read_stdout_limited(mut pipe: impl Read, limit: Option<usize>) -> (Vec<u8>, bool) {
    let mut buf = Vec::new();
    let Some(limit) = limit else {
        let _ = pipe.read_to_end(&mut buf);
        return (buf, false);
    };
    if limit == 0 {
        return (buf, false);
    }
    buf.reserve(limit.min(64 * 1024));
    let mut chunk = [0u8; 8192];
    loop {
        let n = match read_retry(&mut pipe, &mut chunk) {
            Ok(0) => return (buf, false),
            Ok(n) => n,
            Err(_) => return (buf, false),
        };
        if buf.len() >= limit {
            return (buf, true);
        }
        let room = limit - buf.len();
        if n > room {
            buf.extend_from_slice(&chunk[..room]);
            return (buf, true);
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

fn drain_capped(mut pipe: impl Read, keep: usize) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match read_retry(&mut pipe, &mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if buf.len() < keep {
                    let room = keep - buf.len();
                    buf.extend_from_slice(&chunk[..n.min(room)]);
                }
            }
        }
    }
    buf
}

enum GitStdoutStop {
    Done(std::process::ExitStatus),
    Timeout,
    Capped,
    Wait(String),
}

/// Turn-diff git stdout. Lossy UTF-8, so a non-UTF-8 path does not drop the turn.
/// `max_keep` bounds the patch read: once stdout continues past it the child is
/// killed (or the pipe is closed) so a large diff cannot deadlock or grow without limit.
fn run_git_lossy(
    workspace: &Path,
    args: &[&str],
    opts: &GitCaptureOptions,
    max_keep: Option<usize>,
) -> Result<(String, bool), GitRunError> {
    let timeout = effective_git_timeout(opts);
    let mut cmd = Command::new("git");
    apply_child_env_policy(&mut cmd);
    apply_child_cwd(&mut cmd, workspace);
    cmd.args(args);
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|err| GitRunError::Failed(err.to_string()))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let hit_cap = Arc::new(AtomicBool::new(false));
    let hit = Arc::clone(&hit_cap);
    let out_handle = stdout.map(|pipe| {
        std::thread::spawn(move || {
            let (buf, truncated) = read_stdout_limited(pipe, max_keep);
            if truncated {
                hit.store(true, Ordering::Release);
            }
            (buf, truncated)
        })
    });
    let err_handle = stderr.map(|pipe| std::thread::spawn(move || drain_capped(pipe, 64 * 1024)));
    let start = Instant::now();
    let stop = loop {
        if hit_cap.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            break GitStdoutStop::Capped;
        }
        match child.try_wait() {
            Ok(Some(status)) => break GitStdoutStop::Done(status),
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                break GitStdoutStop::Timeout;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                break GitStdoutStop::Wait(err.to_string());
            }
        }
    };
    let (out_buf, truncated) = out_handle
        .map(|handle| handle.join().unwrap_or((Vec::new(), false)))
        .unwrap_or((Vec::new(), false));
    let err_buf = err_handle
        .map(|handle| handle.join().unwrap_or_default())
        .unwrap_or_default();
    if truncated || matches!(stop, GitStdoutStop::Capped) {
        return Ok((String::from_utf8_lossy(&out_buf).into_owned(), true));
    }
    match stop {
        GitStdoutStop::Timeout => Err(GitRunError::Timeout),
        GitStdoutStop::Wait(msg) => Err(GitRunError::Failed(msg)),
        GitStdoutStop::Capped => Ok((String::from_utf8_lossy(&out_buf).into_owned(), true)),
        GitStdoutStop::Done(status) if status.success() => {
            Ok((String::from_utf8_lossy(&out_buf).into_owned(), false))
        }
        GitStdoutStop::Done(status) => {
            let msg = String::from_utf8_lossy(&err_buf).trim().to_string();
            Err(GitRunError::Failed(if msg.is_empty() {
                format!("git {} failed ({status})", args.join(" "))
            } else {
                msg
            }))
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

fn restore_index_mtime(tmp_index: &Path, source: &Path) -> Result<(), GitRunError> {
    let modified = fs::metadata(source)
        .and_then(|meta| meta.modified())
        .map_err(|err| GitRunError::Failed(err.to_string()))?;
    let file = fs::OpenOptions::new()
        .write(true)
        .open(tmp_index)
        .map_err(|err| GitRunError::Failed(err.to_string()))?;
    file.set_modified(modified)
        .map_err(|err| GitRunError::Failed(err.to_string()))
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
    // `fs::copy` stamps the temporary index with "now". When that mtime is a
    // later whole second than a tracked file, `git add -A` ignores sub-second
    // stat differences and keeps the cached blob. A same-length edit in the
    // same second as the previous index update (`b0` -> `b1`) is then visible
    // to one snapshot and invisible to the next, so an unchanged workspace
    // reports a changed file. Keep the source index mtime.
    if let Some(src) = source {
        restore_index_mtime(&tmp_index, src)?;
    }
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

/// Bytes read past [`TURN_PATCH_MAX_BYTES`] so the stored patch can end on a newline.
const TURN_PATCH_READ_MARGIN: usize = 8 * 1024;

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
/// it. Numstat is NUL-separated (`-z`) so counts use the raw path. Rename
/// detection is off on both the counts and the patch, so a rename is a deleted
/// path plus an added path. The patch is masked, binary files contribute no
/// text, and the result is cut at 256 KiB on a line boundary. `None` on git
/// error or timeout.
pub fn turn_diff(workspace: &Path, start: &str, end: &str) -> Option<TurnDiff> {
    if start.is_empty() || end.is_empty() {
        return None;
    }
    let opts = GitCaptureOptions::default();
    let (numstat, _) = run_git_lossy(
        workspace,
        &[
            "-c",
            "core.quotepath=false",
            "diff-tree",
            "--no-commit-id",
            "--numstat",
            "-z",
            "-r",
            "--no-renames",
            "--no-ext-diff",
            "--no-color",
            "--no-textconv",
            "--relative",
            start,
            end,
        ],
        &opts,
        None,
    )
    .ok()?;
    let files = parse_turn_numstat(&numstat);
    let binary_paths: HashSet<String> = files
        .iter()
        .filter(|file| file.binary)
        .map(|file| file.path.clone())
        .collect();
    let read_limit = TURN_PATCH_MAX_BYTES.saturating_add(TURN_PATCH_READ_MARGIN);
    let (raw, read_truncated) = run_git_lossy(
        workspace,
        &[
            "-c",
            "core.quotepath=false",
            "diff",
            "--no-ext-diff",
            "--no-color",
            "--no-textconv",
            "--no-renames",
            "--relative",
            start,
            end,
        ],
        &opts,
        Some(read_limit),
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
        patch_truncated: read_truncated || truncated_cap || truncated_mask,
    })
}

fn parse_turn_numstat(raw: &str) -> Vec<TurnFileDiff> {
    let mut files = Vec::new();
    for record in raw.split('\0') {
        if record.is_empty() {
            continue;
        }
        let Some((insertions, deletions, path, binary)) = parse_numstat_line(record) else {
            continue;
        };
        if path.is_empty() {
            continue;
        }
        files.push(TurnFileDiff {
            path,
            insertions,
            deletions,
            binary,
        });
    }
    files
}

fn strip_diff_prefix(token: &str) -> String {
    token
        .strip_prefix("a/")
        .or_else(|| token.strip_prefix("b/"))
        .unwrap_or(token)
        .to_owned()
}

/// Git C-quote decode (`\"`, `\\`, `\n`, and `\nnn` octal bytes).
fn unescape_git_c_quoted(inner: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(inner.len());
    let mut i = 0;
    while i < inner.len() {
        if inner[i] != b'\\' || i + 1 >= inner.len() {
            out.push(inner[i]);
            i += 1;
            continue;
        }
        i += 1;
        let ch = inner[i];
        match ch {
            b'a' => out.push(0x07),
            b'b' => out.push(0x08),
            b't' => out.push(b'\t'),
            b'n' => out.push(b'\n'),
            b'v' => out.push(0x0b),
            b'f' => out.push(0x0c),
            b'r' => out.push(b'\r'),
            b'\\' | b'"' => out.push(ch),
            b'0'..=b'7' => {
                let mut val = u32::from(ch - b'0');
                let mut digits = 1;
                while digits < 3 && i + 1 < inner.len() && (b'0'..=b'7').contains(&inner[i + 1]) {
                    i += 1;
                    val = (val << 3) | u32::from(inner[i] - b'0');
                    digits += 1;
                }
                out.push(val as u8);
            }
            other => out.push(other),
        }
        i += 1;
    }
    out
}

/// Next C-quoted git token (`"..."`), decoded. Unquoted text is not a token:
/// paths may contain spaces, so callers must not split a `diff --git` line on
/// whitespace.
fn take_quoted_git_token(input: &str) -> Option<(String, &str)> {
    let s = input.trim_start();
    let bytes = s.as_bytes();
    if bytes.first().copied() != Some(b'"') {
        return None;
    }
    let mut i = 1usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            let decoded =
                String::from_utf8_lossy(&unescape_git_c_quoted(&bytes[1..i])).into_owned();
            return Some((decoded, s[i + 1..].trim_start()));
        }
        i += 1;
    }
    None
}

/// Unquoted `diff --git a/X b/X` (`--no-renames` prints the same path twice).
/// The remainder after `diff --git a/` has length `2 * len(X) + 3`; X is the
/// middle split that reproduces `a/` + X + ` b/` + X.
fn identical_unquoted_git_path(rest: &str) -> Option<String> {
    let body = rest.strip_prefix("a/")?;
    let len = body.len();
    if len < 3 || (len - 3) % 2 != 0 {
        return None;
    }
    let mid = (len - 3) / 2;
    if !body.is_char_boundary(mid) || !body.is_char_boundary(mid + 3) {
        return None;
    }
    let (left, after) = body.split_at(mid);
    let (sep, right) = after.split_at(3);
    if sep == " b/" && left == right {
        Some(left.to_owned())
    } else {
        None
    }
}

pub(crate) fn diff_header_paths(line: &str) -> Option<(String, String)> {
    let line = line.trim_end_matches(['\n', '\r']);
    let rest = line.strip_prefix("diff --git ")?;
    if rest.starts_with('"') {
        let (left, rest) = take_quoted_git_token(rest)?;
        let (right, _) = take_quoted_git_token(rest)?;
        return Some((strip_diff_prefix(&left), strip_diff_prefix(&right)));
    }
    let path = identical_unquoted_git_path(rest)?;
    Some((path.clone(), path))
}

/// Path from a `--- a/<path>` or `+++ b/<path>` line. The path is the rest of
/// the line after the `a/` or `b/` prefix (git appends a tab when the path
/// contains a space). A value that starts with `"` is C-quoted. `/dev/null`
/// means this side has no path.
fn diff_ab_path(line: &str) -> Option<String> {
    let line = line.trim_end_matches(['\n', '\r']);
    let rest = line
        .strip_prefix("--- ")
        .or_else(|| line.strip_prefix("+++ "))?;
    let rest = rest.strip_suffix('\t').unwrap_or(rest);
    if rest.starts_with('"') {
        let (decoded, _) = take_quoted_git_token(rest)?;
        if decoded == "/dev/null" {
            return None;
        }
        let path = strip_diff_prefix(&decoded);
        return if path.is_empty() { None } else { Some(path) };
    }
    if rest == "/dev/null" {
        return None;
    }
    let path = rest
        .strip_prefix("a/")
        .or_else(|| rest.strip_prefix("b/"))?;
    if path.is_empty() {
        None
    } else {
        Some(path.to_owned())
    }
}

/// Paths that identify this section. `---` / `+++` lines before the first hunk
/// win; a header is used only when the section has neither (binary, mode-only,
/// empty file). Match is exact equality, never a whitespace token.
fn section_paths(section: &str) -> Vec<String> {
    let mut ab_paths = Vec::new();
    let mut saw_ab = false;
    let mut header = None;
    for line in section.lines() {
        if line.starts_with("@@") {
            break;
        }
        if line.starts_with("--- ") || line.starts_with("+++ ") {
            saw_ab = true;
            if let Some(path) = diff_ab_path(line) {
                ab_paths.push(path);
            }
            continue;
        }
        if header.is_none()
            && let Some(paths) = diff_header_paths(line)
        {
            header = Some(paths);
        }
    }
    if saw_ab {
        return ab_paths;
    }
    match header {
        Some((left, right)) if left == right => vec![left],
        Some((left, right)) => vec![left, right],
        None => Vec::new(),
    }
}

fn section_mentions_path(section: &str, path: &str) -> bool {
    !path.is_empty() && section_paths(section).iter().any(|found| found == path)
}

fn visit_diff_sections(patch: &str, mut visit: impl FnMut(&str) -> bool) {
    if patch.is_empty() {
        return;
    }
    let mut start = 0usize;
    let mut current = 0usize;
    for line in patch.split_inclusive('\n') {
        if line.starts_with("diff --git ") && current > start {
            if visit(&patch[start..current]) {
                return;
            }
            start = current;
        }
        current += line.len();
    }
    if start < patch.len() {
        let _ = visit(&patch[start..]);
    }
}

fn strip_binary_sections(patch: &str, binary_paths: &HashSet<String>) -> String {
    if binary_paths.is_empty() || patch.is_empty() {
        return patch.to_owned();
    }
    let mut out = String::with_capacity(patch.len());
    visit_diff_sections(patch, |section| {
        let binary = binary_paths
            .iter()
            .any(|path| section_mentions_path(section, path));
        if !binary {
            out.push_str(section);
        }
        false
    });
    out
}

/// The `diff --git` section for `path`, from its header through the line before
/// the next file header (FR-4803). The section path is taken from `---` / `+++`
/// lines when present, otherwise from an identical `a/X b/X` header, and matched
/// by exact equality (paths may contain spaces).
pub(crate) fn patch_file_section(patch: &str, path: &str) -> Option<String> {
    if patch.is_empty() || path.is_empty() {
        return None;
    }
    let mut found = None;
    visit_diff_sections(patch, |section| {
        if section_mentions_path(section, path) {
            found = Some(section.to_owned());
            true
        } else {
            false
        }
    });
    found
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

    // `git status` rewrites the index stat cache without changing staged
    // content. Read the index bytes after that refresh so the comparison does
    // not blame the snapshot for it (FR-4800).
    fn index_and_status(dir: &Path) -> (Vec<u8>, (String, String)) {
        let state = head_and_status(dir);
        (index_bytes(dir), state)
    }

    // TC-4800 / FR-4800, FR-4801: turn counts exclude a pre-existing edit,
    // include an untracked file, and leave the real index, HEAD and status alone.
    #[test]
    fn tc_4800_turn_diff_counts_and_isolation() {
        if !git_ok() {
            println!("SKIP: git not available");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        init_repo(root);
        fs::write(root.join("tracked.txt"), "one\n").unwrap();
        fs::write(root.join("pre.txt"), "old\n").unwrap();
        commit_all(root, "init");
        fs::write(root.join("pre.txt"), "old\nextra\n").unwrap();
        let (index_at_start, state_at_start) = index_and_status(root);
        let start = turn_snapshot_tree(root).expect("start snapshot");
        assert_eq!(index_bytes(root), index_at_start);
        assert_eq!(head_and_status(root), state_at_start);

        fs::write(root.join("tracked.txt"), "two\nthree\n").unwrap();
        fs::write(root.join("notes.md"), "a\nb\nc\n").unwrap();
        let (index_before, state_before) = index_and_status(root);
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
            println!("SKIP: git not available");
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
            println!("SKIP: git not available");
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

    fn patch_hunk_counts(section: &str) -> (u32, u32) {
        let mut insertions = 0u32;
        let mut deletions = 0u32;
        for line in section.lines() {
            if line.starts_with("+++") || line.starts_with("---") {
                continue;
            }
            if line.starts_with('+') {
                insertions += 1;
            } else if line.starts_with('-') {
                deletions += 1;
            }
        }
        (insertions, deletions)
    }

    #[test]
    fn capped_stdout_read_stops_at_the_limit() {
        let exact = vec![b'x'; 100];
        let (buf, truncated) = read_stdout_limited(std::io::Cursor::new(exact.clone()), Some(100));
        assert_eq!(buf, exact);
        assert!(!truncated);
        let mut extra = exact;
        extra.push(b'y');
        let (buf, truncated) = read_stdout_limited(std::io::Cursor::new(extra), Some(100));
        assert_eq!(buf.len(), 100);
        assert!(truncated);
        assert!(!buf.contains(&b'y'));
        let (buf, truncated) = read_stdout_limited(std::io::Cursor::new(b"hi\n".to_vec()), None);
        assert_eq!(buf, b"hi\n");
        assert!(!truncated);
    }

    #[test]
    fn parse_turn_numstat_z_preserves_special_paths() {
        let raw = [
            "1\t0\tdocs/한글.md",
            "1\t2\tsay\"hi.txt",
            "3\t4\ta\\b.txt",
            "-\t-\tbin.dat",
            "",
        ]
        .join("\0");
        let files = parse_turn_numstat(&raw);
        assert_eq!(files.len(), 4, "{files:?}");
        assert_eq!(files[0].path, "docs/한글.md");
        assert_eq!((files[0].insertions, files[0].deletions), (1, 0));
        assert_eq!(files[1].path, "say\"hi.txt");
        assert_eq!((files[1].insertions, files[1].deletions), (1, 2));
        assert_eq!(files[2].path, "a\\b.txt");
        assert_eq!((files[2].insertions, files[2].deletions), (3, 4));
        assert!(files[3].binary);
        assert_eq!(files[3].path, "bin.dat");
        assert_eq!((files[3].insertions, files[3].deletions), (0, 0));
    }

    #[test]
    fn diff_header_decodes_octal_quotes_and_backslashes() {
        let (left, right) = diff_header_paths(
            r#"diff --git "a/docs/\355\225\234\352\270\200.md" "b/docs/\355\225\234\352\270\200.md""#,
        )
        .expect("octal header");
        assert_eq!(left, "docs/한글.md");
        assert_eq!(right, "docs/한글.md");
        let (left, right) =
            diff_header_paths(r#"diff --git "a/say\"hi.txt" "b/a\\b.txt""#).expect("quoted");
        assert_eq!(left, "say\"hi.txt");
        assert_eq!(right, "a\\b.txt");
        assert_eq!(
            diff_ab_path(r#"+++ "b/docs/\355\225\234\352\270\200.md""#).as_deref(),
            Some("docs/한글.md")
        );
        assert_eq!(diff_ab_path("+++ /dev/null"), None);
        assert_eq!(diff_ab_path("--- a/old.txt").as_deref(), Some("old.txt"));
        let patch = r#"diff --git "a/docs/\355\225\234\352\270\200.md" "b/docs/\355\225\234\352\270\200.md"
--- "a/docs/\355\225\234\352\270\200.md"
+++ "b/docs/\355\225\234\352\270\200.md"
@@ -1 +1,2 @@
 가
+나
"#;
        let section = patch_file_section(patch, "docs/한글.md").expect("section");
        assert_eq!(patch_hunk_counts(&section), (1, 0));
        assert!(patch_file_section(patch, "missing.txt").is_none());
    }

    // FR-4800 / FR-4801: counts and patch slices attach to scan paths for a
    // non-ASCII name, a quoted name, and a rename (deleted old + added new).
    #[test]
    fn tc_4800_quoted_unicode_rename_paths_match_scan() {
        if !git_ok() {
            println!("SKIP: git not available");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        init_repo(root);
        git(root, &["config", "core.quotepath", "true"]);
        fs::create_dir(root.join("docs")).unwrap();
        fs::write(root.join("docs").join("한글.md"), "가\n나\n").unwrap();
        fs::write(root.join("old.txt"), "one\ntwo\nthree\nfour\nfive\n").unwrap();
        let quote_paths = !cfg!(windows);
        if quote_paths {
            fs::write(root.join("say\"hi.txt"), "q\n").unwrap();
            fs::write(root.join("a\\b.txt"), "b\n").unwrap();
        } else {
            println!("SKIP: quote and backslash paths on Windows");
        }
        commit_all(root, "init");
        let before = crate::docs::changes::scan_workspace(root, 1000);
        let start = turn_snapshot_tree(root).expect("start");

        fs::write(root.join("docs").join("한글.md"), "가\n나\n다\n").unwrap();
        fs::rename(root.join("old.txt"), root.join("new.txt")).unwrap();
        fs::write(root.join("new.txt"), "one\ntwo\nthree\nfour\nfive!\n").unwrap();
        if quote_paths {
            fs::write(root.join("say\"hi.txt"), "q\nqq\n").unwrap();
            fs::write(root.join("a\\b.txt"), "b\nbb\n").unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let name = std::ffi::OsStr::from_bytes(b"bad\xff.name");
            fs::write(root.join(name), b"\xff\xfe\n").unwrap();
        }
        let end = turn_snapshot_tree(root).expect("end");
        let after = crate::docs::changes::scan_workspace(root, 1000);
        let (scanned, truncated) = crate::docs::changes::diff_scans(&before, &after, 200);
        assert!(!truncated, "{scanned:?}");
        let diff = turn_diff(root, &start, &end).expect("turn diff");
        assert!(
            !diff.patch.contains("rename from") && !diff.patch.contains("rename to"),
            "rename detection leaked into the patch:\n{}",
            diff.patch
        );

        let mut expect = vec![
            ("docs/한글.md", 1u32, 0u32),
            ("old.txt", 0, 5),
            ("new.txt", 5, 0),
        ];
        if quote_paths {
            expect.push(("say\"hi.txt", 1, 0));
            expect.push(("a\\b.txt", 1, 0));
        }
        for (path, insertions, deletions) in expect {
            assert!(
                scanned.iter().any(|file| file.path == path),
                "scan missing {path}: {scanned:?}"
            );
            let stat = diff
                .files
                .iter()
                .find(|file| file.path == path)
                .unwrap_or_else(|| panic!("counts missing for {path}: {:?}", diff.files));
            assert_eq!((stat.insertions, stat.deletions), (insertions, deletions));
            assert!(!stat.binary, "{path}");
            let section = patch_file_section(&diff.patch, path)
                .unwrap_or_else(|| panic!("empty patch slice for {path}\n{}", diff.patch));
            assert!(!section.is_empty(), "{path}");
            assert_eq!(
                patch_hunk_counts(&section),
                (stat.insertions, stat.deletions),
                "{path}\n{section}"
            );
        }
        assert!(patch_file_section(&diff.patch, "not-in-turn.txt").is_none());
    }

    // FR-4803: an unquoted path containing spaces must not be split on
    // whitespace, or the slice attaches to the last token (`bar.txt`).
    #[test]
    fn tc_4800_spaced_path_slices_stay_on_their_file() {
        // `foo bar.txt` comes first and its hunk deletes a line `-- a/bar.txt`
        // (rendered as `--- a/bar.txt`). That must not steal the `bar.txt` slice.
        let patch = "\
diff --git a/foo bar.txt b/foo bar.txt
index 333..444 100644
--- a/foo bar.txt\t
+++ b/foo bar.txt\t
@@ -1,2 +1,2 @@
--- a/bar.txt
+new foo
diff --git a/bar.txt b/bar.txt
index 111..222 100644
--- a/bar.txt
+++ b/bar.txt
@@ -1 +1 @@
-old bar
+new bar
diff --git a/foo b/bar b/foo b/bar
new file mode 100644
index 0000000..e69de29
diff --git a/foo bar.bin b/foo bar.bin
index 555..666 100644
Binary files a/foo bar.bin and b/foo bar.bin differ
";
        let bar = patch_file_section(patch, "bar.txt").expect("bar");
        let spaced = patch_file_section(patch, "foo bar.txt").expect("spaced");
        let tricky = patch_file_section(patch, "foo b/bar").expect("tricky");
        assert!(bar.contains("+new bar"), "{bar}");
        assert!(!bar.contains("foo bar.txt"), "{bar}");
        assert!(!bar.contains("+new foo"), "{bar}");
        assert!(spaced.contains("+new foo"), "{spaced}");
        assert!(
            spaced.contains("\n--- a/bar.txt\n"),
            "hunk line must stay inside its own section:\n{spaced}"
        );
        assert!(!spaced.contains("+new bar"), "{spaced}");
        assert!(
            tricky.starts_with("diff --git a/foo b/bar b/foo b/bar\n"),
            "{tricky}"
        );
        assert!(!tricky.contains("bar.txt"), "{tricky}");
        assert!(patch_file_section(patch, "foo").is_none());
        assert!(patch_file_section(patch, "bar").is_none());
        assert!(patch_file_section(patch, "b/bar").is_none());
        assert!(patch_file_section(patch, "bar.bin").is_none());
        assert_eq!(
            diff_header_paths("diff --git a/foo bar.txt b/foo bar.txt")
                .as_ref()
                .map(|(left, right)| (left.as_str(), right.as_str())),
            Some(("foo bar.txt", "foo bar.txt"))
        );
        assert_eq!(
            diff_header_paths("diff --git a/foo b/bar b/foo b/bar")
                .as_ref()
                .map(|(left, right)| (left.as_str(), right.as_str())),
            Some(("foo b/bar", "foo b/bar"))
        );
        assert_eq!(
            diff_ab_path("--- a/foo bar.txt\t").as_deref(),
            Some("foo bar.txt")
        );
        assert_eq!(
            diff_ab_path("+++ b/foo bar.txt\t").as_deref(),
            Some("foo bar.txt")
        );
        assert_eq!(diff_ab_path("--- /dev/null"), None);
        assert_eq!(diff_ab_path("+++ /dev/null"), None);

        let stripped = strip_binary_sections(patch, &HashSet::from(["foo bar.bin".to_owned()]));
        assert!(stripped.contains("diff --git a/bar.txt"), "{stripped}");
        assert!(stripped.contains("+new foo"), "{stripped}");
        assert!(!stripped.contains("foo bar.bin"), "{stripped}");

        if !git_ok() {
            println!("SKIP: git not available for live spaced-path diff");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        init_repo(root);
        fs::write(root.join("bar.txt"), "old\n").unwrap();
        fs::write(root.join("foo bar.txt"), "old\n").unwrap();
        commit_all(root, "init");
        let start = turn_snapshot_tree(root).expect("start");
        fs::write(root.join("bar.txt"), "new bar\n").unwrap();
        fs::write(root.join("foo bar.txt"), "new foo\n").unwrap();
        fs::create_dir(root.join("foo b")).unwrap();
        fs::write(root.join("foo b").join("bar"), "").unwrap();
        let end = turn_snapshot_tree(root).expect("end");
        let diff = turn_diff(root, &start, &end).expect("diff");
        let bar = patch_file_section(&diff.patch, "bar.txt").expect(&diff.patch);
        let spaced = patch_file_section(&diff.patch, "foo bar.txt").expect(&diff.patch);
        let tricky = patch_file_section(&diff.patch, "foo b/bar").expect(&diff.patch);
        assert!(bar.contains("+new bar"), "{bar}");
        assert!(!bar.contains("foo bar.txt"), "{bar}");
        assert!(!bar.contains("foo b/bar"), "{bar}");
        assert!(spaced.contains("+new foo"), "{spaced}");
        assert!(spaced.contains("foo bar.txt"), "{spaced}");
        assert!(!spaced.contains("+new bar"), "{spaced}");
        assert!(
            tricky.contains("diff --git a/foo b/bar b/foo b/bar"),
            "{tricky}"
        );
        assert!(!tricky.contains("bar.txt"), "{tricky}");
        assert!(patch_file_section(&diff.patch, "bar").is_none());
        assert!(patch_file_section(&diff.patch, "b/bar").is_none());
    }
}
