use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use serde_json::{Value, json};
use tokio::{io::AsyncWriteExt, sync::mpsc, task::JoinHandle, time::Duration};

use super::{
    AdapterError, Agent, AgentAdapter, AgentError, AgentEvent, AgentOutput, AgentRequest,
    ModelInfo, OutputContext, PLAN_ONLY_APPROVAL_NOTICE, SpawnedAdapter, TurnPolicy,
    implement_outcome::{
        ImplementTurnTracker, asks_for_approval, is_plan_approval_request,
        is_plan_only_implement_outcome, is_plan_review_response,
    },
    map_send_error, prompt_with_image_tokens,
};
use std::time::{SystemTime, UNIX_EPOCH};

use dmuxai::process::{apply_child_cwd_tokio, headless_command, resolve_program};

const COMMAND_CHANNEL_CAPACITY: usize = 8;
const STDERR_HISTORY_CAPACITY: usize = 8;
const AGY_BINARY_OVERRIDE: &str = "DMUXAI_AGY_BIN";
const AGY_MODEL_CACHE_TTL_SECS: u64 = 24 * 60 * 60;
const AGY_IDLE_TIMEOUT_ENV: &str = "DMUXAI_AGY_IDLE_TIMEOUT_SECS";
const AGY_IDLE_TIMEOUT_DEFAULT_SECS: u64 = 300;
const AGY_RESULT_GRACE_SECS: u64 = 3;
const AGY_RESULT_GRACE: Duration = Duration::from_secs(AGY_RESULT_GRACE_SECS);
const AGY_PLAN_ONLY_MAX_ATTEMPTS: usize = 2;
const AGY_LIST_MODELS_TIMEOUT: Duration = Duration::from_secs(10);

/// Resolves the idle timeout from `DMUXAI_AGY_IDLE_TIMEOUT_SECS`.
///
/// `None` disables the timeout; `0` also disables it; any other value is used
/// verbatim when positive and valid, and falls back to the default otherwise.
fn parse_idle_timeout_secs(raw: Option<&str>) -> Option<u64> {
    let Some(raw) = raw else {
        return Some(AGY_IDLE_TIMEOUT_DEFAULT_SECS);
    };
    if raw.trim() == "0" {
        return None;
    }
    Some(
        raw.trim()
            .parse::<u64>()
            .ok()
            .filter(|secs| *secs > 0)
            .unwrap_or(AGY_IDLE_TIMEOUT_DEFAULT_SECS),
    )
}

fn agy_idle_timeout_secs() -> Option<u64> {
    parse_idle_timeout_secs(std::env::var(AGY_IDLE_TIMEOUT_ENV).ok().as_deref())
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct CachedAgyModels {
    pub timestamp_secs: u64,
    pub models: Vec<ModelInfo>,
}

pub(crate) fn agy_models_cache_path() -> io::Result<PathBuf> {
    if let Some(base) = std::env::var_os("XDG_STATE_HOME") {
        return Ok(PathBuf::from(base).join("dmuxai").join("agy-models.json"));
    }
    let home = std::env::var_os("HOME").ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "neither XDG_STATE_HOME nor HOME is configured",
        )
    })?;
    Ok(PathBuf::from(home)
        .join(".local")
        .join("state")
        .join("dmuxai")
        .join("agy-models.json"))
}

pub(crate) fn read_disk_cache(
    path: &Path,
    now_secs: u64,
    ttl_secs: u64,
) -> Option<(Vec<ModelInfo>, bool)> {
    let content = std::fs::read_to_string(path).ok()?;
    let cached: CachedAgyModels = serde_json::from_str(&content).ok()?;
    let is_fresh = now_secs.saturating_sub(cached.timestamp_secs) < ttl_secs;
    Some((cached.models, is_fresh))
}

pub(crate) fn write_disk_cache(
    path: &Path,
    models: &[ModelInfo],
    timestamp_secs: u64,
) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let cached = CachedAgyModels {
        timestamp_secs,
        models: models.to_vec(),
    };
    let json = serde_json::to_string_pretty(&cached)?;
    std::fs::write(path, json)?;
    Ok(())
}

fn current_timestamp_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[allow(clippy::large_enum_variant)]
enum AgyCommand {
    Send(AgentRequest),
    Cancel,
    ListModels,
    SelectModel(String),
}

pub struct AgyAdapter {
    command_tx: mpsc::Sender<AgyCommand>,
}

impl AgentAdapter for AgyAdapter {
    fn agent(&self) -> Agent {
        Agent::Agy
    }

    fn send(&self, request: AgentRequest) -> Result<(), AdapterError> {
        self.command_tx
            .try_send(AgyCommand::Send(request))
            .map_err(map_send_error)
    }

    fn cancel(&self) -> Result<(), AdapterError> {
        self.command_tx
            .try_send(AgyCommand::Cancel)
            .map_err(map_send_error)
    }

    fn request_models(&self) -> Result<(), AdapterError> {
        self.command_tx
            .try_send(AgyCommand::ListModels)
            .map_err(map_send_error)
    }

    fn select_model(&self, model: String) -> Result<(), AdapterError> {
        self.command_tx
            .try_send(AgyCommand::SelectModel(model))
            .map_err(map_send_error)
    }
}

pub fn spawn_agy_adapter(event_tx: mpsc::Sender<AgentOutput>, cwd: PathBuf) -> SpawnedAdapter {
    let (command_tx, command_rx) = mpsc::channel(COMMAND_CHANNEL_CAPACITY);
    let worker = tokio::spawn(runtime_loop(command_rx, event_tx, cwd));
    (Box::new(AgyAdapter { command_tx }), worker)
}

async fn runtime_loop(
    mut command_rx: mpsc::Receiver<AgyCommand>,
    event_tx: mpsc::Sender<AgentOutput>,
    cwd: PathBuf,
) {
    let mut active: Option<ActiveTurn> = None;
    let mut selected_model: Option<String> = None;
    let memory_models_cache = std::sync::Arc::new(std::sync::Mutex::new(None));

    loop {
        if active.is_none() {
            let Some(command) = command_rx.recv().await else {
                break;
            };
            match command {
                AgyCommand::Send(request) => {
                    active = Some(spawn_turn(
                        request,
                        selected_model.clone(),
                        cwd.clone(),
                        event_tx.clone(),
                    ));
                }
                AgyCommand::Cancel => {}
                AgyCommand::ListModels => {
                    let now = current_timestamp_secs();
                    let cache_path = agy_models_cache_path().ok();

                    let (cached_models, is_fresh) = {
                        let mem = memory_models_cache.lock().unwrap().clone();
                        if let Some(models) = mem {
                            (Some(models), true)
                        } else if let Some(ref path) = cache_path {
                            if let Some((disk_models, fresh)) =
                                read_disk_cache(path, now, AGY_MODEL_CACHE_TTL_SECS)
                            {
                                *memory_models_cache.lock().unwrap() = Some(disk_models.clone());
                                (Some(disk_models), fresh)
                            } else {
                                (None, false)
                            }
                        } else {
                            (None, false)
                        }
                    };

                    if let Some(models) = cached_models {
                        send_event(
                            &event_tx,
                            None,
                            AgentEvent::ModelsListed {
                                models,
                                selected: selected_model.clone(),
                                selected_effort: None,
                            },
                        )
                        .await;

                        if !is_fresh {
                            let event_tx_clone = event_tx.clone();
                            let cwd_clone = cwd.clone();
                            let selected_model_clone = selected_model.clone();
                            let cache_path_clone = cache_path.clone();
                            let memory_cache_clone = memory_models_cache.clone();
                            tokio::spawn(async move {
                                let program = resolve_program(AGY_BINARY_OVERRIDE, "agy");
                                if let Some(fresh_models) = fetch_agy_models_from_cli(
                                    &program,
                                    &cwd_clone,
                                    AGY_LIST_MODELS_TIMEOUT,
                                )
                                .await
                                {
                                    *memory_cache_clone.lock().unwrap() =
                                        Some(fresh_models.clone());
                                    if let Some(ref path) = cache_path_clone {
                                        let _ = write_disk_cache(
                                            path,
                                            &fresh_models,
                                            current_timestamp_secs(),
                                        );
                                    }
                                    send_event(
                                        &event_tx_clone,
                                        None,
                                        AgentEvent::ModelsListed {
                                            models: fresh_models,
                                            selected: selected_model_clone,
                                            selected_effort: None,
                                        },
                                    )
                                    .await;
                                }
                            });
                        }
                    } else {
                        let event_tx_clone = event_tx.clone();
                        let cwd_clone = cwd.clone();
                        let selected_model_clone = selected_model.clone();
                        let cache_path_clone = cache_path.clone();
                        let memory_cache_clone = memory_models_cache.clone();
                        tokio::spawn(async move {
                            let fresh_models = list_models(&cwd_clone).await;
                            *memory_cache_clone.lock().unwrap() = Some(fresh_models.clone());
                            if let Some(ref path) = cache_path_clone {
                                let _ =
                                    write_disk_cache(path, &fresh_models, current_timestamp_secs());
                            }
                            send_event(
                                &event_tx_clone,
                                None,
                                AgentEvent::ModelsListed {
                                    models: fresh_models,
                                    selected: selected_model_clone,
                                    selected_effort: None,
                                },
                            )
                            .await;
                        });
                    }
                }
                AgyCommand::SelectModel(model) => {
                    if let Err(error) =
                        dmuxai::model_policy::validate_model_for_runner("agy", &model)
                    {
                        send_event(
                            &event_tx,
                            None,
                            AgentEvent::Error(AgentError::model_unavailable(error)),
                        )
                        .await;
                    } else {
                        selected_model = Some(model.clone());
                        send_event(&event_tx, None, AgentEvent::ModelSelected(model)).await;
                    }
                }
            }
            continue;
        }

        let turn = &mut active.as_mut().expect("checked above").handle;
        tokio::select! {
            _ = turn => {
                active = None;
            }
            command = command_rx.recv() => {
                match command {
                    Some(AgyCommand::Cancel) => {
                        stop_turn(active.take(), &event_tx).await;
                    }
                    Some(AgyCommand::Send(request)) => {
                        let context = OutputContext::from(&request);
                        send_event(
                            &event_tx,
                            Some(&context),
                            AgentEvent::Error(AgentError::provider(
                                "AGY is already running a turn; cancel it before sending another prompt",
                            )),
                        ).await;
                    }
                    Some(AgyCommand::ListModels) => {
                        send_event(
                            &event_tx,
                            None,
                            AgentEvent::Notice(
                                "finish or cancel the AGY turn before loading models".to_owned(),
                            ),
                        ).await;
                    }
                    Some(AgyCommand::SelectModel(_)) => {
                        send_event(
                            &event_tx,
                            None,
                            AgentEvent::Notice(
                                "finish or cancel the AGY turn before changing models".to_owned(),
                            ),
                        ).await;
                    }
                    None => {
                        stop_turn(active.take(), &event_tx).await;
                        break;
                    }
                }
            }
        }
    }
}

fn spawn_turn(
    request: AgentRequest,
    selected_model: Option<String>,
    cwd: PathBuf,
    event_tx: mpsc::Sender<AgentOutput>,
) -> ActiveTurn {
    let leg_cwd = super::request_cwd(&cwd, &request);
    let context = OutputContext::from(&request);
    let error_context = context.clone();
    let handle = tokio::spawn(async move {
        if let Err(error) = run_turn(&request, selected_model, &leg_cwd, &event_tx).await {
            send_event(&event_tx, Some(&error_context), AgentEvent::Error(error)).await;
        }
    });
    ActiveTurn { handle, context }
}

struct ActiveTurn {
    handle: JoinHandle<()>,
    context: OutputContext,
}

async fn stop_turn(turn: Option<ActiveTurn>, event_tx: &mpsc::Sender<AgentOutput>) {
    if let Some(turn) = turn {
        turn.handle.abort();
        let _ = turn.handle.await;
        send_event(event_tx, Some(&turn.context), AgentEvent::Cancelled).await;
    }
}

/// Computes a workspace fingerprint based on git status, diff, and untracked file metadata,
/// excluding dmuxai's own `.dmuxai/` state directory.
///
/// FR-2121: Used to detect if a turn modified the workspace via shell commands or tools
/// outside of explicit AGY write tool calls, avoiding false plan-only verdicts.
fn workspace_fingerprint(cwd: &Path) -> Option<u64> {
    let status_output = Command::new("git")
        .args(["-C"])
        .arg(cwd)
        .args(["status", "--porcelain=v1", "-z", "--untracked-files=all"])
        .args(["--", ".", ":(exclude).dmuxai"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;

    if !status_output.status.success() {
        return None;
    }

    let diff_output = Command::new("git")
        .args(["-C"])
        .arg(cwd)
        .args(["diff", "--no-ext-diff", "--binary", "HEAD"])
        .args(["--", ".", ":(exclude).dmuxai"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;

    if !diff_output.status.success() {
        return None;
    }

    let mut hasher = DefaultHasher::new();
    status_output.stdout.hash(&mut hasher);
    diff_output.stdout.hash(&mut hasher);

    // For each untracked path listed by status (entries starting with "?? "),
    // hash the file's size and modified time so edits to an untracked file are seen.
    for entry in status_output.stdout.split(|&b| b == 0) {
        if entry.is_empty() {
            continue;
        }
        if let Ok(entry_str) = std::str::from_utf8(entry)
            && let Some(path_str) = entry_str.strip_prefix("?? ")
        {
            let path = cwd.join(path_str);
            if let Ok(metadata) = std::fs::metadata(&path) {
                metadata.len().hash(&mut hasher);
                if let Ok(mtime) = metadata.modified() {
                    mtime.hash(&mut hasher);
                }
            }
        }
    }

    Some(hasher.finish())
}

async fn run_turn(
    request: &AgentRequest,
    selected_model: Option<String>,
    cwd: &Path,
    event_tx: &mpsc::Sender<AgentOutput>,
) -> Result<Option<String>, AgentError> {
    let context = OutputContext::from(request);
    send_event(event_tx, Some(&context), AgentEvent::Started).await;

    let policy = request.policy;
    let base_prompt = prompt_with_image_tokens(&request.prompt, &request.image_paths);
    let mut resume_session = request.resume_session.clone();
    let mut attempt = 0usize;

    while attempt < AGY_PLAN_ONLY_MAX_ATTEMPTS {
        let strict = attempt > 0;
        let user_prompt = if strict {
            agy_implement_retry_prompt(&base_prompt)
        } else {
            agy_prompt(policy, &base_prompt, request.require_file_edits)
        };

        let before = if policy == TurnPolicy::Agent {
            let cwd_buf = cwd.to_path_buf();
            tokio::task::spawn_blocking(move || workspace_fingerprint(&cwd_buf))
                .await
                .unwrap_or(None)
        } else {
            None
        };

        let outcome = run_single_agy_process(
            request,
            selected_model.as_deref(),
            policy,
            cwd,
            event_tx,
            &context,
            resume_session.as_deref(),
            &user_prompt,
        )
        .await?;

        let changed = match before {
            Some(b) => {
                let cwd_buf = cwd.to_path_buf();
                tokio::task::spawn_blocking(move || workspace_fingerprint(&cwd_buf))
                    .await
                    .unwrap_or(None)
                    != Some(b)
            }
            None => false,
        };
        let wrote_files = outcome.writes_observed || changed;

        resume_session = outcome.conversation_id.clone();

        // A failed `finish` (permission denial, protocol, or status check)
        // surfaces as an `Error` terminal; only a `Completed` turn with no
        // writes and a plan-like reply counts as a plan-only reply.
        let completed = matches!(outcome.terminal, AgentEvent::Completed);

        if !request.require_file_edits {
            // FR-2121: the headless exit-7 marker needs an explicit approval
            // request *and* a plan statement, no writes, and a completed turn.
            // An ordinary answer that merely mentions a plan is not plan-only.
            // A structural plan artifact event in the stream is an additional
            // positive signal: the reply asks for approval and the agent
            // touched a plan artifact even if the text never says "plan".
            let plan_approval_request = is_plan_approval_request(&outcome.response_text)
                || (outcome.plan_artifact_observed && asks_for_approval(&outcome.response_text));
            if policy == TurnPolicy::Agent && completed && !wrote_files && plan_approval_request {
                // The turn stopped at AGY's own plan review and no edit was
                // applied. Tell the app so a headless run can ask for approval
                // instead of reporting success; the TUI ignores it.
                send_event(
                    event_tx,
                    Some(&context),
                    AgentEvent::Notice(PLAN_ONLY_APPROVAL_NOTICE.to_owned()),
                )
                .await;
            }
            emit_terminal_event(event_tx, &context, outcome.terminal).await;
            return Ok(outcome.conversation_id);
        }

        // FR-506: an Implement turn that ends at its own plan review retries
        // once with a stricter edit instruction. This path keeps the loose
        // `is_plan_review_response` detector.
        let plan_only_reply = policy == TurnPolicy::Agent
            && completed
            && is_plan_only_implement_outcome(wrote_files, &outcome.response_text);
        if !plan_only_reply {
            emit_terminal_event(event_tx, &context, outcome.terminal).await;
            return Ok(outcome.conversation_id);
        }

        attempt += 1;
        if attempt >= AGY_PLAN_ONLY_MAX_ATTEMPTS {
            return Err(AgentError::policy(
                "AGY returned plan-only responses twice without applying file edits.",
            ));
        }

        send_event(
            event_tx,
            Some(&context),
            AgentEvent::Notice(
                "AGY returned a plan without file edits; retrying once with a stricter edit instruction."
                    .to_owned(),
            ),
        )
        .await;

        // FR-2121: the retry is a second agent reply inside the same turn, so
        // the transcript and the headless output need a separator between the
        // two answers instead of gluing them together.
        send_event(
            event_tx,
            Some(&context),
            AgentEvent::TextDelta("\n\n".to_owned()),
        )
        .await;
    }

    Ok(resume_session)
}

struct SingleAgyOutcome {
    conversation_id: Option<String>,
    response_text: String,
    writes_observed: bool,
    plan_artifact_observed: bool,
    terminal: AgentEvent,
}

#[allow(clippy::too_many_arguments)]
async fn run_single_agy_process(
    request: &AgentRequest,
    selected_model: Option<&str>,
    mode: TurnPolicy,
    cwd: &Path,
    event_tx: &mpsc::Sender<AgentOutput>,
    context: &OutputContext,
    resume_session: Option<&str>,
    user_prompt: &str,
) -> Result<SingleAgyOutcome, AgentError> {
    let program = resolve_program(AGY_BINARY_OVERRIDE, "agy");
    let program_display = program.to_string_lossy().into_owned();
    let mut command = headless_command(program);
    configure_command_for_resume(&mut command, request, selected_model, mode, resume_session);
    apply_child_cwd_tokio(&mut command, cwd);
    command.stdin(Stdio::piped());

    let mut config = dmuxai::process::supervisor::SupervisorConfig::new("AGY");
    config.idle_timeout = agy_idle_timeout_secs().map(Duration::from_secs);
    config.total_timeout = None;
    config.term_grace = Duration::from_millis(500);
    config.stderr_tail_bytes = 64 * 1024;

    let mut supervised = dmuxai::process::supervisor::spawn(command, config).map_err(|error| {
        super::map_spawn_error(
            super::RunnerNotInstalledTarget::Agy,
            "AGY",
            &program_display,
            error,
        )
    })?;

    let mut stdin = supervised
        .take_stdin()
        .ok_or_else(|| AgentError::process_exit("AGY stdin was not piped"))?;

    let mut input = serde_json::to_vec(&json!({
        "event": "user",
        "message": { "content": user_prompt }
    }))
    .map_err(|error| AgentError::provider(error.to_string()))?;
    input.push(b'\n');
    stdin
        .write_all(&input)
        .await
        .map_err(|error| AgentError::provider(error.to_string()))?;
    stdin
        .shutdown()
        .await
        .map_err(|error| AgentError::provider(error.to_string()))?;
    drop(stdin);

    let settings = dmuxai::settings::DmuxSettings::load(cwd);
    let stall_policy = settings.runner_fallback.stall_policy_for("agy");

    stream_child(&mut supervised, event_tx, context, mode, stall_policy).await
}

fn configure_command_for_resume(
    command: &mut tokio::process::Command,
    request: &AgentRequest,
    selected_model: Option<&str>,
    mode: TurnPolicy,
    resume_session: Option<&str>,
) {
    configure_command(command, selected_model, mode);
    let conversation_id = resume_session.or(request.resume_session.as_deref());
    if let Some(conversation_id) = conversation_id {
        command.arg("--conversation").arg(conversation_id);
    }
}

async fn emit_terminal_event(
    event_tx: &mpsc::Sender<AgentOutput>,
    context: &OutputContext,
    event: AgentEvent,
) {
    send_event(event_tx, Some(context), event).await;
}

fn agy_prompt(policy: TurnPolicy, prompt: &str, require_file_edits: bool) -> String {
    match policy {
        TurnPolicy::ReadOnly => prompt.to_owned(),
        TurnPolicy::Agent if require_file_edits => format!(
            "Apply edits directly to files in the workspace. Do not produce plans, plan artifacts, or ask for review before editing. Run every command in the foreground with a bounded timeout. Do not start background or detached processes.\n\n{prompt}"
        ),
        TurnPolicy::Agent => prompt.to_owned(),
    }
}

fn agy_implement_retry_prompt(prompt: &str) -> String {
    format!(
        "CRITICAL: Apply file edits now. Do not write plans, do not create plan.md, and do not ask for approval. Implement every change in the workspace immediately.\n\n{prompt}"
    )
}

fn configure_command(
    command: &mut tokio::process::Command,
    selected_model: Option<&str>,
    mode: TurnPolicy,
) {
    command.args([
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
    ]);
    match mode {
        TurnPolicy::ReadOnly => {
            command.args(["--mode", "plan", "--sandbox"]);
        }
        TurnPolicy::Agent => {
            // Headless AGY auto-denies tools it cannot prompt for (e.g. run_command),
            // which silently produced empty Implement turns. The sandbox made `cargo fmt`/`cargo test`
            // fail with "Read-only file system", so omit --sandbox for Agent turns.
            command.args(["--mode", "accept-edits", "--dangerously-skip-permissions"]);
        }
    }
    if let Some(model) = selected_model {
        command.arg("--model").arg(model);
    }
}

async fn stream_child(
    supervised: &mut dmuxai::process::supervisor::Supervised,
    event_tx: &mpsc::Sender<AgentOutput>,
    context: &OutputContext,
    mode: TurnPolicy,
    stall_policy: Option<dmuxai::runner_fallback::StallPolicy>,
) -> Result<SingleAgyOutcome, AgentError> {
    let mut state = AgyStreamState::default();
    let mut implement_tracker = ImplementTurnTracker::new(mode);
    let mut killed_after_result = false;
    let mut stall_detector = stall_policy
        .map(|p| dmuxai::runner_fallback::StallDetector::new(p, std::time::Instant::now()));

    let status = loop {
        let event = if stall_detector.is_some() {
            supervised.next_line_with_tick(Duration::from_secs(1)).await
        } else {
            supervised.next_line().await
        }
        .map_err(|e| AgentError::process_exit(e.to_string()))?;

        match event {
            dmuxai::process::supervisor::LineEvent::Tick => {
                if let Some(detector) = &stall_detector
                    && let Some(reason) = detector.check(std::time::Instant::now())
                {
                    supervised.stop().await;
                    return Err(AgentError::stalled(format!("AGY stalled: {reason}")));
                }
            }
            dmuxai::process::supervisor::LineEvent::Line(line) => {
                if let Some(detector) = &mut stall_detector {
                    let now = std::time::Instant::now();
                    if dmuxai::runner_fallback::is_api_retry_line(&line) {
                        detector.observe_api_retry(now);
                    } else if let Ok(message) = serde_json::from_str::<Value>(&line) {
                        let step_type = message
                            .pointer("/step_update/step_type")
                            .and_then(Value::as_str);
                        let step_state = message
                            .pointer("/step_update/state")
                            .and_then(Value::as_str);
                        if step_type == Some("tool") {
                            if step_state == Some("ACTIVE") {
                                detector.observe_tool_started(now);
                            } else {
                                detector.observe_tool_finished(now);
                            }
                        } else if step_type == Some("agent_response")
                            || step_type == Some("thinking")
                            || step_state == Some("DONE")
                        {
                            detector.observe_progress(now);
                        } else {
                            detector.observe_keepalive();
                        }
                    } else {
                        detector.observe_keepalive();
                    }

                    if let Some(reason) = detector.check(now) {
                        supervised.stop().await;
                        return Err(AgentError::stalled(format!("AGY stalled: {reason}")));
                    }
                }

                let message: Value = serde_json::from_str(&line).map_err(|error| {
                    AgentError::provider(format!("invalid AGY NDJSON: {error}"))
                })?;
                let type_label = message
                    .get("type")
                    .and_then(Value::as_str)
                    .or_else(|| message.get("event").and_then(Value::as_str))
                    .map(str::to_owned);
                send_event(
                    event_tx,
                    Some(context),
                    AgentEvent::OutputLine { type_label },
                )
                .await;
                implement_tracker.observe_agy_message(&message);
                for event in normalize_event(&message, mode, &mut state) {
                    send_event(event_tx, Some(context), event).await;
                }
                if state.result_received {
                    let st = match supervised.wait_exit(AGY_RESULT_GRACE).await {
                        Some(st) => {
                            supervised.finish(Duration::ZERO).await;
                            st
                        }
                        None => {
                            killed_after_result = true;
                            supervised.stop().await
                        }
                    };
                    break st;
                }
            }
            dmuxai::process::supervisor::LineEvent::Idle(_d) => {
                supervised.stop().await;
                let idle_secs = agy_idle_timeout_secs();
                return Err(AgentError::idle(format!(
                    "AGY produced no events for {}s; it may be waiting on a background command. Run commands in the foreground with a bounded timeout.",
                    idle_secs.unwrap_or(AGY_IDLE_TIMEOUT_DEFAULT_SECS)
                )));
            }
            dmuxai::process::supervisor::LineEvent::Timeout(_d) => {
                let st = supervised.stop().await;
                break st;
            }
            dmuxai::process::supervisor::LineEvent::Eof => {
                let st = supervised.finish(AGY_RESULT_GRACE).await;
                break st;
            }
        }
    };

    let writes_observed = implement_tracker.writes_observed();
    let plan_artifact_observed = implement_tracker.plan_artifact_observed();
    let diagnostic = dmuxai::process::supervisor::tail_lines(
        &supervised.stderr_tail().await,
        STDERR_HISTORY_CAPACITY,
    );
    let protocol_completed = state.pending_terminal.is_some();
    let require_writes = false;
    let exit_forced_after_result = killed_after_result
        || state.recovered_transient_error
        || matches!(state.pending_terminal, Some(AgentEvent::Error(_)));
    if let Err(reason) = implement_tracker.finish(
        &status,
        &diagnostic,
        protocol_completed,
        require_writes,
        exit_forced_after_result,
    ) {
        return Ok(SingleAgyOutcome {
            conversation_id: state.conversation_id,
            response_text: state.response_text,
            writes_observed,
            plan_artifact_observed,
            terminal: AgentEvent::Error(reason),
        });
    }
    if !protocol_completed {
        let message = if diagnostic.is_empty() {
            format!("AGY exited with {status} without a terminal result")
        } else {
            format!("AGY exited with {status}: {diagnostic}")
        };
        let err = if !status.success() {
            AgentError::process_exit(message)
        } else {
            AgentError::provider(message)
        };
        return Ok(SingleAgyOutcome {
            conversation_id: state.conversation_id,
            response_text: state.response_text,
            writes_observed,
            plan_artifact_observed,
            terminal: AgentEvent::Error(err),
        });
    }

    Ok(SingleAgyOutcome {
        conversation_id: state.conversation_id,
        response_text: state.response_text,
        writes_observed,
        plan_artifact_observed,
        terminal: state
            .pending_terminal
            .expect("protocol_completed implies a pending terminal event"),
    })
}

#[derive(Default)]
struct AgyStreamState {
    conversation_id: Option<String>,
    emitted_text: bool,
    result_received: bool,
    pending_terminal: Option<AgentEvent>,
    response_text: String,
    recovered_transient_error: bool,
    last_step_type: Option<String>,
    last_step_state: Option<String>,
}

fn denied_actions_summary(message: &Value) -> Option<String> {
    let denied = message.pointer("/result/denied_actions")?.as_array()?;
    let names = denied
        .iter()
        .map(|action| {
            action
                .get("display_name")
                .or_else(|| action.get("action"))
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned()
        })
        .collect::<Vec<_>>();
    (!names.is_empty()).then(|| names.join(", "))
}

fn normalize_event(
    message: &Value,
    mode: TurnPolicy,
    state: &mut AgyStreamState,
) -> Vec<AgentEvent> {
    let mut events = Vec::new();
    if let Some(conversation_id) = message
        .get("conversation_id")
        .or_else(|| message.pointer("/result/conversation_id"))
        .or_else(|| message.pointer("/step_update/conversation_id"))
        .and_then(Value::as_str)
        && state.conversation_id.as_deref() != Some(conversation_id)
    {
        state.conversation_id = Some(conversation_id.to_owned());
        events.push(AgentEvent::ProviderSessionBound(conversation_id.to_owned()));
    }

    if message.get("event").and_then(Value::as_str) == Some("step_update") {
        state.last_step_type = message
            .pointer("/step_update/step_type")
            .and_then(Value::as_str)
            .map(str::to_owned);
        state.last_step_state = message
            .pointer("/step_update/state")
            .and_then(Value::as_str)
            .map(str::to_owned);
    }

    match message.get("event").and_then(Value::as_str) {
        Some("step_update")
            if message
                .pointer("/step_update/step_type")
                .and_then(Value::as_str)
                == Some("agent_response") =>
        {
            let text = message
                .pointer("/step_update/text_delta")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if !text.is_empty() {
                state.emitted_text = true;
                state.response_text.push_str(text);
                events.push(AgentEvent::TextDelta(text.to_owned()));
            }
        }
        Some("step_update") => {
            if let Some(activity) = dmuxai::activity::from_agy_step(message) {
                events.push(AgentEvent::Activity(activity));
            }
        }
        Some("result") => {
            state.result_received = true;
            let status = message
                .pointer("/result/status")
                .and_then(Value::as_str)
                .unwrap_or("ERROR");
            match status {
                "SUCCESS" => {
                    if let Some(denied) = denied_actions_summary(message) {
                        state.pending_terminal = Some(AgentEvent::Error(AgentError::policy(
                            format!(
                                "AGY denied permission for: {denied}. Headless AGY cannot prompt; allow it in AGY settings or run with write access."
                            ),
                        )));
                        return events;
                    }
                    if !state.emitted_text
                        && let Some(response) =
                            message.pointer("/result/response").and_then(Value::as_str)
                        && !response.is_empty()
                    {
                        state.response_text.push_str(response);
                        events.push(AgentEvent::TextDelta(response.to_owned()));
                    }
                    if state.response_text.trim().is_empty() {
                        state.pending_terminal = Some(AgentEvent::Error(AgentError::provider(
                            "AGY finished without producing any output.",
                        )));
                        return events;
                    }
                    if is_plan_review_response(&state.response_text) && mode != TurnPolicy::Agent {
                        events.push(AgentEvent::Notice(
                            "AGY returned a plan for review; no file changes were executed (plan+sandbox mode)."
                                .to_owned(),
                        ));
                    }
                    state.pending_terminal = Some(AgentEvent::Completed);
                }
                "CANCELED" | "INTERRUPTED" => {
                    state.pending_terminal = Some(AgentEvent::Cancelled);
                }
                _ => {
                    let err_msg = message
                        .pointer("/result/error")
                        .and_then(Value::as_str)
                        .unwrap_or("AGY turn failed");
                    let final_answer_done = state.last_step_type.as_deref()
                        == Some("agent_response")
                        && state.last_step_state.as_deref() == Some("DONE");
                    let has_nonempty_text = !state.response_text.trim().is_empty();
                    if final_answer_done
                        && has_nonempty_text
                        && dmuxai::runner_fallback::is_transient_provider_error(err_msg)
                    {
                        let truncated: String = err_msg.chars().take(200).collect();
                        events.push(AgentEvent::Notice(format!(
                            "AGY reported a provider error after finishing its work ({truncated}); the result was kept (#151)."
                        )));
                        state.pending_terminal = Some(AgentEvent::Completed);
                        state.recovered_transient_error = true;
                    } else {
                        state.pending_terminal =
                            Some(AgentEvent::Error(AgentError::provider(err_msg)));
                    }
                }
            }
        }
        _ => {}
    }
    events
}

fn static_agy_catalog_models() -> Vec<ModelInfo> {
    dmuxai::agent_api::static_agy_model_listing()
        .models
        .into_iter()
        .map(|(id, label)| ModelInfo::new(id.clone(), label.unwrap_or(id)))
        .collect()
}

async fn fetch_agy_models_from_cli(
    program: &Path,
    cwd: &Path,
    timeout: Duration,
) -> Option<Vec<ModelInfo>> {
    let mut command = headless_command(program.to_path_buf());
    apply_child_cwd_tokio(&mut command, cwd);
    command
        .arg("models")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    match tokio::time::timeout(timeout, command.output()).await {
        Ok(Ok(output)) if output.status.success() => {
            let models = parse_model_list(&String::from_utf8_lossy(&output.stdout));
            if models.is_empty() {
                None
            } else {
                Some(models)
            }
        }
        _ => None,
    }
}

async fn list_models(cwd: &Path) -> Vec<ModelInfo> {
    let program = resolve_program(AGY_BINARY_OVERRIDE, "agy");
    list_models_with(&program, cwd, AGY_LIST_MODELS_TIMEOUT).await
}

pub(crate) async fn list_models_with(
    program: &Path,
    cwd: &Path,
    timeout: Duration,
) -> Vec<ModelInfo> {
    fetch_agy_models_from_cli(program, cwd, timeout)
        .await
        .unwrap_or_else(static_agy_catalog_models)
}

fn parse_model_list(output: &str) -> Vec<ModelInfo> {
    output
        .lines()
        .filter_map(|line| {
            let (id, label) = line.split_once('\t')?;
            let id = id.trim();
            let label = label.trim();
            (!id.is_empty() && !label.is_empty()).then(|| ModelInfo::new(id, label))
        })
        .collect()
}

async fn send_event(
    event_tx: &mpsc::Sender<AgentOutput>,
    context: Option<&OutputContext>,
    event: AgentEvent,
) {
    super::emit(event_tx, Agent::Agy, context, event).await;
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::time::{Duration, Instant, timeout};

    use super::super::AgentErrorKind;
    use super::*;

    #[test]
    fn parses_agy_models() {
        let models = parse_model_list(
            "Fetching available models...\ngemini-high\tGemini High\nclaude\tClaude",
        );
        assert_eq!(
            models,
            vec![
                ModelInfo::new("gemini-high", "Gemini High"),
                ModelInfo::new("claude", "Claude")
            ]
        );
    }

    #[test]
    fn normalizes_agy_delta_and_success() {
        let mut state = AgyStreamState::default();
        let delta = json!({
            "event": "step_update",
            "step_update": {
                "conversation_id": "conversation",
                "step_type": "agent_response",
                "text_delta": "AGY_OK"
            }
        });
        let result = json!({
            "event": "result",
            "result": {
                "conversation_id": "conversation",
                "status": "SUCCESS",
                "response": "AGY_OK"
            }
        });

        assert_eq!(
            normalize_event(&delta, TurnPolicy::ReadOnly, &mut state),
            vec![
                AgentEvent::ProviderSessionBound("conversation".to_owned()),
                AgentEvent::TextDelta("AGY_OK".to_owned()),
            ]
        );
        assert_eq!(
            normalize_event(&result, TurnPolicy::ReadOnly, &mut state),
            vec![]
        );
        assert!(matches!(
            state.pending_terminal,
            Some(AgentEvent::Completed)
        ));
        assert_eq!(state.conversation_id.as_deref(), Some("conversation"));
    }

    // TC-1010 / FR-1010: the shared headless builder (used by every runner,
    // judge and planner turn) removes the dashboard token and internal env vars without any extra call.
    #[test]
    fn tc_1010_agent_child_env_drops_web_token() {
        fn env_removed(command: &tokio::process::Command, var: &str) -> bool {
            command
                .as_std()
                .get_envs()
                .any(|(key, value)| key == var && value.is_none())
        }
        let command = dmuxai::process::headless_command(std::path::PathBuf::from("agy"));
        for var in dmuxai::process::INTERNAL_ENV_VARS {
            assert!(env_removed(&command, var), "headless_command: {var}");
        }
        let command = dmuxai::process::cursor_command().expect("cursor_command");
        for var in dmuxai::process::INTERNAL_ENV_VARS {
            assert!(env_removed(&command, var), "cursor_command: {var}");
        }
    }

    // TC-2930 / FR-2930: fan-out leg worktrees set AGY child cwd.
    #[test]
    fn tc_2930_agy_spawn_uses_working_directory() {
        use dmuxai::process::apply_child_cwd_tokio;
        let default_cwd = Path::new("/tmp/main-ws");
        let leg = Path::new("/tmp/main-ws/.dmuxai/fanout/run1/agy");
        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("c"),
            turn_id: super::super::TurnId::new("t"),
            prompt: "hi".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: Some(leg.to_path_buf()),
        };
        let leg_cwd = super::super::request_cwd(default_cwd, &request);
        let mut command = tokio::process::Command::new("agy");
        configure_command_for_resume(&mut command, &request, None, TurnPolicy::Agent, None);
        apply_child_cwd_tokio(&mut command, &leg_cwd);
        assert_eq!(
            command.as_std().get_current_dir().map(PathBuf::from),
            Some(leg.to_path_buf())
        );
    }

    #[test]
    fn agy_resume_session_is_passed_to_the_command() {
        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("conversation"),
            turn_id: super::super::TurnId::new("turn"),
            prompt: "hello".to_owned(),
            resume_session: Some("agy-conversation".to_owned()),
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        let mut command = tokio::process::Command::new("agy");

        configure_command_for_resume(
            &mut command,
            &request,
            Some("agy-model"),
            TurnPolicy::Agent,
            Some("agy-conversation"),
        );

        let args = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(
            args.windows(2)
                .any(|args| args == ["--conversation", "agy-conversation"])
        );
        assert!(args.windows(2).any(|args| args == ["--model", "agy-model"]));
    }

    #[test]
    // FR-IMG-5 / INT-IMG-2: AGY has no `--image` flag; image paths become
    // `@path` tokens appended to the text prompt.
    fn agy_passes_image_paths_to_cli() {
        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("conversation"),
            turn_id: super::super::TurnId::new("turn"),
            prompt: "describe".to_owned(),
            resume_session: None,
            image_paths: vec![
                PathBuf::from("/tmp/shot.png"),
                PathBuf::from("/tmp/other.png"),
            ],
            policy: TurnPolicy::ReadOnly,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        let mut command = tokio::process::Command::new("agy");
        configure_command(&mut command, None, TurnPolicy::ReadOnly);
        let args = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(!args.iter().any(|arg| arg == "--image"));
        let prompt = prompt_with_image_tokens(&request.prompt, &request.image_paths);
        assert_eq!(prompt, "describe @/tmp/shot.png @/tmp/other.png");
        assert!(agy_prompt(TurnPolicy::ReadOnly, &prompt, false).ends_with(&prompt));
    }

    #[test]
    fn agy_execution_modes_use_native_cli_flags_and_safe_prompts() {
        let args_for = |mode| {
            let mut command = tokio::process::Command::new("agy");
            configure_command(&mut command, None, mode);
            command
                .as_std()
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };

        let read_only = args_for(TurnPolicy::ReadOnly);
        assert!(read_only.windows(2).any(|args| args == ["--mode", "plan"]));
        assert!(read_only.iter().any(|arg| arg == "--sandbox"));
        assert_eq!(agy_prompt(TurnPolicy::ReadOnly, "hello", false), "hello");
        let implement = args_for(TurnPolicy::Agent);
        assert!(
            implement
                .windows(2)
                .any(|args| args == ["--mode", "accept-edits"])
        );
        assert!(!implement.iter().any(|arg| arg == "--sandbox"));
        assert!(agy_prompt(TurnPolicy::Agent, "hello", true).ends_with("\n\nhello"));
        assert_eq!(agy_prompt(TurnPolicy::Agent, "hello", false), "hello");
    }

    #[test]
    fn tc_508_marks_plan_review_responses_as_a_notice() {
        let mut state = AgyStreamState::default();
        let result = json!({
            "event": "result",
            "result": {
                "status": "SUCCESS",
                "response": "I created the implementation plan artifact at plan.md. Please review and approve the plan to proceed."
            }
        });

        assert_eq!(
            normalize_event(&result, TurnPolicy::ReadOnly, &mut state),
            vec![
                AgentEvent::TextDelta(
                    "I created the implementation plan artifact at plan.md. Please review and approve the plan to proceed.".to_owned()
                ),
                AgentEvent::Notice(
                    "AGY returned a plan for review; no file changes were executed (plan+sandbox mode)."
                        .to_owned()
                ),
            ]
        );
        assert!(matches!(
            state.pending_terminal,
            Some(AgentEvent::Completed)
        ));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires a locally installed and authenticated AGY CLI"]
    async fn real_agy_turn_streams_to_completion() {
        let (event_tx, mut event_rx) = mpsc::channel(128);
        let cwd = std::env::current_dir().unwrap();
        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("real-conversation"),
            turn_id: super::super::TurnId::new("real-turn"),
            prompt: "Reply with exactly AGY_OK. Do not use tools or modify files.".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::ReadOnly,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        let turn = tokio::spawn(async move { run_turn(&request, None, &cwd, &event_tx).await });

        let answer = timeout(Duration::from_secs(90), async {
            let mut answer = String::new();
            while let Some(output) = event_rx.recv().await {
                match output.event {
                    AgentEvent::TextDelta(delta) => answer.push_str(&delta),
                    AgentEvent::Completed => return answer,
                    AgentEvent::Error(error) => panic!("AGY turn failed: {error}"),
                    AgentEvent::Started
                    | AgentEvent::ProviderSessionBound(_)
                    | AgentEvent::Notice(_)
                    | AgentEvent::ModelsListed { .. }
                    | AgentEvent::ModelSelected(_)
                    | AgentEvent::EffortSelected(_)
                    | AgentEvent::ToolProgress { .. }
                    | AgentEvent::Activity(_)
                    | AgentEvent::Status(_)
                    | AgentEvent::OutputLine { .. }
                    | AgentEvent::Cancelled => {}
                }
            }
            answer
        })
        .await
        .expect("AGY should complete within 90 seconds");

        let conversation = turn
            .await
            .unwrap()
            .expect("real AGY turn should not return an I/O error")
            .expect("real AGY turn should return a conversation ID");
        assert!(!conversation.is_empty());
        assert!(answer.contains("AGY_OK"), "unexpected answer: {answer}");
    }

    #[test]
    fn denied_actions_and_empty_output_are_errors() {
        let mut state = AgyStreamState::default();
        let denied = json!({"event":"result","result":{"status":"SUCCESS","response":"","denied_actions":[{"action":"command","display_name":"RunCommand"}]}});
        let events = normalize_event(&denied, TurnPolicy::Agent, &mut state);
        assert!(events.is_empty());
        assert!(matches!(
            &state.pending_terminal,
            Some(AgentEvent::Error(e)) if e.message.contains("RunCommand") && e.kind == AgentErrorKind::Policy
        ));

        let mut state = AgyStreamState::default();
        let empty = json!({"event":"result","result":{"status":"SUCCESS","response":""}});
        let _events = normalize_event(&empty, TurnPolicy::ReadOnly, &mut state);
        assert!(matches!(
            &state.pending_terminal,
            Some(AgentEvent::Error(e)) if e.message.contains("without producing") && e.kind == AgentErrorKind::Provider
        ));
    }

    // TC-3013 / FR-3011, FR-3008
    #[cfg(unix)]
    #[tokio::test]
    async fn tc_3013_agy_list_models_bounded_and_select_validates() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let write_script = |name: &str, body: &str| -> PathBuf {
            let path = dir.path().join(name);
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let hang = write_script("hang", "#!/bin/sh\nsleep 30\n");
        let fail = write_script("fail", "#!/bin/sh\nexit 1\n");
        let list_timeout = Duration::from_millis(300);

        let hang_models = list_models_with(&hang, dir.path(), list_timeout).await;
        assert!(!hang_models.is_empty());
        assert!(hang_models.iter().any(|m| m.id == "gemini-4-carbon-high"));

        let fail_models = list_models_with(&fail, dir.path(), list_timeout).await;
        assert!(fail_models.iter().any(|m| m.id == "gemini-4-carbon-high"));

        let (event_tx, mut event_rx) = mpsc::channel(16);
        let (adapter, _worker) = spawn_agy_adapter(event_tx, dir.path().to_path_buf());
        adapter
            .select_model("gemini-4-carbon-fast".to_owned())
            .unwrap();
        let rejected = tokio::time::timeout(Duration::from_secs(2), event_rx.recv())
            .await
            .expect("adapter should answer")
            .expect("channel open");
        assert!(
            matches!(
                rejected.event,
                AgentEvent::Error(ref error) if error.message.contains("fast")
            ),
            "{:?}",
            rejected.event
        );

        adapter
            .select_model("gemini-4-carbon-high".to_owned())
            .unwrap();
        let accepted = tokio::time::timeout(Duration::from_secs(2), event_rx.recv())
            .await
            .expect("adapter should answer")
            .expect("channel open");
        assert!(
            matches!(accepted.event, AgentEvent::ModelSelected(ref id) if id == "gemini-4-carbon-high")
        );
    }

    #[test]
    fn test_disk_cache_roundtrip_and_freshness() {
        let dir = tempfile::tempdir().unwrap();
        let cache_file = dir.path().join("agy-models.json");

        let sample_models = vec![
            ModelInfo::new("gemini-3.8-flash", "Gemini 3.8 Flash"),
            ModelInfo::new("gemini-pro", "Gemini Pro"),
        ];

        let base_time = 1_000_000;
        write_disk_cache(&cache_file, &sample_models, base_time).unwrap();

        // Fresh check: 10 hours later (< 24h)
        let now_fresh = base_time + 10 * 3600;
        let result = read_disk_cache(&cache_file, now_fresh, AGY_MODEL_CACHE_TTL_SECS);
        assert!(result.is_some());
        let (models, is_fresh) = result.unwrap();
        assert!(is_fresh);
        assert_eq!(models, sample_models);

        // Expired check: 25 hours later (> 24h)
        let now_expired = base_time + 25 * 3600;
        let result_expired = read_disk_cache(&cache_file, now_expired, AGY_MODEL_CACHE_TTL_SECS);
        assert!(result_expired.is_some());
        let (models_exp, is_fresh_exp) = result_expired.unwrap();
        assert!(!is_fresh_exp);
        assert_eq!(models_exp, sample_models);
    }

    #[test]
    fn test_disk_cache_missing_or_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let cache_file = dir.path().join("missing.json");
        assert!(read_disk_cache(&cache_file, 1000, 3600).is_none());

        let corrupt_file = dir.path().join("corrupt.json");
        std::fs::write(&corrupt_file, "not valid json").unwrap();
        assert!(read_disk_cache(&corrupt_file, 1000, 3600).is_none());
    }

    #[test]
    fn normalizes_agy_activity_step_updates() {
        let mut state = AgyStreamState::default();
        let tool_update = json!({
            "event": "step_update",
            "step_update": {
                "step_type": "tool",
                "tool_name": "run",
                "tool_info": {
                    "parameters": {
                        "command": "cargo test"
                    }
                },
                "state": "ACTIVE"
            }
        });
        let events = normalize_event(&tool_update, TurnPolicy::Agent, &mut state);
        assert_eq!(
            events,
            vec![AgentEvent::Activity(dmuxai::activity::ActivityItem::Tool {
                name: "run".to_owned(),
                target: "cargo test".to_owned(),
                status: dmuxai::activity::ToolStatus::Running,
                duration_ms: None,
                detail: serde_json::to_string_pretty(
                    &tool_update["step_update"]["tool_info"]["parameters"]
                )
                .unwrap(),
            })]
        );

        let thinking_update = json!({
            "event": "step_update",
            "step_update": {
                "step_type": "thinking",
                "thinking_delta": "thinking about code"
            }
        });
        let events = normalize_event(&thinking_update, TurnPolicy::Agent, &mut state);
        assert_eq!(
            events,
            vec![AgentEvent::Activity(
                dmuxai::activity::ActivityItem::Thinking {
                    text: "thinking about code".to_owned(),
                    started_ms: 0,
                    finished_ms: None,
                }
            )]
        );
    }

    #[test]
    fn tc_442_agy_idle_timeout_env_parsing() {
        // FR-442 / TC-442: unset uses the default, "0" disables, a valid value
        // overrides, and invalid or non-positive values use the default.
        assert_eq!(parse_idle_timeout_secs(None), Some(300));
        assert_eq!(parse_idle_timeout_secs(Some("0")), None);
        assert_eq!(parse_idle_timeout_secs(Some("45")), Some(45));
        assert_eq!(parse_idle_timeout_secs(Some(" 7 ")), Some(7));
        assert_eq!(parse_idle_timeout_secs(Some(" 90 ")), Some(90));
        assert_eq!(parse_idle_timeout_secs(Some("ABC")), Some(300));
        assert_eq!(parse_idle_timeout_secs(Some("-5")), Some(300));
        assert_eq!(parse_idle_timeout_secs(Some("1.5")), Some(300));
        assert_eq!(parse_idle_timeout_secs(Some("")), Some(300));
    }

    #[test]
    fn tc_443_implement_prompt_forbids_background_commands() {
        // FR-443 / TC-443: Implement mode must apply edits,
        // keep commands in the foreground with a bounded timeout, and avoid
        // background or detached processes.
        let wrapped = agy_prompt(TurnPolicy::Agent, "build the thing", true);
        assert!(
            wrapped.contains("background"),
            "unexpected Implement prompt: {wrapped}"
        );
        assert!(wrapped.ends_with("\n\nbuild the thing"));
        assert!(!agy_prompt(TurnPolicy::ReadOnly, "hi", false).contains("background"));
        assert!(!agy_prompt(TurnPolicy::Agent, "hi", false).contains("background"));
    }

    #[test]
    // TC-500 / FR-500: Implement prompt contains apply-edits and no-plan language.
    fn tc_500_implement_prompt_contains_apply_edits_and_no_plan() {
        let wrapped = agy_prompt(TurnPolicy::Agent, "build the thing", true);
        assert!(
            wrapped.contains("Apply edits directly"),
            "unexpected Implement prompt: {wrapped}"
        );
        assert!(
            wrapped.contains("Do not produce plans"),
            "unexpected Implement prompt: {wrapped}"
        );
    }

    #[test]
    // TC-502 / FR-500: Implement prompt requires direct edits and forbids plans; Ask/Plan omit them.
    fn tc_502_implement_prompt_omits_implement_clauses_for_ask_and_plan() {
        let wrapped = agy_prompt(TurnPolicy::Agent, "build the thing", true);
        assert!(
            wrapped.starts_with("Apply edits directly"),
            "unexpected Implement prompt: {wrapped}"
        );
        assert!(
            wrapped.contains("Do not produce plans"),
            "unexpected Implement prompt: {wrapped}"
        );
        assert!(!agy_prompt(TurnPolicy::ReadOnly, "hi", false).contains("Apply edits directly"));
        assert!(!agy_prompt(TurnPolicy::Agent, "hi", false).contains("Apply edits directly"));
    }

    #[test]
    // TC-506 / FR-504: Normalized result handling defers terminal event until process exit.
    fn tc_506_result_event_defers_terminal_until_process_exit() {
        let mut state = AgyStreamState::default();
        let result = json!({
            "event": "result",
            "result": { "status": "SUCCESS", "response": "AGY_OK" }
        });
        let events = normalize_event(&result, TurnPolicy::Agent, &mut state);
        assert!(!events.iter().any(|event| {
            matches!(
                event,
                AgentEvent::Completed | AgentEvent::Cancelled | AgentEvent::Error(_)
            )
        }));
        assert!(state.result_received);
        assert!(matches!(
            state.pending_terminal,
            Some(AgentEvent::Completed)
        ));
    }

    #[test]
    fn implement_plan_only_does_not_error_on_first_result_line() {
        let mut state = AgyStreamState::default();
        let result = json!({
            "event": "result",
            "result": {
                "status": "SUCCESS",
                "response": "I wrote the plan to plan.md. Please review and approve before I edit files."
            }
        });
        let events = normalize_event(&result, TurnPolicy::Agent, &mut state);
        assert_eq!(events.len(), 1);
        assert!(matches!(events[0], AgentEvent::TextDelta(_)));
        assert!(matches!(
            state.pending_terminal,
            Some(AgentEvent::Completed)
        ));
    }

    #[cfg(unix)]
    static AGY_ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[cfg(unix)]
    #[allow(clippy::await_holding_lock)]
    async fn with_agy_spawn_env<F>(program: &Path, idle_secs: &str, work: F) -> F::Output
    where
        F: std::future::Future,
    {
        let _guard = AGY_ENV_LOCK.lock().await;
        let _env_guard = dmuxai::state_path::test_env_lock();
        let saved_bin = std::env::var(AGY_BINARY_OVERRIDE).ok();
        let saved_idle = std::env::var(AGY_IDLE_TIMEOUT_ENV).ok();
        unsafe {
            std::env::set_var(AGY_BINARY_OVERRIDE, program);
            std::env::set_var(AGY_IDLE_TIMEOUT_ENV, idle_secs);
        }
        let result = work.await;
        unsafe {
            match saved_bin {
                Some(value) => std::env::set_var(AGY_BINARY_OVERRIDE, value),
                None => std::env::remove_var(AGY_BINARY_OVERRIDE),
            }
            match saved_idle {
                Some(value) => std::env::set_var(AGY_IDLE_TIMEOUT_ENV, value),
                None => std::env::remove_var(AGY_IDLE_TIMEOUT_ENV),
            }
        }
        result
    }

    #[cfg(unix)]
    fn write_fake_agy(build_script: impl FnOnce(&Path) -> String) -> (tempfile::TempDir, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("fake AGY tempdir");
        let script = build_script(dir.path());
        let path = dir.path().join("agy");
        std::fs::write(&path, script).expect("fake AGY script");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("fake AGY chmod");
        (dir, path)
    }

    #[cfg(unix)]
    async fn run_fake_agy_turn(
        mode: TurnPolicy,
        require_file_edits: bool,
    ) -> Result<Option<String>, AgentError> {
        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("fake-conversation"),
            turn_id: super::super::TurnId::new("fake-turn"),
            prompt: "hello".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: mode,
            require_file_edits,
            system_prompt: None,
            working_directory: None,
        };
        let (event_tx, _event_rx) = mpsc::channel(64);
        let cwd = std::env::temp_dir();
        run_turn(&request, None, &cwd, &event_tx).await
    }

    // TC-440 / FR-440; TC-1691 / FR-1679: idle watchdog maps to Idle.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(unix)]
    async fn tc_440_1691_agy_idle_timeout_kills_silent_child() {
        // FR-440 / TC-440: after one activity line the fake AGY goes silent, so
        // the idle deadline must kill the child and fail the turn with a
        // `no events for <N>s` error that calls out background commands.
        let (dir, fake) = write_fake_agy(|tmp| {
            let init_event = json!({
                "event": "step_update",
                "step_update": {
                    "step_type": "tool",
                    "tool_name": "run",
                    "tool_info": {"parameters": {"command": "cargo build &"}},
                    "state": "ACTIVE"
                }
            });
            format!(
                "#!/bin/sh\necho $$ > {}\nprintf '%s\\n' '{}'\nsleep 600\n",
                tmp.join("agy.pid").display(),
                init_event
            )
        });
        let pid_path = dir.path().join("agy.pid");

        let outcome = with_agy_spawn_env(&fake, "1", async {
            timeout(
                Duration::from_secs(20),
                run_fake_agy_turn(TurnPolicy::Agent, false),
            )
            .await
            .expect("the idle timeout should end the turn far before the child settles")
        })
        .await;

        let error = outcome.expect_err("a silent child should fail the turn");
        assert_eq!(error.kind, AgentErrorKind::Idle);
        let message = error.to_string();
        assert!(
            message.contains("no events for 1s"),
            "unexpected timeout error: {message}"
        );
        assert!(
            message.contains("background"),
            "unexpected timeout error: {message}"
        );

        // The fake AGY recorded its PID only once it started, and the idle
        // path must have killed it by now.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let pid = std::fs::read_to_string(&pid_path)
            .expect("fake AGY should have written its PID")
            .trim()
            .to_owned();
        assert!(!pid.is_empty());
        let dead = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let pid_n: i32 = pid.parse().unwrap_or(0);
                // SAFETY: kill with signal 0 probes process existence.
                let gone = unsafe { libc::kill(pid_n, 0) != 0 }
                    && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
                if gone {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .is_ok();
        assert!(
            dead,
            "fake AGY process {pid} should be killed on idle timeout"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(unix)]
    async fn tc_441_agy_idle_timer_resets_on_each_event() {
        // FR-441 / TC-441: every stdout line re-arms the idle deadline, so the
        // turn survives when the cumulative runtime exceeds the timeout while
        // no single gap between stdout lines does.
        let step = |delta: &str| {
            json!({
                "event": "step_update",
                "step_update": {
                    "step_type": "thinking",
                    "thinking_delta": delta
                }
            })
            .to_string()
        };
        let result_event = json!({
            "event": "result",
            "result": {"status": "SUCCESS", "response": "AGY_OK"}
        });
        let (_dir, fake) = write_fake_agy(|_| {
            format!(
                "#!/bin/sh\nprintf '%s\\n' '{}'\nsleep 0.4\nprintf '%s\\n' '{}'\nsleep 0.4\nprintf '%s\\n' '{}'\nsleep 0.4\nprintf '%s\\n' '{}'\n",
                step("one"),
                step("two"),
                step("three"),
                result_event
            )
        });

        let outcome = with_agy_spawn_env(&fake, "5", async {
            timeout(
                Duration::from_secs(45),
                run_fake_agy_turn(TurnPolicy::ReadOnly, false),
            )
            .await
            .expect("a continuously streaming child should finish promptly")
        })
        .await;

        outcome.expect("stdout events within the timeout should keep the turn alive");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(unix)]
    async fn tc_505_agy_result_grace_kills_lingering_child_after_result() {
        // FR-503 / TC-505: after the result line the adapter waits briefly for
        // process exit, then kills the child and emits a single terminal event.
        let result_event = json!({
            "event": "result",
            "result": { "status": "SUCCESS", "response": "AGY_OK" }
        });
        let line = result_event.to_string();
        let (_dir, fake) = write_fake_agy(|_| {
            format!("#!/bin/sh\nread -r _dmuxai_user\nprintf '%s\\n' '{line}'\nsleep 60\n")
        });

        let (outcome, elapsed) = with_agy_spawn_env(&fake, "0", async {
            // Measure inside the env lock; tests serialize on it, so an outer
            // timer would include other tests' cleanup time.
            let started = Instant::now();
            let outcome = timeout(
                Duration::from_secs(15),
                run_fake_agy_turn(TurnPolicy::ReadOnly, false),
            )
            .await
            .expect("grace kill should finish quickly");
            (outcome, started.elapsed())
        })
        .await;

        outcome.expect("result should succeed after grace kill");
        assert!(
            elapsed < Duration::from_secs(12),
            "turn took too long: {}",
            elapsed.as_secs()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(unix)]
    async fn agy_implement_grace_kill_after_success_result_completes() {
        // FR-503 / TC-505: in Implement mode a child that lingers after a
        // successful result is grace-killed; the forced signal exit must not be
        // turned into an Error by `finish`. Exactly one terminal event,
        // `Completed`, and the turn ends promptly.
        let write_step = json!({
            "event": "step_update",
            "step_update": {
                "step_type": "tool",
                "tool_name": "write_to_file"
            }
        });
        let result_event = json!({
            "event": "result",
            "result": { "status": "SUCCESS", "response": "AGY_OK" }
        });
        let script = format!(
            "#!/bin/sh\nread -r _dmuxai_user\nprintf '%s\\n' '{write_step}'\nprintf '%s\\n' '{result_event}'\nsleep 60\n"
        );
        let (_dir, fake) = write_fake_agy(|_| script);

        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("grace-conversation"),
            turn_id: super::super::TurnId::new("grace-turn"),
            prompt: "hello".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        let (event_tx, mut event_rx) = mpsc::channel(64);
        let cwd = std::env::temp_dir();

        let (outcome, terminals, elapsed) = with_agy_spawn_env(&fake, "0", async {
            // Measure inside the env lock; AGY spawn tests serialize on it.
            let started = Instant::now();
            let turn = tokio::spawn(async move { run_turn(&request, None, &cwd, &event_tx).await });

            let terminals = timeout(Duration::from_secs(10), async {
                let mut terminals = Vec::new();
                while let Some(output) = event_rx.recv().await {
                    match output.event {
                        AgentEvent::Completed | AgentEvent::Cancelled | AgentEvent::Error(_) => {
                            terminals.push(output.event);
                        }
                        _ => {}
                    }
                }
                terminals
            })
            .await
            .expect("grace kill after a successful result should finish within 10s");

            let outcome = turn.await.expect("turn task should not panic");
            (outcome, terminals, started.elapsed())
        })
        .await;

        outcome.expect("implement turn should succeed after the grace kill");
        assert_eq!(
            terminals.len(),
            1,
            "expected exactly one terminal event, got {terminals:?}"
        );
        assert!(
            matches!(terminals[0], AgentEvent::Completed),
            "terminal event should be Completed, got {:?}",
            terminals[0]
        );
        assert!(
            elapsed < Duration::from_secs(10),
            "turn took too long: {}",
            elapsed.as_secs()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(unix)]
    async fn agy_grace_closes_when_grandchild_holds_stderr_after_exit() {
        // FR-503 / TC-505: after the result line the adapter stops reading
        // stdout; if the AGY child exits but a grandchild inherits and holds the
        // stderr pipe open, the grace deadline must still close the loop instead
        // of hanging forever when no idle timeout is configured.
        let write_step = json!({
            "event": "step_update",
            "step_update": {
                "step_type": "tool",
                "tool_name": "write_to_file"
            }
        });
        let result_event = json!({
            "event": "result",
            "result": { "status": "SUCCESS", "response": "AGY_OK" }
        });
        let script = format!(
            "#!/bin/sh\nread -r _dmuxai_user\nprintf '%s\\n' '{write_step}'\nprintf '%s\\n' '{result_event}'\n( sleep 60 >&2 ) &\nexit 0\n"
        );
        let (_dir, fake) = write_fake_agy(|_| script);

        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("grandchild-conversation"),
            turn_id: super::super::TurnId::new("grandchild-turn"),
            prompt: "hello".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        let (event_tx, mut event_rx) = mpsc::channel(64);
        let cwd = std::env::temp_dir();

        let (outcome, terminals, elapsed) = with_agy_spawn_env(&fake, "0", async {
            // Measure inside the env lock; AGY spawn tests serialize on it.
            let started = Instant::now();
            let turn = tokio::spawn(async move { run_turn(&request, None, &cwd, &event_tx).await });

            let terminals = timeout(Duration::from_secs(10), async {
                let mut terminals = Vec::new();
                while let Some(output) = event_rx.recv().await {
                    match output.event {
                        AgentEvent::Completed | AgentEvent::Cancelled | AgentEvent::Error(_) => {
                            terminals.push(output.event);
                        }
                        _ => {}
                    }
                }
                terminals
            })
            .await
            .expect("grace close should finish within 10s even with a stderr-holding grandchild");

            let outcome = turn.await.expect("turn task should not panic");
            (outcome, terminals, started.elapsed())
        })
        .await;

        outcome.expect("implement turn should succeed");
        assert_eq!(
            terminals.len(),
            1,
            "expected exactly one terminal event, got {terminals:?}"
        );
        assert!(
            matches!(terminals[0], AgentEvent::Completed),
            "terminal event should be Completed, got {:?}",
            terminals[0]
        );
        assert!(
            elapsed < Duration::from_secs(10),
            "turn took too long: {}",
            elapsed.as_secs()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(unix)]
    async fn tc_504_implement_plan_only_retries_once_then_fails() {
        // FR-502 / FR-506 / TC-504: plan-only Implement outcomes retry once, then fail.
        let plan_response = json!({
            "event": "result",
            "result": {
                "status": "SUCCESS",
                "conversation_id": "plan-only",
                "response": "I saved the implementation plan to plan.md. Please review and approve before editing."
            }
        });
        let plan_line = plan_response.to_string();
        let (_dir, fake) = write_fake_agy(|_| {
            format!("#!/bin/sh\nread -r _dmuxai_user\nprintf '%s\\n' '{plan_line}'\n")
        });

        let outcome = with_agy_spawn_env(&fake, "0", async {
            timeout(
                Duration::from_secs(20),
                run_fake_agy_turn(TurnPolicy::Agent, true),
            )
            .await
            .expect("plan-only retry should finish promptly")
        })
        .await;

        let error = outcome.expect_err("second plan-only attempt should fail the turn");
        assert!(
            error.to_string().contains("plan-only"),
            "unexpected error: {error}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(unix)]
    async fn agy_question_plan_review_text_does_not_force_edit_retry() {
        // FR-506: ordinary questions must not trigger the plan-only edit retry.
        let plan_response = json!({
            "event": "result",
            "result": {
                "status": "SUCCESS",
                "response": "Please review plan.md and confirm before I edit anything."
            }
        });
        let plan_line = plan_response.to_string();
        let (_dir, fake) = write_fake_agy(|_| {
            format!("#!/bin/sh\nread -r _dmuxai_user\nprintf '%s\\n' '{plan_line}'\n")
        });

        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("question-conversation"),
            turn_id: super::super::TurnId::new("question-turn"),
            prompt: "What does PLAN.md propose? Don't modify anything.".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        let (event_tx, mut event_rx) = mpsc::channel(64);
        let cwd = std::env::temp_dir();

        let outcome = with_agy_spawn_env(&fake, "0", async {
            let turn = tokio::spawn(async move { run_turn(&request, None, &cwd, &event_tx).await });
            let mut terminals = Vec::new();
            while let Some(output) = event_rx.recv().await {
                if matches!(
                    output.event,
                    AgentEvent::Completed | AgentEvent::Cancelled | AgentEvent::Error(_)
                ) {
                    terminals.push(output.event);
                }
            }
            turn.await.expect("turn task")
        })
        .await;

        outcome.expect("question turn should complete without edit retry");
    }

    // TC-2123 / FR-2121: an Agent-policy turn that stops at AGY's own plan
    // review without edits emits the plan-only marker notice.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(unix)]
    async fn tc_2123_agy_plan_only_reply_emits_approval_notice() {
        let plan_response = json!({
            "event": "result",
            "result": {
                "status": "SUCCESS",
                "response": "Created plan.md - please review and approve it."
            }
        });
        let plan_line = plan_response.to_string();
        let (_dir, fake) = write_fake_agy(|_| {
            format!("#!/bin/sh\nread -r _dmuxai_user\nprintf '%s\\n' '{plan_line}'\n")
        });

        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("plan-only-conversation"),
            turn_id: super::super::TurnId::new("plan-only-turn"),
            prompt: "implement the plan".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        let (event_tx, mut event_rx) = mpsc::channel(64);
        let cwd = std::env::temp_dir();

        let (outcome, notices, terminals) = with_agy_spawn_env(&fake, "0", async {
            let turn = tokio::spawn(async move { run_turn(&request, None, &cwd, &event_tx).await });
            let mut notices = Vec::new();
            let mut terminals = Vec::new();
            while let Some(output) = event_rx.recv().await {
                match output.event {
                    AgentEvent::Notice(notice) => notices.push(notice),
                    event @ (AgentEvent::Completed
                    | AgentEvent::Cancelled
                    | AgentEvent::Error(_)) => terminals.push(event),
                    _ => {}
                }
            }
            (turn.await.expect("turn task"), notices, terminals)
        })
        .await;

        outcome.expect("plan-only turn still completes");
        assert!(
            notices
                .iter()
                .any(|notice| notice == super::super::PLAN_ONLY_APPROVAL_NOTICE),
            "expected the plan-only marker notice, got {notices:?}"
        );
        assert_eq!(terminals.len(), 1, "exactly one terminal event");
        assert!(matches!(terminals[0], AgentEvent::Completed));
    }

    // TC-2123 / FR-2121: an ordinary answer that only mentions a plan is not
    // a plan-only reply, so the headless exit-7 marker must not fire.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(unix)]
    async fn tc_2123_agy_ordinary_plan_answer_does_not_emit_approval_notice() {
        let ordinary_response = json!({
            "event": "result",
            "result": {
                "status": "SUCCESS",
                "response": "I reviewed docs/plan.md. It has three phases; phase 2 lacks tests."
            }
        });
        let ordinary_line = ordinary_response.to_string();
        let (_dir, fake) = write_fake_agy(|_| {
            format!("#!/bin/sh\nread -r _dmuxai_user\nprintf '%s\\n' '{ordinary_line}'\n")
        });

        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("ordinary-plan-conversation"),
            turn_id: super::super::TurnId::new("ordinary-plan-turn"),
            prompt: "review the plan".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        let (event_tx, mut event_rx) = mpsc::channel(64);
        let cwd = std::env::temp_dir();

        let (outcome, notices) = with_agy_spawn_env(&fake, "0", async {
            let turn = tokio::spawn(async move { run_turn(&request, None, &cwd, &event_tx).await });
            let mut notices = Vec::new();
            while let Some(output) = event_rx.recv().await {
                if let AgentEvent::Notice(notice) = output.event {
                    notices.push(notice);
                }
            }
            (turn.await.expect("turn task"), notices)
        })
        .await;

        outcome.expect("an ordinary answer still completes the turn");
        assert!(
            !notices
                .iter()
                .any(|notice| notice == super::super::PLAN_ONLY_APPROVAL_NOTICE),
            "an ordinary answer must not emit the plan-only marker, got {notices:?}"
        );
    }

    // TC-2147 / FR-2121: shell writes (outside tool write events) prevent plan-only verdicts.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(unix)]
    async fn tc_2147_agy_shell_write_is_never_plan_only() {
        let tempdir = tempfile::tempdir().expect("tempdir");
        let cwd = tempdir.path().to_path_buf();

        // git init and commit a file
        let git_run = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(&cwd)
                .status()
                .expect("git status");
            assert!(status.success(), "git {:?} failed", args);
        };
        git_run(&["init"]);
        std::fs::write(cwd.join("a.txt"), "initial\n").expect("write a.txt");
        git_run(&["add", "a.txt"]);
        git_run(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-m",
            "init",
        ]);

        let plan_response = json!({
            "event": "result",
            "result": {
                "status": "SUCCESS",
                "response": "Created plan.md - please review and approve it."
            }
        });
        let plan_line = plan_response.to_string();
        let target_file = cwd.join("a.txt");
        let (_dir, fake) = write_fake_agy(|_| {
            format!(
                "#!/bin/sh\nread -r _dmuxai_user\necho changed >> \"{}\"\nprintf '%s\\n' '{}'\n",
                target_file.display(),
                plan_line
            )
        });

        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("shell-write-conversation"),
            turn_id: super::super::TurnId::new("shell-write-turn"),
            prompt: "implement the plan".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        let (event_tx, mut event_rx) = mpsc::channel(64);

        let (outcome, notices) = with_agy_spawn_env(&fake, "0", async {
            let turn = tokio::spawn(async move { run_turn(&request, None, &cwd, &event_tx).await });
            let mut notices = Vec::new();
            while let Some(output) = event_rx.recv().await {
                if let AgentEvent::Notice(notice) = output.event {
                    notices.push(notice);
                }
            }
            (turn.await.expect("turn task"), notices)
        })
        .await;

        outcome.expect("turn completes");
        assert!(
            !notices
                .iter()
                .any(|notice| notice == super::super::PLAN_ONLY_APPROVAL_NOTICE),
            "shell write must not emit the plan-only marker, got {notices:?}"
        );
    }

    // TC-2147 / FR-2121: writes under .dmuxai/ do not count as workspace edits and preserve plan-only verdicts.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(unix)]
    async fn tc_2147_agy_dmuxai_state_write_does_not_hide_plan_only() {
        let tempdir = tempfile::tempdir().expect("tempdir");
        let cwd = tempdir.path().to_path_buf();

        // git init and commit a file
        let git_run = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(&cwd)
                .status()
                .expect("git status");
            assert!(status.success(), "git {:?} failed", args);
        };
        git_run(&["init"]);
        std::fs::write(cwd.join("a.txt"), "initial\n").expect("write a.txt");
        git_run(&["add", "a.txt"]);
        git_run(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-m",
            "init",
        ]);

        let plan_response = json!({
            "event": "result",
            "result": {
                "status": "SUCCESS",
                "response": "Created plan.md - please review and approve it."
            }
        });
        let plan_line = plan_response.to_string();
        let (_dir, fake) = write_fake_agy(|_| {
            format!(
                "#!/bin/sh\nread -r _dmuxai_user\nmkdir -p \"{0}/.dmuxai\" && echo x >> \"{0}/.dmuxai/events.jsonl\"\nprintf '%s\\n' '{1}'\n",
                cwd.display(),
                plan_line
            )
        });

        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("dmuxai-state-write-conversation"),
            turn_id: super::super::TurnId::new("dmuxai-state-write-turn"),
            prompt: "implement the plan".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        let (event_tx, mut event_rx) = mpsc::channel(64);

        let (outcome, notices) = with_agy_spawn_env(&fake, "0", async {
            let turn = tokio::spawn(async move { run_turn(&request, None, &cwd, &event_tx).await });
            let mut notices = Vec::new();
            while let Some(output) = event_rx.recv().await {
                if let AgentEvent::Notice(notice) = output.event {
                    notices.push(notice);
                }
            }
            (turn.await.expect("turn task"), notices)
        })
        .await;

        outcome.expect("turn completes");
        assert!(
            notices
                .iter()
                .any(|notice| notice == super::super::PLAN_ONLY_APPROVAL_NOTICE),
            "dmuxai state write must still emit the plan-only marker, got {notices:?}"
        );
    }

    // TC-2124 / FR-2121: with file edits required, AGY retries once with a
    // stricter edit instruction and the turn then fails with a policy error.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(unix)]
    async fn tc_2124_agy_plan_only_with_required_edits_fails_after_one_retry() {
        let plan_response = json!({
            "event": "result",
            "result": {
                "status": "SUCCESS",
                "response": "Created plan.md - please review and approve it."
            }
        });
        let plan_line = plan_response.to_string();
        let (dir, fake) = write_fake_agy(|dir| {
            let counter = dir.join("runs").display().to_string();
            format!(
                "#!/bin/sh\nread -r _dmuxai_user\necho run >> '{counter}'\nprintf '%s\\n' '{plan_line}'\n"
            )
        });

        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("required-edits-conversation"),
            turn_id: super::super::TurnId::new("required-edits-turn"),
            prompt: "implement the plan".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: true,
            system_prompt: None,
            working_directory: None,
        };
        let (event_tx, mut event_rx) = mpsc::channel(64);
        let cwd = std::env::temp_dir();

        let (outcome, notices) = with_agy_spawn_env(&fake, "0", async {
            let turn = tokio::spawn(async move { run_turn(&request, None, &cwd, &event_tx).await });
            let mut notices = Vec::new();
            while let Some(output) = event_rx.recv().await {
                if let AgentEvent::Notice(notice) = output.event {
                    notices.push(notice);
                }
            }
            (turn.await.expect("turn task"), notices)
        })
        .await;

        let error = outcome.expect_err("a plan-only reply must fail the turn");
        assert_eq!(error.kind, AgentErrorKind::Policy);
        assert!(
            notices
                .iter()
                .any(|notice| notice.contains("retrying once with a stricter edit instruction")),
            "expected the stricter-edit retry notice, got {notices:?}"
        );
        let runs = std::fs::read_to_string(dir.path().join("runs")).unwrap_or_default();
        assert_eq!(
            runs.lines().count(),
            2,
            "expected one original attempt plus one retry, got {runs:?}"
        );
    }

    // TC-2146 / FR-2121: the stricter-edit retry is a second answer in the
    // same turn, so the transcript must separate the two replies with a blank
    // line instead of gluing them together.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(unix)]
    async fn tc_2146_agy_retry_separates_the_two_answers() {
        let first = json!({
            "event": "result",
            "result": {
                "status": "SUCCESS",
                "response": "Created plan.md - please review and approve it."
            }
        });
        let second = json!({
            "event": "result",
            "result": {
                "status": "SUCCESS",
                "response": "Applied the edits to src/conversation.rs."
            }
        });
        let first_line = first.to_string();
        let second_line = second.to_string();
        let (_dir, fake) = write_fake_agy(|dir| {
            let counter = dir.join("runs").display().to_string();
            format!(
                "#!/bin/sh\nread -r _dmuxai_user\ncount=$(cat '{counter}' 2>/dev/null || echo 0)\ncount=$((count + 1))\necho \"$count\" > '{counter}'\nif [ \"$count\" = \"1\" ]; then\n  printf '%s\\n' '{first_line}'\nelse\n  printf '%s\\n' '{second_line}'\nfi\n"
            )
        });

        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("retry-text-conversation"),
            turn_id: super::super::TurnId::new("retry-text-turn"),
            prompt: "implement the plan".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: true,
            system_prompt: None,
            working_directory: None,
        };
        let (event_tx, mut event_rx) = mpsc::channel(64);
        let cwd = std::env::temp_dir();

        let (outcome, text) = with_agy_spawn_env(&fake, "0", async {
            let turn = tokio::spawn(async move { run_turn(&request, None, &cwd, &event_tx).await });
            let text = timeout(Duration::from_secs(20), async {
                let mut text = String::new();
                while let Some(output) = event_rx.recv().await {
                    if let AgentEvent::TextDelta(delta) = output.event {
                        text.push_str(&delta);
                    }
                }
                text
            })
            .await
            .expect("the retry turn should finish within 20s");

            let outcome = turn.await.expect("turn task");
            (outcome, text)
        })
        .await;

        outcome.expect("the second answer is not plan-only, so the turn completes");
        assert!(
            text.contains("approve it.\n\nApplied the edits"),
            "the two answers must be separated by a blank line: {text:?}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(unix)]
    async fn tc_509_implement_permission_denial_with_plan_like_response_is_not_a_plan_only_retry() {
        // FR-508 / TC-509: a permission-denial `finish` failure must fail the
        // Implement turn immediately, even when the (no-write) response text
        // looks plan-only; the denial terminal must not be swallowed by the
        // plan-only retry path.
        let plan_response = json!({
            "event": "result",
            "result": {
                "status": "SUCCESS",
                "response": "I saved the implementation plan to plan.md. Please review and approve before editing."
            }
        });
        let plan_line = plan_response.to_string();
        let (_dir, fake) = write_fake_agy(|_| {
            format!(
                "#!/bin/sh\nread -r _dmuxai_user\nprintf 'error: permission denied: sandbox\\n' >&2\nprintf '%s\\n' '{plan_line}'\n"
            )
        });

        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("denial-conversation"),
            turn_id: super::super::TurnId::new("denial-turn"),
            prompt: "hello".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        let (event_tx, mut event_rx) = mpsc::channel(64);
        let cwd = std::env::temp_dir();

        let (outcome, terminals) = with_agy_spawn_env(&fake, "0", async {
            let turn = tokio::spawn(async move { run_turn(&request, None, &cwd, &event_tx).await });

            let terminals = timeout(Duration::from_secs(10), async {
                let mut terminals = Vec::new();
                while let Some(output) = event_rx.recv().await {
                    match output.event {
                        AgentEvent::Completed | AgentEvent::Cancelled | AgentEvent::Error(_) => {
                            terminals.push(output.event);
                        }
                        _ => {}
                    }
                }
                terminals
            })
            .await
            .expect("a denied Implement turn should finish within 10s");

            let outcome = turn.await.expect("turn task should not panic");
            (outcome, terminals)
        })
        .await;

        assert_eq!(
            terminals.len(),
            1,
            "expected exactly one terminal event, got {terminals:?}"
        );
        assert!(
            matches!(&terminals[0], AgentEvent::Error(err) if err.to_string().contains("permission denied") && err.kind == AgentErrorKind::Policy),
            "terminal event should carry the denial, got {:?}",
            terminals[0]
        );
        assert!(
            outcome.is_ok(),
            "the turn returns conversation id; the denial is the terminal event"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(unix)]
    async fn tc_1799_runner_groups_registered_while_running() {
        let (dir, fake) = write_fake_agy(|tmp| {
            format!(
                "#!/bin/sh\necho $$ > {}\nsleep 600\n",
                tmp.join("agy.pid").display()
            )
        });
        let pid_path = dir.path().join("agy.pid");

        let _ = with_agy_spawn_env(&fake, "60", async {
            let turn = tokio::spawn(async { run_fake_agy_turn(TurnPolicy::Agent, false).await });

            let mut pid = None;
            for _ in 0..100 {
                if let Ok(content) = std::fs::read_to_string(&pid_path)
                    && let Ok(p) = content.trim().parse::<u32>()
                {
                    pid = Some(p);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let pid = pid.expect("fake AGY should have written its PID");

            let mut registered = false;
            for _ in 0..100 {
                if dmuxai::process::supervisor::live_groups().contains(&pid) {
                    registered = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(
                registered,
                "fake AGY pgid should be registered while running"
            );

            turn.abort();
            let _ = turn.await;

            let unregistered = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    if !dmuxai::process::supervisor::live_groups().contains(&pid) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await
            .is_ok();
            assert!(
                unregistered,
                "fake AGY pgid should unregister after turn ends"
            );

            let dead = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let pid_i = pid as i32;
                    // SAFETY: kill with signal 0 probes process existence.
                    if unsafe { libc::kill(pid_i, 0) != 0 }
                        && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await
            .is_ok();
            assert!(dead, "fake AGY process should be gone after turn ends");
        })
        .await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(unix)]
    async fn tc_1964_agy_uses_supervisor_and_registers_group() {
        // TC-1964 / FR-1964: AGY runner uses the process supervisor.
        // Existing tests verify idle timeout (agy_idle_timeout_kills_silent_child,
        // agy_idle_timer_resets_on_each_event), result grace kill (agy_result_grace_kills_lingering_child_after_result,
        // agy_implement_grace_kill_after_success_result_completes), and grandchild cleanup
        // (agy_grace_closes_when_grandchild_holds_stderr_after_exit).
        // This test verifies live_groups registration during turn execution and cleanup.
        let (dir, fake) = write_fake_agy(|tmp| {
            format!(
                "#!/bin/sh\necho $$ > {}\nsleep 600\n",
                tmp.join("agy_tc1964.pid").display()
            )
        });
        let pid_path = dir.path().join("agy_tc1964.pid");

        let _ = with_agy_spawn_env(&fake, "60", async {
            let turn = tokio::spawn(async { run_fake_agy_turn(TurnPolicy::Agent, false).await });

            let mut pid = None;
            for _ in 0..100 {
                if let Ok(content) = std::fs::read_to_string(&pid_path)
                    && let Ok(p) = content.trim().parse::<u32>()
                {
                    pid = Some(p);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let pid = pid.expect("fake AGY should write its PID");

            let mut registered = false;
            for _ in 0..100 {
                if dmuxai::process::supervisor::live_groups().contains(&pid) {
                    registered = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(
                registered,
                "fake AGY pgid should be registered in live_groups() while running"
            );

            turn.abort();
            let _ = turn.await;

            let unregistered = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    if !dmuxai::process::supervisor::live_groups().contains(&pid) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await
            .is_ok();
            assert!(
                unregistered,
                "fake AGY pgid should unregister from live_groups() after turn ends"
            );
        })
        .await;
    }

    // TC-2113 / FR-2113: Agent mode does not pass --sandbox; ReadOnly retains --sandbox.
    #[test]
    fn tc_2113_agy_agent_mode_has_no_sandbox() {
        let mut command = tokio::process::Command::new("agy");
        configure_command(&mut command, None, TurnPolicy::Agent);
        let args = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(
            args.windows(2).any(|w| w == ["--mode", "accept-edits"]),
            "expected --mode accept-edits: {args:?}"
        );
        assert!(
            args.iter()
                .any(|arg| arg == "--dangerously-skip-permissions"),
            "expected --dangerously-skip-permissions: {args:?}"
        );
        assert!(
            !args.iter().any(|arg| arg == "--sandbox"),
            "Agent mode must NOT have --sandbox: {args:?}"
        );

        let mut ro_cmd = tokio::process::Command::new("agy");
        configure_command(&mut ro_cmd, None, TurnPolicy::ReadOnly);
        let ro_args = ro_cmd
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(
            ro_args.iter().any(|arg| arg == "--sandbox"),
            "ReadOnly mode must retain --sandbox: {ro_args:?}"
        );
    }

    // TC-2114 / FR-2114: efficiency rules are delivered by the built-in AGY prompt.
    #[test]
    fn tc_2114_agy_agent_prompt_has_efficiency_rules() {
        use dmuxai::agent_prompt::BUILTIN_AGY_PROMPT;

        assert!(
            BUILTIN_AGY_PROMPT.contains("(no manage_task)"),
            "built-in AGY prompt must contain the efficiency rules"
        );
        let agent_prompt = agy_prompt(TurnPolicy::Agent, "do work", false);
        assert_eq!(agent_prompt, "do work");
        assert!(
            !agent_prompt.contains("Work efficiently:"),
            "agy_prompt must not duplicate the built-in efficiency rules: {agent_prompt}"
        );

        let agent_edits_prompt = agy_prompt(TurnPolicy::Agent, "do work", true);
        assert!(agent_edits_prompt.starts_with("Apply edits directly"));
        assert!(!agent_edits_prompt.contains("Work efficiently:"));
        assert!(agent_edits_prompt.ends_with("\n\ndo work"));

        let ro_prompt = agy_prompt(TurnPolicy::ReadOnly, "do work", false);
        assert_eq!(ro_prompt, "do work");
    }

    // TC-2111 / FR-2111: recovered API error keeps result (#151).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(unix)]
    async fn tc_2111_agy_recovered_api_error_keeps_result() {
        let (_dir, fake) = write_fake_agy(|_| {
            let chunk = json!({
                "event": "step_update",
                "step_update": {
                    "step_type": "agent_response",
                    "state": "DONE",
                    "text_delta": "done work"
                }
            });
            let err = json!({
                "event": "result",
                "result": {
                    "status": "ERROR",
                    "error": "API error (attempt 1): INTERNAL (code 500)"
                }
            });
            format!(
                "#!/bin/sh\ncat > /dev/null\nprintf '%s\\n' '{}'\nprintf '%s\\n' '{}'\nexit 1\n",
                chunk, err
            )
        });

        let ws = tempfile::tempdir().expect("ws tempdir");
        let (event_tx, mut event_rx) = mpsc::channel(64);
        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("fake-conversation"),
            turn_id: super::super::TurnId::new("fake-turn"),
            prompt: "hello".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };

        let outcome = with_agy_spawn_env(&fake, "0", async {
            run_turn(&request, None, ws.path(), &event_tx).await
        })
        .await;

        assert!(
            outcome.is_ok(),
            "turn should complete despite transient error: {outcome:?}"
        );

        let mut events = Vec::new();
        while let Ok(out) = event_rx.try_recv() {
            events.push(out.event);
        }

        assert!(
            events
                .iter()
                .any(|e| matches!(e, AgentEvent::Notice(msg) if msg.contains("#151"))),
            "expected notice with #151 in events: {events:?}"
        );
        assert!(
            events.iter().any(|e| matches!(e, AgentEvent::Completed)),
            "expected completed terminal event in events: {events:?}"
        );
    }

    // TC-2111 / FR-2111: non-transient error still fails.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(unix)]
    async fn tc_2111_agy_non_transient_error_still_fails() {
        let (_dir, fake) = write_fake_agy(|_| {
            let chunk = json!({
                "event": "step_update",
                "step_update": {
                    "step_type": "agent_response",
                    "state": "DONE",
                    "text_delta": "done work"
                }
            });
            let err = json!({
                "event": "result",
                "result": {
                    "status": "ERROR",
                    "error": "invalid parameter supplied"
                }
            });
            format!(
                "#!/bin/sh\ncat > /dev/null\nprintf '%s\\n' '{}'\nprintf '%s\\n' '{}'\nexit 1\n",
                chunk, err
            )
        });

        let ws = tempfile::tempdir().expect("ws tempdir");
        let (event_tx, mut event_rx) = mpsc::channel(64);
        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("fake-conversation"),
            turn_id: super::super::TurnId::new("fake-turn"),
            prompt: "hello".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };

        let outcome = with_agy_spawn_env(&fake, "0", async {
            run_turn(&request, None, ws.path(), &event_tx).await
        })
        .await;

        let mut events = Vec::new();
        while let Ok(out) = event_rx.try_recv() {
            events.push(out.event);
        }

        assert!(
            outcome.is_err() || events.iter().any(|e| matches!(e, AgentEvent::Error(_))),
            "expected error for non-transient error: outcome={outcome:?}, events={events:?}"
        );
        assert!(
            !events.iter().any(|e| matches!(e, AgentEvent::Completed)),
            "must not emit Completed: {events:?}"
        );
    }

    // TC-2111 / FR-2111: mid-turn transient API error still fails (runner fallback can take over).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(unix)]
    async fn tc_2111_agy_mid_turn_api_error_still_fails() {
        let (_dir, fake) = write_fake_agy(|_| {
            let start = json!({
                "event": "step_update",
                "step_update": {
                    "step_type": "agent_response",
                    "text_delta": "I'll start"
                }
            });
            let tool_act = json!({
                "event": "step_update",
                "step_update": {
                    "step_type": "tool",
                    "state": "ACTIVE"
                }
            });
            let tool_done = json!({
                "event": "step_update",
                "step_update": {
                    "step_type": "tool",
                    "state": "DONE"
                }
            });
            let err = json!({
                "event": "result",
                "result": {
                    "status": "ERROR",
                    "error": "API error (attempt 3): request failed: connection timed out"
                }
            });
            format!(
                "#!/bin/sh\ncat > /dev/null\ncat << 'EOF'\n{}\n{}\n{}\n{}\nEOF\nexit 1\n",
                start, tool_act, tool_done, err
            )
        });

        let ws = tempfile::tempdir().expect("ws tempdir");
        let (event_tx, mut event_rx) = mpsc::channel(64);
        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("fake-conversation"),
            turn_id: super::super::TurnId::new("fake-turn"),
            prompt: "hello".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };

        let outcome = with_agy_spawn_env(&fake, "0", async {
            run_turn(&request, None, ws.path(), &event_tx).await
        })
        .await;

        let mut events = Vec::new();
        while let Ok(out) = event_rx.try_recv() {
            events.push(out.event);
        }

        assert!(
            events.iter().any(|e| matches!(e, AgentEvent::Error(err) if err.kind() == crate::agent::AgentErrorKind::Provider)),
            "expected Error event with kind Provider in events: {events:?}, outcome={outcome:?}"
        );
        assert!(
            !events.iter().any(|e| matches!(e, AgentEvent::Completed)),
            "must not emit Completed: {events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, AgentEvent::Notice(msg) if msg.contains("#151"))),
            "must not emit #151 Notice: {events:?}"
        );
    }

    // TC-2117 / FR-2117: running tool pauses stall detection.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(unix)]
    async fn tc_2117_agy_running_tool_pauses_stall() {
        let ws = tempfile::tempdir().expect("ws tempdir");
        std::fs::write(
            ws.path().join("dmuxai.toml"),
            "[runners.agy]\nfallback = [\"opencode\"]\nstall_timeout_secs = 1\n",
        )
        .expect("write dmuxai.toml");

        let (_dir, fake) = write_fake_agy(|_| {
            let tool_act = json!({
                "event": "step_update",
                "step_update": {
                    "step_type": "tool",
                    "state": "ACTIVE"
                }
            });
            let tool_done = json!({
                "event": "step_update",
                "step_update": {
                    "step_type": "tool",
                    "state": "DONE"
                }
            });
            let text = json!({
                "event": "step_update",
                "step_update": {
                    "step_type": "agent_response",
                    "text_delta": "tool result"
                }
            });
            let res = json!({
                "event": "result",
                "result": {
                    "status": "SUCCESS",
                    "response": "tool result"
                }
            });
            format!(
                "#!/bin/sh\ncat > /dev/null\nprintf '%s\\n' '{}'\nsleep 2.5\nprintf '%s\\n' '{}'\nprintf '%s\\n' '{}'\nprintf '%s\\n' '{}'\nexit 0\n",
                tool_act, tool_done, text, res
            )
        });

        let (event_tx, mut event_rx) = mpsc::channel(64);
        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("fake-conversation"),
            turn_id: super::super::TurnId::new("fake-turn"),
            prompt: "hello".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };

        let outcome = with_agy_spawn_env(&fake, "0", async {
            let xdg_dir = tempfile::tempdir().expect("xdg tempdir");
            let saved_xdg = std::env::var("XDG_CONFIG_HOME").ok();
            unsafe {
                std::env::set_var("XDG_CONFIG_HOME", xdg_dir.path());
            }
            let res = run_turn(&request, None, ws.path(), &event_tx).await;
            unsafe {
                match saved_xdg {
                    Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
                    None => std::env::remove_var("XDG_CONFIG_HOME"),
                }
            }
            res
        })
        .await;

        assert!(
            outcome.is_ok(),
            "turn should complete without stalling: {outcome:?}"
        );
        let mut events = Vec::new();
        while let Ok(out) = event_rx.try_recv() {
            events.push(out.event);
        }
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Completed)));
    }

    // TC-2117 / FR-2117: stall detector fires after a tool finishes if no progress occurs.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(unix)]
    async fn tc_2117_agy_stall_fires_after_tool_finished() {
        let ws = tempfile::tempdir().expect("ws tempdir");
        std::fs::write(
            ws.path().join("dmuxai.toml"),
            "[runners.agy]\nfallback = [\"opencode\"]\nstall_timeout_secs = 1\n",
        )
        .expect("write dmuxai.toml");

        let (_dir, fake) = write_fake_agy(|_| {
            let tool_act = json!({
                "event": "step_update",
                "step_update": {
                    "step_type": "tool",
                    "state": "ACTIVE"
                }
            });
            let tool_done = json!({
                "event": "step_update",
                "step_update": {
                    "step_type": "tool",
                    "state": "DONE"
                }
            });
            format!(
                "#!/bin/sh\ncat > /dev/null\nprintf '%s\\n' '{}'\nprintf '%s\\n' '{}'\nsleep 30\nexit 0\n",
                tool_act, tool_done
            )
        });

        let (event_tx, _event_rx) = mpsc::channel(64);
        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("fake-conversation"),
            turn_id: super::super::TurnId::new("fake-turn"),
            prompt: "hello".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };

        let outcome = with_agy_spawn_env(&fake, "0", async {
            let xdg_dir = tempfile::tempdir().expect("xdg tempdir");
            let saved_xdg = std::env::var("XDG_CONFIG_HOME").ok();
            unsafe {
                std::env::set_var("XDG_CONFIG_HOME", xdg_dir.path());
            }
            let res = tokio::time::timeout(
                Duration::from_secs(5),
                run_turn(&request, None, ws.path(), &event_tx),
            )
            .await
            .expect("must complete within 5s");
            unsafe {
                match saved_xdg {
                    Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
                    None => std::env::remove_var("XDG_CONFIG_HOME"),
                }
            }
            res
        })
        .await;

        assert!(
            matches!(outcome, Err(ref err) if err.kind() == crate::agent::AgentErrorKind::Stalled),
            "expected Stalled error within 5s, got: {outcome:?}"
        );
    }

    // TC-2117 / FR-2117: no stall detector without fallback chain.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(unix)]
    async fn tc_2117_no_stall_without_fallback_chain() {
        let ws = tempfile::tempdir().expect("ws tempdir");
        std::fs::write(
            ws.path().join("dmuxai.toml"),
            "[runners.agy]\nstall_timeout_secs = 1\n",
        )
        .expect("write dmuxai.toml");

        let (_dir, fake) = write_fake_agy(|_| {
            let res = json!({
                "event": "result",
                "result": {
                    "status": "SUCCESS",
                    "response": "finally done"
                }
            });
            format!(
                "#!/bin/sh\ncat > /dev/null\nsleep 2\nprintf '%s\\n' '{}'\nexit 0\n",
                res
            )
        });

        let (event_tx, mut event_rx) = mpsc::channel(64);
        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("fake-conversation"),
            turn_id: super::super::TurnId::new("fake-turn"),
            prompt: "hello".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };

        let outcome = with_agy_spawn_env(&fake, "0", async {
            let xdg_dir = tempfile::tempdir().expect("xdg tempdir");
            let saved_xdg = std::env::var("XDG_CONFIG_HOME").ok();
            unsafe {
                std::env::set_var("XDG_CONFIG_HOME", xdg_dir.path());
            }
            let res = run_turn(&request, None, ws.path(), &event_tx).await;
            unsafe {
                match saved_xdg {
                    Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
                    None => std::env::remove_var("XDG_CONFIG_HOME"),
                }
            }
            res
        })
        .await;

        assert!(
            outcome.is_ok(),
            "turn without fallback chain should not stall: {outcome:?}"
        );
        let mut events = Vec::new();
        while let Ok(out) = event_rx.try_recv() {
            events.push(out.event);
        }
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Completed)));
    }
}
