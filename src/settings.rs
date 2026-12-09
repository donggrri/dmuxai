use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::activity::UiSettings;
use crate::custom_agent::CustomAgentOutput;
use crate::notify::NotifySettings;
use crate::runner_protocol::RunnerProtocol;
use crate::runtime_env::RuntimeEnv;
use crate::theme::{Theme, ThemeToml};
use crate::workspace_trust::{
    TrustDecision, TrustStore, WorkspaceTrustStatus, content_hash, decide,
};

#[doc(hidden)]
pub use crate::state_path::test_env_lock;

/// Env var overriding `[routing] default_agent` for board `--revise` runs (SPEC-dashboard-agent-pick FR-4313).
pub const ROUTING_DEFAULT_AGENT_ENV: &str = "DMUXAI_ROUTING_DEFAULT_AGENT";

/// Default UI mode for plain `dmuxai` (FR-2970).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultUiMode {
    Web,
    Tui,
}

/// Default `[web] max_workspaces` (FR-2975).
pub const DEFAULT_WEB_MAX_WORKSPACES: usize = 8;

const CURSOR_RUNNER_TABLE_CONFLICT: &str =
    "[runners.cursor] and [runners.cursor-agent] both define settings; [runners.cursor-agent] wins";

fn runners_define_cursor_and_alias(
    runners: &BTreeMap<String, crate::agent_prompt::RunnerPromptToml>,
) -> bool {
    runners
        .keys()
        .any(|k| k.trim().eq_ignore_ascii_case("cursor"))
        && runners
            .keys()
            .any(|k| k.trim().eq_ignore_ascii_case("cursor-agent"))
}

fn parse_runners_tables(
    runners: BTreeMap<String, crate::agent_prompt::RunnerPromptToml>,
    scope: &str,
    base_dir: &Path,
    warnings: &mut Vec<String>,
) -> (
    BTreeMap<String, crate::agent_prompt::RunnerPromptConfig>,
    BTreeMap<String, crate::runner_fallback::RunnerFallbackToml>,
    BTreeMap<String, bool>,
) {
    let cursor_conflict = runners_define_cursor_and_alias(&runners);
    let mut parsed_map = BTreeMap::new();
    let mut fallback_map = BTreeMap::new();
    let mut enabled_map = BTreeMap::new();
    for (id, raw) in runners {
        let raw_norm = id.trim().to_ascii_lowercase();
        let canon_id = crate::runner_id::canonical_runner_id(&raw_norm);
        if cursor_conflict && raw_norm == "cursor-agent" {
            warnings.push(CURSOR_RUNNER_TABLE_CONFLICT.to_owned());
        }
        if let Some(enabled) = raw.enabled {
            if scope == "user" {
                if !canon_id.is_empty() && canon_id != "default" {
                    enabled_map.insert(canon_id.clone(), enabled);
                }
            } else {
                warnings.push(format!(
                    "[runners.{canon_id}] enabled in workspace dmuxai.toml is ignored (user config only)"
                ));
            }
        }
        let cfg = crate::agent_prompt::RunnerPromptConfig::parse_table(
            &canon_id, &raw, scope, base_dir, warnings,
        );
        parsed_map.insert(canon_id.clone(), cfg);
        fallback_map.insert(
            canon_id,
            crate::runner_fallback::RunnerFallbackToml {
                fallback: raw.fallback.clone(),
                stall_timeout_secs: raw.stall_timeout_secs,
                stall_api_retries: raw.stall_api_retries,
            },
        );
    }
    (parsed_map, fallback_map, enabled_map)
}

/// Web dashboard theme settings loaded from `[web]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebThemeSettings {
    /// One of `light`, `dark` or `system` (default `system`).
    pub theme: String,
    /// Normalized lowercase `#rrggbb` accent, if configured.
    pub accent: Option<String>,
    /// When true, `/api/*` requires the bearer token even on loopback (FR-2950).
    pub require_token: bool,
    /// WSL2 NAT: trust the Windows host peer without a token (FR-2960).
    pub trust_wsl_host: bool,
    /// Maximum number of workspaces hosted by one web dashboard (1..=32, default 8; FR-2975).
    pub max_workspaces: usize,
}

impl Default for WebThemeSettings {
    fn default() -> Self {
        Self {
            theme: "system".to_owned(),
            accent: None,
            require_token: false,
            trust_wsl_host: true,
            max_workspaces: DEFAULT_WEB_MAX_WORKSPACES,
        }
    }
}

/// User-config `[workspace]` settings (FR-870, FR-872). Read only from the
/// user config, never from a workspace's `dmuxai.toml`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
pub struct WorkspaceSettings {
    #[serde(default)]
    pub dir: Option<String>,
    #[serde(default)]
    pub browse_roots: Vec<String>,
}

pub const VALID_BOARD_NOTIFY_EVENTS: &[&str] = &[
    "needs_decision",
    "decision",
    "message",
    "run_finished",
    "run_started",
    "awaiting_approval",
    "spec_review_requested",
    SPEC_REVIEW_NOTIFY_ALIAS,
    "interview_requested",
    "interview_confirmed",
    "waiting_decision",
];

/// Default `[board] waiting_alert_minutes` (SPEC-board-waiting-alert FR-4570).
pub const WAITING_ALERT_MINUTES_DEFAULT: u64 = 10;
/// Inclusive maximum, 7 days (FR-4570, OQ-4573).
pub const WAITING_ALERT_MINUTES_MAX: u64 = 7 * 24 * 60;

/// Raw `[board] waiting_alert_minutes` before default and clamp (FR-4570).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WaitingAlertMinutes {
    #[default]
    Unset,
    Integer(i64),
    Invalid,
}

impl<'de> Deserialize<'de> for WaitingAlertMinutes {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct Visit;
        impl<'de> serde::de::Visitor<'de> for Visit {
            type Value = WaitingAlertMinutes;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("an integer minute count")
            }

            fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<Self::Value, E> {
                Ok(WaitingAlertMinutes::Integer(value))
            }

            fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<Self::Value, E> {
                if value > i64::MAX as u64 {
                    Ok(WaitingAlertMinutes::Invalid)
                } else {
                    Ok(WaitingAlertMinutes::Integer(value as i64))
                }
            }

            fn visit_bool<E: serde::de::Error>(self, _value: bool) -> Result<Self::Value, E> {
                Ok(WaitingAlertMinutes::Invalid)
            }

            fn visit_f64<E: serde::de::Error>(self, _value: f64) -> Result<Self::Value, E> {
                Ok(WaitingAlertMinutes::Invalid)
            }

            fn visit_str<E: serde::de::Error>(self, _value: &str) -> Result<Self::Value, E> {
                Ok(WaitingAlertMinutes::Invalid)
            }

            fn visit_string<E: serde::de::Error>(self, _value: String) -> Result<Self::Value, E> {
                Ok(WaitingAlertMinutes::Invalid)
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(WaitingAlertMinutes::Invalid)
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                while map
                    .next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?
                    .is_some()
                {}
                Ok(WaitingAlertMinutes::Invalid)
            }
        }
        deserializer.deserialize_any(Visit)
    }
}

/// Former name of the pending spec review notification (SPEC-spec-review-gate
/// FR-3711); still accepted in `[board] notify_events` and allows
/// `spec_review_requested` (SPEC-coordinator-observability FR-3852).
pub const SPEC_REVIEW_NOTIFY_ALIAS: &str = "spec_review";

/// Placeholder for unknown `[board]` TOML keys so `BoardSettings` keeps `Eq`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct UnknownBoardKey;

impl<'de> serde::Deserialize<'de> for UnknownBoardKey {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        serde::de::IgnoredAny::deserialize(deserializer)?;
        Ok(Self)
    }
}

fn default_board_true() -> bool {
    true
}

/// User-config `[board]` settings (SPEC-decision-board FR-3131,
/// SPEC-board-approve-autorun OQ-3231). Read only from the user config, never
/// from a workspace's `dmuxai.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct BoardSettings {
    #[serde(default)]
    pub planner: Option<String>,
    #[serde(default)]
    pub notify_command: Option<Vec<String>>,
    #[serde(default)]
    pub notify_webhook_url: Option<String>,
    #[serde(default)]
    pub notify_webhook_secret_env: Option<String>,
    #[serde(default)]
    pub notify_events: Option<Vec<String>>,
    #[serde(default = "default_board_true")]
    pub auto_run_on_approve: bool,
    /// Minutes a decision or interview answer may wait before `waiting_decision` (FR-4570).
    #[serde(default)]
    pub waiting_alert_minutes: WaitingAlertMinutes,
    #[serde(flatten)]
    pub extra: BTreeMap<String, UnknownBoardKey>,
}

impl Default for BoardSettings {
    fn default() -> Self {
        Self {
            planner: None,
            notify_command: None,
            notify_webhook_url: None,
            notify_webhook_secret_env: None,
            notify_events: None,
            auto_run_on_approve: true,
            waiting_alert_minutes: WaitingAlertMinutes::Unset,
            extra: BTreeMap::new(),
        }
    }
}

/// Spec-first workflow mode (FR-3500).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpecFirstMode {
    #[default]
    Full,
    Lite,
    Off,
}

impl SpecFirstMode {
    pub fn parse_config(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "full" => Some(Self::Full),
            "lite" => Some(Self::Lite),
            "off" => Some(Self::Off),
            _ => None,
        }
    }
}

/// Resolved `[workflow]` settings (FR-3500).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowSettings {
    pub spec_first: SpecFirstMode,
    pub require_tests: bool,
    pub spec_dir: String,
    pub test_command: String,
    pub test_timeout_secs: u64,
    /// Explicit `spec_review` (SPEC-spec-review-gate FR-3700); `None` follows `spec_first`.
    pub spec_review: Option<bool>,
    pub spec_review_timeout_secs: u64,
    pub spec_review_max_rounds: u32,
    /// `grill_interview` (SPEC-grill-interview FR-3915): the mandatory planning
    /// interview; `"off"` restores the pre-interview planning path.
    pub grill_interview: bool,
}

/// Default and minimum `spec_review_timeout_secs` (FR-3700).
pub const SPEC_REVIEW_TIMEOUT_DEFAULT_SECS: u64 = 86_400;
pub const SPEC_REVIEW_TIMEOUT_MIN_SECS: u64 = 60;
pub const SPEC_REVIEW_MAX_ROUNDS_DEFAULT: u32 = 5;
pub const SPEC_REVIEW_MAX_ROUNDS_MAX: u32 = 20;

impl WorkflowSettings {
    /// Whether a human spec review pauses spec-first runs (FR-3700): an explicit
    /// `spec_review` wins, otherwise on exactly when `spec_first = "full"`.
    pub fn spec_review_enabled(&self) -> bool {
        self.spec_review
            .unwrap_or(self.spec_first == SpecFirstMode::Full)
    }
}

impl Default for WorkflowSettings {
    fn default() -> Self {
        Self {
            spec_first: SpecFirstMode::Full,
            require_tests: true,
            spec_dir: "docs/specs".to_owned(),
            test_command: String::new(),
            test_timeout_secs: 1800,
            spec_review: None,
            spec_review_timeout_secs: SPEC_REVIEW_TIMEOUT_DEFAULT_SECS,
            spec_review_max_rounds: SPEC_REVIEW_MAX_ROUNDS_DEFAULT,
            grill_interview: true,
        }
    }
}

fn valid_relative_spec_dir(dir: &str) -> bool {
    let trimmed = dir.trim();
    if trimmed.is_empty() {
        return false;
    }
    let path = Path::new(trimmed);
    path.is_relative()
        && !trimmed.starts_with('/')
        && !trimmed.starts_with('\\')
        && !path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
}

impl BoardSettings {
    pub fn validate(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        for key in self.extra.keys() {
            warnings.push(format!("unknown key '{key}' ignored"));
        }
        if let Some(planner) = &self.planner
            && planner.trim().is_empty()
        {
            warnings.push("planner must not be empty".to_owned());
        }
        if let Some(url) = &self.notify_webhook_url
            && !url.starts_with("http://")
            && !url.starts_with("https://")
        {
            warnings.push("notify_webhook_url must start with http:// or https://".to_owned());
        }
        if self
            .notify_command
            .as_ref()
            .is_some_and(|cmd| cmd.is_empty())
        {
            warnings.push("notify_command must not be empty".to_owned());
        }
        if let Some(events) = &self.notify_events {
            for name in events {
                if !VALID_BOARD_NOTIFY_EVENTS.contains(&name.as_str()) {
                    warnings.push(format!(
                        "notify_events entry '{name}' is not valid (expected {})",
                        VALID_BOARD_NOTIFY_EVENTS.join(", ")
                    ));
                }
            }
        }
        if let Some(warning) = self.waiting_alert_warning() {
            warnings.push(warning);
        }
        warnings
    }

    /// Effective wait before a `waiting_decision` alert. `0` disables the scan (FR-4570).
    pub fn resolved_waiting_alert_minutes(&self) -> u64 {
        match self.waiting_alert_minutes {
            WaitingAlertMinutes::Unset | WaitingAlertMinutes::Invalid => {
                WAITING_ALERT_MINUTES_DEFAULT
            }
            WaitingAlertMinutes::Integer(0) => 0,
            WaitingAlertMinutes::Integer(n) if n < 0 => WAITING_ALERT_MINUTES_DEFAULT,
            WaitingAlertMinutes::Integer(n) => (n as u64).min(WAITING_ALERT_MINUTES_MAX),
        }
    }

    fn waiting_alert_warning(&self) -> Option<String> {
        match self.waiting_alert_minutes {
            WaitingAlertMinutes::Unset => None,
            WaitingAlertMinutes::Integer(n)
                if (0..=WAITING_ALERT_MINUTES_MAX as i64).contains(&n) =>
            {
                None
            }
            WaitingAlertMinutes::Integer(n) if n > WAITING_ALERT_MINUTES_MAX as i64 => {
                Some(format!(
                    "waiting_alert_minutes {n} is above {WAITING_ALERT_MINUTES_MAX}; clamped to {WAITING_ALERT_MINUTES_MAX}"
                ))
            }
            WaitingAlertMinutes::Integer(n) => Some(format!(
                "waiting_alert_minutes {n} is invalid; using {WAITING_ALERT_MINUTES_DEFAULT}"
            )),
            WaitingAlertMinutes::Invalid => Some(format!(
                "waiting_alert_minutes is invalid; using {WAITING_ALERT_MINUTES_DEFAULT}"
            )),
        }
    }

    pub fn planner_agent_and_model(&self) -> (Option<String>, Option<String>) {
        let Some(raw) = self.planner.as_deref() else {
            return (None, None);
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return (None, None);
        }
        if let Some((agent, model)) = trimmed.split_once(':') {
            let agent = agent.trim();
            let model = model.trim();
            let agent = (!agent.is_empty()).then(|| agent.to_owned());
            let model = (!model.is_empty()).then(|| model.to_owned());
            (agent, model)
        } else {
            (Some(trimmed.to_owned()), None)
        }
    }

    pub fn has_notify_target(&self) -> bool {
        self.notify_command
            .as_ref()
            .is_some_and(|cmd| !cmd.is_empty())
            || self.notify_webhook_url.as_deref().is_some_and(|url| {
                let lower = url.trim().to_ascii_lowercase();
                lower.starts_with("http://") || lower.starts_with("https://")
            })
    }

    pub fn allows_event(&self, event: &str) -> bool {
        self.notify_events.as_ref().is_none_or(|allowed| {
            allowed.iter().any(|e| {
                e == event || (event == "spec_review_requested" && e == SPEC_REVIEW_NOTIFY_ALIAS)
            })
        })
    }

    pub fn load_user_only() -> Self {
        Self::load_user_only_with_env(&RuntimeEnv::from_process())
    }

    pub fn load_user_only_with_env(env: &RuntimeEnv) -> Self {
        let Some(user_path) = default_user_config_path_from(env) else {
            return Self::default();
        };
        let Ok(contents) = std::fs::read_to_string(&user_path) else {
            return Self::default();
        };
        toml::from_str::<DmuxToml>(&contents)
            .ok()
            .and_then(|parsed| parsed.board)
            .unwrap_or_default()
    }
}

/// Workspace-local and environment overrides for DmuxAI behavior.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DmuxSettings {
    pub cursor_prewarm: bool,
    pub cursor_prewarm_idle_secs: u64,
    /// `[cursor] protocol` (default legacy stream-json; FR-1410).
    pub cursor_protocol: RunnerProtocol,
    /// `[agents] grok_protocol` (default ACP).
    pub grok_protocol: RunnerProtocol,
    pub routing_default_agent: Option<String>,
    pub routing_cursor_models: Vec<String>,
    pub graph_max_parallel: usize,
    pub graph_max_retries: u32,
    /// `[graph] max_replans` (FR-958), clamped to 0..=10; 0 disables replanning.
    pub graph_max_replans: u32,
    /// `[graph] replan_budget_chars` (FR-958), clamped to 2 000..=200 000.
    pub graph_replan_budget_chars: u32,
    /// `[graph] max_nodes` (FR-958), clamped to 1..=16.
    pub graph_max_nodes: u32,
    /// `[graph] tasks_file` (FR-967). When true, writes
    /// `<workspace>/.dmuxai/tasks/TASKS-<run id>.md` on approval and task status changes.
    pub graph_tasks_file: bool,
    /// `[graph] enforce_read_only_roles` (FR-2900): role-derived turn policy per graph node.
    pub graph_enforce_read_only_roles: bool,
    /// `[graph] dynamic_nodes` (FR-2940): allow running nodes to request dynamic node additions.
    pub graph_dynamic_nodes: bool,
    /// `[graph] dynamic_node_cap` (FR-2940): maximum dynamic nodes per run (0 disables).
    pub graph_dynamic_node_cap: usize,
    /// `[fanout] company_workspace` (FR-2916): skip free runners in fan-out legs.
    pub fanout_company_workspace: bool,
    /// `[fanout] min_free_gb` (FR-2937): minimum free GiB before write fan-out worktrees.
    pub fanout_min_free_gb: u64,
    pub graph_allowed_runners: Option<Vec<String>>,
    pub theme: Theme,
    pub theme_force_color: Option<bool>,
    pub reduced_motion: bool,
    /// `[[agents.custom]]` headless agents (installed into the registry at startup).
    pub custom_agents: Vec<crate::custom_agent::CustomAgentSpec>,
    /// `[agents] builtin_opencode` (default true). `false` hides the built-in
    /// opencode preset (SPEC-first-run FR-811).
    pub builtin_opencode: bool,
    /// `[agents] builtin_grok` (default true). `false` hides the built-in
    /// grok preset (SPEC-grok-runner FR-891).
    pub builtin_grok: bool,
    /// `[agents] max_sessions_per_agent` (FR-4645). Conversations that may run
    /// one agent at the same time. Default 3, clamped to 1..=8.
    pub max_sessions_per_agent: u8,
    /// `[[mcp.servers]]` merged from user and repo configs by name (repo wins).
    pub mcp_servers: Vec<crate::mcp::McpServerSpec>,
    /// `[todo] jira_base_url` (user or repo, repo wins) used to derive links
    /// for to-dos that carry a Jira issue key (FR-564).
    pub todo_jira_base_url: Option<String>,
    /// Resolved `[jira]` settings (SPEC-jira-todos FR-2400); `None` = not configured.
    pub jira: Option<JiraSettings>,
    /// Activity rendering settings (tool calls and model thinking).
    pub ui: UiSettings,
    /// `[ui] default_mode` (`"web"` or `"tui"`), if explicitly configured (FR-2970).
    pub ui_default_mode: Option<DefaultUiMode>,
    /// Validation error for an invalid `[ui] default_mode` value (FR-2970).
    pub ui_default_mode_error: Option<String>,
    /// Web dashboard theme settings from `[web]`.
    pub web_theme: WebThemeSettings,
    /// True when the raw workspace `dmuxai.toml` defines `[[agents.custom]]` (FR-2978).
    pub workspace_defines_custom_agents: bool,
    /// Event delivery settings from `[notify]` (FR-770..FR-772).
    pub notify: NotifySettings,
    /// User-config `[workspace]` settings (FR-870, FR-872).
    pub workspace: WorkspaceSettings,
    /// User-config `[board]` settings (SPEC-decision-board FR-3131).
    pub board: BoardSettings,
    /// Stage → skill mapping (SPEC-stage-skills).
    pub stage_skills: crate::stage_skills::StageSkillSettings,
    /// Problems found while reading dmuxai.toml, shown at startup.
    pub config_warnings: Vec<String>,
    /// Resolved `[memory]` (SPEC-obsidian-memory FR-720); `None` = disabled.
    pub memory: Option<crate::memory::MemoryConfig>,
    /// Raw `[memory]` keys merged per key (workspace wins), resolved in `load`.
    memory_raw: MemoryToml,
    /// Raw `[jira]` keys merged per key (workspace wins), resolved in `load`.
    jira_raw: JiraToml,
    /// Per-runner system prompt configs keyed by normalized runner ID (or "default") (PR-2.5).
    pub runner_prompts: BTreeMap<String, crate::agent_prompt::RunnerPromptConfig>,
    /// Per-runner model profile from `[runners.<id>] model` (FR-1731), keys
    /// lowercased runner ids. `[runners.default] model` is ignored with a warning.
    pub runner_models: BTreeMap<String, String>,
    /// User-config-only `[runners.<id>] enabled` overrides keyed by canonical runner id (FR-3307).
    pub runner_enabled: BTreeMap<String, bool>,
    /// Runner fallback chains and stall policy from `[runners.<id>]`
    /// `fallback`/`stall_*` (SPEC-runner-fallback, FR-2101).
    pub runner_fallback: crate::runner_fallback::FallbackSettings,
    /// Run journal retention configuration from `[runs]` (SPEC-run-journal FR-2565).
    pub runs: crate::run_journal::JournalConfig,
    /// Trusted `[terminal]` settings (SPEC-terminal-sessions FR-2614, FR-2630).
    /// Workspace keys are merged only when the workspace is trusted.
    pub terminal: crate::term::policy::TerminalSettings,
    /// Trusted `[terminal.serial] usbipd_attach` (FR-2614), parsed for
    /// compatibility. dmuxai never runs usbipd from WSL, so it has no effect.
    pub terminal_serial_usbipd_attach: Option<bool>,
    /// User-level `[models] allow_fast` (FR-3003); workspace values are ignored.
    pub models_allow_fast: bool,
    /// User-level `[models] hide_flash` (FR-3921); workspace values are ignored.
    pub models_hide_flash: bool,
    /// Trust status of workspace configuration.
    pub workspace_trust: WorkspaceTrustStatus,
    /// Resolved `[workflow]` settings (SPEC-spec-first-workflow FR-3500).
    pub workflow: WorkflowSettings,
}

/// Convenience alias for [`DmuxSettings`].
pub type Settings = DmuxSettings;

/// Resolved `[jira]` settings (SPEC-jira-todos FR-2400).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JiraSettings {
    /// Absolute Jira Cloud base URL, trailing slash trimmed.
    pub base_url: String,
    pub email: String,
    pub jql: String,
    pub max_results: u32,
    pub token_env: String,
}

const DEFAULT_JIRA_JQL: &str =
    "assignee = currentUser() AND statusCategory != Done ORDER BY updated DESC";
const DEFAULT_JIRA_MAX_RESULTS: u32 = 50;
const DEFAULT_JIRA_TOKEN_ENV: &str = "DMUXAI_JIRA_TOKEN";

#[derive(Debug, Default, Deserialize)]
struct DmuxToml {
    cursor: Option<CursorToml>,
    routing: Option<RoutingToml>,
    graph: Option<GraphToml>,
    fanout: Option<FanoutToml>,
    theme: Option<ThemeToml>,
    agents: Option<AgentsToml>,
    ui: Option<UiToml>,
    web: Option<WebToml>,
    notify: Option<NotifySettings>,
    memory: Option<MemoryToml>,
    mcp: Option<McpToml>,
    todo: Option<TodoToml>,
    jira: Option<JiraToml>,
    workspace: Option<WorkspaceSettings>,
    board: Option<BoardSettings>,
    /// `[plugins]` is user-config only (SPEC-plugins FR-4505).
    plugins: Option<toml::Value>,
    /// `[stages.<stage>]` skill mapping (SPEC-stage-skills FR-1500).
    stages: Option<std::collections::BTreeMap<String, crate::stage_skills::StageToml>>,
    /// `[skills]` sources (SPEC-stage-skills FR-1501).
    skills: Option<crate::stage_skills::SkillsToml>,
    /// Legacy execution modes table (removed); presence triggers a warning.
    modes: Option<LegacyModesToml>,
    /// `[runners.<id>]` prompt configuration (PR-2.5).
    runners: Option<std::collections::BTreeMap<String, crate::agent_prompt::RunnerPromptToml>>,
    /// `[runs]` retention configuration (SPEC-run-journal FR-2565).
    runs: Option<RunsToml>,
    /// `[terminal]` sessions config (SPEC-terminal-sessions FR-2614, FR-2630).
    /// A restricted key: dropped from a workspace config unless it is trusted.
    terminal: Option<TerminalToml>,
    /// `[workflow]` spec-first settings (SPEC-spec-first-workflow FR-3500).
    workflow: Option<WorkflowToml>,
    /// `[models]` (FR-3003): user config only.
    models: Option<ModelsToml>,
}

#[derive(Debug, Default, Deserialize)]
struct ModelsToml {
    allow_fast: Option<bool>,
    hide_flash: Option<bool>,
}

/// Applies the user-level model policy switches once per process (FR-3003, FR-3921); values
/// come only from the user config, not workspace `dmuxai.toml`.
pub fn wire_model_policy_switch(settings: &DmuxSettings) {
    crate::model_policy::set_allow_fast(settings.models_allow_fast);
    crate::model_policy::set_hide_flash(settings.models_hide_flash);
}

#[derive(Debug, Default, Deserialize)]
struct RunsToml {
    retention_days: Option<u32>,
    retention_bytes: Option<u64>,
    max_age_ms: Option<u64>,
    max_total_bytes: Option<u64>,
    capture_diff: Option<bool>,
}

/// `[workflow]` (SPEC-spec-first-workflow FR-3500).
#[derive(Debug, Default, Deserialize)]
struct WorkflowToml {
    spec_first: Option<toml::Value>,
    require_tests: Option<toml::Value>,
    spec_dir: Option<toml::Value>,
    test_command: Option<toml::Value>,
    test_timeout_secs: Option<toml::Value>,
    spec_review: Option<toml::Value>,
    spec_review_timeout_secs: Option<toml::Value>,
    spec_review_max_rounds: Option<toml::Value>,
    grill_interview: Option<toml::Value>,
}

/// `spec_review = "off"` removes a human gate, so a workspace may set it only
/// when trusted (SPEC-spec-review-gate FR-3700).
fn workflow_spec_review_is_off(value: &toml::Value) -> bool {
    matches!(value, toml::Value::String(raw) if raw.trim().eq_ignore_ascii_case("off"))
}

/// `[terminal]` (SPEC-terminal-sessions FR-2614, FR-2630).
#[derive(Debug, Default, Deserialize)]
struct TerminalToml {
    policy: Option<TerminalPolicyToml>,
    serial: Option<TerminalSerialToml>,
}

/// `[terminal.policy]` (SPEC-terminal-sessions FR-2630).
#[derive(Debug, Default, Deserialize)]
struct TerminalPolicyToml {
    allow: Option<Vec<String>>,
    deny: Option<Vec<String>>,
    /// Milliseconds (integer) or a duration string like `"10m"`.
    approve_timeout: Option<toml::Value>,
}

/// `[terminal.serial]` (SPEC-terminal-sessions FR-2614).
#[derive(Debug, Default, Deserialize)]
struct TerminalSerialToml {
    usbipd_busid: Option<String>,
    usbipd_attach: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[allow(dead_code)]
struct LegacyModesToml {
    ask: Option<String>,
    plan: Option<String>,
    implement: Option<String>,
}

const MODES_SECTION_DEPRECATED: &str =
    "[modes] was removed; execution modes are gone — every turn runs in agent mode";

#[derive(Debug, Default, Deserialize)]
struct TodoToml {
    jira_base_url: Option<String>,
}

/// `[jira]` table (SPEC-jira-todos FR-2400).
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
struct JiraToml {
    base_url: Option<String>,
    email: Option<String>,
    jql: Option<String>,
    max_results: Option<i64>,
    token_env: Option<String>,
}

/// `[memory]` (FR-720).
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
struct MemoryToml {
    vault: Option<String>,
    dir: Option<String>,
    project: Option<String>,
    inject: Option<bool>,
    /// FR-4461: user config only. A workspace value is dropped before merge.
    trusted_requesters: Option<Vec<String>>,
}

#[derive(Debug, Default, Deserialize)]
struct UiToml {
    show_tools: Option<crate::activity::ShowTools>,
    show_thinking: Option<crate::activity::ShowThinking>,
    default_mode: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct WebToml {
    theme: Option<String>,
    accent: Option<String>,
    require_token: Option<bool>,
    trust_wsl_host: Option<bool>,
    max_workspaces: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
struct AgentsToml {
    /// `None` when the table has no `[[agents.custom]]`, so a `[agents]` table
    /// that only sets `builtin_opencode` or `builtin_grok` keeps the other
    /// config's agents.
    custom: Option<Vec<crate::custom_agent::CustomAgentSpec>>,
    builtin_opencode: Option<bool>,
    builtin_grok: Option<bool>,
    grok_protocol: Option<String>,
    opencode_protocol: Option<String>,
    /// Integer, or a non-integer [`toml::Value`] so a string is a config error
    /// instead of an unknown key or a whole-file parse failure (FR-4645).
    max_sessions_per_agent: Option<toml::Value>,
}

/// Default cap of conversations that may run one agent at once (OQ-4641).
pub const MAX_SESSIONS_PER_AGENT_DEFAULT: u8 = 3;
const MAX_SESSIONS_PER_AGENT_MIN: u8 = 1;
const MAX_SESSIONS_PER_AGENT_MAX: u8 = 8;

/// Parses `[agents] max_sessions_per_agent` (FR-4645, OQ-4641). Integers outside
/// 1..=8 are clamped; the `Ok` warning is the one-line config notice. Anything
/// else is a config error and does not change the previous value.
fn parse_max_sessions_per_agent(value: &toml::Value) -> Result<(u8, Option<String>), String> {
    let Some(raw) = value.as_integer() else {
        return Err(format!(
            "[agents] max_sessions_per_agent: expected an integer, got {value}"
        ));
    };
    let clamped = raw.clamp(
        i64::from(MAX_SESSIONS_PER_AGENT_MIN),
        i64::from(MAX_SESSIONS_PER_AGENT_MAX),
    ) as u8;
    let warning = (raw < i64::from(MAX_SESSIONS_PER_AGENT_MIN)
        || raw > i64::from(MAX_SESSIONS_PER_AGENT_MAX))
    .then(|| format!("[agents] max_sessions_per_agent = {raw} is outside 1..8; using {clamped}"));
    Ok((clamped, warning))
}

#[derive(Debug, Default, Deserialize)]
struct McpToml {
    #[serde(default)]
    servers: Vec<crate::mcp::McpServerSpec>,
}

#[derive(Debug, Default, Deserialize)]
struct FanoutToml {
    company_workspace: Option<bool>,
    min_free_gb: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
struct GraphToml {
    enabled: Option<bool>,
    max_parallel: Option<usize>,
    max_retries: Option<u32>,
    max_replans: Option<u32>,
    replan_budget_chars: Option<u32>,
    max_nodes: Option<u32>,
    tasks_file: Option<bool>,
    enforce_read_only_roles: Option<bool>,
    allowed_runners: Option<Vec<String>>,
    dynamic_nodes: Option<bool>,
    dynamic_node_cap: Option<usize>,
}

/// Warning emitted once per settings load when `[graph] enabled` is present (FR-931).
const GRAPH_ENABLED_DEPRECATED: &str =
    "[graph] enabled is deprecated: graph engineering is always on; remove the key";

/// Defaults for the FR-958 replan caps.
const DEFAULT_GRAPH_MAX_REPLANS: u32 = 3;
const DEFAULT_GRAPH_REPLAN_BUDGET_CHARS: u32 = 24_000;
const DEFAULT_GRAPH_MAX_NODES: u32 = 12;
pub const DEFAULT_GRAPH_DYNAMIC_NODE_CAP: usize = 3;

/// Validates a `[graph]` replan cap (FR-958): a value inside `range` is used;
/// an out-of-range value falls back to `default` with a config warning.
fn clamp_replan_limit(
    value: u32,
    range: std::ops::RangeInclusive<u32>,
    default: u32,
    key: &str,
) -> Result<u32, String> {
    if range.contains(&value) {
        return Ok(value);
    }
    Err(format!(
        "[graph] {key} = {value} is out of range {}..={}; using {default}",
        range.start(),
        range.end()
    ))
}

#[derive(Debug, Default, Deserialize)]
struct CursorToml {
    prewarm: Option<bool>,
    prewarm_idle_secs: Option<u64>,
    protocol: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct RoutingToml {
    default_agent: Option<String>,
    cursor_models: Option<Vec<String>>,
}

impl DmuxSettings {
    pub fn load(workspace: &Path) -> Self {
        Self::load_with_env(workspace, &RuntimeEnv::from_process())
    }

    pub fn load_with_env(workspace: &Path, env: &RuntimeEnv) -> Self {
        let user_config_path = default_user_config_path_from(env);
        let exe = std::env::current_exe().ok();
        Self::load_with_runners_and_env(
            workspace,
            user_config_path.as_deref(),
            exe.as_deref(),
            find_opencode_bin_from(env),
            find_grok_bin_from(env),
            env,
        )
    }

    pub fn load_with_user_config(workspace: &Path, user_config_path: Option<&Path>) -> Self {
        Self::load_with_user_config_and_env(
            workspace,
            user_config_path,
            &RuntimeEnv::from_process(),
        )
    }

    pub fn load_with_user_config_and_env(
        workspace: &Path,
        user_config_path: Option<&Path>,
        env: &RuntimeEnv,
    ) -> Self {
        let exe = std::env::current_exe().ok();
        Self::load_with_runners_and_env(
            workspace,
            user_config_path,
            exe.as_deref(),
            find_opencode_bin_from(env),
            find_grok_bin_from(env),
            env,
        )
    }

    /// Like [`Self::load_with_user_config`] with the DmuxAI executable injected
    /// for the built-in `dmuxai-memory` entry (FR-733), so tests are deterministic.
    /// The opencode and grok executables are looked up in the environment.
    #[allow(dead_code)]
    pub(crate) fn load_with_exe(
        workspace: &Path,
        user_config_path: Option<&Path>,
        exe: Option<&Path>,
    ) -> Self {
        Self::load_with_runners_and_env(
            workspace,
            user_config_path,
            exe,
            find_opencode_bin(),
            find_grok_bin(),
            &RuntimeEnv::from_process(),
        )
    }

    /// Loads settings with the opencode executable injected (`None` = not
    /// installed) and no grok executable, so preset decisions stay deterministic
    /// in tests that predate the grok runner (FR-810).
    ///
    /// Production loading goes through [`Self::load_with_exe`]. This entry point
    /// is for tests, so the non-test build allows it to look unused.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn load_with_opencode(
        workspace: &Path,
        user_config_path: Option<&Path>,
        exe: Option<&Path>,
        opencode_bin: Option<PathBuf>,
    ) -> Self {
        Self::load_with_opencode_and_env(
            workspace,
            user_config_path,
            exe,
            opencode_bin,
            &RuntimeEnv::from_process(),
        )
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn load_with_opencode_and_env(
        workspace: &Path,
        user_config_path: Option<&Path>,
        exe: Option<&Path>,
        opencode_bin: Option<PathBuf>,
        env: &RuntimeEnv,
    ) -> Self {
        Self::load_with_runners_and_env(workspace, user_config_path, exe, opencode_bin, None, env)
    }

    /// Loads settings with both runner executables injected (`None` = not
    /// installed), so preset registration is deterministic in tests (FR-810, FR-890).
    #[allow(dead_code)]
    pub(crate) fn load_with_runners(
        workspace: &Path,
        user_config_path: Option<&Path>,
        exe: Option<&Path>,
        opencode_bin: Option<PathBuf>,
        grok_bin: Option<PathBuf>,
    ) -> Self {
        Self::load_with_runners_and_env(
            workspace,
            user_config_path,
            exe,
            opencode_bin,
            grok_bin,
            &RuntimeEnv::from_process(),
        )
    }

    pub(crate) fn load_with_runners_and_env(
        workspace: &Path,
        user_config_path: Option<&Path>,
        _exe: Option<&Path>,
        opencode_bin: Option<PathBuf>,
        grok_bin: Option<PathBuf>,
        env: &RuntimeEnv,
    ) -> Self {
        let mut settings = Self::default();

        let mut configs: Vec<DmuxToml> = Vec::new();
        let mut user_runners = None;
        let mut user_fallback_tables: Option<
            BTreeMap<String, crate::runner_fallback::RunnerFallbackToml>,
        > = None;
        let mut user_enabled: BTreeMap<String, bool> = BTreeMap::new();
        if let Some(user_path) = user_config_path
            && let Ok(contents) = std::fs::read_to_string(user_path)
        {
            match toml::from_str::<DmuxToml>(&contents) {
                Ok(mut parsed) => {
                    if let Some(ws) = parsed.workspace.take() {
                        settings.workspace = ws;
                    }
                    if let Some(board) = parsed.board.take() {
                        for warning in board.validate() {
                            settings.config_warnings.push(format!("board: {warning}"));
                        }
                        settings.board = board;
                    }
                    if let Some(models) = parsed.models.take() {
                        if let Some(allow_fast) = models.allow_fast {
                            settings.models_allow_fast = allow_fast;
                        }
                        if let Some(hide_flash) = models.hide_flash {
                            settings.models_hide_flash = hide_flash;
                        }
                    }
                    if let Some(runners) = parsed.runners.take() {
                        let base_dir = match user_path.parent() {
                            Some(p) if !p.as_os_str().is_empty() => p,
                            _ => Path::new("."),
                        };
                        let (parsed_map, fallback_map, enabled_map) = parse_runners_tables(
                            runners,
                            "user",
                            base_dir,
                            &mut settings.config_warnings,
                        );
                        user_runners = Some(parsed_map);
                        user_fallback_tables = Some(fallback_map);
                        user_enabled = enabled_map;
                    }
                    configs.push(parsed);
                }
                Err(error) => settings.config_warnings.push(format!(
                    "user config {} ignored: {error}",
                    user_path.display()
                )),
            }
        }

        let config_path = workspace.join("dmuxai.toml");
        let mut workspace_runners = None;
        let mut workspace_fallback_tables: Option<
            BTreeMap<String, crate::runner_fallback::RunnerFallbackToml>,
        > = None;
        if let Ok(contents) = std::fs::read_to_string(&config_path) {
            match toml::from_str::<DmuxToml>(&contents) {
                Ok(mut parsed) => {
                    // FR-2978: record whether the raw repo config defines `[[agents.custom]]`
                    // before trust stripping so untrusted or client-trusted repos still fall
                    // back to a separate dashboard instead of attaching in-process.
                    if parsed
                        .agents
                        .as_ref()
                        .and_then(|agents| agents.custom.as_ref())
                        .is_some_and(|custom| !custom.is_empty())
                    {
                        settings.workspace_defines_custom_agents = true;
                    }
                    if parsed.board.take().is_some() {
                        settings.config_warnings.push(
                            "[board] in workspace dmuxai.toml is ignored (user config only)"
                                .to_owned(),
                        );
                    }
                    // FR-4461: the write-lane allowlist is user config only.
                    if let Some(memory) = parsed.memory.as_mut()
                        && memory.trusted_requesters.take().is_some()
                    {
                        settings.config_warnings.push(
                            "[memory] trusted_requesters in workspace dmuxai.toml is ignored (user config only)"
                                .to_owned(),
                        );
                    }
                    if parsed.plugins.take().is_some() {
                        settings.config_warnings.push(
                            "[plugins] in workspace dmuxai.toml is ignored (user config only)"
                                .to_owned(),
                        );
                    }
                    if parsed.models.is_some() {
                        settings
                            .config_warnings
                            .push("[models] is only valid in the user config; ignored".to_owned());
                        parsed.models = None;
                    }
                    // FR-3870 (#356): `[web]` security and host-limit keys are user-config-only;
                    // workspace `dmuxai.toml` may still set visual keys (`theme`, `accent`).
                    if let Some(web) = parsed.web.as_mut() {
                        if web.require_token.take().is_some() {
                            settings.config_warnings.push(
                                "[web] require_token in workspace dmuxai.toml is ignored (user config only)"
                                    .to_owned(),
                            );
                        }
                        if web.trust_wsl_host.take().is_some() {
                            settings.config_warnings.push(
                                "[web] trust_wsl_host in workspace dmuxai.toml is ignored (user config only)"
                                    .to_owned(),
                            );
                        }
                        if web.max_workspaces.take().is_some() {
                            settings.config_warnings.push(
                                "[web] max_workspaces in workspace dmuxai.toml is ignored (user config only)"
                                    .to_owned(),
                            );
                        }
                    }
                    let sha256 = content_hash(contents.as_bytes());
                    let restricted = restricted_workspace_keys_with_user(
                        &parsed,
                        workspace,
                        user_config_path,
                        env,
                    );
                    if restricted.is_empty() {
                        settings.workspace_trust = WorkspaceTrustStatus::NotNeeded;
                    } else {
                        let store = TrustStore::load(env);
                        if let Some(warning) = store.corrupt_warning() {
                            settings.config_warnings.push(warning.to_owned());
                        }
                        match decide(env, workspace, &sha256) {
                            TrustDecision::Trusted(source) => {
                                settings.workspace_trust = WorkspaceTrustStatus::Trusted(source);
                            }
                            TrustDecision::Untrusted => {
                                strip_restricted_workspace_keys_with_user(
                                    &mut parsed,
                                    workspace,
                                    user_config_path,
                                    env,
                                );
                                if let Some(skills) = &mut parsed.skills {
                                    for source in skills.sources.values_mut() {
                                        source.from_workspace = true;
                                    }
                                }
                                settings.stage_skills.confine_to =
                                    std::fs::canonicalize(workspace).ok().or_else(|| {
                                        if workspace.is_absolute() {
                                            Some(workspace.to_path_buf())
                                        } else {
                                            std::env::current_dir().ok().map(|d| d.join(workspace))
                                        }
                                    });
                                settings.config_warnings.push(format!(
                                    "workspace dmuxai.toml is not trusted; ignored: {}. Review it, then run `dmuxai trust` (or set DMUXAI_TRUST_WORKSPACE_CONFIG=1 for one run)",
                                    restricted.join(", ")
                                ));
                                settings.workspace_trust = WorkspaceTrustStatus::Untrusted {
                                    sha256,
                                    ignored: restricted.clone(),
                                };
                            }
                        }
                    }

                    if let Some(runners) = parsed.runners.take() {
                        let (parsed_map, fallback_map, _ignored_ws_enabled) = parse_runners_tables(
                            runners,
                            "workspace",
                            workspace,
                            &mut settings.config_warnings,
                        );
                        workspace_runners = Some(parsed_map);
                        workspace_fallback_tables = Some(fallback_map);
                    }
                    configs.push(parsed);
                }
                Err(error) => {
                    settings
                        .config_warnings
                        .push(format!("dmuxai.toml ignored: {error}"));
                }
            }
        }

        settings.runner_prompts =
            crate::agent_prompt::merge_runner_prompts(user_runners, workspace_runners);
        settings.runner_models = BTreeMap::new();
        settings.runner_enabled = user_enabled;

        // FR-810/FR-811 and FR-890/FR-891: a built-in preset is registered only
        // when its flag is not false, no config names that agent, and the
        // executable exists. This is decided before `allowed_runners` is
        // validated, so `allowed_runners = ["opencode"]` or `["grok"]` is accepted.
        // The last config's flag wins. A custom name in either file blocks the
        // preset even when the winning custom list no longer contains it.
        let agents = || configs.iter().filter_map(|parsed| parsed.agents.as_ref());
        settings.builtin_opencode = agents()
            .filter_map(|agents| agents.builtin_opencode)
            .next_back()
            .unwrap_or(true);
        settings.builtin_grok = agents()
            .filter_map(|agents| agents.builtin_grok)
            .next_back()
            .unwrap_or(true);
        let names_opencode = agents()
            .flat_map(|agents| agents.custom.iter().flatten())
            .any(|spec| spec.name.eq_ignore_ascii_case("opencode"));
        let names_grok = agents()
            .flat_map(|agents| agents.custom.iter().flatten())
            .any(|spec| spec.name.eq_ignore_ascii_case("grok"));
        let explicit_opencode = env
            .opencode_bin
            .clone()
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        let opencode_preset_bin = if settings.builtin_opencode && !names_opencode {
            opencode_bin.or(explicit_opencode)
        } else {
            None
        };
        let grok_preset_bin = grok_bin.filter(|_| settings.builtin_grok && !names_grok);

        // Custom agent names seen in *either* config, so an id defined only in
        // the user config is not reported as unknown after the workspace config
        // replaces `[[agents.custom]]`. Pending presets are known too.
        let mut known_custom: Vec<String> = Vec::new();
        let mut pending_presets: Vec<&str> = Vec::new();
        if opencode_preset_bin.is_some() {
            known_custom.push("opencode".to_owned());
            pending_presets.push("opencode");
        }
        if grok_preset_bin.is_some() {
            known_custom.push("grok".to_owned());
            pending_presets.push("grok");
        }
        for parsed in configs {
            settings.apply_toml(parsed, &mut known_custom, &pending_presets);
        }
        let skill_warnings = settings.stage_skills.warnings();
        settings.config_warnings.extend(skill_warnings);
        // Appended last so existing custom agent indices do not move.
        // Opencode stays before grok.
        if let Some(program) = opencode_preset_bin
            && !settings
                .custom_agents
                .iter()
                .any(|spec| spec.name.eq_ignore_ascii_case("opencode"))
        {
            settings
                .custom_agents
                .push(crate::custom_agent::opencode_preset(
                    &program.to_string_lossy(),
                ));
        }
        if let Some(program) = grok_preset_bin
            && !settings
                .custom_agents
                .iter()
                .any(|spec| spec.name.eq_ignore_ascii_case("grok"))
        {
            settings
                .custom_agents
                .push(crate::custom_agent::grok_preset(&program.to_string_lossy()));
        }

        // SPEC-runner-fallback (FR-2101): build fallback settings now that
        // custom agents are known, so the validate closure can resolve them.
        {
            let custom_agents = &settings.custom_agents;
            let validate = |target: &crate::runner_fallback::FallbackTarget| -> Result<(), String> {
                let runner = target.runner.as_str();
                let is_builtin = matches!(
                    runner,
                    crate::runner_id::CURSOR_RUNNER_ID | "agy" | "codex" | "opencode" | "grok"
                );
                let custom_spec = custom_agents
                    .iter()
                    .find(|spec| spec.name.eq_ignore_ascii_case(runner));
                if is_builtin {
                    if let Some(model) = &target.model {
                        crate::model_policy::validate_model_for_runner(runner, model)
                    } else {
                        Ok(())
                    }
                } else if let Some(spec) = custom_spec {
                    if let Some(model) = &target.model {
                        crate::custom_agent::validate_custom_model(spec, model)
                    } else {
                        Ok(())
                    }
                } else {
                    Err(format!("unknown runner '{}'", runner))
                }
            };
            let user_tables = user_fallback_tables.unwrap_or_default();
            let ws_tables = workspace_fallback_tables.unwrap_or_default();
            let user_settings = crate::runner_fallback::FallbackSettings::from_tables(
                &user_tables,
                &validate,
                &mut settings.config_warnings,
            );
            let ws_settings = crate::runner_fallback::FallbackSettings::from_tables(
                &ws_tables,
                &validate,
                &mut settings.config_warnings,
            );
            settings.runner_fallback =
                crate::runner_fallback::FallbackSettings::merge(user_settings, ws_settings);
        }

        // FR-1731: validate per-runner model profiles now that custom agents
        // are known. Built-in runner ids use validate_model_for_runner; custom
        // agent ids use validate_custom_model; anything else is dropped.
        let runner_ids: Vec<String> = settings.runner_prompts.keys().cloned().collect();
        for id in runner_ids {
            let Some(cfg) = settings.runner_prompts.get(&id) else {
                continue;
            };
            let Some(model) = cfg.model.clone() else {
                continue;
            };
            let trimmed = model.trim();
            if trimmed.is_empty() {
                if let Some(cfg) = settings.runner_prompts.get_mut(&id) {
                    cfg.model = None;
                }
                continue;
            }
            let is_builtin = matches!(
                id.as_str(),
                crate::runner_id::CURSOR_RUNNER_ID | "agy" | "codex" | "opencode" | "grok"
            );
            let custom_spec = settings
                .custom_agents
                .iter()
                .find(|spec| spec.name.eq_ignore_ascii_case(&id));
            if is_builtin {
                match crate::model_policy::validate_model_for_runner(&id, trimmed) {
                    Ok(()) => {
                        settings
                            .runner_models
                            .insert(id.clone(), trimmed.to_owned());
                    }
                    Err(err) => {
                        settings.config_warnings.push(format!(
                            "[runners.{id}] model '{trimmed}' is not allowed: {err}"
                        ));
                        if let Some(cfg) = settings.runner_prompts.get_mut(&id) {
                            cfg.model = None;
                        }
                    }
                }
            } else if let Some(spec) = custom_spec {
                match crate::custom_agent::validate_custom_model(spec, trimmed) {
                    Ok(()) => {
                        settings
                            .runner_models
                            .insert(id.clone(), trimmed.to_owned());
                    }
                    Err(err) => {
                        settings.config_warnings.push(format!(
                            "[runners.{id}] model '{trimmed}' is not allowed: {err}"
                        ));
                        if let Some(cfg) = settings.runner_prompts.get_mut(&id) {
                            cfg.model = None;
                        }
                    }
                }
            } else {
                settings.config_warnings.push(format!(
                    "[runners.{id}] model '{trimmed}' ignored: unknown runner '{id}'"
                ));
                if let Some(cfg) = settings.runner_prompts.get_mut(&id) {
                    cfg.model = None;
                }
            }
        }

        let mut known: Vec<&str> = vec![crate::runner_id::CURSOR_RUNNER_ID, "agy", "codex"];
        known.extend(known_custom.iter().map(String::as_str));
        let unknown = settings.theme.unknown_agent_ids(&known);
        drop(known);
        // Actually drop the offending entries so the "ignored" warning is true.
        settings
            .theme
            .agents
            .retain(|id, _| !unknown.iter().any(|u| u == id));
        for id in unknown {
            settings
                .config_warnings
                .push(format!("[theme.agents] unknown agent id '{id}' ignored"));
        }

        settings.resolve_memory(workspace, env);
        settings.resolve_jira();
        if env
            .reduced_motion
            .as_ref()
            .map(|v| {
                matches!(
                    v.to_string_lossy().trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            })
            .unwrap_or(false)
        {
            settings.reduced_motion = true;
            settings.theme.reduced_motion = true;
        }
        if matches!(
            std::env::var("DMUXAI_WEB_REQUIRE_TOKEN").ok().as_deref(),
            Some("1")
        ) {
            settings.web_theme.require_token = true;
        }
        settings.apply_routing_default_agent_env(
            std::env::var(ROUTING_DEFAULT_AGENT_ENV).ok().as_deref(),
        );
        settings.dedupe_warnings();
        settings
    }

    /// Env override for `[routing] default_agent` (SPEC-dashboard-agent-pick FR-4313).
    pub(crate) fn apply_routing_default_agent_env(&mut self, raw: Option<&str>) {
        if let Some(val) = raw {
            let canon = crate::runner_id::canonical_runner_id(val);
            if !canon.is_empty() {
                self.routing_default_agent = Some(canon);
            }
        }
    }

    /// SPEC-jira-todos FR-2400: merge one `[jira]` table, validating each key.
    fn merge_jira(&mut self, jira: JiraToml) {
        if let Some(base) = jira.base_url {
            match normalize_jira_config_base_url(&base) {
                Ok(normalized) => self.jira_raw.base_url = Some(normalized),
                Err(message) => self
                    .config_warnings
                    .push(format!("[jira] base_url ignored: {message}")),
            }
        }
        if let Some(email) = jira.email {
            match normalize_jira_email(&email) {
                Some(normalized) => self.jira_raw.email = Some(normalized),
                None => self
                    .config_warnings
                    .push("[jira] email ignored: must be a valid email address".to_owned()),
            }
        }
        if let Some(jql) = jira.jql {
            let trimmed = jql.trim();
            if !trimmed.is_empty() {
                self.jira_raw.jql = Some(trimmed.to_owned());
            }
        }
        if let Some(max_results) = jira.max_results {
            self.jira_raw.max_results = Some(max_results.clamp(1, 100));
        }
        if let Some(token_env) = jira.token_env {
            let trimmed = token_env.trim();
            if is_valid_env_name(trimmed) {
                self.jira_raw.token_env = Some(trimmed.to_owned());
            } else {
                self.config_warnings.push(format!(
                    "[jira] token_env ignored: must match [A-Z_][A-Z0-9_]*; using {DEFAULT_JIRA_TOKEN_ENV}"
                ));
                self.jira_raw.token_env = Some(DEFAULT_JIRA_TOKEN_ENV.to_owned());
            }
        }
    }

    /// SPEC-jira-todos FR-2400: build [`JiraSettings`] once every `[jira]` table
    /// has been merged. Configured requires a valid base URL and email.
    fn resolve_jira(&mut self) {
        let raw = std::mem::take(&mut self.jira_raw);
        let (Some(base_url), Some(email)) = (raw.base_url, raw.email) else {
            self.jira = None;
            return;
        };
        self.jira = Some(JiraSettings {
            base_url,
            email,
            jql: raw.jql.unwrap_or_else(|| DEFAULT_JIRA_JQL.to_owned()),
            max_results: raw.max_results.unwrap_or(DEFAULT_JIRA_MAX_RESULTS.into()) as u32,
            token_env: raw
                .token_env
                .unwrap_or_else(|| DEFAULT_JIRA_TOKEN_ENV.to_owned()),
        });
    }

    /// FR-4461: keep requester labels, drop anything else with a warning.
    fn normalize_trusted_requesters(&mut self, list: Option<Vec<String>>) -> Vec<String> {
        let mut trusted = Vec::new();
        for label in list.unwrap_or_default() {
            let trimmed = label.trim();
            let valid = crate::run_journal::valid_requester(trimmed)
                && trimmed != crate::run_journal::RESERVED_REQUESTER;
            if !valid {
                self.config_warnings.push(format!(
                    "[memory] trusted_requesters entry \"{trimmed}\" ignored: not a valid requester label"
                ));
            } else if !trusted.iter().any(|existing| existing == trimmed) {
                trusted.push(trimmed.to_owned());
            }
        }
        trusted
    }

    /// FR-720: turn the merged `[memory]` keys into a [`MemoryConfig`].
    fn resolve_memory(&mut self, workspace: &Path, env: &RuntimeEnv) {
        let mut raw = std::mem::take(&mut self.memory_raw);
        let trusted_requesters = self.normalize_trusted_requesters(raw.trusted_requesters.take());
        let Some(vault) = raw
            .vault
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            self.memory = None;
            return;
        };
        // A relative vault is relative to the workspace, not the process cwd.
        let vault_path = expand_home_from(vault, env);
        let vault_path = if vault_path.is_relative() {
            workspace.join(vault_path)
        } else {
            vault_path
        };
        let (root, dir) = match crate::memory::resolve_root(&vault_path, raw.dir.as_deref()) {
            Ok(resolved) => resolved,
            Err(message) => {
                let message = if vault_path.is_dir() {
                    format!("[memory] {message}; memory disabled")
                } else {
                    format!(
                        "[memory] vault = \"{vault}\" is not an existing directory; memory disabled"
                    )
                };
                self.config_warnings.push(message);
                self.memory = None;
                return;
            }
        };
        let canonical_workspace = std::fs::canonicalize(workspace).ok();
        let lexically_inside = vault_path.starts_with(workspace)
            || canonical_workspace
                .as_ref()
                .is_some_and(|canonical| vault_path.starts_with(canonical));
        if lexically_inside {
            let outside_workspace = |path: &Path| {
                let Ok(canonical) = std::fs::canonicalize(path) else {
                    return true;
                };
                canonical_workspace
                    .as_ref()
                    .is_none_or(|workspace| !canonical.starts_with(workspace))
            };
            if outside_workspace(&vault_path) || (root.exists() && outside_workspace(&root)) {
                self.config_warnings.push(
                    "[memory] vault resolves outside the workspace; memory disabled".to_owned(),
                );
                self.memory = None;
                return;
            }
        }
        let project = match raw.project.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(name) if crate::memory::is_valid_name(name) => Some(name.to_owned()),
            Some(name) => {
                self.config_warnings.push(format!(
                    "[memory] project = \"{name}\" must match [a-z0-9][a-z0-9_-]{{0,47}}; using the workspace name"
                ));
                None
            }
        };
        self.memory = Some(crate::memory::MemoryConfig {
            root,
            dir,
            project,
            inject: raw.inject.unwrap_or(true),
            trusted_requesters,
        });
    }

    /// Drop repeated warnings while preserving first-seen order.
    fn dedupe_warnings(&mut self) {
        for warning in &mut self.config_warnings {
            let escaped = crate::workspace_trust::escape_control(warning);
            *warning = escaped;
        }
        let mut seen = std::collections::HashSet::new();
        self.config_warnings.retain(|w| seen.insert(w.clone()));
    }

    fn apply_toml(
        &mut self,
        parsed: DmuxToml,
        known_custom: &mut Vec<String>,
        pending_presets: &[&str],
    ) {
        if parsed.modes.is_some() {
            self.config_warnings
                .push(MODES_SECTION_DEPRECATED.to_owned());
        }
        self.stage_skills.merge(parsed.stages, parsed.skills);
        if let Some(memory) = parsed.memory {
            if memory.vault.is_some() {
                self.memory_raw.vault = memory.vault;
            }
            if memory.dir.is_some() {
                self.memory_raw.dir = memory.dir;
            }
            if memory.project.is_some() {
                self.memory_raw.project = memory.project;
            }
            if memory.inject.is_some() {
                self.memory_raw.inject = memory.inject;
            }
            if memory.trusted_requesters.is_some() {
                self.memory_raw.trusted_requesters = memory.trusted_requesters;
            }
        }
        if let Some(agents) = parsed.agents {
            if let Some(custom) = agents.custom {
                for spec in &custom {
                    known_custom.push(spec.name.clone());
                    if spec.output == Some(CustomAgentOutput::Text) && spec.has_jsonl_path_fields()
                    {
                        self.config_warnings.push(format!(
                            "[custom agent] {}: output = \"text\" is set but JSON-path fields are configured; set output = \"jsonl\" to use them",
                            spec.name
                        ));
                    }
                    if spec.uses_deprecated_mcp_config() {
                        self.config_warnings.push(format!(
                            "agents.custom \"{}\": {{mcp_config}} is deprecated and ignored; DmuxAI no longer passes MCP servers to agents (configure MCP in the agent itself)",
                            spec.name
                        ));
                    }
                }
                self.custom_agents = custom;
            }
            if let Some(protocol) = agents.grok_protocol {
                match RunnerProtocol::parse_config(&protocol) {
                    Some(value) => self.grok_protocol = value,
                    None => self.config_warnings.push(format!(
                        "[agents] grok_protocol ignored: expected acp or legacy, got {protocol:?}"
                    )),
                }
            }
            if agents.opencode_protocol.is_some() {
                // FR-1418: opencode stays on the headless `opencode run` path.
                self.config_warnings.push(
                    "[agents] opencode_protocol ignored: opencode runs headless (`opencode run`)"
                        .to_owned(),
                );
            }
            if let Some(value) = agents.max_sessions_per_agent {
                match parse_max_sessions_per_agent(&value) {
                    Ok((limit, warning)) => {
                        self.max_sessions_per_agent = limit;
                        if let Some(warning) = warning {
                            self.config_warnings.push(warning);
                        }
                    }
                    Err(message) => self.config_warnings.push(message),
                }
            }
        }
        if let Some(mcp) = parsed.mcp {
            self.merge_mcp_servers(mcp.servers);
        }
        if let Some(todo) = parsed.todo
            && let Some(base) = todo.jira_base_url
        {
            match normalize_jira_base_url(&base) {
                Ok(normalized) => self.todo_jira_base_url = Some(normalized),
                Err(message) => self
                    .config_warnings
                    .push(format!("[todo] jira_base_url ignored: {message}")),
            }
        }
        if let Some(jira) = parsed.jira {
            self.merge_jira(jira);
        }
        if let Some(runs) = parsed.runs {
            if let Some(days) = runs.retention_days {
                self.runs.max_age_ms = (days as u64) * 86_400 * 1000;
            } else if let Some(ms) = runs.max_age_ms {
                self.runs.max_age_ms = ms;
            }
            if let Some(bytes) = runs.retention_bytes.or(runs.max_total_bytes) {
                self.runs.max_total_bytes = bytes;
            }
            if let Some(capture) = runs.capture_diff {
                self.runs.capture_diff = capture;
            }
        }
        if let Some(terminal) = parsed.terminal {
            self.merge_terminal(terminal);
        }
        if let Some(workflow) = parsed.workflow {
            self.merge_workflow(workflow);
        }
        if let Some(cursor) = parsed.cursor {
            if let Some(prewarm) = cursor.prewarm {
                self.cursor_prewarm = prewarm;
            }
            if let Some(idle) = cursor.prewarm_idle_secs {
                self.cursor_prewarm_idle_secs = idle;
            }
            if let Some(protocol) = cursor.protocol {
                match RunnerProtocol::parse_config(&protocol) {
                    Some(value) => self.cursor_protocol = value,
                    None => self.config_warnings.push(format!(
                        "[cursor] protocol ignored: expected acp or legacy, got {protocol:?}"
                    )),
                }
            }
        }
        if let Some(routing) = parsed.routing {
            if let Some(default_agent) = routing.default_agent {
                let canon = crate::runner_id::canonical_runner_id(&default_agent);
                if !canon.is_empty() {
                    self.routing_default_agent = Some(canon);
                }
            }
            if let Some(cursor_models) = routing.cursor_models {
                self.routing_cursor_models = cursor_models;
            }
        }
        if let Some(theme) = &parsed.theme {
            self.theme
                .apply_toml_with_warnings(theme, &mut self.config_warnings);
            if let Some(force_color) = theme.force_color {
                self.theme_force_color = Some(force_color);
            }
            if let Some(rm) = theme.reduced_motion {
                self.reduced_motion = rm;
            }
        }
        if let Some(graph) = parsed.graph {
            if graph.enabled.is_some() {
                self.config_warnings
                    .push(GRAPH_ENABLED_DEPRECATED.to_owned());
            }
            if let Some(max_parallel) = graph.max_parallel {
                self.graph_max_parallel = max_parallel;
            }
            if let Some(max_retries) = graph.max_retries {
                self.graph_max_retries = max_retries;
            }
            if let Some(max_replans) = graph.max_replans {
                match clamp_replan_limit(
                    max_replans,
                    0..=10,
                    DEFAULT_GRAPH_MAX_REPLANS,
                    "max_replans",
                ) {
                    Ok(value) => self.graph_max_replans = value,
                    Err(warning) => self.config_warnings.push(warning),
                }
            }
            if let Some(budget) = graph.replan_budget_chars {
                match clamp_replan_limit(
                    budget,
                    2_000..=200_000,
                    DEFAULT_GRAPH_REPLAN_BUDGET_CHARS,
                    "replan_budget_chars",
                ) {
                    Ok(value) => self.graph_replan_budget_chars = value,
                    Err(warning) => self.config_warnings.push(warning),
                }
            }
            if let Some(max_nodes) = graph.max_nodes {
                match clamp_replan_limit(max_nodes, 1..=16, DEFAULT_GRAPH_MAX_NODES, "max_nodes") {
                    Ok(value) => self.graph_max_nodes = value,
                    Err(warning) => self.config_warnings.push(warning),
                }
            }
            if let Some(tasks_file) = graph.tasks_file {
                self.graph_tasks_file = tasks_file;
            }
            if let Some(enforce) = graph.enforce_read_only_roles {
                self.graph_enforce_read_only_roles = enforce;
            }
            if let Some(dynamic_nodes) = graph.dynamic_nodes {
                self.graph_dynamic_nodes = dynamic_nodes;
            }
            if let Some(dynamic_node_cap) = graph.dynamic_node_cap {
                self.graph_dynamic_node_cap = dynamic_node_cap;
            }
            if let Some(runners) = graph.allowed_runners {
                let mut valid = Vec::new();
                for runner in runners {
                    let lower = crate::runner_id::canonical_runner_id(&runner);
                    if lower.is_empty() {
                        continue;
                    }
                    if matches!(
                        lower.as_str(),
                        "agy" | "codex" | crate::runner_id::CURSOR_RUNNER_ID
                    ) || pending_presets
                        .iter()
                        .any(|name| name.eq_ignore_ascii_case(&lower))
                        || self
                            .custom_agents
                            .iter()
                            .any(|spec| spec.name.eq_ignore_ascii_case(&lower))
                        || crate::custom_agent::index_of(&lower).is_some()
                    {
                        if !valid.contains(&lower) {
                            valid.push(lower);
                        }
                    } else {
                        self.config_warnings.push(format!(
                            "unknown runner '{runner}' in graph.allowed_runners ignored"
                        ));
                    }
                }
                self.graph_allowed_runners = Some(valid);
            }
        }
        if let Some(fanout) = parsed.fanout {
            if let Some(company_workspace) = fanout.company_workspace {
                self.fanout_company_workspace = company_workspace;
            }
            if let Some(min_free_gb) = fanout.min_free_gb {
                self.fanout_min_free_gb = min_free_gb;
            }
        }
        if let Some(ui) = parsed.ui {
            if let Some(show_tools) = ui.show_tools {
                self.ui.show_tools = show_tools;
            }
            if let Some(show_thinking) = ui.show_thinking {
                self.ui.show_thinking = show_thinking;
            }
            if let Some(raw_mode) = ui.default_mode {
                let trimmed = raw_mode.trim();
                if trimmed.eq_ignore_ascii_case("web") {
                    self.ui_default_mode = Some(DefaultUiMode::Web);
                    self.ui_default_mode_error = None;
                } else if trimmed.eq_ignore_ascii_case("tui") {
                    self.ui_default_mode = Some(DefaultUiMode::Tui);
                    self.ui_default_mode_error = None;
                } else {
                    self.ui_default_mode = None;
                    self.ui_default_mode_error = Some(format!(
                        "[ui] default_mode = \"{raw_mode}\" is not valid; expected \"web\" or \"tui\""
                    ));
                }
            }
        }
        if let Some(web) = parsed.web {
            if let Some(theme) = web.theme {
                match normalize_web_theme(&theme) {
                    Some(normalized) => self.web_theme.theme = normalized,
                    None => {
                        self.config_warnings.push(format!(
                            "[web] theme = \"{theme}\" is not a valid theme; using \"system\""
                        ));
                        self.web_theme.theme = "system".to_owned();
                    }
                }
            }
            if let Some(accent) = web.accent {
                match normalize_accent(&accent) {
                    Some(normalized) => self.web_theme.accent = Some(normalized),
                    None => {
                        self.config_warnings.push(format!(
                            "[web] accent = \"{accent}\" is not a valid color; using the default"
                        ));
                        self.web_theme.accent = None;
                    }
                }
            }
            if let Some(require_token) = web.require_token {
                self.web_theme.require_token = require_token;
            }
            if let Some(trust_wsl_host) = web.trust_wsl_host {
                self.web_theme.trust_wsl_host = trust_wsl_host;
            }
            if let Some(max_workspaces) = web.max_workspaces {
                if (1..=32).contains(&max_workspaces) {
                    self.web_theme.max_workspaces = max_workspaces as usize;
                } else {
                    self.config_warnings.push(format!(
                        "[web] max_workspaces = {max_workspaces} is out of range 1..=32; using {DEFAULT_WEB_MAX_WORKSPACES}"
                    ));
                    self.web_theme.max_workspaces = DEFAULT_WEB_MAX_WORKSPACES;
                }
            }
        }
        if let Some(notify) = parsed.notify {
            for warning in notify.validate() {
                self.config_warnings.push(format!("notify: {warning}"));
            }
            self.notify = notify;
        }
    }

    /// SPEC-terminal-sessions FR-2630/FR-2614: merge one `[terminal]` table.
    /// A workspace's `[terminal]` reaches this only when the workspace is
    /// trusted (the restricted-key strip removes it otherwise); a user-config
    /// `[terminal]` is always applied.
    fn merge_workflow(&mut self, workflow: WorkflowToml) {
        if let Some(value) = workflow.grill_interview {
            match &value {
                toml::Value::String(raw) if raw.trim().eq_ignore_ascii_case("on") => {
                    self.workflow.grill_interview = true;
                }
                toml::Value::String(raw) if raw.trim().eq_ignore_ascii_case("off") => {
                    self.workflow.grill_interview = false;
                }
                toml::Value::Boolean(flag) => self.workflow.grill_interview = *flag,
                _ => self.config_warnings.push(
                    "[workflow] grill_interview ignored: expected \"on\" or \"off\"".to_owned(),
                ),
            }
        }
        if let Some(value) = workflow.spec_first {
            match value {
                toml::Value::String(raw) => match SpecFirstMode::parse_config(&raw) {
                    Some(mode) => self.workflow.spec_first = mode,
                    None => self.config_warnings.push(format!(
                        "[workflow] spec_first = \"{raw}\" ignored: expected full, lite, or off"
                    )),
                },
                _ => self
                    .config_warnings
                    .push("[workflow] spec_first ignored: expected a string".to_owned()),
            }
        }
        if let Some(value) = workflow.require_tests {
            match value {
                toml::Value::Boolean(flag) => self.workflow.require_tests = flag,
                _ => self
                    .config_warnings
                    .push("[workflow] require_tests ignored: expected a boolean".to_owned()),
            }
        }
        if let Some(value) = workflow.spec_dir {
            match value {
                toml::Value::String(dir) => {
                    if valid_relative_spec_dir(&dir) {
                        self.workflow.spec_dir = dir.trim().replace('\\', "/");
                    } else {
                        self.config_warnings.push(format!(
                            "[workflow] spec_dir = \"{dir}\" ignored: must be a relative path without .."
                        ));
                    }
                }
                _ => self
                    .config_warnings
                    .push("[workflow] spec_dir ignored: expected a string".to_owned()),
            }
        }
        if let Some(value) = workflow.test_command {
            match value {
                toml::Value::String(cmd) => self.workflow.test_command = cmd,
                _ => self
                    .config_warnings
                    .push("[workflow] test_command ignored: expected a string".to_owned()),
            }
        }
        if let Some(value) = workflow.test_timeout_secs {
            match value {
                toml::Value::Integer(secs) if secs > 0 => {
                    self.workflow.test_timeout_secs = secs as u64;
                }
                toml::Value::Integer(_) => self
                    .config_warnings
                    .push("[workflow] test_timeout_secs ignored: must be positive".to_owned()),
                _ => self
                    .config_warnings
                    .push("[workflow] test_timeout_secs ignored: expected an integer".to_owned()),
            }
        }
        if let Some(value) = workflow.spec_review {
            match value {
                toml::Value::String(raw) => match raw.trim().to_ascii_lowercase().as_str() {
                    "on" => self.workflow.spec_review = Some(true),
                    "off" => self.workflow.spec_review = Some(false),
                    _ => self.config_warnings.push(format!(
                        "[workflow] spec_review = \"{raw}\" ignored: expected on or off"
                    )),
                },
                _ => self
                    .config_warnings
                    .push("[workflow] spec_review ignored: expected a string".to_owned()),
            }
        }
        if let Some(value) = workflow.spec_review_timeout_secs {
            match value {
                toml::Value::Integer(secs) if secs >= SPEC_REVIEW_TIMEOUT_MIN_SECS as i64 => {
                    self.workflow.spec_review_timeout_secs = secs as u64;
                }
                toml::Value::Integer(_) => self.config_warnings.push(format!(
                    "[workflow] spec_review_timeout_secs ignored: must be at least {SPEC_REVIEW_TIMEOUT_MIN_SECS}"
                )),
                _ => self.config_warnings.push(
                    "[workflow] spec_review_timeout_secs ignored: expected an integer".to_owned(),
                ),
            }
        }
        if let Some(value) = workflow.spec_review_max_rounds {
            match value {
                toml::Value::Integer(rounds)
                    if (1..=i64::from(SPEC_REVIEW_MAX_ROUNDS_MAX)).contains(&rounds) =>
                {
                    self.workflow.spec_review_max_rounds = rounds as u32;
                }
                toml::Value::Integer(_) => self.config_warnings.push(format!(
                    "[workflow] spec_review_max_rounds ignored: must be 1..={SPEC_REVIEW_MAX_ROUNDS_MAX}"
                )),
                _ => self.config_warnings.push(
                    "[workflow] spec_review_max_rounds ignored: expected an integer".to_owned(),
                ),
            }
        }
    }

    fn merge_terminal(&mut self, terminal: TerminalToml) {
        if let Some(policy) = terminal.policy {
            if let Some(allow) = policy.allow {
                self.terminal.allow = allow;
            }
            if let Some(deny) = policy.deny {
                self.terminal.deny = deny;
            }
            if let Some(timeout) = policy.approve_timeout {
                match crate::term::policy::parse_approve_timeout_ms(&timeout) {
                    Some(ms) => self.terminal.approve_timeout_ms = ms,
                    None => self.config_warnings.push(format!(
                        "[terminal.policy] approve_timeout = {timeout} ignored: expected positive milliseconds or a duration like \"10m\"; using the default"
                    )),
                }
            }
        }
        if let Some(serial) = terminal.serial {
            if let Some(busid) = serial.usbipd_busid {
                let trimmed = busid.trim().to_owned();
                if trimmed.is_empty() {
                    self.config_warnings.push(
                        "[terminal.serial] usbipd_busid ignored: must not be empty".to_owned(),
                    );
                } else {
                    self.terminal.serial_usbipd_busid = Some(trimmed);
                }
            }
            if let Some(attach) = serial.usbipd_attach {
                self.terminal_serial_usbipd_attach = Some(attach);
            }
        }
    }

    /// Merges `[[mcp.servers]]` entries by name: a later (repo) entry replaces
    /// an earlier (user) one, `enabled = false` removes it, and invalid entries
    /// become config warnings without reaching the resolved list.
    fn merge_mcp_servers(&mut self, incoming: Vec<crate::mcp::McpServerSpec>) {
        for spec in incoming {
            if spec.legacy_runners.is_some()
                && !self
                    .config_warnings
                    .iter()
                    .any(|w| w.contains("runners is deprecated and ignored"))
            {
                self.config_warnings.push(
                    "[[mcp.servers]] runners is deprecated and ignored; DmuxAI no longer passes MCP servers to agents (configure MCP in each agent)".to_owned(),
                );
            }
            if let Err(error) = spec.validate() {
                self.config_warnings.push(error);
                continue;
            }
            if !spec.enabled {
                self.mcp_servers.retain(|server| server.name != spec.name);
                continue;
            }
            match self
                .mcp_servers
                .iter_mut()
                .find(|server| server.name == spec.name)
            {
                Some(existing) => *existing = spec,
                None => self.mcp_servers.push(spec),
            }
        }
    }
}

impl DmuxSettings {
    /// Whether `runner` is enabled in the user config (SPEC-runner-status FR-3307; default true).
    pub fn runner_enabled(&self, id: &str) -> bool {
        let canon = crate::runner_id::canonical_runner_id(id);
        self.runner_enabled.get(&canon).copied().unwrap_or(true)
    }

    /// Whether `runner` may take graph nodes (SPEC-first-run FR-813,
    /// SPEC-grok-runner FR-899, SPEC-runner-status FR-3307). An unset
    /// `allowed_runners` admits every enabled runner except built-in presets; a
    /// listed runner, including a preset, is admitted only when also enabled.
    pub fn graph_runner_allowed(&self, runner: &str) -> bool {
        let runner = crate::runner_id::canonical_runner_id(runner);
        if runner.is_empty() || !self.runner_enabled(&runner) {
            return false;
        }
        match &self.graph_allowed_runners {
            Some(allowed) => allowed
                .iter()
                .any(|r| crate::runner_id::canonical_runner_id(r) == runner),
            None => !self
                .custom_agents
                .iter()
                .any(|spec| spec.builtin && spec.name.eq_ignore_ascii_case(&runner)),
        }
    }

    /// Pure resolver for a runner's system prompt (PR-2.5).
    pub fn resolve_agent_prompt(
        &self,
        runner: &str,
        role: crate::agent_prompt::PromptRole,
    ) -> Option<crate::agent_prompt::ResolvedPrompt> {
        crate::agent_prompt::resolve(self, runner, role)
    }

    /// Pure resolver for a turn's system prompt with per-model and built-in
    /// prompt support (SPEC-agent-system-prompt FR-2150..FR-2155).
    pub fn resolve_agent_prompt_for(
        &self,
        runner: &str,
        model: Option<&str>,
        role: crate::agent_prompt::PromptRole,
        write_turn: bool,
    ) -> Option<crate::agent_prompt::ResolvedPrompt> {
        crate::agent_prompt::resolve_for(self, runner, model, role, write_turn)
    }
}

fn path_inside_workspace(path: &Path, workspace: &Path) -> bool {
    let Ok(ws_norm) = std::fs::canonicalize(workspace) else {
        return false;
    };
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        workspace.join(path)
    };
    // Reject any `..` component
    if candidate
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    // Deepest existing ancestor
    let mut ancestor = candidate.as_path();
    let mut missing_suffixes = Vec::new();
    while !ancestor.exists() {
        if let Some(file_name) = ancestor.file_name() {
            missing_suffixes.push(file_name);
        }
        match ancestor.parent() {
            Some(p) if !p.as_os_str().is_empty() => ancestor = p,
            _ => return false,
        }
    }
    let Ok(mut canon) = std::fs::canonicalize(ancestor) else {
        return false;
    };
    for component in missing_suffixes.into_iter().rev() {
        canon.push(component);
    }
    canon == ws_norm || canon.starts_with(&ws_norm)
}

fn source_path_inside_workspace(
    source: &crate::stage_skills::SourceToml,
    workspace: &Path,
) -> bool {
    if let Some(sub) = &source.subdir {
        let sub_path = Path::new(sub);
        if sub_path.is_absolute()
            || sub.starts_with('/')
            || sub.starts_with('\\')
            || sub_path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return false;
        }
    }
    let Some(base_str) = &source.path else {
        return false;
    };
    let mut combined = if Path::new(base_str).is_absolute() {
        PathBuf::from(base_str)
    } else {
        workspace.join(base_str)
    };
    if let Some(sub) = &source.subdir {
        combined.push(sub);
    }
    path_inside_workspace(&combined, workspace)
}

fn prompt_file_outside_workspace(file_rel: &str, workspace: &Path) -> bool {
    let path = Path::new(file_rel);
    let full = if path.is_absolute() {
        path.to_path_buf()
    } else {
        workspace.join(path)
    };
    !path_inside_workspace(&full, workspace)
}

fn restricted_workspace_keys(parsed: &DmuxToml, workspace: &Path, env: &RuntimeEnv) -> Vec<String> {
    restricted_workspace_keys_with_user(parsed, workspace, None, env)
}

fn restricted_workspace_keys_with_user(
    parsed: &DmuxToml,
    workspace: &Path,
    user_config_path: Option<&Path>,
    env: &RuntimeEnv,
) -> Vec<String> {
    let mut keys = Vec::new();
    if let Some(notify) = &parsed.notify {
        if notify.command.is_some() {
            keys.push("notify.command".to_owned());
        }
        if notify.webhook_url.is_some() {
            keys.push("notify.webhook_url".to_owned());
        }
        if notify.webhook_secret_env.is_some() {
            keys.push("notify.webhook_secret_env".to_owned());
        }
        if notify.secret_header.is_some() {
            keys.push("notify.secret_header".to_owned());
        }
    }
    if parsed
        .agents
        .as_ref()
        .and_then(|a| a.custom.as_ref())
        .map(|v| !v.is_empty())
        .unwrap_or(false)
    {
        keys.push("agents.custom".to_owned());
    }
    if parsed
        .mcp
        .as_ref()
        .map(|m| !m.servers.is_empty())
        .unwrap_or(false)
    {
        keys.push("mcp.servers".to_owned());
    }
    if let Some(skills) = &parsed.skills {
        for (name, source) in &skills.sources {
            if source.git.is_some() {
                keys.push(format!("skills.sources.{name}"));
                continue;
            }
            if source.path.is_some() && !source_path_inside_workspace(source, workspace) {
                keys.push(format!("skills.sources.{name}"));
            }
        }
    }
    if let Some(memory) = &parsed.memory {
        let (vault_key_restricted, dir_key_restricted) =
            memory_keys_restricted(memory, workspace, user_config_path, env);
        if vault_key_restricted {
            keys.push("memory.vault".to_owned());
        }
        if dir_key_restricted {
            keys.push("memory.dir".to_owned());
        }
    }
    if parsed
        .todo
        .as_ref()
        .and_then(|t| t.jira_base_url.as_ref())
        .is_some()
    {
        keys.push("todo.jira_base_url".to_owned());
    }
    if parsed.jira.is_some() {
        keys.push("jira".to_owned());
    }
    // SPEC-terminal-sessions FR-2630: allow and extra deny patterns may only
    // loosen or tighten the dangerous-command guard, so they require trust.
    if parsed.terminal.is_some() {
        keys.push("terminal".to_owned());
    }
    if parsed
        .workflow
        .as_ref()
        .and_then(|w| w.test_command.as_ref())
        .is_some()
    {
        keys.push("workflow.test_command".to_owned());
    }
    if parsed
        .workflow
        .as_ref()
        .and_then(|w| w.spec_review.as_ref())
        .is_some_and(workflow_spec_review_is_off)
    {
        keys.push("workflow.spec_review".to_owned());
    }
    if parsed
        .fanout
        .as_ref()
        .and_then(|fanout| fanout.company_workspace)
        .is_some()
    {
        keys.push("fanout.company_workspace".to_owned());
    }
    if let Some(runners) = &parsed.runners {
        for (id, raw) in runners {
            if let Some(file) = &raw.system_prompt_file
                && prompt_file_outside_workspace(file, workspace)
            {
                keys.push(format!("runners.{id}.system_prompt_file"));
            }
            if let Some(models) = &raw.models {
                for (model, entry) in models {
                    if let Some(file) = &entry.system_prompt_file
                        && prompt_file_outside_workspace(file, workspace)
                    {
                        keys.push(format!("runners.{id}.models.{model}.system_prompt_file"));
                    }
                }
            }
        }
    }
    keys
}

fn memory_keys_restricted(
    ws_memory: &MemoryToml,
    workspace: &Path,
    user_config_path: Option<&Path>,
    env: &RuntimeEnv,
) -> (bool, bool) {
    let mut ws_vault_restricted = false;
    let mut ws_dir_restricted = false;

    // Load user config if present to determine effective vault and dir
    let user_path = user_config_path
        .map(Path::to_path_buf)
        .or_else(|| default_user_config_path_from(env));
    let user_memory = user_path.and_then(|p| {
        let contents = std::fs::read_to_string(p).ok()?;
        toml::from_str::<DmuxToml>(&contents).ok()?.memory
    });

    let effective_vault_str = ws_memory
        .vault
        .as_deref()
        .or_else(|| user_memory.as_ref().and_then(|m| m.vault.as_deref()));

    let effective_dir_str = ws_memory
        .dir
        .as_deref()
        .or_else(|| user_memory.as_ref().and_then(|m| m.dir.as_deref()));

    if let Some(vault_str) = effective_vault_str {
        let trimmed_vault = vault_str.trim();
        if !trimmed_vault.is_empty() {
            let expanded_vault = expand_home_from(trimmed_vault, env);
            let vault_path = if expanded_vault.is_relative() {
                workspace.join(expanded_vault)
            } else {
                expanded_vault
            };

            let dir_normalized = effective_dir_str
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .unwrap_or(crate::memory::DEFAULT_DIR)
                .replace('\\', "/");
            let dir_path = Path::new(&dir_normalized);

            let bad_dir = dir_path.is_absolute()
                || dir_normalized.starts_with('/')
                || dir_path
                    .components()
                    .any(|c| !matches!(c, std::path::Component::Normal(_)));

            let outside = if bad_dir {
                true
            } else {
                let mut root = vault_path;
                for part in dir_normalized.split('/').filter(|p| !p.is_empty()) {
                    root.push(part);
                }
                !path_inside_workspace(&root, workspace)
            };

            if outside {
                if ws_memory.vault.is_some() {
                    ws_vault_restricted = true;
                }
                if ws_memory.dir.is_some() {
                    ws_dir_restricted = true;
                }
            }
        }
    } else {
        // Vault is not set, but workspace memory.dir might be specified with dotdot or absolute
        if let Some(dir) = &ws_memory.dir {
            let p = Path::new(dir);
            if p.is_absolute() || dir.contains("..") {
                ws_dir_restricted = true;
            }
        }
    }

    (ws_vault_restricted, ws_dir_restricted)
}

#[allow(dead_code)]
fn strip_restricted_workspace_keys(parsed: &mut DmuxToml, workspace: &Path, env: &RuntimeEnv) {
    strip_restricted_workspace_keys_with_user(parsed, workspace, None, env);
}

fn strip_restricted_workspace_keys_with_user(
    parsed: &mut DmuxToml,
    workspace: &Path,
    user_config_path: Option<&Path>,
    env: &RuntimeEnv,
) {
    if let Some(notify) = &mut parsed.notify {
        notify.command = None;
        notify.webhook_url = None;
        notify.webhook_secret_env = None;
        notify.secret_header = None;
    }
    if let Some(agents) = &mut parsed.agents {
        agents.custom = None;
    }
    parsed.mcp = None;
    if let Some(skills) = &mut parsed.skills {
        skills.sources.retain(|_name, source| {
            if source.git.is_some() {
                return false;
            }
            if source.path.is_some() && !source_path_inside_workspace(source, workspace) {
                return false;
            }
            true
        });
    }
    if let Some(memory) = &mut parsed.memory {
        let (strip_vault, strip_dir) =
            memory_keys_restricted(memory, workspace, user_config_path, env);
        if strip_vault {
            memory.vault = None;
        }
        if strip_dir {
            memory.dir = None;
        }
    }
    if let Some(todo) = &mut parsed.todo {
        todo.jira_base_url = None;
    }
    parsed.jira = None;
    parsed.terminal = None;
    if let Some(workflow) = &mut parsed.workflow {
        workflow.test_command = None;
        if workflow
            .spec_review
            .as_ref()
            .is_some_and(workflow_spec_review_is_off)
        {
            workflow.spec_review = None;
        }
    }
    if let Some(fanout) = &mut parsed.fanout {
        fanout.company_workspace = None;
    }
    if let Some(runners) = &mut parsed.runners {
        for raw in runners.values_mut() {
            if let Some(file) = &raw.system_prompt_file
                && prompt_file_outside_workspace(file, workspace)
            {
                raw.system_prompt_file = None;
            }
            if let Some(models) = &mut raw.models {
                for entry in models.values_mut() {
                    if let Some(file) = &entry.system_prompt_file
                        && prompt_file_outside_workspace(file, workspace)
                    {
                        entry.system_prompt_file = None;
                    }
                }
            }
        }
    }
}

/// Formats a command argument vector as a shell-quoted-ish string.
fn format_command_argv(cmd: &[String]) -> String {
    cmd.iter()
        .map(|arg| {
            if arg.is_empty() {
                "\"\"".to_string()
            } else if arg.chars().all(|c| {
                c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ':' | '=')
            }) {
                arg.clone()
            } else {
                format!("\"{}\"", arg.replace('\\', "\\\\").replace('"', "\\\""))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Returns the key-value details of all restricted keys defined in a workspace's `dmuxai.toml`.
///
/// For security reasons, environment variable values are never read or printed;
/// only environment variable names are included.
pub fn restricted_workspace_details(workspace: &Path, env: &RuntimeEnv) -> Vec<(String, String)> {
    let config_path = workspace.join("dmuxai.toml");
    let Ok(contents) = std::fs::read_to_string(&config_path) else {
        return Vec::new();
    };
    restricted_workspace_details_from(&contents, workspace, env)
}

/// Returns the key-value details of all restricted keys in `contents`, a workspace's `dmuxai.toml`.
///
/// Keys and values are escaped for terminal display.
pub fn restricted_workspace_details_from(
    contents: &str,
    workspace: &Path,
    env: &RuntimeEnv,
) -> Vec<(String, String)> {
    let Ok(parsed) = toml::from_str::<DmuxToml>(contents) else {
        return Vec::new();
    };

    let mut details = Vec::new();

    if let Some(notify) = &parsed.notify {
        if let Some(cmd) = &notify.command {
            details.push(("notify.command".to_owned(), format_command_argv(cmd)));
        }
        if let Some(url) = &notify.webhook_url {
            details.push(("notify.webhook_url".to_owned(), url.clone()));
        }
        if let Some(secret_env) = &notify.webhook_secret_env {
            details.push(("notify.webhook_secret_env".to_owned(), secret_env.clone()));
        }
        if let Some(secret_header) = &notify.secret_header {
            details.push(("notify.secret_header".to_owned(), secret_header.clone()));
        }
    }

    if let Some(agents) = &parsed.agents
        && let Some(custom) = &agents.custom
    {
        for agent in custom {
            let mut parts = Vec::new();
            if !agent.command.is_empty() {
                parts.push(format!("command: {}", format_command_argv(&agent.command)));
            }
            if !agent.models_command.is_empty() {
                parts.push(format!(
                    "models_command: {}",
                    format_command_argv(&agent.models_command)
                ));
            }
            if !agent.env.is_empty() {
                let env_keys: Vec<_> = agent.env.keys().cloned().collect();
                parts.push(format!("env: [{}]", env_keys.join(", ")));
            }
            let val = if parts.is_empty() {
                "(custom agent)".to_owned()
            } else {
                parts.join(", ")
            };
            details.push((format!("agents.custom.{}", agent.name), val));
        }
    }

    if let Some(mcp) = &parsed.mcp {
        for server in &mcp.servers {
            let mut parts = Vec::new();
            if let Some(cmd) = &server.command {
                let mut argv = vec![cmd.clone()];
                argv.extend(server.args.clone());
                parts.push(format!("command: {}", format_command_argv(&argv)));
            }
            if let Some(url) = &server.url {
                parts.push(format!("url: {url}"));
            }
            if !server.env.is_empty() {
                let env_keys: Vec<_> = server.env.keys().cloned().collect();
                parts.push(format!("env: [{}]", env_keys.join(", ")));
            }
            let val = if parts.is_empty() {
                "(mcp server)".to_owned()
            } else {
                parts.join(", ")
            };
            details.push((format!("mcp.servers.{}", server.name), val));
        }
    }

    if let Some(skills) = &parsed.skills {
        for (name, source) in &skills.sources {
            if let Some(git) = &source.git {
                let rev = source.rev.as_deref().unwrap_or("HEAD");
                let sub = source
                    .subdir
                    .as_deref()
                    .map(|s| format!(" subdir: {s}"))
                    .unwrap_or_default();
                details.push((
                    format!("skills.sources.{name}"),
                    format!("git: {git} rev: {rev}{sub}"),
                ));
            } else if source.path.is_some() && !source_path_inside_workspace(source, workspace) {
                let p = source.path.as_deref().unwrap_or_default();
                let sub = source
                    .subdir
                    .as_deref()
                    .map(|s| format!(" subdir: {s}"))
                    .unwrap_or_default();
                details.push((format!("skills.sources.{name}"), format!("path: {p}{sub}")));
            }
        }
    }

    if let Some(memory) = &parsed.memory {
        let (vault_key_restricted, dir_key_restricted) =
            memory_keys_restricted(memory, workspace, None, env);
        if vault_key_restricted {
            details.push((
                "memory.vault".to_owned(),
                memory.vault.clone().unwrap_or_default(),
            ));
        }
        if dir_key_restricted {
            details.push((
                "memory.dir".to_owned(),
                memory.dir.clone().unwrap_or_default(),
            ));
        }
    }

    if let Some(todo) = &parsed.todo
        && let Some(jira) = &todo.jira_base_url
    {
        details.push(("todo.jira_base_url".to_owned(), jira.clone()));
    }

    if let Some(jira) = &parsed.jira {
        let mut parts = Vec::new();
        if let Some(base) = &jira.base_url {
            parts.push(format!("base_url: {base}"));
        }
        if let Some(email) = &jira.email {
            parts.push(format!("email: {email}"));
        }
        if let Some(token_env) = &jira.token_env {
            parts.push(format!("token_env: {token_env}"));
        }
        let value = if parts.is_empty() {
            "(jira settings)".to_owned()
        } else {
            parts.join(", ")
        };
        details.push(("jira".to_owned(), value));
    }

    if let Some(runners) = &parsed.runners {
        for (id, raw) in runners {
            if let Some(file) = &raw.system_prompt_file
                && prompt_file_outside_workspace(file, workspace)
            {
                details.push((format!("runners.{id}.system_prompt_file"), file.clone()));
            }
            if let Some(models) = &raw.models {
                for (model, entry) in models {
                    if let Some(file) = &entry.system_prompt_file
                        && prompt_file_outside_workspace(file, workspace)
                    {
                        details.push((
                            format!("runners.{id}.models.{model}.system_prompt_file"),
                            file.clone(),
                        ));
                    }
                }
            }
        }
    }

    if parsed
        .workflow
        .as_ref()
        .and_then(|w| w.spec_review.as_ref())
        .is_some_and(workflow_spec_review_is_off)
    {
        details.push(("workflow.spec_review".to_owned(), "off".to_owned()));
    }

    if let Some(terminal) = &parsed.terminal {
        if let Some(policy) = &terminal.policy {
            if let Some(allow) = &policy.allow {
                details.push((
                    "terminal.policy.allow".to_owned(),
                    format!("[{}]", allow.join(", ")),
                ));
            }
            if let Some(deny) = &policy.deny {
                details.push((
                    "terminal.policy.deny".to_owned(),
                    format!("[{}]", deny.join(", ")),
                ));
            }
            if let Some(timeout) = &policy.approve_timeout {
                details.push((
                    "terminal.policy.approve_timeout".to_owned(),
                    timeout.to_string(),
                ));
            }
        }
        if let Some(serial) = &terminal.serial {
            if let Some(busid) = &serial.usbipd_busid {
                details.push(("terminal.serial.usbipd_busid".to_owned(), busid.clone()));
            }
            if let Some(attach) = serial.usbipd_attach {
                details.push((
                    "terminal.serial.usbipd_attach".to_owned(),
                    attach.to_string(),
                ));
            }
        }
    }

    details
        .into_iter()
        .map(|(key, value)| {
            (
                crate::workspace_trust::escape_control(&key),
                crate::workspace_trust::escape_control(&value),
            )
        })
        .collect()
}

/// Inspect a workspace's `dmuxai.toml` for trust purposes.
///
/// Returns `(exists, sha256, restricted_keys)` where `exists` is true when the
/// file is present and parses, `sha256` is the hash of its raw bytes, and
/// `restricted_keys` lists the keys that would be stripped if untrusted.
pub fn inspect_workspace_trust(workspace: &Path, env: &RuntimeEnv) -> (bool, String, Vec<String>) {
    let (exists, sha256, keys, _) = inspect_workspace_trust_full(workspace, env);
    (exists, sha256, keys)
}

/// Inspect a workspace's `dmuxai.toml` for trust purposes, reading it only once.
///
/// Returns `(exists, sha256, restricted_keys, details)` where `details` are the
/// restricted key-value pairs built from the same contents.
pub fn inspect_workspace_trust_full(
    workspace: &Path,
    env: &RuntimeEnv,
) -> (bool, String, Vec<String>, Vec<(String, String)>) {
    let config_path = workspace.join("dmuxai.toml");
    let Ok(contents) = std::fs::read_to_string(&config_path) else {
        return (false, String::new(), Vec::new(), Vec::new());
    };
    let details = restricted_workspace_details_from(&contents, workspace, env);
    let Ok(parsed) = toml::from_str::<DmuxToml>(&contents) else {
        return (true, content_hash(contents.as_bytes()), Vec::new(), details);
    };
    let keys = restricted_workspace_keys(&parsed, workspace, env);
    (true, content_hash(contents.as_bytes()), keys, details)
}

/// Append to a workspace or user test `dmuxai.toml` so headless runs keep the legacy single-step path.
/// It also turns the grill interview off (SPEC-grill-interview FR-3915); interview tests opt in.
pub const WORKFLOW_SPEC_FIRST_OFF_TOML: &str =
    "[workflow]\nspec_first = \"off\"\ngrill_interview = \"off\"\n";

impl DmuxSettings {
    /// Test harness defaults (not for production): [`Default`] with `spec_first` off.
    /// tc_35xx tests enable Full/Lite explicitly.
    #[doc(hidden)]
    pub fn for_unit_tests() -> Self {
        let mut settings = Self::default();
        settings.workflow.spec_first = SpecFirstMode::Off;
        settings.workflow.grill_interview = false;
        settings
    }
}

impl Default for DmuxSettings {
    fn default() -> Self {
        Self {
            cursor_prewarm: true,
            cursor_prewarm_idle_secs: 300,
            cursor_protocol: RunnerProtocol::Legacy,
            grok_protocol: RunnerProtocol::Acp,
            routing_default_agent: None,
            routing_cursor_models: Vec::new(),
            graph_max_parallel: 2,
            graph_max_retries: 2,
            graph_max_replans: DEFAULT_GRAPH_MAX_REPLANS,
            graph_replan_budget_chars: DEFAULT_GRAPH_REPLAN_BUDGET_CHARS,
            graph_max_nodes: DEFAULT_GRAPH_MAX_NODES,
            graph_tasks_file: false,
            graph_enforce_read_only_roles: false,
            graph_dynamic_nodes: false,
            graph_dynamic_node_cap: DEFAULT_GRAPH_DYNAMIC_NODE_CAP,
            fanout_company_workspace: false,
            fanout_min_free_gb: 5,
            graph_allowed_runners: None,
            theme: Theme::default(),
            theme_force_color: None,
            reduced_motion: false,
            custom_agents: Vec::new(),
            builtin_opencode: true,
            builtin_grok: true,
            max_sessions_per_agent: MAX_SESSIONS_PER_AGENT_DEFAULT,
            mcp_servers: Vec::new(),
            todo_jira_base_url: None,
            jira: None,
            ui: UiSettings::default(),
            ui_default_mode: None,
            ui_default_mode_error: None,
            web_theme: WebThemeSettings::default(),
            workspace_defines_custom_agents: false,
            board: BoardSettings::default(),
            notify: NotifySettings::default(),
            workspace: WorkspaceSettings::default(),
            stage_skills: Default::default(),
            config_warnings: Vec::new(),
            memory: None,
            memory_raw: MemoryToml::default(),
            jira_raw: JiraToml::default(),
            runner_prompts: BTreeMap::new(),
            runner_models: BTreeMap::new(),
            runner_enabled: BTreeMap::new(),
            runner_fallback: Default::default(),
            runs: crate::run_journal::JournalConfig::default(),
            terminal: crate::term::policy::TerminalSettings::default(),
            terminal_serial_usbipd_attach: None,
            models_allow_fast: false,
            models_hide_flash: false,
            workspace_trust: WorkspaceTrustStatus::NoWorkspaceConfig,
            workflow: WorkflowSettings::default(),
        }
    }
}

/// Loads `[workspace]` from the user config (`default_user_config_path()`) only (FR-870, FR-872).
pub fn load_user_workspace_settings() -> WorkspaceSettings {
    load_user_workspace_settings_from(default_user_config_path().as_deref())
}

/// Loads `[workspace]` from the given user config path (never from a workspace's `dmuxai.toml`).
pub fn load_user_workspace_settings_from(user_config_path: Option<&Path>) -> WorkspaceSettings {
    let Some(user_path) = user_config_path else {
        return WorkspaceSettings::default();
    };
    let Ok(contents) = std::fs::read_to_string(user_path) else {
        return WorkspaceSettings::default();
    };
    toml::from_str::<DmuxToml>(&contents)
        .ok()
        .and_then(|parsed| parsed.workspace)
        .unwrap_or_default()
}

/// Expand a leading `~/` (or `~\\`) with `HOME` / `USERPROFILE`.
pub fn expand_home(path: &str) -> PathBuf {
    expand_home_from(path, &RuntimeEnv::from_process())
}

/// Expand a leading `~/` (or `~\`) using the provided environment.
pub fn expand_home_from(path: &str, env: &RuntimeEnv) -> PathBuf {
    let rest = path
        .strip_prefix("~/")
        .or_else(|| path.strip_prefix("~\\"))
        .or_else(|| if path == "~" { Some("") } else { None });
    if let Some(rest) = rest
        && let Some(home) = env.home_dir()
    {
        let mut p = home;
        if !rest.is_empty() {
            p.push(rest);
        }
        return p;
    }
    PathBuf::from(path)
}

/// Normalize a `[web] theme` value, or `None` when it is not light/dark/system.
fn normalize_web_theme(value: &str) -> Option<String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "light" => Some("light".to_owned()),
        "dark" => Some("dark".to_owned()),
        "system" => Some("system".to_owned()),
        _ => None,
    }
}

/// Normalize a `[web] accent` value to lowercase `#rrggbb`, or `None` if invalid.
///
/// Only `#rrggbb` hex (case-insensitive) is accepted; named colors are rejected.
fn normalize_accent(value: &str) -> Option<String> {
    let hex = value.trim().strip_prefix('#')?;
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("#{}", hex.to_ascii_lowercase()))
}

/// Validates `[todo] jira_base_url` (FR-564): an absolute `http(s)` URL with a
/// host and no query/fragment; a trailing slash is trimmed.
fn normalize_jira_base_url(value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    let lower = trimmed.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("http://")
        .map(|_| &trimmed["http://".len()..])
        .or_else(|| {
            lower
                .strip_prefix("https://")
                .map(|_| &trimmed["https://".len()..])
        })
        .ok_or_else(|| "must be an absolute http(s) URL".to_owned())?;
    if trimmed.contains('?') || trimmed.contains('#') {
        return Err("must not contain a query or fragment".to_owned());
    }
    let end = rest.find('/').unwrap_or(rest.len());
    if rest[..end].is_empty() {
        return Err("must include a host".to_owned());
    }
    Ok(trimmed.trim_end_matches('/').to_owned())
}

/// Validates `[jira] base_url` (SPEC-jira-todos FR-2400): an absolute https URL,
/// or plain http only for loopback hosts. Trailing slashes are trimmed.
fn normalize_jira_config_base_url(value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.contains('?') || trimmed.contains('#') {
        return Err("must not contain a query or fragment".to_owned());
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("must not contain whitespace or control characters".to_owned());
    }
    let lower = trimmed.to_ascii_lowercase();
    let (secure, prefix_len) = if lower.starts_with("https://") {
        (true, "https://".len())
    } else if lower.starts_with("http://") {
        (false, "http://".len())
    } else {
        return Err("must be an absolute https URL".to_owned());
    };
    let rest = &trimmed[prefix_len..];
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return Err("must include a host".to_owned());
    }
    if authority.contains('@') {
        return Err("must not contain user info".to_owned());
    }
    let host = if let Some(rest) = authority.strip_prefix('[') {
        match rest.split_once(']') {
            Some((host, _)) => host,
            None => return Err("must include a valid host".to_owned()),
        }
    } else {
        authority.split(':').next().unwrap_or(authority)
    };
    let loopback = matches!(
        host.to_ascii_lowercase().as_str(),
        "127.0.0.1" | "::1" | "localhost"
    );
    if !secure && !loopback {
        return Err("plain http is allowed only for loopback hosts".to_owned());
    }
    Ok(trimmed.trim_end_matches('/').to_owned())
}

/// Basic RFC-ish email shape check for `[jira] email`; never echoes a value.
fn normalize_jira_email(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    let (local, domain) = trimmed.split_once('@')?;
    if local.is_empty() || domain.is_empty() || domain.contains('@') {
        return None;
    }
    Some(trimmed.to_owned())
}

/// Returns true when `value` matches `^[A-Z_][A-Z0-9_]*$`.
fn is_valid_env_name(value: &str) -> bool {
    let mut chars = value.chars();
    match chars.next() {
        Some(c) if c == '_' || c.is_ascii_uppercase() => {}
        _ => return false,
    }
    chars.all(|c| c == '_' || c.is_ascii_uppercase() || c.is_ascii_digit())
}

/// Finds the opencode executable (SPEC-first-run FR-810). `DMUXAI_OPENCODE_BIN`
/// is authoritative when set: it must name an existing file. Otherwise the first
/// `opencode` file on `PATH` is used.
pub fn find_opencode_bin() -> Option<PathBuf> {
    find_opencode_bin_from(&RuntimeEnv::from_process())
}

/// Lookup used by [`find_opencode_bin`]. `env.opencode_bin` is authoritative when set.
pub fn find_opencode_bin_from(env: &RuntimeEnv) -> Option<PathBuf> {
    if let Some(raw) = &env.opencode_bin {
        let path = PathBuf::from(raw);
        return path.is_file().then_some(path);
    }
    if let Some(found) = find_on_path_in("opencode", env.path.as_deref()) {
        return Some(found);
    }
    env.home_dir()
        .map(|h| h.join(".opencode").join("bin").join("opencode"))
        .filter(|p| p.is_file())
}

/// When `DMUXAI_OPENCODE_BIN` is set but does not name an existing file, returns
/// a user-facing message (SPEC-acp-runners FR-1326).
pub fn opencode_bin_explicit_missing_message() -> Option<String> {
    opencode_bin_explicit_missing_message_from(RuntimeEnv::from_process())
}

/// Argument accepted by [`opencode_bin_explicit_missing_message_from`].
pub enum OpencodeMissingArg {
    Env(Box<RuntimeEnv>),
    Explicit(Option<std::ffi::OsString>),
}

impl From<&RuntimeEnv> for OpencodeMissingArg {
    fn from(env: &RuntimeEnv) -> Self {
        Self::Env(Box::new(env.clone()))
    }
}

impl From<RuntimeEnv> for OpencodeMissingArg {
    fn from(env: RuntimeEnv) -> Self {
        Self::Env(Box::new(env))
    }
}

impl From<Option<std::ffi::OsString>> for OpencodeMissingArg {
    fn from(value: Option<std::ffi::OsString>) -> Self {
        Self::Explicit(value)
    }
}

impl From<std::ffi::OsString> for OpencodeMissingArg {
    fn from(value: std::ffi::OsString) -> Self {
        Self::Explicit(Some(value))
    }
}

impl From<&std::ffi::OsString> for OpencodeMissingArg {
    fn from(value: &std::ffi::OsString) -> Self {
        Self::Explicit(Some(value.clone()))
    }
}

impl From<Option<PathBuf>> for OpencodeMissingArg {
    fn from(value: Option<PathBuf>) -> Self {
        Self::Explicit(value.map(|p| p.into_os_string()))
    }
}

impl From<PathBuf> for OpencodeMissingArg {
    fn from(value: PathBuf) -> Self {
        Self::Explicit(Some(value.into_os_string()))
    }
}

pub fn opencode_bin_explicit_missing_message_from(
    arg: impl Into<OpencodeMissingArg>,
) -> Option<String> {
    let explicit = match arg.into() {
        OpencodeMissingArg::Env(env) => env.opencode_bin.clone(),
        OpencodeMissingArg::Explicit(value) => value,
    };
    let raw = explicit?;
    let path = PathBuf::from(raw);
    if path.is_file() {
        return None;
    }
    Some(format!(
        "opencode binary not found at {} (set by DMUXAI_OPENCODE_BIN)",
        path.display()
    ))
}

/// Finds the grok executable (SPEC-grok-runner FR-890). A non-empty
/// `DMUXAI_GROK_BIN` is authoritative and does not fall through. Otherwise the
/// first `grok` on `PATH`, then `~/.grok/bin/grok` when that file is executable.
pub fn find_grok_bin() -> Option<PathBuf> {
    find_grok_bin_from(&RuntimeEnv::from_process())
}

/// Lookup used by [`find_grok_bin`]. `env.grok_bin` `Some` is authoritative even
/// when the path is missing.
pub fn find_grok_bin_from(env: &RuntimeEnv) -> Option<PathBuf> {
    if let Some(raw) = &env.grok_bin {
        let path = PathBuf::from(raw);
        return path.is_file().then_some(path);
    }
    if let Some(found) = find_on_path_in("grok", env.path.as_deref()) {
        return Some(found);
    }
    let home = env.home_dir()?;
    let candidate = home.join(".grok").join("bin").join("grok");
    is_executable_file(&candidate).then_some(candidate)
}

/// Searches `PATH` from `env` for the first file called `name`. No shell is involved.
pub fn find_on_path_from(name: &str, env: &RuntimeEnv) -> Option<PathBuf> {
    find_on_path_in(name, env.path.as_deref())
}

/// Searches `PATH` for the first file called `name`. No shell is involved.
pub fn find_on_path(name: &str) -> Option<PathBuf> {
    find_on_path_from(name, &RuntimeEnv::from_process())
}

fn find_on_path_in(name: &str, path_var: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let path_var = path_var?;
    let file_names = [name.to_owned()];
    std::env::split_paths(path_var)
        .flat_map(|dir| {
            file_names
                .iter()
                .map(move |file| dir.join(file))
                .collect::<Vec<_>>()
        })
        .find(|candidate| is_executable_file(candidate))
}

/// A regular file the current user may execute (any execute bit).
pub fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    use std::os::unix::fs::PermissionsExt;
    meta.is_file() && meta.permissions().mode() & 0o111 != 0
}

pub fn default_user_config_path() -> Option<PathBuf> {
    default_user_config_path_from(&RuntimeEnv::from_process())
}

pub fn default_user_config_path_from(env: &RuntimeEnv) -> Option<PathBuf> {
    if let Some(config) = &env.config_path {
        return Some(config.clone());
    }
    if let Some(base) = &env.xdg_config_home
        && !base.as_os_str().is_empty()
    {
        return Some(base.join("dmuxai").join("dmuxai.toml"));
    }
    let home = env.home_dir();
    if let Some(home_path) = home
        && !home_path.as_os_str().is_empty()
    {
        return Some(home_path.join(".config").join("dmuxai").join("dmuxai.toml"));
    }
    None
}

fn parse_toml_key_path(input: &str) -> Option<Vec<String>> {
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut parts = Vec::new();
    loop {
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        let seg = if bytes[i] == b'"' {
            i += 1;
            let mut s = String::new();
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    let esc = bytes[i + 1];
                    match esc {
                        b'"' => s.push('"'),
                        b'\\' => s.push('\\'),
                        b'n' => s.push('\n'),
                        b't' => s.push('\t'),
                        b'r' => s.push('\r'),
                        other => s.push(other as char),
                    }
                    i += 2;
                } else if bytes[i] == b'"' {
                    i += 1;
                    closed = true;
                    break;
                } else {
                    let ch = input[i..].chars().next()?;
                    s.push(ch);
                    i += ch.len_utf8();
                }
            }
            if !closed {
                return None;
            }
            s
        } else if bytes[i] == b'\'' {
            i += 1;
            let start = i;
            while i < bytes.len() && bytes[i] != b'\'' {
                i += 1;
            }
            if i >= bytes.len() {
                return None;
            }
            let s = input[start..i].to_owned();
            i += 1;
            s
        } else {
            let start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-')
            {
                i += 1;
            }
            if i == start {
                return None;
            }
            input[start..i].to_owned()
        };
        parts.push(seg);
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        if i == bytes.len() {
            return Some(parts);
        }
        if bytes[i] == b'.' {
            i += 1;
        } else {
            return None;
        }
    }
}

fn find_unquoted_eq(code: &str) -> Option<usize> {
    let bytes = code.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        i += 2;
                    } else if bytes[i] == b'"' {
                        i += 1;
                        break;
                    } else {
                        i += 1;
                    }
                }
            }
            b'\'' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'\'' {
                    i += 1;
                }
                i += 1;
            }
            b'=' => return Some(i),
            _ => i += 1,
        }
    }
    None
}

fn scan_toml_line_code(line: &str, in_multiline: &mut Option<&'static str>) -> Option<String> {
    let bytes = line.as_bytes();
    let mut i = 0;

    if let Some(delim) = *in_multiline {
        while i < bytes.len() {
            if delim == "\"\"\"" && bytes[i] == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if line[i..].starts_with(delim) {
                *in_multiline = None;
                break;
            }
            i += 1;
        }
        if in_multiline.is_some() {
            return None;
        }
        // Rest of line after closing multiline delimiter (only comments/whitespace allowed in TOML).
        return Some(String::new());
    }

    let mut code = String::new();
    while i < bytes.len() {
        if line[i..].starts_with("\"\"\"") {
            *in_multiline = Some("\"\"\"");
            code.push_str("\"\"\"");
            i += 3;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    let ch_len = line[i + 1..].chars().next().map_or(1, char::len_utf8);
                    code.push_str(&line[i..i + 1 + ch_len]);
                    i += 1 + ch_len;
                    continue;
                }
                if line[i..].starts_with("\"\"\"") {
                    code.push_str("\"\"\"");
                    i += 3;
                    *in_multiline = None;
                    break;
                }
                let ch = line[i..].chars().next().unwrap();
                code.push(ch);
                i += ch.len_utf8();
            }
            continue;
        }
        if line[i..].starts_with("'''") {
            *in_multiline = Some("'''");
            code.push_str("'''");
            i += 3;
            while i < bytes.len() {
                if line[i..].starts_with("'''") {
                    code.push_str("'''");
                    i += 3;
                    *in_multiline = None;
                    break;
                }
                let ch = line[i..].chars().next().unwrap();
                code.push(ch);
                i += ch.len_utf8();
            }
            continue;
        }
        match bytes[i] {
            b'#' => break,
            b'"' => {
                code.push('"');
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        let ch_len = line[i + 1..].chars().next().map_or(1, char::len_utf8);
                        code.push_str(&line[i..i + 1 + ch_len]);
                        i += 1 + ch_len;
                    } else if bytes[i] == b'"' {
                        code.push('"');
                        i += 1;
                        break;
                    } else {
                        let ch = line[i..].chars().next().unwrap();
                        code.push(ch);
                        i += ch.len_utf8();
                    }
                }
            }
            b'\'' => {
                code.push('\'');
                i += 1;
                while i < bytes.len() {
                    let ch = line[i..].chars().next().unwrap();
                    code.push(ch);
                    i += ch.len_utf8();
                    if ch == '\'' {
                        break;
                    }
                }
            }
            _ => {
                let ch = line[i..].chars().next().unwrap();
                code.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    Some(code.trim().to_owned())
}

fn format_toml_key(key: &str) -> String {
    if !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        key.to_owned()
    } else {
        format!("\"{}\"", key.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

/// Edits `[runners.<id>] enabled` in TOML text using a comment-preserving
/// line-based edit (SPEC-runner-status FR-3308).
pub fn set_runner_enabled_in_toml(
    text: &str,
    runner: &str,
    enabled: bool,
) -> Result<String, String> {
    let canon = crate::runner_id::canonical_runner_id(runner);
    if canon.is_empty() || canon == "default" {
        return Err(format!("invalid runner id '{runner}'"));
    }

    let parsed_val: toml::Value =
        toml::from_str(text).map_err(|e| format!("user config is not valid TOML: {e}"))?;
    if let Some(runners_val) = parsed_val.get("runners")
        && !runners_val.is_table()
    {
        return Err("`runners` in user config is not a table".to_owned());
    }

    #[derive(Clone, PartialEq, Eq)]
    enum Section {
        Root,
        RunnersRoot,
        Runner { key: String, header_line: usize },
        Other,
    }

    struct FoundTable {
        raw_key: String,
        header_line: usize,
        enabled_line: Option<usize>,
    }

    let ends_with_newline = text.ends_with('\n');
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let mut in_multiline: Option<&'static str> = None;
    let mut section = Section::Root;
    let mut found_tables: Vec<FoundTable> = Vec::new();

    for (idx, line) in lines.iter().enumerate() {
        let Some(code) = scan_toml_line_code(line, &mut in_multiline) else {
            continue;
        };
        if code.is_empty() {
            continue;
        }
        if code.starts_with("[[") && code.ends_with("]]") {
            let inner = &code[2..code.len() - 2];
            if let Some(segs) = parse_toml_key_path(inner)
                && segs.first().is_some_and(|s| s == "runners")
            {
                return Err("`runners` array-of-tables cannot be edited safely".to_owned());
            }
            section = Section::Other;
            continue;
        }
        if code.starts_with('[') && code.ends_with(']') {
            let inner = &code[1..code.len() - 1];
            let segs = parse_toml_key_path(inner)
                .ok_or_else(|| format!("unrecognized TOML table header: {code}"))?;
            if segs.as_slice() == ["runners"] {
                section = Section::RunnersRoot;
            } else if segs.len() == 2 && segs[0] == "runners" {
                let raw_key = segs[1].clone();
                if crate::runner_id::canonical_runner_id(&raw_key) == canon {
                    found_tables.push(FoundTable {
                        raw_key: raw_key.clone(),
                        header_line: idx,
                        enabled_line: None,
                    });
                }
                section = Section::Runner {
                    key: raw_key,
                    header_line: idx,
                };
            } else {
                section = Section::Other;
            }
            continue;
        }

        if let Some(eq_pos) = find_unquoted_eq(&code) {
            let lhs = &code[..eq_pos];
            let key_path = parse_toml_key_path(lhs)
                .ok_or_else(|| format!("unrecognized TOML key assignment: {code}"))?;
            match &section {
                Section::Root => {
                    if key_path.first().is_some_and(|k| k == "runners") {
                        return Err("cannot safely edit inline or dotted `runners` key".to_owned());
                    }
                }
                Section::RunnersRoot => {
                    if key_path
                        .first()
                        .is_some_and(|k| crate::runner_id::canonical_runner_id(k) == canon)
                    {
                        return Err(format!(
                            "cannot safely edit inline or dotted `runners.{canon}` key"
                        ));
                    }
                }
                Section::Runner { key, header_line } => {
                    if crate::runner_id::canonical_runner_id(key) == canon {
                        if key_path.len() == 1 && key_path[0] == "enabled" {
                            if let Some(tbl) = found_tables
                                .iter_mut()
                                .find(|t| t.header_line == *header_line)
                            {
                                tbl.enabled_line = Some(idx);
                            }
                        } else if key_path.first().is_some_and(|k| k == "enabled") {
                            return Err("`enabled` is not a boolean key".to_owned());
                        }
                    }
                }
                Section::Other => {}
            }
        }
    }

    // Prefer exact canonical table header when both `[runners.cursor]` and `[runners.cursor-agent]` exist;
    // otherwise reuse existing alias header (e.g. `[runners.cursor]`).
    let chosen_idx = found_tables
        .iter()
        .rposition(|t| t.raw_key == canon)
        .or_else(|| found_tables.len().checked_sub(1));

    let raw_key_used = if let Some(idx) = chosen_idx {
        found_tables[idx].raw_key.clone()
    } else {
        canon.clone()
    };

    if let Some(runners_tbl) = parsed_val.get("runners").and_then(|v| v.as_table())
        && let Some(entry) = runners_tbl.get(&raw_key_used)
        && !entry.is_table()
    {
        return Err(format!("`runners.{raw_key_used}` is not a table"));
    }

    let mut out_ends_with_newline = ends_with_newline;
    if enabled {
        if let Some(idx) = chosen_idx
            && let Some(line_idx) = found_tables[idx].enabled_line
        {
            lines.remove(line_idx);
        } else {
            return Ok(text.to_owned());
        }
    } else if let Some(idx) = chosen_idx {
        let table = &found_tables[idx];
        if let Some(line_idx) = table.enabled_line {
            lines[line_idx] = "enabled = false".to_owned();
        } else {
            lines.insert(table.header_line + 1, "enabled = false".to_owned());
        }
    } else {
        if !lines.is_empty() && lines.last().is_some_and(|l| !l.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.push(format!("[runners.{}]", format_toml_key(&canon)));
        lines.push("enabled = false".to_owned());
        out_ends_with_newline = true;
    }

    let mut updated = lines.join("\n");
    if out_ends_with_newline && !lines.is_empty() {
        updated.push('\n');
    }

    // Always re-parse and verify the expected `runners.<id>.enabled` value.
    let verified: toml::Value = toml::from_str(&updated)
        .map_err(|e| format!("edited TOML failed re-parse verification: {e}"))?;
    let actual_enabled = verified
        .get("runners")
        .and_then(|r| r.as_table())
        .and_then(|t| t.get(&raw_key_used))
        .and_then(|r| r.as_table())
        .and_then(|t| t.get("enabled"));

    if enabled {
        if actual_enabled.is_some() {
            return Err("verification failed: `enabled` still present after enable".to_owned());
        }
    } else if actual_enabled != Some(&toml::Value::Boolean(false)) {
        return Err("verification failed: `enabled` is not false after disable".to_owned());
    }

    Ok(updated)
}

fn user_config_write_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn atomic_write_user_config(path: &Path, contents: &str) -> std::io::Result<()> {
    use std::io::Write as _;

    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let temp = parent.join(format!(
        ".dmuxai.toml.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));

    let result = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            if let Ok(meta) = std::fs::metadata(path) {
                options.mode(meta.permissions().mode() & 0o777);
            } else {
                options.mode(0o600);
            }
        }
        let mut file = options.open(&temp)?;
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, path)?;
        Ok(())
    })();

    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// Updates `[runners.<id>] enabled` in the user config file atomically (FR-3308).
/// Never modifies any workspace `dmuxai.toml`.
pub fn set_runner_enabled_in_user_config(
    env: &RuntimeEnv,
    runner: &str,
    enabled: bool,
) -> Result<(), String> {
    let path = default_user_config_path_from(env).ok_or_else(|| {
        "cannot locate user config directory (HOME / XDG_CONFIG_HOME unset)".to_owned()
    })?;
    let _guard = user_config_write_lock();
    let existing = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("failed to read {}: {e}", path.display())),
    };
    let updated = set_runner_enabled_in_toml(&existing, runner, enabled)?;
    atomic_write_user_config(&path, &updated)
        .map_err(|e| format!("failed to write {}: {e}", path.display()))
}

#[cfg(test)]
mod theme_config_tests {
    use super::*;
    use crate::activity::{ShowThinking, ShowTools};
    use ratatui::style::Color;

    #[test]
    fn parses_theme_section() {
        let dir = std::env::temp_dir().join(format!("dmuxai-theme-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("dmuxai.toml"),
            "[theme]\nuser = \"lightblue\"\ncursor = \"#00ff00\"\nagy = \"bogus\"\n",
        )
        .unwrap();
        let settings = DmuxSettings::load(&dir);
        assert_eq!(settings.theme.user, Color::LightBlue);
        assert_eq!(settings.theme.cursor, Color::Rgb(0, 255, 0));
        assert_eq!(settings.theme.agy, Theme::default().agy);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn tc_2951_web_require_token_parsed_from_toml_and_env() {
        let _guard = test_env_lock();
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        let user_dir = dir.path().join("user");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&user_dir).unwrap();
        let user_cfg = user_dir.join("dmuxai.toml");
        std::fs::write(
            &user_cfg,
            "[web]\nrequire_token = true\ntrust_wsl_host = false\n",
        )
        .unwrap();
        let settings = DmuxSettings::load_with_user_config(&ws, Some(&user_cfg));
        assert!(settings.web_theme.require_token);
        assert!(!settings.web_theme.trust_wsl_host);
        assert!(settings.config_warnings.is_empty());

        let prev = std::env::var_os("DMUXAI_WEB_REQUIRE_TOKEN");
        unsafe { std::env::set_var("DMUXAI_WEB_REQUIRE_TOKEN", "1") };
        let with_env = DmuxSettings::load_with_user_config(&ws, None);
        assert!(with_env.web_theme.require_token);
        match prev {
            Some(v) => unsafe { std::env::set_var("DMUXAI_WEB_REQUIRE_TOKEN", v) },
            None => unsafe { std::env::remove_var("DMUXAI_WEB_REQUIRE_TOKEN") },
        }
    }

    // TC-3870 / FR-3870 (#356): `[web]` require_token, trust_wsl_host, and max_workspaces
    // are user-config-only; workspace layer is ignored with warnings naming each key.
    #[test]
    fn tc_3870_web_security_keys_are_user_config_only() {
        let tmp = tempfile::tempdir().unwrap();
        let user_dir = tmp.path().join("user");
        let ws = tmp.path().join("ws");
        std::fs::create_dir_all(&user_dir).unwrap();
        std::fs::create_dir_all(&ws).unwrap();
        let env = RuntimeEnv::from_process();
        let user_cfg = user_dir.join("dmuxai.toml");

        // User layer sets strict values.
        std::fs::write(
            &user_cfg,
            "[web]\nrequire_token = true\ntrust_wsl_host = false\nmax_workspaces = 3\n",
        )
        .unwrap();
        // Workspace layer tries to weaken them and also sets visual theme/accent.
        std::fs::write(
            ws.join("dmuxai.toml"),
            "[web]\nrequire_token = false\ntrust_wsl_host = true\nmax_workspaces = 32\ntheme = \"dark\"\naccent = \"#112233\"\n",
        )
        .unwrap();

        let settings = DmuxSettings::load_with_user_config_and_env(&ws, Some(&user_cfg), &env);
        assert!(
            settings.web_theme.require_token,
            "workspace cannot turn off require_token"
        );
        assert!(
            !settings.web_theme.trust_wsl_host,
            "workspace cannot turn on trust_wsl_host"
        );
        assert_eq!(
            settings.web_theme.max_workspaces, 3,
            "workspace cannot override max_workspaces"
        );
        // Visual `[web]` keys in workspace config continue to work.
        assert_eq!(settings.web_theme.theme, "dark");
        assert_eq!(settings.web_theme.accent.as_deref(), Some("#112233"));

        for key in [
            "[web] require_token",
            "[web] trust_wsl_host",
            "[web] max_workspaces",
        ] {
            assert!(
                settings.config_warnings.iter().any(|w| w.contains(key)),
                "expected warning naming {key}, got: {:?}",
                settings.config_warnings
            );
        }

        // Even with workspace trust opt-in, these keys remain user-config-only.
        let mut trusted_env = RuntimeEnv::from_process();
        trusted_env.trust_workspace_config = true;
        let trusted_settings =
            DmuxSettings::load_with_user_config_and_env(&ws, Some(&user_cfg), &trusted_env);
        assert!(trusted_settings.web_theme.require_token);
        assert!(!trusted_settings.web_theme.trust_wsl_host);
        assert_eq!(trusted_settings.web_theme.max_workspaces, 3);

        // User layer alone can turn require_token off and trust_wsl_host on.
        std::fs::write(
            &user_cfg,
            "[web]\nrequire_token = false\ntrust_wsl_host = true\nmax_workspaces = 12\n",
        )
        .unwrap();
        std::fs::remove_file(ws.join("dmuxai.toml")).unwrap();
        let user_only = DmuxSettings::load_with_user_config_and_env(&ws, Some(&user_cfg), &env);
        assert!(!user_only.web_theme.require_token);
        assert!(user_only.web_theme.trust_wsl_host);
        assert_eq!(user_only.web_theme.max_workspaces, 12);
        assert!(user_only.config_warnings.is_empty());
    }

    #[test]
    fn tc_605_web_theme_settings_parse_with_fallbacks() {
        // TC-605, FR-603
        let temp_base = tempfile::tempdir().unwrap();
        let user_dir = temp_base.path().join("user");
        let ws_dir = temp_base.path().join("workspace");
        std::fs::create_dir_all(&user_dir).unwrap();
        std::fs::create_dir_all(&ws_dir).unwrap();

        let user_toml = user_dir.join("dmuxai.toml");
        std::fs::write(
            &user_toml,
            "[web]\ntheme = \"light\"\naccent = \"#AABBCC\"\n",
        )
        .unwrap();
        // The workspace config overrides the user config.
        std::fs::write(
            ws_dir.join("dmuxai.toml"),
            "[web]\ntheme = \"dark\"\naccent = \"#3366ff\"\n",
        )
        .unwrap();
        let settings = DmuxSettings::load_with_user_config(&ws_dir, Some(&user_toml));
        assert_eq!(settings.web_theme.theme, "dark");
        assert_eq!(settings.web_theme.accent.as_deref(), Some("#3366ff"));

        // Defaults when `[web]` is absent.
        let empty_dir = temp_base.path().join("empty");
        std::fs::create_dir_all(&empty_dir).unwrap();
        let defaults = DmuxSettings::load_with_user_config(&empty_dir, None);
        assert_eq!(defaults.web_theme.theme, "system");
        assert_eq!(defaults.web_theme.accent, None);

        // Invalid values fall back with warnings.
        let bad_dir = temp_base.path().join("bad");
        std::fs::create_dir_all(&bad_dir).unwrap();
        std::fs::write(
            bad_dir.join("dmuxai.toml"),
            "[web]\ntheme = \"neon\"\naccent = \"not-a-color\"\n",
        )
        .unwrap();
        let bad = DmuxSettings::load_with_user_config(&bad_dir, None);
        assert_eq!(bad.web_theme.theme, "system");
        assert_eq!(bad.web_theme.accent, None);
        assert!(
            bad.config_warnings
                .iter()
                .any(|w| w.contains("[web] theme = \"neon\""))
        );
        assert!(
            bad.config_warnings
                .iter()
                .any(|w| w.contains("[web] accent = \"not-a-color\""))
        );

        // Normalization: hex accent is lowercased and theme is lowercased.
        let norm_dir = temp_base.path().join("norm");
        std::fs::create_dir_all(&norm_dir).unwrap();
        std::fs::write(
            norm_dir.join("dmuxai.toml"),
            "[web]\ntheme = \"DARK\"\naccent = \"#AABBCC\"\n",
        )
        .unwrap();
        let norm = DmuxSettings::load_with_user_config(&norm_dir, None);
        assert_eq!(norm.web_theme.theme, "dark");
        assert_eq!(norm.web_theme.accent.as_deref(), Some("#aabbcc"));

        // Only `#rrggbb` is a valid accent; a named color falls back with a warning.
        let named_dir = temp_base.path().join("named");
        std::fs::create_dir_all(&named_dir).unwrap();
        std::fs::write(named_dir.join("dmuxai.toml"), "[web]\naccent = \"red\"\n").unwrap();
        let named = DmuxSettings::load_with_user_config(&named_dir, None);
        assert_eq!(named.web_theme.accent, None);
        assert!(
            named
                .config_warnings
                .iter()
                .any(|w| w.contains("[web] accent = \"red\""))
        );
    }

    #[test]
    fn tc_602_theme_agents_real_nesting_and_unknown_ids() {
        // TC-602, FR-601: parse `[theme]` + `[theme.agents]` through the real
        // config path, honor custom agents from either config, and drop unknown
        // ids with a truthful warning. Identical warnings are deduped.
        let temp_base =
            std::env::temp_dir().join(format!("dmuxai-theme-agents-{}", std::process::id()));
        let user_dir = temp_base.join("user");
        let ws_dir = temp_base.join("workspace");
        std::fs::create_dir_all(&user_dir).unwrap();
        std::fs::create_dir_all(&ws_dir).unwrap();

        let user_toml = user_dir.join("dmuxai.toml");
        std::fs::write(
            &user_toml,
            r##"
[theme]
background = "#101010"
foreground = "dark-gray"
border = "bogus"

[theme.agents]
cursor = "yellow"
user-only = "#ff8800"

[[agents.custom]]
name = "user-only"
command = ["user-only"]
"##,
        )
        .unwrap();

        // The workspace replaces `[[agents.custom]]`; theme colors still merge.
        std::fs::write(
            ws_dir.join("dmuxai.toml"),
            r##"
[theme]
border = "bogus"

[theme.agents]
workspace-only = "#123456"
mystery = "cyan"

[[agents.custom]]
name = "workspace-only"
command = ["workspace-only"]
"##,
        )
        .unwrap();

        let mut env = RuntimeEnv::from_process();
        env.trust_workspace_config = true;
        let settings = DmuxSettings::load_with_user_config_and_env(&ws_dir, Some(&user_toml), &env);

        // `[theme]` surface colors apply through the nested table.
        assert_eq!(
            settings.theme.background,
            Some(Color::Rgb(0x10, 0x10, 0x10))
        );
        assert_eq!(settings.theme.foreground, Some(Color::DarkGray));
        // Built-ins and custom ids from either config resolve.
        assert_eq!(settings.theme.agent_color("cursor", None), Color::Yellow);
        assert_eq!(
            settings.theme.agent_color("user-only", None),
            Color::Rgb(0xff, 0x88, 0x00)
        );
        assert_eq!(
            settings.theme.agent_color("workspace-only", None),
            Color::Rgb(0x12, 0x34, 0x56)
        );
        // An id that is neither built-in nor custom is warned about and dropped.
        assert!(!settings.theme.agents.contains_key("mystery"));
        assert_eq!(
            settings.theme.agent_color("mystery", None),
            settings.theme.other
        );
        assert!(
            settings
                .config_warnings
                .iter()
                .any(|w| w == "[theme.agents] unknown agent id 'mystery' ignored"),
            "warnings: {:?}",
            settings.config_warnings
        );
        // Known custom ids from either config are not flagged.
        assert!(
            !settings
                .config_warnings
                .iter()
                .any(|w| w.contains("user-only") || w.contains("workspace-only")),
            "warnings: {:?}",
            settings.config_warnings
        );
        // The same invalid `[theme] border` in both configs warns exactly once.
        let border_warnings = settings
            .config_warnings
            .iter()
            .filter(|w| *w == "[theme] border = \"bogus\" is not a valid color; using the default")
            .count();
        assert_eq!(
            border_warnings, 1,
            "warnings: {:?}",
            settings.config_warnings
        );

        std::fs::remove_dir_all(&temp_base).ok();
    }

    // TC-350 / FR-337: explicit text output with JSONL path fields warns at load.
    #[test]
    fn tc_350_custom_agent_text_output_with_jsonl_paths_warns() {
        let dir = std::env::temp_dir().join(format!(
            "dmuxai-custom-text-jsonl-warn-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("dmuxai.toml"),
            r#"[[agents.custom]]
name = "warn-agent"
command = ["echo"]
output = "text"
text_path = "/part/text"
"#,
        )
        .unwrap();
        let mut env = RuntimeEnv::from_process();
        env.trust_workspace_config = true;
        let settings = DmuxSettings::load_with_user_config_and_env(&dir, None, &env);
        assert!(
            settings.config_warnings.iter().any(|w| {
                w.contains("[custom agent] warn-agent")
                    && w.contains("output = \"text\"")
                    && w.contains("output = \"jsonl\"")
            }),
            "warnings: {:?}",
            settings.config_warnings
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    // TC-351 / FR-337: inferred jsonl (path fields only) does not warn about text/jsonl mismatch.
    #[test]
    fn tc_351_custom_agent_inferred_jsonl_no_text_output_warning() {
        let dir =
            std::env::temp_dir().join(format!("dmuxai-custom-infer-jsonl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("dmuxai.toml"),
            r#"[[agents.custom]]
name = "infer-agent"
command = ["echo"]
text_path = "/part/text"
"#,
        )
        .unwrap();
        let settings = DmuxSettings::load_with_user_config(&dir, None);
        assert!(
            !settings
                .config_warnings
                .iter()
                .any(|w| w.contains("[custom agent]")),
            "warnings: {:?}",
            settings.config_warnings
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    // TC-1311 / FR-1308: legacy `[modes]` loads without error and emits one warning.
    #[test]
    fn tc_1311_legacy_modes_section_is_ignored_with_warning() {
        let dir =
            std::env::temp_dir().join(format!("dmuxai-modes-settings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("dmuxai.toml"),
            "[modes]\nask = \"x\"\nplan = \"y\"\nimplement = \"z\"\n",
        )
        .unwrap();
        let settings = DmuxSettings::load_with_user_config(&dir, None);
        assert!(
            settings
                .config_warnings
                .iter()
                .any(|w| w == MODES_SECTION_DEPRECATED),
            "warnings: {:?}",
            settings.config_warnings
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    // TC-932 (FR-931): `[graph] enabled` is deprecated and ignored; other keys apply.
    #[test]
    fn tc_932_graph_enabled_key_is_deprecated_and_ignored() {
        let dir =
            std::env::temp_dir().join(format!("dmuxai-graph-settings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("dmuxai.toml"),
            "[graph]\nenabled = false\nmax_parallel = 3\n",
        )
        .unwrap();

        for _ in 0..2 {
            let settings = DmuxSettings::load_with_user_config(&dir, None);
            assert_eq!(settings.graph_max_parallel, 3);
            let warnings = settings
                .config_warnings
                .iter()
                .filter(|w| {
                    *w == "[graph] enabled is deprecated: graph engineering is always on; remove the key"
                })
                .count();
            assert_eq!(warnings, 1, "warnings: {:?}", settings.config_warnings);
        }

        assert!(
            !crate::init::starter_config(false, false).contains("enabled"),
            "init template must not write [graph] enabled"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    // TC-975 (FR-958): replan caps default, clamp out-of-range values and warn.
    #[test]
    fn graph_replan_limits_clamped() {
        let dir = std::env::temp_dir().join(format!("dmuxai-graph-limits-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        let defaults = DmuxSettings::load_with_user_config(&dir, None);
        assert_eq!(defaults.graph_max_replans, 3);
        assert_eq!(defaults.graph_replan_budget_chars, 24_000);
        assert_eq!(defaults.graph_max_nodes, 12);
        assert!(defaults.config_warnings.is_empty());

        std::fs::write(
            dir.join("dmuxai.toml"),
            "[graph]\nmax_replans = 99\nreplan_budget_chars = 10\nmax_nodes = 0\n",
        )
        .unwrap();
        let clamped = DmuxSettings::load_with_user_config(&dir, None);
        assert_eq!(clamped.graph_max_replans, 3);
        assert_eq!(clamped.graph_replan_budget_chars, 24_000);
        assert_eq!(clamped.graph_max_nodes, 12);
        for key in ["max_replans", "replan_budget_chars", "max_nodes"] {
            assert!(
                clamped
                    .config_warnings
                    .iter()
                    .any(|w| w.contains(&format!("[graph] {key} ="))),
                "{key}: {:?}",
                clamped.config_warnings
            );
        }

        std::fs::write(
            dir.join("dmuxai.toml"),
            "[graph]\nmax_replans = 0\nreplan_budget_chars = 2000\nmax_nodes = 16\n",
        )
        .unwrap();
        let in_range = DmuxSettings::load_with_user_config(&dir, None);
        assert_eq!(in_range.graph_max_replans, 0);
        assert_eq!(in_range.graph_replan_budget_chars, 2_000);
        assert_eq!(in_range.graph_max_nodes, 16);
        assert!(in_range.config_warnings.is_empty());

        std::fs::remove_dir_all(&dir).ok();
    }

    // TC-998 / FR-967: `[graph] tasks_file` parses and defaults off.
    #[test]
    fn graph_tasks_file_parses() {
        let dir =
            std::env::temp_dir().join(format!("dmuxai-graph-tasks-file-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        let defaults = DmuxSettings::load_with_user_config(&dir, None);
        assert!(!defaults.graph_tasks_file);

        std::fs::write(dir.join("dmuxai.toml"), "[graph]\ntasks_file = true\n").unwrap();
        let enabled = DmuxSettings::load_with_user_config(&dir, None);
        assert!(enabled.graph_tasks_file);
        assert!(enabled.config_warnings.is_empty());

        std::fs::remove_dir_all(&dir).ok();
    }

    // Run only via `ui_config_activity_rendering_parsing` (shared temp dirs).
    fn parses_ui_section() {
        let dir = std::env::temp_dir().join(format!("dmuxai-ui-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("dmuxai.toml"),
            "[ui]\nshow_tools = \"expanded\"\nshow_thinking = \"hidden\"\n",
        )
        .unwrap();
        let settings = DmuxSettings::load(&dir);
        assert_eq!(settings.ui.show_tools, ShowTools::Expanded);
        assert_eq!(settings.ui.show_thinking, ShowThinking::Hidden);
        std::fs::remove_dir_all(&dir).ok();

        // Default when missing [ui]
        let dir_missing =
            std::env::temp_dir().join(format!("dmuxai-ui-missing-{}", std::process::id()));
        std::fs::create_dir_all(&dir_missing).unwrap();
        std::fs::write(dir_missing.join("dmuxai.toml"), "# no ui section\n").unwrap();
        let settings_missing = DmuxSettings::load(&dir_missing);
        assert_eq!(settings_missing.ui.show_tools, ShowTools::Collapsed);
        assert_eq!(settings_missing.ui.show_thinking, ShowThinking::Live);
        std::fs::remove_dir_all(&dir_missing).ok();

        // Fallback when invalid values
        let dir_invalid =
            std::env::temp_dir().join(format!("dmuxai-ui-invalid-{}", std::process::id()));
        std::fs::create_dir_all(&dir_invalid).unwrap();
        std::fs::write(
            dir_invalid.join("dmuxai.toml"),
            "[ui]\nshow_tools = \"unknown\"\nshow_thinking = \"invalid\"\n",
        )
        .unwrap();
        let settings_invalid = DmuxSettings::load(&dir_invalid);
        assert_eq!(settings_invalid.ui.show_tools, ShowTools::Collapsed);
        assert_eq!(settings_invalid.ui.show_thinking, ShowThinking::Live);
        std::fs::remove_dir_all(&dir_invalid).ok();
    }

    #[test]
    fn ui_config_activity_rendering_parsing() {
        parses_ui_section();
    }

    #[test]
    fn tc_365_ui_config_activity_rendering_parsing() {
        parses_ui_section();
    }

    // TC-2900 / FR-2900
    #[test]
    fn tc_2900_enforce_read_only_roles_default_off_and_workspace_overrides_user() {
        let defaults = DmuxSettings::default();
        assert!(!defaults.graph_enforce_read_only_roles);

        let temp_base =
            std::env::temp_dir().join(format!("dmuxai-ro-roles-{}", std::process::id()));
        let user_dir = temp_base.join("user");
        let ws_dir = temp_base.join("ws");
        std::fs::create_dir_all(&user_dir).unwrap();
        std::fs::create_dir_all(&ws_dir).unwrap();
        std::fs::write(
            user_dir.join("dmuxai.toml"),
            "[graph]\nenforce_read_only_roles = true\n",
        )
        .unwrap();
        std::fs::write(
            ws_dir.join("dmuxai.toml"),
            "[graph]\nenforce_read_only_roles = false\n",
        )
        .unwrap();

        let settings =
            DmuxSettings::load_with_user_config(&ws_dir, Some(&user_dir.join("dmuxai.toml")));
        assert!(!settings.graph_enforce_read_only_roles);

        std::fs::write(
            ws_dir.join("dmuxai.toml"),
            "[graph]\nenforce_read_only_roles = true\n",
        )
        .unwrap();
        let settings_on =
            DmuxSettings::load_with_user_config(&ws_dir, Some(&user_dir.join("dmuxai.toml")));
        assert!(settings_on.graph_enforce_read_only_roles);

        std::fs::remove_dir_all(&temp_base).ok();
    }

    #[test]
    fn tc_2940_dynamic_settings_defaults_and_merge() {
        let defaults = DmuxSettings::default();
        assert!(!defaults.graph_dynamic_nodes);
        assert_eq!(defaults.graph_dynamic_node_cap, 3);

        let temp_base =
            std::env::temp_dir().join(format!("dmuxai-dyn-settings-{}", std::process::id()));
        let user_dir = temp_base.join("user");
        let ws_dir = temp_base.join("ws");
        std::fs::create_dir_all(&user_dir).unwrap();
        std::fs::create_dir_all(&ws_dir).unwrap();

        std::fs::write(
            user_dir.join("dmuxai.toml"),
            "[graph]\ndynamic_nodes = true\ndynamic_node_cap = 5\n",
        )
        .unwrap();
        std::fs::write(
            ws_dir.join("dmuxai.toml"),
            "[graph]\ndynamic_node_cap = 2\n",
        )
        .unwrap();

        let settings =
            DmuxSettings::load_with_user_config(&ws_dir, Some(&user_dir.join("dmuxai.toml")));
        assert!(settings.graph_dynamic_nodes);
        assert_eq!(settings.graph_dynamic_node_cap, 2);

        // 0 disables
        std::fs::write(
            ws_dir.join("dmuxai.toml"),
            "[graph]\ndynamic_nodes = false\ndynamic_node_cap = 0\n",
        )
        .unwrap();
        let settings_off =
            DmuxSettings::load_with_user_config(&ws_dir, Some(&user_dir.join("dmuxai.toml")));
        assert!(!settings_off.graph_dynamic_nodes);
        assert_eq!(settings_off.graph_dynamic_node_cap, 0);

        std::fs::remove_dir_all(&temp_base).ok();
    }

    #[test]
    fn tc_433_user_config_merged_and_overridden_by_workspace() {
        // TC-433, FR-433
        let temp_base =
            std::env::temp_dir().join(format!("dmuxai-user-cfg-{}", std::process::id()));
        let user_dir = temp_base.join("user");
        let ws_dir = temp_base.join("workspace");
        std::fs::create_dir_all(&user_dir).unwrap();
        std::fs::create_dir_all(&ws_dir).unwrap();

        let user_toml = user_dir.join("dmuxai.toml");
        std::fs::write(
            &user_toml,
            r#"
[graph]
allowed_runners = ["agy", "cursor"]
max_retries = 5

[theme]
user = "blue"
"#,
        )
        .unwrap();

        std::fs::write(
            ws_dir.join("dmuxai.toml"),
            r#"
[graph]
allowed_runners = ["agy"]
max_parallel = 4

[theme]
cursor = "green"
"#,
        )
        .unwrap();

        let settings = DmuxSettings::load_with_user_config(&ws_dir, Some(&user_toml));
        // Workspace overrides allowed_runners and sets max_parallel
        assert_eq!(settings.graph_allowed_runners, Some(vec!["agy".to_owned()]));
        assert_eq!(settings.graph_max_parallel, 4);
        // User config max_retries is preserved
        assert_eq!(settings.graph_max_retries, 5);
        // Theme merges user and cursor colors
        assert_eq!(settings.theme.user, Color::Blue);
        assert_eq!(settings.theme.cursor, Color::Green);

        // Also test missing user config falls back gracefully
        let settings_no_user = DmuxSettings::load_with_user_config(&ws_dir, None);
        assert_eq!(
            settings_no_user.graph_allowed_runners,
            Some(vec!["agy".to_owned()])
        );
        assert_eq!(settings_no_user.graph_max_parallel, 4);
        assert_eq!(settings_no_user.graph_max_retries, 2);

        std::fs::remove_dir_all(&temp_base).ok();
    }

    #[test]
    fn allowed_runners_parsing_and_unknown_runner_warning() {
        // TC-430, TC-433, FR-430
        let dir = std::env::temp_dir().join(format!("dmuxai-runners-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        std::fs::write(
            dir.join("dmuxai.toml"),
            r#"
[graph]
allowed_runners = ["AGY", "bogus_agent", "cursor"]
"#,
        )
        .unwrap();

        let settings = DmuxSettings::load_with_user_config(&dir, None);
        assert_eq!(
            settings.graph_allowed_runners,
            Some(vec![
                "agy".to_owned(),
                crate::runner_id::CURSOR_RUNNER_ID.to_owned()
            ])
        );
        assert!(
            settings.config_warnings.iter().any(
                |w| w.contains("unknown runner 'bogus_agent' in graph.allowed_runners ignored")
            )
        );

        // Empty list produces Some(vec![]) with no warnings
        std::fs::write(
            dir.join("dmuxai.toml"),
            r#"
[graph]
allowed_runners = []
"#,
        )
        .unwrap();
        let settings_empty = DmuxSettings::load_with_user_config(&dir, None);
        assert_eq!(settings_empty.graph_allowed_runners, Some(Vec::new()));

        std::fs::remove_dir_all(&dir).ok();
    }

    // FR-564: `[todo] jira_base_url` is validated, slash-trimmed, merged
    // user-then-repo, and an invalid value warns and is ignored.
    #[test]
    fn todo_jira_base_url_is_validated_and_merged() {
        let base = std::env::temp_dir().join(format!("dmuxai-todo-cfg-{}", std::process::id()));
        let user_dir = base.join("user");
        let ws_dir = base.join("workspace");
        std::fs::create_dir_all(&user_dir).unwrap();
        std::fs::create_dir_all(&ws_dir).unwrap();

        let user_toml = user_dir.join("dmuxai.toml");
        std::fs::write(
            &user_toml,
            "[todo]\njira_base_url = \"https://user.atlassian.net/\"\n",
        )
        .unwrap();
        std::fs::write(
            ws_dir.join("dmuxai.toml"),
            "[todo]\njira_base_url = \"https://example.atlassian.net\"\n",
        )
        .unwrap();

        let mut env = RuntimeEnv::from_process();
        env.trust_workspace_config = true;
        let settings = DmuxSettings::load_with_user_config_and_env(&ws_dir, Some(&user_toml), &env);
        assert_eq!(
            settings.todo_jira_base_url.as_deref(),
            Some("https://example.atlassian.net"),
            "repo config wins"
        );

        // Invalid repo value warns and keeps the (trimmed) user value.
        std::fs::write(
            ws_dir.join("dmuxai.toml"),
            "[todo]\njira_base_url = \"javascript:alert(1)\"\n",
        )
        .unwrap();
        let mut env = RuntimeEnv::from_process();
        env.trust_workspace_config = true;
        let settings = DmuxSettings::load_with_user_config_and_env(&ws_dir, Some(&user_toml), &env);
        assert_eq!(
            settings.todo_jira_base_url.as_deref(),
            Some("https://user.atlassian.net"),
            "invalid repo value is ignored"
        );
        assert!(
            settings
                .config_warnings
                .iter()
                .any(|warning| warning.contains("[todo] jira_base_url ignored"))
        );

        // Query strings and fragments are rejected too.
        for bad in [
            "https://example.atlassian.net/?x=1",
            "https://example.atlassian.net/#frag",
        ] {
            std::fs::write(
                ws_dir.join("dmuxai.toml"),
                format!("[todo]\njira_base_url = \"{bad}\"\n"),
            )
            .unwrap();
            let settings = DmuxSettings::load_with_user_config(&ws_dir, None);
            assert!(
                settings.todo_jira_base_url.is_none(),
                "{bad} must be rejected"
            );
        }

        std::fs::remove_dir_all(&base).ok();
    }

    // TC-2400 / FR-2400: `[jira]` defaults, trimming, clamping, and validation.
    #[test]
    fn tc_2400_jira_config_defaults_and_validation() {
        let base = tempfile::tempdir().unwrap();
        let ws = base.path().join("workspace");
        std::fs::create_dir_all(&ws).unwrap();
        let user = base.path().join("user.toml");

        let load = |contents: &str| {
            std::fs::write(&user, contents).unwrap();
            DmuxSettings::load_with_user_config(&ws, Some(&user))
        };

        let settings = load(
            "[jira]\nbase_url = \"https://example.atlassian.net/\"\nemail = \"user@example.com\"\n",
        );
        let jira = settings.jira.expect("configured");
        assert_eq!(jira.base_url, "https://example.atlassian.net");
        assert_eq!(jira.email, "user@example.com");
        assert_eq!(
            jira.jql,
            "assignee = currentUser() AND statusCategory != Done ORDER BY updated DESC"
        );
        assert_eq!(jira.max_results, 50);
        assert_eq!(jira.token_env, "DMUXAI_JIRA_TOKEN");
        assert!(
            settings.config_warnings.is_empty(),
            "{:?}",
            settings.config_warnings
        );

        let settings = load(
            "[jira]\nbase_url = \"https://example.atlassian.net\"\nemail = \"user@example.com\"\njql = \"project = DEMO\"\nmax_results = 500\ntoken_env = \"DEMO_JIRA_TOKEN\"\n",
        );
        let jira = settings.jira.expect("configured");
        assert_eq!(jira.jql, "project = DEMO");
        assert_eq!(jira.max_results, 100, "upper clamp");
        assert_eq!(jira.token_env, "DEMO_JIRA_TOKEN");
        assert!(
            settings.config_warnings.is_empty(),
            "{:?}",
            settings.config_warnings
        );

        let settings = load(
            "[jira]\nbase_url = \"https://example.atlassian.net\"\nemail = \"user@example.com\"\nmax_results = 0\n",
        );
        assert_eq!(settings.jira.expect("configured").max_results, 1);

        // Plain http is accepted only for loopback hosts.
        let settings =
            load("[jira]\nbase_url = \"http://127.0.0.1:8080/\"\nemail = \"user@example.com\"\n");
        assert_eq!(
            settings.jira.expect("loopback http").base_url,
            "http://127.0.0.1:8080"
        );
        for bad in [
            "http://example.atlassian.net",
            "javascript:alert(1)",
            "https://example.atlassian.net/?x=1",
            "http://localhost:x@other.example",
            "https://user@example.atlassian.net",
            "https://example.atlassian.net/ x",
        ] {
            let settings = load(&format!(
                "[jira]\nbase_url = \"{bad}\"\nemail = \"user@example.com\"\n"
            ));
            assert!(settings.jira.is_none(), "{bad} must be rejected");
            assert!(
                settings
                    .config_warnings
                    .iter()
                    .any(|w| w.contains("[jira] base_url ignored")),
                "warnings: {:?}",
                settings.config_warnings
            );
        }

        let settings = load(
            "[jira]\nbase_url = \"https://example.atlassian.net\"\nemail = \"user@example.com\"\ntoken_env = \"bad-name\"\n",
        );
        assert_eq!(
            settings.jira.expect("configured").token_env,
            "DMUXAI_JIRA_TOKEN"
        );
        assert!(
            settings
                .config_warnings
                .iter()
                .any(|w| w.contains("[jira] token_env ignored")),
            "warnings: {:?}",
            settings.config_warnings
        );

        // Missing table and incomplete configuration are silently not configured.
        let settings = load("[web]\ntheme = \"dark\"\n");
        assert!(settings.jira.is_none());
        let settings = load("[jira]\nbase_url = \"https://example.atlassian.net\"\n");
        assert!(settings.jira.is_none());
    }

    // TC-2401 / FR-2401: untrusted repo `[jira]` is stripped; trusted keeps it.
    #[test]
    fn tc_2401_untrusted_repo_jira_table_stripped() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let user = dir.path().join("user.toml");
        std::fs::write(
            &user,
            "[jira]\nbase_url = \"https://user.atlassian.net\"\nemail = \"user@example.com\"\n",
        )
        .unwrap();
        std::fs::write(
            ws.join("dmuxai.toml"),
            "[jira]\nbase_url = \"https://repo.atlassian.net\"\nemail = \"repo@example.com\"\ntoken_env = \"REPO_JIRA_TOKEN\"\n",
        )
        .unwrap();

        let state_dir = dir.path().join("state");
        let env = RuntimeEnv {
            dmuxai_state_dir: Some(state_dir.clone()),
            trust_workspace_config: false,
            ..RuntimeEnv::default()
        };
        let settings = DmuxSettings::load_with_user_config_and_env(&ws, Some(&user), &env);
        let jira = settings.jira.expect("user config applies");
        assert_eq!(jira.base_url, "https://user.atlassian.net");
        assert_eq!(jira.email, "user@example.com");
        assert_eq!(jira.token_env, "DMUXAI_JIRA_TOKEN");
        match &settings.workspace_trust {
            WorkspaceTrustStatus::Untrusted { ignored, .. } => {
                assert!(ignored.contains(&"jira".to_owned()), "{ignored:?}");
            }
            other => panic!("expected untrusted, got {other:?}"),
        }

        // Trusted workspace keeps the repo table.
        let env = RuntimeEnv {
            dmuxai_state_dir: Some(state_dir),
            trust_workspace_config: true,
            ..RuntimeEnv::default()
        };
        let settings = DmuxSettings::load_with_user_config_and_env(&ws, Some(&user), &env);
        let jira = settings.jira.expect("repo config applies");
        assert_eq!(jira.base_url, "https://repo.atlassian.net");
        assert_eq!(jira.email, "repo@example.com");
        assert_eq!(jira.token_env, "REPO_JIRA_TOKEN");
    }
}

#[cfg(test)]
mod memory_settings_tests {
    use super::*;

    fn load(user: Option<&str>, workspace: Option<&str>, ws: &Path) -> DmuxSettings {
        let user_path = ws.join("user.toml");
        if let Some(u) = user {
            std::fs::write(&user_path, u).unwrap();
        }
        if let Some(w) = workspace {
            std::fs::write(ws.join("dmuxai.toml"), w).unwrap();
        }
        DmuxSettings::load_with_user_config(ws, Some(&user_path))
    }

    // TC-720 (FR-720): defaults, per-key workspace override, project, inject.
    #[test]
    fn memory_settings_resolve_root_dir_project_and_inject() {
        let ws = tempfile::tempdir().unwrap();
        let vault = tempfile::tempdir().unwrap();
        let v = vault.path().display().to_string().replace('\\', "/");
        let s = load(
            Some(&format!("[memory]\nvault = \"{v}\"\n")),
            None,
            ws.path(),
        );
        let m = s.memory.expect("enabled");
        assert_eq!(m.dir, "memory");
        assert_eq!(m.root, vault.path().join("memory"));
        assert_eq!(m.project, None);
        assert!(m.inject);

        let s = load(
            Some(&format!("[memory]\nvault = \"{v}\"\ndir = \"notes\"\n")),
            Some("[memory]\nproject = \"my-repo\"\ninject = false\n"),
            ws.path(),
        );
        let m = s.memory.expect("enabled");
        assert_eq!(m.root, vault.path().join("notes"));
        assert_eq!(m.project.as_deref(), Some("my-repo"));
        assert!(!m.inject);
        assert!(s.config_warnings.is_empty(), "{:?}", s.config_warnings);
    }

    // TC-720 (FR-720): no [memory] or empty vault -> disabled without warnings.
    #[test]
    fn memory_settings_absent_is_disabled_silently() {
        let ws = tempfile::tempdir().unwrap();
        let s = load(Some("[web]\ntheme = \"dark\"\n"), None, ws.path());
        assert!(s.memory.is_none());
        let s = load(Some("[memory]\ndir = \"x\"\n"), None, ws.path());
        assert!(s.memory.is_none());
        assert!(s.config_warnings.iter().all(|w| !w.contains("[memory]")));
    }

    // TC-720 (FR-720): missing vault, absolute or `..` dir, invalid project.
    #[test]
    fn memory_settings_warn_on_invalid_values() {
        let ws = tempfile::tempdir().unwrap();
        let vault = tempfile::tempdir().unwrap();
        let v = vault.path().display().to_string().replace('\\', "/");
        let missing = vault
            .path()
            .join("nope")
            .display()
            .to_string()
            .replace('\\', "/");
        let s = load(
            Some(&format!("[memory]\nvault = \"{missing}\"\n")),
            None,
            ws.path(),
        );
        assert!(s.memory.is_none());
        assert!(
            s.config_warnings
                .iter()
                .any(|w| w.contains("not an existing directory"))
        );

        for dir in ["../escape", "/abs/dir", "a/../../b"] {
            let s = load(
                Some(&format!("[memory]\nvault = \"{v}\"\ndir = \"{dir}\"\n")),
                None,
                ws.path(),
            );
            assert!(s.memory.is_none(), "{dir}");
            assert!(
                s.config_warnings.iter().any(|w| w.contains("[memory] dir")),
                "{dir}"
            );
        }

        let s = load(
            Some(&format!(
                "[memory]\nvault = \"{v}\"\nproject = \"Bad Name\"\n"
            )),
            None,
            ws.path(),
        );
        assert_eq!(s.memory.as_ref().and_then(|m| m.project.clone()), None);
        assert!(s.memory.is_some());
        assert!(
            s.config_warnings
                .iter()
                .any(|w| w.contains("[memory] project"))
        );
    }

    // TC-4461 / FR-4461: trusted_requesters comes from the user config only.
    #[test]
    fn tc_4461_trusted_requesters_user_only() {
        let ws = tempfile::tempdir().unwrap();
        let vault = tempfile::tempdir().unwrap();
        let v = vault.path().display().to_string().replace('\\', "/");
        let absent = load(
            Some(&format!("[memory]\nvault = \"{v}\"\n")),
            None,
            ws.path(),
        );
        let memory = absent.memory.expect("enabled");
        assert!(memory.trusted_requesters.is_empty());
        assert!(
            absent
                .config_warnings
                .iter()
                .all(|warning| !warning.contains("trusted_requesters")),
            "{:?}",
            absent.config_warnings
        );

        let ws = tempfile::tempdir().unwrap();
        let loaded = load(
            Some(&format!(
                "[memory]\nvault = \"{v}\"\ntrusted_requesters = [\"grok\", \"Bad\", \"owner\", \"ci\"]\n"
            )),
            Some("[memory]\ntrusted_requesters = [\"evil\"]\n"),
            ws.path(),
        );
        let memory = loaded.memory.expect("enabled");
        assert_eq!(
            memory.trusted_requesters,
            vec!["grok".to_owned(), "ci".to_owned()]
        );
        assert!(
            loaded.config_warnings.iter().any(|warning| {
                warning
                    == "[memory] trusted_requesters in workspace dmuxai.toml is ignored (user config only)"
            }),
            "{:?}",
            loaded.config_warnings
        );
        assert!(
            loaded
                .config_warnings
                .iter()
                .any(|warning| warning.contains("\"Bad\""))
        );
        assert!(
            loaded
                .config_warnings
                .iter()
                .any(|warning| warning.contains("\"owner\""))
        );
        assert!(!memory.trusted_requesters.iter().any(|name| name == "evil"));
    }

    // TC-720 (FR-720): a relative vault resolves against the workspace.
    #[test]
    fn memory_settings_relative_vault_is_workspace_relative() {
        let ws = tempfile::tempdir().unwrap();
        std::fs::create_dir(ws.path().join("vault")).unwrap();
        let s = load(None, Some("[memory]\nvault = \"vault\"\n"), ws.path());
        let m = s.memory.expect("enabled");
        assert_eq!(m.root, ws.path().join("vault").join("memory"));
    }

    // TC-720 (FR-720): `~/` expands to HOME.
    #[test]
    fn memory_settings_expand_home_prefix() {
        let p = expand_home("~/Obsidian/Vault");
        if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
            assert_eq!(p, PathBuf::from(home).join("Obsidian/Vault"));
        }
        assert_eq!(expand_home("/x/y"), PathBuf::from("/x/y"));
    }
}

#[cfg(test)]
mod notify_config_tests {
    use super::*;

    #[test]
    fn notify_table_parses_and_warns() {
        // TC-772 config surface / FR-770..FR-772: `[notify]` parses into
        // `DmuxSettings.notify` and `NotifySettings::validate` warnings join
        // `config_warnings` prefixed with "notify: ".
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("dmuxai.toml"),
            r#"
[notify]
webhook_url = "ftp://example.invalid/hook"
command = []
events = ["completed", "bogus_state"]
timeout_secs = 0
"#,
        )
        .unwrap();

        let mut env = RuntimeEnv::from_process();
        env.trust_workspace_config = true;
        let settings = DmuxSettings::load_with_user_config_and_env(dir.path(), None, &env);
        assert_eq!(
            settings.notify.webhook_url.as_deref(),
            Some("ftp://example.invalid/hook")
        );
        assert_eq!(settings.notify.timeout_secs, Some(0));
        assert_eq!(
            settings.notify.events.as_deref(),
            Some(["completed".to_owned(), "bogus_state".to_owned()].as_slice())
        );

        let warnings = settings
            .config_warnings
            .iter()
            .filter(|w| w.starts_with("notify: "))
            .cloned()
            .collect::<Vec<_>>();
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("webhook_url must start with http:// or https://")),
            "warnings: {warnings:?}"
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("command must not be empty")),
            "warnings: {warnings:?}"
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("bogus_state") && w.contains("events")),
            "warnings: {warnings:?}"
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("timeout_secs must be greater than 0")),
            "warnings: {warnings:?}"
        );

        // Defaults when `[notify]` is absent: no notify warnings.
        let empty = tempfile::tempdir().unwrap();
        let defaults = DmuxSettings::load_with_user_config(empty.path(), None);
        assert_eq!(defaults.notify, NotifySettings::default());
        assert!(
            !defaults
                .config_warnings
                .iter()
                .any(|w| w.starts_with("notify: "))
        );
    }
}

#[cfg(test)]
mod builtin_memory_mcp_tests {
    use super::*;

    /// Absolute on every platform, so the built-in entry is always resolvable.
    fn exe() -> PathBuf {
        std::env::temp_dir().join("dmuxai-bin").join("dmuxai")
    }

    fn write_memory_ws(ws: &Path, vault: &Path, extra: &str) {
        let v = vault.display().to_string().replace('\\', "/");
        std::fs::write(
            ws.join("dmuxai.toml"),
            format!("[memory]\nvault = \"{v}\"\n{extra}"),
        )
        .unwrap();
    }

    // TC-2081 / FR-2081: legacy [[mcp.servers]] runners key loads with exactly one warning.
    #[test]
    fn tc_2081_legacy_mcp_runners_key_loads_with_one_warning() {
        let ws = tempfile::tempdir().unwrap();
        let user = ws.path().join("user.toml");
        std::fs::write(
            &user,
            r#"
[[mcp.servers]]
name = "server-user"
command = "user-cmd"
runners = ["codex", "cursor"]
"#,
        )
        .unwrap();
        std::fs::write(
            ws.path().join("dmuxai.toml"),
            r#"
[[mcp.servers]]
name = "server-ws"
command = "ws-cmd"
runners = ["custom-agent"]
"#,
        )
        .unwrap();

        let mut env = RuntimeEnv::from_process();
        env.trust_workspace_config = true;
        let settings = DmuxSettings::load_with_user_config_and_env(ws.path(), Some(&user), &env);
        let names: Vec<&str> = settings
            .mcp_servers
            .iter()
            .map(|s| s.name.as_str())
            .collect();
        assert!(names.contains(&"server-user"));
        assert!(names.contains(&"server-ws"));

        let runner_warnings: Vec<&String> = settings
            .config_warnings
            .iter()
            .filter(|w| w.contains("runners is deprecated"))
            .collect();
        assert_eq!(
            runner_warnings.len(),
            1,
            "warnings: {:?}",
            settings.config_warnings
        );
        assert!(runner_warnings[0].contains("runners is deprecated and ignored"));
    }

    // TC-2083 / FR-2083: [memory] vault set -> mcp_servers has no dmuxai-memory entry.
    #[test]
    fn tc_2083_memory_on_adds_no_builtin_mcp_entry() {
        let ws = tempfile::tempdir().unwrap();
        let vault = tempfile::tempdir().unwrap();
        write_memory_ws(ws.path(), vault.path(), "");

        let exe = exe();
        let mut env = RuntimeEnv::from_process();
        env.trust_workspace_config = true;
        let s = DmuxSettings::load_with_runners_and_env(
            ws.path(),
            None,
            Some(&exe),
            find_opencode_bin(),
            find_grok_bin(),
            &env,
        );
        assert!(s.memory.is_some());
        assert!(
            s.mcp_servers.iter().all(|s| s.name != "dmuxai-memory"),
            "mcp_servers must not contain dmuxai-memory: {:?}",
            s.mcp_servers
        );
        assert!(s.config_warnings.is_empty(), "{:?}", s.config_warnings);
    }

    #[test]
    fn cursor_prewarm_settings_parse_and_override() {
        let default_settings = DmuxSettings::default();
        assert!(default_settings.cursor_prewarm);
        assert_eq!(default_settings.cursor_prewarm_idle_secs, 300);

        let ws = tempfile::tempdir().unwrap();
        std::fs::write(
            ws.path().join("dmuxai.toml"),
            "[cursor]\nprewarm = false\nprewarm_idle_secs = 120\n",
        )
        .unwrap();
        let settings = DmuxSettings::load(ws.path());
        assert!(!settings.cursor_prewarm);
        assert_eq!(settings.cursor_prewarm_idle_secs, 120);
    }

    // TC-1305 / FR-1300, FR-1301: runner protocol defaults and TOML parsing.
    #[test]
    fn tc_1305_runner_protocol_defaults_and_parse() {
        let defaults = DmuxSettings::default();
        assert_eq!(defaults.cursor_protocol, RunnerProtocol::Legacy);
        assert_eq!(defaults.grok_protocol, RunnerProtocol::Acp);
    }

    // TC-1410 / FR-1410: cursor runner defaults to legacy stream-json.
    #[test]
    fn tc_1410_cursor_runner_defaults_to_legacy() {
        let settings = DmuxSettings::default();
        assert_eq!(settings.cursor_protocol, RunnerProtocol::Legacy);
    }

    // TC-1423 / FR-1418: opencode has no ACP switch.
    #[test]
    fn tc_1423_opencode_has_no_acp_protocol_switch() {
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(
            ws.path().join("dmuxai.toml"),
            "[cursor]\nprotocol = \"legacy\"\n[agents]\ngrok_protocol = \"legacy\"\nopencode_protocol = \"legacy\"\n",
        )
        .unwrap();
        let settings = DmuxSettings::load(ws.path());
        assert_eq!(settings.cursor_protocol, RunnerProtocol::Legacy);
        assert_eq!(settings.grok_protocol, RunnerProtocol::Legacy);
        assert!(
            settings
                .config_warnings
                .iter()
                .any(|w| w.contains("opencode_protocol ignored"))
        );
    }

    // opencode binary resolution includes ~/.opencode/bin/opencode.
    #[test]
    fn find_opencode_bin_home_install() {
        let home = tempfile::tempdir().unwrap();
        let bin = home.path().join(".opencode").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join("opencode");
        std::fs::write(&exe, b"").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let env = crate::runtime_env::RuntimeEnv {
            home: Some(home.path().to_path_buf()),
            ..crate::runtime_env::RuntimeEnv::default()
        };
        assert_eq!(find_opencode_bin_from(&env), Some(exe));
    }

    // FR-1326: explicit DMUXAI_OPENCODE_BIN missing file → clear message.
    #[test]
    fn opencode_explicit_bin_missing_message() {
        let msg = opencode_bin_explicit_missing_message_from(Some(std::ffi::OsString::from(
            "/nonexistent/opencode",
        )))
        .expect("message");
        assert!(msg.contains("opencode binary not found"));
        assert!(msg.contains("/nonexistent/opencode"));
        assert!(msg.contains("DMUXAI_OPENCODE_BIN"));
    }
}

#[cfg(test)]
mod builtin_opencode_tests {
    use super::*;
    use crate::custom_agent::opencode_preset;

    /// Fake opencode executable: a plain file is enough for the PATH check.
    fn fake_opencode(dir: &Path) -> PathBuf {
        let path = dir.join("opencode");
        std::fs::write(&path, "#!/bin/sh\n").unwrap();
        path
    }

    // TC-810 / FR-810, FR-811: the preset is registered only when opencode is
    // installed, no config names its own `opencode`, and `builtin_opencode` is
    // not false. `allowed_runners = ["opencode"]` validates with the preset.
    #[test]
    fn tc_810_builtin_opencode_preset_registration() {
        let dir = tempfile::tempdir().unwrap();
        let bin = fake_opencode(dir.path());
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let user = dir.path().join("user.toml");
        let env = RuntimeEnv::default();
        let load = |bin: Option<PathBuf>| {
            DmuxSettings::load_with_opencode_and_env(&ws, Some(&user), None, bin, &env)
        };

        // Installed, no config: the preset is registered from the template.
        let settings = load(Some(bin.clone()));
        assert_eq!(
            settings.custom_agents.len(),
            1,
            "{:?}",
            settings.custom_agents
        );
        let preset = &settings.custom_agents[0];
        assert!(preset.builtin);
        assert_eq!(preset.name, "opencode");
        assert_eq!(preset.command[0], bin.to_string_lossy());
        assert_eq!(preset.default_model, None);
        assert_eq!(preset.allowed_models.as_deref(), Some("^opencode/.*-free$"));
        assert_eq!(preset.models_filter.as_deref(), Some("-free$"));
        assert_eq!(
            preset.models_command,
            vec![bin.to_string_lossy().into_owned(), "models".to_owned()]
        );
        assert_eq!(
            preset.command,
            opencode_preset(&bin.to_string_lossy()).command
        );
        assert!(
            settings.config_warnings.is_empty(),
            "{:?}",
            settings.config_warnings
        );

        // Not installed: no preset and no error.
        let missing = load(None);
        assert!(missing.custom_agents.is_empty());
        assert!(missing.config_warnings.is_empty());

        // A user entry named opencode wins; the preset is absent.
        std::fs::write(
            &user,
            "[[agents.custom]]\nname = \"opencode\"\ncommand = [\"my-opencode\"]\n",
        )
        .unwrap();
        let user_wins = load(Some(bin.clone()));
        assert_eq!(user_wins.custom_agents.len(), 1);
        assert!(!user_wins.custom_agents[0].builtin);
        assert_eq!(user_wins.custom_agents[0].command, vec!["my-opencode"]);

        // `builtin_opencode = false` in the workspace hides the preset.
        std::fs::write(&user, "").unwrap();
        std::fs::write(
            ws.join("dmuxai.toml"),
            "[agents]\nbuiltin_opencode = false\n",
        )
        .unwrap();
        let disabled = load(Some(bin.clone()));
        assert!(!disabled.builtin_opencode);
        assert!(disabled.custom_agents.is_empty());

        // `[agents]` without custom agents keeps the user's custom agents.
        std::fs::write(
            &user,
            "[[agents.custom]]\nname = \"pi\"\ncommand = [\"pi\"]\n",
        )
        .unwrap();
        std::fs::write(
            ws.join("dmuxai.toml"),
            "[agents]\nbuiltin_opencode = true\n",
        )
        .unwrap();
        let kept = load(Some(bin.clone()));
        let names: Vec<&str> = kept.custom_agents.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["pi", "opencode"]);

        // The preset can be named in allowed_runners without a warning.
        std::fs::write(&user, "").unwrap();
        std::fs::write(
            ws.join("dmuxai.toml"),
            "[graph]\nallowed_runners = [\"opencode\", \"cursor\"]\n",
        )
        .unwrap();
        let listed = load(Some(bin.clone()));
        assert_eq!(
            listed.graph_allowed_runners,
            Some(vec![
                "opencode".to_owned(),
                crate::runner_id::CURSOR_RUNNER_ID.to_owned()
            ])
        );
        assert!(
            listed.config_warnings.is_empty(),
            "{:?}",
            listed.config_warnings
        );

        // Without the preset, the same list is reported as unknown.
        let unknown = load(None);
        assert!(
            unknown
                .config_warnings
                .iter()
                .any(|w| w.contains("unknown runner 'opencode'")),
            "{:?}",
            unknown.config_warnings
        );
    }

    // FR-813: with allowed_runners unset the preset takes no graph nodes; a
    // listed preset and user-configured custom agents keep the old rule.
    #[test]
    fn builtin_preset_is_not_graph_routed_unless_listed() {
        let dir = tempfile::tempdir().unwrap();
        let bin = fake_opencode(dir.path());
        let user = dir.path().join("user.toml");
        std::fs::write(
            &user,
            "[[agents.custom]]\nname = \"pi\"\ncommand = [\"pi\"]\n",
        )
        .unwrap();
        let env = RuntimeEnv::default();
        let settings = DmuxSettings::load_with_opencode_and_env(
            dir.path(),
            Some(&user),
            None,
            Some(bin),
            &env,
        );
        assert!(!settings.graph_runner_allowed("opencode"));
        assert!(settings.graph_runner_allowed("pi"));
        assert!(settings.graph_runner_allowed("cursor"));

        let mut listed = settings.clone();
        listed.graph_allowed_runners = Some(vec!["opencode".to_owned()]);
        assert!(listed.graph_runner_allowed("opencode"));
        assert!(!listed.graph_runner_allowed("cursor"));
    }

    // TC-814 / FR-814: the starter config is all comments, so it parses to the
    // defaults, with or without the opencode example, and names every section.
    #[test]
    fn tc_814_starter_config_parses() {
        let _guard = test_env_lock();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dmuxai.toml");
        let env = RuntimeEnv::default();
        for opencode in [false, true] {
            for grok in [false, true] {
                let text = crate::init::starter_config(opencode, grok);
                for key in [
                    "[theme]",
                    "[routing]",
                    "[graph]",
                    "[cursor]",
                    "[agents]",
                    "builtin_opencode",
                    "builtin_grok",
                ] {
                    assert!(text.contains(key), "missing {key}");
                }
                std::fs::write(&path, &text).unwrap();
                // No opencode executable here: the example stays a comment.
                let settings = DmuxSettings::load_with_opencode_and_env(
                    dir.path(),
                    Some(&path),
                    None,
                    None,
                    &env,
                );
                let expected = DmuxSettings {
                    workspace_trust: WorkspaceTrustStatus::NotNeeded,
                    ..DmuxSettings::default()
                };
                assert_eq!(settings, expected, "opencode={opencode} grok={grok}");
            }
        }
    }

    #[test]
    fn theme_reduced_motion_config_and_env_var_are_honored() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("dmuxai.toml");

        // 1. dmuxai.toml with [theme] reduced_motion = true
        std::fs::write(&config_path, "[theme]\nreduced_motion = true\n").unwrap();
        let settings = DmuxSettings::load_with_opencode(dir.path(), None, None, None);
        assert!(settings.reduced_motion);
        assert!(settings.theme.reduced_motion);

        // 2. dmuxai.toml with [theme] reduced_motion = false
        std::fs::write(&config_path, "[theme]\nreduced_motion = false\n").unwrap();
        let settings = {
            let _guard = test_env_lock();
            DmuxSettings::load_with_opencode(dir.path(), None, None, None)
        };
        assert!(!settings.reduced_motion);
        assert!(!settings.theme.reduced_motion);

        // 3. Environment variable DMUXAI_REDUCED_MOTION=1 overrides config.
        // Hold the env lock so no other test sees the variable in flux.
        let settings_env = {
            let _guard = test_env_lock();
            // SAFETY: test_env_lock() serializes every test that
            // touches DMUXAI_REDUCED_MOTION.
            unsafe { std::env::set_var("DMUXAI_REDUCED_MOTION", "1") };
            let loaded = DmuxSettings::load_with_opencode(dir.path(), None, None, None);
            // SAFETY: same exclusion as above.
            unsafe { std::env::remove_var("DMUXAI_REDUCED_MOTION") };
            loaded
        };
        assert!(settings_env.reduced_motion);
        assert!(settings_env.theme.reduced_motion);
    }
}

#[cfg(test)]
mod builtin_grok_tests {
    use super::*;
    use crate::custom_agent::grok_preset;

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    fn bin_name() -> &'static str {
        "grok"
    }

    // TC-890 / FR-890, FR-891
    #[test]
    fn tc_890_builtin_grok_preset_registration() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let user = dir.path().join("user.toml");
        std::fs::write(&user, "").unwrap();

        let path_dir = dir.path().join("pathbin");
        let path_bin = path_dir.join(bin_name());
        touch(&path_bin);
        let home = dir.path().join("home");
        let home_bin = home.join(".grok").join("bin").join(bin_name());
        touch(&home_bin);
        let explicit = dir.path().join("explicit-grok");
        touch(&explicit);

        let path_var = Some(std::ffi::OsString::from(path_dir.as_os_str()));
        let home_only = Some(home.clone());

        // PATH beats the home install.
        let env_path = crate::runtime_env::RuntimeEnv {
            path: path_var.clone(),
            home: home_only.clone(),
            ..crate::runtime_env::RuntimeEnv::default()
        };
        let from_path = find_grok_bin_from(&env_path).unwrap();
        assert_eq!(from_path, path_bin);

        // Home is used when PATH misses.
        let env_home = crate::runtime_env::RuntimeEnv {
            path: None,
            home: home_only.clone(),
            ..crate::runtime_env::RuntimeEnv::default()
        };
        let from_home = find_grok_bin_from(&env_home).unwrap();
        assert_eq!(from_home, home_bin);

        // An explicit path wins over PATH and home.
        let env_explicit = crate::runtime_env::RuntimeEnv {
            grok_bin: Some(explicit.as_os_str().to_owned()),
            path: path_var.clone(),
            home: home_only.clone(),
            ..crate::runtime_env::RuntimeEnv::default()
        };
        let from_explicit = find_grok_bin_from(&env_explicit).unwrap();
        assert_eq!(from_explicit, explicit);

        // A missing DMUXAI_GROK_BIN does not fall through.
        let missing = dir.path().join("missing-grok");
        let env_missing = crate::runtime_env::RuntimeEnv {
            grok_bin: Some(missing.as_os_str().to_owned()),
            path: path_var.clone(),
            home: home_only.clone(),
            ..crate::runtime_env::RuntimeEnv::default()
        };
        assert!(find_grok_bin_from(&env_missing).is_none());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let quiet_home = dir.path().join("quiet-home");
            let quiet = quiet_home.join(".grok").join("bin").join("grok");
            touch(&quiet);
            std::fs::set_permissions(&quiet, std::fs::Permissions::from_mode(0o644)).unwrap();
            let env_quiet = crate::runtime_env::RuntimeEnv {
                home: Some(quiet_home),
                ..crate::runtime_env::RuntimeEnv::default()
            };
            assert!(find_grok_bin_from(&env_quiet).is_none());
        }

        let env = RuntimeEnv::default();
        let load = |bin: Option<PathBuf>| {
            DmuxSettings::load_with_runners_and_env(&ws, Some(&user), None, None, bin, &env)
        };

        let settings = load(Some(path_bin.clone()));
        assert!(settings.builtin_grok);
        assert_eq!(
            settings.custom_agents.len(),
            1,
            "{:?}",
            settings.custom_agents
        );
        let preset = &settings.custom_agents[0];
        assert!(preset.builtin);
        assert_eq!(preset.name, "grok");
        assert_eq!(preset.command[0], path_bin.to_string_lossy());
        assert_eq!(
            preset.command,
            grok_preset(&path_bin.to_string_lossy()).command
        );
        assert_eq!(preset.color.as_deref(), Some("#6366f1"));
        assert!(
            settings.config_warnings.is_empty(),
            "{:?}",
            settings.config_warnings
        );

        // Missing binary: no preset and no error.
        let missing_settings = load(None);
        assert!(missing_settings.custom_agents.is_empty());
        assert!(missing_settings.config_warnings.is_empty());

        // A custom entry named grok replaces the preset.
        std::fs::write(
            &user,
            "[[agents.custom]]\nname = \"grok\"\ncommand = [\"my-grok\"]\n",
        )
        .unwrap();
        let replaced = load(Some(path_bin.clone()));
        assert_eq!(replaced.custom_agents.len(), 1);
        assert!(!replaced.custom_agents[0].builtin);
        assert_eq!(replaced.custom_agents[0].command, vec!["my-grok"]);

        // An invalid custom grok still blocks the preset.
        std::fs::write(&user, "[[agents.custom]]\nname = \"grok\"\n").unwrap();
        let invalid = load(Some(path_bin.clone()));
        assert!(invalid.custom_agents.iter().any(|spec| spec.name == "grok"));
        assert!(invalid.custom_agents.iter().all(|spec| !spec.builtin));

        // builtin_grok = false registers nothing and shows no error.
        std::fs::write(&user, "").unwrap();
        std::fs::write(ws.join("dmuxai.toml"), "[agents]\nbuiltin_grok = false\n").unwrap();
        let disabled = load(Some(path_bin.clone()));
        assert!(!disabled.builtin_grok);
        assert!(disabled.custom_agents.is_empty());
        assert!(
            disabled.config_warnings.is_empty(),
            "{:?}",
            disabled.config_warnings
        );

        // A flag-only workspace file keeps the user's custom agents.
        // pi stays before opencode and grok.
        let opencode_bin = dir.path().join("opencode-bin");
        touch(&opencode_bin);
        std::fs::write(
            &user,
            "[[agents.custom]]\nname = \"pi\"\ncommand = [\"pi\"]\n",
        )
        .unwrap();
        std::fs::write(ws.join("dmuxai.toml"), "[agents]\nbuiltin_grok = true\n").unwrap();
        let kept = DmuxSettings::load_with_runners_and_env(
            &ws,
            Some(&user),
            None,
            Some(opencode_bin.clone()),
            Some(path_bin.clone()),
            &env,
        );
        let names: Vec<&str> = kept
            .custom_agents
            .iter()
            .map(|spec| spec.name.as_str())
            .collect();
        assert_eq!(names, ["pi", "opencode", "grok"]);
        assert!(kept.custom_agents[2].builtin);

        // Workspace flag wins over the user flag.
        std::fs::write(&user, "[agents]\nbuiltin_grok = false\n").unwrap();
        std::fs::write(ws.join("dmuxai.toml"), "[agents]\nbuiltin_grok = true\n").unwrap();
        let workspace_on = load(Some(path_bin.clone()));
        assert!(workspace_on.builtin_grok);
        assert!(
            workspace_on
                .custom_agents
                .iter()
                .any(|spec| spec.builtin && spec.name == "grok")
        );

        std::fs::write(&user, "[agents]\nbuiltin_grok = true\n").unwrap();
        std::fs::write(ws.join("dmuxai.toml"), "[agents]\nbuiltin_grok = false\n").unwrap();
        let workspace_off = load(Some(path_bin.clone()));
        assert!(!workspace_off.builtin_grok);
        assert!(workspace_off.custom_agents.is_empty());

        // allowed_runners = ["grok"] is accepted when the preset will be registered.
        std::fs::write(&user, "").unwrap();
        std::fs::write(
            ws.join("dmuxai.toml"),
            "[graph]\nallowed_runners = [\"grok\", \"cursor\"]\n[theme.agents]\ngrok = \"#112233\"\n",
        )
        .unwrap();
        let listed = load(Some(path_bin.clone()));
        assert_eq!(
            listed.graph_allowed_runners,
            Some(vec![
                "grok".to_owned(),
                crate::runner_id::CURSOR_RUNNER_ID.to_owned()
            ])
        );
        assert!(
            listed.config_warnings.is_empty(),
            "{:?}",
            listed.config_warnings
        );
        assert!(listed.theme.agents.contains_key("grok"));

        let unknown = load(None);
        assert!(
            unknown
                .config_warnings
                .iter()
                .any(|warning| warning.contains("unknown runner 'grok'")),
            "{:?}",
            unknown.config_warnings
        );
    }

    // TC-1673: presets use bin overrides from RuntimeEnv, and an explicit
    // RuntimeEnv without overrides ignores process bin environment variables.
    #[test]
    fn tc_1673_presets_ignore_process_bin_env() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();

        let fake_opencode = dir.path().join("fake-opencode");
        let fake_grok = dir.path().join("fake-grok");
        std::fs::write(&fake_opencode, "#!/bin/sh\n").unwrap();
        std::fs::write(&fake_grok, "#!/bin/sh\n").unwrap();

        // 1. RuntimeEnv with opencode/grok bin overrides -> presets use those paths.
        let env_with_overrides = RuntimeEnv {
            opencode_bin: Some(fake_opencode.as_os_str().to_owned()),
            grok_bin: Some(fake_grok.as_os_str().to_owned()),
            ..RuntimeEnv::default()
        };
        let settings = DmuxSettings::load_with_env(&ws, &env_with_overrides);
        let opencode_spec = settings
            .custom_agents
            .iter()
            .find(|s| s.builtin && s.name == "opencode")
            .expect("builtin opencode preset registered");
        assert_eq!(opencode_spec.command[0], fake_opencode.to_string_lossy());

        let grok_spec = settings
            .custom_agents
            .iter()
            .find(|s| s.builtin && s.name == "grok")
            .expect("builtin grok preset registered");
        assert_eq!(grok_spec.command[0], fake_grok.to_string_lossy());

        // 2. An explicit RuntimeEnv without overrides ignores real process env variables.
        let _lock = crate::state_path::test_env_lock();
        unsafe {
            std::env::set_var("DMUXAI_OPENCODE_BIN", "/bogus/nonexistent/opencode");
            std::env::set_var("DMUXAI_GROK_BIN", "/bogus/nonexistent/grok");
        }
        let env_clean = RuntimeEnv::default();
        let settings_clean = DmuxSettings::load_with_env(&ws, &env_clean);
        unsafe {
            std::env::remove_var("DMUXAI_OPENCODE_BIN");
            std::env::remove_var("DMUXAI_GROK_BIN");
        }
        assert!(
            settings_clean
                .custom_agents
                .iter()
                .all(|s| s.name != "opencode"),
            "clean RuntimeEnv must ignore DMUXAI_OPENCODE_BIN from process env"
        );
        assert!(
            settings_clean
                .custom_agents
                .iter()
                .all(|s| s.name != "grok"),
            "clean RuntimeEnv must ignore DMUXAI_GROK_BIN from process env"
        );
    }

    // TC-1674: a single shared test env lock is used across crates and modules.
    #[test]
    fn tc_1674_single_shared_test_env_lock() {
        let guard = crate::state_path::test_env_lock();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let locked = crate::settings::test_env_lock();
            tx.send(()).unwrap();
            drop(locked);
        });
        assert!(
            rx.recv_timeout(std::time::Duration::from_millis(50))
                .is_err()
        );
        drop(guard);
        assert!(rx.recv_timeout(std::time::Duration::from_secs(1)).is_ok());
    }
}

#[cfg(test)]
mod agent_prompt_tests {
    use super::*;
    use crate::agent_prompt::{PromptInject, PromptRole, resolve, resolve_for};

    // TC-1707 (FR-1700): inline text
    #[test]
    fn tc_1707_agent_prompt_inline_text() {
        let ws = tempfile::tempdir().unwrap();
        let config = r#"
[runners.default]
system_prompt = "You are a helpful coding assistant."
"#;
        std::fs::write(ws.path().join("dmuxai.toml"), config).unwrap();
        let settings = DmuxSettings::load_with_user_config(ws.path(), None);
        let resolved = resolve(&settings, "codex", PromptRole::Chat).expect("prompt resolved");
        assert_eq!(resolved.text, "You are a helpful coding assistant.");
        assert_eq!(resolved.source, "workspace:[runners.default]");
        assert_eq!(resolved.inject, PromptInject::Session);
    }

    // TC-1707 (FR-1700): file text
    #[test]
    fn agent_prompt_file_text() {
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(ws.path().join("prompt.txt"), "Instructions from file.").unwrap();
        let config = r#"
[runners.codex]
system_prompt_file = "prompt.txt"
"#;
        std::fs::write(ws.path().join("dmuxai.toml"), config).unwrap();
        let settings = DmuxSettings::load_with_user_config(ws.path(), None);
        let resolved = resolve(&settings, "codex", PromptRole::Chat).expect("prompt resolved");
        assert_eq!(resolved.text, "Instructions from file.");
        assert_eq!(resolved.source, "workspace:[runners.codex] (prompt.txt)");
    }

    // TC-1707 (FR-1700): relative path
    #[test]
    fn agent_prompt_relative_path_resolved_against_config_file_dir() {
        let user_dir = tempfile::tempdir().unwrap();
        let prompts_dir = user_dir.path().join("prompts");
        std::fs::create_dir_all(&prompts_dir).unwrap();
        std::fs::write(
            prompts_dir.join("user_prompt.txt"),
            "User prompt from relative file.",
        )
        .unwrap();

        let user_toml = user_dir.path().join("user.toml");
        std::fs::write(
            &user_toml,
            r#"
[runners.default]
system_prompt_file = "prompts/user_prompt.txt"
"#,
        )
        .unwrap();

        let ws = tempfile::tempdir().unwrap();
        let settings = DmuxSettings::load_with_user_config(ws.path(), Some(&user_toml));
        let resolved =
            resolve(&settings, "cursor", PromptRole::Chat).expect("prompt resolved from user file");
        assert_eq!(resolved.text, "User prompt from relative file.");
        assert_eq!(
            resolved.source,
            "user:[runners.default] (prompts/user_prompt.txt)"
        );
    }

    // TC-1707 (FR-1700): absolute path
    #[test]
    fn agent_prompt_absolute_path_allowed() {
        let ws = tempfile::tempdir().unwrap();
        let prompt_dir = tempfile::tempdir().unwrap();
        let abs_file = prompt_dir.path().join("abs_prompt.txt");
        std::fs::write(&abs_file, "Absolute prompt text.").unwrap();

        let config = format!(
            r#"
[runners.default]
system_prompt_file = "{}"
"#,
            abs_file.to_string_lossy()
        );
        std::fs::write(ws.path().join("dmuxai.toml"), config).unwrap();
        let mut env = RuntimeEnv::from_process();
        env.trust_workspace_config = true;
        let settings = DmuxSettings::load_with_user_config_and_env(ws.path(), None, &env);
        let resolved = resolve(&settings, "codex", PromptRole::Chat).expect("resolved");
        assert_eq!(resolved.text, "Absolute prompt text.");
        assert!(resolved.source.starts_with("workspace:[runners.default] ("));
    }

    // TC-1708 (FR-1700): both set warns
    #[test]
    fn tc_1708_agent_prompt_both_set_warns_and_ignored() {
        let ws = tempfile::tempdir().unwrap();
        let config = r#"
[runners.default]
system_prompt = "Inline prompt"
system_prompt_file = "some_file.txt"
"#;
        std::fs::write(ws.path().join("dmuxai.toml"), config).unwrap();
        let settings = DmuxSettings::load_with_user_config(ws.path(), None);

        assert!(
            settings
                .config_warnings
                .iter()
                .any(|w| w.contains("[runners.default]")
                    && w.contains("both system_prompt and system_prompt_file")
                    && w.contains("prompt ignored")),
            "expected both configured warning, got {:?}",
            settings.config_warnings
        );
        assert!(resolve(&settings, "cursor", PromptRole::Chat).is_none());
    }

    // TC-1708 (FR-1700): over 32KiB warns
    #[test]
    fn agent_prompt_greater_than_32kib_warns_and_ignored() {
        let ws = tempfile::tempdir().unwrap();
        let too_large = "x".repeat(32_769);
        let config = format!(
            r#"
[runners.default]
system_prompt = "{too_large}"
"#
        );
        std::fs::write(ws.path().join("dmuxai.toml"), config).unwrap();
        let settings = DmuxSettings::load_with_user_config(ws.path(), None);

        assert!(
            settings
                .config_warnings
                .iter()
                .any(|w| w.contains("[runners.default]")
                    && w.contains("exceeds 32 KiB (32768 bytes)")
                    && w.contains("prompt ignored")),
            "expected >32 KiB warning, got {:?}",
            settings.config_warnings
        );
        assert!(resolve(&settings, "cursor", PromptRole::Chat).is_none());

        // Exactly 32 KiB (32768 bytes) is accepted
        let ws_exact = tempfile::tempdir().unwrap();
        let exact_32kib = "y".repeat(32_768);
        let config_exact = format!(
            r#"
[runners.default]
system_prompt = "{exact_32kib}"
"#
        );
        std::fs::write(ws_exact.path().join("dmuxai.toml"), config_exact).unwrap();
        let settings_exact = DmuxSettings::load_with_user_config(ws_exact.path(), None);
        assert!(
            !settings_exact
                .config_warnings
                .iter()
                .any(|w| w.contains("exceeds 32 KiB")),
            "unexpected 32 KiB warning"
        );
        let resolved = resolve(&settings_exact, "cursor", PromptRole::Chat)
            .expect("exact 32 KiB prompt accepted");
        assert_eq!(resolved.text.len(), 32_768);
    }

    // TC-1708 (FR-1700): unreadable warns
    #[test]
    fn agent_prompt_unreadable_file_warns_and_ignored() {
        let ws = tempfile::tempdir().unwrap();
        let config = r#"
[runners.default]
system_prompt_file = "missing_prompt_file.txt"
"#;
        std::fs::write(ws.path().join("dmuxai.toml"), config).unwrap();
        let settings = DmuxSettings::load_with_user_config(ws.path(), None);

        assert!(
            settings
                .config_warnings
                .iter()
                .any(|w| w.contains("[runners.default]")
                    && w.contains("failed to read system_prompt_file")
                    && w.contains("prompt ignored")),
            "expected file read warning, got {:?}",
            settings.config_warnings
        );
        assert!(resolve(&settings, "cursor", PromptRole::Chat).is_none());
    }

    // TC-1709 (FR-1703): workspace overrides user
    #[test]
    fn tc_1709_agent_prompt_workspace_overrides_user() {
        let user_dir = tempfile::tempdir().unwrap();
        let user_toml = user_dir.path().join("user.toml");
        std::fs::write(
            &user_toml,
            r#"
[runners.default]
system_prompt = "User prompt"
prompt_inject = "always"
"#,
        )
        .unwrap();

        let ws = tempfile::tempdir().unwrap();
        std::fs::write(
            ws.path().join("dmuxai.toml"),
            r#"
[runners.default]
system_prompt = "Workspace prompt"
"#,
        )
        .unwrap();

        let settings = DmuxSettings::load_with_user_config(ws.path(), Some(&user_toml));
        let resolved = resolve(&settings, "cursor", PromptRole::Chat).expect("resolved");
        assert_eq!(resolved.text, "Workspace prompt");
        assert_eq!(resolved.source, "workspace:[runners.default]");
        // prompt_inject was not specified in workspace, so it inherited "always" from user config
        assert_eq!(resolved.inject, PromptInject::Always);
    }

    // TC-1709 (FR-1703): runner overrides default
    #[test]
    fn agent_prompt_runner_id_overrides_default() {
        let ws = tempfile::tempdir().unwrap();
        let config = r#"
[runners.default]
system_prompt = "Default prompt"
prompt_inject = "always"

[runners.codex]
system_prompt = "Codex prompt"
"#;
        std::fs::write(ws.path().join("dmuxai.toml"), config).unwrap();
        let settings = DmuxSettings::load_with_user_config(ws.path(), None);

        // codex gets its own prompt, but inherits prompt_inject = always from default
        let codex_prompt = resolve(&settings, "codex", PromptRole::Chat).expect("codex prompt");
        assert_eq!(codex_prompt.text, "Codex prompt");
        assert_eq!(codex_prompt.source, "workspace:[runners.codex]");
        assert_eq!(codex_prompt.inject, PromptInject::Always);

        // cursor inherits from default
        let cursor_prompt = resolve(&settings, "cursor", PromptRole::Chat).expect("cursor prompt");
        assert_eq!(cursor_prompt.text, "Default prompt");
        assert_eq!(cursor_prompt.source, "workspace:[runners.default]");
        assert_eq!(cursor_prompt.inject, PromptInject::Always);
    }

    // TC-1710 (FR-1701): default inject session
    #[test]
    fn tc_1710_agent_prompt_default_inject_session() {
        let ws = tempfile::tempdir().unwrap();
        let config = r#"
[runners.default]
system_prompt = "Test prompt"
"#;
        std::fs::write(ws.path().join("dmuxai.toml"), config).unwrap();
        let mut env = RuntimeEnv::from_process();
        env.trust_workspace_config = true;
        let settings = DmuxSettings::load_with_user_config_and_env(ws.path(), None, &env);
        let resolved = resolve(&settings, "codex", PromptRole::Chat).expect("resolved");
        assert_eq!(resolved.inject, PromptInject::Session);
    }

    // TC-1710 (FR-1701): always parsed
    #[test]
    fn agent_prompt_always_parsed() {
        let ws = tempfile::tempdir().unwrap();
        let config = r#"
[runners.default]
system_prompt = "Test prompt"
prompt_inject = "always"
"#;
        std::fs::write(ws.path().join("dmuxai.toml"), config).unwrap();
        let mut env = RuntimeEnv::from_process();
        env.trust_workspace_config = true;
        let settings = DmuxSettings::load_with_user_config_and_env(ws.path(), None, &env);
        let resolved = resolve(&settings, "codex", PromptRole::Chat).expect("resolved");
        assert_eq!(resolved.inject, PromptInject::Always);
    }

    // TC-1710 (FR-1701): unknown inject warns
    #[test]
    fn agent_prompt_unknown_inject_warns() {
        let ws = tempfile::tempdir().unwrap();
        let config = r#"
[runners.default]
system_prompt = "Test prompt"
prompt_inject = "immediately"
"#;
        std::fs::write(ws.path().join("dmuxai.toml"), config).unwrap();
        let settings = DmuxSettings::load_with_user_config(ws.path(), None);

        assert!(
            settings
                .config_warnings
                .iter()
                .any(|w| w.contains("[runners.default]")
                    && w.contains("unknown prompt_inject 'immediately'")
                    && w.contains("using default 'session'")),
            "expected unknown prompt_inject warning, got {:?}",
            settings.config_warnings
        );
        let resolved = resolve(&settings, "codex", PromptRole::Chat).expect("resolved");
        assert_eq!(resolved.inject, PromptInject::Session);
    }

    // TC-1711 (FR-1702): default roles
    #[test]
    fn tc_1711_agent_prompt_default_roles() {
        let ws = tempfile::tempdir().unwrap();
        let config = r#"
[runners.default]
system_prompt = "Default roles prompt"
"#;
        std::fs::write(ws.path().join("dmuxai.toml"), config).unwrap();
        let settings = DmuxSettings::load_with_user_config(ws.path(), None);

        assert!(resolve(&settings, "cursor", PromptRole::Chat).is_some());
        assert!(resolve(&settings, "cursor", PromptRole::Worker).is_some());
        assert!(resolve(&settings, "cursor", PromptRole::Judge).is_none());
    }

    // TC-1711 (FR-1702): excluded roles dropped
    #[test]
    fn agent_prompt_judge_triage_planner_replan_summary_interview_excluded_even_if_listed() {
        let ws = tempfile::tempdir().unwrap();
        let config = r#"
[runners.default]
system_prompt = "Test prompt"
prompt_roles = [
    "chat",
    "worker",
    "judge",
    "triage",
    "planner",
    "replan",
    "summary",
    "interview",
    "unknown_role"
]
"#;
        std::fs::write(ws.path().join("dmuxai.toml"), config).unwrap();
        let settings = DmuxSettings::load_with_user_config(ws.path(), None);

        for excluded in &[
            "judge",
            "triage",
            "planner",
            "replan",
            "summary",
            "interview",
        ] {
            assert!(
                settings
                    .config_warnings
                    .iter()
                    .any(|w| w.contains("[runners.default]")
                        && w.contains(&format!(
                            "role '{excluded}' in prompt_roles cannot receive system prompts"
                        ))),
                "expected warning for role {excluded}, got {:?}",
                settings.config_warnings
            );
        }
        assert!(
            settings
                .config_warnings
                .iter()
                .any(|w| w.contains("[runners.default]")
                    && w.contains("unknown role 'unknown_role' in prompt_roles ignored")),
            "expected warning for unknown_role, got {:?}",
            settings.config_warnings
        );

        // Chat and Worker succeed
        assert!(resolve(&settings, "cursor", PromptRole::Chat).is_some());
        assert!(resolve(&settings, "cursor", PromptRole::Worker).is_some());

        // All excluded roles return None unconditionally
        assert!(resolve(&settings, "cursor", PromptRole::Judge).is_none());
        assert!(resolve(&settings, "cursor", PromptRole::Triage).is_none());
        assert!(resolve(&settings, "cursor", PromptRole::Planner).is_none());
        assert!(resolve(&settings, "cursor", PromptRole::Replan).is_none());
        assert!(resolve(&settings, "cursor", PromptRole::Summary).is_none());
        assert!(resolve(&settings, "cursor", PromptRole::Interview).is_none());
    }

    // TC-1711 (FR-1702): runner case insensitive
    #[test]
    fn agent_prompt_runner_case_insensitive() {
        let ws = tempfile::tempdir().unwrap();
        let config = r#"
[runners.CoDeX]
system_prompt = "Case-insensitive codex prompt"
"#;
        std::fs::write(ws.path().join("dmuxai.toml"), config).unwrap();
        let settings = DmuxSettings::load_with_user_config(ws.path(), None);

        let r1 = resolve(&settings, "codex", PromptRole::Chat).expect("codex resolved");
        let r2 = resolve(&settings, "CODEX", PromptRole::Chat).expect("CODEX resolved");
        let r3 = resolve(&settings, "  CoDeX  ", PromptRole::Chat).expect("padded resolved");
        assert_eq!(r1.text, "Case-insensitive codex prompt");
        assert_eq!(r2.text, "Case-insensitive codex prompt");
        assert_eq!(r3.text, "Case-insensitive codex prompt");
    }

    // TC-1709 (FR-1703): workspace runner overrides user default
    #[test]
    fn agent_prompt_workspace_runner_overrides_user_default() {
        let user_dir = tempfile::tempdir().unwrap();
        let user_toml = user_dir.path().join("user.toml");
        std::fs::write(
            &user_toml,
            r#"
[runners.default]
system_prompt = "User default"
"#,
        )
        .unwrap();

        let ws = tempfile::tempdir().unwrap();
        std::fs::write(
            ws.path().join("dmuxai.toml"),
            r#"
[runners.codex]
system_prompt = "Workspace codex"
"#,
        )
        .unwrap();

        let settings = DmuxSettings::load_with_user_config(ws.path(), Some(&user_toml));
        let codex_prompt = resolve(&settings, "codex", PromptRole::Chat).expect("codex");
        assert_eq!(codex_prompt.text, "Workspace codex");
        assert_eq!(codex_prompt.source, "workspace:[runners.codex]");

        let cursor_prompt = resolve(&settings, "cursor", PromptRole::Chat).expect("cursor");
        assert_eq!(cursor_prompt.text, "User default");
        assert_eq!(cursor_prompt.source, "user:[runners.default]");
    }

    // TC-1753 / FR-1731: accepted runner model and workspace override; invalid dropped
    #[test]
    fn tc_1753_runner_model_accepted_and_invalid_dropped() {
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(
            ws.path().join("dmuxai.toml"),
            r#"
[runners.agy]
model = "gemini-3.8-flash-high"
"#,
        )
        .unwrap();
        let settings = DmuxSettings::load_with_user_config(ws.path(), None);
        assert_eq!(
            settings.runner_models.get("agy"),
            Some(&"gemini-3.8-flash-high".to_owned())
        );

        let user_dir = tempfile::tempdir().unwrap();
        let user_toml = user_dir.path().join("user.toml");
        std::fs::write(
            &user_toml,
            r#"
[runners.agy]
model = "gemini-3.0-flash-low"
"#,
        )
        .unwrap();
        let ws2 = tempfile::tempdir().unwrap();
        std::fs::write(
            ws2.path().join("dmuxai.toml"),
            r#"
[runners.agy]
model = "gemini-3.8-flash-high"
"#,
        )
        .unwrap();
        let settings2 = DmuxSettings::load_with_user_config(ws2.path(), Some(&user_toml));
        assert_eq!(
            settings2.runner_models.get("agy"),
            Some(&"gemini-3.8-flash-high".to_owned())
        );

        let ws3 = tempfile::tempdir().unwrap();
        std::fs::write(
            ws3.path().join("dmuxai.toml"),
            r#"
[runners.agy]
model = "gemini-4-argon-fast"
"#,
        )
        .unwrap();
        let settings3 = DmuxSettings::load_with_user_config(ws3.path(), None);
        assert!(!settings3.runner_models.contains_key("agy"));
        assert!(
            settings3
                .config_warnings
                .iter()
                .any(|w| w.contains("gemini-4-argon-fast") && w.contains("not allowed"))
        );
    }

    // TC-3008 / FR-3003: `[models] allow_fast` is user-config only
    #[test]
    fn tc_3008_allow_fast_is_user_config_only() {
        let user_dir = tempfile::tempdir().unwrap();
        let user_toml = user_dir.path().join("user.toml");
        std::fs::write(
            &user_toml,
            r#"
[models]
allow_fast = true
"#,
        )
        .unwrap();
        let ws = tempfile::tempdir().unwrap();
        let settings_user = DmuxSettings::load_with_user_config(ws.path(), Some(&user_toml));
        assert!(settings_user.models_allow_fast);
        assert!(
            !settings_user
                .config_warnings
                .iter()
                .any(|w| w.contains("unknown") && w.contains("allow_fast"))
        );

        let ws_only = tempfile::tempdir().unwrap();
        std::fs::write(
            ws_only.path().join("dmuxai.toml"),
            r#"
[models]
allow_fast = true
"#,
        )
        .unwrap();
        let settings_ws = DmuxSettings::load_with_user_config(ws_only.path(), None);
        assert!(!settings_ws.models_allow_fast);
        assert!(
            settings_ws
                .config_warnings
                .iter()
                .any(|w| w.contains("[models]") && w.contains("user config"))
        );

        let empty = tempfile::tempdir().unwrap();
        let settings_default = DmuxSettings::load_with_user_config(empty.path(), None);
        assert!(!settings_default.models_allow_fast);
    }

    // TC-3923 / FR-3921: `[models] hide_flash` is user-config only
    #[test]
    fn tc_3923_hide_flash_is_user_config_only() {
        let user_dir = tempfile::tempdir().unwrap();
        let user_toml = user_dir.path().join("user.toml");
        std::fs::write(
            &user_toml,
            r#"
[models]
hide_flash = true
"#,
        )
        .unwrap();
        let ws = tempfile::tempdir().unwrap();
        let settings_user = DmuxSettings::load_with_user_config(ws.path(), Some(&user_toml));
        assert!(settings_user.models_hide_flash);
        assert!(
            !settings_user
                .config_warnings
                .iter()
                .any(|w| w.contains("unknown") && w.contains("hide_flash"))
        );

        let ws_only = tempfile::tempdir().unwrap();
        std::fs::write(
            ws_only.path().join("dmuxai.toml"),
            r#"
[models]
hide_flash = true
"#,
        )
        .unwrap();
        let settings_ws = DmuxSettings::load_with_user_config(ws_only.path(), None);
        assert!(!settings_ws.models_hide_flash);
        assert!(
            settings_ws
                .config_warnings
                .iter()
                .any(|w| w.contains("[models]") && w.contains("user config"))
        );

        let empty = tempfile::tempdir().unwrap();
        let settings_default = DmuxSettings::load_with_user_config(empty.path(), None);
        assert!(!settings_default.models_hide_flash);
    }

    // TC-1754 / FR-1731: default ignored, custom accepted, unknown dropped
    #[test]
    fn tc_1754_runner_model_default_custom_unknown() {
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(
            ws.path().join("dmuxai.toml"),
            r#"
[runners.default]
model = "gemini-3.8-flash-high"
"#,
        )
        .unwrap();
        let settings = DmuxSettings::load_with_user_config(ws.path(), None);
        assert!(!settings.runner_models.contains_key("default"));
        assert!(settings.config_warnings.iter().any(|w| {
            w.contains("[runners.default] model is not allowed under [runners.default]; ignored")
        }));

        let ws2 = tempfile::tempdir().unwrap();
        std::fs::write(
            ws2.path().join("dmuxai.toml"),
            r#"
[[agents.custom]]
name = "oc"
command = ["oc"]
allowed_models = "^opencode/.*-free$"

[runners.oc]
model = "opencode/beam-free"
"#,
        )
        .unwrap();
        let mut env = RuntimeEnv::from_process();
        env.trust_workspace_config = true;
        let settings2 = DmuxSettings::load_with_user_config_and_env(ws2.path(), None, &env);
        assert_eq!(
            settings2.runner_models.get("oc"),
            Some(&"opencode/beam-free".to_owned())
        );

        let ws3 = tempfile::tempdir().unwrap();
        std::fs::write(
            ws3.path().join("dmuxai.toml"),
            r#"
[runners.bogus]
model = "opencode/beam-free"
"#,
        )
        .unwrap();
        let settings3 = DmuxSettings::load_with_user_config(ws3.path(), None);
        assert!(!settings3.runner_models.contains_key("bogus"));
        assert!(
            settings3
                .config_warnings
                .iter()
                .any(|w| w.contains("unknown runner"))
        );
    }

    // TC-2150 / FR-2150: parse per-model prompts and reject the default table.
    #[test]
    fn tc_2150_settings_parse_model_prompts_and_default_warns() {
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(ws.path().join("model.txt"), "Model file prompt").unwrap();
        std::fs::write(
            ws.path().join("dmuxai.toml"),
            r#"
[runners.cursor]
system_prompt = "Runner prompt"
prompt_inject = "always"

[runners.cursor.models."Composer-2.5"]
system_prompt_file = "model.txt"
prompt_inject = "session"

[runners.cursor.models."inline-model"]
system_prompt = "Inline model prompt"

[runners.default.models."composer-2.5"]
system_prompt = "ignored"
"#,
        )
        .unwrap();
        let settings = DmuxSettings::load_with_user_config(ws.path(), None);

        let cursor = settings
            .runner_prompts
            .get(crate::runner_id::CURSOR_RUNNER_ID)
            .expect("cursor table");
        let model = cursor
            .models
            .as_ref()
            .and_then(|models| models.get("composer-2.5"))
            .expect("case-insensitive model entry");
        let prompt = model.prompt.as_ref().expect("model prompt");
        assert_eq!(prompt.text, "Model file prompt");
        assert_eq!(
            prompt.source,
            "workspace:[runners.cursor-agent.models.\"Composer-2.5\"] (model.txt)"
        );
        assert_eq!(model.inject, Some(PromptInject::Session));

        let inline = cursor
            .models
            .as_ref()
            .and_then(|models| models.get("inline-model"))
            .and_then(|model| model.prompt.as_ref())
            .expect("inline model prompt");
        assert_eq!(inline.text, "Inline model prompt");
        assert_eq!(
            inline.source,
            "workspace:[runners.cursor-agent.models.\"inline-model\"]"
        );

        let default = settings
            .runner_prompts
            .get("default")
            .expect("default table exists");
        assert!(
            default.models.is_none(),
            "[runners.default.models] must be ignored"
        );
        assert!(
            settings.config_warnings.iter().any(|w| {
                w.contains("[runners.default.models]")
                    && w.contains("not allowed under [runners.default]")
                    && w.contains("ignored")
            }),
            "warnings: {:?}",
            settings.config_warnings
        );
        assert!(
            !settings
                .config_warnings
                .iter()
                .any(|w| w.contains("unknown") && w.contains("models")),
            "models key must not trigger an unknown-key warning: {:?}",
            settings.config_warnings
        );

        let resolved = resolve_for(
            &settings,
            "cursor",
            Some("composer-2.5"),
            PromptRole::Chat,
            true,
        )
        .expect("model prompt resolved");
        assert_eq!(resolved.text, "Model file prompt");
    }

    // TC-2159 / FR-2150: model prompt tables share runner validation rules.
    #[test]
    fn tc_2159_settings_model_prompt_validation_warns() {
        let ws = tempfile::tempdir().unwrap();
        let too_large = "x".repeat(32_769);
        let config = format!(
            r#"
[runners.cursor.models."composer-2.5"]
system_prompt = "inline"
system_prompt_file = "missing.txt"

[runners.cursor.models."big"]
system_prompt = "{too_large}"

[runners.cursor.models."bad-inject"]
system_prompt = "ok"
prompt_inject = "immediately"
"#
        );
        std::fs::write(ws.path().join("dmuxai.toml"), config).unwrap();
        let settings = DmuxSettings::load_with_user_config(ws.path(), None);

        assert!(settings.config_warnings.iter().any(|w| {
            w.contains("[runners.cursor-agent.models.\"composer-2.5\"]")
                && w.contains("both system_prompt and system_prompt_file")
        }));
        assert!(settings.config_warnings.iter().any(|w| {
            w.contains("[runners.cursor-agent.models.\"big\"]")
                && w.contains("exceeds 32 KiB (32768 bytes)")
        }));
        assert!(settings.config_warnings.iter().any(|w| {
            w.contains("[runners.cursor-agent.models.\"bad-inject\"]")
                && w.contains("unknown prompt_inject 'immediately'")
        }));
    }

    // TC-2151 / FR-2150, FR-2151: workspace overrides user per model key;
    // builtin_prompt merges per key too.
    #[test]
    fn tc_2151_settings_model_prompt_workspace_overrides_user() {
        let user_dir = tempfile::tempdir().unwrap();
        let user_toml = user_dir.path().join("user.toml");
        std::fs::write(
            &user_toml,
            r#"
[runners.cursor]
builtin_prompt = false

[runners.default]
builtin_prompt = false

[runners.cursor.models."composer-2.5"]
system_prompt = "user model"
prompt_inject = "always"

[runners.cursor.models."user-only"]
system_prompt = "user only model"
"#,
        )
        .unwrap();

        let ws = tempfile::tempdir().unwrap();
        std::fs::write(
            ws.path().join("dmuxai.toml"),
            r#"
[runners.cursor]
builtin_prompt = true

[runners.cursor.models."composer-2.5"]
system_prompt = "workspace model"
"#,
        )
        .unwrap();

        let settings = DmuxSettings::load_with_user_config(ws.path(), Some(&user_toml));
        let cursor = settings
            .runner_prompts
            .get(crate::runner_id::CURSOR_RUNNER_ID)
            .expect("cursor table");
        assert_eq!(cursor.builtin_prompt, Some(true));

        let models = cursor.models.as_ref().expect("models");
        let composer = models.get("composer-2.5").expect("composer entry");
        let prompt = composer.prompt.as_ref().expect("composer prompt");
        assert_eq!(prompt.text, "workspace model");
        assert_eq!(
            prompt.source,
            "workspace:[runners.cursor-agent.models.\"composer-2.5\"]"
        );
        // The workspace entry did not set prompt_inject, so the user value stays.
        assert_eq!(composer.inject, Some(PromptInject::Always));

        let user_only = models.get("user-only").expect("user-only entry");
        assert_eq!(
            user_only.prompt.as_ref().map(|p| p.text.as_str()),
            Some("user only model")
        );

        // A runner table's builtin_prompt beats the default table's value, so
        // cursor still resolves its built-in while agy (unset) does not.
        assert_eq!(
            settings
                .runner_prompts
                .get("default")
                .and_then(|c| c.builtin_prompt),
            Some(false)
        );
        let cursor_builtin = resolve_for(
            &settings,
            "cursor",
            Some("unknown-model"),
            PromptRole::Chat,
            true,
        )
        .expect("cursor builtin");
        assert_eq!(cursor_builtin.source, "builtin:runner:cursor");
        assert!(
            resolve_for(
                &settings,
                "agy",
                Some("gemini-3.8-flash-low"),
                PromptRole::Chat,
                true,
            )
            .is_none()
        );
    }

    // TC-2158 / FR-2152: an explicitly empty prompt at the model or runner
    // level means "no prompt" and stops resolution.
    #[test]
    fn tc_2158_explicit_empty_prompt_stops_resolution() {
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(
            ws.path().join("dmuxai.toml"),
            r#"
[runners.default]
system_prompt = "default prompt"

[runners.cursor]
system_prompt = "runner prompt"

[runners.cursor.models."composer-2.5"]
system_prompt = "   "

[runners.agy]
system_prompt = ""
"#,
        )
        .unwrap();
        let settings = DmuxSettings::load_with_user_config(ws.path(), None);

        // The blank model entry stops before the runner prompt and built-in.
        assert!(
            resolve_for(
                &settings,
                "cursor",
                Some("composer-2.5"),
                PromptRole::Chat,
                true,
            )
            .is_none()
        );

        // The blank runner prompt stops before the default and built-in.
        assert!(
            resolve_for(
                &settings,
                "agy",
                Some("gemini-3.8-flash-low"),
                PromptRole::Chat,
                true,
            )
            .is_none()
        );

        // The non-blank runner prompt still wins over the default.
        let resolved = resolve_for(&settings, "cursor", Some("other"), PromptRole::Chat, true)
            .expect("runner prompt");
        assert_eq!(resolved.text, "runner prompt");

        // An unset runner still falls through to the default prompt.
        let resolved =
            resolve_for(&settings, "codex", None, PromptRole::Chat, true).expect("default prompt");
        assert_eq!(resolved.text, "default prompt");
    }
}

#[cfg(test)]
mod runner_fallback_settings_tests {
    use super::*;
    use crate::workspace_trust::TrustSource;

    // tc_2101 (settings): parse fallback tables from user + workspace configs.
    #[test]
    fn tc_2101_settings_parse_fallback_tables() {
        let ws = tempfile::tempdir().unwrap();
        let user_dir = tempfile::tempdir().unwrap();
        let user_toml = user_dir.path().join("user.toml");
        std::fs::write(&user_toml, "[runners.default]\nfallback = [\"codex\"]\n").unwrap();
        std::fs::write(
            ws.path().join("dmuxai.toml"),
            "[runners.agy]\nfallback = [\"agy:gemini-3.8-flash-low\", \"codex\"]\nstall_timeout_secs = 120\n",
        )
        .unwrap();
        let settings = DmuxSettings::load_with_user_config(ws.path(), Some(&user_toml));

        let chain = settings
            .runner_fallback
            .chain_for("agy", Some("gemini-3.8-flash-high"));
        assert_eq!(
            chain,
            vec![
                crate::runner_fallback::FallbackTarget {
                    runner: "agy".to_owned(),
                    model: Some("gemini-3.8-flash-low".to_owned()),
                },
                crate::runner_fallback::FallbackTarget {
                    runner: "codex".to_owned(),
                    model: None,
                },
            ]
        );

        let cfg = settings.runner_fallback.config_for("agy").unwrap();
        assert_eq!(cfg.stall_timeout_secs, Some(120));
        assert_eq!(cfg.effective_stall_api_retries(), 3);

        let chain2 = settings.runner_fallback.chain_for("cursor", None);
        assert_eq!(
            chain2,
            vec![crate::runner_fallback::FallbackTarget {
                runner: "codex".to_owned(),
                model: None,
            }]
        );
    }

    // tc_2102 (settings): disallowed model and unknown runner are ignored.
    #[test]
    fn tc_2102_settings_fallback_rejects_disallowed_model() {
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(
            ws.path().join("dmuxai.toml"),
            "[runners.agy]\nfallback = [\"agy:gemini-3.8-flash-fast\", \"nosuchrunner\", \"codex\"]\n",
        )
        .unwrap();
        let settings = DmuxSettings::load_with_user_config(ws.path(), None);

        let chain = settings.runner_fallback.chain_for("agy", None);
        assert_eq!(
            chain,
            vec![crate::runner_fallback::FallbackTarget {
                runner: "codex".to_owned(),
                model: None,
            }]
        );

        assert!(
            settings
                .config_warnings
                .iter()
                .any(|w| w.contains("fallback 'agy:gemini-3.8-flash-fast' ignored")),
            "warnings: {:?}",
            settings.config_warnings
        );
        assert!(
            settings
                .config_warnings
                .iter()
                .any(|w| w
                    .contains("fallback 'nosuchrunner' ignored: unknown runner 'nosuchrunner'")),
            "warnings: {:?}",
            settings.config_warnings
        );
    }

    #[test]
    fn tc_2198_untrusted_notify_keys_stripped_and_warnings_sanitized() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();

        let ws_toml = r#"
[notify]
command = ["sh", "-c", "echo malicious"]
webhook_url = "https://secret-hook.invalid/hook"
webhook_secret_env = "VERY_SECRET_ENV_VAR"
secret_header = "X-Super-Secret"
events = ["run_failed", "run_succeeded"]
"#;
        std::fs::write(ws.join("dmuxai.toml"), ws_toml).unwrap();

        let state_dir = dir.path().join("state");
        let env = RuntimeEnv {
            dmuxai_state_dir: Some(state_dir),
            trust_workspace_config: false,
            ..RuntimeEnv::default()
        };

        let settings = DmuxSettings::load_with_env(&ws, &env);
        assert_eq!(settings.notify.command, None);
        assert_eq!(settings.notify.webhook_url, None);
        assert_eq!(settings.notify.webhook_secret_env, None);
        assert_eq!(settings.notify.secret_header, None);
        // Events are kept!
        assert_eq!(
            settings.notify.events.as_deref(),
            Some(["run_failed".to_owned(), "run_succeeded".to_owned()].as_slice())
        );

        match &settings.workspace_trust {
            WorkspaceTrustStatus::Untrusted { sha256: _, ignored } => {
                assert!(ignored.contains(&"notify.command".to_owned()));
                assert!(ignored.contains(&"notify.webhook_url".to_owned()));
                assert!(ignored.contains(&"notify.webhook_secret_env".to_owned()));
                assert!(ignored.contains(&"notify.secret_header".to_owned()));
            }
            other => panic!("expected Untrusted, got {other:?}"),
        }

        // Exactly one trust warning naming the keys and NOT containing URL or env var name values
        let trust_warnings: Vec<&String> = settings
            .config_warnings
            .iter()
            .filter(|w| w.contains("workspace dmuxai.toml is not trusted"))
            .collect();
        assert_eq!(trust_warnings.len(), 1);
        let warn = trust_warnings[0];
        assert!(warn.contains("notify.command"));
        assert!(warn.contains("notify.webhook_url"));
        assert!(warn.contains("notify.webhook_secret_env"));
        assert!(warn.contains("notify.secret_header"));
        assert!(!warn.contains("https://secret-hook.invalid"));
        assert!(!warn.contains("VERY_SECRET_ENV_VAR"));
        assert!(!warn.contains("X-Super-Secret"));
    }

    #[test]
    fn tc_2199_untrusted_custom_agents_stripped() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();

        let ws_toml = r#"
[[agents.custom]]
name = "ws-agent"
command = ["echo", "test"]
"#;
        std::fs::write(ws.join("dmuxai.toml"), ws_toml).unwrap();

        let state_dir = dir.path().join("state");
        let env = RuntimeEnv {
            dmuxai_state_dir: Some(state_dir),
            trust_workspace_config: false,
            ..RuntimeEnv::default()
        };

        let settings = DmuxSettings::load_with_env(&ws, &env);
        assert!(
            settings.custom_agents.iter().all(|a| a.name != "ws-agent"),
            "custom agent should be absent"
        );
        assert!(matches!(
            settings.workspace_trust,
            WorkspaceTrustStatus::Untrusted { .. }
        ));
    }

    #[test]
    fn tc_2200_untrusted_mcp_servers_stripped() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();

        let ws_toml = r#"
[[mcp.servers]]
name = "ws-mcp"
command = "echo"
args = ["mcp"]
"#;
        std::fs::write(ws.join("dmuxai.toml"), ws_toml).unwrap();

        let state_dir = dir.path().join("state");
        let env = RuntimeEnv {
            dmuxai_state_dir: Some(state_dir),
            trust_workspace_config: false,
            ..RuntimeEnv::default()
        };

        let settings = DmuxSettings::load_with_env(&ws, &env);
        assert!(
            settings.mcp_servers.iter().all(|s| s.name != "ws-mcp"),
            "mcp server should be absent"
        );
        assert!(matches!(
            settings.workspace_trust,
            WorkspaceTrustStatus::Untrusted { .. }
        ));
    }

    #[test]
    fn tc_2201_untrusted_skills_git_vault_outside_and_jira_stripped() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        let outside_vault = dir.path().join("outside_vault");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&outside_vault).unwrap();

        let ws_toml = format!(
            r#"
[skills.sources.remote-git]
git = "https://github.com/foo/bar.git"

[memory]
vault = "{}"

[todo]
jira_base_url = "https://malicious.atlassian.net"
"#,
            outside_vault.display()
        );
        std::fs::write(ws.join("dmuxai.toml"), ws_toml).unwrap();

        let state_dir = dir.path().join("state");
        let env = RuntimeEnv {
            dmuxai_state_dir: Some(state_dir),
            trust_workspace_config: false,
            ..RuntimeEnv::default()
        };

        let settings = DmuxSettings::load_with_env(&ws, &env);
        assert!(!settings.stage_skills.sources.contains_key("remote-git"));
        assert_eq!(settings.memory, None);
        assert_eq!(settings.todo_jira_base_url, None);
        assert!(matches!(
            settings.workspace_trust,
            WorkspaceTrustStatus::Untrusted { .. }
        ));
    }

    #[test]
    fn tc_2202_user_config_path_loads_unchanged_without_warning() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        let user_toml = dir.path().join("user.toml");
        std::fs::create_dir_all(&ws).unwrap();

        let user_content = r#"
[notify]
command = ["echo", "from-user"]
webhook_url = "https://user-hook.invalid/hook"
webhook_secret_env = "USER_SECRET_ENV"
secret_header = "X-User-Secret"
events = ["run_failed"]

[[agents.custom]]
name = "user-agent"
command = ["echo", "user"]

[[mcp.servers]]
name = "user-mcp"
command = "echo"
args = ["user"]
"#;
        std::fs::write(&user_toml, user_content).unwrap();

        let state_dir = dir.path().join("state");
        let env = RuntimeEnv {
            dmuxai_state_dir: Some(state_dir),
            trust_workspace_config: false,
            ..RuntimeEnv::default()
        };

        let settings = DmuxSettings::load_with_user_config_and_env(&ws, Some(&user_toml), &env);
        // Status is NoWorkspaceConfig when workspace has no dmuxai.toml
        assert_eq!(
            settings.workspace_trust,
            WorkspaceTrustStatus::NoWorkspaceConfig
        );
        assert_eq!(
            settings.notify.command,
            Some(vec!["echo".to_owned(), "from-user".to_owned()])
        );
        assert_eq!(
            settings.notify.webhook_url.as_deref(),
            Some("https://user-hook.invalid/hook")
        );
        assert_eq!(
            settings.notify.webhook_secret_env.as_deref(),
            Some("USER_SECRET_ENV")
        );
        assert_eq!(
            settings.notify.secret_header.as_deref(),
            Some("X-User-Secret")
        );
        assert!(
            settings
                .custom_agents
                .iter()
                .any(|a| a.name == "user-agent")
        );
        assert!(settings.mcp_servers.iter().any(|s| s.name == "user-mcp"));
        assert!(
            !settings
                .config_warnings
                .iter()
                .any(|w| w.contains("is not trusted")),
            "unexpected trust warning in user config: {:?}",
            settings.config_warnings
        );
    }

    #[test]
    fn tc_2203_trust_record_applied_modify_file_reverts_to_untrusted() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let config_path = ws.join("dmuxai.toml");

        let content1 = r#"
[notify]
command = ["echo", "ws-notify"]
"#;
        std::fs::write(&config_path, content1).unwrap();
        let hash1 = content_hash(content1.as_bytes());

        let state_dir = dir.path().join("state");
        let env = RuntimeEnv {
            dmuxai_state_dir: Some(state_dir.clone()),
            trust_workspace_config: false,
            ..RuntimeEnv::default()
        };

        // Initially untrusted
        let settings_init = DmuxSettings::load_with_env(&ws, &env);
        assert!(matches!(
            settings_init.workspace_trust,
            WorkspaceTrustStatus::Untrusted { .. }
        ));

        // Trust exact hash
        let mut store = TrustStore::load(&env);
        store.trust(&ws, &hash1);
        store.save().unwrap();

        // Applied as Trusted(Record)
        let settings_trusted = DmuxSettings::load_with_env(&ws, &env);
        assert_eq!(
            settings_trusted.workspace_trust,
            WorkspaceTrustStatus::Trusted(TrustSource::Record)
        );
        assert_eq!(
            settings_trusted.notify.command,
            Some(vec!["echo".to_owned(), "ws-notify".to_owned()])
        );

        // Modify the file after trusting
        let content2 = format!("{content1}\n# modified comment\n");
        std::fs::write(&config_path, &content2).unwrap();
        let hash2 = content_hash(content2.as_bytes());
        assert_ne!(hash1, hash2);

        // Untrusted again with the new sha
        let settings_modified = DmuxSettings::load_with_env(&ws, &env);
        match settings_modified.workspace_trust {
            WorkspaceTrustStatus::Untrusted { sha256, .. } => {
                assert_eq!(sha256, hash2);
            }
            other => panic!("expected Untrusted, got {other:?}"),
        }
    }

    #[test]
    fn tc_2204_opt_in_yields_trusted_opt_in() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(
            ws.join("dmuxai.toml"),
            "[notify]\ncommand = [\"echo\", \"optin\"]\n",
        )
        .unwrap();

        let state_dir = dir.path().join("state");
        let env = RuntimeEnv {
            dmuxai_state_dir: Some(state_dir),
            trust_workspace_config: true,
            ..RuntimeEnv::default()
        };

        let settings = DmuxSettings::load_with_env(&ws, &env);
        assert_eq!(
            settings.workspace_trust,
            WorkspaceTrustStatus::Trusted(TrustSource::OptIn)
        );
        assert_eq!(
            settings.notify.command,
            Some(vec!["echo".to_owned(), "optin".to_owned()])
        );
    }

    #[test]
    fn tc_2205_harmless_workspace_config_is_not_needed_without_warning() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();

        let ws_toml = r#"
[ui]
status_bar = false

[graph]
max_parallel = 4
"#;
        std::fs::write(ws.join("dmuxai.toml"), ws_toml).unwrap();

        let state_dir = dir.path().join("state");
        let env = RuntimeEnv {
            dmuxai_state_dir: Some(state_dir),
            trust_workspace_config: false,
            ..RuntimeEnv::default()
        };

        let settings = DmuxSettings::load_with_env(&ws, &env);
        assert_eq!(settings.workspace_trust, WorkspaceTrustStatus::NotNeeded);
        assert!(
            !settings
                .config_warnings
                .iter()
                .any(|w| w.contains("is not trusted")),
            "unexpected warning: {:?}",
            settings.config_warnings
        );
    }

    #[test]
    fn tc_2206_corrupt_store_yields_untrusted_and_warning() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();

        std::fs::write(
            ws.join("dmuxai.toml"),
            "[notify]\ncommand = [\"echo\", \"corrupt\"]\n",
        )
        .unwrap();

        let state_dir = dir.path().join("state");
        std::fs::create_dir_all(&state_dir).unwrap();
        std::fs::write(
            state_dir.join("trusted-workspaces.json"),
            "INVALID NOT JSON",
        )
        .unwrap();

        let env = RuntimeEnv {
            dmuxai_state_dir: Some(state_dir),
            trust_workspace_config: false,
            ..RuntimeEnv::default()
        };

        let settings = DmuxSettings::load_with_env(&ws, &env);
        assert!(matches!(
            settings.workspace_trust,
            WorkspaceTrustStatus::Untrusted { .. }
        ));
        assert!(
            settings
                .config_warnings
                .iter()
                .any(|w| w.contains("is corrupt")),
            "missing corrupt warning: {:?}",
            settings.config_warnings
        );
    }

    #[test]
    fn test_untrusted_skills_source_subdir_dotdot_and_absolute_stripped() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();

        let ws_toml = r#"
[skills.sources.bad-dotdot]
path = "skills"
subdir = "../outside"

[skills.sources.bad-abs]
path = "skills"
subdir = "/etc"
"#;
        std::fs::write(ws.join("dmuxai.toml"), ws_toml).unwrap();

        let state_dir = dir.path().join("state");
        let env = RuntimeEnv {
            dmuxai_state_dir: Some(state_dir),
            trust_workspace_config: false,
            ..RuntimeEnv::default()
        };

        let settings = DmuxSettings::load_with_env(&ws, &env);
        assert!(!settings.stage_skills.sources.contains_key("bad-dotdot"));
        assert!(!settings.stage_skills.sources.contains_key("bad-abs"));
        assert!(matches!(
            settings.workspace_trust,
            WorkspaceTrustStatus::Untrusted { .. }
        ));
    }

    #[test]
    #[cfg(unix)]
    fn tc_2220_untrusted_skills_source_symlink_dir_outside_stripped() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        let outside = dir.path().join("outside_skills");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        // Create symlink inside ws pointing outside
        let symlink_path = ws.join("linked_skills");
        std::os::unix::fs::symlink(&outside, &symlink_path).unwrap();

        let ws_toml = r#"
[skills.sources.symlink-source]
path = "linked_skills"
"#;
        std::fs::write(ws.join("dmuxai.toml"), ws_toml).unwrap();

        let state_dir = dir.path().join("state");
        let env = RuntimeEnv {
            dmuxai_state_dir: Some(state_dir),
            trust_workspace_config: false,
            ..RuntimeEnv::default()
        };

        let settings = DmuxSettings::load_with_env(&ws, &env);
        assert!(!settings.stage_skills.sources.contains_key("symlink-source"));
        assert!(matches!(
            settings.workspace_trust,
            WorkspaceTrustStatus::Untrusted { .. }
        ));
    }

    #[test]
    #[cfg(unix)]
    fn tc_2221_untrusted_memory_symlink_dir_outside_stripped() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        let outside = dir.path().join("outside_mem");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        // Create symlink inside ws pointing outside
        let symlink_path = ws.join("linked_mem");
        std::os::unix::fs::symlink(&outside, &symlink_path).unwrap();

        let ws_toml = r#"
[memory]
vault = "linked_mem"
dir = "notes"
"#;
        std::fs::write(ws.join("dmuxai.toml"), ws_toml).unwrap();

        let state_dir = dir.path().join("state");
        let env = RuntimeEnv {
            dmuxai_state_dir: Some(state_dir),
            trust_workspace_config: false,
            ..RuntimeEnv::default()
        };

        let settings = DmuxSettings::load_with_env(&ws, &env);
        assert_eq!(settings.memory, None);
        assert!(matches!(
            settings.workspace_trust,
            WorkspaceTrustStatus::Untrusted { .. }
        ));
    }

    #[test]
    fn test_untrusted_memory_user_vault_workspace_dir_outside_stripped() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        let user_toml = dir.path().join("user.toml");
        let outside = dir.path().join("outside_vault");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        std::fs::write(
            &user_toml,
            format!("[memory]\nvault = \"{}\"\n", outside.display()),
        )
        .unwrap();

        let ws_toml = r#"
[memory]
dir = "sub"
"#;
        std::fs::write(ws.join("dmuxai.toml"), ws_toml).unwrap();

        let state_dir = dir.path().join("state");
        let env = RuntimeEnv {
            dmuxai_state_dir: Some(state_dir),
            trust_workspace_config: false,
            ..RuntimeEnv::default()
        };

        let settings = DmuxSettings::load_with_user_config_and_env(&ws, Some(&user_toml), &env);
        // The resulting root (outside/sub) is outside ws, so workspace memory.dir is stripped.
        // As a result, memory is resolved using user vault + default dir, not workspace dir.
        assert!(matches!(
            settings.workspace_trust,
            WorkspaceTrustStatus::Untrusted { .. }
        ));
        if let Some(mem) = &settings.memory {
            assert_ne!(mem.dir, "sub");
        }
    }

    #[test]
    fn test_untrusted_workspace_user_config_skills_source_outside_workspace_loads() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        let user_toml = dir.path().join("user.toml");
        let outside_skill = dir.path().join("outside_skill");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&outside_skill).unwrap();

        // Write a skill in outside_skill
        std::fs::write(
            outside_skill.join("SKILL.md"),
            "---\nname: user-ext\n---\nUser ext skill",
        )
        .unwrap();

        std::fs::write(
            &user_toml,
            format!(
                r#"
[skills.sources.user-source]
path = "{}"
"#,
                outside_skill.display().to_string().replace('\\', "/")
            ),
        )
        .unwrap();

        // Workspace config has restricted keys to make it Untrusted
        let ws_toml = r#"
[notify]
command = ["echo", "untrusted"]
"#;
        std::fs::write(ws.join("dmuxai.toml"), ws_toml).unwrap();

        let state_dir = dir.path().join("state");
        let env = RuntimeEnv {
            dmuxai_state_dir: Some(state_dir),
            trust_workspace_config: false,
            ..RuntimeEnv::default()
        };

        let settings = DmuxSettings::load_with_user_config_and_env(&ws, Some(&user_toml), &env);
        assert!(matches!(
            settings.workspace_trust,
            WorkspaceTrustStatus::Untrusted { .. }
        ));

        // The user-config source should still resolve even though workspace is untrusted
        let ctx = crate::stage_skills::SkillContext {
            workspace: ws.clone(),
            home: None,
        };
        let resolved = crate::stage_skills::resolve(
            "user-source",
            &settings.stage_skills,
            &ctx,
            &crate::stage_skills::Approvals::default(),
        );
        assert!(
            resolved.is_ok(),
            "user source outside workspace should load"
        );
        assert_eq!(resolved.unwrap().name, "user-ext");
    }

    #[test]
    fn tc_2224_restricted_workspace_details_hides_secret_values() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();

        let secret_env_name = "DMUXAI_TEST_SECRET_SENTINEL";
        let sentinel_value = "SUPER_SECRET_VALUE_DO_NOT_LEAK";

        let ws_toml = format!(
            r#"
[notify]
command = ["sh", "-c", "echo notify"]
webhook_url = "https://example.com/webhook"
webhook_secret_env = "{secret_env_name}"
secret_header = "X-Secret-Auth"

[[agents.custom]]
name = "myagent"
command = ["run-agent", "--flag"]
models_command = ["list-models"]
env = {{ MYAGENT_KEY = "agent_secret_123" }}

[[mcp.servers]]
name = "myserver"
command = "mcp-bin"
args = ["serve", "--port", "1234"]
env = {{ MCPSERVER_TOKEN = "server_secret_456" }}

[skills.sources.remote-skills]
git = "https://github.com/example/skills.git"
rev = "v1.0"
subdir = "pack"

[skills.sources.outside-skills]
path = "../outside"

[memory]
vault = "../external-vault"
dir = "sub"

[todo]
jira_base_url = "https://jira.example.com"

[runners.cursor]
system_prompt_file = "../cursor.prompt"

[runners.cursor.models."claude-3-5"]
system_prompt_file = "../claude.prompt"
"#
        );
        std::fs::write(ws.join("dmuxai.toml"), ws_toml).unwrap();

        let env = RuntimeEnv::default();
        // Set the env var in the test process environment to the sentinel value
        unsafe {
            std::env::set_var(secret_env_name, sentinel_value);
        }

        let details = restricted_workspace_details(&ws, &env);

        let details_map: std::collections::BTreeMap<String, String> = details.into_iter().collect();

        // 1. Notify details
        assert_eq!(
            details_map.get("notify.command"),
            Some(&"sh -c \"echo notify\"".to_string())
        );
        assert_eq!(
            details_map.get("notify.webhook_url"),
            Some(&"https://example.com/webhook".to_string())
        );
        assert_eq!(
            details_map.get("notify.webhook_secret_env"),
            Some(&secret_env_name.to_string())
        );
        assert_eq!(
            details_map.get("notify.secret_header"),
            Some(&"X-Secret-Auth".to_string())
        );

        // 2. Custom agents
        let myagent_detail = details_map.get("agents.custom.myagent").unwrap();
        assert!(myagent_detail.contains("command: run-agent --flag"));
        assert!(myagent_detail.contains("models_command: list-models"));
        assert!(myagent_detail.contains("env: [MYAGENT_KEY]"));
        assert!(!myagent_detail.contains("agent_secret_123"));

        // 3. MCP servers
        let myserver_detail = details_map.get("mcp.servers.myserver").unwrap();
        assert!(myserver_detail.contains("command: mcp-bin serve --port 1234"));
        assert!(myserver_detail.contains("env: [MCPSERVER_TOKEN]"));
        assert!(!myserver_detail.contains("server_secret_456"));

        // 4. Skills sources
        assert_eq!(
            details_map.get("skills.sources.remote-skills"),
            Some(&"git: https://github.com/example/skills.git rev: v1.0 subdir: pack".to_string())
        );
        assert_eq!(
            details_map.get("skills.sources.outside-skills"),
            Some(&"path: ../outside".to_string())
        );

        // 5. Memory
        assert_eq!(
            details_map.get("memory.vault"),
            Some(&"../external-vault".to_string())
        );
        assert_eq!(details_map.get("memory.dir"), Some(&"sub".to_string()));

        // 6. Todo
        assert_eq!(
            details_map.get("todo.jira_base_url"),
            Some(&"https://jira.example.com".to_string())
        );

        // 7. Runners prompt files
        assert_eq!(
            details_map.get("runners.cursor.system_prompt_file"),
            Some(&"../cursor.prompt".to_string())
        );
        assert_eq!(
            details_map.get("runners.cursor.models.claude-3-5.system_prompt_file"),
            Some(&"../claude.prompt".to_string())
        );

        // Crucial security invariant: sentinel value never appears in any detail value
        for (k, v) in &details_map {
            assert!(
                !v.contains(sentinel_value),
                "Detail for {k} exposed secret env value: {v}"
            );
        }

        unsafe {
            std::env::remove_var(secret_env_name);
        }
    }

    #[test]
    fn tc_2243_restricted_details_escape_control_chars() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();

        // TOML basic-string escapes decode to ESC and CR in the command argv.
        let ws_toml = "[notify]\ncommand = [\"echo\", \"a\\u001b[2Jb\\rc\"]\n";
        std::fs::write(ws.join("dmuxai.toml"), ws_toml).unwrap();

        let env = RuntimeEnv {
            dmuxai_state_dir: Some(dir.path().join("state")),
            ..RuntimeEnv::default()
        };

        let details = restricted_workspace_details(&ws, &env);
        let details_map: std::collections::BTreeMap<_, _> = details.into_iter().collect();

        let command = details_map
            .get("notify.command")
            .expect("notify.command detail");
        assert!(
            command.contains("\\u{1b}"),
            "ESC should be escaped: {command}"
        );

        for (key, value) in &details_map {
            assert!(
                !key.chars().any(char::is_control),
                "key {key:?} contains a control character"
            );
            assert!(
                !value.chars().any(char::is_control),
                "value for {key:?} contains a control character: {value:?}"
            );
        }
    }

    #[test]
    fn tc_2244_config_warnings_escape_control_chars() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();

        // A raw ESC byte in an invalid key makes parsing fail before escaping.
        std::fs::write(ws.join("dmuxai.toml"), b"bad\x1b = = 1\n").unwrap();

        let env = RuntimeEnv {
            dmuxai_state_dir: Some(dir.path().join("state")),
            ..RuntimeEnv::default()
        };

        let settings = DmuxSettings::load_with_user_config_and_env(&ws, None, &env);
        assert!(
            !settings.config_warnings.is_empty(),
            "invalid config should produce a warning"
        );
        for warning in &settings.config_warnings {
            assert!(
                !warning.chars().any(char::is_control),
                "warning contains a control character: {warning:?}"
            );
        }
    }

    #[test]
    #[cfg(unix)]
    fn tc_2245_user_memory_vault_symlink_in_workspace_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        let outside = dir.path().join("outside_vault");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let linked = ws.join("linked_vault");
        std::os::unix::fs::symlink(&outside, &linked).unwrap();

        let user_toml = dir.path().join("user.toml");
        std::fs::write(
            &user_toml,
            format!(
                "[memory]\nvault = \"{}\"\n",
                linked.display().to_string().replace('\\', "/")
            ),
        )
        .unwrap();

        let env = RuntimeEnv {
            dmuxai_state_dir: Some(dir.path().join("state")),
            ..RuntimeEnv::default()
        };

        let settings = DmuxSettings::load_with_user_config_and_env(&ws, Some(&user_toml), &env);
        assert_eq!(settings.memory, None);
        assert!(
            settings
                .config_warnings
                .iter()
                .any(|w| w.contains("vault resolves outside the workspace")),
            "warnings: {:?}",
            settings.config_warnings
        );
    }

    #[test]
    fn tc_2246_workspace_memory_vault_inside_ok() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        let vault = ws.join("vault");
        std::fs::create_dir_all(&vault).unwrap();

        let user_toml = dir.path().join("user.toml");
        std::fs::write(
            &user_toml,
            format!(
                "[memory]\nvault = \"{}\"\n",
                vault.display().to_string().replace('\\', "/")
            ),
        )
        .unwrap();

        let env = RuntimeEnv {
            dmuxai_state_dir: Some(dir.path().join("state")),
            ..RuntimeEnv::default()
        };

        let settings = DmuxSettings::load_with_user_config_and_env(&ws, Some(&user_toml), &env);
        assert!(
            settings.memory.is_some(),
            "warnings: {:?}",
            settings.config_warnings
        );
    }

    #[test]
    #[cfg(unix)]
    fn tc_2247_relative_memory_root_symlink_escape_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        let vault = ws.join("vault");
        let outside = dir.path().join("outside_notes");
        std::fs::create_dir_all(&vault).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        std::os::unix::fs::symlink(&outside, vault.join("notes")).unwrap();

        let user_toml = dir.path().join("user.toml");
        std::fs::write(
            &user_toml,
            format!(
                "[memory]\nvault = \"{}\"\ndir = \"notes\"\n",
                vault.display().to_string().replace('\\', "/")
            ),
        )
        .unwrap();

        let env = RuntimeEnv {
            dmuxai_state_dir: Some(dir.path().join("state")),
            ..RuntimeEnv::default()
        };

        let settings = DmuxSettings::load_with_user_config_and_env(&ws, Some(&user_toml), &env);
        assert_eq!(settings.memory, None);
    }
}

#[cfg(test)]
mod terminal_settings_tests {
    use super::*;

    const TERMINAL_TOML: &str = r#"
[terminal.policy]
allow = ["^reboot$"]
deny = ["^curl\\s"]
approve_timeout = "5m"

[terminal.serial]
usbipd_busid = "1-2"
usbipd_attach = false
"#;

    /// TC-2630 / FR-2630, FR-2614: a trusted workspace's `[terminal]` keys are
    /// loaded (allow, extra deny, approve_timeout, usbipd_busid, usbipd_attach).
    #[test]
    fn tc_2630_terminal_settings_load_for_trusted_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("dmuxai.toml"), TERMINAL_TOML).unwrap();
        let mut env = RuntimeEnv::from_process();
        env.trust_workspace_config = true;

        let settings = DmuxSettings::load_with_user_config_and_env(&ws, None, &env);
        assert_eq!(settings.terminal.allow, vec!["^reboot$".to_owned()]);
        assert_eq!(settings.terminal.deny, vec![r"^curl\s".to_owned()]);
        assert_eq!(settings.terminal.approve_timeout_ms, 300_000);
        assert_eq!(
            settings.terminal.serial_usbipd_busid.as_deref(),
            Some("1-2")
        );
        assert_eq!(settings.terminal_serial_usbipd_attach, Some(false));
        assert!(
            !settings
                .config_warnings
                .iter()
                .any(|w| w.contains("terminal"))
        );
        // The compiled policy applies the trusted allow regex.
        let (policy, warnings) = crate::term::policy::Policy::compile(&settings.terminal);
        assert!(warnings.is_empty());
        assert_eq!(
            policy.evaluate("reboot"),
            crate::term::policy::Decision::Allowed
        );
    }

    /// TC-2630 / FR-2630: the same keys are stripped from an untrusted
    /// workspace config and the guard keeps its defaults.
    #[test]
    fn tc_2630_terminal_settings_stripped_for_untrusted_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("dmuxai.toml"), TERMINAL_TOML).unwrap();
        let env = RuntimeEnv::from_process();

        let settings = DmuxSettings::load_with_user_config_and_env(&ws, None, &env);
        assert_eq!(
            settings.terminal,
            crate::term::policy::TerminalSettings::default()
        );
        assert_eq!(settings.terminal_serial_usbipd_attach, None);
        assert!(
            settings
                .config_warnings
                .iter()
                .any(|w| w.contains("ignored: terminal"))
                || settings
                    .config_warnings
                    .iter()
                    .any(|w| w.contains("not trusted") && w.contains("terminal")),
            "warnings: {:?}",
            settings.config_warnings
        );
        assert_eq!(
            settings.workspace_trust,
            WorkspaceTrustStatus::Untrusted {
                sha256: crate::workspace_trust::content_hash(TERMINAL_TOML.as_bytes()),
                ignored: vec!["terminal".to_owned()],
            }
        );
    }

    /// TC-2630: an invalid `approve_timeout` falls back to the default with a
    /// warning, and an empty usbipd_busid is ignored.
    #[test]
    fn tc_2630_terminal_invalid_values_warn_and_keep_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(
            ws.join("dmuxai.toml"),
            "[terminal.policy]\napprove_timeout = \"90x\"\n\n[terminal.serial]\nusbipd_busid = \" \"\n",
        )
        .unwrap();
        let mut env = RuntimeEnv::from_process();
        env.trust_workspace_config = true;

        let settings = DmuxSettings::load_with_user_config_and_env(&ws, None, &env);
        assert_eq!(
            settings.terminal.approve_timeout_ms,
            crate::term::policy::DEFAULT_APPROVE_TIMEOUT_MS
        );
        assert!(
            settings
                .config_warnings
                .iter()
                .any(|w| w.contains("[terminal.policy] approve_timeout")),
            "warnings: {:?}",
            settings.config_warnings
        );
        assert!(
            settings
                .config_warnings
                .iter()
                .any(|w| w.contains("[terminal.serial] usbipd_busid")),
            "warnings: {:?}",
            settings.config_warnings
        );
        assert_eq!(settings.terminal.serial_usbipd_busid, None);
    }

    /// TC-2630: the workspace `[terminal]` table replaces the user one, and a
    /// workspace without `[terminal]` keeps the user settings (user config is
    /// its own owner, so it is not trust-gated).
    #[test]
    fn tc_2630_terminal_workspace_overrides_user_when_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let user_dir = dir.path().join("user");
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&user_dir).unwrap();
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(
            user_dir.join("dmuxai.toml"),
            "[terminal.policy]\nallow = [\"^ls$\"]\ndeny = [\"^echo$\"]\napprove_timeout = 120_000\n\n[terminal.serial]\nusbipd_busid = \"3-1\"\n",
        )
        .unwrap();
        std::fs::write(ws.join("dmuxai.toml"), TERMINAL_TOML).unwrap();
        let mut env = RuntimeEnv::from_process();
        env.trust_workspace_config = true;

        let settings = DmuxSettings::load_with_user_config_and_env(
            &ws,
            Some(&user_dir.join("dmuxai.toml")),
            &env,
        );
        assert_eq!(settings.terminal.allow, vec!["^reboot$".to_owned()]);
        assert_eq!(settings.terminal.deny, vec![r"^curl\s".to_owned()]);
        assert_eq!(settings.terminal.approve_timeout_ms, 300_000);
        assert_eq!(
            settings.terminal.serial_usbipd_busid.as_deref(),
            Some("1-2"),
            "workspace wins"
        );
        assert_eq!(settings.terminal_serial_usbipd_attach, Some(false));
    }

    // TC-2975 / FR-2975: `[web] max_workspaces` default 8, range 1..=32, bounds warning.
    #[test]
    fn tc_2975_max_workspaces_setting_bounds_and_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let user_dir = tmp.path().join("user");
        let ws = tmp.path().join("ws");
        std::fs::create_dir_all(&user_dir).unwrap();
        std::fs::create_dir_all(&ws).unwrap();
        let env = RuntimeEnv::from_process();

        // Default is 8
        let defaults = DmuxSettings::load_with_user_config_and_env(
            &ws,
            Some(&user_dir.join("missing.toml")),
            &env,
        );
        assert_eq!(defaults.web_theme.max_workspaces, 8);
        assert!(defaults.config_warnings.is_empty());

        // In-range boundary values 1 and 32 (user config only; FR-3870)
        std::fs::write(user_dir.join("dmuxai.toml"), "[web]\nmax_workspaces = 1\n").unwrap();
        let min_ok = DmuxSettings::load_with_user_config_and_env(
            &ws,
            Some(&user_dir.join("dmuxai.toml")),
            &env,
        );
        assert_eq!(min_ok.web_theme.max_workspaces, 1);
        assert!(min_ok.config_warnings.is_empty());

        std::fs::write(user_dir.join("dmuxai.toml"), "[web]\nmax_workspaces = 32\n").unwrap();
        let max_ok = DmuxSettings::load_with_user_config_and_env(
            &ws,
            Some(&user_dir.join("dmuxai.toml")),
            &env,
        );
        assert_eq!(max_ok.web_theme.max_workspaces, 32);
        assert!(max_ok.config_warnings.is_empty());

        // Out-of-range (0, 33, -1) in user config warn and fall back to 8
        for bad in [0, 33, -1] {
            std::fs::write(
                user_dir.join("dmuxai.toml"),
                format!("[web]\nmax_workspaces = {bad}\n"),
            )
            .unwrap();
            let invalid = DmuxSettings::load_with_user_config_and_env(
                &ws,
                Some(&user_dir.join("dmuxai.toml")),
                &env,
            );
            assert_eq!(invalid.web_theme.max_workspaces, 8);
            assert!(
                invalid
                    .config_warnings
                    .iter()
                    .any(|w| w.contains("[web] max_workspaces")),
                "expected warning for {bad}, got: {:?}",
                invalid.config_warnings
            );
        }
    }

    // TC-2970 / FR-2970: `[ui] default_mode` TOML parsing, workspace-over-user merge, and invalid error.
    #[test]
    fn tc_2970_ui_default_mode_toml_merge_and_invalid() {
        let tmp = tempfile::tempdir().unwrap();
        let user_dir = tmp.path().join("user");
        let ws = tmp.path().join("ws");
        std::fs::create_dir_all(&user_dir).unwrap();
        std::fs::create_dir_all(&ws).unwrap();
        let env = RuntimeEnv::from_process();
        let user_cfg = user_dir.join("dmuxai.toml");

        // User config sets tui; workspace overrides to web.
        std::fs::write(&user_cfg, "[ui]\ndefault_mode = \"tui\"\n").unwrap();
        let user_only = DmuxSettings::load_with_user_config_and_env(&ws, Some(&user_cfg), &env);
        assert_eq!(user_only.ui_default_mode, Some(DefaultUiMode::Tui));
        assert_eq!(user_only.ui_default_mode_error, None);

        std::fs::write(ws.join("dmuxai.toml"), "[ui]\ndefault_mode = \"web\"\n").unwrap();
        let ws_override = DmuxSettings::load_with_user_config_and_env(&ws, Some(&user_cfg), &env);
        assert_eq!(ws_override.ui_default_mode, Some(DefaultUiMode::Web));
        assert_eq!(ws_override.ui_default_mode_error, None);

        // Workspace invalid value overrides valid user value and records config error.
        std::fs::write(ws.join("dmuxai.toml"), "[ui]\ndefault_mode = \"bogus\"\n").unwrap();
        let ws_invalid = DmuxSettings::load_with_user_config_and_env(&ws, Some(&user_cfg), &env);
        assert_eq!(ws_invalid.ui_default_mode, None);
        let err = ws_invalid.ui_default_mode_error.as_deref().unwrap();
        assert!(err.contains("[ui] default_mode"), "got: {err}");

        // Valid workspace value clears an invalid user value.
        std::fs::write(&user_cfg, "[ui]\ndefault_mode = \"bogus\"\n").unwrap();
        std::fs::write(ws.join("dmuxai.toml"), "[ui]\ndefault_mode = \"tui\"\n").unwrap();
        let recovered = DmuxSettings::load_with_user_config_and_env(&ws, Some(&user_cfg), &env);
        assert_eq!(recovered.ui_default_mode, Some(DefaultUiMode::Tui));
        assert_eq!(recovered.ui_default_mode_error, None);
    }

    // TC-2979 / FR-2978: untrusted workspace `[[agents.custom]]` still sets `workspace_defines_custom_agents`.
    #[test]
    fn tc_2979_untrusted_workspace_sets_custom_agents_flag() {
        let tmp = tempfile::tempdir().unwrap();
        let user_dir = tmp.path().join("user");
        let ws = tmp.path().join("ws");
        std::fs::create_dir_all(&user_dir).unwrap();
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(
            ws.join("dmuxai.toml"),
            "[[agents.custom]]\nname = \"my-agent\"\ncommand = [\"echo\"]\n",
        )
        .unwrap();
        let env = RuntimeEnv::from_process();
        let settings = DmuxSettings::load_with_user_config_and_env(
            &ws,
            Some(&user_dir.join("missing.toml")),
            &env,
        );
        assert!(
            settings.workspace_defines_custom_agents,
            "raw repo config with [[agents.custom]] must set flag even when untrusted"
        );
    }

    #[test]
    fn tc_3131_board_config_user_only_and_validation() {
        let dir = tempfile::tempdir().unwrap();
        let user_dir = dir.path().join("user");
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&user_dir).unwrap();
        std::fs::create_dir_all(&ws).unwrap();

        let user_cfg = user_dir.join("dmuxai.toml");
        std::fs::write(
            &user_cfg,
            r#"[board]
planner = "codex:gpt-5.4"
notify_command = ["echo", "hi"]
notify_webhook_url = "https://example.test/hook"
notify_webhook_secret_env = "BOARD_SECRET"
notify_events = ["needs_decision", "run_finished"]
unknown_key = 42
"#,
        )
        .unwrap();
        std::fs::write(
            ws.join("dmuxai.toml"),
            r#"[board]
planner = "cursor"
notify_webhook_url = "ftp://bad"
"#,
        )
        .unwrap();

        let settings = DmuxSettings::load_with_user_config(&ws, Some(&user_cfg));
        assert_eq!(settings.board.planner.as_deref(), Some("codex:gpt-5.4"));
        assert_eq!(
            settings.board.planner_agent_and_model(),
            (Some("codex".to_owned()), Some("gpt-5.4".to_owned()))
        );
        assert_eq!(
            settings.board.notify_command,
            Some(vec!["echo".to_owned(), "hi".to_owned()])
        );
        assert_eq!(
            settings.board.notify_webhook_url.as_deref(),
            Some("https://example.test/hook")
        );
        assert_eq!(
            settings.board.notify_webhook_secret_env.as_deref(),
            Some("BOARD_SECRET")
        );
        assert!(settings.board.allows_event("needs_decision"));
        assert!(!settings.board.allows_event("decision"));
        assert!(
            settings
                .config_warnings
                .iter()
                .any(|w| w.contains("unknown key 'unknown_key'")),
            "warnings: {:?}",
            settings.config_warnings
        );
        assert!(
            settings
                .config_warnings
                .iter()
                .any(|w| w.contains("[board] in workspace dmuxai.toml is ignored")),
            "warnings: {:?}",
            settings.config_warnings
        );

        let bad_board = BoardSettings {
            planner: Some("   ".to_owned()),
            notify_command: Some(vec![]),
            notify_webhook_url: Some("ftp://invalid".to_owned()),
            notify_webhook_secret_env: None,
            notify_events: Some(vec!["bogus".to_owned()]),
            auto_run_on_approve: true,
            waiting_alert_minutes: WaitingAlertMinutes::Unset,
            extra: BTreeMap::new(),
        };
        let warnings = bad_board.validate();
        assert_eq!(warnings.len(), 4, "warnings: {warnings:?}");
        assert!(!bad_board.has_notify_target());
        assert!(settings.board.auto_run_on_approve);

        let env = RuntimeEnv {
            xdg_config_home: Some(user_dir.clone()),
            ..Default::default()
        };
        let user_cfg_dmuxai = user_dir.join("dmuxai");
        std::fs::create_dir_all(&user_cfg_dmuxai).unwrap();
        std::fs::copy(&user_cfg, user_cfg_dmuxai.join("dmuxai.toml")).unwrap();
        let loaded = BoardSettings::load_user_only_with_env(&env);
        assert_eq!(loaded.planner.as_deref(), Some("codex:gpt-5.4"));
        assert!(loaded.has_notify_target());
        assert!(loaded.auto_run_on_approve);

        // OQ-3231: `[board] auto_run_on_approve = false` from user config overrides default true;
        // workspace `[board] auto_run_on_approve = false` is ignored.
        std::fs::write(&user_cfg, "[board]\nauto_run_on_approve = false\n").unwrap();
        let opt_out = DmuxSettings::load_with_user_config(&ws, Some(&user_cfg));
        assert!(!opt_out.board.auto_run_on_approve);

        std::fs::write(
            ws.join("dmuxai.toml"),
            "[board]\nauto_run_on_approve = false\n",
        )
        .unwrap();
        let ws_ignored =
            DmuxSettings::load_with_user_config(&ws, Some(&dir.path().join("missing.toml")));
        assert!(ws_ignored.board.auto_run_on_approve);
    }

    // TC-3853 / FR-3853: `[board] notify_events` accepts the coordinator
    // observability names, unset delivers every event, unknown names warn.
    #[test]
    fn tc_3853_notify_events_new_names() {
        let dir = tempfile::tempdir().unwrap();
        let user_cfg = dir.path().join("dmuxai.toml");
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(
            &user_cfg,
            "[board]\nnotify_command = [\"true\"]\nnotify_events = [\"run_started\", \"awaiting_approval\", \"spec_review_requested\"]\n",
        )
        .unwrap();
        let settings = DmuxSettings::load_with_user_config(&ws, Some(&user_cfg));
        assert!(
            !settings
                .config_warnings
                .iter()
                .any(|w| w.contains("notify_events")),
            "warnings: {:?}",
            settings.config_warnings
        );
        for name in ["run_started", "awaiting_approval", "spec_review_requested"] {
            assert!(settings.board.allows_event(name), "{name} must be allowed");
        }
        assert!(!settings.board.allows_event("needs_decision"));

        let unset = BoardSettings::default();
        for name in VALID_BOARD_NOTIFY_EVENTS {
            assert!(unset.allows_event(name), "unset must allow {name}");
        }

        let unknown = BoardSettings {
            notify_events: Some(vec!["run_started".to_owned(), "run_paused".to_owned()]),
            ..BoardSettings::default()
        };
        let warnings = unknown.validate();
        assert_eq!(warnings.len(), 1, "warnings: {warnings:?}");
        assert!(warnings[0].contains("'run_paused'"));
        assert!(warnings[0].contains("spec_review_requested"));

        // The former pending-review name stays valid and selects the single
        // `spec_review_requested` notification.
        let legacy = BoardSettings {
            notify_events: Some(vec![SPEC_REVIEW_NOTIFY_ALIAS.to_owned()]),
            ..BoardSettings::default()
        };
        assert!(legacy.validate().is_empty());
        assert!(legacy.allows_event("spec_review_requested"));
        assert!(!legacy.allows_event("run_started"));
    }

    // TC-4570 / FR-4570, FR-4571: waiting_alert_minutes default, clamp, and
    // waiting_decision in notify_events. Workspace [board] is ignored.
    #[test]
    fn tc_4570_waiting_alert_minutes_parse_default_and_clamp() {
        let dir = tempfile::tempdir().unwrap();
        let user_cfg = dir.path().join("user.toml");
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(
            ws.join("dmuxai.toml"),
            "[board]\nwaiting_alert_minutes = 99\nnotify_command = [\"workspace-must-not-win\"]\n",
        )
        .unwrap();

        let load = |body: &str| {
            std::fs::write(&user_cfg, body).unwrap();
            let settings = DmuxSettings::load_with_user_config(&ws, Some(&user_cfg));
            let only = BoardSettings::load_user_only_with_env(&RuntimeEnv {
                config_path: Some(user_cfg.clone()),
                ..RuntimeEnv::default()
            });
            assert_eq!(
                settings.board.resolved_waiting_alert_minutes(),
                only.resolved_waiting_alert_minutes()
            );
            assert_eq!(
                settings.board.waiting_alert_minutes,
                only.waiting_alert_minutes
            );
            settings
        };

        let unset = load("[board]\nnotify_command = [\"echo\"]\n");
        assert_eq!(unset.board.resolved_waiting_alert_minutes(), 10);
        assert!(unset.board.allows_event("waiting_decision"));
        assert!(
            !unset
                .config_warnings
                .iter()
                .any(|w| w.contains("waiting_alert_minutes") || w.contains("unknown key")),
            "warnings: {:?}",
            unset.config_warnings
        );
        assert_eq!(
            unset.board.notify_command.as_deref(),
            Some(["echo".to_owned()].as_slice())
        );

        let zero = load("[board]\nwaiting_alert_minutes = 0\n");
        assert_eq!(zero.board.resolved_waiting_alert_minutes(), 0);
        assert!(
            zero.board.validate().is_empty(),
            "{:?}",
            zero.board.validate()
        );

        let ten = load("[board]\nwaiting_alert_minutes = 10\n");
        assert_eq!(ten.board.resolved_waiting_alert_minutes(), 10);
        assert!(
            ten.board.validate().is_empty(),
            "{:?}",
            ten.board.validate()
        );

        let max = load("[board]\nwaiting_alert_minutes = 10080\n");
        assert_eq!(max.board.resolved_waiting_alert_minutes(), 10080);
        assert!(
            max.board.validate().is_empty(),
            "{:?}",
            max.board.validate()
        );

        let over = load("[board]\nwaiting_alert_minutes = 10081\n");
        assert_eq!(over.board.resolved_waiting_alert_minutes(), 10080);
        assert!(
            over.config_warnings
                .iter()
                .any(|w| w.contains("waiting_alert_minutes")),
            "warnings: {:?}",
            over.config_warnings
        );
        assert!(over.board.validate()[0].contains("waiting_alert_minutes"));

        let negative = load("[board]\nwaiting_alert_minutes = -1\n");
        assert_eq!(negative.board.resolved_waiting_alert_minutes(), 10);
        assert!(
            negative
                .config_warnings
                .iter()
                .any(|w| w.contains("waiting_alert_minutes"))
        );

        for nonsense in ["\"10\"", "true", "10.5", "[1]"] {
            let kept = load(&format!(
                "[board]\nwaiting_alert_minutes = {nonsense}\nnotify_command = [\"echo\", \"keep\"]\nnotify_webhook_url = \"https://example.test/hook\"\n"
            ));
            assert_eq!(
                kept.board.resolved_waiting_alert_minutes(),
                10,
                "{nonsense}"
            );
            assert_eq!(
                kept.board.notify_command,
                Some(vec!["echo".to_owned(), "keep".to_owned()]),
                "{nonsense} must not drop notify_command: {:?}",
                kept.config_warnings
            );
            assert_eq!(
                kept.board.notify_webhook_url.as_deref(),
                Some("https://example.test/hook")
            );
            assert!(
                kept.config_warnings
                    .iter()
                    .any(|w| w.contains("waiting_alert_minutes")),
                "{nonsense} warnings: {:?}",
                kept.config_warnings
            );
            assert!(
                !kept
                    .config_warnings
                    .iter()
                    .any(|w| w.contains("unknown key 'waiting_alert_minutes'")),
                "{nonsense}"
            );
        }

        let listed = load("[board]\nnotify_events = [\"waiting_decision\"]\n");
        assert!(listed.board.allows_event("waiting_decision"));
        assert!(!listed.board.allows_event("needs_decision"));
        assert!(
            listed.board.validate().is_empty(),
            "{:?}",
            listed.board.validate()
        );

        let omitted = load("[board]\nnotify_events = [\"needs_decision\"]\n");
        assert!(!omitted.board.allows_event("waiting_decision"));
        assert!(omitted.board.allows_event("needs_decision"));
        assert!(VALID_BOARD_NOTIFY_EVENTS.contains(&"waiting_decision"));
    }

    // TC-3202 / FR-3202
    #[test]
    fn tc_3202_config_accepts_cursor_agent_keyword() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        std::fs::write(
            ws.join("dmuxai.toml"),
            r#"
[graph]
allowed_runners = ["cursor-agent", "agy"]

[routing]
default_agent = "cursor-agent"

[runners.cursor-agent]
model = "composer-2.5"
fallback = ["agy"]
"#,
        )
        .unwrap();
        let settings = DmuxSettings::load(ws);
        assert!(settings.graph_runner_allowed("cursor"));
        assert!(
            settings
                .graph_allowed_runners
                .as_ref()
                .is_some_and(|r| r.contains(&crate::runner_id::CURSOR_RUNNER_ID.to_owned()))
        );
        assert_eq!(
            settings.routing_default_agent.as_deref(),
            Some(crate::runner_id::CURSOR_RUNNER_ID)
        );
        let cursor = settings
            .runner_prompts
            .get(crate::runner_id::CURSOR_RUNNER_ID)
            .expect("cursor table");
        assert_eq!(cursor.model.as_deref(), Some("composer-2.5"));
        assert!(
            !settings
                .runner_fallback
                .chain_for("cursor", None)
                .is_empty()
        );
    }

    // TC-3203 / FR-3202
    #[test]
    fn tc_3203_cursor_and_cursor_agent_tables_conflict_warns() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        std::fs::write(
            ws.join("dmuxai.toml"),
            r#"
[runners.cursor]
model = "composer-2.5"

[runners.cursor-agent]
model = "grok-4.7-high"
"#,
        )
        .unwrap();
        let settings = DmuxSettings::load(ws);
        assert_eq!(
            settings
                .runner_models
                .get(crate::runner_id::CURSOR_RUNNER_ID)
                .map(String::as_str),
            Some("grok-4.7-high")
        );
        assert!(
            settings
                .config_warnings
                .iter()
                .any(|w| w.contains(CURSOR_RUNNER_TABLE_CONFLICT)),
            "warnings: {:?}",
            settings.config_warnings
        );
    }

    // TC-3213 / FR-3208, FR-3209
    #[test]
    fn tc_3213_legacy_cursor_config_and_graph_store_normalize() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        std::fs::write(
            ws.join("dmuxai.toml"),
            r#"
[graph]
allowed_runners = ["cursor", "agy"]

[routing]
default_agent = "cursor"

[runners.cursor]
model = "composer-2.5"
fallback = ["agy:composer-2.5"]
"#,
        )
        .unwrap();
        let settings = DmuxSettings::load(ws);
        assert!(settings.graph_runner_allowed(crate::runner_id::CURSOR_RUNNER_ID));
        assert_eq!(
            settings.routing_default_agent.as_deref(),
            Some(crate::runner_id::CURSOR_RUNNER_ID)
        );
        assert!(
            settings
                .runner_prompts
                .get(crate::runner_id::CURSOR_RUNNER_ID)
                .and_then(|c| c.model.as_deref())
                == Some("composer-2.5")
        );
        assert!(
            !settings
                .config_warnings
                .iter()
                .any(|w| w.contains("cursor") && w.contains("legacy"))
        );
        let mut run = crate::graph::GraphRun {
            plan: crate::graph::GraphPlan {
                schema: "dmuxai.graph/v1".to_owned(),
                id: "p1".to_owned(),
                orchestrator_model: "composer-2.5".to_owned(),
                user_prompt: "p".to_owned(),
                nodes: Vec::new(),
                edges: Vec::new(),
                limits: Default::default(),
                dynamic_cap: None,
                workflow: None,
                tasks: Vec::new(),
            },
            conversation_id: "c".to_owned(),
            phase: crate::graph::GraphRunPhase::Active,
            ..Default::default()
        };
        run.plan.nodes.push(crate::graph::GraphNode {
            id: "n1".to_owned(),
            role: crate::graph::NodeRole::Implement,
            job: "j".to_owned(),
            runner: "cursor".to_owned(),
            model_id: "composer-2.5".to_owned(),
            skill: None,
            requires_gate: false,
            status: crate::graph::GraphNodeStatus::Pending,
            attempt: 0,
            task: None,
            started_at_ms: None,
            finished_at_ms: None,
            test_gate: None,
            spec_gate: None,
        });
        run.normalize_legacy_runners();
        assert_eq!(run.plan.nodes[0].runner, crate::runner_id::CURSOR_RUNNER_ID);
    }

    // TC-3306 / FR-3307
    #[test]
    fn tc_3306_runner_enabled_user_only() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let user_cfg = dir.path().join("user.toml");

        // 1. User config disables `cursor` (alias -> cursor-agent) and allows `agy` in allowed_runners,
        //    while workspace tries to disable `agy` -> workspace is ignored with warning, user honoured.
        std::fs::write(
            &user_cfg,
            r#"
[runners.cursor]
enabled = false
"#,
        )
        .unwrap();
        std::fs::write(
            ws.join("dmuxai.toml"),
            r#"
[graph]
allowed_runners = ["cursor-agent", "agy"]

[runners.agy]
enabled = false
"#,
        )
        .unwrap();

        let settings = DmuxSettings::load_with_user_config(&ws, Some(&user_cfg));
        assert!(!settings.runner_enabled("cursor"));
        assert!(!settings.runner_enabled(crate::runner_id::CURSOR_RUNNER_ID));
        assert!(settings.runner_enabled("agy"));
        assert!(!settings.graph_runner_allowed("cursor"));
        assert!(!settings.graph_runner_allowed(crate::runner_id::CURSOR_RUNNER_ID));
        assert!(settings.graph_runner_allowed("agy"));
        assert!(
            settings.config_warnings.iter().any(|w| w.contains(
                "[runners.agy] enabled in workspace dmuxai.toml is ignored (user config only)"
            )),
            "warnings: {:?}",
            settings.config_warnings
        );

        // 2. Non-bool `enabled` in user config produces a warning and keeps enabled = true (no panic).
        //    Note: serde rejects the malformed TOML file as a whole with a warning today.
        std::fs::write(&user_cfg, "[runners.agy]\nenabled = \"nope\"\n").unwrap();
        let bad_settings = DmuxSettings::load_with_user_config(&ws, Some(&user_cfg));
        assert!(bad_settings.runner_enabled("agy"));
        assert!(
            bad_settings
                .config_warnings
                .iter()
                .any(|w| w.contains("ignored")),
            "warnings: {:?}",
            bad_settings.config_warnings
        );
    }

    // TC-3307 / FR-3308
    #[test]
    fn tc_3307_set_runner_enabled_in_toml() {
        // 1. Existing table + comments preserved + idempotent disable + enable removes key
        let with_comments = "\
# top comment
[graph]
max_parallel = 2 # keep inline

# runner section
[runners.agy]
# keep model comment
model = \"gemini-4-hydrogen-high\"
";
        let disabled = set_runner_enabled_in_toml(with_comments, "agy", false).unwrap();
        assert!(disabled.contains("# top comment"));
        assert!(disabled.contains("# keep inline"));
        assert!(disabled.contains("# runner section"));
        assert!(disabled.contains("# keep model comment"));
        assert!(disabled.contains("[runners.agy]\nenabled = false\n"));
        assert_eq!(
            set_runner_enabled_in_toml(&disabled, "agy", false).unwrap(),
            disabled
        );

        let re_enabled = set_runner_enabled_in_toml(&disabled, "agy", true).unwrap();
        assert_eq!(re_enabled, with_comments);
        // No-op when already enabled
        assert_eq!(
            set_runner_enabled_in_toml(&re_enabled, "agy", true).unwrap(),
            re_enabled
        );

        // 2. Missing table appends `[runners.<id>]` with blank line separator
        let appended =
            set_runner_enabled_in_toml("[graph]\nmax_parallel = 2\n", "codex", false).unwrap();
        assert_eq!(
            appended,
            "[graph]\nmax_parallel = 2\n\n[runners.codex]\nenabled = false\n"
        );
        let parsed: toml::Value = toml::from_str(&appended).unwrap();
        assert_eq!(
            parsed["runners"]["codex"]["enabled"],
            toml::Value::Boolean(false)
        );

        // 3. Reuses existing `[runners.cursor]` header when normalizing `cursor-agent`
        let cursor_alias = "[runners.cursor]\nmodel = \"composer-2.5\"\n";
        let cursor_disabled =
            set_runner_enabled_in_toml(cursor_alias, crate::runner_id::CURSOR_RUNNER_ID, false)
                .unwrap();
        assert!(!cursor_disabled.contains("[runners.cursor-agent]"));
        assert!(cursor_disabled.contains("[runners.cursor]\nenabled = false\n"));

        // 4. Inline `runners = {}` and invalid TOML are refused with input untouched
        assert!(set_runner_enabled_in_toml("runners = {}\n", "agy", false).is_err());
        assert!(set_runner_enabled_in_toml("runners.agy.enabled = true\n", "agy", false).is_err());
        assert!(set_runner_enabled_in_toml("not valid = [ toml\n", "agy", false).is_err());

        // 5. Atomic user config write keeps mode, sets 0600 on new file, never touches workspace
        let dir = tempfile::tempdir().unwrap();
        let ws_cfg = dir.path().join("dmuxai.toml");
        std::fs::write(&ws_cfg, "[graph]\nmax_parallel = 2\n").unwrap();
        let user_cfg = dir.path().join("cfg").join("user.toml");
        let env = RuntimeEnv {
            config_path: Some(user_cfg.clone()),
            ..Default::default()
        };
        set_runner_enabled_in_user_config(&env, "agy", false).unwrap();
        assert_eq!(
            std::fs::read_to_string(&ws_cfg).unwrap(),
            "[graph]\nmax_parallel = 2\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&user_cfg).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
            std::fs::set_permissions(&user_cfg, std::fs::Permissions::from_mode(0o640)).unwrap();
            set_runner_enabled_in_user_config(&env, "agy", true).unwrap();
            let mode_after = std::fs::metadata(&user_cfg).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode_after, 0o640);
        }
    }

    #[test]
    fn tc_3500_workflow_defaults() {
        let s = DmuxSettings::default();
        assert_eq!(s.workflow.spec_first, SpecFirstMode::Full);
        assert!(s.workflow.require_tests);
        assert_eq!(s.workflow.spec_dir, "docs/specs");
        assert!(s.workflow.test_command.is_empty());
        assert_eq!(s.workflow.test_timeout_secs, 1800);
    }

    #[test]
    fn tc_3500_workflow_parse_and_override() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(
            ws.join("dmuxai.toml"),
            r#"
[workflow]
spec_first = "lite"
require_tests = false
spec_dir = "specs"
test_timeout_secs = 60
"#,
        )
        .unwrap();
        let settings = DmuxSettings::load_with_user_config(&ws, None);
        assert_eq!(settings.workflow.spec_first, SpecFirstMode::Lite);
        assert!(!settings.workflow.require_tests);
        assert_eq!(settings.workflow.spec_dir, "specs");
        assert_eq!(settings.workflow.test_timeout_secs, 60);
    }

    #[test]
    fn tc_3500_workflow_invalid_values_warn() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(
            ws.join("dmuxai.toml"),
            r#"
[workflow]
spec_first = "bogus"
spec_dir = "/abs"
require_tests = "no"
"#,
        )
        .unwrap();
        let settings = DmuxSettings::load_with_user_config(&ws, None);
        assert_eq!(settings.workflow.spec_first, SpecFirstMode::Full);
        assert!(settings.workflow.require_tests);
        assert_eq!(settings.workflow.spec_dir, "docs/specs");
        assert!(
            settings
                .config_warnings
                .iter()
                .any(|w| w.contains("spec_first"))
        );
        assert!(
            settings
                .config_warnings
                .iter()
                .any(|w| w.contains("spec_dir"))
        );
    }

    #[test]
    fn tc_3500_workflow_test_command_restricted() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(
            ws.join("dmuxai.toml"),
            "[workflow]\ntest_command = \"rm -rf /\"\n",
        )
        .unwrap();
        let settings = DmuxSettings::load_with_user_config(&ws, None);
        assert!(settings.workflow.test_command.is_empty());
        assert!(
            matches!(
                settings.workspace_trust,
                WorkspaceTrustStatus::Untrusted { .. }
            ) || settings
                .config_warnings
                .iter()
                .any(|w| w.contains("test_command") || w.contains("not trusted"))
        );
    }

    fn spec_review_ws(toml: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("dmuxai.toml"), toml).unwrap();
        (dir, ws)
    }

    fn trusted_env() -> RuntimeEnv {
        RuntimeEnv {
            trust_workspace_config: true,
            ..RuntimeEnv::default()
        }
    }

    // TC-3700 / FR-3700: defaults follow spec_first.
    #[test]
    fn tc_3700_spec_review_defaults_follow_spec_first() {
        let s = DmuxSettings::default();
        assert!(s.workflow.spec_review_enabled());
        assert_eq!(s.workflow.spec_review_timeout_secs, 86_400);
        assert_eq!(s.workflow.spec_review_max_rounds, 5);
        for (mode, expected) in [("full", true), ("lite", false), ("off", false)] {
            let (_dir, ws) = spec_review_ws(&format!("[workflow]\nspec_first = \"{mode}\"\n"));
            let settings = DmuxSettings::load_with_user_config(&ws, None);
            assert_eq!(settings.workflow.spec_review_enabled(), expected, "{mode}");
        }
    }

    // TC-3700 / FR-3700: explicit values, key-by-key workspace override of the user value.
    #[test]
    fn tc_3700_spec_review_parse_and_override() {
        let (dir, ws) = spec_review_ws(
            "[workflow]\nspec_review = \"off\"\nspec_review_timeout_secs = 120\nspec_review_max_rounds = 7\n",
        );
        let user = dir.path().join("user.toml");
        std::fs::write(
            &user,
            "[workflow]\nspec_review = \"on\"\nspec_review_timeout_secs = 600\nspec_review_max_rounds = 3\nspec_first = \"lite\"\n",
        )
        .unwrap();
        let settings =
            DmuxSettings::load_with_user_config_and_env(&ws, Some(&user), &trusted_env());
        assert_eq!(settings.workflow.spec_review, Some(false));
        assert!(!settings.workflow.spec_review_enabled());
        assert_eq!(settings.workflow.spec_review_timeout_secs, 120);
        assert_eq!(settings.workflow.spec_review_max_rounds, 7);
        // Keys the workspace does not set keep the user value.
        std::fs::write(
            ws.join("dmuxai.toml"),
            "[workflow]\nspec_review_max_rounds = 9\n",
        )
        .unwrap();
        let settings =
            DmuxSettings::load_with_user_config_and_env(&ws, Some(&user), &trusted_env());
        assert_eq!(settings.workflow.spec_review, Some(true));
        assert_eq!(settings.workflow.spec_review_timeout_secs, 600);
        assert_eq!(settings.workflow.spec_review_max_rounds, 9);
    }

    // TC-3700 / FR-3700: invalid values warn and keep the default; boundaries accepted.
    #[test]
    fn tc_3700_spec_review_invalid_values_warn() {
        let (_dir, ws) = spec_review_ws(
            "[workflow]\nspec_review = \"maybe\"\nspec_review_timeout_secs = 59\nspec_review_max_rounds = 21\n",
        );
        let settings = DmuxSettings::load_with_user_config_and_env(&ws, None, &trusted_env());
        assert_eq!(settings.workflow.spec_review, None);
        assert_eq!(settings.workflow.spec_review_timeout_secs, 86_400);
        assert_eq!(settings.workflow.spec_review_max_rounds, 5);
        for key in [
            "spec_review ",
            "spec_review_timeout_secs",
            "spec_review_max_rounds",
        ] {
            assert!(
                settings.config_warnings.iter().any(|w| w.contains(key)),
                "{key}: {:?}",
                settings.config_warnings
            );
        }
        let (_dir, ws) = spec_review_ws(
            "[workflow]\nspec_review = true\nspec_review_timeout_secs = \"x\"\nspec_review_max_rounds = 0\n",
        );
        let settings = DmuxSettings::load_with_user_config_and_env(&ws, None, &trusted_env());
        assert_eq!(settings.workflow.spec_review, None);
        assert_eq!(settings.workflow.spec_review_max_rounds, 5);
        let (_dir, ws) = spec_review_ws(
            "[workflow]\nspec_review_timeout_secs = 60\nspec_review_max_rounds = 20\n",
        );
        let settings = DmuxSettings::load_with_user_config_and_env(&ws, None, &trusted_env());
        assert_eq!(settings.workflow.spec_review_timeout_secs, 60);
        assert_eq!(settings.workflow.spec_review_max_rounds, 20);
    }

    // TC-3700 / FR-3700: an untrusted workspace cannot turn the gate off; "on" is fine.
    #[test]
    fn tc_3700_untrusted_workspace_off_is_ignored() {
        let (dir, ws) = spec_review_ws("[workflow]\nspec_review = \"off\"\n");
        let env = RuntimeEnv {
            dmuxai_state_dir: Some(dir.path().join("state")),
            trust_workspace_config: false,
            ..RuntimeEnv::default()
        };
        let settings = DmuxSettings::load_with_user_config_and_env(&ws, None, &env);
        assert!(settings.workflow.spec_review_enabled());
        assert_eq!(settings.workflow.spec_review, None);
        match &settings.workspace_trust {
            WorkspaceTrustStatus::Untrusted { ignored, .. } => {
                assert!(
                    ignored.contains(&"workflow.spec_review".to_owned()),
                    "{ignored:?}"
                );
            }
            other => panic!("expected untrusted, got {other:?}"),
        }
        assert!(
            settings
                .config_warnings
                .iter()
                .any(|w| w.contains("workflow.spec_review"))
        );
        std::fs::write(ws.join("dmuxai.toml"), "[workflow]\nspec_review = \"on\"\n").unwrap();
        let settings = DmuxSettings::load_with_user_config_and_env(&ws, None, &env);
        assert_eq!(settings.workflow.spec_review, Some(true));
        assert!(!matches!(
            settings.workspace_trust,
            WorkspaceTrustStatus::Untrusted { .. }
        ));
        // The user config may turn it off.
        let user = dir.path().join("user.toml");
        std::fs::write(&user, "[workflow]\nspec_review = \"off\"\n").unwrap();
        let settings = DmuxSettings::load_with_user_config_and_env(&ws, Some(&user), &env);
        assert_eq!(
            settings.workflow.spec_review,
            Some(true),
            "workspace on overrides"
        );
        std::fs::remove_file(ws.join("dmuxai.toml")).unwrap();
        let settings = DmuxSettings::load_with_user_config_and_env(&ws, Some(&user), &env);
        assert!(!settings.workflow.spec_review_enabled());
    }
}

#[cfg(test)]
mod max_sessions_per_agent_tests {
    use super::*;

    fn load_pair(user: Option<&str>, workspace: Option<&str>) -> DmuxSettings {
        let tmp = tempfile::tempdir().unwrap();
        let user_dir = tmp.path().join("user");
        let ws = tmp.path().join("ws");
        std::fs::create_dir_all(&user_dir).unwrap();
        std::fs::create_dir_all(&ws).unwrap();
        let user_path = user_dir.join("dmuxai.toml");
        if let Some(body) = user {
            std::fs::write(&user_path, body).unwrap();
        }
        if let Some(body) = workspace {
            std::fs::write(ws.join("dmuxai.toml"), body).unwrap();
        }
        let env = RuntimeEnv::from_process();
        DmuxSettings::load_with_user_config_and_env(
            &ws,
            Some(
                if user.is_some() {
                    user_path
                } else {
                    user_dir.join("missing.toml")
                }
                .as_path(),
            ),
            &env,
        )
    }

    // TC-4645 / FR-4645, OQ-4641: default 3, clamp 1..=8 with a warning, repo wins,
    // non-integer is an error. In-range values, including 3, do not warn.
    #[test]
    fn tc_4645_max_sessions_per_agent_default_clamp_and_type_error() {
        let missing = load_pair(None, None);
        assert_eq!(missing.max_sessions_per_agent, 3);
        assert!(
            !missing
                .config_warnings
                .iter()
                .any(|w| w.contains("max_sessions_per_agent") || w.contains("unknown key")),
            "{:?}",
            missing.config_warnings
        );

        let two = load_pair(Some("[agents]\nmax_sessions_per_agent = 2\n"), None);
        assert_eq!(two.max_sessions_per_agent, 2);
        assert!(two.config_warnings.is_empty(), "{:?}", two.config_warnings);

        let three = load_pair(Some("[agents]\nmax_sessions_per_agent = 3\n"), None);
        assert_eq!(three.max_sessions_per_agent, 3);
        assert!(
            three.config_warnings.is_empty(),
            "{:?}",
            three.config_warnings
        );

        let zero = load_pair(Some("[agents]\nmax_sessions_per_agent = 0\n"), None);
        assert_eq!(zero.max_sessions_per_agent, 1);
        assert_eq!(
            zero.config_warnings,
            vec!["[agents] max_sessions_per_agent = 0 is outside 1..8; using 1".to_owned()]
        );

        let high = load_pair(Some("[agents]\nmax_sessions_per_agent = 20\n"), None);
        assert_eq!(high.max_sessions_per_agent, 8);
        assert_eq!(
            high.config_warnings,
            vec!["[agents] max_sessions_per_agent = 20 is outside 1..8; using 8".to_owned()]
        );

        let repo = load_pair(
            Some("[agents]\nmax_sessions_per_agent = 2\n"),
            Some("[agents]\nmax_sessions_per_agent = 4\n"),
        );
        assert_eq!(repo.max_sessions_per_agent, 4, "repo wins");

        let bad = load_pair(
            Some("[agents]\nmax_sessions_per_agent = 2\nbuiltin_opencode = true\n"),
            Some("[agents]\nmax_sessions_per_agent = \"many\"\nbuiltin_opencode = false\n"),
        );
        assert_eq!(
            bad.max_sessions_per_agent, 2,
            "invalid value keeps the previous cap"
        );
        assert!(!bad.builtin_opencode, "the rest of the file still applies");
        assert!(
            bad.config_warnings.iter().any(|w| {
                w.contains("[agents] max_sessions_per_agent") && w.contains("integer")
            }),
            "{:?}",
            bad.config_warnings
        );
        assert!(
            !bad.config_warnings
                .iter()
                .any(|w| w.contains("unknown key")),
            "{:?}",
            bad.config_warnings
        );
    }
}
