pub(crate) mod acp;
mod acp_runner;
mod agy;
mod codex;
mod cursor;
mod custom;
mod implement_outcome;

use std::{error::Error, fmt, path::PathBuf};

use tokio::{sync::mpsc, task::JoinHandle};

pub use agy::spawn_agy_adapter;
pub use codex::spawn_codex_adapter;
pub use cursor::{CursorAdapterConfig, spawn_cursor_adapter};
pub use custom::spawn_custom_adapter;

#[cfg(test)]
#[cfg(unix)]
pub(crate) use cursor::tests::FakeCursorFixture;

/// An AI provider that can own conversations and produce messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Agent {
    Codex,
    Cursor,
    Agy,
    /// A `[[agents.custom]]` headless agent, by registry index.
    Custom(u8),
}

impl Agent {
    /// Built-in runners in UI and spawn order: primary runners first, optional Codex last.
    pub const BUILTIN: [Self; 3] = [Self::Cursor, Self::Agy, Self::Codex];

    /// Built-in runners followed by every configured custom agent.
    pub fn all() -> Vec<Self> {
        let mut agents = Self::BUILTIN.to_vec();
        agents.extend(
            (0..dmuxai::custom_agent::registry().len())
                .filter_map(|index| u8::try_from(index).ok())
                .map(Self::Custom),
        );
        agents
    }

    #[allow(dead_code)]
    pub const PRIMARY: [Self; 2] = [Self::Cursor, Self::Agy];

    pub const fn default() -> Self {
        Self::Cursor
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Cursor => "Cursor",
            Self::Agy => "AGY",
            Self::Custom(index) => dmuxai::custom_agent::spec_at(index)
                .map(|spec| spec.label())
                .unwrap_or("custom"),
        }
    }
}

impl fmt::Display for Agent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

/// Per-turn policy for adapter runs. User-facing Ask/Plan/Implement modes are
/// removed; user turns use [`Agent`], internal judge/plan/replan turns use
/// [`ReadOnly`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum TurnPolicy {
    #[default]
    Agent,
    ReadOnly,
}

impl TurnPolicy {
    #[allow(dead_code)]
    pub const fn is_read_only(self) -> bool {
        matches!(self, Self::ReadOnly)
    }
}

impl fmt::Display for TurnPolicy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Agent => formatter.write_str("agent"),
            Self::ReadOnly => formatter.write_str("read-only"),
        }
    }
}

/// FR-2121: marker notice a runner emits when an Agent-policy turn ends at the
/// agent's own plan review without editing files. The headless run maps it to
/// "approval required" (exit 7); the TUI ignores it.
pub const PLAN_ONLY_APPROVAL_NOTICE: &str =
    "dmuxai: the turn stopped at the agent's own plan review without editing files";

/// Legacy dashboard/MCP mode strings (`ask`, `plan`, `implement`). Omitted mode
/// means the default write-capable agent policy.
/// Maps legacy mode strings from the dashboard/MCP/CLI to a [`TurnPolicy`].
pub fn turn_policy_from_legacy_mode(mode: &str) -> Result<TurnPolicy, String> {
    match mode.trim().to_ascii_lowercase().as_str() {
        "ask" | "plan" => Ok(TurnPolicy::ReadOnly),
        "implement" | "agent" => Ok(TurnPolicy::Agent),
        other => Err(format!(
            "invalid mode '{other}'; use ask or plan (read-only), implement (agent), or omit mode"
        )),
    }
}

/// Provider-independent events emitted by a runtime and consumed by the UI.
#[derive(Debug, PartialEq, Eq)]
pub enum AgentEvent {
    Started,
    ProviderSessionBound(String),
    TextDelta(String),
    Notice(String),
    ModelsListed {
        models: Vec<ModelInfo>,
        selected: Option<String>,
        selected_effort: Option<String>,
    },
    ModelSelected(String),
    EffortSelected(String),
    ToolProgress {
        item_id: String,
        summary: String,
        state: String,
    },
    Activity(dmuxai::activity::ActivityItem),
    /// A child stdout line arrived. `type_label` is its JSONL `type` or `event`
    /// value when available; the progress heartbeat uses it (FR-2432).
    OutputLine {
        type_label: Option<String>,
    },
    Status(String),
    Completed,
    Cancelled,
    Error(AgentError),
}

/// The high-level category of an agent or runner error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentErrorKind {
    Provider,
    ModelUnavailable,
    Auth,
    ProcessExit,
    Timeout,
    Idle,
    Stalled,
    Cancelled,
    Policy,
    SensitiveGate,
    CompactedUnfinished,
    /// The runner's own lifecycle says the turn did not finish (FR-2532,
    /// FR-2534).
    Unfinished,
    /// The runner executable was not found when spawning a turn (FR-3882).
    RunnerNotInstalled,
}

impl AgentErrorKind {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Provider => "provider",
            Self::ModelUnavailable => "model_unavailable",
            Self::Auth => "auth",
            Self::ProcessExit => "process_exit",
            Self::Timeout => "timeout",
            Self::Idle => "idle",
            Self::Stalled => "stalled",
            Self::Cancelled => "cancelled",
            Self::Policy => "policy",
            Self::SensitiveGate => "sensitive_gate",
            Self::CompactedUnfinished => "compacted_unfinished",
            Self::Unfinished => "unfinished",
            Self::RunnerNotInstalled => "runner_not_installed",
        }
    }
}

impl fmt::Display for AgentErrorKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// A structured error emitted by an agent runner.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AgentError {
    pub kind: AgentErrorKind,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl AgentError {
    pub fn new(kind: AgentErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            hint: None,
        }
    }

    pub fn provider(message: impl Into<String>) -> Self {
        Self::new(AgentErrorKind::Provider, message)
    }

    pub fn model_unavailable(message: impl Into<String>) -> Self {
        Self::new(AgentErrorKind::ModelUnavailable, message)
    }

    pub fn auth(message: impl Into<String>) -> Self {
        Self::new(AgentErrorKind::Auth, message)
    }

    pub fn process_exit(message: impl Into<String>) -> Self {
        Self::new(AgentErrorKind::ProcessExit, message)
    }

    pub fn timeout(message: impl Into<String>) -> Self {
        Self::new(AgentErrorKind::Timeout, message)
    }

    pub fn idle(message: impl Into<String>) -> Self {
        Self::new(AgentErrorKind::Idle, message)
    }

    pub fn stalled(message: impl Into<String>) -> Self {
        Self::new(AgentErrorKind::Stalled, message)
    }

    pub fn cancelled(message: impl Into<String>) -> Self {
        Self::new(AgentErrorKind::Cancelled, message)
    }

    pub fn policy(message: impl Into<String>) -> Self {
        Self::new(AgentErrorKind::Policy, message)
    }

    pub fn compacted_unfinished(message: impl Into<String>) -> Self {
        Self::new(AgentErrorKind::CompactedUnfinished, message)
    }

    pub fn unfinished(message: impl Into<String>) -> Self {
        Self::new(AgentErrorKind::Unfinished, message)
    }

    pub fn runner_not_installed(message: impl Into<String>) -> Self {
        Self::new(AgentErrorKind::RunnerNotInstalled, message)
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    #[allow(dead_code)]
    pub fn kind(&self) -> AgentErrorKind {
        self.kind
    }

    #[allow(dead_code)]
    pub fn message(&self) -> &str {
        &self.message
    }

    #[allow(dead_code)]
    pub fn hint(&self) -> Option<&str> {
        self.hint.as_deref()
    }
}

impl fmt::Display for AgentError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.hint {
            Some(hint) => {
                let trimmed = self.message.trim_end();
                if trimmed.ends_with(';') || trimmed.ends_with(':') {
                    write!(formatter, "{trimmed} {hint}")
                } else {
                    write!(formatter, "{}; {hint}", self.message)
                }
            }
            None => formatter.write_str(&self.message),
        }
    }
}

impl Error for AgentError {}

/// Runner identity used to format actionable `runner_not_installed` errors (FR-3882).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunnerNotInstalledTarget<'a> {
    Cursor,
    Agy,
    Codex,
    Opencode,
    Grok,
    Custom { label: &'a str },
}

/// Builds an actionable [`AgentError`] of kind `runner_not_installed` when a
/// runner executable fails to spawn with `io::ErrorKind::NotFound` (FR-3882).
pub fn runner_not_installed_error(
    target: RunnerNotInstalledTarget<'_>,
    program: &str,
) -> AgentError {
    let has_path_sep = program.contains('/') || program.contains('\\');
    let location = if has_path_sep {
        format!("{program} not found")
    } else {
        format!("{program} not found on PATH")
    };
    let env_verb = if has_path_sep { "check" } else { "set" };
    let msg = match target {
        RunnerNotInstalledTarget::Cursor => format!(
            "{location}; install and sign in to Cursor Agent CLI, {env_verb} DMUXAI_CURSOR_BIN, or choose another runner with --agent"
        ),
        RunnerNotInstalledTarget::Agy => format!(
            "{location}; install and sign in to AGY CLI, {env_verb} DMUXAI_AGY_BIN, or choose another runner with --agent"
        ),
        RunnerNotInstalledTarget::Codex => format!(
            "{location}; install and sign in to Codex CLI, {env_verb} DMUXAI_CODEX_BIN, or choose another runner with --agent"
        ),
        RunnerNotInstalledTarget::Opencode => format!(
            "{location}; install opencode CLI, {env_verb} DMUXAI_OPENCODE_BIN, or choose another runner with --agent"
        ),
        RunnerNotInstalledTarget::Grok => format!(
            "{location}; install and sign in to Grok CLI, {env_verb} DMUXAI_GROK_BIN, or choose another runner with --agent"
        ),
        RunnerNotInstalledTarget::Custom { label } => format!(
            "{label}: {location}; install {program}, update `command` in dmuxai.toml, or choose another runner with --agent"
        ),
    };
    AgentError::runner_not_installed(msg)
}

/// Maps a child-process spawn `io::Error` into an [`AgentError`]: `NotFound`
/// becomes an actionable `runner_not_installed` error, while other OS errors
/// remain `process_exit` (FR-3882).
pub fn map_spawn_error(
    target: RunnerNotInstalledTarget<'_>,
    fallback_label: &str,
    program: &str,
    error: std::io::Error,
) -> AgentError {
    if error.kind() == std::io::ErrorKind::NotFound {
        runner_not_installed_error(target, program)
    } else {
        AgentError::process_exit(format!("could not start {fallback_label}: {error}"))
    }
}

#[allow(unused_imports)]
pub use acp_runner::map_acp_error;
pub use acp_runner::map_acp_io_error;

/// Classifies a runner error message into an `AgentError` of kind `Auth`
/// (FR-2836). Returns an `AgentError` of kind `Auth` with an actionable login hint
/// appended, or `None` if the error does not indicate an auth failure. Cancelled
/// errors are never reclassified. Idempotent: does not duplicate the hint if
/// already present.
pub fn classify_login_failure(
    runner: &str,
    kind: AgentErrorKind,
    message: &str,
) -> Option<AgentError> {
    if kind == AgentErrorKind::Cancelled {
        return None;
    }
    let lower = message.to_ascii_lowercase();
    const PATTERNS: &[&str] = &[
        "authentication required",
        "auth_required",
        "no auth method",
        "not signed in",
        "not logged in",
        "not authenticated",
        "grok login",
    ];
    if !PATTERNS.iter().any(|pat| lower.contains(pat)) {
        return None;
    }
    let runner_trimmed = runner.trim();
    let hint = if runner_trimmed.eq_ignore_ascii_case("grok") {
        "Run `grok login` (or set XAI_API_KEY) and retry.".to_string()
    } else {
        format!("Sign in to the {runner_trimmed} CLI and retry.")
    };
    let new_message = if lower.contains(&hint.to_ascii_lowercase()) {
        message.to_string()
    } else {
        format!("{message} — {hint}")
    };
    Some(AgentError::auth(new_message))
}

/// A DmuxAI-owned identifier for a conversation spanning provider sessions.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConversationId(String);

impl ConversationId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ConversationId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// A DmuxAI-owned identifier used to correlate one request and its outputs.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TurnId(String);

impl TurnId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TurnId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRequest {
    pub conversation_id: ConversationId,
    pub turn_id: TurnId,
    pub prompt: String,
    pub resume_session: Option<String>,
    pub image_paths: Vec<PathBuf>,
    pub policy: TurnPolicy,
    /// When true (graph implement steps), AGY may retry once if the model replies
    /// with plan-only text and no writes. Ordinary user questions leave this false.
    pub require_file_edits: bool,
    /// Resolved system prompt for native delivery (opencode, codex). Prepended
    /// runners leave this `None` and prepend the block to `prompt` instead.
    pub system_prompt: Option<dmuxai::agent_prompt::ResolvedPrompt>,
    /// Per-turn working directory override (write fan-out leg worktree).
    pub working_directory: Option<std::path::PathBuf>,
}

pub(crate) fn request_cwd(default: &std::path::Path, request: &AgentRequest) -> std::path::PathBuf {
    request
        .working_directory
        .clone()
        .unwrap_or_else(|| default.to_path_buf())
}

#[derive(Debug, Clone)]
pub(crate) struct OutputContext {
    pub conversation_id: ConversationId,
    pub turn_id: TurnId,
}

impl From<&AgentRequest> for OutputContext {
    fn from(request: &AgentRequest) -> Self {
        Self {
            conversation_id: request.conversation_id.clone(),
            turn_id: request.turn_id.clone(),
        }
    }
}

pub(crate) fn map_send_error<T>(error: tokio::sync::mpsc::error::TrySendError<T>) -> AdapterError {
    match error {
        tokio::sync::mpsc::error::TrySendError::Full(_) => AdapterError::CommandQueueFull,
        tokio::sync::mpsc::error::TrySendError::Closed(_) => AdapterError::RuntimeStopped,
    }
}

pub(crate) async fn emit(
    event_tx: &mpsc::Sender<AgentOutput>,
    agent: Agent,
    context: Option<&OutputContext>,
    event: AgentEvent,
) {
    let _ = event_tx
        .send(AgentOutput {
            agent,
            conversation_id: context.map(|c| c.conversation_id.clone()),
            turn_id: context.map(|c| c.turn_id.clone()),
            event,
        })
        .await;
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModelInfo {
    pub id: String,
    pub label: String,
    pub efforts: Vec<String>,
    pub default_effort: Option<String>,
}

impl ModelInfo {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            efforts: Vec::new(),
            default_effort: None,
        }
    }

    pub fn with_efforts(
        id: impl Into<String>,
        label: impl Into<String>,
        efforts: Vec<String>,
        default_effort: Option<String>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            efforts,
            default_effort,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct AgentOutput {
    pub agent: Agent,
    pub conversation_id: Option<ConversationId>,
    pub turn_id: Option<TurnId>,
    pub event: AgentEvent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdapterError {
    CommandQueueFull,
    RuntimeStopped,
    Unsupported,
}
impl fmt::Display for AdapterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CommandQueueFull => formatter.write_str("agent command queue is full"),
            Self::RuntimeStopped => formatter.write_str("agent runtime has stopped"),
            Self::Unsupported => formatter.write_str("agent does not support this command"),
        }
    }
}

impl Error for AdapterError {}

const ADAPTER_BUSY_TURN_SUFFIX: &str =
    " is already running a turn; cancel it before sending another prompt";

/// Typed adapter refusal when a second prompt is sent before the prior turn ends.
pub fn is_adapter_turn_busy_rejection(message: &str) -> bool {
    match message.strip_suffix(ADAPTER_BUSY_TURN_SUFFIX) {
        Some(prefix) => !prefix.is_empty() && !prefix.contains('\n'),
        None => false,
    }
}

/// The synchronous UI-facing handle for an asynchronous agent runtime.
pub trait AgentAdapter: Send {
    fn agent(&self) -> Agent;
    fn send(&self, request: AgentRequest) -> Result<(), AdapterError>;
    fn cancel(&self) -> Result<(), AdapterError>;
    fn request_models(&self) -> Result<(), AdapterError>;
    fn select_model(&self, model: String) -> Result<(), AdapterError>;
    fn select_effort(&self, _effort: String) -> Result<(), AdapterError> {
        Err(AdapterError::Unsupported)
    }
    fn send_graph_node(&self, request: AgentRequest) -> Result<(), AdapterError> {
        self.send(request)
    }
    fn prewarm(&self) -> Result<(), AdapterError> {
        Ok(())
    }
    fn reset(&self) -> Result<(), AdapterError> {
        Ok(())
    }
    fn tick(&self) -> Result<(), AdapterError> {
        Ok(())
    }
    fn request_status(&self) -> Result<(), AdapterError> {
        Err(AdapterError::Unsupported)
    }
}

/// Cursor Agent and AGY have no `--image` CLI flag; image attachments are
/// passed as `@<absolute path>` tokens appended to the prompt text.
pub(crate) fn prompt_with_image_tokens(prompt: &str, image_paths: &[PathBuf]) -> String {
    if image_paths.is_empty() {
        return prompt.to_owned();
    }
    let refs = image_paths
        .iter()
        .map(|path| format!("@{}", path.display()))
        .collect::<Vec<_>>()
        .join(" ");
    if prompt.trim().is_empty() {
        refs
    } else {
        format!("{prompt} {refs}")
    }
}

pub type SpawnedAdapter = (Box<dyn AgentAdapter>, JoinHandle<()>);

pub const EVENT_CHANNEL_CAPACITY: usize = 64;

pub fn event_channel() -> (mpsc::Sender<AgentOutput>, mpsc::Receiver<AgentOutput>) {
    mpsc::channel(EVENT_CHANNEL_CAPACITY)
}

#[cfg(test)]
mod legacy_mode_tests {
    use super::{TurnPolicy, turn_policy_from_legacy_mode};

    #[test]
    fn legacy_ask_and_plan_are_read_only() {
        assert_eq!(
            turn_policy_from_legacy_mode("ask").unwrap(),
            TurnPolicy::ReadOnly
        );
        assert_eq!(
            turn_policy_from_legacy_mode("plan").unwrap(),
            TurnPolicy::ReadOnly
        );
    }

    #[test]
    fn legacy_implement_is_agent() {
        assert_eq!(
            turn_policy_from_legacy_mode("implement").unwrap(),
            TurnPolicy::Agent
        );
    }
}

#[cfg(test)]
mod typed_error_tests {
    use super::{AgentError, AgentErrorKind};

    // TC-1687 / FR-1678: stable snake_case kind strings.
    #[test]
    fn tc_1687_agent_error_kind_strings_and_display() {
        let cases = [
            (AgentErrorKind::Provider, "provider"),
            (AgentErrorKind::ModelUnavailable, "model_unavailable"),
            (AgentErrorKind::Auth, "auth"),
            (AgentErrorKind::ProcessExit, "process_exit"),
            (AgentErrorKind::Timeout, "timeout"),
            (AgentErrorKind::Idle, "idle"),
            (AgentErrorKind::Stalled, "stalled"),
            (AgentErrorKind::Cancelled, "cancelled"),
            (AgentErrorKind::Policy, "policy"),
            (AgentErrorKind::SensitiveGate, "sensitive_gate"),
            (AgentErrorKind::CompactedUnfinished, "compacted_unfinished"),
            (AgentErrorKind::Unfinished, "unfinished"),
            (AgentErrorKind::RunnerNotInstalled, "runner_not_installed"),
        ];

        for (kind, expected) in cases {
            assert_eq!(kind.as_str(), expected);
            assert_eq!(kind.to_string(), expected);
            let serialized = serde_json::to_string(&kind).unwrap();
            assert_eq!(serialized, format!("\"{expected}\""));
        }
    }

    // TC-1688 / FR-1678: AgentError fields and Display text.
    #[test]
    fn tc_1688_agent_error_constructors_and_display() {
        let err = AgentError::provider("connection failed");
        assert_eq!(err.kind(), AgentErrorKind::Provider);
        assert_eq!(err.message(), "connection failed");
        assert_eq!(err.hint(), None);
        assert_eq!(err.to_string(), "connection failed");

        let err = AgentError::model_unavailable("model grok-99 not found");
        assert_eq!(err.kind(), AgentErrorKind::ModelUnavailable);
        assert_eq!(err.to_string(), "model grok-99 not found");

        let err = AgentError::process_exit("runner exited with 127");
        assert_eq!(err.kind(), AgentErrorKind::ProcessExit);
        assert_eq!(err.to_string(), "runner exited with 127");

        let err = AgentError::timeout("runner timed out after 30s")
            .with_hint("raise timeout_secs in dmuxai.toml");
        assert_eq!(err.kind(), AgentErrorKind::Timeout);
        assert_eq!(err.hint(), Some("raise timeout_secs in dmuxai.toml"));
        assert_eq!(
            err.to_string(),
            "runner timed out after 30s; raise timeout_secs in dmuxai.toml"
        );

        let err = AgentError::idle("silent child killed");
        assert_eq!(err.kind(), AgentErrorKind::Idle);
        assert_eq!(err.to_string(), "silent child killed");

        let err = AgentError::stalled("child stalled");
        assert_eq!(err.kind(), AgentErrorKind::Stalled);
        assert_eq!(err.to_string(), "child stalled");

        let err = AgentError::cancelled("turn was cancelled");
        assert_eq!(err.kind(), AgentErrorKind::Cancelled);
        assert_eq!(err.to_string(), "turn was cancelled");

        let err = AgentError::policy("permission denied");
        assert_eq!(err.kind(), AgentErrorKind::Policy);
        assert_eq!(err.to_string(), "permission denied");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // TC-1970 / FR-1970: map_send_error maps Full to CommandQueueFull and Closed to RuntimeStopped.
    #[test]
    fn tc_1970_map_send_error_maps_full_and_closed() {
        let (tx, _rx) = tokio::sync::mpsc::channel::<()>(1);
        tx.try_send(()).unwrap();
        let err_full = tx.try_send(()).unwrap_err();
        assert_eq!(map_send_error(err_full), AdapterError::CommandQueueFull);

        let (tx_closed, rx_closed) = tokio::sync::mpsc::channel::<()>(1);
        drop(rx_closed);
        let err_closed = tx_closed.try_send(()).unwrap_err();
        assert_eq!(map_send_error(err_closed), AdapterError::RuntimeStopped);
    }

    // TC-1971 / FR-1971: emit tags agent, conversation_id, turn_id, and event.
    #[tokio::test]
    async fn tc_1971_emit_tags_agent_conversation_and_turn() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        let context = OutputContext {
            conversation_id: ConversationId::new("conv-1"),
            turn_id: TurnId::new("turn-1"),
        };

        emit(&tx, Agent::Cursor, Some(&context), AgentEvent::Started).await;
        emit(&tx, Agent::Agy, None, AgentEvent::Completed).await;

        let first = rx.recv().await.expect("first output");
        assert_eq!(first.agent, Agent::Cursor);
        assert_eq!(first.conversation_id, Some(ConversationId::new("conv-1")));
        assert_eq!(first.turn_id, Some(TurnId::new("turn-1")));
        assert!(matches!(first.event, AgentEvent::Started));

        let second = rx.recv().await.expect("second output");
        assert_eq!(second.agent, Agent::Agy);
        assert_eq!(second.conversation_id, None);
        assert_eq!(second.turn_id, None);
        assert!(matches!(second.event, AgentEvent::Completed));
    }

    // TC-2837 / FR-2836: classify_login_failure maps login error messages to kind Auth
    #[test]
    fn tc_2837_login_failure_is_auth() {
        let grok_json = r#"{"code":-32000,"data":"no auth method id provided","message":"Authentication required"}"#;
        let err = classify_login_failure("grok", AgentErrorKind::Provider, grok_json)
            .expect("should classify grok json");
        assert_eq!(err.kind, AgentErrorKind::Auth);
        assert_eq!(
            err.message,
            format!("{grok_json} — Run `grok login` (or set XAI_API_KEY) and retry.")
        );

        let grok_cli =
            "Not signed in. To authenticate without a browser, run: grok login --device-code";
        let err2 = classify_login_failure("grok", AgentErrorKind::ProcessExit, grok_cli)
            .expect("should classify grok cli");
        assert_eq!(err2.kind, AgentErrorKind::Auth);
        assert_eq!(
            err2.message,
            format!("{grok_cli} — Run `grok login` (or set XAI_API_KEY) and retry.")
        );

        let other_err =
            classify_login_failure("opencode", AgentErrorKind::Provider, "not authenticated")
                .expect("should classify other runner");
        assert_eq!(other_err.kind, AgentErrorKind::Auth);
        assert_eq!(
            other_err.message,
            "not authenticated — Sign in to the opencode CLI and retry."
        );

        // 429 Too Many Requests is not auth
        assert!(
            classify_login_failure("grok", AgentErrorKind::Provider, "429 Too Many Requests")
                .is_none()
        );

        // Cancelled kind is never reclassified
        assert!(classify_login_failure("grok", AgentErrorKind::Cancelled, grok_cli).is_none());
        assert!(classify_login_failure("grok", AgentErrorKind::Cancelled, grok_json).is_none());

        // Idempotency: reclassifying a message that already has the hint does not duplicate it
        let err3 = classify_login_failure("grok", err.kind, &err.message)
            .expect("should classify already-hinted message");
        assert_eq!(err3.message, err.message);

        let err4 = classify_login_failure(
            "Cursor",
            AgentErrorKind::Provider,
            "not signed in — Sign in to the Cursor CLI and retry.",
        )
        .expect("should classify cursor");
        assert_eq!(
            err4.message,
            "not signed in — Sign in to the Cursor CLI and retry."
        );
    }

    // TC-3882 / FR-3882 (#190): NotFound spawn errors produce actionable per-runner
    // messages and error_kind = runner_not_installed.
    #[test]
    fn tc_3882_runner_not_installed_messages_and_kind() {
        let cases: &[(RunnerNotInstalledTarget<'_>, &str, &[&str])] = &[
            (
                RunnerNotInstalledTarget::Cursor,
                "cursor-agent",
                &[
                    "cursor-agent not found on PATH",
                    "Cursor Agent CLI",
                    "DMUXAI_CURSOR_BIN",
                    "--agent",
                ],
            ),
            (
                RunnerNotInstalledTarget::Agy,
                "agy",
                &[
                    "agy not found on PATH",
                    "AGY CLI",
                    "DMUXAI_AGY_BIN",
                    "--agent",
                ],
            ),
            (
                RunnerNotInstalledTarget::Codex,
                "codex",
                &[
                    "codex not found on PATH",
                    "Codex CLI",
                    "DMUXAI_CODEX_BIN",
                    "--agent",
                ],
            ),
            (
                RunnerNotInstalledTarget::Opencode,
                "opencode",
                &[
                    "opencode not found on PATH",
                    "opencode CLI",
                    "DMUXAI_OPENCODE_BIN",
                    "--agent",
                ],
            ),
            (
                RunnerNotInstalledTarget::Grok,
                "grok",
                &[
                    "grok not found on PATH",
                    "Grok CLI",
                    "DMUXAI_GROK_BIN",
                    "--agent",
                ],
            ),
            (
                RunnerNotInstalledTarget::Custom { label: "my-cli" },
                "my-agent-bin",
                &[
                    "my-cli: my-agent-bin not found on PATH",
                    "dmuxai.toml",
                    "--agent",
                ],
            ),
        ];

        for (target, program, needles) in cases {
            let err = map_spawn_error(
                *target,
                "Runner",
                program,
                std::io::Error::from(std::io::ErrorKind::NotFound),
            );
            assert_eq!(err.kind, AgentErrorKind::RunnerNotInstalled);
            assert_eq!(err.kind.as_str(), "runner_not_installed");
            for needle in *needles {
                assert!(
                    err.message.contains(needle),
                    "expected {needle:?} in message for {program}: {}",
                    err.message
                );
            }
            assert_eq!(
                dmuxai::runner_fallback::classify_failure(err.kind.as_str(), &err.message),
                Some(dmuxai::runner_fallback::FallbackReason::Unavailable),
                "runner_not_installed should trigger Unavailable fallback"
            );
        }

        // Explicit path override omits "on PATH" and tells the user to check the env var.
        let path_err = runner_not_installed_error(
            RunnerNotInstalledTarget::Cursor,
            "/opt/missing/cursor-agent",
        );
        assert_eq!(path_err.kind, AgentErrorKind::RunnerNotInstalled);
        assert!(
            path_err
                .message
                .contains("/opt/missing/cursor-agent not found;")
        );
        assert!(path_err.message.contains("check DMUXAI_CURSOR_BIN"));
        assert!(!path_err.message.contains("on PATH"));

        // Non-NotFound OS errors stay process_exit.
        let perm_err = map_spawn_error(
            RunnerNotInstalledTarget::Cursor,
            "Cursor",
            "cursor-agent",
            std::io::Error::from(std::io::ErrorKind::PermissionDenied),
        );
        assert_eq!(perm_err.kind, AgentErrorKind::ProcessExit);
        assert!(perm_err.message.contains("could not start Cursor:"));

        // ACP NotFound also maps to runner_not_installed.
        let acp_err = map_acp_io_error(
            "grok",
            RunnerNotInstalledTarget::Grok,
            std::path::Path::new("grok"),
            std::io::Error::from(std::io::ErrorKind::NotFound),
        );
        assert_eq!(acp_err.kind, AgentErrorKind::RunnerNotInstalled);
        assert!(acp_err.message.contains("DMUXAI_GROK_BIN"));
    }
}
