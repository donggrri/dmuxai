//! Runtime for `[[agents.custom]]` headless agents (see docs/agents/custom-agents.md).

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use dmuxai::activity::{ActivityItem, ToolStatus};
use dmuxai::custom_agent::{
    BUILTIN_MODELS_TIMEOUT, CustomAgentOutput, CustomAgentSpec, SubstitutionContext, build_argv,
    builtin_probe_error_kind, fatal_stderr_reason, grok_no_allowed_model_message, is_builtin_grok,
    is_builtin_opencode, list_model_ids, parse_jsonl_line, policy_message, select_grok_model,
    spec_at, substitute, timeout_parts,
};
use tokio::{io::AsyncWriteExt, sync::mpsc, task::JoinHandle};

use super::{
    AdapterError, Agent, AgentAdapter, AgentError, AgentErrorKind, AgentEvent, AgentOutput,
    AgentRequest, ModelInfo, OutputContext, SpawnedAdapter, TurnPolicy, classify_login_failure,
};

const COMMAND_CHANNEL_CAPACITY: usize = 8;
const STDERR_LIMIT: usize = 16 * 1024;

fn stderr_failure_error(spec: &CustomAgentSpec, reason: String) -> AgentError {
    let message = format!("{} failed: {reason}", spec.label());
    let is_policy = spec
        .failure_stderr
        .as_deref()
        .and_then(|pattern| regex::Regex::new(pattern).ok())
        .is_some_and(|re| re.is_match(&reason));
    if is_policy {
        AgentError::policy(message)
    } else {
        AgentError::provider(message)
    }
}

fn builtin_probe_agent_error(spec: &CustomAgentSpec, message: String) -> AgentError {
    match builtin_probe_error_kind(spec, &message) {
        "auth" => AgentError::auth(message),
        _ => AgentError::model_unavailable(message),
    }
}

#[allow(clippy::large_enum_variant)]
enum CustomCommand {
    Send(AgentRequest),
    Cancel,
    ListModels,
    SelectModel(String),
}

pub struct CustomAdapter {
    index: u8,
    command_tx: mpsc::Sender<CustomCommand>,
}

impl CustomAdapter {
    fn push(&self, command: CustomCommand) -> Result<(), AdapterError> {
        self.command_tx
            .try_send(command)
            .map_err(super::map_send_error)
    }
}

impl AgentAdapter for CustomAdapter {
    fn agent(&self) -> Agent {
        Agent::Custom(self.index)
    }
    fn send(&self, request: AgentRequest) -> Result<(), AdapterError> {
        self.push(CustomCommand::Send(request))
    }
    fn cancel(&self) -> Result<(), AdapterError> {
        self.push(CustomCommand::Cancel)
    }
    fn request_models(&self) -> Result<(), AdapterError> {
        self.push(CustomCommand::ListModels)
    }
    fn select_model(&self, model: String) -> Result<(), AdapterError> {
        self.push(CustomCommand::SelectModel(model))
    }
}

pub fn spawn_custom_adapter(
    index: u8,
    event_tx: mpsc::Sender<AgentOutput>,
    cwd: PathBuf,
) -> SpawnedAdapter {
    let (command_tx, command_rx) = mpsc::channel(COMMAND_CHANNEL_CAPACITY);
    let worker = tokio::spawn(runtime_loop(index, command_rx, event_tx, cwd));
    (Box::new(CustomAdapter { index, command_tx }), worker)
}

struct ActiveTurn {
    handle: JoinHandle<()>,
    context: OutputContext,
    pgid: std::sync::Arc<std::sync::atomic::AtomicU32>,
    acp_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    stopping: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

async fn runtime_loop(
    index: u8,
    command_rx: mpsc::Receiver<CustomCommand>,
    event_tx: mpsc::Sender<AgentOutput>,
    cwd: PathBuf,
) {
    let Some(spec) = spec_at(index) else {
        return;
    };
    runtime_loop_with_spec(Agent::Custom(index), spec, command_rx, event_tx, cwd).await;
}

async fn runtime_loop_with_spec(
    agent: Agent,
    spec: &'static CustomAgentSpec,
    mut command_rx: mpsc::Receiver<CustomCommand>,
    event_tx: mpsc::Sender<AgentOutput>,
    cwd: PathBuf,
) {
    let mut active: Option<ActiveTurn> = None;
    let mut selected_model = spec.default_model.clone();

    loop {
        let command = if let Some(turn) = active.as_mut() {
            tokio::select! {
                _ = &mut turn.handle => { active = None; continue; }
                command = command_rx.recv() => command,
            }
        } else {
            command_rx.recv().await
        };
        let Some(command) = command else {
            stop_turn(agent, active.take(), &event_tx).await;
            break;
        };
        match command {
            CustomCommand::Send(request) if active.is_some() => {
                let context = OutputContext::from(&request);
                send(
                    &event_tx,
                    agent,
                    Some(&context),
                    AgentEvent::Error(AgentError::provider(format!(
                        "{} is already running a turn; cancel it before sending another prompt",
                        spec.label()
                    ))),
                )
                .await;
            }
            CustomCommand::Send(request) => {
                let ensured = if is_builtin_grok(spec) {
                    ensure_grok_model(spec, &cwd, &mut selected_model).await
                } else {
                    ensure_builtin_model(spec, &cwd, &mut selected_model).await
                };
                if let Err(error) = ensured {
                    let context = OutputContext::from(&request);
                    send(
                        &event_tx,
                        agent,
                        Some(&context),
                        AgentEvent::Error(builtin_probe_agent_error(spec, error)),
                    )
                    .await;
                    continue;
                }
                let policy = request.policy;
                active = Some(spawn_turn(
                    agent,
                    spec,
                    request,
                    selected_model.clone(),
                    policy,
                    cwd.clone(),
                    event_tx.clone(),
                ));
            }
            CustomCommand::Cancel => stop_turn(agent, active.take(), &event_tx).await,
            CustomCommand::ListModels => {
                let event = match list_models(spec, &cwd).await {
                    Ok(models) => {
                        if is_builtin_grok(spec) {
                            let ids: Vec<String> =
                                models.iter().map(|model| model.id.clone()).collect();
                            selected_model = select_grok_model(&ids, selected_model.as_deref());
                        } else if spec.builtin && selected_model.is_none() {
                            selected_model = models.first().map(|model| model.id.clone());
                        }
                        AgentEvent::ModelsListed {
                            models,
                            selected: selected_model.clone(),
                            selected_effort: None,
                        }
                    }
                    Err(error) => AgentEvent::Error(builtin_probe_agent_error(spec, error)),
                };
                send(&event_tx, agent, None, event).await;
            }
            CustomCommand::SelectModel(model) => {
                let validated = if is_builtin_grok(spec) {
                    dmuxai::model_policy::validate_model_for_runner("grok", &model)
                } else {
                    dmuxai::custom_agent::validate_custom_model(spec, &model)
                };
                if let Err(error) = validated {
                    send(
                        &event_tx,
                        agent,
                        None,
                        AgentEvent::Error(AgentError::model_unavailable(error)),
                    )
                    .await;
                    continue;
                }
                selected_model = Some(model.clone());
                send(&event_tx, agent, None, AgentEvent::ModelSelected(model)).await;
            }
        }
    }
}

/// Lists the models for the catalog. The built-in preset is bounded by a
/// timeout and its policy errors name the way out (FR-812).
async fn list_models(spec: &CustomAgentSpec, cwd: &Path) -> Result<Vec<ModelInfo>, String> {
    let timeout = spec.builtin.then_some(BUILTIN_MODELS_TIMEOUT);
    let mut ids = list_model_ids(spec, cwd, timeout).await?;
    // Grok never inserts an id that `grok models` did not list (FR-895).
    if !is_builtin_grok(spec)
        && let Some(default) = &spec.default_model
        && !ids.contains(default)
    {
        ids.insert(0, default.clone());
    }
    Ok(ids
        .into_iter()
        .map(|id| ModelInfo::new(id.clone(), id))
        .collect())
}

/// The built-in preset without a picked model uses the first allowed listed
/// model, so a turn never falls back to opencode's own default model (FR-812).
async fn ensure_builtin_model(
    spec: &CustomAgentSpec,
    cwd: &Path,
    selected: &mut Option<String>,
) -> Result<(), String> {
    if !spec.builtin || selected.is_some() {
        return Ok(());
    }
    let models = list_models(spec, cwd).await?;
    let first = models
        .first()
        .map(|model| model.id.clone())
        .ok_or_else(|| policy_message(spec, None))?;
    *selected = Some(first);
    Ok(())
}

/// Grok probes `grok models` on every send, even when a model string is already
/// filled in (FR-896). Auth and the allowed-id filter run before `grok -p`.
async fn ensure_grok_model(
    spec: &CustomAgentSpec,
    cwd: &Path,
    selected: &mut Option<String>,
) -> Result<(), String> {
    let models = list_models(spec, cwd).await?;
    let ids: Vec<String> = models.into_iter().map(|model| model.id).collect();
    match select_grok_model(&ids, selected.as_deref()) {
        Some(id) => {
            *selected = Some(id);
            Ok(())
        }
        None => Err(grok_no_allowed_model_message()),
    }
}

fn mode_names(policy: TurnPolicy) -> (&'static str, &'static str) {
    match policy {
        TurnPolicy::ReadOnly => ("ask", "deny"),
        TurnPolicy::Agent => ("implement", "allow"),
    }
}

fn json_string_at<'a>(value: &'a serde_json::Value, path: &str) -> Option<&'a str> {
    value.pointer(path).and_then(serde_json::Value::as_str)
}

fn pointer_equals(value: &serde_json::Value, path: &str, expected: &str) -> bool {
    json_string_at(value, path) == Some(expected)
}

fn first_json_string_at(value: &serde_json::Value, paths: &[&str]) -> Option<String> {
    paths
        .iter()
        .find_map(|path| json_string_at(value, path))
        .map(str::to_owned)
}

fn tool_event_matches(spec: &CustomAgentSpec, value: &serde_json::Value) -> bool {
    if let Some(when) = &spec.tool_when
        && pointer_equals(value, &when.path, &when.equals)
    {
        return true;
    }
    // Built-in opencode accepts either the wrapper line type or the part type.
    is_builtin_opencode(spec)
        && (pointer_equals(value, "/type", "tool_use")
            || pointer_equals(value, "/part/type", "tool"))
}

fn first_line(value: &str) -> String {
    value.lines().next().unwrap_or_default().trim().to_owned()
}

/// Extracts only safe, short input fields; never file contents or tool output.
fn safe_input_summary(value: &serde_json::Value) -> Option<String> {
    const SAFE_KEYS: &[&str] = &[
        "title",
        "command",
        "filePath",
        "file_path",
        "path",
        "target_file",
        "file",
        "filename",
        "description",
        "query",
        "pattern",
        "url",
    ];
    match value {
        serde_json::Value::String(text) => {
            let line = first_line(text);
            (!line.is_empty()).then_some(line)
        }
        serde_json::Value::Object(map) => SAFE_KEYS
            .iter()
            .find_map(|key| map.get(*key).and_then(safe_input_summary)),
        serde_json::Value::Array(items) => items.iter().find_map(safe_input_summary),
        _ => None,
    }
}

fn file_path_from_input(value: &serde_json::Value) -> Option<String> {
    const PATH_KEYS: &[&str] = &[
        "filePath",
        "file_path",
        "filepath",
        "path",
        "target_file",
        "file",
        "filename",
    ];
    match value {
        serde_json::Value::Object(map) => PATH_KEYS
            .iter()
            .find_map(|key| map.get(*key).and_then(file_path_from_input)),
        serde_json::Value::String(text) => {
            let line = first_line(text);
            (!line.is_empty()).then_some(line)
        }
        _ => None,
    }
}

fn lexical_normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    normalized.push(component.as_os_str());
                }
            }
            _ => normalized.push(component.as_os_str()),
        }
    }
    normalized
}

/// Returns a workspace-relative path, or `None` when the path is outside it.
fn workspace_relative_path(cwd: &Path, raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let path = Path::new(raw);
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    };
    let absolute = lexical_normalize(&absolute);
    let cwd = lexical_normalize(cwd);
    let relative = absolute.strip_prefix(&cwd).ok()?;
    let text = relative.to_string_lossy().replace('\\', "/");
    (!text.is_empty()).then_some(text)
}

fn tool_status(state: Option<&str>) -> ToolStatus {
    match state.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("completed" | "complete" | "success" | "succeeded" | "done" | "ok" | "done_ok") => {
            ToolStatus::Ok
        }
        Some("error" | "failed" | "failure" | "cancelled" | "canceled" | "denied") => {
            ToolStatus::Failed
        }
        _ => ToolStatus::Running,
    }
}

/// Parses one JSONL tool line into an [`ActivityItem::Tool`] (FR-2430..FR-2433).
/// Unknown shapes and non-matching lines return `None`.
fn tool_activity_from_line(spec: &CustomAgentSpec, line: &str, cwd: &Path) -> Option<ActivityItem> {
    let value = serde_json::from_str::<serde_json::Value>(line).ok()?;
    if !tool_event_matches(spec, &value) {
        return None;
    }

    let name = spec
        .tool_name_path
        .as_deref()
        .and_then(|path| json_string_at(&value, path))
        .map(str::to_owned)
        .or_else(|| {
            first_json_string_at(
                &value,
                &["/part/tool", "/tool", "/tool_name", "/part/name", "/name"],
            )
        })
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "tool".to_owned());

    let title = spec
        .tool_title_path
        .as_deref()
        .and_then(|path| json_string_at(&value, path))
        .map(str::to_owned)
        .or_else(|| {
            first_json_string_at(
                &value,
                &[
                    "/part/state/title",
                    "/part/title",
                    "/title",
                    "/step_update/tool_info/title",
                ],
            )
        });

    let input = [
        "/part/state/input",
        "/input",
        "/tool_input",
        "/arguments",
        "/args",
        "/step_update/tool_info/parameters",
    ]
    .iter()
    .find_map(|path| value.pointer(path));

    let state = first_json_string_at(
        &value,
        &[
            "/part/state/status",
            "/status",
            "/step_update/state",
            "/state/status",
            "/state",
        ],
    );
    let status = tool_status(state.as_deref());

    let file_path = input.and_then(file_path_from_input).or_else(|| {
        title
            .as_deref()
            .and_then(|title| workspace_relative_path(cwd, title))
    });

    let target = if crate::progress::is_file_edit_tool_name(&name) {
        match file_path {
            Some(path) => workspace_relative_path(cwd, &path).unwrap_or(path),
            None => title
                .as_deref()
                .map(first_line)
                .filter(|line| !line.is_empty())
                .or_else(|| input.and_then(safe_input_summary))
                .unwrap_or_default(),
        }
    } else {
        let title = title
            .as_deref()
            .map(first_line)
            .filter(|line| !line.is_empty() && line != &name);
        title
            .or_else(|| input.and_then(safe_input_summary))
            .unwrap_or_default()
    };

    let target = crate::progress::sanitize_summary(&target, crate::progress::MAX_SUMMARY_CHARS);
    if target.is_empty() && name == "tool" {
        return None;
    }

    Some(ActivityItem::Tool {
        name,
        target,
        status,
        duration_ms: None,
        detail: String::new(),
    })
}

fn jsonl_type_label(line: &str) -> Option<String> {
    let value = serde_json::from_str::<serde_json::Value>(line).ok()?;
    value
        .get("type")
        .and_then(serde_json::Value::as_str)
        .or_else(|| value.get("event").and_then(serde_json::Value::as_str))
        .map(str::to_owned)
}

fn spawn_turn(
    agent: Agent,
    spec: &'static CustomAgentSpec,
    request: AgentRequest,
    model: Option<String>,
    mode: TurnPolicy,
    cwd: PathBuf,
    event_tx: mpsc::Sender<AgentOutput>,
) -> ActiveTurn {
    let context = OutputContext::from(&request);
    let pgid = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let leg_cwd = super::request_cwd(&cwd, &request);
    let settings = dmuxai::settings::DmuxSettings::load(leg_cwd.as_ref());
    let uses_acp = is_builtin_grok(spec)
        && settings.grok_protocol == dmuxai::runner_protocol::RunnerProtocol::Acp;
    let acp_cancel = uses_acp.then(super::acp::new_cancel_flag);
    let stopping = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let turn_context = context.clone();
    let turn_pgid = pgid.clone();
    let cancel_for_turn = acp_cancel.clone();
    let turn_stopping = stopping.clone();
    let handle = tokio::spawn(async move {
        send(&event_tx, agent, Some(&turn_context), AgentEvent::Started).await;
        let result = run_turn(
            agent,
            spec,
            &request,
            model,
            mode,
            leg_cwd.as_ref(),
            &event_tx,
            &turn_context,
            &turn_pgid,
            cancel_for_turn,
        )
        .await;
        if turn_stopping.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let event = match result {
            Ok(()) => AgentEvent::Completed,
            Err(error) if error.kind == AgentErrorKind::Cancelled => AgentEvent::Cancelled,
            Err(error) => AgentEvent::Error(error),
        };
        send(&event_tx, agent, Some(&turn_context), event).await;
    });
    ActiveTurn {
        handle,
        context,
        pgid,
        acp_cancel,
        stopping,
    }
}

/// Removes the temp config file when the turn ends (including cancellation).
struct TempFile(Option<PathBuf>);
impl Drop for TempFile {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Writes content to a private temp file with 0600 permissions (create_new).
fn write_private_temp_file(path: &Path, content: &str, label: &str) -> Result<(), String> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("{label}: {e}"))?;
    file.write_all(content.as_bytes())
        .map_err(|e| format!("{label}: {e}"))?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn run_turn(
    agent: Agent,
    spec: &CustomAgentSpec,
    request: &AgentRequest,
    model: Option<String>,
    _mode: TurnPolicy,
    cwd: &Path,
    event_tx: &mpsc::Sender<AgentOutput>,
    context: &OutputContext,
    pgid: &std::sync::atomic::AtomicU32,
    acp_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
) -> Result<(), AgentError> {
    let settings = dmuxai::settings::DmuxSettings::load(cwd);
    if is_builtin_grok(spec)
        && settings.grok_protocol == dmuxai::runner_protocol::RunnerProtocol::Acp
    {
        let model_id = super::acp_runner::acp_model_arg("grok", model.as_deref())
            .map_err(AgentError::model_unavailable)?
            .ok_or_else(|| AgentError::model_unavailable(grok_no_allowed_model_message()))?;
        let model_id = model_id.as_str();
        let program = spec
            .command
            .first()
            .ok_or_else(|| AgentError::process_exit(format!("{}: empty command", spec.label())))?;
        let effort = spec
            .env
            .get("GROK_REASONING_EFFORT")
            .cloned()
            .or_else(|| std::env::var("GROK_REASONING_EFFORT").ok());
        let read_only = request.policy == TurnPolicy::ReadOnly;
        let args = super::acp_runner::grok_acp_argv(model_id, effort.as_deref(), read_only);
        let permission_ctx = super::acp::PermissionContext {
            workspace: cwd.to_string_lossy().into_owned(),
            sensitive_gate_active: false,
            // FR-1413: grok has no ACP modes; dmuxai denies writes itself.
            read_only_fail_closed: read_only,
        };
        let cancel = acp_cancel.unwrap_or_else(super::acp::new_cancel_flag);
        let user_cancel = cancel.clone();
        let outcome = super::acp_runner::run_agent_acp_turn(
            Path::new(program),
            &args,
            cwd,
            request,
            agent,
            event_tx,
            permission_ctx,
            super::acp::AcpRunnerKind::Grok,
            super::acp::AcpLifecycle::Delegate,
            cancel,
            None,
            Some(model_id.to_owned()),
            None,
            None,
        )
        .await
        .map_err(|e| {
            super::map_acp_io_error(
                "grok",
                super::RunnerNotInstalledTarget::Grok,
                Path::new(program),
                e,
            )
        })?;
        if outcome.cancelled && !user_cancel.load(std::sync::atomic::Ordering::SeqCst) {
            send(
                event_tx,
                agent,
                Some(&OutputContext::from(request)),
                AgentEvent::Notice(super::acp::PERMISSION_DENIED_NOTICE.to_owned()),
            )
            .await;
        }
        if outcome.cancelled {
            return Err(AgentError::cancelled("ACP turn cancelled"));
        }
        return Ok(());
    }
    let (mode_name, edit) = mode_names(request.policy);
    let mut ctx = SubstitutionContext::new(
        request.prompt.clone(),
        cwd.display().to_string(),
        mode_name,
        edit,
    );
    ctx.model = model;
    ctx.images = request
        .image_paths
        .iter()
        .map(|path| path.display().to_string())
        .collect();
    ctx.session_id = request.resume_session.clone();

    // Per-agent system prompt (PR-2.5 part 3): expose text to placeholders.
    let system_prompt_text = request.system_prompt.as_ref().map(|p| p.text.clone());
    ctx.system_prompt = system_prompt_text.clone();

    // Create a temp file containing the prompt text only when {system_prompt_file}
    // is actually used in the spec (command, env, template, or system_prompt_arg).
    let contains_placeholder = |value: &str, needle: &str| value.contains(needle);
    let uses_system_prompt_file = system_prompt_text.is_some()
        && (spec
            .command
            .iter()
            .any(|v| contains_placeholder(v, "{system_prompt_file}"))
            || spec
                .env
                .values()
                .any(|v| contains_placeholder(v, "{system_prompt_file}"))
            || spec
                .temp_config_template
                .as_ref()
                .is_some_and(|t| contains_placeholder(t, "{system_prompt_file}"))
            || spec
                .system_prompt_arg
                .iter()
                .any(|v| contains_placeholder(v, "{system_prompt_file}")));
    let mut temp_system_prompt = TempFile(None);
    if uses_system_prompt_file && let Some(text) = &system_prompt_text {
        let path = std::env::temp_dir().join(format!(
            "dmuxai-{}-{}-system-prompt.txt",
            spec.name,
            uuid::Uuid::new_v4()
        ));
        write_private_temp_file(&path, text, "system prompt").map_err(AgentError::process_exit)?;
        ctx.system_prompt_file = Some(path.display().to_string());
        temp_system_prompt.0 = Some(path);
    }

    // opencode builtin: native delivery via temp config `instructions` array.
    // Fallback when no temp_config_template: prepend the block to the prompt.
    if dmuxai::custom_agent::is_builtin_opencode(spec)
        && let Some(sp) = &request.system_prompt
        && spec.temp_config_template.is_none()
    {
        ctx.prompt = format!(
            "{}{}",
            dmuxai::agent_prompt::prepend_block(&sp.text),
            ctx.prompt
        );
    }

    let mut temp = TempFile(None);
    let mut temp_system_prompt_instructions = TempFile(None);
    if let Some(template) = &spec.temp_config_template {
        let path = std::env::temp_dir().join(format!(
            "dmuxai-{}-{}.json",
            spec.name,
            uuid::Uuid::new_v4()
        ));
        let mut body = substitute(template, &ctx).unwrap_or_else(|| template.clone());

        // opencode: write prompt text to a temp file and merge `instructions`.
        if dmuxai::custom_agent::is_builtin_opencode(spec)
            && let Some(sp) = &request.system_prompt
        {
            let path = std::env::temp_dir().join(format!(
                "dmuxai-{}-{}-instructions.txt",
                spec.name,
                uuid::Uuid::new_v4()
            ));
            write_private_temp_file(&path, &sp.text, "system prompt")
                .map_err(AgentError::process_exit)?;
            let abs = path.display().to_string();
            if let Ok(mut json) = serde_json::from_str::<serde_json::Value>(&body)
                && let Some(obj) = json.as_object_mut()
            {
                let entry = obj
                    .entry("instructions".to_owned())
                    .or_insert_with(|| serde_json::json!([]));
                if let Some(arr) = entry.as_array_mut() {
                    arr.push(serde_json::Value::String(abs.clone()));
                } else {
                    // replace non-array with array containing path
                    obj.insert("instructions".to_owned(), serde_json::json!([abs]));
                }
                if let Ok(serialized) = serde_json::to_string(&json) {
                    body = serialized;
                }
            }
            temp_system_prompt_instructions.0 = Some(path);
        }

        write_private_temp_file(&path, &body, "temp config").map_err(AgentError::process_exit)?;
        ctx.temp_config = Some(path.display().to_string());
        temp.0 = Some(path);
    }

    let argv = build_argv(spec, &ctx);
    let program = argv
        .first()
        .ok_or_else(|| AgentError::process_exit(format!("{}: empty command", spec.label())))?;
    let command = dmuxai::custom_agent::build_custom_command(spec, &ctx, cwd)
        .map_err(AgentError::process_exit)?;

    let supervisor_config = dmuxai::process::supervisor::SupervisorConfig {
        label: spec.label().to_owned(),
        idle_timeout: spec.idle_timeout_secs().map(Duration::from_secs),
        total_timeout: Some(Duration::from_secs(spec.timeout_secs())),
        stderr_tail_bytes: STDERR_LIMIT,
        term_grace: TERM_GRACE,
        stderr_drain_grace: STDERR_DRAIN_GRACE,
        ..Default::default()
    };

    // FR-2125: an edit-allowed turn that leaves the workspace changed is
    // evidence of work, so an empty final reply is not a failure. Sample the
    // workspace before the child starts.
    let edit_allowed = request.policy == TurnPolicy::Agent;
    let fingerprint_before = if edit_allowed {
        workspace_fingerprint(cwd).await
    } else {
        None
    };

    let mut supervised =
        dmuxai::process::supervisor::spawn(command, supervisor_config).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                let target = if is_builtin_opencode(spec) {
                    super::RunnerNotInstalledTarget::Opencode
                } else if is_builtin_grok(spec) {
                    super::RunnerNotInstalledTarget::Grok
                } else {
                    super::RunnerNotInstalledTarget::Custom {
                        label: spec.label(),
                    }
                };
                super::runner_not_installed_error(target, program)
            } else {
                AgentError::process_exit(format!(
                    "{}: failed to start {program}: {error}",
                    spec.label()
                ))
            }
        })?;
    pgid.store(supervised.pgid(), std::sync::atomic::Ordering::SeqCst);

    if let Some(mut stdin) = supervised.take_stdin() {
        let mut prompt = ctx.prompt.clone();
        for image in &ctx.images {
            prompt.push_str(&format!(" @{image}"));
        }
        stdin
            .write_all(prompt.as_bytes())
            .await
            .map_err(|error| AgentError::process_exit(format!("stdin: {error}")))?;
        drop(stdin);
    }

    let effective_output = spec.effective_output();
    // FR-2440, FR-2441: the collector keeps synthetic parts and compaction
    // summaries out of the reply.
    let mut reply = dmuxai::custom_agent::ReplyCollector::new(spec);
    let mut jsonl_error: Option<String> = None;
    let mut bound_session: Option<String> = None;
    let mut grok_tools = dmuxai::custom_agent::is_builtin_grok(spec)
        .then(|| dmuxai::grok_activity::GrokToolTracker::new(cwd));
    let mut done = false;
    let mut checked_first_nonempty_stdout = false;
    let mut last_stdout_produced_text = false;
    let mut jsonl_error_eligible = false;
    let stall_policy = settings
        .runner_fallback
        .stall_policy_for(&spec.name.to_ascii_lowercase());
    let mut stall_detector = stall_policy
        .map(|p| dmuxai::runner_fallback::StallDetector::new(p, std::time::Instant::now()));
    let stall_keepalive_re = spec
        .stall_keepalive
        .as_deref()
        .and_then(|p| regex::Regex::new(p).ok());

    let status = loop {
        // FR-5030: tick even without a stall policy so a fatal stderr line can
        // fail the turn while stdout stays open.
        let event = match supervised.next_line_with_tick(Duration::from_secs(1)).await {
            Ok(event) => event,
            Err(e) => {
                let _ = supervised.stop().await;
                return Err(AgentError::process_exit(e.to_string()));
            }
        };

        match event {
            dmuxai::process::supervisor::LineEvent::Tick => {
                if let Some(reason) = fatal_stderr_reason(spec, &supervised.stderr_snapshot()) {
                    let _ = supervised.stop().await;
                    flush_reply_text(&mut reply, event_tx, agent, context).await;
                    return Err(stderr_failure_error(spec, reason));
                }
                if let Some(detector) = &stall_detector
                    && let Some(reason) = detector.check(std::time::Instant::now())
                {
                    let _ = supervised.stop().await;
                    flush_reply_text(&mut reply, event_tx, agent, context).await;
                    return Err(AgentError::stalled(format!(
                        "{} stalled: {reason}",
                        spec.label()
                    )));
                }
            }
            dmuxai::process::supervisor::LineEvent::Idle(d) => {
                let _ = supervised.stop().await;
                flush_reply_text(&mut reply, event_tx, agent, context).await;
                return Err(AgentError::idle(
                    dmuxai::process::supervisor::idle_error_message(spec.label(), d.as_secs()),
                ));
            }
            dmuxai::process::supervisor::LineEvent::Timeout(_) => {
                let _ = supervised.stop().await;
                flush_reply_text(&mut reply, event_tx, agent, context).await;
                let (msg, hint) = timeout_parts(spec);
                return Err(AgentError::timeout(msg).with_hint(hint));
            }
            dmuxai::process::supervisor::LineEvent::Eof => {
                break supervised.finish(DONE_EXIT_GRACE).await;
            }
            dmuxai::process::supervisor::LineEvent::Line(line) => {
                let is_non_empty = !line.trim().is_empty();
                let mut line_produced_text = false;

                if let Some(detector) = &mut stall_detector {
                    let now = std::time::Instant::now();
                    if dmuxai::runner_fallback::is_api_retry_line(&line) {
                        detector.observe_api_retry(now);
                    } else if let Ok(v) = serde_json::from_str::<serde_json::Value>(&line)
                        && v.pointer("/step_update/step_type")
                            .and_then(serde_json::Value::as_str)
                            == Some("tool")
                    {
                        let state = v
                            .pointer("/step_update/state")
                            .and_then(serde_json::Value::as_str);
                        if state == Some("ACTIVE") {
                            detector.observe_tool_started(now);
                        } else {
                            detector.observe_tool_finished(now);
                        }
                    } else if stall_keepalive_re
                        .as_ref()
                        .is_some_and(|re| re.is_match(&line))
                    {
                        detector.observe_keepalive();
                    } else if !line.trim().is_empty() {
                        detector.observe_progress(now);
                    }

                    if let Some(reason) = detector.check(now) {
                        let _ = supervised.stop().await;
                        flush_reply_text(&mut reply, event_tx, agent, context).await;
                        return Err(AgentError::stalled(format!(
                            "{} stalled: {reason}",
                            spec.label()
                        )));
                    }
                }
                if !checked_first_nonempty_stdout && !line.trim().is_empty() {
                    checked_first_nonempty_stdout = true;
                    if effective_output == CustomAgentOutput::Text
                        && serde_json::from_str::<serde_json::Value>(line.trim())
                            .ok()
                            .is_some_and(|v| v.is_object())
                    {
                        send(
                            event_tx,
                            agent,
                            Some(context),
                            AgentEvent::Notice(
                                "output looks like JSONL; set output = \"jsonl\" and text_path in dmuxai.toml (docs/agents/custom-agents.md)"
                                    .to_string(),
                            ),
                        )
                        .await;
                    }
                }
                if is_non_empty {
                    let type_label = (effective_output == CustomAgentOutput::Jsonl)
                        .then(|| jsonl_type_label(&line))
                        .flatten();
                    send(
                        event_tx,
                        agent,
                        Some(context),
                        AgentEvent::OutputLine { type_label },
                    )
                    .await;
                }
                match effective_output {
                    CustomAgentOutput::Text => {
                        let chunk = format!("{line}\n");
                        if is_non_empty {
                            line_produced_text = true;
                        }
                        reply.push_raw(&chunk);
                        send(event_tx, agent, Some(context), AgentEvent::TextDelta(chunk)).await;
                    }
                    CustomAgentOutput::Jsonl => {
                        if let Some(tracker) = grok_tools.as_mut()
                            && let Some(item) = tracker.observe(&line)
                        {
                            send(event_tx, agent, Some(context), AgentEvent::Activity(item)).await;
                        }
                        if let Some(item) = tool_activity_from_line(spec, &line, cwd) {
                            send(event_tx, agent, Some(context), AgentEvent::Activity(item)).await;
                        }
                        let parsed = parse_jsonl_line(spec, &line);
                        if let Some(session) = parsed.session_id.clone()
                            && bound_session.as_deref() != Some(session.as_str())
                        {
                            bound_session = Some(session.clone());
                            send(
                                event_tx,
                                agent,
                                Some(context),
                                AgentEvent::ProviderSessionBound(session),
                            )
                            .await;
                        }
                        if let Some(text) = parsed.text.as_deref()
                            && !text.is_empty()
                        {
                            line_produced_text = true;
                        }
                        // FR-2440, FR-2441: synthetic parts are skipped and a
                        // compaction summary is dropped instead of streamed.
                        if let Some(chunk) = reply.push(&parsed) {
                            send(event_tx, agent, Some(context), AgentEvent::TextDelta(chunk))
                                .await;
                        }
                        if parsed.compacted {
                            send(
                                event_tx,
                                agent,
                                Some(context),
                                AgentEvent::Notice(
                                    dmuxai::custom_agent::COMPACTION_NOTICE.to_owned(),
                                ),
                            )
                            .await;
                        }
                        if let Some(error) = parsed.error
                            && !error.trim().is_empty()
                        {
                            if jsonl_error.is_none() || line_produced_text {
                                jsonl_error_eligible =
                                    line_produced_text || last_stdout_produced_text;
                            }
                            jsonl_error = Some(error);
                            // FR-5030: a JSON error is terminal even if the
                            // runner keeps stdout open.
                            let _ = supervised.stop().await;
                            break supervised.finish(DONE_EXIT_GRACE).await;
                        }
                        if parsed.done {
                            done = true;
                            break supervised.finish(DONE_EXIT_GRACE).await;
                        }
                    }
                }
                if is_non_empty {
                    last_stdout_produced_text = line_produced_text;
                }
                if let Some(reason) = fatal_stderr_reason(spec, &supervised.stderr_snapshot()) {
                    let _ = supervised.stop().await;
                    flush_reply_text(&mut reply, event_tx, agent, context).await;
                    return Err(stderr_failure_error(spec, reason));
                }
            }
        }
    };

    // FR-2441: release the text of the last message before the turn ends.
    if let Some(chunk) = reply.finish() {
        send(event_tx, agent, Some(context), AgentEvent::TextDelta(chunk)).await;
    }

    let stderr_text = supervised.stderr_tail().await;
    let exit_ok = done || status.success();
    // FR-2125: sample the workspace again after the child exited.
    let fingerprint_after = if edit_allowed {
        workspace_fingerprint(cwd).await
    } else {
        None
    };
    let workspace_changed = matches!(
        (fingerprint_before.as_deref(), fingerprint_after.as_deref()),
        (Some(before), Some(after)) if before != after
    );

    // FR-2443: if the stream ended right after a compaction continuation without
    // an answer, the turn must fail even if the workspace changed.
    if reply.compacted_without_answer() {
        return Err(AgentError::compacted_unfinished(format!(
            "{} stopped after context compaction without a final answer; resume the session to continue",
            spec.label()
        )));
    }

    // FR-2532, FR-2534: runner lifecycle-based completion.
    if let Some(reason) = reply.unfinished_reason(spec, exit_ok) {
        return Err(AgentError::unfinished(reason));
    }

    let outcome = dmuxai::custom_agent::classify_turn_outcome(
        spec,
        exit_ok,
        reply.reply(),
        &stderr_text,
        jsonl_error.as_deref(),
        workspace_changed,
    );
    if let dmuxai::custom_agent::TurnOutcome::SuccessWithoutReply = outcome {
        // FR-2125: the runner did the work but sent no final message.
        send(
            event_tx,
            agent,
            Some(context),
            AgentEvent::Notice(format!(
                "{} finished without a final message; workspace files changed",
                spec.label()
            )),
        )
        .await;
        return Ok(());
    }
    if let dmuxai::custom_agent::TurnOutcome::Failed(reason) = outcome {
        let is_policy = spec
            .failure_stderr
            .as_deref()
            .and_then(|p| regex::Regex::new(p).ok())
            .is_some_and(|re| re.is_match(&stderr_text));

        let err_candidate = jsonl_error
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| stderr_text.trim());

        let error_at_final = if jsonl_error
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty())
        {
            jsonl_error_eligible
        } else {
            last_stdout_produced_text
        };

        if !is_policy
            && !reply.reply().trim().is_empty()
            && error_at_final
            && dmuxai::runner_fallback::is_transient_provider_error(err_candidate)
        {
            let truncated: String = err_candidate.chars().take(200).collect();
            let label = spec.label();
            send(
                event_tx,
                agent,
                Some(context),
                AgentEvent::Notice(format!(
                    "{label} reported a provider error after its final result ({truncated}); the result was kept (#151)."
                )),
            )
            .await;
            return Ok(());
        }

        let message = format!("{} failed: {reason}", spec.label());
        let default_kind = if jsonl_error
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty())
        {
            AgentErrorKind::Provider
        } else if is_policy {
            AgentErrorKind::Policy
        } else if !exit_ok {
            AgentErrorKind::ProcessExit
        } else {
            AgentErrorKind::Provider
        };

        let runner_name = if is_builtin_grok(spec) {
            "grok"
        } else {
            spec.label()
        };

        let err = if is_policy {
            AgentError::policy(message)
        } else if let Some(auth_err) = classify_login_failure(runner_name, default_kind, &message) {
            auth_err
        } else if let Some(auth_err) = jsonl_error
            .as_deref()
            .and_then(|text| classify_login_failure(runner_name, default_kind, text))
            .or_else(|| classify_login_failure(runner_name, default_kind, &stderr_text))
        {
            let auth_msg = format!("{} failed: {}", spec.label(), auth_err.message);
            AgentError::auth(auth_msg)
        } else {
            match default_kind {
                AgentErrorKind::ProcessExit => AgentError::process_exit(message),
                _ => AgentError::provider(message),
            }
        };
        return Err(err);
    }
    Ok(())
}

/// How long the workspace fingerprint command may run before it is abandoned.
const WORKSPACE_FINGERPRINT_TIMEOUT: Duration = Duration::from_secs(5);

/// Cheap fingerprint of the workspace state: the raw `git status` porcelain
/// output. Returns `None` when git is missing, the workspace is not a
/// repository, or the command does not finish in time (FR-2125).
///
/// DmuxAI's own temp config and system-prompt files are written to the system
/// temp directory, outside the workspace, so they never appear in the
/// fingerprint.
async fn workspace_fingerprint(cwd: &Path) -> Option<String> {
    let mut command = tokio::process::Command::new("git");
    dmuxai::process::apply_child_cwd_tokio(&mut command, cwd);
    command
        .args(["status", "--porcelain=v1", "-z", "--untracked-files=normal"])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(WORKSPACE_FINGERPRINT_TIMEOUT, command.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// How long the process may take to exit on its own after its `done_when` line or EOF.
const DONE_EXIT_GRACE: Duration = Duration::from_secs(3);
/// How long SIGTERM gets before SIGKILL when stopping a finished turn's group.
const TERM_GRACE: Duration = Duration::from_secs(2);
/// How long stderr may stay open after the process exited.
const STDERR_DRAIN_GRACE: Duration = Duration::from_secs(2);

async fn stop_turn(agent: Agent, turn: Option<ActiveTurn>, event_tx: &mpsc::Sender<AgentOutput>) {
    if let Some(turn) = turn {
        if let Some(cancel) = &turn.acp_cancel {
            cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = tokio::time::timeout(std::time::Duration::from_millis(1600), turn.handle).await;
        } else {
            let pgid = turn.pgid.load(std::sync::atomic::Ordering::SeqCst);
            turn.stopping
                .store(true, std::sync::atomic::Ordering::SeqCst);
            dmuxai::process::supervisor::terminate_tree(pgid, TERM_GRACE).await;
            turn.handle.abort();
            let _ = turn.handle.await;
        }
        send(event_tx, agent, Some(&turn.context), AgentEvent::Cancelled).await;
    }
}

async fn send(
    event_tx: &mpsc::Sender<AgentOutput>,
    agent: Agent,
    context: Option<&OutputContext>,
    event: AgentEvent,
) {
    super::emit(event_tx, agent, context, event).await;
}

/// Streams the text of the open message when a turn ends before the runner
/// closed its last message (FR-2441).
async fn flush_reply_text(
    reply: &mut dmuxai::custom_agent::ReplyCollector,
    event_tx: &mpsc::Sender<AgentOutput>,
    agent: Agent,
    context: &OutputContext,
) {
    if let Some(chunk) = reply.finish() {
        send(event_tx, agent, Some(context), AgentEvent::TextDelta(chunk)).await;
    }
}

// The fake agent is a POSIX shell script; keep test-only on unix.
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::agent::{ConversationId, TurnId};

    static CUSTOM_ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[allow(clippy::await_holding_lock)]
    async fn with_custom_env<F>(xdg_dir: &std::path::Path, work: F) -> F::Output
    where
        F: std::future::Future,
    {
        let _tokio_guard = CUSTOM_ENV_LOCK.lock().await;
        let _env_guard = dmuxai::state_path::test_env_lock();
        let saved_xdg = std::env::var("XDG_CONFIG_HOME").ok();
        unsafe {
            std::env::set_var("XDG_CONFIG_HOME", xdg_dir);
        }
        let result = work.await;
        unsafe {
            match saved_xdg {
                Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
                None => std::env::remove_var("XDG_CONFIG_HOME"),
            }
        }
        result
    }

    fn fixture() -> String {
        format!(
            "{}/tests/fixtures/fake-agent.sh",
            env!("CARGO_MANIFEST_DIR")
        )
    }

    fn spec(behavior: &str, extra: &str) -> &'static CustomAgentSpec {
        let toml = format!(
            "name = \"fake\"\ncommand = [\"{}\", \"{behavior}\", \"-m\", \"{{model}}\", \"{{prompt}}\"]\nfailure_stderr = \"(?i)permission denied\"\n{extra}",
            fixture()
        );
        Box::leak(Box::new(toml::from_str(&toml).unwrap()))
    }

    async fn run(spec: &CustomAgentSpec, model: Option<&str>) -> (Result<(), AgentError>, String) {
        run_with_policy(spec, model, TurnPolicy::Agent).await
    }

    async fn run_with_policy(
        spec: &CustomAgentSpec,
        model: Option<&str>,
        policy: TurnPolicy,
    ) -> (Result<(), AgentError>, String) {
        let (tx, mut rx) = mpsc::channel(64);
        let request = AgentRequest {
            conversation_id: ConversationId::new("c"),
            turn_id: TurnId::new("t"),
            prompt: "hi --model x".to_owned(),
            resume_session: None,
            image_paths: Vec::new(),
            policy,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        let context = OutputContext::from(&request);
        let pgid = std::sync::atomic::AtomicU32::new(0);
        let cwd = std::env::temp_dir();
        let result = run_turn(
            Agent::Custom(0),
            spec,
            &request,
            model.map(str::to_owned),
            policy,
            &cwd,
            &tx,
            &context,
            &pgid,
            None,
        )
        .await;
        drop(tx);
        let mut text = String::new();
        while let Some(output) = rx.recv().await {
            if let AgentEvent::TextDelta(delta) = output.event {
                text.push_str(&delta);
            }
        }
        (result, text)
    }

    #[tokio::test]
    async fn tc_348_text_mode_json_stdout_emits_jsonl_notice() {
        let spec = spec("jsonl", "output = \"text\"\nlabel = \"json-hint-runner\"");
        let (result, events) = run_turn_capture_events(spec).await;
        assert_eq!(result, Ok(()));
        let jsonl_notices: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Notice(msg) if msg.contains("output looks like JSONL") => {
                    Some(msg.clone())
                }
                _ => None,
            })
            .collect();
        assert_eq!(jsonl_notices.len(), 1, "events: {:?}", events);
        let text: String = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::TextDelta(delta) => Some(delta.clone()),
                _ => None,
            })
            .collect();
        assert!(
            text.contains("{\"type\":\"step_start\""),
            "text mode must keep raw stdout: {text}"
        );
        assert!(text.contains("echo:hi --model x"));
    }

    #[tokio::test]
    async fn tc_349_inferred_jsonl_stdout_no_jsonl_notice() {
        let spec = spec(
            "jsonl",
            "text_path = \"/part/text\"\nsession_id_path = \"/sessionID\"",
        );
        let (result, events) = run_turn_capture_events(spec).await;
        assert_eq!(result, Ok(()));
        assert!(
            !events.iter().any(|e| {
                matches!(e, AgentEvent::Notice(msg) if msg.contains("output looks like JSONL"))
            }),
            "inferred jsonl must not emit JSONL hint: {:?}",
            events
        );
        let text: String = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::TextDelta(delta) => Some(delta.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "echo:hi --model x");
    }

    // TC-332 / FR-332: provider output arrives, jsonl extracts text and session
    #[tokio::test]
    async fn tc_332_jsonl_agent_streams_text_and_keeps_prompt_as_one_arg() {
        let spec = spec(
            "jsonl",
            "output = \"jsonl\"\ntext_path = \"/part/text\"\nsession_id_path = \"/sessionID\"\nerror_path = \"/error/message\"",
        );
        let (result, text) = run(spec, Some("m1")).await;
        assert_eq!(result, Ok(()));
        assert_eq!(text, "echo:hi --model x");
    }

    // TC-2430 / FR-2430: built-in opencode tool_use lines become tool progress.
    #[tokio::test]
    async fn tc_2430_opencode_tool_lines_emit_tool_progress() {
        let mut spec = dmuxai::custom_agent::opencode_preset("opencode");
        spec.command = vec![fixture(), "jsonl_tool".to_owned(), "{prompt}".to_owned()];
        let dir = tempfile::tempdir().unwrap();
        let (result, events) = run_turn_capture_events_in(&spec, dir.path().to_path_buf()).await;
        assert_eq!(result, Ok(()), "events: {events:?}");

        let activity = events
            .iter()
            .find_map(|event| match event {
                AgentEvent::Activity(item) => Some(item),
                _ => None,
            })
            .expect("opencode tool line must emit an activity item");
        match activity {
            ActivityItem::Tool { name, target, .. } => {
                assert_eq!(name, "read");
                assert_eq!(target, "src/app.rs");
            }
            other => panic!("expected a tool activity item, got {other:?}"),
        }
        let line = crate::progress::format_progress_event(
            "opencode",
            &AgentEvent::Activity(activity.clone()),
            1,
        )
        .expect("tool activity maps to a progress line");
        assert_eq!(line.kind, "tool");
        assert!(line.summary.contains("read"), "{}", line.summary);
        assert!(line.summary.contains("src/app.rs"), "{}", line.summary);
    }

    // TC-2431 / FR-2431: edit tools emit file_edit with a workspace-relative
    // path and never the edit content.
    #[test]
    fn tc_2431_edit_tool_emits_file_edit_with_relative_path() {
        let spec = dmuxai::custom_agent::opencode_preset("opencode");
        let cwd = Path::new("/workspace/project");
        let line = r#"{"type":"tool_use","part":{"type":"tool","tool":"edit","state":{"status":"completed","input":{"filePath":"/workspace/project/src/app.rs","oldString":"before","newString":"SECRET_NEW_CONTENT"}}}}"#;

        let item = tool_activity_from_line(&spec, line, cwd).expect("edit line is a tool");
        match &item {
            ActivityItem::Tool {
                name,
                target,
                status,
                ..
            } => {
                assert_eq!(name, "edit");
                assert_eq!(target, "src/app.rs");
                assert_eq!(*status, ToolStatus::Ok);
            }
            other => panic!("expected a tool activity item, got {other:?}"),
        }

        let progress =
            crate::progress::format_progress_event("opencode", &AgentEvent::Activity(item), 1)
                .expect("file edit maps to a progress line");
        assert_eq!(progress.kind, "file_edit");
        assert!(
            progress.summary.contains("src/app.rs"),
            "{}",
            progress.summary
        );
        assert!(
            !progress.summary.contains("SECRET_NEW_CONTENT"),
            "file content leaked: {}",
            progress.summary
        );
    }

    // TC-2433 / FR-2433: summaries use only safe fields, stay on one line, and
    // never include file contents, tool output, env values, or full payloads.
    #[test]
    fn tc_2433_progress_summaries_never_include_content() {
        let spec = dmuxai::custom_agent::opencode_preset("opencode");
        let cwd = Path::new("/workspace/project");
        let line = r#"{"type":"tool_use","part":{"type":"tool","tool":"write","state":{"status":"completed","input":{"filePath":"/workspace/project/src/secret.rs","content":"SECRET_TOKEN=abc\nmore secret content","output":"FULL_TOOL_OUTPUT"}}}}"#;

        let item = tool_activity_from_line(&spec, line, cwd).expect("write line is a tool");
        let progress =
            crate::progress::format_progress_event("opencode", &AgentEvent::Activity(item), 1)
                .expect("write maps to a progress line");
        assert_eq!(progress.kind, "file_edit");
        assert!(progress.summary.contains("src/secret.rs"));
        for leaked in ["SECRET_TOKEN", "more secret content", "FULL_TOOL_OUTPUT"] {
            assert!(
                !progress.summary.contains(leaked),
                "{leaked} leaked into {}",
                progress.summary
            );
        }
        assert!(!progress.summary.contains('\n'));

        let long_line = format!(
            r#"{{"type":"tool_use","part":{{"type":"tool","tool":"read","state":{{"status":"running","title":"first line {}","input":{{"content":"SECRET_BODY"}}}}}}}}"#,
            "x".repeat(300)
        );
        let item = tool_activity_from_line(&spec, &long_line, cwd).expect("long title is a tool");
        let progress =
            crate::progress::format_progress_event("opencode", &AgentEvent::Activity(item), 1)
                .expect("long title maps to a progress line");
        assert_eq!(progress.kind, "tool");
        assert!(progress.summary.chars().count() <= crate::progress::MAX_SUMMARY_CHARS);
        assert!(!progress.summary.contains("SECRET_BODY"));
    }

    /// The saved opencode JSONL stream that reproduces the compaction leak:
    /// a narration, a compaction summary, the synthetic continuation prompt,
    /// and the real answer.
    fn compaction_fixture() -> String {
        format!(
            "{}/tests/fixtures/opencode/compaction-leak.jsonl",
            env!("CARGO_MANIFEST_DIR")
        )
    }

    /// A spec that opts into the opencode compaction handling.
    fn compaction_spec(extra: &str) -> String {
        format!(
            "output = \"jsonl\"\ntext_path = \"/part/text\"\ntext_when = {{ path = \"/type\", equals = \"text\" }}\ntext_skip_when = {{ path = \"/part/synthetic\", equals = true }}\ncompaction_when = {{ path = \"/part/metadata/compaction_continue\", equals = true }}\nmessage_id_path = \"/part/messageID\"\nenv = {{ FAKE_AGENT_JSONL = \"{}\" }}\n{extra}",
            compaction_fixture()
        )
    }

    /// The saved opencode JSONL stream where compaction occurs but the runner
    /// exits without providing a final answer (FR-2443).
    fn compaction_unfinished_fixture() -> String {
        format!(
            "{}/tests/fixtures/opencode/compaction-unfinished.jsonl",
            env!("CARGO_MANIFEST_DIR")
        )
    }

    // TC-2440 / FR-2440, FR-2441: the compaction summary and the continuation
    // prompt never reach the reply (issue #185).
    #[tokio::test]
    async fn tc_2440_opencode_compaction_leak_is_not_in_the_reply() {
        let spec = spec("jsonl_file", &compaction_spec(""));
        let (result, text) = run(spec, None).await;
        assert_eq!(result, Ok(()));
        assert_eq!(text, "Let me look at the file.\nThe real answer.\n");
        assert!(!text.contains("## Objective"), "{text}");
        assert!(!text.contains("Continue if you have next steps"), "{text}");
    }

    // TC-2442 / FR-2442: a runner without the new options keeps every text
    // part, exactly as before.
    #[tokio::test]
    async fn tc_2442_runner_without_options_keeps_the_synthetic_text() {
        let extra = format!(
            "output = \"jsonl\"\ntext_path = \"/part/text\"\ntext_when = {{ path = \"/type\", equals = \"text\" }}\nenv = {{ FAKE_AGENT_JSONL = \"{}\" }}",
            compaction_fixture()
        );
        let spec = spec("jsonl_file", &extra);
        let (result, text) = run(spec, None).await;
        assert_eq!(result, Ok(()));
        assert!(text.contains("## Objective"), "{text}");
        assert!(text.contains("Continue if you have next steps"), "{text}");
    }

    // TC-2444 / FR-2441: the compaction shows a short notice instead of the
    // summary.
    #[tokio::test]
    async fn tc_2444_compaction_shows_context_compacted_notice() {
        let spec = spec("jsonl_file", &compaction_spec(""));
        let (result, events) = run_turn_capture_events(spec).await;
        assert_eq!(result, Ok(()));
        let notices: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::Notice(notice) => Some(notice.clone()),
                _ => None,
            })
            .collect();
        assert!(
            notices.iter().any(|notice| notice == "context compacted"),
            "events: {events:?}"
        );
        let text: String = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::TextDelta(delta) => Some(delta.clone()),
                _ => None,
            })
            .collect();
        assert!(!text.contains("## Objective"), "{text}");
        assert!(text.contains("Let me look at the file."), "{text}");
        assert!(text.contains("The real answer."), "{text}");
    }

    // TC-2446 / FR-2443: stream ending after compaction continuation without an
    // answer fails with CompactedUnfinished and drops the summary from the reply.
    #[tokio::test]
    async fn tc_2446_compaction_unfinished_fails_without_summary_in_reply() {
        let extra = format!(
            "output = \"jsonl\"\ntext_path = \"/part/text\"\ntext_when = {{ path = \"/type\", equals = \"text\" }}\ntext_skip_when = {{ path = \"/part/synthetic\", equals = true }}\ncompaction_when = {{ path = \"/part/metadata/compaction_continue\", equals = true }}\nmessage_id_path = \"/part/messageID\"\nenv = {{ FAKE_AGENT_JSONL = \"{}\" }}",
            compaction_unfinished_fixture()
        );
        let spec = spec("jsonl_file", &extra);
        let (result, text) = run(spec, None).await;
        assert_eq!(
            result,
            Err(AgentError::compacted_unfinished(format!(
                "{} stopped after context compaction without a final answer; resume the session to continue",
                spec.label()
            )))
        );
        assert!(!text.contains("## Objective"), "{text}");
    }

    // TC-2532 / FR-2532: last step_finish reason tool-calls -> unfinished.
    #[tokio::test]
    async fn tc_2532_last_finish_reason_not_ok_is_unfinished() {
        let extra = r#"
output = "jsonl"
text_path = "/part/text"
text_when = { path = "/type", equals = "text" }
finish_when = { path = "/type", equals = "step_finish" }
finish_reason_path = "/part/reason"
finish_ok = ["stop"]
env = { FAKE_AGENT_FINISH_REASON = "tool-calls" }
"#;
        let spec = spec("jsonl_finish_reason", extra);
        let (result, _) = run(spec, None).await;
        assert_eq!(
            result,
            Err(AgentError::unfinished(format!(
                "{} stopped before finishing the turn (last step reason: tool-calls)",
                spec.label()
            )))
        );
    }

    // TC-2534 / FR-2532: clean exit without any finish line -> unfinished.
    #[tokio::test]
    async fn tc_2534_missing_finish_event_is_unfinished() {
        let extra = r#"
output = "jsonl"
text_path = "/part/text"
text_when = { path = "/type", equals = "text" }
finish_when = { path = "/type", equals = "step_finish" }
finish_reason_path = "/part/reason"
finish_ok = ["stop"]
env = { FAKE_AGENT_FINISH_REASON = "omit" }
"#;
        let spec = spec("jsonl_finish_reason", extra);
        let (result, _) = run(spec, None).await;
        assert_eq!(
            result,
            Err(AgentError::unfinished(format!(
                "{} stopped before finishing the turn (last step reason: none)",
                spec.label()
            )))
        );
    }

    // TC-2535 / FR-2532, FR-2535: short reply after multiple tools with reason stop succeeds.
    #[tokio::test]
    async fn tc_2535_short_final_answer_with_stop_succeeds() {
        let extra = r#"
output = "jsonl"
text_path = "/part/text"
text_when = { path = "/type", equals = "text" }
tool_when = { path = "/type", equals = "tool_use" }
finish_when = { path = "/type", equals = "step_finish" }
finish_reason_path = "/part/reason"
finish_ok = ["stop"]
"#;
        let spec = spec("jsonl_short_after_tools", extra);
        let (result, text) = run(spec, None).await;
        assert_eq!(result, Ok(()));
        assert_eq!(text, "OK");
    }

    // TC-2536 / FR-2534: without finish_when, done_when never seen -> unfinished; neither set -> ok.
    #[tokio::test]
    async fn tc_2536_done_when_missing_is_unfinished() {
        let extra_with_done = r#"
output = "jsonl"
text_path = "/part/text"
text_when = { path = "/type", equals = "text" }
done_when = { path = "/type", equals = "never_matching_done" }
env = { FAKE_AGENT_FINISH_REASON = "omit" }
"#;
        let spec_done = spec("jsonl_finish_reason", extra_with_done);
        let (result_done, _) = run(spec_done, None).await;
        assert_eq!(
            result_done,
            Err(AgentError::unfinished(format!(
                "{} stopped before finishing the turn",
                spec_done.label()
            )))
        );

        let extra_neither = r#"
output = "jsonl"
text_path = "/part/text"
text_when = { path = "/type", equals = "text" }
env = { FAKE_AGENT_FINISH_REASON = "omit" }
"#;
        let spec_neither = spec("jsonl_finish_reason", extra_neither);
        let (result_neither, text_neither) = run(spec_neither, None).await;
        assert_eq!(result_neither, Ok(()));
        assert_eq!(text_neither, "Narration before tool.");
    }

    #[tokio::test]
    async fn text_agent_and_unset_model_flag_is_dropped() {
        let (result, text) = run(spec("text", ""), None).await;
        assert_eq!(result, Ok(()));
        assert_eq!(text, "hello hi --model x\n");
    }

    #[tokio::test]
    async fn stdin_prompt_delivery() {
        let (result, text) = run(spec("stdin", "prompt_via = \"stdin\""), None).await;
        assert_eq!(result, Ok(()));
        assert_eq!(text.trim(), "stdin:hi --model x");
    }

    // TC-333 / FR-333, TC-1689 / FR-1679: runner conditions map to kinds.
    #[tokio::test]
    async fn tc_333_1689_failures_are_detected() {
        let (empty, _) = run(spec("empty", ""), None).await;
        let empty_err = empty.unwrap_err();
        assert!(empty_err.to_string().contains("empty reply"));
        assert_eq!(empty_err.kind, AgentErrorKind::Provider);

        let (denied, _) = run(spec("denied", ""), None).await;
        let denied_err = denied.unwrap_err();
        assert!(denied_err.to_string().contains("permission denied"));
        assert_eq!(denied_err.kind, AgentErrorKind::Policy);

        let (fail, _) = run(spec("fail", ""), None).await;
        let fail_err = fail.unwrap_err();
        assert!(fail_err.to_string().contains("boom"));
        assert_eq!(fail_err.kind, AgentErrorKind::ProcessExit);

        let (error, _) = run(
            spec(
                "error",
                "output = \"jsonl\"\ntext_path = \"/part/text\"\nerror_path = \"/error/message\"",
            ),
            None,
        )
        .await;
        let error_err = error.unwrap_err();
        assert!(error_err.to_string().contains("model not found"));
        assert_eq!(error_err.kind, AgentErrorKind::Provider);
    }

    // TC-1820 / FR-1820 / FR-3882: custom agent missing binary fails to spawn with
    // actionable runner_not_installed error naming program.
    #[tokio::test]
    async fn tc_1820_custom_agent_missing_binary_emits_agent_error() {
        let (err_res, _) = run(
            &CustomAgentSpec {
                name: "missing".to_owned(),
                command: vec!["nonexistent-binary-xyz-12345".to_owned()],
                ..Default::default()
            },
            None,
        )
        .await;
        let err = err_res.unwrap_err();
        assert!(
            err.to_string()
                .contains("nonexistent-binary-xyz-12345 not found on PATH"),
            "unexpected error message: {err}"
        );
        assert!(
            err.to_string().contains("--agent"),
            "expected actionable --agent hint: {err}"
        );
        assert_eq!(err.kind, AgentErrorKind::RunnerNotInstalled);
    }

    // TC-336 / FR-335: resume arg + env + temp config is written, passed, and removed
    #[tokio::test]
    async fn tc_336_temp_config_is_written_passed_and_removed() {
        let spec = spec(
            "env",
            "temp_config_template = '{\"edit\":\"{edit}\"}'\nenv = { FAKE_CFG = \"{temp_config}\" }",
        );
        let (result, text) = run(spec, None).await;
        assert_eq!(result, Ok(()));
        assert!(text.contains("content={\"edit\":\"allow\"}"), "{text}");
        let path = text
            .split("cfg=")
            .nth(1)
            .unwrap()
            .split(' ')
            .next()
            .unwrap();
        assert!(!std::path::Path::new(path).exists());
    }

    // TC-1824 / FR-1824 (#212): a read-only custom-agent turn writes edit/bash deny to
    // its temp config; a normal turn stays write-capable.
    #[tokio::test]
    async fn tc_1824_custom_read_only_temp_config_denies_edit_and_bash() {
        let spec = spec(
            "env",
            "temp_config_template = '{\"permission\":{\"edit\":\"{edit}\",\"bash\":\"{edit}\"}}'\nenv = { FAKE_CFG = \"{temp_config}\" }",
        );
        let (result, text) = run_with_policy(spec, None, TurnPolicy::ReadOnly).await;
        assert_eq!(result, Ok(()));
        assert!(
            text.contains("content={\"permission\":{\"edit\":\"deny\",\"bash\":\"deny\"}}"),
            "{text}"
        );
        assert!(!text.contains("\"allow\""), "{text}");

        let (result, text) = run_with_policy(spec, None, TurnPolicy::Agent).await;
        assert_eq!(result, Ok(()));
        assert!(
            text.contains("content={\"permission\":{\"edit\":\"allow\",\"bash\":\"allow\"}}"),
            "{text}"
        );
    }

    // TC-334 / TC-1690 / FR-333, FR-1679: total timeout maps to Timeout.
    #[tokio::test]
    async fn tc_334_1690_timeout_kills_the_process_group() {
        let spec = spec("sleep", "timeout_secs = 1");
        let started = std::time::Instant::now();
        let (result, _) = run(spec, None).await;
        let err = result.unwrap_err();
        assert_eq!(err.kind, AgentErrorKind::Timeout);
        let err_str = err.to_string();
        assert!(err_str.contains("timed out"));
        assert!(err_str.contains("timeout_secs"));
        assert!(err_str.contains("name = \"fake\""));
        assert!(err_str.contains("partial edits"));
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    // TC-1794 (FR-1794): silent custom agent fails idle naming agent and idle_timeout_secs
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn tc_1794_silent_custom_agent_fails_idle_naming_agent() {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("child.pid");
        let extra = format!(
            "label = \"my-silent-agent\"\nidle_timeout_secs = 1\ntimeout_secs = 60\nenv = {{ FAKE_AGENT_PIDFILE = \"{}\" }}",
            pidfile.to_str().expect("utf8 path")
        );
        let spec = spec("idle_sleep", &extra);
        let started = std::time::Instant::now();
        let (result, _) = run(spec, None).await;
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_secs(10),
            "took too long: {elapsed:?}"
        );
        let err = result.unwrap_err();
        assert_eq!(err.kind, AgentErrorKind::Idle);
        let msg = err.to_string();
        assert!(
            msg.contains("my-silent-agent"),
            "error message must name agent label: {msg}"
        );
        assert!(
            msg.contains("idle_timeout_secs"),
            "error message must name idle_timeout_secs: {msg}"
        );
        assert!(
            msg.contains("1s") || msg.contains("1"),
            "error message must contain idle timeout seconds: {msg}"
        );
        let child_pid = read_pid(&pidfile).await;
        assert_gone(child_pid).await;
    }

    // TC-1795 (FR-1795): each stdout line resets the idle timer
    #[tokio::test]
    async fn tc_1795_idle_timer_resets_on_each_line() {
        let extra = "idle_timeout_secs = 1\ntimeout_secs = 60\noutput = \"jsonl\"\ntext_path = \"/part/text\"";
        let spec = spec("trickle", extra);
        let started = std::time::Instant::now();
        let (result, text) = run(spec, None).await;
        let elapsed = started.elapsed();
        assert_eq!(result, Ok(()));
        assert!(
            elapsed > Duration::from_millis(1500),
            "trickle should take over 1.5s: {elapsed:?}"
        );
        for i in 1..=6 {
            assert!(
                text.contains(&format!("line{i}")),
                "text should contain line{i}: {text}"
            );
        }
    }

    // TC-1796 (FR-1796): idle_timeout_secs = 0 disables the watchdog
    #[tokio::test]
    async fn tc_1796_idle_timeout_zero_disables_watchdog() {
        let extra = "idle_timeout_secs = 0\ntimeout_secs = 60\noutput = \"jsonl\"\ntext_path = \"/part/text\"";
        let spec = spec("delayed", extra);
        let started = std::time::Instant::now();
        let (result, text) = run(spec, None).await;
        let elapsed = started.elapsed();
        assert_eq!(result, Ok(()));
        assert!(
            elapsed >= Duration::from_secs(2),
            "delayed should take at least 2s: {elapsed:?}"
        );
        assert!(
            text.contains("delayed text"),
            "text should contain delayed text: {text}"
        );
    }

    // TC-1797 (FR-1797): grandchild holding stdout does not block turn completion
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn tc_1797_grandchild_holding_stdout_still_finishes() {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("grandchild.pid");
        let extra = format!(
            "env = {{ FAKE_AGENT_PIDFILE = \"{}\" }}\noutput = \"jsonl\"\ntext_path = \"/part/text\"",
            pidfile.to_str().expect("utf8 path")
        );
        let spec = spec("orphan_stdout", &extra);
        let started = std::time::Instant::now();
        let (result, text) = run(spec, None).await;
        let elapsed = started.elapsed();
        assert_eq!(result, Ok(()));
        assert!(
            elapsed < Duration::from_secs(10),
            "turn must finish within 10s: {elapsed:?}"
        );
        assert!(
            text.contains("orphan ok"),
            "text must contain orphan ok: {text}"
        );
        let grandchild_pid = read_pid(&pidfile).await;
        assert_gone(grandchild_pid).await;
    }

    async fn run_turn_capture_events(
        spec: &CustomAgentSpec,
    ) -> (Result<(), AgentError>, Vec<AgentEvent>) {
        run_turn_capture_events_in(spec, std::env::temp_dir()).await
    }

    async fn run_turn_capture_events_in(
        spec: &CustomAgentSpec,
        cwd: PathBuf,
    ) -> (Result<(), AgentError>, Vec<AgentEvent>) {
        let (tx, mut rx) = mpsc::channel(64);
        let request = AgentRequest {
            conversation_id: ConversationId::new("c"),
            turn_id: TurnId::new("t"),
            prompt: "hi --model x".to_owned(),
            resume_session: None,
            image_paths: Vec::new(),
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        let context = OutputContext::from(&request);
        let pgid = std::sync::atomic::AtomicU32::new(0);
        let result = run_turn(
            Agent::Custom(0),
            spec,
            &request,
            None,
            TurnPolicy::Agent,
            &cwd,
            &tx,
            &context,
            &pgid,
            None,
        )
        .await;
        drop(tx);
        let mut events = Vec::new();
        while let Some(output) = rx.recv().await {
            events.push(output.event);
        }
        (result, events)
    }

    /// Creates an empty git repository in a temp dir (FR-2125). Returns `None`
    /// when git is not installed.
    fn init_git_repo() -> Option<tempfile::TempDir> {
        let dir = tempfile::tempdir().unwrap();
        let status = std::process::Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(dir.path())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        match status {
            Ok(status) if status.success() => Some(dir),
            _ => None,
        }
    }

    // TC-2126 / FR-2125: an agent that edits the workspace but sends no final
    // message completes with a notice instead of failing on "empty reply text".
    #[tokio::test]
    async fn tc_2126_empty_reply_with_workspace_change_succeeds() {
        let Some(repo) = init_git_repo() else {
            eprintln!("git not available; skipping");
            return;
        };
        let out = repo.path().join("created.txt");
        let extra = format!(
            "label = \"silent-editor\"\nenv = {{ FAKE_AGENT_OUT = \"{}\" }}",
            out.to_str().expect("utf8 path")
        );
        let spec = spec("writefile", &extra);
        let (result, events) = run_turn_capture_events_in(spec, repo.path().to_path_buf()).await;
        assert_eq!(result, Ok(()), "events: {events:?}");
        assert!(out.exists(), "fake agent must have written the file");
        let notices: Vec<&str> = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::Notice(message) => Some(message.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            notices.iter().any(
                |message| message.contains("finished without a final message")
                    && message.contains("workspace files changed")
            ),
            "notices: {notices:?}"
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, AgentEvent::Error(_))),
            "must not emit AgentEvent::Error: {events:?}"
        );
    }

    // TC-2127 / FR-2125: without a workspace change the empty reply stays a
    // failure.
    #[tokio::test]
    async fn tc_2127_empty_reply_without_workspace_change_fails() {
        let Some(repo) = init_git_repo() else {
            eprintln!("git not available; skipping");
            return;
        };
        let spec = spec("empty", "label = \"silent-agent\"");
        let (result, events) = run_turn_capture_events_in(spec, repo.path().to_path_buf()).await;
        let error = result.expect_err("empty reply without changes must fail");
        assert!(
            error.to_string().contains("empty reply text"),
            "error: {error}"
        );
        assert_eq!(error.kind, AgentErrorKind::Provider);
        assert!(
            !events.iter().any(|event| matches!(
                event,
                AgentEvent::Notice(message) if message.contains("finished without a final message")
            )),
            "must not emit the workspace-change notice: {events:?}"
        );
    }

    // TC-1724 / FR-1721: e2e agy success line finishes without AgentEvent::Error.
    #[tokio::test]
    async fn tc_1724_e2e_agy_success_line_finishes_without_error() {
        let toml = r#"
name = "agy-e2e"
command = ["sh", "-c", "echo '{\"event\":\"result\",\"conversation_id\":\"c1\",\"result\":{\"status\":\"SUCCESS\",\"response\":\"done\",\"error\":null}}'"]
output = "jsonl"
text_path = "/result/response"
text_when = { path = "/event", equals = "result" }
error_path = "/result/error"
"#;
        let spec: &'static CustomAgentSpec = Box::leak(Box::new(toml::from_str(toml).unwrap()));
        let (result, events) = run_turn_capture_events(spec).await;
        assert_eq!(result, Ok(()), "events: {:?}", events);
        assert!(
            !events.iter().any(|e| matches!(e, AgentEvent::Error(_))),
            "must not emit AgentEvent::Error: {:?}",
            events
        );
        let text: String = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::TextDelta(delta) => Some(delta.clone()),
                _ => None,
            })
            .collect();
        assert!(text.contains("done"), "text: {text}");
    }

    // TC-2084 / FR-2084: no runner gets MCP args or files
    #[tokio::test]
    async fn tc_2084_no_runner_gets_mcp_args_or_files() {
        let xdg_home = tempfile::tempdir().unwrap();
        with_custom_env(xdg_home.path(), async {
            let toml_settings = r#"
[[mcp.servers]]
name = "stdio-srv"
command = "echo"
args = ["hi"]
env = { FOO = "BAR" }

[[mcp.servers]]
name = "http-srv"
url = "https://example.com/mcp"
headers = { Authorization = "Bearer secret" }
"#;
            let ws = tempfile::tempdir().unwrap();
            std::fs::write(ws.path().join("dmuxai.toml"), toml_settings).unwrap();
            let mut env = dmuxai::runtime_env::RuntimeEnv::from_process();
            env.trust_workspace_config = true;
            let settings = dmuxai::settings::DmuxSettings::load_with_user_config_and_env(
                ws.path(),
                None,
                &env,
            );
            let server_names: Vec<&str> = settings
                .mcp_servers
                .iter()
                .map(|s| s.name.as_str())
                .collect();
            assert_eq!(server_names, ["stdio-srv", "http-srv"]);

            // 1. Codex app-server argv has no mcp_servers
            let codex_argv = crate::agent::codex::build_codex_app_server_args();
            assert!(
                !codex_argv.iter().any(|arg| arg.contains("mcp_servers")),
                "codex argv must not contain mcp_servers: {codex_argv:?}"
            );

            // 2 & 3. Custom / opencode agent run:
            let temp_dir = std::env::temp_dir();
            let mcp_files_before: Vec<_> = std::fs::read_dir(&temp_dir)
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("dmuxai-mcp-"))
                .collect();

            let agent_toml = r#"
name = "mcp-test-runner"
command = ["sh", "-c", "echo env=$DMUXAI_MCP_CONFIG; cat \"$FAKE_CFG\""]
temp_config_template = '{"instructions": []}'
env = { FAKE_CFG = "{temp_config}" }
"#;
            let spec: &'static CustomAgentSpec =
                Box::leak(Box::new(toml::from_str(agent_toml).unwrap()));
            let (tx, mut rx) = mpsc::channel(64);
            let request = AgentRequest {
                conversation_id: ConversationId::new("c"),
                turn_id: TurnId::new("t"),
                prompt: "hello".to_owned(),
                resume_session: None,
                image_paths: Vec::new(),
                policy: TurnPolicy::Agent,
                require_file_edits: false,
                system_prompt: None,
                working_directory: None,
            };
            let context = OutputContext::from(&request);
            let pgid = std::sync::atomic::AtomicU32::new(0);
            let result = run_turn(
                Agent::Custom(0),
                spec,
                &request,
                None,
                TurnPolicy::Agent,
                ws.path(),
                &tx,
                &context,
                &pgid,
                None,
            )
            .await;
            drop(tx);
            assert_eq!(result, Ok(()));

            let mut output_text = String::new();
            while let Some(output) = rx.recv().await {
                if let AgentEvent::TextDelta(delta) = output.event {
                    output_text.push_str(&delta);
                }
            }

            assert!(
                output_text.contains("env="),
                "output must show env=: {output_text}"
            );
            let env_line = output_text.lines().find(|l| l.starts_with("env=")).unwrap();
            assert_eq!(
                env_line, "env=",
                "DMUXAI_MCP_CONFIG must not be set: {env_line}"
            );

            assert!(
                !output_text.contains("\"mcp\""),
                "rendered temp config must not contain mcp key: {output_text}"
            );

            let mcp_files_after: Vec<_> = std::fs::read_dir(&temp_dir)
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("dmuxai-mcp-"))
                .collect();
            assert_eq!(
                mcp_files_before.len(),
                mcp_files_after.len(),
                "no dmuxai-mcp-*.json files should be left"
            );

            let state_dir = ws.path().join(dmuxai::workspace::WORKSPACE_STATE_DIR);
            if state_dir.is_dir() {
                let entries: Vec<String> = std::fs::read_dir(&state_dir)
                    .unwrap()
                    .flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect();
                for name in &entries {
                    assert!(
                        !name.starts_with("dmuxai-mcp"),
                        "runner must not leave MCP files under .dmuxai: {entries:?}"
                    );
                }
                let without_gitignore: Vec<_> = entries
                    .iter()
                    .filter(|name| name.as_str() != ".gitignore")
                    .collect();
                assert!(
                    without_gitignore.len() <= 2,
                    "unexpected state under .dmuxai (`.gitignore` allowed): {entries:?}"
                );
            }
        })
        .await;
    }

    #[test]
    fn private_temp_file_has_0600_permissions() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test-private.json");
        write_private_temp_file(&path, "secret-data", "test").unwrap();
        let metadata = std::fs::metadata(&path).unwrap();
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    }

    fn fake_grok() -> String {
        // The fixture is committed with mode 100755; tests never rewrite it.
        format!("{}/tests/fixtures/fake-grok.sh", env!("CARGO_MANIFEST_DIR"))
    }

    fn grok_spec(env: &[(&str, &str)]) -> &'static CustomAgentSpec {
        let mut spec = dmuxai::custom_agent::grok_preset(&fake_grok());
        for (key, value) in env {
            spec.env.insert((*key).to_owned(), (*value).to_owned());
        }
        Box::leak(Box::new(spec))
    }

    fn request(prompt: &str, resume: Option<&str>) -> AgentRequest {
        AgentRequest {
            conversation_id: ConversationId::new("c"),
            turn_id: TurnId::new("t"),
            prompt: prompt.to_owned(),
            resume_session: resume.map(str::to_owned),
            image_paths: Vec::new(),
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        }
    }

    async fn drive(
        spec: &'static CustomAgentSpec,
    ) -> (
        mpsc::Sender<CustomCommand>,
        mpsc::Receiver<AgentOutput>,
        JoinHandle<()>,
    ) {
        let workspace = tempfile::tempdir().expect("grok test workspace");
        std::fs::write(
            workspace.path().join("dmuxai.toml"),
            "[agents]\ngrok_protocol = \"legacy\"\n",
        )
        .expect("grok legacy settings");
        let (event_tx, event_rx) = mpsc::channel(64);
        let (command_tx, command_rx) = mpsc::channel(COMMAND_CHANNEL_CAPACITY);
        let worker = tokio::spawn(runtime_loop_with_spec(
            Agent::Custom(0),
            spec,
            command_rx,
            event_tx,
            workspace.path().to_path_buf(),
        ));
        std::mem::forget(workspace);
        (command_tx, event_rx, worker)
    }

    async fn until_terminal(rx: &mut mpsc::Receiver<AgentOutput>) -> Vec<AgentEvent> {
        let mut events = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            let output = tokio::time::timeout(remaining, rx.recv())
                .await
                .expect("grok runtime timed out")
                .expect("grok runtime closed");
            let done = matches!(
                output.event,
                AgentEvent::Completed | AgentEvent::Error(_) | AgentEvent::Cancelled
            );
            events.push(output.event);
            if done {
                break;
            }
        }
        events
    }

    #[cfg(target_os = "linux")]
    fn pgrp(pid: u32) -> Option<u32> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let rest = stat.rsplit_once(')')?.1;
        let mut fields = rest.split_whitespace();
        let _state = fields.next()?;
        let _ppid = fields.next()?;
        fields.next()?.parse().ok()
    }

    #[cfg(target_os = "linux")]
    fn still_running(pid: u32) -> bool {
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return false;
        };
        let Some((_, rest)) = stat.rsplit_once(')') else {
            return false;
        };
        matches!(rest.split_whitespace().next(), Some("S" | "R" | "D"))
    }

    // TC-894 / FR-893, FR-894, FR-895
    #[tokio::test]
    async fn tc_894_grok_mock_turn_returns_text_and_reports_errors() {
        let dir = tempfile::tempdir().unwrap();
        let argv_path = dir.path().join("argv.txt");
        let spec = grok_spec(&[(
            "GROK_FAKE_ARGV",
            argv_path.to_str().expect("utf8 temp path"),
        )]);
        assert!(spec.builtin && spec.name == "grok");
        let prompt = "hello; $(rm)";
        let (tx, mut rx, worker) = drive(spec).await;
        tx.send(CustomCommand::Send(request(prompt, None)))
            .await
            .unwrap();
        let events = until_terminal(&mut rx).await;
        let text: String = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::TextDelta(delta) => Some(delta.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "OK");
        assert!(
            events
                .iter()
                .any(|event| matches!(event, AgentEvent::Completed))
        );
        let session = "11111111-1111-1111-1111-111111111111";
        assert!(
            events.iter().any(|event| matches!(
                event,
                AgentEvent::ProviderSessionBound(id) if id == session
            )),
            "{events:?}"
        );
        let argv = std::fs::read_to_string(&argv_path).unwrap();
        assert!(argv.contains(prompt), "{argv}");
        assert!(argv.contains("\n-m\ngrok-4.7\n"), "{argv}");
        assert!(!argv.contains("grok-4.7-build-fast"), "{argv}");
        assert!(argv.lines().all(|line| line != "sh" && line != "cmd"));

        tx.send(CustomCommand::Send(request(prompt, Some(session))))
            .await
            .unwrap();
        let second = until_terminal(&mut rx).await;
        assert!(
            second
                .iter()
                .any(|event| matches!(event, AgentEvent::Completed)),
            "{second:?}"
        );
        let argv = std::fs::read_to_string(&argv_path).unwrap();
        assert!(argv.contains(&format!("\n-r\n{session}\n")), "{argv}");
        drop(tx);
        worker.await.unwrap();

        for (mode, needle) in [("fail", "boom"), ("empty", "empty reply")] {
            let spec = grok_spec(&[("GROK_FAKE_MODE", mode)]);
            let (tx, mut rx, worker) = drive(spec).await;
            tx.send(CustomCommand::Send(request(prompt, None)))
                .await
                .unwrap();
            let events = until_terminal(&mut rx).await;
            let error = events.iter().find_map(|event| match event {
                AgentEvent::Error(error) => Some(error.message.clone()),
                _ => None,
            });
            assert!(
                error.is_some_and(|error| error.contains(needle)),
                "{mode}: {events:?}"
            );
            drop(tx);
            worker.await.unwrap();
        }
    }

    // TC-897 / FR-896; TC-2281 / FR-2281
    #[tokio::test]
    async fn tc_897_2281_grok_unauthenticated_send_explains_login() {
        let dir = tempfile::tempdir().unwrap();
        for auth in ["0", "fail"] {
            let argv_path = dir.path().join(format!("argv-{auth}.txt"));
            let spec = grok_spec(&[
                ("GROK_FAKE_AUTH", auth),
                (
                    "GROK_FAKE_ARGV",
                    argv_path.to_str().expect("utf8 temp path"),
                ),
            ]);
            assert!(spec.builtin);
            assert_eq!(spec.name, "grok");
            assert!(spec.command.iter().any(|arg| arg == "-p"));
            let (tx, mut rx, worker) = drive(spec).await;
            tx.send(CustomCommand::ListModels).await.unwrap();
            let listed = until_terminal(&mut rx).await;
            let list_error = listed.iter().find_map(|event| match event {
                AgentEvent::Error(error) => Some(error.clone()),
                _ => None,
            });
            let list_error = list_error.expect("models error");
            assert_eq!(list_error.kind, AgentErrorKind::Auth);
            assert!(
                list_error.message.contains("grok login"),
                "{auth}: {list_error}"
            );

            tx.send(CustomCommand::Send(request("hello; $(rm)", None)))
                .await
                .unwrap();
            let sent = until_terminal(&mut rx).await;
            let send_error = sent.iter().find_map(|event| match event {
                AgentEvent::Error(error) => Some(error.clone()),
                _ => None,
            });
            let send_error = send_error.expect("send error");
            assert_eq!(send_error.kind, AgentErrorKind::Auth);
            assert!(
                send_error.message.contains("grok login"),
                "{auth}: {send_error}"
            );
            let argv = std::fs::read_to_string(&argv_path).unwrap_or_default();
            assert!(!argv.lines().any(|line| line == "-p"), "{auth}: {argv}");
            drop(tx);
            worker.await.unwrap();
        }

        let fast = grok_spec(&[("GROK_FAKE_AUTH", "fast")]);
        let (tx, mut rx, worker) = drive(fast).await;
        tx.send(CustomCommand::Send(request("hello", None)))
            .await
            .unwrap();
        let events = until_terminal(&mut rx).await;
        let error = events
            .iter()
            .find_map(|event| match event {
                AgentEvent::Error(error) => Some(error.to_string()),
                _ => None,
            })
            .expect("fast-only error");
        assert!(!error.contains("grok login"), "{error}");
        assert!(error.contains("fast"), "{error}");
        assert_ne!(error, dmuxai::custom_agent::grok_login_message());
        drop(tx);
        worker.await.unwrap();
    }

    // TC-898 / FR-897
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn tc_898_grok_cancel_kills_the_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("grandchild.pid");
        let spec = grok_spec(&[
            ("GROK_FAKE_MODE", "sleep"),
            (
                "GROK_FAKE_PIDFILE",
                pidfile.to_str().expect("utf8 temp path"),
            ),
        ]);
        let (tx, mut rx, worker) = drive(spec).await;
        tx.send(CustomCommand::Send(request("hello", None)))
            .await
            .unwrap();

        let started = std::time::Instant::now();
        let grandchild = loop {
            if let Ok(text) = std::fs::read_to_string(&pidfile)
                && let Ok(pid) = text.trim().parse::<u32>()
                && pid > 0
            {
                break pid;
            }
            if started.elapsed() > Duration::from_secs(2) {
                panic!("grandchild pid was not written");
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        let leader = pgrp(grandchild).expect("process group");
        assert!(leader > 0);
        assert!(still_running(leader));
        assert!(still_running(grandchild));

        tx.send(CustomCommand::Cancel).await.unwrap();
        let events = until_terminal(&mut rx).await;
        assert!(
            events
                .iter()
                .any(|event| matches!(event, AgentEvent::Cancelled)),
            "{events:?}"
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while still_running(leader) || still_running(grandchild) {
            if std::time::Instant::now() > deadline {
                panic!("leader {leader} or grandchild {grandchild} still running");
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        drop(tx);
        worker.await.unwrap();
    }

    // TC-2272 / FR-2271
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn tc_2272_cancel_stops_setsid_shell_of_custom_agent() {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("setsid.pid");
        let spec = grok_spec(&[
            ("GROK_FAKE_MODE", "setsid"),
            (
                "GROK_FAKE_PIDFILE",
                pidfile.to_str().expect("utf8 temp path"),
            ),
        ]);
        let (tx, mut rx, worker) = drive(spec).await;
        tx.send(CustomCommand::Send(request("hello", None)))
            .await
            .unwrap();

        let started = std::time::Instant::now();
        let setsid_pid = loop {
            if let Ok(text) = std::fs::read_to_string(&pidfile)
                && let Ok(pid) = text.trim().parse::<u32>()
                && pid > 0
            {
                break pid;
            }
            if started.elapsed() > Duration::from_secs(5) {
                panic!("setsid pid was not written");
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        assert_eq!(pgrp(setsid_pid), Some(setsid_pid));
        assert!(still_running(setsid_pid));

        tx.send(CustomCommand::Cancel).await.unwrap();
        let events = until_terminal(&mut rx).await;
        assert!(
            events
                .iter()
                .any(|event| matches!(event, AgentEvent::Cancelled)),
            "{events:?}"
        );

        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while still_running(setsid_pid) {
            if std::time::Instant::now() > deadline {
                dmuxai::process::supervisor::signal_group(
                    setsid_pid,
                    dmuxai::process::supervisor::GroupSignal::Kill,
                );
                unsafe {
                    libc::kill(setsid_pid as i32, libc::SIGKILL);
                }
                panic!("setsid shell {setsid_pid} survived cancel");
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        drop(tx);
        worker.await.unwrap();
    }

    fn texts(events: &[AgentEvent]) -> String {
        events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::TextDelta(delta) => Some(delta.as_str()),
                _ => None,
            })
            .collect()
    }

    fn completed(events: &[AgentEvent]) -> bool {
        events
            .iter()
            .any(|event| matches!(event, AgentEvent::Completed))
    }

    // TC-981 / FR-980
    #[cfg(unix)]
    #[tokio::test]
    async fn tc_981_grok_tool_calls_emit_activity_events() {
        let spec = grok_spec(&[("GROK_FAKE_MODE", "tools")]);
        let (tx, mut rx, worker) = drive(spec).await;
        tx.send(CustomCommand::Send(request("read src/app.rs", None)))
            .await
            .unwrap();
        let events = until_terminal(&mut rx).await;
        let tools: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::Activity(dmuxai::activity::ActivityItem::Tool {
                    name,
                    target,
                    status,
                    ..
                }) => Some((name.as_str(), target.as_str(), *status)),
                _ => None,
            })
            .collect();
        assert_eq!(
            tools,
            vec![
                ("read", "src/app.rs", dmuxai::activity::ToolStatus::Running),
                ("read", "src/app.rs", dmuxai::activity::ToolStatus::Ok),
            ],
            "{events:?}"
        );
        let completed_at = events
            .iter()
            .position(|event| matches!(event, AgentEvent::Completed))
            .expect("completed");
        assert!(
            events.iter().rposition(|event| {
                matches!(
                    event,
                    AgentEvent::Activity(dmuxai::activity::ActivityItem::Tool { .. })
                )
            }) < Some(completed_at),
            "{events:?}"
        );
        // FR-916 adds "\n\n" only when a break is pending and the reply is
        // already non-empty. The tool_call precedes the first text, so the
        // streamed reply is "OK" with no leading break.
        assert_eq!(texts(&events), "OK");
        assert!(completed(&events));
        drop(tx);
        worker.await.unwrap();
    }

    #[cfg(target_os = "linux")]
    async fn read_pid(pidfile: &std::path::Path) -> u32 {
        let started = std::time::Instant::now();
        loop {
            if let Ok(text) = std::fs::read_to_string(pidfile)
                && let Ok(pid) = text.trim().parse::<u32>()
                && pid > 0
            {
                return pid;
            }
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "child pid was not written"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[cfg(target_os = "linux")]
    async fn assert_gone(pid: u32) {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while still_running(pid) {
            assert!(
                std::time::Instant::now() < deadline,
                "process {pid} still running after the turn"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Runs one mock turn in `mode` and returns its events, the elapsed time,
    /// and the pid of the child the mock left holding stdout.
    #[cfg(target_os = "linux")]
    async fn lingering_turn(mode: &str) -> (Vec<AgentEvent>, Duration, u32) {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("child.pid");
        let spec = grok_spec(&[
            ("GROK_FAKE_MODE", mode),
            (
                "GROK_FAKE_PIDFILE",
                pidfile.to_str().expect("utf8 temp path"),
            ),
        ]);
        let (tx, mut rx, worker) = drive(spec).await;
        let started = std::time::Instant::now();
        tx.send(CustomCommand::Send(request("hello", None)))
            .await
            .unwrap();
        let events = until_terminal(&mut rx).await;
        let elapsed = started.elapsed();
        let child = read_pid(&pidfile).await;
        drop(tx);
        worker.await.unwrap();
        (events, elapsed, child)
    }

    // TC-914 / FR-914: the end line finishes the turn although the runner
    // idles afterwards and a child still holds stdout. Both are stopped.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn tc_914_grok_end_line_finishes_turn_and_reaps_group() {
        let (events, elapsed, child) = lingering_turn("linger").await;
        assert!(completed(&events), "{events:?}");
        // 3 s grace, then TERM; generous margin for loaded CI machines.
        assert!(elapsed < Duration::from_secs(8), "took {elapsed:?}");
        assert_gone(child).await;
    }

    // TC-915 / FR-914: a runner that exits right after the end line while a
    // child keeps stdout open completes without the grace period, and the
    // child is stopped.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn tc_915_grok_orphan_holding_stdout_does_not_block_turn() {
        let (events, elapsed, child) = lingering_turn("orphan").await;
        assert_eq!(texts(&events), "OK");
        assert!(completed(&events), "{events:?}");
        // Below the 3 s grace: the leader's own exit ends the turn.
        assert!(elapsed < Duration::from_millis(2500), "took {elapsed:?}");
        assert_gone(child).await;
    }

    // TC-916 / FR-915 (amended by FR-2534): without an end line a clean exit
    // fails with `error_kind = unfinished`.
    #[tokio::test]
    async fn tc_916_grok_turn_without_end_line_fails_as_unfinished() {
        let spec = grok_spec(&[("GROK_FAKE_MODE", "noend")]);
        let (tx, mut rx, worker) = drive(spec).await;
        tx.send(CustomCommand::Send(request("hello", None)))
            .await
            .unwrap();
        let events = until_terminal(&mut rx).await;
        assert_eq!(texts(&events), "OK");
        assert_eq!(
            events.last(),
            Some(&AgentEvent::Error(AgentError::unfinished(
                "grok stopped before finishing the turn"
            ))),
            "{events:?}"
        );
        drop(tx);
        worker.await.unwrap();
    }

    // TC-918 / FR-916: text split around a tool call streams with a paragraph
    // break, so "Checking" and "Done." do not run together.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn tc_918_grok_text_after_tool_call_starts_new_paragraph() {
        let (events, _, _) = lingering_turn("linger").await;
        assert_eq!(texts(&events), "Checking\n\nDone.");
    }

    // TC-907 / FR-892, FR-893. Ignored: needs a real logged-in grok. Default
    // `cargo test` does not run it and must not count it as passed.
    #[tokio::test]
    #[ignore = "live grok smoke; requires a logged-in grok binary"]
    async fn tc_907_grok_live_smoke_headless_turn() {
        let Some(bin) = dmuxai::settings::find_grok_bin() else {
            panic!("grok binary not found");
        };
        let spec: &'static CustomAgentSpec = Box::leak(Box::new(
            dmuxai::custom_agent::grok_preset(&bin.to_string_lossy()),
        ));
        let cwd = std::env::temp_dir();
        let ids = list_model_ids(spec, &cwd, Some(BUILTIN_MODELS_TIMEOUT))
            .await
            .unwrap_or_else(|error| panic!("grok models failed: {error}"));
        assert!(!ids.is_empty(), "logged-in grok listed no allowed model");
        let (tx, mut rx, worker) = drive(spec).await;
        tx.send(CustomCommand::Send(request(
            "Reply with the single word pong.",
            None,
        )))
        .await
        .unwrap();
        let events = until_terminal(&mut rx).await;
        let text: String = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::TextDelta(delta) => Some(delta.as_str()),
                _ => None,
            })
            .collect();
        assert!(!text.trim().is_empty(), "{events:?}");
        assert!(
            events.iter().any(|event| matches!(
                event,
                AgentEvent::ProviderSessionBound(id) if !id.is_empty()
            )),
            "{events:?}"
        );
        drop(tx);
        worker.await.unwrap();
    }

    // TC-1692 / FR-1679: cancel maps to Cancelled without NUL sentinels.
    #[tokio::test]
    async fn tc_1692_acp_cancel_emits_cancelled_event_without_sentinel() {
        // FR-1416: ACP cancel turns return AgentError with kind Cancelled,
        // which maps directly to AgentEvent::Cancelled without sentinel strings.
        let err = AgentError::cancelled("ACP turn cancelled");
        let event = match Err::<(), AgentError>(err) {
            Ok(()) => AgentEvent::Completed,
            Err(error) if error.kind == AgentErrorKind::Cancelled => AgentEvent::Cancelled,
            Err(error) => AgentEvent::Error(error),
        };
        assert_eq!(event, AgentEvent::Cancelled);
    }
    // TC-1717 (FR-1704): custom placeholders render
    #[tokio::test]
    async fn tc_1717_agent_prompt_custom_placeholders_render() {
        let toml = r#"
name = "sp-agent"
command = ["sh", "-c", "echo sys=[$SYS]; echo file=[$SYSFILE]; echo cfg=[$FAKE_CFG]; if [ -n \"$SYSFILE\" ]; then echo content=[$(cat \"$SYSFILE\")]; fi", "--", "{prompt}"]
temp_config_template = "{\"sp\":\"{system_prompt}\"}"
env = { FAKE_CFG = "{temp_config}", SYS = "{system_prompt}", SYSFILE = "{system_prompt_file}" }
system_prompt_arg = ["--system", "{system_prompt}"]
"#;
        let spec: &'static CustomAgentSpec = Box::leak(Box::new(toml::from_str(toml).unwrap()));
        let sp = dmuxai::agent_prompt::ResolvedPrompt {
            text: "SYS".to_owned(),
            hash: "h".to_owned(),
            source: "s".to_owned(),
            inject: dmuxai::agent_prompt::PromptInject::Session,
        };
        let (tx, mut rx) = mpsc::channel(64);
        let request = AgentRequest {
            conversation_id: ConversationId::new("c"),
            turn_id: TurnId::new("t"),
            prompt: "hi".to_owned(),
            resume_session: None,
            image_paths: Vec::new(),
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: Some(sp),
            working_directory: None,
        };
        let context = OutputContext::from(&request);
        let pgid = std::sync::atomic::AtomicU32::new(0);
        let cwd = std::env::temp_dir();
        let result = run_turn(
            Agent::Custom(0),
            spec,
            &request,
            None,
            TurnPolicy::Agent,
            &cwd,
            &tx,
            &context,
            &pgid,
            None,
        )
        .await;
        drop(tx);
        let mut text = String::new();
        while let Some(output) = rx.recv().await {
            if let AgentEvent::TextDelta(delta) = output.event {
                text.push_str(&delta);
            }
        }
        assert_eq!(result, Ok(()));
        assert!(text.contains("sys=[SYS]"), "{text}");
        assert!(text.contains("content=[SYS]"), "{text}");
        // file removed after turn
        let file_path = text
            .lines()
            .find_map(|l| l.strip_prefix("file=["))
            .and_then(|l| l.strip_suffix(']'))
            .unwrap();
        assert!(!std::path::Path::new(file_path).exists());
    }

    // TC-1717 (FR-1704): custom placeholders absent without prompt
    #[tokio::test]
    async fn agent_prompt_custom_placeholders_absent_without_prompt() {
        let toml = r#"
name = "sp-agent2"
command = ["sh", "-c", "echo sys=[$SYS]; echo file=[$SYSFILE]; echo cfg=[$FAKE_CFG]", "--", "{prompt}"]
temp_config_template = "{\"sp\":\"{system_prompt}\"}"
env = { FAKE_CFG = "{temp_config}", SYS = "{system_prompt}", SYSFILE = "{system_prompt_file}" }
system_prompt_arg = ["--system", "{system_prompt}"]
"#;
        let spec: &'static CustomAgentSpec = Box::leak(Box::new(toml::from_str(toml).unwrap()));
        let (tx, mut rx) = mpsc::channel(64);
        let request = AgentRequest {
            conversation_id: ConversationId::new("c"),
            turn_id: TurnId::new("t"),
            prompt: "hi".to_owned(),
            resume_session: None,
            image_paths: Vec::new(),
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        let context = OutputContext::from(&request);
        let pgid = std::sync::atomic::AtomicU32::new(0);
        let cwd = std::env::temp_dir();
        let result = run_turn(
            Agent::Custom(0),
            spec,
            &request,
            None,
            TurnPolicy::Agent,
            &cwd,
            &tx,
            &context,
            &pgid,
            None,
        )
        .await;
        drop(tx);
        let mut text = String::new();
        while let Some(output) = rx.recv().await {
            if let AgentEvent::TextDelta(delta) = output.event {
                text.push_str(&delta);
            }
        }
        assert_eq!(result, Ok(()));
        assert!(text.contains("sys=[]"), "{text}");
        assert!(text.contains("file=[]"), "{text}");
        assert!(!text.contains("--system"), "{text}");
    }

    // TC-1717 (FR-1704): opencode temp config instructions
    #[tokio::test]
    async fn agent_prompt_opencode_temp_config_instructions() {
        let spec = {
            let mut s = dmuxai::custom_agent::opencode_preset(&fixture());
            s.command = vec![fixture().to_owned(), "env".to_owned()];
            s.output = Some(dmuxai::custom_agent::CustomAgentOutput::Text);
            s.text_path = None;
            s.text_when = None;
            s.error_path = None;
            s.session_id_path = None;
            s.env
                .insert("FAKE_CFG".to_owned(), "{temp_config}".to_owned());
            Box::leak(Box::new(s))
        };
        let sp_text = "SYS instructions";
        let sp = dmuxai::agent_prompt::ResolvedPrompt {
            text: sp_text.to_owned(),
            hash: "h".to_owned(),
            source: "s".to_owned(),
            inject: dmuxai::agent_prompt::PromptInject::Session,
        };
        let (tx, mut rx) = mpsc::channel(64);
        let request = AgentRequest {
            conversation_id: ConversationId::new("c"),
            turn_id: TurnId::new("t"),
            prompt: "hi".to_owned(),
            resume_session: None,
            image_paths: Vec::new(),
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            working_directory: None,
            system_prompt: Some(sp),
        };
        let context = OutputContext::from(&request);
        let pgid = std::sync::atomic::AtomicU32::new(0);
        let cwd = std::env::temp_dir();
        let result = run_turn(
            Agent::Custom(0),
            spec,
            &request,
            None,
            TurnPolicy::Agent,
            &cwd,
            &tx,
            &context,
            &pgid,
            None,
        )
        .await;
        drop(tx);
        let mut text = String::new();
        while let Some(output) = rx.recv().await {
            if let AgentEvent::TextDelta(delta) = output.event {
                text.push_str(&delta);
            }
        }
        assert_eq!(result, Ok(()));
        assert!(text.contains("instructions"), "{text}");
        // prompt arg has no agent-instructions block
        assert!(!text.contains("<agent-instructions>"), "{text}");
    }

    // TC-1717 (FR-1704): temp files removed
    #[tokio::test]
    async fn agent_prompt_opencode_temp_files_removed() {
        let spec = {
            let mut s = dmuxai::custom_agent::opencode_preset(&fixture());
            s.command = vec![fixture().to_owned(), "env".to_owned()];
            s.output = Some(dmuxai::custom_agent::CustomAgentOutput::Text);
            s.text_path = None;
            s.text_when = None;
            s.error_path = None;
            s.session_id_path = None;
            s.env
                .insert("FAKE_CFG".to_owned(), "{temp_config}".to_owned());
            Box::leak(Box::new(s))
        };
        let sp = dmuxai::agent_prompt::ResolvedPrompt {
            text: "SYS".to_owned(),
            hash: "h".to_owned(),
            source: "s".to_owned(),
            inject: dmuxai::agent_prompt::PromptInject::Session,
        };
        let (tx, mut rx) = mpsc::channel(64);
        let request = AgentRequest {
            conversation_id: ConversationId::new("c"),
            turn_id: TurnId::new("t"),
            prompt: "hi".to_owned(),
            resume_session: None,
            image_paths: Vec::new(),
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: Some(sp),
            working_directory: None,
        };
        let context = OutputContext::from(&request);
        let pgid = std::sync::atomic::AtomicU32::new(0);
        let cwd = std::env::temp_dir();
        let _ = run_turn(
            Agent::Custom(0),
            spec,
            &request,
            None,
            TurnPolicy::Agent,
            &cwd,
            &tx,
            &context,
            &pgid,
            None,
        )
        .await;
        drop(tx);
        let mut text = String::new();
        while let Some(output) = rx.recv().await {
            if let AgentEvent::TextDelta(delta) = output.event {
                text.push_str(&delta);
            }
        }
        // extract any /tmp dmuxai instructions path and ensure removed
        for token in text.split_whitespace() {
            if token.contains("dmuxai-") && token.contains("instructions.txt") {
                let cleaned =
                    token.trim_matches(|c: char| c == ',' || c == '"' || c == '[' || c == ']');
                if !cleaned.is_empty() {
                    assert!(!std::path::Path::new(cleaned).exists(), "{cleaned}");
                }
            }
        }
    }

    async fn run_custom_turn_in_dir(
        spec: &CustomAgentSpec,
        cwd: &Path,
    ) -> (Result<(), AgentError>, Vec<AgentEvent>) {
        let (tx, mut rx) = mpsc::channel(64);
        let request = AgentRequest {
            conversation_id: ConversationId::new("c"),
            turn_id: TurnId::new("t"),
            prompt: "hi".to_owned(),
            resume_session: None,
            image_paths: Vec::new(),
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        let context = OutputContext::from(&request);
        let pgid = std::sync::atomic::AtomicU32::new(0);
        let result = run_turn(
            Agent::Custom(0),
            spec,
            &request,
            None,
            TurnPolicy::Agent,
            cwd,
            &tx,
            &context,
            &pgid,
            None,
        )
        .await;
        let mut events = Vec::new();
        while let Ok(out) = rx.try_recv() {
            events.push(out.event);
        }
        (result, events)
    }

    // TC-2112 / FR-2112: final text followed by transient error is treated as warning (#151).
    #[tokio::test]
    async fn tc_2112_custom_final_text_then_transient_error_is_warning() {
        let ws = tempfile::tempdir().unwrap();
        let toml = r#"
name = "tc_2112"
command = ["sh", "-c", "printf '{\"event\":\"result\",\"result\":{\"response\":\"done\"}}\n'; printf '{\"result\":{\"error\":\"API error (attempt 1): INTERNAL (code 500)\"}}\n'; exit 1"]
output = "jsonl"
text_path = "/result/response"
error_path = ["/result/error"]
"#;
        let spec: &'static CustomAgentSpec = Box::leak(Box::new(toml::from_str(toml).unwrap()));
        let (result, events) = run_custom_turn_in_dir(spec, ws.path()).await;

        assert_eq!(result, Ok(()));
        assert!(
            events
                .iter()
                .any(|e| matches!(e, AgentEvent::TextDelta(t) if t == "done")),
            "expected TextDelta('done') in events: {events:?}"
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, AgentEvent::Notice(msg) if msg.contains("#151"))),
            "expected Notice containing '#151' in events: {events:?}"
        );
    }

    // TC-2112 / FR-2112: non-transient error still fails.
    #[tokio::test]
    async fn tc_2112_custom_non_transient_error_still_fails() {
        let ws = tempfile::tempdir().unwrap();
        let toml = r#"
name = "tc_2112_fail"
command = ["sh", "-c", "printf '{\"event\":\"result\",\"result\":{\"response\":\"done\"}}\n'; printf '{\"result\":{\"error\":\"invalid argument passed\"}}\n'; exit 1"]
output = "jsonl"
text_path = "/result/response"
error_path = ["/result/error"]
"#;
        let spec: &'static CustomAgentSpec = Box::leak(Box::new(toml::from_str(toml).unwrap()));
        let (result, _events) = run_custom_turn_in_dir(spec, ws.path()).await;

        assert!(result.is_err(), "non-transient error must fail: {result:?}");
    }

    // TC-2112 / FR-2112: mid-turn transient error still fails when not after final answer.
    #[tokio::test]
    async fn tc_2112_custom_mid_turn_transient_error_still_fails() {
        let ws = tempfile::tempdir().unwrap();
        let toml = r#"
name = "tc_2112_mid_turn"
command = ["sh", "-c", "printf '{\"event\":\"result\",\"result\":{\"response\":\"starting\"}}\n'; printf '{\"type\":\"tool_use\"}\n'; printf '{\"result\":{\"error\":\"API error (attempt 2): request failed\"}}\n'; exit 1"]
output = "jsonl"
text_path = "/result/response"
error_path = ["/result/error"]
"#;
        let spec: &'static CustomAgentSpec = Box::leak(Box::new(toml::from_str(toml).unwrap()));
        let (result, events) = run_custom_turn_in_dir(spec, ws.path()).await;

        assert!(
            matches!(result, Err(ref err) if err.kind() == crate::agent::AgentErrorKind::Provider),
            "expected Err provider, got: {result:?}"
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, AgentEvent::Notice(msg) if msg.contains("#151"))),
            "must not emit Notice with '#151': {events:?}"
        );
    }

    // TC-2116 / FR-2116: agent with keepalive lines stalls when no progress is made.
    #[tokio::test]
    async fn tc_2116_custom_stall_with_keepalive_output() {
        let xdg_dir = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(
            ws.path().join("dmuxai.toml"),
            "[runners.fake_stall]\nfallback = [\"opencode\"]\nstall_timeout_secs = 1\n",
        )
        .unwrap();

        let pidfile = ws.path().join("child.pid");
        let toml = format!(
            r#"
name = "fake_stall"
command = ["sh", "-c", "echo $$ > '{}'; while true; do echo 'ping keepalive'; sleep 0.2; done"]
stall_keepalive = "^ping keepalive"
"#,
            pidfile.display()
        );
        let spec: &'static CustomAgentSpec = Box::leak(Box::new(toml::from_str(&toml).unwrap()));

        let turn_res = with_custom_env(xdg_dir.path(), async {
            tokio::time::timeout(
                Duration::from_secs(5),
                run_custom_turn_in_dir(spec, ws.path()),
            )
            .await
        })
        .await;

        let (result, _events) = turn_res.expect("turn should time out and stall within 5s");
        let err = result.expect_err("expected Stalled error");
        assert_eq!(err.kind, AgentErrorKind::Stalled);
        assert!(
            err.message
                .contains("fake_stall stalled: no model progress for 1s")
        );

        #[cfg(target_os = "linux")]
        {
            let child_pid = read_pid(&pidfile).await;
            assert_gone(child_pid).await;
        }
    }

    // TC-2116 / FR-2116: consecutive api retry lines trigger stall.
    #[tokio::test]
    async fn tc_2116_custom_api_retry_lines_stall() {
        let xdg_dir = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(
            ws.path().join("dmuxai.toml"),
            "[runners.fake_retry]\nfallback = [\"opencode\"]\nstall_api_retries = 3\n",
        )
        .unwrap();

        let toml = r#"
name = "fake_retry"
command = ["sh", "-c", "echo 'API error (attempt 1): request failed'; echo 'API error (attempt 2): request failed'; echo 'API error (attempt 3): request failed'; sleep 30"]
"#;
        let spec: &'static CustomAgentSpec = Box::leak(Box::new(toml::from_str(toml).unwrap()));

        let turn_res = with_custom_env(xdg_dir.path(), async {
            tokio::time::timeout(
                Duration::from_secs(5),
                run_custom_turn_in_dir(spec, ws.path()),
            )
            .await
        })
        .await;

        let (result, _events) = turn_res.expect("turn should stall quickly on 3 retries");
        let err = result.expect_err("expected Stalled error");
        assert_eq!(err.kind, AgentErrorKind::Stalled);
        assert!(
            err.message
                .contains("3 consecutive provider API retries without progress")
        );
    }

    // TC-5030 / FR-5030: JSON, stderr, and non-zero exits fail immediately.
    #[tokio::test]
    async fn tc_5030_runner_error_fails_immediately() {
        let jsonl = "output = \"jsonl\"\ntext_path = \"/part/text\"\nerror_path = [\"/error/data/message\", \"/error/message\"]\nidle_timeout_secs = 20\ntimeout_secs = 30";
        let started = std::time::Instant::now();
        let (json_hang, _) = run(spec("hang-json-error", jsonl), None).await;
        let json_err = json_hang.unwrap_err();
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "JSON error must not wait for idle/EOF: {:?}",
            started.elapsed()
        );
        assert!(
            json_err.to_string().contains("Free usage limit reached"),
            "{}",
            json_err
        );

        let started = std::time::Instant::now();
        let (stderr_hang, _) = run(
            spec(
                "hang-stderr-error",
                "idle_timeout_secs = 20\ntimeout_secs = 30",
            ),
            None,
        )
        .await;
        let stderr_err = stderr_hang.unwrap_err();
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "stderr error must not wait for idle/EOF: {:?}",
            started.elapsed()
        );
        assert!(
            stderr_err.to_string().contains("Free usage limit reached"),
            "{}",
            stderr_err
        );

        let (fail, _) = run(spec("fail", ""), None).await;
        let fail_err = fail.unwrap_err();
        assert!(fail_err.to_string().contains("boom"), "{}", fail_err);
        assert_eq!(fail_err.kind, AgentErrorKind::ProcessExit);
    }
}
