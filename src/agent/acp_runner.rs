//! Shared ACP turn helper for Cursor and grok (FR-1300, FR-1301, FR-1412).

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use tokio::sync::mpsc;

use super::acp::{
    AcpLifecycle, AcpRunnerKind, AcpTurnConfig, PermissionContext, new_cancel_flag, run_acp_turn,
};
use super::{
    Agent, AgentError, AgentErrorKind, AgentRequest, OutputContext, RunnerNotInstalledTarget,
    classify_login_failure, prompt_with_image_tokens, runner_not_installed_error,
};

/// Maps an ACP error (string or io::Error) into an [`AgentError`] (FR-2836).
///
/// Classifies login failures into [`AgentErrorKind::Auth`] with a runner-specific
/// hint, falling back to [`AgentErrorKind::Provider`].
pub fn map_acp_error(runner: &str, error: impl std::fmt::Display) -> AgentError {
    let msg = error.to_string();
    classify_login_failure(runner, AgentErrorKind::Provider, &msg)
        .unwrap_or_else(|| AgentError::provider(msg))
}

/// Maps an ACP turn `io::Error` into an [`AgentError`], surfacing
/// `io::ErrorKind::NotFound` as an actionable `runner_not_installed` error
/// (FR-3882) and delegating other errors to [`map_acp_error`].
pub fn map_acp_io_error(
    runner: &str,
    target: RunnerNotInstalledTarget<'_>,
    program: &Path,
    error: std::io::Error,
) -> AgentError {
    if error.kind() == std::io::ErrorKind::NotFound {
        return runner_not_installed_error(target, &program.to_string_lossy());
    }
    map_acp_error(runner, error)
}

pub fn acp_cancel_for_turn() -> Arc<AtomicBool> {
    new_cancel_flag()
}

#[allow(clippy::too_many_arguments)]
pub async fn run_agent_acp_turn(
    program: &Path,
    args: &[String],
    cwd: &Path,
    request: &AgentRequest,
    agent: Agent,
    event_tx: &mpsc::Sender<super::AgentOutput>,
    permission_ctx: PermissionContext,
    runner: AcpRunnerKind,
    lifecycle: AcpLifecycle,
    cancel: Arc<AtomicBool>,
    error_emitted: Option<Arc<AtomicBool>>,
    requested_model: Option<String>,
    session_config_model: Option<&str>,
    reasoning_effort: Option<&str>,
) -> std::io::Result<AcpTurnResult> {
    let context = OutputContext::from(request);
    let prompt = prompt_with_image_tokens(&request.prompt, &request.image_paths);
    let config = AcpTurnConfig {
        runner,
        policy: request.policy,
        lifecycle,
        requested_model,
        session_config_model: session_config_model.map(str::to_owned),
        reasoning_effort: reasoning_effort.map(str::to_owned),
        cancel,
        error_emitted,
    };
    let outcome = run_acp_turn(
        program,
        args,
        cwd,
        &prompt,
        request.resume_session.as_deref(),
        permission_ctx,
        event_tx,
        agent,
        &context,
        config,
    )
    .await?;
    Ok(AcpTurnResult {
        cancelled: outcome.cancelled(),
        session_id: outcome.session_id,
    })
}

/// Result of one ACP turn for the caller's lifecycle handling (FR-1416).
#[derive(Debug, Clone, Default)]
pub struct AcpTurnResult {
    pub session_id: Option<String>,
    pub cancelled: bool,
}

/// Validate a requested model for an ACP runner; never drop it silently (FR-1415).
pub fn acp_model_arg(runner: &str, model: Option<&str>) -> Result<Option<String>, String> {
    match model.map(str::trim).filter(|m| !m.is_empty()) {
        None => Ok(None),
        Some(model) => dmuxai::model_policy::validate_model_for_runner_with(runner, model, false)
            .map(|()| Some(model.to_owned()))
            .map_err(|error| format!("{runner} ACP refused model `{model}`: {error}")),
    }
}

/// Cursor ACP argv: root options before the `acp` subcommand (FR-1300, FR-1415).
pub fn cursor_acp_argv(model: Option<&str>, cwd: &Path) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    if let Some(model) = acp_model_arg(dmuxai::runner_id::CURSOR_RUNNER_ID, model)? {
        args.push("--model".to_owned());
        args.push(model);
    }
    // Best-effort: match legacy stream-json sandbox when the ACP CLI supports it (OQ-1326).
    args.push("--sandbox".to_owned());
    args.push("enabled".to_owned());
    args.push("--workspace".to_owned());
    args.push(cwd.to_string_lossy().into_owned());
    args.push("acp".to_owned());
    Ok(args)
}

/// Grok ACP argv (FR-1412): root flags (`--permission-mode`) precede `agent`;
/// agent flags (`-m`, `--reasoning-effort`) precede `stdio`.
pub fn grok_acp_argv(model: &str, reasoning_effort: Option<&str>, read_only: bool) -> Vec<String> {
    let mut args = Vec::new();
    if read_only {
        args.push("--permission-mode".to_owned());
        args.push("plan".to_owned());
    }
    args.extend(["agent".to_owned(), "-m".to_owned(), model.to_owned()]);
    if let Some(effort) = reasoning_effort.filter(|e| !e.is_empty()) {
        args.push("--reasoning-effort".to_owned());
        args.push(effort.to_owned());
    }
    args.push("stdio".to_owned());
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    // TC-1301 / FR-1301: grok preset + acp protocol builds argv with agent, stdio, and -m.
    #[test]
    fn tc_1301_grok_preset_acp_protocol_argv() {
        let preset = dmuxai::custom_agent::grok_preset("grok");
        let model = "grok-4.7";
        let argv = grok_acp_argv(model, None, false);
        assert_eq!(preset.name, "grok");
        assert!(argv.contains(&"agent".to_owned()));
        assert!(argv.contains(&"stdio".to_owned()));
        assert!(argv.contains(&"-m".to_owned()));
        assert!(argv.contains(&model.to_owned()));
    }

    // TC-1316, TC-1414 / FR-1301, FR-1412: agent-mode grok argv.
    #[test]
    fn tc_1316_1414_grok_acp_argv_puts_model_before_stdio() {
        let args = grok_acp_argv("grok-4.7", Some("high"), false);
        assert_eq!(
            args,
            vec![
                "agent",
                "-m",
                "grok-4.7",
                "--reasoning-effort",
                "high",
                "stdio"
            ]
        );
        assert!(
            !args
                .iter()
                .any(|a| a == "--always-approve" || a == "--permission-mode")
        );
    }

    // TC-1413 / FR-1412: read-only grok puts the root flag before `agent`.
    #[test]
    fn tc_1413_grok_read_only_root_flag_before_agent() {
        let args = grok_acp_argv("grok-4.7", None, true);
        assert_eq!(
            args,
            vec![
                "--permission-mode",
                "plan",
                "agent",
                "-m",
                "grok-4.7",
                "stdio"
            ]
        );
    }

    // TC-1824 / FR-1824 (#212): grok read-only turns carry `--permission-mode plan`;
    // write turns do not.
    #[test]
    fn tc_1824_grok_read_only_uses_plan_permission_mode() {
        let read_only = grok_acp_argv("grok-4.7", None, true);
        assert_eq!(&read_only[..2], ["--permission-mode", "plan"]);
        let write = grok_acp_argv("grok-4.7", None, false);
        assert!(!write.iter().any(|arg| arg == "--permission-mode"));
        assert!(!write.iter().any(|arg| arg == "plan"));
    }

    // FR-1300: cursor root options precede `acp`.
    #[test]
    fn cursor_acp_argv_root_options_before_acp() {
        let args = cursor_acp_argv(Some("composer-2.5"), std::path::Path::new("/p")).unwrap();
        assert_eq!(args.last().map(String::as_str), Some("acp"));
        assert_eq!(&args[..2], ["--model", "composer-2.5"]);
    }

    // TC-1419 / FR-1415: disallowed model fails instead of being dropped.
    #[test]
    fn tc_1419_disallowed_model_is_an_error() {
        assert!(cursor_acp_argv(Some("composer-2.5-fast"), std::path::Path::new("/p")).is_err());
        assert!(acp_model_arg("grok", Some("grok-4.7-build-fast")).is_err());
        assert_eq!(
            acp_model_arg("grok", Some("grok-4.7")).unwrap().as_deref(),
            Some("grok-4.7")
        );
        assert_eq!(acp_model_arg("cursor", None).unwrap(), None);
    }

    // TC-2837 / FR-2836: ACP error mapping produces kind Auth with hint for auth failures
    #[test]
    fn tc_2837_acp_error_mapping_is_auth() {
        let grok_err_text = r#"grok error: {"code":-32000,"data":"no auth method id provided","message":"Authentication required"}"#;
        let io_err = std::io::Error::other(grok_err_text);
        let err = map_acp_error("grok", io_err);
        assert_eq!(err.kind, AgentErrorKind::Auth);
        assert!(err.message.contains("Authentication required"));
        assert!(
            err.message
                .contains("Run `grok login` (or set XAI_API_KEY) and retry.")
        );

        // Runner fallback must not trigger on Auth errors
        assert_eq!(
            dmuxai::runner_fallback::classify_failure(err.kind.as_str(), &err.message),
            None,
            "runner fallback must not trigger on auth errors"
        );
        assert_eq!(
            dmuxai::runner_fallback::classify_failure("auth", &err.message),
            None
        );

        // 429 text maps to Provider
        let err_429 = map_acp_error("grok", std::io::Error::other("429 Too Many Requests"));
        assert_eq!(err_429.kind, AgentErrorKind::Provider);
        assert!(err_429.message.contains("429 Too Many Requests"));

        // Cursor runner error mapping
        let cursor_auth = map_acp_error("Cursor", std::io::Error::other("Cursor: not logged in"));
        assert_eq!(cursor_auth.kind, AgentErrorKind::Auth);
        assert!(
            cursor_auth
                .message
                .contains("Sign in to the Cursor CLI and retry.")
        );
    }
}
