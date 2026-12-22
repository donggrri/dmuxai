use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequest, FromRequestParts, Path, Query, Request, State};
use axum::http::header::HeaderName;
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::sync::{mpsc, oneshot};
use tokio_stream::StreamExt;
use tokio_stream::wrappers::{UnboundedReceiverStream, WatchStream};

use crate::mcp::registry::{ImportError, McpRegistry};
use crate::memory::{MemoryError, MemoryHandle, Proposal, SaveOutcome};
use crate::todo::{NewTodo, TodoError, TodoPatch, TodoSource, TodoStatus};
use crate::web::DEFAULT_PORT;
use crate::web::access::{
    WebAccess, browser_composer_prompt, check_guarded_request, host_allowed, is_guarded_path,
    origin_matches_host,
};
use crate::web::auth::{BindCheck, check_bind, dashboard_url};
use crate::web::commands::{DashboardCommand, RunMode, RunTodoError, SessionCommand};
use crate::web::directory::{WorkspaceDirectory, WorkspaceEntry};
use crate::web::hub::DashboardHub;
use crate::web::local_peer::{
    LocalPeerSource, shared_peer_source, windows_host_ipv4, wsl_nat_listen_ipv4,
};

/// Normalizes a dashboard/API agent id at the request boundary (FR-3204).
pub fn normalize_request_agent_id(raw: &str) -> String {
    crate::runner_id::canonical_runner_id(raw)
}

/// Injectable re-execution hook for `POST /api/workspace/switch` (FR-874, TC-875).
/// Arguments are `(executable, argv_after_arg0, dashboard_token)`.
pub type ExecFn =
    Arc<dyn Fn(&std::path::Path, &[String], &str) -> std::io::Result<()> + Send + Sync>;

/// Configuration and test hooks for workspace switching (FR-874).
#[derive(Clone, Default)]
pub struct WorkspaceSwitchConfig {
    /// Override for `std::env::current_exe()` (used by tests to simulate a missing binary).
    pub current_exe: Option<std::path::PathBuf>,
    /// Original CLI arguments after `argv[0]`.
    pub orig_args: Vec<String>,
    /// Bound port of the dashboard server (replaces `--port 0`).
    pub bound_port: Option<u16>,
    /// Override for platform support (`None` uses `cfg!(unix)`).
    pub unix_supported: Option<bool>,
    /// Optional exec hook called after preflight succeeds in router tests (TC-875).
    /// When `None`, sends `DashboardCommand::CommitSwitchWorkspace` so `main.rs` performs shutdown + exec.
    pub exec_hook: Option<ExecFn>,
    /// Optional exit hook called with `(exit_code, stderr_message)` when `exec_hook` returns `Err` (TC-875).
    pub on_exec_error: Option<Arc<dyn Fn(i32, String) + Send + Sync>>,
}

/// Formats the fatal stderr message when `exec` fails after clean shutdown (FR-874).
pub fn format_reexec_failure(
    _exe: &std::path::Path,
    args: &[String],
    error: &std::io::Error,
) -> String {
    let restart = std::iter::once("dmuxai".to_owned())
        .chain(args.iter().cloned())
        .collect::<Vec<_>>()
        .join(" ");
    format!("error: failed to re-execute dmuxai: {error}\nrestart command: {restart}\n")
}

/// Slice B dependencies injected into the router (FR-541, FR-542).
#[derive(Clone, Default)]
pub struct DashboardServices {
    pub todos: Option<Arc<crate::todo::TodoStore>>,
    pub commands: Option<mpsc::Sender<DashboardCommand>>,
    /// Merged MCP servers for `GET /api/mcp/servers` and `POST /api/import`
    /// (slice C); present in both `serve` and `--web`.
    pub mcp: Option<Arc<McpRegistry>>,
    /// True for a `dmuxai --web` server (in-process command channel by design),
    /// false for `dmuxai serve`. Lets a run request distinguish "this build has
    /// no to-do board because the store failed to open" (503) from "serves can
    /// never run to-dos" (409).
    pub web_attached: bool,
    /// Obsidian memory (SPEC-obsidian-memory FR-727); `None` = disabled.
    pub memory: Option<crate::memory::MemoryHandle>,
    /// Read-only Jira search service (SPEC-jira-todos FR-2406); `None` = not configured.
    pub jira: Option<Arc<crate::jira::JiraService>>,
    /// Shared workspace event log for `GET /api/events/log` and SSE tailing.
    pub events_path: Option<std::path::PathBuf>,
    pub docs: Option<Arc<crate::web::docs_api::DocsService>>,
    /// Runtime environment for the trust store used by dashboard config saves (FR-2226);
    /// `None` = `RuntimeEnv::from_process()`. Tests inject a temp state dir here.
    pub trust_env: Option<crate::runtime_env::RuntimeEnv>,
    /// Override user-level board store base (`<dir>/board`); tests only (FR-3120).
    pub board_base: Option<std::path::PathBuf>,
}

#[derive(Clone)]
pub struct ServerConfig {
    pub bind: IpAddr,
    pub port: u16,
    pub allow_remote: bool,
    pub bind_explicit: bool,
    pub token: String,
    pub token_required: bool,
    pub trust_wsl_host: bool,
    pub discovery_mode: String,
    /// Opt-in for the waiting-decision scan (FR-4572). Default false.
    /// Only the real `dmuxai --web` launch sets this. Tests and `serve` leave
    /// it false so `start_server` does not read the process user config.
    pub waiting_alert_loop: bool,
    pub max_workspaces: usize,
    pub peer_source: Option<Arc<dyn LocalPeerSource>>,
    pub services: DashboardServices,
    pub workspace_opener: Option<tokio::sync::mpsc::Sender<crate::web::directory::OpenRequest>>,
    pub workspace_closer: Option<tokio::sync::mpsc::Sender<crate::web::directory::CloseRequest>>,
}

impl ServerConfig {
    pub fn for_tests(bind: IpAddr, port: u16, token: String, services: DashboardServices) -> Self {
        Self {
            bind,
            port,
            allow_remote: false,
            bind_explicit: false,
            token,
            token_required: true,
            trust_wsl_host: false,
            discovery_mode: "web".to_owned(),
            waiting_alert_loop: false,
            max_workspaces: crate::web::directory::DEFAULT_MAX_WORKSPACES,
            peer_source: None,
            services,
            workspace_opener: None,
            workspace_closer: None,
        }
    }

    /// Opt in to the waiting-decision scan. Only the real `dmuxai --web`
    /// launch (`attach_web_dashboard`) calls this.
    pub fn enable_waiting_alert_loop(&mut self) {
        self.waiting_alert_loop = true;
    }
}

#[derive(Clone)]
pub(crate) struct AppState {
    pub(crate) access: WebAccess,
    pub(crate) workspaces: Arc<WorkspaceDirectory>,
}

impl AppState {
    pub(crate) fn token(&self) -> &str {
        self.access.token.as_str()
    }
}

pub(crate) struct Ws(pub(crate) Arc<WorkspaceEntry>);

impl FromRequestParts<AppState> for Ws {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        match state.workspaces.resolve(parts.uri.query()) {
            Some(entry) => Ok(Ws(entry)),
            None => Err(error_json(StatusCode::NOT_FOUND, "no such open folder")),
        }
    }
}

pub struct DashboardServer {
    pub addr: SocketAddr,
    pub url: String,
    pub windows_url: Option<String>,
    pub token_required: bool,
    pub warning: Option<String>,
    workspaces: Arc<WorkspaceDirectory>,
    handle: tokio::task::JoinHandle<()>,
    waiting_alert: Option<tokio::task::JoinHandle<()>>,
}

impl DashboardServer {
    pub fn workspaces(&self) -> Arc<WorkspaceDirectory> {
        self.workspaces.clone()
    }

    /// True when this server spawned the waiting-decision loop (FR-4572).
    pub fn waiting_alert_loop_started(&self) -> bool {
        self.waiting_alert.is_some()
    }

    pub fn abort(&self) {
        self.handle.abort();
        if let Some(task) = &self.waiting_alert {
            task.abort();
        }
    }

    pub async fn stop(self) {
        self.abort();
        let _ = self.handle.await;
        if let Some(task) = self.waiting_alert {
            let _ = task.await;
        }
    }
}

pub(crate) fn error_json(status: StatusCode, message: &str) -> Response {
    let body = serde_json::json!({ "error": message }).to_string();
    (
        status,
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        body,
    )
        .into_response()
}

pub(crate) fn json_ok<T: Serialize>(status: StatusCode, value: &T) -> Response {
    match serde_json::to_string(value) {
        Ok(body) => (
            status,
            [
                (header::CONTENT_TYPE, "application/json"),
                (header::CACHE_CONTROL, "no-store"),
                (HeaderName::from_static("x-content-type-options"), "nosniff"),
            ],
            body,
        )
            .into_response(),
        Err(_) => error_json(StatusCode::INTERNAL_SERVER_ERROR, "internal"),
    }
}

fn todo_error_response(error: TodoError) -> Response {
    match error {
        TodoError::NotFound => error_json(StatusCode::NOT_FOUND, "to-do not found"),
        TodoError::Invalid(message) => error_json(StatusCode::BAD_REQUEST, &message),
        TodoError::Storage(_) => error_json(StatusCode::INTERNAL_SERVER_ERROR, "internal"),
    }
}

fn todo_store(ws: &WorkspaceEntry) -> Option<Arc<crate::todo::TodoStore>> {
    ws.services.todos.clone()
}

fn refresh_todos(ws: &WorkspaceEntry, store: &crate::todo::TodoStore) {
    ws.hub.set_jira_base_url(store.jira_base_url());
    if let Ok(todos) = store.list() {
        ws.hub.set_todos(todos);
    }
}

fn memory_handle(ws: &WorkspaceEntry) -> Option<MemoryHandle> {
    ws.services.memory.clone()
}

fn memory_not_configured() -> Response {
    error_json(StatusCode::CONFLICT, "memory is not configured")
}

fn memory_error_response(error: MemoryError) -> Response {
    match error {
        MemoryError::Rejected(reason) => error_json(StatusCode::BAD_REQUEST, &reason.to_string()),
        MemoryError::NotFound(_) => error_json(StatusCode::NOT_FOUND, "not found"),
        MemoryError::AlreadyDecided(status) => {
            error_json(StatusCode::CONFLICT, &format!("already {status}"))
        }
        MemoryError::CorruptQueue(_) | MemoryError::Io(_) => {
            error_json(StatusCode::INTERNAL_SERVER_ERROR, "internal")
        }
    }
}

#[derive(serde::Serialize)]
struct MemoryGetEnabled {
    enabled: bool,
    project: String,
    dir: String,
    context: String,
    pending: Vec<Proposal>,
}

#[derive(serde::Deserialize)]
struct MemorySaveBody {
    text: String,
    #[serde(default)]
    target: Option<String>,
}

#[derive(serde::Serialize)]
struct MemorySaveResponse {
    saved: bool,
    target: String,
    message: String,
}

#[derive(serde::Serialize)]
struct MemoryActionResponse {
    ok: bool,
    message: String,
}

/// SPEC-stage-skills UX-1500 / FR-4101: stage → skill map of the dashboard workspace.
async fn get_skills(Ws(ws): Ws) -> Response {
    let workspace = std::path::PathBuf::from(ws.hub.snapshot().workspace);
    let settings = crate::settings::DmuxSettings::load(&workspace);
    let ctx = crate::stage_skills::SkillContext::new(&workspace);
    let mut rows = crate::stage_skills::map_rows(&settings.stage_skills, &ctx);
    let builtin_rows = crate::stage_skills::builtin_map_rows(&rows);
    rows.extend(builtin_rows);
    let stages: Vec<serde_json::Value> = crate::stage_skills::KNOWN_STAGES
        .iter()
        .map(|stage| {
            serde_json::json!({
                "stage": stage,
                "skills": settings
                    .stage_skills
                    .stages
                    .get(*stage)
                    .map(|cfg| cfg.skills.clone())
                    .unwrap_or_default(),
            })
        })
        .collect();
    json_ok(
        StatusCode::OK,
        &serde_json::json!({ "stages": stages, "rows": rows }),
    )
}

#[derive(Debug, serde::Deserialize)]
struct SkillsPostBody {
    stage: String,
    skills: Vec<String>,
}

/// UX-1500: writes `[stages.<stage>] skills` to the workspace dmuxai.toml.
/// FR-3761 (#386): view-only `serve` refuses writes with 403.
async fn post_skills(Ws(ws): Ws, ApiJson(body): ApiJson<SkillsPostBody>) -> Response {
    if !ws.services.web_attached {
        return error_json(StatusCode::FORBIDDEN, "view-only: start dmuxai --web");
    }
    let workspace = std::path::PathBuf::from(ws.hub.snapshot().workspace);
    let skills: Vec<String> = body
        .skills
        .iter()
        .map(|skill| skill.trim().to_owned())
        .filter(|skill| !skill.is_empty())
        .collect();
    let env = ws
        .services
        .trust_env
        .clone()
        .unwrap_or_else(crate::runtime_env::RuntimeEnv::from_process);
    match crate::workspace_trust::update_workspace_config_refreshing_trust(
        &env,
        &workspace,
        ws.services.web_attached,
        |text| crate::stage_skills::set_stage_skills_in_toml(text, &body.stage, &skills),
    ) {
        Ok(Ok(_)) => get_skills(Ws(ws)).await,
        Ok(Err(error)) => error_json(StatusCode::BAD_REQUEST, &error),
        Err(error) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    }
}

#[derive(Debug, serde::Deserialize)]
struct SkillsApproveBody {
    source: String,
}

/// FR-3762 owner approvals use the board human rule, including the WSL host
/// Origin fallback of FR-3810 on the WSL interface listener.
fn human_approval_rejection(
    state: &AppState,
    headers: &HeaderMap,
    peer: &crate::web::board_api::PeerInfo,
) -> Option<Response> {
    crate::web::board_api::human_rejection(
        crate::web::board_api::wsl_trusted_host_peer(&state.access),
        headers,
        peer,
    )
}

/// FR-1502: one-time approval of a pinned git skill commit from the dashboard.
///
/// FR-3762: human-only, same browser-header rule as board decisions.
async fn post_skills_approve(
    State(state): State<AppState>,
    peer: crate::web::board_api::PeerInfo,
    Ws(ws): Ws,
    headers: HeaderMap,
    ApiJson(body): ApiJson<SkillsApproveBody>,
) -> Response {
    if let Some(resp) = human_approval_rejection(&state, &headers, &peer) {
        return resp;
    }
    let workspace = std::path::PathBuf::from(ws.hub.snapshot().workspace);
    let settings = crate::settings::DmuxSettings::load(&workspace);
    let ctx = crate::stage_skills::SkillContext::new(&workspace);
    match crate::stage_skills::Approvals::approve(&ctx, &settings.stage_skills, &body.source) {
        Ok(_) => get_skills(Ws(ws)).await,
        Err(error) => error_json(StatusCode::BAD_REQUEST, &error),
    }
}

/// SPEC-grill-interview FR-3910: the workspace's grill interview record, or
/// a 404 when the id is unknown or belongs to another workspace.
#[allow(clippy::result_large_err)]
fn interview_for_workspace(
    workspace: &std::path::Path,
    id: &str,
) -> Result<
    (
        crate::graph::interview::InterviewStore,
        crate::graph::interview::InterviewRecord,
    ),
    Response,
> {
    use crate::graph::interview::{InterviewStore, valid_interview_id};
    if !valid_interview_id(id) {
        return Err(error_json(StatusCode::BAD_REQUEST, "invalid interview id"));
    }
    let store = InterviewStore::open_default()
        .map_err(|e| error_json(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    let key = crate::workspace::normalize_workspace_path(workspace)
        .unwrap_or_else(|_| workspace.display().to_string());
    match store.load(id) {
        Ok(record) if record.workspace == key => Ok((store, record)),
        Ok(_) => Err(error_json(StatusCode::NOT_FOUND, "interview not found")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(error_json(StatusCode::NOT_FOUND, "interview not found"))
        }
        Err(e) => Err(error_json(
            StatusCode::INTERNAL_SERVER_ERROR,
            &e.to_string(),
        )),
    }
}

fn interview_json(
    store: &crate::graph::interview::InterviewStore,
    record: &crate::graph::interview::InterviewRecord,
) -> serde_json::Value {
    record.public_json(store.path(&record.interview_id).ok().as_deref())
}

/// FR-3910: open grill interviews of this workspace (view-only serve reads too).
async fn get_interviews(Ws(ws): Ws) -> Response {
    let workspace = std::path::PathBuf::from(ws.hub.snapshot().workspace);
    let store = match crate::graph::interview::InterviewStore::open_default() {
        Ok(store) => store,
        Err(e) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    let items: Vec<serde_json::Value> = store
        .list_open(&workspace)
        .iter()
        .map(|record| interview_json(&store, record))
        .collect();
    json_ok(StatusCode::OK, &serde_json::json!({ "interviews": items }))
}

async fn get_interview(Ws(ws): Ws, Path(id): Path<String>) -> Response {
    let workspace = std::path::PathBuf::from(ws.hub.snapshot().workspace);
    match interview_for_workspace(&workspace, &id) {
        Ok((store, record)) => json_ok(StatusCode::OK, &interview_json(&store, &record)),
        Err(resp) => resp,
    }
}

#[derive(Debug, Default, serde::Deserialize)]
struct InterviewActionBody {
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    accept_recommended: bool,
    #[serde(default)]
    wrap_up: bool,
    /// FR-5141: non-empty revision keeps plan approval and SPEC review.
    #[serde(default)]
    revision: Option<String>,
}

/// FR-3910 / FR-3913: answer, confirm or cancel an interview. Owner-only
/// (FR-3138 browser headers); view-only `serve` cannot act. The live App picks
/// the stored change up on its next poll.
async fn post_interview_action(
    State(state): State<AppState>,
    peer: crate::web::board_api::PeerInfo,
    Ws(ws): Ws,
    headers: HeaderMap,
    Path((id, action)): Path<(String, String)>,
    ApiJson(body): ApiJson<InterviewActionBody>,
) -> Response {
    if !ws.services.web_attached {
        return error_json(StatusCode::FORBIDDEN, "view-only: start dmuxai --web");
    }
    if let Some(resp) = human_approval_rejection(&state, &headers, &peer) {
        return resp;
    }
    let workspace = std::path::PathBuf::from(ws.hub.snapshot().workspace);
    let (store, _) = match interview_for_workspace(&workspace, &id) {
        Ok(found) => found,
        Err(resp) => return resp,
    };
    let result = store.update(&id, |record| match action.as_str() {
        "answer" if body.accept_recommended => record.accept_all("dashboard"),
        "answer" => record.record_answers(body.text.as_deref().unwrap_or_default(), "dashboard"),
        "confirm" => {
            if let Some(text) = body
                .revision
                .as_deref()
                .or(body.text.as_deref())
                .map(str::trim)
                .filter(|text| !text.is_empty())
            {
                record.revision_note = Some(text.to_owned());
                record.strict_review = true;
            }
            record.confirm("dashboard", body.wrap_up)
        }
        "cancel" => {
            record.cancel();
            Ok(())
        }
        other => Err(format!("unknown interview action '{other}'")),
    });
    match result {
        Ok(record) => json_ok(StatusCode::OK, &interview_json(&store, &record)),
        Err(e) if e.kind() == std::io::ErrorKind::InvalidInput => {
            error_json(StatusCode::CONFLICT, &e.to_string())
        }
        Err(e) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

fn same_workspace_path(a: &str, b: &str) -> bool {
    let pa = std::path::Path::new(a);
    let pb = std::path::Path::new(b);
    if pa == pb {
        return true;
    }
    match (std::fs::canonicalize(pa), std::fs::canonicalize(pb)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

#[derive(Debug, Default, serde::Deserialize)]
struct SpecReviewsQuery {
    #[serde(default)]
    graph_id: Option<String>,
    #[serde(default)]
    all: Option<String>,
    #[serde(default)]
    scope: Option<String>,
}

fn spec_review_scope_all(scope: Option<&str>) -> bool {
    matches!(scope.map(str::trim), Some("all"))
}

#[derive(serde::Serialize)]
struct SpecReviewListItem {
    #[serde(flatten)]
    record: crate::graph::spec_review::SpecReviewRecord,
    orphaned: bool,
    orphan_reason: Option<String>,
}

/// SPEC-spec-review-gate FR-4340, FR-4342: list spec reviews for this workspace.
/// Defaults to pending reviews only; `?graph_id=<id>` or `?all=1` includes decided records.
async fn get_spec_reviews(Ws(ws): Ws, Query(query): Query<SpecReviewsQuery>) -> Response {
    let workspace = ws.hub.snapshot().workspace;
    let state_root = crate::web::board_api::state_root_from_services(&ws.services);
    let graph_id = query
        .graph_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let include_all = graph_id.is_some()
        || matches!(
            query.all.as_deref().map(str::trim),
            Some("1" | "true" | "yes")
        );
    let scope_all = spec_review_scope_all(query.scope.as_deref());
    let reviews = crate::graph::spec_review::SpecReviewStore::new(&state_root)
        .list(include_all)
        .into_iter()
        .filter(|rec| scope_all || same_workspace_path(&workspace, &rec.workspace))
        .filter(|rec| graph_id.is_none_or(|gid| rec.graph_id == gid || rec.review_id == gid))
        .collect::<Vec<_>>();
    if scope_all {
        let reviews = reviews
            .into_iter()
            .map(|record| {
                let orphan_reason = crate::graph::spec_review::orphan_reason(&record);
                SpecReviewListItem {
                    orphaned: orphan_reason.is_some(),
                    orphan_reason,
                    record,
                }
            })
            .collect::<Vec<_>>();
        return json_ok(StatusCode::OK, &serde_json::json!({ "reviews": reviews }));
    }
    json_ok(StatusCode::OK, &serde_json::json!({ "reviews": reviews }))
}

#[derive(Debug, Default, serde::Deserialize)]
struct SpecReviewDecisionBody {
    verdict: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    spec_digest: Option<String>,
}

fn spec_review_err_response(error: crate::graph::spec_review::ReviewError) -> Response {
    use crate::graph::spec_review::ReviewError;
    let status = match &error {
        ReviewError::Usage(_) => StatusCode::BAD_REQUEST,
        ReviewError::NotFound(_) => StatusCode::NOT_FOUND,
        ReviewError::Conflict(_) => StatusCode::CONFLICT,
        ReviewError::Forbidden(_) => StatusCode::FORBIDDEN,
        ReviewError::Corrupt(_) | ReviewError::Io(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    error_json(status, &error.to_string())
}

/// SPEC-spec-review-gate FR-4341: decide a pending spec review from the dashboard
/// (chat/graph run or board-linked run). Human-only (FR-3708); view-only `serve` gets 403.
async fn post_spec_review_decide(
    State(state): State<AppState>,
    peer: crate::web::board_api::PeerInfo,
    Ws(ws): Ws,
    headers: HeaderMap,
    Path(review_id): Path<String>,
    Query(query): Query<SpecReviewsQuery>,
    ApiJson(body): ApiJson<SpecReviewDecisionBody>,
) -> Response {
    if !ws.services.web_attached {
        return error_json(StatusCode::FORBIDDEN, "view-only: start dmuxai --web");
    }
    if let Some(resp) = human_approval_rejection(&state, &headers, &peer) {
        return resp;
    }
    let dismiss = body.verdict.trim() == "dismiss";
    let verdict = if dismiss {
        None
    } else {
        match crate::graph::spec_review::Verdict::parse(&body.verdict) {
            Some(verdict) => Some(verdict),
            None => return error_json(StatusCode::BAD_REQUEST, "invalid verdict"),
        }
    };
    let text = body
        .text
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty());
    if verdict == Some(crate::graph::spec_review::Verdict::RequestChanges) && text.is_none() {
        return error_json(
            StatusCode::BAD_REQUEST,
            "request changes needs non-empty feedback",
        );
    }
    let by = match crate::board::resolve_actor(None, crate::board::BoardCaller::Dashboard) {
        Ok(actor) => actor,
        Err(error) => return error_json(StatusCode::FORBIDDEN, &error.to_string()),
    };
    let scope_all = spec_review_scope_all(query.scope.as_deref());
    let workspace = ws.hub.snapshot().workspace;
    let state_root = crate::web::board_api::state_root_from_services(&ws.services);
    let board_base = crate::web::board_api::board_base_from_services(&ws.services);
    let result = tokio::task::spawn_blocking(
        move || -> Result<crate::graph::spec_review::SpecReviewRecord, Box<Response>> {
            let reviews = crate::graph::spec_review::SpecReviewStore::new(&state_root);
            let existing = reviews
                .load(&review_id)
                .map_err(|e| Box::new(spec_review_err_response(e)))?;
            if !scope_all && !same_workspace_path(&workspace, &existing.workspace) {
                return Err(Box::new(error_json(
                    StatusCode::NOT_FOUND,
                    "spec review not found in this workspace",
                )));
            }
            let record = if dismiss {
                reviews
                    .dismiss(&review_id, &by)
                    .map_err(|e| Box::new(spec_review_err_response(e)))?
            } else if let Some(verdict) = verdict {
                if matches!(
                    verdict,
                    crate::graph::spec_review::Verdict::Approve
                        | crate::graph::spec_review::Verdict::RequestChanges
                ) && crate::graph::spec_review::orphan_reason(&existing).is_some()
                {
                    return Err(Box::new(error_json(
                        StatusCode::CONFLICT,
                        "run is no longer running; dismiss it",
                    )));
                }
                reviews
                    .decide(
                        &review_id,
                        &crate::graph::spec_review::DecideRequest {
                            verdict,
                            text: text.as_deref(),
                            spec_digest: body.spec_digest.as_deref(),
                            by: &by,
                        },
                    )
                    .map_err(|e| Box::new(spec_review_err_response(e)))?
            } else {
                return Err(Box::new(error_json(
                    StatusCode::BAD_REQUEST,
                    "invalid verdict",
                )));
            };
            if let Some(item_id) = record.board_item_id.as_deref()
                && let Ok(store) = crate::board::BoardStore::open(board_base)
                && let Ok(item) = store.get(item_id)
                && let Some(review) = item.spec_review
            {
                let updated = crate::board::BoardSpecReview {
                    status: record.status,
                    ..review
                };
                let _ = store.set_spec_review(item_id, updated, None);
            }
            Ok(record)
        },
    )
    .await;
    match result {
        Ok(Ok(record)) => json_ok(StatusCode::OK, &record),
        Ok(Err(resp)) => *resp,
        Err(error) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    }
}

/// PR-2.5 part 4: per-agent system prompts dashboard API.
async fn get_agent_prompts(Ws(ws): Ws) -> Response {
    let workspace = std::path::PathBuf::from(ws.hub.snapshot().workspace);
    let settings = crate::settings::DmuxSettings::load(&workspace);

    let mut runner_ids: Vec<String> = vec![
        crate::runner_id::CURSOR_RUNNER_ID.to_owned(),
        "agy".to_owned(),
        "codex".to_owned(),
    ];
    for spec in &settings.custom_agents {
        let id = spec.name.trim().to_ascii_lowercase();
        if !runner_ids.iter().any(|existing| existing == &id) {
            runner_ids.push(id);
        }
    }

    let build_row = |runner: &str,
                     custom_spec: Option<&crate::custom_agent::CustomAgentSpec>|
     -> serde_json::Value {
        let resolved =
            crate::agent_prompt::resolve(&settings, runner, crate::agent_prompt::PromptRole::Chat);
        let cfg = settings.runner_prompts.get(runner);
        let roles = cfg.and_then(|c| c.roles.clone()).unwrap_or_else(|| {
            vec![
                crate::agent_prompt::PromptRole::Chat,
                crate::agent_prompt::PromptRole::Worker,
            ]
        });
        let roles_str: Vec<&str> = roles
            .iter()
            .map(|r| match r {
                crate::agent_prompt::PromptRole::Chat => "chat",
                crate::agent_prompt::PromptRole::Worker => "worker",
                _ => "chat",
            })
            .collect();
        let inject = resolved
            .as_ref()
            .map(|r| r.inject)
            .or_else(|| cfg.and_then(|c| c.inject))
            .unwrap_or(crate::agent_prompt::PromptInject::Session);
        let delivery = crate::agent_prompt::delivery(runner, custom_spec);
        let delivery_str = match delivery {
            crate::agent_prompt::Delivery::Native => "native",
            crate::agent_prompt::Delivery::Prepend => "prepend",
        };
        let inject_str = match inject {
            crate::agent_prompt::PromptInject::Session => "session",
            crate::agent_prompt::PromptInject::Always => "always",
        };
        let set = resolved.is_some();
        let source = resolved.as_ref().map(|r| r.source.clone());
        let hash = resolved.as_ref().map(|r| r.hash.clone());
        let preview = resolved
            .as_ref()
            .map(|r| r.text.chars().take(200).collect::<String>());
        serde_json::json!({
            "runner": runner,
            "set": set,
            "source": source,
            "hash": hash,
            "delivery": delivery_str,
            "inject": inject_str,
            "roles": roles_str,
            "preview": preview,
        })
    };

    let mut runners_json: Vec<serde_json::Value> = Vec::new();
    for runner in &runner_ids {
        let spec = settings
            .custom_agents
            .iter()
            .find(|s| s.name.trim().eq_ignore_ascii_case(runner));
        runners_json.push(build_row(runner, spec));
    }

    // default row
    let default_row = build_row("default", None);

    json_ok(
        StatusCode::OK,
        &serde_json::json!({
            "runners": runners_json,
            "default": default_row,
            "warnings": settings.config_warnings,
        }),
    )
}

#[derive(Debug, serde::Deserialize)]
struct AgentPromptsPostBody {
    runner: String,
    system_prompt: Option<String>,
    #[serde(default)]
    prompt_inject: Option<Option<String>>,
}

async fn post_agent_prompts(Ws(ws): Ws, ApiJson(body): ApiJson<AgentPromptsPostBody>) -> Response {
    let workspace = std::path::PathBuf::from(ws.hub.snapshot().workspace);
    let settings = crate::settings::DmuxSettings::load(&workspace);

    let runner = normalize_request_agent_id(&body.runner);
    let mut known: Vec<String> = vec![
        crate::runner_id::CURSOR_RUNNER_ID.to_owned(),
        "agy".to_owned(),
        "codex".to_owned(),
        "default".to_owned(),
    ];
    for spec in &settings.custom_agents {
        let id = spec.name.trim().to_ascii_lowercase();
        if !known.iter().any(|existing| existing == &id) {
            known.push(id);
        }
    }
    if !known.iter().any(|existing| existing == &runner) {
        return error_json(StatusCode::BAD_REQUEST, "unknown runner");
    }

    if let Some(text) = &body.system_prompt
        && text.len() > crate::agent_prompt::MAX_PROMPT_BYTES
    {
        return error_json(
            StatusCode::BAD_REQUEST,
            &format!(
                "system_prompt exceeds 32 KiB ({} bytes) limit ({} bytes)",
                crate::agent_prompt::MAX_PROMPT_BYTES,
                text.len()
            ),
        );
    }

    if let Some(Some(raw_inject)) = &body.prompt_inject
        && crate::agent_prompt::PromptInject::parse(raw_inject).is_none()
    {
        return error_json(
            StatusCode::BAD_REQUEST,
            &format!("unknown prompt_inject '{raw_inject}'"),
        );
    }

    let sp = Some(body.system_prompt.as_deref());
    let pi = body.prompt_inject.as_ref().map(|opt| opt.as_deref());

    let env = ws
        .services
        .trust_env
        .clone()
        .unwrap_or_else(crate::runtime_env::RuntimeEnv::from_process);
    match crate::workspace_trust::update_workspace_config_refreshing_trust(
        &env,
        &workspace,
        ws.services.web_attached,
        |text| crate::agent_prompt::set_runner_prompt_in_toml(text, &runner, sp, pi),
    ) {
        Ok(Ok(_)) => get_agent_prompts(Ws(ws)).await,
        Ok(Err(error)) => error_json(StatusCode::BAD_REQUEST, &error),
        Err(error) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    }
}

#[derive(Debug, serde::Deserialize)]
struct RunnersStatusQuery {
    #[serde(default)]
    agent: Option<String>,
    #[serde(default)]
    refresh: Option<String>,
}

/// FR-3309: read-only runner status probe for the dashboard.
async fn get_runners_status(Ws(ws): Ws, Query(params): Query<RunnersStatusQuery>) -> Response {
    let workspace = std::path::PathBuf::from(ws.hub.snapshot().workspace);
    let settings = crate::settings::DmuxSettings::load(&workspace);
    let _ = crate::custom_agent::install_registry(settings.custom_agents.clone());

    if let Some(target) = params.agent.as_deref() {
        let target_canon = crate::runner_id::canonical_runner_id(target);
        let known = crate::agent_api::runner_ids(&settings)
            .iter()
            .any(|(id, _)| crate::runner_id::canonical_runner_id(id) == target_canon);
        if !known {
            return error_json(StatusCode::BAD_REQUEST, "unknown runner");
        }
    }

    let refresh = matches!(params.refresh.as_deref(), Some("1") | Some("true"));
    let rows =
        crate::runner_status::collect_status(&settings, params.agent.as_deref(), refresh).await;
    json_ok(StatusCode::OK, &crate::runner_status::status_json(&rows))
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RunnerEnabledBody {
    runner: String,
    enabled: bool,
}

fn runner_config_write_is_internal(error: &str) -> bool {
    error.starts_with("failed to read ")
        || error.starts_with("failed to write ")
        || error.starts_with("cannot locate user config directory")
}

/// FR-3309: toggles `[runners.<id>] enabled` in the user config.
async fn post_runner_enabled(Ws(ws): Ws, ApiJson(body): ApiJson<RunnerEnabledBody>) -> Response {
    let workspace = std::path::PathBuf::from(ws.hub.snapshot().workspace);
    let settings = crate::settings::DmuxSettings::load(&workspace);
    let _ = crate::custom_agent::install_registry(settings.custom_agents.clone());

    let runner = crate::runner_id::canonical_runner_id(&body.runner);
    let known = crate::agent_api::runner_ids(&settings)
        .iter()
        .any(|(id, _)| crate::runner_id::canonical_runner_id(id) == runner);
    if !known {
        return error_json(StatusCode::BAD_REQUEST, "unknown runner");
    }

    let env = ws
        .services
        .trust_env
        .clone()
        .unwrap_or_else(crate::runtime_env::RuntimeEnv::from_process);
    let runner_for_write = runner.clone();
    let enabled = body.enabled;
    let write = tokio::task::spawn_blocking(move || {
        crate::settings::set_runner_enabled_in_user_config(&env, &runner_for_write, enabled)
    })
    .await;

    match write {
        Ok(Ok(())) => {
            let settings = crate::settings::DmuxSettings::load(&workspace);
            let _ = crate::custom_agent::install_registry(settings.custom_agents.clone());
            let rows = crate::runner_status::collect_status(&settings, Some(&runner), false).await;
            if let Some(sender) = ws.services.commands.clone() {
                let (reply, rx) = oneshot::channel();
                if sender
                    .send(crate::web::commands::DashboardCommand::ReloadRunnerSettings { reply })
                    .await
                    .is_ok()
                {
                    let _ = tokio::time::timeout(Duration::from_secs(5), rx).await;
                }
            }
            match rows.into_iter().next() {
                Some(row) => json_ok(
                    StatusCode::OK,
                    &serde_json::json!({ "ok": true, "runner": row }),
                ),
                None => error_json(StatusCode::INTERNAL_SERVER_ERROR, "internal"),
            }
        }
        Ok(Err(error)) => {
            let status = if runner_config_write_is_internal(&error) {
                StatusCode::INTERNAL_SERVER_ERROR
            } else {
                StatusCode::BAD_REQUEST
            };
            error_json(status, &error)
        }
        Err(_) => error_json(StatusCode::INTERNAL_SERVER_ERROR, "internal"),
    }
}

async fn get_agent_prompts_js() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (
                HeaderName::from_static("content-security-policy"),
                "default-src 'self'",
            ),
            (HeaderName::from_static("referrer-policy"), "no-referrer"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        crate::web::assets::AGENT_PROMPTS_JS,
    )
}

async fn get_runners_js() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (
                HeaderName::from_static("content-security-policy"),
                "default-src 'self'",
            ),
            (HeaderName::from_static("referrer-policy"), "no-referrer"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        crate::web::assets::RUNNERS_JS,
    )
}

async fn get_skills_js() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (
                HeaderName::from_static("content-security-policy"),
                "default-src 'self'",
            ),
            (HeaderName::from_static("referrer-policy"), "no-referrer"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        crate::web::assets::SKILLS_JS,
    )
}

async fn get_jira_todos_js() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (
                HeaderName::from_static("content-security-policy"),
                "default-src 'self'",
            ),
            (HeaderName::from_static("referrer-policy"), "no-referrer"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        crate::web::assets::JIRA_TODOS_JS,
    )
}

async fn get_memory(Ws(ws): Ws) -> Response {
    let Some(memory) = memory_handle(&ws) else {
        return json_ok(StatusCode::OK, &serde_json::json!({ "enabled": false }));
    };
    let project = memory.project.clone();
    let context = memory.store.build_context(&project);
    let pending = match memory.store.list_pending() {
        Ok(items) => items,
        Err(error) => return memory_error_response(error),
    };
    json_ok(
        StatusCode::OK,
        &MemoryGetEnabled {
            enabled: true,
            project,
            dir: memory.dir.clone(),
            context,
            pending,
        },
    )
}

async fn post_memory_save(Ws(ws): Ws, ApiJson(body): ApiJson<MemorySaveBody>) -> Response {
    let Some(memory) = memory_handle(&ws) else {
        return memory_not_configured();
    };
    let target = body
        .target
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| memory.project_target());
    let today = crate::memory::today_utc();
    match memory
        .store
        .save(&target, &body.text, &memory.src(), &today)
    {
        Ok(SaveOutcome::Saved { target }) => {
            let message = format!("Saved to {target}");
            json_ok(
                StatusCode::OK,
                &MemorySaveResponse {
                    saved: true,
                    target,
                    message,
                },
            )
        }
        Ok(SaveOutcome::AlreadySaved { target }) => {
            let message = format!("Already in {target}");
            json_ok(
                StatusCode::OK,
                &MemorySaveResponse {
                    saved: false,
                    target,
                    message,
                },
            )
        }
        Err(error) => memory_error_response(error),
    }
}

/// FR-3762: human-only, same browser-header rule as board decisions.
async fn post_memory_proposal_approve(
    State(state): State<AppState>,
    peer: crate::web::board_api::PeerInfo,
    Ws(ws): Ws,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Some(resp) = human_approval_rejection(&state, &headers, &peer) {
        return resp;
    }
    let Some(memory) = memory_handle(&ws) else {
        return memory_not_configured();
    };
    let today = crate::memory::today_utc();
    match memory.store.approve(&id, &today) {
        Ok(SaveOutcome::Saved { target }) => {
            let message = format!("Approved {id}: saved to {target}");
            json_ok(StatusCode::OK, &MemoryActionResponse { ok: true, message })
        }
        Ok(SaveOutcome::AlreadySaved { target }) => {
            let message = format!("Approved {id}: already in {target}");
            json_ok(StatusCode::OK, &MemoryActionResponse { ok: true, message })
        }
        Err(error) => memory_error_response(error),
    }
}

/// FR-3762: human-only, same browser-header rule as board decisions.
async fn post_memory_proposal_reject(
    State(state): State<AppState>,
    peer: crate::web::board_api::PeerInfo,
    Ws(ws): Ws,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Some(resp) = human_approval_rejection(&state, &headers, &peer) {
        return resp;
    }
    let Some(memory) = memory_handle(&ws) else {
        return memory_not_configured();
    };
    match memory.store.reject(&id) {
        Ok(()) => json_ok(
            StatusCode::OK,
            &MemoryActionResponse {
                ok: true,
                message: format!("Rejected {id}"),
            },
        ),
        Err(error) => memory_error_response(error),
    }
}

/// JSON extractor that maps a missing/wrong content type to 415 and a bad
/// body to 400, both with an `{"error": "..."}` body (FR-541).
struct ApiJson<T>(T);

impl<S, T> FromRequest<S> for ApiJson<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        match Json::<T>::from_request(req, state).await {
            Ok(Json(value)) => Ok(ApiJson(value)),
            Err(rejection) => {
                let (status, message) = match rejection {
                    JsonRejection::MissingJsonContentType(_) => {
                        (StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported media type")
                    }
                    JsonRejection::JsonSyntaxError(_) | JsonRejection::JsonDataError(_) => {
                        (StatusCode::BAD_REQUEST, "invalid json")
                    }
                    JsonRejection::BytesRejection(_) => {
                        (StatusCode::PAYLOAD_TOO_LARGE, "request too large")
                    }
                    _ => (StatusCode::BAD_REQUEST, "invalid request"),
                };
                Err(error_json(status, message))
            }
        }
    }
}

/// The page CSP. `img-src blob:` lets the chat show image attachments from
/// object URLs (fetched with the Bearer token, so no token ever sits in an
/// image URL); everything else stays `'self'`.
pub(crate) const INDEX_CSP: &str = "default-src 'self'; img-src 'self' blob:";

async fn get_index() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (
                HeaderName::from_static("content-security-policy"),
                INDEX_CSP,
            ),
            (HeaderName::from_static("referrer-policy"), "no-referrer"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        crate::web::assets::INDEX_HTML,
    )
}

async fn get_app_js() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (
                HeaderName::from_static("content-security-policy"),
                "default-src 'self'",
            ),
            (HeaderName::from_static("referrer-policy"), "no-referrer"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        crate::web::assets::APP_JS,
    )
}

async fn get_app_css() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/css; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (
                HeaderName::from_static("content-security-policy"),
                "default-src 'self'",
            ),
            (HeaderName::from_static("referrer-policy"), "no-referrer"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        crate::web::assets::APP_CSS,
    )
}

async fn get_session_css() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/css; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (
                HeaderName::from_static("content-security-policy"),
                "default-src 'self'",
            ),
            (HeaderName::from_static("referrer-policy"), "no-referrer"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        crate::web::assets::SESSION_CSS,
    )
}

async fn get_memory_js() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (
                HeaderName::from_static("content-security-policy"),
                "default-src 'self'",
            ),
            (HeaderName::from_static("referrer-policy"), "no-referrer"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        crate::web::assets::MEMORY_JS,
    )
}

async fn get_session_js() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (
                HeaderName::from_static("content-security-policy"),
                "default-src 'self'",
            ),
            (HeaderName::from_static("referrer-policy"), "no-referrer"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        crate::web::assets::SESSION_JS,
    )
}

async fn get_workspace_js() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (
                HeaderName::from_static("content-security-policy"),
                "default-src 'self'",
            ),
            (HeaderName::from_static("referrer-policy"), "no-referrer"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        crate::web::assets::WORKSPACE_JS,
    )
}

async fn get_runs_js() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (
                HeaderName::from_static("content-security-policy"),
                "default-src 'self'",
            ),
            (HeaderName::from_static("referrer-policy"), "no-referrer"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        crate::web::assets::RUNS_JS,
    )
}

async fn get_all_projects_js() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (
                HeaderName::from_static("content-security-policy"),
                "default-src 'self'",
            ),
            (HeaderName::from_static("referrer-policy"), "no-referrer"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        crate::web::assets::ALL_PROJECTS_JS,
    )
}

async fn get_board_js() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (
                HeaderName::from_static("content-security-policy"),
                "default-src 'self'",
            ),
            (HeaderName::from_static("referrer-policy"), "no-referrer"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        crate::web::assets::BOARD_JS,
    )
}

async fn get_md_viewer_js() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (
                HeaderName::from_static("content-security-policy"),
                "default-src 'self'",
            ),
            (HeaderName::from_static("referrer-policy"), "no-referrer"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        crate::web::assets::MD_VIEWER_JS,
    )
}

async fn get_board_css() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/css; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (
                HeaderName::from_static("content-security-policy"),
                "default-src 'self'",
            ),
            (HeaderName::from_static("referrer-policy"), "no-referrer"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        crate::web::assets::BOARD_CSS,
    )
}

async fn get_sidebar_resize_js() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (
                HeaderName::from_static("content-security-policy"),
                "default-src 'self'",
            ),
            (HeaderName::from_static("referrer-policy"), "no-referrer"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        crate::web::assets::SIDEBAR_RESIZE_JS,
    )
}

async fn get_favicon_idle() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "image/svg+xml"),
            (header::CACHE_CONTROL, "no-store"),
            (
                HeaderName::from_static("content-security-policy"),
                "default-src 'self'",
            ),
            (HeaderName::from_static("referrer-policy"), "no-referrer"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        crate::web::assets::FAVICON_IDLE_SVG,
    )
}

async fn get_favicon_running() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "image/svg+xml"),
            (header::CACHE_CONTROL, "no-store"),
            (
                HeaderName::from_static("content-security-policy"),
                "default-src 'self'",
            ),
            (HeaderName::from_static("referrer-policy"), "no-referrer"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        crate::web::assets::FAVICON_RUNNING_SVG,
    )
}

async fn get_favicon_done() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "image/svg+xml"),
            (header::CACHE_CONTROL, "no-store"),
            (
                HeaderName::from_static("content-security-policy"),
                "default-src 'self'",
            ),
            (HeaderName::from_static("referrer-policy"), "no-referrer"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        crate::web::assets::FAVICON_DONE_SVG,
    )
}

async fn get_favicon_failed() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "image/svg+xml"),
            (header::CACHE_CONTROL, "no-store"),
            (
                HeaderName::from_static("content-security-policy"),
                "default-src 'self'",
            ),
            (HeaderName::from_static("referrer-policy"), "no-referrer"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        crate::web::assets::FAVICON_FAILED_SVG,
    )
}

/// Lightweight side-effect-free liveness/mode probe used by `dmuxai` reuse (FR-2972).
async fn get_ping(State(state): State<AppState>) -> Response {
    let mode = if state.workspaces.opener().is_some() {
        "web"
    } else {
        "serve"
    };
    json_ok(
        StatusCode::OK,
        &serde_json::json!({
            "schema": crate::web::snapshot::SNAPSHOT_SCHEMA,
            "mode": mode,
            "pid": std::process::id(),
        }),
    )
}

async fn get_state(Ws(ws): Ws) -> Response {
    let mut snapshot = ws.hub.snapshot();
    snapshot.sent_at_ms = crate::web::snapshot::now_ms();
    match serde_json::to_string(&snapshot) {
        Ok(json) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "application/json"),
                (header::CACHE_CONTROL, "no-store"),
                (HeaderName::from_static("x-content-type-options"), "nosniff"),
            ],
            json,
        )
            .into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            [
                (header::CONTENT_TYPE, "application/json"),
                (header::CACHE_CONTROL, "no-store"),
                (HeaderName::from_static("x-content-type-options"), "nosniff"),
            ],
            r#"{"error":"internal"}"#,
        )
            .into_response(),
    }
}

#[derive(serde::Deserialize, Default)]
struct EventsQueryParams {
    since: Option<String>,
    limit: Option<String>,
}

fn parse_events_since(raw: Option<&str>, default: u64) -> Result<u64, StatusCode> {
    match raw {
        None | Some("") => Ok(default),
        Some(value) => value.parse().map_err(|_| StatusCode::BAD_REQUEST),
    }
}

fn parse_events_limit(raw: Option<&str>, default: usize, cap: usize) -> Result<usize, StatusCode> {
    match raw {
        None | Some("") => Ok(default),
        Some(value) => value
            .parse::<usize>()
            .map_err(|_| StatusCode::BAD_REQUEST)
            .map(|parsed| parsed.min(cap)),
    }
}

fn state_change_sse_event(record: &crate::events::EventRecord) -> Result<Event, Infallible> {
    let data = serde_json::to_string(record).unwrap_or_else(|_| "{}".to_owned());
    Ok(Event::default()
        .event("state-change")
        .id(record.seq.to_string())
        .data(data))
}

async fn get_events_log(Ws(ws): Ws, Query(params): Query<EventsQueryParams>) -> Response {
    let since = match parse_events_since(params.since.as_deref(), 0) {
        Ok(since) => since,
        Err(_) => return error_json(StatusCode::BAD_REQUEST, "invalid since"),
    };
    let limit = match parse_events_limit(params.limit.as_deref(), 200, 1000) {
        Ok(limit) => limit,
        Err(_) => return error_json(StatusCode::BAD_REQUEST, "invalid limit"),
    };
    let Some(path) = ws.services.events_path.as_ref() else {
        return json_ok(
            StatusCode::OK,
            &serde_json::json!({
                "events": [],
                "last_seq": since,
            }),
        );
    };
    let events = crate::events::read_since(path, since, Some(limit));
    let last_seq = events.last().map(|record| record.seq).unwrap_or(since);
    json_ok(
        StatusCode::OK,
        &serde_json::json!({
            "events": events,
            "last_seq": last_seq,
        }),
    )
}

async fn get_events(Ws(ws): Ws, Query(params): Query<EventsQueryParams>) -> Response {
    // Validate `since` even when no event log is configured.
    let requested_since = match params.since.as_deref() {
        None | Some("") => None,
        Some(value) => match value.parse::<u64>() {
            Ok(since) => Some(since),
            Err(_) => return error_json(StatusCode::BAD_REQUEST, "invalid since"),
        },
    };
    let tail = if let Some(path) = ws.services.events_path.clone() {
        let replay_since = requested_since.unwrap_or_else(|| crate::events::last_event_seq(&path));
        Some((path, replay_since))
    } else {
        None
    };

    let (tx, rx) = mpsc::unbounded_channel::<Result<Event, Infallible>>();
    let hub = ws.hub.clone();
    let snapshot_tx = tx.clone();
    tokio::spawn(async move {
        let mut watch_stream = WatchStream::new(hub.subscribe());
        while let Some(mut snapshot) = watch_stream.next().await {
            snapshot.sent_at_ms = crate::web::snapshot::now_ms();
            if let Ok(json) = serde_json::to_string(&snapshot) {
                let event = Event::default().event("snapshot").data(json);
                if snapshot_tx.send(Ok(event)).is_err() {
                    break;
                }
            }
        }
    });

    if let Some((path, replay_since)) = tail {
        tokio::spawn(async move {
            let mut offset = 0u64;
            let mut seq_cursor = replay_since;
            let (records, next) = crate::events::read_since_from(&path, offset, seq_cursor, None);
            offset = next;
            for record in records {
                seq_cursor = seq_cursor.max(record.seq);
                if tx.send(state_change_sse_event(&record)).is_err() {
                    return;
                }
            }
            let mut interval = tokio::time::interval(Duration::from_millis(500));
            interval.tick().await;
            loop {
                // Stop polling once the client has gone away, even when no
                // new events arrive to surface the closed channel.
                if tx.is_closed() {
                    return;
                }
                let (records, next) =
                    crate::events::read_since_from(&path, offset, seq_cursor, None);
                offset = next;
                for record in records {
                    seq_cursor = seq_cursor.max(record.seq);
                    if tx.send(state_change_sse_event(&record)).is_err() {
                        return;
                    }
                }
                interval.tick().await;
            }
        });
    }

    let stream = UnboundedReceiverStream::new(rx);
    Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response()
}

#[derive(serde::Deserialize)]
struct NewTodoBody {
    title: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    external_key: Option<String>,
    #[serde(default)]
    link_url: Option<String>,
    /// Import-only (FR-563); presence of either field is a 400.
    #[serde(default)]
    external_status: Option<serde_json::Value>,
    #[serde(default)]
    external_assignee: Option<serde_json::Value>,
}

#[derive(serde::Deserialize)]
struct PatchTodoBody {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    external_key: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    link_url: Option<Option<String>>,
    /// Import-only (FR-563); presence of either field is a 400.
    #[serde(default)]
    external_status: Option<serde_json::Value>,
    #[serde(default)]
    external_assignee: Option<serde_json::Value>,
}

/// FR-563: `external_status`/`external_assignee` are set by import only; a
/// user POST/PATCH that includes either is rejected. Returns the 400 response
/// to send, or `None` when the body is fine.
fn reject_import_only_fields(
    status: &Option<serde_json::Value>,
    assignee: &Option<serde_json::Value>,
) -> Option<Response> {
    if status.is_some() {
        return Some(error_json(
            StatusCode::BAD_REQUEST,
            "external_status is set by import",
        ));
    }
    if assignee.is_some() {
        return Some(error_json(
            StatusCode::BAD_REQUEST,
            "external_assignee is set by import",
        ));
    }
    None
}

/// Distinguishes an absent field (`None`) from an explicit `null`
/// (`Some(None)`) so PATCH can clear `external_key`/`link_url` (FR-563).
fn double_option<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value: Option<String> = serde::Deserialize::deserialize(deserializer)?;
    Ok(Some(value))
}

#[derive(serde::Deserialize)]
struct RunTodoBody {
    mode: String,
    #[serde(default)]
    agent: Option<String>,
}

async fn list_todos(Ws(ws): Ws) -> Response {
    let Some(store) = todo_store(&ws) else {
        return error_json(StatusCode::SERVICE_UNAVAILABLE, "to-dos unavailable");
    };
    match store.list() {
        Ok(todos) => json_ok(StatusCode::OK, &todos),
        Err(error) => todo_error_response(error),
    }
}

#[derive(serde::Deserialize, Default)]
struct JiraIssuesQuery {
    refresh: Option<String>,
}

async fn jira_issues(Ws(ws): Ws, Query(params): Query<JiraIssuesQuery>) -> Response {
    let refresh = params
        .refresh
        .as_deref()
        .is_some_and(|value| matches!(value, "1" | "true" | "yes" | "on"));
    let Some(service) = ws.services.jira.as_ref() else {
        return json_ok(
            StatusCode::OK,
            &crate::jira::JiraIssuesResponse::not_configured(),
        );
    };
    json_ok(StatusCode::OK, &service.issues(refresh).await)
}

async fn create_todo(Ws(ws): Ws, ApiJson(body): ApiJson<NewTodoBody>) -> Response {
    let Some(store) = todo_store(&ws) else {
        return error_json(StatusCode::SERVICE_UNAVAILABLE, "to-dos unavailable");
    };
    if let Some(response) =
        reject_import_only_fields(&body.external_status, &body.external_assignee)
    {
        return response;
    }
    let new = NewTodo {
        title: body.title,
        body: body.body,
        source: TodoSource::Manual,
        source_ref: None,
    };
    match store.create_with_link(new, body.external_key, body.link_url) {
        Ok(todo) => {
            refresh_todos(&ws, &store);
            json_ok(StatusCode::CREATED, &todo)
        }
        Err(error) => todo_error_response(error),
    }
}

async fn update_todo(
    Ws(ws): Ws,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<PatchTodoBody>,
) -> Response {
    let Some(store) = todo_store(&ws) else {
        return error_json(StatusCode::SERVICE_UNAVAILABLE, "to-dos unavailable");
    };
    if let Some(response) =
        reject_import_only_fields(&body.external_status, &body.external_assignee)
    {
        return response;
    }
    let status = match body.status.as_deref() {
        None => None,
        Some("open") => Some(TodoStatus::Open),
        Some("done") => Some(TodoStatus::Done),
        Some("running") => Some(TodoStatus::Running),
        Some(_) => return error_json(StatusCode::BAD_REQUEST, "invalid status"),
    };
    let patch = TodoPatch {
        title: body.title,
        body: body.body,
        status,
        external_key: body.external_key,
        link_url: body.link_url,
    };
    match store.update(&id, patch) {
        Ok(todo) => {
            refresh_todos(&ws, &store);
            json_ok(StatusCode::OK, &todo)
        }
        Err(error) => todo_error_response(error),
    }
}

async fn delete_todo(Ws(ws): Ws, Path(id): Path<String>) -> Response {
    let Some(store) = todo_store(&ws) else {
        return error_json(StatusCode::SERVICE_UNAVAILABLE, "to-dos unavailable");
    };
    match store.delete(&id) {
        Ok(()) => {
            refresh_todos(&ws, &store);
            StatusCode::NO_CONTENT.into_response()
        }
        Err(error) => todo_error_response(error),
    }
}

async fn run_todo(
    Ws(ws): Ws,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<RunTodoBody>,
) -> Response {
    let mode = match body.mode.as_str() {
        "agent" => match body.agent {
            Some(agent) if !agent.trim().is_empty() => RunMode::Agent {
                agent: normalize_request_agent_id(&agent),
            },
            _ => return error_json(StatusCode::BAD_REQUEST, "mode agent requires an agent id"),
        },
        "graph" => RunMode::Graph,
        _ => return error_json(StatusCode::BAD_REQUEST, "invalid mode"),
    };

    // `--web` without a store could not be made runnable; report the missing
    // board (503) rather than the `serve` "requires dmuxai --web" hint.
    if ws.services.todos.is_none() && ws.services.web_attached {
        return error_json(StatusCode::SERVICE_UNAVAILABLE, "to-do board unavailable");
    }

    let Some(sender) = ws.services.commands.clone() else {
        return error_json(StatusCode::CONFLICT, "requires dmuxai --web");
    };

    let (reply, rx) = oneshot::channel();
    if sender
        .send(DashboardCommand::RunTodo {
            todo_id: id,
            mode,
            reply,
        })
        .await
        .is_err()
    {
        return error_json(StatusCode::CONFLICT, "requires dmuxai --web");
    }

    let result = match tokio::time::timeout(Duration::from_secs(10), rx).await {
        Err(_) => return error_json(StatusCode::GATEWAY_TIMEOUT, "run request timed out"),
        Ok(Err(_)) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, "internal"),
        Ok(Ok(Err(error))) => return run_error_response(error),
        Ok(Ok(Ok(todo))) => todo,
    };

    if let Some(store) = ws.services.todos.clone()
        && let Ok(todos) = store.list()
    {
        ws.hub.set_todos(todos);
    }
    json_ok(StatusCode::ACCEPTED, &result)
}

#[derive(serde::Deserialize)]
struct PromptBody {
    text: String,
    agent: Option<String>,
    mode: Option<String>,
    route: Option<String>,
    #[serde(default)]
    attachments: Vec<String>,
    /// Bot label for browser-composer classification only (OQ-4521). Any JSON
    /// value other than null or a blank string clears `interactive`. The
    /// field stays optional and is not used when parsing or dispatching the
    /// prompt text.
    #[serde(default)]
    requester: Option<serde_json::Value>,
}

fn session_command_needs_web_write(command: &SessionCommand) -> bool {
    matches!(
        command,
        SessionCommand::PlanDecision { .. }
            | SessionCommand::PlanReplan { .. }
            | SessionCommand::PlanTaskEdit { .. }
            | SessionCommand::QueueRemove { .. }
            | SessionCommand::QueueEdit { .. }
            | SessionCommand::GraphContinue
            | SessionCommand::GraphCancel
    )
}

async fn post_prompt(
    Ws(ws): Ws,
    headers: HeaderMap,
    ApiJson(body): ApiJson<PromptBody>,
) -> Response {
    let slash_wins = body.text.starts_with('/') && !body.text.starts_with("//");
    if !slash_wins
        && let Some(route) = body
            .route
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    {
        let route = route.to_ascii_lowercase();
        if matches!(route.as_str(), "plan" | "direct") && body.text.trim().is_empty() {
            return error_json(StatusCode::BAD_REQUEST, "text is required");
        }
        if !matches!(route.as_str(), "auto" | "plan" | "direct") {
            return error_json(StatusCode::BAD_REQUEST, "invalid route");
        }
    }

    if body.text.trim().is_empty() && body.attachments.is_empty() {
        return error_json(StatusCode::BAD_REQUEST, "text is required");
    }

    if let Some(ref mode) = body.mode {
        let m = mode.trim().to_ascii_lowercase();
        if !matches!(m.as_str(), "ask" | "plan" | "implement") {
            return error_json(StatusCode::BAD_REQUEST, "invalid mode");
        }
    }

    if body.attachments.len() > crate::web::attachments_api::MAX_PROMPT_ATTACHMENTS {
        return error_json(StatusCode::BAD_REQUEST, "too many attachments");
    }
    if !body.attachments.is_empty() && !ws.services.web_attached {
        return error_json(StatusCode::FORBIDDEN, "view-only: start dmuxai --web");
    }
    let mut resolved_images: Vec<std::path::PathBuf> = Vec::new();
    if !body.attachments.is_empty() {
        let workspace = ws.hub.snapshot().workspace;
        for name in &body.attachments {
            match crate::web::attachments_api::resolve_attachment(
                std::path::Path::new(&workspace),
                name,
            ) {
                Some(path) => resolved_images.push(path),
                None => return error_json(StatusCode::BAD_REQUEST, "unknown attachment"),
            }
        }
    }

    let Some(sender) = ws.services.commands.clone() else {
        return error_json(StatusCode::CONFLICT, "requires dmuxai --web");
    };

    let host_header = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    // FR-4564: only a same-origin browser composer may run `/plugin`.
    // Other prompt text ignores this flag.
    let interactive = browser_composer_prompt(&headers, host_header, body.requester.as_ref());

    let (reply, rx) = oneshot::channel();
    if sender
        .send(DashboardCommand::SubmitPrompt {
            text: body.text,
            agent: body.agent,
            mode: body.mode,
            route: body.route,
            images: resolved_images,
            allow_queue: ws.services.web_attached,
            interactive,
            reply,
        })
        .await
        .is_err()
    {
        return error_json(StatusCode::CONFLICT, "requires dmuxai --web");
    }

    let result = match tokio::time::timeout(Duration::from_secs(10), rx).await {
        Err(_) => return error_json(StatusCode::GATEWAY_TIMEOUT, "prompt accept timed out"),
        Ok(Err(_)) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, "internal"),
        Ok(Ok(Err(error))) => return run_error_response(error),
        Ok(Ok(Ok(accepted))) => accepted,
    };

    json_ok(
        StatusCode::ACCEPTED,
        &serde_json::json!({
            "accepted": true,
            "conversation_id": result.conversation_id,
            "agent": result.agent,
            "prompt_id": result.prompt_id,
            "message_id": result.message_id,
            "queued": result.queued,
        }),
    )
}

async fn post_attachment(Ws(ws): Ws, body: axum::body::Bytes) -> Response {
    if !ws.services.web_attached {
        return error_json(StatusCode::FORBIDDEN, "view-only: start dmuxai --web");
    }
    let workspace = ws.hub.snapshot().workspace;
    if workspace.is_empty() {
        return error_json(StatusCode::CONFLICT, "no workspace");
    }
    let workspace_path = std::path::Path::new(&workspace);
    match crate::web::attachments_api::save_web_attachment(workspace_path, &body) {
        Ok(saved) => json_ok(
            StatusCode::CREATED,
            &serde_json::json!({
                "name": saved.name,
                "bytes": saved.bytes,
                "mime": saved.mime,
            }),
        ),
        Err(crate::web::attachments_api::UploadError::Empty) => {
            error_json(StatusCode::BAD_REQUEST, "empty upload")
        }
        Err(crate::web::attachments_api::UploadError::TooLarge) => {
            error_json(StatusCode::PAYLOAD_TOO_LARGE, "image is larger than 10 MiB")
        }
        Err(crate::web::attachments_api::UploadError::UnsupportedType) => error_json(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "only png, jpeg, gif or webp images are allowed",
        ),
        Err(crate::web::attachments_api::UploadError::Io(_)) => {
            error_json(StatusCode::INTERNAL_SERVER_ERROR, "internal")
        }
    }
}

async fn get_attachment(Ws(ws): Ws, Path(name): Path<String>) -> Response {
    let workspace = ws.hub.snapshot().workspace;
    let workspace_path = std::path::Path::new(&workspace);
    let Some(path) = crate::web::attachments_api::resolve_attachment(workspace_path, &name) else {
        return error_json(StatusCode::NOT_FOUND, "attachment not found");
    };
    let mime =
        crate::web::attachments_api::mime_for_name(&name).unwrap_or("application/octet-stream");
    match tokio::fs::read(&path).await {
        Ok(bytes) => {
            let mut resp = (StatusCode::OK, bytes).into_response();
            let headers = resp.headers_mut();
            if let Ok(v) = axum::http::HeaderValue::from_str(mime) {
                headers.insert(axum::http::header::CONTENT_TYPE, v);
            }
            headers.insert(
                axum::http::header::CACHE_CONTROL,
                axum::http::HeaderValue::from_static("private, max-age=3600"),
            );
            headers.insert(
                axum::http::HeaderName::from_static("x-content-type-options"),
                axum::http::HeaderValue::from_static("nosniff"),
            );
            resp
        }
        Err(_) => error_json(StatusCode::INTERNAL_SERVER_ERROR, "internal"),
    }
}

async fn delete_attachment(Ws(ws): Ws, Path(name): Path<String>) -> Response {
    if !ws.services.web_attached {
        return error_json(StatusCode::FORBIDDEN, "view-only: start dmuxai --web");
    }
    let workspace = ws.hub.snapshot().workspace;
    if workspace.is_empty() {
        return error_json(StatusCode::CONFLICT, "no workspace");
    }
    let workspace_path = std::path::Path::new(&workspace);
    match crate::web::attachments_api::delete_web_attachment(workspace_path, &name) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(crate::web::attachments_api::DeleteError::InvalidName) => {
            error_json(StatusCode::BAD_REQUEST, "invalid attachment name")
        }
        Err(crate::web::attachments_api::DeleteError::NotFound) => {
            error_json(StatusCode::NOT_FOUND, "attachment not found")
        }
        Err(crate::web::attachments_api::DeleteError::Io(_)) => {
            error_json(StatusCode::INTERNAL_SERVER_ERROR, "internal")
        }
    }
}

#[derive(Debug, serde::Deserialize)]
struct WorkflowToggleBody {
    enabled: bool,
}

/// `GET /api/conversations/{id}/workflow` (SPEC-workflow-opt-in-toggle INT-001).
async fn get_conversation_workflow(
    Ws(ws): Ws,
    axum::extract::Path(conversation_id): axum::extract::Path<String>,
) -> Response {
    let target = conversation_id.trim();
    if target.is_empty() {
        return error_json(StatusCode::BAD_REQUEST, "conversation id is required");
    }
    let snapshot = ws.hub.snapshot();
    if let Some(session) = &snapshot.session {
        if session.conversation_id == target {
            return json_ok(
                StatusCode::OK,
                &serde_json::json!({
                    "conversation_id": target,
                    "workflow_enabled": session.workflow_enabled,
                }),
            );
        }
        if let Some(conv) = session.conversations.iter().find(|c| c.id == target) {
            return json_ok(
                StatusCode::OK,
                &serde_json::json!({
                    "conversation_id": target,
                    "workflow_enabled": conv.workflow_enabled,
                }),
            );
        }
    }
    error_json(
        StatusCode::NOT_FOUND,
        &format!("unknown conversation '{target}'"),
    )
}

/// `POST /api/conversations/{id}/workflow` (SPEC-workflow-opt-in-toggle FR-005, INT-001).
async fn post_conversation_workflow(
    Ws(ws): Ws,
    axum::extract::Path(conversation_id): axum::extract::Path<String>,
    ApiJson(body): ApiJson<WorkflowToggleBody>,
) -> Response {
    let target = conversation_id.trim().to_owned();
    if target.is_empty() {
        return error_json(StatusCode::BAD_REQUEST, "conversation id is required");
    }
    if !ws.services.web_attached {
        return error_json(StatusCode::FORBIDDEN, "view-only: start dmuxai --web");
    }
    let Some(sender) = ws.services.commands.clone() else {
        return error_json(StatusCode::CONFLICT, "requires dmuxai --web");
    };
    let command = SessionCommand::SetWorkflowEnabled {
        conversation_id: Some(target.clone()),
        enabled: body.enabled,
    };
    let (reply, rx) = oneshot::channel();
    if sender
        .send(DashboardCommand::Session { command, reply })
        .await
        .is_err()
    {
        return error_json(StatusCode::CONFLICT, "requires dmuxai --web");
    }
    match tokio::time::timeout(Duration::from_secs(10), rx).await {
        Err(_) => error_json(StatusCode::GATEWAY_TIMEOUT, "command timed out"),
        Ok(Err(_)) => error_json(StatusCode::INTERNAL_SERVER_ERROR, "internal"),
        Ok(Ok(Err(error))) => run_error_response(error),
        Ok(Ok(Ok(session))) => {
            let workflow_enabled = if session.conversation_id == target {
                session.workflow_enabled
            } else {
                session
                    .conversations
                    .iter()
                    .find(|c| c.id == target)
                    .map(|c| c.workflow_enabled)
                    .unwrap_or(body.enabled)
            };
            json_ok(
                StatusCode::OK,
                &serde_json::json!({
                    "ok": true,
                    "conversation_id": target,
                    "workflow_enabled": workflow_enabled,
                    "session": session,
                }),
            )
        }
    }
}

/// `POST /api/command`: picker and lifecycle actions (SPEC-dashboard-parity
/// FR-781). Answers with the updated session.
async fn post_command(Ws(ws): Ws, ApiJson(command): ApiJson<SessionCommand>) -> Response {
    if matches!(&command, SessionCommand::SetMode { .. }) {
        return error_json(
            StatusCode::BAD_REQUEST,
            "mode selection was removed; pass ask, plan, or implement on POST /api/prompt instead",
        );
    }
    if !ws.services.web_attached && session_command_needs_web_write(&command) {
        return error_json(StatusCode::FORBIDDEN, "view-only: start dmuxai --web");
    }
    let Some(sender) = ws.services.commands.clone() else {
        return error_json(StatusCode::CONFLICT, "requires dmuxai --web");
    };
    let (reply, rx) = oneshot::channel();
    if sender
        .send(DashboardCommand::Session { command, reply })
        .await
        .is_err()
    {
        return error_json(StatusCode::CONFLICT, "requires dmuxai --web");
    }
    match tokio::time::timeout(Duration::from_secs(10), rx).await {
        Err(_) => error_json(StatusCode::GATEWAY_TIMEOUT, "command timed out"),
        Ok(Err(_)) => error_json(StatusCode::INTERNAL_SERVER_ERROR, "internal"),
        Ok(Ok(Err(error))) => run_error_response(error),
        Ok(Ok(Ok(session))) => json_ok(
            StatusCode::OK,
            &serde_json::json!({ "ok": true, "session": session }),
        ),
    }
}

fn run_error_response(error: RunTodoError) -> Response {
    match error {
        RunTodoError::Busy(message) => error_json(StatusCode::CONFLICT, &message),
        RunTodoError::AlreadyRunning => {
            error_json(StatusCode::CONFLICT, "to-do is already running")
        }
        RunTodoError::Forbidden(message) => error_json(StatusCode::FORBIDDEN, &message),
        RunTodoError::UnknownAgent(message) => error_json(StatusCode::NOT_FOUND, &message),
        RunTodoError::NotFound => error_json(StatusCode::NOT_FOUND, "to-do not found"),
        RunTodoError::Missing(message) => error_json(StatusCode::NOT_FOUND, &message),
        RunTodoError::Invalid(message) => error_json(StatusCode::BAD_REQUEST, &message),
        RunTodoError::Internal(_) => error_json(StatusCode::INTERNAL_SERVER_ERROR, "internal"),
    }
}

#[derive(serde::Deserialize)]
struct ImportBody {
    server: String,
    query: String,
}

/// GET /api/mcp/servers (FR-562): redacted merged server list.
async fn list_mcp_servers(Ws(ws): Ws) -> Response {
    let Some(registry) = ws.services.mcp.clone() else {
        return error_json(StatusCode::SERVICE_UNAVAILABLE, "mcp unavailable");
    };
    json_ok(StatusCode::OK, &registry.servers_view())
}

/// POST /api/import (FR-561): import Jira/Confluence items as to-dos.
async fn import_todos(Ws(ws): Ws, ApiJson(body): ApiJson<ImportBody>) -> Response {
    let Some(registry) = ws.services.mcp.clone() else {
        return error_json(StatusCode::SERVICE_UNAVAILABLE, "mcp unavailable");
    };
    let Some(store) = todo_store(&ws) else {
        return error_json(StatusCode::SERVICE_UNAVAILABLE, "to-dos unavailable");
    };
    match registry
        .import(body.server.trim(), body.query.trim(), &store)
        .await
    {
        Ok(result) => {
            refresh_todos(&ws, &store);
            json_ok(StatusCode::OK, &result)
        }
        Err(error) => import_error_response(error),
    }
}

fn import_error_response(error: ImportError) -> Response {
    match error {
        ImportError::UnknownServer(server) => error_json(
            StatusCode::NOT_FOUND,
            &format!("unknown mcp server: {server}"),
        ),
        ImportError::WrongKind { server, kind } => error_json(
            StatusCode::BAD_REQUEST,
            &format!("mcp server {server} is kind {kind}, not jira/confluence"),
        ),
        ImportError::Invalid(message) => error_json(StatusCode::BAD_REQUEST, &message),
        ImportError::Tool { server, message } => {
            error_json(StatusCode::BAD_GATEWAY, &format!("{server}: {message}"))
        }
        ImportError::Storage(_) => error_json(StatusCode::INTERNAL_SERVER_ERROR, "internal"),
    }
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SseTicketBody {
    path: String,
}

/// FR-3871 (#367): mints a short-lived, single-use, path-bound SSE ticket.
async fn post_sse_ticket(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<SseTicketBody>,
) -> Response {
    let path = crate::web::access::normalize_guarded_path(&body.path);
    if !crate::web::access::is_sse_path(&path) {
        return error_json(StatusCode::BAD_REQUEST, "invalid sse path");
    }
    let ticket = state.access.sse_tickets.mint(path);
    json_ok(
        StatusCode::OK,
        &serde_json::json!({
            "ticket": ticket,
            "expires_in_secs": crate::web::access::SSE_TICKET_TTL_SECS,
        }),
    )
}

async fn security_and_auth_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    let host_header = match req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
    {
        Some(h) => h,
        None => return StatusCode::FORBIDDEN.into_response(),
    };

    if !host_allowed(&state.access, host_header.as_str()) {
        return StatusCode::FORBIDDEN.into_response();
    }

    let path = req.uri().path().to_owned();
    let query = req.uri().query().map(str::to_owned);
    let method = req.method().clone();
    let headers = req.headers().clone();

    if let Some(origin) = headers.get(header::ORIGIN) {
        let origin_str = match origin.to_str() {
            Ok(s) => s,
            Err(_) => return StatusCode::FORBIDDEN.into_response(),
        };
        if !origin_matches_host(origin_str, host_header.as_str()) {
            return StatusCode::FORBIDDEN.into_response();
        }
    }

    let peer = req
        .extensions()
        .get::<axum::extract::ConnectInfo<crate::web::peer_connect::PeerConnectInfo>>()
        .map(|c| &c.0);

    if is_guarded_path(&path)
        && let Err(resp) = check_guarded_request(
            &state.access,
            &method,
            &path,
            &headers,
            &host_header,
            query.as_deref(),
            peer,
        )
    {
        return resp;
    }

    next.run(req).await
}

fn is_unix_switch_supported(ws: &WorkspaceEntry) -> bool {
    ws.hub
        .switch_config()
        .and_then(|c| c.unix_supported)
        .unwrap_or(cfg!(unix))
}

fn preflight_workspace_switch(
    exe_override: Option<&std::path::Path>,
    target: &std::path::Path,
) -> Result<std::path::PathBuf, String> {
    let exe = match exe_override {
        Some(path) => path.to_path_buf(),
        None => std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?,
    };
    let meta = std::fs::metadata(&exe)
        .map_err(|_| format!("executable does not exist: {}", exe.display()))?;
    if !meta.is_file() {
        return Err(format!("executable is not a file: {}", exe.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return Err(format!("executable is not executable: {}", exe.display()));
        }
    }
    crate::workspace::validate_workspace_dir(target)
        .map_err(|e| format!("target workspace invalid: {e}"))?;
    Ok(exe)
}

#[derive(serde::Serialize)]
struct WorkspaceInfoResponse {
    current: String,
    recent: Vec<String>,
    browse_roots: Vec<String>,
    can_switch: bool,
    view_only: bool,
}

async fn get_workspace(Ws(ws): Ws) -> Response {
    let current = ws.hub.snapshot().workspace;
    let recent = crate::workspace::load_recent_workspaces();
    let browse_roots =
        crate::workspace::resolve_browse_roots_for(Some(std::path::Path::new(&current)))
            .into_iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
    let can_switch = ws.services.web_attached && is_unix_switch_supported(&ws);
    let view_only = !ws.services.web_attached;
    json_ok(
        StatusCode::OK,
        &WorkspaceInfoResponse {
            current,
            recent,
            browse_roots,
            can_switch,
            view_only,
        },
    )
}

#[derive(serde::Serialize)]
struct WorkspaceListItem {
    id: String,
    path: String,
    name: String,
    focused: bool,
    running: bool,
    restricted: bool,
}

#[derive(serde::Serialize)]
struct WorkspacesListResponse {
    max: usize,
    workspaces: Vec<WorkspaceListItem>,
}

async fn get_workspaces(axum::extract::State(state): axum::extract::State<AppState>) -> Response {
    let focused_id = state.workspaces.focused().id.clone();
    let entries = state.workspaces.entries();
    let workspaces = entries
        .into_iter()
        .map(|entry| {
            let path_buf = std::path::Path::new(&entry.path);
            let name = path_buf
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&entry.path)
                .to_owned();
            let snapshot = entry.hub.snapshot();
            let running = crate::web::directory::snapshot_is_running(&snapshot);
            WorkspaceListItem {
                id: entry.id.clone(),
                path: entry.path.clone(),
                name,
                focused: entry.id == focused_id,
                running,
                restricted: entry.restricted,
            }
        })
        .collect();

    json_ok(
        StatusCode::OK,
        &WorkspacesListResponse {
            max: state.workspaces.max_workspaces(),
            workspaces,
        },
    )
}

#[derive(serde::Deserialize, Default)]
struct WorkspaceDirsQuery {
    path: Option<String>,
    hidden: Option<String>,
}

#[derive(serde::Serialize)]
struct WorkspaceDirsResponse {
    path: String,
    parent: Option<String>,
    dirs: Vec<String>,
}

async fn get_workspace_dirs(Ws(ws): Ws, Query(params): Query<WorkspaceDirsQuery>) -> Response {
    if !ws.services.web_attached {
        return error_json(StatusCode::FORBIDDEN, "view-only: start dmuxai --web");
    }
    let current = ws.hub.snapshot().workspace;
    let roots = crate::workspace::resolve_browse_roots_for(Some(std::path::Path::new(&current)));
    let raw_path = params
        .path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            let cur = std::path::Path::new(&current);
            std::fs::canonicalize(cur)
                .ok()
                .filter(|c| roots.iter().any(|r| c.starts_with(r)))
                .map(|c| c.to_string_lossy().into_owned())
        })
        .or_else(|| roots.first().map(|p| p.to_string_lossy().into_owned()))
        .unwrap_or(current);

    if raw_path.as_bytes().contains(&0) || raw_path.len() > 4096 {
        return error_json(StatusCode::BAD_REQUEST, "invalid path");
    }
    let expanded = crate::settings::expand_home(&raw_path);
    let metadata = match std::fs::metadata(&expanded) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return error_json(StatusCode::BAD_REQUEST, "does not exist");
        }
        Err(_) => return error_json(StatusCode::BAD_REQUEST, "invalid path"),
    };
    if !metadata.is_dir() {
        return error_json(StatusCode::BAD_REQUEST, "not a directory");
    }
    let canonical = match std::fs::canonicalize(&expanded) {
        Ok(c) => c,
        Err(_) => return error_json(StatusCode::BAD_REQUEST, "invalid path"),
    };
    if let Err(denied) = crate::workspace::check_workspace_denied(&canonical) {
        return error_json(StatusCode::FORBIDDEN, &denied.to_string());
    }
    if !roots.iter().any(|root| canonical.starts_with(root)) {
        return error_json(StatusCode::FORBIDDEN, "outside browse roots");
    }

    let entries = match std::fs::read_dir(&canonical) {
        Ok(rd) => rd,
        Err(_) => return error_json(StatusCode::FORBIDDEN, "not writable"),
    };
    let show_hidden = matches!(params.hidden.as_deref(), Some("1") | Some("true"));
    let mut dirs = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.is_empty() || (!show_hidden && name.starts_with('.')) {
            continue;
        }
        let Ok(canon_child) = std::fs::canonicalize(entry.path()) else {
            continue;
        };
        if !canon_child.is_dir() {
            continue;
        }
        if !roots.iter().any(|root| canon_child.starts_with(root)) {
            continue;
        }
        if crate::workspace::check_workspace_denied(&canon_child).is_err() {
            continue;
        }
        dirs.push(name);
    }
    dirs.sort();
    dirs.dedup();
    dirs.truncate(500);

    let parent = canonical
        .parent()
        .filter(|p| {
            roots.iter().any(|root| p.starts_with(root))
                && crate::workspace::check_workspace_denied(p).is_ok()
        })
        .map(|p| p.to_string_lossy().into_owned());

    json_ok(
        StatusCode::OK,
        &WorkspaceDirsResponse {
            path: canonical.to_string_lossy().into_owned(),
            parent,
            dirs,
        },
    )
}

#[derive(serde::Deserialize)]
struct WorkspacePathBody {
    path: String,
}

async fn post_workspace_validate(
    Ws(ws): Ws,
    ApiJson(body): ApiJson<WorkspacePathBody>,
) -> Response {
    if !ws.services.web_attached {
        return error_json(StatusCode::FORBIDDEN, "view-only: start dmuxai --web");
    }
    match crate::workspace::validate_workspace_dir(std::path::Path::new(&body.path)) {
        Ok(canonical) => json_ok(
            StatusCode::OK,
            &serde_json::json!({
                "ok": true,
                "path": canonical.to_string_lossy(),
            }),
        ),
        Err(reason) => json_ok(
            StatusCode::OK,
            &serde_json::json!({
                "ok": false,
                "reason": reason.to_string(),
            }),
        ),
    }
}

/// How long `POST /api/workspace/open` waits for the new dashboard's `web.json`.
const OPEN_DISCOVERY_TIMEOUT: Duration = if cfg!(test) {
    Duration::from_secs(3)
} else {
    Duration::from_secs(20)
};

/// Start another dashboard for `path` without stopping this one (FR-876).
/// A live discovery file is reused. Otherwise the current executable is spawned
/// with `--web -C <path> --port 0` and this handler waits until that process
/// writes `<path>/.dmuxai/web.json`.
async fn post_workspace_open(Ws(ws): Ws, ApiJson(body): ApiJson<WorkspacePathBody>) -> Response {
    if !ws.services.web_attached {
        return error_json(StatusCode::FORBIDDEN, "view-only: start dmuxai --web");
    }
    let canonical = match crate::workspace::validate_workspace_dir(std::path::Path::new(&body.path))
    {
        Ok(path) => path,
        Err(reason) => return error_json(StatusCode::BAD_REQUEST, &reason.to_string()),
    };
    if let Some(url) = crate::workspace::live_dashboard_url(&canonical) {
        return json_ok(
            StatusCode::OK,
            &serde_json::json!({ "ok": true, "url": url }),
        );
    }
    let cfg = ws.hub.switch_config().unwrap_or_default();
    let exe = match cfg
        .current_exe
        .clone()
        .or_else(|| std::env::current_exe().ok())
    {
        Some(exe) if exe.is_file() => exe,
        _ => {
            return error_json(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not resolve the dmuxai executable",
            );
        }
    };
    let mut child = match crate::workspace::spawn_dashboard(&exe, &canonical) {
        Ok(child) => child,
        Err(error) => {
            return error_json(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("could not start a dashboard for this workspace: {error}"),
            );
        }
    };
    let pid = child.id();
    let deadline = std::time::Instant::now() + OPEN_DISCOVERY_TIMEOUT;
    loop {
        if let Some(discovery) = crate::web::discovery::read_discovery(&canonical)
            && discovery.pid == pid
        {
            // FR-1472: reap the child when it exits later.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            let url = crate::workspace::discovery_dashboard_url(&discovery);
            return json_ok(
                StatusCode::OK,
                &serde_json::json!({ "ok": true, "url": url }),
            );
        }
        // FR-1471: an exited child is reaped and reported at once.
        if let Ok(Some(status)) = child.try_wait() {
            return error_json(
                StatusCode::BAD_GATEWAY,
                &format!("the new dashboard exited before publishing a URL ({status})"),
            );
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            return error_json(
                StatusCode::GATEWAY_TIMEOUT,
                "the new dashboard did not publish a URL",
            );
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn post_workspace_switch(
    State(state): State<AppState>,
    Ws(ws): Ws,
    ApiJson(body): ApiJson<WorkspacePathBody>,
) -> Response {
    if !ws.services.web_attached {
        return error_json(StatusCode::FORBIDDEN, "view-only: start dmuxai --web");
    }
    let canonical = match crate::workspace::validate_workspace_dir(std::path::Path::new(&body.path))
    {
        Ok(path) => path,
        Err(reason) => return error_json(StatusCode::BAD_REQUEST, &reason.to_string()),
    };

    if let Some(opener) = state.workspaces.opener() {
        return tokio::spawn(workspace_in_process_open_task(
            state.workspaces.clone(),
            opener,
            canonical,
            true,
        ))
        .await
        .unwrap_or_else(|_| error_json(StatusCode::INTERNAL_SERVER_ERROR, "internal"));
    }

    if !is_unix_switch_supported(&ws) {
        return error_json(
            StatusCode::NOT_IMPLEMENTED,
            "workspace switch is not supported on this platform",
        );
    }

    // Run the rest in its own task: once the App has set switch-pending, the
    // flag must be committed or cancelled even if the client disconnects and
    // axum drops this handler future.
    tokio::spawn(workspace_switch_task(
        state.access.token.clone(),
        ws.clone(),
        canonical,
    ))
    .await
    .unwrap_or_else(|_| error_json(StatusCode::INTERNAL_SERVER_ERROR, "internal"))
}

/// Attach a workspace in-process without changing the active browser focus (FR-2972).
async fn post_workspace_attach(
    State(state): State<AppState>,
    Ws(ws): Ws,
    ApiJson(body): ApiJson<WorkspacePathBody>,
) -> Response {
    if !ws.services.web_attached {
        return error_json(StatusCode::FORBIDDEN, "view-only: start dmuxai --web");
    }
    let canonical = match crate::workspace::validate_workspace_dir(std::path::Path::new(&body.path))
    {
        Ok(path) => path,
        Err(reason) => return error_json(StatusCode::BAD_REQUEST, &reason.to_string()),
    };
    let Some(opener) = state.workspaces.opener() else {
        return error_json(StatusCode::CONFLICT, "requires dmuxai --web");
    };
    tokio::spawn(workspace_in_process_open_task(
        state.workspaces.clone(),
        opener,
        canonical,
        false,
    ))
    .await
    .unwrap_or_else(|_| error_json(StatusCode::INTERNAL_SERVER_ERROR, "internal"))
}

#[derive(serde::Deserialize, Default)]
struct CloseWorkspaceBody {
    #[serde(default)]
    force: bool,
}

async fn post_workspace_close(
    State(state): State<AppState>,
    Ws(ws): Ws,
    Path(id): Path<String>,
    body: Option<Json<CloseWorkspaceBody>>,
) -> Response {
    if !ws.services.web_attached {
        return error_json(StatusCode::FORBIDDEN, "view-only: start dmuxai --web");
    }
    let Some(entry) = state.workspaces.get(&id) else {
        return error_json(StatusCode::NOT_FOUND, "no such open folder");
    };
    if id == "default" {
        return error_json(StatusCode::CONFLICT, "the first folder closes with Quit");
    }
    let Some(closer) = state.workspaces.closer() else {
        return error_json(StatusCode::CONFLICT, "requires dmuxai --web");
    };
    let force = body.map(|Json(body)| body.force).unwrap_or(false);
    if !force && crate::web::directory::snapshot_is_running(&entry.hub.snapshot()) {
        return json_ok(
            StatusCode::CONFLICT,
            &serde_json::json!({
                "error": "turns are running in this folder",
                "running": true
            }),
        );
    }
    tokio::spawn(workspace_close_task(closer, id))
        .await
        .unwrap_or_else(|_| error_json(StatusCode::INTERNAL_SERVER_ERROR, "internal"))
}

/// How long `POST /api/workspaces/{id}/close` waits for the App to stop.
const CLOSE_REPLY_TIMEOUT: Duration = Duration::from_secs(15);

async fn workspace_close_task(
    closer: mpsc::Sender<crate::web::directory::CloseRequest>,
    id: String,
) -> Response {
    let (reply, rx) = oneshot::channel();
    if closer
        .send(crate::web::directory::CloseRequest {
            id: id.clone(),
            reply,
        })
        .await
        .is_err()
    {
        return error_json(StatusCode::CONFLICT, "requires dmuxai --web");
    }

    match tokio::time::timeout(CLOSE_REPLY_TIMEOUT, rx).await {
        Ok(Ok(Ok(()))) => json_ok(StatusCode::OK, &serde_json::json!({ "ok": true, "id": id })),
        Ok(Ok(Err(e))) => {
            let status =
                StatusCode::from_u16(e.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            error_json(status, &e.message)
        }
        Ok(Err(_)) => error_json(StatusCode::CONFLICT, "requires dmuxai --web"),
        Err(_) => error_json(
            StatusCode::GATEWAY_TIMEOUT,
            "the folder did not close in time",
        ),
    }
}

async fn workspace_in_process_open_task(
    workspaces: Arc<WorkspaceDirectory>,
    opener: tokio::sync::mpsc::Sender<crate::web::directory::OpenRequest>,
    canonical: std::path::PathBuf,
    focus: bool,
) -> Response {
    let key = crate::workspace::normalize_workspace_path(&canonical)
        .unwrap_or_else(|_| canonical.display().to_string());
    if let Some(entry) = workspaces.find_by_path(&key) {
        if focus {
            workspaces.set_focused(&entry.id);
        }
        return json_ok(
            StatusCode::OK,
            &serde_json::json!({
                "ok": true,
                "path": entry.path,
                "id": entry.id,
                "in_process": true,
                "opened": false
            }),
        );
    }

    let (reply, rx) = tokio::sync::oneshot::channel();
    if opener
        .send(crate::web::directory::OpenRequest {
            path: canonical,
            reply,
        })
        .await
        .is_err()
    {
        return error_json(StatusCode::CONFLICT, "requires dmuxai --web");
    }

    match tokio::time::timeout(Duration::from_secs(60), rx).await {
        Ok(Ok(Ok(entry))) => {
            if focus {
                workspaces.set_focused(&entry.id);
            }
            json_ok(
                StatusCode::OK,
                &serde_json::json!({
                    "ok": true,
                    "path": entry.path,
                    "id": entry.id,
                    "in_process": true,
                    "opened": true
                }),
            )
        }
        Ok(Ok(Err(e))) => {
            // If another concurrent attach/switch opened the same folder while we were waiting
            // on the opener channel, return the winning entry so attach prints its URL (FR-2972).
            if e.status == 409
                && let Some(entry) = workspaces.find_by_path(&key)
            {
                if focus {
                    workspaces.set_focused(&entry.id);
                }
                return json_ok(
                    StatusCode::OK,
                    &serde_json::json!({
                        "ok": true,
                        "path": entry.path,
                        "id": entry.id,
                        "in_process": true,
                        "opened": false
                    }),
                );
            }
            let status =
                StatusCode::from_u16(e.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            if let Some(code) = e.code {
                json_ok(
                    status,
                    &serde_json::json!({ "error": e.message, "code": code }),
                )
            } else {
                error_json(status, &e.message)
            }
        }
        Ok(Err(_)) => error_json(StatusCode::CONFLICT, "requires dmuxai --web"),
        Err(_) => error_json(
            StatusCode::GATEWAY_TIMEOUT,
            "the folder did not open in time",
        ),
    }
}

/// How long `POST /api/workspace/switch` waits for the App (shortened in tests).
const SWITCH_REPLY_TIMEOUT: Duration = if cfg!(test) {
    Duration::from_millis(300)
} else {
    Duration::from_secs(10)
};

async fn workspace_switch_task(
    token: Arc<String>,
    ws: Arc<WorkspaceEntry>,
    canonical: std::path::PathBuf,
) -> Response {
    let Some(sender) = ws.services.commands.clone() else {
        return error_json(StatusCode::CONFLICT, "requires dmuxai --web");
    };
    let (reply, rx) = oneshot::channel();
    if sender
        .send(DashboardCommand::SwitchWorkspace {
            path: canonical.clone(),
            reply,
        })
        .await
        .is_err()
    {
        return error_json(StatusCode::CONFLICT, "requires dmuxai --web");
    }
    match tokio::time::timeout(SWITCH_REPLY_TIMEOUT, rx).await {
        Err(_) | Ok(Err(_)) => {
            // The App may still set switch-pending after we give up; cancel so
            // prompts are not refused until restart.
            let notice = "Workspace switch failed: the app did not respond".to_owned();
            let _ = tokio::time::timeout(
                SWITCH_REPLY_TIMEOUT,
                sender.send(DashboardCommand::CancelSwitchWorkspace {
                    notice: notice.clone(),
                }),
            )
            .await;
            return error_json(StatusCode::GATEWAY_TIMEOUT, &notice);
        }
        Ok(Ok(Err(error))) => return run_error_response(error),
        Ok(Ok(Ok(()))) => {}
    }

    let _ = crate::workspace::record_recent_workspace(&canonical);
    crate::state_path::warn_write_workspace_metadata(&canonical);

    let cfg = ws.hub.switch_config().unwrap_or_default();
    match preflight_workspace_switch(cfg.current_exe.as_deref(), &canonical) {
        Err(reason) => {
            let notice = format!("Workspace switch failed: {reason}");
            let _ = sender
                .send(DashboardCommand::CancelSwitchWorkspace {
                    notice: notice.clone(),
                })
                .await;
            ws.hub.push_notice(notice.clone());
            tokio::task::yield_now().await;
            return error_json(StatusCode::INTERNAL_SERVER_ERROR, &notice);
        }
        Ok(exe) => {
            let reexec_args =
                crate::workspace::build_reexec_args(&cfg.orig_args, &canonical, cfg.bound_port);
            if let Some(exec_hook) = cfg.exec_hook {
                if let Err(err) = exec_hook(&exe, &reexec_args, &token) {
                    let msg = format_reexec_failure(&exe, &reexec_args, &err);
                    if let Some(on_err) = cfg.on_exec_error {
                        on_err(1, msg);
                    } else {
                        eprint!("{msg}");
                        std::process::exit(1);
                    }
                }
            } else {
                let canonical_for_commit = canonical.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    let _ = sender
                        .send(DashboardCommand::CommitSwitchWorkspace {
                            path: canonical_for_commit,
                        })
                        .await;
                });
            }
        }
    }

    json_ok(
        StatusCode::ACCEPTED,
        &serde_json::json!({
            "ok": true,
            "path": canonical.to_string_lossy(),
        }),
    )
}

pub fn build_router(
    hub: DashboardHub,
    token: String,
    allowed_hosts: Option<Vec<String>>,
) -> Router {
    build_router_with(hub, token, allowed_hosts, DashboardServices::default())
}

pub fn build_router_with_directory(
    workspaces: Arc<WorkspaceDirectory>,
    token: String,
    allowed_hosts: Option<Vec<String>>,
) -> Router {
    let access = WebAccess::legacy_token_required(token, allowed_hosts);
    build_router_with_directory_access(workspaces, access)
}

pub fn build_router_with_directory_access(
    workspaces: Arc<WorkspaceDirectory>,
    access: WebAccess,
) -> Router {
    let state = AppState { access, workspaces };

    Router::new()
        .route("/", get(get_index))
        .route("/assets/app.js", get(get_app_js))
        .route("/assets/memory.js", get(get_memory_js))
        .route("/assets/skills.js", get(get_skills_js))
        .route("/assets/jira-todos.js", get(get_jira_todos_js))
        .route("/assets/agent-prompts.js", get(get_agent_prompts_js))
        .route("/assets/runners.js", get(get_runners_js))
        .route("/assets/session.js", get(get_session_js))
        .route("/assets/workspace.js", get(get_workspace_js))
        .route("/assets/runs.js", get(get_runs_js))
        .route("/assets/all-projects.js", get(get_all_projects_js))
        .route("/assets/sidebar-resize.js", get(get_sidebar_resize_js))
        .route("/assets/session.css", get(get_session_css))
        .route("/assets/app.css", get(get_app_css))
        .route("/assets/favicon-idle.svg", get(get_favicon_idle))
        .route("/assets/favicon-running.svg", get(get_favicon_running))
        .route("/assets/favicon-done.svg", get(get_favicon_done))
        .route("/assets/favicon-failed.svg", get(get_favicon_failed))
        .route("/api/ping", get(get_ping))
        .route("/api/state", get(get_state))
        .route("/api/workspaces", get(get_workspaces))
        .route("/api/workspaces/{id}/close", post(post_workspace_close))
        .route("/api/workspace", get(get_workspace))
        .route("/api/workspace/dirs", get(get_workspace_dirs))
        .route("/api/workspace/validate", post(post_workspace_validate))
        .route("/api/workspace/switch", post(post_workspace_switch))
        .route("/api/workspace/attach", post(post_workspace_attach))
        .route("/api/workspace/open", post(post_workspace_open))
        .route("/api/skills", get(get_skills).post(post_skills))
        .route("/api/skills/approve", post(post_skills_approve))
        .route("/api/interviews", get(get_interviews))
        .route("/api/interviews/{id}", get(get_interview))
        .route("/api/interviews/{id}/{action}", post(post_interview_action))
        .route("/api/spec-reviews", get(get_spec_reviews))
        .route(
            "/api/spec-reviews/{review_id}",
            post(post_spec_review_decide),
        )
        .route(
            "/api/agent-prompts",
            get(get_agent_prompts).post(post_agent_prompts),
        )
        .route("/api/runners/status", get(get_runners_status))
        .route("/api/runners/enabled", post(post_runner_enabled))
        .route("/api/memory", get(get_memory))
        .route("/api/memory/save", post(post_memory_save))
        .route(
            "/api/memory/proposals/{id}/approve",
            post(post_memory_proposal_approve),
        )
        .route(
            "/api/memory/proposals/{id}/reject",
            post(post_memory_proposal_reject),
        )
        .route("/api/events", get(get_events))
        .route("/api/events/log", get(get_events_log))
        .route("/api/sse-ticket", post(post_sse_ticket))
        .route("/api/runs", get(crate::web::runs_api::list))
        .route("/api/runs/{id}", get(crate::web::runs_api::detail))
        .route("/api/runs/{id}/patch", get(crate::web::runs_api::patch))
        .route("/api/runs/{id}/stream", get(crate::web::runs_api::stream))
        .route(
            "/api/global/projects",
            get(crate::web::global_api::list_projects),
        )
        .route(
            "/api/global/projects/{repo_key}/conversations",
            get(crate::web::global_api::list_conversations),
        )
        .route(
            "/api/global/projects/{repo_key}/conversations/{id}",
            get(crate::web::global_api::conversation_detail),
        )
        .route(
            "/api/global/projects/{repo_key}/runs",
            get(crate::web::global_api::list_runs),
        )
        .route(
            "/api/global/projects/{repo_key}/runs/{run_id}",
            get(crate::web::global_api::run_detail),
        )
        .route(
            "/api/global/projects/{repo_key}/runs/{run_id}/stream",
            get(crate::web::global_api::run_stream),
        )
        .route("/assets/md-viewer.js", get(get_md_viewer_js))
        .route("/assets/board.js", get(get_board_js))
        .route("/assets/board.css", get(get_board_css))
        .route("/api/todos", get(list_todos).post(create_todo))
        .route("/api/todos/{id}", patch(update_todo).delete(delete_todo))
        .route("/api/todos/{id}/run", post(run_todo))
        .route("/api/jira/issues", get(jira_issues))
        .route("/api/mcp/servers", get(list_mcp_servers))
        .route("/api/import", post(import_todos))
        .route(
            "/api/attachments",
            post(post_attachment).layer(axum::extract::DefaultBodyLimit::max(
                crate::web::attachments_api::MAX_WEB_IMAGE_BYTES + 64 * 1024,
            )),
        )
        .route(
            "/api/attachments/{name}",
            get(get_attachment).delete(delete_attachment),
        )
        .route("/api/prompt", post(post_prompt))
        .route("/api/command", post(post_command))
        .route(
            "/api/conversations/{id}/workflow",
            get(get_conversation_workflow).post(post_conversation_workflow),
        )
        .merge(crate::web::docs_api::router(state.workspaces.clone()))
        .merge(crate::web::board_api::router(
            crate::web::board_api::board_base_from_services(&state.workspaces.focused().services),
            crate::web::board_api::state_root_from_services(&state.workspaces.focused().services),
            state.workspaces.focused().services.web_attached,
            &state.access,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            security_and_auth_middleware,
        ))
        .with_state(state)
}

pub fn build_router_with(
    hub: DashboardHub,
    token: String,
    allowed_hosts: Option<Vec<String>>,
    services: DashboardServices,
) -> Router {
    let workspaces = Arc::new(WorkspaceDirectory::single(hub, services));
    build_router_with_directory(workspaces, token, allowed_hosts)
}

/// FR-1462 warning when an explicit `--port` was taken by another process.
fn port_in_use_warning(requested: u16, actual: u16) -> String {
    format!(
        "dmuxai dashboard: port {requested} is already in use by another process; \
         using port {actual} instead (open the URL above, not :{requested})"
    )
}

pub async fn start_server(
    config: ServerConfig,
    hub: DashboardHub,
) -> std::io::Result<DashboardServer> {
    let bind_check = check_bind(config.bind, config.allow_remote)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;

    let mut warning = match bind_check {
        BindCheck::Remote { warning } => Some(warning),
        BindCheck::Loopback => None,
    };

    let bind_addr = SocketAddr::new(config.bind, config.port);
    let mut port_in_use = false;
    let listener = match tokio::net::TcpListener::bind(bind_addr).await {
        Ok(l) => l,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && config.port != 0 => {
            port_in_use = config.port != DEFAULT_PORT;
            tokio::net::TcpListener::bind(SocketAddr::new(config.bind, 0)).await?
        }
        Err(e) => return Err(e),
    };

    let addr = listener.local_addr()?;
    let port = addr.port();
    if port_in_use {
        let notice = port_in_use_warning(config.port, port);
        warning = Some(match warning {
            Some(existing) => format!("{existing}\n{notice}"),
            None => notice,
        });
    }

    let peer_source = config
        .peer_source
        .clone()
        .unwrap_or_else(shared_peer_source);
    let bind_ip = if addr.ip().is_unspecified() {
        IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
    } else {
        addr.ip()
    };
    let remote_bind =
        !crate::web::auth::bind_is_loopback_for_policy(config.bind, config.allow_remote);
    let primary_access = if remote_bind {
        WebAccess::remote(config.token.clone(), peer_source.clone())
    } else {
        WebAccess::loopback(
            config.token.clone(),
            config.token_required,
            bind_ip,
            port,
            peer_source.clone(),
        )
    };
    let wsl_access = wsl_extra_listener_access(&config, port, peer_source.clone());

    let url = dashboard_url(addr, &config.token, config.token_required);
    let mut windows_url = None;
    let mut wsl_warning = None;

    let mut switch_cfg = hub
        .switch_config()
        .unwrap_or_else(|| WorkspaceSwitchConfig {
            orig_args: std::env::args().skip(1).collect(),
            ..WorkspaceSwitchConfig::default()
        });
    switch_cfg.bound_port = Some(port);
    hub.set_switch_config(switch_cfg);
    let workspaces = Arc::new(WorkspaceDirectory::single_with_max(
        hub,
        config.services,
        config.max_workspaces,
    ));
    if let Some(opener) = config.workspace_opener {
        workspaces.set_opener(opener);
    }
    if let Some(closer) = config.workspace_closer {
        workspaces.set_closer(closer);
    }
    let loopback_router =
        build_router_with_directory_access(workspaces.clone(), primary_access.clone());
    let loopback_make = loopback_router
        .into_make_service_with_connect_info::<crate::web::peer_connect::PeerConnectInfo>();

    let wsl_listener = if let Some((wsl_ip, access)) = wsl_access {
        let wsl_addr = SocketAddr::new(wsl_ip, port);
        match tokio::net::TcpListener::bind(wsl_addr).await {
            Ok(wsl_listener) => {
                windows_url = Some(crate::web::auth::dashboard_url_plain(wsl_addr));
                let wsl_router = build_router_with_directory_access(workspaces.clone(), access);
                let wsl_make = wsl_router
                    .into_make_service_with_connect_info::<crate::web::peer_connect::PeerConnectInfo>();
                Some((wsl_listener, wsl_make))
            }
            Err(error) => {
                wsl_warning = Some(format!(
                    "warning: could not bind WSL interface address {wsl_ip}: {error}"
                ));
                None
            }
        }
    } else {
        None
    };

    if let Some(msg) = wsl_warning {
        warning = Some(match warning {
            Some(existing) => format!("{existing}\n{msg}"),
            None => msg,
        });
    }

    let waiting_alert = if config.waiting_alert_loop {
        crate::board::waiting_alert::spawn_waiting_alert_loop(&config.discovery_mode)
    } else {
        None
    };

    let handle = tokio::spawn(async move {
        if let Some((wsl_listener, wsl_make)) = wsl_listener {
            let wsl_serve = tokio::spawn(async move {
                let _ = axum::serve(wsl_listener, wsl_make).await;
            });
            let _ = tokio::join!(axum::serve(listener, loopback_make), wsl_serve,);
        } else {
            let _ = axum::serve(listener, loopback_make).await;
        }
    });

    Ok(DashboardServer {
        addr,
        url,
        windows_url,
        token_required: config.token_required,
        warning,
        workspaces,
        handle,
        waiting_alert,
    })
}

fn wsl_extra_listener_access(
    config: &ServerConfig,
    port: u16,
    peer_source: Arc<dyn LocalPeerSource>,
) -> Option<(IpAddr, WebAccess)> {
    if !config.trust_wsl_host
        || config.bind_explicit
        || !config.bind.is_loopback()
        || config.allow_remote
    {
        return None;
    }
    let wsl_ip = wsl_nat_listen_ipv4(peer_source.as_ref())?;
    let host_peer = windows_host_ipv4(peer_source.as_ref()).map(IpAddr::V4)?;
    Some((
        IpAddr::V4(wsl_ip),
        WebAccess::wsl_interface(
            config.token.clone(),
            config.token_required,
            IpAddr::V4(wsl_ip),
            port,
            Some(host_peer),
            peer_source,
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::commands::PlanDecisionAction;
    use http_body_util::BodyExt;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tower::ServiceExt;

    use crate::graph::{GraphEdge, GraphNodeStatus, GraphRunPhase, NodeRole, PlannerCalls};
    use crate::mcp::config::{ResolvedMcpServer, ServerKind, ToolNames, Transport};
    use crate::todo::{Todo, TodoStore};
    use crate::web::auth::generate_token;
    use crate::web::commands::PromptAccepted;
    use crate::web::snapshot::{
        AgentView, GraphCounts, GraphView, NodeDetail, NodeView, SnapshotSource,
    };

    fn parse_sse_revisions(buf_str: &str) -> Vec<u64> {
        let mut revs = Vec::new();
        for line in buf_str.lines() {
            if let Some(json_str) = line.strip_prefix("data:") {
                let json_str = json_str.trim();
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(json_str)
                    && let Some(rev) = val.get("revision").and_then(|r| r.as_u64())
                {
                    revs.push(rev);
                }
            }
        }
        revs
    }

    #[test]
    fn graph_commands_need_web_write() {
        assert!(session_command_needs_web_write(
            &SessionCommand::GraphContinue
        ));
        assert!(session_command_needs_web_write(
            &SessionCommand::GraphCancel
        ));
    }

    fn source_item<'a>(src: &'a str, signature: &str) -> &'a str {
        let start = src
            .find(signature)
            .unwrap_or_else(|| panic!("missing {signature}"));
        let rest = &src[start..];
        let markers = [
            "\nasync fn ",
            "\nfn ",
            "\nstruct ",
            "\nenum ",
            "\nimpl ",
            "\ntrait ",
        ];
        let end = markers
            .iter()
            .filter_map(|marker| rest[1..].find(marker).map(|index| index + 1))
            .min()
            .unwrap_or(rest.len());
        &rest[..end]
    }

    // TC-4572 / FR-4572: default start_server does not scan; only --web opts in.
    #[tokio::test]
    async fn tc_4572_default_start_server_does_not_spawn_waiting_alert_loop() {
        let config = ServerConfig::for_tests(
            IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            0,
            "tok".to_owned(),
            DashboardServices::default(),
        );
        assert_eq!(config.discovery_mode, "web");
        assert!(!config.waiting_alert_loop);
        let server = start_server(config, test_hub()).await.unwrap();
        assert!(!server.waiting_alert_loop_started());
        server.abort();
    }

    // TC-4572 / FR-4572: the real web launch enables the loop; serve does not.
    #[tokio::test]
    async fn tc_4572_web_launch_opt_in_spawns_waiting_alert_loop() {
        let main = include_str!("../main.rs");
        let web = source_item(main, "async fn attach_web_dashboard");
        let serve = source_item(main, "async fn run_serve");
        assert!(
            web.contains("enable_waiting_alert_loop()"),
            "dmuxai --web must opt in"
        );
        assert!(
            !serve.contains("enable_waiting_alert_loop()"),
            "serve must not opt in"
        );

        let mut config = ServerConfig::for_tests(
            IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            0,
            "tok".to_owned(),
            DashboardServices::default(),
        );
        config.enable_waiting_alert_loop();
        let server = start_server(config, test_hub()).await.unwrap();
        assert!(server.waiting_alert_loop_started());

        let mut serve_config = ServerConfig::for_tests(
            IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            0,
            "tok".to_owned(),
            DashboardServices::default(),
        );
        serve_config.discovery_mode = "serve".to_owned();
        serve_config.enable_waiting_alert_loop();
        let serve_server = start_server(serve_config, test_hub()).await.unwrap();
        assert!(!serve_server.waiting_alert_loop_started());
        server.abort();
        serve_server.abort();
    }

    // TC-2960 / FR-2960 (listener plan from mocked /proc data, no bind)
    #[test]
    fn tc_2960_wsl_extra_listener_access_from_mocked_nat_source() {
        use crate::web::local_peer::{LocalPeerSource, windows_host_ipv4, wsl_nat_listen_ipv4};

        #[derive(Clone, Default)]
        struct MockNat {
            tcp: Option<String>,
            version: Option<String>,
            wslinfo: Option<String>,
            route: Option<String>,
            iface_ip: Option<std::net::Ipv4Addr>,
        }

        impl LocalPeerSource for MockNat {
            fn proc_version(&self) -> Option<String> {
                self.version.clone()
            }
            fn wsl_distro_name(&self) -> Option<String> {
                None
            }
            fn wslinfo_networking_mode(&self) -> Option<String> {
                self.wslinfo.clone()
            }
            fn proc_net_route(&self) -> Option<String> {
                self.route.clone()
            }
            fn default_route_interface_ip(&self) -> Option<std::net::Ipv4Addr> {
                self.iface_ip
            }
            fn proc_net_tcp(&self) -> Option<String> {
                self.tcp.clone()
            }
            fn proc_net_tcp6(&self) -> Option<String> {
                None
            }
        }

        let mock = Arc::new(MockNat {
            version: Some("microsoft WSL2".to_owned()),
            wslinfo: Some("nat".to_owned()),
            route: Some(
                "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\n\
                 eth0\t00000000\t010011AC\t0003\t0\t0\t0\t00000000\t0\t0\t0\n"
                    .to_owned(),
            ),
            iface_ip: Some(std::net::Ipv4Addr::new(172, 24, 64, 5)),
            ..Default::default()
        });
        let wsl_ip = wsl_nat_listen_ipv4(mock.as_ref()).expect("nat listen ip");
        let host = windows_host_ipv4(mock.as_ref()).expect("windows host");
        let config = ServerConfig {
            bind: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            port: 7420,
            allow_remote: false,
            bind_explicit: false,
            token: "tok".to_owned(),
            token_required: false,
            trust_wsl_host: true,
            discovery_mode: "web".to_owned(),
            waiting_alert_loop: false,
            max_workspaces: crate::web::directory::DEFAULT_MAX_WORKSPACES,
            peer_source: Some(mock.clone()),
            services: DashboardServices::default(),
            workspace_opener: None,
            workspace_closer: None,
        };
        let extra = wsl_extra_listener_access(&config, 7420, mock);
        let (listen_ip, access) = extra.expect("extra listener in nat mode");
        assert_eq!(listen_ip, IpAddr::V4(wsl_ip));
        assert_eq!(access.wsl_host_peer, Some(IpAddr::V4(host)));
        assert!(
            access
                .allowed_hosts
                .iter()
                .any(|h| h.contains("172.24.64.5"))
        );

        // Also bind the extra WSL listener via start_server using 127.0.0.2.
        let bind_mock = Arc::new(MockNat {
            version: Some("microsoft WSL2".to_owned()),
            wslinfo: Some("nat".to_owned()),
            route: Some(
                "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\n\
                 eth0\t00000000\t010011AC\t0003\t0\t0\t0\t00000000\t0\t0\t0\n"
                    .to_owned(),
            ),
            iface_ip: Some(std::net::Ipv4Addr::new(127, 0, 0, 2)),
            ..Default::default()
        });
        let bind_config = ServerConfig {
            bind: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            port: 0,
            allow_remote: false,
            bind_explicit: false,
            token: "tok".to_owned(),
            token_required: false,
            trust_wsl_host: true,
            discovery_mode: "web".to_owned(),
            waiting_alert_loop: false,
            max_workspaces: crate::web::directory::DEFAULT_MAX_WORKSPACES,
            peer_source: Some(bind_mock),
            services: DashboardServices::default(),
            workspace_opener: None,
            workspace_closer: None,
        };
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let server = start_server(bind_config, test_hub()).await.unwrap();
            if let Some(win_url) = server.windows_url.as_deref() {
                let authority = win_url
                    .strip_prefix("http://")
                    .unwrap()
                    .trim_end_matches('/');
                let mut stream = tokio::net::TcpStream::connect(authority).await.unwrap();
                let req = format!(
                    "GET /api/state HTTP/1.1\r\nHost: {authority}\r\nX-Dmuxai-Client: 1\r\nConnection: close\r\n\r\n"
                );
                stream.write_all(req.as_bytes()).await.unwrap();
                let mut resp = String::new();
                stream.read_to_string(&mut resp).await.unwrap();
                assert!(
                    resp.starts_with("HTTP/1.1 401"),
                    "unexpected WSL listener response: {resp}"
                );
            }
            server.handle.abort();
        });
    }

    // TC-2950 / FR-2950
    #[tokio::test]
    async fn tc_2950_loopback_api_without_token_is_accepted_and_wrong_token_rejected() {
        let hub = DashboardHub::new(SnapshotSource::Tui, "/test".to_string());
        let token = "test-token-secret-12345".to_string();
        let access = WebAccess::loopback(
            token.clone(),
            false,
            IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            7420,
            crate::web::local_peer::shared_peer_source(),
        );
        let router = build_router_with_directory_access(
            Arc::new(WorkspaceDirectory::single(hub, Default::default())),
            access,
        );

        let req_no_token = axum::http::Request::builder()
            .uri("/api/state")
            .header("Host", "localhost:7420")
            .header("x-dmuxai-client", "1")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.clone().oneshot(req_no_token).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let req_wrong = axum::http::Request::builder()
            .uri("/api/state")
            .header("Host", "localhost:7420")
            .header("Authorization", "Bearer wrong-token")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.oneshot(req_wrong).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    // TC-522: api_requires_token
    #[tokio::test]
    async fn tc_522_api_requires_token() {
        let hub = DashboardHub::new(SnapshotSource::Tui, "/test".to_string());
        let token = "test-token-secret-12345".to_string();
        let allowed = Some(vec!["localhost:7420".to_string()]);
        let router = build_router(hub, token.clone(), allowed);

        // 1. GET /api/state without token -> 401
        let req_no_token = axum::http::Request::builder()
            .uri("/api/state")
            .header("Host", "localhost:7420")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.clone().oneshot(req_no_token).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let body = String::from_utf8_lossy(&bytes);
        assert!(!body.contains("revision"));
        assert!(body.contains("unauthorized"));

        // 2. GET /api/state with wrong Bearer token -> 401
        let req_wrong_token = axum::http::Request::builder()
            .uri("/api/state")
            .header("Host", "localhost:7420")
            .header("Authorization", "Bearer wrong-token")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.clone().oneshot(req_wrong_token).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let body = String::from_utf8_lossy(&bytes);
        assert!(!body.contains("revision"));

        // 3. GET /api/state with valid Bearer token -> 200
        let req_bearer = axum::http::Request::builder()
            .uri("/api/state")
            .header("Host", "localhost:7420")
            .header("Authorization", format!("Bearer {token}"))
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.clone().oneshot(req_bearer).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get(axum::http::header::CACHE_CONTROL)
                .unwrap(),
            "no-store"
        );
        assert_eq!(
            resp.headers().get("x-content-type-options").unwrap(),
            "nosniff"
        );
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let body = String::from_utf8_lossy(&bytes);
        assert!(body.contains(r#""schema":"dmuxai.dashboard/v1""#));

        // 4. GET /api/state with valid ?token= -> 200
        let req_query = axum::http::Request::builder()
            .uri(format!("/api/state?token={token}"))
            .header("Host", "localhost:7420")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.clone().oneshot(req_query).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get(axum::http::header::CACHE_CONTROL)
                .unwrap(),
            "no-store"
        );
        assert_eq!(
            resp.headers().get("x-content-type-options").unwrap(),
            "nosniff"
        );
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let body = String::from_utf8_lossy(&bytes);
        assert!(body.contains(r#""schema":"dmuxai.dashboard/v1""#));

        // 5. GET /api/state with token followed by 256 'a' -> 401
        let long_token = format!("{}{}", token, "a".repeat(256));
        let req_long = axum::http::Request::builder()
            .uri(format!("/api/state?token={long_token}"))
            .header("Host", "localhost:7420")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.clone().oneshot(req_long).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // 6. GET /api/state with empty ?token= -> 401
        let req_empty_token = axum::http::Request::builder()
            .uri("/api/state?token=")
            .header("Host", "localhost:7420")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.clone().oneshot(req_empty_token).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // 7. GET /api/state with BEARER <token> (case-insensitive scheme) -> 200
        let req_bearer_caps = axum::http::Request::builder()
            .uri("/api/state")
            .header("Host", "localhost:7420")
            .header("Authorization", format!("BEARER {token}"))
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.clone().oneshot(req_bearer_caps).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        // 8. Negative test: //api/state without token -> != 200 and no "revision"
        let req_double_slash = axum::http::Request::builder()
            .uri("//api/state")
            .header("Host", "localhost:7420")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.clone().oneshot(req_double_slash).await.unwrap();
        assert_ne!(resp.status(), StatusCode::OK);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let body = String::from_utf8_lossy(&bytes);
        assert!(!body.contains("revision"));

        // 9. Negative test: /api/../api/state without token -> != 200 and no "revision"
        let req_dotdot = axum::http::Request::builder()
            .uri("/api/../api/state")
            .header("Host", "localhost:7420")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.oneshot(req_dotdot).await.unwrap();
        assert_ne!(resp.status(), StatusCode::OK);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let body = String::from_utf8_lossy(&bytes);
        assert!(!body.contains("revision"));
    }

    // TC-523: foreign_origin_and_host_are_rejected
    #[tokio::test]
    async fn tc_523_foreign_origin_and_host_are_rejected() {
        let hub = DashboardHub::new(SnapshotSource::Tui, "/test".to_string());
        let token = "tok".to_string();
        let allowed = Some(vec![
            "127.0.0.1:7420".to_string(),
            "localhost:7420".to_string(),
        ]);
        let router = build_router(hub, token, allowed);

        // 1. Origin http://evil.example -> 403
        let req_bad_origin = axum::http::Request::builder()
            .uri("/")
            .header("Host", "127.0.0.1:7420")
            .header("Origin", "http://evil.example")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.clone().oneshot(req_bad_origin).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        // 2. Host evil.example:7420 -> 403
        let req_bad_host = axum::http::Request::builder()
            .uri("/")
            .header("Host", "evil.example:7420")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.clone().oneshot(req_bad_host).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        // 3. Origin http://localhost:7420 with matching Host -> 200
        let req_good = axum::http::Request::builder()
            .uri("/")
            .header("Host", "localhost:7420")
            .header("Origin", "http://localhost:7420")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.oneshot(req_good).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    // TC-527: sse_streams_initial_and_updated_snapshots
    #[tokio::test]
    async fn tc_527_sse_streams_initial_and_updated_snapshots() {
        let hub = DashboardHub::new(SnapshotSource::Tui, "/workspace".to_string());
        let token = generate_token();
        let config = ServerConfig::for_tests(
            "127.0.0.1".parse().unwrap(),
            0,
            token.clone(),
            DashboardServices::default(),
        );

        let server = start_server(config, hub.clone()).await.unwrap();

        let mut stream = tokio::net::TcpStream::connect(server.addr).await.unwrap();
        let req = format!(
            "GET /api/events HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {token}\r\nAccept: text/event-stream\r\n\r\n",
            server.addr
        );
        stream.write_all(req.as_bytes()).await.unwrap();

        let mut buf = Vec::new();
        let mut temp_buf = [0u8; 1024];

        // Read initial snapshot event within 5s
        let initial_read = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let n = stream.read(&mut temp_buf).await.unwrap();
                if n == 0 {
                    panic!("stream closed prematurely");
                }
                buf.extend_from_slice(&temp_buf[..n]);
                let s = String::from_utf8_lossy(&buf);
                if s.contains("text/event-stream")
                    && s.contains("event: snapshot")
                    && parse_sse_revisions(&s).contains(&0)
                {
                    break;
                }
            }
        })
        .await;
        assert!(
            initial_read.is_ok(),
            "timed out waiting for initial snapshot event"
        );

        // Now publish a change
        let test_graph = GraphView {
            id: "run-sse-1".to_string(),
            phase: GraphRunPhase::Active,
            orchestrator_model: "gpt-4o".to_string(),
            user_prompt: "sse test".to_string(),
            current_nodes: vec!["n1".to_string()],
            waiting_gate_node: None,
            counts: GraphCounts {
                pending: 0,
                ready: 0,
                running: 1,
                waiting_gate: 0,
                completed: 0,
                failed: 0,
                skipped: 0,
            },
            layers: 1,
            nodes: vec![NodeView {
                id: "n1".to_string(),
                role: NodeRole::Implement,
                job: "sse job".to_string(),
                runner: "codex".to_string(),
                model_id: "m".to_string(),
                status: GraphNodeStatus::Running,
                attempt: 1,
                started_at_ms: None,
                finished_at_ms: None,
                elapsed_ms: None,
                deps: Vec::new(),
                layout: None,
                detail: NodeDetail::default(),
                rev_change: None,
                task: None,
            }],
            edges: vec![GraphEdge {
                from: "a".to_string(),
                to: "b".to_string(),
            }],
            triage: None,
            approval: None,
            plan_history: Vec::new(),
            tasks: Vec::new(),
            planner_calls: PlannerCalls::default(),
            planner_io: Vec::new(),
            turns: Vec::new(),
            earlier_turns: 0,
            follow_up: Vec::new(),
        };
        hub.publish(Vec::new(), Some(test_graph), None);

        // Read updated snapshot event within 5s
        let update_read = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let n = stream.read(&mut temp_buf).await.unwrap();
                if n == 0 {
                    panic!("stream closed prematurely");
                }
                buf.extend_from_slice(&temp_buf[..n]);
                let s = String::from_utf8_lossy(&buf);
                if parse_sse_revisions(&s).contains(&1) {
                    break;
                }
            }
        })
        .await;
        assert!(
            update_read.is_ok(),
            "timed out waiting for updated snapshot event"
        );

        let s = String::from_utf8_lossy(&buf);
        let revs = parse_sse_revisions(&s);
        assert!(revs.contains(&0));
        assert!(revs.contains(&1));

        // Test server abort
        server.abort();
    }

    // ---- slice B test helpers -------------------------------------------

    fn test_hub() -> DashboardHub {
        DashboardHub::new(SnapshotSource::Tui, "/workspace".to_string())
    }

    fn allowed_localhost() -> Option<Vec<String>> {
        Some(vec!["localhost:7420".to_string()])
    }

    fn json_request(
        method: &str,
        uri: &str,
        token: &str,
        body: &str,
    ) -> axum::http::Request<axum::body::Body> {
        axum::http::Request::builder()
            .method(method)
            .uri(uri)
            .header("Host", "localhost:7420")
            .header("Origin", "http://localhost:7420")
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .body(axum::body::Body::from(body.to_owned()))
            .unwrap()
    }

    /// `json_request` plus the human browser headers of FR-3762 / FR-3138.
    fn human_json_request(
        method: &str,
        uri: &str,
        token: &str,
        body: &str,
    ) -> axum::http::Request<axum::body::Body> {
        let mut req = json_request(method, uri, token, body);
        let headers = req.headers_mut();
        headers.insert("Sec-Fetch-Site", "same-origin".parse().unwrap());
        headers.insert("Sec-Fetch-Mode", "cors".parse().unwrap());
        headers.insert("X-Dmuxai-Human", "1".parse().unwrap());
        req
    }

    struct TestEnvRestore {
        saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    }

    impl TestEnvRestore {
        fn capture(keys: &[&'static str]) -> Self {
            Self {
                saved: keys
                    .iter()
                    .map(|&key| (key, std::env::var_os(key)))
                    .collect(),
            }
        }
    }

    impl Drop for TestEnvRestore {
        fn drop(&mut self) {
            for (key, value) in self.saved.drain(..) {
                // SAFETY: callers hold crate::state_path::test_env_lock().
                unsafe {
                    match value {
                        Some(value) => std::env::set_var(key, value),
                        None => std::env::remove_var(key),
                    }
                }
            }
        }
    }

    fn write_test_executable(dir: &std::path::Path, name: &str, body: &str) -> std::path::PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    async fn read_body(response: Response) -> String {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn revision_of(body: &str) -> Option<u64> {
        serde_json::from_str::<serde_json::Value>(body)
            .ok()
            .and_then(|value| value.get("revision").and_then(|r| r.as_u64()))
    }

    fn test_todo() -> Todo {
        Todo {
            id: "abc".to_owned(),
            title: "run me".to_owned(),
            body: String::new(),
            status: TodoStatus::Running,
            source: TodoSource::Manual,
            source_ref: None,
            external_key: None,
            link_url: None,
            external_status: None,
            external_assignee: None,
            run_kind: Some("agent".to_owned()),
            run_ref: Some("codex".to_owned()),
            last_error: None,
            created_at_ms: 0,
            updated_at_ms: 0,
        }
    }

    fn spawn_reply(outcome: Result<Todo, RunTodoError>) -> mpsc::Sender<DashboardCommand> {
        let (tx, mut rx) = mpsc::channel(16);
        tokio::spawn(async move {
            while let Some(command) = rx.recv().await {
                if let DashboardCommand::RunTodo { reply, .. } = command {
                    let _ = reply.send(outcome.clone());
                }
            }
        });
        tx
    }

    fn spawn_recording_reply(
        outcome: Result<Todo, RunTodoError>,
        seen: Arc<std::sync::Mutex<Vec<RunMode>>>,
    ) -> mpsc::Sender<DashboardCommand> {
        let (tx, mut rx) = mpsc::channel(16);
        tokio::spawn(async move {
            while let Some(command) = rx.recv().await {
                if let DashboardCommand::RunTodo { mode, reply, .. } = command {
                    seen.lock().unwrap().push(mode);
                    let _ = reply.send(outcome.clone());
                }
            }
        });
        tx
    }

    fn spawn_prompt_reply(
        outcome: Result<PromptAccepted, RunTodoError>,
    ) -> mpsc::Sender<DashboardCommand> {
        let (tx, mut rx) = mpsc::channel(16);
        tokio::spawn(async move {
            while let Some(command) = rx.recv().await {
                if let DashboardCommand::SubmitPrompt { reply, .. } = command {
                    let _ = reply.send(outcome.clone());
                }
            }
        });
        tx
    }

    fn spawn_session_reply(
        outcome: Result<crate::web::SessionView, RunTodoError>,
    ) -> (
        mpsc::Sender<DashboardCommand>,
        Arc<std::sync::Mutex<Vec<SessionCommand>>>,
    ) {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_task = Arc::clone(&seen);
        let (tx, mut rx) = mpsc::channel(16);
        tokio::spawn(async move {
            while let Some(command) = rx.recv().await {
                if let DashboardCommand::Session { command, reply } = command {
                    seen_task.lock().unwrap().push(command);
                    let _ = reply.send(outcome.clone());
                }
            }
        });
        (tx, seen)
    }

    // TC-783 (FR-781): `POST /api/command` parses every action, maps App
    // refusals to HTTP statuses, needs the token and answers 409 in `serve`.
    #[tokio::test]
    async fn command_route_contract() {
        let token = "command-token-123".to_string();
        let session = crate::web::SessionView {
            conversation_id: "conv-1".to_owned(),
            selected_agent: "codex".to_owned(),
            ..crate::web::SessionView::default()
        };
        let router_with = |commands: mpsc::Sender<DashboardCommand>| {
            build_router_with(
                test_hub(),
                token.clone(),
                allowed_localhost(),
                DashboardServices {
                    commands: Some(commands),
                    web_attached: true,
                    ..DashboardServices::default()
                },
            )
        };

        let (tx, seen) = spawn_session_reply(Ok(session));
        let router = router_with(tx);
        let bodies = [
            r#"{"command":"select_agent","agent":"agy"}"#,
            r#"{"command":"load_models","agent":"codex"}"#,
            r#"{"command":"select_model","agent":"codex","model":"m1"}"#,
            r#"{"command":"set_effort","effort":"high"}"#,
            r#"{"command":"cancel","agent":"codex"}"#,
            r#"{"command":"new_conversation","title":"T"}"#,
            r#"{"command":"load_conversation","id":"conv-1"}"#,
            r#"{"command":"share","target":"cursor"}"#,
            r#"{"command":"status"}"#,
            r#"{"command":"toggle_details"}"#,
            r#"{"command":"quit"}"#,
        ];
        for body in bodies {
            let resp = router
                .clone()
                .oneshot(json_request("POST", "/api/command", &token, body))
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK, "{body}");
            let json: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
            assert_eq!(json["ok"], true);
            assert_eq!(json["session"]["conversation_id"], "conv-1");
        }
        assert_eq!(seen.lock().unwrap().len(), bodies.len());

        let set_mode = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/command",
                &token,
                r#"{"command":"set_mode","mode":"plan"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(set_mode.status(), StatusCode::BAD_REQUEST);

        for body in [
            r#"{"command":"warp"}"#,
            r#"{"command":"select_agent"}"#,
            r#"not json"#,
        ] {
            let resp = router
                .clone()
                .oneshot(json_request("POST", "/api/command", &token, body))
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{body}");
        }

        for (error, status) in [
            (
                RunTodoError::Forbidden("no".to_owned()),
                StatusCode::FORBIDDEN,
            ),
            (
                RunTodoError::UnknownAgent("x".to_owned()),
                StatusCode::NOT_FOUND,
            ),
            (RunTodoError::Missing("x".to_owned()), StatusCode::NOT_FOUND),
            (RunTodoError::Busy("busy".to_owned()), StatusCode::CONFLICT),
            (
                RunTodoError::Invalid("bad".to_owned()),
                StatusCode::BAD_REQUEST,
            ),
        ] {
            let (tx, _seen) = spawn_session_reply(Err(error));
            let resp = router_with(tx)
                .oneshot(json_request(
                    "POST",
                    "/api/command",
                    &token,
                    r#"{"command":"status"}"#,
                ))
                .await
                .unwrap();
            assert_eq!(resp.status(), status);
        }

        let (tx, _seen) = spawn_session_reply(Err(RunTodoError::NotFound));
        let resp = router_with(tx)
            .oneshot(json_request(
                "POST",
                "/api/command",
                "wrong-token",
                r#"{"command":"status"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        let serve_router = build_router_with(
            test_hub(),
            token.clone(),
            allowed_localhost(),
            DashboardServices::default(),
        );
        let resp = serve_router
            .oneshot(json_request(
                "POST",
                "/api/command",
                &token,
                r#"{"command":"status"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
    }

    struct PlanApprovalDouble {
        plan_id: String,
        revision: u32,
        decided: bool,
    }

    fn spawn_plan_decision_double(
        plan_id: String,
        revision: u32,
    ) -> mpsc::Sender<DashboardCommand> {
        let state = Arc::new(std::sync::Mutex::new(PlanApprovalDouble {
            plan_id,
            revision,
            decided: false,
        }));
        let (tx, mut rx) = mpsc::channel(16);
        tokio::spawn(async move {
            let session = crate::web::SessionView {
                conversation_id: "conv-plan".to_owned(),
                selected_agent: "codex".to_owned(),
                ..crate::web::SessionView::default()
            };
            while let Some(command) = rx.recv().await {
                if let DashboardCommand::Session { command, reply } = command {
                    let result = match command {
                        SessionCommand::PlanDecision {
                            plan_id,
                            revision,
                            decision,
                            feedback,
                        } => {
                            let mut guard = state.lock().unwrap();
                            if plan_id != guard.plan_id {
                                Err(RunTodoError::Busy(
                                    "Plan id does not match the awaiting run.".to_owned(),
                                ))
                            } else if revision != guard.revision {
                                Err(RunTodoError::Busy(
                                    "That revision is no longer current; refresh the approval panel."
                                        .to_owned(),
                                ))
                            } else if matches!(decision, PlanDecisionAction::Edit)
                                && feedback
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|value| !value.is_empty())
                                    .is_none()
                            {
                                Err(RunTodoError::Invalid(
                                    "Usage: /graph edit <feedback>".to_owned(),
                                ))
                            } else if guard.decided {
                                Err(RunTodoError::Busy(
                                    "A plan decision was already applied for this revision."
                                        .to_owned(),
                                ))
                            } else {
                                guard.decided = true;
                                Ok(session.clone())
                            }
                        }
                        other => Err(RunTodoError::Invalid(format!(
                            "unexpected session command: {other:?}"
                        ))),
                    };
                    let _ = reply.send(result);
                }
            }
        });
        tx
    }

    // TC-1830 (FR-1830): plan_decision approve returns 200 + session view.
    #[tokio::test]
    async fn tc_1830_plan_decision_approve_returns_session_view() {
        let token = "plan-decision-token".to_string();
        let plan_id = "plan-abc".to_string();
        let revision = 2_u32;
        let tx = spawn_plan_decision_double(plan_id.clone(), revision);
        let router = build_router_with(
            test_hub(),
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                commands: Some(tx),
                web_attached: true,
                ..DashboardServices::default()
            },
        );
        let approve_body = serde_json::json!({
            "command": "plan_decision",
            "plan_id": plan_id,
            "revision": revision,
            "decision": "approve"
        });
        let resp = router
            .oneshot(json_request(
                "POST",
                "/api/command",
                &token,
                &approve_body.to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        assert_eq!(json["session"]["conversation_id"], "conv-plan");
    }

    // TC-959 (UX-932) / TC-1830 (FR-1830): `plan_decision` HTTP mapping with an awaiting-approval double.
    #[tokio::test]
    async fn tc_959_plan_decision_command_contract() {
        let token = "plan-decision-token".to_string();
        let plan_id = "plan-abc".to_string();
        let revision = 2_u32;
        let router_with = |commands: mpsc::Sender<DashboardCommand>| {
            build_router_with(
                test_hub(),
                token.clone(),
                allowed_localhost(),
                DashboardServices {
                    commands: Some(commands),
                    web_attached: true,
                    ..DashboardServices::default()
                },
            )
        };

        let router = router_with(spawn_plan_decision_double(plan_id.clone(), revision));
        let approve_body = serde_json::json!({
            "command": "plan_decision",
            "plan_id": plan_id,
            "revision": revision,
            "decision": "approve"
        });
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/command",
                &token,
                &approve_body.to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        assert_eq!(json["session"]["conversation_id"], "conv-plan");

        let router = router_with(spawn_plan_decision_double(plan_id.clone(), revision));
        let edit_body = serde_json::json!({
            "command": "plan_decision",
            "plan_id": plan_id,
            "revision": revision,
            "decision": "edit"
        });
        let resp = router
            .oneshot(json_request(
                "POST",
                "/api/command",
                &token,
                &edit_body.to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(read_body(resp).await.contains("Usage: /graph edit"));

        let tx = spawn_plan_decision_double(plan_id.clone(), revision);
        let router = router_with(tx);
        let reject_body = serde_json::json!({
            "command": "plan_decision",
            "plan_id": plan_id,
            "revision": revision,
            "decision": "reject"
        });
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/command",
                &token,
                &reject_body.to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = router
            .oneshot(json_request(
                "POST",
                "/api/command",
                &token,
                &reject_body.to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        assert!(read_body(resp).await.contains("already applied"));

        let router = router_with(spawn_plan_decision_double(plan_id.clone(), revision));
        let wrong_plan = serde_json::json!({
            "command": "plan_decision",
            "plan_id": "other-plan",
            "revision": revision,
            "decision": "approve"
        });
        let resp = router
            .oneshot(json_request(
                "POST",
                "/api/command",
                &token,
                &wrong_plan.to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        assert!(read_body(resp).await.contains("Plan id does not match"));

        let router = router_with(spawn_plan_decision_double(plan_id.clone(), revision));
        let stale_rev = serde_json::json!({
            "command": "plan_decision",
            "plan_id": plan_id,
            "revision": revision - 1,
            "decision": "approve"
        });
        let resp = router
            .oneshot(json_request(
                "POST",
                "/api/command",
                &token,
                &stale_rev.to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        assert!(read_body(resp).await.contains("no longer current"));

        let view_router = build_router_with(
            test_hub(),
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                commands: Some(spawn_plan_decision_double(plan_id.clone(), revision)),
                web_attached: false,
                ..DashboardServices::default()
            },
        );
        let resp = view_router
            .oneshot(json_request(
                "POST",
                "/api/command",
                &token,
                &approve_body.to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert!(read_body(resp).await.contains("view-only"));
    }

    // Follow-up queue: a view-only dashboard cannot queue (the prompt is
    // sent with allow_queue off) and cannot remove or edit queued items.
    #[tokio::test]
    async fn view_only_dashboard_cannot_queue_followups() {
        let token = generate_token();
        for attached in [true, false] {
            let (tx, mut rx) = mpsc::channel(4);
            let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
            let seen_by_app = seen.clone();
            tokio::spawn(async move {
                while let Some(command) = rx.recv().await {
                    match command {
                        DashboardCommand::SubmitPrompt {
                            allow_queue, reply, ..
                        } => {
                            seen_by_app.lock().unwrap().push(allow_queue);
                            let _ = reply.send(if allow_queue {
                                Ok(PromptAccepted {
                                    conversation_id: "c".to_owned(),
                                    agent: "cursor".to_owned(),
                                    prompt_id: Some(7),
                                    message_id: None,
                                    queued: true,
                                })
                            } else {
                                Err(RunTodoError::Busy("agent 'cursor' is busy".to_owned()))
                            });
                        }
                        DashboardCommand::Session { reply, .. } => {
                            let _ = reply.send(Ok(crate::web::SessionView::default()));
                        }
                        _ => {}
                    }
                }
            });
            let router = build_router_with(
                test_hub(),
                token.clone(),
                allowed_localhost(),
                DashboardServices {
                    commands: Some(tx),
                    web_attached: attached,
                    ..DashboardServices::default()
                },
            );
            let resp = router
                .clone()
                .oneshot(json_request(
                    "POST",
                    "/api/prompt",
                    &token,
                    r#"{"text":"next step"}"#,
                ))
                .await
                .unwrap();
            if attached {
                assert_eq!(resp.status(), StatusCode::ACCEPTED);
                let body: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
                assert_eq!(body["queued"], true);
                assert_eq!(body["prompt_id"], 7);
            } else {
                assert_eq!(resp.status(), StatusCode::CONFLICT);
            }
            assert_eq!(*seen.lock().unwrap(), vec![attached]);
            for command in [
                r#"{"command":"queue_remove","id":7}"#,
                r#"{"command":"queue_edit","id":7,"text":"x"}"#,
            ] {
                let resp = router
                    .clone()
                    .oneshot(json_request("POST", "/api/command", &token, command))
                    .await
                    .unwrap();
                if attached {
                    assert_eq!(resp.status(), StatusCode::OK, "{command}");
                } else {
                    assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{command}");
                }
            }
        }
    }

    fn spawn_plan_gate_session_double() -> (
        mpsc::Sender<DashboardCommand>,
        Arc<std::sync::Mutex<Vec<SessionCommand>>>,
    ) {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_task = Arc::clone(&seen);
        let (tx, mut rx) = mpsc::channel(16);
        tokio::spawn(async move {
            let session = crate::web::SessionView {
                conversation_id: "conv-gate".to_owned(),
                selected_agent: "codex".to_owned(),
                ..crate::web::SessionView::default()
            };
            while let Some(command) = rx.recv().await {
                if let DashboardCommand::Session { command, reply } = command {
                    seen_task.lock().unwrap().push(command.clone());
                    let result = match command {
                        SessionCommand::PlanReplan { note } => {
                            if note.as_deref() == Some("refuse") {
                                Err(RunTodoError::Busy(
                                    "Replan needs a multi-step run".to_owned(),
                                ))
                            } else {
                                Ok(session.clone())
                            }
                        }
                        SessionCommand::PlanTaskEdit { action, .. } => {
                            if action == "rename" {
                                Ok(session.clone())
                            } else {
                                Err(RunTodoError::Busy(
                                    "Task edit refused: unknown task 'missing'".to_owned(),
                                ))
                            }
                        }
                        SessionCommand::PlanDecision {
                            decision, feedback, ..
                        } => {
                            if matches!(decision, PlanDecisionAction::Edit)
                                && feedback
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|value| !value.is_empty())
                                    .is_none()
                            {
                                Err(RunTodoError::Invalid(
                                    "Usage: /graph edit <feedback>".to_owned(),
                                ))
                            } else {
                                Ok(session.clone())
                            }
                        }
                        other => Err(RunTodoError::Invalid(format!(
                            "unexpected session command: {other:?}"
                        ))),
                    };
                    let _ = reply.send(result);
                }
            }
        });
        (tx, seen)
    }

    #[tokio::test]
    async fn plan_replan_and_task_edit_commands() {
        let token = "plan-gate-cmd-token".to_string();
        let (tx, seen) = spawn_plan_gate_session_double();
        let router = build_router_with(
            test_hub(),
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                commands: Some(tx),
                web_attached: true,
                ..DashboardServices::default()
            },
        );

        let replan_ok = r#"{"command":"plan_replan","note":"tighten deps"}"#;
        let resp = router
            .clone()
            .oneshot(json_request("POST", "/api/command", &token, replan_ok))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let replan_fail = r#"{"command":"plan_replan","note":"refuse"}"#;
        let resp = router
            .clone()
            .oneshot(json_request("POST", "/api/command", &token, replan_fail))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        assert!(read_body(resp).await.contains("multi-step"));

        let task_ok =
            r#"{"command":"plan_task_edit","action":"rename","task_id":"task-1","title":"New"}"#;
        let resp = router
            .clone()
            .oneshot(json_request("POST", "/api/command", &token, task_ok))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let task_bad = r#"{"command":"plan_task_edit","action":"delete"}"#;
        let resp = router
            .clone()
            .oneshot(json_request("POST", "/api/command", &token, task_bad))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        let task_conflict =
            r#"{"command":"plan_task_edit","action":"merge","task_id":"task-1","from":"task-2"}"#;
        let resp = router
            .oneshot(json_request("POST", "/api/command", &token, task_conflict))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        assert!(read_body(resp).await.contains("Task edit refused"));

        let commands = seen.lock().unwrap();
        assert!(
            commands
                .iter()
                .any(|cmd| matches!(cmd, SessionCommand::PlanReplan { .. }))
        );
        assert!(
            commands
                .iter()
                .any(|cmd| matches!(cmd, SessionCommand::PlanTaskEdit { .. }))
        );
    }

    // TC-541 / FR-541: CRUD routes and the snapshot reflect every mutation.
    #[tokio::test]
    async fn tc_541_todo_routes_crud_and_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(TodoStore::open(&dir.path().join("conversations.sqlite3")).unwrap());
        let hub = test_hub();
        let token = "todo-token-123".to_string();
        let services = DashboardServices {
            todos: Some(store.clone()),
            commands: None,
            mcp: None,
            web_attached: false,
            events_path: None,
            memory: None,
            docs: None,
            jira: None,
            trust_env: None,
            board_base: None,
        };
        let router = build_router_with(hub.clone(), token.clone(), allowed_localhost(), services);

        // POST create -> 201 and the snapshot gains the to-do with a higher revision.
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/todos",
                &token,
                r#"{"title":"buy milk","body":"2%"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        let created = read_body(resp).await;
        let created_json: serde_json::Value = serde_json::from_str(&created).unwrap();
        let id = created_json["id"].as_str().unwrap().to_owned();
        assert_eq!(created_json["status"], "open");
        assert_eq!(created_json["source"], "manual");

        let state = read_body(
            router
                .clone()
                .oneshot(json_request("GET", "/api/state", &token, ""))
                .await
                .unwrap(),
        )
        .await;
        let state_json: serde_json::Value = serde_json::from_str(&state).unwrap();
        assert_eq!(state_json["todos"].as_array().unwrap().len(), 1);
        assert_eq!(state_json["todos"][0]["title"], "buy milk");
        let rev_after_create = revision_of(&state).unwrap();
        assert!(rev_after_create >= 1);

        // GET list -> 200.
        let resp = router
            .clone()
            .oneshot(json_request("GET", "/api/todos", &token, ""))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let list = read_body(resp).await;
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&list)
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );

        // PATCH title -> 200.
        let resp = router
            .clone()
            .oneshot(json_request(
                "PATCH",
                &format!("/api/todos/{id}"),
                &token,
                r#"{"title":"buy oat milk"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let patched = read_body(resp).await;
        assert!(patched.contains("buy oat milk"));

        // PATCH body -> 200.
        let resp = router
            .clone()
            .oneshot(json_request(
                "PATCH",
                &format!("/api/todos/{id}"),
                &token,
                r#"{"body":"shelf 3"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(read_body(resp).await.contains("shelf 3"));

        // PATCH status done -> 200 and snapshot revision increased.
        let resp = router
            .clone()
            .oneshot(json_request(
                "PATCH",
                &format!("/api/todos/{id}"),
                &token,
                r#"{"status":"done"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(read_body(resp).await.contains("\"done\""));

        let state = read_body(
            router
                .clone()
                .oneshot(json_request("GET", "/api/state", &token, ""))
                .await
                .unwrap(),
        )
        .await;
        assert!(revision_of(&state).unwrap() > rev_after_create);
        assert!(state.contains("buy oat milk"));

        // DELETE -> 204, then the list is empty.
        let resp = router
            .clone()
            .oneshot(json_request(
                "DELETE",
                &format!("/api/todos/{id}"),
                &token,
                "",
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);

        let resp = router
            .oneshot(json_request("GET", "/api/todos", &token, ""))
            .await
            .unwrap();
        let list = read_body(resp).await;
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&list)
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            0
        );
        assert!(store.list().unwrap().is_empty());
    }

    // TC-544 / FR-541: invalid and unauthorized requests get the exact codes.
    #[tokio::test]
    async fn tc_544_todo_routes_reject_invalid_requests() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(TodoStore::open(&dir.path().join("conversations.sqlite3")).unwrap());
        let token = "todo-token-123".to_string();
        let services = DashboardServices {
            todos: Some(store),
            commands: None,
            mcp: None,
            web_attached: false,
            events_path: None,
            memory: None,
            docs: None,
            jira: None,
            trust_env: None,
            board_base: None,
        };
        let router = build_router_with(test_hub(), token.clone(), allowed_localhost(), services);

        // empty title -> 400
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/todos",
                &token,
                r#"{"title":"   "}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        // 201-character title -> 400
        let long_title = "x".repeat(201);
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/todos",
                &token,
                &format!(r#"{{"title":"{long_title}"}}"#),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        // non-JSON content type -> 415
        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/api/todos")
            .header("Host", "localhost:7420")
            .header("Origin", "http://localhost:7420")
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "text/plain")
            .body(axum::body::Body::from(r#"{"title":"ok"}"#))
            .unwrap();
        let resp = router.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

        // body over axum's default limit -> 413 request too large
        let oversized = "x".repeat(3 * 1024 * 1024);
        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/api/todos")
            .header("Host", "localhost:7420")
            .header("Origin", "http://localhost:7420")
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .body(axum::body::Body::from(format!(
                r#"{{"title":"{oversized}"}}"#
            )))
            .unwrap();
        let resp = router.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert!(read_body(resp).await.contains("request too large"));

        // unknown id -> 404
        let resp = router
            .clone()
            .oneshot(json_request(
                "PATCH",
                "/api/todos/does-not-exist",
                &token,
                r#"{"title":"x"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);

        // status "running" -> 400 (create one first for a valid id)
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/todos",
                &token,
                r#"{"title":"valid"}"#,
            ))
            .await
            .unwrap();
        let id = serde_json::from_str::<serde_json::Value>(&read_body(resp).await).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let resp = router
            .clone()
            .oneshot(json_request(
                "PATCH",
                &format!("/api/todos/{id}"),
                &token,
                r#"{"status":"running"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        // missing token -> 401
        let req = axum::http::Request::builder()
            .method("GET")
            .uri("/api/todos")
            .header("Host", "localhost:7420")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // foreign Origin with a valid token is rejected (CSRF parity with main).
        let req = axum::http::Request::builder()
            .method("GET")
            .uri("/api/todos")
            .header("Host", "localhost:7420")
            .header("Origin", "http://evil.example")
            .header("Authorization", format!("Bearer {token}"))
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    // TC-570 / FR-563: link fields validate on POST/PATCH (400), round-trip in
    // the API and snapshot, and PATCH null clears them.
    #[tokio::test]
    async fn todo_routes_validate_links() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(TodoStore::open(&dir.path().join("conversations.sqlite3")).unwrap());
        let token = "todo-token-123".to_string();
        let router = build_router_with(
            test_hub(),
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                events_path: None,
                todos: Some(store.clone()),
                commands: None,
                mcp: None,
                web_attached: false,
                memory: None,
                docs: None,
                jira: None,
                trust_env: None,
                board_base: None,
            },
        );

        // Valid key + link -> 201 with both fields echoed.
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/todos",
                &token,
                r#"{"title":"linked","external_key":"PROJ-123","link_url":"https://example.invalid/browse/PROJ-123"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        let created: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        let id = created["id"].as_str().unwrap().to_owned();
        assert_eq!(created["external_key"], "PROJ-123");
        assert_eq!(
            created["link_url"],
            "https://example.invalid/browse/PROJ-123"
        );

        // Key without a link or base URL -> key kept, link null.
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/todos",
                &token,
                r#"{"title":"key only","external_key":"PROJ-9"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        let key_only: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        assert_eq!(key_only["external_key"], "PROJ-9");
        assert!(key_only["link_url"].is_null());

        // Invalid links and keys -> 400.
        for body in [
            r#"{"title":"x","link_url":"javascript:alert(1)"}"#,
            r#"{"title":"x","link_url":"/relative/path"}"#,
            r#"{"title":"x","external_key":"123"}"#,
            r#"{"title":"x","external_key":"PROJ"}"#,
        ] {
            let resp = router
                .clone()
                .oneshot(json_request("POST", "/api/todos", &token, body))
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "body: {body}");
        }

        // FR-563: import-only status/assignee cannot be user-set.
        for (body, expected) in [
            (
                r#"{"title":"x","external_status":"Done"}"#,
                "external_status is set by import",
            ),
            (
                r#"{"title":"x","external_assignee":"Demo User"}"#,
                "external_assignee is set by import",
            ),
        ] {
            let resp = router
                .clone()
                .oneshot(json_request("POST", "/api/todos", &token, body))
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "body: {body}");
            assert_eq!(
                read_body(resp).await,
                format!("{{\"error\":\"{expected}\"}}")
            );
        }
        let overlong = format!(
            r#"{{"title":"x","link_url":"https://example.invalid/{}"}}"#,
            "a".repeat(2048)
        );
        let resp = router
            .clone()
            .oneshot(json_request("POST", "/api/todos", &token, &overlong))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        // PATCH a browse URL onto a key-less to-do -> the key is extracted.
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/todos",
                &token,
                r#"{"title":"unkeyed"}"#,
            ))
            .await
            .unwrap();
        let unkeyed_id = serde_json::from_str::<serde_json::Value>(&read_body(resp).await).unwrap()
            ["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let resp = router
            .clone()
            .oneshot(json_request(
                "PATCH",
                &format!("/api/todos/{unkeyed_id}"),
                &token,
                r#"{"link_url":"https://example.atlassian.net/browse/PROJ-456"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let patched: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        assert_eq!(patched["external_key"], "PROJ-456");
        assert_eq!(
            patched["link_url"],
            "https://example.atlassian.net/browse/PROJ-456"
        );

        // PATCH null clears a field.
        let resp = router
            .clone()
            .oneshot(json_request(
                "PATCH",
                &format!("/api/todos/{id}"),
                &token,
                r#"{"external_key":null,"link_url":null}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let cleared: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        assert!(cleared["external_key"].is_null());
        assert!(cleared["link_url"].is_null());

        // The snapshot carries the fields too.
        let state = read_body(
            router
                .oneshot(json_request("GET", "/api/state", &token, ""))
                .await
                .unwrap(),
        )
        .await;
        assert!(state.contains("PROJ-9"));
    }

    // TC-545 / FR-542: running a to-do needs the --web command channel.
    #[tokio::test]
    async fn tc_545_todo_run_requires_web_mode() {
        let token = "todo-token-123".to_string();

        // No command channel (`dmuxai serve`) -> 409 with the web-mode hint.
        let serve_router = build_router_with(
            test_hub(),
            token.clone(),
            allowed_localhost(),
            DashboardServices::default(),
        );
        let resp = serve_router
            .oneshot(json_request(
                "POST",
                "/api/todos/abc/run",
                &token,
                r#"{"mode":"graph"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        assert!(read_body(resp).await.contains("requires dmuxai --web"));

        // A channel whose receiver replies Busy -> 409.
        let busy_router = build_router_with(
            test_hub(),
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                todos: None,
                commands: Some(spawn_reply(Err(RunTodoError::Busy(
                    "agent busy".to_owned(),
                )))),
                mcp: None,
                web_attached: false,
                events_path: None,
                memory: None,
                docs: None,
                jira: None,
                trust_env: None,
                board_base: None,
            },
        );
        let resp = busy_router
            .oneshot(json_request(
                "POST",
                "/api/todos/abc/run",
                &token,
                r#"{"mode":"agent","agent":"codex"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);

        // A successful reply -> 202 with the running to-do.
        let ok_router = build_router_with(
            test_hub(),
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                todos: None,
                commands: Some(spawn_reply(Ok(test_todo()))),
                mcp: None,
                web_attached: false,
                events_path: None,
                memory: None,
                docs: None,
                jira: None,
                trust_env: None,
                board_base: None,
            },
        );
        let resp = ok_router
            .oneshot(json_request(
                "POST",
                "/api/todos/abc/run",
                &token,
                r#"{"mode":"graph"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        assert!(read_body(resp).await.contains("\"running\""));
    }

    // TC-545 / FR-542: a `--web` server whose store failed to open answers 503
    // "to-do board unavailable" instead of the `serve` 409 hint.
    #[tokio::test]
    async fn todo_run_web_without_store_is_503() {
        let token = "todo-token-123".to_string();
        let router = build_router_with(
            test_hub(),
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                todos: None,
                commands: None,
                mcp: None,
                web_attached: true,
                events_path: None,
                memory: None,
                docs: None,
                jira: None,
                trust_env: None,
                board_base: None,
            },
        );
        let resp = router
            .oneshot(json_request(
                "POST",
                "/api/todos/abc/run",
                &token,
                r#"{"mode":"graph"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(read_body(resp).await.contains("to-do board unavailable"));
    }

    // TC-545 / FR-542: the agent id is trimmed before it is forwarded.
    #[tokio::test]
    async fn todo_run_trims_agent_id() {
        let token = "todo-token-123".to_string();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let router = build_router_with(
            test_hub(),
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                todos: None,
                commands: Some(spawn_recording_reply(Ok(test_todo()), seen.clone())),
                mcp: None,
                web_attached: false,
                events_path: None,
                memory: None,
                docs: None,
                jira: None,
                trust_env: None,
                board_base: None,
            },
        );
        let resp = router
            .oneshot(json_request(
                "POST",
                "/api/todos/abc/run",
                &token,
                r#"{"mode":"agent","agent":"  codex  "}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        let modes = seen.lock().unwrap();
        assert_eq!(modes.len(), 1);
        match &modes[0] {
            RunMode::Agent { agent } => assert_eq!(agent, "codex"),
            other => panic!("expected agent mode, got {other:?}"),
        }
    }

    struct TodoPlanGateDouble {
        store: Arc<TodoStore>,
        awaiting: Option<(String, u32, String)>,
        agent_skipped_judge: bool,
    }

    fn spawn_todo_plan_gate_double(store: Arc<TodoStore>) -> mpsc::Sender<DashboardCommand> {
        let state = Arc::new(std::sync::Mutex::new(TodoPlanGateDouble {
            store,
            awaiting: None,
            agent_skipped_judge: false,
        }));
        let (tx, mut rx) = mpsc::channel(16);
        tokio::spawn(async move {
            let session = crate::web::SessionView {
                conversation_id: "conv-todo".to_owned(),
                selected_agent: "codex".to_owned(),
                ..crate::web::SessionView::default()
            };
            while let Some(command) = rx.recv().await {
                match command {
                    DashboardCommand::RunTodo {
                        todo_id,
                        mode,
                        reply,
                    } => {
                        let mut guard = state.lock().unwrap();
                        let result = match mode {
                            RunMode::Graph => {
                                let plan_id = format!("plan-{todo_id}");
                                guard.awaiting = Some((plan_id.clone(), 1, todo_id.clone()));
                                guard
                                    .store
                                    .mark_running(&todo_id, "graph", &plan_id)
                                    .map_err(|_| RunTodoError::NotFound)
                            }
                            RunMode::Agent { agent } => {
                                guard.agent_skipped_judge = true;
                                guard
                                    .store
                                    .mark_running(&todo_id, "agent", &agent)
                                    .map_err(|_| RunTodoError::NotFound)
                            }
                        };
                        let _ = reply.send(result);
                    }
                    DashboardCommand::Session {
                        command:
                            SessionCommand::PlanDecision {
                                plan_id,
                                revision,
                                decision,
                                ..
                            },
                        reply,
                    } => {
                        let mut guard = state.lock().unwrap();
                        let result = match &guard.awaiting {
                            Some((expected_plan, expected_rev, todo_id))
                                if *expected_plan == plan_id && *expected_rev == revision =>
                            {
                                if matches!(decision, PlanDecisionAction::Reject) {
                                    let todo_id = todo_id.clone();
                                    guard.awaiting = None;
                                    match guard.store.finish_run(
                                        &todo_id,
                                        false,
                                        Some("plan rejected".to_owned()),
                                    ) {
                                        Ok(_) => Ok(session.clone()),
                                        Err(_) => Err(RunTodoError::NotFound),
                                    }
                                } else {
                                    Err(RunTodoError::Busy("unexpected decision".to_owned()))
                                }
                            }
                            _ => Err(RunTodoError::Busy("not awaiting approval".to_owned())),
                        };
                        let _ = reply.send(result);
                    }
                    _ => {}
                }
            }
        });
        tx
    }

    // TC-954 (FR-947) / TC-1831 (FR-1831): graph to-do waits for plan approval; reject reopens the to-do.
    #[tokio::test]
    async fn tc_1831_todo_graph_run_waits_for_plan_approval() {
        let token = "todo-plan-gate-token".to_string();
        let temp_dir = tempfile::tempdir().unwrap();
        let store = Arc::new(TodoStore::open(&temp_dir.path().join("todos.db")).unwrap());
        let todo = store
            .create(crate::todo::NewTodo {
                title: "feature".to_owned(),
                body: String::new(),
                source: crate::todo::TodoSource::Manual,
                source_ref: None,
            })
            .unwrap();
        let commands = spawn_todo_plan_gate_double(store.clone());
        let router = build_router_with(
            test_hub(),
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                todos: Some(store.clone()),
                commands: Some(commands),
                web_attached: true,
                ..DashboardServices::default()
            },
        );

        let run_resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                &format!("/api/todos/{}/run", todo.id),
                &token,
                r#"{"mode":"graph"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(run_resp.status(), StatusCode::ACCEPTED);

        let reject_body = serde_json::json!({
            "command": "plan_decision",
            "plan_id": format!("plan-{}", todo.id),
            "revision": 1,
            "decision": "reject"
        });
        let reject_resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/command",
                &token,
                &reject_body.to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(reject_resp.status(), StatusCode::OK);

        let reopened = store.get(&todo.id).unwrap();
        assert_eq!(reopened.status, TodoStatus::Open);
        assert_eq!(reopened.last_error.as_deref(), Some("plan rejected"));

        let todo_agent = store
            .create(crate::todo::NewTodo {
                title: "direct".to_owned(),
                body: String::new(),
                source: crate::todo::TodoSource::Manual,
                source_ref: None,
            })
            .unwrap();
        let agent_resp = router
            .oneshot(json_request(
                "POST",
                &format!("/api/todos/{}/run", todo_agent.id),
                &token,
                r#"{"mode":"agent","agent":"codex"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(agent_resp.status(), StatusCode::ACCEPTED);
        let running = store.get(&todo_agent.id).unwrap();
        assert_eq!(running.run_kind.as_deref(), Some("agent"));
    }

    // TC-1650 / FR-1650: GET /api/state exposes turn.awaiting_approval.
    #[tokio::test]
    async fn tc_1650_state_includes_turn_awaiting_approval() {
        use crate::web::snapshot::TurnView;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let hub = test_hub();
        hub.publish(
            Vec::new(),
            None,
            Some(TurnView {
                state: "awaiting_approval".to_owned(),
                conversation_id: "conv-1".to_owned(),
                graph_id: Some("plan-1".to_owned()),
                since_ms: 42,
            }),
        );
        let token = "test-token-turn".to_string();
        let router = build_router(hub, token.clone(), allowed_localhost());
        let req = axum::http::Request::builder()
            .uri("/api/state")
            .header("Host", "localhost:7420")
            .header("Authorization", format!("Bearer {token}"))
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["turn"]["state"], "awaiting_approval");
        assert_eq!(json["turn"]["conversation_id"], "conv-1");
        assert_eq!(json["turn"]["graph_id"], "plan-1");
        assert_eq!(json["turn"]["since_ms"], 42);
    }

    // TC-766 / FR-765: prompt route contract
    #[tokio::test]
    async fn tc_766_prompt_route_contract() {
        let token = "test-token-123".to_string();
        let accepted = PromptAccepted {
            conversation_id: "conv-1".to_string(),
            agent: "codex".to_string(),
            prompt_id: None,
            message_id: None,
            queued: false,
        };
        let router = build_router_with(
            test_hub(),
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                mcp: None,
                todos: None,
                commands: Some(spawn_prompt_reply(Ok(accepted))),
                web_attached: false,
                events_path: None,
                memory: None,
                docs: None,
                jira: None,
                trust_env: None,
                board_base: None,
            },
        );

        // 1. 202 with a spawned reply double
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/prompt",
                &token,
                r#"{"text":"hello world","agent":"codex","mode":"ask"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        let body = read_body(resp).await;
        let val: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(val["accepted"], true);
        assert_eq!(val["conversation_id"], "conv-1");
        assert_eq!(val["agent"], "codex");

        // 2. 400 empty text
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/prompt",
                &token,
                r#"{"text":"   "}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(read_body(resp).await.contains("text is required"));

        // 3. 400 bad mode
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/prompt",
                &token,
                r#"{"text":"hello","mode":"badmode"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(read_body(resp).await.contains("invalid mode"));

        // 4. 409 without sender
        let serve_router = build_router_with(
            test_hub(),
            token.clone(),
            allowed_localhost(),
            DashboardServices::default(),
        );
        let resp = serve_router
            .oneshot(json_request(
                "POST",
                "/api/prompt",
                &token,
                r#"{"text":"hello"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        assert!(read_body(resp).await.contains("requires dmuxai --web"));

        // 5. 401 without token
        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/api/prompt")
            .header("Host", "localhost:7420")
            .header("Content-Type", "application/json")
            .body(axum::body::Body::from(r#"{"text":"hello"}"#))
            .unwrap();
        let resp = router.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // 6. foreign Origin with a valid bearer token is rejected
        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/api/prompt")
            .header("Host", "localhost:7420")
            .header("Origin", "http://evil.example")
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .body(axum::body::Body::from(r#"{"text":"hello"}"#))
            .unwrap();
        let resp = router.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        // UX-933: optional `route` (auto | plan | direct), slash wins, empty/unknown → 400
        let (tx, seen) = spawn_prompt_route_capture();
        let route_router = build_router_with(
            test_hub(),
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                commands: Some(tx),
                web_attached: true,
                ..DashboardServices::default()
            },
        );

        let resp = route_router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/prompt",
                &token,
                r#"{"text":"hello","route":"auto"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        assert_eq!(
            seen.lock().unwrap()[0],
            ("hello".to_owned(), Some("auto".to_owned()))
        );

        let resp = route_router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/prompt",
                &token,
                r#"{"text":"do work","route":"plan"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        assert_eq!(
            seen.lock().unwrap().last().map(|row| row.0.as_str()),
            Some("do work")
        );

        let resp = route_router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/prompt",
                &token,
                r#"{"text":"skip triage","route":"direct"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        assert_eq!(
            seen.lock().unwrap().last().map(|row| row.0.as_str()),
            Some("skip triage")
        );

        let resp = route_router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/prompt",
                &token,
                r#"{"text":"/direct inline","route":"plan"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        assert_eq!(
            seen.lock().unwrap().last().map(|row| row.0.as_str()),
            Some("/direct inline")
        );

        let resp = route_router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/prompt",
                &token,
                r#"{"text":"   ","route":"plan"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        let resp = route_router
            .oneshot(json_request(
                "POST",
                "/api/prompt",
                &token,
                r#"{"text":"hello","route":"warp"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(read_body(resp).await.contains("invalid route"));
    }

    fn tc_4564_prompt_request(
        token: &str,
        body: &str,
        extra: &[(&str, &str)],
    ) -> axum::http::Request<axum::body::Body> {
        let mut builder = axum::http::Request::builder()
            .method("POST")
            .uri("/api/prompt")
            .header("Host", "localhost:7420")
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .header("X-Dmuxai-Client", "1");
        for (name, value) in extra {
            builder = builder.header(*name, *value);
        }
        builder
            .body(axum::body::Body::from(body.to_owned()))
            .unwrap()
    }

    // TC-4564 / FR-4564 / OQ-4521: header classification on POST /api/prompt.
    // The interactive-only message is asserted in the app test
    // `tc_4564_non_browser_plugin_refused`; this test checks the flag that
    // causes it, using the in-process router (no browser).
    #[tokio::test]
    async fn tc_4564_prompt_browser_composer() {
        let token = "tc4564-token".to_string();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_task = Arc::clone(&seen);
        let (tx, mut rx) = mpsc::channel(8);
        tokio::spawn(async move {
            while let Some(command) = rx.recv().await {
                if let DashboardCommand::SubmitPrompt {
                    text,
                    interactive,
                    reply,
                    ..
                } = command
                {
                    seen_task.lock().unwrap().push((text, interactive));
                    let _ = reply.send(Ok(PromptAccepted {
                        conversation_id: "c".to_owned(),
                        agent: "codex".to_owned(),
                        prompt_id: None,
                        message_id: None,
                        queued: false,
                    }));
                }
            }
        });
        let router = build_router_with(
            test_hub(),
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                commands: Some(tx),
                web_attached: true,
                ..DashboardServices::default()
            },
        );
        let browser = [
            ("Origin", "http://localhost:7420"),
            ("Sec-Fetch-Site", "same-origin"),
        ];

        let resp = router
            .clone()
            .oneshot(tc_4564_prompt_request(
                &token,
                r#"{"text":"/plugin list"}"#,
                &[],
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            [("/plugin list".to_owned(), false)]
        );

        let resp = router
            .clone()
            .oneshot(tc_4564_prompt_request(&token, r#"{"text":"hello"}"#, &[]))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        assert!(!seen.lock().unwrap().last().unwrap().1);

        let resp = router
            .clone()
            .oneshot(tc_4564_prompt_request(
                &token,
                r#"{"text":"/plugin list"}"#,
                &browser,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        assert!(seen.lock().unwrap().last().unwrap().1);

        let resp = router
            .clone()
            .oneshot(tc_4564_prompt_request(
                &token,
                r#"{"text":"/plugin list","requester":"bot"}"#,
                &browser,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        assert!(!seen.lock().unwrap().last().unwrap().1);

        // TC-4564 / FR-4564: non-string JSON counts; null and a blank string do not.
        for (body, interactive) in [
            (r#"{"text":"/plugin list","requester":true}"#, false),
            (r#"{"text":"/plugin list","requester":5}"#, false),
            (r#"{"text":"/plugin list","requester":{}}"#, false),
            (r#"{"text":"/plugin list","requester":[]}"#, false),
            (r#"{"text":"/plugin list","requester":null}"#, true),
            (r#"{"text":"/plugin list","requester":""}"#, true),
            (r#"{"text":"/plugin list","requester":"   "}"#, true),
        ] {
            let resp = router
                .clone()
                .oneshot(tc_4564_prompt_request(&token, body, &browser))
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::ACCEPTED, "{body}");
            let got = seen
                .lock()
                .unwrap()
                .last()
                .map(|row| (row.0.clone(), row.1));
            assert_eq!(
                got,
                Some(("/plugin list".to_owned(), interactive)),
                "{body}"
            );
        }

        let mut tagged = browser.to_vec();
        tagged.push(("X-Dmuxai-Requester", "grok"));
        let resp = router
            .clone()
            .oneshot(tc_4564_prompt_request(
                &token,
                r#"{"text":"/plugin list"}"#,
                &tagged,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        assert!(!seen.lock().unwrap().last().unwrap().1);

        let cross = [
            ("Origin", "http://localhost:7420"),
            ("Sec-Fetch-Site", "cross-site"),
        ];
        let resp = router
            .clone()
            .oneshot(tc_4564_prompt_request(
                &token,
                r#"{"text":"/plugin trust x"}"#,
                &cross,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        assert_eq!(
            seen.lock()
                .unwrap()
                .last()
                .map(|row| (row.0.as_str(), row.1)),
            Some(("/plugin trust x", false))
        );

        let resp = router
            .oneshot(tc_4564_prompt_request(
                &token,
                r#"{"text":"/plugin trust x"}"#,
                &browser,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        assert_eq!(
            seen.lock()
                .unwrap()
                .last()
                .map(|row| (row.0.as_str(), row.1)),
            Some(("/plugin trust x", true))
        );
    }

    type CapturedPromptRoutes = Arc<std::sync::Mutex<Vec<(String, Option<String>)>>>;

    fn spawn_prompt_route_capture() -> (mpsc::Sender<DashboardCommand>, CapturedPromptRoutes) {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_task = Arc::clone(&seen);
        let accepted = PromptAccepted {
            conversation_id: "conv-route".to_string(),
            agent: "codex".to_string(),
            prompt_id: None,
            message_id: None,
            queued: false,
        };
        let (tx, mut rx) = mpsc::channel(16);
        tokio::spawn(async move {
            while let Some(command) = rx.recv().await {
                if let DashboardCommand::SubmitPrompt {
                    text, route, reply, ..
                } = command
                {
                    seen_task.lock().unwrap().push((text, route));
                    let _ = reply.send(Ok(accepted.clone()));
                }
            }
        });
        (tx, seen)
    }

    // TC-767 / FR-766: REST catch-up and SSE `state-change` frames tail the log file.
    #[tokio::test]
    async fn tc_767_events_log_and_sse_state_change() {
        use crate::events::{EventDraft, EventLog, events_path, read_since};

        let dir = tempfile::tempdir().unwrap();
        let log = EventLog::open(dir.path(), dir.path().display().to_string());
        let events_file = events_path(dir.path());
        let _ = log.append(vec![
            EventDraft {
                kind: "agent".to_owned(),
                task: Some("task".to_owned()),
                todo: None,
                node: None,
                runner: Some("codex".to_owned()),
                model: None,
                from_state: Some("idle".to_owned()),
                to_state: "pending".to_owned(),
                message: None,
                error_kind: None,
            },
            EventDraft {
                kind: "agent".to_owned(),
                task: Some("task".to_owned()),
                todo: None,
                node: None,
                runner: Some("codex".to_owned()),
                model: None,
                from_state: Some("pending".to_owned()),
                to_state: "started".to_owned(),
                message: None,
                error_kind: None,
            },
            EventDraft {
                kind: "agent".to_owned(),
                task: Some("task".to_owned()),
                todo: None,
                node: None,
                runner: Some("codex".to_owned()),
                model: None,
                from_state: Some("started".to_owned()),
                to_state: "running".to_owned(),
                message: Some("responding".to_owned()),
                error_kind: None,
            },
        ]);

        let hub = DashboardHub::new(SnapshotSource::Tui, "/workspace".to_string());
        let token = "events-log-token-12345".to_string();
        let services = DashboardServices {
            mcp: None,
            todos: None,
            commands: None,
            web_attached: false,
            events_path: Some(events_file.clone()),
            memory: None,
            docs: None,
            jira: None,
            trust_env: None,
            board_base: None,
        };
        let router = build_router_with(hub.clone(), token.clone(), allowed_localhost(), services);

        let resp = router
            .clone()
            .oneshot(json_request("GET", "/api/events/log?since=1", &token, ""))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = read_body(resp).await;
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        let seqs = json["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| event["seq"].as_u64().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(seqs, vec![2, 3]);
        assert_eq!(json["last_seq"].as_u64(), Some(3));

        let resp = router
            .clone()
            .oneshot(json_request(
                "GET",
                "/api/events/log?since=0&limit=1",
                &token,
                "",
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = read_body(resp).await;
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["events"].as_array().unwrap().len(), 1);
        assert_eq!(json["last_seq"].as_u64(), Some(1));

        let resp = router
            .clone()
            .oneshot(json_request("GET", "/api/events/log?since=abc", &token, ""))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        let req = axum::http::Request::builder()
            .uri("/api/events/log?since=0")
            .header("Host", "localhost:7420")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        let mut config = ServerConfig::for_tests(
            "127.0.0.1".parse().unwrap(),
            0,
            token.clone(),
            DashboardServices::default(),
        );
        config.services = DashboardServices {
            mcp: None,
            todos: None,
            commands: None,
            web_attached: false,
            events_path: Some(events_file.clone()),
            memory: None,
            docs: None,
            jira: None,
            trust_env: None,
            board_base: None,
        };
        let server = start_server(config, hub).await.unwrap();
        let mut stream = tokio::net::TcpStream::connect(server.addr).await.unwrap();
        let req = format!(
            "GET /api/events?since=1 HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {token}\r\nAccept: text/event-stream\r\n\r\n",
            server.addr
        );
        stream.write_all(req.as_bytes()).await.unwrap();

        let mut buf = Vec::new();
        let mut temp_buf = [0u8; 4096];
        let read_sse = tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let n = stream.read(&mut temp_buf).await.unwrap();
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&temp_buf[..n]);
                let text = String::from_utf8_lossy(&buf);
                let seqs = parse_state_change_seqs(&text);
                if seqs.contains(&2) && seqs.contains(&3) {
                    break;
                }
            }
        })
        .await;
        assert!(
            read_sse.is_ok(),
            "timed out waiting for replayed state-change frames"
        );

        let _ = log.append(vec![EventDraft {
            kind: "agent".to_owned(),
            task: Some("task".to_owned()),
            todo: None,
            node: None,
            runner: Some("codex".to_owned()),
            model: None,
            from_state: Some("running".to_owned()),
            to_state: "completed".to_owned(),
            message: None,
            error_kind: None,
        }]);

        let appended = tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let n = stream.read(&mut temp_buf).await.unwrap();
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&temp_buf[..n]);
                if parse_state_change_seqs(&String::from_utf8_lossy(&buf)).contains(&4) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await;
        assert!(appended.is_ok(), "timed out waiting for appended seq 4");
        assert_eq!(read_since(&events_file, 0, None).len(), 4);

        server.abort();
    }

    fn parse_state_change_seqs(buf: &str) -> Vec<u64> {
        let mut seqs = Vec::new();
        let lines: Vec<&str> = buf.lines().collect();
        let mut index = 0;
        while index < lines.len() {
            if lines[index] == "event: state-change" {
                index += 1;
                if index < lines.len()
                    && let Some(id) = lines[index].strip_prefix("id: ")
                    && let Ok(seq) = id.trim().parse::<u64>()
                {
                    seqs.push(seq);
                }
            }
            index += 1;
        }
        seqs
    }

    // TC-728 (FR-727): memory API routes and auth.
    #[tokio::test]
    async fn tc_728_memory_routes_api() {
        use crate::memory::{MemoryStore, ProposalInput};

        let vault = tempfile::tempdir().unwrap();
        let vault_path = vault.path().to_path_buf();
        let memory = MemoryHandle {
            store: MemoryStore::new(vault_path.clone()),
            project: "demo".to_owned(),
            dir: "cursor-workflow/memory".to_owned(),
            inject: true,
        };
        let token = "memory-token-728".to_owned();
        let hub = test_hub();
        let services = DashboardServices {
            todos: None,
            commands: None,
            web_attached: false,
            mcp: None,
            memory: Some(memory.clone()),
            events_path: None,
            docs: None,
            jira: None,
            trust_env: None,
            board_base: None,
        };
        let router = build_router_with(hub, token.clone(), allowed_localhost(), services);

        let no_auth = axum::http::Request::builder()
            .method("GET")
            .uri("/api/memory")
            .header("Host", "localhost:7420")
            .header("Origin", "http://localhost:7420")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.clone().oneshot(no_auth).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        let get_resp = router
            .clone()
            .oneshot(json_request("GET", "/api/memory", &token, ""))
            .await
            .unwrap();
        assert_eq!(get_resp.status(), StatusCode::OK);
        let get_body = read_body(get_resp).await;
        let get_json: serde_json::Value = serde_json::from_str(&get_body).unwrap();
        assert_eq!(get_json["enabled"], true);
        assert_eq!(get_json["project"], "demo");
        assert_eq!(get_json["dir"], "cursor-workflow/memory");
        assert!(get_json["context"].is_string());
        assert!(get_json["pending"].is_array());
        assert!(
            !get_body.contains(vault_path.to_str().unwrap()),
            "response must not leak vault path"
        );

        let save_resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/memory/save",
                &token,
                r#"{"text":"dashboard note line"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(save_resp.status(), StatusCode::OK);
        let save_json: serde_json::Value =
            serde_json::from_str(&read_body(save_resp).await).unwrap();
        assert_eq!(save_json["saved"], true);
        assert_eq!(save_json["target"], "projects/demo.md");

        let after_save = router
            .clone()
            .oneshot(json_request("GET", "/api/memory", &token, ""))
            .await
            .unwrap();
        let after_body = read_body(after_save).await;
        assert!(after_body.contains("dashboard note line"));
        assert!(!after_body.contains(vault_path.to_str().unwrap()));

        let secret_resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/memory/save",
                &token,
                r#"{"text":"my password is hunter2"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(secret_resp.status(), StatusCode::BAD_REQUEST);

        let proposal_id = memory
            .store
            .propose(
                "demo",
                "web-test",
                &[ProposalInput {
                    target: "projects/demo.md".to_owned(),
                    text: "proposal from test".to_owned(),
                }],
            )
            .unwrap()
            .added
            .first()
            .map(|p| p.id.clone())
            .expect("proposal added");

        let approve_resp = router
            .clone()
            .oneshot(human_json_request(
                "POST",
                &format!("/api/memory/proposals/{proposal_id}/approve"),
                &token,
                "",
            ))
            .await
            .unwrap();
        assert_eq!(approve_resp.status(), StatusCode::OK);
        let approve_json: serde_json::Value =
            serde_json::from_str(&read_body(approve_resp).await).unwrap();
        assert_eq!(approve_json["ok"], true);

        let approve_again = router
            .clone()
            .oneshot(human_json_request(
                "POST",
                &format!("/api/memory/proposals/{proposal_id}/approve"),
                &token,
                "",
            ))
            .await
            .unwrap();
        assert_eq!(approve_again.status(), StatusCode::CONFLICT);

        let reject_id = memory
            .store
            .propose(
                "demo",
                "reject-me",
                &[ProposalInput {
                    target: "human.md".to_owned(),
                    text: "reject this one".to_owned(),
                }],
            )
            .unwrap()
            .added[0]
            .id
            .clone();

        let reject_resp = router
            .clone()
            .oneshot(human_json_request(
                "POST",
                &format!("/api/memory/proposals/{reject_id}/reject"),
                &token,
                "",
            ))
            .await
            .unwrap();
        assert_eq!(reject_resp.status(), StatusCode::OK);

        let unknown = router
            .clone()
            .oneshot(human_json_request(
                "POST",
                "/api/memory/proposals/does-not-exist/approve",
                &token,
                "",
            ))
            .await
            .unwrap();
        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);

        let disabled_router = build_router_with(
            test_hub(),
            token.clone(),
            allowed_localhost(),
            DashboardServices::default(),
        );
        let disabled_get = disabled_router
            .clone()
            .oneshot(json_request("GET", "/api/memory", &token, ""))
            .await
            .unwrap();
        let disabled_json: serde_json::Value =
            serde_json::from_str(&read_body(disabled_get).await).unwrap();
        assert_eq!(disabled_json["enabled"], false);

        let disabled_post = disabled_router
            .oneshot(json_request(
                "POST",
                "/api/memory/save",
                &token,
                r#"{"text":"nope"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(disabled_post.status(), StatusCode::CONFLICT);
        assert!(
            read_body(disabled_post)
                .await
                .contains("memory is not configured")
        );
    }

    // ---- slice C test helpers -------------------------------------------

    fn mcp_stdio(name: &str, kind: ServerKind, env: &[(&str, &str)]) -> ResolvedMcpServer {
        ResolvedMcpServer {
            name: name.to_owned(),
            kind,
            transport: Transport::Stdio {
                command: "npx".to_owned(),
                args: vec!["-y".to_owned(), "server".to_owned()],
                env: env
                    .iter()
                    .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                    .collect(),
            },
            tools: ToolNames::default(),
        }
    }

    fn mcp_http(
        name: &str,
        kind: ServerKind,
        url: &str,
        headers: &[(&str, &str)],
    ) -> ResolvedMcpServer {
        ResolvedMcpServer {
            name: name.to_owned(),
            kind,
            transport: Transport::Http {
                url: url.to_owned(),
                headers: headers
                    .iter()
                    .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                    .collect(),
            },
            tools: ToolNames::default(),
        }
    }

    // TC-567 / FR-562: the server listing redacts env values, header values and
    // URL query strings; a missing registry is 503.
    #[tokio::test]
    async fn tc_567_mcp_servers_route_redacts_secrets() {
        let token = "mcp-token-123".to_string();
        let registry = McpRegistry::new(
            vec![
                mcp_stdio(
                    "everything",
                    ServerKind::Generic,
                    &[("API_TOKEN", "demo-env-secret")],
                ),
                mcp_http(
                    "jira",
                    ServerKind::Jira,
                    "http://127.0.0.1:9/mcp?key=demo-query-secret",
                    &[("Authorization", "demo-header-secret")],
                ),
            ],
            vec!["mcp server gone disabled: env var MISSING is not set".to_owned()],
        );
        let router = build_router_with(
            test_hub(),
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                events_path: None,
                todos: None,
                commands: None,
                mcp: Some(Arc::new(registry)),
                web_attached: false,
                memory: None,
                docs: None,
                jira: None,
                trust_env: None,
                board_base: None,
            },
        );

        let resp = router
            .clone()
            .oneshot(json_request("GET", "/api/mcp/servers", &token, ""))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = read_body(resp).await;
        assert!(body.contains("\"name\":\"everything\""));
        assert!(body.contains("\"name\":\"jira\""));
        assert!(body.contains("\"transport\":\"stdio\""));
        assert!(body.contains("\"transport\":\"http\""));
        assert!(body.contains("\"kind\":\"jira\""));
        assert!(!body.contains("demo-env-secret"));
        assert!(!body.contains("demo-header-secret"));
        assert!(!body.contains("demo-query-secret"));
        assert!(!body.contains("key="));
        assert!(!body.contains("example.invalid"));

        // No registry at all -> 503.
        let bare = build_router_with(
            test_hub(),
            token.clone(),
            allowed_localhost(),
            DashboardServices::default(),
        );
        let resp = bare
            .oneshot(json_request("GET", "/api/mcp/servers", &token, ""))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    // TC-562 / FR-561, NFR-560: import from the in-repo mock over streamable
    // HTTP for a Jira search, a Confluence page id, and the failure paths.
    #[tokio::test]
    async fn tc_562_import_creates_todos_from_mock_jira_and_confluence() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mock = tokio::spawn(crate::mcp::mock::serve_http(listener));

        let url = format!("http://{addr}/mcp");
        let jira = ResolvedMcpServer {
            name: "jira".to_owned(),
            kind: ServerKind::Jira,
            transport: Transport::Http {
                url: url.clone(),
                headers: std::collections::BTreeMap::new(),
            },
            tools: ToolNames {
                search: "jira_search".to_owned(),
                get: "jira_get".to_owned(),
            },
        };
        let confluence = ResolvedMcpServer {
            name: "confluence".to_owned(),
            kind: ServerKind::Confluence,
            transport: Transport::Http {
                url,
                headers: std::collections::BTreeMap::new(),
            },
            tools: ToolNames {
                search: "confluence_search".to_owned(),
                get: "confluence_get".to_owned(),
            },
        };
        let generic = mcp_http(
            "generic",
            ServerKind::Generic,
            "http://127.0.0.1:9/mcp",
            &[],
        );
        let registry = Arc::new(McpRegistry::new(
            vec![jira, confluence, generic],
            Vec::new(),
        ));

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(TodoStore::open(&dir.path().join("conversations.sqlite3")).unwrap());
        let hub = test_hub();
        let token = "mcp-token-123".to_string();
        let router = build_router_with(
            hub,
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                events_path: None,
                todos: Some(store.clone()),
                commands: None,
                mcp: Some(registry.clone()),
                web_attached: false,
                memory: None,
                docs: None,
                jira: None,
                trust_env: None,
                board_base: None,
            },
        );

        // Jira search -> two new to-dos with source_ref set.
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/import",
                &token,
                r#"{"server":"jira","query":"DEMO"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let value: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        assert_eq!(value["imported"], 2);
        assert_eq!(value["updated"], 0);
        let todos = value["todos"].as_array().unwrap();
        assert_eq!(todos.len(), 2);
        assert!(todos.iter().all(|todo| todo["source"] == "jira"));
        assert!(todos.iter().any(|todo| todo["source_ref"] == "DEMO-1"));
        assert!(todos.iter().any(|todo| todo["source_ref"] == "DEMO-2"));
        // TC-571 / FR-563/FR-564: the item key/url land on the to-do.
        let demo1 = todos
            .iter()
            .find(|todo| todo["source_ref"] == "DEMO-1")
            .unwrap();
        assert_eq!(demo1["external_key"], "DEMO-1");
        assert_eq!(demo1["link_url"], "https://example.invalid/jira/DEMO-1");

        // Re-import -> updated, never duplicated.
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/import",
                &token,
                r#"{"server":"jira","query":"DEMO"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let value: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        assert_eq!(value["imported"], 0);
        assert_eq!(value["updated"], 2);
        assert_eq!(store.list().unwrap().len(), 2);

        // A numeric Confluence page id selects tools.get.
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/import",
                &token,
                r#"{"server":"confluence","query":"1001"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let value: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        assert_eq!(value["imported"], 1);
        assert_eq!(value["todos"][0]["source"], "confluence");
        assert_eq!(value["todos"][0]["source_ref"], "1001");

        // Imported to-dos reach the hub.
        let state = read_body(
            router
                .clone()
                .oneshot(json_request("GET", "/api/state", &token, ""))
                .await
                .unwrap(),
        )
        .await;
        assert!(state.contains("DEMO-1"));
        assert!(state.contains("confluence"));

        // Unknown server -> 404.
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/import",
                &token,
                r#"{"server":"nope","query":"x"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);

        // Non-importable kind -> 400.
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/import",
                &token,
                r#"{"server":"generic","query":"x"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        // Tool error -> 502 naming the server exactly once (finding 6).
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/import",
                &token,
                r#"{"server":"jira","query":"NOPE-9"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
        let body = read_body(resp).await;
        assert_eq!(
            body.matches("jira").count(),
            1,
            "server name must appear once: {body}"
        );
        assert!(body.contains("unknown id: NOPE-9"));

        // Non-JSON content type -> 415.
        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/api/import")
            .header("Host", "localhost:7420")
            .header("Origin", "http://localhost:7420")
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "text/plain")
            .body(axum::body::Body::from(
                r#"{"server":"jira","query":"DEMO"}"#,
            ))
            .unwrap();
        let resp = router.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

        // No store -> 503.
        let no_store = build_router_with(
            test_hub(),
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                events_path: None,
                todos: None,
                commands: None,
                mcp: Some(registry),
                web_attached: false,
                memory: None,
                docs: None,
                jira: None,
                trust_env: None,
                board_base: None,
            },
        );
        let resp = no_store
            .oneshot(json_request(
                "POST",
                "/api/import",
                &token,
                r#"{"server":"jira","query":"DEMO"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);

        mock.abort();
    }

    // TC-573 / FR-563, UX-561: import stores the mock Jira status/assignee,
    // re-import refreshes them, user PATCH is rejected, and the snapshot carries
    // the configured base URL for link previews.
    #[tokio::test]
    async fn tc_573_import_updates_external_status() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mock = tokio::spawn(crate::mcp::mock::serve_http(listener));

        let jira = ResolvedMcpServer {
            name: "jira".to_owned(),
            kind: ServerKind::Jira,
            transport: Transport::Http {
                url: format!("http://{addr}/mcp"),
                headers: std::collections::BTreeMap::new(),
            },
            tools: ToolNames {
                search: "jira_search".to_owned(),
                get: "jira_get".to_owned(),
            },
        };
        let registry = Arc::new(McpRegistry::new(vec![jira], Vec::new()));

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(TodoStore::open(&dir.path().join("conversations.sqlite3")).unwrap());
        let base = "https://example.atlassian.net";
        store.set_jira_base_url(Some(base.to_owned()));
        let token = "mcp-token-123".to_string();
        let router = build_router_with(
            test_hub(),
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                events_path: None,
                todos: Some(store.clone()),
                commands: None,
                mcp: Some(registry),
                web_attached: false,
                memory: None,
                docs: None,
                jira: None,
                trust_env: None,
                board_base: None,
            },
        );

        // Import -> status/assignee stored from the fixtures.
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/import",
                &token,
                r#"{"server":"jira","query":"DEMO"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let demo1_id = {
            let todos = store.list().unwrap();
            let demo1 = todos
                .iter()
                .find(|t| t.source_ref.as_deref() == Some("DEMO-1"))
                .unwrap();
            assert_eq!(demo1.external_status.as_deref(), Some("In Progress"));
            assert_eq!(demo1.external_assignee.as_deref(), Some("Demo User"));
            let demo2 = todos
                .iter()
                .find(|t| t.source_ref.as_deref() == Some("DEMO-2"))
                .unwrap();
            assert_eq!(demo2.external_status.as_deref(), Some("To Do"));
            assert!(demo2.external_assignee.is_none());
            demo1.id.clone()
        };

        // The snapshot previews links from the configured base URL.
        let state = read_body(
            router
                .clone()
                .oneshot(json_request("GET", "/api/state", &token, ""))
                .await
                .unwrap(),
        )
        .await;
        assert!(
            state.contains(&format!("\"jira_base_url\":\"{base}\"")),
            "snapshot must carry the base URL: {state}"
        );
        assert!(state.contains("\"external_status\":\"In Progress\""));

        // Re-import with the changed fixture -> same rows, updated status.
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/import",
                &token,
                &format!(
                    r#"{{"server":"jira","query":"{}"}}"#,
                    crate::mcp::mock::JIRA_STATUS_KEYWORD
                ),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let value: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        assert_eq!(value["imported"], 0);
        assert_eq!(value["updated"], 2);
        let todos = store.list().unwrap();
        assert_eq!(todos.len(), 2, "re-import never duplicates");
        let demo1 = todos.iter().find(|t| t.id == demo1_id).unwrap();
        assert_eq!(demo1.external_status.as_deref(), Some("Done"));
        assert_eq!(demo1.external_assignee.as_deref(), Some("Demo Reviewer"));

        // A user PATCH of `external_status` is rejected with the fixed 400.
        let resp = router
            .clone()
            .oneshot(json_request(
                "PATCH",
                &format!("/api/todos/{demo1_id}"),
                &token,
                r#"{"external_status":"Open"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            read_body(resp).await,
            r#"{"error":"external_status is set by import"}"#
        );

        mock.abort();
    }

    // TC-873 (FR-872, FR-873, NFR-870)
    #[tokio::test]
    // The env lock must span the whole test (HOME/state dir are process-wide);
    // a current-thread test runtime never contends on it across awaits.
    #[allow(clippy::await_holding_lock)]
    async fn tc_873_workspace_api_lists_dirs_and_validates() {
        let _env_guard = crate::state_path::test_env_lock();
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let home = root.join("home");
        let state_dir = root.join("state");
        let outside = root.join("outside");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&state_dir).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let prev_home = std::env::var_os("HOME");
        let prev_state = std::env::var_os("DMUXAI_STATE_DIR");
        unsafe {
            std::env::set_var("HOME", &home);
            std::env::set_var("DMUXAI_STATE_DIR", &state_dir);
        }

        // Populate home with subdirs, a file, a dotdir, a denied dir (.ssh), and a symlink into .ssh
        let proj_a = home.join("alpha");
        let proj_b = home.join("beta");
        let dot_dir = home.join(".secret-dir");
        let ssh_dir = home.join(".ssh");
        std::fs::create_dir_all(&proj_a).unwrap();
        std::fs::create_dir_all(&proj_b).unwrap();
        std::fs::create_dir_all(&dot_dir).unwrap();
        std::fs::create_dir_all(&ssh_dir).unwrap();
        std::fs::write(home.join("README.txt"), "secret file contents").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&ssh_dir, home.join("ssh-link")).unwrap();
            std::os::unix::fs::symlink(&outside, home.join("outside-link")).unwrap();
        }

        let _ = crate::workspace::record_recent_workspace(&proj_a);

        let token = "secret-ws-token-873".to_owned();
        let hub = test_hub();
        let (cmd_tx, _cmd_rx) = mpsc::channel(8);
        let router = build_router_with(
            hub.clone(),
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                web_attached: true,
                commands: Some(cmd_tx),
                ..DashboardServices::default()
            },
        );

        // Auth required on all workspace routes
        for (method, path) in [
            ("GET", "/api/workspace"),
            ("GET", "/api/workspace/dirs"),
            ("POST", "/api/workspace/validate"),
            ("POST", "/api/workspace/switch"),
        ] {
            let resp = router
                .clone()
                .oneshot(json_request(method, path, "wrong-token", ""))
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                StatusCode::UNAUTHORIZED,
                "{method} {path} must require auth"
            );
        }

        // GET /api/workspace returns current, recent, browse_roots, can_switch
        let resp = router
            .clone()
            .oneshot(json_request("GET", "/api/workspace", &token, ""))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = read_body(resp).await;
        assert!(!body.contains(&token), "token must never appear in body");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["can_switch"], cfg!(unix));
        assert!(
            v["recent"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x.as_str() == Some(&proj_a.to_string_lossy()))
        );

        // GET /api/workspace/dirs lists child directories only, hides dotdirs and symlinks to denied/outside
        let encoded_home = home.to_string_lossy().into_owned();
        let resp = router
            .clone()
            .oneshot(json_request(
                "GET",
                &format!("/api/workspace/dirs?path={encoded_home}"),
                &token,
                "",
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = read_body(resp).await;
        assert!(!body.contains(&token));
        assert!(!body.contains("README.txt"));
        assert!(!body.contains("secret file contents"));
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        let dirs: Vec<&str> = v["dirs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap())
            .collect();
        assert_eq!(dirs, vec!["alpha", "beta"]);

        // With hidden=1, .secret-dir appears, but .ssh (denied) and ssh-link are still excluded
        let resp = router
            .clone()
            .oneshot(json_request(
                "GET",
                &format!("/api/workspace/dirs?path={encoded_home}&hidden=1"),
                &token,
                "",
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let v: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        let dirs: Vec<&str> = v["dirs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap())
            .collect();
        assert!(dirs.contains(&".secret-dir"));
        assert!(!dirs.contains(&".ssh"));
        assert!(!dirs.contains(&"ssh-link"));

        // Cap at 500 directories
        let many_dir = home.join("many");
        std::fs::create_dir_all(&many_dir).unwrap();
        for i in 0..510 {
            std::fs::create_dir_all(many_dir.join(format!("d{i:04}"))).unwrap();
        }
        let encoded_many = many_dir.to_string_lossy().into_owned();
        let resp = router
            .clone()
            .oneshot(json_request(
                "GET",
                &format!("/api/workspace/dirs?path={encoded_many}"),
                &token,
                "",
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let v: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        assert_eq!(v["dirs"].as_array().unwrap().len(), 500);

        // Denied path and outside browse roots are refused
        let encoded_ssh = ssh_dir.to_string_lossy().into_owned();
        let resp = router
            .clone()
            .oneshot(json_request(
                "GET",
                &format!("/api/workspace/dirs?path={encoded_ssh}"),
                &token,
                "",
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        let err_body = read_body(resp).await;
        assert!(err_body.contains("denied: credential directory"));

        let encoded_outside = outside.to_string_lossy().into_owned();
        let resp = router
            .clone()
            .oneshot(json_request(
                "GET",
                &format!("/api/workspace/dirs?path={encoded_outside}"),
                &token,
                "",
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert!(read_body(resp).await.contains("outside browse roots"));

        // POST /api/workspace/validate works for valid, outside-roots valid, and invalid paths
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/workspace/validate",
                &token,
                &serde_json::json!({ "path": outside.to_string_lossy() }).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let v: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["path"], outside.to_string_lossy().as_ref());

        for (bad_path, expected_reason) in [
            (
                home.join("README.txt").to_string_lossy().into_owned(),
                "not a directory",
            ),
            (
                home.join("no-such-dir").to_string_lossy().into_owned(),
                "does not exist",
            ),
            (
                ssh_dir.to_string_lossy().into_owned(),
                "denied: credential directory",
            ),
            (
                state_dir.to_string_lossy().into_owned(),
                "denied: DmuxAI state directory",
            ),
            ("/".to_owned(), "denied: filesystem root"),
        ] {
            let resp = router
                .clone()
                .oneshot(json_request(
                    "POST",
                    "/api/workspace/validate",
                    &token,
                    &serde_json::json!({ "path": bad_path }).to_string(),
                ))
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            let body = read_body(resp).await;
            assert!(!body.contains(&token));
            let v: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(v["ok"], false);
            assert_eq!(v["reason"], expected_reason);
        }

        // View-only router refuses dirs, switch, and validate
        let view_only_router = build_router_with(
            test_hub(),
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                web_attached: false,
                ..DashboardServices::default()
            },
        );
        let resp = view_only_router
            .clone()
            .oneshot(json_request(
                "GET",
                &format!("/api/workspace/dirs?path={encoded_home}"),
                &token,
                "",
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        let resp = view_only_router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/workspace/switch",
                &token,
                &serde_json::json!({ "path": proj_a.to_string_lossy() }).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        let resp = view_only_router
            .oneshot(json_request(
                "POST",
                "/api/workspace/validate",
                &token,
                &serde_json::json!({ "path": proj_a.to_string_lossy() }).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        match prev_home {
            Some(v) => unsafe { std::env::set_var("HOME", v) },
            None => unsafe { std::env::remove_var("HOME") },
        }
        match prev_state {
            Some(v) => unsafe { std::env::set_var("DMUXAI_STATE_DIR", v) },
            None => unsafe { std::env::remove_var("DMUXAI_STATE_DIR") },
        }
    }

    // TC-875 (FR-874): if the App never answers, the handler cancels the
    // switch so switch-pending cannot stay set until restart.
    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn workspace_switch_timeout_sends_cancel() {
        let _env_guard = crate::state_path::test_env_lock();
        let tmp = tempfile::tempdir().unwrap();
        let target = std::fs::canonicalize(tmp.path()).unwrap();
        let (cmd_tx, mut cmd_rx) = mpsc::channel(8);
        let hub = test_hub();
        hub.set_switch_config(WorkspaceSwitchConfig {
            unix_supported: Some(true),
            ..WorkspaceSwitchConfig::default()
        });
        let token = "switch-timeout-token".to_owned();
        let router = build_router_with(
            hub,
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                web_attached: true,
                commands: Some(cmd_tx),
                ..DashboardServices::default()
            },
        );
        let resp = router
            .oneshot(json_request(
                "POST",
                "/api/workspace/switch",
                &token,
                &serde_json::json!({ "path": target.to_string_lossy() }).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::GATEWAY_TIMEOUT);
        // First the switch request (its reply is held, never answered)...
        let first = cmd_rx.recv().await.expect("switch command");
        let _held_reply = match first {
            DashboardCommand::SwitchWorkspace { reply, .. } => reply,
            _ => panic!("expected SwitchWorkspace first"),
        };
        // ...then the cancel that clears switch-pending.
        assert!(matches!(
            cmd_rx.recv().await,
            Some(DashboardCommand::CancelSwitchWorkspace { .. })
        ));
    }

    // TC-1463 / FR-1462: an explicit --port held by another process falls back
    // to a free port with a warning instead of leaving the dashboard down.
    #[tokio::test]
    async fn tc_1463_explicit_port_in_use_falls_back_with_warning() {
        let squatter = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let taken = squatter.local_addr().unwrap().port();
        let services = DashboardServices {
            mcp: None,
            todos: None,
            commands: None,
            web_attached: false,
            events_path: None,
            memory: None,
            docs: None,
            jira: None,
            trust_env: None,
            board_base: None,
        };
        let config = ServerConfig::for_tests(
            "127.0.0.1".parse().unwrap(),
            taken,
            "port-in-use-token-0123456789abcdef".to_owned(),
            services,
        );
        let hub = DashboardHub::new(SnapshotSource::Tui, "/workspace".to_string());
        let server = start_server(config, hub).await.expect("falls back");
        assert_ne!(server.addr.port(), taken);
        let warning = server.warning.clone().expect("warning");
        assert!(
            warning.contains(&format!("port {taken} is already in use")),
            "{warning}"
        );
        assert!(
            warning.contains(&server.addr.port().to_string()),
            "{warning}"
        );
        assert!(server.url.contains(&format!(":{}/", server.addr.port())));
        drop(squatter);
    }

    // TC-879 (FR-876): opening another workspace does not need the App lock and
    // reuses a live discovery file. A second call spawns the given executable.
    #[tokio::test]
    async fn tc_879_workspace_open_reuses_live_dashboard_and_spawns() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("proj");
        std::fs::create_dir_all(&workspace).unwrap();
        let token = "workspace-open-token-000000000000";
        crate::web::discovery::write_discovery(
            &workspace,
            &crate::web::discovery::Discovery {
                base_url: "http://127.0.0.1:7421".to_owned(),
                port: 7421,
                pid: std::process::id(),
                token_required: true,
                token_required_explicit: false,
                token: Some("abcdefghijklmnopqrstuvwxyz012345".to_owned()),
            },
        )
        .unwrap();

        let hub = test_hub();
        let router = build_router_with(
            hub,
            token.to_owned(),
            allowed_localhost(),
            DashboardServices {
                web_attached: true,
                ..DashboardServices::default()
            },
        );
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/workspace/open",
                token,
                &serde_json::json!({ "path": workspace }).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = read_body(resp).await;
        assert!(body.contains("http://127.0.0.1:7421/?token=abcdefghijklmnopqrstuvwxyz012345"));

        std::fs::remove_file(crate::web::discovery::discovery_path(&workspace)).unwrap();
        let script = tmp.path().join("fake-dmuxai.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\nws=\nprev=\nfor a in \"$@\"; do\n  if [ \"$prev\" = \"-C\" ]; then ws=\"$a\"; fi\n  prev=\"$a\"\ndone\nmkdir -p \"$ws/.dmuxai\"\nprintf '{\"base_url\":\"http://127.0.0.1:9\",\"port\":9,\"pid\":%s,\"token\":\"abcdefghijklmnopqrstuvwxyz012345\"}\\n' \"$$\" > \"$ws/.dmuxai/web.json\"\nsleep 30\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&script).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&script, perms).unwrap();
        }
        let hub = test_hub();
        hub.set_switch_config(WorkspaceSwitchConfig {
            current_exe: Some(script),
            ..WorkspaceSwitchConfig::default()
        });
        let router = build_router_with(
            hub,
            token.to_owned(),
            allowed_localhost(),
            DashboardServices {
                web_attached: true,
                ..DashboardServices::default()
            },
        );
        let resp = router
            .oneshot(json_request(
                "POST",
                "/api/workspace/open",
                token,
                &serde_json::json!({ "path": workspace }).to_string(),
            ))
            .await
            .unwrap();
        let status = resp.status();
        let body = read_body(resp).await;
        if let Some(discovery) = crate::web::discovery::read_discovery(&workspace) {
            let _ = std::process::Command::new("kill")
                .arg(discovery.pid.to_string())
                .status();
        }
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body.contains("http://127.0.0.1:9/?token="), "{body}");
    }

    // TC-1470 (FR-1470) + TC-1472 (FR-1471): the spawned dashboard gets the
    // headless env, and a child that exits before publishing fails fast.
    #[cfg(unix)]
    #[tokio::test]
    async fn tc_1472_open_fails_fast_when_child_exits() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("proj");
        std::fs::create_dir_all(&workspace).unwrap();
        let marker = tmp.path().join("headless-env.txt");
        let script = tmp.path().join("exits.sh");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s' \"$DMUXAI_HEADLESS_DASHBOARD\" > '{}'\nexit 3\n",
                marker.display()
            ),
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&script).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&script, perms).unwrap();
        }
        let token = "workspace-open-token-000000000000";
        let hub = test_hub();
        hub.set_switch_config(WorkspaceSwitchConfig {
            current_exe: Some(script),
            ..WorkspaceSwitchConfig::default()
        });
        let router = build_router_with(
            hub,
            token.to_owned(),
            allowed_localhost(),
            DashboardServices {
                web_attached: true,
                ..DashboardServices::default()
            },
        );
        let started = std::time::Instant::now();
        let resp = router
            .oneshot(json_request(
                "POST",
                "/api/workspace/open",
                token,
                &serde_json::json!({ "path": workspace }).to_string(),
            ))
            .await
            .unwrap();
        let status = resp.status();
        let body = read_body(resp).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
        assert!(body.contains("exited before publishing a URL"), "{body}");
        assert!(
            started.elapsed() < Duration::from_millis(2500),
            "fails fast, took {:?}",
            started.elapsed()
        );
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "1");
    }

    // TC-875 (FR-874)
    #[tokio::test]
    // The env lock must span the whole test (HOME/state dir are process-wide);
    // a current-thread test runtime never contends on it across awaits.
    #[allow(clippy::await_holding_lock)]
    async fn tc_875_workspace_switch_guards() {
        let _env_guard = crate::state_path::test_env_lock();
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let home = root.join("home");
        let state_dir = root.join("state");
        let target_ws = home.join("target-ws");
        std::fs::create_dir_all(&target_ws).unwrap();
        std::fs::create_dir_all(&state_dir).unwrap();

        let prev_home = std::env::var_os("HOME");
        let prev_state = std::env::var_os("DMUXAI_STATE_DIR");
        unsafe {
            std::env::set_var("HOME", &home);
            std::env::set_var("DMUXAI_STATE_DIR", &state_dir);
        }

        let token = "switch-token-875".to_owned();

        // 1. View-only returns 403
        let view_router = build_router_with(
            test_hub(),
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                web_attached: false,
                ..DashboardServices::default()
            },
        );
        let resp = view_router
            .oneshot(json_request(
                "POST",
                "/api/workspace/switch",
                &token,
                &serde_json::json!({ "path": target_ws.to_string_lossy() }).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        // 2. Non-Unix (simulated via unix_supported: Some(false)) returns 501
        let (tx_non_unix, _rx_non_unix) = mpsc::channel(8);
        let non_unix_hub = test_hub();
        non_unix_hub.set_switch_config(WorkspaceSwitchConfig {
            unix_supported: Some(false),
            ..WorkspaceSwitchConfig::default()
        });
        let non_unix_router = build_router_with(
            non_unix_hub,
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                web_attached: true,
                commands: Some(tx_non_unix),
                ..DashboardServices::default()
            },
        );
        let resp = non_unix_router
            .oneshot(json_request(
                "POST",
                "/api/workspace/switch",
                &token,
                &serde_json::json!({ "path": target_ws.to_string_lossy() }).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_IMPLEMENTED);

        // 3. Real App command handler loop to test busy 409, atomic switch_pending, preflight failure, and exec double
        let (cmd_tx, mut cmd_rx) = mpsc::channel::<DashboardCommand>(16);
        let hub = test_hub();
        let hub_for_loop = hub.clone();

        let busy_flag = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let switch_pending_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let busy_for_loop = busy_flag.clone();
        let pending_for_loop = switch_pending_flag.clone();

        let loop_handle = tokio::spawn(async move {
            while let Some(cmd) = cmd_rx.recv().await {
                match cmd {
                    DashboardCommand::SwitchWorkspace { reply, .. } => {
                        if pending_for_loop.load(std::sync::atomic::Ordering::SeqCst) {
                            let _ = reply.send(Err(RunTodoError::Busy(
                                "workspace switch in progress".to_owned(),
                            )));
                        } else if busy_for_loop.load(std::sync::atomic::Ordering::SeqCst) {
                            let _ = reply.send(Err(RunTodoError::Busy(
                                "cannot switch workspace while a turn or graph run is in flight"
                                    .to_owned(),
                            )));
                        } else {
                            pending_for_loop.store(true, std::sync::atomic::Ordering::SeqCst);
                            let _ = reply.send(Ok(()));
                        }
                    }
                    DashboardCommand::CancelSwitchWorkspace { notice } => {
                        pending_for_loop.store(false, std::sync::atomic::Ordering::SeqCst);
                        hub_for_loop.push_notice(notice);
                    }
                    DashboardCommand::SubmitPrompt { reply, .. } => {
                        if pending_for_loop.load(std::sync::atomic::Ordering::SeqCst) {
                            let _ = reply.send(Err(RunTodoError::Busy(
                                "workspace switch in progress".to_owned(),
                            )));
                        } else {
                            let _ = reply.send(Ok(crate::web::commands::PromptAccepted {
                                agent: "codex".to_owned(),
                                conversation_id: "c1".to_owned(),
                                prompt_id: None,
                                message_id: None,
                                queued: false,
                            }));
                        }
                    }
                    _ => {}
                }
            }
        });

        let captured_argv: Arc<std::sync::Mutex<Vec<String>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let argv_clone = captured_argv.clone();
        let exec_double: ExecFn = Arc::new(move |_exe, args, _tok| {
            *argv_clone.lock().unwrap() = args.to_vec();
            Ok(())
        });

        hub.set_switch_config(WorkspaceSwitchConfig {
            orig_args: vec![
                "--workspace-dir=/old/ws".to_owned(),
                "--web".to_owned(),
                "--port".to_owned(),
                "0".to_owned(),
            ],
            bound_port: Some(7432),
            current_exe: Some(std::env::current_exe().unwrap()),
            exec_hook: Some(exec_double.clone()),
            on_exec_error: None,
            unix_supported: Some(true),
        });
        let router = build_router_with(
            hub.clone(),
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                web_attached: true,
                commands: Some(cmd_tx.clone()),
                ..DashboardServices::default()
            },
        );

        // Busy -> 409
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/workspace/switch",
                &token,
                &serde_json::json!({ "path": target_ws.to_string_lossy() }).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        assert!(!switch_pending_flag.load(std::sync::atomic::Ordering::SeqCst));

        // Idle -> 202, sets switch_pending atomically, invokes exec double with single -C
        busy_flag.store(false, std::sync::atomic::Ordering::SeqCst);
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/workspace/switch",
                &token,
                &serde_json::json!({ "path": target_ws.to_string_lossy() }).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        assert!(switch_pending_flag.load(std::sync::atomic::Ordering::SeqCst));
        let argv = captured_argv.lock().unwrap().clone();
        assert_eq!(
            argv.iter().filter(|a| a.as_str() == "-C").count(),
            1,
            "re-exec argv must have exactly one -C: {argv:?}"
        );
        assert!(
            !argv.iter().any(|a| a.starts_with("--workspace-dir")),
            "old --workspace-dir= must be stripped: {argv:?}"
        );
        assert_eq!(
            argv,
            vec![
                "-C".to_owned(),
                target_ws.to_string_lossy().into_owned(),
                "--web".to_owned(),
                "--port".to_owned(),
                "7432".to_owned(),
            ]
        );

        // After 202, a new prompt gets 409 "workspace switch in progress"
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/prompt",
                &token,
                r#"{"text":"hello"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        assert!(
            read_body(resp)
                .await
                .contains("workspace switch in progress")
        );

        // 4. Failing preflight clears switch_pending and publishes a dashboard notice
        switch_pending_flag.store(false, std::sync::atomic::Ordering::SeqCst);
        let bad_exe_hub = test_hub();
        bad_exe_hub.set_switch_config(WorkspaceSwitchConfig {
            orig_args: vec!["--web".to_owned()],
            bound_port: Some(7432),
            current_exe: Some(root.join("missing-binary")),
            exec_hook: Some(exec_double),
            on_exec_error: None,
            unix_supported: Some(true),
        });
        let bad_exe_router = build_router_with(
            bad_exe_hub.clone(),
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                web_attached: true,
                commands: Some(cmd_tx.clone()),
                ..DashboardServices::default()
            },
        );
        let resp = bad_exe_router
            .oneshot(json_request(
                "POST",
                "/api/workspace/switch",
                &token,
                &serde_json::json!({ "path": target_ws.to_string_lossy() }).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert!(
            !switch_pending_flag.load(std::sync::atomic::Ordering::SeqCst),
            "failing preflight must clear switch_pending"
        );
        assert!(
            bad_exe_hub.snapshot().session.as_ref().is_some_and(|s| s
                .transcript
                .iter()
                .any(|m| m.content.contains("Workspace switch failed"))),
            "failing preflight must raise a dashboard notice"
        );

        // 5. Failing exec double records exit code 1 and prints restart command
        let recorded_exit: Arc<std::sync::Mutex<Option<(i32, String)>>> =
            Arc::new(std::sync::Mutex::new(None));
        let exit_clone = recorded_exit.clone();
        let failing_exec: ExecFn = Arc::new(|_exe, _args, _tok| {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "simulated exec failure",
            ))
        });
        let fail_exec_hub = test_hub();
        fail_exec_hub.set_switch_config(WorkspaceSwitchConfig {
            orig_args: vec!["--web".to_owned()],
            bound_port: Some(7432),
            current_exe: Some(std::env::current_exe().unwrap()),
            exec_hook: Some(failing_exec),
            on_exec_error: Some(Arc::new(move |code, msg| {
                *exit_clone.lock().unwrap() = Some((code, msg));
            })),
            unix_supported: Some(true),
        });
        let fail_exec_router = build_router_with(
            fail_exec_hub,
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                web_attached: true,
                commands: Some(cmd_tx.clone()),
                ..DashboardServices::default()
            },
        );
        let resp = fail_exec_router
            .oneshot(json_request(
                "POST",
                "/api/workspace/switch",
                &token,
                &serde_json::json!({ "path": target_ws.to_string_lossy() }).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        let (exit_code, stderr_msg) = recorded_exit.lock().unwrap().clone().unwrap();
        assert_eq!(exit_code, 1);
        assert!(stderr_msg.contains("simulated exec failure"));
        assert!(stderr_msg.contains(&format!(
            "dmuxai -C {} --web --port 7432",
            target_ws.display()
        )));

        loop_handle.abort();
        match prev_home {
            Some(v) => unsafe { std::env::set_var("HOME", v) },
            None => unsafe { std::env::remove_var("HOME") },
        }
        match prev_state {
            Some(v) => unsafe { std::env::set_var("DMUXAI_STATE_DIR", v) },
            None => unsafe { std::env::remove_var("DMUXAI_STATE_DIR") },
        }
    }

    #[derive(Clone)]
    struct CapturedPrompt {
        images: Vec<std::path::PathBuf>,
    }

    fn spawn_prompt_capture() -> (
        mpsc::Sender<DashboardCommand>,
        Arc<std::sync::Mutex<Vec<CapturedPrompt>>>,
    ) {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_task = Arc::clone(&seen);
        let accepted = crate::web::commands::PromptAccepted {
            conversation_id: "conv-route".to_string(),
            agent: "codex".to_string(),
            prompt_id: None,
            message_id: None,
            queued: false,
        };
        let (tx, mut rx) = mpsc::channel(16);
        tokio::spawn(async move {
            while let Some(command) = rx.recv().await {
                if let DashboardCommand::SubmitPrompt { images, reply, .. } = command {
                    seen_task.lock().unwrap().push(CapturedPrompt { images });
                    let _ = reply.send(Ok(accepted.clone()));
                }
            }
        });
        (tx, seen)
    }

    // attachment tests
    fn make_png() -> Vec<u8> {
        let mut v = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
        v.extend_from_slice(b"rest");
        v
    }

    fn raw_request(
        method: &str,
        uri: &str,
        token: &str,
        bytes: Vec<u8>,
    ) -> axum::http::Request<axum::body::Body> {
        let mut b = axum::http::Request::builder()
            .method(method)
            .uri(uri)
            .header("Host", "localhost:7420")
            .header("Origin", "http://localhost:7420")
            .header("Authorization", format!("Bearer {token}"));
        if !bytes.is_empty() {
            b = b.header("Content-Type", "image/png");
        }
        b.body(axum::body::Body::from(bytes)).unwrap()
    }

    #[tokio::test]
    async fn attachment_upload_accepts_png() {
        let dir = tempfile::tempdir().unwrap();
        let token = "att-token".to_string();
        let hub = DashboardHub::new(SnapshotSource::Tui, dir.path().display().to_string());
        let services = DashboardServices {
            web_attached: true,
            ..DashboardServices::default()
        };
        let router = build_router_with(hub, token.clone(), allowed_localhost(), services);
        let bytes = make_png();
        let resp = router
            .clone()
            .oneshot(raw_request(
                "POST",
                "/api/attachments",
                &token,
                bytes.clone(),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        let body = read_body(resp).await;
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        let name = v["name"].as_str().unwrap().to_string();
        assert!(name.starts_with("web-"));
        assert!(name.ends_with(".png"));
        assert_eq!(v["mime"], "image/png");
        let path = dir.path().join(".dmuxai").join("attachments").join(&name);
        assert!(path.is_file());

        // GET
        let resp = router
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri(format!("/api/attachments/{}", name))
                    .header("Host", "localhost:7420")
                    .header("Origin", "http://localhost:7420")
                    .header("Authorization", format!("Bearer {}", token))
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let ct = resp
            .headers()
            .get(axum::http::header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap();
        assert_eq!(ct, "image/png");
        let got = resp.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(got.as_ref(), bytes.as_slice());
    }

    #[tokio::test]
    async fn attachment_upload_rejects_non_image() {
        let dir = tempfile::tempdir().unwrap();
        let token = "att-token".to_string();
        let hub = DashboardHub::new(SnapshotSource::Tui, dir.path().display().to_string());
        let services = DashboardServices {
            web_attached: true,
            ..DashboardServices::default()
        };
        let router = build_router_with(hub, token.clone(), allowed_localhost(), services);
        let resp = router
            .oneshot(raw_request(
                "POST",
                "/api/attachments",
                &token,
                b"hello".to_vec(),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }

    #[tokio::test]
    async fn attachment_upload_rejects_oversize() {
        let dir = tempfile::tempdir().unwrap();
        let token = "att-token".to_string();
        let hub = DashboardHub::new(SnapshotSource::Tui, dir.path().display().to_string());
        let services = DashboardServices {
            web_attached: true,
            ..DashboardServices::default()
        };
        let router = build_router_with(hub, token.clone(), allowed_localhost(), services);
        let mut bytes = make_png();
        bytes.resize(crate::web::attachments_api::MAX_WEB_IMAGE_BYTES + 1, 0);
        // ensure signature at start already
        let resp = router
            .oneshot(raw_request("POST", "/api/attachments", &token, bytes))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[tokio::test]
    async fn attachment_upload_rejects_bad_token() {
        let dir = tempfile::tempdir().unwrap();
        let token = "att-token".to_string();
        let hub = DashboardHub::new(SnapshotSource::Tui, dir.path().display().to_string());
        let services = DashboardServices {
            web_attached: true,
            ..DashboardServices::default()
        };
        let router = build_router_with(hub, token.clone(), allowed_localhost(), services);
        let before: Vec<_> = std::fs::read_dir(dir.path().join(".dmuxai").join("attachments"))
            .ok()
            .into_iter()
            .flatten()
            .collect();
        let _ = before;
        let resp = router
            .oneshot(raw_request("POST", "/api/attachments", "wrong", make_png()))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        // nothing written: attachments dir may not exist or empty
        let count = std::fs::read_dir(dir.path().join(".dmuxai").join("attachments"))
            .map(|d| d.count())
            .unwrap_or(0);
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn attachment_upload_view_only_forbidden() {
        let dir = tempfile::tempdir().unwrap();
        let token = "att-token".to_string();
        let hub = DashboardHub::new(SnapshotSource::Tui, dir.path().display().to_string());
        let services = DashboardServices {
            web_attached: false,
            ..DashboardServices::default()
        };
        let router = build_router_with(hub, token.clone(), allowed_localhost(), services);
        let resp = router
            .oneshot(raw_request("POST", "/api/attachments", &token, make_png()))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn attachment_get_rejects_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let token = "att-token".to_string();
        let hub = DashboardHub::new(SnapshotSource::Tui, dir.path().display().to_string());
        let services = DashboardServices {
            web_attached: true,
            ..DashboardServices::default()
        };
        let router = build_router_with(hub, token.clone(), allowed_localhost(), services);
        for path in [
            "/api/attachments/..%2F..%2Fetc%2Fpasswd",
            "/api/attachments/web-x.png",
        ] {
            let resp = router
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .method("GET")
                        .uri(path)
                        .header("Host", "localhost:7420")
                        .header("Origin", "http://localhost:7420")
                        .header("Authorization", format!("Bearer {}", token))
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::NOT_FOUND, "{}", path);
        }
    }

    #[tokio::test]
    async fn attachment_prompt_forwards_paths() {
        let dir = tempfile::tempdir().unwrap();
        let token = "att-token".to_string();
        // upload a file first
        let hub = DashboardHub::new(SnapshotSource::Tui, dir.path().display().to_string());
        let services_upload = DashboardServices {
            web_attached: true,
            ..DashboardServices::default()
        };
        let router = build_router_with(
            hub.clone(),
            token.clone(),
            allowed_localhost(),
            services_upload,
        );
        let resp = router
            .oneshot(raw_request("POST", "/api/attachments", &token, make_png()))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        let body = read_body(resp).await;
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        let name = v["name"].as_str().unwrap().to_string();

        // prompt with command capture
        let (tx, seen) = spawn_prompt_capture();
        let services = DashboardServices {
            commands: Some(tx),
            web_attached: true,
            ..DashboardServices::default()
        };
        let router = build_router_with(hub, token.clone(), allowed_localhost(), services);
        let body = format!(r#"{{"text":"look","attachments":["{}"]}}"#, name);
        let resp = router
            .oneshot(json_request("POST", "/api/prompt", &token, &body))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);

        {
            let captured = seen.lock().unwrap();
            assert_eq!(captured.len(), 1);
            assert_eq!(captured[0].images.len(), 1);
            assert!(captured[0].images[0].is_absolute());
            assert!(captured[0].images[0].ends_with(&name));
        }

        // unknown name -> 400
        let (tx2, _seen2) = spawn_prompt_capture();
        let services2 = DashboardServices {
            commands: Some(tx2),
            web_attached: true,
            ..DashboardServices::default()
        };
        let hub2 = DashboardHub::new(SnapshotSource::Tui, dir.path().display().to_string());
        let router2 = build_router_with(hub2, token.clone(), allowed_localhost(), services2);
        let resp = router2
            .oneshot(json_request(
                "POST",
                "/api/prompt",
                &token,
                r#"{"text":"look","attachments":["nope.png"]}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    // PR-2.5 part 4: agent prompt API tests
    // TC-1719 (FR-1706): api get unset
    #[tokio::test]
    async fn tc_1719_agent_prompt_api_get_lists_runners_unset_by_default() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("proj");
        std::fs::create_dir_all(&workspace).unwrap();
        let token = "agent-prompt-token-000000000000";
        let hub = DashboardHub::new(SnapshotSource::Tui, workspace.to_string_lossy().to_string());
        let router = build_router_with(
            hub,
            token.to_owned(),
            allowed_localhost(),
            DashboardServices::default(),
        );

        let resp = router
            .clone()
            .oneshot(json_request("GET", "/api/agent-prompts", token, ""))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = read_body(resp).await;
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert!(v["runners"].is_array());
        let runners = v["runners"].as_array().unwrap();
        assert!(!runners.is_empty());
        for r in runners {
            assert_eq!(r["set"], false);
            assert!(r["source"].is_null());
            assert!(r["hash"].is_null());
            assert!(r["preview"].is_null());
        }
        assert!(v["default"]["set"] == false);
        assert!(v["warnings"].is_array());
        // ensure full text not present: no system_prompt field
        assert!(v.get("system_prompt").is_none());
        for r in runners {
            assert!(r.get("system_prompt").is_none());
            assert!(r.get("text").is_none());
        }
    }

    // TC-1719 (FR-1706): api post roundtrip
    #[tokio::test]
    async fn agent_prompt_api_post_then_get_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("proj");
        std::fs::create_dir_all(&workspace).unwrap();
        let token = "agent-prompt-token-000000000001";
        let hub = DashboardHub::new(SnapshotSource::Tui, workspace.to_string_lossy().to_string());
        let router = build_router_with(
            hub,
            token.to_owned(),
            allowed_localhost(),
            DashboardServices::default(),
        );

        // pick codex runner (native)
        let body = serde_json::json!({
            "runner": "codex",
            "system_prompt": "Follow these rules.",
            "prompt_inject": "session"
        })
        .to_string();
        let resp = router
            .clone()
            .oneshot(json_request("POST", "/api/agent-prompts", token, &body))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = read_body(resp).await;
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        let codex = v["runners"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["runner"] == "codex")
            .unwrap();
        assert_eq!(codex["set"], true);
        assert!(codex["source"].as_str().unwrap().contains("workspace"));
        assert!(codex["hash"].as_str().is_some());
        assert_eq!(codex["delivery"], "native");
        // preview is truncated / present
        assert_eq!(codex["preview"], "Follow these rules.");

        // cursor runner prepend check via default? test a cursor post
        let body2 = serde_json::json!({
            "runner": "cursor",
            "system_prompt": "Cursor rules.",
            "prompt_inject": "always"
        })
        .to_string();
        let resp2 = router
            .clone()
            .oneshot(json_request("POST", "/api/agent-prompts", token, &body2))
            .await
            .unwrap();
        let body2 = read_body(resp2).await;
        let v2: serde_json::Value = serde_json::from_str(&body2).unwrap();
        let cursor = v2["runners"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["runner"] == crate::runner_id::CURSOR_RUNNER_ID)
            .unwrap();
        assert_eq!(cursor["delivery"], "prepend");
        let agy = v2["runners"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["runner"] == "agy")
            .unwrap();
        // agy unset -> prepend still
        assert_eq!(agy["delivery"], "prepend");

        // opencode native if present
        if let Some(oc) = v2["runners"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["runner"] == "opencode")
        {
            assert_eq!(oc["delivery"], "native");
        }
    }

    // TC-1719 (FR-1706): api post null clears
    #[tokio::test]
    async fn agent_prompt_api_post_null_clears() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("proj");
        std::fs::create_dir_all(&workspace).unwrap();
        let token = "agent-prompt-token-000000000002";
        let hub = DashboardHub::new(SnapshotSource::Tui, workspace.to_string_lossy().to_string());
        let router = build_router_with(
            hub,
            token.to_owned(),
            allowed_localhost(),
            DashboardServices::default(),
        );

        let body =
            serde_json::json!({"runner":"codex","system_prompt":"x","prompt_inject":"session"})
                .to_string();
        let resp = router
            .clone()
            .oneshot(json_request("POST", "/api/agent-prompts", token, &body))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let body =
            serde_json::json!({"runner":"codex","system_prompt":null,"prompt_inject":"session"})
                .to_string();
        let resp = router
            .clone()
            .oneshot(json_request("POST", "/api/agent-prompts", token, &body))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = read_body(resp).await;
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        let codex = v["runners"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["runner"] == "codex")
            .unwrap();
        assert_eq!(codex["set"], false);
    }

    // TC-1719 (FR-1706): api post over 32kib
    #[tokio::test]
    async fn agent_prompt_api_post_over_32kib_returns_400() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("proj");
        std::fs::create_dir_all(&workspace).unwrap();
        let token = "agent-prompt-token-000000000003";
        let hub = DashboardHub::new(SnapshotSource::Tui, workspace.to_string_lossy().to_string());
        let router = build_router_with(
            hub,
            token.to_owned(),
            allowed_localhost(),
            DashboardServices::default(),
        );

        let big = "a".repeat(32769);
        let body =
            serde_json::json!({"runner":"codex","system_prompt":big,"prompt_inject":"session"})
                .to_string();
        let resp = router
            .clone()
            .oneshot(json_request("POST", "/api/agent-prompts", token, &body))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    // TC-1719 (FR-1706): api post unknown inject
    #[tokio::test]
    async fn agent_prompt_api_post_unknown_inject_returns_400() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("proj");
        std::fs::create_dir_all(&workspace).unwrap();
        let token = "agent-prompt-token-000000000004";
        let hub = DashboardHub::new(SnapshotSource::Tui, workspace.to_string_lossy().to_string());
        let router = build_router_with(
            hub,
            token.to_owned(),
            allowed_localhost(),
            DashboardServices::default(),
        );

        let body =
            serde_json::json!({"runner":"codex","system_prompt":"x","prompt_inject":"bogus"})
                .to_string();
        let resp = router
            .clone()
            .oneshot(json_request("POST", "/api/agent-prompts", token, &body))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    // TC-1719 (FR-1706): api text preview only
    #[tokio::test]
    async fn agent_prompt_api_text_never_full_beyond_preview() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("proj");
        std::fs::create_dir_all(&workspace).unwrap();
        let token = "agent-prompt-token-000000000005";
        let hub = DashboardHub::new(SnapshotSource::Tui, workspace.to_string_lossy().to_string());
        let router = build_router_with(
            hub,
            token.to_owned(),
            allowed_localhost(),
            DashboardServices::default(),
        );

        let long = "b".repeat(500);
        let body =
            serde_json::json!({"runner":"codex","system_prompt":long,"prompt_inject":"session"})
                .to_string();
        let resp = router
            .clone()
            .oneshot(json_request("POST", "/api/agent-prompts", token, &body))
            .await
            .unwrap();
        let body = read_body(resp).await;
        assert!(!body.contains(&long)); // full text not in response
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        let codex = v["runners"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["runner"] == "codex")
            .unwrap();
        assert_eq!(codex["preview"].as_str().unwrap().len(), 200);
    }

    // TC-3308 / FR-3309: runner status GET and enabled POST share the API
    // auth/host middleware and only touch the user config.
    #[tokio::test]
    #[allow(clippy::await_holding_lock)] // env lock must serialize the whole test
    async fn tc_3308_runners_status_http() {
        let _env_guard = crate::state_path::test_env_lock();
        let _restore = TestEnvRestore::capture(&[
            "HOME",
            "XDG_CONFIG_HOME",
            "DMUXAI_CONFIG",
            "DMUXAI_CURSOR_BIN",
            "DMUXAI_AGY_BIN",
            "CURSOR_API_KEY",
            "CURSOR_AUTH_TOKEN",
        ]);
        crate::runner_status::clear_status_cache();

        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let config_home = root.join("config");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&config_home).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();

        let fake_cursor = write_test_executable(
            &root,
            "cursor",
            r#"#!/usr/bin/env bash
case "$1" in
  --version)
    echo "2026.11.22-e9042b2"
    ;;
  status)
    echo '{"isAuthenticated":true,"userInfo":{"email":"dongjin@example.com","name":"Dongjin"}}'
    ;;
  *)
    echo "unexpected args: $*" >&2
    exit 9
    ;;
esac
"#,
        );
        let fake_agy = write_test_executable(
            &root,
            "agy",
            r#"#!/usr/bin/env bash
case "$1" in
  --version)
    echo "1.5.18"
    ;;
  models)
    echo "Fetching available models..."
    echo "gemini-4-hydrogen-high	Gemini 4 Hydrogen (High)"
    ;;
  *)
    echo "unexpected args: $*" >&2
    exit 9
    ;;
esac
"#,
        );

        // SAFETY: serialized by test_env_lock().
        unsafe {
            std::env::set_var("HOME", &config_home);
            std::env::set_var("XDG_CONFIG_HOME", &config_home);
            std::env::remove_var("DMUXAI_CONFIG");
            std::env::set_var("DMUXAI_CURSOR_BIN", &fake_cursor);
            std::env::set_var("DMUXAI_AGY_BIN", &fake_agy);
            std::env::remove_var("CURSOR_API_KEY");
            std::env::remove_var("CURSOR_AUTH_TOKEN");
        }

        let token = "runners-http-token-3308";
        let hub = DashboardHub::new(SnapshotSource::Tui, workspace.to_string_lossy().to_string());
        let router = build_router_with(
            hub,
            token.to_owned(),
            allowed_localhost(),
            DashboardServices::default(),
        );

        let resp = router
            .clone()
            .oneshot(json_request("GET", "/api/runners/status", token, ""))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = read_body(resp).await;
        let value: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(value["ok"], true);
        let cursor = value["runners"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == crate::runner_id::CURSOR_RUNNER_ID)
            .expect("cursor-agent row");
        assert_eq!(cursor["auth"], "ok");
        assert_eq!(cursor["account"], "d***@example.com");
        assert_eq!(cursor["version"], "2026.11.22-e9042b2");
        assert!(
            !body.contains("dongjin@example.com"),
            "plain email must not appear in the response: {body}"
        );

        let resp = router
            .clone()
            .oneshot(json_request(
                "GET",
                "/api/runners/status?agent=agy",
                token,
                "",
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let value: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        let rows = value["runners"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["id"], "agy");
        assert_eq!(rows[0]["auth"], "ok");

        let resp = router
            .clone()
            .oneshot(json_request(
                "GET",
                "/api/runners/status?agent=nope",
                token,
                "",
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(read_body(resp).await.contains("unknown runner"));

        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/runners/enabled",
                token,
                r#"{"runner":"agy","enabled":false}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let value: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        assert_eq!(value["ok"], true);
        assert_eq!(value["runner"]["id"], "agy");
        assert_eq!(value["runner"]["enabled"], false);

        let user_config = config_home.join("dmuxai").join("dmuxai.toml");
        let text = std::fs::read_to_string(&user_config).unwrap();
        assert!(text.contains("[runners.agy]"), "{text}");
        assert!(text.contains("enabled = false"), "{text}");

        let resp = router
            .clone()
            .oneshot(json_request(
                "GET",
                "/api/runners/status?agent=agy",
                token,
                "",
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let value: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        assert_eq!(value["runners"][0]["enabled"], false);

        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/runners/enabled",
                token,
                r#"{"runner":"agy","enabled":true}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let text = std::fs::read_to_string(&user_config).unwrap();
        assert!(!text.contains("enabled = false"), "{text}");

        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/runners/enabled",
                token,
                r#"{"runner":"nope","enabled":false}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        let no_content_type = axum::http::Request::builder()
            .method("POST")
            .uri("/api/runners/enabled")
            .header("Host", "localhost:7420")
            .header("Origin", "http://localhost:7420")
            .header("Authorization", format!("Bearer {token}"))
            .body(axum::body::Body::from(
                r#"{"runner":"agy","enabled":false}"#,
            ))
            .unwrap();
        let resp = router.clone().oneshot(no_content_type).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

        let no_token = axum::http::Request::builder()
            .uri("/api/runners/status")
            .header("Host", "localhost:7420")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.oneshot(no_token).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn tc_2230_dashboard_save_refreshes_trust() {
        use crate::runtime_env::RuntimeEnv;
        use crate::workspace_trust::{TrustStore, content_hash};

        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("proj");
        std::fs::create_dir_all(&workspace).unwrap();
        let state = tmp.path().join("state");
        let env = RuntimeEnv {
            dmuxai_state_dir: Some(state),
            ..Default::default()
        };

        let initial_bytes = b"[ui]\ntheme = \"dark\"\n";
        std::fs::write(workspace.join("dmuxai.toml"), initial_bytes).unwrap();
        let mut s = TrustStore::load(&env);
        s.trust(&workspace, &content_hash(initial_bytes));
        s.save().unwrap();

        let token = "dashboard-trust-token-1";
        let hub = DashboardHub::new(SnapshotSource::Tui, workspace.to_string_lossy().to_string());
        let services = DashboardServices {
            web_attached: true,
            trust_env: Some(env.clone()),
            ..Default::default()
        };
        let router = build_router_with(hub, token.to_owned(), allowed_localhost(), services);

        let body = serde_json::json!({
            "runner": "codex",
            "system_prompt": "Follow these rules.",
            "prompt_inject": "session"
        })
        .to_string();

        let resp = router
            .oneshot(json_request("POST", "/api/agent-prompts", token, &body))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let new_bytes = std::fs::read(workspace.join("dmuxai.toml")).unwrap();
        assert!(TrustStore::load(&env).is_trusted(&workspace, &content_hash(&new_bytes)));
    }

    #[tokio::test]
    async fn tc_2231_external_edit_then_dashboard_save_stays_untrusted() {
        use crate::runtime_env::RuntimeEnv;
        use crate::workspace_trust::{TrustDecision, TrustStore, content_hash, decide};

        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("proj");
        std::fs::create_dir_all(&workspace).unwrap();
        let state = tmp.path().join("state");
        let env = RuntimeEnv {
            dmuxai_state_dir: Some(state),
            ..Default::default()
        };

        let initial_bytes = b"[ui]\ntheme = \"dark\"\n";
        std::fs::write(workspace.join("dmuxai.toml"), initial_bytes).unwrap();
        let mut s = TrustStore::load(&env);
        s.trust(&workspace, &content_hash(initial_bytes));
        s.save().unwrap();

        // after trusting, append "# edited externally\n" to proj/dmuxai.toml on disk
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(workspace.join("dmuxai.toml"))
            .unwrap();
        f.write_all(b"# edited externally\n").unwrap();
        drop(f);

        let token = "dashboard-trust-token-2";
        let hub = DashboardHub::new(SnapshotSource::Tui, workspace.to_string_lossy().to_string());
        let services = DashboardServices {
            web_attached: true,
            trust_env: Some(env.clone()),
            ..Default::default()
        };
        let router = build_router_with(hub, token.to_owned(), allowed_localhost(), services);

        let body = serde_json::json!({
            "runner": "codex",
            "system_prompt": "Follow these rules.",
            "prompt_inject": "session"
        })
        .to_string();

        let resp = router
            .oneshot(json_request("POST", "/api/agent-prompts", token, &body))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let new_bytes = std::fs::read(workspace.join("dmuxai.toml")).unwrap();
        let new_hash = content_hash(&new_bytes);
        assert!(!TrustStore::load(&env).is_trusted(&workspace, &new_hash));
        assert_eq!(
            decide(&env, &workspace, &new_hash),
            TrustDecision::Untrusted
        );
    }

    #[tokio::test]
    async fn tc_2232_view_only_save_does_not_refresh_trust() {
        use crate::runtime_env::RuntimeEnv;
        use crate::workspace_trust::{TrustStore, content_hash};

        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("proj");
        std::fs::create_dir_all(&workspace).unwrap();
        let state = tmp.path().join("state");
        let env = RuntimeEnv {
            dmuxai_state_dir: Some(state),
            ..Default::default()
        };

        let initial_bytes = b"[ui]\ntheme = \"dark\"\n";
        std::fs::write(workspace.join("dmuxai.toml"), initial_bytes).unwrap();
        let mut s = TrustStore::load(&env);
        s.trust(&workspace, &content_hash(initial_bytes));
        s.save().unwrap();

        let token = "dashboard-trust-token-3";
        let hub = DashboardHub::new(SnapshotSource::Tui, workspace.to_string_lossy().to_string());
        let services = DashboardServices {
            web_attached: false,
            trust_env: Some(env.clone()),
            ..Default::default()
        };
        let router = build_router_with(hub, token.to_owned(), allowed_localhost(), services);

        let body = serde_json::json!({
            "stage": "implement",
            "skills": []
        })
        .to_string();

        // FR-3761 (#386): view-only serve refuses POST /api/skills with 403 and
        // leaves dmuxai.toml untouched.
        let resp = router
            .oneshot(json_request("POST", "/api/skills", token, &body))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            std::fs::read(workspace.join("dmuxai.toml")).unwrap(),
            initial_bytes
        );

        // FR-2230 defense in depth: a save with `refresh_trust = false` never
        // refreshes the persistent trust record for the new file hash.
        crate::workspace_trust::update_workspace_config_refreshing_trust(
            &env,
            &workspace,
            false,
            |text| crate::stage_skills::set_stage_skills_in_toml(text, "implement", &[]),
        )
        .unwrap()
        .unwrap();
        let new_bytes = std::fs::read(workspace.join("dmuxai.toml")).unwrap();
        let new_hash = content_hash(&new_bytes);
        assert!(!TrustStore::load(&env).is_trusted(&workspace, &new_hash));
    }

    #[tokio::test]
    async fn tc_2251_concurrent_dashboard_saves_keep_both_sections() {
        use crate::runtime_env::RuntimeEnv;
        use crate::workspace_trust::{TrustStore, content_hash};

        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("proj");
        std::fs::create_dir_all(&workspace).unwrap();
        let state = tmp.path().join("state");
        let env = RuntimeEnv {
            dmuxai_state_dir: Some(state),
            ..Default::default()
        };

        let initial_bytes = b"[ui]\ntheme = \"dark\"\n";
        std::fs::write(workspace.join("dmuxai.toml"), initial_bytes).unwrap();
        let mut s = TrustStore::load(&env);
        s.trust(&workspace, &content_hash(initial_bytes));
        s.save().unwrap();

        let token = "dashboard-trust-token-2251";
        let hub = DashboardHub::new(SnapshotSource::Tui, workspace.to_string_lossy().to_string());
        let services = DashboardServices {
            web_attached: true,
            trust_env: Some(env.clone()),
            ..Default::default()
        };
        let router = build_router_with(hub, token.to_owned(), allowed_localhost(), services);

        for round in 0..10 {
            let skill = format!("skill-{round}");
            let prompt = format!("Prompt {round}");
            let skills_body =
                serde_json::json!({"stage": "implement", "skills": [skill]}).to_string();
            let prompt_body = serde_json::json!({
                "runner": "codex",
                "system_prompt": prompt,
                "prompt_inject": "session"
            })
            .to_string();

            let (skills_resp, prompt_resp) = tokio::join!(
                router
                    .clone()
                    .oneshot(json_request("POST", "/api/skills", token, &skills_body)),
                router.clone().oneshot(json_request(
                    "POST",
                    "/api/agent-prompts",
                    token,
                    &prompt_body
                ))
            );
            assert_eq!(skills_resp.unwrap().status(), StatusCode::OK);
            assert_eq!(prompt_resp.unwrap().status(), StatusCode::OK);

            let text = std::fs::read_to_string(workspace.join("dmuxai.toml")).unwrap();
            let doc: toml::Value = toml::from_str(&text).unwrap();
            assert_eq!(
                doc["stages"]["implement"]["skills"][0].as_str(),
                Some(skill.as_str())
            );
            assert_eq!(
                doc["runners"]["codex"]["system_prompt"].as_str(),
                Some(prompt.as_str())
            );
            assert_eq!(
                doc["runners"]["codex"]["prompt_inject"].as_str(),
                Some("session")
            );

            let bytes = std::fs::read(workspace.join("dmuxai.toml")).unwrap();
            assert!(TrustStore::load(&env).is_trusted(&workspace, &content_hash(&bytes)));
        }
    }

    #[tokio::test]
    async fn tc_2301_get_workspaces_lists_open_folders() {
        let hub1 = DashboardHub::new(SnapshotSource::Tui, "/repo/project-a".to_string());
        let dir = Arc::new(WorkspaceDirectory::single(
            hub1,
            DashboardServices::default(),
        ));
        let hub2 = DashboardHub::new(SnapshotSource::Tui, "/repo/project-b".to_string());
        dir.insert(crate::web::directory::WorkspaceEntry {
            id: "proj2".to_string(),
            path: "/repo/project-b".to_string(),
            hub: hub2,
            services: DashboardServices::default(),
            restricted: false,
        })
        .unwrap();

        let token = "test-token-ws-2301";
        let router = build_router_with_directory(dir, token.to_owned(), allowed_localhost());

        let req = axum::http::Request::builder()
            .uri("/api/workspaces")
            .header("Host", "localhost:7420")
            .header("Authorization", format!("Bearer {token}"))
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body_str = read_body(resp).await;
        let v: serde_json::Value = serde_json::from_str(&body_str).unwrap();
        assert_eq!(v["max"], crate::web::directory::DEFAULT_MAX_WORKSPACES);
        let list = v["workspaces"].as_array().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["id"], "default");
        assert_eq!(list[0]["path"], "/repo/project-a");
        assert_eq!(list[0]["name"], "project-a");
        assert_eq!(list[0]["focused"], true);
        assert_eq!(list[0]["running"], false);
        assert_eq!(list[0]["restricted"], false);

        assert_eq!(list[1]["id"], "proj2");
        assert_eq!(list[1]["path"], "/repo/project-b");
        assert_eq!(list[1]["name"], "project-b");
        assert_eq!(list[1]["focused"], false);
        assert_eq!(list[1]["running"], false);
        assert_eq!(list[1]["restricted"], false);
    }

    #[tokio::test]
    async fn tc_2300_ws_query_selects_workspace() {
        let hub1 = DashboardHub::new(SnapshotSource::Tui, "/repo/project-a".to_string());
        let dir = Arc::new(WorkspaceDirectory::single(
            hub1,
            DashboardServices::default(),
        ));
        let hub2 = DashboardHub::new(SnapshotSource::Tui, "/repo/project-b".to_string());
        dir.insert(crate::web::directory::WorkspaceEntry {
            id: "proj2".to_string(),
            path: "/repo/project-b".to_string(),
            hub: hub2,
            services: DashboardServices::default(),
            restricted: false,
        })
        .unwrap();

        let token = "test-token-ws-2300";
        let router = build_router_with_directory(dir, token.to_owned(), allowed_localhost());

        // GET /api/state?ws=proj2 returns the second hub's workspace string
        let req = axum::http::Request::builder()
            .uri("/api/state?ws=proj2")
            .header("Host", "localhost:7420")
            .header("Authorization", format!("Bearer {token}"))
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body_str = read_body(resp).await;
        let v: serde_json::Value = serde_json::from_str(&body_str).unwrap();
        assert_eq!(v["workspace"], "/repo/project-b");

        // ?ws=missing -> 404 with error "no such open folder"
        let req_missing = axum::http::Request::builder()
            .uri("/api/state?ws=missing")
            .header("Host", "localhost:7420")
            .header("Authorization", format!("Bearer {token}"))
            .body(axum::body::Body::empty())
            .unwrap();
        let resp_missing = router.oneshot(req_missing).await.unwrap();
        assert_eq!(resp_missing.status(), StatusCode::NOT_FOUND);
        let body_missing = read_body(resp_missing).await;
        let v_err: serde_json::Value = serde_json::from_str(&body_missing).unwrap();
        assert_eq!(v_err["error"], "no such open folder");
    }

    #[tokio::test]
    async fn tc_2303_switch_opens_folder_in_process() {
        let temp_ws = tempfile::tempdir().unwrap();
        let canonical_path = crate::workspace::validate_workspace_dir(temp_ws.path()).unwrap();
        let canonical_str = crate::workspace::normalize_workspace_path(&canonical_path).unwrap();

        let hub = DashboardHub::new(SnapshotSource::Tui, "/repo/project-a".to_string());
        let dir = Arc::new(WorkspaceDirectory::single(
            hub,
            DashboardServices {
                web_attached: true,
                ..DashboardServices::default()
            },
        ));

        let (opener_tx, mut opener_rx) =
            tokio::sync::mpsc::channel::<crate::web::directory::OpenRequest>(4);
        dir.set_opener(opener_tx);

        let dir_clone = dir.clone();
        let path_str_for_task = canonical_str.clone();
        tokio::spawn(async move {
            if let Some(req) = opener_rx.recv().await {
                let new_hub = DashboardHub::new(SnapshotSource::Tui, path_str_for_task.clone());
                let entry = dir_clone
                    .insert(crate::web::directory::WorkspaceEntry {
                        id: "w2".to_string(),
                        path: path_str_for_task,
                        hub: new_hub,
                        services: DashboardServices::default(),
                        restricted: false,
                    })
                    .unwrap();
                let _ = req.reply.send(Ok(entry));
            }
        });

        let token = "test-token-ws-2303";
        let router =
            build_router_with_directory(dir.clone(), token.to_owned(), allowed_localhost());

        let req = json_request(
            "POST",
            "/api/workspace/switch",
            token,
            &serde_json::json!({ "path": canonical_str }).to_string(),
        );
        let resp = router.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body_str = read_body(resp).await;
        let v: serde_json::Value = serde_json::from_str(&body_str).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["in_process"], true);
        assert_eq!(v["opened"], true);
        assert_eq!(v["id"], "w2");

        // /api/workspaces now shows w2 focused
        let list_req = axum::http::Request::builder()
            .uri("/api/workspaces")
            .header("Host", "localhost:7420")
            .header("Authorization", format!("Bearer {token}"))
            .body(axum::body::Body::empty())
            .unwrap();
        let list_resp = router.oneshot(list_req).await.unwrap();
        assert_eq!(list_resp.status(), StatusCode::OK);
        let list_body = read_body(list_resp).await;
        let list_v: serde_json::Value = serde_json::from_str(&list_body).unwrap();
        let list = list_v["workspaces"].as_array().unwrap();
        let w2_entry = list.iter().find(|e| e["id"] == "w2").unwrap();
        assert_eq!(w2_entry["focused"], true);
    }

    #[tokio::test]
    async fn tc_2304_switch_to_open_folder_only_focuses() {
        let temp_ws = tempfile::tempdir().unwrap();
        let canonical_path = crate::workspace::validate_workspace_dir(temp_ws.path()).unwrap();
        let canonical_str = crate::workspace::normalize_workspace_path(&canonical_path).unwrap();

        let hub = DashboardHub::new(SnapshotSource::Tui, "/repo/project-a".to_string());
        let dir = Arc::new(WorkspaceDirectory::single(
            hub,
            DashboardServices {
                web_attached: true,
                ..DashboardServices::default()
            },
        ));

        let hub2 = DashboardHub::new(SnapshotSource::Tui, canonical_str.clone());
        dir.insert(crate::web::directory::WorkspaceEntry {
            id: "w2".to_string(),
            path: canonical_str.clone(),
            hub: hub2,
            services: DashboardServices::default(),
            restricted: false,
        })
        .unwrap();

        let (opener_tx, mut opener_rx) =
            tokio::sync::mpsc::channel::<crate::web::directory::OpenRequest>(4);
        dir.set_opener(opener_tx);

        let token = "test-token-ws-2304";
        let router =
            build_router_with_directory(dir.clone(), token.to_owned(), allowed_localhost());

        let req = json_request(
            "POST",
            "/api/workspace/switch",
            token,
            &serde_json::json!({ "path": canonical_str }).to_string(),
        );
        let resp = router.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body_str = read_body(resp).await;
        let v: serde_json::Value = serde_json::from_str(&body_str).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["in_process"], true);
        assert_eq!(v["opened"], false);
        assert_eq!(v["id"], "w2");

        // The opener receives nothing
        assert!(opener_rx.try_recv().is_err());
        assert_eq!(dir.focused().id, "w2");
    }

    #[tokio::test]
    async fn tc_2305_switch_reports_open_error() {
        let temp_ws = tempfile::tempdir().unwrap();
        let canonical_path = crate::workspace::validate_workspace_dir(temp_ws.path()).unwrap();
        let canonical_str = crate::workspace::normalize_workspace_path(&canonical_path).unwrap();

        let hub = DashboardHub::new(SnapshotSource::Tui, "/repo/project-a".to_string());
        let dir = Arc::new(WorkspaceDirectory::single(
            hub,
            DashboardServices {
                web_attached: true,
                ..DashboardServices::default()
            },
        ));

        let (opener_tx, mut opener_rx) =
            tokio::sync::mpsc::channel::<crate::web::directory::OpenRequest>(4);
        dir.set_opener(opener_tx);

        tokio::spawn(async move {
            if let Some(req) = opener_rx.recv().await {
                let _ = req.reply.send(Err(crate::web::directory::OpenError::new(
                    409,
                    "too many open folders (max 8)",
                )));
            }
        });

        let token = "test-token-ws-2305";
        let router = build_router_with_directory(dir, token.to_owned(), allowed_localhost());

        let req = json_request(
            "POST",
            "/api/workspace/switch",
            token,
            &serde_json::json!({ "path": canonical_str }).to_string(),
        );
        let resp = router.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let body_str = read_body(resp).await;
        let v: serde_json::Value = serde_json::from_str(&body_str).unwrap();
        assert_eq!(v["error"], "too many open folders (max 8)");
    }

    // Direct security & validation tests for POST /api/workspace/attach (FR-2972).
    #[tokio::test]
    async fn post_workspace_attach_security_and_validation() {
        let temp_ws = tempfile::tempdir().unwrap();
        let canonical_path = crate::workspace::validate_workspace_dir(temp_ws.path()).unwrap();
        let canonical_str = crate::workspace::normalize_workspace_path(&canonical_path).unwrap();

        let hub = DashboardHub::new(SnapshotSource::Tui, "/repo/project-a".to_string());
        let dir = Arc::new(WorkspaceDirectory::single(
            hub,
            DashboardServices {
                web_attached: true,
                ..DashboardServices::default()
            },
        ));
        let (opener_tx, _opener_rx) =
            tokio::sync::mpsc::channel::<crate::web::directory::OpenRequest>(4);
        dir.set_opener(opener_tx);

        let token = "test-token-attach-sec";
        let router =
            build_router_with_directory(dir.clone(), token.to_owned(), allowed_localhost());

        // 1. 401 when token required and missing.
        let req_unauth = axum::http::Request::builder()
            .method("POST")
            .uri("/api/workspace/attach")
            .header("Host", "localhost:7420")
            .header("Content-Type", "application/json")
            .header("X-Dmuxai-Client", "1")
            .body(axum::body::Body::from(
                serde_json::json!({ "path": canonical_str }).to_string(),
            ))
            .unwrap();
        let resp_unauth = router.clone().oneshot(req_unauth).await.unwrap();
        assert_eq!(resp_unauth.status(), StatusCode::UNAUTHORIZED);

        // 2. 403 cross-origin Origin header.
        let req_origin = axum::http::Request::builder()
            .method("POST")
            .uri("/api/workspace/attach")
            .header("Host", "localhost:7420")
            .header("Origin", "https://evil.example")
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .body(axum::body::Body::from(
                serde_json::json!({ "path": canonical_str }).to_string(),
            ))
            .unwrap();
        let resp_origin = router.clone().oneshot(req_origin).await.unwrap();
        assert_eq!(resp_origin.status(), StatusCode::FORBIDDEN);

        // 3. 403 bad Host header.
        let req_host = axum::http::Request::builder()
            .method("POST")
            .uri("/api/workspace/attach")
            .header("Host", "evil.example:7420")
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .body(axum::body::Body::from(
                serde_json::json!({ "path": canonical_str }).to_string(),
            ))
            .unwrap();
        let resp_host = router.clone().oneshot(req_host).await.unwrap();
        assert_eq!(resp_host.status(), StatusCode::FORBIDDEN);

        // 4. 400 for denied/invalid path ("/").
        let req_denied = json_request(
            "POST",
            "/api/workspace/attach",
            token,
            &serde_json::json!({ "path": "/" }).to_string(),
        );
        let resp_denied = router.oneshot(req_denied).await.unwrap();
        assert_eq!(resp_denied.status(), StatusCode::BAD_REQUEST);

        // 5. 403 under `serve` (`web_attached: false`).
        let serve_hub = DashboardHub::new(SnapshotSource::Tui, "/repo/project-a".to_string());
        let serve_dir = Arc::new(WorkspaceDirectory::single(
            serve_hub,
            DashboardServices {
                web_attached: false,
                ..DashboardServices::default()
            },
        ));
        let serve_router =
            build_router_with_directory(serve_dir, token.to_owned(), allowed_localhost());
        let req_serve = json_request(
            "POST",
            "/api/workspace/attach",
            token,
            &serde_json::json!({ "path": canonical_str }).to_string(),
        );
        let resp_serve = serve_router.clone().oneshot(req_serve).await.unwrap();
        assert_eq!(resp_serve.status(), StatusCode::FORBIDDEN);

        // 6. GET /api/ping requires auth/guards and reports "web" vs "serve".
        let ping_unauth = axum::http::Request::builder()
            .method("GET")
            .uri("/api/ping")
            .header("Host", "localhost:7420")
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            serve_router
                .clone()
                .oneshot(ping_unauth)
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );

        let ping_serve = serve_router
            .oneshot(json_request("GET", "/api/ping", token, ""))
            .await
            .unwrap();
        assert_eq!(ping_serve.status(), StatusCode::OK);
        let ping_serve_bytes = axum::body::to_bytes(ping_serve.into_body(), 1024 * 64)
            .await
            .unwrap();
        let ping_serve_json: serde_json::Value = serde_json::from_slice(&ping_serve_bytes).unwrap();
        assert_eq!(ping_serve_json["mode"], "serve");
        assert_eq!(
            ping_serve_json["schema"],
            crate::web::snapshot::SNAPSHOT_SCHEMA
        );

        let web_router = build_router_with_directory(dir, token.to_owned(), allowed_localhost());
        let ping_web = web_router
            .oneshot(json_request("GET", "/api/ping", token, ""))
            .await
            .unwrap();
        assert_eq!(ping_web.status(), StatusCode::OK);
        let ping_web_bytes = axum::body::to_bytes(ping_web.into_body(), 1024 * 64)
            .await
            .unwrap();
        let ping_web_json: serde_json::Value = serde_json::from_slice(&ping_web_bytes).unwrap();
        assert_eq!(ping_web_json["mode"], "web");
    }

    // Concurrent race on POST /api/workspace/attach returns 200 with existing id (FR-2972).
    #[tokio::test]
    async fn post_workspace_attach_concurrent_race_returns_existing_id() {
        let temp_ws = tempfile::tempdir().unwrap();
        let canonical_path = crate::workspace::validate_workspace_dir(temp_ws.path()).unwrap();
        let canonical_str = crate::workspace::normalize_workspace_path(&canonical_path).unwrap();

        let hub = DashboardHub::new(SnapshotSource::Tui, "/repo/project-a".to_string());
        let dir = Arc::new(WorkspaceDirectory::single(
            hub,
            DashboardServices {
                web_attached: true,
                ..DashboardServices::default()
            },
        ));
        let (opener_tx, mut opener_rx) =
            tokio::sync::mpsc::channel::<crate::web::directory::OpenRequest>(4);
        dir.set_opener(opener_tx);

        let dir_clone = dir.clone();
        let path_for_task = canonical_str.clone();
        tokio::spawn(async move {
            if let Some(req) = opener_rx.recv().await {
                // Simulate another concurrent request having inserted the workspace first.
                let _ = dir_clone.insert(crate::web::directory::WorkspaceEntry {
                    id: "w-race".to_string(),
                    path: path_for_task.clone(),
                    hub: DashboardHub::new(SnapshotSource::Tui, path_for_task),
                    services: DashboardServices::default(),
                    restricted: false,
                });
                let _ = req.reply.send(Err(crate::web::directory::OpenError::new(
                    409,
                    "folder is already open",
                )));
            }
        });

        let token = "test-token-attach-race";
        let router = build_router_with_directory(dir, token.to_owned(), allowed_localhost());
        let req = json_request(
            "POST",
            "/api/workspace/attach",
            token,
            &serde_json::json!({ "path": canonical_str }).to_string(),
        );
        let resp = router.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body_str = read_body(resp).await;
        let v: serde_json::Value = serde_json::from_str(&body_str).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["id"], "w-race");
        assert_eq!(v["opened"], false);
    }

    // TC-2975 / FR-2975: Server enforces configured `max_workspaces` limit.
    #[tokio::test]
    async fn tc_2975_server_max_workspaces_enforced() {
        let temp_ws = tempfile::tempdir().unwrap();
        let canonical_path = crate::workspace::validate_workspace_dir(temp_ws.path()).unwrap();
        let canonical_str = crate::workspace::normalize_workspace_path(&canonical_path).unwrap();

        let hub = DashboardHub::new(SnapshotSource::Tui, "/repo/project-a".to_string());
        let dir = Arc::new(WorkspaceDirectory::single_with_max(
            hub,
            DashboardServices {
                web_attached: true,
                ..DashboardServices::default()
            },
            1,
        ));
        let (opener_tx, mut opener_rx) =
            tokio::sync::mpsc::channel::<crate::web::directory::OpenRequest>(4);
        dir.set_opener(opener_tx);
        tokio::spawn(async move {
            if let Some(req) = opener_rx.recv().await {
                let _ = req
                    .reply
                    .send(Err(crate::web::directory::OpenError::with_code(
                        409,
                        "full",
                        "too many open folders (max 1); close one first",
                    )));
            }
        });

        let token = "test-token-max-2975";
        let router = build_router_with_directory(dir, token.to_owned(), allowed_localhost());

        let list_req = axum::http::Request::builder()
            .uri("/api/workspaces")
            .header("Host", "localhost:7420")
            .header("Authorization", format!("Bearer {token}"))
            .body(axum::body::Body::empty())
            .unwrap();
        let list_resp = router.clone().oneshot(list_req).await.unwrap();
        assert_eq!(list_resp.status(), StatusCode::OK);
        let list_v: serde_json::Value = serde_json::from_str(&read_body(list_resp).await).unwrap();
        assert_eq!(list_v["max"], 1);

        let attach_req = json_request(
            "POST",
            "/api/workspace/attach",
            token,
            &serde_json::json!({ "path": canonical_str }).to_string(),
        );
        let attach_resp = router.oneshot(attach_req).await.unwrap();
        assert_eq!(attach_resp.status(), StatusCode::CONFLICT);
        let v: serde_json::Value = serde_json::from_str(&read_body(attach_resp).await).unwrap();
        assert_eq!(v["code"], "full");
    }

    #[tokio::test]
    async fn tc_2309_close_folder() {
        let hub = DashboardHub::new(SnapshotSource::Tui, "/repo/project-a".to_string());
        let dir = Arc::new(WorkspaceDirectory::single(
            hub,
            DashboardServices {
                web_attached: true,
                ..DashboardServices::default()
            },
        ));
        dir.insert(crate::web::directory::WorkspaceEntry {
            id: "w2".to_string(),
            path: "/repo/project-b".to_string(),
            hub: DashboardHub::new(SnapshotSource::Tui, "/repo/project-b".to_string()),
            services: DashboardServices::default(),
            restricted: false,
        })
        .unwrap();

        let (closer_tx, mut closer_rx) =
            tokio::sync::mpsc::channel::<crate::web::directory::CloseRequest>(4);
        dir.set_closer(closer_tx);
        let dir_clone = dir.clone();
        tokio::spawn(async move {
            if let Some(req) = closer_rx.recv().await {
                assert_eq!(req.id, "w2");
                let _ = dir_clone.remove(&req.id);
                let _ = req.reply.send(Ok(()));
            }
        });

        let token = "test-token-close-2309";
        let router =
            build_router_with_directory(dir.clone(), token.to_owned(), allowed_localhost());

        let req = json_request(
            "POST",
            "/api/workspaces/w2/close",
            token,
            &serde_json::json!({ "force": false }).to_string(),
        );
        let resp = router.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body_str = read_body(resp).await;
        let v: serde_json::Value = serde_json::from_str(&body_str).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["id"], "w2");

        let list_req = axum::http::Request::builder()
            .uri("/api/workspaces")
            .header("Host", "localhost:7420")
            .header("Authorization", format!("Bearer {token}"))
            .body(axum::body::Body::empty())
            .unwrap();
        let list_resp = router.oneshot(list_req).await.unwrap();
        assert_eq!(list_resp.status(), StatusCode::OK);
        let list_body = read_body(list_resp).await;
        let list_v: serde_json::Value = serde_json::from_str(&list_body).unwrap();
        let list = list_v["workspaces"].as_array().unwrap();
        assert!(list.iter().all(|e| e["id"] != "w2"));
    }

    #[tokio::test]
    async fn tc_2310_close_running_folder_needs_force() {
        let hub = DashboardHub::new(SnapshotSource::Tui, "/repo/project-a".to_string());
        let dir = Arc::new(WorkspaceDirectory::single(
            hub,
            DashboardServices {
                web_attached: true,
                ..DashboardServices::default()
            },
        ));
        let hub2 = DashboardHub::new(SnapshotSource::Tui, "/repo/project-b".to_string());
        hub2.publish(
            vec![AgentView {
                id: "codex".to_string(),
                label: "Codex".to_string(),
                busy: true,
                phase: None,
                model: None,
                color: None,
                run: None,
                activity: None,
            }],
            None,
            None,
        );
        dir.insert(crate::web::directory::WorkspaceEntry {
            id: "w2".to_string(),
            path: "/repo/project-b".to_string(),
            hub: hub2,
            services: DashboardServices::default(),
            restricted: false,
        })
        .unwrap();

        let (closer_tx, mut closer_rx) =
            tokio::sync::mpsc::channel::<crate::web::directory::CloseRequest>(4);
        dir.set_closer(closer_tx);

        let token = "test-token-close-2310";
        let router =
            build_router_with_directory(dir.clone(), token.to_owned(), allowed_localhost());

        let req = json_request(
            "POST",
            "/api/workspaces/w2/close",
            token,
            &serde_json::json!({}).to_string(),
        );
        let resp = router.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let body_str = read_body(resp).await;
        let v: serde_json::Value = serde_json::from_str(&body_str).unwrap();
        assert_eq!(v["error"], "turns are running in this folder");
        assert_eq!(v["running"], true);
        assert!(closer_rx.try_recv().is_err());

        tokio::spawn(async move {
            if let Some(req) = closer_rx.recv().await {
                assert_eq!(req.id, "w2");
                let _ = req.reply.send(Ok(()));
            }
        });

        let req = json_request(
            "POST",
            "/api/workspaces/w2/close",
            token,
            &serde_json::json!({ "force": true }).to_string(),
        );
        let resp = router.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body_str = read_body(resp).await;
        let v: serde_json::Value = serde_json::from_str(&body_str).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["id"], "w2");
    }

    #[tokio::test]
    async fn tc_2309_close_default_refused() {
        let hub = DashboardHub::new(SnapshotSource::Tui, "/repo/project-a".to_string());
        let dir = Arc::new(WorkspaceDirectory::single(
            hub,
            DashboardServices {
                web_attached: true,
                ..DashboardServices::default()
            },
        ));
        let token = "test-token-close-default";
        let router = build_router_with_directory(dir, token.to_owned(), allowed_localhost());

        let req = json_request(
            "POST",
            "/api/workspaces/default/close",
            token,
            &serde_json::json!({}).to_string(),
        );
        let resp = router.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let body_str = read_body(resp).await;
        let v: serde_json::Value = serde_json::from_str(&body_str).unwrap();
        assert_eq!(v["error"], "the first folder closes with Quit");
    }

    // ---- Jira dashboard tests (TC-2406..TC-2408) -------------------------

    async fn fake_jira_server(
        responses: Vec<(u16, String)>,
    ) -> (
        String,
        Arc<std::sync::Mutex<Vec<String>>>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded = calls.clone();
        let handle = tokio::spawn(async move {
            let mut index = 0;
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let mut buffer = vec![0_u8; 16 * 1024];
                let Ok(read) = socket.read(&mut buffer).await else {
                    continue;
                };
                let request = String::from_utf8_lossy(&buffer[..read]).into_owned();
                let target = request
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or_default()
                    .to_owned();
                recorded.lock().unwrap().push(target);
                let (status, body) = responses
                    .get(index)
                    .cloned()
                    .unwrap_or((500, "{}".to_owned()));
                index += 1;
                let reply = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });
        (format!("http://127.0.0.1:{}", addr.port()), calls, handle)
    }

    fn jira_settings(base_url: &str) -> crate::settings::JiraSettings {
        crate::settings::JiraSettings {
            base_url: base_url.to_owned(),
            email: "user@example.com".to_owned(),
            jql: "project = DEMO".to_owned(),
            max_results: 50,
            token_env: "DMUXAI_JIRA_TOKEN".to_owned(),
        }
    }

    fn jira_router(service: Option<Arc<crate::jira::JiraService>>, token: &str) -> axum::Router {
        build_router_with(
            test_hub(),
            token.to_owned(),
            allowed_localhost(),
            DashboardServices {
                jira: service,
                ..DashboardServices::default()
            },
        )
    }

    fn request_without_auth(uri: &str) -> axum::http::Request<axum::body::Body> {
        axum::http::Request::builder()
            .method("GET")
            .uri(uri)
            .header("Host", "localhost:7420")
            .header("Origin", "http://localhost:7420")
            .body(axum::body::Body::empty())
            .unwrap()
    }

    const JIRA_BODY: &str = r#"{"issues":[{"key":"DEMO-1","fields":{"summary":"Demo summary","status":{"name":"In Progress","statusCategory":{"key":"indeterminate"}},"priority":{"name":"High"},"issuetype":{"name":"Task"},"updated":"2026-01-01T00:00:00.000+0000"}}]}"#;

    // TC-2406 / FR-2406: auth, not-configured response, and issue payload.
    #[tokio::test]
    async fn tc_2406_jira_issues_endpoint() {
        let token = "dashboard-token-2406";
        let router = jira_router(None, token);
        let resp = router
            .clone()
            .oneshot(json_request("GET", "/api/jira/issues", token, ""))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        assert_eq!(body["configured"], false);
        assert_eq!(body["issues"].as_array().unwrap().len(), 0);
        assert_eq!(body["error"]["kind"], "not_configured");
        assert!(body["fetched_at"].is_null());

        let resp = router
            .oneshot(request_without_auth("/api/jira/issues"))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        let (base, calls, server) = fake_jira_server(vec![(200, JIRA_BODY.to_owned())]).await;
        let client = crate::jira::JiraClient::with_token(jira_settings(&base), "demo-token-XYZ");
        let service = Arc::new(crate::jira::JiraService::new(Some(client)));
        let router = jira_router(Some(service), token);
        let resp = router
            .oneshot(json_request("GET", "/api/jira/issues", token, ""))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        assert_eq!(body["configured"], true);
        assert!(body["error"].is_null());
        assert_eq!(body["issues"][0]["key"], "DEMO-1");
        assert_eq!(body["issues"][0]["summary"], "Demo summary");
        assert_eq!(body["issues"][0]["url"], format!("{base}/browse/DEMO-1"));
        assert!(body["fetched_at"].as_u64().is_some());
        assert_eq!(calls.lock().unwrap().len(), 1);
        server.abort();
    }

    // TC-2407 / FR-2407: successful results cache for 60 s; refresh bypasses it.
    #[tokio::test]
    async fn tc_2407_jira_issues_cache_and_refresh() {
        let token = "dashboard-token-2407";
        let second = JIRA_BODY.replace("DEMO-1", "DEMO-2");
        let (base, calls, server) =
            fake_jira_server(vec![(200, JIRA_BODY.to_owned()), (200, second)]).await;
        let client = crate::jira::JiraClient::with_token(jira_settings(&base), "demo-token-XYZ");
        let router = jira_router(
            Some(Arc::new(crate::jira::JiraService::new(Some(client)))),
            token,
        );

        let first: serde_json::Value = serde_json::from_str(
            &read_body(
                router
                    .clone()
                    .oneshot(json_request("GET", "/api/jira/issues", token, ""))
                    .await
                    .unwrap(),
            )
            .await,
        )
        .unwrap();
        assert_eq!(first["issues"][0]["key"], "DEMO-1");
        assert_eq!(calls.lock().unwrap().len(), 1);

        let cached: serde_json::Value = serde_json::from_str(
            &read_body(
                router
                    .clone()
                    .oneshot(json_request("GET", "/api/jira/issues", token, ""))
                    .await
                    .unwrap(),
            )
            .await,
        )
        .unwrap();
        assert_eq!(cached["issues"][0]["key"], "DEMO-1");
        assert_eq!(cached["fetched_at"], first["fetched_at"]);
        assert_eq!(calls.lock().unwrap().len(), 1, "cache hit made no request");

        let refreshed: serde_json::Value = serde_json::from_str(
            &read_body(
                router
                    .oneshot(json_request("GET", "/api/jira/issues?refresh=1", token, ""))
                    .await
                    .unwrap(),
            )
            .await,
        )
        .unwrap();
        assert_eq!(refreshed["issues"][0]["key"], "DEMO-2");
        assert_eq!(calls.lock().unwrap().len(), 2, "refresh fetched again");
        server.abort();
    }

    // TC-2408 / FR-2408: the Jira token never appears in dashboard responses.
    #[tokio::test]
    async fn tc_2408_jira_token_never_in_responses() {
        let token = "dashboard-token-2408";
        let jira_token = "distinctive-jira-token-9f3a";
        let (base, _calls, server) = fake_jira_server(vec![(200, JIRA_BODY.to_owned())]).await;
        let client = crate::jira::JiraClient::with_token(jira_settings(&base), jira_token);
        let router = jira_router(
            Some(Arc::new(crate::jira::JiraService::new(Some(client)))),
            token,
        );

        let issues = read_body(
            router
                .clone()
                .oneshot(json_request("GET", "/api/jira/issues", token, ""))
                .await
                .unwrap(),
        )
        .await;
        assert!(issues.contains("DEMO-1"));
        assert!(
            !issues.contains(jira_token),
            "issues leaked token: {issues}"
        );
        assert!(
            !issues.contains("DMUXAI_JIRA_TOKEN"),
            "issues leaked token_env"
        );

        let state = read_body(
            router
                .oneshot(json_request("GET", "/api/state", token, ""))
                .await
                .unwrap(),
        )
        .await;
        assert!(!state.contains(jira_token), "state leaked token: {state}");
        assert!(
            !state.contains("DMUXAI_JIRA_TOKEN"),
            "state leaked token_env"
        );
        server.abort();

        let body = format!(r#"{{"error":"{jira_token}"}}"#);
        let (base, _calls, server) = fake_jira_server(vec![(401, body)]).await;
        let client = crate::jira::JiraClient::with_token(jira_settings(&base), jira_token);
        let router = jira_router(
            Some(Arc::new(crate::jira::JiraService::new(Some(client)))),
            token,
        );
        let response = read_body(
            router
                .oneshot(json_request("GET", "/api/jira/issues", token, ""))
                .await
                .unwrap(),
        )
        .await;
        assert!(response.contains("\"unauthorized\""));
        assert!(
            !response.contains(jira_token),
            "401 leaked token: {response}"
        );
        assert!(!response.contains("Authorization"), "401 leaked header");
        server.abort();
    }

    fn asset_between<'a>(src: &'a str, start: &str, end: &str) -> &'a str {
        let from = src
            .find(start)
            .unwrap_or_else(|| panic!("missing asset marker {start:?}"));
        let tail = &src[from..];
        let to = tail
            .find(end)
            .unwrap_or_else(|| panic!("missing asset marker {end:?}"));
        &tail[..to]
    }

    // TC-2409 / UX-2409: the To-dos panel embeds the Jira group and its assets.
    #[tokio::test]
    async fn tc_2409_jira_group_assets() {
        let token = "dashboard-token-2409";
        let router = build_router(test_hub(), token.to_string(), allowed_localhost());

        let resp = router
            .clone()
            .oneshot(request_without_auth("/"))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let html = read_body(resp).await;
        for id in [
            "jira-group",
            "jira-refresh",
            "jira-banner",
            "jira-hint",
            "jira-list",
        ] {
            assert!(
                html.contains(&format!("id=\"{id}\"")),
                "index.html missing #{id}"
            );
        }
        assert!(html.contains("id=\"jira-count\""));
        assert!(html.contains("aria-controls=\"jira-body\""));
        assert!(html.contains("title=\"Refresh Jira tickets\""));
        assert!(html.contains("aria-label=\"Refresh Jira tickets\""));
        assert!(html.contains(
            "Set [jira] base_url and email in dmuxai.toml and export DMUXAI_JIRA_TOKEN to list tickets."
        ));
        assert!(html.contains("<script src=\"/assets/jira-todos.js\" defer></script>"));
        let jira_pos = html.find("id=\"jira-group\"").expect("jira group");
        let filter_pos = html.find("class=\"todo-filter\"").expect("todo filter");
        assert!(
            jira_pos < filter_pos,
            "Jira group must sit above the filter"
        );
        let skills_pos = html.find("/assets/skills.js").expect("skills.js");
        let jira_js_pos = html.find("/assets/jira-todos.js").expect("jira-todos.js");
        assert!(skills_pos < jira_js_pos, "jira-todos.js follows skills.js");

        let resp = router
            .oneshot(request_without_auth("/assets/jira-todos.js"))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let headers = resp.headers().clone();
        assert!(
            headers["content-type"]
                .to_str()
                .unwrap()
                .starts_with("text/javascript")
        );
        assert_eq!(headers["cache-control"], "no-store");
        assert_eq!(headers["content-security-policy"], "default-src 'self'");
        assert_eq!(headers["referrer-policy"], "no-referrer");
        assert_eq!(headers["x-content-type-options"], "nosniff");
        let js = read_body(resp).await;
        assert_eq!(js.as_bytes(), crate::web::assets::JIRA_TODOS_JS.as_bytes());
        assert!(js.contains("/api/jira/issues"));
        assert!(js.contains("refresh=1"));
        assert!(js.contains("window.dmuxaiStartDraft"));
        assert!(js.contains("window.open(url, '_blank', 'noopener,noreferrer')"));
        assert!(js.contains("data-category"));
        assert!(!js.contains("innerHTML"));
    }

    // TC-2411 / UX-2411: Start task opens a new conversation and fills the
    // composer draft without sending anything.
    #[test]
    fn tc_2411_start_task_prefills_draft() {
        let start_draft = asset_between(
            crate::web::assets::SESSION_JS,
            "window.dmuxaiStartDraft",
            "function sendPrompt",
        );
        assert!(
            start_draft.contains("command({ command: 'new_conversation' })"),
            "{start_draft}"
        );
        assert!(
            start_draft.contains("ui.input.value = draft"),
            "{start_draft}"
        );
        assert!(start_draft.contains("ui.input.focus()"), "{start_draft}");
        assert!(
            !start_draft.contains("submit"),
            "Start task must never submit: {start_draft}"
        );
        assert!(crate::web::assets::JIRA_TODOS_JS.contains("window.dmuxaiStartDraft"));
    }

    // TC-3422 / FR-3422: tokenless loopback GET /api/board/events is accepted,
    // while a token-required server rejects it without a token.
    #[tokio::test]
    async fn tc_3422_tokenless_loopback_board_events_accepted_and_token_required_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let board = state.join("board");
        let _ = crate::board::BoardStore::open(board.clone()).unwrap();
        let token = "board-sse-token-3222".to_string();

        let services_tokenless = DashboardServices {
            board_base: Some(board.clone()),
            ..Default::default()
        };
        let tokenless_access = WebAccess::loopback(
            token.clone(),
            false,
            IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            7420,
            crate::web::local_peer::shared_peer_source(),
        );
        let tokenless_router = build_router_with_directory_access(
            Arc::new(WorkspaceDirectory::single(test_hub(), services_tokenless)),
            tokenless_access,
        );
        let req = axum::http::Request::builder()
            .uri("/api/board/events?since=0")
            .header("Host", "localhost:7420")
            .header("Accept", "text/event-stream")
            .header("Sec-Fetch-Site", "same-origin")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = tokenless_router.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(
            resp.headers()
                .get(axum::http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .contains("text/event-stream")
        );

        let services_required = DashboardServices {
            board_base: Some(board),
            ..Default::default()
        };
        let required_access = WebAccess::loopback(
            token.clone(),
            true,
            IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            7420,
            crate::web::local_peer::shared_peer_source(),
        );
        let required_router = build_router_with_directory_access(
            Arc::new(WorkspaceDirectory::single(test_hub(), services_required)),
            required_access,
        );
        let req_missing = axum::http::Request::builder()
            .uri("/api/board/events?since=0")
            .header("Host", "localhost:7420")
            .header("Accept", "text/event-stream")
            .header("Sec-Fetch-Site", "same-origin")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp_missing = required_router.clone().oneshot(req_missing).await.unwrap();
        assert_eq!(resp_missing.status(), StatusCode::UNAUTHORIZED);

        // FR-3871 (#367): ?token= is refused on SSE when token is required;
        // a single-use ticket from POST /api/sse-ticket is accepted.
        let req_with_query_token = axum::http::Request::builder()
            .uri(format!("/api/board/events?since=0&token={token}"))
            .header("Host", "localhost:7420")
            .header("Accept", "text/event-stream")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp_with_query_token = required_router
            .clone()
            .oneshot(req_with_query_token)
            .await
            .unwrap();
        assert_eq!(resp_with_query_token.status(), StatusCode::UNAUTHORIZED);

        let ticket_resp = required_router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/sse-ticket",
                &token,
                r#"{"path":"/api/board/events"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(ticket_resp.status(), StatusCode::OK);
        let ticket_json: serde_json::Value =
            serde_json::from_str(&read_body(ticket_resp).await).unwrap();
        let ticket = ticket_json["ticket"].as_str().unwrap();

        let req_with_ticket = axum::http::Request::builder()
            .uri(format!("/api/board/events?since=0&ticket={ticket}"))
            .header("Host", "localhost:7420")
            .header("Accept", "text/event-stream")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp_with_ticket = required_router.oneshot(req_with_ticket).await.unwrap();
        assert_eq!(resp_with_ticket.status(), StatusCode::OK);
    }

    // TC-3871 / FR-3871 (#367): SSE tickets are single-use, path-bound, expire,
    // and `?token=` is refused on SSE routes when a token is required.
    #[tokio::test]
    async fn tc_3871_sse_ticket_single_use_expiry_path_binding_and_no_query_token() {
        let dir = tempfile::tempdir().unwrap();
        let board = dir.path().join("board");
        let _ = crate::board::BoardStore::open(board.clone()).unwrap();
        let token = "sse-ticket-secret-token-3871".to_owned();

        let services = DashboardServices {
            board_base: Some(board.clone()),
            ..Default::default()
        };
        let access = WebAccess::loopback(
            token.clone(),
            true,
            IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            7420,
            crate::web::local_peer::shared_peer_source(),
        );
        let tickets = access.sse_tickets.clone();
        let router = build_router_with_directory_access(
            Arc::new(WorkspaceDirectory::single(test_hub(), services)),
            access,
        );

        // 1. POST /api/sse-ticket requires auth and rejects non-SSE paths.
        let unauth = axum::http::Request::builder()
            .method("POST")
            .uri("/api/sse-ticket")
            .header("Host", "localhost:7420")
            .header("Content-Type", "application/json")
            .body(axum::body::Body::from(r#"{"path":"/api/events"}"#))
            .unwrap();
        assert_eq!(
            router.clone().oneshot(unauth).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );

        let bad_path = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/sse-ticket",
                &token,
                r#"{"path":"/api/state"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(bad_path.status(), StatusCode::BAD_REQUEST);

        // 2. Mint a ticket for /api/events and verify single-use + path binding.
        let mint_resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/sse-ticket",
                &token,
                r#"{"path":"/api/events"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(mint_resp.status(), StatusCode::OK);
        let mint_json: serde_json::Value =
            serde_json::from_str(&read_body(mint_resp).await).unwrap();
        let ticket = mint_json["ticket"].as_str().unwrap().to_owned();
        assert!(ticket.len() >= 32, "ticket must be random hex: {ticket}");
        assert_eq!(mint_json["expires_in_secs"], 60);

        // Wrong SSE path refused (401).
        let wrong_sse = axum::http::Request::builder()
            .uri(format!("/api/board/events?since=0&ticket={ticket}"))
            .header("Host", "localhost:7420")
            .header("Accept", "text/event-stream")
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            router.clone().oneshot(wrong_sse).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );

        // Non-SSE path with ticket refused (401).
        let non_sse = axum::http::Request::builder()
            .uri(format!("/api/state?ticket={ticket}"))
            .header("Host", "localhost:7420")
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            router.clone().oneshot(non_sse).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );

        // Correct SSE path succeeds once.
        let first_use = axum::http::Request::builder()
            .uri(format!("/api/events?ticket={ticket}"))
            .header("Host", "localhost:7420")
            .header("Accept", "text/event-stream")
            .body(axum::body::Body::empty())
            .unwrap();
        let first_resp = router.clone().oneshot(first_use).await.unwrap();
        assert_eq!(first_resp.status(), StatusCode::OK);
        assert!(
            first_resp
                .headers()
                .get(axum::http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .contains("text/event-stream")
        );

        // Second use of the same ticket is refused (401).
        let second_use = axum::http::Request::builder()
            .uri(format!("/api/events?ticket={ticket}"))
            .header("Host", "localhost:7420")
            .header("Accept", "text/event-stream")
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            router.clone().oneshot(second_use).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );

        // 3. Expired ticket is refused (401).
        let expired = tickets.mint_with_ttl("/api/events".to_owned(), Duration::ZERO);
        let expired_req = axum::http::Request::builder()
            .uri(format!("/api/events?ticket={expired}"))
            .header("Host", "localhost:7420")
            .header("Accept", "text/event-stream")
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            router.clone().oneshot(expired_req).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );

        // 4. `?token=` is refused on all SSE routes when token is required.
        for sse_uri in [
            format!("/api/events?token={token}"),
            format!("/api/board/events?since=0&token={token}"),
            format!("/api/runs/0123456789abcdef/stream?token={token}"),
            format!("/api/global/projects/demo/runs/0123456789abcdef/stream?token={token}"),
        ] {
            let req = axum::http::Request::builder()
                .uri(&sse_uri)
                .header("Host", "localhost:7420")
                .header("Accept", "text/event-stream")
                .body(axum::body::Body::empty())
                .unwrap();
            assert_eq!(
                router.clone().oneshot(req).await.unwrap().status(),
                StatusCode::UNAUTHORIZED,
                "expected 401 for ?token= on {sse_uri}"
            );
        }

        // 5. Authorization: Bearer header still works on SSE routes.
        let bearer_req = axum::http::Request::builder()
            .uri("/api/events")
            .header("Host", "localhost:7420")
            .header("Authorization", format!("Bearer {token}"))
            .header("Accept", "text/event-stream")
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            router.clone().oneshot(bearer_req).await.unwrap().status(),
            StatusCode::OK
        );

        // 6. Tokenless loopback SSE continues to work without a ticket or token.
        let tokenless_router = build_router_with_directory_access(
            Arc::new(WorkspaceDirectory::single(
                test_hub(),
                DashboardServices {
                    board_base: Some(board),
                    ..Default::default()
                },
            )),
            WebAccess::loopback(
                token,
                false,
                IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
                7420,
                crate::web::local_peer::shared_peer_source(),
            ),
        );
        let tokenless_req = axum::http::Request::builder()
            .uri("/api/events")
            .header("Host", "localhost:7420")
            .header("Accept", "text/event-stream")
            .header("Sec-Fetch-Site", "same-origin")
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            tokenless_router
                .oneshot(tokenless_req)
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );

        // 7. Request URI sanitizer strips query strings on /api/* paths.
        let uri_token: axum::http::Uri = "/api/state?token=supersecret".parse().unwrap();
        let uri_ticket: axum::http::Uri = "/api/events?ticket=onetimeticket".parse().unwrap();
        assert_eq!(
            crate::web::access::sanitize_request_uri_for_log(&uri_token),
            "/api/state"
        );
        assert_eq!(
            crate::web::access::sanitize_request_uri_for_log(&uri_ticket),
            "/api/events"
        );
    }

    // ---- SPEC-dashboard-feature-coverage tests ---------------------------

    /// Adds raw headers to a request (FR-3762 negative cases).
    fn with_headers(
        mut req: axum::http::Request<axum::body::Body>,
        extra: &[(&'static str, &str)],
    ) -> axum::http::Request<axum::body::Body> {
        for (name, value) in extra {
            req.headers_mut().insert(*name, value.parse().unwrap());
        }
        req
    }

    /// Header sets that must all be refused with 403 (FR-3762, same rule as
    /// board decisions): scripted, cross-site, no mode, empty mode, wrong marker.
    fn tc_3762_refused_header_sets() -> Vec<Vec<(&'static str, &'static str)>> {
        vec![
            vec![],
            vec![("X-Dmuxai-Human", "1")],
            vec![
                ("Sec-Fetch-Site", "same-origin"),
                ("Sec-Fetch-Mode", "cors"),
            ],
            vec![
                ("Sec-Fetch-Site", "cross-site"),
                ("Sec-Fetch-Mode", "cors"),
                ("X-Dmuxai-Human", "1"),
            ],
            vec![("Sec-Fetch-Site", "same-origin"), ("X-Dmuxai-Human", "1")],
            vec![
                ("Sec-Fetch-Site", "same-origin"),
                ("Sec-Fetch-Mode", " "),
                ("X-Dmuxai-Human", "1"),
            ],
            vec![
                ("Sec-Fetch-Site", "same-origin"),
                ("Sec-Fetch-Mode", "cors"),
                ("X-Dmuxai-Human", "0"),
            ],
        ]
    }

    // TC-3762 (FR-3762): skill pin approval is human-only.
    #[tokio::test]
    #[allow(clippy::await_holding_lock)] // env lock must serialize the whole test
    async fn tc_3762_skill_and_memory_approvals_need_human_headers() {
        use crate::memory::{MemoryStore, ProposalInput};

        let _env_guard = crate::state_path::test_env_lock();
        let _restore = TestEnvRestore::capture(&[
            "HOME",
            "XDG_CONFIG_HOME",
            "XDG_STATE_HOME",
            "DMUXAI_CONFIG",
            "DMUXAI_STATE_DIR",
        ]);
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let workspace = root.join("ws");
        let home = root.join("home");
        let config_home = root.join("config");
        let state = root.join("state");
        for dir in [&workspace, &home, &config_home.join("dmuxai"), &state] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let rev = "0123456789abcdef0123456789abcdef01234567";
        std::fs::write(
            config_home.join("dmuxai").join("dmuxai.toml"),
            format!(
                "[skills.sources.demo]\ngit = \"https://example.invalid/demo.git\"\nrev = \"{rev}\"\n\n[stages.implement]\nskills = [\"demo\"]\n"
            ),
        )
        .unwrap();
        // A synced checkout (FR-1502) so only the approval is missing.
        let checkout = workspace
            .join(".dmuxai")
            .join("skills-cache")
            .join(format!("demo-{rev}"));
        std::fs::create_dir_all(checkout.join(".git")).unwrap();
        std::fs::write(
            checkout.join("SKILL.md"),
            "---\nname: demo\ndescription: demo skill\n---\nDo the demo.\n",
        )
        .unwrap();
        // SAFETY: serialized by test_env_lock().
        unsafe {
            std::env::set_var("HOME", &home);
            std::env::set_var("XDG_CONFIG_HOME", &config_home);
            std::env::set_var("XDG_STATE_HOME", &state);
            std::env::set_var("DMUXAI_STATE_DIR", &state);
            std::env::remove_var("DMUXAI_CONFIG");
        }

        let vault = tempfile::tempdir().unwrap();
        let memory = MemoryHandle {
            store: MemoryStore::new(vault.path().to_path_buf()),
            project: "demo".to_owned(),
            dir: "cursor-workflow/memory".to_owned(),
            inject: true,
        };
        let token = "approvals-token-3762";
        let hub = DashboardHub::new(SnapshotSource::Tui, workspace.to_string_lossy().to_string());
        let services = DashboardServices {
            web_attached: true,
            memory: Some(memory.clone()),
            ..Default::default()
        };
        let router = build_router_with(hub, token.to_owned(), allowed_localhost(), services);

        let status_of_demo = |body: &str| -> String {
            let v: serde_json::Value = serde_json::from_str(body).unwrap();
            v["rows"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["skill"] == "demo")
                .map(|row| row["status"].as_str().unwrap().to_owned())
                .unwrap_or_default()
        };
        let approvals_file = workspace.join(".dmuxai").join("skill-approvals.json");
        let approve_body = r#"{"source":"demo"}"#;

        // Skill pin: every non-human header set is refused and changes nothing.
        let before = router
            .clone()
            .oneshot(json_request("GET", "/api/skills", token, ""))
            .await
            .unwrap();
        assert_eq!(before.status(), StatusCode::OK);
        assert_eq!(status_of_demo(&read_body(before).await), "needs approval");
        for headers in tc_3762_refused_header_sets() {
            let req = with_headers(
                json_request("POST", "/api/skills/approve", token, approve_body),
                &headers,
            );
            let resp = router.clone().oneshot(req).await.unwrap();
            assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{headers:?}");
            assert!(!approvals_file.exists(), "{headers:?} must not approve");
        }
        let human = router
            .clone()
            .oneshot(human_json_request(
                "POST",
                "/api/skills/approve",
                token,
                approve_body,
            ))
            .await
            .unwrap();
        assert_eq!(human.status(), StatusCode::OK);
        assert_eq!(status_of_demo(&read_body(human).await), "ok");
        assert!(
            std::fs::read_to_string(&approvals_file)
                .unwrap()
                .contains(rev)
        );
        // Boundary: an unknown source with the human headers is 400, not 403.
        let unknown = router
            .clone()
            .oneshot(human_json_request(
                "POST",
                "/api/skills/approve",
                token,
                r#"{"source":"nope"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(unknown.status(), StatusCode::BAD_REQUEST);

        // Memory proposals: approve and reject.
        let propose = |text: &str| -> String {
            memory
                .store
                .propose(
                    "demo",
                    "tc-3762",
                    &[ProposalInput {
                        target: "projects/demo.md".to_owned(),
                        text: text.to_owned(),
                    }],
                )
                .unwrap()
                .added[0]
                .id
                .clone()
        };
        let approve_id = propose("approve me via human headers");
        let reject_id = propose("reject me via human headers");
        for (id, action) in [(&approve_id, "approve"), (&reject_id, "reject")] {
            for headers in tc_3762_refused_header_sets() {
                let req = with_headers(
                    json_request(
                        "POST",
                        &format!("/api/memory/proposals/{id}/{action}"),
                        token,
                        "",
                    ),
                    &headers,
                );
                let resp = router.clone().oneshot(req).await.unwrap();
                assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{action} {headers:?}");
            }
        }
        assert_eq!(
            memory.store.list_pending().unwrap().len(),
            2,
            "refused requests must leave both proposals pending"
        );
        for (id, action) in [(&approve_id, "approve"), (&reject_id, "reject")] {
            let resp = router
                .clone()
                .oneshot(human_json_request(
                    "POST",
                    &format!("/api/memory/proposals/{id}/{action}"),
                    token,
                    "",
                ))
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK, "{action}");
        }
        assert!(memory.store.list_pending().unwrap().is_empty());
        // Save stays a normal write (not a human-only approval).
        let save = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/memory/save",
                token,
                r#"{"text":"plain save without human headers"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(save.status(), StatusCode::OK);
    }

    // TC-3761 (FR-3761): stage -> skill map GET/POST and view-only.
    #[tokio::test]
    #[allow(clippy::await_holding_lock)] // env lock must serialize the whole test
    async fn tc_3761_skills_map_get_post_and_view_only() {
        let _env_guard = crate::state_path::test_env_lock();
        let _restore = TestEnvRestore::capture(&[
            "HOME",
            "XDG_CONFIG_HOME",
            "XDG_STATE_HOME",
            "DMUXAI_CONFIG",
            "DMUXAI_STATE_DIR",
        ]);
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let workspace = root.join("ws");
        let home = root.join("home");
        let config_home = root.join("config");
        let state = root.join("state");
        for dir in [&workspace, &home, &config_home, &state] {
            std::fs::create_dir_all(dir).unwrap();
        }
        for name in ["alpha", "beta"] {
            let dir = workspace.join(".agents/skills").join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("SKILL.md"),
                format!("---\nname: {name}\ndescription: {name} skill\n---\nBody {name}.\n"),
            )
            .unwrap();
        }
        let toml_path = workspace.join("dmuxai.toml");
        std::fs::write(&toml_path, "[ui]\ntheme = \"dark\"\n").unwrap();
        // SAFETY: serialized by test_env_lock().
        unsafe {
            std::env::set_var("HOME", &home);
            std::env::set_var("XDG_CONFIG_HOME", &config_home);
            std::env::set_var("XDG_STATE_HOME", &state);
            std::env::set_var("DMUXAI_STATE_DIR", &state);
            std::env::remove_var("DMUXAI_CONFIG");
        }
        let token = "skills-map-token-3761";
        let make_router = |web_attached: bool| {
            let hub =
                DashboardHub::new(SnapshotSource::Tui, workspace.to_string_lossy().to_string());
            let services = DashboardServices {
                web_attached,
                trust_env: Some(crate::runtime_env::RuntimeEnv {
                    dmuxai_state_dir: Some(state.clone()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            build_router_with(hub, token.to_owned(), allowed_localhost(), services)
        };
        let router = make_router(true);

        // GET lists every known stage with its (empty) skills and no rows yet.
        let resp = router
            .clone()
            .oneshot(json_request("GET", "/api/skills", token, ""))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let v: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        let stages: Vec<&str> = v["stages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["stage"].as_str().unwrap())
            .collect();
        assert_eq!(stages, crate::stage_skills::KNOWN_STAGES.to_vec());
        // FR-4101 (#405): built-in skills are included even when no [stages] config exists.
        let initial_rows = v["rows"].as_array().unwrap();
        assert!(
            initial_rows.iter().all(|row| row["source"] == "builtin"),
            "expected only built-in rows before configuration: {v}"
        );
        assert!(v["stages"][0]["skills"].as_array().unwrap().is_empty());

        // POST writes the stage skills, keeps other keys, returns the new map.
        let body = serde_json::json!({"stage": "implement", "skills": [" alpha ", "", "beta"]})
            .to_string();
        let resp = router
            .clone()
            .oneshot(json_request("POST", "/api/skills", token, &body))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let v: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        let rows = v["rows"].as_array().unwrap();
        let configured_rows: Vec<_> = rows
            .iter()
            .filter(|row| row["source"] == "configured")
            .collect();
        assert_eq!(configured_rows.len(), 2, "{v}");
        assert!(rows.iter().all(|row| row["status"] == "ok"), "{v}");
        let text = std::fs::read_to_string(&toml_path).unwrap();
        let doc: toml::Value = toml::from_str(&text).unwrap();
        assert_eq!(doc["ui"]["theme"].as_str(), Some("dark"), "{text}");
        let saved: Vec<&str> = doc["stages"]["implement"]["skills"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap())
            .collect();
        assert_eq!(saved, ["alpha", "beta"]);

        // Failure: unknown stage is 400 and the file is untouched.
        let before = std::fs::read_to_string(&toml_path).unwrap();
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                "/api/skills",
                token,
                r#"{"stage":"nope","skills":["alpha"]}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert_eq!(std::fs::read_to_string(&toml_path).unwrap(), before);

        // View-only serve: reading works; FR-3761 says writes are refused.
        let view_only = make_router(false);
        let resp = view_only
            .clone()
            .oneshot(json_request("GET", "/api/skills", token, ""))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = view_only
            .oneshot(json_request(
                "POST",
                "/api/skills",
                token,
                r#"{"stage":"review","skills":["alpha"]}"#,
            ))
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "FR-3761: view-only serve must refuse POST /api/skills with 403"
        );
        let after = std::fs::read_to_string(&toml_path).unwrap();
        assert_eq!(after, before, "a refused view-only write changes nothing");
    }

    // TC-3758 (FR-3758): attachments API types, limits and names.
    #[tokio::test]
    async fn tc_3758_attachments_api_types_limits_and_names() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = std::fs::canonicalize(dir.path()).unwrap();
        let token = "att-token-3758".to_owned();
        let hub = DashboardHub::new(SnapshotSource::Tui, workspace.display().to_string());
        let services = DashboardServices {
            web_attached: true,
            ..DashboardServices::default()
        };
        let router = build_router_with(hub, token.clone(), allowed_localhost(), services);
        let get = |uri: String| {
            axum::http::Request::builder()
                .method("GET")
                .uri(uri)
                .header("Host", "localhost:7420")
                .header("Origin", "http://localhost:7420")
                .header("Authorization", format!("Bearer {token}"))
                .body(axum::body::Body::empty())
                .unwrap()
        };

        // Success: each supported type is stored with its mime and ext.
        let samples: [(&str, &str, Vec<u8>); 4] = [
            ("image/png", ".png", make_png()),
            ("image/jpeg", ".jpg", vec![0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3]),
            ("image/gif", ".gif", b"GIF89a-rest".to_vec()),
            ("image/webp", ".webp", b"RIFF\0\0\0\0WEBPrest".to_vec()),
        ];
        let mut first_name = String::new();
        for (mime, ext, bytes) in &samples {
            let resp = router
                .clone()
                .oneshot(raw_request(
                    "POST",
                    "/api/attachments",
                    &token,
                    bytes.clone(),
                ))
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::CREATED, "{mime}");
            let v: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
            let name = v["name"].as_str().unwrap().to_owned();
            assert_eq!(v["mime"], *mime);
            assert!(name.starts_with("web-") && name.ends_with(ext), "{name}");
            assert!(
                crate::web::attachments_api::is_valid_attachment_name(&name),
                "{name}"
            );
            if first_name.is_empty() {
                first_name = name;
            }
        }

        // Failure and boundary: wrong type, empty, exactly the limit, over it.
        let resp = router
            .clone()
            .oneshot(raw_request(
                "POST",
                "/api/attachments",
                &token,
                b"%PDF-1.4 not an image".to_vec(),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        let mut at_limit = make_png();
        at_limit.resize(crate::web::attachments_api::MAX_WEB_IMAGE_BYTES, 0);
        let resp = router
            .clone()
            .oneshot(raw_request("POST", "/api/attachments", &token, at_limit))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED, "exactly the limit");
        let mut over = make_png();
        over.resize(crate::web::attachments_api::MAX_WEB_IMAGE_BYTES + 1, 0);
        let resp = router
            .clone()
            .oneshot(raw_request("POST", "/api/attachments", &token, over))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);

        // Names with separators, `..`, encoded separators or a bad shape are refused.
        let uuid = "0123456789abcdef0123456789abcdef";
        for name in [
            "..".to_owned(),
            "..%2F..%2Fetc%2Fpasswd".to_owned(),
            "%2e%2e%2fsecret.png".to_owned(),
            "sub%2Fweb-x.png".to_owned(),
            "web-..%5Cx.png".to_owned(),
            format!("web-{uuid}.png.exe"),
            format!("web-{uuid}.txt"),
            format!("evil-{uuid}.png"),
            "web-x.png".to_owned(),
            // well-formed but never uploaded
            format!("web-{uuid}.png"),
        ] {
            let resp = router
                .clone()
                .oneshot(get(format!("/api/attachments/{name}")))
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::NOT_FOUND, "{name}");
        }
        let resp = router
            .clone()
            .oneshot(get(format!("/api/attachments/{first_name}")))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        // FR-3758: `DELETE /api/attachments/{name}` removes the stored upload
        // and returns 204; a second delete or subsequent GET returns 404.
        let delete = |name: &str| {
            axum::http::Request::builder()
                .method("DELETE")
                .uri(format!("/api/attachments/{name}"))
                .header("Host", "localhost:7420")
                .header("Origin", "http://localhost:7420")
                .header("Authorization", format!("Bearer {token}"))
                .body(axum::body::Body::empty())
                .unwrap()
        };
        let resp = router.clone().oneshot(delete(&first_name)).await.unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        let file = workspace
            .join(".dmuxai")
            .join("attachments")
            .join(&first_name);
        assert!(!file.exists(), "DELETE must remove the stored attachment");
        let resp = router.clone().oneshot(delete(&first_name)).await.unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let resp = router
            .clone()
            .oneshot(get(format!("/api/attachments/{first_name}")))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }

    // TC-3758 (FR-3758): DELETE /api/attachments/{name} rejects traversal and bad names.
    #[tokio::test]
    async fn tc_3758_attachment_delete_rejects_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = std::fs::canonicalize(dir.path()).unwrap();
        let outside = workspace.join("keep.txt");
        std::fs::write(&outside, b"do not delete").unwrap();
        let token = "att-del-trav".to_owned();
        let hub = DashboardHub::new(SnapshotSource::Tui, workspace.display().to_string());
        let services = DashboardServices {
            web_attached: true,
            ..DashboardServices::default()
        };
        let router = build_router_with(hub, token.clone(), allowed_localhost(), services);

        let resp = router
            .clone()
            .oneshot(raw_request("POST", "/api/attachments", &token, make_png()))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        let v: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        let saved_name = v["name"].as_str().unwrap().to_owned();
        let saved_file = workspace
            .join(".dmuxai")
            .join("attachments")
            .join(&saved_name);

        let del = |uri: &str| {
            axum::http::Request::builder()
                .method("DELETE")
                .uri(uri)
                .header("Host", "localhost:7420")
                .header("Origin", "http://localhost:7420")
                .header("Authorization", format!("Bearer {token}"))
                .body(axum::body::Body::empty())
                .unwrap()
        };

        for bad_uri in [
            "/api/attachments/..",
            "/api/attachments/..%2F..%2Fetc%2Fpasswd",
            "/api/attachments/%2e%2e%2fkeep.txt",
            "/api/attachments/sub%2Fweb-x.png",
            "/api/attachments/a%5Cb.png",
            "/api/attachments/web-x.png",
        ] {
            let resp = router.clone().oneshot(del(bad_uri)).await.unwrap();
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{bad_uri}");
        }
        // Multi-segment traversal does not match the single-segment route (404).
        let resp = router
            .clone()
            .oneshot(del("/api/attachments/../../etc/passwd"))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);

        // Well-formed but nonexistent attachment name returns 404.
        let missing = "/api/attachments/web-0123456789abcdef0123456789abcdef.png";
        let resp = router.clone().oneshot(del(missing)).await.unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);

        assert!(outside.is_file(), "outside file must not be touched");
        assert!(saved_file.is_file(), "valid upload must remain untouched");
    }

    // TC-3758 (FR-3758): DELETE /api/attachments/{name} enforces view-only (403),
    // token auth (401), and tokenless write guard (403).
    #[tokio::test]
    async fn tc_3758_attachment_delete_view_only_and_auth() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = std::fs::canonicalize(dir.path()).unwrap();
        let saved =
            crate::web::attachments_api::save_web_attachment(&workspace, &make_png()).unwrap();
        let token = "att-del-auth".to_owned();

        // View-only `serve` refuses DELETE with 403 and keeps the file.
        let view_only_router = build_router_with(
            DashboardHub::new(SnapshotSource::Tui, workspace.display().to_string()),
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                web_attached: false,
                ..DashboardServices::default()
            },
        );
        let resp = view_only_router
            .oneshot(
                axum::http::Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/attachments/{}", saved.name))
                    .header("Host", "localhost:7420")
                    .header("Origin", "http://localhost:7420")
                    .header("Authorization", format!("Bearer {token}"))
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert!(saved.path.is_file());

        // Token-required `--web` refuses missing/wrong token with 401.
        let web_router = build_router_with(
            DashboardHub::new(SnapshotSource::Tui, workspace.display().to_string()),
            token.clone(),
            allowed_localhost(),
            DashboardServices {
                web_attached: true,
                ..DashboardServices::default()
            },
        );
        let resp = web_router
            .oneshot(
                axum::http::Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/attachments/{}", saved.name))
                    .header("Host", "localhost:7420")
                    .header("Origin", "http://localhost:7420")
                    .header("Authorization", "Bearer wrong")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        assert!(saved.path.is_file());

        // Tokenless loopback `--web` enforces the same write guard as upload.
        let tokenless_access = WebAccess::loopback(
            token.clone(),
            false,
            IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            7420,
            crate::web::local_peer::shared_peer_source(),
        );
        let tokenless_router = build_router_with_directory_access(
            Arc::new(WorkspaceDirectory::single(
                DashboardHub::new(SnapshotSource::Tui, workspace.display().to_string()),
                DashboardServices {
                    web_attached: true,
                    ..DashboardServices::default()
                },
            )),
            tokenless_access,
        );
        // Without Origin or X-Dmuxai-Client -> 403.
        let resp = tokenless_router
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/attachments/{}", saved.name))
                    .header("Host", "localhost:7420")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert!(saved.path.is_file());

        // With X-Dmuxai-Client: 1 -> 204 and file removed.
        let resp = tokenless_router
            .oneshot(
                axum::http::Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/attachments/{}", saved.name))
                    .header("Host", "localhost:7420")
                    .header("X-Dmuxai-Client", "1")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        assert!(!saved.path.exists());
    }

    // TC-3911 / FR-3910, FR-3913: dashboard interview answers and confirmations
    // need the FR-3138 human headers (403 otherwise, nothing stored); a
    // view-only `serve` reads the questions but cannot answer. The session and
    // board assets send the human marker.
    #[tokio::test]
    #[allow(clippy::await_holding_lock)] // env lock must serialize the whole test
    async fn tc_3911_dashboard_human_only_answers() {
        use crate::graph::interview::{InterviewRecord, InterviewStore, NextStep};

        let _env_guard = crate::state_path::test_env_lock();
        let _restore = TestEnvRestore::capture(&["XDG_STATE_HOME", "DMUXAI_STATE_DIR"]);
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let workspace = root.join("ws");
        let state = root.join("state");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&state).unwrap();
        // SAFETY: serialized by test_env_lock().
        unsafe {
            std::env::set_var("XDG_STATE_HOME", &state);
            std::env::set_var("DMUXAI_STATE_DIR", &state);
        }
        let store = InterviewStore::open_default().unwrap();
        let id = "0123456789abcdef";
        let mut record = InterviewRecord::new(
            id.to_owned(),
            "run-3911".to_owned(),
            "conv-3911".to_owned(),
            None,
            &workspace,
            "add a CSV export",
            "codex",
            5,
        );
        record.apply_turn_reply(
            "❓ **Q1** - **Format**: Use CSV?\n\n➡️ Yes, CSV\n\n---\n❓ **Q2** - **Scope**: Admin only?\n\n➡️ Yes\n\n---\n",
        );
        store.save(&record).unwrap();
        let ws = workspace.to_string_lossy().to_string();
        let token = "interview-token-3911";
        let router = |attached: bool| {
            build_router_with(
                DashboardHub::new(SnapshotSource::Tui, ws.clone()),
                token.to_owned(),
                allowed_localhost(),
                DashboardServices {
                    web_attached: attached,
                    ..Default::default()
                },
            )
        };
        let web = router(true);
        let serve = router(false);
        let answer_uri = format!("/api/interviews/{id}/answer");
        let answer = r#"{"text":"1 yes, 2 no, every page"}"#;

        // Both surfaces read the round.
        for app in [&web, &serve] {
            let resp = app
                .clone()
                .oneshot(json_request("GET", "/api/interviews", token, ""))
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            let body: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
            assert_eq!(body["interviews"][0]["interview_id"], id);
            assert_eq!(
                body["interviews"][0]["questions"][0]["recommended"],
                "Yes, CSV"
            );
        }

        // Header-less or forged requests are refused and store nothing.
        for action in ["answer", "confirm"] {
            for headers in tc_3762_refused_header_sets() {
                let req = with_headers(
                    json_request(
                        "POST",
                        &format!("/api/interviews/{id}/{action}"),
                        token,
                        answer,
                    ),
                    &headers,
                );
                let resp = web.clone().oneshot(req).await.unwrap();
                assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{action} {headers:?}");
            }
        }
        assert_eq!(store.load(id).unwrap().next_step(), NextStep::AwaitAnswers);

        // View-only serve cannot answer, even with the human headers.
        let resp = serve
            .clone()
            .oneshot(human_json_request("POST", &answer_uri, token, answer))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert_eq!(store.load(id).unwrap().next_step(), NextStep::AwaitAnswers);

        // The owner in the browser answers: 200 and the answer is stored.
        let resp = web
            .clone()
            .oneshot(human_json_request("POST", &answer_uri, token, answer))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let stored = store.load(id).unwrap();
        assert_eq!(stored.next_step(), NextStep::NextRound);
        assert_eq!(stored.rounds[0].answered_by.as_deref(), Some("dashboard"));
        // A second answer to the same round is a conflict, not a silent overwrite.
        let resp = web
            .clone()
            .oneshot(human_json_request("POST", &answer_uri, token, answer))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);

        assert!(crate::web::assets::SESSION_JS.contains("'X-Dmuxai-Human': '1'"));
        assert!(crate::web::assets::SESSION_JS.contains("/api/interviews/"));
        assert!(crate::web::assets::BOARD_JS.contains("/api/interviews/"));
    }

    // SPEC-web-grill-card-palette-board FR-4000, FR-4001 / TC-4000
    #[test]
    fn tc_4000_interview_next_vocabulary_matches_server() {
        use crate::graph::interview::{NextStep, next_step_str};

        let canonical = [
            next_step_str(NextStep::TurnRunning),
            next_step_str(NextStep::AwaitAnswers),
            next_step_str(NextStep::NextRound),
            next_step_str(NextStep::AwaitConfirmation),
            next_step_str(NextStep::WriteDocs),
            next_step_str(NextStep::Done),
            next_step_str(NextStep::Cancelled),
        ];
        // Shared helper in app.js defines every canonical value.
        for val in canonical {
            assert!(
                crate::web::assets::APP_JS.contains(&format!("'{val}'")),
                "app.js missing canonical next value {val}"
            );
        }
        // Neither session.js nor board.js may use the drifted strings.
        for asset_name_and_src in [
            ("session.js", crate::web::assets::SESSION_JS),
            ("board.js", crate::web::assets::BOARD_JS),
        ] {
            assert!(
                !asset_name_and_src.1.contains("await_answers"),
                "{} still references drifted 'await_answers'",
                asset_name_and_src.0
            );
            assert!(
                !asset_name_and_src.1.contains("await_confirmation"),
                "{} still references drifted 'await_confirmation'",
                asset_name_and_src.0
            );
            assert!(
                asset_name_and_src.1.contains("dmuxaiInterviewState"),
                "{} must use shared dmuxaiInterviewState helper",
                asset_name_and_src.0
            );
        }
    }

    // SPEC-web-grill-card-palette-board FR-4000 / TC-4001
    #[tokio::test]
    async fn tc_4001_interviews_api_emits_canonical_next() {
        use crate::graph::interview::{InterviewRecord, NextStep, next_step_str};

        let dir = tempfile::tempdir().unwrap();
        let mut rec = InterviewRecord::new(
            "abcdef0123456789".to_owned(),
            "run-tc-4001".to_owned(),
            "conv-tc-4001".to_owned(),
            None,
            dir.path(),
            "add a helper",
            "codex",
            5,
        );
        rec.apply_turn_reply("❓ **Q1** - **Scope**: Keep it small?\n\n➡️ Yes, one file.\n");
        let json = rec.public_json(None);
        assert_eq!(json["next"], next_step_str(NextStep::AwaitAnswers));
        assert_eq!(json["next"], "answers");

        rec.record_answers("1 yes", "dashboard").unwrap();
        rec.apply_turn_reply("Decisions summary\nDMUXAI_INTERVIEW_DONE\n");
        let confirm_json = rec.public_json(None);
        assert_eq!(
            confirm_json["next"],
            next_step_str(NextStep::AwaitConfirmation)
        );
        assert_eq!(confirm_json["next"], "confirm");
    }

    // SPEC-web-grill-card-palette-board FR-4003 / TC-4003
    #[test]
    fn tc_4003_prompt_409_during_interview_is_actionable() {
        let src = include_str!("../app.rs");
        assert!(
            src.contains("answer or cancel it in the Grill interview card"),
            "409 message must tell the user where the interview card is and how to cancel"
        );
        assert!(
            src.contains("POST /api/interviews/{id}/cancel"),
            "409 message must name the existing cancel API endpoint"
        );
        assert!(
            src.contains("dmuxai interview show <id>"),
            "409 message must name the existing `dmuxai interview show <id>` CLI command"
        );
        assert!(
            !src.contains("dmuxai interview cancel"),
            "409 message must not reference non-existent `dmuxai interview cancel` CLI subcommand"
        );
    }

    // TC-1511 / FR-4101 (#405): GET /api/skills includes built-in `grilling`
    // as read-only rows for `interview` and `plan` even with no [stages] config;
    // missing bundles are reported as `missing`, never silently omitted.
    #[tokio::test]
    async fn tc_1511_builtin_skill_rows() {
        let dir = tempfile::tempdir().unwrap();
        let hub = DashboardHub::new(
            SnapshotSource::Tui,
            dir.path().to_string_lossy().into_owned(),
        );
        let token = "tok-skills-builtin";
        let router = build_router_with(
            hub,
            token.to_owned(),
            allowed_localhost(),
            DashboardServices {
                web_attached: true,
                ..DashboardServices::default()
            },
        );
        let resp = router
            .oneshot(json_request("GET", "/api/skills", token, ""))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let v: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        let rows = v["rows"].as_array().unwrap();
        for stage in ["interview", "plan"] {
            let row = rows
                .iter()
                .find(|r| r["stage"] == stage && r["skill"] == "grilling")
                .unwrap_or_else(|| panic!("expected built-in grilling row for stage {stage}"));
            assert_eq!(row["source"], "builtin");
            assert_eq!(row["readonly"], true);
            assert_eq!(row["status"], "ok");
        }

        // Missing bundle is reported as `missing`, never silently omitted.
        let missing_rows = crate::stage_skills::builtin_map_rows_from(&[], "", "");
        assert_eq!(missing_rows.len(), 2);
        assert!(
            missing_rows
                .iter()
                .all(|r| r.status == "missing" && r.readonly)
        );
    }

    // TC-873 / FR-4102 (#406): when the current workspace is outside $HOME,
    // GET /api/workspace includes the canonical workspace and its parent in
    // browse_roots, and GET /api/workspace/dirs at the workspace returns its
    // child directories and parent.
    #[tokio::test]
    async fn tc_873_workspace_outside_home_browse_roots() {
        let outer = tempfile::tempdir().unwrap();
        let ws_dir = outer.path().join("my-workspace");
        let child_dir = ws_dir.join("sub");
        std::fs::create_dir_all(&child_dir).unwrap();
        let canon_ws = std::fs::canonicalize(&ws_dir).unwrap();
        let canon_parent = canon_ws.parent().unwrap().to_path_buf();

        let hub = DashboardHub::new(SnapshotSource::Tui, canon_ws.to_string_lossy().into_owned());
        let token = "tok-ws-outside-home";
        let router = build_router_with(
            hub,
            token.to_owned(),
            allowed_localhost(),
            DashboardServices {
                web_attached: true,
                ..DashboardServices::default()
            },
        );

        let resp = router
            .clone()
            .oneshot(json_request("GET", "/api/workspace", token, ""))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let v: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        let roots: Vec<&str> = v["browse_roots"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|x| x.as_str())
            .collect();
        assert!(
            roots.contains(&canon_ws.to_string_lossy().as_ref()),
            "browse_roots must include canonical current workspace: {roots:?}"
        );
        assert!(
            roots.contains(&canon_parent.to_string_lossy().as_ref()),
            "browse_roots must include canonical workspace parent: {roots:?}"
        );

        let resp = router
            .oneshot(json_request("GET", "/api/workspace/dirs", token, ""))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let v: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        assert_eq!(v["path"], canon_ws.to_string_lossy().as_ref());
        assert_eq!(v["parent"], canon_parent.to_string_lossy().as_ref());
        let dirs: Vec<&str> = v["dirs"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|x| x.as_str())
            .collect();
        assert_eq!(dirs, vec!["sub"]);
    }

    // SPEC-spec-review-gate FR-4340, FR-4341 / TC-4340 (#421):
    // GET /api/spec-reviews lists pending reviews for this workspace, and
    // POST /api/spec-reviews/{review_id} enforces human headers, view-only
    // serve rejection, digest mismatch (409), empty request_changes feedback (400),
    // and updates the record on approve.
    #[tokio::test]
    async fn tc_4340_spec_reviews_api() {
        use crate::graph::spec_review::{ReviewStatus, SpecReviewRecord, SpecReviewStore};

        let tmp = tempfile::tempdir().unwrap();
        let ws_dir = tmp.path().join("ws");
        let state_dir = tmp.path().join("state");
        std::fs::create_dir_all(&ws_dir).unwrap();
        std::fs::create_dir_all(&state_dir).unwrap();

        let store = SpecReviewStore::new(&state_dir);
        let review_id = "graph-tc-4340";
        let record = SpecReviewRecord {
            review_id: review_id.to_owned(),
            graph_id: review_id.to_owned(),
            run_id: "run-tc-4340".to_owned(),
            workspace: ws_dir.to_string_lossy().into_owned(),
            prompt_summary: "Fix dashboard spec review".to_owned(),
            spec_paths: vec!["docs/specs/SPEC-spec-review-gate.md".to_owned()],
            spec_digest: "deadbeef01234567".to_owned(),
            round: 1,
            max_rounds: 5,
            status: ReviewStatus::Pending,
            created_ms: 1_700_000_000_000,
            updated_ms: 1_700_000_000_000,
            board_item_id: None,
            verdict: None,
            by: None,
            feedback: None,
            decided_ms: None,
            owner_pid: None,
            owner_pid_start_time: None,
        };
        store.create(&record).unwrap();

        let make_services = |web_attached: bool| DashboardServices {
            web_attached,
            trust_env: Some(crate::runtime_env::RuntimeEnv {
                dmuxai_state_dir: Some(state_dir.clone()),
                ..Default::default()
            }),
            ..Default::default()
        };

        let token = "tok-spec-review";
        let hub = DashboardHub::new(SnapshotSource::Tui, ws_dir.to_string_lossy().into_owned());
        let router = build_router_with(
            hub,
            token.to_owned(),
            allowed_localhost(),
            make_services(true),
        );

        // 1. GET /api/spec-reviews lists the pending review.
        let resp = router
            .clone()
            .oneshot(json_request("GET", "/api/spec-reviews", token, ""))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let list_json: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        let reviews = list_json["reviews"].as_array().unwrap();
        assert_eq!(reviews.len(), 1);
        assert_eq!(reviews[0]["review_id"], review_id);
        assert_eq!(reviews[0]["spec_digest"], "deadbeef01234567");
        assert_eq!(reviews[0]["round"], 1);

        let decide_uri = format!("/api/spec-reviews/{review_id}");

        // 2. Missing human headers -> 403.
        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                &decide_uri,
                token,
                r#"{"verdict":"approve","spec_digest":"deadbeef01234567"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        let human_post = |body: &str| {
            Request::builder()
                .method("POST")
                .uri(&decide_uri)
                .header("Host", "localhost:7420")
                .header("Origin", "http://localhost:7420")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .header("sec-fetch-site", "same-origin")
                .header("sec-fetch-mode", "cors")
                .header("x-dmuxai-human", "1")
                .body(axum::body::Body::from(body.to_owned()))
                .unwrap()
        };

        // 3. View-only `dmuxai serve` (web_attached = false) -> 403.
        let view_only_hub =
            DashboardHub::new(SnapshotSource::Tui, ws_dir.to_string_lossy().into_owned());
        let view_only_router = build_router_with(
            view_only_hub,
            token.to_owned(),
            allowed_localhost(),
            make_services(false),
        );
        let resp = view_only_router
            .oneshot(human_post(
                r#"{"verdict":"approve","spec_digest":"deadbeef01234567"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        // 4. Digest mismatch -> 409.
        let resp = router
            .clone()
            .oneshot(human_post(
                r#"{"verdict":"approve","spec_digest":"0000000000000000"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);

        // 5. request_changes without feedback -> 400.
        let resp = router
            .clone()
            .oneshot(human_post(
                r#"{"verdict":"request_changes","text":"   ","spec_digest":"deadbeef01234567"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        // 5b. Workspace mismatch on POST -> 404 (FR-4342).
        let other_ws = tmp.path().join("other-ws");
        std::fs::create_dir_all(&other_ws).unwrap();
        let other_hub =
            DashboardHub::new(SnapshotSource::Tui, other_ws.to_string_lossy().into_owned());
        let other_router = build_router_with(
            other_hub,
            token.to_owned(),
            allowed_localhost(),
            make_services(true),
        );
        let resp = other_router
            .oneshot(human_post(
                r#"{"verdict":"approve","spec_digest":"deadbeef01234567"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert_eq!(store.load(review_id).unwrap().status, ReviewStatus::Pending);

        // 6. Valid approve -> 200 and updates record.
        let resp = router
            .clone()
            .oneshot(human_post(
                r#"{"verdict":"approve","spec_digest":"deadbeef01234567"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let decided = store.load(review_id).unwrap();
        assert_eq!(decided.status, ReviewStatus::Approved);

        // 7. Default GET /api/spec-reviews omits decided records, while ?graph_id= returns it (FR-4342).
        let resp = router
            .clone()
            .oneshot(json_request("GET", "/api/spec-reviews", token, ""))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let pending_json: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        assert!(pending_json["reviews"].as_array().unwrap().is_empty());

        let resp = router
            .clone()
            .oneshot(json_request(
                "GET",
                &format!("/api/spec-reviews?graph_id={review_id}"),
                token,
                "",
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let decided_json: serde_json::Value = serde_json::from_str(&read_body(resp).await).unwrap();
        let decided_reviews = decided_json["reviews"].as_array().unwrap();
        assert_eq!(decided_reviews.len(), 1);
        assert_eq!(decided_reviews[0]["status"], "approved");
    }

    fn http_spec_review(
        id: &str,
        workspace: &std::path::Path,
        created_ms: u64,
    ) -> crate::graph::spec_review::SpecReviewRecord {
        use crate::graph::spec_review::{ReviewStatus, SpecReviewRecord};
        SpecReviewRecord {
            review_id: id.to_owned(),
            graph_id: id.to_owned(),
            run_id: "not-a-run-id".to_owned(),
            workspace: workspace.to_string_lossy().into_owned(),
            prompt_summary: format!("review {id}"),
            spec_paths: vec!["docs/specs/SPEC-sample.md".to_owned()],
            spec_digest: "digest-4580".to_owned(),
            round: 1,
            max_rounds: 5,
            status: ReviewStatus::Pending,
            created_ms,
            updated_ms: created_ms,
            board_item_id: None,
            verdict: None,
            by: None,
            feedback: None,
            decided_ms: None,
            owner_pid: None,
            owner_pid_start_time: None,
        }
    }

    // TC-4601 / FR-4601, FR-4342: default list stays workspace-scoped; scope=all
    // lists every pending review and flags orphans, without spec file content.
    #[tokio::test]
    async fn tc_4601_spec_reviews_scope_all_lists_orphans() {
        use crate::graph::spec_review::SpecReviewStore;

        let tmp = tempfile::tempdir().unwrap();
        let ws_dir = tmp.path().join("ws");
        let other_ws = tmp.path().join("other-ws");
        let state_dir = tmp.path().join("state");
        std::fs::create_dir_all(ws_dir.join("docs/specs")).unwrap();
        std::fs::create_dir_all(other_ws.join("docs/specs")).unwrap();
        std::fs::create_dir_all(&state_dir).unwrap();
        let marker = "SYNTHETIC_SPEC_BODY_4581";
        std::fs::write(
            other_ws.join("docs/specs/SPEC-sample.md"),
            format!("# Sample\n\n{marker}\n"),
        )
        .unwrap();

        let store = SpecReviewStore::new(&state_dir);
        let mut local = http_spec_review("local-tc-4581", &ws_dir, 1);
        local.prompt_summary = "Local pending spec".to_owned();
        store.create(&local).unwrap();

        let pid = std::process::id();
        let start = crate::run_journal::process_start_time(pid);
        let mut live = http_spec_review("live-tc-4581", &other_ws, 2);
        live.prompt_summary = "Live pending spec".to_owned();
        live.owner_pid = Some(pid);
        live.owner_pid_start_time = start;
        store.create(&live).unwrap();

        let mut child = std::process::Command::new("true")
            .spawn()
            .expect("spawn true");
        let dead = child.id();
        let _ = child.wait();
        let mut orphan = http_spec_review("orphan-tc-4581", &other_ws, 3);
        orphan.prompt_summary = "Orphan pending spec".to_owned();
        orphan.owner_pid = Some(dead);
        orphan.owner_pid_start_time = Some(u64::MAX);
        store.create(&orphan).unwrap();

        let token = "tok-spec-4581";
        let services = DashboardServices {
            web_attached: true,
            trust_env: Some(crate::runtime_env::RuntimeEnv {
                dmuxai_state_dir: Some(state_dir.clone()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let hub = DashboardHub::new(SnapshotSource::Tui, ws_dir.to_string_lossy().into_owned());
        let router = build_router_with(hub, token.to_owned(), allowed_localhost(), services);

        let resp = router
            .clone()
            .oneshot(json_request("GET", "/api/spec-reviews", token, ""))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let default_body = read_body(resp).await;
        assert!(!default_body.contains(marker), "{default_body}");
        let default_json: serde_json::Value = serde_json::from_str(&default_body).unwrap();
        let default_reviews = default_json["reviews"].as_array().unwrap();
        assert_eq!(default_reviews.len(), 1);
        assert_eq!(default_reviews[0]["review_id"], "local-tc-4581");
        assert!(default_reviews[0].get("orphaned").is_none());
        assert!(default_reviews[0].get("orphan_reason").is_none());

        let resp = router
            .oneshot(json_request(
                "GET",
                "/api/spec-reviews?scope=all",
                token,
                "",
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let all_body = read_body(resp).await;
        assert!(!all_body.contains(marker), "{all_body}");
        let all_json: serde_json::Value = serde_json::from_str(&all_body).unwrap();
        let reviews = all_json["reviews"].as_array().unwrap();
        assert_eq!(reviews.len(), 3);
        let find = |id: &str| reviews.iter().find(|r| r["review_id"] == id).unwrap();
        let local_row = find("local-tc-4581");
        let live_row = find("live-tc-4581");
        let orphan_row = find("orphan-tc-4581");
        assert_eq!(local_row["orphaned"], false);
        assert!(local_row["orphan_reason"].is_null());
        assert_eq!(live_row["orphaned"], false);
        assert!(live_row["orphan_reason"].is_null());
        assert_eq!(orphan_row["orphaned"], true);
        assert_eq!(orphan_row["orphan_reason"], "owner process exited");
        assert_eq!(orphan_row["prompt_summary"], "Orphan pending spec");
        assert!(orphan_row.get("content").is_none());
    }

    // TC-4602 / FR-4602, FR-3708: scope=all decides another workspace; orphans
    // cannot be approved, dismiss cancels them, reject still works.
    #[tokio::test]
    async fn tc_4602_spec_review_scope_all_decide_and_dismiss() {
        use crate::board::{AddItemRequest, BoardSpecReview, BoardStore, Kind, Lane};
        use crate::graph::spec_review::{ReviewStatus, SpecReviewStore};

        let tmp = tempfile::tempdir().unwrap();
        let ws_dir = tmp.path().join("ws");
        let other_ws = tmp.path().join("other-ws");
        let state_dir = tmp.path().join("state");
        std::fs::create_dir_all(&ws_dir).unwrap();
        std::fs::create_dir_all(&other_ws).unwrap();
        std::fs::create_dir_all(&state_dir).unwrap();

        let board_base = state_dir.join("board");
        let board = BoardStore::open(board_base.clone()).unwrap();
        let item = board
            .add(AddItemRequest {
                title: "Linked spec review".to_owned(),
                summary: String::new(),
                kind: Kind::Feature,
                grade: None,
                lane: Some(Lane::InProgress),
                source_bot: Some("bot".to_owned()),
                source_channel: None,
                source_ref: None,
                workspace: Some(other_ws.clone()),
                recommendation: None,
                options: vec![],
                plan_hash: None,
                key: None,
                by: "bot:test".to_owned(),
                state_root: state_dir.clone(),
            })
            .unwrap();

        let store = SpecReviewStore::new(&state_dir);
        let pid = std::process::id();
        let start = crate::run_journal::process_start_time(pid);
        let mut child = std::process::Command::new("true")
            .spawn()
            .expect("spawn true");
        let dead = child.id();
        let _ = child.wait();

        let mut live = http_spec_review("live-tc-4582", &other_ws, 1);
        live.owner_pid = Some(pid);
        live.owner_pid_start_time = start;
        store.create(&live).unwrap();

        let mut orphan = http_spec_review("orphan-tc-4582", &other_ws, 2);
        orphan.owner_pid = Some(dead);
        orphan.owner_pid_start_time = Some(u64::MAX);
        orphan.board_item_id = Some(item.id.clone());
        store.create(&orphan).unwrap();
        board
            .set_spec_review(
                &item.id,
                BoardSpecReview {
                    review_id: orphan.review_id.clone(),
                    status: ReviewStatus::Pending,
                    round: 1,
                    spec_paths: orphan.spec_paths.clone(),
                    spec_digest: orphan.spec_digest.clone(),
                },
                None,
            )
            .unwrap();

        let mut reject_orphan = http_spec_review("reject-tc-4582", &other_ws, 3);
        reject_orphan.owner_pid = Some(dead);
        reject_orphan.owner_pid_start_time = Some(u64::MAX);
        store.create(&reject_orphan).unwrap();

        let token = "tok-spec-4582";
        let services = |web_attached: bool| DashboardServices {
            web_attached,
            trust_env: Some(crate::runtime_env::RuntimeEnv {
                dmuxai_state_dir: Some(state_dir.clone()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let hub = DashboardHub::new(SnapshotSource::Tui, ws_dir.to_string_lossy().into_owned());
        let router = build_router_with(hub, token.to_owned(), allowed_localhost(), services(true));

        let live_uri = "/api/spec-reviews/live-tc-4582";
        let orphan_uri = "/api/spec-reviews/orphan-tc-4582";
        let reject_uri = "/api/spec-reviews/reject-tc-4582";
        let approve = r#"{"verdict":"approve","spec_digest":"digest-4580"}"#;
        let changes =
            r#"{"verdict":"request_changes","text":"add a case","spec_digest":"digest-4580"}"#;
        let dismiss = r#"{"verdict":"dismiss"}"#;
        let reject = r#"{"verdict":"reject","spec_digest":"digest-4580"}"#;

        let resp = router
            .clone()
            .oneshot(human_json_request("POST", live_uri, token, approve))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            store.load("live-tc-4582").unwrap().status,
            ReviewStatus::Pending
        );

        let resp = router
            .clone()
            .oneshot(json_request(
                "POST",
                &format!("{orphan_uri}?scope=all"),
                token,
                approve,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        let view_hub =
            DashboardHub::new(SnapshotSource::Tui, ws_dir.to_string_lossy().into_owned());
        let view_router = build_router_with(
            view_hub,
            token.to_owned(),
            allowed_localhost(),
            services(false),
        );
        let resp = view_router
            .oneshot(human_json_request(
                "POST",
                &format!("{orphan_uri}?scope=all"),
                token,
                approve,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        let resp = router
            .clone()
            .oneshot(human_json_request(
                "POST",
                &format!("{orphan_uri}?scope=all"),
                token,
                approve,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let approve_body = read_body(resp).await;
        assert!(
            approve_body.contains("run is no longer running; dismiss it"),
            "{approve_body}"
        );
        assert_eq!(
            store.load("orphan-tc-4582").unwrap().status,
            ReviewStatus::Pending
        );

        let resp = router
            .clone()
            .oneshot(human_json_request(
                "POST",
                &format!("{orphan_uri}?scope=all"),
                token,
                changes,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let changes_body = read_body(resp).await;
        assert!(
            changes_body.contains("run is no longer running; dismiss it"),
            "{changes_body}"
        );

        let resp = router
            .clone()
            .oneshot(human_json_request(
                "POST",
                &format!("{live_uri}?scope=all"),
                token,
                dismiss,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let live_body = read_body(resp).await;
        assert!(
            live_body.contains("run may still be active; reject it instead"),
            "{live_body}"
        );
        assert_eq!(
            store.load("live-tc-4582").unwrap().status,
            ReviewStatus::Pending
        );

        let resp = router
            .clone()
            .oneshot(human_json_request(
                "POST",
                &format!("{reject_uri}?scope=all"),
                token,
                reject,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let rejected = store.load("reject-tc-4582").unwrap();
        assert_eq!(rejected.status, ReviewStatus::Rejected);

        let resp = router
            .oneshot(human_json_request(
                "POST",
                &format!("{orphan_uri}?scope=all"),
                token,
                dismiss,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let dismissed_json: serde_json::Value =
            serde_json::from_str(&read_body(resp).await).unwrap();
        assert_eq!(dismissed_json["status"], "cancelled");
        assert_eq!(dismissed_json["by"], "owner");
        assert!(dismissed_json.get("verdict").is_none() || dismissed_json["verdict"].is_null());
        assert!(dismissed_json["decided_ms"].is_number());
        let dismissed = store.load("orphan-tc-4582").unwrap();
        assert_eq!(dismissed.status, ReviewStatus::Cancelled);
        assert_eq!(dismissed.by.as_deref(), Some("owner"));
        assert!(dismissed.verdict.is_none());
        assert!(dismissed.feedback.is_none());
        let linked = board.get(&item.id).unwrap();
        assert_eq!(
            linked.spec_review.as_ref().map(|review| review.status),
            Some(ReviewStatus::Cancelled)
        );
    }
}
