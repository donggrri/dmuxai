//! Decision board child runner for `board ask` and `board run`
//! (SPEC-decision-board FR-3132, FR-3133).

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use super::resume::{ResumeMode, ResumeReport, default_ask_agent};
use super::{
    AddItemRequest, BoardError, BoardItem, BoardStore, FALLBACK_PLAN_WARNING, InterviewEvent, Lane,
    ListFilter, Planning, PlanningState, SayRequest, SessionKind, TEXT_MAX, Verdict,
    ensure_pending_plan_from_copy, normalize_plan_prompt, prune_old_plan_copies, session,
    validate_item_id_early, validate_message,
};
use crate::graph::spec_review::{ReviewStatus, SpecReviewRecord};
use crate::process::{apply_child_cwd, apply_child_env_policy};
use crate::run_journal::{mask_sensitive_tokens, valid_run_id};
use crate::settings::BoardSettings;
use crate::state_path::valid_pending_plan_hash;

pub use super::BOARD_ITEM_ID_ENV;

pub const BOARD_CHILD_TIMEOUT_SECS: u64 = 900;
const STALE_LOCK_SECS: u64 = 960;
const THREAD_CONTEXT_LIMIT: usize = 20;

/// Environment variable carrying the one-time launch token to the detached
/// `board run --exec-prepared` child (SPEC-board-approval-hardening FR-3800).
pub const LAUNCH_TOKEN_ENV: &str = "DMUXAI_BOARD_LAUNCH_TOKEN";

/// Contents of `<board base>/runs/<id>.lock` written by [`run_item_prepare`]
/// (FR-3800). Only the SHA-256 of the launch token is stored; it is cleared
/// once the token is used (FR-3801).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RunLock {
    pub pid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_sha256: Option<String>,
    #[serde(default)]
    pub plan_hash: String,
    #[serde(default)]
    pub actor: String,
    #[serde(default)]
    pub created_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prepared_lane: Option<Lane>,
}

fn run_lock_path(board_base: &Path, id: &str) -> PathBuf {
    board_base.join("runs").join(format!("{id}.lock"))
}

/// Lock id of the intake planning run of item `id` under `runs/`
/// (SPEC-board-intake FR-3864).
fn intake_lock_id(id: &str) -> String {
    format!("{id}.plan")
}

fn intake_lock_path(board_base: &Path, id: &str) -> PathBuf {
    run_lock_path(board_base, &intake_lock_id(id))
}

fn read_lock_at(path: &Path) -> Option<RunLock> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(text.trim()).ok()
}

fn write_lock_at(board_base: &Path, path: &Path, lock: &RunLock) -> Result<(), BoardError> {
    crate::board::store::ensure_dir(&board_base.join("runs"))?;
    let bytes = serde_json::to_vec(lock).map_err(|e| BoardError::Internal(e.to_string()))?;
    crate::board::store::atomic_write(path, &bytes)
}

/// Reads the run lock of item `id`; `None` when missing or not a JSON record.
pub fn read_run_lock(board_base: &Path, id: &str) -> Option<RunLock> {
    read_lock_at(&run_lock_path(board_base, id))
}

fn write_run_lock(board_base: &Path, id: &str, lock: &RunLock) -> Result<(), BoardError> {
    write_lock_at(board_base, &run_lock_path(board_base, id), lock)
}

/// 64 lowercase hex characters. UUID v4 draws from the OS CSPRNG (`getrandom`),
/// so two of them carry 244 random bits.
fn generate_launch_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

fn launch_token_sha256(token: &str) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;
    let digest = Sha256::digest(token.as_bytes());
    let mut hex = String::with_capacity(64);
    for byte in digest.iter() {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Reads the launch token from [`LAUNCH_TOKEN_ENV`] and removes it from this
/// process's environment so no later child can inherit it (FR-3800).
pub fn take_launch_token_from_env() -> Option<String> {
    let token = std::env::var(LAUNCH_TOKEN_ENV).ok();
    if token.is_some() {
        // SAFETY: called once on the CLI thread before any agent child is spawned.
        unsafe { std::env::remove_var(LAUNCH_TOKEN_ENV) };
    }
    token.filter(|t| !t.trim().is_empty())
}

fn lock_pid(contents: &str) -> Option<u32> {
    let trimmed = contents.trim();
    if let Some(pid) = trimmed.strip_prefix("pid=") {
        return pid.parse::<u32>().ok();
    }
    serde_json::from_str::<Value>(trimmed)
        .ok()?
        .get("pid")?
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
}

fn lock_is_stale(path: &Path) -> bool {
    #[cfg(unix)]
    if let Ok(contents) = fs::read_to_string(path)
        && let Some(pid) = lock_pid(&contents)
        && pid > 0
    {
        // SAFETY: kill(pid, 0) checks process existence without sending a signal.
        let res = unsafe { libc::kill(pid as i32, 0) };
        if res == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
            return true;
        }
    }
    fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age > Duration::from_secs(STALE_LOCK_SECS))
}

/// RAII lock file under `<board_base>/<subdir>/<id>.lock` preventing concurrent
/// asks or runs on the same board item.
pub struct BoardLockGuard {
    path: PathBuf,
}

impl BoardLockGuard {
    pub fn acquire(
        board_base: &Path,
        subdir: &str,
        id: &str,
        conflict_msg: &str,
    ) -> Result<Self, BoardError> {
        let dir = board_base.join(subdir);
        crate::board::store::ensure_dir(&dir)?;
        let path = dir.join(format!("{id}.lock"));
        for attempt in 0..2 {
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            match opts.open(&path) {
                Ok(mut file) => {
                    let _ = writeln!(file, "pid={}", std::process::id());
                    return Ok(Self { path });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    if lock_is_stale(&path) && attempt == 0 {
                        let _ = fs::remove_file(&path);
                        continue;
                    }
                    return Err(BoardError::Conflict(conflict_msg.to_owned()));
                }
                Err(e) => return Err(BoardError::Internal(e.to_string())),
            }
        }
        Err(BoardError::Conflict(conflict_msg.to_owned()))
    }

    pub fn is_active(board_base: &Path, subdir: &str, id: &str) -> bool {
        let path = board_base.join(subdir).join(format!("{id}.lock"));
        if !path.exists() {
            return false;
        }
        if lock_is_stale(&path) {
            let _ = fs::remove_file(&path);
            return false;
        }
        true
    }

    /// Takes over the run lock of a prepared run inside the detached
    /// `--exec-prepared` child: the presented launch token must hash to the
    /// stored value for this plan hash. The token is consumed and the lock
    /// now names this process (FR-3801, FR-3808).
    pub fn take_over(
        store: &BoardStore,
        id: &str,
        plan_hash: &str,
        launch_token: Option<&str>,
    ) -> Result<(Self, RunLock), BoardError> {
        Self::take_over_at(
            store,
            &run_lock_path(store.base(), id),
            plan_hash,
            launch_token,
            "board run --exec-prepared needs the launch token of a prepared run; start runs with `board run`",
        )
    }

    fn take_over_at(
        store: &BoardStore,
        path: &Path,
        plan_hash: &str,
        launch_token: Option<&str>,
        refused_msg: &str,
    ) -> Result<(Self, RunLock), BoardError> {
        let refused = || BoardError::Forbidden(refused_msg.to_owned());
        let token = launch_token
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .ok_or_else(refused)?;
        let presented = launch_token_sha256(token);
        store.with_store_lock(|| {
            let mut lock = read_lock_at(path).ok_or_else(refused)?;
            let expected = lock.token_sha256.as_deref().ok_or_else(refused)?;
            if lock.plan_hash != plan_hash
                || !constant_time_eq(presented.as_bytes(), expected.as_bytes())
            {
                return Err(refused());
            }
            lock.token_sha256 = None;
            lock.pid = std::process::id();
            write_lock_at(store.base(), path, &lock)?;
            Ok((
                Self {
                    path: path.to_path_buf(),
                },
                lock,
            ))
        })
    }

    pub fn disarm(self) {
        std::mem::forget(self);
    }
}

impl Drop for BoardLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[derive(Debug, Clone)]
pub struct ChildOutcome {
    pub exit_code: i32,
    pub run_id: Option<String>,
    pub plan_hash: Option<String>,
    pub text: Option<String>,
    pub summary: Option<String>,
    pub links: super::session::ChildLinks,
    /// `plan_source` / `planner_error` of an exit-7 outcome (SPEC-board-intake FR-3860).
    pub plan_source: Option<String>,
    pub planner_error: Option<String>,
    /// `resume.mode` of a `run --conversation` child (FR-3833).
    pub resume_mode: Option<String>,
    /// SPEC-grill-interview FR-3911/FR-3912: interview fields of an exit-8
    /// (or post-interview exit-7) outcome.
    pub interview: Option<ChildInterview>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChildInterview {
    pub interview_id: String,
    pub round: Option<u32>,
    pub hint: Option<String>,
    pub docs: Option<crate::graph::interview::InterviewDocs>,
    pub questions: Vec<Value>,
}

fn parse_child_interview(value: Option<&Value>) -> Option<ChildInterview> {
    let value = value?;
    let interview_id = value.get("interview_id")?.as_str()?.trim().to_owned();
    if !crate::graph::interview::valid_interview_id(&interview_id) {
        return None;
    }
    Some(ChildInterview {
        interview_id,
        round: value
            .get("interview_round")
            .or_else(|| value.get("round"))
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok()),
        hint: child_str_field(Some(value), "hint"),
        docs: value
            .get("interview_docs")
            .and_then(|docs| serde_json::from_value(docs.clone()).ok()),
        questions: value
            .get("questions")
            .map(crate::graph::interview::bounded_questions)
            .unwrap_or_default(),
    })
}

fn resolve_child_bin() -> Result<PathBuf, BoardError> {
    if let Some(override_bin) = std::env::var_os("DMUXAI_BOARD_CHILD_BIN")
        && !override_bin.is_empty()
    {
        return Ok(PathBuf::from(override_bin));
    }
    std::env::current_exe().map_err(|e| BoardError::Internal(e.to_string()))
}

fn resolve_self_bin() -> Result<PathBuf, BoardError> {
    if let Some(override_bin) = std::env::var_os("DMUXAI_BOARD_SELF_BIN")
        && !override_bin.is_empty()
    {
        return Ok(PathBuf::from(override_bin));
    }
    std::env::current_exe().map_err(|e| BoardError::Internal(e.to_string()))
}

fn apply_state_dir_env(cmd: &mut Command, state_root: &Path) {
    let parent_has_state_dir = std::env::var_os("DMUXAI_STATE_DIR").is_some_and(|v| !v.is_empty());
    let differs_from_default = crate::state_path::state_base().ok().as_deref() != Some(state_root);
    if parent_has_state_dir || differs_from_default {
        cmd.env("DMUXAI_STATE_DIR", state_root);
    }
}

fn child_timeout() -> Duration {
    let secs = std::env::var("DMUXAI_BOARD_CHILD_TIMEOUT_SECS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(BOARD_CHILD_TIMEOUT_SECS);
    Duration::from_secs(secs)
}

fn parse_child_value(stdout: &str) -> Option<Value> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return None;
    }
    serde_json::from_str::<Value>(trimmed)
        .ok()
        .or_else(|| {
            trimmed
                .lines()
                .rev()
                .find_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
        })
        .filter(Value::is_object)
}

fn child_str_field(val: Option<&Value>, key: &str) -> Option<String> {
    val?.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn parse_child_json(
    stdout: &str,
) -> (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return (None, None, None, None);
    }
    let Some(val) = parse_child_value(trimmed) else {
        return (
            None,
            None,
            Some(trimmed.to_owned()),
            Some(trimmed.to_owned()),
        );
    };
    let run_id = val
        .get("run_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && valid_run_id(s))
        .map(str::to_owned);
    let plan_hash = val
        .get("plan_hash")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let text = val
        .get("text")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let summary = val
        .get("summary")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            val.get("error")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            val.get("text")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .map(str::to_owned);
    (run_id, plan_hash, text, summary)
}

fn parse_child_links(stdout: &str) -> super::session::ChildLinks {
    let field = |val: &Value, key: &str| {
        val.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    match parse_child_value(stdout) {
        Some(val) => super::session::ChildLinks {
            conversation_id: field(&val, "conversation_id"),
            graph_id: field(&val, "graph_id"),
            agent: field(&val, "agent"),
        },
        None => super::session::ChildLinks::default(),
    }
}

fn kill_child_process_group(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        let pgid = child.id() as i32;
        if pgid > 0 {
            // SAFETY: child was spawned with process_group(0), so pgid == child.id().
            unsafe {
                libc::killpg(pgid, libc::SIGTERM);
            }
            let grace_deadline = Instant::now() + Duration::from_millis(200);
            while Instant::now() < grace_deadline {
                if let Ok(Some(_)) = child.try_wait() {
                    return;
                }
                thread::sleep(Duration::from_millis(20));
            }
            unsafe {
                libc::killpg(pgid, libc::SIGKILL);
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

pub fn spawn_child_dmuxai(
    workspace: &Path,
    args: &[String],
    stdin_prompt: &str,
    timeout: Duration,
    state_root: &Path,
) -> Result<ChildOutcome, BoardError> {
    spawn_child_dmuxai_for_item_with_env(
        workspace,
        args,
        stdin_prompt,
        timeout,
        state_root,
        None,
        &[],
    )
}

fn spawn_child_dmuxai_with_env(
    workspace: &Path,
    args: &[String],
    stdin_prompt: &str,
    timeout: Duration,
    state_root: &Path,
    extra_env: &[(&str, String)],
) -> Result<ChildOutcome, BoardError> {
    spawn_child_dmuxai_for_item_with_env(
        workspace,
        args,
        stdin_prompt,
        timeout,
        state_root,
        None,
        extra_env,
    )
}

/// Extra env vars for a `--revise` child run (SPEC-dashboard-agent-pick FR-4313).
pub(crate) fn revise_child_env(agent: Option<&str>) -> Vec<(&'static str, String)> {
    match agent.map(str::trim).filter(|a| !a.is_empty()) {
        Some(raw) => {
            let canon = crate::runner_id::canonical_runner_id(raw);
            if canon.is_empty() {
                Vec::new()
            } else {
                vec![(crate::settings::ROUTING_DEFAULT_AGENT_ENV, canon)]
            }
        }
        None => Vec::new(),
    }
}

/// How often a running board child's item is checked for a pending spec review.
const SPEC_REVIEW_PAUSE_CHECK: Duration = Duration::from_millis(250);

/// Whether the item's spec review is pending (SPEC-spec-review-gate FR-3712).
fn item_spec_review_pending(board_base: &Path, item_id: &str) -> bool {
    let path = board_base.join("items").join(format!("{item_id}.json"));
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<BoardItem>(&bytes).ok())
        .and_then(|item| item.spec_review)
        .is_some_and(|review| review.status == ReviewStatus::Pending)
}

/// [`spawn_child_dmuxai`] for a board item's run: the child gets
/// `DMUXAI_BOARD_ITEM_ID` and the timeout does not count while the item's
/// spec review is pending (SPEC-spec-review-gate FR-3711, FR-3712).
pub fn spawn_child_dmuxai_for_item(
    workspace: &Path,
    args: &[String],
    stdin_prompt: &str,
    timeout: Duration,
    state_root: &Path,
    board_item: Option<(&Path, &str)>,
) -> Result<ChildOutcome, BoardError> {
    spawn_child_dmuxai_for_item_with_env(
        workspace,
        args,
        stdin_prompt,
        timeout,
        state_root,
        board_item,
        &[],
    )
}

fn spawn_child_dmuxai_for_item_with_env(
    workspace: &Path,
    args: &[String],
    stdin_prompt: &str,
    timeout: Duration,
    state_root: &Path,
    board_item: Option<(&Path, &str)>,
    extra_env: &[(&str, String)],
) -> Result<ChildOutcome, BoardError> {
    let bin = resolve_child_bin()?;
    let mut cmd = Command::new(&bin);
    cmd.args(args);
    apply_child_cwd(&mut cmd, workspace);
    apply_child_env_policy(&mut cmd);
    apply_state_dir_env(&mut cmd, state_root);
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let run_id = std::env::var(crate::term::policy::RUN_ID_ENV)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(crate::run_journal::generate_run_id);
    cmd.env(crate::term::policy::RUN_ID_ENV, run_id);
    if let Some((_, item_id)) = board_item {
        cmd.env(BOARD_ITEM_ID_ENV, item_id);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| BoardError::Internal(format!("failed to spawn child dmuxai: {e}")))?;

    if let Some(mut stdin) = child.stdin.take() {
        let prompt_bytes = stdin_prompt.as_bytes().to_vec();
        thread::spawn(move || {
            let _ = stdin.write_all(&prompt_bytes);
            let _ = stdin.flush();
        });
    }

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let (stdout_tx, stdout_rx) = mpsc::channel();
    let (stderr_tx, stderr_rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut out) = stdout_pipe {
            let _ = out.read_to_string(&mut buf);
        }
        let _ = stdout_tx.send(buf);
    });
    thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut err) = stderr_pipe {
            let _ = err.read_to_string(&mut buf);
        }
        let _ = stderr_tx.send(buf);
    });

    let mut counted = Duration::ZERO;
    let mut last_tick = Instant::now();
    let mut paused = false;
    let mut next_pause_check = last_tick;
    let exit_code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code().unwrap_or(1),
            Ok(None) => {
                let now = Instant::now();
                if let Some((board_base, item_id)) = board_item
                    && now >= next_pause_check
                {
                    paused = item_spec_review_pending(board_base, item_id);
                    next_pause_check = now + SPEC_REVIEW_PAUSE_CHECK;
                }
                if !paused {
                    counted += now.saturating_duration_since(last_tick);
                }
                last_tick = now;
                if counted >= timeout {
                    kill_child_process_group(&mut child);
                    break 124;
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                kill_child_process_group(&mut child);
                return Err(BoardError::Internal(e.to_string()));
            }
        }
    };

    let pipe_wait = if exit_code == 124 {
        Duration::from_millis(200)
    } else {
        Duration::from_secs(2)
    };
    let stdout = stdout_rx.recv_timeout(pipe_wait).unwrap_or_default();
    let stderr = stderr_rx.recv_timeout(pipe_wait).unwrap_or_default();
    let (run_id, plan_hash, text, mut summary) = parse_child_json(&stdout);
    if summary.is_none() && !stderr.trim().is_empty() {
        summary = Some(stderr.trim().to_owned());
    }
    let value = parse_child_value(&stdout);
    Ok(ChildOutcome {
        exit_code,
        run_id,
        plan_hash,
        text,
        summary,
        links: parse_child_links(&stdout),
        plan_source: child_str_field(value.as_ref(), "plan_source"),
        planner_error: child_str_field(value.as_ref(), "planner_error"),
        resume_mode: parse_child_resume_mode(&stdout),
        interview: parse_child_interview(value.as_ref()),
    })
}

fn parse_child_resume_mode(stdout: &str) -> Option<String> {
    let val = parse_child_value(stdout)?;
    let mode = val.get("resume")?.get("mode")?.as_str()?;
    matches!(mode, "native" | "summary").then(|| mode.to_owned())
}

/// Records a spec review change of a board item's run on the item
/// (SPEC-spec-review-gate FR-3711): a request stores the review and adds a
/// `planner` thread message; a decision updates the status and adds an `owner`
/// message with the verdict. Never changes the lane or the decision. The
/// notification for a request is the single `spec_review_requested` event the
/// gate raises through [`super::notify_spec_review_requested_in`]
/// (SPEC-coordinator-observability FR-3852), so nothing is dispatched here.
pub fn sync_spec_review(
    board_base: &Path,
    item_id: &str,
    record: &SpecReviewRecord,
) -> Result<BoardItem, BoardError> {
    validate_item_id_early(item_id)?;
    if !board_base.join("items").is_dir() {
        return Err(BoardError::NotFound(format!(
            "board item '{item_id}' not found"
        )));
    }
    let store = BoardStore::open(board_base.to_path_buf())?;
    let review = super::BoardSpecReview {
        review_id: record.review_id.clone(),
        status: record.status,
        round: record.round,
        spec_paths: record.spec_paths.clone(),
        spec_digest: record.spec_digest.clone(),
    };
    let round = record.round;
    let feedback = record
        .feedback
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let message = match record.status {
        ReviewStatus::Pending => Some((
            "planner",
            format!(
                "Spec review requested (round {round}): {}",
                record.spec_paths.join(", ")
            ),
        )),
        ReviewStatus::Approved => Some(("owner", format!("Spec approved (round {round})."))),
        ReviewStatus::ChangesRequested => Some((
            "owner",
            format!(
                "Spec changes requested (round {round}): {}",
                feedback.unwrap_or_default()
            ),
        )),
        ReviewStatus::Rejected => Some((
            "owner",
            match feedback {
                Some(reason) => format!("Spec rejected (round {round}): {reason}"),
                None => format!("Spec rejected (round {round})."),
            },
        )),
        ReviewStatus::Expired | ReviewStatus::Cancelled => None,
    };
    store.set_spec_review(
        item_id,
        review,
        message.as_ref().map(|(from, text)| (*from, text.as_str())),
    )
}

fn require_item_workspace(item: &BoardItem) -> Result<PathBuf, BoardError> {
    let Some(ws) = item.workspace.path.as_deref() else {
        return Err(BoardError::Usage("board item has no workspace".to_owned()));
    };
    let path = PathBuf::from(ws);
    if !path.is_dir() {
        return Err(BoardError::Usage(format!(
            "board item workspace '{}' does not exist",
            path.display()
        )));
    }
    Ok(path)
}

fn format_recent_thread(item: &BoardItem) -> String {
    let total = item.thread.len();
    let start = total.saturating_sub(THREAD_CONTEXT_LIMIT);
    let mut out = String::new();
    for msg in &item.thread[start..] {
        out.push_str(&format!("- [{}]: {}\n", msg.from, msg.text));
    }
    out
}

pub fn build_ask_prompt(item: &BoardItem, question: &str) -> String {
    let mut prompt = format!("Title: {}\n", item.title);
    if !item.summary.trim().is_empty() {
        prompt.push_str(&format!("Summary: {}\n", item.summary));
    }
    if let Some(plan) = &item.plan {
        prompt.push_str(&format!(
            "\nCurrent plan (revision {}, hash {}):\n",
            plan.revision, plan.hash
        ));
        for step in &plan.steps {
            prompt.push_str(&format!(
                "- {} [{}] ({}): {}\n",
                step.id, step.role, step.runner, step.job
            ));
        }
    }
    let thread_ctx = format_recent_thread(item);
    if !thread_ctx.is_empty() {
        prompt.push_str("\nRecent thread:\n");
        prompt.push_str(&thread_ctx);
    }
    prompt.push_str(&format!("\nQuestion:\n{question}\n"));
    prompt
}

/// Owner thread text when a draft ask is sent with no message
/// (SPEC-board-make-plan FR-4720).
const DRAFT_PLAN_TEXT: &str = "Draft a plan for this card.";

/// Prompt for drafting a plan on a card that has none (FR-4720). Title,
/// summary and the recent thread match [`build_ask_prompt`] /
/// [`format_recent_thread`]; the instruction asks for an implementation plan.
fn build_draft_prompt(item: &BoardItem) -> String {
    let mut prompt = format!("Title: {}\n", item.title);
    if !item.summary.trim().is_empty() {
        prompt.push_str(&format!("Summary: {}\n", item.summary));
    }
    let thread_ctx = format_recent_thread(item);
    if !thread_ctx.is_empty() {
        prompt.push_str("\nRecent thread:\n");
        prompt.push_str(&thread_ctx);
    }
    prompt.push_str("\nDraft an implementation plan for this card.\n");
    prompt
}

fn build_revise_prompt(original_prompt: &str, item: &BoardItem, feedback: &str) -> String {
    let mut prompt = original_prompt.to_owned();
    prompt.push_str("\n\nOwner feedback:\n");
    let thread_ctx = format_recent_thread(item);
    if !thread_ctx.is_empty() {
        prompt.push_str(&thread_ctx);
        prompt.push('\n');
    }
    prompt.push_str(feedback);
    prompt.push('\n');
    prompt
}

pub struct AskParams {
    pub id: String,
    pub text: String,
    pub revise: bool,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub by: String,
    pub state_root: PathBuf,
    /// Ignored with `revise` (SPEC-board-ask-resume FR-3832).
    pub resume: ResumeMode,
}

/// How an ask continues the item's work session (SPEC-board-ask-resume
/// FR-3832..FR-3834).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskResumePlan {
    pub conversation_id: String,
    pub agent: String,
    /// New conversation seeded with the summary (live board run, FR-3834).
    pub fork: bool,
    /// Never resume the provider session (`--resume fresh`).
    pub force_fresh: bool,
    /// `native` or `summary`, from the binding state at prepare time.
    pub expected_mode: &'static str,
}

/// Content of the file in question carried into an ask prompt
/// (SPEC-md-viewer-chat FR-3841).
pub const ASK_FILE_MAX_BYTES: u64 = 64 * 1024;
/// First line of the prompt section naming the file in question (FR-3841).
pub const ASK_FILE_HEADER: &str = "File in question";
/// Changed paths reported after an edit turn (FR-3844).
pub const EDIT_CHANGED_PATHS_MAX: usize = 50;
/// Panel and thread text of an edit turn stopped at exit 7 (FR-3843).
pub const EDIT_NEEDS_APPROVAL: &str = "needs approval \u{2014} not applied";

/// Viewer-chat additions to an ask (SPEC-md-viewer-chat FR-3841, FR-3842).
#[derive(Debug, Clone, Default)]
pub struct AskExtra {
    /// Markdown file the message is about, resolved like `/api/md/view`.
    pub file: Option<String>,
    /// Write turn in the work session. Callers allow it only for the owner
    /// (human browser headers or a confirmed TTY, FR-3842/FR-3845).
    pub edit: bool,
    /// Home folder for the FR-3415 home rule.
    pub home: Option<PathBuf>,
    /// Draft a plan for a planless card (SPEC-board-make-plan FR-4720).
    /// Default false so [`AskExtra::new`] and [`Default`] stay source-compatible.
    pub draft: bool,
}

impl AskExtra {
    pub fn new(file: Option<String>, edit: bool) -> Self {
        Self {
            file: file.filter(|f| !f.trim().is_empty()),
            edit,
            home: std::env::var_os("HOME").map(PathBuf::from),
            draft: false,
        }
    }
}

pub struct PreparedAsk {
    pub item: BoardItem,
    pub workspace: PathBuf,
    pub guard: BoardLockGuard,
    pub params: AskParams,
    pub resume: Option<AskResumePlan>,
    pub file: Option<crate::docs::md_view::MdFileContext>,
    pub edit: bool,
    /// Plan draft for a planless card (FR-4720). Not an [`AskParams`] field.
    pub draft: bool,
}

impl PreparedAsk {
    /// Resume mode the ask is expected to use; `None` for a plan revision or draft.
    pub fn planned_resume(&self) -> Option<ResumeReport> {
        if self.params.revise || self.draft {
            return None;
        }
        Some(match &self.resume {
            Some(plan) => ResumeReport {
                mode: plan.expected_mode.to_owned(),
                agent: Some(plan.agent.clone()),
            },
            None => ResumeReport {
                mode: if self.edit { "summary" } else { "off" }.to_owned(),
                agent: self.params.agent.clone(),
            },
        })
    }
}

/// Result of an ask: the updated item and the resume mode used (FR-3833).
#[derive(Debug, Clone)]
pub struct AskAnswer {
    pub item: BoardItem,
    pub resume: Option<ResumeReport>,
    /// Workspace-relative paths an edit turn changed (FR-3844).
    pub changed_paths: Vec<String>,
}

impl AskAnswer {
    fn new(item: BoardItem, resume: Option<ResumeReport>) -> Self {
        Self {
            item,
            resume,
            changed_paths: Vec::new(),
        }
    }
}

fn md_view_error(error: crate::docs::md_view::MdViewError) -> BoardError {
    use crate::docs::md_view::MdViewError;
    let message = format!("file: {}", error.message());
    match error {
        MdViewError::BadInput(_) => BoardError::Usage(message),
        MdViewError::Forbidden(_) => BoardError::Forbidden(message),
        MdViewError::NotFound => BoardError::NotFound(message),
        MdViewError::TooLarge | MdViewError::Io => BoardError::Internal(message),
    }
}

/// `[file · P] ` / `[edit · P] ` tag that ties a thread message to the file
/// of the viewer chat (FR-3841, FR-3844).
fn file_tag(file: Option<&crate::docs::md_view::MdFileContext>, edit: bool) -> String {
    match file {
        Some(file) => format!(
            "[{} \u{b7} {}] ",
            if edit { "edit" } else { "file" },
            file.path
        ),
        None if edit => "[edit] ".to_owned(),
        None => String::new(),
    }
}

fn file_prompt_section(file: &crate::docs::md_view::MdFileContext) -> String {
    let mut section = format!("\n{ASK_FILE_HEADER}\nPath: {}\n", file.path);
    match file.content.as_deref() {
        Some(content) => {
            section.push_str("Current content:\n----- begin file -----\n");
            section.push_str(&mask_sensitive_tokens(content));
            if !content.ends_with('\n') {
                section.push('\n');
            }
            section.push_str("----- end file -----\n");
        }
        None => section.push_str(
            "Content not included (over 64 KiB or not UTF-8); read the file from the workspace.\n",
        ),
    }
    section
}

fn binding_is_active(
    state_root: &Path,
    workspace_path: &str,
    conversation_id: &str,
    agent: &str,
) -> bool {
    let db_path = state_root
        .join("repos")
        .join(crate::state_path::repo_key_for_canonical(workspace_path))
        .join("conversations.sqlite3");
    let wanted = crate::runner_id::canonical_runner_id(agent);
    matches!(
        crate::conversation::read_binding_statuses(&db_path, conversation_id),
        Ok(Some(rows)) if rows.iter().any(|(key, status)| {
            *status == crate::conversation::BindingStatus::Active
                && crate::runner_id::canonical_runner_id(key) == wanted
        })
    )
}

/// FR-3832..FR-3834: decides whether and how an ask continues the work
/// session. `None` keeps the FR-3132 item-only ask.
fn plan_ask_resume(
    store: &BoardStore,
    item: &BoardItem,
    params: &AskParams,
) -> Result<Option<AskResumePlan>, BoardError> {
    if params.revise || params.resume == ResumeMode::Off {
        return Ok(None);
    }
    let Some((link, conversation_id)) = session::work_session(item)
        .and_then(|link| Some((link, link.conversation_id.clone()?)))
        .filter(|(_, id)| session::valid_link_id(id))
    else {
        return match params.resume {
            ResumeMode::Auto => Ok(None),
            mode => Err(BoardError::Usage(format!(
                "--resume {} needs a work session; this item has none",
                mode.as_str()
            ))),
        };
    };
    let explicit_agent = params
        .agent
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty());
    let session_agent = default_ask_agent(link);
    // SPEC-dashboard-agent-pick FR-4313: an explicit agent differing from the
    // work-session agent skips auto-resume and runs a normal ask on the chosen agent.
    if params.resume == ResumeMode::Auto
        && let (Some(explicit), Some(sess)) = (explicit_agent, session_agent.as_deref())
        && crate::runner_id::canonical_runner_id(explicit)
            != crate::runner_id::canonical_runner_id(sess)
    {
        return Ok(None);
    }
    let agent = explicit_agent
        .map(str::to_owned)
        .or(session_agent)
        .ok_or_else(|| {
            BoardError::Usage("cannot tell which agent did the work; pass --agent".to_owned())
        })?;
    let live =
        item.lane == Lane::InProgress && BoardLockGuard::is_active(store.base(), "runs", &item.id);
    if live {
        if params.resume == ResumeMode::Native {
            return Err(BoardError::Conflict(
                "cannot resume the work session natively while a board run is in progress for this item"
                    .to_owned(),
            ));
        }
        return Ok(Some(AskResumePlan {
            conversation_id,
            agent,
            fork: true,
            force_fresh: false,
            expected_mode: "summary",
        }));
    }
    let active = binding_is_active(
        &params.state_root,
        &link.workspace_path,
        &conversation_id,
        &agent,
    );
    if params.resume == ResumeMode::Native && !active {
        return Err(BoardError::Conflict(format!(
            "{NO_ACTIVE_BINDING}: the work session has no active {agent} session"
        )));
    }
    let force_fresh = params.resume == ResumeMode::Fresh;
    Ok(Some(AskResumePlan {
        conversation_id,
        agent,
        fork: false,
        force_fresh,
        expected_mode: if active && !force_fresh {
            "native"
        } else {
            "summary"
        },
    }))
}

/// Conflict reason of `--resume native` without an active binding (FR-3832).
pub const NO_ACTIVE_BINDING: &str = "no_active_binding";

pub fn ask_item_prepare(store: &BoardStore, params: AskParams) -> Result<PreparedAsk, BoardError> {
    ask_item_prepare_with(store, params, AskExtra::default())
}

/// [`ask_item_prepare`] with a file in question and/or an edit turn
/// (SPEC-md-viewer-chat FR-3841..FR-3844).
pub fn ask_item_prepare_with(
    store: &BoardStore,
    mut params: AskParams,
    extra: AskExtra,
) -> Result<PreparedAsk, BoardError> {
    validate_item_id_early(&params.id)?;
    if extra.draft && params.text.trim().is_empty() {
        params.text = DRAFT_PLAN_TEXT.to_owned();
    }
    validate_message(&params.text)?;
    if extra.draft
        && (extra.edit
            || extra.file.as_deref().is_some_and(|f| !f.trim().is_empty())
            || params.revise)
    {
        return Err(BoardError::Usage(
            "draft cannot be used with edit, file or revise".to_owned(),
        ));
    }
    if params.revise && (extra.edit || extra.file.is_some()) {
        return Err(BoardError::Usage(
            "--revise cannot be used with --edit or --file".to_owned(),
        ));
    }
    let existing = store.get(&params.id)?;
    let workspace = require_item_workspace(&existing)?;
    if extra.edit
        && existing.lane == Lane::InProgress
        && BoardLockGuard::is_active(store.base(), "runs", &params.id)
    {
        return Err(BoardError::Conflict(
            "cannot edit while a board run is in progress for this item".to_owned(),
        ));
    }
    let file = match extra.file.as_deref() {
        Some(raw) => Some(
            crate::docs::md_view::md_file_context(
                raw,
                &workspace,
                extra.home.as_deref(),
                ASK_FILE_MAX_BYTES,
            )
            .map_err(md_view_error)?,
        ),
        None => None,
    };
    if extra.draft && existing.plan.is_some() {
        return Err(BoardError::Usage(
            "cannot draft a plan for an item that already has one".to_owned(),
        ));
    }
    if extra.draft
        && (existing.lane == Lane::InProgress
            || BoardLockGuard::is_active(store.base(), "runs", &params.id))
    {
        return Err(BoardError::Conflict(
            "cannot draft a plan while a run is in progress for this item".to_owned(),
        ));
    }
    if params.revise && existing.plan.is_none() {
        return Err(BoardError::Usage(
            "cannot --revise an item without a plan".to_owned(),
        ));
    }
    if params.revise
        && (existing.lane == Lane::InProgress
            || BoardLockGuard::is_active(store.base(), "runs", &params.id))
    {
        return Err(BoardError::Conflict(
            "cannot --revise while a run is in progress for this item".to_owned(),
        ));
    }
    let resume = if extra.draft {
        None
    } else {
        plan_ask_resume(store, &existing, &params)?
    };
    let guard = BoardLockGuard::acquire(
        store.base(),
        "asks",
        &params.id,
        "an ask is already running for this item",
    )?;
    let tagged = format!("{}{}", file_tag(file.as_ref(), extra.edit), params.text);
    let item = store.say(
        &params.id,
        SayRequest {
            text: tagged.chars().take(TEXT_MAX).collect(),
            from: params.by.clone(),
        },
    )?;
    Ok(PreparedAsk {
        item,
        workspace,
        guard,
        params,
        resume,
        file,
        edit: extra.edit,
        draft: extra.draft,
    })
}

/// Child argv of an ask that continues the work session (FR-3832, FR-3835):
/// always `--read-only`, never `--allow-sensitive`/`--trust-workspace-config`.
pub fn ask_resume_run_args(
    workspace: &Path,
    plan: &AskResumePlan,
    model: Option<&str>,
    item_id: &str,
) -> Vec<String> {
    let mut args = vec![
        "-C".to_owned(),
        workspace.to_string_lossy().into_owned(),
        "run".to_owned(),
        "--conversation".to_owned(),
        plan.conversation_id.clone(),
        "--agent".to_owned(),
        plan.agent.clone(),
        "--read-only".to_owned(),
        "--json".to_owned(),
    ];
    if let Some(m) = model {
        args.push("--model".to_owned());
        args.push(m.to_owned());
    }
    if plan.fork {
        args.push("--fork-summary".to_owned());
    } else if plan.force_fresh {
        args.push("--fresh-session".to_owned());
    }
    args.push("--board-item".to_owned());
    args.push(item_id.to_owned());
    args.push("-".to_owned());
    args
}

fn build_follow_up_prompt(item: &BoardItem, question: &str) -> String {
    format!(
        "Follow-up question from the decision board about \"{}\". Answer it from the work session; this turn is read-only, so do not edit files.\n\nQuestion:\n{question}\n",
        item.title
    )
}

/// Child argv of an edit turn (SPEC-md-viewer-chat FR-3842, FR-3843): the
/// write turn policy (no `--read-only`), one agent turn without spec-first,
/// and never `--allow-sensitive`, `--trust-workspace-config` or
/// `--approve-plan`. With a work session it continues that conversation
/// (hybrid resume); without one it starts a new conversation.
pub fn edit_turn_run_args(
    workspace: &Path,
    plan: Option<&AskResumePlan>,
    agent: Option<&str>,
    model: Option<&str>,
    item_id: &str,
) -> Vec<String> {
    let mut args = vec![
        "-C".to_owned(),
        workspace.to_string_lossy().into_owned(),
        "run".to_owned(),
    ];
    if let Some(plan) = plan {
        args.push("--conversation".to_owned());
        args.push(plan.conversation_id.clone());
    }
    let agent = plan.map(|p| p.agent.as_str()).or(agent);
    if let Some(a) = agent {
        args.push("--agent".to_owned());
        args.push(a.to_owned());
    }
    args.push("--no-spec-first".to_owned());
    args.push("--json".to_owned());
    if let (Some(m), Some(_)) = (model, agent) {
        args.push("--model".to_owned());
        args.push(m.to_owned());
    }
    if let Some(plan) = plan {
        if plan.force_fresh {
            args.push("--fresh-session".to_owned());
        }
        args.push("--board-item".to_owned());
        args.push(item_id.to_owned());
    }
    args.push("-".to_owned());
    args
}

fn build_edit_prompt(
    item: &BoardItem,
    request: &str,
    file: Option<&crate::docs::md_view::MdFileContext>,
    seed: Option<&str>,
) -> String {
    let mut prompt = String::new();
    if let Some(seed) = seed {
        prompt.push_str(seed);
        prompt.push_str("\n\n");
    }
    prompt.push_str(&format!(
        "Edit request from the decision board about \"{}\".",
        item.title
    ));
    if let Some(file) = file {
        prompt.push_str(&format!(" Change the file {} as requested.", file.path));
    }
    prompt.push_str(
        " Keep the changes focused on this request and do not touch unrelated files.\n\nRequest:\n",
    );
    prompt.push_str(request);
    prompt.push('\n');
    if let Some(file) = file {
        prompt.push_str(&file_prompt_section(file));
    }
    prompt
}

pub fn ask_run_args(workspace: &Path, agent: Option<&str>, model: Option<&str>) -> Vec<String> {
    let mut args = vec![
        "-C".to_owned(),
        workspace.to_string_lossy().into_owned(),
        "run".to_owned(),
        "--read-only".to_owned(),
        "--json".to_owned(),
    ];
    if let Some(a) = agent {
        args.push("--agent".to_owned());
        args.push(a.to_owned());
    }
    if let Some(m) = model {
        args.push("--model".to_owned());
        args.push(m.to_owned());
    }
    args.push("-".to_owned());
    args
}

pub fn ask_item_execute(
    store: &BoardStore,
    prepared: PreparedAsk,
) -> Result<BoardItem, BoardError> {
    ask_item_execute_report(store, prepared).map(|answer| answer.item)
}

pub fn ask_item_execute_report(
    store: &BoardStore,
    prepared: PreparedAsk,
) -> Result<AskAnswer, BoardError> {
    let PreparedAsk {
        item,
        workspace,
        guard,
        params,
        resume,
        file,
        edit,
        draft,
    } = prepared;
    if edit {
        return execute_edit_turn(store, item, workspace, guard, params, resume, file);
    }
    if draft {
        return execute_draft_plan(store, item, workspace, guard, params);
    }
    let ws_str = workspace.to_string_lossy().into_owned();
    let timeout = child_timeout();
    let started_ms = session::now_ms();
    let tag = file_tag(file.as_ref(), false);
    let file_section = file.as_ref().map(file_prompt_section).unwrap_or_default();

    if let Some(plan) = resume {
        let args = ask_resume_run_args(&workspace, &plan, params.model.as_deref(), &params.id);
        let prompt = build_follow_up_prompt(&item, &params.text) + &file_section;
        let mut outcome =
            spawn_child_dmuxai(&workspace, &args, &prompt, timeout, &params.state_root)?;
        if !plan.fork && outcome.links.conversation_id.is_none() {
            outcome.links.conversation_id = Some(plan.conversation_id.clone());
        }
        append_ask_link(
            store,
            &params.id,
            &workspace,
            started_ms,
            &outcome,
            Some(&plan.agent),
            params.model.as_deref(),
        );
        let mode = outcome
            .resume_mode
            .clone()
            .unwrap_or_else(|| plan.expected_mode.to_owned());
        let mut answer = format!("[{mode} resume · {}] ", plan.agent);
        answer.push_str(&tag);
        if plan.fork {
            answer.push_str("(new conversation; a board run is in progress) ");
        }
        answer.push_str(&ask_answer_text(outcome));
        let masked = mask_sensitive_tokens(&answer);
        let text: String = masked.chars().take(TEXT_MAX).collect();
        drop(guard);
        let item = store.say(
            &params.id,
            SayRequest {
                text,
                from: "planner".to_owned(),
            },
        )?;
        return Ok(AskAnswer::new(
            item,
            Some(ResumeReport {
                mode,
                agent: Some(plan.agent),
            }),
        ));
    }

    if !params.revise {
        let board_cfg = BoardSettings::load_user_only();
        let (cfg_agent, cfg_model) = board_cfg.planner_agent_and_model();
        let agent = params.agent.or(cfg_agent);
        let model = params.model.or(cfg_model);
        let args = ask_run_args(&workspace, agent.as_deref(), model.as_deref());

        let prompt = build_ask_prompt(&item, &params.text) + &file_section;
        let outcome = spawn_child_dmuxai(&workspace, &args, &prompt, timeout, &params.state_root)?;
        append_ask_link(
            store,
            &params.id,
            &workspace,
            started_ms,
            &outcome,
            agent.as_deref(),
            model.as_deref(),
        );
        let raw_answer = tag + &ask_answer_text(outcome);
        let masked = mask_sensitive_tokens(&raw_answer);
        let answer: String = masked.chars().take(TEXT_MAX).collect();
        // FR-3132: release the ask lock before posting the answer so an immediate run is not refused
        drop(guard);
        let item = store.say(
            &params.id,
            SayRequest {
                text: answer,
                from: "planner".to_owned(),
            },
        )?;
        return Ok(AskAnswer::new(
            item,
            Some(ResumeReport {
                mode: "off".to_owned(),
                agent,
            }),
        ));
    }

    let plan = item
        .plan
        .as_ref()
        .ok_or_else(|| BoardError::Usage("cannot --revise an item without a plan".to_owned()))?;
    let pending = ensure_pending_plan_from_copy(&params.state_root, store.base(), &plan.hash)?;
    let prompt = build_revise_prompt(&pending.prompt, &item, &params.text);
    let args = vec![
        "-C".to_owned(),
        ws_str,
        "run".to_owned(),
        "--graph".to_owned(),
        "--json".to_owned(),
        "-".to_owned(),
    ];
    let extra_env = revise_child_env(params.agent.as_deref());
    let outcome = spawn_child_dmuxai_with_env(
        &workspace,
        &args,
        &prompt,
        timeout,
        &params.state_root,
        &extra_env,
    )?;
    append_ask_link(
        store,
        &params.id,
        &workspace,
        started_ms,
        &outcome,
        params.agent.as_deref(),
        params.model.as_deref(),
    );
    if outcome.exit_code == 7
        && let Some(new_hash) = outcome.plan_hash
    {
        let updated = store.attach_plan(&params.id, &new_hash, &params.state_root, "planner")?;
        let rev = updated.plan.as_ref().map(|p| p.revision).unwrap_or(0);
        let steps = updated.plan.as_ref().map(|p| p.steps.len()).unwrap_or(0);
        let msg = format!("Revised plan to revision {rev} ({new_hash}, {steps} steps).");
        // FR-3132: release the ask lock before posting the answer so an immediate run is not refused
        drop(guard);
        return store
            .say(
                &params.id,
                SayRequest {
                    text: msg,
                    from: "planner".to_owned(),
                },
            )
            .map(|item| AskAnswer::new(item, None));
    }

    let mut msg = format!(
        "Plan revision failed (exit {}); no revision attached.",
        outcome.exit_code
    );
    if let Some(summary) = outcome.summary.as_deref().filter(|s| !s.trim().is_empty()) {
        let masked = mask_sensitive_tokens(summary);
        let clipped: String = masked.chars().take(2000).collect();
        msg.push(' ');
        msg.push_str(&clipped);
    }
    // FR-3132: release the ask lock before posting the answer so an immediate run is not refused
    drop(guard);
    store
        .say(
            &params.id,
            SayRequest {
                text: msg,
                from: "planner".to_owned(),
            },
        )
        .map(|item| AskAnswer::new(item, None))
}

/// Draft a plan for a planless card (SPEC-board-make-plan FR-4720, FR-4725).
/// Same child as revise (`run --graph --json -` plus [`revise_child_env`]),
/// then [`BoardStore::attach_plan`]. Does not decide, approve, or start a run.
fn execute_draft_plan(
    store: &BoardStore,
    item: BoardItem,
    workspace: PathBuf,
    guard: BoardLockGuard,
    params: AskParams,
) -> Result<AskAnswer, BoardError> {
    let ws_str = workspace.to_string_lossy().into_owned();
    let timeout = child_timeout();
    let started_ms = session::now_ms();
    let prompt = build_draft_prompt(&item);
    let args = vec![
        "-C".to_owned(),
        ws_str,
        "run".to_owned(),
        "--graph".to_owned(),
        "--json".to_owned(),
        "-".to_owned(),
    ];
    let extra_env = revise_child_env(params.agent.as_deref());
    let outcome = spawn_child_dmuxai_with_env(
        &workspace,
        &args,
        &prompt,
        timeout,
        &params.state_root,
        &extra_env,
    )?;
    append_ask_link(
        store,
        &params.id,
        &workspace,
        started_ms,
        &outcome,
        params.agent.as_deref(),
        params.model.as_deref(),
    );
    if outcome.exit_code == 7
        && let Some(new_hash) = outcome.plan_hash
    {
        let updated = store.attach_plan(&params.id, &new_hash, &params.state_root, "planner")?;
        let rev = updated.plan.as_ref().map(|p| p.revision).unwrap_or(0);
        let steps = updated.plan.as_ref().map(|p| p.steps.len()).unwrap_or(0);
        let msg = format!("Drafted plan (revision {rev}, {new_hash}, {steps} steps).");
        drop(guard);
        return store
            .say(
                &params.id,
                SayRequest {
                    text: msg,
                    from: "planner".to_owned(),
                },
            )
            .map(|item| AskAnswer::new(item, None));
    }

    let mut msg = format!(
        "Plan draft failed (exit {}); no plan attached.",
        outcome.exit_code
    );
    if let Some(summary) = outcome.summary.as_deref().filter(|s| !s.trim().is_empty()) {
        let masked = mask_sensitive_tokens(summary);
        let clipped: String = masked.chars().take(2000).collect();
        msg.push(' ');
        msg.push_str(&clipped);
    }
    drop(guard);
    store
        .say(
            &params.id,
            SayRequest {
                text: msg,
                from: "planner".to_owned(),
            },
        )
        .map(|item| AskAnswer::new(item, None))
}

/// Edit turn in the work session (SPEC-md-viewer-chat FR-3842..FR-3844). It
/// only appends a thread message and an `ask` session link with
/// `mode: "edit"`; lane, plan, decision and checked record stay as they are.
fn execute_edit_turn(
    store: &BoardStore,
    item: BoardItem,
    workspace: PathBuf,
    guard: BoardLockGuard,
    params: AskParams,
    resume: Option<AskResumePlan>,
    file: Option<crate::docs::md_view::MdFileContext>,
) -> Result<AskAnswer, BoardError> {
    let started_ms = session::now_ms();
    let (agent, model) = match &resume {
        Some(plan) => (Some(plan.agent.clone()), params.model.clone()),
        None => {
            let (cfg_agent, cfg_model) = BoardSettings::load_user_only().planner_agent_and_model();
            let agent = params.agent.clone().or(cfg_agent);
            let model = params.model.clone().or(cfg_model);
            (agent, model)
        }
    };
    let seed = resume
        .is_none()
        .then(|| super::resume::item_seed_summary(&item));
    let args = edit_turn_run_args(
        &workspace,
        resume.as_ref(),
        agent.as_deref(),
        model.as_deref(),
        &params.id,
    );
    let prompt = build_edit_prompt(&item, &params.text, file.as_ref(), seed.as_deref());
    let before = session::change_snapshot(&workspace);
    let mut outcome = spawn_child_dmuxai(
        &workspace,
        &args,
        &prompt,
        child_timeout(),
        &params.state_root,
    )?;
    let after = session::change_snapshot(&workspace);
    let changed = session::changed_paths(before.as_ref(), after.as_ref(), EDIT_CHANGED_PATHS_MAX);
    if let Some(plan) = &resume
        && outcome.links.conversation_id.is_none()
    {
        outcome.links.conversation_id = Some(plan.conversation_id.clone());
    }

    let mut link = session::running_link(SessionKind::Ask, &workspace, started_ms);
    link.agent = agent.clone();
    link.model = model.clone();
    link.mode = Some("edit".to_owned());
    let link = session::finished_link(
        link,
        outcome.run_id.as_deref(),
        outcome.exit_code,
        &outcome.links,
        session::md_paths_of(&changed),
    );
    let _ = store.append_session(&params.id, link, "planner");

    let mode = outcome
        .resume_mode
        .clone()
        .or_else(|| resume.as_ref().map(|p| p.expected_mode.to_owned()))
        .unwrap_or_else(|| "summary".to_owned());
    let agent_label = agent
        .clone()
        .or_else(|| outcome.links.agent.clone())
        .unwrap_or_else(|| "default".to_owned());
    let mut text = format!(
        "[{mode} resume \u{b7} {agent_label}] {}",
        file_tag(file.as_ref(), true)
    );
    if resume.is_none() {
        text.push_str("(new conversation seeded with a summary) ");
    }
    text.push_str(&edit_answer_text(&outcome));
    if changed.is_empty() {
        text.push_str("\n\nNo files changed.");
    } else {
        text.push_str("\n\nChanged files:");
        for path in &changed {
            text.push_str("\n- ");
            text.push_str(path);
        }
    }
    let masked = mask_sensitive_tokens(&text);
    drop(guard);
    let item = store.say(
        &params.id,
        SayRequest {
            text: masked.chars().take(TEXT_MAX).collect(),
            from: "planner".to_owned(),
        },
    )?;
    Ok(AskAnswer {
        item,
        resume: Some(ResumeReport {
            mode,
            agent: Some(agent_label),
        }),
        changed_paths: changed,
    })
}

fn edit_answer_text(outcome: &ChildOutcome) -> String {
    let detail = outcome
        .summary
        .as_deref()
        .or(outcome.text.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(2000).collect::<String>());
    match outcome.exit_code {
        0 => outcome
            .text
            .clone()
            .or_else(|| outcome.summary.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "edit turn finished".to_owned()),
        code => {
            let mut msg = if code == 7 {
                EDIT_NEEDS_APPROVAL.to_owned()
            } else {
                format!("edit failed (exit {code})")
            };
            if let Some(detail) = detail {
                msg.push_str(": ");
                msg.push_str(&detail);
            }
            msg
        }
    }
}

fn ask_answer_text(outcome: ChildOutcome) -> String {
    if outcome.exit_code == 0 {
        return outcome
            .text
            .or(outcome.summary)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "planner ask returned empty response".to_owned());
    }
    let mut msg = format!("planner ask failed (exit {})", outcome.exit_code);
    if let Some(detail) = outcome
        .summary
        .or(outcome.text)
        .filter(|s| !s.trim().is_empty())
    {
        let clipped: String = detail.chars().take(2000).collect();
        msg.push_str(": ");
        msg.push_str(&clipped);
    }
    msg
}

/// Record a finished `board ask` or intake planning run as an `ask` session
/// link (SPEC-board-work-session FR-3822, SPEC-board-intake FR-3861).
/// Best-effort: a store error never hides the planner answer.
fn append_ask_link(
    store: &BoardStore,
    id: &str,
    workspace: &Path,
    started_ms: u64,
    outcome: &ChildOutcome,
    agent: Option<&str>,
    model: Option<&str>,
) {
    append_ask_link_with_md(
        store,
        id,
        workspace,
        started_ms,
        outcome,
        agent,
        model,
        Vec::new(),
    );
}

#[allow(clippy::too_many_arguments)]
fn append_ask_link_with_md(
    store: &BoardStore,
    id: &str,
    workspace: &Path,
    started_ms: u64,
    outcome: &ChildOutcome,
    agent: Option<&str>,
    model: Option<&str>,
    md_paths: Vec<String>,
) {
    let mut link = session::running_link(SessionKind::Ask, workspace, started_ms);
    link.agent = agent.map(str::to_owned);
    link.model = model.map(str::to_owned);
    let link = session::finished_link(
        link,
        outcome.run_id.as_deref(),
        outcome.exit_code,
        &outcome.links,
        md_paths,
    );
    let _ = store.append_session(id, link, "planner");
}

pub fn ask_item(store: &BoardStore, params: AskParams) -> Result<BoardItem, BoardError> {
    ask_item_report(store, params).map(|answer| answer.item)
}

pub fn ask_item_report(store: &BoardStore, params: AskParams) -> Result<AskAnswer, BoardError> {
    ask_item_report_with(store, params, AskExtra::default())
}

pub fn ask_item_report_with(
    store: &BoardStore,
    params: AskParams,
    extra: AskExtra,
) -> Result<AskAnswer, BoardError> {
    let prepared = ask_item_prepare_with(store, params, extra)?;
    ask_item_execute_report(store, prepared)
}

pub struct RunParams {
    pub id: String,
    pub expected_plan_hash: Option<String>,
    pub by: String,
    pub state_root: PathBuf,
}

pub struct PreparedRun {
    pub item: BoardItem,
    pub workspace: PathBuf,
    pub plan_hash: String,
    pub prompt: String,
    pub guard: BoardLockGuard,
    pub by: String,
    pub state_root: PathBuf,
    launch_token: String,
}

impl PreparedRun {
    /// The raw one-time launch token whose SHA-256 is in the run lock. It is
    /// only ever handed to the detached child through [`LAUNCH_TOKEN_ENV`].
    pub fn launch_token(&self) -> &str {
        &self.launch_token
    }
}

pub fn run_item_prepare(store: &BoardStore, params: RunParams) -> Result<PreparedRun, BoardError> {
    validate_item_id_early(&params.id)?;
    if params.by == "planner" {
        return Err(BoardError::Forbidden("planner cannot run items".to_owned()));
    }
    if BoardLockGuard::is_active(store.base(), "asks", &params.id) {
        return Err(BoardError::Conflict(
            "an ask is currently in progress for this item".to_owned(),
        ));
    }
    let guard = BoardLockGuard::acquire(
        store.base(),
        "runs",
        &params.id,
        "a run is already in progress for this item",
    )?;
    let item = store.get(&params.id)?;
    if item.lane == Lane::InProgress {
        return Err(BoardError::Conflict(
            "item is already in_progress".to_owned(),
        ));
    }
    let plan = item
        .plan
        .as_ref()
        .ok_or_else(|| BoardError::Conflict("item has no plan".to_owned()))?;
    if let Some(expected) = params.expected_plan_hash.as_deref()
        && expected != plan.hash
    {
        return Err(BoardError::Conflict(
            "plan hash does not match the current plan".to_owned(),
        ));
    }
    match item.lane {
        Lane::Auto => {}
        Lane::Approved => {
            let decision = item
                .decision
                .as_ref()
                .ok_or_else(|| BoardError::Conflict("approved item has no decision".to_owned()))?;
            if decision.verdict != Verdict::Approve {
                return Err(BoardError::Conflict(
                    "approved item decision verdict must be approve".to_owned(),
                ));
            }
            if decision.by != "owner" {
                return Err(BoardError::Forbidden(
                    "bots may only run items approved by owner or in the auto lane".to_owned(),
                ));
            }
            if decision.plan_hash.as_deref() != Some(plan.hash.as_str()) {
                return Err(BoardError::Conflict(
                    "decision plan hash does not match the current plan".to_owned(),
                ));
            }
        }
        _ => {
            return Err(BoardError::Conflict(format!(
                "item in lane '{}' cannot be run (must be approved or auto)",
                item.lane.as_str()
            )));
        }
    }
    let workspace = require_item_workspace(&item)?;
    let pending = ensure_pending_plan_from_copy(&params.state_root, store.base(), &plan.hash)?;
    let plan_hash = plan.hash.clone();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let launch_token = generate_launch_token();
    write_run_lock(
        store.base(),
        &params.id,
        &RunLock {
            pid: std::process::id(),
            token_sha256: Some(launch_token_sha256(&launch_token)),
            plan_hash: plan_hash.clone(),
            actor: params.by.clone(),
            created_ms: now,
            prepared_lane: Some(item.lane),
        },
    )?;
    let in_progress_item =
        store.move_lane(&params.id, Lane::InProgress, &params.by, Some(item.version))?;

    if let Ok(all_items) = store.list(&ListFilter {
        include_all: true,
        ..Default::default()
    }) {
        prune_old_plan_copies(store.base(), &all_items, now);
    }

    Ok(PreparedRun {
        item: in_progress_item,
        workspace,
        plan_hash,
        prompt: pending.prompt,
        guard,
        by: params.by,
        state_root: params.state_root,
        launch_token,
    })
}

pub fn run_item_execute(
    store: &BoardStore,
    prepared: PreparedRun,
) -> Result<BoardItem, BoardError> {
    let PreparedRun {
        item,
        workspace,
        plan_hash,
        prompt,
        guard,
        by,
        state_root,
        launch_token: _,
    } = prepared;
    let _guard = guard;
    let normalized_prompt = normalize_plan_prompt(&prompt);
    let args = vec![
        "-C".to_owned(),
        workspace.to_string_lossy().into_owned(),
        "run".to_owned(),
        "--graph".to_owned(),
        "--approve-plan-id".to_owned(),
        plan_hash.clone(),
        "--json".to_owned(),
        "-".to_owned(),
    ];
    // FR-3850: a failed event write must not stop the run.
    let _ = store.record_run_started(&item.id, &by);
    // SPEC-board-work-session FR-3820, FR-3821: session writes are best-effort
    // and never block recording the run result.
    let started_ms = session::now_ms();
    let running = session::running_link(SessionKind::Run, &workspace, started_ms);
    let _ = store.append_session(&item.id, running.clone(), &by);
    let before = session::md_snapshot(&workspace);
    let outcome = match spawn_child_dmuxai_for_item(
        &workspace,
        &args,
        &normalized_prompt,
        child_timeout(),
        &state_root,
        Some((store.base(), &item.id)),
    ) {
        Ok(outcome) => outcome,
        Err(err) => {
            let failed = session::finished_link(running, None, 1, &Default::default(), Vec::new());
            let _ = store.finish_session(&item.id, started_ms, failed, &by);
            let _ =
                store.record_run_result(&item.id, None, 1, Some(&err.to_string()), &by, &plan_hash);
            return Err(err);
        }
    };
    let md_paths =
        session::changed_md_paths(before.as_ref(), session::md_snapshot(&workspace).as_ref());
    let finished = session::finished_link(
        running,
        outcome.run_id.as_deref(),
        outcome.exit_code,
        &outcome.links,
        md_paths,
    );
    let _ = store.finish_session(&item.id, started_ms, finished, &by);
    store.record_run_result(
        &item.id,
        outcome.run_id.as_deref(),
        outcome.exit_code,
        outcome.summary.as_deref(),
        &by,
        &plan_hash,
    )
}

/// Point the run lock at the detached child while its token is still unused,
/// so a stale-lock check sees a dead child as stale (FR-3808).
fn record_launched_pid(store: &BoardStore, lock_path: &Path, pid: u32) {
    let _ = store.with_store_lock(|| {
        if let Some(mut lock) = read_lock_at(lock_path)
            && lock.token_sha256.is_some()
        {
            lock.pid = pid;
            write_lock_at(store.base(), lock_path, &lock)?;
        }
        Ok(())
    });
}

/// State dir, run id and launch token env plus `setsid` for a detached board
/// child (FR-3133, FR-3800).
fn apply_detached_child(cmd: &mut Command, state_root: &Path, launch_token: &str) {
    apply_state_dir_env(cmd, state_root);
    let run_id = std::env::var(crate::term::policy::RUN_ID_ENV)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(crate::run_journal::generate_run_id);
    cmd.env(crate::term::policy::RUN_ID_ENV, run_id);
    cmd.env(LAUNCH_TOKEN_ENV, launch_token);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid() is async-signal-safe and detaches into a new session.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
}

/// Wait for the detached child on a background thread so a long-lived parent
/// (MCP server, dashboard) never keeps a zombie (FR-3808).
fn reap_detached_child(mut child: std::process::Child) {
    let _ = thread::Builder::new()
        .name("board-run-reaper".to_owned())
        .spawn(move || {
            let _ = child.wait();
        });
}

/// Spawn a detached OS subprocess (`setsid` + null stdio) running the hidden
/// `board run <id> --exec-prepared --plan-hash H --by ACTOR` command, and
/// return immediately with the `in_progress` item (FR-3133). The launch token
/// travels only in [`LAUNCH_TOKEN_ENV`]; `--by` is informational (FR-3800,
/// FR-3801).
pub fn launch_detached_board_run(
    store: &BoardStore,
    prepared: PreparedRun,
) -> Result<BoardItem, BoardError> {
    let bin = match resolve_self_bin() {
        Ok(bin) => bin,
        Err(err) => {
            let _ = store.record_run_result(
                &prepared.item.id,
                None,
                1,
                Some(&err.to_string()),
                &prepared.by,
                &prepared.plan_hash,
            );
            return Err(err);
        }
    };
    let mut cmd = Command::new(&bin);
    cmd.arg("board")
        .arg("run")
        .arg(&prepared.item.id)
        .arg("--exec-prepared")
        .arg("--plan-hash")
        .arg(&prepared.plan_hash)
        .arg("--by")
        .arg(&prepared.by)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    apply_detached_child(&mut cmd, &prepared.state_root, &prepared.launch_token);
    match cmd.spawn() {
        Ok(child) => {
            record_launched_pid(
                store,
                &run_lock_path(store.base(), &prepared.item.id),
                child.id(),
            );
            reap_detached_child(child);
            prepared.guard.disarm();
            Ok(prepared.item)
        }
        Err(e) => {
            let msg = format!("failed to spawn detached board run: {e}");
            let _ = store.record_run_result(
                &prepared.item.id,
                None,
                1,
                Some(&msg),
                &prepared.by,
                &prepared.plan_hash,
            );
            Err(BoardError::Internal(msg))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AutoRunOutcome {
    pub started: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl AutoRunOutcome {
    pub fn not_started() -> Self {
        Self {
            started: false,
            reason: None,
        }
    }
}

/// Start a detached `board run` immediately after an owner `approve` decision
/// when the item has a plan, `[board] auto_run_on_approve` is enabled, and
/// launching is allowed (SPEC-board-approve-autorun FR-3232..FR-3235, NFR-3230).
/// Never writes a `decision` or `checked` record and never moves into
/// `approved` or `rejected`.
pub fn auto_run_after_owner_approve(
    store: &BoardStore,
    item: &BoardItem,
    state_root: &Path,
    launch_allowed: bool,
) -> AutoRunOutcome {
    let Some(decision) = item.decision.as_ref() else {
        return AutoRunOutcome::not_started();
    };
    if decision.verdict != Verdict::Approve || decision.by != "owner" {
        return AutoRunOutcome::not_started();
    }
    if item.plan.is_none() {
        return AutoRunOutcome::not_started();
    }
    let settings = BoardSettings::load_user_only();
    if !settings.auto_run_on_approve {
        return AutoRunOutcome {
            started: false,
            reason: Some("auto_run_on_approve is false".to_owned()),
        };
    }
    if !launch_allowed {
        let reason = "view-only dashboard".to_owned();
        let _ = store.append_run_message(&item.id, &format!("auto-run skipped: {reason}"));
        return AutoRunOutcome {
            started: false,
            reason: Some(reason),
        };
    }
    let prepared = match run_item_prepare(
        store,
        RunParams {
            id: item.id.clone(),
            expected_plan_hash: decision.plan_hash.clone(),
            by: "owner".to_owned(),
            state_root: state_root.to_path_buf(),
        },
    ) {
        Ok(prepared) => prepared,
        Err(err) => {
            let reason = mask_sensitive_tokens(&err.to_string());
            let _ = store.append_run_message(&item.id, &format!("auto-run skipped: {reason}"));
            return AutoRunOutcome {
                started: false,
                reason: Some(reason),
            };
        }
    };
    match launch_detached_board_run(store, prepared) {
        Ok(_) => AutoRunOutcome {
            started: true,
            reason: None,
        },
        Err(err) => {
            let reason = mask_sensitive_tokens(&err.to_string());
            let _ = store.append_run_message(&item.id, &format!("auto-run skipped: {reason}"));
            AutoRunOutcome {
                started: false,
                reason: Some(reason),
            }
        }
    }
}

/// FR-3802: a prepared run executes only for an owner approval of exactly this
/// plan, or for an item that was in the `auto` lane when it was prepared.
fn ensure_prepared_run_allowed(
    item: &BoardItem,
    lock: &RunLock,
    plan_hash: &str,
) -> Result<(), BoardError> {
    if lock.prepared_lane == Some(Lane::Auto) {
        return Ok(());
    }
    let approved_by_owner = item
        .decision
        .as_ref()
        .is_some_and(|d| d.verdict == Verdict::Approve && d.by == "owner");
    if !approved_by_owner {
        return Err(BoardError::Forbidden(
            "prepared runs need an owner approval or an auto lane item".to_owned(),
        ));
    }
    if item.decision.as_ref().and_then(|d| d.plan_hash.as_deref()) != Some(plan_hash) {
        return Err(BoardError::Conflict(
            "decision plan hash does not match the prepared plan".to_owned(),
        ));
    }
    Ok(())
}

/// Execute a previously prepared `in_progress` board run inside the detached
/// `--exec-prepared` subprocess and record its result (FR-3133). The caller
/// presents the launch token; the actor comes from the run lock (FR-3801).
pub fn run_item_execute_prepared(
    store: &BoardStore,
    id: &str,
    plan_hash: &str,
    launch_token: Option<&str>,
    state_root: &Path,
) -> Result<BoardItem, BoardError> {
    validate_item_id_early(id)?;
    if !valid_pending_plan_hash(plan_hash) {
        return Err(BoardError::Usage(
            "plan hash must be 16 lowercase hex characters".to_owned(),
        ));
    }
    let (guard, lock) = BoardLockGuard::take_over(store, id, plan_hash, launch_token)?;
    let by = lock.actor.as_str();
    if by == "planner" || (by != "owner" && !by.starts_with("bot:")) {
        return Err(BoardError::Forbidden(
            "prepared run has no valid actor".to_owned(),
        ));
    }
    let item = store.get(id)?;
    if item.lane != Lane::InProgress {
        return Err(BoardError::Conflict(format!(
            "item in lane '{}' is not in_progress",
            item.lane.as_str()
        )));
    }
    let current_hash = item.plan.as_ref().map(|p| p.hash.as_str());
    if current_hash != Some(plan_hash) {
        let msg = "plan hash does not match the current plan";
        let _ = store.record_run_result(id, None, 1, Some(msg), by, plan_hash);
        return Err(BoardError::Conflict(msg.to_owned()));
    }
    ensure_prepared_run_allowed(&item, &lock, plan_hash)?;
    let workspace = match require_item_workspace(&item) {
        Ok(ws) => ws,
        Err(err) => {
            let _ = store.record_run_result(id, None, 1, Some(&err.to_string()), by, plan_hash);
            return Err(err);
        }
    };
    let pending = match ensure_pending_plan_from_copy(state_root, store.base(), plan_hash) {
        Ok(p) => p,
        Err(err) => {
            let _ = store.record_run_result(id, None, 1, Some(&err.to_string()), by, plan_hash);
            return Err(err);
        }
    };
    run_item_execute(
        store,
        PreparedRun {
            item,
            workspace,
            plan_hash: plan_hash.to_owned(),
            prompt: pending.prompt,
            guard,
            by: by.to_owned(),
            state_root: state_root.to_path_buf(),
            launch_token: String::new(),
        },
    )
}

const PLANNING_ERROR_MAX: usize = 500;
const PLANNING_DETAIL_MAX: usize = 2000;

fn masked_clip(text: &str, max: usize) -> String {
    mask_sensitive_tokens(text.trim())
        .chars()
        .take(max)
        .collect()
}

/// Intake planner child argv: always plan, never approve or widen trust
/// (SPEC-board-intake FR-3861, FR-3864, FR-3866).
pub fn intake_run_args(workspace: &Path) -> Vec<String> {
    vec![
        "-C".to_owned(),
        workspace.to_string_lossy().into_owned(),
        "run".to_owned(),
        "--graph".to_owned(),
        "--plan-only".to_owned(),
        "--json".to_owned(),
        "-".to_owned(),
    ]
}

/// Whether `board add --prompt` waits for the planner (CLI) or returns at
/// once with `planning.state = planning` (`--detach`, MCP, HTTP).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntakeMode {
    Blocking,
    Detached,
}

/// An intake planning run holding `runs/<id>.plan.lock` (FR-3864).
pub struct PreparedIntake {
    pub id: String,
    guard: BoardLockGuard,
    launch_token: String,
}

fn record_intake_failure(
    store: &BoardStore,
    id: &str,
    started_ms: u64,
    error: &str,
) -> Result<BoardItem, BoardError> {
    let detail = masked_clip(error, PLANNING_DETAIL_MAX);
    store.set_planning(
        id,
        Planning {
            state: PlanningState::Failed,
            started_ms,
            ended_ms: Some(session::now_ms()),
            plan_source: None,
            error: Some(masked_clip(error, PLANNING_ERROR_MAX)),
            warning: None,
            interview_id: None,
            interview_round: None,
            interview_docs: None,
            interview_questions: Vec::new(),
        },
        Some(&format!("Planning failed: {detail}")),
    )
}

/// `board add --prompt` (SPEC-board-intake FR-3861, FR-3863): create the item,
/// mark it `planning` and run the planner on `prompt` in its workspace. An
/// existing item with the same key is returned without a second planning run.
pub fn intake_add(
    store: &BoardStore,
    req: AddItemRequest,
    prompt: &str,
    mode: IntakeMode,
) -> Result<BoardItem, BoardError> {
    if req.plan_hash.is_some() {
        return Err(BoardError::Usage(
            "--prompt cannot be used with --plan-hash".to_owned(),
        ));
    }
    if prompt.trim().is_empty() {
        return Err(BoardError::Usage("prompt must not be empty".to_owned()));
    }
    let workspace = req
        .workspace
        .clone()
        .ok_or_else(|| BoardError::Usage("a prompt intake needs a workspace".to_owned()))?;
    if !workspace.is_dir() {
        return Err(BoardError::Usage(format!(
            "board item workspace '{}' does not exist",
            workspace.display()
        )));
    }
    let state_root = req.state_root.clone();
    let (item, created) = store.add_reporting_created(req)?;
    if !created {
        return Ok(item);
    }
    let started_ms = session::now_ms();
    store.set_planning(
        &item.id,
        Planning {
            state: PlanningState::Planning,
            started_ms,
            ended_ms: None,
            plan_source: None,
            error: None,
            warning: None,
            interview_id: None,
            interview_round: None,
            interview_docs: None,
            interview_questions: Vec::new(),
        },
        None,
    )?;
    let prepared = match intake_prepare(store, &item.id) {
        Ok(prepared) => prepared,
        Err(err) => {
            let _ = record_intake_failure(store, &item.id, started_ms, &err.to_string());
            return Err(err);
        }
    };
    match mode {
        IntakeMode::Blocking => intake_execute(store, prepared, prompt, &state_root),
        IntakeMode::Detached => launch_detached_intake(store, prepared, prompt, &state_root),
    }
}

/// Take the per-item planning lock (FR-3864): a second planning run on the
/// same item is a conflict (exit 4 / HTTP 409).
pub fn intake_prepare(store: &BoardStore, id: &str) -> Result<PreparedIntake, BoardError> {
    validate_item_id_early(id)?;
    let guard = BoardLockGuard::acquire(
        store.base(),
        "runs",
        &intake_lock_id(id),
        "a planning run is already in progress for this item",
    )?;
    let launch_token = generate_launch_token();
    write_lock_at(
        store.base(),
        &intake_lock_path(store.base(), id),
        &RunLock {
            pid: std::process::id(),
            token_sha256: Some(launch_token_sha256(&launch_token)),
            plan_hash: String::new(),
            actor: "planner".to_owned(),
            created_ms: session::now_ms(),
            prepared_lane: None,
        },
    )?;
    Ok(PreparedIntake {
        id: id.to_owned(),
        guard,
        launch_token,
    })
}

/// Run `dmuxai -C <ws> run --graph --plan-only --json -` and attach the plan
/// of an exit 7 (FR-3106 validation, FR-3130 plan copy); any other result marks
/// the planning `failed` with a masked error (FR-3861, FR-3862).
pub fn intake_execute(
    store: &BoardStore,
    prepared: PreparedIntake,
    prompt: &str,
    state_root: &Path,
) -> Result<BoardItem, BoardError> {
    let PreparedIntake { id, guard, .. } = prepared;
    let _guard = guard;
    let item = store.get(&id)?;
    let started_ms = item
        .planning
        .as_ref()
        .map(|p| p.started_ms)
        .unwrap_or_else(session::now_ms);
    let workspace = match require_item_workspace(&item) {
        Ok(ws) => ws,
        Err(err) => {
            let _ = record_intake_failure(store, &id, started_ms, &err.to_string());
            return Err(err);
        }
    };
    let session_started_ms = session::now_ms();
    // SPEC-grill-interview FR-3912: a continued intake resumes its interview.
    let mut args = intake_run_args(&workspace);
    let continued = item.planning.clone().filter(|p| {
        p.interview_id
            .as_deref()
            .is_some_and(crate::graph::interview::valid_interview_id)
    });
    if let Some(interview_id) = continued.as_ref().and_then(|p| p.interview_id.as_deref()) {
        let at = args.len() - 1;
        args.insert(at, "--interview".to_owned());
        args.insert(at + 1, interview_id.to_owned());
    }
    let outcome = match spawn_child_dmuxai_for_item(
        &workspace,
        &args,
        prompt,
        child_timeout(),
        state_root,
        Some((store.base(), &id)),
    ) {
        Ok(outcome) => outcome,
        Err(err) => {
            let _ = record_intake_failure(store, &id, started_ms, &err.to_string());
            return Err(err);
        }
    };
    // FR-3906: the planning session links the SPEC/PLAN/TASKS it wrote.
    let doc_paths = outcome
        .interview
        .as_ref()
        .and_then(|interview| interview.docs.as_ref())
        .map(|docs| {
            [
                Some(&docs.spec_path),
                Some(&docs.plan_path),
                docs.tasks_path.as_ref(),
            ]
            .into_iter()
            .flatten()
            .cloned()
            .collect()
        })
        .unwrap_or_default();
    append_ask_link_with_md(
        store,
        &id,
        &workspace,
        session_started_ms,
        &outcome,
        None,
        None,
        doc_paths,
    );
    if outcome.exit_code == crate::agent_api::exit::INTERVIEW_REQUIRED
        && let Some(interview) = outcome.interview.as_ref()
    {
        return store.record_interview_event(
            Some(&id),
            None,
            &InterviewEvent {
                confirmed: false,
                interview_id: &interview.interview_id,
                round: interview.round,
                hint: interview.hint.as_deref(),
                docs: None,
                questions: &interview.questions,
                planning_started_ms: Some(started_ms),
            },
        );
    }
    // FR-3912: a timed-out continuation keeps the persisted interview open;
    // the owner continues it from the board.
    if outcome.exit_code == 124
        && let Some(planning) = continued
    {
        let error = "planner timed out (exit 124) while continuing the grill interview";
        return store.set_planning(
            &id,
            Planning {
                state: PlanningState::Interviewing,
                ended_ms: Some(session::now_ms()),
                error: Some(error.to_owned()),
                ..planning
            },
            Some(&format!("{error}; continue the interview to retry.")),
        );
    }
    let hash = match outcome.plan_hash.as_deref() {
        Some(hash) if outcome.exit_code == 7 => hash.to_owned(),
        _ => {
            let mut error = if outcome.exit_code == 124 {
                "planner timed out (exit 124)".to_owned()
            } else {
                format!("planner exited {}", outcome.exit_code)
            };
            if outcome.exit_code == 7 {
                error.push_str(" without a plan hash");
            }
            if let Some(detail) = outcome
                .summary
                .as_deref()
                .or(outcome.text.as_deref())
                .filter(|s| !s.trim().is_empty())
            {
                error.push_str(": ");
                error.push_str(detail);
            }
            return record_intake_failure(store, &id, started_ms, &error);
        }
    };
    let attached = match store.attach_plan(&id, &hash, state_root, "planner") {
        Ok(item) => item,
        Err(err) => {
            return record_intake_failure(
                store,
                &id,
                started_ms,
                &format!("could not attach plan {hash}: {err}"),
            );
        }
    };
    let fallback = outcome.plan_source.as_deref() == Some("fallback");
    let steps = attached.plan.as_ref().map_or(0, |p| p.steps.len());
    let hash = attached.plan.as_ref().map_or(hash, |p| p.hash.clone());
    let mut message = format!(
        "Planned {steps} step{} (plan {hash}).",
        if steps == 1 { "" } else { "s" }
    );
    if fallback {
        message.push_str(&format!(" Warning: {FALLBACK_PLAN_WARNING}."));
        if let Some(error) = outcome
            .planner_error
            .as_deref()
            .filter(|e| !e.trim().is_empty())
        {
            message.push_str(" Planner error: ");
            message.push_str(&masked_clip(error, PLANNING_ERROR_MAX));
        }
    }
    store.set_planning(
        &id,
        Planning {
            state: PlanningState::Planned,
            started_ms,
            ended_ms: Some(session::now_ms()),
            plan_source: Some(if fallback { "fallback" } else { "planner" }.to_owned()),
            error: None,
            warning: fallback.then(|| FALLBACK_PLAN_WARNING.to_owned()),
            interview_id: outcome.interview.as_ref().map(|i| i.interview_id.clone()),
            interview_round: outcome.interview.as_ref().and_then(|i| i.round),
            interview_docs: outcome.interview.as_ref().and_then(|i| i.docs.clone()),
            interview_questions: Vec::new(),
        },
        Some(&message),
    )?;
    if let Some(interview) = outcome.interview.as_ref().filter(|i| i.docs.is_some()) {
        return store.record_interview_event(
            Some(&id),
            None,
            &InterviewEvent {
                confirmed: true,
                interview_id: &interview.interview_id,
                round: interview.round,
                hint: None,
                docs: interview.docs.as_ref(),
                questions: &[],
                planning_started_ms: None,
            },
        );
    }
    store.get(&id)
}

/// SPEC-grill-interview FR-3912: after the owner answered or confirmed, run
/// the intake planner again on the item's interview; it stops at the next
/// round (`interviewing`) or attaches the plan on exit 7 (`planned`).
pub fn intake_continue(
    store: &BoardStore,
    id: &str,
    prompt: &str,
    state_root: &Path,
) -> Result<BoardItem, BoardError> {
    validate_item_id_early(id)?;
    let item = store.get(id)?;
    let Some(planning) = item
        .planning
        .clone()
        .filter(|p| p.state == PlanningState::Interviewing && p.interview_id.is_some())
    else {
        return Err(BoardError::Conflict(
            "item is not waiting on a grill interview".to_owned(),
        ));
    };
    let prepared = intake_prepare(store, id)?;
    store.set_planning(
        id,
        Planning {
            state: PlanningState::Planning,
            ended_ms: None,
            error: None,
            ..planning
        },
        None,
    )?;
    intake_execute(store, prepared, prompt, state_root)
}

/// Spawn the detached hidden `board intake <id>` (setsid, prompt on stdin,
/// launch token only in [`LAUNCH_TOKEN_ENV`]) and return the `planning` item.
pub fn launch_detached_intake(
    store: &BoardStore,
    prepared: PreparedIntake,
    prompt: &str,
    state_root: &Path,
) -> Result<BoardItem, BoardError> {
    let started_ms = store
        .get(&prepared.id)
        .ok()
        .and_then(|item| item.planning.map(|p| p.started_ms))
        .unwrap_or_else(session::now_ms);
    let fail = |msg: String| {
        let _ = record_intake_failure(store, &prepared.id, started_ms, &msg);
        BoardError::Internal(msg)
    };
    let bin = resolve_self_bin().map_err(|err| fail(err.to_string()))?;
    let mut cmd = Command::new(&bin);
    cmd.arg("board")
        .arg("intake")
        .arg(&prepared.id)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    apply_detached_child(&mut cmd, state_root, &prepared.launch_token);
    let mut child = cmd
        .spawn()
        .map_err(|e| fail(format!("failed to spawn detached planning run: {e}")))?;
    // Written before returning: a CLI parent exits right after this call.
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(prompt.as_bytes());
    }
    record_launched_pid(
        store,
        &intake_lock_path(store.base(), &prepared.id),
        child.id(),
    );
    reap_detached_child(child);
    let PreparedIntake { id, guard, .. } = prepared;
    guard.disarm();
    store.get(&id)
}

/// Body of the detached `board intake <id>`: the presented launch token must
/// match the planning lock, and the item must still be `planning`.
pub fn intake_execute_prepared(
    store: &BoardStore,
    id: &str,
    launch_token: Option<&str>,
    prompt: &str,
    state_root: &Path,
) -> Result<BoardItem, BoardError> {
    validate_item_id_early(id)?;
    let (guard, _lock) = BoardLockGuard::take_over_at(
        store,
        &intake_lock_path(store.base(), id),
        "",
        launch_token,
        "board intake needs the launch token of a prepared planning run; use `board add --prompt`",
    )?;
    let item = store.get(id)?;
    let Some(planning) = item
        .planning
        .as_ref()
        .filter(|p| p.state == PlanningState::Planning)
    else {
        return Err(BoardError::Conflict(
            "item is not waiting for a planning run".to_owned(),
        ));
    };
    if prompt.trim().is_empty() {
        let started_ms = planning.started_ms;
        drop(guard);
        let _ = record_intake_failure(store, id, started_ms, "the intake prompt is empty");
        return Err(BoardError::Usage("the intake prompt is empty".to_owned()));
    }
    intake_execute(
        store,
        PreparedIntake {
            id: id.to_owned(),
            guard,
            launch_token: String::new(),
        },
        prompt,
        state_root,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::plan::{edit_plan_from_json, pending_plan_path};
    use crate::board::store::{AddItemRequest, BoardStore, ensure_dir};
    use crate::board::{DecideRequest, Kind, Verdict};
    use tempfile::tempdir;

    fn write_fake_runner(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, body).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&path).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&path, perms).unwrap();
        }
        path
    }

    fn sample_plan_json() -> String {
        r#"{"tasks":[{"id":"task-1","title":"do it","done_check":"done","size":"small","depends_on":[]}],"steps":[{"id":"step-1","role":"implement","job":"edit","runner":"cursor","depends_on":[],"task":"task-1"}]}"#.to_owned()
    }

    #[test]
    fn tc_3132_board_ask_answer_and_revise_with_fake_runner() {
        let _guard = crate::state_path::test_env_lock();
        let dir = tempdir().unwrap();
        let state = dir.path().join("state");
        let board_base = state.join("board");
        let workspace = dir.path().join("ws");
        fs::create_dir_all(&workspace).unwrap();
        ensure_dir(&board_base).unwrap();

        let store = BoardStore::open(board_base.clone()).unwrap();
        let item = store
            .add(AddItemRequest {
                title: "Add feature".to_owned(),
                summary: "Need details".to_owned(),
                kind: Kind::Feature,
                grade: None,
                lane: None,
                source_bot: Some("bot".to_owned()),
                source_channel: None,
                source_ref: None,
                workspace: Some(workspace.clone()),
                recommendation: None,
                options: vec![],
                plan_hash: None,
                key: None,
                by: "bot:test".to_owned(),
                state_root: state.clone(),
            })
            .unwrap();
        let (_, hash1) =
            edit_plan_from_json(&workspace, &state, "orig prompt", &sample_plan_json(), None)
                .unwrap();
        let item = store
            .attach_plan(&item.id, &hash1, &state, "bot:test")
            .unwrap();
        assert_eq!(item.plan.as_ref().unwrap().revision, 1);

        // Pre-create a second pending plan so revise can return its hash on exit 7.
        let (_, hash2) = edit_plan_from_json(
            &workspace,
            &state,
            "orig prompt",
            &sample_plan_json().replace("\"edit\"", "\"edit-v2\""),
            None,
        )
        .unwrap();

        let token_leak_check = dir.path().join("env_check.txt");
        let argv_file = dir.path().join("ask_argv.txt");
        let cwd_file = dir.path().join("ask_cwd.txt");
        let stdin_file = dir.path().join("ask_stdin.txt");
        let fake_bin = write_fake_runner(
            dir.path(),
            "fake-dmuxai.sh",
            &format!(
                r#"#!/bin/sh
echo "DMUXAI_WEB_TOKEN=$DMUXAI_WEB_TOKEN" > "{}"
echo "DMUXAI_STATE_DIR=$DMUXAI_STATE_DIR" >> "{}"
printf '%s\n' "$@" > "{}"
pwd > "{}"
cat > "{}"
case "$*" in
  *"--read-only"*)
    printf '{{"ok":true,"exit_code":0,"error":null,"text":"Answer with Bearer sk-secret-999"}}\n'
    exit 0
    ;;
  *"--graph"*)
    printf '{{"ok":false,"exit_code":7,"plan_hash":"{}"}}\n'
    exit 7
    ;;
esac
exit 1
"#,
                token_leak_check.display(),
                token_leak_check.display(),
                argv_file.display(),
                cwd_file.display(),
                stdin_file.display(),
                hash2
            ),
        );

        unsafe {
            std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &fake_bin);
            std::env::set_var("DMUXAI_WEB_TOKEN", "top-secret-token");
        }
        let answered = ask_item(
            &store,
            AskParams {
                id: item.id.clone(),
                text: "Why step 1?".to_owned(),
                revise: false,
                agent: None,
                model: None,
                by: "owner".to_owned(),
                state_root: state.clone(),
                resume: ResumeMode::Auto,
            },
        )
        .unwrap();
        assert_eq!(answered.thread.len(), 2);
        assert_eq!(answered.thread[0].from, "owner");
        assert_eq!(answered.thread[1].from, "planner");
        assert!(!answered.thread[1].text.contains("sk-secret-999"));
        assert!(answered.thread[1].text.contains("Answer with"));
        let env_txt = fs::read_to_string(&token_leak_check).unwrap();
        assert!(
            env_txt.contains("DMUXAI_WEB_TOKEN=\n") || env_txt.starts_with("DMUXAI_WEB_TOKEN=\n")
        );
        assert!(env_txt.contains(&format!("DMUXAI_STATE_DIR={}", state.display())));
        let argv_txt = fs::read_to_string(&argv_file).unwrap();
        assert!(argv_txt.contains("--read-only"));
        assert!(argv_txt.contains("--json"));
        let canonical_ws = fs::canonicalize(&workspace).unwrap();
        assert_eq!(
            fs::canonicalize(fs::read_to_string(&cwd_file).unwrap().trim()).unwrap(),
            canonical_ws
        );
        let stdin_txt = fs::read_to_string(&stdin_file).unwrap();
        assert!(stdin_txt.contains("Why step 1?"));

        // Non-zero exit on non-revise ask must report failure even when stderr/text is present.
        let fail_bin = write_fake_runner(
            dir.path(),
            "fake-ask-fail.sh",
            "#!/bin/sh\ncat > /dev/null\necho 'config warning' >&2\nprintf '{\"ok\":false,\"exit_code\":2,\"error\":null,\"text\":\"partial\"}\\n'\nexit 2\n",
        );
        unsafe { std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &fail_bin) };
        let failed_ask = ask_item(
            &store,
            AskParams {
                id: item.id.clone(),
                text: "Will it fail?".to_owned(),
                revise: false,
                agent: None,
                model: None,
                by: "owner".to_owned(),
                state_root: state.clone(),
                resume: ResumeMode::Auto,
            },
        )
        .unwrap();
        assert!(
            failed_ask
                .thread
                .last()
                .unwrap()
                .text
                .starts_with("planner ask failed (exit 2)"),
            "got: {}",
            failed_ask.thread.last().unwrap().text
        );

        // 124 timeout kills process group (including child sleep) and does not hang.
        let timeout_bin = write_fake_runner(
            dir.path(),
            "fake-ask-timeout.sh",
            "#!/bin/sh\ncat > /dev/null\nsleep 10 &\nwait\n",
        );
        unsafe {
            std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &timeout_bin);
            std::env::set_var("DMUXAI_BOARD_CHILD_TIMEOUT_SECS", "1");
        }
        let timed_out = ask_item(
            &store,
            AskParams {
                id: item.id.clone(),
                text: "Slow ask".to_owned(),
                revise: false,
                agent: None,
                model: None,
                by: "owner".to_owned(),
                state_root: state.clone(),
                resume: ResumeMode::Auto,
            },
        )
        .unwrap();
        unsafe { std::env::remove_var("DMUXAI_BOARD_CHILD_TIMEOUT_SECS") };
        assert!(
            timed_out
                .thread
                .last()
                .unwrap()
                .text
                .contains("planner ask failed (exit 124)"),
            "got: {}",
            timed_out.thread.last().unwrap().text
        );

        // --revise is blocked while a live runs/<id>.lock exists, but proceeds if lock PID is dead.
        {
            let _run_guard =
                BoardLockGuard::acquire(&board_base, "runs", &item.id, "busy").unwrap();
            let err = ask_item_prepare(
                &store,
                AskParams {
                    id: item.id.clone(),
                    text: "Revise mid-run".to_owned(),
                    revise: true,
                    agent: None,
                    model: None,
                    by: "owner".to_owned(),
                    state_root: state.clone(),
                    resume: ResumeMode::Auto,
                },
            )
            .err()
            .expect("revise should be blocked while run lock is active");
            assert!(matches!(err, BoardError::Conflict(_)));
        }
        let stale_dir = board_base.join("runs");
        ensure_dir(&stale_dir).unwrap();
        fs::write(stale_dir.join(format!("{}.lock", item.id)), "pid=999999\n").unwrap();

        unsafe { std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &fake_bin) };
        let revised = ask_item(
            &store,
            AskParams {
                id: item.id.clone(),
                text: "Update step 1".to_owned(),
                revise: true,
                agent: None,
                model: None,
                by: "owner".to_owned(),
                state_root: state.clone(),
                resume: ResumeMode::Auto,
            },
        )
        .unwrap();
        unsafe {
            std::env::remove_var("DMUXAI_BOARD_CHILD_BIN");
            std::env::remove_var("DMUXAI_WEB_TOKEN");
        }
        assert_eq!(revised.plan.as_ref().unwrap().hash, hash2);
        assert_eq!(revised.plan.as_ref().unwrap().revision, 2);
        assert_eq!(revised.thread.last().unwrap().from, "planner");
        assert!(revised.thread.last().unwrap().text.contains(&hash2));
        let revise_stdin = fs::read_to_string(&stdin_file).unwrap();
        assert!(revise_stdin.contains("orig prompt"));
        assert!(revise_stdin.contains("Owner feedback:"));

        // parse_child_json handles error:null and rejects non-hex run_id.
        let (rid, _, _, sum) =
            parse_child_json(r#"{"ok":true,"run_id":"not-hex","error":null,"text":"ok"}"#);
        assert_eq!(rid, None);
        assert_eq!(sum.as_deref(), Some("ok"));
    }

    fn planless_card(
        dir: &Path,
        title: &str,
        summary: &str,
    ) -> (BoardStore, PathBuf, PathBuf, BoardItem) {
        let state = dir.join("state");
        let board_base = state.join("board");
        let workspace = dir.join("ws");
        fs::create_dir_all(&workspace).unwrap();
        ensure_dir(&board_base).unwrap();
        let store = BoardStore::open(board_base).unwrap();
        let item = store
            .add(AddItemRequest {
                title: title.to_owned(),
                summary: summary.to_owned(),
                kind: Kind::Feature,
                grade: None,
                lane: Some(Lane::NeedsDecision),
                source_bot: Some("bot".to_owned()),
                source_channel: None,
                source_ref: None,
                workspace: Some(workspace.clone()),
                recommendation: None,
                options: vec![],
                plan_hash: None,
                key: None,
                by: "bot:test".to_owned(),
                state_root: state.clone(),
            })
            .unwrap();
        (store, state, workspace, item)
    }

    fn draft_params(id: &str, text: &str, state: &Path) -> AskParams {
        AskParams {
            id: id.to_owned(),
            text: text.to_owned(),
            revise: false,
            agent: Some("cursor".to_owned()),
            model: Some("gpt-test".to_owned()),
            by: "owner".to_owned(),
            state_root: state.to_path_buf(),
            resume: ResumeMode::Native,
        }
    }

    fn draft_extra_only() -> AskExtra {
        AskExtra {
            draft: true,
            ..AskExtra::default()
        }
    }

    // TC-4720 / FR-4720: a draft ask on a planless card runs the revise child
    // (`run --graph --json -`) and attaches the exit-7 plan. A non-7 exit
    // posts the failure message and leaves the plan unset.
    #[test]
    fn tc_4720_draft_ask_attaches_plan_with_fake_runner() {
        let _guard = crate::state_path::test_env_lock();
        let dir = tempdir().unwrap();
        let (store, state, workspace, item) =
            planless_card(dir.path(), "Add feature", "Need details");
        let (_, hash) = edit_plan_from_json(
            &workspace,
            &state,
            "draft prompt",
            &sample_plan_json(),
            None,
        )
        .unwrap();
        let argv_file = dir.path().join("draft_argv.txt");
        let stdin_file = dir.path().join("draft_stdin.txt");
        let env_file = dir.path().join("draft_env.txt");
        let ok_bin = write_fake_runner(
            dir.path(),
            "fake-draft-ok.sh",
            &format!(
                r#"#!/bin/sh
printf '%s\n' "$@" > "{argv}"
cat > "{stdin}"
printf 'DMUXAI_ROUTING_DEFAULT_AGENT=%s\n' "$DMUXAI_ROUTING_DEFAULT_AGENT" > "{env}"
printf '{{"ok":false,"exit_code":7,"plan_hash":"{hash}"}}\n'
exit 7
"#,
                argv = argv_file.display(),
                stdin = stdin_file.display(),
                env = env_file.display(),
            ),
        );
        unsafe { std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &ok_bin) };
        let drafted = ask_item_report_with(
            &store,
            draft_params(&item.id, "  ", &state),
            draft_extra_only(),
        )
        .unwrap()
        .item;
        let argv = fs::read_to_string(&argv_file).unwrap();
        assert!(argv.contains("run\n"), "{argv}");
        assert!(argv.contains("--graph\n"), "{argv}");
        assert!(argv.contains("--json\n"), "{argv}");
        assert!(!argv.contains("--allow-sensitive"), "{argv}");
        assert!(!argv.contains("--trust-workspace-config"), "{argv}");
        assert!(!argv.contains("--approve-plan"), "{argv}");
        assert!(!argv.contains("--read-only"), "{argv}");
        assert!(!argv.contains("--conversation"), "{argv}");
        assert!(!argv.contains("--model"), "{argv}");
        assert!(!argv.contains("gpt-test"), "{argv}");
        let env_txt = fs::read_to_string(&env_file).unwrap();
        assert!(
            env_txt.contains("DMUXAI_ROUTING_DEFAULT_AGENT=cursor"),
            "{env_txt}"
        );
        let stdin_txt = fs::read_to_string(&stdin_file).unwrap();
        assert!(stdin_txt.contains("Title: Add feature"), "{stdin_txt}");
        assert!(stdin_txt.contains("Summary: Need details"), "{stdin_txt}");
        assert!(
            stdin_txt.contains("- [owner]: Draft a plan for this card."),
            "{stdin_txt}"
        );
        assert!(
            stdin_txt.contains("Draft an implementation plan for this card."),
            "{stdin_txt}"
        );
        assert_eq!(drafted.thread[0].from, "owner");
        assert_eq!(drafted.thread[0].text, "Draft a plan for this card.");
        let plan = drafted.plan.as_ref().unwrap();
        assert_eq!(plan.hash, hash);
        assert!(!plan.steps.is_empty());
        assert_eq!(
            drafted.thread.last().unwrap().text,
            format!(
                "Drafted plan (revision {}, {hash}, {} steps).",
                plan.revision,
                plan.steps.len()
            )
        );
        assert_eq!(drafted.thread.last().unwrap().from, "planner");

        let focused = store
            .add(AddItemRequest {
                title: "Focus".to_owned(),
                summary: String::new(),
                kind: Kind::Feature,
                grade: None,
                lane: Some(Lane::NeedsDecision),
                source_bot: Some("bot".to_owned()),
                source_channel: None,
                source_ref: None,
                workspace: Some(workspace.clone()),
                recommendation: None,
                options: vec![],
                plan_hash: None,
                key: None,
                by: "bot:test".to_owned(),
                state_root: state.clone(),
            })
            .unwrap();
        let focused = ask_item_report_with(
            &store,
            draft_params(&focused.id, "Focus the API", &state),
            draft_extra_only(),
        )
        .unwrap()
        .item;
        assert_eq!(focused.thread[0].text, "Focus the API");
        let focused_stdin = fs::read_to_string(&stdin_file).unwrap();
        assert!(focused_stdin.contains("Title: Focus"), "{focused_stdin}");
        assert!(!focused_stdin.contains("Summary:"), "{focused_stdin}");
        assert!(
            focused_stdin.contains("- [owner]: Focus the API"),
            "{focused_stdin}"
        );

        let fail_bin = write_fake_runner(
            dir.path(),
            "fake-draft-fail.sh",
            "#!/bin/sh\ncat > /dev/null\nprintf '{\"ok\":false,\"exit_code\":2,\"summary\":\"Bearer sk-secret-9999abcd and then a long note\"}\\n'\nexit 2\n",
        );
        unsafe { std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &fail_bin) };
        let failed_item = store
            .add(AddItemRequest {
                title: "Fail draft".to_owned(),
                summary: "x".to_owned(),
                kind: Kind::Feature,
                grade: None,
                lane: Some(Lane::NeedsDecision),
                source_bot: None,
                source_channel: None,
                source_ref: None,
                workspace: Some(workspace.clone()),
                recommendation: None,
                options: vec![],
                plan_hash: None,
                key: None,
                by: "bot:test".to_owned(),
                state_root: state.clone(),
            })
            .unwrap();
        let failed = ask_item_report_with(
            &store,
            draft_params(&failed_item.id, "", &state),
            draft_extra_only(),
        )
        .unwrap()
        .item;
        let fail_text = &failed.thread.last().unwrap().text;
        assert!(
            fail_text.starts_with("Plan draft failed (exit 2); no plan attached. "),
            "{fail_text}"
        );
        assert!(!fail_text.contains("sk-secret-9999abcd"), "{fail_text}");
        assert!(fail_text.contains("[REDACTED]"), "{fail_text}");
        assert!(failed.plan.is_none());
        assert_eq!(failed.lane, Lane::NeedsDecision);

        let nohash_bin = write_fake_runner(
            dir.path(),
            "fake-draft-nohash.sh",
            "#!/bin/sh\ncat > /dev/null\nprintf '{\"ok\":false,\"exit_code\":7}\\n'\nexit 7\n",
        );
        unsafe { std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &nohash_bin) };
        let nohash_item = store
            .add(AddItemRequest {
                title: "No hash".to_owned(),
                summary: String::new(),
                kind: Kind::Feature,
                grade: None,
                lane: Some(Lane::NeedsDecision),
                source_bot: None,
                source_channel: None,
                source_ref: None,
                workspace: Some(workspace),
                recommendation: None,
                options: vec![],
                plan_hash: None,
                key: None,
                by: "bot:test".to_owned(),
                state_root: state.clone(),
            })
            .unwrap();
        let nohash = ask_item_report_with(
            &store,
            draft_params(&nohash_item.id, "", &state),
            draft_extra_only(),
        )
        .unwrap()
        .item;
        assert!(
            nohash
                .thread
                .last()
                .unwrap()
                .text
                .starts_with("Plan draft failed (exit 7); no plan attached."),
            "{}",
            nohash.thread.last().unwrap().text
        );
        assert!(nohash.plan.is_none());
        unsafe { std::env::remove_var("DMUXAI_BOARD_CHILD_BIN") };
    }

    // TC-4721 / FR-4721: draft is refused, with no thread write and no child,
    // when a plan exists, when combined with edit/file/revise, or while a run
    // or ask is in progress.
    #[test]
    fn tc_4721_draft_refused_when_plan_exists_or_combined_or_run_active() {
        let _guard = crate::state_path::test_env_lock();
        let dir = tempdir().unwrap();
        let (store, state, workspace, item) = planless_card(dir.path(), "Refuse", "Still none");
        let marker = dir.path().join("child-started");
        let bin = write_fake_runner(
            dir.path(),
            "fake-draft-should-not-run.sh",
            &format!("#!/bin/sh\ntouch \"{}\"\nexit 1\n", marker.display()),
        );
        unsafe { std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &bin) };
        fs::write(workspace.join("notes.md"), "# Notes\n").unwrap();

        let before = store.get(&item.id).unwrap();
        for (label, extra, revise) in [
            (
                "edit",
                AskExtra {
                    draft: true,
                    edit: true,
                    ..AskExtra::default()
                },
                false,
            ),
            (
                "file",
                AskExtra {
                    draft: true,
                    file: Some("notes.md".to_owned()),
                    ..AskExtra::default()
                },
                false,
            ),
            ("revise", draft_extra_only(), true),
        ] {
            let mut params = draft_params(&item.id, "hello", &state);
            params.revise = revise;
            let err = ask_item_report_with(&store, params, extra).unwrap_err();
            assert!(
                matches!(err, BoardError::Usage(ref m) if m == "draft cannot be used with edit, file or revise"),
                "{label}: {err}"
            );
        }
        let after_combo = store.get(&item.id).unwrap();
        assert_eq!(after_combo.thread.len(), before.thread.len());
        assert!(after_combo.plan.is_none());
        assert_eq!(after_combo.lane, Lane::NeedsDecision);
        assert!(!marker.exists(), "refused draft must not spawn a child");

        {
            let _run = BoardLockGuard::acquire(store.base(), "runs", &item.id, "busy").unwrap();
            let err = ask_item_report_with(
                &store,
                draft_params(&item.id, "", &state),
                draft_extra_only(),
            )
            .unwrap_err();
            assert!(
                matches!(err, BoardError::Conflict(ref m) if m == "cannot draft a plan while a run is in progress for this item"),
                "{err}"
            );
        }
        {
            let _ask = BoardLockGuard::acquire(
                store.base(),
                "asks",
                &item.id,
                "an ask is already running for this item",
            )
            .unwrap();
            let err = ask_item_report_with(
                &store,
                draft_params(&item.id, "", &state),
                draft_extra_only(),
            )
            .unwrap_err();
            assert!(
                matches!(err, BoardError::Conflict(ref m) if m == "an ask is already running for this item"),
                "{err}"
            );
        }
        assert!(!marker.exists());
        assert!(store.get(&item.id).unwrap().thread.is_empty());

        let running = store
            .move_lane(&item.id, Lane::InProgress, "owner", None)
            .unwrap();
        let err = ask_item_report_with(
            &store,
            draft_params(&running.id, "", &state),
            draft_extra_only(),
        )
        .unwrap_err();
        assert!(
            matches!(err, BoardError::Conflict(ref m) if m == "cannot draft a plan while a run is in progress for this item"),
            "{err}"
        );
        let still = store.get(&item.id).unwrap();
        assert_eq!(still.lane, Lane::InProgress);
        assert!(still.plan.is_none());
        assert!(still.thread.is_empty());

        let planned = store
            .add(AddItemRequest {
                title: "Has plan".to_owned(),
                summary: String::new(),
                kind: Kind::Feature,
                grade: None,
                lane: Some(Lane::NeedsDecision),
                source_bot: None,
                source_channel: None,
                source_ref: None,
                workspace: Some(workspace.clone()),
                recommendation: None,
                options: vec![],
                plan_hash: None,
                key: None,
                by: "bot:test".to_owned(),
                state_root: state.clone(),
            })
            .unwrap();
        let (_, hash) =
            edit_plan_from_json(&workspace, &state, "already", &sample_plan_json(), None).unwrap();
        store
            .attach_plan(&planned.id, &hash, &state, "bot:test")
            .unwrap();
        let err = ask_item_report_with(
            &store,
            draft_params(&planned.id, "", &state),
            draft_extra_only(),
        )
        .unwrap_err();
        assert!(
            matches!(err, BoardError::Usage(ref m) if m == "cannot draft a plan for an item that already has one"),
            "{err}"
        );
        let unchanged = store.get(&planned.id).unwrap();
        assert_eq!(unchanged.plan.as_ref().unwrap().hash, hash);
        assert!(unchanged.thread.is_empty());
        assert!(!marker.exists());
        unsafe { std::env::remove_var("DMUXAI_BOARD_CHILD_BIN") };
    }

    // TC-4725 / FR-4725: a successful draft does not record a decision, move
    // the lane, or start a run.
    #[test]
    fn tc_4725_draft_does_not_record_decision_or_move_lane() {
        let _guard = crate::state_path::test_env_lock();
        let dir = tempdir().unwrap();
        let (store, state, workspace, item) = planless_card(dir.path(), "Stay put", "No decision");
        assert_eq!(item.lane, Lane::NeedsDecision);
        assert!(item.decision.is_none());
        let (_, hash) =
            edit_plan_from_json(&workspace, &state, "stay", &sample_plan_json(), None).unwrap();
        let bin = write_fake_runner(
            dir.path(),
            "fake-draft-stay.sh",
            &format!(
                "#!/bin/sh\ncat > /dev/null\nprintf '{{\"ok\":false,\"exit_code\":7,\"plan_hash\":\"{hash}\"}}\\n'\nexit 7\n"
            ),
        );
        unsafe { std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &bin) };
        let drafted = ask_item_report_with(
            &store,
            draft_params(&item.id, "", &state),
            draft_extra_only(),
        )
        .unwrap()
        .item;
        unsafe { std::env::remove_var("DMUXAI_BOARD_CHILD_BIN") };
        assert_eq!(drafted.lane, Lane::NeedsDecision);
        assert!(drafted.decision.is_none());
        assert!(drafted.checked.is_none());
        assert!(drafted.run_ids.is_empty());
        assert_eq!(drafted.plan.as_ref().unwrap().hash, hash);
        let kinds: Vec<String> = store
            .list_events(0)
            .unwrap()
            .into_iter()
            .filter(|event| event.item_id == item.id)
            .map(|event| event.kind)
            .collect();
        assert!(!kinds.iter().any(|kind| kind == "decision"), "{kinds:?}");
        assert!(!kinds.iter().any(|kind| kind == "run_started"), "{kinds:?}");
    }

    #[test]
    fn tc_3133_board_run_lane_checks_records_run_and_moves_lane() {
        let _guard = crate::state_path::test_env_lock();
        let dir = tempdir().unwrap();
        let state = dir.path().join("state");
        let board_base = state.join("board");
        let workspace = dir.path().join("ws");
        fs::create_dir_all(&workspace).unwrap();
        ensure_dir(&board_base).unwrap();

        let store = BoardStore::open(board_base.clone()).unwrap();
        let item = store
            .add(AddItemRequest {
                title: "Run feature".to_owned(),
                summary: String::new(),
                kind: Kind::Feature,
                grade: None,
                lane: Some(Lane::NeedsDecision),
                source_bot: Some("bot".to_owned()),
                source_channel: None,
                source_ref: None,
                workspace: Some(workspace.clone()),
                recommendation: None,
                options: vec![],
                plan_hash: None,
                key: None,
                by: "bot:test".to_owned(),
                state_root: state.clone(),
            })
            .unwrap();
        // Trailing newline prompt is normalized when stored and fed to child stdin.
        let (pending_plan, hash) =
            edit_plan_from_json(&workspace, &state, "ship it\r\n", &sample_plan_json(), None)
                .unwrap();
        assert_eq!(pending_plan.prompt, "ship it");
        store
            .attach_plan(&item.id, &hash, &state, "bot:test")
            .unwrap();

        // Cannot run from needs_decision.
        let conflict = run_item_prepare(
            &store,
            RunParams {
                id: item.id.clone(),
                expected_plan_hash: None,
                by: "owner".to_owned(),
                state_root: state.clone(),
            },
        );
        assert!(matches!(conflict, Err(BoardError::Conflict(_))));

        // Answer verdict in approved lane is rejected.
        store
            .decide(
                &item.id,
                DecideRequest {
                    verdict: Verdict::Answer,
                    text: Some("ok".to_owned()),
                    option: None,
                    plan_hash: Some(hash.clone()),
                    by: "owner".to_owned(),
                },
            )
            .unwrap();

        // Approve as owner.
        store
            .decide(
                &item.id,
                DecideRequest {
                    verdict: Verdict::Approve,
                    text: None,
                    option: None,
                    plan_hash: Some(hash.clone()),
                    by: "owner".to_owned(),
                },
            )
            .unwrap();

        // Stale plan hash -> Conflict.
        let stale = run_item_prepare(
            &store,
            RunParams {
                id: item.id.clone(),
                expected_plan_hash: Some("0000000000000000".to_owned()),
                by: "bot:coordinator".to_owned(),
                state_root: state.clone(),
            },
        );
        assert!(matches!(stale, Err(BoardError::Conflict(_))));

        // Planner actor cannot run items.
        let planner_err = run_item_prepare(
            &store,
            RunParams {
                id: item.id.clone(),
                expected_plan_hash: Some(hash.clone()),
                by: "planner".to_owned(),
                state_root: state.clone(),
            },
        );
        assert!(matches!(planner_err, Err(BoardError::Forbidden(_))));

        // Remove graph-pending/<hash>.json to verify FR-3130 restore during run.
        let pending_path = pending_plan_path(&state, &hash);
        fs::remove_file(&pending_path).unwrap();

        let argv_file = dir.path().join("run_argv.txt");
        let cwd_file = dir.path().join("run_cwd.txt");
        let stdin_file = dir.path().join("run_stdin.txt");
        let fake_bin = write_fake_runner(
            dir.path(),
            "fake-run.sh",
            &format!(
                r#"#!/bin/sh
printf '%s\n' "$@" > "{}"
pwd > "{}"
cat > "{}"
printf '{{"ok":true,"exit_code":0,"run_id":"0123456789abcdef","text":"done"}}\n'
exit 0
"#,
                argv_file.display(),
                cwd_file.display(),
                stdin_file.display()
            ),
        );
        unsafe { std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &fake_bin) };

        let prepared = run_item_prepare(
            &store,
            RunParams {
                id: item.id.clone(),
                expected_plan_hash: Some(hash.clone()),
                by: "bot:coordinator".to_owned(),
                state_root: state.clone(),
            },
        )
        .unwrap();
        assert_eq!(prepared.item.lane, Lane::InProgress);
        assert!(pending_path.exists());

        // Concurrent prepare while locked -> 409 Conflict.
        let concurrent = run_item_prepare(
            &store,
            RunParams {
                id: item.id.clone(),
                expected_plan_hash: Some(hash.clone()),
                by: "bot:coordinator".to_owned(),
                state_root: state.clone(),
            },
        );
        assert!(matches!(concurrent, Err(BoardError::Conflict(_))));

        let finished = run_item_execute(&store, prepared).unwrap();
        assert_eq!(finished.lane, Lane::Done);
        assert_eq!(finished.run_ids, vec!["0123456789abcdef".to_owned()]);
        assert_eq!(finished.thread.last().unwrap().from, "run");
        let argv_txt = fs::read_to_string(&argv_file).unwrap();
        assert!(argv_txt.contains("--approve-plan-id"));
        assert!(argv_txt.contains(&hash));
        assert_eq!(fs::read_to_string(&stdin_file).unwrap(), "ship it");
        assert_eq!(
            fs::canonicalize(fs::read_to_string(&cwd_file).unwrap().trim()).unwrap(),
            fs::canonicalize(&workspace).unwrap()
        );

        // Auto lane item can be run by a bot without decision, and detached launch + exec_prepared works.
        let auto_item = store
            .add(AddItemRequest {
                title: "Auto debug".to_owned(),
                summary: String::new(),
                kind: Kind::Debug,
                grade: None,
                lane: None,
                source_bot: Some("bot".to_owned()),
                source_channel: None,
                source_ref: None,
                workspace: Some(workspace.clone()),
                recommendation: None,
                options: vec![],
                plan_hash: Some(hash.clone()),
                key: None,
                by: "bot:test".to_owned(),
                state_root: state.clone(),
            })
            .unwrap();
        assert_eq!(auto_item.lane, Lane::Auto);

        let self_argv = dir.path().join("self_argv.txt");
        let fake_self = write_fake_runner(
            dir.path(),
            "fake-self.sh",
            &format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"{0}.tmp\"\nmv \"{0}.tmp\" \"{0}\"\nexit 0\n",
                self_argv.display()
            ),
        );
        unsafe { std::env::set_var("DMUXAI_BOARD_SELF_BIN", &fake_self) };
        let auto_prep = run_item_prepare(
            &store,
            RunParams {
                id: auto_item.id.clone(),
                expected_plan_hash: Some(hash.clone()),
                by: "bot:coordinator".to_owned(),
                state_root: state.clone(),
            },
        )
        .unwrap();
        let auto_token = auto_prep.launch_token().to_owned();
        let detached_item = launch_detached_board_run(&store, auto_prep).unwrap();
        assert_eq!(detached_item.lane, Lane::InProgress);
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut self_args = String::new();
        while Instant::now() < deadline {
            if let Ok(text) = fs::read_to_string(&self_argv) {
                if text.contains("--exec-prepared") {
                    self_args = text;
                    break;
                }
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(
            self_args.contains("--exec-prepared"),
            "detached argv: {self_args:?}"
        );
        assert!(self_args.contains(&hash));

        let exec_done =
            run_item_execute_prepared(&store, &auto_item.id, &hash, Some(&auto_token), &state)
                .unwrap();
        assert_eq!(exec_done.lane, Lane::Done);

        // Spawn failure moves item to unknown instead of leaving it wedged in_progress.
        let fail_item = store
            .add(AddItemRequest {
                title: "Fail spawn".to_owned(),
                summary: String::new(),
                kind: Kind::Debug,
                grade: None,
                lane: None,
                source_bot: Some("bot".to_owned()),
                source_channel: None,
                source_ref: None,
                workspace: Some(workspace),
                recommendation: None,
                options: vec![],
                plan_hash: Some(hash.clone()),
                key: None,
                by: "bot:test".to_owned(),
                state_root: state.clone(),
            })
            .unwrap();
        let fail_prep = run_item_prepare(
            &store,
            RunParams {
                id: fail_item.id.clone(),
                expected_plan_hash: None,
                by: "bot:coordinator".to_owned(),
                state_root: state,
            },
        )
        .unwrap();
        unsafe {
            std::env::set_var("DMUXAI_BOARD_CHILD_BIN", "/nonexistent/dmuxai-missing-bin");
        }
        let spawn_err = run_item_execute(&store, fail_prep);
        assert!(spawn_err.is_err());
        let after_fail = store.get(&fail_item.id).unwrap();
        assert_eq!(after_fail.lane, Lane::Unknown);
        unsafe {
            std::env::remove_var("DMUXAI_BOARD_CHILD_BIN");
            std::env::remove_var("DMUXAI_BOARD_SELF_BIN");
        }
    }

    fn spec_review_record(
        status: ReviewStatus,
        round: u32,
        feedback: Option<&str>,
    ) -> SpecReviewRecord {
        SpecReviewRecord {
            review_id: "graph-1".to_owned(),
            graph_id: "graph-1".to_owned(),
            run_id: "run-1".to_owned(),
            workspace: "/ws".to_owned(),
            prompt_summary: "ship it".to_owned(),
            spec_paths: vec!["docs/specs/SPEC-x.md".to_owned()],
            spec_digest: format!("digest-{round}"),
            round,
            max_rounds: 5,
            status,
            created_ms: 1,
            updated_ms: 1,
            board_item_id: None,
            verdict: None,
            by: None,
            feedback: feedback.map(str::to_owned),
            decided_ms: None,
            owner_pid: None,
            owner_pid_start_time: None,
        }
    }

    fn add_in_progress_item(store: &BoardStore, state: &Path, workspace: &Path) -> BoardItem {
        store
            .add(AddItemRequest {
                title: "Spec review item".to_owned(),
                summary: String::new(),
                kind: Kind::Feature,
                grade: None,
                lane: Some(Lane::InProgress),
                source_bot: Some("bot".to_owned()),
                source_channel: None,
                source_ref: None,
                workspace: Some(workspace.to_path_buf()),
                recommendation: None,
                options: vec![],
                plan_hash: None,
                key: None,
                by: "bot:test".to_owned(),
                state_root: state.to_path_buf(),
            })
            .unwrap()
    }

    // TC-3711 / FR-3711: the board run passes DMUXAI_BOARD_ITEM_ID; a review
    // request stores `spec_review` and adds a `planner` message without a
    // separate notification (the single `spec_review_requested` comes from the
    // gate, FR-3852); decisions update the status with an `owner` message; the
    // lane and decision never change; a bad item id is refused.
    #[test]
    fn tc_3711_board_item_mirrors_spec_review() {
        let _guard = crate::state_path::test_env_lock();
        let dir = tempdir().unwrap();
        let state = dir.path().join("state");
        let board_base = state.join("board");
        let workspace = dir.path().join("ws");
        fs::create_dir_all(&workspace).unwrap();
        ensure_dir(&board_base).unwrap();
        let store = BoardStore::open(board_base.clone()).unwrap();

        // The board run's child gets the item id.
        let run_item = store
            .add(AddItemRequest {
                title: "Run with id".to_owned(),
                summary: String::new(),
                kind: Kind::Feature,
                grade: None,
                lane: Some(Lane::NeedsDecision),
                source_bot: Some("bot".to_owned()),
                source_channel: None,
                source_ref: None,
                workspace: Some(workspace.clone()),
                recommendation: None,
                options: vec![],
                plan_hash: None,
                key: None,
                by: "bot:test".to_owned(),
                state_root: state.clone(),
            })
            .unwrap();
        let (_, hash) =
            edit_plan_from_json(&workspace, &state, "ship it", &sample_plan_json(), None).unwrap();
        store
            .attach_plan(&run_item.id, &hash, &state, "bot:test")
            .unwrap();
        store
            .decide(
                &run_item.id,
                DecideRequest {
                    verdict: Verdict::Approve,
                    text: None,
                    option: None,
                    plan_hash: Some(hash.clone()),
                    by: "owner".to_owned(),
                },
            )
            .unwrap();
        let env_out = dir.path().join("child-item-id.txt");
        let fake_bin = write_fake_runner(
            dir.path(),
            "capture-item-id.sh",
            &format!(
                "#!/bin/sh\ncat > /dev/null\nprintf '%s' \"$DMUXAI_BOARD_ITEM_ID\" > \"{}\"\nprintf '{{\"ok\":true,\"exit_code\":0,\"run_id\":\"0123456789abcdef\"}}\\n'\nexit 0\n",
                env_out.display()
            ),
        );
        unsafe { std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &fake_bin) };
        let prepared = run_item_prepare(
            &store,
            RunParams {
                id: run_item.id.clone(),
                expected_plan_hash: Some(hash),
                by: "owner".to_owned(),
                state_root: state.clone(),
            },
        )
        .unwrap();
        let ran = run_item_execute(&store, prepared);
        unsafe { std::env::remove_var("DMUXAI_BOARD_CHILD_BIN") };
        assert_eq!(ran.unwrap().lane, Lane::Done);
        assert_eq!(fs::read_to_string(&env_out).unwrap(), run_item.id);

        // Review request and decisions on an in-progress item.
        let item = add_in_progress_item(&store, &state, &workspace);
        let requested = sync_spec_review(
            &board_base,
            &item.id,
            &spec_review_record(ReviewStatus::Pending, 1, None),
        )
        .unwrap();
        let review = requested.spec_review.clone().unwrap();
        assert_eq!(review.review_id, "graph-1");
        assert_eq!(review.status, ReviewStatus::Pending);
        assert_eq!(review.round, 1);
        assert_eq!(review.spec_paths, ["docs/specs/SPEC-x.md"]);
        assert_eq!(review.spec_digest, "digest-1");
        assert_eq!(requested.lane, Lane::InProgress);
        assert!(requested.decision.is_none());
        let last = requested.thread.last().unwrap();
        assert_eq!(last.from, "planner");
        assert_eq!(
            last.text,
            "Spec review requested (round 1): docs/specs/SPEC-x.md"
        );
        let kinds: Vec<String> = store
            .list_events(0)
            .unwrap()
            .into_iter()
            .filter(|e| e.item_id == item.id)
            .map(|e| e.kind)
            .collect();
        assert!(
            !kinds.iter().any(|k| k == "spec_review_requested"),
            "{kinds:?}"
        );

        let changes = sync_spec_review(
            &board_base,
            &item.id,
            &spec_review_record(ReviewStatus::ChangesRequested, 1, Some("add errors")),
        )
        .unwrap();
        assert_eq!(
            changes.spec_review.as_ref().unwrap().status,
            ReviewStatus::ChangesRequested
        );
        let last = changes.thread.last().unwrap();
        assert_eq!(last.from, "owner");
        assert_eq!(last.text, "Spec changes requested (round 1): add errors");

        sync_spec_review(
            &board_base,
            &item.id,
            &spec_review_record(ReviewStatus::Pending, 2, None),
        )
        .unwrap();
        let approved = sync_spec_review(
            &board_base,
            &item.id,
            &spec_review_record(ReviewStatus::Approved, 2, None),
        )
        .unwrap();
        let review = approved.spec_review.as_ref().unwrap();
        assert_eq!(review.status, ReviewStatus::Approved);
        assert_eq!(review.round, 2);
        assert_eq!(
            approved.thread.last().unwrap().text,
            "Spec approved (round 2)."
        );
        assert_eq!(approved.lane, Lane::InProgress);
        assert!(approved.decision.is_none());
        let froms: Vec<&str> = approved.thread.iter().map(|m| m.from.as_str()).collect();
        assert_eq!(froms, ["planner", "owner", "planner", "owner"]);

        // Invalid and unknown ids are refused without touching the board.
        let record = spec_review_record(ReviewStatus::Pending, 1, None);
        assert!(matches!(
            sync_spec_review(&board_base, "../x", &record),
            Err(BoardError::Usage(_))
        ));
        assert!(matches!(
            sync_spec_review(&board_base, &crate::board::generate_item_id(), &record),
            Err(BoardError::NotFound(_))
        ));
        let missing_board = dir.path().join("no-board");
        assert!(sync_spec_review(&missing_board, &item.id, &record).is_err());
        assert!(!missing_board.exists());
    }

    // TC-3712 / FR-3712: the board child timeout does not count while the
    // item's spec review is pending and counts again afterwards.
    #[test]
    fn tc_3712_child_timeout_suspended_while_spec_review_pending() {
        let _guard = crate::state_path::test_env_lock();
        let dir = tempdir().unwrap();
        let state = dir.path().join("state");
        let board_base = state.join("board");
        let workspace = dir.path().join("ws");
        fs::create_dir_all(&workspace).unwrap();
        ensure_dir(&board_base).unwrap();
        let store = BoardStore::open(board_base.clone()).unwrap();
        let item = add_in_progress_item(&store, &state, &workspace);
        let review = |status| crate::board::BoardSpecReview {
            review_id: "graph-1".to_owned(),
            status,
            round: 1,
            spec_paths: vec!["docs/specs/SPEC-x.md".to_owned()],
            spec_digest: "d".to_owned(),
        };
        store
            .set_spec_review(&item.id, review(ReviewStatus::Pending), None)
            .unwrap();

        let pausing = write_fake_runner(
            dir.path(),
            "pause-4s.sh",
            "#!/bin/sh\ncat > /dev/null\nsleep 4\nprintf '{\"ok\":true,\"exit_code\":0}\\n'\nexit 0\n",
        );
        unsafe { std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &pausing) };
        let outcome = spawn_child_dmuxai_for_item(
            &workspace,
            &[],
            "p",
            Duration::from_secs(2),
            &state,
            Some((&board_base, &item.id)),
        );
        assert_eq!(outcome.unwrap().exit_code, 0, "killed while pending");

        let long = write_fake_runner(
            dir.path(),
            "pause-30s.sh",
            "#!/bin/sh\ncat > /dev/null\nsleep 30\nexit 0\n",
        );
        unsafe { std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &long) };
        let flip_store = BoardStore::open(board_base.clone()).unwrap();
        let flip_id = item.id.clone();
        let flipper = thread::spawn(move || {
            thread::sleep(Duration::from_secs(1));
            flip_store
                .set_spec_review(&flip_id, review(ReviewStatus::Approved), None)
                .unwrap();
        });
        let started = Instant::now();
        let outcome = spawn_child_dmuxai_for_item(
            &workspace,
            &[],
            "p",
            Duration::from_secs(2),
            &state,
            Some((&board_base, &item.id)),
        );
        let elapsed = started.elapsed();
        unsafe { std::env::remove_var("DMUXAI_BOARD_CHILD_BIN") };
        flipper.join().unwrap();
        assert_eq!(
            outcome.unwrap().exit_code,
            124,
            "timeout resumes after review"
        );
        assert!(elapsed >= Duration::from_millis(2900), "{elapsed:?}");
        assert!(elapsed < Duration::from_secs(10), "{elapsed:?}");
    }

    // TC-3850 / FR-3850, NFR-3850: `board run` logs exactly one `run_started`
    // event between the in_progress move and the result, delivers it as a
    // notify event when configured, and starts no thread without a target.
    #[test]
    fn tc_3850_run_started_event() {
        use crate::board::notify::{BOARD_NOTIFY_THREAD_SPAWNS, wait_for_pending};
        use std::sync::atomic::Ordering;

        let _guard = crate::state_path::test_env_lock();
        let dir = tempdir().unwrap();
        let state = dir.path().join("state");
        let board_base = state.join("board");
        let workspace = dir.path().join("ws");
        fs::create_dir_all(&workspace).unwrap();
        ensure_dir(&board_base).unwrap();
        let empty_xdg = dir.path().join("empty_xdg");
        fs::create_dir_all(&empty_xdg).unwrap();
        let xdg_cfg = dir.path().join("xdg_cfg");
        fs::create_dir_all(xdg_cfg.join("dmuxai")).unwrap();
        let notify_out = dir.path().join("notify.jsonl");
        let notify_script = write_fake_runner(
            dir.path(),
            "notify.sh",
            &format!(
                "#!/bin/sh\nbody=$(cat)\nprintf '%s\\n' \"$body\" >> \"{}\"\n",
                notify_out.display()
            ),
        );
        fs::write(
            xdg_cfg.join("dmuxai").join("dmuxai.toml"),
            format!(
                "[board]\nnotify_command = [\"{}\"]\n",
                notify_script.display()
            ),
        )
        .unwrap();
        let fake_bin = write_fake_runner(
            dir.path(),
            "fake-run.sh",
            "#!/bin/sh\ncat > /dev/null\nprintf '{\"ok\":true,\"exit_code\":0,\"run_id\":\"0123456789abcdef\",\"text\":\"done\"}\\n'\nexit 0\n",
        );
        let prev_xdg = std::env::var_os("XDG_CONFIG_HOME");
        unsafe {
            std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &fake_bin);
            std::env::set_var("XDG_CONFIG_HOME", &empty_xdg);
        }

        let store = BoardStore::open(board_base.clone()).unwrap();
        let (_, hash) =
            edit_plan_from_json(&workspace, &state, "ship it", &sample_plan_json(), None).unwrap();
        let run_once = |title: &str| {
            let item = store
                .add(AddItemRequest {
                    title: title.to_owned(),
                    summary: String::new(),
                    kind: Kind::Debug,
                    grade: None,
                    lane: None,
                    source_bot: Some("bot".to_owned()),
                    source_channel: None,
                    source_ref: None,
                    workspace: Some(workspace.clone()),
                    recommendation: None,
                    options: vec![],
                    plan_hash: Some(hash.clone()),
                    key: None,
                    by: "bot:test".to_owned(),
                    state_root: state.clone(),
                })
                .unwrap();
            assert_eq!(item.lane, Lane::Auto);
            let prepared = run_item_prepare(
                &store,
                RunParams {
                    id: item.id.clone(),
                    expected_plan_hash: Some(hash.clone()),
                    by: "bot:coordinator".to_owned(),
                    state_root: state.clone(),
                },
            )
            .unwrap();
            let started_version = prepared.item.version;
            let done = run_item_execute(&store, prepared).unwrap();
            assert_eq!(done.lane, Lane::Done);
            (item.id, started_version)
        };

        // No notify target: the event is logged, no notifier thread starts.
        let before = BOARD_NOTIFY_THREAD_SPAWNS.load(Ordering::Relaxed);
        let (quiet_id, started_version) = run_once("quiet run");
        assert_eq!(
            BOARD_NOTIFY_THREAD_SPAWNS.load(Ordering::Relaxed),
            before,
            "no notifier thread without a target"
        );
        let item_events: Vec<_> = store
            .list_events(0)
            .unwrap()
            .into_iter()
            .filter(|e| e.item_id == quiet_id)
            .collect();
        let started: Vec<_> = item_events
            .iter()
            .enumerate()
            .filter(|(_, e)| e.kind == "run_started")
            .collect();
        assert_eq!(started.len(), 1, "one run_started line: {item_events:?}");
        let (pos, event) = started[0];
        assert_eq!(event.version, started_version);
        assert_eq!(event.by, "bot:coordinator");
        assert_eq!(event.detail.plan_hash.as_deref(), Some(hash.as_str()));
        assert!(
            pos > 0 && item_events[pos - 1].kind == "lane",
            "{item_events:?}"
        );
        assert!(
            item_events[pos + 1..]
                .iter()
                .any(|e| e.version > started_version),
            "run result recorded after run_started: {item_events:?}"
        );

        // With a notify command the event is delivered with its plan hash.
        unsafe { std::env::set_var("XDG_CONFIG_HOME", &xdg_cfg) };
        let (notified_id, _) = run_once("notified run");
        wait_for_pending(Duration::from_secs(5));
        unsafe {
            match prev_xdg {
                Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
                None => std::env::remove_var("XDG_CONFIG_HOME"),
            }
            std::env::remove_var("DMUXAI_BOARD_CHILD_BIN");
        }
        let raw = fs::read_to_string(&notify_out).expect("notify output");
        let payloads: Vec<Value> = raw
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
            .filter(|v| v["event"] == "run_started")
            .collect();
        assert_eq!(payloads.len(), 1, "{raw}");
        assert_eq!(payloads[0]["item_id"], notified_id);
        assert_eq!(payloads[0]["lane"], "in_progress");
        assert_eq!(payloads[0]["by"], "bot:coordinator");
        assert_eq!(payloads[0]["plan_hash"], hash);
    }

    #[test]
    fn tc_3138_spawn_child_exports_run_id_and_run_respects_ask_lock() {
        let _env_guard = crate::state_path::test_env_lock();
        let dir = tempdir().unwrap();
        let state = dir.path().join("state");
        let board = state.join("board");
        let workspace = dir.path().join("ws");
        ensure_dir(&workspace).unwrap();
        let store = BoardStore::open(board.clone()).unwrap();

        let env_out = dir.path().join("child-run-id.txt");
        let fake_bin = write_fake_runner(
            dir.path(),
            "capture-run-id.sh",
            &format!(
                "#!/bin/sh\ncat > /dev/null\nprintf '%s' \"$DMUXAI_RUN_ID\" > \"{}\"\nprintf '{{\"ok\":true,\"exit_code\":0,\"run_id\":\"0123456789abcdef\",\"text\":\"done\"}}\\n'\nexit 0\n",
                env_out.display()
            ),
        );
        unsafe {
            std::env::remove_var(crate::term::policy::RUN_ID_ENV);
            std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &fake_bin);
        }
        let outcome =
            spawn_child_dmuxai(&workspace, &[], "hello", Duration::from_secs(5), &state).unwrap();
        unsafe { std::env::remove_var("DMUXAI_BOARD_CHILD_BIN") };
        assert_eq!(outcome.exit_code, 0);
        let exported = fs::read_to_string(&env_out).unwrap();
        assert!(
            !exported.trim().is_empty(),
            "expected DMUXAI_RUN_ID in child"
        );

        let plan_json = r#"{"tasks":[{"id":"task-1","title":"t","done_check":"d","size":"small","depends_on":[]}],"steps":[{"id":"s1","role":"implement","job":"j","runner":"cursor","depends_on":[],"task":"task-1"}]}"#;
        let (_, hash) = edit_plan_from_json(&workspace, &state, "ship", plan_json, None).unwrap();
        let item = store
            .add(AddItemRequest {
                title: "Ask lock test".to_owned(),
                summary: String::new(),
                kind: Kind::Debug,
                grade: None,
                lane: None,
                source_bot: Some("bot".to_owned()),
                source_channel: None,
                source_ref: None,
                workspace: Some(workspace),
                recommendation: None,
                options: vec![],
                plan_hash: Some(hash),
                key: None,
                by: "bot:test".to_owned(),
                state_root: state.clone(),
            })
            .unwrap();
        let _ask_lock = BoardLockGuard::acquire(&board, "asks", &item.id, "asking").unwrap();
        let err = match run_item_prepare(
            &store,
            RunParams {
                id: item.id,
                expected_plan_hash: None,
                by: "bot:coordinator".to_owned(),
                state_root: state,
            },
        ) {
            Ok(_) => panic!("expected Conflict when asks lock is active"),
            Err(err) => err,
        };
        assert_eq!(err.exit_code(), crate::agent_api::exit::CONFLICT);
    }

    // TC-3852 / FR-3852: the board `run` child gets `DMUXAI_BOARD_ITEM_ID` for
    // its item; ask children and a stale parent value do not leak through.
    #[test]
    fn tc_3852_board_run_child_gets_board_item_id_env() {
        let _env_guard = crate::state_path::test_env_lock();
        let dir = tempdir().unwrap();
        let state = dir.path().join("state");
        let board_base = state.join("board");
        let workspace = dir.path().join("ws");
        fs::create_dir_all(&workspace).unwrap();
        ensure_dir(&board_base).unwrap();
        let empty_xdg = dir.path().join("empty_xdg");
        fs::create_dir_all(&empty_xdg).unwrap();
        let env_out = dir.path().join("child-item-id.txt");
        let fake_bin = write_fake_runner(
            dir.path(),
            "capture-item-id.sh",
            &format!(
                "#!/bin/sh\ncat > /dev/null\nprintf '%s' \"${{DMUXAI_BOARD_ITEM_ID-unset}}\" > \"{}\"\nprintf '{{\"ok\":true,\"exit_code\":0,\"run_id\":\"0123456789abcdef\",\"text\":\"done\"}}\\n'\nexit 0\n",
                env_out.display()
            ),
        );
        let prev_xdg = std::env::var_os("XDG_CONFIG_HOME");
        let prev_item = std::env::var_os(crate::board::BOARD_ITEM_ID_ENV);
        unsafe {
            std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &fake_bin);
            std::env::set_var("XDG_CONFIG_HOME", &empty_xdg);
            std::env::set_var(crate::board::BOARD_ITEM_ID_ENV, "stale0000000");
        }

        let store = BoardStore::open(board_base.clone()).unwrap();
        let (_, hash) =
            edit_plan_from_json(&workspace, &state, "ship it", &sample_plan_json(), None).unwrap();
        let item = store
            .add(AddItemRequest {
                title: "env run".to_owned(),
                summary: String::new(),
                kind: Kind::Debug,
                grade: None,
                lane: None,
                source_bot: Some("bot".to_owned()),
                source_channel: None,
                source_ref: None,
                workspace: Some(workspace.clone()),
                recommendation: None,
                options: vec![],
                plan_hash: Some(hash.clone()),
                key: None,
                by: "bot:test".to_owned(),
                state_root: state.clone(),
            })
            .unwrap();
        let prepared = run_item_prepare(
            &store,
            RunParams {
                id: item.id.clone(),
                expected_plan_hash: Some(hash),
                by: "bot:coordinator".to_owned(),
                state_root: state.clone(),
            },
        )
        .unwrap();
        let done = run_item_execute(&store, prepared).unwrap();
        let run_child_env = fs::read_to_string(&env_out).unwrap();

        let ask_outcome = spawn_child_dmuxai(&workspace, &[], "hi", Duration::from_secs(5), &state);
        let ask_child_env = fs::read_to_string(&env_out).unwrap();
        unsafe {
            std::env::remove_var("DMUXAI_BOARD_CHILD_BIN");
            match prev_xdg {
                Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
                None => std::env::remove_var("XDG_CONFIG_HOME"),
            }
            match prev_item {
                Some(v) => std::env::set_var(crate::board::BOARD_ITEM_ID_ENV, v),
                None => std::env::remove_var(crate::board::BOARD_ITEM_ID_ENV),
            }
        }

        assert_eq!(done.lane, Lane::Done);
        assert_eq!(run_child_env, item.id);
        assert_eq!(ask_outcome.unwrap().exit_code, 0);
        assert_eq!(ask_child_env, "unset");
    }

    // TC-3233 / FR-3233: auto-run is only triggered from owner approve paths, never by
    // non-approve verdicts, non-owner decisions, no-plan items, say/ask/plan/move/update/rules/MCP.
    #[test]
    fn tc_3233_auto_run_only_from_owner_approve_paths() {
        let _env_guard = crate::state_path::test_env_lock();
        let dir = tempdir().unwrap();
        let state = dir.path().join("state");
        let board = state.join("board");
        let ws = dir.path().join("ws");
        let xdg_cfg = dir.path().join("xdg_cfg");
        fs::create_dir_all(&ws).unwrap();
        fs::create_dir_all(&xdg_cfg).unwrap();
        ensure_dir(&board).unwrap();
        let prev_xdg = std::env::var_os("XDG_CONFIG_HOME");
        let prev_state = std::env::var_os("DMUXAI_STATE_DIR");
        unsafe {
            std::env::set_var("XDG_CONFIG_HOME", &xdg_cfg);
            std::env::set_var("DMUXAI_STATE_DIR", &state);
        }

        let store = BoardStore::open(board.clone()).unwrap();
        let (_, hash) =
            edit_plan_from_json(&ws, &state, "ship", &sample_plan_json(), None).unwrap();

        // 1. Item without a plan approved by owner -> not started, no side effects.
        let no_plan = store
            .add(AddItemRequest {
                title: "no plan".to_owned(),
                summary: String::new(),
                kind: Kind::Feature,
                grade: None,
                lane: Some(Lane::NeedsDecision),
                source_bot: Some("coord".to_owned()),
                source_channel: None,
                source_ref: None,
                workspace: Some(ws.clone()),
                recommendation: None,
                options: vec![],
                plan_hash: None,
                key: None,
                by: "bot:coord".to_owned(),
                state_root: state.clone(),
            })
            .unwrap();
        let decided_no_plan = store
            .decide_without_notify(
                &no_plan.id,
                DecideRequest {
                    verdict: Verdict::Approve,
                    text: None,
                    option: None,
                    plan_hash: None,
                    by: "owner".to_owned(),
                },
            )
            .unwrap();
        let outcome = auto_run_after_owner_approve(&store, &decided_no_plan, &state, true);
        assert_eq!(outcome, AutoRunOutcome::not_started());
        assert_eq!(store.get(&no_plan.id).unwrap().lane, Lane::Approved);
        assert!(!BoardLockGuard::is_active(&board, "runs", &no_plan.id));

        // 2. Non-approve verdicts (reject, request_changes, answer) -> not started, no side effects.
        let item = store
            .add(AddItemRequest {
                title: "feature".to_owned(),
                summary: String::new(),
                kind: Kind::Feature,
                grade: None,
                lane: Some(Lane::NeedsDecision),
                source_bot: Some("coord".to_owned()),
                source_channel: None,
                source_ref: None,
                workspace: Some(ws.clone()),
                recommendation: None,
                options: vec!["optA".to_owned()],
                plan_hash: Some(hash.clone()),
                key: None,
                by: "bot:coord".to_owned(),
                state_root: state.clone(),
            })
            .unwrap();
        for req in [
            DecideRequest {
                verdict: Verdict::RequestChanges,
                text: Some("fix step".to_owned()),
                option: None,
                plan_hash: Some(hash.clone()),
                by: "owner".to_owned(),
            },
            DecideRequest {
                verdict: Verdict::Answer,
                text: None,
                option: Some(0),
                plan_hash: Some(hash.clone()),
                by: "owner".to_owned(),
            },
            DecideRequest {
                verdict: Verdict::Reject,
                text: None,
                option: None,
                plan_hash: Some(hash.clone()),
                by: "owner".to_owned(),
            },
        ] {
            let decided = store.decide_without_notify(&item.id, req).unwrap();
            let before_thread = decided.thread.len();
            let outcome = auto_run_after_owner_approve(&store, &decided, &state, true);
            assert_eq!(outcome, AutoRunOutcome::not_started());
            assert_eq!(store.get(&item.id).unwrap().thread.len(), before_thread);
            assert!(!BoardLockGuard::is_active(&board, "runs", &item.id));
        }

        // 3. Non-owner decision struct -> refused without side effects.
        let mut forged = store.get(&item.id).unwrap();
        forged.lane = Lane::Approved;
        forged.decision = Some(crate::board::Decision {
            verdict: Verdict::Approve,
            text: None,
            option: None,
            plan_hash: Some(hash.clone()),
            by: "bot:coord".to_owned(),
            at_ms: 1,
        });
        assert_eq!(
            auto_run_after_owner_approve(&store, &forged, &state, true),
            AutoRunOutcome::not_started()
        );
        assert!(!BoardLockGuard::is_active(&board, "runs", &item.id));

        // 4. say, ask, plan, move, update, rules, and MCP paths leave lane/locks untouched
        //    and never write a decision or checked record.
        store
            .move_lane(&item.id, Lane::NeedsDecision, "owner", None)
            .unwrap();
        let approved = store
            .decide_without_notify(
                &item.id,
                DecideRequest {
                    verdict: Verdict::Approve,
                    text: None,
                    option: None,
                    plan_hash: Some(hash.clone()),
                    by: "owner".to_owned(),
                },
            )
            .unwrap();
        assert_eq!(approved.lane, Lane::Approved);

        store
            .say(
                &item.id,
                SayRequest {
                    text: "note".to_owned(),
                    from: "owner".to_owned(),
                },
            )
            .unwrap();
        assert_eq!(store.get(&item.id).unwrap().lane, Lane::Approved);
        assert!(!BoardLockGuard::is_active(&board, "runs", &item.id));

        let fake_ask = write_fake_runner(
            dir.path(),
            "fake-ask.sh",
            "#!/bin/sh\ncat > /dev/null\nprintf '{\"ok\":true,\"exit_code\":0,\"text\":\"answer\"}\\n'\nexit 0\n",
        );
        unsafe { std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &fake_ask) };
        ask_item(
            &store,
            AskParams {
                id: item.id.clone(),
                text: "question".to_owned(),
                revise: false,
                agent: None,
                model: None,
                by: "owner".to_owned(),
                state_root: state.clone(),
                resume: ResumeMode::Auto,
            },
        )
        .unwrap();
        unsafe { std::env::remove_var("DMUXAI_BOARD_CHILD_BIN") };
        assert_eq!(store.get(&item.id).unwrap().lane, Lane::Approved);
        assert!(!BoardLockGuard::is_active(&board, "runs", &item.id));

        // MCP paths (add, say, update, move, plan) and unknown board_decide never auto-run.
        let mcp_decide = crate::board::mcp_invoke(
            &ws,
            "board_decide",
            &serde_json::json!({ "id": item.id, "verdict": "approve" }),
        );
        assert_eq!(mcp_decide["ok"], false);
        let mcp_say = crate::board::mcp_invoke(
            &ws,
            "board_say",
            &serde_json::json!({ "id": item.id, "text": "from mcp" }),
        );
        assert_eq!(mcp_say["ok"], true);
        assert_eq!(store.get(&item.id).unwrap().lane, Lane::Approved);
        assert!(!BoardLockGuard::is_active(&board, "runs", &item.id));

        // Attaching a new plan clears decision and moves back to needs_decision, never auto-runs.
        let (_, hash2) =
            edit_plan_from_json(&ws, &state, "ship v2", &sample_plan_json(), None).unwrap();
        let mcp_plan = crate::board::mcp_invoke(
            &ws,
            "board_plan",
            &serde_json::json!({ "id": item.id, "hash": hash2 }),
        );
        assert_eq!(mcp_plan["ok"], true);
        let after_plan = store.get(&item.id).unwrap();
        assert_eq!(after_plan.lane, Lane::NeedsDecision);
        assert!(after_plan.decision.is_none());
        assert!(after_plan.checked.is_none());
        assert!(!BoardLockGuard::is_active(&board, "runs", &item.id));

        unsafe {
            match prev_xdg {
                Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
                None => std::env::remove_var("XDG_CONFIG_HOME"),
            }
            match prev_state {
                Some(v) => std::env::set_var("DMUXAI_STATE_DIR", v),
                None => std::env::remove_var("DMUXAI_STATE_DIR"),
            }
        }
    }

    // TC-3234 / FR-3234: auto-run keeps every FR-3133 check; on plan change, active ask/run lock,
    // missing workspace, or wrong lane it skips with a masked `run` thread message and never starts.
    #[test]
    fn tc_3234_auto_run_skipped_when_plan_changed_or_busy() {
        let _env_guard = crate::state_path::test_env_lock();
        let dir = tempdir().unwrap();
        let state = dir.path().join("state");
        let board = state.join("board");
        let ws = dir.path().join("ws");
        let xdg_cfg = dir.path().join("xdg_cfg");
        fs::create_dir_all(&ws).unwrap();
        fs::create_dir_all(&xdg_cfg).unwrap();
        ensure_dir(&board).unwrap();

        let prev_xdg = std::env::var_os("XDG_CONFIG_HOME");
        unsafe { std::env::set_var("XDG_CONFIG_HOME", &xdg_cfg) };

        let store = BoardStore::open(board.clone()).unwrap();
        let (_, hash1) =
            edit_plan_from_json(&ws, &state, "ship 1", &sample_plan_json(), None).unwrap();
        let (_, hash2) =
            edit_plan_from_json(&ws, &state, "ship 2", &sample_plan_json(), None).unwrap();

        let item = store
            .add(AddItemRequest {
                title: "skip cases".to_owned(),
                summary: String::new(),
                kind: Kind::Feature,
                grade: None,
                lane: Some(Lane::NeedsDecision),
                source_bot: Some("coord".to_owned()),
                source_channel: None,
                source_ref: None,
                workspace: Some(ws.clone()),
                recommendation: None,
                options: vec![],
                plan_hash: Some(hash1.clone()),
                key: None,
                by: "bot:coord".to_owned(),
                state_root: state.clone(),
            })
            .unwrap();
        let approved = store
            .decide_without_notify(
                &item.id,
                DecideRequest {
                    verdict: Verdict::Approve,
                    text: None,
                    option: None,
                    plan_hash: Some(hash1),
                    by: "owner".to_owned(),
                },
            )
            .unwrap();

        // 1. Active ask lock -> skipped with `run` message, lane remains approved.
        {
            let _ask_lock = BoardLockGuard::acquire(&board, "asks", &item.id, "asking").unwrap();
            let outcome = auto_run_after_owner_approve(&store, &approved, &state, true);
            assert!(!outcome.started);
            let reason = outcome.reason.expect("expected skip reason");
            assert!(reason.contains("ask"), "reason: {reason}");
            let cur = store.get(&item.id).unwrap();
            assert_eq!(cur.lane, Lane::Approved);
            let last = cur.thread.last().unwrap();
            assert_eq!(last.from, "run");
            assert!(last.text.starts_with("auto-run skipped: "));
        }

        // 2. Active run lock -> skipped with `run` message, lane remains approved.
        {
            let _run_lock = BoardLockGuard::acquire(&board, "runs", &item.id, "running").unwrap();
            let outcome = auto_run_after_owner_approve(&store, &approved, &state, true);
            assert!(!outcome.started);
            let reason = outcome.reason.expect("expected skip reason");
            assert!(reason.contains("run"), "reason: {reason}");
            let cur = store.get(&item.id).unwrap();
            assert_eq!(cur.lane, Lane::Approved);
            assert!(
                cur.thread
                    .last()
                    .unwrap()
                    .text
                    .starts_with("auto-run skipped: ")
            );
        }

        // 3. Plan changed after decision -> skipped with `run` message.
        store
            .attach_plan(&item.id, &hash2, &state, "bot:coord")
            .unwrap();
        let outcome = auto_run_after_owner_approve(&store, &approved, &state, true);
        assert!(!outcome.started);
        assert!(outcome.reason.is_some());
        let cur = store.get(&item.id).unwrap();
        assert_ne!(cur.lane, Lane::InProgress);
        assert!(
            cur.thread
                .last()
                .unwrap()
                .text
                .starts_with("auto-run skipped: ")
        );
        assert!(cur.checked.is_none());

        // 4. Item without workspace -> skipped and secrets in path/reason are masked.
        let no_ws_item = store
            .add(AddItemRequest {
                title: "no ws".to_owned(),
                summary: String::new(),
                kind: Kind::Feature,
                grade: None,
                lane: Some(Lane::NeedsDecision),
                source_bot: None,
                source_channel: None,
                source_ref: None,
                workspace: None,
                recommendation: None,
                options: vec![],
                plan_hash: Some(hash2.clone()),
                key: None,
                by: "bot:coord".to_owned(),
                state_root: state.clone(),
            })
            .unwrap();
        let no_ws_approved = store
            .decide_without_notify(
                &no_ws_item.id,
                DecideRequest {
                    verdict: Verdict::Approve,
                    text: None,
                    option: None,
                    plan_hash: Some(hash2),
                    by: "owner".to_owned(),
                },
            )
            .unwrap();
        let outcome = auto_run_after_owner_approve(&store, &no_ws_approved, &state, true);
        assert!(!outcome.started);
        let reason = outcome.reason.expect("expected skip reason");
        assert!(reason.contains("workspace"), "reason: {reason}");
        let cur_no_ws = store.get(&no_ws_item.id).unwrap();
        assert_eq!(cur_no_ws.lane, Lane::Approved);
        assert!(
            cur_no_ws
                .thread
                .last()
                .unwrap()
                .text
                .starts_with("auto-run skipped: ")
        );

        // Masking check on `append_run_message`: sensitive tokens in reason are masked.
        let masked = store
            .append_run_message(
                &no_ws_item.id,
                "auto-run skipped: bad token sk-secret-token-12345",
            )
            .unwrap();
        assert!(
            !masked
                .thread
                .last()
                .unwrap()
                .text
                .contains("sk-secret-token-12345")
        );

        unsafe {
            match prev_xdg {
                Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
                None => std::env::remove_var("XDG_CONFIG_HOME"),
            }
        }
    }

    struct Hardening {
        dir: tempfile::TempDir,
        state: PathBuf,
        board: PathBuf,
        ws: PathBuf,
        store: BoardStore,
        hash: String,
    }

    fn hardening() -> Hardening {
        let dir = tempdir().unwrap();
        let state = dir.path().join("state");
        let board = state.join("board");
        let ws = dir.path().join("ws");
        ensure_dir(&state).unwrap();
        fs::create_dir_all(&ws).unwrap();
        let store = BoardStore::open(board.clone()).unwrap();
        let (_, hash) =
            edit_plan_from_json(&ws, &state, "ship", &sample_plan_json(), None).unwrap();
        Hardening {
            dir,
            state,
            board,
            ws,
            store,
            hash,
        }
    }

    /// An item with the shared plan, brought into `lane` the way users do it.
    fn hardening_item(h: &Hardening, lane: Lane) -> BoardItem {
        let item = h
            .store
            .add(AddItemRequest {
                title: format!("hardening {}", lane.as_str()),
                summary: String::new(),
                kind: if lane == Lane::Auto {
                    Kind::Debug
                } else {
                    Kind::Feature
                },
                grade: None,
                lane: (lane != Lane::Auto).then_some(Lane::NeedsDecision),
                source_bot: Some("coord".to_owned()),
                source_channel: None,
                source_ref: None,
                workspace: Some(h.ws.clone()),
                recommendation: None,
                options: vec![],
                plan_hash: Some(h.hash.clone()),
                key: None,
                by: "bot:coord".to_owned(),
                state_root: h.state.clone(),
            })
            .unwrap();
        let verdict = match lane {
            Lane::Approved => Verdict::Approve,
            Lane::Rejected => Verdict::Reject,
            _ => return item,
        };
        h.store
            .decide_without_notify(
                &item.id,
                DecideRequest {
                    verdict,
                    text: None,
                    option: None,
                    plan_hash: (verdict == Verdict::Approve).then(|| h.hash.clone()),
                    by: "owner".to_owned(),
                },
            )
            .unwrap()
    }

    fn fake_ok_child(dir: &Path) -> PathBuf {
        write_fake_runner(
            dir,
            "fake-ok-run.sh",
            "#!/bin/sh\ncat > /dev/null\nprintf '{\"ok\":true,\"exit_code\":0,\"run_id\":\"0123456789abcdef\",\"text\":\"done\"}\\n'\nexit 0\n",
        )
    }

    fn prepare(h: &Hardening, item: &BoardItem) -> PreparedRun {
        run_item_prepare(
            &h.store,
            RunParams {
                id: item.id.clone(),
                expected_plan_hash: Some(h.hash.clone()),
                by: "bot:coordinator".to_owned(),
                state_root: h.state.clone(),
            },
        )
        .unwrap()
    }

    fn wait_for(deadline: Duration, mut ready: impl FnMut() -> bool) -> bool {
        let until = Instant::now() + deadline;
        while Instant::now() < until {
            if ready() {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        ready()
    }

    fn files_containing(root: &Path, needle: &str) -> Vec<PathBuf> {
        let mut hits = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if fs::read(&path)
                    .map(|b| String::from_utf8_lossy(&b).contains(needle))
                    .unwrap_or(false)
                {
                    hits.push(path);
                }
            }
        }
        hits
    }

    // TC-3800 / FR-3800: prepare writes a 0600 run lock with the SHA-256 of a
    // 128-bit+ token; the raw token reaches the detached child only through
    // `DMUXAI_BOARD_LAUNCH_TOKEN`, never argv, the board files or the item.
    #[cfg(unix)]
    #[test]
    fn tc_3800_prepare_writes_token_hash_not_argv() {
        use std::os::unix::fs::PermissionsExt;
        let _env = crate::state_path::test_env_lock();
        let h = hardening();
        let item = hardening_item(&h, Lane::Approved);
        let prepared = prepare(&h, &item);
        let token = prepared.launch_token().to_owned();
        assert!(token.len() >= 32, "token too short: {}", token.len());
        assert!(token.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(token, prepare_token_of_another_item(&h));

        let lock_path = h.board.join("runs").join(format!("{}.lock", item.id));
        let lock_mode = fs::metadata(&lock_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(lock_mode, 0o600);
        let dir_mode = fs::metadata(h.board.join("runs"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
        let lock = read_run_lock(&h.board, &item.id).unwrap();
        assert_eq!(
            lock.token_sha256.as_deref(),
            Some(launch_token_sha256(&token).as_str())
        );
        assert_eq!(lock.plan_hash, h.hash);
        assert_eq!(lock.actor, "bot:coordinator");
        assert_eq!(lock.pid, std::process::id());
        assert!(lock.created_ms > 0);
        assert_eq!(lock.prepared_lane, Some(Lane::Approved));

        let argv_file = h.dir.path().join("self_argv.txt");
        let env_file = h.dir.path().join("self_env.txt");
        let fake_self = write_fake_runner(
            h.dir.path(),
            "fake-self-token.sh",
            &format!(
                "#!/bin/sh\nprintf '%s' \"$DMUXAI_BOARD_LAUNCH_TOKEN\" > \"{env}.tmp\"\nprintf '%s\\n' \"$@\" > \"{argv}\"\nmv \"{env}.tmp\" \"{env}\"\nexit 0\n",
                env = env_file.display(),
                argv = argv_file.display(),
            ),
        );
        unsafe { std::env::set_var("DMUXAI_BOARD_SELF_BIN", &fake_self) };
        let launched = launch_detached_board_run(&h.store, prepared);
        unsafe { std::env::remove_var("DMUXAI_BOARD_SELF_BIN") };
        let launched = launched.unwrap();
        assert_eq!(launched.lane, Lane::InProgress);
        assert!(wait_for(Duration::from_secs(3), || env_file.exists()));
        assert_eq!(fs::read_to_string(&env_file).unwrap(), token);
        let argv = fs::read_to_string(&argv_file).unwrap();
        assert!(argv.contains("--exec-prepared"));
        assert!(!argv.contains(&token), "token leaked into argv: {argv}");
        assert!(!serde_json::to_string(&launched).unwrap().contains(&token));
        assert!(
            files_containing(&h.state, &token).is_empty(),
            "token persisted under state"
        );
    }

    fn prepare_token_of_another_item(h: &Hardening) -> String {
        let other = hardening_item(h, Lane::Auto);
        let prepared = prepare(h, &other);
        prepared.launch_token().to_owned()
    }

    // TC-3801 / FR-3801: exec-prepared needs the lock's token for that item and
    // plan hash; missing, wrong and reused tokens are refused (exit 5) without
    // touching the item, and the actor comes from the lock.
    #[test]
    fn tc_3801_exec_prepared_requires_launch_token() {
        let _env = crate::state_path::test_env_lock();
        let h = hardening();
        let item = hardening_item(&h, Lane::Approved);
        let prepared = prepare(&h, &item);
        let token = prepared.launch_token().to_owned();
        prepared.guard.disarm();
        let before = h.store.get(&item.id).unwrap();
        assert_eq!(before.lane, Lane::InProgress);

        let fake_bin = fake_ok_child(h.dir.path());
        unsafe { std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &fake_bin) };
        let wrong_hash = "0000000000000000";
        let attempts: [(Option<&str>, &str); 4] = [
            (None, h.hash.as_str()),
            (Some(""), h.hash.as_str()),
            (Some("00ff00ff00ff00ff00ff00ff00ff00ff"), h.hash.as_str()),
            (Some(token.as_str()), wrong_hash),
        ];
        for (presented, hash) in attempts {
            let err = run_item_execute_prepared(&h.store, &item.id, hash, presented, &h.state)
                .unwrap_err();
            assert_eq!(
                err.exit_code(),
                crate::agent_api::exit::FORBIDDEN,
                "{presented:?}"
            );
            assert_eq!(h.store.get(&item.id).unwrap(), before);
        }

        let done =
            run_item_execute_prepared(&h.store, &item.id, &h.hash, Some(&token), &h.state).unwrap();
        assert_eq!(done.lane, Lane::Done);
        let events = fs::read_to_string(h.board.join("events.jsonl")).unwrap();
        let last: Value = serde_json::from_str(events.lines().last().unwrap()).unwrap();
        assert_eq!(last["by"], "bot:coordinator");

        let after = h.store.get(&item.id).unwrap();
        let reuse = run_item_execute_prepared(&h.store, &item.id, &h.hash, Some(&token), &h.state)
            .unwrap_err();
        assert_eq!(reuse.exit_code(), crate::agent_api::exit::FORBIDDEN);
        assert_eq!(h.store.get(&item.id).unwrap(), after);
        unsafe { std::env::remove_var("DMUXAI_BOARD_CHILD_BIN") };
    }

    /// Force `item` into `in_progress` with a run lock holding a known token, as
    /// if it had been prepared from `prepared_lane`.
    fn force_prepared(h: &Hardening, item: &BoardItem, prepared_lane: Lane) -> String {
        h.store
            .move_lane(&item.id, Lane::InProgress, "owner", None)
            .unwrap();
        let token = generate_launch_token();
        write_run_lock(
            &h.board,
            &item.id,
            &RunLock {
                pid: std::process::id(),
                token_sha256: Some(launch_token_sha256(&token)),
                plan_hash: h.hash.clone(),
                actor: "bot:coordinator".to_owned(),
                created_ms: 1,
                prepared_lane: Some(prepared_lane),
            },
        )
        .unwrap();
        token
    }

    // TC-3802 / FR-3802: even with a valid token, exec-prepared runs only an item
    // approved by the owner for that plan hash, or one prepared from `auto`.
    #[test]
    fn tc_3802_exec_prepared_checks_decision() {
        let _env = crate::state_path::test_env_lock();
        let h = hardening();
        let fake_bin = fake_ok_child(h.dir.path());
        unsafe { std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &fake_bin) };

        let pending = hardening_item(&h, Lane::NeedsDecision);
        let rejected = hardening_item(&h, Lane::Rejected);
        let stale = hardening_item(&h, Lane::Approved);
        let approved = hardening_item(&h, Lane::Approved);
        let auto = hardening_item(&h, Lane::Auto);

        let item_file = h.board.join("items").join(format!("{}.json", stale.id));
        let mut raw: Value = serde_json::from_slice(&fs::read(&item_file).unwrap()).unwrap();
        raw["decision"]["plan_hash"] = Value::String("0000000000000000".to_owned());
        fs::write(&item_file, serde_json::to_vec_pretty(&raw).unwrap()).unwrap();

        let cases = [
            (
                &pending,
                Lane::NeedsDecision,
                Some(crate::agent_api::exit::FORBIDDEN),
            ),
            (
                &rejected,
                Lane::Rejected,
                Some(crate::agent_api::exit::FORBIDDEN),
            ),
            (
                &stale,
                Lane::Approved,
                Some(crate::agent_api::exit::CONFLICT),
            ),
            (&approved, Lane::Approved, None),
            (&auto, Lane::Auto, None),
        ];
        for (item, prepared_lane, refused) in cases {
            let token = force_prepared(&h, item, prepared_lane);
            let result =
                run_item_execute_prepared(&h.store, &item.id, &h.hash, Some(&token), &h.state);
            let current = h.store.get(&item.id).unwrap();
            match refused {
                Some(code) => {
                    let err = result.unwrap_err();
                    assert_eq!(err.exit_code(), code, "{}: {err}", item.title);
                    assert_eq!(current.lane, Lane::InProgress, "{}", item.title);
                    assert!(current.run_ids.is_empty(), "{}", item.title);
                }
                None => {
                    assert_eq!(result.unwrap().lane, Lane::Done, "{}", item.title);
                }
            }
        }
        unsafe { std::env::remove_var("DMUXAI_BOARD_CHILD_BIN") };
    }

    // TC-3808 / FR-3808: the parent reaps the detached child (no zombie), and the
    // run lock names the child so a dead child leaves a stale, inactive lock.
    #[cfg(target_os = "linux")]
    #[test]
    fn tc_3808_detached_child_reaped() {
        let _env = crate::state_path::test_env_lock();
        let h = hardening();
        let item = hardening_item(&h, Lane::Auto);
        let prepared = prepare(&h, &item);
        let pid_file = h.dir.path().join("child.pid");
        let fake_self = write_fake_runner(
            h.dir.path(),
            "fake-self-pid.sh",
            &format!(
                "#!/bin/sh\necho $$ > \"{p}.tmp\"\nmv \"{p}.tmp\" \"{p}\"\nexit 0\n",
                p = pid_file.display()
            ),
        );
        unsafe { std::env::set_var("DMUXAI_BOARD_SELF_BIN", &fake_self) };
        let launched = launch_detached_board_run(&h.store, prepared);
        unsafe { std::env::remove_var("DMUXAI_BOARD_SELF_BIN") };
        launched.unwrap();

        assert!(wait_for(Duration::from_secs(3), || pid_file.exists()));
        let child_pid: u32 = fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(read_run_lock(&h.board, &item.id).unwrap().pid, child_pid);

        // A zombie keeps its /proc entry until reaped; a reaped child has none.
        let reaped = || !Path::new(&format!("/proc/{child_pid}")).exists();
        assert!(
            wait_for(Duration::from_secs(3), reaped),
            "detached child {child_pid} left as a zombie"
        );
        assert!(wait_for(Duration::from_secs(3), || {
            !BoardLockGuard::is_active(&h.board, "runs", &item.id)
        }));
    }

    fn with_board_env<T>(child: &Path, data: &Path, work: impl FnOnce() -> T) -> T {
        unsafe {
            std::env::set_var("DMUXAI_BOARD_CHILD_BIN", child);
            std::env::set_var("DMUXAI_DATA_DIR", data);
        }
        let out = work();
        unsafe {
            std::env::remove_var("DMUXAI_BOARD_CHILD_BIN");
            std::env::remove_var("DMUXAI_DATA_DIR");
        }
        out
    }

    fn item_workspace(item: &BoardItem) -> String {
        item.workspace.path.clone().unwrap()
    }

    // TC-3820 / FR-3820: a board run appends a `running` link (and logs a
    // `session` event) before the child finishes; links are capped at 50 with
    // the oldest dropped; legacy items without `sessions` still load.
    #[test]
    fn tc_3820_run_appends_running_session_link() {
        use crate::board::{SESSIONS_MAX, SessionKind, SessionStatus};
        let _env = crate::state_path::test_env_lock();
        let h = hardening();
        let item = hardening_item(&h, Lane::Auto);
        let item_file = h.board.join("items").join(format!("{}.json", item.id));
        let during = h.dir.path().join("during.json");
        let child = write_fake_runner(
            h.dir.path(),
            "fake-snapshot.sh",
            &format!(
                "#!/bin/sh\ncat > /dev/null\ncp \"{}\" \"{}\"\nprintf '{{\"ok\":true,\"exit_code\":0,\"run_id\":\"0123456789abcdef\"}}\\n'\nexit 0\n",
                item_file.display(),
                during.display()
            ),
        );
        let data = h.dir.path().join("data");
        let done = with_board_env(&child, &data, || {
            run_item_execute(&h.store, prepare(&h, &item))
        })
        .unwrap();

        let seen: BoardItem = serde_json::from_slice(&fs::read(&during).unwrap()).unwrap();
        assert_eq!(seen.sessions.len(), 1);
        let running = &seen.sessions[0];
        assert_eq!(running.kind, SessionKind::Run);
        assert_eq!(running.status, SessionStatus::Running);
        assert_eq!(running.workspace_path, item_workspace(&item));
        assert!(running.ended_ms.is_none() && running.exit_code.is_none());
        let events = h.store.list_events(0).unwrap();
        let session_event = events
            .iter()
            .find(|e| e.item_id == item.id && e.kind == "session")
            .expect("session event");
        assert_eq!(session_event.by, "bot:coordinator");
        assert_eq!(done.lane, Lane::Done);
        assert_eq!(
            done.sessions.len(),
            1,
            "the running link is filled in place"
        );
        assert_eq!(done.sessions[0].status, SessionStatus::Completed);
        assert_eq!(done.sessions[0].started_ms, running.started_ms);

        // Boundary: at most SESSIONS_MAX links, the oldest dropped first.
        for n in 0..(SESSIONS_MAX as u64 + 5) {
            let link = crate::board::session::running_link(SessionKind::Ask, &h.ws, 10_000 + n);
            h.store.append_session(&item.id, link, "planner").unwrap();
        }
        let capped = h.store.get(&item.id).unwrap();
        assert_eq!(capped.sessions.len(), SESSIONS_MAX);
        assert_eq!(capped.sessions[0].started_ms, 10_005);

        // Legacy item JSON without `sessions` loads with an empty list.
        let mut raw: serde_json::Value =
            serde_json::from_slice(&fs::read(&item_file).unwrap()).unwrap();
        raw.as_object_mut().unwrap().remove("sessions");
        fs::write(&item_file, serde_json::to_vec(&raw).unwrap()).unwrap();
        assert!(h.store.get(&item.id).unwrap().sessions.is_empty());
    }

    // TC-3821 / FR-3821: the finished run fills the link from the child's
    // `--json` output and run manifest, with the `.md` files it changed in a git
    // workspace; a crashed child leaves a `failed` link with its exit code; a
    // non-git workspace has no md_paths; no provider session id is stored.
    #[test]
    fn tc_3821_run_result_fills_session_link() {
        use crate::board::SessionStatus;
        let _env = crate::state_path::test_env_lock();
        let h = hardening();
        let git = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&h.ws)
            .status()
            .unwrap();
        assert!(git.success());
        fs::write(h.ws.join("README.md"), "# untouched\n").unwrap();
        let data = h.dir.path().join("data");
        let item = hardening_item(&h, Lane::Auto);
        let ws = item_workspace(&item);
        crate::board::session::test_support::write_manifest(
            &data,
            &ws,
            "0123456789abcdef",
            "completed",
            Some("conv-1"),
            Some("graph-1"),
        );
        let writer = write_fake_runner(
            h.dir.path(),
            "fake-writer.sh",
            "#!/bin/sh\ncat > /dev/null\nmkdir -p docs/specs .dmuxai src\n\
             printf '# x\\n' > docs/specs/SPEC-x.md\nprintf 'x' > src/a.rs\nprintf 'x' > .dmuxai/n.md\n\
             printf '{\"ok\":true,\"exit_code\":0,\"run_id\":\"0123456789abcdef\",\"conversation_id\":\"conv-1\",\"graph_id\":\"graph-1\",\"agent\":\"cursor\",\"provider_session_id\":\"psid-SECRET\"}\\n'\nexit 0\n",
        );
        let done = with_board_env(&writer, &data, || {
            run_item_execute(&h.store, prepare(&h, &item))
        })
        .unwrap();
        let link = done.sessions.last().unwrap();
        assert_eq!(link.status, SessionStatus::Completed);
        assert_eq!(link.exit_code, Some(0));
        assert_eq!(link.run_id.as_deref(), Some("0123456789abcdef"));
        assert_eq!(link.conversation_id.as_deref(), Some("conv-1"));
        assert_eq!(link.graph_id.as_deref(), Some("graph-1"));
        assert_eq!(link.agent.as_deref(), Some("cursor-agent"));
        assert_eq!(link.model.as_deref(), Some("gpt-5"));
        assert!(link.ended_ms.is_some());
        assert_eq!(link.md_paths, vec!["docs/specs/SPEC-x.md".to_owned()]);
        assert!(files_containing(&h.board, "psid-SECRET").is_empty());

        // Failure: a crashing child (no JSON, exit 3) leaves a failed link.
        let crashed = hardening_item(&h, Lane::Auto);
        let crash = write_fake_runner(
            h.dir.path(),
            "fake-crash.sh",
            "#!/bin/sh\ncat > /dev/null\nexit 3\n",
        );
        let after = with_board_env(&crash, &data, || {
            run_item_execute(&h.store, prepare(&h, &crashed))
        })
        .unwrap();
        assert_eq!(after.lane, Lane::Unknown);
        let failed = after.sessions.last().unwrap();
        assert_eq!(failed.status, SessionStatus::Failed);
        assert_eq!(failed.exit_code, Some(3));
        assert!(failed.run_id.is_none() && failed.md_paths.is_empty());

        // Boundary: outside git, md_paths stay empty.
        let plain = hardening();
        let plain_item = hardening_item(&plain, Lane::Auto);
        let done = with_board_env(&writer, &data, || {
            run_item_execute(&plain.store, prepare(&plain, &plain_item))
        })
        .unwrap();
        assert!(done.sessions.last().unwrap().md_paths.is_empty());
    }

    // TC-3822 / FR-3822: `board ask` (with and without --revise) appends an
    // `ask` link with run id, conversation id and status.
    #[test]
    fn tc_3822_ask_appends_session_link() {
        use crate::board::{SessionKind, SessionStatus};
        let _env = crate::state_path::test_env_lock();
        let h = hardening();
        let data = h.dir.path().join("data");
        let item = hardening_item(&h, Lane::NeedsDecision);
        let (_, hash2) = edit_plan_from_json(
            &h.ws,
            &h.state,
            "ship",
            &sample_plan_json().replace("\"edit\"", "\"edit-v2\""),
            None,
        )
        .unwrap();
        let child = write_fake_runner(
            h.dir.path(),
            "fake-ask.sh",
            &format!(
                "#!/bin/sh\ncat > /dev/null\ncase \"$*\" in\n  *--read-only*)\n    printf '{{\"ok\":true,\"exit_code\":0,\"text\":\"answer\",\"run_id\":\"1111111111111111\",\"conversation_id\":\"conv-ask\",\"agent\":\"agy\"}}\\n'\n    exit 0 ;;\n  *--graph*)\n    printf '{{\"ok\":false,\"exit_code\":7,\"plan_hash\":\"{hash2}\",\"run_id\":\"2222222222222222\",\"conversation_id\":\"conv-rev\",\"graph_id\":\"g-rev\"}}\\n'\n    exit 7 ;;\nesac\nexit 1\n"
            ),
        );
        let ask = |revise: bool| AskParams {
            id: item.id.clone(),
            text: "why?".to_owned(),
            revise,
            agent: None,
            model: None,
            by: "bot:coord".to_owned(),
            state_root: h.state.clone(),
            resume: ResumeMode::Auto,
        };
        let answered = with_board_env(&child, &data, || ask_item(&h.store, ask(false))).unwrap();
        let link = answered.sessions.last().unwrap();
        assert_eq!(link.kind, SessionKind::Ask);
        assert_eq!(link.status, SessionStatus::Completed);
        assert_eq!(link.run_id.as_deref(), Some("1111111111111111"));
        assert_eq!(link.conversation_id.as_deref(), Some("conv-ask"));
        assert_eq!(link.agent.as_deref(), Some("agy"));

        let revised = with_board_env(&child, &data, || ask_item(&h.store, ask(true))).unwrap();
        assert_eq!(revised.plan.as_ref().unwrap().hash, hash2);
        let link = revised.sessions.last().unwrap();
        assert_eq!(link.kind, SessionKind::Ask);
        assert_eq!(link.status, SessionStatus::AwaitingApproval);
        assert_eq!(link.run_id.as_deref(), Some("2222222222222222"));
        assert_eq!(link.conversation_id.as_deref(), Some("conv-rev"));
        assert_eq!(link.graph_id.as_deref(), Some("g-rev"));
        assert_eq!(revised.sessions.len(), 2);

        // Failure: a failing planner child leaves a failed ask link.
        let failing = write_fake_runner(
            h.dir.path(),
            "fake-ask-fail.sh",
            "#!/bin/sh\ncat > /dev/null\nexit 1\n",
        );
        let failed = with_board_env(&failing, &data, || ask_item(&h.store, ask(false))).unwrap();
        let link = failed.sessions.last().unwrap();
        assert_eq!(link.status, SessionStatus::Failed);
        assert_eq!(link.exit_code, Some(1));
    }

    fn intake_request(h: &Hardening, title: &str, key: Option<&str>) -> AddItemRequest {
        AddItemRequest {
            title: title.to_owned(),
            summary: String::new(),
            kind: Kind::Feature,
            grade: None,
            lane: None,
            source_bot: Some("coord".to_owned()),
            source_channel: None,
            source_ref: None,
            workspace: Some(h.ws.clone()),
            recommendation: None,
            options: vec![],
            plan_hash: None,
            key: key.map(str::to_owned),
            by: "bot:coord".to_owned(),
            state_root: h.state.clone(),
        }
    }

    /// Fake `dmuxai run --graph --plan-only --json -`: saves stdin, argv and
    /// selected env under `dir`, then prints an exit-7 outcome for `hash`.
    fn fake_planner_child(dir: &Path, hash: &str, source: &str) -> PathBuf {
        write_fake_runner(
            dir,
            &format!("fake-planner-{source}.sh"),
            &format!(
                "#!/bin/sh\ncat > \"{d}/planner_stdin.txt\"\nprintf '%s\\n' \"$@\" > \"{d}/planner_argv.txt\"\nprintf 'web=%s\\nrun=%s\\nlaunch=%s\\nitem=%s\\n' \"$DMUXAI_WEB_TOKEN\" \"$DMUXAI_RUN_ID\" \"$DMUXAI_BOARD_LAUNCH_TOKEN\" \"$DMUXAI_BOARD_ITEM_ID\" > \"{d}/planner_env.txt\"\nprintf '{{\"ok\":false,\"exit_code\":7,\"plan_hash\":\"{hash}\",\"plan_source\":\"{source}\",\"planner_error\":\"planner exited 3 sk-ant-secret1234567890abcdef\"}}\\n'\nexit 7\n",
                d = dir.display(),
            ),
        )
    }

    // TC-3861 / SPEC-board-intake FR-3861: `board add --prompt` creates the item
    // in `planning`, runs the plan-only planner on the prompt and attaches its
    // plan (FR-3106 / FR-3130); detached intake returns `planning` and the
    // token-checked `board intake` finishes it; planner failures mark the item
    // `failed` with a masked error; invalid input creates nothing.
    #[test]
    fn tc_3861_board_add_prompt_plans() {
        let _env = crate::state_path::test_env_lock();
        let h = hardening();
        let prompt = "ship the intake feature\nwith two lines";
        let fake = fake_planner_child(h.dir.path(), &h.hash, "planner");
        unsafe { std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &fake) };

        let item = intake_add(
            &h.store,
            intake_request(&h, "blocking intake", None),
            prompt,
            IntakeMode::Blocking,
        )
        .unwrap();
        let planning = item.planning.as_ref().expect("planning status");
        assert_eq!(planning.state, PlanningState::Planned);
        assert_eq!(planning.plan_source.as_deref(), Some("planner"));
        assert!(planning.warning.is_none());
        assert!(planning.ended_ms.is_some());
        assert_eq!(item.plan.as_ref().unwrap().hash, h.hash);
        assert_eq!(item.lane, Lane::NeedsDecision);
        assert_eq!(item.planning_warning(), None);
        let last = item.thread.last().unwrap();
        assert_eq!(last.from, "planner");
        // SPEC-spec-review-gate FR-3715: the intake plan is stored spec-first
        // expanded, and the message names the stored plan.
        let plan = item.plan.as_ref().unwrap();
        assert_eq!(plan.spec_first_added, ["spec-1", "test-1"]);
        assert!(
            last.text
                .contains(&format!("Planned 3 steps (plan {}).", h.hash)),
            "{}",
            last.text
        );
        let link = item.sessions.last().expect("planning session link");
        assert_eq!(link.kind, crate::board::SessionKind::Ask);
        assert_eq!(link.status, crate::board::SessionStatus::AwaitingApproval);
        assert_eq!(link.exit_code, Some(7));
        assert_eq!(
            fs::read_to_string(h.dir.path().join("planner_stdin.txt")).unwrap(),
            prompt
        );

        // Detached: the parent returns `planning`; the hidden `board intake`
        // child gets the prompt on stdin and the token only in the env.
        let argv_file = h.dir.path().join("intake_argv.txt");
        let token_file = h.dir.path().join("intake_token.txt");
        let stdin_file = h.dir.path().join("intake_stdin.txt");
        let fake_self = write_fake_runner(
            h.dir.path(),
            "fake-self-intake.sh",
            &format!(
                "#!/bin/sh\ncat > \"{s}\"\nprintf '%s\\n' \"$@\" > \"{a}\"\nprintf '%s' \"$DMUXAI_BOARD_LAUNCH_TOKEN\" > \"{t}.tmp\"\nmv \"{t}.tmp\" \"{t}\"\nexit 0\n",
                s = stdin_file.display(),
                a = argv_file.display(),
                t = token_file.display(),
            ),
        );
        unsafe { std::env::set_var("DMUXAI_BOARD_SELF_BIN", &fake_self) };
        let detached = intake_add(
            &h.store,
            intake_request(&h, "detached intake", None),
            prompt,
            IntakeMode::Detached,
        );
        unsafe { std::env::remove_var("DMUXAI_BOARD_SELF_BIN") };
        let detached = detached.unwrap();
        assert_eq!(
            detached.planning.as_ref().unwrap().state,
            PlanningState::Planning
        );
        assert!(detached.plan.is_none());
        assert!(wait_for(Duration::from_secs(3), || token_file.exists()));
        let token = fs::read_to_string(&token_file).unwrap();
        let argv = fs::read_to_string(&argv_file).unwrap();
        assert_eq!(
            argv.lines().collect::<Vec<_>>(),
            ["board", "intake", detached.id.as_str()]
        );
        assert!(!argv.contains(&token));
        assert_eq!(fs::read_to_string(&stdin_file).unwrap(), prompt);
        let wrong = intake_execute_prepared(
            &h.store,
            &detached.id,
            Some("00ff00ff00ff00ff00ff00ff00ff00ff"),
            prompt,
            &h.state,
        )
        .unwrap_err();
        assert_eq!(wrong.exit_code(), crate::agent_api::exit::FORBIDDEN);
        let done = intake_execute_prepared(&h.store, &detached.id, Some(&token), prompt, &h.state)
            .unwrap();
        assert_eq!(
            done.planning.as_ref().unwrap().state,
            PlanningState::Planned
        );
        assert_eq!(done.plan.as_ref().unwrap().hash, h.hash);

        // Planner failure: exit 1 with a secret in the error is masked.
        let failing = write_fake_runner(
            h.dir.path(),
            "fake-planner-fail.sh",
            "#!/bin/sh\ncat > /dev/null\nprintf '{\"ok\":false,\"exit_code\":1,\"summary\":\"boom sk-ant-secret1234567890abcdef\"}\\n'\nexit 1\n",
        );
        unsafe { std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &failing) };
        let failed = intake_add(
            &h.store,
            intake_request(&h, "failing intake", None),
            prompt,
            IntakeMode::Blocking,
        )
        .unwrap();
        let planning = failed.planning.as_ref().unwrap();
        assert_eq!(planning.state, PlanningState::Failed);
        let error = planning.error.as_deref().unwrap();
        assert!(error.contains("planner exited 1"), "{error}");
        assert!(!error.contains("sk-ant-secret1234567890abcdef"), "{error}");
        assert!(failed.plan.is_none());
        assert!(
            failed
                .thread
                .last()
                .unwrap()
                .text
                .starts_with("Planning failed:"),
            "{:?}",
            failed.thread.last()
        );

        // Invalid input is refused before any item exists.
        let all = crate::board::store::ListFilter {
            include_all: true,
            ..Default::default()
        };
        let before = h.store.list(&all).unwrap().len();
        let mut missing_ws = intake_request(&h, "no workspace", None);
        missing_ws.workspace = Some(h.dir.path().join("missing"));
        let mut with_hash = intake_request(&h, "with hash", None);
        with_hash.plan_hash = Some(h.hash.clone());
        for (req, text) in [
            (missing_ws, prompt),
            (with_hash, prompt),
            (intake_request(&h, "empty prompt", None), "  \n"),
        ] {
            let err = intake_add(&h.store, req, text, IntakeMode::Blocking).unwrap_err();
            assert_eq!(err.exit_code(), crate::agent_api::exit::USAGE);
        }
        assert_eq!(h.store.list(&all).unwrap().len(), before);
        unsafe { std::env::remove_var("DMUXAI_BOARD_CHILD_BIN") };
    }

    // TC-3863 / SPEC-board-intake FR-3863: a prompt intake whose `key` matches
    // an existing item returns that item and starts no second planning run.
    #[test]
    fn tc_3863_key_idempotent_no_second_plan() {
        let _env = crate::state_path::test_env_lock();
        let h = hardening();
        let marker = h.dir.path().join("planner_ran.txt");
        let fake = write_fake_runner(
            h.dir.path(),
            "fake-planner-marker.sh",
            &format!(
                "#!/bin/sh\ncat > /dev/null\ntouch \"{m}\"\nexit 1\n",
                m = marker.display()
            ),
        );
        let existing = h
            .store
            .add(intake_request(&h, "keyed item", Some("issue-375")))
            .unwrap();
        let events_before = fs::read_to_string(h.board.join("events.jsonl")).unwrap();
        unsafe { std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &fake) };
        let again = intake_add(
            &h.store,
            intake_request(&h, "keyed item", Some("issue-375")),
            "plan it again",
            IntakeMode::Blocking,
        );
        unsafe { std::env::remove_var("DMUXAI_BOARD_CHILD_BIN") };
        let again = again.unwrap();
        assert_eq!(again.id, existing.id);
        assert!(again.planning.is_none());
        assert!(!marker.exists(), "a second planning run was started");
        assert!(!intake_lock_path(&h.board, &existing.id).exists());
        assert_eq!(
            fs::read_to_string(h.board.join("events.jsonl")).unwrap(),
            events_before
        );
    }

    // TC-3864 / SPEC-board-intake FR-3864: the planner child is exactly
    // `-C <ws> run --graph --plan-only --json -` (no --approve-plan, no trust
    // flags), its env has no DMUXAI_WEB_TOKEN / launch token and carries
    // DMUXAI_RUN_ID; a second planning run on the same item is a conflict.
    #[test]
    fn tc_3864_intake_child_policy() {
        let _env = crate::state_path::test_env_lock();
        let h = hardening();
        let fake = fake_planner_child(h.dir.path(), &h.hash, "planner");
        unsafe {
            std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &fake);
            std::env::set_var("DMUXAI_WEB_TOKEN", "web-token-should-not-leak");
            std::env::set_var(LAUNCH_TOKEN_ENV, "launch-token-should-not-leak");
        }
        let item = intake_add(
            &h.store,
            intake_request(&h, "policy intake", None),
            "plan the policy",
            IntakeMode::Blocking,
        );
        unsafe {
            std::env::remove_var("DMUXAI_BOARD_CHILD_BIN");
            std::env::remove_var("DMUXAI_WEB_TOKEN");
            std::env::remove_var(LAUNCH_TOKEN_ENV);
        }
        let item = item.unwrap();
        assert_eq!(
            item.planning.as_ref().unwrap().state,
            PlanningState::Planned
        );
        let argv = fs::read_to_string(h.dir.path().join("planner_argv.txt")).unwrap();
        let expected = intake_run_args(&h.ws);
        assert_eq!(argv.lines().collect::<Vec<_>>(), expected);
        for forbidden in [
            "--approve-plan",
            "--approve-plan-id",
            "--allow-sensitive",
            "--trust-workspace-config",
        ] {
            assert!(!argv.lines().any(|a| a == forbidden), "{forbidden}");
        }
        let env = fs::read_to_string(h.dir.path().join("planner_env.txt")).unwrap();
        assert!(env.contains("web=\n"), "{env}");
        assert!(env.contains("launch=\n"), "{env}");
        let run_id = env
            .lines()
            .find_map(|l| l.strip_prefix("run="))
            .unwrap_or_default();
        assert!(!run_id.is_empty(), "{env}");
        assert!(env.contains(&format!("item={}\n", item.id)), "{env}");
        assert!(!intake_lock_path(&h.board, &item.id).exists());

        let held = intake_prepare(&h.store, &item.id).unwrap();
        let lock_path = h.board.join("runs").join(format!("{}.plan.lock", item.id));
        assert!(lock_path.exists());
        let Err(conflict) = intake_prepare(&h.store, &item.id) else {
            panic!("second planning run was not refused");
        };
        assert_eq!(conflict.exit_code(), crate::agent_api::exit::CONFLICT);
        assert!(conflict.to_string().contains("planning run"), "{conflict}");
        drop(held);
        assert!(!lock_path.exists());
        drop(intake_prepare(&h.store, &item.id).unwrap());
    }

    /// Gives `item` a work session (a `run` link in `conv-x` by cursor-agent)
    /// and seeds that conversation's database: active cursor binding, stale agy.
    fn with_work_session(h: &Hardening, item: &BoardItem) {
        let mut link = session::running_link(SessionKind::Run, &h.ws, 1_000);
        link.conversation_id = Some("conv-x".to_owned());
        link.agent = Some("cursor-agent".to_owned());
        session::test_support::seed_conversation_db(&h.state, &link.workspace_path, "conv-x", 2);
        h.store.append_session(&item.id, link, "planner").unwrap();
    }

    /// Fake child that logs argv and env and answers like `run --json`; with
    /// `--conversation` it reports `resume.mode` (`summary` for
    /// `--fresh-session`/`--fork-summary`, else `native`).
    fn resume_child(h: &Hardening) -> (PathBuf, PathBuf) {
        let log = h.dir.path().join("ask-argv.log");
        let child = write_fake_runner(
            h.dir.path(),
            "fake-resume.sh",
            &format!(
                "#!/bin/sh\ncat > /dev/null\nprintf '%s | env:%s\\n' \"$*\" \"$(env | grep -c -e DMUXAI_ALLOW_SENSITIVE -e DMUXAI_TRUST_WORKSPACE_CONFIG)\" >> \"{log}\"\n\
                 conv=conv-x\nmode=native\ncase \"$*\" in\n  *--fork-summary*) conv=conv-fork; mode=summary ;;\n  *--fresh-session*) mode=summary ;;\nesac\n\
                 case \"$*\" in\n  *--conversation*)\n    printf '{{\"ok\":true,\"exit_code\":0,\"text\":\"answer\",\"run_id\":\"1111111111111111\",\"conversation_id\":\"%s\",\"agent\":\"cursor-agent\",\"resume\":{{\"mode\":\"%s\",\"agent\":\"cursor-agent\"}}}}\\n' \"$conv\" \"$mode\"\n    exit 0 ;;\nesac\n\
                 printf '{{\"ok\":true,\"exit_code\":0,\"text\":\"item answer\"}}\\n'\nexit 0\n",
                log = log.display()
            ),
        );
        (child, log)
    }

    fn resume_ask(h: &Hardening, item: &BoardItem, resume: ResumeMode) -> AskParams {
        AskParams {
            id: item.id.clone(),
            text: "what changed?".to_owned(),
            revise: false,
            agent: None,
            model: None,
            by: "owner".to_owned(),
            state_root: h.state.clone(),
            resume,
        }
    }

    fn last_argv(log: &Path) -> String {
        fs::read_to_string(log)
            .unwrap_or_default()
            .lines()
            .last()
            .unwrap_or_default()
            .to_owned()
    }

    // TC-3832 / FR-3832: with a work session, auto/native/fresh run the child
    // with `--conversation conv-x --agent cursor-agent`, fresh adds
    // `--fresh-session`, off keeps the item-only ask; native without an active
    // binding is a conflict (exit 4, `no_active_binding`); native/fresh without
    // a work session are usage errors and auto falls back to off.
    #[test]
    fn tc_3832_ask_resume_modes() {
        let _env = crate::state_path::test_env_lock();
        let h = hardening();
        let data = h.dir.path().join("data");
        let (child, log) = resume_child(&h);
        let item = hardening_item(&h, Lane::NeedsDecision);
        with_work_session(&h, &item);

        for mode in [ResumeMode::Auto, ResumeMode::Native, ResumeMode::Fresh] {
            with_board_env(&child, &data, || {
                ask_item_report(&h.store, resume_ask(&h, &item, mode))
            })
            .unwrap();
            let argv = last_argv(&log);
            assert!(
                argv.contains("run --conversation conv-x --agent cursor-agent --read-only --json"),
                "{mode:?}: {argv}"
            );
            assert!(
                argv.contains(&format!("--board-item {}", item.id)),
                "{argv}"
            );
            assert_eq!(argv.contains("--fresh-session"), mode == ResumeMode::Fresh);
            assert!(!argv.contains("--fork-summary"));
        }

        let off = with_board_env(&child, &data, || {
            ask_item_report(&h.store, resume_ask(&h, &item, ResumeMode::Off))
        })
        .unwrap();
        assert!(!last_argv(&log).contains("--conversation"));
        assert_eq!(off.resume.as_ref().unwrap().mode, "off");

        // Failure: --agent agy has only a stale binding.
        let lines_before = fs::read_to_string(&log).unwrap().lines().count();
        let native_agy = with_board_env(&child, &data, || {
            ask_item_report(
                &h.store,
                AskParams {
                    agent: Some("agy".to_owned()),
                    ..resume_ask(&h, &item, ResumeMode::Native)
                },
            )
        })
        .unwrap_err();
        assert_eq!(native_agy.exit_code(), crate::agent_api::exit::CONFLICT);
        assert!(native_agy.to_string().contains(NO_ACTIVE_BINDING));
        assert_eq!(
            fs::read_to_string(&log).unwrap().lines().count(),
            lines_before,
            "a refused ask spawns no child"
        );

        // Boundary: an item without a work session.
        let bare = hardening_item(&h, Lane::NeedsDecision);
        for mode in [ResumeMode::Native, ResumeMode::Fresh] {
            let err = with_board_env(&child, &data, || {
                ask_item_report(&h.store, resume_ask(&h, &bare, mode))
            })
            .unwrap_err();
            assert_eq!(err.exit_code(), crate::agent_api::exit::USAGE, "{mode:?}");
        }
        let auto = with_board_env(&child, &data, || {
            ask_item_report(&h.store, resume_ask(&h, &bare, ResumeMode::Auto))
        })
        .unwrap();
        assert_eq!(auto.resume.as_ref().unwrap().mode, "off");
        assert!(!last_argv(&log).contains("--conversation"));

        // --revise ignores --resume (FR-3132 plan revision).
        let revise = AskParams {
            revise: true,
            ..resume_ask(&h, &item, ResumeMode::Native)
        };
        let prepared = ask_item_prepare(&h.store, revise).unwrap();
        assert!(prepared.resume.is_none() && prepared.planned_resume().is_none());
    }

    // TC-3833 / FR-3833: the planner message is prefixed with the mode and
    // agent, the result reports `resume.mode`, and the ask link records the
    // work conversation id.
    #[test]
    fn tc_3833_ask_reports_resume_mode() {
        use crate::board::resume::ask_answer_json;
        let _env = crate::state_path::test_env_lock();
        let h = hardening();
        let data = h.dir.path().join("data");
        let (child, _log) = resume_child(&h);
        let item = hardening_item(&h, Lane::NeedsDecision);
        with_work_session(&h, &item);

        let prepared = ask_item_prepare(&h.store, resume_ask(&h, &item, ResumeMode::Auto)).unwrap();
        let planned = prepared.planned_resume().unwrap();
        assert_eq!(planned.mode, "native");
        assert_eq!(planned.agent.as_deref(), Some("cursor-agent"));
        let answer = with_board_env(&child, &data, || {
            ask_item_execute_report(&h.store, prepared)
        })
        .unwrap();
        let last = answer.item.thread.last().unwrap();
        assert_eq!(last.from, "planner");
        assert_eq!(last.text, "[native resume · cursor-agent] answer");
        let json = ask_answer_json(&answer.item, answer.resume.as_ref());
        assert_eq!(json["resume"]["mode"], "native");
        assert_eq!(json["resume"]["agent"], "cursor-agent");
        let link = answer.item.sessions.last().unwrap();
        assert_eq!(link.kind, SessionKind::Ask);
        assert_eq!(link.conversation_id.as_deref(), Some("conv-x"));
        assert_eq!(link.agent.as_deref(), Some("cursor-agent"));

        let fresh = with_board_env(&child, &data, || {
            ask_item_report(&h.store, resume_ask(&h, &item, ResumeMode::Fresh))
        })
        .unwrap();
        assert_eq!(fresh.resume.as_ref().unwrap().mode, "summary");
        assert!(
            fresh
                .item
                .thread
                .last()
                .unwrap()
                .text
                .starts_with("[summary resume · cursor-agent] ")
        );

        // Failure: a crashing child still reports the planned mode.
        let crash = write_fake_runner(
            h.dir.path(),
            "fake-resume-crash.sh",
            "#!/bin/sh\ncat > /dev/null\nexit 1\n",
        );
        let failed = with_board_env(&crash, &data, || {
            ask_item_report(&h.store, resume_ask(&h, &item, ResumeMode::Auto))
        })
        .unwrap();
        let text = &failed.item.thread.last().unwrap().text;
        assert!(
            text.starts_with("[native resume · cursor-agent] planner ask failed (exit 1)"),
            "{text}"
        );
        assert_eq!(
            failed
                .item
                .sessions
                .last()
                .unwrap()
                .conversation_id
                .as_deref(),
            Some("conv-x")
        );
    }

    // TC-3834 / FR-3834: during a live board run, auto asks in a new
    // conversation seeded with the summary (`--fork-summary`, mode summary,
    // never native) and says so; native is a conflict.
    #[test]
    fn tc_3834_ask_during_run_uses_summary() {
        let _env = crate::state_path::test_env_lock();
        let h = hardening();
        let data = h.dir.path().join("data");
        let (child, log) = resume_child(&h);
        let item = hardening_item(&h, Lane::Approved);
        with_work_session(&h, &item);
        let running = prepare(&h, &item);
        assert_eq!(running.item.lane, Lane::InProgress);

        let prepared = ask_item_prepare(&h.store, resume_ask(&h, &item, ResumeMode::Auto)).unwrap();
        assert_eq!(prepared.planned_resume().unwrap().mode, "summary");
        let answer = with_board_env(&child, &data, || {
            ask_item_execute_report(&h.store, prepared)
        })
        .unwrap();
        let argv = last_argv(&log);
        assert!(argv.contains("--conversation conv-x"), "{argv}");
        assert!(argv.contains("--fork-summary"), "{argv}");
        assert_eq!(answer.resume.as_ref().unwrap().mode, "summary");
        let text = &answer.item.thread.last().unwrap().text;
        assert!(
            text.starts_with(
                "[summary resume · cursor-agent] (new conversation; a board run is in progress) "
            ),
            "{text}"
        );
        assert_eq!(
            answer
                .item
                .sessions
                .last()
                .unwrap()
                .conversation_id
                .as_deref(),
            Some("conv-fork"),
            "the running conversation is never appended to"
        );

        let native = ask_item_prepare(&h.store, resume_ask(&h, &item, ResumeMode::Native))
            .err()
            .expect("native must be refused during a run");
        assert_eq!(native.exit_code(), crate::agent_api::exit::CONFLICT);

        // Boundary: in progress without a live lock is not a live run.
        drop(running);
        if !BoardLockGuard::is_active(&h.board, "runs", &item.id) {
            let prepared =
                ask_item_prepare(&h.store, resume_ask(&h, &item, ResumeMode::Auto)).unwrap();
            assert_eq!(prepared.planned_resume().unwrap().mode, "native");
        }
    }

    // TC-3835 / FR-3835: every resume mode runs the child with `--read-only`,
    // never with --allow-sensitive/--trust-workspace-config (argv or env), and
    // writes no decision or check.
    #[test]
    fn tc_3835_ask_resume_stays_read_only() {
        let _env = crate::state_path::test_env_lock();
        let h = hardening();
        let data = h.dir.path().join("data");
        let (child, log) = resume_child(&h);
        let item = hardening_item(&h, Lane::NeedsDecision);
        with_work_session(&h, &item);
        let before = h.store.get(&item.id).unwrap();

        for mode in [
            ResumeMode::Auto,
            ResumeMode::Native,
            ResumeMode::Fresh,
            ResumeMode::Off,
        ] {
            with_board_env(&child, &data, || {
                ask_item_report(&h.store, resume_ask(&h, &item, mode))
            })
            .unwrap();
        }
        let lines = fs::read_to_string(&log).unwrap();
        assert_eq!(lines.lines().count(), 4);
        for line in lines.lines() {
            assert!(line.contains("--read-only"), "{line}");
            assert!(!line.contains("--allow-sensitive"), "{line}");
            assert!(!line.contains("--trust-workspace-config"), "{line}");
            assert!(line.ends_with("env:0"), "{line}");
        }
        let after = h.store.get(&item.id).unwrap();
        assert_eq!(after.lane, before.lane);
        assert_eq!(after.decision, before.decision);
        assert_eq!(after.checked, before.checked);
    }

    fn edit_extra(file: Option<&str>) -> AskExtra {
        AskExtra {
            file: file.map(str::to_owned),
            edit: true,
            home: None,
            draft: false,
        }
    }

    /// Fake child logging argv/env to `argv.log` and the prompt to
    /// `prompt.txt`, then running `body` (cwd is the workspace).
    fn edit_child(h: &Hardening, name: &str, body: &str) -> (PathBuf, PathBuf, PathBuf) {
        let log = h.dir.path().join(format!("{name}-argv.log"));
        let prompt = h.dir.path().join(format!("{name}-prompt.txt"));
        let child = write_fake_runner(
            h.dir.path(),
            &format!("{name}.sh"),
            &format!(
                "#!/bin/sh\ncat > \"{prompt}\"\nprintf '%s | run:%s item:%s | env:%s\\n' \"$*\" \"${{DMUXAI_RUN_ID:+set}}\" \"${{DMUXAI_BOARD_ITEM_ID-unset}}\" \"$(env | grep -c -e DMUXAI_ALLOW_SENSITIVE -e DMUXAI_TRUST_WORKSPACE_CONFIG)\" >> \"{log}\"\n{body}",
                prompt = prompt.display(),
                log = log.display()
            ),
        );
        (child, log, prompt)
    }

    // TC-3843 / FR-3843, FR-3842: an edit turn runs `run --conversation C
    // --agent A --no-spec-first --json` with the write policy (no
    // `--read-only`) and never --allow-sensitive/--trust-workspace-config/
    // --approve-plan (argv or env); exit 7 is reported as "needs approval —
    // not applied" (masked) and approves nothing; other exits show the error;
    // without a work session it starts a new summary-seeded conversation.
    #[test]
    fn tc_3843_edit_turn_policy_and_exit7() {
        let _env = crate::state_path::test_env_lock();
        let h = hardening();
        let data = h.dir.path().join("data");
        let item = hardening_item(&h, Lane::NeedsDecision);
        with_work_session(&h, &item);
        let before = h.store.get(&item.id).unwrap();
        let (child, log, _prompt) = edit_child(
            &h,
            "edit-exit7",
            "printf '{\"ok\":false,\"exit_code\":7,\"error\":\"sensitive gate: Bearer sk-secret-123456\",\"run_id\":\"2222222222222222\",\"conversation_id\":\"conv-x\",\"resume\":{\"mode\":\"native\",\"agent\":\"cursor-agent\"}}\\n'\nexit 7\n",
        );

        let answer = with_board_env(&child, &data, || {
            ask_item_report_with(
                &h.store,
                resume_ask(&h, &item, ResumeMode::Auto),
                edit_extra(None),
            )
        })
        .unwrap();
        let argv = last_argv(&log);
        assert!(
            argv.contains(
                "run --conversation conv-x --agent cursor-agent --no-spec-first --json --board-item"
            ),
            "{argv}"
        );
        for forbidden in [
            "--read-only",
            "--allow-sensitive",
            "--trust-workspace-config",
            "--approve-plan",
            "--fork-summary",
        ] {
            assert!(!argv.contains(forbidden), "{forbidden}: {argv}");
        }
        assert!(argv.ends_with("env:0"), "{argv}");
        // The edit child gets a run id but, like every ask child, no board
        // item id (SPEC-coordinator-observability FR-3852).
        assert!(argv.contains("| run:set item:unset |"), "{argv}");
        let last = answer.item.thread.last().unwrap();
        assert_eq!(last.from, "planner");
        assert!(
            last.text.starts_with(
                "[native resume \u{b7} cursor-agent] [edit] needs approval \u{2014} not applied"
            ),
            "{}",
            last.text
        );
        assert!(!last.text.contains("sk-secret-123456"), "{}", last.text);
        assert_eq!(answer.item.sessions.len(), before.sessions.len() + 1);
        let link = answer.item.sessions.last().unwrap();
        assert_eq!(link.kind, SessionKind::Ask);
        assert_eq!(link.mode.as_deref(), Some("edit"));
        assert_eq!(link.exit_code, Some(7));
        assert_eq!(link.status, crate::board::SessionStatus::AwaitingApproval);
        let after = h.store.get(&item.id).unwrap();
        assert_eq!(after.lane, before.lane);
        assert_eq!(after.plan, before.plan);
        assert_eq!(after.decision, before.decision);
        assert_eq!(after.checked, before.checked);

        // Failure: another exit code shows the masked error.
        let (crash, _, _) = edit_child(
            &h,
            "edit-crash",
            "echo 'boom token=sk-secret-123456' >&2\nexit 1\n",
        );
        let failed = with_board_env(&crash, &data, || {
            ask_item_report_with(
                &h.store,
                resume_ask(&h, &item, ResumeMode::Auto),
                edit_extra(None),
            )
        })
        .unwrap();
        let text = &failed.item.thread.last().unwrap().text;
        assert!(text.contains("edit failed (exit 1): boom"), "{text}");
        assert!(!text.contains("sk-secret-123456"), "{text}");

        // Boundary: without a work session the turn starts a new conversation
        // whose prompt begins with the item summary.
        let bare = hardening_item(&h, Lane::NeedsDecision);
        let (ok, ok_log, ok_prompt) = edit_child(
            &h,
            "edit-ok",
            "printf '{\"ok\":true,\"exit_code\":0,\"text\":\"done\"}\\n'\nexit 0\n",
        );
        let fresh = with_board_env(&ok, &data, || {
            ask_item_report_with(
                &h.store,
                AskParams {
                    agent: Some("cursor-agent".to_owned()),
                    ..resume_ask(&h, &bare, ResumeMode::Auto)
                },
                edit_extra(None),
            )
        })
        .unwrap();
        let argv = last_argv(&ok_log);
        assert!(
            argv.contains("run --agent cursor-agent --no-spec-first --json -"),
            "{argv}"
        );
        assert!(!argv.contains("--conversation") && !argv.contains("--read-only"));
        let prompt = fs::read_to_string(&ok_prompt).unwrap();
        assert!(
            prompt.starts_with(super::super::resume::WORK_SUMMARY_HEADER),
            "{prompt}"
        );
        assert_eq!(fresh.resume.as_ref().unwrap().mode, "summary");

        // Failure: an edit never revises the plan.
        let revise = AskParams {
            revise: true,
            ..resume_ask(&h, &item, ResumeMode::Auto)
        };
        let err = ask_item_prepare_with(&h.store, revise, edit_extra(None))
            .err()
            .expect("edit + revise must be refused");
        assert_eq!(err.exit_code(), crate::agent_api::exit::USAGE);
    }

    // TC-3844 / FR-3844: after an edit turn the changed workspace-relative
    // paths (git status before/after, already-dirty files included, at most
    // 50) are listed in the thread and the result, an `ask` link with
    // `mode: "edit"` records the changed `.md` files, and lane, plan,
    // decision and checked record are unchanged; a live board run is a
    // conflict.
    #[test]
    fn tc_3844_edit_turn_records_changes() {
        let _env = crate::state_path::test_env_lock();
        let h = hardening();
        let data = h.dir.path().join("data");
        let git = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&h.ws)
            .status()
            .unwrap();
        assert!(git.success());
        fs::create_dir_all(h.ws.join("docs")).unwrap();
        fs::write(h.ws.join("docs/spec.md"), "# Spec\n\nold line\n").unwrap();
        fs::write(h.ws.join("docs/other.md"), "# Other\n").unwrap();
        let item = hardening_item(&h, Lane::NeedsDecision);
        with_work_session(&h, &item);
        let before = h.store.get(&item.id).unwrap();
        let (child, _log, prompt) = edit_child(
            &h,
            "edit-changes",
            "if grep -q BULK \"$(dirname \"$0\")/edit-changes-prompt.txt\"; then\n  mkdir -p bulk\n  i=0\n  while [ $i -lt 60 ]; do echo x > bulk/f$i.txt; i=$((i+1)); done\nelse\n  printf 'new line\\n' >> docs/spec.md\n  mkdir -p notes\n  echo hi > notes/new.txt\nfi\n\
             printf '{\"ok\":true,\"exit_code\":0,\"text\":\"Updated the spec.\",\"run_id\":\"3333333333333333\",\"conversation_id\":\"conv-x\",\"resume\":{\"mode\":\"native\",\"agent\":\"cursor-agent\"}}\\n'\nexit 0\n",
        );

        let answer = with_board_env(&child, &data, || {
            ask_item_report_with(
                &h.store,
                AskParams {
                    text: "add a line".to_owned(),
                    ..resume_ask(&h, &item, ResumeMode::Auto)
                },
                edit_extra(Some("docs/spec.md")),
            )
        })
        .unwrap();
        assert_eq!(
            answer.changed_paths,
            vec!["docs/spec.md".to_owned(), "notes/new.txt".to_owned()]
        );
        let prompt_text = fs::read_to_string(&prompt).unwrap();
        assert!(prompt_text.contains("Change the file docs/spec.md as requested."));
        assert!(prompt_text.contains("old line"), "{prompt_text}");
        let thread = &answer.item.thread;
        let owner = &thread[thread.len() - 2];
        assert_eq!(owner.text, "[edit \u{b7} docs/spec.md] add a line");
        let last = thread.last().unwrap();
        assert_eq!(
            last.text,
            "[native resume \u{b7} cursor-agent] [edit \u{b7} docs/spec.md] Updated the spec.\n\nChanged files:\n- docs/spec.md\n- notes/new.txt"
        );
        let link = answer.item.sessions.last().unwrap();
        assert_eq!(link.kind, SessionKind::Ask);
        assert_eq!(link.mode.as_deref(), Some("edit"));
        assert_eq!(link.md_paths, vec!["docs/spec.md".to_owned()]);
        assert_eq!(link.conversation_id.as_deref(), Some("conv-x"));
        let after = h.store.get(&item.id).unwrap();
        assert_eq!(after.lane, before.lane);
        assert_eq!(after.plan, before.plan);
        assert_eq!(after.decision, before.decision);
        assert_eq!(after.checked, before.checked);

        // Boundary: at most 50 changed paths are reported.
        let bulk = with_board_env(&child, &data, || {
            ask_item_report_with(
                &h.store,
                AskParams {
                    text: "BULK".to_owned(),
                    ..resume_ask(&h, &item, ResumeMode::Auto)
                },
                edit_extra(None),
            )
        })
        .unwrap();
        assert_eq!(bulk.changed_paths.len(), EDIT_CHANGED_PATHS_MAX);
        assert!(bulk.changed_paths.iter().all(|p| p.starts_with("bulk/")));

        // Failure: an edit during a live board run is a conflict and spawns
        // nothing.
        let approved = hardening_item(&h, Lane::Approved);
        let running = prepare(&h, &approved);
        let err = ask_item_prepare_with(
            &h.store,
            resume_ask(&h, &approved, ResumeMode::Auto),
            edit_extra(None),
        )
        .err()
        .expect("edit during a run must be refused");
        assert_eq!(err.exit_code(), crate::agent_api::exit::CONFLICT);
        drop(running);
    }

    const GRILL_ID: &str = "0123456789abcdef";
    const GRILL_DOCS_JSON: &str = r#"{"slug":"export","spec_path":"docs/specs/SPEC-export.md","spec_hash":"0123456789abcdef","plan_path":"docs/plans/PLAN-export.md","plan_hash":"fedcba9876543210","written_ms":1}"#;

    /// Fake planner child stopping at the grill interview (exit 8); saves its
    /// argv as `argv-<name>.txt`.
    fn fake_grill_child(dir: &Path, name: &str) -> PathBuf {
        write_fake_runner(
            dir,
            &format!("fake-grill-{name}.sh"),
            &format!(
                "#!/bin/sh\ncat > /dev/null\nprintf '%s\\n' \"$@\" > \"{d}/argv-{name}.txt\"\nprintf '{{\"ok\":false,\"exit_code\":8,\"error_kind\":\"interview_required\",\"interview_id\":\"{GRILL_ID}\",\"interview_round\":1,\"round\":1,\"hint\":\"dmuxai interview answer {GRILL_ID} --text 1 yes\",\"run_id\":\"3333333333333333\",\"conversation_id\":\"conv-grill\"}}\\n'\nexit 8\n",
                d = dir.display(),
            ),
        )
    }

    /// Fake planner child continuing a confirmed interview: docs written, plan
    /// parked (exit 7).
    fn fake_grill_done_child(dir: &Path, name: &str, hash: &str) -> PathBuf {
        write_fake_runner(
            dir,
            &format!("fake-grill-done-{name}.sh"),
            &format!(
                "#!/bin/sh\ncat > /dev/null\nprintf '%s\\n' \"$@\" > \"{d}/argv-{name}.txt\"\nprintf '{{\"ok\":false,\"exit_code\":7,\"plan_hash\":\"{hash}\",\"plan_source\":\"planner\",\"interview_id\":\"{GRILL_ID}\",\"interview_round\":2,\"interview_docs\":{GRILL_DOCS_JSON},\"run_id\":\"4444444444444444\",\"conversation_id\":\"conv-grill\"}}\\n'\nexit 7\n",
                d = dir.display(),
            ),
        )
    }

    // TC-3914 / FR-3912, INT-3900: an intake child that stops at the grill
    // interview (exit 8) leaves the item in `planning.state = interviewing`
    // (not failed) with the interview id and round, posts the hint, logs an
    // `interview_requested` event and records an `awaiting_interview` ask
    // link. Continuing after the owner's answers passes `--interview <id>`
    // (never --approve-plan) and attaches the plan on exit 7 (`planned`,
    // `interview_confirmed`). A timed-out continuation stays `interviewing`;
    // a true planner crash stays `failed`.
    #[test]
    fn tc_3914_intake_exit_8_is_interviewing() {
        use crate::board::{SessionKind, SessionStatus};
        let _env = crate::state_path::test_env_lock();
        let h = hardening();
        let prompt = "add a CSV export to the admin report";
        let grill = fake_grill_child(h.dir.path(), "first");
        unsafe { std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &grill) };
        let item = intake_add(
            &h.store,
            intake_request(&h, "grill intake", None),
            prompt,
            IntakeMode::Blocking,
        );
        unsafe { std::env::remove_var("DMUXAI_BOARD_CHILD_BIN") };
        let item = item.unwrap();
        let planning = item.planning.as_ref().expect("planning");
        assert_eq!(planning.state, PlanningState::Interviewing);
        assert_eq!(planning.interview_id.as_deref(), Some(GRILL_ID));
        assert_eq!(planning.interview_round, Some(1));
        assert!(planning.error.is_none());
        assert!(item.plan.is_none());
        let last = item.thread.last().unwrap();
        assert_eq!(last.from, crate::board::store::INTERVIEW_ACTOR);
        assert!(
            last.text.contains("dmuxai interview answer"),
            "{}",
            last.text
        );
        let link = item.sessions.last().expect("ask link");
        assert_eq!(link.kind, SessionKind::Ask);
        assert_eq!(link.status, SessionStatus::AwaitingInterview);
        assert_eq!(link.exit_code, Some(8));
        assert_eq!(link.conversation_id.as_deref(), Some("conv-grill"));
        let events = h.store.list_events(0).unwrap();
        let requested = events
            .iter()
            .find(|e| e.item_id == item.id && e.kind == "interview_requested")
            .expect("interview_requested event");
        assert_eq!(requested.detail.interview_id.as_deref(), Some(GRILL_ID));
        assert_eq!(requested.detail.round, Some(1));
        assert!(
            requested
                .detail
                .hint
                .as_deref()
                .is_some_and(|hint| hint.contains(GRILL_ID))
        );

        // A timed-out continuation keeps the interview open.
        let slow = write_fake_runner(
            h.dir.path(),
            "fake-grill-slow.sh",
            "#!/bin/sh\ncat > /dev/null\nsleep 5\n",
        );
        unsafe {
            std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &slow);
            std::env::set_var("DMUXAI_BOARD_CHILD_TIMEOUT_SECS", "1");
        }
        let timed_out = intake_continue(&h.store, &item.id, prompt, &h.state);
        unsafe { std::env::remove_var("DMUXAI_BOARD_CHILD_TIMEOUT_SECS") };
        let timed_out = timed_out.unwrap();
        let planning = timed_out.planning.as_ref().unwrap();
        assert_eq!(planning.state, PlanningState::Interviewing);
        assert_eq!(planning.interview_id.as_deref(), Some(GRILL_ID));
        assert!(
            planning
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("timed out")
        );

        // The owner answered and confirmed: the continuation attaches the plan.
        let done = fake_grill_done_child(h.dir.path(), "second", &h.hash);
        unsafe { std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &done) };
        let planned = intake_continue(&h.store, &item.id, prompt, &h.state);
        unsafe { std::env::remove_var("DMUXAI_BOARD_CHILD_BIN") };
        let planned = planned.unwrap();
        let planning = planned.planning.as_ref().unwrap();
        assert_eq!(planning.state, PlanningState::Planned);
        assert_eq!(planned.plan.as_ref().unwrap().hash, h.hash);
        assert_eq!(planned.lane, Lane::NeedsDecision);
        let argv = fs::read_to_string(h.dir.path().join("argv-second.txt")).unwrap();
        let argv: Vec<&str> = argv.lines().collect();
        let at = argv
            .iter()
            .position(|a| *a == "--interview")
            .expect("--interview");
        assert_eq!(argv[at + 1], GRILL_ID);
        for forbidden in [
            "--approve-plan",
            "--approve-plan-id",
            "--allow-sensitive",
            "--trust-workspace-config",
        ] {
            assert!(!argv.contains(&forbidden), "{forbidden}");
        }
        assert!(
            h.store
                .list_events(0)
                .unwrap()
                .iter()
                .any(|e| e.item_id == item.id && e.kind == "interview_confirmed")
        );
        // Continuing an item that is not interviewing is a conflict.
        let again = intake_continue(&h.store, &item.id, prompt, &h.state).unwrap_err();
        assert_eq!(again.exit_code(), crate::agent_api::exit::CONFLICT);

        // A true planner crash stays `failed`.
        let crash = write_fake_runner(
            h.dir.path(),
            "fake-grill-crash.sh",
            "#!/bin/sh\ncat > /dev/null\nexit 3\n",
        );
        unsafe { std::env::set_var("DMUXAI_BOARD_CHILD_BIN", &crash) };
        let crashed = intake_add(
            &h.store,
            intake_request(&h, "crashing intake", None),
            prompt,
            IntakeMode::Blocking,
        );
        unsafe { std::env::remove_var("DMUXAI_BOARD_CHILD_BIN") };
        assert_eq!(
            crashed.unwrap().planning.unwrap().state,
            PlanningState::Failed
        );
    }

    // TC-3907 / FR-3906: after the interview wrote its SPEC and PLAN, the
    // board item (planning + the intake ask link in the same conversation)
    // and `runs show` of the planning run point at the same paths and hashes.
    #[test]
    fn tc_3907_docs_linked_to_session() {
        let _env = crate::state_path::test_env_lock();
        let h = hardening();
        let data = h.dir.path().join("data");
        let prompt = "add a CSV export to the admin report";
        let ws = crate::workspace::normalize_workspace_path(&h.ws).unwrap();
        let docs: crate::graph::interview::InterviewDocs =
            serde_json::from_str(GRILL_DOCS_JSON).unwrap();
        // The planning run's journal, as `run --graph --plan-only` writes it.
        crate::board::session::test_support::write_manifest(
            &data,
            &ws,
            "4444444444444444",
            "awaiting_approval",
            Some("conv-grill"),
            Some("graph-grill"),
        );
        let runs_dir = data
            .join("repos")
            .join(crate::state_path::repo_key_for_canonical(&ws))
            .join("runs");
        let journal = crate::run_journal::JournalStore::new(runs_dir);
        let mut manifest = journal.load("4444444444444444").unwrap();
        manifest.end_summary = Some(crate::runs_view::interview_end_summary(
            Some(&h.hash),
            GRILL_ID,
            2,
            "dmuxai run --graph --approve-plan-id x -",
            Some(&docs),
        ));
        journal.save(&manifest).unwrap();

        let grill = fake_grill_child(h.dir.path(), "first");
        let item = with_board_env(&grill, &data, || {
            intake_add(
                &h.store,
                intake_request(&h, "linked intake", None),
                prompt,
                IntakeMode::Blocking,
            )
        })
        .unwrap();
        let done = fake_grill_done_child(h.dir.path(), "second", &h.hash);
        let planned = with_board_env(&done, &data, || {
            intake_continue(&h.store, &item.id, prompt, &h.state)
        })
        .unwrap();

        let planning = planned.planning.as_ref().unwrap();
        assert_eq!(planning.interview_docs.as_ref(), Some(&docs));
        let link = planned.sessions.last().unwrap();
        assert_eq!(link.run_id.as_deref(), Some("4444444444444444"));
        assert_eq!(link.conversation_id.as_deref(), Some("conv-grill"));
        assert_eq!(
            link.md_paths,
            vec![docs.spec_path.clone(), docs.plan_path.clone()]
        );
        let first = &planned.sessions[planned.sessions.len() - 2];
        assert_eq!(
            first.conversation_id, link.conversation_id,
            "interview and doc write share the intake conversation"
        );
        let confirmed = h
            .store
            .list_events(0)
            .unwrap()
            .into_iter()
            .find(|e| e.item_id == item.id && e.kind == "interview_confirmed")
            .expect("interview_confirmed");
        assert_eq!(
            confirmed.detail.spec_paths,
            vec![docs.spec_path.clone(), docs.plan_path.clone()]
        );

        let detail =
            crate::runs_view::run_detail(&journal, Some(&h.ws), "4444444444444444", 0).unwrap();
        let shown = &detail["interview"];
        assert_eq!(shown["interview_id"], GRILL_ID);
        assert_eq!(shown["docs"]["spec_path"], docs.spec_path.as_str());
        assert_eq!(shown["docs"]["spec_hash"], docs.spec_hash.as_str());
        assert_eq!(shown["docs"]["plan_path"], docs.plan_path.as_str());
        assert_eq!(shown["docs"]["plan_hash"], docs.plan_hash.as_str());
        // A run without an interview shows none.
        crate::board::session::test_support::write_manifest(
            &data,
            &ws,
            "5555555555555555",
            "completed",
            None,
            None,
        );
        let plain =
            crate::runs_view::run_detail(&journal, Some(&h.ws), "5555555555555555", 0).unwrap();
        assert!(plain["interview"].is_null());
    }

    // TC-4313 (SPEC-dashboard-agent-pick FR-4313)
    #[test]
    fn tc_4313_explicit_agent_overrides_resume_and_revise_routing() {
        let dir = tempdir().unwrap();
        let store = BoardStore::open(dir.path().join("board")).unwrap();
        let ws = dir.path().join("ws");
        fs::create_dir_all(&ws).unwrap();
        let mut item = store
            .add(crate::board::AddItemRequest {
                title: "Agent override".to_owned(),
                kind: crate::board::Kind::Feature,
                summary: "Test FR-4313".to_owned(),
                grade: None,
                lane: None,
                source_bot: None,
                source_channel: None,
                source_ref: None,
                workspace: Some(ws.clone()),
                recommendation: None,
                options: Vec::new(),
                plan_hash: None,
                key: None,
                by: "owner".to_owned(),
                state_root: dir.path().to_path_buf(),
            })
            .unwrap();
        item.sessions.push(crate::board::SessionLink {
            kind: crate::board::SessionKind::Run,
            started_ms: 1,
            ended_ms: Some(2),
            workspace_path: ws.to_string_lossy().into_owned(),
            conversation_id: Some("conv-1".to_owned()),
            run_id: None,
            graph_id: None,
            agent: Some("cursor".to_owned()),
            model: None,
            mode: None,
            status: crate::board::SessionStatus::Completed,
            exit_code: Some(0),
            md_paths: Vec::new(),
        });

        // Differing explicit agent skips resume.
        let diff_params = AskParams {
            id: item.id.clone(),
            text: "hi".to_owned(),
            revise: false,
            agent: Some("codex".to_owned()),
            model: None,
            by: "owner".to_owned(),
            state_root: dir.path().to_path_buf(),
            resume: crate::board::resume::ResumeMode::Auto,
        };
        assert!(
            plan_ask_resume(&store, &item, &diff_params)
                .unwrap()
                .is_none(),
            "differing explicit agent must skip resume"
        );

        // Same agent (via alias) keeps resume.
        let same_params = AskParams {
            agent: Some("cursor-agent".to_owned()),
            ..diff_params
        };
        assert!(
            plan_ask_resume(&store, &item, &same_params)
                .unwrap()
                .is_some(),
            "matching explicit agent should still resume"
        );

        // Revise child gets DMUXAI_ROUTING_DEFAULT_AGENT when agent is set, empty when omitted.
        assert_eq!(
            revise_child_env(Some("cursor")),
            vec![(
                crate::settings::ROUTING_DEFAULT_AGENT_ENV,
                crate::runner_id::CURSOR_RUNNER_ID.to_owned()
            )]
        );
        assert!(revise_child_env(None).is_empty());
        assert!(revise_child_env(Some("  ")).is_empty());

        // Settings honour DMUXAI_ROUTING_DEFAULT_AGENT (non-empty only, canonicalized).
        let mut settings = crate::settings::DmuxSettings::default();
        settings.apply_routing_default_agent_env(Some("cursor"));
        assert_eq!(
            settings.routing_default_agent.as_deref(),
            Some(crate::runner_id::CURSOR_RUNNER_ID)
        );
        settings.apply_routing_default_agent_env(Some("  "));
        assert_eq!(
            settings.routing_default_agent.as_deref(),
            Some(crate::runner_id::CURSOR_RUNNER_ID)
        );
    }
}
