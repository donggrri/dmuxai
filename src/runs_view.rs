//! Read-only run listing and detail shared by `GET /api/runs*`
//! (SPEC-headless-runs-dashboard FR-2806, FR-2807), `dmuxai runs list|show`
//! and the MCP `runs_list`/`runs_show` tools
//! (SPEC-coordinator-observability FR-3855, FR-3856).

use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde::Serialize;
use serde_json::{Value, json};

use crate::agent_api::{ApiError, exit};
use crate::graph::GraphRun;
use crate::run_journal::{
    JournalError, JournalStore, RunManifest, RunStatus, is_symlink, mask_json_value,
    mask_sensitive_tokens, process_start_time, valid_run_id,
};
use crate::state_path::valid_pending_plan_hash;
use crate::web::snapshot;

pub const RUNS_LIMIT_DEFAULT: usize = 50;
pub const RUNS_LIMIT_MAX: usize = 200;
pub const PROGRESS_DEFAULT: usize = 50;
pub const PROGRESS_MAX: usize = 200;

/// Max run directories scanned per reconcile pass (FR-4475).
const RECONCILE_SCAN_MAX: usize = 500;

/// Legacy manifests without `pid_start_time` are abandoned only after this idle window (FR-4473).
pub const LEGACY_ABANDON_GRACE_MS: u64 = 3_600_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProcessLiveness {
    Alive,
    Dead,
    Unknown,
}

static GRAPH_ID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_-]{1,128}$").unwrap());

static RUNNER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9._-]{1,64}$").unwrap());

/// Upper bound on bytes read from a graph snapshot file.
const GRAPH_READ_CAP: u64 = 4 * 1024 * 1024;

/// Opens a regular file without following symlinks. Returns `None` when the
/// path is a symlink, not a regular file, missing, or unreadable.
pub fn open_regular_nofollow(path: &Path) -> Option<fs::File> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.file_type().is_file() => return None,
        Ok(_) => {}
        Err(_) => return None,
    }
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
            .ok()?
    };
    #[cfg(not(unix))]
    let file = fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    // On non-unix the pre-open symlink check plus post-open metadata is the
    // strongest available guard; on unix O_NOFOLLOW already closed the race.
    #[cfg(not(unix))]
    {
        if fs::symlink_metadata(path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(true)
        {
            return None;
        }
    }
    Some(file)
}

/// Parses a list limit: unset or empty → 50, otherwise 1..=200.
pub fn parse_runs_limit(raw: Option<&str>) -> Option<usize> {
    match raw {
        None | Some("") => Some(RUNS_LIMIT_DEFAULT),
        Some(value) => value
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=RUNS_LIMIT_MAX).contains(n)),
    }
}

/// Parses a progress tail length: unset or empty → 50, otherwise 0..=200.
pub fn parse_progress_limit(raw: Option<&str>) -> Option<usize> {
    match raw {
        None | Some("") => Some(PROGRESS_DEFAULT),
        Some(value) => value.parse::<usize>().ok().filter(|n| *n <= PROGRESS_MAX),
    }
}

/// Validates a `--status` filter against the manifest status vocabulary.
pub fn parse_status_filter(raw: &str) -> Result<String, String> {
    let value = raw.trim();
    value
        .parse::<RunStatus>()
        .map(|status| status.as_status_str().to_owned())
        .map_err(|_| {
            format!(
                "invalid run status '{value}' (expected active, running, completed, failed, cancelled, abandoned, awaiting_approval, awaiting_interview or approved)"
            )
        })
}

pub fn is_run_active(status: &str) -> bool {
    status == "active" || status == "running"
}

#[cfg(target_os = "linux")]
fn proc_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

/// `true` when a running manifest's pid is gone or reused (Linux).
/// Inactive manifests and unknown liveness are `false` (FR-4600).
pub fn manifest_process_dead(manifest: &RunManifest) -> bool {
    run_process_liveness(manifest) == ProcessLiveness::Dead
}

fn run_process_liveness(manifest: &RunManifest) -> ProcessLiveness {
    if !is_run_active(&manifest.status) {
        return ProcessLiveness::Unknown;
    }
    #[cfg(target_os = "linux")]
    {
        if let (Some(pid), Some(expected)) = (manifest.pid, manifest.pid_start_time) {
            if !proc_alive(pid) {
                return ProcessLiveness::Dead;
            }
            return match process_start_time(pid) {
                Some(actual) if actual == expected => ProcessLiveness::Alive,
                Some(_) => ProcessLiveness::Dead,
                None => ProcessLiveness::Alive,
            };
        }
        if let Some(pid) = manifest.pid {
            if proc_alive(pid) {
                return ProcessLiveness::Alive;
            }
            return ProcessLiveness::Dead;
        }
        ProcessLiveness::Unknown
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = manifest;
        ProcessLiveness::Unknown
    }
}

fn last_progress_write_ms(store: &JournalStore, id: &str, manifest: &RunManifest) -> u64 {
    progress_mtime_ms(store, id).unwrap_or(manifest.created_at_ms)
}

fn should_abandon_active(store: &JournalStore, manifest: &RunManifest) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        if let (Some(_pid), Some(_start)) = (manifest.pid, manifest.pid_start_time) {
            if run_process_liveness(manifest) == ProcessLiveness::Dead {
                return Some("process gone (pid reused or exited)".to_owned());
            }
            return None;
        }
        if manifest.pid.is_some() {
            if run_process_liveness(manifest) != ProcessLiveness::Dead {
                return None;
            }
            let last = last_progress_write_ms(store, &manifest.run_id, manifest);
            let now = snapshot::now_ms();
            if now.saturating_sub(last) > LEGACY_ABANDON_GRACE_MS {
                return Some("process gone (pid reused or exited)".to_owned());
            }
        }
        None
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (store, manifest);
        None
    }
}

fn approval_scope_equal(a: &RunManifest, b: &RunManifest) -> bool {
    a.workspace_root == b.workspace_root
        && a.origin == b.origin
        && a.links.conversation_id == b.links.conversation_id
}

fn superseded_by(manifest: &RunManifest, candidates: &[RunManifest]) -> Option<String> {
    candidates
        .iter()
        .filter(|other| other.run_id != manifest.run_id && other.status == "awaiting_approval")
        .filter(|other| other.created_at_ms > manifest.created_at_ms)
        .filter(|other| approval_scope_equal(manifest, other))
        .max_by_key(|other| other.created_at_ms)
        .map(|other| other.run_id.clone())
}

fn pending_plan_invalid(state_base: &Path, manifest: &RunManifest) -> bool {
    let hash = manifest
        .end_summary
        .as_ref()
        .and_then(|summary| summary.get("plan_hash"))
        .and_then(|value| value.as_str());
    let Some(hash) = hash else {
        return true;
    };
    if !valid_pending_plan_hash(hash) {
        return true;
    }
    let pending_dir = state_base.join("graph-pending");
    if !pending_dir.is_dir() {
        return false;
    }
    let path = pending_dir.join(format!("{hash}.json"));
    if !path.exists() {
        return true;
    }
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(_) => return true,
    };
    let plan: crate::board::PendingPlanFile = match serde_json::from_slice(&bytes) {
        Ok(plan) => plan,
        Err(_) => return true,
    };
    match plan.json_and_hash() {
        Ok((_, computed)) => computed != hash,
        Err(_) => true,
    }
}

fn should_abandon_awaiting(
    state_base: Option<&Path>,
    manifest: &RunManifest,
    candidates: &[RunManifest],
) -> Option<String> {
    if let Some(newer) = superseded_by(manifest, candidates) {
        return Some(format!("superseded by {newer}"));
    }
    if let Some(base) = state_base
        && pending_plan_invalid(base, manifest)
    {
        return Some("pending plan invalid".to_owned());
    }
    None
}

fn apply_abandoned(manifest: &mut RunManifest, summary: &str, now_ms: u64) {
    manifest.status = RunStatus::Abandoned.as_status_str().to_owned();
    manifest.completed_at_ms = Some(now_ms);
    manifest.duration_ms = Some(now_ms.saturating_sub(manifest.created_at_ms));
    manifest.error_kind = Some("abandoned".to_owned());
    manifest.error_summary = Some(mask_sensitive_tokens(summary));
}

fn newest_run_ids(store: &JournalStore, max_scan: usize) -> Vec<String> {
    let root = store.root();
    if !root.is_dir() {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut candidates: Vec<(String, SystemTime)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if is_symlink(&path).unwrap_or(true) {
            continue;
        }
        if !path.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !valid_run_id(name) {
            continue;
        }
        let modified = fs::symlink_metadata(&path)
            .and_then(|meta| meta.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        candidates.push((name.to_owned(), modified));
    }
    candidates.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
    candidates.truncate(max_scan);
    candidates.into_iter().map(|(id, _)| id).collect()
}

/// Marks dead `running`/`active` runs and unapprovable `awaiting_approval` runs as `abandoned`
/// (FR-4474..FR-4476). Returns the number of manifests rewritten.
pub fn reconcile_runs(store: &JournalStore, state_base: Option<&Path>) -> usize {
    let ids = newest_run_ids(store, RECONCILE_SCAN_MAX);
    let mut loaded: Vec<RunManifest> = Vec::new();
    for id in &ids {
        if let Ok(manifest) = store.load(id) {
            loaded.push(manifest);
        }
    }

    let now_ms = snapshot::now_ms();
    let mut changed = 0usize;
    for id in ids {
        let Some(manifest) = loaded.iter().find(|m| m.run_id == id) else {
            continue;
        };
        let abandon_summary = if is_run_active(&manifest.status) {
            should_abandon_active(store, manifest)
        } else if manifest.status == "awaiting_approval" {
            should_abandon_awaiting(state_base, manifest, &loaded)
        } else {
            None
        };
        let Some(summary) = abandon_summary else {
            continue;
        };

        let Ok(fresh) = store.load(&id) else {
            continue;
        };
        if is_run_active(&fresh.status) {
            if should_abandon_active(store, &fresh) != Some(summary.clone()) {
                continue;
            }
        } else if fresh.status == "awaiting_approval" {
            if should_abandon_awaiting(state_base, &fresh, &loaded) != Some(summary.clone()) {
                continue;
            }
        } else {
            continue;
        }

        let mut updated = fresh;
        apply_abandoned(&mut updated, &summary, now_ms);
        if let Err(error) = store.save(&updated) {
            eprintln!(
                "warning: could not reconcile run '{}': {error}",
                updated.run_id
            );
            continue;
        }
        changed += 1;
        if let Some(slot) = loaded.iter_mut().find(|m| m.run_id == id) {
            *slot = updated;
        }
    }
    changed
}

fn run_stale(_store: &JournalStore, manifest: &RunManifest) -> bool {
    if !is_run_active(&manifest.status) {
        return false;
    }
    match run_process_liveness(manifest) {
        ProcessLiveness::Dead => true,
        ProcessLiveness::Alive | ProcessLiveness::Unknown => false,
    }
}

fn progress_mtime_ms(store: &JournalStore, id: &str) -> Option<u64> {
    let path = store.root().join(id).join("progress.jsonl");
    let meta = fs::metadata(&path).ok()?;
    meta.modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_millis() as u64)
}

fn run_stalled(store: &JournalStore, id: &str, status: &str) -> bool {
    if !is_run_active(status) {
        return false;
    }
    let Some(mtime_ms) = progress_mtime_ms(store, id) else {
        return false;
    };
    let now = snapshot::now_ms();
    now.saturating_sub(mtime_ms) > 90_000
}

fn elapsed_ms(manifest: &RunManifest) -> u64 {
    let now = snapshot::now_ms();
    if is_run_active(&manifest.status) {
        return now.saturating_sub(manifest.created_at_ms);
    }
    manifest.duration_ms.unwrap_or_else(|| {
        manifest
            .completed_at_ms
            .unwrap_or(now)
            .saturating_sub(manifest.created_at_ms)
    })
}

/// One run in a list (FR-2806); every string is masked.
#[derive(Debug, Clone, Serialize)]
pub struct RunItem {
    pub run_id: String,
    pub origin: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_runner: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_runner: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_model: Option<String>,
    pub created_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_at_ms: Option<u64>,
    pub elapsed_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dmuxai_exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub graph_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approved_by_run_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    pub stale: bool,
    pub stalled: bool,
    /// SPEC-grokbot-panel FR-4452.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requester: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_note: Option<String>,
}

/// FR-4452: a `requester` list filter; unset or empty is no filter, a value
/// outside the requester pattern is `Err`.
pub fn parse_requester_filter(raw: Option<&str>) -> Result<Option<String>, String> {
    match raw {
        None | Some("") => Ok(None),
        Some(value) if crate::run_journal::valid_requester(value) => Ok(Some(value.to_owned())),
        Some(value) => Err(format!(
            "invalid --requester filter '{}': use 1-32 characters of a-z, 0-9, _ or -, starting with a letter or digit",
            mask_sensitive_tokens(value)
        )),
    }
}

fn mask_opt_string(value: &Option<String>) -> Option<String> {
    value.as_ref().map(|s| mask_sensitive_tokens(s))
}

/// FR-2816: the run id that superseded an `awaiting_approval` run by
/// executing its approved plan; recorded in `end_summary.approved_by_run_id`.
fn approved_by_run_id(manifest: &RunManifest) -> Option<String> {
    manifest
        .end_summary
        .as_ref()
        .and_then(|summary| summary.get("approved_by_run_id"))
        .and_then(|value| value.as_str())
        .map(mask_sensitive_tokens)
}

pub fn run_item_from_manifest(store: &JournalStore, manifest: &RunManifest) -> RunItem {
    RunItem {
        run_id: manifest.run_id.clone(),
        origin: mask_sensitive_tokens(&manifest.origin),
        status: manifest.status.clone(),
        requested_runner: mask_opt_string(&manifest.requested_runner),
        resolved_runner: mask_opt_string(&manifest.resolved_runner),
        requested_model: mask_opt_string(&manifest.requested_model),
        resolved_model: mask_opt_string(&manifest.resolved_model),
        created_at_ms: manifest.created_at_ms,
        completed_at_ms: manifest.completed_at_ms,
        elapsed_ms: elapsed_ms(manifest),
        dmuxai_exit_code: manifest.dmuxai_exit_code,
        error_kind: mask_opt_string(&manifest.error_kind),
        error_summary: mask_opt_string(&manifest.error_summary),
        graph_id: manifest
            .links
            .graph_id
            .as_ref()
            .map(|s| mask_sensitive_tokens(s)),
        approved_by_run_id: approved_by_run_id(manifest),
        pid: manifest.pid,
        stale: run_stale(store, manifest),
        stalled: run_stalled(store, &manifest.run_id, &manifest.status),
        requester: mask_opt_string(&manifest.requester),
        request_note: mask_opt_string(&manifest.request_note),
    }
}

/// Every loadable manifest under the store root, newest first. A missing
/// root, symlinks, invalid ids and malformed manifests are skipped.
pub fn list_manifests(store: &JournalStore) -> Vec<RunManifest> {
    let state_base = crate::state_path::state_base().ok();
    reconcile_runs(store, state_base.as_deref());

    let root = store.root();
    if !root.is_dir() {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut manifests = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if crate::run_journal::is_symlink(&path).unwrap_or(true) {
            continue;
        }
        if !path.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !valid_run_id(name) {
            continue;
        }
        if let Ok(manifest) = store.load(name) {
            manifests.push(manifest);
        }
    }
    manifests.sort_by_key(|a| std::cmp::Reverse(a.created_at_ms));
    manifests
}

/// Runs newest first, keeping only `statuses` when non-empty and only runs of
/// `requester` when set (FR-4452), at most `limit`.
pub fn list_runs(
    store: &JournalStore,
    statuses: &[String],
    requester: Option<&str>,
    limit: usize,
) -> Vec<RunItem> {
    list_manifests(store)
        .into_iter()
        .filter(|manifest| statuses.is_empty() || statuses.contains(&manifest.status))
        .filter(|manifest| requester.is_none_or(|r| manifest.requester.as_deref() == Some(r)))
        .take(limit)
        .map(|manifest| run_item_from_manifest(store, &manifest))
        .collect()
}

/// `{"runs":[...]}` as returned by `GET /api/runs` (FR-2806, FR-4452).
pub fn list_json(
    store: &JournalStore,
    statuses: &[String],
    requester: Option<&str>,
    limit: usize,
) -> Value {
    json!({ "runs": list_runs(store, statuses, requester, limit) })
}

fn load_graph_view(workspace_root: &Path, graph_id: &str) -> Option<Value> {
    if !GRAPH_ID_RE.is_match(graph_id) {
        return None;
    }
    let graphs_dir = workspace_root.join(".dmuxai").join("graphs");
    match fs::symlink_metadata(&graphs_dir) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.file_type().is_dir() => return None,
        Ok(_) => {}
        Err(_) => return None,
    }
    let path = graphs_dir.join(format!("{graph_id}.json"));
    let mut file = open_regular_nofollow(&path)?;
    let mut bytes = Vec::new();
    if (&mut file)
        .take(GRAPH_READ_CAP)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return None;
    }
    let mut run: GraphRun = serde_json::from_slice(&bytes).ok()?;
    run.normalize_legacy_runners();
    let mut value = serde_json::to_value(snapshot::snapshot_from_run(&run)).ok()?;
    mask_json_value(&mut value);
    Some(value)
}

#[derive(Serialize)]
struct ApprovalPayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    plan_hash: Option<String>,
    hint: String,
}

fn approval_for(manifest: &RunManifest) -> Option<ApprovalPayload> {
    if manifest.status != "awaiting_approval" {
        return None;
    }
    let plan_hash = manifest
        .end_summary
        .as_ref()
        .and_then(|v| v.get("plan_hash"))
        .and_then(|v| v.as_str())
        .map(mask_sensitive_tokens);
    let has_graph = manifest
        .links
        .graph_id
        .as_deref()
        .is_some_and(|graph_id| !graph_id.is_empty());
    let valid_graph_hash = has_graph
        && plan_hash
            .as_deref()
            .is_some_and(crate::state_path::valid_pending_plan_hash);
    let hint = if valid_graph_hash {
        format!(
            "dmuxai run --graph --approve-plan-id {} -",
            plan_hash.as_deref().unwrap_or_default()
        )
    } else {
        let runner = manifest
            .requested_runner
            .as_deref()
            .or(manifest.resolved_runner.as_deref())
            .unwrap_or("<agent>");
        let runner = mask_sensitive_tokens(runner);
        let runner = if RUNNER_RE.is_match(&runner) {
            runner
        } else {
            "<agent>".to_owned()
        };
        format!("dmuxai run --agent {runner} --approve-plan -")
    };
    Some(ApprovalPayload { plan_hash, hint })
}

/// SPEC-grill-interview INT-3900, FR-3906: the run manifest `end_summary` of
/// a run that stopped at the interview (exit 8) or reached plan review with
/// the interview's SPEC/PLAN (exit 7). `plan_hash` is kept for exit 7.
pub fn interview_end_summary(
    plan_hash: Option<&str>,
    interview_id: &str,
    round: u32,
    hint: &str,
    docs: Option<&crate::graph::interview::InterviewDocs>,
) -> Value {
    let mut summary = json!({
        "interview_id": interview_id,
        "round": round,
        "hint": mask_sensitive_tokens(hint),
    });
    if let Some(plan_hash) = plan_hash {
        summary["plan_hash"] = json!(plan_hash);
    }
    if let Some(docs) = docs {
        summary["interview_docs"] = json!(docs);
    }
    summary
}

/// SPEC-grill-interview INT-3900: the waiting interview of an exit-8 run, or
/// the SPEC/PLAN links of a run whose interview wrote them (FR-3906).
fn interview_for(manifest: &RunManifest) -> Option<Value> {
    let summary = manifest.end_summary.as_ref()?;
    let docs = summary.get("interview_docs").and_then(|docs| {
        serde_json::from_value::<crate::graph::interview::InterviewDocs>(docs.clone()).ok()
    });
    if manifest.status != "awaiting_interview" && docs.is_none() {
        return None;
    }
    let id = summary.get("interview_id")?.as_str()?;
    if !crate::graph::interview::valid_interview_id(id) {
        return None;
    }
    let hint = summary
        .get("hint")
        .and_then(Value::as_str)
        .map(mask_sensitive_tokens)
        .unwrap_or_else(|| format!("dmuxai interview show {id}"));
    let mut value = json!({
        "interview_id": id,
        "round": summary.get("round").and_then(Value::as_u64),
        "hint": hint,
    });
    if let Some(docs) = docs {
        value["docs"] = json!(docs);
    }
    Some(value)
}

fn manifest_to_json(manifest: &RunManifest) -> Value {
    let mut value = serde_json::to_value(manifest).unwrap_or(json!({}));
    mask_json_value(&mut value);
    value
}

fn progress_as_json_values(store: &JournalStore, id: &str, max_lines: usize) -> Vec<Value> {
    if max_lines == 0 {
        return Vec::new();
    }
    let Ok(lines) = store.load_progress_tail(id, max_lines) else {
        return Vec::new();
    };
    lines
        .into_iter()
        .filter_map(|line| {
            let masked = mask_sensitive_tokens(&line);
            let mut value = serde_json::from_str::<Value>(&masked).ok()?;
            mask_json_value(&mut value);
            Some(value)
        })
        .collect()
}

/// Why a run detail could not be read.
#[derive(Debug)]
pub enum RunLookupError {
    InvalidId,
    NotFound,
    Journal(JournalError),
}

impl RunLookupError {
    pub fn to_api_error(&self, id: &str) -> ApiError {
        match self {
            RunLookupError::InvalidId => {
                ApiError::new(exit::USAGE, format!("invalid run id '{id}'"))
            }
            RunLookupError::NotFound => {
                ApiError::new(exit::NOT_FOUND, format!("run '{id}' not found"))
            }
            RunLookupError::Journal(error) => ApiError::new(exit::INTERNAL, error.to_string()),
        }
    }
}

/// `{run, manifest, graph, approval, progress}` as returned by
/// `GET /api/runs/{id}` (FR-2807), with the last `progress_lines` progress
/// lines. Read-only; every string is masked.
pub fn run_detail(
    store: &JournalStore,
    workspace_root: Option<&Path>,
    id: &str,
    progress_lines: usize,
) -> Result<Value, RunLookupError> {
    if !valid_run_id(id) {
        return Err(RunLookupError::InvalidId);
    }
    let state_base = crate::state_path::state_base().ok();
    reconcile_runs(store, state_base.as_deref());

    let run_dir = store.root().join(id);
    match fs::symlink_metadata(&run_dir) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(RunLookupError::Journal(JournalError::SymlinkDetected(
                run_dir,
            )));
        }
        Ok(_) => {}
        Err(_) => return Err(RunLookupError::NotFound),
    }
    let manifest = store.load(id).map_err(RunLookupError::Journal)?;
    let graph = workspace_root.and_then(|root| {
        manifest
            .links
            .graph_id
            .as_deref()
            .and_then(|gid| load_graph_view(root, gid))
    });
    let diff = manifest
        .diff
        .as_ref()
        .map(|d| serde_json::to_value(d).unwrap_or(Value::Null));
    Ok(json!({
        "run": run_item_from_manifest(store, &manifest),
        "manifest": manifest_to_json(&manifest),
        "diff": diff,
        "graph": graph,
        "approval": approval_for(&manifest),
        "interview": interview_for(&manifest),
        "progress": progress_as_json_values(store, id, progress_lines),
    }))
}

fn usage(message: impl Into<String>) -> ApiError {
    ApiError::new(exit::USAGE, message.into())
}

fn limit_arg(
    args: &Value,
    key: &str,
    default: usize,
    min: usize,
    max: usize,
) -> Result<usize, ApiError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value
            .as_u64()
            .map(|n| n as usize)
            .filter(|n| (min..=max).contains(n))
            .ok_or_else(|| usage(format!("{key} must be an integer from {min} to {max}"))),
    }
}

fn status_args(args: &Value) -> Result<Vec<String>, ApiError> {
    let raw: Vec<&str> = match args.get("status") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::String(one)) => vec![one.as_str()],
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .ok_or_else(|| usage("status must be a string or an array of strings"))
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err(usage("status must be a string or an array of strings")),
    };
    raw.into_iter()
        .map(|s| parse_status_filter(s).map_err(usage))
        .collect()
}

/// MCP `runs_list` / `runs_show` against an explicit journal store
/// (FR-3855, FR-3856). Errors carry `exit_code` like the CLI.
pub fn mcp_invoke_in(
    store: &JournalStore,
    workspace_root: Option<&Path>,
    name: &str,
    args: &Value,
) -> Value {
    let result = match name {
        "runs_list" => status_args(args).and_then(|statuses| {
            let limit = limit_arg(args, "limit", RUNS_LIMIT_DEFAULT, 1, RUNS_LIMIT_MAX)?;
            Ok(list_json(store, &statuses, None, limit))
        }),
        "runs_show" => {
            let id = args
                .get("run_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let include_patch = args
                .get("include_patch")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            limit_arg(args, "progress", PROGRESS_DEFAULT, 0, PROGRESS_MAX).and_then(|progress| {
                if id.is_empty() {
                    return Err(usage("run_id is required"));
                }
                run_detail(store, workspace_root, &id, progress)
                    .map(|mut detail| {
                        if include_patch {
                            match store.load_diff_patch(&id) {
                                Ok(Some(patch)) => {
                                    let (body, truncated) = crate::run_diff::patch_for_api(&patch);
                                    detail["patch"] = json!(body);
                                    if truncated {
                                        detail["patch_truncated"] = json!(true);
                                    }
                                }
                                Ok(None) => {}
                                Err(err) => {
                                    detail["patch_error"] =
                                        json!(mask_sensitive_tokens(&err.to_string()));
                                }
                            }
                        }
                        detail
                    })
                    .map_err(|e| e.to_api_error(&id))
            })
        }
        other => Err(usage(format!("unknown tool: {other}"))),
    };
    match result {
        Ok(mut value) => {
            value["ok"] = Value::Bool(true);
            value
        }
        Err(error) => error.to_json(),
    }
}

/// MCP `runs_list` / `runs_show` for the workspace's run journal.
pub fn mcp_invoke(workspace_root: &Path, name: &str, args: &Value) -> Value {
    match crate::run_journal::repo_runs_dir(workspace_root) {
        Ok(dir) => mcp_invoke_in(&JournalStore::new(dir), Some(workspace_root), name, args),
        Err(error) => ApiError::new(exit::INTERNAL, error.to_string()).to_json(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tempfile::TempDir;

    use super::*;
    use crate::run_diff::{DiffFileEntry, RunDiff};
    use crate::run_journal::{JournalStore, RunDiagnosticsRef, RunLinks, RunManifest};

    // TC-4306 / FR-4306
    #[test]
    fn tc_4306_mcp_runs_show_diff_and_patch() {
        let tmp = TempDir::new().unwrap();
        let store = JournalStore::new(tmp.path().join("runs"));
        let run_id = "0123456789abcdef";
        let manifest = RunManifest {
            schema_version: 1,
            run_id: run_id.to_owned(),
            origin: "cli_headless".to_owned(),
            status: "completed".to_owned(),
            created_at_ms: 1,
            completed_at_ms: Some(2),
            duration_ms: Some(1),
            requested_runner: None,
            resolved_runner: None,
            requested_model: None,
            resolved_model: None,
            dmuxai_version: None,
            build_commit: None,
            pid: None,
            pid_start_time: None,
            dmuxai_exit_code: Some(0),
            child_exit_code: None,
            child_signal: None,
            error_kind: None,
            error_summary: None,
            links: RunLinks::default(),
            diagnostics: RunDiagnosticsRef::default(),
            end_summary: None,
            workspace_root: None,
            diff: Some(RunDiff {
                files: 1,
                insertions: 1,
                deletions: 0,
                file_list: vec![DiffFileEntry {
                    path: "a.rs".into(),
                    status: "modified".into(),
                    insertions: 1,
                    deletions: 0,
                    binary: false,
                }],
                ..RunDiff::default()
            }),
            requester: None,
            request_note: None,
        };
        store.save_relaxed(&manifest).unwrap();
        store
            .write_diff_patch(run_id, &"@@ diff\n".repeat(20_000), false)
            .unwrap();

        let base = mcp_invoke_in(
            &store,
            None,
            "runs_show",
            &json!({"run_id": run_id, "progress": 0}),
        );
        assert_eq!(base["ok"], true);
        assert!(base.get("diff").is_some() || base["manifest"]["diff"].is_object());
        assert!(base.get("patch").is_none());

        let with_patch = mcp_invoke_in(
            &store,
            None,
            "runs_show",
            &json!({"run_id": run_id, "progress": 0, "include_patch": true}),
        );
        assert_eq!(with_patch["ok"], true);
        let patch = with_patch["patch"].as_str().expect("patch");
        assert!(patch.len() <= crate::run_diff::MCP_PATCH_MAX_BYTES + 1);
        if patch.len() >= crate::run_diff::MCP_PATCH_MAX_BYTES {
            assert_eq!(with_patch["patch_truncated"], true);
        }
    }

    fn test_manifest(run_id: &str, status: &str, created_at_ms: u64) -> RunManifest {
        RunManifest {
            schema_version: 1,
            run_id: run_id.to_owned(),
            origin: "cli_headless".to_owned(),
            status: status.to_owned(),
            created_at_ms,
            completed_at_ms: None,
            duration_ms: None,
            requested_runner: None,
            resolved_runner: None,
            requested_model: None,
            resolved_model: None,
            dmuxai_version: None,
            build_commit: None,
            pid: None,
            pid_start_time: None,
            dmuxai_exit_code: None,
            child_exit_code: None,
            child_signal: None,
            error_kind: None,
            error_summary: None,
            links: RunLinks::default(),
            diagnostics: RunDiagnosticsRef::default(),
            end_summary: None,
            workspace_root: Some("/tmp/ws".to_owned()),
            diff: None,
            requester: None,
            request_note: None,
        }
    }

    fn dead_child_pid() -> u32 {
        let mut child = std::process::Command::new("true")
            .spawn()
            .expect("spawn true");
        let pid = child.id();
        let _ = child.wait();
        pid
    }

    // TC-4470 / FR-4470
    #[test]
    fn tc_4470_reconcile_marks_dead_running_abandoned() {
        let tmp = TempDir::new().unwrap();
        let store = JournalStore::new(tmp.path().to_path_buf());
        let dead_pid = dead_child_pid();
        let mut manifest = test_manifest("1111111111111111", "running", 1_000);
        manifest.pid = Some(dead_pid);
        manifest.pid_start_time = Some(1);
        store.save_relaxed(&manifest).unwrap();
        let n = reconcile_runs(&store, None);
        assert_eq!(n, 1);
        let loaded = store.load("1111111111111111").unwrap();
        assert_eq!(loaded.status, "abandoned");
        assert_eq!(loaded.error_kind.as_deref(), Some("abandoned"));
        assert!(loaded.completed_at_ms.is_some());
        assert!(loaded.duration_ms.is_some());
        let items = list_runs(&store, &[], None, 10);
        assert!(!items.iter().any(|r| is_run_active(&r.status)));
    }

    // TC-4472 / FR-4472
    #[cfg(target_os = "linux")]
    #[test]
    fn tc_4472_liveness_pid_and_start_time() {
        let tmp = TempDir::new().unwrap();
        let store = JournalStore::new(tmp.path().to_path_buf());
        let own_pid = std::process::id();
        let own_start = process_start_time(own_pid).expect("own start time");

        let dead_pid = dead_child_pid();
        let mut killed = test_manifest("2222222222222222", "active", 2_000);
        killed.pid = Some(dead_pid);
        killed.pid_start_time = Some(42);
        store.save_relaxed(&killed).unwrap();

        let mut reused = test_manifest("3333333333333333", "running", 3_000);
        reused.pid = Some(own_pid);
        reused.pid_start_time = Some(own_start.saturating_sub(1));
        store.save_relaxed(&reused).unwrap();

        let mut alive = test_manifest("4444444444444444", "running", 4_000);
        alive.pid = Some(own_pid);
        alive.pid_start_time = Some(own_start);
        store.save_relaxed(&alive).unwrap();

        reconcile_runs(&store, None);
        assert_eq!(store.load("2222222222222222").unwrap().status, "abandoned");
        assert_eq!(store.load("3333333333333333").unwrap().status, "abandoned");
        let alive_loaded = store.load("4444444444444444").unwrap();
        assert!(is_run_active(&alive_loaded.status));
        let item = run_item_from_manifest(&store, &alive_loaded);
        assert!(!item.stale);
    }

    // TC-4473 / FR-4473
    #[cfg(target_os = "linux")]
    #[test]
    fn tc_4473_legacy_manifest_conservative() {
        let tmp = TempDir::new().unwrap();
        let store = JournalStore::new(tmp.path().to_path_buf());
        let dead_pid = dead_child_pid();
        let now = snapshot::now_ms();

        let mut old_progress = test_manifest("aaaaaaaaaaaaaaaa", "running", 1);
        old_progress.pid = Some(dead_pid);
        store.save_relaxed(&old_progress).unwrap();

        let mut fresh_progress = test_manifest("bbbbbbbbbbbbbbbb", "active", now);
        fresh_progress.pid = Some(dead_child_pid());
        store.save_relaxed(&fresh_progress).unwrap();

        let mut live = test_manifest("cccccccccccccccc", "running", 1);
        live.pid = Some(std::process::id());
        store.save_relaxed(&live).unwrap();

        let no_pid = test_manifest("dddddddddddddddd", "running", 1);
        store.save_relaxed(&no_pid).unwrap();

        reconcile_runs(&store, None);
        assert_eq!(store.load("aaaaaaaaaaaaaaaa").unwrap().status, "abandoned");
        assert!(is_run_active(
            &store.load("bbbbbbbbbbbbbbbb").unwrap().status
        ));
        assert!(run_item_from_manifest(&store, &store.load("bbbbbbbbbbbbbbbb").unwrap()).stale);
        assert!(is_run_active(
            &store.load("cccccccccccccccc").unwrap().status
        ));
        assert!(is_run_active(
            &store.load("dddddddddddddddd").unwrap().status
        ));
    }

    // TC-4474 / FR-4474
    #[test]
    fn tc_4474_awaiting_approval_rules() {
        let tmp = TempDir::new().unwrap();
        let state_base = tmp.path().join("state");
        std::fs::create_dir_all(state_base.join("graph-pending")).unwrap();
        let store = JournalStore::new(tmp.path().join("runs"));

        let plan = crate::board::PendingPlanFile {
            prompt: "p".to_owned(),
            tasks: Vec::new(),
            steps: Vec::new(),
            dynamic_cap: None,
            interview: None,
        };
        let (plan_json, valid_hash) = plan.json_and_hash().unwrap();
        let pending_path = state_base
            .join("graph-pending")
            .join(format!("{valid_hash}.json"));
        std::fs::write(&pending_path, plan_json).unwrap();

        let mut older = test_manifest("eeeeeeeeeeeeeeee", "awaiting_approval", 10);
        older.links.conversation_id = Some("c1".to_owned());
        older.end_summary = Some(json!({ "plan_hash": valid_hash }));
        store.save_relaxed(&older).unwrap();

        let mut newer = test_manifest("ffffffffffffffff", "awaiting_approval", 20);
        newer.links.conversation_id = Some("c1".to_owned());
        newer.end_summary = Some(json!({ "plan_hash": valid_hash }));
        store.save_relaxed(&newer).unwrap();

        let mut other_conv = test_manifest("1010101010101010", "awaiting_approval", 15);
        other_conv.links.conversation_id = Some("c2".to_owned());
        other_conv.end_summary = Some(json!({ "plan_hash": valid_hash }));
        store.save_relaxed(&other_conv).unwrap();

        let mut lone = test_manifest("2020202020202020", "awaiting_approval", 30);
        lone.links.conversation_id = Some("lonely".to_owned());
        lone.end_summary = Some(json!({ "plan_hash": valid_hash }));
        store.save_relaxed(&lone).unwrap();

        let mut missing_plan = test_manifest("3030303030303030", "awaiting_approval", 40);
        missing_plan.end_summary = Some(json!({ "plan_hash": "abcd1234abcd1234" }));
        store.save_relaxed(&missing_plan).unwrap();

        let interview = test_manifest("4040404040404040", "awaiting_interview", 50);
        store.save_relaxed(&interview).unwrap();
        let mut approved = test_manifest("5050505050505050", "approved", 60);
        approved.completed_at_ms = Some(61);
        store.save_relaxed(&approved).unwrap();

        reconcile_runs(&store, Some(&state_base));
        assert_eq!(
            store
                .load("eeeeeeeeeeeeeeee")
                .unwrap()
                .error_summary
                .as_deref(),
            Some("superseded by ffffffffffffffff")
        );
        assert_eq!(
            store.load("ffffffffffffffff").unwrap().status,
            "awaiting_approval"
        );
        assert_eq!(
            store.load("1010101010101010").unwrap().status,
            "awaiting_approval"
        );
        assert_eq!(
            store.load("2020202020202020").unwrap().status,
            "awaiting_approval"
        );
        assert_eq!(store.load("3030303030303030").unwrap().status, "abandoned");
        assert_eq!(
            store.load("4040404040404040").unwrap().status,
            "awaiting_interview"
        );
        assert_eq!(store.load("5050505050505050").unwrap().status, "approved");
    }

    // TC-4476 / FR-4476
    #[test]
    fn tc_4476_concurrent_reconcile() {
        let tmp = TempDir::new().unwrap();
        let store = JournalStore::new(tmp.path().to_path_buf());
        let dead_pid = dead_child_pid();
        let mut manifest = test_manifest("6161616161616161", "running", 5_000);
        manifest.pid = Some(dead_pid);
        manifest.pid_start_time = Some(99);
        store.save_relaxed(&manifest).unwrap();

        let mut handles = Vec::new();
        for _ in 0..16 {
            let root = tmp.path().to_path_buf();
            handles.push(std::thread::spawn(move || {
                let store = JournalStore::new(root);
                reconcile_runs(&store, None)
            }));
        }
        for handle in handles {
            let _ = handle.join().expect("thread");
        }
        let loaded = store.load("6161616161616161").unwrap();
        assert_eq!(loaded.status, "abandoned");

        let mut racing = test_manifest("7171717171717171", "running", 6_000);
        racing.pid = Some(dead_child_pid());
        racing.pid_start_time = Some(1);
        store.save_relaxed(&racing).unwrap();
        let mut completed = store.load("7171717171717171").unwrap();
        completed.status = "completed".to_owned();
        completed.completed_at_ms = Some(9_999);
        completed.duration_ms = Some(3_999);
        store.save(&completed).unwrap();
        reconcile_runs(&store, None);
        assert_eq!(store.load("7171717171717171").unwrap().status, "completed");

        for entry in std::fs::read_dir(tmp.path()).unwrap().flatten() {
            let name = entry.file_name();
            let lossy = name.to_string_lossy();
            assert!(
                !lossy.starts_with(".manifest-"),
                "temp manifest left behind: {lossy}"
            );
        }
    }
}
