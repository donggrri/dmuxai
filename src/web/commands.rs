//! Commands sent from the dashboard HTTP server to the TUI App
//! (SPEC-web-dashboard FR-542). Only `dmuxai --web` has a receiver; in
//! `dmuxai serve` the router has no sender and answers 409.

use tokio::sync::oneshot;

use crate::todo::Todo;

/// How a to-do should be run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunMode {
    /// Submit to one agent by runner id (`agy`, `codex`, `cursor`, or a custom agent name).
    Agent { agent: String },
    /// Submit through the graph planner.
    Graph,
}

/// Why the App refused a run request. HTTP mapping: `Busy` and
/// `AlreadyRunning` -> 409, `Forbidden` -> 403, `UnknownAgent` and
/// `NotFound` and `Missing` -> 404, `Invalid` -> 400, `Internal` -> 500.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunTodoError {
    Busy(String),
    Forbidden(String),
    UnknownAgent(String),
    AlreadyRunning,
    NotFound,
    /// A well-formed request with an unusable value (SPEC-dashboard-parity FR-781).
    Invalid(String),
    /// A referenced item other than a to-do does not exist (for example a
    /// conversation id or model id).
    Missing(String),
    Internal(String),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PromptAccepted {
    pub conversation_id: String,
    pub agent: String,
    /// Sequence number of this dashboard prompt; the session snapshot's
    /// `prompt_seq` reaches it once the snapshot reflects the prompt's outcome.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_id: Option<u64>,
    /// The transcript id of the user message the prompt posted right away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    /// The prompt was queued as a follow-up: a run is active, and it starts
    /// on its own once the run ends.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub queued: bool,
}

/// A picker or lifecycle action from `POST /api/command`
/// (SPEC-dashboard-parity FR-781). `agent` defaults to the selected agent.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum SessionCommand {
    SelectAgent {
        agent: String,
    },
    SetMode {
        #[serde(default)]
        agent: Option<String>,
        mode: String,
    },
    LoadModels {
        #[serde(default)]
        agent: Option<String>,
    },
    SelectModel {
        #[serde(default)]
        agent: Option<String>,
        model: String,
    },
    SetEffort {
        #[serde(default)]
        agent: Option<String>,
        effort: String,
    },
    Cancel {
        #[serde(default)]
        agent: Option<String>,
    },
    NewConversation {
        #[serde(default)]
        title: Option<String>,
    },
    LoadConversation {
        id: String,
    },
    Share {
        target: String,
    },
    Status,
    ToggleDetails,
    Quit,
    PlanDecision {
        plan_id: String,
        revision: u32,
        decision: PlanDecisionAction,
        #[serde(default)]
        feedback: Option<String>,
    },
    PlanReplan {
        #[serde(default)]
        note: Option<String>,
    },
    /// SPEC-dashboard-fullwidth FR-1224: show a stored run of the current
    /// conversation in the Graph view (read-only history).
    ShowGraphRun {
        run_id: String,
    },
    /// SPEC-dashboard-fullwidth FR-1227: remember a conversation of another
    /// workspace to open after the next workspace switch to that workspace.
    PrepareOpenConversation {
        workspace: String,
        id: String,
    },
    /// Remove a queued follow-up before it starts (`id` = its prompt id).
    QueueRemove {
        id: u64,
    },
    /// Replace the text of a queued follow-up before it starts.
    QueueEdit {
        id: u64,
        text: String,
    },
    PlanTaskEdit {
        action: String,
        task_id: String,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        from: Option<String>,
        #[serde(default)]
        position: Option<u32>,
        #[serde(default)]
        note: Option<String>,
    },
    /// Advance a live graph run waiting at a sensitive-step gate.
    GraphContinue,
    /// Cancel a live graph run waiting at a sensitive-step gate.
    GraphCancel,
    /// Toggle per-conversation workflow opt-in mode (SPEC-workflow-opt-in-toggle FR-005, INT-001).
    SetWorkflowEnabled {
        #[serde(default)]
        conversation_id: Option<String>,
        enabled: bool,
    },
    /// Approve or reject a pending workflow opt-in confirmation gate
    /// (SPEC-workflow-opt-in-toggle FR-003, FR-004).
    WorkflowOptInDecision {
        approve: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlanDecisionAction {
    Approve,
    Edit,
    Reject,
}

#[derive(Debug)]
pub enum DashboardCommand {
    RunTodo {
        todo_id: String,
        mode: RunMode,
        reply: oneshot::Sender<Result<Todo, RunTodoError>>,
    },
    SubmitPrompt {
        text: String,
        agent: Option<String>,
        mode: Option<String>,
        route: Option<String>,
        images: Vec<std::path::PathBuf>,
        /// Queue the prompt as a follow-up when a run is active (writable
        /// dashboards only; a read-only one gets the busy refusal).
        allow_queue: bool,
        /// Browser composer (`Sec-Fetch-Site: same-origin` and an allowed
        /// `Origin`). Only `/plugin` consults this (OQ-4521).
        interactive: bool,
        reply: oneshot::Sender<Result<PromptAccepted, RunTodoError>>,
    },
    Session {
        command: SessionCommand,
        reply: oneshot::Sender<Result<crate::web::SessionView, RunTodoError>>,
    },
    SwitchWorkspace {
        path: std::path::PathBuf,
        reply: oneshot::Sender<Result<(), RunTodoError>>,
    },
    CancelSwitchWorkspace {
        notice: String,
    },
    CommitSwitchWorkspace {
        path: std::path::PathBuf,
    },
    /// FR-5251: reload `[runners.<id>] enabled` after `POST /api/runners/enabled`.
    ReloadRunnerSettings {
        reply: oneshot::Sender<()>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deserialize_graph_continue_and_cancel() {
        let cmd: SessionCommand =
            serde_json::from_str(r#"{"command":"graph_continue"}"#).expect("deserialize continue");
        assert_eq!(cmd, SessionCommand::GraphContinue);

        let cmd: SessionCommand =
            serde_json::from_str(r#"{"command":"graph_cancel"}"#).expect("deserialize cancel");
        assert_eq!(cmd, SessionCommand::GraphCancel);
    }
}
