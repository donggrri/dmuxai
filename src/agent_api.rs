//! Shared helpers for the agent-facing surfaces: headless CLI, MCP server and
//! HTTP API (SPEC-agent-api FR-760..FR-767).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::custom_agent::CustomAgentSpec;
use crate::settings::DmuxSettings;
use crate::todo::{NewTodo, Todo, TodoError, TodoSource, TodoStatus, TodoStore};

/// Stable process exit codes for the headless CLI (FR-761, FR-762).
pub mod exit {
    pub const OK: i32 = 0;
    pub const FAILED: i32 = 1;
    pub const USAGE: i32 = 2;
    pub const NOT_FOUND: i32 = 3;
    pub const CONFLICT: i32 = 4;
    pub const FORBIDDEN: i32 = 5;
    pub const INTERNAL: i32 = 6;
    /// Plan approval or sensitive gate required in headless mode (FR-947, FR-944).
    pub const APPROVAL_REQUIRED: i32 = 7;
    /// A grill interview round or confirmation waits for a human
    /// (SPEC-grill-interview FR-3911).
    pub const INTERVIEW_REQUIRED: i32 = 8;
    pub const CANCELLED: i32 = 130;
}

/// The stable `error_kind` string of a headless exit code (FR-2140).
///
/// A busy database (or any other conflict) is reported as `"conflict"`, and an
/// internal error as `"internal"`, so a machine caller can tell the two apart
/// without parsing the message. Other exit codes carry no error kind.
pub fn error_kind_for_exit(code: i32) -> Option<&'static str> {
    match code {
        exit::CONFLICT => Some("conflict"),
        exit::INTERNAL => Some("internal"),
        exit::INTERVIEW_REQUIRED => Some("interview_required"),
        _ => None,
    }
}

/// An error that carries the exit code it maps to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError {
    pub code: i32,
    pub message: String,
}

impl ApiError {
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "ok": false,
            "exit_code": self.code,
            "error": self.message,
            "error_kind": error_kind_for_exit(self.code),
        })
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<TodoError> for ApiError {
    fn from(error: TodoError) -> Self {
        match error {
            TodoError::NotFound => Self::new(exit::NOT_FOUND, "to-do not found"),
            TodoError::Invalid(message) => Self::new(exit::USAGE, message),
            TodoError::Storage(message) => Self::new(exit::INTERNAL, message),
        }
    }
}

/// Opens the user-level decision board store (FR-3100).
pub fn open_board_store() -> Result<crate::board::BoardStore, ApiError> {
    let base = crate::state_path::state_base()
        .map_err(|e| ApiError::new(exit::INTERNAL, e.to_string()))?
        .join("board");
    crate::board::BoardStore::open(base).map_err(|e| ApiError::new(e.exit_code(), e.to_string()))
}

/// Opens the per-repo to-do store (same database as the TUI, FR-540).
pub fn open_todo_store(workspace_root: &Path) -> Result<TodoStore, ApiError> {
    let db_path = crate::state_path::repo_db_path(workspace_root)
        .map_err(|e| ApiError::new(exit::INTERNAL, e.to_string()))?;
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| ApiError::new(exit::INTERNAL, e.to_string()))?;
    }
    TodoStore::open(&db_path).map_err(ApiError::from)
}

/// Parses a `--status` filter value.
pub fn parse_todo_status(value: &str) -> Result<TodoStatus, ApiError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "open" => Ok(TodoStatus::Open),
        "running" => Ok(TodoStatus::Running),
        "done" => Ok(TodoStatus::Done),
        other => Err(ApiError::new(
            exit::USAGE,
            format!("invalid status '{other}' (expected open, running or done)"),
        )),
    }
}

/// `todo add` (FR-762): creates a manual to-do.
pub fn todo_add(store: &TodoStore, title: &str, body: &str) -> Result<Todo, ApiError> {
    if title.trim().is_empty() {
        return Err(ApiError::new(exit::USAGE, "title is required"));
    }
    store
        .create(NewTodo {
            title: title.trim().to_owned(),
            body: body.to_owned(),
            source: TodoSource::Manual,
            source_ref: None,
        })
        .map_err(ApiError::from)
}

/// `todo list` (FR-762): all to-dos, optionally filtered by status.
pub fn todo_list(store: &TodoStore, status: Option<TodoStatus>) -> Result<Vec<Todo>, ApiError> {
    let todos = store.list().map_err(ApiError::from)?;
    Ok(todos
        .into_iter()
        .filter(|todo| status.is_none_or(|s| todo.status == s))
        .collect())
}

/// Runner ids known to this workspace: built-ins plus `[[agents.custom]]`.
pub fn runner_ids(settings: &DmuxSettings) -> Vec<(String, String)> {
    let mut ids = vec![
        (
            crate::runner_id::CURSOR_RUNNER_ID.to_owned(),
            "Cursor".to_owned(),
        ),
        ("agy".to_owned(), "AGY".to_owned()),
        ("codex".to_owned(), "Codex".to_owned()),
    ];
    for spec in &settings.custom_agents {
        ids.push((spec.name.clone(), spec.label().to_owned()));
    }
    ids
}

/// Whether `runner` may run under `[graph] allowed_runners` (NFR-762, FR-813).
pub fn runner_allowed(settings: &DmuxSettings, runner: &str) -> bool {
    settings.graph_runner_allowed(runner)
}

/// Headless run admission: whether `runner` may run under `[graph] allowed_runners`
/// (FR-2838) and `[runners.<id>] enabled` (FR-3307). With `allowed_runners`
/// unset, every enabled registered runner is admitted (true). With the list set,
/// membership and `enabled` decide admission (empty list = false).
pub fn runner_run_admitted(settings: &DmuxSettings, runner: &str) -> bool {
    let runner = crate::runner_id::canonical_runner_id(runner);
    if !settings.runner_enabled(&runner) {
        return false;
    }
    match &settings.graph_allowed_runners {
        None => true,
        Some(allowed) => allowed
            .iter()
            .any(|r| crate::runner_id::canonical_runner_id(r) == runner),
    }
}

fn resolve_status_dashboard(workspace_root: &Path) -> Value {
    if let Some(d) = crate::web::discovery::read_discovery(workspace_root)
        && crate::web::discovery::process_alive(d.pid)
    {
        let url = d.base_url.trim_end_matches('/').to_string();
        let mut val = json!({
            "url": url,
            "port": d.port,
            "pid": d.pid,
            "process_alive": true,
            "token_required": d.token_required,
            "source": "workspace",
        });
        if d.token_required {
            val["token_file"] = json!(
                crate::web::discovery::discovery_path(workspace_root)
                    .display()
                    .to_string()
            );
        }
        return val;
    }
    if let Some(d) = crate::web::discovery::read_user_discovery() {
        let url = d.base_url.trim_end_matches('/').to_string();
        let mut val = json!({
            "url": url,
            "port": d.port,
            "pid": d.pid,
            "process_alive": true,
            "token_required": d.token_required,
            "source": "user",
        });
        if d.token_required
            && let Some(tok) = d.token
        {
            val["token_file"] = json!(
                crate::web::discovery::user_discovery_path()
                    .ok()
                    .map(|p| p.display().to_string())
            );
            let _ = tok;
        }
        return val;
    }
    Value::Null
}

fn agent_status_state(to_state: &str) -> &'static str {
    match to_state {
        "started" | "running" | "pending" | "stalled" => "running",
        "completed" => "done",
        "error" => "failed",
        "cancelled" => "cancelled",
        _ => "idle",
    }
}

/// One conversation's run object (FR-763, FR-820). `prev` is that same
/// conversation only, so a second conversation does not replace it.
fn apply_agent_status_event(prev: Option<&Value>, rec: &crate::events::EventRecord) -> Value {
    let state = agent_status_state(&rec.to_state);
    let mut run_val = json!({ "state": state });
    let prev_running =
        prev.filter(|prev| prev.get("state").and_then(|s| s.as_str()) == Some("running"));
    if state == "running" {
        let prev_start = prev_running.and_then(|prev| prev.get("started_at_ms").cloned());
        let started_at = prev_start.unwrap_or_else(|| json!(rec.ts_ms));
        run_val["started_at_ms"] = started_at.clone();

        let prev_output = prev_running.and_then(|prev| prev.get("last_output_at_ms").cloned());
        let last_output = match rec.to_state.as_str() {
            "stalled" | "pending" => prev_output.unwrap_or(started_at),
            _ => json!(rec.ts_ms),
        };
        run_val["last_output_at_ms"] = last_output;
    } else if state != "idle" {
        // done / failed / cancelled carry ended_at and, when the
        // run's start is known, its duration (FR-820).
        run_val["ended_at_ms"] = json!(rec.ts_ms);
        if let Some(start) = prev_running
            .and_then(|prev| prev.get("started_at_ms"))
            .and_then(|v| v.as_u64())
        {
            run_val["started_at_ms"] = json!(start);
            run_val["duration_ms"] = json!(rec.ts_ms.saturating_sub(start));
        }
        if let Some(last_output) =
            prev_running.and_then(|prev| prev.get("last_output_at_ms").cloned())
        {
            run_val["last_output_at_ms"] = last_output;
        }
    }
    if let Some(node) = rec.node.clone() {
        run_val["node"] = json!(node);
    } else if let Some(prev_node) = prev_running.and_then(|prev| prev.get("node").cloned()) {
        run_val["node"] = prev_node;
    }
    run_val
}

struct TrackedRun {
    run: Value,
    seq: u64,
    /// `false` when every event for this entry omitted `task` (legacy logs).
    has_task: bool,
}

fn run_state(run: &Value) -> Option<&str> {
    run.get("state").and_then(|state| state.as_str())
}

fn is_terminal_run(run: &Value) -> bool {
    matches!(run_state(run), Some("done" | "failed" | "cancelled"))
}

/// Runner status from its conversation runs (FR-4651, FR-4653). One entry is
/// returned unchanged, so a legacy log with no conversation id stays as it was.
fn fold_agent_status(mut runs: Vec<TrackedRun>) -> Value {
    if runs.len() == 1 {
        return runs.pop().expect("one run").run;
    }
    let any_task = runs.iter().any(|tracked| tracked.has_task);
    let running: Vec<&TrackedRun> = runs
        .iter()
        .filter(|tracked| run_state(&tracked.run) == Some("running"))
        .filter(|tracked| {
            // A no-id `started` must not outlive a later id-bearing turn.
            // An id-bearing non-terminal entry stays, however old it is:
            // a silent live turn and an abandoned one look the same in the log.
            !(any_task && !tracked.has_task)
        })
        .collect();
    if running.is_empty() {
        return runs
            .into_iter()
            .filter(|tracked| is_terminal_run(&tracked.run))
            .max_by_key(|tracked| {
                (
                    tracked
                        .run
                        .get("ended_at_ms")
                        .and_then(|value| value.as_u64())
                        .unwrap_or(0),
                    tracked.seq,
                )
            })
            .map(|tracked| tracked.run)
            .unwrap_or_else(|| json!({ "state": "idle" }));
    }
    if running.len() == 1 {
        return running[0].run.clone();
    }
    let started_at = running
        .iter()
        .filter_map(|tracked| tracked.run.get("started_at_ms").and_then(|v| v.as_u64()))
        .min();
    let last_output = running
        .iter()
        .filter_map(|tracked| {
            tracked
                .run
                .get("last_output_at_ms")
                .and_then(|v| v.as_u64())
        })
        .max();
    let node = running
        .iter()
        .max_by_key(|tracked| {
            (
                tracked
                    .run
                    .get("last_output_at_ms")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0),
                tracked.seq,
            )
        })
        .and_then(|tracked| tracked.run.get("node"))
        .filter(|node| !node.is_null())
        .cloned();
    let mut run = json!({ "state": "running" });
    if let Some(started_at) = started_at {
        run["started_at_ms"] = json!(started_at);
    }
    if let Some(last_output) = last_output {
        run["last_output_at_ms"] = json!(last_output);
    }
    if let Some(node) = node {
        run["node"] = node;
    }
    run
}

/// `dmuxai status --json` (FR-763).
pub fn status_json(workspace_root: &Path) -> Value {
    let settings = DmuxSettings::load(workspace_root);
    let mut warnings: Vec<String> = settings.config_warnings.clone();
    if let Some(warning) = crate::cursor_sandbox::write_run_warning() {
        warnings.push(warning);
    }
    let workspace = crate::workspace::normalize_workspace_path(workspace_root)
        .unwrap_or_else(|_| workspace_root.display().to_string());

    let mut task_runs: HashMap<(String, Option<String>), TrackedRun> = HashMap::new();
    let events_path = crate::events::events_path(workspace_root);
    if let Ok(records) = std::fs::read_to_string(&events_path) {
        for line in records.lines() {
            if let Ok(mut rec) = serde_json::from_str::<crate::events::EventRecord>(line)
                && let Some(runner) = rec
                    .runner
                    .take()
                    .map(|r| crate::runner_id::canonical_runner_id(&r))
            {
                rec.runner = Some(runner.clone());
                let key = (runner, rec.task.clone());
                if rec.kind == "activity" {
                    if let Some(prev) = task_runs.get_mut(&key)
                        && prev.run.get("state").and_then(|s| s.as_str()) == Some("running")
                    {
                        prev.run["last_output_at_ms"] = json!(rec.ts_ms);
                    }
                    continue;
                }
                if rec.kind != "agent" {
                    continue;
                }
                let prev = task_runs.get(&key).map(|tracked| tracked.run.clone());
                let run = apply_agent_status_event(prev.as_ref(), &rec);
                let has_task = rec.task.is_some();
                task_runs.insert(
                    key,
                    TrackedRun {
                        run,
                        seq: rec.seq,
                        has_task,
                    },
                );
            }
        }
    }

    let mut grouped: HashMap<String, Vec<TrackedRun>> = HashMap::new();
    for ((runner, _), tracked) in task_runs {
        grouped.entry(runner).or_default().push(tracked);
    }
    let last_agent_run: HashMap<String, Value> = grouped
        .into_iter()
        .map(|(runner, runs)| (runner, fold_agent_status(runs)))
        .collect();

    let agents: Vec<Value> = runner_ids(&settings)
        .into_iter()
        .map(|(id, label)| {
            let allowed = runner_run_admitted(&settings, &id);
            let graph_allowed = settings.graph_runner_allowed(&id);
            let run = last_agent_run
                .get(&id)
                .cloned()
                .unwrap_or_else(|| json!({ "state": "idle" }));
            json!({ "id": id, "label": label, "allowed": allowed, "graph_allowed": graph_allowed, "run": run })
        })
        .collect();

    let todos = match open_todo_store(workspace_root).and_then(|store| todo_list(&store, None)) {
        Ok(list) => {
            let count = |s: TodoStatus| list.iter().filter(|t| t.status == s).count();
            json!({
                "open": count(TodoStatus::Open),
                "running": count(TodoStatus::Running),
                "done": count(TodoStatus::Done),
            })
        }
        Err(error) => {
            warnings.push(format!("to-dos unavailable: {error}"));
            Value::Null
        }
    };

    let graphs_dir = workspace_root.join(".dmuxai").join("graphs");
    let last_graph = match crate::web::FileGraphSource::new(workspace_root).poll() {
        Some(graph) => json!({ "id": graph.id, "phase": graph.phase, "counts": graph.counts }),
        None => {
            let has_files = std::fs::read_dir(&graphs_dir)
                .map(|mut entries| entries.next().is_some())
                .unwrap_or(false);
            if has_files {
                warnings.push("last graph run could not be read".to_owned());
            }
            Value::Null
        }
    };

    let events_path = crate::events::events_path(workspace_root);
    let last_seq = crate::events::EventLog::open(workspace_root, workspace.clone()).last_seq();

    let dashboard = resolve_status_dashboard(workspace_root);

    json!({
        "workspace": workspace,
        "version": env!("CARGO_PKG_VERSION"),
        "agents": agents,
        "allowed_runners": settings.graph_allowed_runners,
        // FR-930: graph engineering is always on; the deprecated setting no longer exists.
        "graph_enabled": true,
        "todos": todos,
        "last_graph": last_graph,
        "events": { "path": events_path.display().to_string(), "last_seq": last_seq },
        "dashboard": dashboard,
        "warnings": warnings,
    })
}

pub(crate) fn runner_installed(id: &str, spec: Option<&CustomAgentSpec>) -> Option<bool> {
    if id.eq_ignore_ascii_case(crate::runner_id::CURSOR_RUNNER_ID) {
        if let Some(bin) = std::env::var_os("DMUXAI_CURSOR_BIN") {
            let text = bin.to_string_lossy();
            if Path::new(&*text).is_absolute() || text.chars().any(std::path::is_separator) {
                Some(crate::settings::is_executable_file(Path::new(&*text)))
            } else {
                Some(crate::settings::find_on_path(&text).is_some())
            }
        } else {
            Some(crate::settings::find_on_path("cursor-agent").is_some())
        }
    } else if id.eq_ignore_ascii_case("agy") {
        if let Some(bin) = std::env::var_os("DMUXAI_AGY_BIN") {
            let text = bin.to_string_lossy();
            if Path::new(&*text).is_absolute() || text.chars().any(std::path::is_separator) {
                Some(crate::settings::is_executable_file(Path::new(&*text)))
            } else {
                Some(crate::settings::find_on_path(&text).is_some())
            }
        } else {
            Some(crate::settings::find_on_path("agy").is_some())
        }
    } else if id.eq_ignore_ascii_case("codex") {
        if let Some(bin) = std::env::var_os("DMUXAI_CODEX_BIN") {
            let text = bin.to_string_lossy();
            if Path::new(&*text).is_absolute() || text.chars().any(std::path::is_separator) {
                Some(crate::settings::is_executable_file(Path::new(&*text)))
            } else {
                Some(crate::settings::find_on_path(&text).is_some())
            }
        } else {
            Some(crate::settings::find_on_path("codex").is_some())
        }
    } else if let Some(spec) = spec {
        if spec.builtin && spec.name.eq_ignore_ascii_case("grok") {
            Some(crate::settings::find_grok_bin().is_some())
        } else if spec.builtin && spec.name.eq_ignore_ascii_case("opencode") {
            Some(crate::settings::find_opencode_bin().is_some())
        } else if let Some(cmd) = spec
            .command
            .first()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            if Path::new(cmd).is_absolute() || cmd.chars().any(std::path::is_separator) {
                Some(crate::settings::is_executable_file(Path::new(cmd)))
            } else {
                Some(crate::settings::find_on_path(cmd).is_some())
            }
        } else {
            None
        }
    } else {
        None
    }
}

/// `dmuxai runners --json` (FR-2831).
pub fn runners_json(settings: &DmuxSettings) -> Value {
    let runners: Vec<Value> = runner_ids(settings)
        .into_iter()
        .map(|(id, label)| {
            let spec = settings
                .custom_agents
                .iter()
                .find(|s| s.name.eq_ignore_ascii_case(&id));
            let kind = if id.eq_ignore_ascii_case(crate::runner_id::CURSOR_RUNNER_ID)
                || id.eq_ignore_ascii_case("agy")
                || id.eq_ignore_ascii_case("codex")
            {
                "builtin"
            } else if spec.is_some_and(|s| s.builtin) {
                "preset"
            } else {
                "custom"
            };
            let enabled = settings.runner_enabled(&id);
            let allowed = runner_run_admitted(settings, &id);
            let graph_allowed = settings.graph_runner_allowed(&id);
            let installed = runner_installed(&id, spec);
            let default_model = settings
                .runner_models
                .get(&id)
                .or_else(|| settings.runner_models.get(&id.to_ascii_lowercase()))
                .cloned()
                .or_else(|| spec.and_then(|s| s.default_model.clone()))
                .or_else(|| crate::model_policy::default_model_for_runner(&id).map(str::to_owned));
            let model_policy = if id.eq_ignore_ascii_case(crate::runner_id::CURSOR_RUNNER_ID) {
                "any model reported by cursor-agent (default composer-2.5); fast blocked unless [models] allow_fast".to_owned()
            } else if id.eq_ignore_ascii_case("agy") {
                "any model reported by agy; fast blocked unless [models] allow_fast".to_owned()
            } else if id.eq_ignore_ascii_case("codex") {
                "composer-2.5 only".to_owned()
            } else if id.eq_ignore_ascii_case("grok") {
                "grok-* without fast".to_owned()
            } else if let Some(spec) = spec {
                if let Some(pattern) = &spec.allowed_models {
                    format!("allowed_models = {pattern}")
                } else {
                    "any non-fast model".to_owned()
                }
            } else {
                "any non-fast model".to_owned()
            };

            let mut entry = serde_json::Map::new();
            entry.insert("id".to_owned(), json!(id));
            if id == crate::runner_id::CURSOR_RUNNER_ID {
                entry.insert("aliases".to_owned(), json!(["cursor"]));
            }
            entry.insert("label".to_owned(), json!(label));
            entry.insert("kind".to_owned(), json!(kind));
            entry.insert("enabled".to_owned(), json!(enabled));
            entry.insert("allowed".to_owned(), json!(allowed));
            entry.insert("graph_allowed".to_owned(), json!(graph_allowed));
            entry.insert("installed".to_owned(), json!(installed));
            entry.insert("default_model".to_owned(), json!(default_model));
            entry.insert("model_policy".to_owned(), json!(model_policy));
            if crate::cursor_sandbox::is_cursor_runner(&id) {
                let report = crate::cursor_sandbox::report();
                entry.insert("sandbox".to_owned(), json!(report.status.as_str()));
                if let Some(warning) = report.warning {
                    entry.insert("sandbox_warning".to_owned(), json!(warning));
                }
            }
            Value::Object(entry)
        })
        .collect();

    json!({
        "ok": true,
        "runners": runners,
    })
}

/// Parses output from `agy models` (FR-2833).
pub fn parse_agy_models(stdout: &str) -> Vec<(String, Option<String>)> {
    let mut results = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for line in stdout.lines() {
        let trimmed_line = line.trim();
        let Some(first_char) = trimmed_line.chars().next() else {
            continue;
        };
        if !first_char.is_ascii_lowercase() && !first_char.is_ascii_digit() {
            continue;
        }

        let (raw_id, raw_label) = if let Some((id, rest)) = trimmed_line.split_once('\t') {
            (id, Some(rest))
        } else if let Some((id, rest)) = trimmed_line.split_once(|c: char| c.is_ascii_whitespace())
        {
            (id, Some(rest))
        } else {
            (trimmed_line, None)
        };

        let id = raw_id.trim();
        if id.is_empty() || id.contains(char::is_whitespace) {
            continue;
        }

        let label = raw_label
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        if seen.insert(id.to_owned()) {
            results.push((id.to_owned(), label));
        }
    }

    results
}

/// Parses `cursor-agent --list-models` stdout (`<id> - <label>` lines).
pub fn parse_cursor_list_models(stdout: &str) -> Vec<(String, Option<String>)> {
    let mut results = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for line in stdout.lines() {
        let trimmed = line.trim();
        let Some((raw_id, raw_label)) = trimmed.split_once(" - ") else {
            continue;
        };
        let id = raw_id.trim();
        if id.is_empty() {
            continue;
        }
        let label = raw_label.trim();
        let label = label.strip_suffix(" (default)").unwrap_or(label);
        let label = if label.is_empty() {
            None
        } else {
            Some(label.to_owned())
        };
        if seen.insert(id.to_owned()) {
            results.push((id.to_owned(), label));
        }
    }

    results
}

const MODEL_LISTING_COMMAND_TTL: Duration = Duration::from_secs(60);
const MODEL_LISTING_STATIC_TTL: Duration = Duration::from_secs(5);
const MODEL_LISTING_DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone)]
struct CachedModelListing {
    fetched_at: Instant,
    listing: ModelListing,
}

type ModelListingCacheMap = HashMap<(String, PathBuf, PathBuf), CachedModelListing>;

static MODEL_LISTING_CACHE: OnceLock<Mutex<ModelListingCacheMap>> = OnceLock::new();

fn model_listing_cache() -> &'static Mutex<ModelListingCacheMap> {
    MODEL_LISTING_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Clears the in-process model listing cache (tests).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn clear_model_listing_cache() {
    model_listing_cache().lock().unwrap().clear();
}

fn listing_cache_ttl(source: &str) -> Duration {
    if source == "command" {
        MODEL_LISTING_COMMAND_TTL
    } else {
        MODEL_LISTING_STATIC_TTL
    }
}

fn model_listing_cache_key(
    runner: &str,
    program: &Path,
    workspace_root: &Path,
) -> (String, PathBuf, PathBuf) {
    (
        runner.to_ascii_lowercase(),
        program.to_path_buf(),
        workspace_root.to_path_buf(),
    )
}

fn get_cached_model_listing(
    runner: &str,
    program: &Path,
    workspace_root: &Path,
) -> Option<ModelListing> {
    let key = model_listing_cache_key(runner, program, workspace_root);
    let cache = model_listing_cache().lock().unwrap();
    let entry = cache.get(&key)?;
    let ttl = listing_cache_ttl(&entry.listing.source);
    if entry.fetched_at.elapsed() < ttl {
        Some(entry.listing.clone())
    } else {
        None
    }
}

fn store_model_listing_cache(
    runner: &str,
    program: &Path,
    workspace_root: &Path,
    listing: ModelListing,
) {
    let key = model_listing_cache_key(runner, program, workspace_root);
    model_listing_cache().lock().unwrap().insert(
        key,
        CachedModelListing {
            fetched_at: Instant::now(),
            listing,
        },
    );
}

pub(crate) fn resolve_cursor_program_path() -> PathBuf {
    if let Some(bin) = std::env::var_os("DMUXAI_CURSOR_BIN") {
        PathBuf::from(bin)
    } else {
        PathBuf::from("cursor-agent")
    }
}

pub(crate) fn resolve_agy_program_path() -> PathBuf {
    crate::process::resolve_program("DMUXAI_AGY_BIN", "agy")
}

pub fn static_cursor_model_listing() -> ModelListing {
    ModelListing {
        source: "static".to_owned(),
        models: vec![
            ("composer-2.5".to_owned(), None),
            ("claude-sonnet-5-5-medium".to_owned(), None),
            ("claude-sonnet-5-5-high".to_owned(), None),
            ("claude-opus-5-5-high".to_owned(), None),
            ("grok-4.7-medium".to_owned(), None),
            ("grok-4.7-high".to_owned(), None),
            ("gpt-5.5-high".to_owned(), None),
        ],
        error: None,
        error_kind: None,
    }
}

pub fn static_agy_model_listing() -> ModelListing {
    let ids = [
        "gemini-4-neon-low",
        "gemini-4-neon-medium",
        "gemini-4-neon-high",
        "gemini-4-neon-xhigh",
        "gemini-4-carbon-low",
        "gemini-4-carbon-medium",
        "gemini-4-carbon-high",
        "gemini-4-argon-low",
        "gemini-4-argon-medium",
        "gemini-4-argon-high",
        "gemini-4-hydrogen-low",
        "gemini-4-hydrogen-medium",
        "gemini-4-hydrogen-high",
        "gemini-4-hydrogen-xhigh",
        "gemini-pro-orchestrator",
        "gemini-pro-orchestrator-neon",
        "gemini-pro-orchestrator-argon",
        "gemini-3.8-flash-low",
        "gemini-3.8-flash-medium",
        "gemini-3.8-flash-high",
        "claude-opus-5-5-low",
        "claude-opus-5-5-medium",
        "claude-opus-5-5-high",
        "claude-sonnet-5-5-low",
        "claude-sonnet-5-5-medium",
        "claude-sonnet-5-5-high",
        "gpt-oss-120b-medium",
    ];
    ModelListing {
        source: "static".to_owned(),
        models: ids.into_iter().map(|id| (id.to_owned(), None)).collect(),
        error: None,
        error_kind: None,
    }
}

async fn run_cursor_list_models(
    program: Option<&Path>,
    timeout: Duration,
    workspace_root: &Path,
) -> ModelListing {
    let program_path = program
        .map(Path::to_path_buf)
        .unwrap_or_else(resolve_cursor_program_path);
    let mut cmd = crate::process::headless_command(program_path);
    cmd.arg("--list-models");
    crate::process::apply_child_cwd_tokio(&mut cmd, workspace_root);
    cmd.kill_on_drop(true);
    cmd.stdin(std::process::Stdio::null());
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());

    match tokio::time::timeout(timeout, cmd.output()).await {
        Ok(Ok(output)) if output.status.success() => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let parsed = parse_cursor_list_models(&stdout);
            if parsed.is_empty() {
                static_cursor_model_listing()
            } else {
                ModelListing {
                    source: "command".to_owned(),
                    models: parsed,
                    error: None,
                    error_kind: None,
                }
            }
        }
        _ => static_cursor_model_listing(),
    }
}

async fn run_agy_list_models(
    program: Option<&Path>,
    timeout: Duration,
    workspace_root: &Path,
) -> ModelListing {
    let program_path = program
        .map(Path::to_path_buf)
        .unwrap_or_else(resolve_agy_program_path);
    let mut cmd = crate::process::headless_command(program_path);
    cmd.arg("models");
    crate::process::apply_child_cwd_tokio(&mut cmd, workspace_root);
    cmd.kill_on_drop(true);
    cmd.stdin(std::process::Stdio::null());
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());

    match tokio::time::timeout(timeout, cmd.output()).await {
        Ok(Ok(output)) if output.status.success() => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let parsed = parse_agy_models(&stdout);
            if parsed.is_empty() {
                static_agy_model_listing()
            } else {
                ModelListing {
                    source: "command".to_owned(),
                    models: parsed,
                    error: None,
                    error_kind: None,
                }
            }
        }
        _ => static_agy_model_listing(),
    }
}

/// Like [`collect_model_listing`] but with an explicit program path and timeout (tests).
pub async fn collect_model_listing_with(
    workspace_root: &Path,
    runner: &str,
    settings: &DmuxSettings,
    program: Option<&Path>,
    timeout: Duration,
) -> ModelListing {
    let runner = crate::runner_id::canonical_runner_id(runner);
    if runner == crate::runner_id::CURSOR_RUNNER_ID {
        let program_path = program
            .map(Path::to_path_buf)
            .unwrap_or_else(resolve_cursor_program_path);
        if let Some(cached) = get_cached_model_listing(
            crate::runner_id::CURSOR_RUNNER_ID,
            &program_path,
            workspace_root,
        ) {
            return cached;
        }
        let listing = run_cursor_list_models(program, timeout, workspace_root).await;
        store_model_listing_cache(
            crate::runner_id::CURSOR_RUNNER_ID,
            &program_path,
            workspace_root,
            listing.clone(),
        );
        listing
    } else if runner == "agy" {
        let program_path = program
            .map(Path::to_path_buf)
            .unwrap_or_else(resolve_agy_program_path);
        if let Some(cached) = get_cached_model_listing("agy", &program_path, workspace_root) {
            return cached;
        }
        let listing = run_agy_list_models(program, timeout, workspace_root).await;
        store_model_listing_cache("agy", &program_path, workspace_root, listing.clone());
        listing
    } else if runner == "codex" {
        ModelListing {
            source: "static".to_owned(),
            models: vec![("composer-2.5".to_owned(), None)],
            error: None,
            error_kind: None,
        }
    } else if let Some(spec) = settings
        .custom_agents
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(&runner))
    {
        if !spec.models_command.is_empty() {
            match crate::custom_agent::list_listed_model_ids(spec, workspace_root, Some(timeout))
                .await
            {
                Ok(ids) => ModelListing {
                    source: "command".to_owned(),
                    models: ids.into_iter().map(|id| (id, None)).collect(),
                    error: None,
                    error_kind: None,
                },
                Err(err) => {
                    let error_kind = if spec.builtin
                        && spec.name.eq_ignore_ascii_case("grok")
                        && err == crate::custom_agent::grok_login_message()
                    {
                        Some("auth".to_owned())
                    } else {
                        None
                    };
                    ModelListing {
                        source: "none".to_owned(),
                        models: vec![],
                        error: Some(err),
                        error_kind,
                    }
                }
            }
        } else if let Some(default_model) = &spec.default_model {
            ModelListing {
                source: "static".to_owned(),
                models: vec![(default_model.clone(), None)],
                error: None,
                error_kind: None,
            }
        } else {
            ModelListing {
                source: "none".to_owned(),
                models: vec![],
                error: None,
                error_kind: None,
            }
        }
    } else {
        ModelListing {
            source: "none".to_owned(),
            models: vec![],
            error: Some(format!("unknown runner: {runner}")),
            error_kind: None,
        }
    }
}

/// A listing result for one runner's models (FR-2832).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelListing {
    pub source: String,
    pub models: Vec<(String, Option<String>)>,
    pub error: Option<String>,
    pub error_kind: Option<String>,
}

/// Pure builder for `dmuxai models --json` (FR-2832).
pub fn models_json(settings: &DmuxSettings, entries: Vec<(String, ModelListing)>) -> Value {
    let runners: Vec<Value> = entries
        .into_iter()
        .map(|(runner_id, listing)| {
            let runner_id = crate::runner_id::canonical_runner_id(&runner_id);
            let allowed = runner_run_admitted(settings, &runner_id);
            let mut runner_obj = serde_json::Map::new();
            runner_obj.insert("id".to_owned(), json!(runner_id));
            runner_obj.insert("allowed".to_owned(), json!(allowed));
            runner_obj.insert("source".to_owned(), json!(listing.source));

            let custom_spec = settings
                .custom_agents
                .iter()
                .find(|s| s.name.eq_ignore_ascii_case(&runner_id));

            let models_arr: Vec<Value> = listing
                .models
                .iter()
                .map(|(id, label)| {
                    let model_allowed = if let Some(spec) = custom_spec {
                        let trimmed = id.trim();
                        !trimmed.is_empty()
                            && !trimmed.to_ascii_lowercase().contains("fast")
                            && crate::custom_agent::validate_custom_model(spec, id).is_ok()
                    } else {
                        crate::model_policy::validate_model_for_runner(&runner_id, id).is_ok()
                    };
                    let mut m = serde_json::Map::new();
                    m.insert("id".to_owned(), json!(id));
                    if let Some(lbl) = label {
                        m.insert("label".to_owned(), json!(lbl));
                    }
                    m.insert("allowed".to_owned(), json!(model_allowed));
                    Value::Object(m)
                })
                .collect();

            runner_obj.insert("models".to_owned(), Value::Array(models_arr));

            if let Some(err) = &listing.error {
                runner_obj.insert("error".to_owned(), json!(err));
            }
            if let Some(kind) = &listing.error_kind {
                runner_obj.insert("error_kind".to_owned(), json!(kind));
            }

            Value::Object(runner_obj)
        })
        .collect();

    json!({
        "ok": true,
        "runners": runners,
    })
}

/// Real model listing collection for a single runner.
pub async fn collect_model_listing(
    workspace_root: &Path,
    runner: &str,
    settings: &DmuxSettings,
) -> ModelListing {
    collect_model_listing_with(
        workspace_root,
        runner,
        settings,
        None,
        MODEL_LISTING_DEFAULT_TIMEOUT,
    )
    .await
}

/// Collects models for either all runners or a single target agent (FR-2832).
pub async fn collect_models_json(
    workspace_root: &Path,
    settings: &DmuxSettings,
    target_agent: Option<&str>,
) -> Result<Value, ApiError> {
    let known_runners = runner_ids(settings);
    if let Some(target) = target_agent {
        let target_canon = crate::runner_id::canonical_runner_id(target);
        let matching = known_runners
            .iter()
            .find(|(id, _)| crate::runner_id::canonical_runner_id(id) == target_canon);
        let Some((canonical_id, _)) = matching else {
            return Err(ApiError::new(
                exit::NOT_FOUND,
                crate::runner_id::format_unknown_agent_message(target),
            ));
        };
        let listing = collect_model_listing(workspace_root, canonical_id, settings).await;
        Ok(models_json(settings, vec![(canonical_id.clone(), listing)]))
    } else {
        let mut entries = Vec::new();
        for (id, _) in known_runners {
            let listing = collect_model_listing(workspace_root, &id, settings).await;
            entries.push((id, listing));
        }
        Ok(models_json(settings, entries))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static MODEL_LISTING_TEST_SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[test]
    fn parse_todo_status_accepts_known_values() {
        assert_eq!(parse_todo_status("Open").unwrap(), TodoStatus::Open);
        assert_eq!(parse_todo_status("done").unwrap(), TodoStatus::Done);
        assert_eq!(parse_todo_status("x").unwrap_err().code, exit::USAGE);
    }

    #[test]
    fn todo_add_rejects_blank_title_and_lists_by_status() {
        let dir = tempfile::tempdir().unwrap();
        let store = TodoStore::open(&dir.path().join("db.sqlite3")).unwrap();
        assert_eq!(todo_add(&store, "  ", "").unwrap_err().code, exit::USAGE);
        let todo = todo_add(&store, "write docs", "body").unwrap();
        assert_eq!(todo_list(&store, Some(TodoStatus::Open)).unwrap().len(), 1);
        assert!(
            todo_list(&store, Some(TodoStatus::Done))
                .unwrap()
                .is_empty()
        );
        assert_eq!(todo.title, "write docs");
    }

    #[test]
    fn status_json_maps_pending_and_stalled_to_running_preserving_start_time() {
        let dir = tempfile::tempdir().unwrap();
        let dmux_dir = dir.path().join(".dmuxai");
        std::fs::create_dir_all(&dmux_dir).unwrap();
        let events_file = dmux_dir.join("events.jsonl");

        let rec1 = crate::events::EventRecord {
            v: 1,
            seq: 1,
            ts: "2026-04-18T00:00:00Z".to_string(),
            ts_ms: 1000,
            workspace: dir.path().display().to_string(),
            kind: "agent".to_string(),
            task: None,
            todo: None,
            node: Some("A".to_string()),
            runner: Some("cursor".to_string()),
            model: None,
            from_state: Some("idle".to_string()),
            to_state: "started".to_string(),
            message: None,
            error_kind: None,
            run_id: None,
        };
        let rec2 = crate::events::EventRecord {
            v: 1,
            seq: 2,
            ts: "2026-04-18T00:00:05Z".to_string(),
            ts_ms: 6000,
            workspace: dir.path().display().to_string(),
            kind: "agent".to_string(),
            task: None,
            todo: None,
            node: None,
            runner: Some("cursor".to_string()),
            model: None,
            from_state: Some("running".to_string()),
            to_state: "pending".to_string(),
            message: None,
            error_kind: None,
            run_id: None,
        };
        let rec3 = crate::events::EventRecord {
            v: 1,
            seq: 3,
            ts: "2026-04-18T00:00:10Z".to_string(),
            ts_ms: 11000,
            workspace: dir.path().display().to_string(),
            kind: "agent".to_string(),
            task: None,
            todo: None,
            node: None,
            runner: Some("cursor".to_string()),
            model: None,
            from_state: Some("running".to_string()),
            to_state: "stalled".to_string(),
            message: None,
            error_kind: None,
            run_id: None,
        };

        let content = format!(
            "{}\n{}\n{}\n",
            serde_json::to_string(&rec1).unwrap(),
            serde_json::to_string(&rec2).unwrap(),
            serde_json::to_string(&rec3).unwrap(),
        );
        std::fs::write(&events_file, content).unwrap();

        let val = status_json(dir.path());
        let agents = val.get("agents").and_then(|a| a.as_array()).unwrap();
        let cursor = agents
            .iter()
            .find(|a| {
                a.get("id").and_then(|id| id.as_str()) == Some(crate::runner_id::CURSOR_RUNNER_ID)
            })
            .expect("cursor agent found");
        let run = cursor.get("run").expect("run object found");
        assert_eq!(run.get("state").and_then(|s| s.as_str()), Some("running"));
        assert_eq!(
            run.get("started_at_ms").and_then(|t| t.as_u64()),
            Some(1000)
        );
        assert_eq!(run.get("node").and_then(|n| n.as_str()), Some("A"));

        // The run completes, then a new run starts without a node: it must
        // not inherit node "A" from the previous run.
        let mut rec4 = rec3.clone();
        rec4.seq = 4;
        rec4.ts_ms = 12000;
        rec4.to_state = "completed".to_string();
        let mut rec5 = rec3.clone();
        rec5.seq = 5;
        rec5.ts_ms = 20000;
        rec5.from_state = Some("idle".to_string());
        rec5.to_state = "started".to_string();
        let cursor_run = |val: &Value| {
            val["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["id"] == crate::runner_id::CURSOR_RUNNER_ID)
                .map(|a| a["run"].clone())
                .unwrap()
        };
        let mut content = std::fs::read_to_string(&events_file).unwrap();
        content.push_str(&format!("{}\n", serde_json::to_string(&rec4).unwrap()));
        std::fs::write(&events_file, &content).unwrap();
        let done = cursor_run(&status_json(dir.path()));
        assert_eq!(done["state"], "done");
        assert_eq!(done["started_at_ms"].as_u64(), Some(1000));
        assert_eq!(done["ended_at_ms"].as_u64(), Some(12000));
        assert_eq!(done["duration_ms"].as_u64(), Some(11000));

        content.push_str(&format!("{}\n", serde_json::to_string(&rec5).unwrap()));
        std::fs::write(&events_file, content).unwrap();
        let val = status_json(dir.path());
        let run = val["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == crate::runner_id::CURSOR_RUNNER_ID)
            .map(|a| a["run"].clone())
            .unwrap();
        assert_eq!(run["state"], "running");
        assert_eq!(run["started_at_ms"].as_u64(), Some(20000));
        assert!(run.get("node").is_none(), "new run inherited node: {run}");
    }

    // TC-1776 / FR-1776: events.jsonl with started + activity -> running run has
    // last_output_at_ms equal to the activity ts.
    #[test]
    fn tc_1776_status_json_last_output_at() {
        let dir = tempfile::tempdir().unwrap();
        let dmux_dir = dir.path().join(".dmuxai");
        std::fs::create_dir_all(&dmux_dir).unwrap();
        let events_file = dmux_dir.join("events.jsonl");

        let rec_start = crate::events::EventRecord {
            v: 1,
            seq: 1,
            ts: "2026-10-24T00:00:00Z".to_string(),
            ts_ms: 1000,
            workspace: dir.path().display().to_string(),
            kind: "agent".to_string(),
            task: None,
            todo: None,
            node: None,
            runner: Some("cursor".to_string()),
            model: None,
            from_state: Some("idle".to_string()),
            to_state: "started".to_string(),
            message: None,
            error_kind: None,
            run_id: None,
        };
        let rec_act = crate::events::EventRecord {
            v: 1,
            seq: 2,
            ts: "2026-10-24T00:00:05Z".to_string(),
            ts_ms: 6000,
            workspace: dir.path().display().to_string(),
            kind: "activity".to_string(),
            task: None,
            todo: None,
            node: None,
            runner: Some("cursor".to_string()),
            model: None,
            from_state: None,
            to_state: "tool".to_string(),
            message: Some("running cargo test".to_string()),
            error_kind: None,
            run_id: None,
        };

        // When only started has arrived, last_output_at_ms equals started_at_ms
        std::fs::write(
            &events_file,
            format!("{}\n", serde_json::to_string(&rec_start).unwrap()),
        )
        .unwrap();
        let val1 = status_json(dir.path());
        let agents1 = val1["agents"].as_array().unwrap();
        let cursor1 = agents1
            .iter()
            .find(|a| a["id"] == crate::runner_id::CURSOR_RUNNER_ID)
            .expect("cursor agent found");
        let run1 = &cursor1["run"];
        assert_eq!(run1["state"], "running");
        assert_eq!(run1["started_at_ms"], 1000);
        assert_eq!(run1["last_output_at_ms"], 1000);

        // When activity arrives, last_output_at_ms updates to the activity timestamp
        let mut content = std::fs::read_to_string(&events_file).unwrap();
        content.push_str(&format!("{}\n", serde_json::to_string(&rec_act).unwrap()));
        std::fs::write(&events_file, &content).unwrap();

        let val2 = status_json(dir.path());
        let agents2 = val2["agents"].as_array().unwrap();
        let cursor2 = agents2
            .iter()
            .find(|a| a["id"] == crate::runner_id::CURSOR_RUNNER_ID)
            .expect("cursor agent found");
        let run2 = &cursor2["run"];
        assert_eq!(run2["state"], "running");
        assert_eq!(run2["started_at_ms"], 1000);
        assert_eq!(run2["last_output_at_ms"], 6000);
    }

    // TC-4651 / FR-4651: one conversation finishing does not mark the runner
    // done while another conversation of the same agent is still running.
    // Activity for the live conversation still moves last_output_at_ms.
    #[test]
    fn tc_4651_status_stays_running_until_every_conversation_finishes() {
        let dir = tempfile::tempdir().unwrap();
        let dmux_dir = dir.path().join(".dmuxai");
        std::fs::create_dir_all(&dmux_dir).unwrap();
        let events_file = dmux_dir.join("events.jsonl");
        let workspace = dir.path().display().to_string();

        let line = |seq: u64, task: &str, kind: &str, to_state: &str, ts_ms: u64| {
            let rec = crate::events::EventRecord {
                v: 1,
                seq,
                ts: "2026-12-09T00:00:00Z".to_string(),
                ts_ms,
                workspace: workspace.clone(),
                kind: kind.to_string(),
                task: Some(task.to_string()),
                todo: None,
                node: None,
                runner: Some("cursor".to_string()),
                model: None,
                from_state: None,
                to_state: to_state.to_string(),
                message: None,
                error_kind: None,
                run_id: None,
            };
            serde_json::to_string(&rec).unwrap()
        };
        let cursor_state = |path: &std::path::Path| {
            let val = status_json(path);
            val["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|agent| agent["id"] == crate::runner_id::CURSOR_RUNNER_ID)
                .unwrap()["run"]
                .clone()
        };

        let mut body = String::new();
        body.push_str(&line(1, "conv-a", "agent", "started", 1000));
        body.push('\n');
        body.push_str(&line(2, "conv-b", "agent", "started", 2000));
        body.push('\n');
        body.push_str(&line(3, "conv-a", "agent", "completed", 5000));
        body.push('\n');
        std::fs::write(&events_file, &body).unwrap();
        let mid = cursor_state(dir.path());
        assert_eq!(mid["state"], "running", "B is still running: {mid}");
        assert_eq!(mid["started_at_ms"], 2000);

        body.push_str(&line(4, "conv-b", "activity", "tool", 6000));
        body.push('\n');
        std::fs::write(&events_file, &body).unwrap();
        let after_activity = cursor_state(dir.path());
        assert_eq!(after_activity["state"], "running");
        assert_eq!(after_activity["last_output_at_ms"], 6000);

        body.push_str(&line(5, "conv-b", "agent", "completed", 8000));
        body.push('\n');
        std::fs::write(&events_file, &body).unwrap();
        let done = cursor_state(dir.path());
        assert_eq!(done["state"], "done", "both conversations finished: {done}");
        assert_eq!(done["ended_at_ms"], 8000);
        assert_eq!(done["started_at_ms"], 2000);
        assert_eq!(done["duration_ms"], 6000);
    }

    // TC-4653 / FR-4653: no-id non-terminals drop out once an id-bearing entry
    // exists. An id-bearing non-terminal stays running across a long gap, and
    // a last `stalled` event stays running. A terminal event ends only itself.
    #[test]
    fn tc_4653_status_keeps_id_bearing_turns_and_drops_noid_ghosts() {
        let dir = tempfile::tempdir().unwrap();
        let dmux_dir = dir.path().join(".dmuxai");
        std::fs::create_dir_all(&dmux_dir).unwrap();
        let events_file = dmux_dir.join("events.jsonl");
        let workspace = dir.path().display().to_string();

        let line = |seq: u64, task: Option<&str>, kind: &str, to_state: &str, ts_ms: u64| {
            let rec = crate::events::EventRecord {
                v: 1,
                seq,
                ts: "2026-12-09T00:00:00Z".to_string(),
                ts_ms,
                workspace: workspace.clone(),
                kind: kind.to_string(),
                task: task.map(str::to_string),
                todo: None,
                node: None,
                runner: Some("cursor".to_string()),
                model: None,
                from_state: None,
                to_state: to_state.to_string(),
                message: None,
                error_kind: None,
                run_id: None,
            };
            serde_json::to_string(&rec).unwrap()
        };
        let cursor_state = |body: &str| {
            std::fs::write(&events_file, body).unwrap();
            let val = status_json(dir.path());
            val["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|agent| agent["id"] == crate::runner_id::CURSOR_RUNNER_ID)
                .unwrap()["run"]
                .clone()
        };

        let legacy = format!(
            "{}\n{}\n",
            line(1, None, "agent", "started", 1_000),
            line(2, Some("conv-b"), "agent", "completed", 2_000),
        );
        let legacy_run = cursor_state(&legacy);
        assert_ne!(
            legacy_run["state"], "running",
            "no-id start must not outlive an id-bearing completed: {legacy_run}"
        );
        assert_eq!(legacy_run["state"], "done");

        let quiet = format!(
            "{}\n{}\n",
            line(1, Some("conv-a"), "agent", "started", 1_000),
            line(2, Some("conv-b"), "agent", "completed", 1_000 + 700_000),
        );
        let quiet_run = cursor_state(&quiet);
        assert_eq!(
            quiet_run["state"], "running",
            "a turn that only started stays running across a 700s gap: {quiet_run}"
        );

        let gap_ms = 700_000;
        let concurrent = format!(
            "{}\n{}\n{}\n",
            line(1, Some("conv-a"), "agent", "started", 1_000),
            line(2, Some("conv-b"), "agent", "completed", 1_000 + gap_ms),
            line(
                3,
                Some("conv-a"),
                "activity",
                "tool",
                1_000 + gap_ms + 1_000
            ),
        );
        let concurrent_run = cursor_state(&concurrent);
        assert_eq!(
            concurrent_run["state"], "running",
            "a live conversation stays running across a long gap: {concurrent_run}"
        );
        assert_eq!(concurrent_run["last_output_at_ms"], 1_000 + gap_ms + 1_000);

        let stalled = format!(
            "{}\n{}\n{}\n",
            line(1, Some("conv-a"), "agent", "started", 1_000),
            line(2, Some("conv-a"), "agent", "stalled", 2_000),
            line(3, Some("conv-b"), "agent", "completed", 1_000 + gap_ms),
        );
        let stalled_run = cursor_state(&stalled);
        assert_eq!(
            stalled_run["state"], "running",
            "stalled is still a live turn: {stalled_run}"
        );

        let ended = format!(
            "{}\n{}\n",
            line(1, Some("conv-a"), "agent", "started", 1_000),
            line(2, Some("conv-a"), "agent", "cancelled", 2_000),
        );
        let ended_run = cursor_state(&ended);
        assert_ne!(ended_run["state"], "running", "{ended_run}");
        assert_eq!(ended_run["state"], "cancelled");
    }

    // TC-2839 / FR-2838: status allowed matches headless run admission, graph_allowed reflects graph policy
    #[test]
    fn tc_2839_status_allowed_matches_headless_run() {
        let mut settings = DmuxSettings::default();
        settings
            .custom_agents
            .push(crate::custom_agent::grok_preset("grok"));
        settings
            .custom_agents
            .push(crate::custom_agent::opencode_preset("opencode"));

        // 1. Unset allowed_runners: allowed = true for all, graph_allowed = false for builtin presets
        assert_eq!(settings.graph_allowed_runners, None);
        for runner in ["cursor", "agy", "codex", "grok", "opencode"] {
            assert!(
                runner_run_admitted(&settings, runner),
                "{runner} should be admitted when allowed_runners is unset"
            );
        }
        assert!(!settings.graph_runner_allowed("grok"));
        assert!(!settings.graph_runner_allowed("opencode"));
        assert!(settings.graph_runner_allowed("cursor"));
        assert!(settings.graph_runner_allowed("agy"));

        // 2. Set allowed_runners: both equal list membership
        settings.graph_allowed_runners = Some(vec!["grok".to_string(), "cursor".to_string()]);
        assert!(runner_run_admitted(&settings, "grok"));
        assert!(runner_run_admitted(&settings, "cursor"));
        assert!(!runner_run_admitted(&settings, "agy"));
        assert!(!runner_run_admitted(&settings, "opencode"));

        assert!(settings.graph_runner_allowed("grok"));
        assert!(settings.graph_runner_allowed("cursor"));
        assert!(!settings.graph_runner_allowed("agy"));
        assert!(!settings.graph_runner_allowed("opencode"));

        // Case insensitivity
        assert!(runner_run_admitted(&settings, "GROK"));
        assert!(runner_run_admitted(&settings, "CURSOR"));

        // 3. Empty allowed_runners: all false
        settings.graph_allowed_runners = Some(vec![]);
        for runner in ["cursor", "agy", "codex", "grok", "opencode"] {
            assert!(
                !runner_run_admitted(&settings, runner),
                "{runner} should be rejected when allowed_runners is empty"
            );
            assert!(
                !settings.graph_runner_allowed(runner),
                "{runner} should be graph-rejected when allowed_runners is empty"
            );
        }

        // 4. status_json on temp workspace with no config, set config, and empty config
        let _guard = crate::state_path::test_env_lock();
        let isolated_xdg = tempfile::tempdir().unwrap();
        let prev_xdg = std::env::var_os("XDG_CONFIG_HOME");
        let prev_config = std::env::var_os("DMUXAI_CONFIG");
        // SAFETY: test_env_lock() serializes env mutation across tests.
        unsafe {
            std::env::set_var("XDG_CONFIG_HOME", isolated_xdg.path());
            std::env::remove_var("DMUXAI_CONFIG");
        }
        let dir_none = tempfile::tempdir().unwrap();
        let val_none = status_json(dir_none.path());
        let agents_none = val_none["agents"].as_array().expect("agents array");
        for a in agents_none {
            assert_eq!(
                a["allowed"], true,
                "all runners allowed with no config: {a}"
            );
        }
        let cursor_none = agents_none
            .iter()
            .find(|a| a["id"] == crate::runner_id::CURSOR_RUNNER_ID)
            .unwrap();
        assert_eq!(cursor_none["allowed"], true);
        assert_eq!(cursor_none["graph_allowed"], true);
        let agy_none = agents_none.iter().find(|a| a["id"] == "agy").unwrap();
        assert_eq!(agy_none["allowed"], true);
        assert_eq!(agy_none["graph_allowed"], true);

        let dir_set = tempfile::tempdir().unwrap();
        std::fs::write(
            dir_set.path().join("dmuxai.toml"),
            "[graph]\nallowed_runners = [\"agy\"]\n",
        )
        .unwrap();
        let val_set = status_json(dir_set.path());
        let agents_set = val_set["agents"].as_array().expect("agents array");
        let cursor_set = agents_set
            .iter()
            .find(|a| a["id"] == crate::runner_id::CURSOR_RUNNER_ID)
            .unwrap();
        assert_eq!(cursor_set["allowed"], false);
        assert_eq!(cursor_set["graph_allowed"], false);
        let agy_set = agents_set.iter().find(|a| a["id"] == "agy").unwrap();
        assert_eq!(agy_set["allowed"], true);
        assert_eq!(agy_set["graph_allowed"], true);

        let dir_empty = tempfile::tempdir().unwrap();
        std::fs::write(
            dir_empty.path().join("dmuxai.toml"),
            "[graph]\nallowed_runners = []\n",
        )
        .unwrap();
        let val_empty = status_json(dir_empty.path());
        let agents_empty = val_empty["agents"].as_array().expect("agents array");
        for a in agents_empty {
            assert_eq!(a["allowed"], false);
            assert_eq!(a["graph_allowed"], false);
        }
        let cursor_empty = agents_empty
            .iter()
            .find(|a| a["id"] == crate::runner_id::CURSOR_RUNNER_ID)
            .unwrap();
        assert_eq!(cursor_empty["allowed"], false);
        assert_eq!(cursor_empty["graph_allowed"], false);
        let agy_empty = agents_empty.iter().find(|a| a["id"] == "agy").unwrap();
        assert_eq!(agy_empty["allowed"], false);
        assert_eq!(agy_empty["graph_allowed"], false);
        if let Some(path) = prev_config {
            // SAFETY: test_env_lock() serializes env mutation across tests.
            unsafe {
                std::env::set_var("DMUXAI_CONFIG", path);
            }
        } else {
            unsafe {
                std::env::remove_var("DMUXAI_CONFIG");
            }
        }
        if let Some(path) = prev_xdg {
            unsafe {
                std::env::set_var("XDG_CONFIG_HOME", path);
            }
        } else {
            unsafe {
                std::env::remove_var("XDG_CONFIG_HOME");
            }
        }
    }

    // TC-2831 / FR-2831: runners_json fields and admission with unset/set allowed_runners
    #[test]
    fn tc_2831_runners_json_fields_and_admission() {
        let mut settings = DmuxSettings::default();
        let custom = crate::custom_agent::CustomAgentSpec {
            name: "my-custom".to_owned(),
            label: Some("My Custom".to_owned()),
            command: vec!["echo".to_owned()],
            builtin: false,
            allowed_models: Some("^custom-.*$".to_owned()),
            ..Default::default()
        };
        settings.custom_agents.push(custom);
        settings
            .custom_agents
            .push(crate::custom_agent::grok_preset("grok"));

        // 1. Unset allowed_runners
        assert_eq!(settings.graph_allowed_runners, None);
        let val = runners_json(&settings);
        assert_eq!(val["ok"], true);
        let runners = val["runners"].as_array().expect("runners array");
        assert_eq!(runners.len(), 5);

        let find = |name: &str| runners.iter().find(|r| r["id"] == name).unwrap();

        let cursor = find(crate::runner_id::CURSOR_RUNNER_ID);
        assert_eq!(cursor["label"], "Cursor");
        assert_eq!(cursor["kind"], "builtin");
        assert_eq!(cursor["allowed"], true);
        assert_eq!(cursor["graph_allowed"], true);
        assert_eq!(cursor["default_model"], "composer-2.5");
        assert_eq!(
            cursor["model_policy"],
            "any model reported by cursor-agent (default composer-2.5); fast blocked unless [models] allow_fast"
        );

        let agy = find("agy");
        assert_eq!(agy["label"], "AGY");
        assert_eq!(agy["kind"], "builtin");
        assert_eq!(agy["allowed"], true);
        assert_eq!(agy["graph_allowed"], true);
        assert_eq!(agy["default_model"], Value::Null);
        assert_eq!(
            agy["model_policy"],
            "any model reported by agy; fast blocked unless [models] allow_fast"
        );

        let codex = find("codex");
        assert_eq!(codex["label"], "Codex");
        assert_eq!(codex["kind"], "builtin");
        assert_eq!(codex["allowed"], true);
        assert_eq!(codex["graph_allowed"], true);
        assert_eq!(codex["default_model"], Value::Null);
        assert_eq!(codex["model_policy"], "composer-2.5 only");

        let grok = find("grok");
        assert_eq!(grok["label"], "grok");
        assert_eq!(grok["kind"], "preset");
        assert_eq!(grok["allowed"], true);
        assert_eq!(grok["graph_allowed"], false);
        assert_eq!(grok["model_policy"], "grok-* without fast");

        let my_custom = find("my-custom");
        assert_eq!(my_custom["label"], "My Custom");
        assert_eq!(my_custom["kind"], "custom");
        assert_eq!(my_custom["allowed"], true);
        assert_eq!(my_custom["graph_allowed"], true);
        assert_eq!(my_custom["model_policy"], "allowed_models = ^custom-.*$");

        // 2. Set allowed_runners
        settings.graph_allowed_runners = Some(vec!["grok".to_owned(), "cursor".to_owned()]);
        let val2 = runners_json(&settings);
        let runners2 = val2["runners"].as_array().expect("runners array");
        let find2 = |name: &str| runners2.iter().find(|r| r["id"] == name).unwrap();
        assert_eq!(find2(crate::runner_id::CURSOR_RUNNER_ID)["allowed"], true);
        assert_eq!(
            find2(crate::runner_id::CURSOR_RUNNER_ID)["graph_allowed"],
            true
        );
        assert_eq!(find2("agy")["allowed"], false);
        assert_eq!(find2("agy")["graph_allowed"], false);
        assert_eq!(find2("grok")["allowed"], true);
        assert_eq!(find2("grok")["graph_allowed"], true);
        assert_eq!(find2("my-custom")["allowed"], false);
        assert_eq!(find2("my-custom")["graph_allowed"], false);
    }

    // TC-2833 / FR-2832: models_json policy and errors
    #[test]
    fn tc_2833_models_json_policy_and_errors() {
        let settings = DmuxSettings::default();
        let entries = vec![
            (
                "agy".to_owned(),
                ModelListing {
                    source: "command".to_owned(),
                    models: vec![
                        (
                            "gemini-4-hydrogen-high".to_owned(),
                            Some("Gemini 4 Hydrogen (High)".to_owned()),
                        ),
                        (
                            "claude-sonnet-5-5-high".to_owned(),
                            Some("Claude Sonnet 5.5 (High)".to_owned()),
                        ),
                    ],
                    error: None,
                    error_kind: None,
                },
            ),
            (
                "cursor".to_owned(),
                ModelListing {
                    source: "none".to_owned(),
                    models: vec![],
                    error: Some("command timed out".to_owned()),
                    error_kind: None,
                },
            ),
            (
                "grok".to_owned(),
                ModelListing {
                    source: "none".to_owned(),
                    models: vec![],
                    error: Some(crate::custom_agent::grok_login_message()),
                    error_kind: Some("auth".to_owned()),
                },
            ),
        ];

        let val = models_json(&settings, entries);
        assert_eq!(val["ok"], true);
        let runners = val["runners"].as_array().expect("runners array");
        assert_eq!(runners.len(), 3);

        // agy
        let agy = &runners[0];
        assert_eq!(agy["id"], "agy");
        assert_eq!(agy["allowed"], true);
        assert_eq!(agy["source"], "command");
        assert!(agy.get("error").is_none());
        assert!(agy.get("error_kind").is_none());
        let agy_models = agy["models"].as_array().expect("models array");
        assert_eq!(agy_models.len(), 2);
        assert_eq!(agy_models[0]["id"], "gemini-4-hydrogen-high");
        assert_eq!(agy_models[0]["label"], "Gemini 4 Hydrogen (High)");
        assert_eq!(agy_models[0]["allowed"], true);
        assert_eq!(agy_models[1]["id"], "claude-sonnet-5-5-high");
        assert_eq!(agy_models[1]["label"], "Claude Sonnet 5.5 (High)");
        assert_eq!(agy_models[1]["allowed"], true);

        // cursor (failed listing)
        let cursor = &runners[1];
        assert_eq!(cursor["id"], crate::runner_id::CURSOR_RUNNER_ID);
        assert_eq!(cursor["source"], "none");
        assert_eq!(cursor["error"], "command timed out");
        assert!(cursor.get("error_kind").is_none());
        assert_eq!(cursor["models"].as_array().unwrap().len(), 0);

        // grok (unauthenticated)
        let grok = &runners[2];
        assert_eq!(grok["id"], "grok");
        assert_eq!(grok["source"], "none");
        assert_eq!(grok["error"], crate::custom_agent::grok_login_message());
        assert_eq!(grok["error_kind"], "auth");
        assert_eq!(grok["models"].as_array().unwrap().len(), 0);
    }

    // TC-2833 / FR-2832: custom agent allowed_models regex and global empty/fast checks
    #[test]
    fn tc_2833_models_json_custom_allowed_models() {
        let mut settings = DmuxSettings::default();
        let spec: CustomAgentSpec = toml::from_str(
            "name = \"mycustom\"\ncommand = [\"echo\"]\nallowed_models = \"^x/.*$\"",
        )
        .unwrap();
        let unrestricted: CustomAgentSpec =
            toml::from_str("name = \"open\"\ncommand = [\"echo\"]").unwrap();
        settings.custom_agents.push(spec);
        settings.custom_agents.push(unrestricted);

        let entries = vec![
            (
                "mycustom".to_owned(),
                ModelListing {
                    source: "command".to_owned(),
                    models: vec![
                        ("x/a".to_owned(), None),
                        ("x/a-fast".to_owned(), None),
                        ("y/b".to_owned(), None),
                    ],
                    error: None,
                    error_kind: None,
                },
            ),
            (
                "open".to_owned(),
                ModelListing {
                    source: "command".to_owned(),
                    models: vec![
                        ("foo".to_owned(), None),
                        ("foo-fast".to_owned(), None),
                        ("".to_owned(), None),
                    ],
                    error: None,
                    error_kind: None,
                },
            ),
        ];

        let val = models_json(&settings, entries);
        assert_eq!(val["ok"], true);
        let runners = val["runners"].as_array().expect("runners array");
        assert_eq!(runners.len(), 2);

        let models = runners[0]["models"].as_array().expect("models array");
        assert_eq!(models.len(), 3);
        assert_eq!(models[0]["id"], "x/a");
        assert_eq!(models[0]["allowed"], true);
        assert_eq!(models[1]["id"], "x/a-fast");
        assert_eq!(models[1]["allowed"], false);
        assert_eq!(models[2]["id"], "y/b");
        assert_eq!(models[2]["allowed"], false);

        let open_models = runners[1]["models"].as_array().expect("open models array");
        assert_eq!(open_models.len(), 3);
        assert_eq!(open_models[0]["id"], "foo");
        assert_eq!(open_models[0]["allowed"], true);
        assert_eq!(open_models[1]["id"], "foo-fast");
        assert_eq!(open_models[1]["allowed"], false);
        assert_eq!(open_models[2]["id"], "");
        assert_eq!(open_models[2]["allowed"], false);
    }

    // TC-2833 / FR-2832: models listing applies models_filter and keeps policy-disallowed ids
    #[cfg(unix)]
    #[tokio::test]
    async fn tc_2833_models_listing_keeps_disallowed_ids() {
        let _guard = MODEL_LISTING_TEST_SERIAL.lock().await;
        clear_model_listing_cache();
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("list-models.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\nprintf 'opencode/a-free\\nopencode/b-paid\\nother/c-free\\nopencode/d-fast-free\\n'\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut settings = DmuxSettings::default();
        let spec = CustomAgentSpec {
            name: "my-preset".to_owned(),
            command: vec!["echo".to_owned()],
            models_command: vec!["sh".to_owned(), script.display().to_string()],
            models_filter: Some("-free$".to_owned()),
            allowed_models: Some("^opencode/.*-free$".to_owned()),
            builtin: true,
            ..Default::default()
        };
        settings.custom_agents.push(spec.clone());

        let listing = collect_model_listing(dir.path(), &spec.name, &settings).await;
        assert_eq!(listing.source, "command");
        assert_eq!(listing.error, None);
        assert_eq!(
            listing.models,
            vec![
                ("opencode/a-free".to_owned(), None),
                ("other/c-free".to_owned(), None),
                ("opencode/d-fast-free".to_owned(), None),
            ]
        );

        let val = models_json(&settings, vec![(spec.name.clone(), listing)]);
        let models = val["runners"][0]["models"].as_array().unwrap();
        assert_eq!(models.len(), 3);
        assert_eq!(models[0]["id"], "opencode/a-free");
        assert_eq!(models[0]["allowed"], true);
        assert_eq!(models[1]["id"], "other/c-free");
        assert_eq!(models[1]["allowed"], false);
        assert_eq!(models[2]["id"], "opencode/d-fast-free");
        assert_eq!(models[2]["allowed"], false);
    }

    // TC-2834 / FR-2833: parse agy models output drops banner, keeps labels and order
    #[test]
    fn tc_2834_parse_agy_models_output() {
        let fixture = "Fetching available models...\nauto\tAuto\ngemini-4-argon-medium\tGemini 4 Argon (Medium)\ngemini-4-hydrogen-high\tGemini 4 Hydrogen (High)\ngemini-4-hydrogen-xhigh\tGemini 4 Hydrogen (XHigh)\ngemini-3.8-flash-high\tGemini 3.8 Flash (High)\nclaude-sonnet-5-5-high\tClaude Sonnet 5.5 (High)\n";
        let parsed = parse_agy_models(fixture);
        assert_eq!(
            parsed,
            vec![
                ("auto".to_owned(), Some("Auto".to_owned())),
                (
                    "gemini-4-argon-medium".to_owned(),
                    Some("Gemini 4 Argon (Medium)".to_owned())
                ),
                (
                    "gemini-4-hydrogen-high".to_owned(),
                    Some("Gemini 4 Hydrogen (High)".to_owned())
                ),
                (
                    "gemini-4-hydrogen-xhigh".to_owned(),
                    Some("Gemini 4 Hydrogen (XHigh)".to_owned())
                ),
                (
                    "gemini-3.8-flash-high".to_owned(),
                    Some("Gemini 3.8 Flash (High)".to_owned())
                ),
                (
                    "claude-sonnet-5-5-high".to_owned(),
                    Some("Claude Sonnet 5.5 (High)".to_owned())
                ),
            ]
        );
    }

    // TC-2958 / FR-2958
    #[test]
    fn tc_2958_status_reports_one_dashboard_schema_from_workspace_or_user_file() {
        let _guard = crate::state_path::test_env_lock();
        let workspace = tempfile::tempdir().unwrap();
        let d = crate::web::discovery::Discovery {
            base_url: "http://127.0.0.1:7420".to_owned(),
            port: 7420,
            pid: std::process::id(),
            token_required: false,
            token_required_explicit: false,
            token: None,
        };
        crate::web::discovery::write_discovery(workspace.path(), &d).unwrap();
        let val = status_json(workspace.path());
        let dash = val.get("dashboard").and_then(|v| v.as_object()).unwrap();
        assert_eq!(
            dash.get("source").and_then(|s| s.as_str()),
            Some("workspace")
        );
        assert_eq!(
            dash.get("token_required").and_then(|t| t.as_bool()),
            Some(false)
        );
        assert!(
            !dash
                .get("url")
                .and_then(|u| u.as_str())
                .unwrap_or("")
                .contains("token=")
        );

        let state_dir = tempfile::tempdir().unwrap();
        let prev = std::env::var_os("DMUXAI_STATE_DIR");
        unsafe { std::env::set_var("DMUXAI_STATE_DIR", state_dir.path()) };
        let token = "a".repeat(64);
        let user = crate::web::discovery::UserDiscovery {
            base_url: "http://127.0.0.1:7420".to_owned(),
            windows_url: None,
            port: 7420,
            pid: std::process::id(),
            uid: crate::web::access::effective_server_uid(),
            mode: "web".to_owned(),
            token_required: true,
            token: Some(token),
            workspaces: vec![],
            started_at_ms: 1,
        };
        crate::web::discovery::write_user_discovery(&user).unwrap();
        let fallback_ws = tempfile::tempdir().unwrap();
        let val = status_json(fallback_ws.path());
        let dash = val.get("dashboard").and_then(|v| v.as_object()).unwrap();
        assert_eq!(dash.get("source").and_then(|s| s.as_str()), Some("user"));
        assert_eq!(
            dash.get("token_required").and_then(|t| t.as_bool()),
            Some(true)
        );
        let url = dash.get("url").and_then(|u| u.as_str()).unwrap_or("");
        assert!(!url.contains("token="));
        assert!(dash.get("token_file").is_some());

        match prev {
            Some(v) => unsafe { std::env::set_var("DMUXAI_STATE_DIR", v) },
            None => unsafe { std::env::remove_var("DMUXAI_STATE_DIR") },
        }
    }
    // TC-3002 / FR-3006: static fallback ids pass policy
    #[test]
    fn tc_3002_static_fallback_ids_pass_policy() {
        use crate::model_policy::validate_model_for_runner_with;

        let cursor = static_cursor_model_listing();
        let agy = static_agy_model_listing();
        for (runner, listing) in [("cursor", &cursor), ("agy", &agy)] {
            for (id, _) in &listing.models {
                assert!(
                    !id.to_ascii_lowercase().contains("fast"),
                    "{runner} fallback {id} contains fast"
                );
                validate_model_for_runner_with(runner, id, false)
                    .unwrap_or_else(|e| panic!("{runner} fallback {id}: {e}"));
            }
        }
        let cursor_ids: Vec<_> = cursor.models.iter().map(|(id, _)| id.as_str()).collect();
        assert!(cursor_ids.contains(&"composer-2.5"));
        assert!(cursor_ids.contains(&"claude-sonnet-5-5-high"));
        assert!(cursor_ids.contains(&"grok-4.7-high"));
    }

    // TC-3012 / FR-3010: runners_json model_policy text
    #[test]
    fn tc_3012_status_model_policy_text() {
        let settings = DmuxSettings::default();
        let val = runners_json(&settings);
        let runners = val["runners"].as_array().unwrap();
        let cursor = runners
            .iter()
            .find(|r| r["id"] == crate::runner_id::CURSOR_RUNNER_ID)
            .unwrap();
        assert_eq!(
            cursor["model_policy"],
            "any model reported by cursor-agent (default composer-2.5); fast blocked unless [models] allow_fast"
        );
        let agy = runners.iter().find(|r| r["id"] == "agy").unwrap();
        assert_eq!(
            agy["model_policy"],
            "any model reported by agy; fast blocked unless [models] allow_fast"
        );
        let codex = runners.iter().find(|r| r["id"] == "codex").unwrap();
        assert_eq!(codex["model_policy"], "composer-2.5 only");
    }

    #[cfg(unix)]
    fn write_executable(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    // TC-3003 / FR-3004
    #[cfg(unix)]
    #[tokio::test]
    async fn tc_3003_cursor_listing_uses_cli_and_marks_fast_disallowed() {
        let _guard = MODEL_LISTING_TEST_SERIAL.lock().await;
        clear_model_listing_cache();
        let dir = tempfile::tempdir().unwrap();
        let script = write_executable(
            dir.path(),
            "cursor-agent-fake",
            "#!/bin/sh\n\
             printf 'Available models\\n'\n\
             printf 'auto - Auto (default)\\n'\n\
             printf 'claude-sonnet-5-5-high - Claude Sonnet 5.5 High\\n'\n\
             printf 'grok-4.7-high - Grok 4.7 High\\n'\n\
             printf 'composer-2.5-fast - Composer 2.5 Fast\\n'\n\
             printf 'Tip: pick a model\\n'\n",
        );
        let settings = DmuxSettings::default();
        let listing = collect_model_listing_with(
            dir.path(),
            "cursor",
            &settings,
            Some(&script),
            Duration::from_millis(300),
        )
        .await;
        assert_eq!(listing.source, "command");
        assert_eq!(listing.error, None);
        let ids: Vec<_> = listing.models.iter().map(|(id, _)| id.as_str()).collect();
        assert!(ids.contains(&"claude-sonnet-5-5-high"));
        assert!(ids.contains(&"grok-4.7-high"));
        assert!(ids.contains(&"composer-2.5-fast"));
        let auto = listing.models.iter().find(|(id, _)| id == "auto").unwrap();
        assert_eq!(auto.1.as_deref(), Some("Auto"));

        let json = models_json(&settings, vec![("cursor".to_owned(), listing)]);
        let models = json["runners"][0]["models"].as_array().unwrap();
        let fast = models
            .iter()
            .find(|m| m["id"] == "composer-2.5-fast")
            .unwrap();
        assert_eq!(fast["allowed"], false);
    }

    // TC-3004 / FR-3004, FR-3005
    #[cfg(unix)]
    #[tokio::test]
    async fn tc_3004_listing_falls_back_to_static() {
        let _guard = MODEL_LISTING_TEST_SERIAL.lock().await;
        clear_model_listing_cache();
        let dir = tempfile::tempdir().unwrap();
        let settings = DmuxSettings::default();
        let timeout = Duration::from_millis(300);

        let fail = write_executable(dir.path(), "fail", "#!/bin/sh\nexit 1\n");
        let hang = write_executable(dir.path(), "hang", "#!/bin/sh\nsleep 30\n");
        let empty = write_executable(dir.path(), "empty", "#!/bin/sh\n");

        for runner in ["cursor", "agy"] {
            let listing =
                collect_model_listing_with(dir.path(), runner, &settings, Some(&fail), timeout)
                    .await;
            assert_eq!(listing.source, "static");
            assert!(listing.error.is_none());
            assert!(!listing.models.is_empty());
        }

        clear_model_listing_cache();
        for runner in ["cursor", "agy"] {
            let listing =
                collect_model_listing_with(dir.path(), runner, &settings, Some(&hang), timeout)
                    .await;
            assert_eq!(listing.source, "static");
            assert!(listing.error.is_none());
        }

        clear_model_listing_cache();
        for runner in ["cursor", "agy"] {
            let listing =
                collect_model_listing_with(dir.path(), runner, &settings, Some(&empty), timeout)
                    .await;
            assert_eq!(listing.source, "static");
            assert!(listing.error.is_none());
        }
    }

    // TC-3005 / FR-3007, NFR-3000
    #[cfg(unix)]
    #[tokio::test]
    async fn tc_3005_listing_is_cached() {
        let _guard = MODEL_LISTING_TEST_SERIAL.lock().await;
        clear_model_listing_cache();
        let dir = tempfile::tempdir().unwrap();
        let counter = dir.path().join("spawn.count");
        std::fs::write(&counter, "0").unwrap();
        let script = write_executable(
            dir.path(),
            "cursor-count",
            &format!(
                "#!/bin/sh\n\
                 count=$(cat '{}' 2>/dev/null || echo 0)\n\
                 echo $((count + 1)) > '{}'\n\
                 printf 'claude-sonnet-5-5-high - Sonnet\\n'\n",
                counter.display(),
                counter.display()
            ),
        );
        let settings = DmuxSettings::default();
        let timeout = Duration::from_millis(300);

        let listing1 =
            collect_model_listing_with(dir.path(), "cursor", &settings, Some(&script), timeout)
                .await;
        let listing2 =
            collect_model_listing_with(dir.path(), "cursor", &settings, Some(&script), timeout)
                .await;
        assert_eq!(listing1.source, "command");
        assert_eq!(listing2.source, "command");
        assert_eq!(
            std::fs::read_to_string(&counter).unwrap().trim(),
            "1",
            "expected one spawn for two cached command calls"
        );

        clear_model_listing_cache();
        let _ = collect_model_listing_with(dir.path(), "cursor", &settings, Some(&script), timeout)
            .await;
        assert_eq!(
            std::fs::read_to_string(&counter).unwrap().trim(),
            "2",
            "expected another spawn after cache clear"
        );

        clear_model_listing_cache();
        std::fs::write(&counter, "0").unwrap();
        let static_script = write_executable(
            dir.path(),
            "static-fail",
            &format!(
                "#!/bin/sh\n\
                 count=$(cat '{}' 2>/dev/null || echo 0)\n\
                 echo $((count + 1)) > '{}'\n\
                 exit 1\n",
                counter.display(),
                counter.display()
            ),
        );
        let _ = collect_model_listing_with(
            dir.path(),
            "cursor",
            &settings,
            Some(&static_script),
            timeout,
        )
        .await;
        assert_eq!(std::fs::read_to_string(&counter).unwrap().trim(), "1");
        let _ = collect_model_listing_with(
            dir.path(),
            "cursor",
            &settings,
            Some(&static_script),
            timeout,
        )
        .await;
        assert_eq!(
            std::fs::read_to_string(&counter).unwrap().trim(),
            "1",
            "static listing should be cached within TTL"
        );
        std::thread::sleep(Duration::from_secs(6));
        let _ = collect_model_listing_with(
            dir.path(),
            "cursor",
            &settings,
            Some(&static_script),
            timeout,
        )
        .await;
        assert_eq!(
            std::fs::read_to_string(&counter).unwrap().trim(),
            "2",
            "static cache should expire after 5s"
        );
    }

    // TC-3006 / FR-3005
    #[cfg(unix)]
    #[tokio::test]
    async fn tc_3006_agy_listing_is_unfiltered() {
        let _guard = MODEL_LISTING_TEST_SERIAL.lock().await;
        clear_model_listing_cache();
        let dir = tempfile::tempdir().unwrap();
        let script = write_executable(
            dir.path(),
            "agy-fake",
            "#!/bin/sh\n\
             printf 'Fetching available models...\\n'\n\
             printf 'gemini-4-carbon-high\\tGemini 4 Carbon (High)\\n'\n\
             printf 'gemini-4-neon-xhigh\\tNeon XHigh\\n'\n\
             printf 'claude-sonnet-5-5-high\\tClaude Sonnet\\n'\n\
             printf 'gemini-pro-orchestrator\\tOrchestrator\\n'\n",
        );
        let settings = DmuxSettings::default();
        let listing = collect_model_listing_with(
            dir.path(),
            "agy",
            &settings,
            Some(&script),
            Duration::from_millis(300),
        )
        .await;
        assert_eq!(listing.source, "command");
        assert_eq!(
            listing
                .models
                .iter()
                .map(|(id, _)| id.as_str())
                .collect::<Vec<_>>(),
            vec![
                "gemini-4-carbon-high",
                "gemini-4-neon-xhigh",
                "claude-sonnet-5-5-high",
                "gemini-pro-orchestrator",
            ]
        );
        let json = models_json(&settings, vec![("agy".to_owned(), listing)]);
        for model in json["runners"][0]["models"].as_array().unwrap() {
            assert_eq!(model["allowed"], true);
        }
    }

    // TC-3007 / FR-3007
    #[cfg(unix)]
    #[tokio::test]
    async fn tc_3007_cache_key_includes_program_path() {
        let _guard = MODEL_LISTING_TEST_SERIAL.lock().await;
        clear_model_listing_cache();
        let dir = tempfile::tempdir().unwrap();
        let counter = dir.path().join("spawn.count");
        std::fs::write(&counter, "0").unwrap();
        let body = format!(
            "#!/bin/sh\n\
             count=$(cat '{}' 2>/dev/null || echo 0)\n\
             echo $((count + 1)) > '{}'\n\
             printf 'gemini-4-carbon-high\\tCarbon\\n'\n",
            counter.display(),
            counter.display()
        );
        let script_a = write_executable(dir.path(), "agy-a", &body);
        let script_b = write_executable(dir.path(), "agy-b", &body);
        let settings = DmuxSettings::default();
        let timeout = Duration::from_millis(300);

        let _ = collect_model_listing_with(dir.path(), "agy", &settings, Some(&script_a), timeout)
            .await;
        let _ = collect_model_listing_with(dir.path(), "agy", &settings, Some(&script_b), timeout)
            .await;
        assert_eq!(
            std::fs::read_to_string(&counter).unwrap().trim(),
            "2",
            "different program paths should not share cache"
        );

        let _ = collect_model_listing_with(dir.path(), "agy", &settings, Some(&script_a), timeout)
            .await;
        assert_eq!(
            std::fs::read_to_string(&counter).unwrap().trim(),
            "2",
            "repeat with same program path should hit cache"
        );
    }

    // TC-3207 / FR-3206
    #[test]
    fn tc_3207_runners_json_lists_cursor_agent_alias() {
        let settings = DmuxSettings::default();
        let val = runners_json(&settings);
        let runners = val["runners"].as_array().expect("runners array");
        let cursor = runners
            .iter()
            .find(|r| r["id"] == crate::runner_id::CURSOR_RUNNER_ID)
            .expect("cursor entry");
        assert_eq!(cursor["aliases"], json!(["cursor"]));
    }

    // TC-3211 / FR-3207
    #[test]
    fn tc_3211_json_outputs_use_cursor_agent_id() {
        let settings = DmuxSettings::default();
        let runners = runners_json(&settings);
        let runners_arr = runners["runners"].as_array().unwrap();
        assert!(runners_arr.iter().all(|r| r["id"] != "cursor"));
        let cursor = runners_arr
            .iter()
            .find(|r| r["id"] == crate::runner_id::CURSOR_RUNNER_ID)
            .unwrap();
        assert_eq!(cursor["id"], crate::runner_id::CURSOR_RUNNER_ID);
        let listing = ModelListing {
            source: "static".to_owned(),
            models: vec![("composer-2.5".to_owned(), None)],
            error: None,
            error_kind: None,
        };
        let models = models_json(&settings, vec![("cursor".to_owned(), listing)]);
        assert_eq!(
            models["runners"][0]["id"],
            crate::runner_id::CURSOR_RUNNER_ID
        );
        let dir = tempfile::tempdir().unwrap();
        let val = status_json(dir.path());
        let agents = val["agents"].as_array().expect("agents");
        assert!(agents.iter().all(|a| a["id"] != "cursor"));
        let cursor_status = agents
            .iter()
            .find(|a| a["id"] == crate::runner_id::CURSOR_RUNNER_ID)
            .expect("cursor in status");
        assert_eq!(cursor_status["id"], crate::runner_id::CURSOR_RUNNER_ID);
    }

    // TC-3311 / NFR-3310, FR-3307
    #[test]
    fn tc_3311_runners_listing_spawns_nothing() {
        let _guard = crate::state_path::test_env_lock();
        let prev_cursor = std::env::var_os("DMUXAI_CURSOR_BIN");
        let prev_agy = std::env::var_os("DMUXAI_AGY_BIN");
        let prev_xdg = std::env::var_os("XDG_CONFIG_HOME");
        let prev_cfg = std::env::var_os("DMUXAI_CONFIG");

        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("spawned.marker");
        let fake_bin = dir.path().join("fake-runner");
        std::fs::write(
            &fake_bin,
            format!("#!/usr/bin/env bash\ntouch \"{}\"\n", marker.display()),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&fake_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let user_cfg = dir.path().join("user.toml");
        std::fs::write(&user_cfg, "[runners.agy]\nenabled = false\n").unwrap();

        // SAFETY: serialized by test_env_lock().
        unsafe {
            std::env::set_var("DMUXAI_CURSOR_BIN", &fake_bin);
            std::env::set_var("DMUXAI_AGY_BIN", &fake_bin);
            std::env::set_var("DMUXAI_CONFIG", &user_cfg);
        }

        let settings = DmuxSettings::load(dir.path());
        let val = runners_json(&settings);
        let runners = val["runners"].as_array().expect("runners array");
        let agy = runners.iter().find(|r| r["id"] == "agy").unwrap();
        assert_eq!(agy["enabled"], false);
        assert_eq!(agy["allowed"], false);
        let cursor = runners
            .iter()
            .find(|r| r["id"] == crate::runner_id::CURSOR_RUNNER_ID)
            .unwrap();
        assert_eq!(cursor["enabled"], true);
        assert_eq!(cursor["allowed"], true);
        assert!(
            !marker.exists(),
            "runners_json and DmuxSettings::load must not spawn any runner process"
        );

        // Regression (FR-3307): disabled runner is refused even when listed in allowed_runners.
        let mut restricted = settings.clone();
        restricted.graph_allowed_runners = Some(vec!["agy".to_owned(), "cursor-agent".to_owned()]);
        assert!(!runner_run_admitted(&restricted, "agy"));
        assert!(!restricted.graph_runner_allowed("agy"));
        assert!(runner_run_admitted(&restricted, "cursor-agent"));
        assert!(restricted.graph_runner_allowed("cursor-agent"));

        // SAFETY: serialized by test_env_lock().
        unsafe {
            match prev_cursor {
                Some(v) => std::env::set_var("DMUXAI_CURSOR_BIN", v),
                None => std::env::remove_var("DMUXAI_CURSOR_BIN"),
            }
            match prev_agy {
                Some(v) => std::env::set_var("DMUXAI_AGY_BIN", v),
                None => std::env::remove_var("DMUXAI_AGY_BIN"),
            }
            match prev_xdg {
                Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
                None => std::env::remove_var("XDG_CONFIG_HOME"),
            }
            match prev_cfg {
                Some(v) => std::env::set_var("DMUXAI_CONFIG", v),
                None => std::env::remove_var("DMUXAI_CONFIG"),
            }
        }
    }

    // TC-5053 / FR-5052: runners and status surface Cursor sandbox status.
    #[test]
    fn tc_5053_runners_and_status_surface_cursor_sandbox() {
        let _guard = crate::state_path::test_env_lock();
        unsafe {
            std::env::set_var(crate::cursor_sandbox::SANDBOX_OVERRIDE_ENV, "degraded");
        }
        let dir = tempfile::tempdir().unwrap();
        let settings = DmuxSettings::load(dir.path());
        let runners = runners_json(&settings);
        let cursor = runners["runners"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == crate::runner_id::CURSOR_RUNNER_ID)
            .expect("cursor");
        assert_eq!(cursor["sandbox"], "degraded");
        assert!(
            cursor["sandbox_warning"]
                .as_str()
                .is_some_and(|text| text.contains("Cursor sandbox")),
            "{cursor}"
        );
        let agy = runners["runners"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == "agy")
            .expect("agy");
        assert!(agy.get("sandbox").is_none());

        let status = status_json(dir.path());
        let warnings = status["warnings"].as_array().expect("warnings");
        assert!(
            warnings.iter().any(|item| item
                .as_str()
                .is_some_and(|text| text.contains("Cursor sandbox"))),
            "{warnings:?}"
        );
        unsafe {
            std::env::remove_var(crate::cursor_sandbox::SANDBOX_OVERRIDE_ENV);
        }
        crate::cursor_sandbox::reset_cache_for_tests();
    }
}
