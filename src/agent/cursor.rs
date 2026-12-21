use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

use serde_json::Value;
use tokio::{io::AsyncWriteExt, sync::mpsc, task::JoinHandle};

use super::{
    AdapterError, Agent, AgentAdapter, AgentError, AgentEvent, AgentOutput, AgentRequest,
    ModelInfo, OutputContext, SpawnedAdapter, TurnPolicy, classify_login_failure,
    implement_outcome::ImplementTurnTracker, map_send_error, prompt_with_image_tokens,
};
use dmuxai::process::{apply_child_cwd_tokio, cursor_command};
use dmuxai::runner_protocol::RunnerProtocol;
use dmuxai::settings::DmuxSettings;

use super::acp::PermissionContext;
use super::acp_runner;

const COMMAND_CHANNEL_CAPACITY: usize = 8;
const STDERR_HISTORY_CAPACITY: usize = 8;
/// How long cursor-agent may keep running after its terminal `result` line
/// before its whole process group is stopped. The turn is already finished,
/// and a prompt queued behind it must not wait on a lingering CLI (or on a
/// child that keeps its pipes open).
const TERMINAL_EXIT_GRACE: std::time::Duration = std::time::Duration::from_secs(3);

#[allow(clippy::large_enum_variant)]
enum CursorCommand {
    Send {
        request: AgentRequest,
        is_graph: bool,
    },
    Cancel,
    ListModels,
    SelectModel(String),
    Prewarm,
    Reset,
    Tick,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorAdapterConfig {
    pub prewarm: bool,
    pub prewarm_idle_secs: u64,
    pub protocol: RunnerProtocol,
}

impl Default for CursorAdapterConfig {
    fn default() -> Self {
        Self {
            prewarm: false,
            prewarm_idle_secs: 300,
            protocol: RunnerProtocol::Legacy,
        }
    }
}

impl From<DmuxSettings> for CursorAdapterConfig {
    fn from(settings: DmuxSettings) -> Self {
        Self {
            prewarm: settings.cursor_prewarm,
            prewarm_idle_secs: settings.cursor_prewarm_idle_secs,
            protocol: settings.cursor_protocol,
        }
    }
}

impl From<&DmuxSettings> for CursorAdapterConfig {
    fn from(settings: &DmuxSettings) -> Self {
        Self {
            prewarm: settings.cursor_prewarm,
            prewarm_idle_secs: settings.cursor_prewarm_idle_secs,
            protocol: settings.cursor_protocol,
        }
    }
}

impl CursorAdapterConfig {
    pub fn from_settings(settings: &DmuxSettings, prewarm: bool) -> Self {
        Self {
            prewarm: prewarm && settings.cursor_prewarm,
            prewarm_idle_secs: settings.cursor_prewarm_idle_secs,
            protocol: settings.cursor_protocol,
        }
    }
}

pub struct CursorAdapter {
    command_tx: mpsc::Sender<CursorCommand>,
    #[allow(dead_code)]
    /// Bumped synchronously by `reset()`. The runtime applies a pending reset
    /// before handling any later command, so a reset is never lost or
    /// reordered behind a prompt sent after `/new` (FR-807).
    reset_requests: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl AgentAdapter for CursorAdapter {
    fn agent(&self) -> Agent {
        Agent::Cursor
    }

    fn send(&self, request: AgentRequest) -> Result<(), AdapterError> {
        self.command_tx
            .try_send(CursorCommand::Send {
                request,
                is_graph: false,
            })
            .map_err(map_send_error)
    }

    fn send_graph_node(&self, request: AgentRequest) -> Result<(), AdapterError> {
        self.command_tx
            .try_send(CursorCommand::Send {
                request,
                is_graph: true,
            })
            .map_err(map_send_error)
    }

    fn cancel(&self) -> Result<(), AdapterError> {
        self.command_tx
            .try_send(CursorCommand::Cancel)
            .map_err(map_send_error)
    }

    fn request_models(&self) -> Result<(), AdapterError> {
        self.command_tx
            .try_send(CursorCommand::ListModels)
            .map_err(map_send_error)
    }

    fn select_model(&self, model: String) -> Result<(), AdapterError> {
        self.command_tx
            .try_send(CursorCommand::SelectModel(model))
            .map_err(map_send_error)
    }

    fn prewarm(&self) -> Result<(), AdapterError> {
        self.command_tx
            .try_send(CursorCommand::Prewarm)
            .map_err(map_send_error)
    }

    fn reset(&self) -> Result<(), AdapterError> {
        self.reset_requests
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // Only a wake-up: a full queue is fine because the runtime checks
        // `reset_requests` before every command it handles.
        match self.command_tx.try_send(CursorCommand::Reset) {
            Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => Ok(()),
            Err(error) => Err(map_send_error(error)),
        }
    }

    fn tick(&self) -> Result<(), AdapterError> {
        self.command_tx
            .try_send(CursorCommand::Tick)
            .map_err(map_send_error)
    }
}

pub fn spawn_cursor_adapter(
    event_tx: mpsc::Sender<AgentOutput>,
    cwd: PathBuf,
    config: impl Into<CursorAdapterConfig>,
) -> SpawnedAdapter {
    let config = config.into();
    let (command_tx, command_rx) = mpsc::channel(COMMAND_CHANNEL_CAPACITY);
    let reset_requests = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let worker = tokio::spawn(runtime_loop(
        command_rx,
        event_tx,
        cwd,
        config,
        reset_requests.clone(),
    ));
    (
        Box::new(CursorAdapter {
            command_tx,
            reset_requests,
        }),
        worker,
    )
}

struct WarmProcess {
    program: OsString,
    argv: Vec<OsString>,
    cwd: PathBuf,
    env_bin: Option<OsString>,
    child: Option<tokio::process::Child>,
    spawned_at: Instant,
    #[cfg(unix)]
    #[allow(dead_code)]
    group_guard: Option<dmuxai::process::supervisor::GroupGuard>,
}

impl Drop for WarmProcess {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            #[cfg(unix)]
            if let Some(id) = child.id() {
                let _ = dmuxai::process::supervisor::signal_group(
                    id,
                    dmuxai::process::supervisor::GroupSignal::Kill,
                );
            }
            let _ = child.start_kill();
        }
    }
}

async fn reap_warm_process(mut warm: WarmProcess) {
    if let Some(mut child) = warm.child.take() {
        #[cfg(unix)]
        if let Some(id) = child.id() {
            let _ = dmuxai::process::supervisor::signal_group(
                id,
                dmuxai::process::supervisor::GroupSignal::Term,
            );
            let _ = tokio::time::timeout(std::time::Duration::from_millis(500), child.wait()).await;
            // Always clean up the rest of the group, even if the leader exited
            // in time: children may ignore SIGTERM.
            let _ = dmuxai::process::supervisor::signal_group(
                id,
                dmuxai::process::supervisor::GroupSignal::Kill,
            );
        }
        let _ = child.start_kill();
        let _ = child.wait().await;
    }
}

fn spawn_warm_process(
    resume_session: Option<&str>,
    selected_model: Option<&str>,
    mode: TurnPolicy,
    cwd: &Path,
) -> io::Result<WarmProcess> {
    let mut command = cursor_command()?;
    configure_command(&mut command, resume_session, selected_model, mode, cwd);
    let program = command.as_std().get_program().to_os_string();
    let argv = command
        .as_std()
        .get_args()
        .map(|s| s.to_os_string())
        .collect::<Vec<_>>();
    let env_bin = std::env::var_os("DMUXAI_CURSOR_BIN");
    dmuxai::process::supervisor::configure_child(
        &mut command,
        &dmuxai::process::supervisor::ChildOptions::default(),
    );
    apply_child_cwd_tokio(&mut command, cwd);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let child = command.spawn()?;
    #[cfg(unix)]
    let group_guard = child
        .id()
        .map(dmuxai::process::supervisor::GroupGuard::register);
    #[cfg(not(unix))]
    let group_guard = None;
    Ok(WarmProcess {
        program,
        argv,
        cwd: cwd.to_path_buf(),
        env_bin,
        child: Some(child),
        spawned_at: Instant::now(),
        #[cfg(unix)]
        group_guard,
    })
}

async fn runtime_loop(
    mut command_rx: mpsc::Receiver<CursorCommand>,
    event_tx: mpsc::Sender<AgentOutput>,
    cwd: PathBuf,
    config: CursorAdapterConfig,
    reset_requests: std::sync::Arc<std::sync::atomic::AtomicU64>,
) {
    let protocol = config.protocol;
    let idle_limit = std::time::Duration::from_secs(config.prewarm_idle_secs);
    let can_prewarm = config.prewarm && protocol == RunnerProtocol::Legacy;
    let mut active: Option<ActiveTurn> = None;
    let mut selected_model: Option<String> = Some(dmuxai::model_policy::ALLOWED_MODEL.to_owned());
    let mut latest_session_id: Option<String> = None;
    let mut reset_epoch: u64 = 0;
    let mut warm_process: Option<WarmProcess> = None;
    let mut resets_seen: u64 = 0;
    // A prompt that arrived after the active turn already reported its result
    // but before the CLI process exited. It starts as soon as that turn ends,
    // instead of being refused as "already running a turn" (the app already
    // considers the agent idle once it saw `Completed`).
    let mut queued_send: Option<CursorCommand> = None;

    // Applies resets requested via `CursorAdapter::reset` since the last check:
    // forget the --resume session, bump the epoch, and discard the warm process.
    macro_rules! apply_pending_reset {
        () => {
            let requested = reset_requests.load(std::sync::atomic::Ordering::SeqCst);
            if requested != resets_seen {
                resets_seen = requested;
                latest_session_id = None;
                reset_epoch = reset_epoch.wrapping_add(1);
                if let Some(warm) = warm_process.take() {
                    reap_warm_process(warm).await;
                }
            }
        };
    }

    loop {
        apply_pending_reset!();
        if let Some(warm) = &warm_process
            && warm.spawned_at.elapsed() >= idle_limit
        {
            let warm = warm_process.take().unwrap();
            reap_warm_process(warm).await;
        }

        if active.is_none() {
            let sleep_duration = match &warm_process {
                Some(warm) => idle_limit.saturating_sub(warm.spawned_at.elapsed()),
                None => std::time::Duration::from_secs(3600),
            };

            let command = if let Some(queued) = queued_send.take() {
                queued
            } else {
                tokio::select! {
                    _ = tokio::time::sleep(sleep_duration), if warm_process.is_some() => {
                        if let Some(warm) = warm_process.take() {
                            reap_warm_process(warm).await;
                        }
                        continue;
                    }
                    cmd = command_rx.recv() => match cmd {
                        Some(c) => c,
                        None => {
                            if let Some(warm) = warm_process.take() {
                                reap_warm_process(warm).await;
                            }
                            break;
                        }
                    }
                }
            };
            apply_pending_reset!();

            match command {
                CursorCommand::Send { request, is_graph } => {
                    let leg_cwd = super::request_cwd(&cwd, &request);
                    if is_graph {
                        if let Some(warm) = warm_process.take() {
                            reap_warm_process(warm).await;
                        }
                        let policy = request.policy;
                        active = Some(spawn_turn(
                            request,
                            None,
                            selected_model.clone(),
                            policy,
                            cwd.clone(),
                            event_tx.clone(),
                            protocol,
                            true,
                            reset_epoch,
                        ));
                    } else {
                        let mut check_cmd = cursor_command().ok();
                        if let Some(cmd) = &mut check_cmd {
                            configure_command(
                                cmd,
                                request.resume_session.as_deref(),
                                selected_model.as_deref(),
                                request.policy,
                                &leg_cwd,
                            );
                        }
                        let turn_program = check_cmd
                            .as_ref()
                            .map(|cmd| cmd.as_std().get_program().to_os_string());
                        let turn_argv = check_cmd
                            .as_ref()
                            .map(|cmd| {
                                cmd.as_std()
                                    .get_args()
                                    .map(|s| s.to_os_string())
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default();
                        let turn_env_bin = std::env::var_os("DMUXAI_CURSOR_BIN");

                        let warm_child = match warm_process.take() {
                            Some(mut warm) => {
                                let mut child = warm.child.take().unwrap();
                                match child.try_wait() {
                                    Ok(Some(_)) => {
                                        let _ = child.wait().await;
                                        None
                                    }
                                    Ok(None) => {
                                        let matches = Some(&warm.program) == turn_program.as_ref()
                                            && warm.argv == turn_argv
                                            && warm.cwd == leg_cwd
                                            && warm.env_bin == turn_env_bin;
                                        if matches {
                                            // Drop the warm process group guard before adopting the
                                            // child into a Supervised handle so the registry entry
                                            // is not removed while it is alive.
                                            #[cfg(unix)]
                                            let _ = warm.group_guard.take();
                                            Some(child)
                                        } else {
                                            warm.child = Some(child);
                                            reap_warm_process(warm).await;
                                            None
                                        }
                                    }
                                    Err(_) => {
                                        warm.child = Some(child);
                                        reap_warm_process(warm).await;
                                        None
                                    }
                                }
                            }
                            None => None,
                        };

                        let policy = request.policy;
                        active = Some(spawn_turn(
                            request,
                            warm_child,
                            selected_model.clone(),
                            policy,
                            cwd.clone(),
                            event_tx.clone(),
                            protocol,
                            false,
                            reset_epoch,
                        ));
                    }
                }
                CursorCommand::Cancel => {}
                CursorCommand::ListModels => {
                    let (models, _advertised_default) = list_models(&cwd).await;
                    let selected = match &selected_model {
                        Some(model)
                            if dmuxai::model_policy::validate_model_for_runner(
                                dmuxai::runner_id::CURSOR_RUNNER_ID,
                                model,
                            )
                            .is_ok() =>
                        {
                            selected_model.clone()
                        }
                        _ => Some(dmuxai::model_policy::ALLOWED_MODEL.to_owned()),
                    };
                    send_event(
                        &event_tx,
                        None,
                        AgentEvent::ModelsListed {
                            models,
                            selected,
                            selected_effort: None,
                        },
                    )
                    .await;
                }
                CursorCommand::SelectModel(model) => {
                    let changed = selected_model.as_ref() != Some(&model);
                    selected_model = Some(model.clone());
                    if changed && let Some(warm) = warm_process.take() {
                        reap_warm_process(warm).await;
                        if can_prewarm {
                            warm_process = spawn_warm_process(
                                latest_session_id.as_deref(),
                                selected_model.as_deref(),
                                TurnPolicy::Agent,
                                &cwd,
                            )
                            .ok();
                        }
                    }
                    send_event(&event_tx, None, AgentEvent::ModelSelected(model)).await;
                }
                CursorCommand::Prewarm => {
                    if warm_process.is_none() && can_prewarm {
                        warm_process = spawn_warm_process(
                            latest_session_id.as_deref(),
                            selected_model.as_deref(),
                            TurnPolicy::Agent,
                            &cwd,
                        )
                        .ok();
                    }
                }
                // Wake-up only; handled by apply_pending_reset! above.
                CursorCommand::Reset => {}
                CursorCommand::Tick => {}
            }
            continue;
        }

        let turn = &mut active.as_mut().expect("checked above").handle;
        tokio::select! {
            res = turn => {
                apply_pending_reset!();
                let completed_turn = active.take().expect("turn was active");
                if completed_turn.reset_epoch == reset_epoch
                    && let Ok(Ok(Some(session_id))) = &res
                {
                    latest_session_id = Some(session_id.clone());
                }
                if can_prewarm && !completed_turn.is_graph {
                    warm_process = spawn_warm_process(
                        latest_session_id.as_deref(),
                        selected_model.as_deref(),
                        TurnPolicy::Agent,
                        &cwd,
                    )
                    .ok();
                }
            }
            command = command_rx.recv() => {
                apply_pending_reset!();
                match command {
                    Some(CursorCommand::Cancel) if queued_send.is_some() => {
                        // The app's current turn is the queued one. The draining
                        // turn already reported its result, so stop its process
                        // group without a second terminal event, then drop the
                        // queued prompt.
                        let draining = active.take();
                        let was_graph = draining.as_ref().is_some_and(|t| t.is_graph);
                        kill_turn_tree(draining).await;
                        cancel_queued(&mut queued_send, &event_tx).await;
                        if can_prewarm && !was_graph {
                            warm_process = spawn_warm_process(
                                latest_session_id.as_deref(),
                                selected_model.as_deref(),
                                TurnPolicy::Agent,
                                &cwd,
                            )
                            .ok();
                        }
                    }
                    Some(CursorCommand::Cancel) => {
                        let cancelled_turn = active.take();
                        let was_graph = cancelled_turn.as_ref().is_some_and(|t| t.is_graph);
                        stop_turn_tree(cancelled_turn, &event_tx).await;
                        if can_prewarm && !was_graph {
                            warm_process = spawn_warm_process(
                                latest_session_id.as_deref(),
                                selected_model.as_deref(),
                                TurnPolicy::Agent,
                                &cwd,
                            )
                            .ok();
                        }
                    }
                    Some(CursorCommand::Send { request, is_graph })
                        if queued_send.is_none()
                            && active
                                .as_ref()
                                .is_some_and(|turn| turn.terminal_seen.load(std::sync::atomic::Ordering::SeqCst)) =>
                    {
                        queued_send = Some(CursorCommand::Send { request, is_graph });
                    }
                    Some(CursorCommand::Send { request, .. }) => {
                        let context = OutputContext::from(&request);
                        send_event(
                            &event_tx,
                            Some(&context),
                            AgentEvent::Error(AgentError::provider(
                                "Cursor is already running a turn; cancel it before sending another prompt",
                            )),
                        ).await;
                    }
                    Some(CursorCommand::ListModels) => {
                        send_event(
                            &event_tx,
                            None,
                            AgentEvent::Notice(
                                "finish or cancel the Cursor turn before loading models".to_owned(),
                            ),
                        ).await;
                    }
                    Some(CursorCommand::SelectModel(_)) => {
                        send_event(
                            &event_tx,
                            None,
                            AgentEvent::Notice(
                                "finish or cancel the Cursor turn before changing models".to_owned(),
                            ),
                        ).await;
                    }
                    Some(CursorCommand::Prewarm | CursorCommand::Tick) => {}
                    // Wake-up only; handled by apply_pending_reset! above.
                    Some(CursorCommand::Reset) => {}
                    None => {
                        if queued_send.is_some() {
                            // The draining turn already finished for the app;
                            // the queued prompt never starts, so say so.
                            kill_turn(active.take()).await;
                            cancel_queued(&mut queued_send, &event_tx).await;
                        } else {
                            stop_turn(active.take(), &event_tx).await;
                        }
                        if let Some(warm) = warm_process.take() {
                            reap_warm_process(warm).await;
                        }
                        break;
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_turn(
    request: AgentRequest,
    warm_child: Option<tokio::process::Child>,
    selected_model: Option<String>,
    mode: TurnPolicy,
    cwd: PathBuf,
    event_tx: mpsc::Sender<AgentOutput>,
    protocol: RunnerProtocol,
    is_graph: bool,
    reset_epoch: u64,
) -> ActiveTurn {
    let pgid = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(
        warm_child.as_ref().and_then(|c| c.id()).unwrap_or(0),
    ));
    let leg_cwd = super::request_cwd(&cwd, &request);
    let turn_pgid = pgid.clone();
    let context = OutputContext::from(&request);
    let error_context = context.clone();
    let terminal_seen = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let turn_terminal_seen = terminal_seen.clone();
    let acp_cancel = (protocol == RunnerProtocol::Acp).then(acp_runner::acp_cancel_for_turn);
    let cancel_for_turn = acp_cancel.clone();
    let acp_error_emitted = (protocol == RunnerProtocol::Acp)
        .then(|| std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)));
    let error_emitted_for_turn = acp_error_emitted.clone();
    let handle = tokio::spawn(async move {
        match run_turn_with_child(
            &request,
            warm_child,
            selected_model,
            mode,
            &leg_cwd,
            &event_tx,
            protocol,
            &turn_terminal_seen,
            &turn_pgid,
            cancel_for_turn,
            error_emitted_for_turn,
        )
        .await
        {
            Ok(session_id) => Ok(session_id),
            Err(error) => {
                let error =
                    classify_login_failure("Cursor", error.kind, &error.message).unwrap_or(error);
                if !acp_error_emitted
                    .as_ref()
                    .is_some_and(|emitted| emitted.load(std::sync::atomic::Ordering::SeqCst))
                {
                    send_event(
                        &event_tx,
                        Some(&error_context),
                        AgentEvent::Error(error.clone()),
                    )
                    .await;
                }
                Err(error)
            }
        }
    });
    ActiveTurn {
        handle,
        context,
        is_graph,
        reset_epoch,
        pgid,
        terminal_seen,
        acp_cancel,
    }
}

struct ActiveTurn {
    handle: JoinHandle<Result<Option<String>, AgentError>>,
    context: OutputContext,
    is_graph: bool,
    reset_epoch: u64,
    /// Process group of the turn's CLI (its pid; 0 until spawned). Only used
    /// for group kills on Unix.
    #[cfg_attr(not(unix), allow(dead_code))]
    pgid: std::sync::Arc<std::sync::atomic::AtomicU32>,
    /// Set once the stream reported its terminal `result` line.
    terminal_seen: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// ACP turns: cooperative cancel flag (session/cancel before kill).
    acp_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

async fn stop_turn(turn: Option<ActiveTurn>, event_tx: &mpsc::Sender<AgentOutput>) {
    stop_turn_inner(turn, event_tx, false).await;
}

async fn stop_turn_tree(turn: Option<ActiveTurn>, event_tx: &mpsc::Sender<AgentOutput>) {
    stop_turn_inner(turn, event_tx, true).await;
}

async fn stop_turn_inner(
    turn: Option<ActiveTurn>,
    event_tx: &mpsc::Sender<AgentOutput>,
    tree: bool,
) {
    if let Some(turn) = turn {
        let context = turn.context.clone();
        if let Some(cancel) = turn.acp_cancel.clone() {
            cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = tokio::time::timeout(std::time::Duration::from_millis(1600), turn.handle).await;
        } else if tree {
            kill_turn_tree(Some(turn)).await;
        } else {
            kill_turn(Some(turn)).await;
        }
        send_event(event_tx, Some(&context), AgentEvent::Cancelled).await;
    }
}

/// Stops a turn's whole process group and its task, without reporting it.
async fn kill_turn(turn: Option<ActiveTurn>) {
    if let Some(turn) = turn {
        #[cfg(unix)]
        {
            let pgid = turn.pgid.load(std::sync::atomic::Ordering::SeqCst);
            if pgid > 0 {
                dmuxai::process::supervisor::terminate_group(
                    pgid,
                    std::time::Duration::from_millis(500),
                )
                .await;
            }
        }
        turn.handle.abort();
        let _ = turn.handle.await;
    }
}

/// Stops a turn's whole process tree (including escaped `setsid` descendants)
/// and its task, without reporting it.
async fn kill_turn_tree(turn: Option<ActiveTurn>) {
    if let Some(turn) = turn {
        #[cfg(unix)]
        {
            let pgid = turn.pgid.load(std::sync::atomic::Ordering::SeqCst);
            if pgid > 0 {
                dmuxai::process::supervisor::terminate_tree(
                    pgid,
                    std::time::Duration::from_millis(500),
                )
                .await;
            }
        }
        turn.handle.abort();
        let _ = turn.handle.await;
    }
}

/// Drops the queued prompt and tells the app it will not run.
async fn cancel_queued(queued: &mut Option<CursorCommand>, event_tx: &mpsc::Sender<AgentOutput>) {
    if let Some(CursorCommand::Send { request, .. }) = queued.take() {
        let context = OutputContext::from(&request);
        send_event(event_tx, Some(&context), AgentEvent::Cancelled).await;
    }
}

#[cfg(test)]
pub(crate) async fn run_turn(
    request: &AgentRequest,
    selected_model: Option<String>,
    mode: TurnPolicy,
    cwd: &Path,
    event_tx: &mpsc::Sender<AgentOutput>,
    protocol: RunnerProtocol,
) -> Result<Option<String>, AgentError> {
    run_turn_with_child(
        request,
        None,
        selected_model,
        mode,
        cwd,
        event_tx,
        protocol,
        &std::sync::atomic::AtomicBool::new(false),
        &std::sync::atomic::AtomicU32::new(0),
        None,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn run_turn_with_child(
    request: &AgentRequest,
    warm_child: Option<tokio::process::Child>,
    selected_model: Option<String>,
    mode: TurnPolicy,
    cwd: &Path,
    event_tx: &mpsc::Sender<AgentOutput>,
    protocol: RunnerProtocol,
    terminal_seen: &std::sync::atomic::AtomicBool,
    pgid: &std::sync::atomic::AtomicU32,
    acp_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    acp_error_emitted: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
) -> Result<Option<String>, AgentError> {
    if protocol == RunnerProtocol::Acp {
        if let Some(mut child) = warm_child {
            let _ = child.start_kill();
            let _ = child.wait().await;
        }
        let program = PathBuf::from(
            cursor_command()
                .map_err(|e| AgentError::process_exit(format!("could not start Cursor: {e}")))?
                .as_std()
                .get_program()
                .to_os_string(),
        );
        let args = acp_runner::cursor_acp_argv(selected_model.as_deref(), cwd)
            .map_err(|e| AgentError::provider(e.to_string()))?;
        let permission_ctx = PermissionContext {
            workspace: cwd.to_string_lossy().into_owned(),
            sensitive_gate_active: false,
            // FR-1413: read-only turns deny writes client-side even after set_mode.
            read_only_fail_closed: mode == TurnPolicy::ReadOnly,
        };
        let cancel = acp_cancel
            .clone()
            .unwrap_or_else(acp_runner::acp_cancel_for_turn);
        return acp_runner::run_agent_acp_turn(
            &program,
            &args,
            cwd,
            request,
            Agent::Cursor,
            event_tx,
            permission_ctx,
            super::acp::AcpRunnerKind::Cursor,
            super::acp::AcpLifecycle::Managed,
            cancel,
            acp_error_emitted,
            selected_model.clone(),
            None,
            None,
        )
        .await
        .map(|outcome| outcome.session_id)
        .map_err(|e| {
            super::map_acp_io_error(
                "Cursor",
                super::RunnerNotInstalledTarget::Cursor,
                &program,
                e,
            )
        });
    }

    let mut config = dmuxai::process::supervisor::SupervisorConfig::new("Cursor");
    config.term_grace = std::time::Duration::from_millis(500);
    let mut supervised = match warm_child {
        Some(child) => dmuxai::process::supervisor::adopt(child, config)
            .map_err(|e| AgentError::process_exit(format!("could not adopt Cursor: {e}")))?,
        None => {
            let mut command = cursor_command()
                .map_err(|e| AgentError::process_exit(format!("could not start Cursor: {e}")))?;
            let program = command
                .as_std()
                .get_program()
                .to_string_lossy()
                .into_owned();
            configure_command(
                &mut command,
                request.resume_session.as_deref(),
                selected_model.as_deref(),
                mode,
                cwd,
            );
            apply_child_cwd_tokio(&mut command, cwd);
            command.stdin(Stdio::piped()).kill_on_drop(true);
            dmuxai::process::supervisor::spawn(command, config).map_err(|e| {
                super::map_spawn_error(
                    super::RunnerNotInstalledTarget::Cursor,
                    "Cursor",
                    &program,
                    e,
                )
            })?
        }
    };
    if let Some(id) = supervised.pid() {
        pgid.store(id, std::sync::atomic::Ordering::SeqCst);
    }

    let mut stdin = supervised
        .take_stdin()
        .ok_or_else(|| AgentError::process_exit("Cursor stdin was not piped"))?;

    let context = OutputContext::from(request);
    send_event(event_tx, Some(&context), AgentEvent::Started).await;
    let prompt = prompt_with_image_tokens(&request.prompt, &request.image_paths);
    stdin
        .write_all(prompt.as_bytes())
        .await
        .map_err(|e| AgentError::provider(e.to_string()))?;
    stdin
        .write_all(b"\n")
        .await
        .map_err(|e| AgentError::provider(e.to_string()))?;
    stdin
        .shutdown()
        .await
        .map_err(|e| AgentError::provider(e.to_string()))?;
    drop(stdin);

    stream_child(
        &mut supervised,
        event_tx,
        &context,
        mode,
        terminal_seen,
        cwd,
    )
    .await
}

fn configure_command(
    command: &mut tokio::process::Command,
    resume_session: Option<&str>,
    selected_model: Option<&str>,
    mode: TurnPolicy,
    cwd: &Path,
) {
    command.arg("--print");
    match mode {
        TurnPolicy::ReadOnly => {
            command.args(["--mode", "ask"]);
        }
        TurnPolicy::Agent => {
            // INT-5043: write turns keep sandbox + workspace as the allowed write root.
            command.args(["--force", "--sandbox", "enabled"]);
            let _ = dmuxai::cursor_sandbox::report();
        }
    }
    command
        .args([
            "--output-format",
            "stream-json",
            "--stream-partial-output",
            "--trust",
            "--workspace",
        ])
        .arg(cwd);
    let model = match selected_model {
        Some(model)
            if dmuxai::model_policy::validate_model_for_runner(
                dmuxai::runner_id::CURSOR_RUNNER_ID,
                model,
            )
            .is_ok() =>
        {
            model
        }
        _ => dmuxai::model_policy::ALLOWED_MODEL,
    };
    command.arg("--model").arg(model);
    if let Some(session_id) = resume_session {
        command.arg("--resume").arg(session_id);
    }
}

async fn stream_child(
    supervised: &mut dmuxai::process::supervisor::Supervised,
    event_tx: &mpsc::Sender<AgentOutput>,
    context: &OutputContext,
    mode: TurnPolicy,
    terminal_seen: &std::sync::atomic::AtomicBool,
    cwd: &Path,
) -> Result<Option<String>, AgentError> {
    let mut state = CursorStreamState::default();
    let mut implement_tracker = ImplementTurnTracker::new(mode);
    let pgid = supervised.pgid();
    let mut forced_after_result = false;

    loop {
        match supervised
            .next_line()
            .await
            .map_err(|e| AgentError::process_exit(e.to_string()))?
        {
            dmuxai::process::supervisor::LineEvent::Line(line) => {
                implement_tracker.observe_provider_line(&line);
                let message: Value = serde_json::from_str(&line).map_err(|error| {
                    AgentError::provider(format!("invalid Cursor NDJSON: {error}"))
                })?;
                // FR-5044: refuse destructive commands aimed outside the workspace.
                if mode == TurnPolicy::Agent
                    && let Some(hit) = dmuxai::workspace_guard::check_event(&message, cwd)
                {
                    let _ = supervised.stop().await;
                    return Err(AgentError::policy(hit.policy_message()));
                }
                // FR-4780: every parsed stdout JSON line counts as runner output.
                // Transcript events stay in `normalize_event` (FR-3892/FR-3893).
                send_event(event_tx, Some(context), cursor_output_line(&message)).await;
                let events = normalize_event(&message, &mut state);
                if state.terminal {
                    terminal_seen.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                for event in events {
                    send_event(event_tx, Some(context), event).await;
                }
                if state.terminal {
                    let status = match supervised.wait_exit(TERMINAL_EXIT_GRACE).await {
                        Some(st) => st,
                        None => {
                            forced_after_result = true;
                            supervised.stop().await
                        }
                    };
                    if !forced_after_result {
                        let _ = dmuxai::process::supervisor::signal_group(
                            pgid,
                            dmuxai::process::supervisor::GroupSignal::Kill,
                        );
                    }
                    return finish_cursor_turn(
                        supervised,
                        status,
                        &state,
                        implement_tracker,
                        forced_after_result,
                    )
                    .await;
                }
            }
            dmuxai::process::supervisor::LineEvent::Eof => {
                let status = supervised.finish(TERMINAL_EXIT_GRACE).await;
                return finish_cursor_turn(supervised, status, &state, implement_tracker, false)
                    .await;
            }
            dmuxai::process::supervisor::LineEvent::Idle(_) => {}
            dmuxai::process::supervisor::LineEvent::Timeout(_) => {}
            dmuxai::process::supervisor::LineEvent::Tick => {}
        }
    }
}

async fn finish_cursor_turn(
    supervised: &mut dmuxai::process::supervisor::Supervised,
    status: std::process::ExitStatus,
    state: &CursorStreamState,
    implement_tracker: ImplementTurnTracker,
    forced_after_result: bool,
) -> Result<Option<String>, AgentError> {
    let diagnostic = dmuxai::process::supervisor::tail_lines(
        &supervised.stderr_tail().await,
        STDERR_HISTORY_CAPACITY,
    );
    implement_tracker.finish(
        &status,
        &diagnostic,
        state.terminal,
        false,
        forced_after_result,
    )?;
    if !state.terminal {
        let msg = if diagnostic.is_empty() {
            format!("Cursor exited with {status} without a terminal result")
        } else {
            format!("Cursor exited with {status}: {diagnostic}")
        };
        let err = if !status.success() {
            AgentError::process_exit(msg)
        } else {
            AgentError::provider(msg)
        };
        return Err(err);
    }
    Ok(state.session_id.clone())
}

#[derive(Default)]
struct CursorStreamState {
    session_id: Option<String>,
    emitted_text: bool,
    terminal: bool,
    /// Deduplicated text of the current assistant segment (since the last
    /// `tool_call`, or start of turn). Buffered until `result` so only the
    /// final assistant message after the last tool call reaches `TextDelta`
    /// (SPEC-cursor-stream-dedupe FR-3892).
    segment_text: String,
    /// Text streamed as partials (`timestamp_ms`, no `model_call_id`) in the
    /// current segment, used to dedupe segment/final aggregates (FR-800).
    segment_partials: String,
    /// Text streamed as partials in the segment immediately before the last
    /// tool call (#142).
    last_segment_text: String,
    /// Concatenated text of earlier pre-tool segments demoted to activity,
    /// used to strip pre-tool narration from whole-turn final aggregates and
    /// `result.result` fallbacks (FR-3892).
    prior_segments_text: String,
    /// Whether any `tool_call` event has been seen in this turn.
    saw_tool_call: bool,
    /// Whether any non-empty assistant text has been seen in this turn.
    saw_assistant_text: bool,
    /// First `timestamp_ms` observed in the current segment (for activity).
    segment_started_ms: Option<u64>,
    /// Last `timestamp_ms` observed in the current segment (for activity).
    segment_last_ms: Option<u64>,
    /// Last late post-completion text reported in activity (FR-3893).
    last_late_text: Option<String>,
}

fn extract_assistant_text(message: &Value) -> String {
    message
        .pointer("/message/content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .collect()
}

impl CursorStreamState {
    fn collapse_excess_newlines<'a>(&self, text: &'a str) -> &'a str {
        if text.is_empty() {
            return text;
        }
        if self.segment_text.is_empty() {
            return if self.saw_tool_call {
                text.trim_start_matches('\n')
            } else {
                text
            };
        }
        let trailing = self
            .segment_text
            .chars()
            .rev()
            .take_while(|&c| c == '\n')
            .count();
        let leading = text.chars().take_while(|&c| c == '\n').count();
        if trailing + leading > 2 {
            if trailing >= 2 {
                &text[leading..]
            } else {
                let keep = 2 - trailing;
                let trim = leading - keep;
                &text[trim..]
            }
        } else {
            text
        }
    }

    /// Whether `text` is a complete paragraph rather than a short partial
    /// delta. Used by `repeats_segment` to avoid dropping real deltas:
    /// a repeat is only recognised when the whole text equals a previous
    /// segment and is a complete paragraph (long enough, or a multi-word
    /// segment ending in a newline).
    fn is_complete_paragraph(&self, text: &str) -> bool {
        let trimmed = text.trim_end_matches(['\r', '\n']);
        if trimmed.len() >= 20 {
            return true;
        }
        trimmed.chars().any(char::is_whitespace) && text.ends_with('\n')
    }

    fn append_to_segment(&mut self, text: &str, timestamp_ms: Option<u64>) {
        let text = self.collapse_excess_newlines(text);
        if text.is_empty() {
            return;
        }
        self.saw_assistant_text = true;
        if self.segment_started_ms.is_none() {
            self.segment_started_ms = timestamp_ms;
        }
        if timestamp_ms.is_some() {
            self.segment_last_ms = timestamp_ms;
        }
        self.segment_text.push_str(text);
    }

    /// The part of an aggregate that is not in the current segment yet
    /// (SPEC-cursor-stream-dedupe FR-800, FR-801, FR-3892).
    fn aggregate_missing<'a>(&mut self, text: &'a str, is_final: bool) -> &'a str {
        let partials = std::mem::take(&mut self.segment_partials);
        if is_final {
            // Strip any pre-tool narration prefix when cursor-agent sends a
            // whole-turn final aggregate (FR-3892).
            let candidate = if !self.prior_segments_text.is_empty() {
                text.strip_prefix(self.prior_segments_text.as_str())
                    .unwrap_or(text)
            } else {
                text
            };
            // A whole-segment or whole-turn aggregate: add the tail beyond the
            // current segment.
            if let Some(tail) = candidate.strip_prefix(self.segment_text.as_str()) {
                return tail;
            }
            // Otherwise it repeats the current segment's partials: add only
            // what those partials did not stream.
            if !partials.is_empty() {
                return candidate.strip_prefix(partials.as_str()).unwrap_or("");
            }
            let seg_trimmed = self.segment_text.trim_end_matches(['\r', '\n']);
            let cand_trimmed = if self.saw_tool_call {
                candidate
                    .trim_start_matches('\n')
                    .trim_end_matches(['\r', '\n'])
            } else {
                candidate.trim_end_matches(['\r', '\n'])
            };
            if !cand_trimmed.is_empty() && seg_trimmed.ends_with(cand_trimmed) {
                return "";
            }
            if self.segment_text.is_empty() && !self.last_segment_text.is_empty() {
                let last_trimmed = self.last_segment_text.trim_end_matches(['\r', '\n']);
                if cand_trimmed == last_trimmed {
                    return "";
                }
            }
            return if self.segment_text.ends_with(candidate) {
                ""
            } else {
                candidate
            };
        }
        if partials.is_empty() {
            // If repeating the segment streamed before a tool call (#142),
            // contribute only any unstreamed tail.
            if !self.last_segment_text.is_empty() {
                let last = std::mem::take(&mut self.last_segment_text);
                let text_trimmed = text.trim_end_matches(['\r', '\n']);
                let last_trimmed = last.trim_end_matches(['\r', '\n']);
                if text_trimmed == last_trimmed {
                    return "";
                }
                if let Some(tail) = text.strip_prefix(last.as_str()) {
                    return tail;
                }
            }
            // No partials for this segment: the aggregate is its only copy.
            return text;
        }
        // Partials were streamed: add only an unstreamed tail. An aggregate
        // that does not extend them (e.g. re-formatted) adds nothing.
        let text_trimmed = text.trim_end_matches(['\r', '\n']);
        let partials_trimmed = partials.trim_end_matches(['\r', '\n']);
        if text_trimmed == partials_trimmed {
            return "";
        }
        text.strip_prefix(partials.as_str()).unwrap_or("")
    }
}

/// FR-4780: one parsed cursor stdout JSON object is runner output.
/// `tool_call` with a non-empty subtype is `tool_call:<subtype>`.
fn cursor_output_line(message: &Value) -> AgentEvent {
    let type_name = message
        .get("type")
        .and_then(Value::as_str)
        .filter(|label| !label.is_empty());
    let type_label = match type_name {
        Some("tool_call") => {
            let subtype = message
                .get("subtype")
                .and_then(Value::as_str)
                .filter(|label| !label.is_empty());
            match subtype {
                Some(subtype) => Some(format!("tool_call:{subtype}")),
                None => Some("tool_call".to_owned()),
            }
        }
        Some(type_name) => Some(type_name.to_owned()),
        None => None,
    };
    AgentEvent::OutputLine { type_label }
}

fn normalize_event(message: &Value, state: &mut CursorStreamState) -> Vec<AgentEvent> {
    let mut events = Vec::new();
    // FR-3893 (#377): once the terminal `result` event has arrived, never emit
    // further `TextDelta` or terminal events; report non-empty late assistant
    // notices separately in `Activity`.
    if state.terminal {
        if message.get("type").and_then(Value::as_str) == Some("assistant") {
            let text = extract_assistant_text(message);
            let trimmed = text.trim();
            if !trimmed.is_empty() && state.last_late_text.as_deref() != Some(trimmed) {
                state.last_late_text = Some(trimmed.to_owned());
                let ts = message
                    .get("timestamp_ms")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                events.push(AgentEvent::Activity(
                    dmuxai::activity::ActivityItem::Thinking {
                        text: trimmed.to_owned(),
                        started_ms: ts,
                        finished_ms: Some(ts),
                    },
                ));
            }
        }
        return events;
    }

    if let Some(session_id) = message.get("session_id").and_then(Value::as_str)
        && state.session_id.as_deref() != Some(session_id)
    {
        state.session_id = Some(session_id.to_owned());
        events.push(AgentEvent::ProviderSessionBound(session_id.to_owned()));
    }

    match message.get("type").and_then(Value::as_str) {
        Some("assistant") => {
            let text = extract_assistant_text(message);
            // With `--stream-partial-output`, cursor-agent sends three kinds of
            // `assistant` events (SPEC-cursor-stream-dedupe FR-800, FR-3892):
            // - partial deltas (`timestamp_ms`, no `model_call_id`);
            // - a segment aggregate before each tool call (`model_call_id`,
            //   usually also `timestamp_ms`) repeating the segment's text;
            // - a final aggregate (neither key) repeating the last segment.
            // In addition (#142), cursor-agent may repeat the segment without
            // `model_call_id` or after a tool call.
            // Text is buffered in the current segment until `result` so only
            // the final assistant message after the last tool call is emitted
            // as `TextDelta`; pre-tool narration is emitted as `Activity` when
            // a `tool_call` arrives.
            let timestamp_ms = message.get("timestamp_ms").and_then(Value::as_u64);
            let has_model_call = message.get("model_call_id").is_some();
            let is_final = timestamp_ms.is_none();
            // A partial-looking assistant event is treated as a repeat of the
            // current/previous segment only when its whole text (ignoring
            // trailing newlines) equals that segment's whole text AND that
            // text is a complete paragraph. Short deltas and prefix matches
            // are real text, not repeats (TC-1686).
            let repeats_segment = state.is_complete_paragraph(&text)
                && ((!state.segment_partials.is_empty()
                    && text.trim_end_matches(['\r', '\n'])
                        == state.segment_partials.trim_end_matches(['\r', '\n']))
                    || (!state.last_segment_text.is_empty()
                        && text.trim_end_matches(['\r', '\n'])
                            == state.last_segment_text.trim_end_matches(['\r', '\n'])));
            if has_model_call || is_final || repeats_segment {
                let missing = state.aggregate_missing(&text, is_final).to_owned();
                state.append_to_segment(&missing, timestamp_ms);
            } else {
                state.last_segment_text.clear();
                state.segment_partials.push_str(&text);
                state.append_to_segment(&text, timestamp_ms);
            }
        }
        Some("tool_call") => {
            // FR-3892 (#377): a tool call closes any preceding narration
            // segment, moving it to activity so `TextDelta` holds only the
            // final assistant message after the last tool call.
            state.saw_tool_call = true;
            if !state.segment_partials.is_empty() {
                state.last_segment_text = std::mem::take(&mut state.segment_partials);
            }
            if !state.segment_text.is_empty() {
                let narration = std::mem::take(&mut state.segment_text);
                state.prior_segments_text.push_str(&narration);
                let trimmed = narration.trim();
                if !trimmed.is_empty() {
                    let started_ms = state.segment_started_ms.unwrap_or(0);
                    let finished_ms = state
                        .segment_last_ms
                        .or(state.segment_started_ms)
                        .unwrap_or(started_ms);
                    events.push(AgentEvent::Activity(
                        dmuxai::activity::ActivityItem::Thinking {
                            text: trimmed.to_owned(),
                            started_ms,
                            finished_ms: Some(finished_ms),
                        },
                    ));
                }
            }
            state.segment_started_ms = None;
            state.segment_last_ms = None;
        }
        Some("result") => {
            state.terminal = true;
            if message
                .get("is_error")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || message.get("subtype").and_then(Value::as_str) != Some("success")
            {
                let partial = std::mem::take(&mut state.segment_text);
                if !partial.is_empty() {
                    state.emitted_text = true;
                    events.push(AgentEvent::TextDelta(partial));
                }
                events.push(AgentEvent::Error(AgentError::provider(
                    message
                        .get("result")
                        .and_then(Value::as_str)
                        .unwrap_or("Cursor turn failed")
                        .to_owned(),
                )));
            } else {
                let final_segment = std::mem::take(&mut state.segment_text);
                if !final_segment.is_empty() {
                    state.emitted_text = true;
                    events.push(AgentEvent::TextDelta(final_segment));
                } else if !state.emitted_text
                    && let Some(result) = message.get("result").and_then(Value::as_str)
                {
                    let fallback = if !state.prior_segments_text.is_empty() {
                        result
                            .strip_prefix(state.prior_segments_text.as_str())
                            .map(|tail| tail.trim_start_matches('\n'))
                            .unwrap_or("")
                    } else if !state.saw_assistant_text {
                        result
                    } else {
                        ""
                    };
                    if !fallback.is_empty() {
                        state.emitted_text = true;
                        events.push(AgentEvent::TextDelta(fallback.to_owned()));
                    }
                }
                events.push(AgentEvent::Completed);
            }
        }
        _ => {}
    }
    events
}

const CURSOR_LIST_MODELS_TIMEOUT: Duration = Duration::from_secs(10);

fn resolve_cursor_list_program() -> PathBuf {
    std::env::var_os("DMUXAI_CURSOR_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("cursor-agent"))
}

fn static_cursor_catalog_models() -> (Vec<ModelInfo>, Option<String>) {
    let models = dmuxai::agent_api::static_cursor_model_listing()
        .models
        .into_iter()
        .map(|(id, label)| ModelInfo::new(id.clone(), label.unwrap_or(id)))
        .collect();
    (models, Some(dmuxai::model_policy::ALLOWED_MODEL.to_owned()))
}

async fn list_models(cwd: &Path) -> (Vec<ModelInfo>, Option<String>) {
    let program = resolve_cursor_list_program();
    list_models_with(&program, cwd, CURSOR_LIST_MODELS_TIMEOUT).await
}

pub(crate) async fn list_models_with(
    program: &Path,
    cwd: &Path,
    timeout: Duration,
) -> (Vec<ModelInfo>, Option<String>) {
    let mut command = dmuxai::process::headless_command(program.to_path_buf());
    apply_child_cwd_tokio(&mut command, cwd);
    command
        .arg("--list-models")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    match tokio::time::timeout(timeout, command.output()).await {
        Ok(Ok(output)) if output.status.success() => {
            let parsed = parse_model_list(&String::from_utf8_lossy(&output.stdout));
            if parsed.0.is_empty() {
                static_cursor_catalog_models()
            } else {
                parsed
            }
        }
        _ => static_cursor_catalog_models(),
    }
}

fn parse_model_list(output: &str) -> (Vec<ModelInfo>, Option<String>) {
    let mut selected = None;
    let models = output
        .lines()
        .filter_map(|line| {
            let (id, label) = line.split_once(" - ")?;
            let id = id.trim();
            if id.is_empty() {
                return None;
            }
            let label = label.trim();
            let is_default = label.ends_with(" (default)");
            let label = label.strip_suffix(" (default)").unwrap_or(label);
            if is_default {
                selected = Some(id.to_owned());
            }
            Some(ModelInfo::new(id, label))
        })
        .collect();
    (models, selected)
}

async fn send_event(
    event_tx: &mpsc::Sender<AgentOutput>,
    context: Option<&OutputContext>,
    event: AgentEvent,
) {
    super::emit(event_tx, Agent::Cursor, context, event).await;
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::json;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    use tokio::time::{Duration, timeout};

    use super::super::AgentErrorKind;
    use super::*;

    #[test]
    fn tc_1793_cursor_adapter_default_protocol_matches_settings() {
        let dir = tempfile::tempdir().unwrap();
        let settings = DmuxSettings::load_with_user_config(dir.path(), None);
        assert_eq!(
            CursorAdapterConfig::default().protocol,
            settings.cursor_protocol
        );
    }

    #[test]
    fn parses_cursor_models_and_default() {
        let (models, selected) = parse_model_list(
            "Available models\nauto - Auto (default)\ngpt-5 - GPT-5\n\nTip: ignored",
        );
        assert_eq!(
            models,
            vec![
                ModelInfo::new("auto", "Auto"),
                ModelInfo::new("gpt-5", "GPT-5")
            ]
        );
        assert_eq!(selected.as_deref(), Some("auto"));
    }

    #[test]
    fn partial_cursor_text_does_not_duplicate_the_final_aggregate() {
        let mut state = CursorStreamState::default();
        let partial = json!({
            "type": "assistant",
            "timestamp_ms": 1,
            "session_id": "session",
            "message": { "content": [{ "type": "text", "text": "CURSOR_OK" }] }
        });
        let aggregate = json!({
            "type": "assistant",
            "session_id": "session",
            "message": { "content": [{ "type": "text", "text": "CURSOR_OK" }] }
        });
        let result = json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "result": "CURSOR_OK",
            "session_id": "session"
        });

        assert_eq!(
            normalize_event(&partial, &mut state),
            vec![AgentEvent::ProviderSessionBound("session".to_owned())]
        );
        assert!(normalize_event(&aggregate, &mut state).is_empty());
        assert_eq!(
            normalize_event(&result, &mut state),
            vec![
                AgentEvent::TextDelta("CURSOR_OK".to_owned()),
                AgentEvent::Completed,
            ]
        );
        assert_eq!(state.session_id.as_deref(), Some("session"));
    }

    // TC-800 / FR-800, FR-3892: a recorded cursor-agent 2026.10.16 stream (plan
    // mode, tool calls between text segments) keeps pre-tool narration in
    // activity and yields only the final assistant summary once in TextDelta.
    #[test]
    fn tc_800_recorded_cursor_stream_text_appears_once() {
        let fixture =
            include_str!("../../tests/fixtures/cursor/stream-partial-tool-segments.jsonl");
        let mut state = CursorStreamState::default();
        let mut text = String::new();
        let mut activities = Vec::new();
        let mut completed = 0;
        let mut final_aggregate_text = None;
        for line in fixture.lines().filter(|line| !line.trim().is_empty()) {
            let message: Value = serde_json::from_str(line).unwrap();
            if message.get("type").and_then(Value::as_str) == Some("assistant")
                && message.get("timestamp_ms").is_none()
            {
                final_aggregate_text = Some(extract_assistant_text(&message));
            }
            for event in normalize_event(&message, &mut state) {
                match event {
                    AgentEvent::TextDelta(delta) => text.push_str(&delta),
                    AgentEvent::Activity(dmuxai::activity::ActivityItem::Thinking {
                        text, ..
                    }) => activities.push(text),
                    AgentEvent::Completed => completed += 1,
                    _ => {}
                }
            }
        }
        let first = "README와 Cargo.toml만 읽어 프로젝트를 세 문장으로 요약합니다.";
        assert!(
            !text.contains(first),
            "pre-tool narration must stay out of final text: {text}"
        );
        assert_eq!(
            activities,
            vec![first.to_owned()],
            "pre-tool narration should be reported as activity"
        );
        assert_eq!(Some(text.clone()), final_aggregate_text);
        assert_eq!(text.matches("**DmuxAI**").count(), 1);
        assert_eq!(completed, 1);
    }

    // TC-801 / FR-800, FR-801: segment aggregates add only unstreamed text;
    // without partials they carry the whole segment; the final aggregate is
    // used only when nothing was streamed.
    #[test]
    fn tc_801_cursor_segment_aggregates_add_only_missing_text() {
        let partial = |text: &str| json!({"type": "assistant", "timestamp_ms": 1, "message": {"content": [{"type": "text", "text": text}]}});
        let segment = |text: &str| json!({"type": "assistant", "timestamp_ms": 2, "model_call_id": "m", "message": {"content": [{"type": "text", "text": text}]}});
        let ok_result =
            json!({"type": "result", "subtype": "success", "is_error": false, "result": ""});
        let deltas = |events: Vec<AgentEvent>| {
            events
                .into_iter()
                .filter_map(|event| match event {
                    AgentEvent::TextDelta(text) => Some(text),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };

        let mut state = CursorStreamState::default();
        assert!(deltas(normalize_event(&partial("Look"), &mut state)).is_empty());
        assert!(deltas(normalize_event(&partial("ing."), &mut state)).is_empty());
        assert!(deltas(normalize_event(&segment("Looking."), &mut state)).is_empty());
        // A segment aggregate longer than the streamed text adds the tail only.
        assert!(deltas(normalize_event(&partial(" Done"), &mut state)).is_empty());
        assert!(deltas(normalize_event(&segment(" Done!"), &mut state)).is_empty());
        assert_eq!(
            deltas(normalize_event(&ok_result, &mut state)),
            ["Looking. Done!"]
        );

        // No partials (older cursor-agent or no --stream-partial-output).
        let mut state = CursorStreamState::default();
        assert!(deltas(normalize_event(&segment("Only segment."), &mut state)).is_empty());
        let final_aggregate = json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "Only segment."}]}});
        assert!(deltas(normalize_event(&final_aggregate, &mut state)).is_empty());
        assert_eq!(
            deltas(normalize_event(&ok_result, &mut state)),
            ["Only segment."]
        );
    }

    #[test]
    fn cursor_aggregate_edge_cases() {
        let text_event = |extra: Value, text: &str| {
            let mut event = json!({"type": "assistant", "message": {"content": [{"type": "text", "text": text}]}});
            for (key, value) in extra.as_object().unwrap() {
                event[key] = value.clone();
            }
            event
        };
        let partial = |text: &str| text_event(json!({"timestamp_ms": 1}), text);
        let segment =
            |text: &str| text_event(json!({"timestamp_ms": 2, "model_call_id": "m"}), text);
        let final_aggregate = |text: &str| text_event(json!({}), text);
        let tool_call = json!({"type": "tool_call", "subtype": "started"});
        let ok_result =
            json!({"type": "result", "subtype": "success", "is_error": false, "result": ""});
        let run = |events: &[Value]| {
            let mut state = CursorStreamState::default();
            let mut text = String::new();
            let mut activities = Vec::new();
            for event in events.iter().chain(std::iter::once(&ok_result)) {
                for out in normalize_event(event, &mut state) {
                    match out {
                        AgentEvent::TextDelta(t) => text.push_str(&t),
                        AgentEvent::Activity(dmuxai::activity::ActivityItem::Thinking {
                            text: t,
                            ..
                        }) => activities.push(t),
                        _ => {}
                    }
                }
            }
            (text, activities)
        };

        // A segment streamed without an aggregate, then a tool call: pre-tool
        // narration moves to activity; final text holds only the post-tool
        // segment and its aggregate tail.
        assert_eq!(
            run(&[
                partial("A. "),
                tool_call.clone(),
                partial("B"),
                segment("BC")
            ]),
            ("BC".to_owned(), vec!["A.".to_owned()])
        );
        // Several segments without partials, then a final aggregate that
        // repeats the last one.
        assert_eq!(
            run(&[
                segment("One. "),
                tool_call.clone(),
                segment("Two."),
                final_aggregate("Two.")
            ]),
            ("Two.".to_owned(), vec!["One.".to_owned()])
        );
        // A whole-turn final aggregate with no tool calls adds only its unseen tail.
        assert_eq!(
            run(&[
                segment("One. "),
                segment("Two."),
                final_aggregate("One. Two. Three.")
            ]),
            ("One. Two. Three.".to_owned(), vec![])
        );
        // The last segment was never streamed: the final aggregate shows it.
        assert_eq!(
            run(&[
                segment("One. "),
                tool_call.clone(),
                final_aggregate("Last.")
            ]),
            ("Last.".to_owned(), vec!["One.".to_owned()])
        );
        // Identical consecutive segments across a tool call: pre-tool goes to
        // activity and post-tool becomes the final answer.
        assert_eq!(
            run(&[segment("Done. "), tool_call.clone(), segment("Done. ")]),
            ("Done. ".to_owned(), vec!["Done.".to_owned()])
        );
        // A whole-turn final aggregate after a tool call and streamed last
        // segment strips pre-tool narration and adds only the unseen tail.
        assert_eq!(
            run(&[
                segment("One. "),
                tool_call.clone(),
                partial("Two."),
                final_aggregate("One. Two. Three.")
            ]),
            ("Two. Three.".to_owned(), vec!["One.".to_owned()])
        );
        // Korean (multi-byte) tails split on character boundaries.
        assert_eq!(
            run(&[partial("프로젝트 "), segment("프로젝트 구조를 봅니다.")]),
            ("프로젝트 구조를 봅니다.".to_owned(), vec![])
        );
        // An aggregate that does not extend the streamed text adds nothing.
        assert_eq!(
            run(&[partial("Hello there"), segment("Hello  there")]),
            ("Hello there".to_owned(), vec![])
        );

        // A failed turn after partials reports the partial text and error once.
        let mut state = CursorStreamState::default();
        let mut events = normalize_event(&partial("Partial"), &mut state);
        events.extend(normalize_event(
            &json!({"type": "result", "subtype": "error", "is_error": true, "result": "boom"}),
            &mut state,
        ));
        assert!(
            matches!(events.as_slice(), [AgentEvent::TextDelta(text), AgentEvent::Error(error)] if text == "Partial" && error.message == "boom" && error.kind == AgentErrorKind::Provider)
        );
    }

    // TC-1684 / #142, #377: delta chunks of a first paragraph followed by a full
    // assistant message repeating that paragraph, a tool call, and a second
    // paragraph must not duplicate the first paragraph (pre-tool narration goes
    // to activity once; final TextDelta holds only the post-tool answer).
    #[test]
    fn tc_1684_no_duplicate_first_paragraph() {
        let p1 = "Investigating repository layout and configuration.";
        let p2 = "Completed analysis of workspace crates.";
        let stream = vec![
            // Delta chunks of a first paragraph
            json!({
                "type": "assistant",
                "session_id": "sess-1684",
                "timestamp_ms": 100,
                "message": {"role": "assistant", "content": [{"type": "text", "text": "Investigating repository "}]}
            }),
            json!({
                "type": "assistant",
                "session_id": "sess-1684",
                "timestamp_ms": 101,
                "message": {"role": "assistant", "content": [{"type": "text", "text": "layout and configuration.\n\n"}]}
            }),
            // Full assistant message repeating that paragraph
            json!({
                "type": "assistant",
                "session_id": "sess-1684",
                "timestamp_ms": 102,
                "message": {"role": "assistant", "content": [{"type": "text", "text": "Investigating repository layout and configuration.\n\n"}]}
            }),
            // Tool call
            json!({
                "type": "tool_call",
                "subtype": "started",
                "call_id": "call-1",
                "session_id": "sess-1684"
            }),
            json!({
                "type": "tool_call",
                "subtype": "completed",
                "call_id": "call-1",
                "session_id": "sess-1684"
            }),
            // Second paragraph
            json!({
                "type": "assistant",
                "session_id": "sess-1684",
                "timestamp_ms": 200,
                "message": {"role": "assistant", "content": [{"type": "text", "text": "Completed analysis of workspace crates."}]}
            }),
            // Result event
            json!({
                "type": "result",
                "subtype": "success",
                "is_error": false,
                "result": format!("{p1}\n\n{p2}"),
                "session_id": "sess-1684"
            }),
        ];

        let mut state = CursorStreamState::default();
        let mut text = String::new();
        let mut activities = Vec::new();
        let mut completed = 0;
        for message in &stream {
            for event in normalize_event(message, &mut state) {
                match event {
                    AgentEvent::TextDelta(delta) => text.push_str(&delta),
                    AgentEvent::Activity(dmuxai::activity::ActivityItem::Thinking {
                        text, ..
                    }) => activities.push(text),
                    AgentEvent::Completed => completed += 1,
                    _ => {}
                }
            }
        }
        assert_eq!(completed, 1);
        assert_eq!(activities, vec![p1.to_owned()]);
        assert!(
            !text.contains(p1),
            "p1 must not appear in final text: {text}"
        );
        assert_eq!(text, p2);
    }

    // TC-1684 / #142, #377: repeating assistant message arriving after the tool
    // call must not duplicate the first paragraph into the final text.
    #[test]
    fn tc_1684_no_duplicate_first_paragraph_after_tool_call() {
        let p1 = "Scanning project files.";
        let p2 = "Identified targets.";
        let stream = vec![
            // Delta chunks of a first paragraph
            json!({
                "type": "assistant",
                "session_id": "sess-1684b",
                "timestamp_ms": 100,
                "message": {"role": "assistant", "content": [{"type": "text", "text": "Scanning project "}]}
            }),
            json!({
                "type": "assistant",
                "session_id": "sess-1684b",
                "timestamp_ms": 101,
                "message": {"role": "assistant", "content": [{"type": "text", "text": "files.\n\n"}]}
            }),
            // Tool call
            json!({
                "type": "tool_call",
                "subtype": "started",
                "call_id": "call-2",
                "session_id": "sess-1684b"
            }),
            json!({
                "type": "tool_call",
                "subtype": "completed",
                "call_id": "call-2",
                "session_id": "sess-1684b"
            }),
            // Full assistant message repeating that paragraph arriving after tool call
            json!({
                "type": "assistant",
                "session_id": "sess-1684b",
                "timestamp_ms": 102,
                "model_call_id": "mc-post",
                "message": {"role": "assistant", "content": [{"type": "text", "text": "Scanning project files.\n\n"}]}
            }),
            // Second paragraph
            json!({
                "type": "assistant",
                "session_id": "sess-1684b",
                "timestamp_ms": 200,
                "message": {"role": "assistant", "content": [{"type": "text", "text": "Identified targets."}]}
            }),
            // Result event
            json!({
                "type": "result",
                "subtype": "success",
                "is_error": false,
                "result": format!("{p1}\n\n{p2}"),
                "session_id": "sess-1684b"
            }),
        ];

        let mut state = CursorStreamState::default();
        let mut text = String::new();
        let mut activities = Vec::new();
        let mut completed = 0;
        for message in &stream {
            for event in normalize_event(message, &mut state) {
                match event {
                    AgentEvent::TextDelta(delta) => text.push_str(&delta),
                    AgentEvent::Activity(dmuxai::activity::ActivityItem::Thinking {
                        text, ..
                    }) => activities.push(text),
                    AgentEvent::Completed => completed += 1,
                    _ => {}
                }
            }
        }
        assert_eq!(completed, 1);
        assert_eq!(activities, vec![p1.to_owned()]);
        assert!(
            !text.contains(p1),
            "p1 must not appear in final text: {text}"
        );
        assert_eq!(text, p2);
    }

    // TC-1685 / #142, #377: leading newlines after a tool call are trimmed from
    // the final answer, and excess newlines between paragraphs within the final
    // answer collapse to exactly one blank line ("\n\n").
    #[test]
    fn tc_1685_single_blank_line_between_paragraphs() {
        let p1 = "Analyzing dependencies.";
        let p2 = "All dependencies resolved.";
        let p3 = "Ready to build.";
        let stream = vec![
            json!({
                "type": "assistant",
                "session_id": "sess-1685",
                "timestamp_ms": 10,
                "message": {"role": "assistant", "content": [{"type": "text", "text": "Analyzing "}]}
            }),
            json!({
                "type": "assistant",
                "session_id": "sess-1685",
                "timestamp_ms": 11,
                "message": {"role": "assistant", "content": [{"type": "text", "text": "dependencies.\n\n"}]}
            }),
            json!({
                "type": "assistant",
                "session_id": "sess-1685",
                "timestamp_ms": 12,
                "message": {"role": "assistant", "content": [{"type": "text", "text": "Analyzing dependencies.\n\n"}]}
            }),
            json!({
                "type": "tool_call",
                "subtype": "started",
                "call_id": "call-1685",
                "session_id": "sess-1685"
            }),
            json!({
                "type": "tool_call",
                "subtype": "completed",
                "call_id": "call-1685",
                "session_id": "sess-1685"
            }),
            // Leading newline after tool call + extra blank line between final paragraphs
            json!({
                "type": "assistant",
                "session_id": "sess-1685",
                "timestamp_ms": 20,
                "message": {"role": "assistant", "content": [{"type": "text", "text": "\nAll dependencies resolved.\n\n"}]}
            }),
            json!({
                "type": "assistant",
                "session_id": "sess-1685",
                "timestamp_ms": 21,
                "message": {"role": "assistant", "content": [{"type": "text", "text": "\nReady to build."}]}
            }),
            json!({
                "type": "result",
                "subtype": "success",
                "is_error": false,
                "result": format!("{p1}\n\n{p2}\n\n{p3}"),
                "session_id": "sess-1685"
            }),
        ];

        let mut state = CursorStreamState::default();
        let mut text = String::new();
        let mut completed = 0;
        for message in &stream {
            for event in normalize_event(message, &mut state) {
                match event {
                    AgentEvent::TextDelta(delta) => text.push_str(&delta),
                    AgentEvent::Completed => completed += 1,
                    _ => {}
                }
            }
        }
        assert_eq!(completed, 1);
        assert!(
            !text.contains("\n\n\n"),
            "paragraphs must not have three newlines: {text:?}"
        );
        assert_eq!(text, format!("{p2}\n\n{p3}"));
    }

    // TC-1685 / #142, #377: when paragraph 1 in the final segment ends with a
    // single newline and paragraph 2 starts with two newlines, they collapse to
    // exactly one blank line ("\n\n"), and leading newlines after tool calls
    // are trimmed.
    #[test]
    fn tc_1685_single_blank_line_collapses_excess_newlines() {
        let p1 = "Compiling crate.";
        let p2 = "Build succeeded.";
        let p3 = "All targets clean.";
        let stream = vec![
            json!({
                "type": "assistant",
                "session_id": "sess-1685b",
                "timestamp_ms": 10,
                "message": {"role": "assistant", "content": [{"type": "text", "text": "Compiling crate.\n"}]}
            }),
            json!({
                "type": "assistant",
                "session_id": "sess-1685b",
                "timestamp_ms": 11,
                "message": {"role": "assistant", "content": [{"type": "text", "text": "Compiling crate.\n"}]}
            }),
            json!({
                "type": "tool_call",
                "subtype": "started",
                "call_id": "call-build",
                "session_id": "sess-1685b"
            }),
            json!({
                "type": "tool_call",
                "subtype": "completed",
                "call_id": "call-build",
                "session_id": "sess-1685b"
            }),
            json!({
                "type": "assistant",
                "session_id": "sess-1685b",
                "timestamp_ms": 20,
                "message": {"role": "assistant", "content": [{"type": "text", "text": "\n\nBuild succeeded.\n"}]}
            }),
            json!({
                "type": "assistant",
                "session_id": "sess-1685b",
                "timestamp_ms": 21,
                "message": {"role": "assistant", "content": [{"type": "text", "text": "\n\nAll targets clean."}]}
            }),
            json!({
                "type": "result",
                "subtype": "success",
                "is_error": false,
                "result": format!("{p1}\n\n{p2}\n\n{p3}"),
                "session_id": "sess-1685b"
            }),
        ];

        let mut state = CursorStreamState::default();
        let mut text = String::new();
        let mut completed = 0;
        for message in &stream {
            for event in normalize_event(message, &mut state) {
                match event {
                    AgentEvent::TextDelta(delta) => text.push_str(&delta),
                    AgentEvent::Completed => completed += 1,
                    _ => {}
                }
            }
        }
        assert_eq!(completed, 1);
        assert!(
            !text.contains("\n\n\n"),
            "paragraphs must not have three newlines: {text:?}"
        );
        assert_eq!(text, format!("{p2}\n\n{p3}"));
    }

    // TC-1686 / #142: short or prefix-matching deltas are real text and must
    // not be dropped by the repeat heuristic.
    #[test]
    fn tc_1686_short_repeated_deltas_are_kept() {
        // "ha" followed by "ha" must render as "haha".
        let mut state = CursorStreamState::default();
        let mut text = String::new();
        for message in [
            json!({
                "type": "assistant",
                "session_id": "sess-1686a",
                "timestamp_ms": 1,
                "message": {"role": "assistant", "content": [{"type": "text", "text": "ha"}]}
            }),
            json!({
                "type": "assistant",
                "session_id": "sess-1686a",
                "timestamp_ms": 2,
                "message": {"role": "assistant", "content": [{"type": "text", "text": "ha"}]}
            }),
            json!({
                "type": "result",
                "subtype": "success",
                "is_error": false,
                "result": "haha",
                "session_id": "sess-1686a"
            }),
        ] {
            for event in normalize_event(&message, &mut state) {
                if let AgentEvent::TextDelta(delta) = event {
                    text.push_str(&delta);
                }
            }
        }
        assert_eq!(text, "haha");

        // "I", a tool call, then "I will" keeps "I" in activity and "I will"
        // as the final text (the repeat heuristic does not drop "I will").
        let mut state = CursorStreamState::default();
        let mut text = String::new();
        let mut activities = Vec::new();
        for message in [
            json!({
                "type": "assistant",
                "session_id": "sess-1686b",
                "timestamp_ms": 1,
                "message": {"role": "assistant", "content": [{"type": "text", "text": "I"}]}
            }),
            json!({
                "type": "tool_call",
                "subtype": "started",
                "call_id": "call-1686",
                "session_id": "sess-1686b"
            }),
            json!({
                "type": "tool_call",
                "subtype": "completed",
                "call_id": "call-1686",
                "session_id": "sess-1686b"
            }),
            json!({
                "type": "assistant",
                "session_id": "sess-1686b",
                "timestamp_ms": 2,
                "message": {"role": "assistant", "content": [{"type": "text", "text": "I will"}]}
            }),
            json!({
                "type": "result",
                "subtype": "success",
                "is_error": false,
                "result": "II will",
                "session_id": "sess-1686b"
            }),
        ] {
            for event in normalize_event(&message, &mut state) {
                match event {
                    AgentEvent::TextDelta(delta) => text.push_str(&delta),
                    AgentEvent::Activity(dmuxai::activity::ActivityItem::Thinking {
                        text, ..
                    }) => activities.push(text),
                    _ => {}
                }
            }
        }
        assert_eq!(activities, vec!["I".to_owned()]);
        assert_eq!(text, "I will");
    }

    // TC-4780 / FR-4780: parsed cursor stdout lines emit OutputLine labels.
    #[test]
    fn tc_4780_cursor_tool_call_emits_output_line() {
        let cases = [
            (
                json!({"type": "tool_call", "subtype": "started"}),
                Some("tool_call:started"),
            ),
            (
                json!({"type": "tool_call", "subtype": "completed"}),
                Some("tool_call:completed"),
            ),
            (json!({"type": "tool_call"}), Some("tool_call")),
            (json!({"type": "thinking"}), Some("thinking")),
            (json!({"type": "assistant"}), Some("assistant")),
            (json!({"type": "system"}), Some("system")),
            (json!({"type": "user"}), Some("user")),
            (json!({"subtype": "started"}), None),
        ];
        for (message, label) in cases {
            assert_eq!(
                cursor_output_line(&message),
                AgentEvent::OutputLine {
                    type_label: label.map(str::to_owned),
                },
                "{message}"
            );
        }
    }

    // TC-4782 / FR-4782: tool-call streams keep FR-3892 text and activity.
    #[test]
    fn tc_4782_tool_call_stream_transcript_unchanged() {
        let messages = [
            json!({
                "type": "assistant",
                "timestamp_ms": 10,
                "message": {"content": [{"type": "text", "text": "Step 1."}]}
            }),
            json!({"type": "tool_call", "subtype": "started", "call_id": "c2"}),
            json!({"type": "tool_call", "subtype": "completed", "call_id": "c2"}),
            json!({
                "type": "assistant",
                "timestamp_ms": 20,
                "message": {"content": [{"type": "text", "text": "Final "}]}
            }),
            json!({
                "type": "assistant",
                "message": {"content": [{"type": "text", "text": "Step 1.Final answer."}]}
            }),
            json!({
                "type": "result",
                "subtype": "success",
                "is_error": false,
                "result": "Step 1.Final answer."
            }),
        ];
        let mut state = CursorStreamState::default();
        let mut text = String::new();
        let mut activities = Vec::new();
        let mut labels = Vec::new();
        for message in &messages {
            match cursor_output_line(message) {
                AgentEvent::OutputLine { type_label } => labels.push(type_label),
                other => panic!("output line helper must not emit transcript events: {other:?}"),
            }
            for event in normalize_event(message, &mut state) {
                match event {
                    AgentEvent::TextDelta(delta) => text.push_str(&delta),
                    AgentEvent::Activity(dmuxai::activity::ActivityItem::Thinking {
                        text: item,
                        ..
                    }) => activities.push(item),
                    AgentEvent::OutputLine { .. } => {
                        panic!("normalize_event must not emit OutputLine")
                    }
                    _ => {}
                }
            }
        }
        assert_eq!(text, "Final answer.");
        assert_eq!(activities, vec!["Step 1.".to_owned()]);
        assert_eq!(
            labels,
            vec![
                Some("assistant".to_owned()),
                Some("tool_call:started".to_owned()),
                Some("tool_call:completed".to_owned()),
                Some("assistant".to_owned()),
                Some("assistant".to_owned()),
                Some("result".to_owned()),
            ]
        );
    }

    // TC-3892 / FR-3892, FR-3893 (#377): recorded-shape fixture with
    // narration -> tool_call -> narration -> tool_call -> final summary ->
    // result -> late post-completion message puts only the final summary in
    // TextDelta and keeps pre-tool narration and late notices in Activity.
    #[test]
    fn tc_3892_cursor_final_text_only_and_late_message_isolated() {
        let fixture = include_str!("../../tests/fixtures/cursor/stream-narration-tools-late.jsonl");
        let mut state = CursorStreamState::default();
        let mut text = String::new();
        let mut activities = Vec::new();
        let mut completed = 0;

        for line in fixture.lines().filter(|line| !line.trim().is_empty()) {
            let message: Value = serde_json::from_str(line).unwrap();
            for event in normalize_event(&message, &mut state) {
                match event {
                    AgentEvent::TextDelta(delta) => text.push_str(&delta),
                    AgentEvent::Activity(dmuxai::activity::ActivityItem::Thinking {
                        text, ..
                    }) => activities.push(text),
                    AgentEvent::Completed => completed += 1,
                    _ => {}
                }
            }
        }

        assert_eq!(
            text,
            "Updated `src/agent/cursor.rs` so only the final message is returned.\n\nAll tests pass."
        );
        assert!(
            !text.contains("Let me inspect src/agent/cursor.rs."),
            "narration 1 must not be in final text: {text}"
        );
        assert!(
            !text.contains("Now I'll run cargo test."),
            "narration 2 must not be in final text: {text}"
        );
        assert!(
            !text.contains("Background shell job finished"),
            "late post-completion notice must not be in final text: {text}"
        );
        assert_eq!(completed, 1);
        assert_eq!(
            activities,
            vec![
                "Let me inspect src/agent/cursor.rs.".to_owned(),
                "Now I'll run cargo test.".to_owned(),
                "Background shell job finished with exit code 0.".to_owned(),
            ]
        );
    }

    // TC-3893 / FR-3892, FR-3893 (#377): boundary cases for Cursor stream
    // parsing — no post-tool text, whole-turn final aggregate stripping,
    // result-only fallback, and deduplicated/suppressed post-result events.
    #[test]
    fn tc_3893_cursor_boundary_cases_no_post_tool_text_and_whole_turn_aggregate() {
        // 1. Pre-tool narration followed by tool_call and result with no
        //    post-tool assistant text: text stays empty and narration is in activity.
        let mut state = CursorStreamState::default();
        let mut text = String::new();
        let mut activities = Vec::new();
        let mut completed = 0;
        for msg in [
            json!({
                "type": "assistant",
                "timestamp_ms": 10,
                "message": {"content": [{"type": "text", "text": "Only narration before tool."}]}
            }),
            json!({"type": "tool_call", "subtype": "started", "call_id": "c1"}),
            json!({"type": "tool_call", "subtype": "completed", "call_id": "c1"}),
            json!({
                "type": "result",
                "subtype": "success",
                "is_error": false,
                "result": "Only narration before tool."
            }),
        ] {
            for ev in normalize_event(&msg, &mut state) {
                match ev {
                    AgentEvent::TextDelta(t) => text.push_str(&t),
                    AgentEvent::Activity(dmuxai::activity::ActivityItem::Thinking {
                        text: t,
                        ..
                    }) => activities.push(t),
                    AgentEvent::Completed => completed += 1,
                    _ => {}
                }
            }
        }
        assert!(text.is_empty(), "expected empty text, got: {text:?}");
        assert_eq!(activities, vec!["Only narration before tool.".to_owned()]);
        assert_eq!(completed, 1);

        // 2. Whole-turn final aggregate strips pre-tool narration prefix and
        //    duplicate post-result events never emit TextDelta or second Completed.
        let mut state = CursorStreamState::default();
        let mut text = String::new();
        let mut activities = Vec::new();
        let mut completed = 0;
        for msg in [
            json!({
                "type": "assistant",
                "timestamp_ms": 10,
                "message": {"content": [{"type": "text", "text": "Step 1."}]}
            }),
            json!({"type": "tool_call", "subtype": "started", "call_id": "c2"}),
            json!({"type": "tool_call", "subtype": "completed", "call_id": "c2"}),
            json!({
                "type": "assistant",
                "timestamp_ms": 20,
                "message": {"content": [{"type": "text", "text": "Final "}]}
            }),
            json!({
                "type": "assistant",
                "message": {"content": [{"type": "text", "text": "Step 1.Final answer."}]}
            }),
            json!({
                "type": "result",
                "subtype": "success",
                "is_error": false,
                "result": "Step 1.Final answer."
            }),
            // Duplicate late assistant notice + late duplicate result event
            json!({
                "type": "assistant",
                "timestamp_ms": 30,
                "message": {"content": [{"type": "text", "text": "Late bg job done."}]}
            }),
            json!({
                "type": "assistant",
                "timestamp_ms": 31,
                "message": {"content": [{"type": "text", "text": "Late bg job done."}]}
            }),
            json!({
                "type": "result",
                "subtype": "success",
                "is_error": false,
                "result": "Late bg job done."
            }),
        ] {
            for ev in normalize_event(&msg, &mut state) {
                match ev {
                    AgentEvent::TextDelta(t) => text.push_str(&t),
                    AgentEvent::Activity(dmuxai::activity::ActivityItem::Thinking {
                        text: t,
                        ..
                    }) => activities.push(t),
                    AgentEvent::Completed => completed += 1,
                    _ => {}
                }
            }
        }
        assert_eq!(text, "Final answer.");
        assert_eq!(completed, 1);
        assert_eq!(
            activities,
            vec!["Step 1.".to_owned(), "Late bg job done.".to_owned()]
        );

        // 3. Turn with no assistant events falls back to `result.result`.
        let mut state = CursorStreamState::default();
        let events = normalize_event(
            &json!({
                "type": "result",
                "subtype": "success",
                "is_error": false,
                "result": "Direct result only."
            }),
            &mut state,
        );
        assert_eq!(
            events,
            vec![
                AgentEvent::TextDelta("Direct result only.".to_owned()),
                AgentEvent::Completed,
            ]
        );
    }

    // TC-2930 / FR-2930: fan-out leg worktrees flow into cursor argv and cwd.
    #[test]
    fn tc_2930_cursor_spawn_uses_working_directory() {
        use dmuxai::process::apply_child_cwd_tokio;
        let default_cwd = Path::new("/tmp/main-ws");
        let leg = Path::new("/tmp/main-ws/.dmuxai/fanout/run1/cursor");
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
        let mut command = tokio::process::Command::new("cursor-agent");
        configure_command(&mut command, None, None, TurnPolicy::Agent, &leg_cwd);
        apply_child_cwd_tokio(&mut command, &leg_cwd);
        let args: Vec<String> = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "--workspace" && pair[1] == leg.to_string_lossy()),
            "cursor argv: {args:?}"
        );
        assert_eq!(
            command.as_std().get_current_dir().map(PathBuf::from),
            Some(leg.to_path_buf())
        );
    }

    #[test]
    fn cursor_resume_session_is_passed_to_the_command() {
        let cwd = Path::new("workspace");
        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("conversation"),
            turn_id: super::super::TurnId::new("turn"),
            prompt: "hello".to_owned(),
            resume_session: Some("cursor-session".to_owned()),
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        let mut command = tokio::process::Command::new("cursor-agent");

        configure_command(
            &mut command,
            request.resume_session.as_deref(),
            Some("composer-2.5"),
            TurnPolicy::ReadOnly,
            cwd,
        );

        let args = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(
            args.windows(2)
                .any(|args| args == ["--resume", "cursor-session"])
        );
        assert!(
            args.windows(2)
                .any(|args| args == ["--model", "composer-2.5"])
        );
    }

    #[test]
    // TC-410 / INT-410: cursor argv always contains --model composer-2.5 by default.
    fn tc_410_cursor_argv_always_contains_composer_2_5_by_default() {
        let cwd = Path::new("workspace");
        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("conversation"),
            turn_id: super::super::TurnId::new("turn"),
            prompt: "hello".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        let mut command = tokio::process::Command::new("cursor-agent");
        configure_command(
            &mut command,
            request.resume_session.as_deref(),
            None,
            TurnPolicy::ReadOnly,
            cwd,
        );

        let args = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(
            args.windows(2)
                .any(|args| args == ["--model", "composer-2.5"]),
            "cursor argv should include --model composer-2.5 by default: {args:?}"
        );
    }

    #[test]
    // TC-411 / FR-411, INT-410: a fast model is rejected and replaced with composer-2.5 in argv.
    fn tc_411_cursor_argv_rejects_and_replaces_fast_model() {
        let cwd = Path::new("workspace");
        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("conversation"),
            turn_id: super::super::TurnId::new("turn"),
            prompt: "hello".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };

        for disallowed in ["composer-2.5-fast", "claude-3-5-sonnet-fast", ""] {
            let mut command = tokio::process::Command::new("cursor-agent");
            configure_command(
                &mut command,
                request.resume_session.as_deref(),
                Some(disallowed),
                TurnPolicy::ReadOnly,
                cwd,
            );

            let args = command
                .as_std()
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>();
            assert!(
                args.windows(2)
                    .any(|args| args == ["--model", "composer-2.5"]),
                "disallowed model {disallowed:?} should be replaced by composer-2.5 in argv: {args:?}"
            );
            if !disallowed.is_empty() {
                assert!(
                    !args.iter().any(|arg| arg == disallowed),
                    "disallowed model {disallowed:?} should not appear in argv: {args:?}"
                );
            }
        }
    }

    #[test]
    // TC-2182 / FR-2182
    fn tc_2182_cursor_defaults_to_composer_and_preserves_selected_grok() {
        let cwd = Path::new("workspace");
        let mut default_cmd = tokio::process::Command::new("cursor-agent");
        configure_command(&mut default_cmd, None, None, TurnPolicy::ReadOnly, cwd);
        let default_args = default_cmd
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(
            default_args
                .windows(2)
                .any(|args| args == ["--model", "composer-2.5"]),
            "cursor with no model should default to composer-2.5: {default_args:?}"
        );

        let mut grok_cmd = tokio::process::Command::new("cursor-agent");
        configure_command(
            &mut grok_cmd,
            None,
            Some("grok-4.7"),
            TurnPolicy::ReadOnly,
            cwd,
        );
        let grok_args = grok_cmd
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(
            grok_args
                .windows(2)
                .any(|args| args == ["--model", "grok-4.7"]),
            "cursor with selected grok-4.7 should reach argv as --model grok-4.7: {grok_args:?}"
        );
        assert!(
            !grok_args.iter().any(|arg| arg == "composer-2.5"),
            "grok-4.7 should not be replaced with composer-2.5: {grok_args:?}"
        );
    }

    // TC-3013 / FR-3011, FR-3008
    #[cfg(unix)]
    #[tokio::test]
    async fn tc_3013_cursor_list_models_bounded_with_static_fallback() {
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
        let timeout = Duration::from_millis(300);

        let (hang_models, _) = list_models_with(&hang, dir.path(), timeout).await;
        assert!(!hang_models.is_empty());
        assert!(hang_models.iter().any(|m| m.id == "claude-sonnet-5-5-high"));

        let (fail_models, _) = list_models_with(&fail, dir.path(), timeout).await;
        assert!(!fail_models.is_empty());
        assert!(fail_models.iter().any(|m| m.id == "grok-4.7-high"));
    }

    // TC-3011 / FR-3008, FR-3009
    #[test]
    fn tc_3011_cursor_argv_passes_open_models_and_pins_default() {
        let cwd = Path::new("workspace");
        for model in ["claude-sonnet-5-5-high", "grok-4.7-high"] {
            let mut cmd = tokio::process::Command::new("cursor-agent");
            configure_command(&mut cmd, None, Some(model), TurnPolicy::ReadOnly, cwd);
            let args = cmd
                .as_std()
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>();
            assert!(
                args.windows(2).any(|w| w == ["--model", model]),
                "open model {model} should reach argv: {args:?}"
            );
        }

        let mut default_cmd = tokio::process::Command::new("cursor-agent");
        configure_command(&mut default_cmd, None, None, TurnPolicy::ReadOnly, cwd);
        let default_args = default_cmd
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(
            default_args
                .windows(2)
                .any(|w| w == ["--model", "composer-2.5"]),
            "unset model should pin composer-2.5: {default_args:?}"
        );

        let mut fast_cmd = tokio::process::Command::new("cursor-agent");
        configure_command(
            &mut fast_cmd,
            None,
            Some("composer-2.5-fast"),
            TurnPolicy::ReadOnly,
            cwd,
        );
        let fast_args = fast_cmd
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(
            fast_args
                .windows(2)
                .any(|w| w == ["--model", "composer-2.5"]),
            "fast model should fall back to composer-2.5: {fast_args:?}"
        );
    }

    #[test]
    // FR-IMG-5: Cursor has no `--image` flag; image paths become `@path` tokens
    // appended to the prompt written to stdin.
    fn cursor_passes_image_paths_to_cli() {
        let cwd = Path::new("workspace");
        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("conversation"),
            turn_id: super::super::TurnId::new("turn"),
            prompt: "describe".to_owned(),
            resume_session: None,
            image_paths: vec![
                PathBuf::from("/tmp/shot.png"),
                PathBuf::from("/tmp/other.png"),
            ],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        let mut command = tokio::process::Command::new("cursor-agent");
        configure_command(
            &mut command,
            request.resume_session.as_deref(),
            None,
            TurnPolicy::ReadOnly,
            cwd,
        );
        let args = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(!args.iter().any(|arg| arg == "--image"));
        assert_eq!(
            prompt_with_image_tokens(&request.prompt, &request.image_paths),
            "describe @/tmp/shot.png @/tmp/other.png"
        );
    }

    #[test]
    fn cursor_execution_modes_use_native_cli_flags() {
        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("conversation"),
            turn_id: super::super::TurnId::new("turn"),
            prompt: "hello".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        let cwd = Path::new("workspace");

        let args_for = |mode| {
            let mut command = tokio::process::Command::new("cursor-agent");
            configure_command(
                &mut command,
                request.resume_session.as_deref(),
                None,
                mode,
                cwd,
            );
            command
                .as_std()
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };

        let read_only = args_for(TurnPolicy::ReadOnly);
        assert!(read_only.windows(2).any(|args| args == ["--mode", "ask"]));
        let implement = args_for(TurnPolicy::Agent);
        assert!(implement.iter().any(|arg| arg == "--force"));
        assert!(
            implement
                .windows(2)
                .any(|args| args == ["--sandbox", "enabled"])
        );
        assert!(!implement.iter().any(|arg| arg == "--mode"));
    }

    // TC-1824 / FR-1824 (#212): a read-only Cursor turn uses `--mode ask` and never
    // `--force`; a write turn keeps the write-capable flags.
    #[test]
    fn tc_1824_cursor_read_only_argv_has_no_force() {
        let cwd = Path::new("workspace");
        let args_for = |mode| {
            let mut command = tokio::process::Command::new("cursor-agent");
            configure_command(&mut command, None, None, mode, cwd);
            command
                .as_std()
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };

        let read_only = args_for(TurnPolicy::ReadOnly);
        assert!(read_only.windows(2).any(|args| args == ["--mode", "ask"]));
        assert!(!read_only.iter().any(|arg| arg == "--force"));

        let write = args_for(TurnPolicy::Agent);
        assert!(write.iter().any(|arg| arg == "--force"));
        assert!(!write.iter().any(|arg| arg == "--mode"));
    }

    // TC-5044 / INT-5043: write turns keep sandbox and workspace write root.
    #[test]
    fn tc_5044_cursor_write_turn_keeps_sandbox_and_workspace() {
        let cwd = Path::new("/tmp/ws");
        let args_for = |mode| {
            let mut command = tokio::process::Command::new("cursor-agent");
            configure_command(&mut command, None, None, mode, cwd);
            command
                .as_std()
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        let write = args_for(TurnPolicy::Agent);
        assert!(write.iter().any(|arg| arg == "--force"));
        assert!(
            write
                .windows(2)
                .any(|args| args == ["--sandbox", "enabled"])
        );
        assert!(write.iter().any(|arg| arg == "--trust"));
        assert!(
            write
                .windows(2)
                .any(|pair| pair[0] == "--workspace" && pair[1] == "/tmp/ws")
        );
        let read_only = args_for(TurnPolicy::ReadOnly);
        assert!(read_only.windows(2).any(|args| args == ["--mode", "ask"]));
        assert!(!read_only.iter().any(|arg| arg == "--force"));
    }

    // TC-5046 / FR-5044: a Cursor tool_call that rms outside the workspace is a policy hit.
    #[test]
    fn tc_5046_cursor_stream_blocks_outside_rm() {
        let event = json!({
            "type": "tool_call",
            "subtype": "started",
            "command": "rm -rf /outside/target"
        });
        let hit =
            dmuxai::workspace_guard::check_event(&event, Path::new("/tmp/ws")).expect("outside rm");
        let message = hit.policy_message();
        assert!(message.contains("rm -rf /outside/target"), "{message}");
        assert!(message.contains("outside"), "{message}");
        let inside = json!({
            "type": "tool_call",
            "subtype": "started",
            "command": "rm -rf target"
        });
        assert!(dmuxai::workspace_guard::check_event(&inside, Path::new("/tmp/ws")).is_none());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires a locally installed and authenticated Cursor Agent CLI"]
    async fn real_cursor_turn_streams_to_completion() {
        let (event_tx, mut event_rx) = mpsc::channel(128);
        let cwd = std::env::current_dir().unwrap();
        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("real-conversation"),
            turn_id: super::super::TurnId::new("real-turn"),
            prompt: "Reply with exactly CURSOR_OK. Do not use tools or modify files.".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        let turn = tokio::spawn(async move {
            run_turn(
                &request,
                Some("composer-2.5".to_owned()),
                TurnPolicy::ReadOnly,
                &cwd,
                &event_tx,
                RunnerProtocol::Legacy,
            )
            .await
        });

        let answer = timeout(Duration::from_secs(90), async {
            let mut answer = String::new();
            while let Some(output) = event_rx.recv().await {
                match output.event {
                    AgentEvent::TextDelta(delta) => answer.push_str(&delta),
                    AgentEvent::Completed => return answer,
                    AgentEvent::Error(error) => panic!("Cursor turn failed: {error}"),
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
        .expect("Cursor should complete within 90 seconds");

        let session = turn
            .await
            .unwrap()
            .expect("real Cursor turn should not return an I/O error")
            .expect("real Cursor turn should return a session ID");
        assert!(!session.is_empty());
        assert!(answer.contains("CURSOR_OK"), "unexpected answer: {answer}");
    }

    #[cfg(unix)]
    pub(crate) static TEST_CURSOR_MUTEX: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[cfg(unix)]
    pub(crate) struct FakeCursorFixture {
        pub(crate) _guard: tokio::sync::MutexGuard<'static, ()>,
        pub(crate) _env_guard: std::sync::MutexGuard<'static, ()>,
        pub(crate) _dir: tempfile::TempDir,
        pub(crate) log_path: PathBuf,
        pub(crate) exit_once_marker: PathBuf,
    }

    #[cfg(unix)]
    #[derive(Debug, Clone)]
    pub(crate) struct SpawnEntry {
        pub(crate) pid: u32,
        pub(crate) argv: Vec<String>,
    }

    #[cfg(unix)]
    impl FakeCursorFixture {
        pub(crate) async fn new() -> Self {
            let guard = TEST_CURSOR_MUTEX.lock().await;
            let env_guard = dmuxai::state_path::test_env_lock();
            let dir = tempfile::tempdir().expect("tempdir");
            let log_path = dir.path().join("fake_cursor.log");
            let exit_once_marker = dir.path().join("exit_once.marker");
            let script_path = dir.path().join("cursor-agent");
            let script = format!(
                "#!/bin/sh\n\
                 PID=$$\n\
                 LOG_FILE=\"{}\"\n\
                 EXIT_MARKER=\"{}\"\n\
                 echo \"SPAWN $PID $@\" >> \"$LOG_FILE\"\n\
                 if [ -f \"$EXIT_MARKER\" ]; then\n\
                     rm -f \"$EXIT_MARKER\"\n\
                     echo \"EXIT_EARLY $PID\" >> \"$LOG_FILE\"\n\
                     exit 1\n\
                 fi\n\
                 prompt=$(cat)\n\
                 if [ -n \"$prompt\" ]; then\n\
                     printf '%s' \"$prompt\" > \"$LOG_FILE.$PID.prompt\"\n\
                     echo \"PROMPT $PID\" >> \"$LOG_FILE\"\n\
                     echo '{{\"type\":\"assistant\",\"session_id\":\"sess-1\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"OK\"}}]}}}}'\n\
                     echo '{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"OK\",\"session_id\":\"sess-1\"}}'\n\
                     exit 0\n\
                 else\n\
                     echo \"EOF $PID\" >> \"$LOG_FILE\"\n\
                     echo \"Error: No prompt provided for print mode\" >&2\n\
                     exit 1\n\
                 fi\n",
                log_path.display(),
                exit_once_marker.display()
            );
            std::fs::write(&script_path, script).expect("write fake cursor");
            std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755))
                .expect("chmod");
            unsafe {
                std::env::set_var("DMUXAI_CURSOR_BIN", &script_path);
            }
            Self {
                _guard: guard,
                _env_guard: env_guard,
                _dir: dir,
                log_path,
                exit_once_marker,
            }
        }

        pub(crate) fn read_log_lines(&self) -> Vec<String> {
            if let Ok(content) = std::fs::read_to_string(&self.log_path) {
                content
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect()
            } else {
                Vec::new()
            }
        }

        pub(crate) fn read_spawns(&self) -> Vec<SpawnEntry> {
            self.read_log_lines()
                .into_iter()
                .filter_map(|line| {
                    if let Some(rest) = line.strip_prefix("SPAWN ") {
                        let mut parts = rest.split_whitespace();
                        let pid = parts.next()?.parse::<u32>().ok()?;
                        let argv = parts.map(str::to_owned).collect();
                        Some(SpawnEntry { pid, argv })
                    } else {
                        None
                    }
                })
                .collect()
        }

        pub(crate) async fn wait_for_spawns(
            &self,
            count: usize,
            timeout_dur: Duration,
        ) -> Vec<SpawnEntry> {
            let start = Instant::now();
            while start.elapsed() < timeout_dur {
                let spawns = self.read_spawns();
                if spawns.len() >= count {
                    return spawns;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            self.read_spawns()
        }

        pub(crate) fn prompts_received(&self) -> Vec<(u32, String)> {
            self.read_log_lines()
                .into_iter()
                .filter_map(|line| {
                    if let Some(rest) = line.strip_prefix("PROMPT ") {
                        let mut parts = rest.splitn(2, ' ');
                        let pid = parts.next()?.parse::<u32>().ok()?;
                        let prompt = if let Some(inline) = parts.next() {
                            inline.to_owned()
                        } else {
                            std::fs::read_to_string(format!(
                                "{}.{pid}.prompt",
                                self.log_path.display()
                            ))
                            .unwrap_or_default()
                        };
                        Some((pid, prompt))
                    } else {
                        None
                    }
                })
                .collect()
        }

        pub(crate) fn is_pid_alive(&self, pid: u32) -> bool {
            let proc_stat = format!("/proc/{pid}/stat");
            if let Ok(content) = std::fs::read_to_string(&proc_stat) {
                if let Some(idx) = content.rfind(')') {
                    let state = content[idx + 1..].trim().chars().next();
                    if let Some(s) = state {
                        return s != 'Z';
                    }
                }
                true
            } else {
                // SAFETY: kill with signal 0 probes process existence.
                unsafe { libc::kill(pid as i32, 0) == 0 }
            }
        }

        pub(crate) async fn wait_for_pid_gone(&self, pid: u32, timeout_dur: Duration) -> bool {
            let start = Instant::now();
            while start.elapsed() < timeout_dur {
                if !self.is_pid_alive(pid) {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            !self.is_pid_alive(pid)
        }
    }

    #[cfg(unix)]
    impl Drop for FakeCursorFixture {
        fn drop(&mut self) {
            unsafe {
                std::env::remove_var("DMUXAI_CURSOR_BIN");
            }
        }
    }

    #[cfg(unix)]
    pub(crate) async fn wait_for_turn_completion(event_rx: &mut mpsc::Receiver<AgentOutput>) {
        let timeout_dur = Duration::from_secs(5);
        let start = Instant::now();
        while start.elapsed() < timeout_dur {
            match timeout(Duration::from_millis(500), event_rx.recv()).await {
                Ok(Some(output)) => {
                    if matches!(output.event, AgentEvent::Completed) {
                        return;
                    }
                }
                Ok(None) => panic!("event_rx closed unexpectedly"),
                Err(_) => {}
            }
        }
        panic!("turn did not complete within timeout");
    }

    #[tokio::test]
    #[cfg(unix)]
    // TC-805 / FR-805, FR-806: After a turn completes, a warm process exists with the next-turn argv;
    // the next prompt reuses it (one spawn total for turn 2); nothing is written to its stdin before the prompt.
    async fn tc_805_prewarm_reused_when_args_match() {
        let fixture = FakeCursorFixture::new().await;
        let (event_tx, mut event_rx) = mpsc::channel(64);
        let config = CursorAdapterConfig {
            protocol: RunnerProtocol::Legacy,
            prewarm: true,
            prewarm_idle_secs: 300,
        };
        let workspace = tempfile::tempdir().unwrap();
        let (adapter, worker) =
            spawn_cursor_adapter(event_tx, workspace.path().to_path_buf(), config);

        // Turn 1
        let req1 = AgentRequest {
            conversation_id: super::super::ConversationId::new("conv-1"),
            turn_id: super::super::TurnId::new("turn-1"),
            prompt: "prompt 1".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        adapter.send(req1).unwrap();
        wait_for_turn_completion(&mut event_rx).await;

        // After turn 1 completes, a warm process is spawned for turn 2 with --resume sess-1
        let spawns = fixture.wait_for_spawns(2, Duration::from_secs(3)).await;
        assert_eq!(spawns.len(), 2, "turn 1 spawn + warm process spawn");
        let warm_pid = spawns[1].pid;
        assert!(
            fixture.is_pid_alive(warm_pid),
            "warm process should be alive"
        );
        assert!(
            spawns[1]
                .argv
                .windows(2)
                .any(|w| w == ["--resume", "sess-1"]),
            "warm process should be configured to resume turn 1's session: {:?}",
            spawns[1].argv
        );

        // Verify nothing is written to warm process's stdin yet
        let prompts_before = fixture.prompts_received();
        assert_eq!(
            prompts_before.len(),
            1,
            "only turn 1 prompt was received so far"
        );
        assert_eq!(prompts_before[0].0, spawns[0].pid);
        let warm_logs_before = fixture
            .read_log_lines()
            .into_iter()
            .filter(|l| l.contains(&warm_pid.to_string()))
            .collect::<Vec<_>>();
        assert_eq!(
            warm_logs_before,
            vec![format!("SPAWN {} {}", warm_pid, spawns[1].argv.join(" "))],
            "no stdin bytes before prompt sent to warm process"
        );

        // Turn 2: matching arguments (--resume sess-1)
        let req2 = AgentRequest {
            conversation_id: super::super::ConversationId::new("conv-1"),
            turn_id: super::super::TurnId::new("turn-2"),
            prompt: "prompt 2".to_owned(),
            resume_session: Some("sess-1".to_owned()),
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        adapter.send(req2).unwrap();
        wait_for_turn_completion(&mut event_rx).await;

        // Turn 2 reused the warm process: exactly one spawn handled turn 2 (the warm process itself)
        let prompts_after = fixture.prompts_received();
        assert_eq!(prompts_after.len(), 2);
        assert_eq!(
            prompts_after[1].0, warm_pid,
            "turn 2 prompt should be handled by warm process"
        );
        assert_eq!(prompts_after[1].1, "prompt 2");

        // Exactly 3 spawns total: turn 1, warm process for turn 2 (reused), and warm process for turn 3
        let spawns_after = fixture.wait_for_spawns(3, Duration::from_secs(3)).await;
        assert_eq!(
            spawns_after.len(),
            3,
            "one spawn total for turn 2 (reused warm process), plus next pre-start"
        );

        drop(adapter);
        let _ = worker.await;
    }

    // Dashboard double-message bug: a real cursor-agent keeps running for a
    // moment after its `result` line. A prompt sent in that window (the app
    // already saw `Completed`) must start after the old process exits, not be
    // refused with "already running a turn".
    #[tokio::test]
    #[cfg(unix)]
    #[allow(clippy::await_holding_lock)]
    async fn send_right_after_result_is_queued_not_refused() {
        let _guard = TEST_CURSOR_MUTEX.lock().await;
        let _env_guard = dmuxai::state_path::test_env_lock();
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join("linger.log");
        let script_path = dir.path().join("cursor-agent");
        let script = format!(
            "#!/bin/sh\n\
             if read -r line; then\n\
                 echo \"PROMPT $line\" >> \"{}\"\n\
                 echo '{{\"type\":\"assistant\",\"session_id\":\"sess-1\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"OK\"}}]}}}}'\n\
                 echo '{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"OK\",\"session_id\":\"sess-1\"}}'\n\
                 sleep 1\n\
             fi\n",
            log_path.display()
        );
        std::fs::write(&script_path, script).unwrap();
        std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();
        // SAFETY: TEST_CURSOR_MUTEX is held for the whole test.
        unsafe {
            std::env::set_var("DMUXAI_CURSOR_BIN", &script_path);
        }
        let (event_tx, mut event_rx) = mpsc::channel(64);
        let config = CursorAdapterConfig {
            protocol: RunnerProtocol::Legacy,
            prewarm: false,
            prewarm_idle_secs: 300,
        };
        let workspace = tempfile::tempdir().unwrap();
        let (adapter, worker) =
            spawn_cursor_adapter(event_tx, workspace.path().to_path_buf(), config);
        let request = |turn: &str, prompt: &str| AgentRequest {
            conversation_id: super::super::ConversationId::new("conv-1"),
            turn_id: super::super::TurnId::new(turn),
            prompt: prompt.to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        adapter.send(request("turn-1", "first")).unwrap();
        wait_for_turn_completion(&mut event_rx).await;
        // The first process is still alive (sleep 1): send the next prompt now.
        adapter.send(request("turn-2", "second")).unwrap();
        let mut errors = Vec::new();
        let mut completed_turn2 = false;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) && !completed_turn2 {
            if let Ok(Some(output)) = timeout(Duration::from_millis(500), event_rx.recv()).await {
                let turn = output.turn_id.as_ref().map(|t| t.as_str().to_owned());
                match output.event {
                    AgentEvent::Error(message) => errors.push(message),
                    AgentEvent::Completed if turn.as_deref() == Some("turn-2") => {
                        completed_turn2 = true;
                    }
                    _ => {}
                }
            }
        }
        assert!(errors.is_empty(), "no busy refusal expected: {errors:?}");
        assert!(completed_turn2, "the queued prompt must run");
        let prompts = std::fs::read_to_string(&log_path).unwrap();
        assert_eq!(
            prompts.lines().collect::<Vec<_>>(),
            vec!["PROMPT first", "PROMPT second"]
        );

        drop(adapter);
        let _ = worker.await;
        unsafe {
            std::env::remove_var("DMUXAI_CURSOR_BIN");
        }
    }

    /// A fake cursor-agent: the first run reports its result, then lingers
    /// (with a child that keeps stdout open) for `linger_secs`; later runs
    /// exit right after their result. Logs `PROMPT`, `LEADER` and `CHILD`.
    #[cfg(unix)]
    fn lingering_cursor_script(dir: &Path, linger_secs: u32) -> (PathBuf, PathBuf) {
        let log_path = dir.join("linger.log");
        let marker = dir.join("first-run-done");
        let script_path = dir.join("cursor-agent");
        let script = format!(
            "#!/bin/sh\n\
             if read -r line; then\n\
                 echo \"PROMPT $line\" >> \"{log}\"\n\
                 echo '{{\"type\":\"assistant\",\"session_id\":\"sess-1\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"OK\"}}]}}}}'\n\
                 echo '{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"OK\",\"session_id\":\"sess-1\"}}'\n\
                 if [ ! -e \"{marker}\" ]; then\n\
                     : > \"{marker}\"\n\
                     echo \"LEADER $$\" >> \"{log}\"\n\
                     sleep {linger} &\n\
                     echo \"CHILD $!\" >> \"{log}\"\n\
                     sleep {linger}\n\
                 fi\n\
             fi\n",
            log = log_path.display(),
            marker = marker.display(),
            linger = linger_secs,
        );
        std::fs::write(&script_path, script).unwrap();
        std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();
        (script_path, log_path)
    }

    #[cfg(unix)]
    fn logged_pids(log_path: &Path, tag: &str) -> Vec<u32> {
        std::fs::read_to_string(log_path)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| line.strip_prefix(tag)?.trim().parse().ok())
            .collect()
    }

    /// Gone or a zombie waiting for its parent.
    #[cfg(unix)]
    fn pid_gone(pid: u32) -> bool {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) => stat
                .rfind(')')
                .and_then(|idx| stat[idx + 1..].split_whitespace().next())
                .is_some_and(|state| state == "Z" || state == "X"),
            Err(_) => true,
        }
    }

    #[cfg(unix)]
    async fn wait_pids_gone(pids: &[u32], within: Duration) -> bool {
        let start = Instant::now();
        while start.elapsed() < within {
            if pids.iter().all(|pid| pid_gone(*pid)) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        pids.iter().all(|pid| pid_gone(*pid))
    }

    #[cfg(unix)]
    fn linger_request(turn: &str, prompt: &str) -> AgentRequest {
        AgentRequest {
            conversation_id: super::super::ConversationId::new("conv-1"),
            turn_id: super::super::TurnId::new(turn),
            prompt: prompt.to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        }
    }

    // Review fix (#82): a cursor-agent that never exits after its result (a
    // child even keeps its stdout open) is stopped after TERMINAL_EXIT_GRACE,
    // its whole group is gone, and the prompt queued behind it then runs.
    #[tokio::test]
    #[cfg(unix)]
    #[allow(clippy::await_holding_lock)]
    async fn lingering_cli_is_stopped_after_grace_and_queued_prompt_runs() {
        let _guard = TEST_CURSOR_MUTEX.lock().await;
        let _env_guard = dmuxai::state_path::test_env_lock();
        let dir = tempfile::tempdir().unwrap();
        let (script_path, log_path) = lingering_cursor_script(dir.path(), 60);
        // SAFETY: TEST_CURSOR_MUTEX is held for the whole test.
        unsafe {
            std::env::set_var("DMUXAI_CURSOR_BIN", &script_path);
        }
        let (event_tx, mut event_rx) = mpsc::channel(64);
        let config = CursorAdapterConfig {
            protocol: RunnerProtocol::Legacy,
            prewarm: false,
            prewarm_idle_secs: 300,
        };
        let workspace = tempfile::tempdir().unwrap();
        let (adapter, worker) =
            spawn_cursor_adapter(event_tx, workspace.path().to_path_buf(), config);
        adapter.send(linger_request("turn-1", "first")).unwrap();
        wait_for_turn_completion(&mut event_rx).await;
        let sent_at = Instant::now();
        adapter.send(linger_request("turn-2", "second")).unwrap();
        let mut errors = Vec::new();
        let mut completed_at = None;
        while sent_at.elapsed() < TERMINAL_EXIT_GRACE + Duration::from_secs(5)
            && completed_at.is_none()
        {
            if let Ok(Some(output)) = timeout(Duration::from_millis(200), event_rx.recv()).await {
                let turn = output.turn_id.as_ref().map(|t| t.as_str().to_owned());
                match output.event {
                    AgentEvent::Error(message) => errors.push(message),
                    AgentEvent::Completed if turn.as_deref() == Some("turn-2") => {
                        completed_at = Some(sent_at.elapsed());
                    }
                    _ => {}
                }
            }
        }
        assert!(errors.is_empty(), "no error expected: {errors:?}");
        let completed_at = completed_at.expect("the queued prompt must run");
        assert!(
            completed_at < TERMINAL_EXIT_GRACE + Duration::from_secs(2),
            "queued prompt waited {completed_at:?}"
        );
        let mut pids = logged_pids(&log_path, "LEADER ");
        pids.extend(logged_pids(&log_path, "CHILD "));
        assert_eq!(pids.len(), 2, "leader and child pids logged");
        assert!(
            wait_pids_gone(&pids, Duration::from_secs(2)).await,
            "the lingering group must be gone: {pids:?}"
        );
        let prompts = std::fs::read_to_string(&log_path).unwrap();
        let prompts: Vec<_> = prompts
            .lines()
            .filter(|l| l.starts_with("PROMPT"))
            .collect();
        assert_eq!(prompts, vec!["PROMPT first", "PROMPT second"]);

        drop(adapter);
        let _ = worker.await;
        unsafe {
            std::env::remove_var("DMUXAI_CURSOR_BIN");
        }
    }

    // Review fix (#82): Cancel while a prompt waits behind a lingering CLI
    // stops that CLI's whole group and drops the queued prompt (Cancelled).
    #[tokio::test]
    #[cfg(unix)]
    #[allow(clippy::await_holding_lock)]
    async fn cancel_while_queued_kills_lingering_cli_and_drops_prompt() {
        let _guard = TEST_CURSOR_MUTEX.lock().await;
        let _env_guard = dmuxai::state_path::test_env_lock();
        let dir = tempfile::tempdir().unwrap();
        let (script_path, log_path) = lingering_cursor_script(dir.path(), 60);
        // SAFETY: TEST_CURSOR_MUTEX is held for the whole test.
        unsafe {
            std::env::set_var("DMUXAI_CURSOR_BIN", &script_path);
        }
        let (event_tx, mut event_rx) = mpsc::channel(64);
        let config = CursorAdapterConfig {
            protocol: RunnerProtocol::Legacy,
            prewarm: false,
            prewarm_idle_secs: 300,
        };
        let workspace = tempfile::tempdir().unwrap();
        let (adapter, worker) =
            spawn_cursor_adapter(event_tx, workspace.path().to_path_buf(), config);
        adapter.send(linger_request("turn-1", "first")).unwrap();
        wait_for_turn_completion(&mut event_rx).await;
        adapter.send(linger_request("turn-2", "second")).unwrap();
        // Let the runtime queue it behind the lingering process.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let cancelled_at = Instant::now();
        adapter.cancel().unwrap();
        let mut cancelled_turn = None;
        while cancelled_at.elapsed() < Duration::from_secs(3) && cancelled_turn.is_none() {
            if let Ok(Some(output)) = timeout(Duration::from_millis(200), event_rx.recv()).await
                && output.event == AgentEvent::Cancelled
            {
                cancelled_turn = output.turn_id.map(|t| t.as_str().to_owned());
            }
        }
        assert_eq!(cancelled_turn.as_deref(), Some("turn-2"));
        assert!(
            cancelled_at.elapsed() < TERMINAL_EXIT_GRACE,
            "cancel must not wait for the grace period"
        );
        let mut pids = logged_pids(&log_path, "LEADER ");
        pids.extend(logged_pids(&log_path, "CHILD "));
        assert_eq!(pids.len(), 2, "leader and child pids logged");
        assert!(
            wait_pids_gone(&pids, Duration::from_secs(2)).await,
            "cancel must stop the lingering group: {pids:?}"
        );
        // The queued prompt never runs, even after the grace period.
        tokio::time::sleep(TERMINAL_EXIT_GRACE + Duration::from_millis(500)).await;
        let prompts = std::fs::read_to_string(&log_path).unwrap();
        let prompts: Vec<_> = prompts
            .lines()
            .filter(|l| l.starts_with("PROMPT"))
            .collect();
        assert_eq!(prompts, vec!["PROMPT first"]);

        drop(adapter);
        let _ = worker.await;
        unsafe {
            std::env::remove_var("DMUXAI_CURSOR_BIN");
        }
    }

    // Review fix (#82): the adapter closing while a prompt is queued reports
    // Cancelled for it instead of dropping it silently.
    #[tokio::test]
    #[cfg(unix)]
    #[allow(clippy::await_holding_lock)]
    async fn adapter_close_while_queued_reports_cancelled() {
        let _guard = TEST_CURSOR_MUTEX.lock().await;
        let _env_guard = dmuxai::state_path::test_env_lock();
        let dir = tempfile::tempdir().unwrap();
        let (script_path, log_path) = lingering_cursor_script(dir.path(), 60);
        // SAFETY: TEST_CURSOR_MUTEX is held for the whole test.
        unsafe {
            std::env::set_var("DMUXAI_CURSOR_BIN", &script_path);
        }
        let (event_tx, mut event_rx) = mpsc::channel(64);
        let config = CursorAdapterConfig {
            protocol: RunnerProtocol::Legacy,
            prewarm: false,
            prewarm_idle_secs: 300,
        };
        let workspace = tempfile::tempdir().unwrap();
        let (adapter, worker) =
            spawn_cursor_adapter(event_tx, workspace.path().to_path_buf(), config);
        adapter.send(linger_request("turn-1", "first")).unwrap();
        wait_for_turn_completion(&mut event_rx).await;
        adapter.send(linger_request("turn-2", "second")).unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        drop(adapter);
        let _ = timeout(Duration::from_secs(3), worker).await;
        let mut cancelled = Vec::new();
        while let Ok(Some(output)) = timeout(Duration::from_millis(200), event_rx.recv()).await {
            if output.event == AgentEvent::Cancelled {
                cancelled.push(output.turn_id.map(|t| t.as_str().to_owned()));
            }
        }
        assert_eq!(cancelled, vec![Some("turn-2".to_owned())]);
        let mut pids = logged_pids(&log_path, "LEADER ");
        pids.extend(logged_pids(&log_path, "CHILD "));
        assert!(
            wait_pids_gone(&pids, Duration::from_secs(2)).await,
            "closing the adapter must stop the lingering group: {pids:?}"
        );
        unsafe {
            std::env::remove_var("DMUXAI_CURSOR_BIN");
        }
    }

    #[tokio::test]
    #[cfg(unix)]
    // TC-806 / FR-806, FR-807: Changing the mode or model before the prompt discards the warm process,
    // and its pid no longer exists afterwards; a fresh one is spawned; /new discards it the same way.
    async fn tc_806_prewarm_discarded_on_arg_change() {
        let fixture = FakeCursorFixture::new().await;
        let (event_tx, mut event_rx) = mpsc::channel(64);
        let config = CursorAdapterConfig {
            protocol: RunnerProtocol::Legacy,
            prewarm: true,
            prewarm_idle_secs: 300,
        };
        let workspace = tempfile::tempdir().unwrap();
        let (adapter, worker) =
            spawn_cursor_adapter(event_tx, workspace.path().to_path_buf(), config);

        // 1. Initial prewarm
        adapter.prewarm().unwrap();
        let spawns = fixture.wait_for_spawns(1, Duration::from_secs(3)).await;
        assert_eq!(spawns.len(), 1);
        let pid1 = spawns[0].pid;
        assert!(fixture.is_pid_alive(pid1));

        // 2. Change model
        adapter.select_model("custom-model".to_owned()).unwrap();
        let event = event_rx.recv().await.unwrap();
        assert_eq!(
            event.event,
            AgentEvent::ModelSelected("custom-model".to_owned())
        );

        assert!(
            fixture
                .wait_for_pid_gone(pid1, Duration::from_secs(3))
                .await,
            "pid1 should be dead after model change"
        );
        let spawns = fixture.wait_for_spawns(2, Duration::from_secs(3)).await;
        assert_eq!(spawns.len(), 2);
        let pid2 = spawns[1].pid;
        assert!(fixture.is_pid_alive(pid2));

        // 3. /new (reset)
        adapter.reset().unwrap();
        assert!(
            fixture
                .wait_for_pid_gone(pid2, Duration::from_secs(3))
                .await,
            "pid2 should be dead after /new reset"
        );
        // Reset never spawns; the next selection trigger does.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(fixture.read_spawns().len(), 2, "reset must not spawn");
        adapter.prewarm().unwrap();
        let spawns = fixture.wait_for_spawns(3, Duration::from_secs(3)).await;
        assert_eq!(spawns.len(), 3);
        let pid3 = spawns[2].pid;
        assert!(fixture.is_pid_alive(pid3));

        // 4. Next prompt runs using the warm process
        let req = AgentRequest {
            conversation_id: super::super::ConversationId::new("conv-1"),
            turn_id: super::super::TurnId::new("turn-1"),
            prompt: "hello".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        adapter.send(req).unwrap();
        wait_for_turn_completion(&mut event_rx).await;

        let prompts = fixture.prompts_received();
        assert_eq!(prompts.len(), 1);
        assert_eq!(
            prompts[0].0, pid3,
            "prompt should run in the warm process spawned after reset"
        );

        drop(adapter);
        let _ = worker.await;
    }

    #[tokio::test]
    #[cfg(unix)]
    // TC-807 / FR-807: reaping a warm process kills its whole process group,
    // including a grandchild that ignores SIGTERM.
    async fn reaping_warm_process_kills_term_ignoring_grandchild() {
        let fixture = FakeCursorFixture::new().await;
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("grandchild.pid");
        let script = dir.path().join("cursor-agent");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\ntrap '' TERM\n(trap '' TERM; exec sleep 300) &\necho $! > \"{}\"\nread -r line\n",
                pid_file.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        // SAFETY: the fixture holds TEST_CURSOR_MUTEX for the whole test.
        unsafe { std::env::set_var("DMUXAI_CURSOR_BIN", &script) };

        let warm = spawn_warm_process(None, None, TurnPolicy::ReadOnly, dir.path()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let grandchild = loop {
            if let Ok(text) = std::fs::read_to_string(&pid_file)
                && let Ok(pid) = text.trim().parse::<u32>()
            {
                break pid;
            }
            assert!(Instant::now() < deadline, "grandchild never started");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        assert!(fixture.is_pid_alive(grandchild));
        reap_warm_process(warm).await;
        assert!(
            fixture
                .wait_for_pid_gone(grandchild, Duration::from_secs(3))
                .await,
            "grandchild must die with the warm process group"
        );
    }

    #[tokio::test]
    #[cfg(unix)]
    // TC-807 / FR-807, NFR-805: No warm spawn when disabled, in headless run, or for graph nodes;
    // idle expiry and quit kill it (pid gone).
    async fn tc_807_prewarm_disabled_and_expiry() {
        let fixture = FakeCursorFixture::new().await;
        let (event_tx, mut event_rx) = mpsc::channel(64);
        let workspace = tempfile::tempdir().unwrap();

        // 1. Headless run config check: default config has prewarm = false
        assert!(
            !CursorAdapterConfig::default().prewarm,
            "prewarm should default to false for headless/isolated use"
        );

        // 2. Disabled config: no warm spawn
        let disabled_config = CursorAdapterConfig {
            protocol: RunnerProtocol::Legacy,
            prewarm: false,
            prewarm_idle_secs: 300,
        };
        let (disabled_adapter, disabled_worker) = spawn_cursor_adapter(
            event_tx.clone(),
            workspace.path().to_path_buf(),
            disabled_config,
        );
        disabled_adapter.prewarm().unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            fixture.read_spawns().len(),
            0,
            "disabled adapter must not prewarm"
        );

        let req = AgentRequest {
            conversation_id: super::super::ConversationId::new("c-dis"),
            turn_id: super::super::TurnId::new("t-dis"),
            prompt: "run disabled".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        disabled_adapter.send(req).unwrap();
        wait_for_turn_completion(&mut event_rx).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            fixture.read_spawns().len(),
            1,
            "turn executed once, no warm process afterwards"
        );
        drop(disabled_adapter);
        let _ = disabled_worker.await;

        // 3. Graph nodes never prewarm
        let enabled_config = CursorAdapterConfig {
            protocol: RunnerProtocol::Legacy,
            prewarm: true,
            prewarm_idle_secs: 1, // short idle expiry for step 4
        };
        let (enabled_adapter, enabled_worker) = spawn_cursor_adapter(
            event_tx.clone(),
            workspace.path().to_path_buf(),
            enabled_config,
        );
        enabled_adapter.prewarm().unwrap();
        let spawns = fixture.wait_for_spawns(2, Duration::from_secs(3)).await;
        let warm_pid = spawns[1].pid;
        assert!(fixture.is_pid_alive(warm_pid));

        let graph_req = AgentRequest {
            conversation_id: super::super::ConversationId::new("c-graph"),
            turn_id: super::super::TurnId::new("t-graph"),
            prompt: "graph node prompt".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        enabled_adapter.send_graph_node(graph_req).unwrap();
        assert!(
            fixture
                .wait_for_pid_gone(warm_pid, Duration::from_secs(3))
                .await,
            "warm process must be reaped on graph node"
        );
        wait_for_turn_completion(&mut event_rx).await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(
            fixture.read_spawns().len(),
            3,
            "graph turn completed without spawning a warm process"
        );

        // 4. Idle expiry: prewarm a process and verify it expires
        enabled_adapter.prewarm().unwrap();
        let spawns = fixture.wait_for_spawns(4, Duration::from_secs(3)).await;
        assert_eq!(spawns.len(), 4);
        let idle_pid = spawns[3].pid;
        assert!(fixture.is_pid_alive(idle_pid));

        tokio::time::sleep(Duration::from_millis(1200)).await;
        enabled_adapter.tick().unwrap();
        assert!(
            fixture
                .wait_for_pid_gone(idle_pid, Duration::from_secs(3))
                .await,
            "idle warm process should be reaped after expiry"
        );

        // 5. Quit / shutdown kills any warm process
        enabled_adapter.prewarm().unwrap();
        let spawns = fixture.wait_for_spawns(5, Duration::from_secs(3)).await;
        assert_eq!(spawns.len(), 5);
        let quit_pid = spawns[4].pid;
        assert!(fixture.is_pid_alive(quit_pid));

        drop(enabled_adapter);
        let _ = enabled_worker.await;
        assert!(
            fixture
                .wait_for_pid_gone(quit_pid, Duration::from_secs(3))
                .await,
            "quit/drop must reap warm process"
        );
    }

    #[tokio::test]
    #[cfg(unix)]
    // TC-808 / FR-806: A warm process that has exited is reaped and the prompt runs in a fresh process.
    async fn tc_808_prewarm_exited_process_is_replaced() {
        const WAIT: Duration = Duration::from_secs(15);
        let fixture = FakeCursorFixture::new().await;
        let (event_tx, mut event_rx) = mpsc::channel(64);
        let config = CursorAdapterConfig {
            protocol: RunnerProtocol::Legacy,
            prewarm: true,
            prewarm_idle_secs: 300,
        };
        let workspace = tempfile::tempdir().unwrap();

        // Create the exit-once marker file so the warm process exits immediately on spawn
        std::fs::write(&fixture.exit_once_marker, b"exit").unwrap();

        let (adapter, worker) =
            spawn_cursor_adapter(event_tx, workspace.path().to_path_buf(), config);
        adapter.prewarm().unwrap();

        let spawns = fixture.wait_for_spawns(1, WAIT).await;
        assert_eq!(spawns.len(), 1);
        let exited_pid = spawns[0].pid;

        assert!(
            fixture.wait_for_pid_gone(exited_pid, WAIT).await,
            "warm process should have exited immediately"
        );

        // Now send prompt. Since the warm process already exited, it is reaped and a fresh process is spawned.
        let req = AgentRequest {
            conversation_id: super::super::ConversationId::new("conv-1"),
            turn_id: super::super::TurnId::new("turn-1"),
            prompt: "fresh prompt".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        adapter.send(req).unwrap();
        wait_for_turn_completion(&mut event_rx).await;

        let spawns = fixture.read_spawns();
        assert!(
            spawns.len() >= 2,
            "exited warm process + at least one fresh process (got {spawns:?})"
        );
        let prompt_pid = fixture.prompts_received()[0].0;
        assert_ne!(
            prompt_pid, exited_pid,
            "prompt did not run on exited warm pid"
        );

        let prompts = fixture.prompts_received();
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0].0, prompt_pid, "fresh process handled the prompt");
        assert_eq!(prompts[0].1, "fresh prompt");

        drop(adapter);
        let _ = worker.await;
    }

    // TC-1300 / FR-1300: Cursor ACP protocol drives a fake ACP agent binary.
    #[cfg(unix)]
    mod fake_acp_agent_tests {
        use super::*;
        use crate::agent::acp::{
            AcpLifecycle, AcpRunnerKind, AcpTurnConfig, new_cancel_flag, run_acp_turn,
        };
        use crate::agent::{ConversationId, TurnId};

        /// Holds the shared cursor test lock and clears the fake env on drop.
        struct FakeEnvGuard(
            #[allow(dead_code)] tokio::sync::MutexGuard<'static, ()>,
            #[allow(dead_code)] std::sync::MutexGuard<'static, ()>,
        );

        impl Drop for FakeEnvGuard {
            fn drop(&mut self) {
                // SAFETY: still holding TEST_CURSOR_MUTEX and test_env_lock.
                unsafe {
                    for key in FAKE_VARS {
                        std::env::remove_var(key);
                    }
                    std::env::remove_var("DMUXAI_CURSOR_BIN");
                }
            }
        }

        async fn lock_env() -> FakeEnvGuard {
            FakeEnvGuard(
                TEST_CURSOR_MUTEX.lock().await,
                dmuxai::state_path::test_env_lock(),
            )
        }
        static BUILD: std::sync::Once = std::sync::Once::new();

        /// Derives the cargo profile directory (e.g. `target/debug`) from the test executable path.
        ///
        /// Supports both Cargo layouts:
        /// - Pre-Cargo 1.100 (old layout): `target/<profile>/deps/<test-exe>`
        /// - Cargo 1.100+ (new layout): `target/<profile>/build/<crate>/<hash>/out/<test-exe>`
        fn resolve_profile_dir(exe: &Path) -> PathBuf {
            // Old layout: exe.parent() is named "deps" -> profile dir = its parent.
            if let Some(deps_dir) = exe.parent()
                && deps_dir.file_name().and_then(|n| n.to_str()) == Some("deps")
                && let Some(profile_dir) = deps_dir.parent()
            {
                return profile_dir.to_path_buf();
            }

            // New layout: exe.parent() is named "out", and exe.parent().parent().parent().parent() is named "build"
            // (i.e. `<profile>/build/<crate>/<hash>/out/<exe>`) -> profile dir = parent of that "build".
            if let Some(out_dir) = exe.parent()
                && out_dir.file_name().and_then(|n| n.to_str()) == Some("out")
                && let Some(build_dir) = out_dir
                    .parent()
                    .and_then(|p| p.parent())
                    .and_then(|p| p.parent())
                && build_dir.file_name().and_then(|n| n.to_str()) == Some("build")
                && let Some(profile_dir) = build_dir.parent()
            {
                return profile_dir.to_path_buf();
            }

            exe.parent().unwrap_or(exe).to_path_buf()
        }

        /// Path to `fake-acp-agent`, building it on first use (needs the
        /// `test-fixtures` feature only for the bin target, not for tests).
        fn fake_acp_agent_bin() -> PathBuf {
            let exe = std::env::current_exe().expect("test exe");
            let dir = resolve_profile_dir(&exe);
            let path = dir.join("fake-acp-agent");
            BUILD.call_once(|| {
                let target_dir = dir.parent().unwrap_or(&dir).to_path_buf();
                let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
                let mut cmd = std::process::Command::new(cargo);
                cmd.args([
                    "build",
                    "--quiet",
                    "--bin",
                    "fake-acp-agent",
                    "--features",
                    "test-fixtures",
                ]);
                if let Some(profile) = dir.file_name().and_then(|n| n.to_str())
                    && profile != "debug"
                {
                    cmd.args(["--profile", profile]);
                }
                cmd.arg("--target-dir")
                    .arg(&target_dir)
                    .current_dir(env!("CARGO_MANIFEST_DIR"));
                let status = cmd.status().expect("spawn cargo build for fake-acp-agent");
                assert!(status.success(), "building fake-acp-agent failed");
            });
            assert!(
                path.is_file(),
                "fake-acp-agent missing at {}",
                path.display()
            );
            path
        }

        const FAKE_VARS: &[&str] = &[
            "FAKE_ACP_AUTH_ERROR",
            "FAKE_ACP_FAST_ONLY",
            "FAKE_ACP_PERMISSION_OUTSIDE",
            "FAKE_ACP_PERMISSION_ID_COLLISION",
            "FAKE_ACP_MODES",
            "FAKE_ACP_MODE_CAPTURE",
            "FAKE_ACP_PROMPT_CAPTURE",
            "FAKE_ACP_MCP_CAPTURE",
            "FAKE_ACP_SETSID_PIDFILE",
            "FAKE_ACP_SLEEP_MS",
            "FAKE_ACP_CANCEL_CAPTURE",
            "FAKE_ACP_CRASH",
        ];

        fn set_fake_env(vars: &[(&str, &std::ffi::OsStr)]) {
            let fake = fake_acp_agent_bin();
            // SAFETY: callers hold TEST_CURSOR_MUTEX (lock_env) for the whole test.
            unsafe {
                for key in FAKE_VARS {
                    std::env::remove_var(key);
                }
                std::env::set_var("DMUXAI_CURSOR_BIN", &fake);
                for (key, value) in vars {
                    std::env::set_var(key, value);
                }
            }
        }

        fn request(policy: TurnPolicy) -> AgentRequest {
            AgentRequest {
                conversation_id: ConversationId::new("conv-acp"),
                turn_id: TurnId::new("turn-acp"),
                prompt: "hello acp".to_owned(),
                resume_session: None,
                image_paths: vec![],
                policy,
                require_file_edits: false,
                system_prompt: None,
                working_directory: None,
            }
        }

        async fn drive(
            policy: TurnPolicy,
            model: Option<&str>,
            workspace: &Path,
        ) -> (Result<Option<String>, AgentError>, Vec<AgentEvent>) {
            let (event_tx, mut event_rx) = mpsc::channel(256);
            let result = run_turn(
                &request(policy),
                model.map(str::to_owned),
                policy,
                workspace,
                &event_tx,
                RunnerProtocol::Acp,
            )
            .await;
            drop(event_tx);
            let mut events = Vec::new();
            while let Some(output) = event_rx.recv().await {
                events.push(output.event);
            }
            (result, events)
        }

        fn live_fake_acp_agent_count() -> usize {
            let Ok(output) = std::process::Command::new("pgrep")
                .args(["-x", "fake-acp-agent"])
                .output()
            else {
                return 0;
            };
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter(|pid| {
                    let stat = std::process::Command::new("ps")
                        .args(["-o", "stat=", "-p", pid.trim()])
                        .output()
                        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
                        .unwrap_or_default();
                    !stat.is_empty() && !stat.starts_with('Z')
                })
                .count()
        }

        // TC-1300 / FR-1300, NFR-1300: Cursor ACP protocol drives a fake ACP agent binary.
        #[tokio::test]
        async fn tc_1300_cursor_acp_turn_with_fake_agent() {
            let _guard = lock_env().await;
            set_fake_env(&[]);
            let workspace = tempfile::tempdir().unwrap();
            let (result, events) = drive(TurnPolicy::Agent, None, workspace.path()).await;
            result.expect("acp turn");
            let text: String = events
                .iter()
                .filter_map(|e| match e {
                    AgentEvent::TextDelta(d) => Some(d.as_str()),
                    _ => None,
                })
                .collect();
            assert!(events.iter().any(|e| matches!(e, AgentEvent::Completed)));
            assert!(text.contains("ACP_OK"), "{text}");
        }

        // TC-2080 / FR-2080: Cursor ACP session/new passes empty mcpServers even when mcp servers configured.
        #[tokio::test]
        async fn tc_2080_cursor_acp_session_new_has_empty_mcp_servers() {
            let _guard = lock_env().await;

            let capture = tempfile::NamedTempFile::new().unwrap();
            std::fs::remove_file(capture.path()).ok();

            set_fake_env(&[("FAKE_ACP_MCP_CAPTURE", capture.path().as_os_str())]);
            let workspace = tempfile::tempdir().unwrap();
            std::fs::write(
                workspace.path().join("dmuxai.toml"),
                "[[mcp.servers]]\nname = \"tc2080-server\"\ncommand = \"echo\"\n",
            )
            .unwrap();
            let (result, events) = drive(TurnPolicy::Agent, None, workspace.path()).await;
            result.expect("acp turn");
            assert!(events.iter().any(|e| matches!(e, AgentEvent::Completed)));

            let captured = std::fs::read_to_string(capture.path()).expect("mcp capture written");
            assert_eq!(captured.trim(), "[]", "captured: {captured}");
        }

        // TC-1412 / FR-1411: fast-only session refused before any prompt; no session/prompt sent.
        #[tokio::test]
        async fn tc_1412_fast_only_refused_without_prompt() {
            let _guard = lock_env().await;
            let capture = tempfile::NamedTempFile::new().unwrap();
            std::fs::remove_file(capture.path()).ok();
            set_fake_env(&[
                ("FAKE_ACP_FAST_ONLY", "1".as_ref()),
                ("FAKE_ACP_PROMPT_CAPTURE", capture.path().as_os_str()),
            ]);
            let workspace = tempfile::tempdir().unwrap();
            let (result, _events) =
                drive(TurnPolicy::Agent, Some("composer-2.5"), workspace.path()).await;
            let err = result.unwrap_err();
            assert!(err.to_string().contains("fast"), "{err}");
            assert!(!capture.path().exists(), "no session/prompt may be sent");
        }

        // TC-1329 / FR-1327: fast-only session exit reaps child process.
        #[tokio::test]
        async fn tc_1329_fast_only_refused_child_reaped() {
            let _guard = lock_env().await;
            set_fake_env(&[("FAKE_ACP_FAST_ONLY", "1".as_ref())]);
            let workspace = tempfile::tempdir().unwrap();
            let (result, _events) =
                drive(TurnPolicy::Agent, Some("composer-2.5"), workspace.path()).await;
            let err = result.unwrap_err();
            assert!(err.to_string().contains("fast"), "{err}");
            let mut alive = live_fake_acp_agent_count();
            for _ in 0..30 {
                if alive == 0 {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                alive = live_fake_acp_agent_count();
            }
            assert_eq!(alive, 0, "fake-acp-agent process should not outlive turn");
        }

        // TC-1331, TC-1420, TC-1421 / FR-1416: denied permission ends Cancelled, not Error.
        #[tokio::test]
        async fn tc_1420_permission_denied_ends_cancelled() {
            let _guard = lock_env().await;
            set_fake_env(&[("FAKE_ACP_PERMISSION_OUTSIDE", "1".as_ref())]);
            let workspace = tempfile::tempdir().unwrap();
            let (result, events) = drive(TurnPolicy::Agent, None, workspace.path()).await;
            result.expect("denied turn is not an error");
            assert!(events.iter().any(|e| matches!(e, AgentEvent::Cancelled)));
            assert!(
                !events
                    .iter()
                    .any(|e| matches!(e, AgentEvent::Error(_) | AgentEvent::Completed))
            );
            assert!(
                events
                    .iter()
                    .any(|e| matches!(e, AgentEvent::Notice(n) if n.contains("denied")))
            );
        }

        // TC-1863 / FR-1863: under ReadOnly policy, a permission request from the agent
        // is denied client-side, notice is emitted, and the turn ends Cancelled.
        // Uses the outside-workspace case under ReadOnly policy.
        #[tokio::test]
        async fn tc_1863_read_only_tool_request_is_denied_with_notice_and_cancel() {
            let _guard = lock_env().await;
            set_fake_env(&[("FAKE_ACP_PERMISSION_OUTSIDE", "1".as_ref())]);
            let workspace = tempfile::tempdir().unwrap();
            let (event_tx, mut event_rx) = mpsc::channel(256);
            let req = request(TurnPolicy::ReadOnly);
            let turn_task = tokio::spawn(async move {
                run_turn(
                    &req,
                    None,
                    TurnPolicy::ReadOnly,
                    workspace.path(),
                    &event_tx,
                    RunnerProtocol::Acp,
                )
                .await
            });

            let mut events = Vec::new();
            let recv_deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < recv_deadline {
                match tokio::time::timeout(Duration::from_millis(500), event_rx.recv()).await {
                    Ok(Some(output)) => events.push(output.event),
                    Ok(None) => break,
                    Err(_) => {}
                }
            }

            let result = tokio::time::timeout(Duration::from_secs(5), turn_task)
                .await
                .expect("worker task timed out")
                .expect("worker task join failed");
            result.expect("denied turn is not an error");

            assert!(
                events.iter().any(|e| matches!(e, AgentEvent::Cancelled)),
                "turn must end Cancelled on denied read-only tool request"
            );
            assert!(
                !events
                    .iter()
                    .any(|e| matches!(e, AgentEvent::Error(_) | AgentEvent::Completed)),
                "denied turn must not complete or error"
            );
            assert!(
                events
                    .iter()
                    .any(|e| matches!(e, AgentEvent::Notice(n) if n.contains("denied"))),
                "AgentEvent::Notice must be emitted mentioning denial"
            );
        }

        // TC-2316 / FR-2316: an agent request with the same id as the pending
        // session/prompt must not end the turn early.
        #[tokio::test]
        async fn tc_2316_permission_request_id_collision_keeps_turn_running() {
            let _guard = lock_env().await;
            set_fake_env(&[("FAKE_ACP_PERMISSION_ID_COLLISION", "1".as_ref())]);
            let workspace = tempfile::tempdir().unwrap();
            let request = request(TurnPolicy::Agent);
            let (event_tx, mut event_rx) = mpsc::channel(256);
            let context = OutputContext::from(&request);
            let program = PathBuf::from(
                cursor_command()
                    .expect("cursor command")
                    .as_std()
                    .get_program()
                    .to_os_string(),
            );
            let args = acp_runner::cursor_acp_argv(None, workspace.path()).expect("cursor argv");
            let outcome = run_acp_turn(
                &program,
                &args,
                workspace.path(),
                &request.prompt,
                None,
                PermissionContext {
                    workspace: workspace.path().to_string_lossy().into_owned(),
                    sensitive_gate_active: false,
                    read_only_fail_closed: false,
                },
                &event_tx,
                Agent::Cursor,
                &context,
                AcpTurnConfig {
                    runner: AcpRunnerKind::Cursor,
                    policy: TurnPolicy::Agent,
                    lifecycle: AcpLifecycle::Managed,
                    requested_model: None,
                    session_config_model: None,
                    reasoning_effort: None,
                    cancel: new_cancel_flag(),
                    error_emitted: None,
                },
            )
            .await
            .expect("collision turn should not exit early");
            drop(event_tx);
            let mut events = Vec::new();
            while let Some(output) = event_rx.recv().await {
                events.push(output.event);
            }
            assert_eq!(outcome.stop_reason.as_deref(), Some("end_turn"));
            let text: String = events
                .iter()
                .filter_map(|e| match e {
                    AgentEvent::TextDelta(d) => Some(d.as_str()),
                    _ => None,
                })
                .collect();
            assert!(text.contains("ACP_OK"), "{text}");
            assert!(events.iter().any(|e| matches!(e, AgentEvent::Completed)));
            assert!(
                !events
                    .iter()
                    .any(|e| matches!(e, AgentEvent::Error(_) | AgentEvent::Cancelled))
            );
        }

        async fn read_only_mode_call(shape: &str) -> String {
            let capture = tempfile::NamedTempFile::new().unwrap();
            set_fake_env(&[
                ("FAKE_ACP_MODES", shape.as_ref()),
                ("FAKE_ACP_MODE_CAPTURE", capture.path().as_os_str()),
            ]);
            let workspace = tempfile::tempdir().unwrap();
            let (result, _) = drive(TurnPolicy::ReadOnly, None, workspace.path()).await;
            result.expect("read-only turn");
            std::fs::read_to_string(capture.path()).unwrap_or_default()
        }

        // TC-1424 / NFR-1410, FR-1413: single mode shape advertisements.
        #[tokio::test]
        async fn tc_1424_read_only_mode_shapes() {
            let _guard = lock_env().await;
            assert_eq!(read_only_mode_call("modes").await, "session/set_mode ask");
            assert_eq!(
                read_only_mode_call("config").await,
                "session/set_config_option plan"
            );
            assert_eq!(read_only_mode_call("none").await, "");
        }

        // TC-1425 / NFR-1410, FR-1413: both modes and configOptions advertised prefers modes.
        #[tokio::test]
        async fn tc_1425_read_only_mode_prefers_modes_when_both_advertised() {
            let _guard = lock_env().await;
            assert_eq!(read_only_mode_call("both").await, "session/set_mode ask");
        }

        // TC-1304 / FR-1304: fake agent non-zero exit surfaces Error event.
        #[tokio::test]
        async fn tc_1304_fake_agent_exit_nonzero_surfaces_error() {
            let _guard = lock_env().await;
            set_fake_env(&[("FAKE_ACP_CRASH", "1".as_ref())]);
            let workspace = tempfile::tempdir().unwrap();
            let (result, events) = tokio::time::timeout(
                Duration::from_secs(5),
                drive(TurnPolicy::Agent, None, workspace.path()),
            )
            .await
            .expect("timed out waiting for fake agent exit");
            assert!(
                result.is_err() || events.iter().any(|e| matches!(e, AgentEvent::Error(_))),
                "result: {result:?}, events: {events:?}"
            );
        }

        // TC-2837 / FR-2836: Cursor managed ACP login failure emits exactly one Auth error with "Cursor" casing.
        #[tokio::test]
        async fn tc_2837_cursor_acp_login_emits_single_auth_error() {
            let _guard = lock_env().await;
            set_fake_env(&[("FAKE_ACP_AUTH_ERROR", "1".as_ref())]);
            let (event_tx, mut event_rx) = mpsc::channel(64);
            let config = CursorAdapterConfig {
                protocol: RunnerProtocol::Acp,
                prewarm: false,
                prewarm_idle_secs: 300,
            };
            let workspace = tempfile::tempdir().unwrap();
            let (adapter, worker) =
                spawn_cursor_adapter(event_tx, workspace.path().to_path_buf(), config);
            adapter.send(linger_request("turn-auth", "hello")).unwrap();

            let mut errors = Vec::new();
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                match timeout(Duration::from_millis(200), event_rx.recv()).await {
                    Ok(Some(output)) => {
                        if let AgentEvent::Error(err) = output.event {
                            errors.push(err);
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(_) => {}
                }
            }
            // Drain briefly to verify no second Error event is emitted by spawn_turn.
            while let Ok(Some(output)) = timeout(Duration::from_millis(100), event_rx.recv()).await
            {
                if let AgentEvent::Error(err) = output.event {
                    errors.push(err);
                }
            }
            drop(adapter);
            let _ = tokio::time::timeout(Duration::from_secs(3), worker)
                .await
                .expect("adapter worker did not finish after drop");

            assert_eq!(
                errors.len(),
                1,
                "expected exactly one AgentEvent::Error, got {errors:?}"
            );
            assert_eq!(errors[0].kind, AgentErrorKind::Auth);
            assert!(
                errors[0]
                    .message
                    .contains("Sign in to the Cursor CLI and retry."),
                "unexpected message: {}",
                errors[0].message
            );
            assert!(
                !errors[0].message.contains("Sign in to the cursor CLI"),
                "runner casing should be 'Cursor': {}",
                errors[0].message
            );
        }

        // TC-1317 / FR-1316, FR-1323: user cancel sends session/cancel before killing child.
        #[tokio::test]
        async fn tc_1317_cancel_sends_session_cancel_observed() {
            let _guard = lock_env().await;
            let cancel_capture = tempfile::NamedTempFile::new().unwrap();
            std::fs::remove_file(cancel_capture.path()).ok();
            set_fake_env(&[
                ("FAKE_ACP_SLEEP_MS", "200".as_ref()),
                ("FAKE_ACP_CANCEL_CAPTURE", cancel_capture.path().as_os_str()),
            ]);
            let (event_tx, mut event_rx) = mpsc::channel(64);
            let config = CursorAdapterConfig {
                protocol: RunnerProtocol::Acp,
                prewarm: false,
                prewarm_idle_secs: 300,
            };
            let workspace = tempfile::tempdir().unwrap();
            let (adapter, worker) =
                spawn_cursor_adapter(event_tx, workspace.path().to_path_buf(), config);
            adapter.send(linger_request("turn-1", "hello")).unwrap();

            // Give the agent a moment to start processing the prompt
            tokio::time::sleep(Duration::from_millis(50)).await;
            adapter.cancel().unwrap();

            let cancelled_at = Instant::now();
            let mut cancelled = false;
            while cancelled_at.elapsed() < Duration::from_secs(3) && !cancelled {
                if let Ok(Some(output)) = timeout(Duration::from_millis(200), event_rx.recv()).await
                    && output.event == AgentEvent::Cancelled
                {
                    cancelled = true;
                }
            }
            assert!(cancelled, "ACP cancel should end the turn as Cancelled");

            drop(adapter);
            let _ = tokio::time::timeout(Duration::from_secs(3), worker)
                .await
                .expect("adapter worker did not finish after drop");
            assert!(
                cancel_capture.path().exists(),
                "session/cancel should have been captured"
            );
        }

        // TC-1303 / FR-1303: fake agent cancel mid-turn yields Cancelled and reaps child process.
        #[tokio::test]
        async fn tc_1303_cancel_mid_turn_yields_cancelled_and_reaps_child() {
            let _guard = lock_env().await;
            set_fake_env(&[("FAKE_ACP_SLEEP_MS", "300".as_ref())]);
            let (event_tx, mut event_rx) = mpsc::channel(64);
            let config = CursorAdapterConfig {
                protocol: RunnerProtocol::Acp,
                prewarm: false,
                prewarm_idle_secs: 300,
            };
            let workspace = tempfile::tempdir().unwrap();
            let (adapter, worker) =
                spawn_cursor_adapter(event_tx, workspace.path().to_path_buf(), config);
            adapter.send(linger_request("turn-1", "hello")).unwrap();

            // Give the agent a moment to start processing the prompt mid-turn
            tokio::time::sleep(Duration::from_millis(50)).await;
            adapter.cancel().unwrap();

            let cancelled_at = Instant::now();
            let mut cancelled = false;
            while cancelled_at.elapsed() < Duration::from_secs(3) && !cancelled {
                if let Ok(Some(output)) = timeout(Duration::from_millis(200), event_rx.recv()).await
                    && output.event == AgentEvent::Cancelled
                {
                    cancelled = true;
                }
            }
            assert!(cancelled, "turn should end Cancelled on mid-turn cancel");

            drop(adapter);
            let _ = tokio::time::timeout(Duration::from_secs(3), worker)
                .await
                .expect("adapter worker did not finish after drop");

            let mut alive = live_fake_acp_agent_count();
            for _ in 0..50 {
                if alive == 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
                alive = live_fake_acp_agent_count();
            }
            assert_eq!(
                alive, 0,
                "fake-acp-agent child process should be gone after cancel"
            );
        }

        // TC-1966 / FR-1966: ACP client uses the shared supervisor::terminate_group;
        // no lingering fake ACP agent process remains after the turn.
        #[tokio::test]
        async fn tc_1966_acp_client_uses_shared_terminate_group() {
            let _guard = lock_env().await;
            set_fake_env(&[]);
            let workspace = tempfile::tempdir().unwrap();
            let (result, events) = drive(TurnPolicy::Agent, None, workspace.path()).await;
            result.expect("acp turn");
            assert!(events.iter().any(|e| matches!(e, AgentEvent::Completed)));

            let mut alive = live_fake_acp_agent_count();
            for _ in 0..50 {
                if alive == 0 {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                alive = live_fake_acp_agent_count();
            }
            assert_eq!(alive, 0, "fake-acp-agent process should not outlive turn");
        }

        // TC-2273 / FR-2271: user cancel stops setsid descendants that left the
        // ACP agent's process group before the agent exits gracefully.
        #[cfg(target_os = "linux")]
        #[tokio::test]
        async fn tc_2273_acp_cancel_stops_setsid_descendants() {
            let _guard = lock_env().await;
            let dir = tempfile::tempdir().unwrap();
            let pidfile = dir.path().join("setsid.pid");
            set_fake_env(&[("FAKE_ACP_SETSID_PIDFILE", pidfile.as_os_str())]);

            let (event_tx, mut event_rx) = mpsc::channel(64);
            let config = CursorAdapterConfig {
                protocol: RunnerProtocol::Acp,
                prewarm: false,
                prewarm_idle_secs: 300,
            };
            let workspace = tempfile::tempdir().unwrap();
            let (adapter, worker) =
                spawn_cursor_adapter(event_tx, workspace.path().to_path_buf(), config);
            adapter.send(linger_request("turn-1", "hello")).unwrap();

            let started = Instant::now();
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

            adapter.cancel().unwrap();
            let cancelled_at = Instant::now();
            let mut cancelled = false;
            while cancelled_at.elapsed() < Duration::from_secs(3) && !cancelled {
                if let Ok(Some(output)) = timeout(Duration::from_millis(200), event_rx.recv()).await
                    && output.event == AgentEvent::Cancelled
                {
                    cancelled = true;
                }
            }
            assert!(cancelled, "ACP cancel should end the turn as Cancelled");

            if !wait_pids_gone(&[setsid_pid], Duration::from_secs(3)).await {
                dmuxai::process::supervisor::signal_group(
                    setsid_pid,
                    dmuxai::process::supervisor::GroupSignal::Kill,
                );
                panic!("setsid shell {setsid_pid} survived ACP cancel");
            }

            drop(adapter);
            let _ = worker.await;
        }

        #[test]
        fn tc_resolve_profile_dir_both_layouts() {
            let old_debug = Path::new("/workspace/target/debug/deps/dmuxai-test");
            assert_eq!(
                resolve_profile_dir(old_debug),
                Path::new("/workspace/target/debug")
            );

            let old_release = Path::new("/workspace/target/release/deps/dmuxai-test");
            assert_eq!(
                resolve_profile_dir(old_release),
                Path::new("/workspace/target/release")
            );

            let new_debug =
                Path::new("/workspace/target/debug/build/dmuxai/d14bfbdcededc16f/out/dmuxai-test");
            assert_eq!(
                resolve_profile_dir(new_debug),
                Path::new("/workspace/target/debug")
            );

            let new_release = Path::new(
                "/workspace/target/release/build/dmuxai/d14bfbdcededc16f/out/dmuxai-test",
            );
            assert_eq!(
                resolve_profile_dir(new_release),
                Path::new("/workspace/target/release")
            );

            // A directory named `build` or `deps` appearing above `target` must still resolve
            // to the right profile dir.
            let build_above_target_old = Path::new("/build/ws/target/debug/deps/x");
            assert_eq!(
                resolve_profile_dir(build_above_target_old),
                Path::new("/build/ws/target/debug")
            );

            let deps_above_target_new =
                Path::new("/home/u/deps/ws/target/debug/build/dmuxai/abc/out/x");
            assert_eq!(
                resolve_profile_dir(deps_above_target_new),
                Path::new("/home/u/deps/ws/target/debug")
            );

            let build_above_target_new = Path::new("/build/ws/target/debug/build/dmuxai/abc/out/x");
            assert_eq!(
                resolve_profile_dir(build_above_target_new),
                Path::new("/build/ws/target/debug")
            );

            let deps_above_target_old = Path::new("/home/u/deps/ws/target/debug/deps/x");
            assert_eq!(
                resolve_profile_dir(deps_above_target_old),
                Path::new("/home/u/deps/ws/target/debug")
            );

            let non_target_root = Path::new("/tmp/ct/debug/build/dmuxai/abc/out/x");
            assert_eq!(
                resolve_profile_dir(non_target_root),
                Path::new("/tmp/ct/debug")
            );

            let target_triple_layout =
                Path::new("/w/target/x86_64-unknown-linux-gnu/debug/build/dmuxai/abc/out/x");
            assert_eq!(
                resolve_profile_dir(target_triple_layout),
                Path::new("/w/target/x86_64-unknown-linux-gnu/debug")
            );

            let custom_profile = Path::new("/w/target/ci/deps/x");
            assert_eq!(
                resolve_profile_dir(custom_profile),
                Path::new("/w/target/ci")
            );

            let non_matching = Path::new("/opt/bin/test");
            assert_eq!(resolve_profile_dir(non_matching), Path::new("/opt/bin"));

            // Never panic on root or empty path in fallback
            let _ = resolve_profile_dir(Path::new("/"));
            let _ = resolve_profile_dir(Path::new(""));
        }
    }

    // TC-1308 / FR-1305: protocol=legacy with fake legacy cursor spawns without acp in argv.
    #[tokio::test]
    #[cfg(unix)]
    async fn tc_1308_legacy_protocol_argv_has_no_acp() {
        let fixture = FakeCursorFixture::new().await;
        let (event_tx, mut event_rx) = mpsc::channel(64);
        let config = CursorAdapterConfig {
            protocol: RunnerProtocol::Legacy,
            prewarm: false,
            prewarm_idle_secs: 300,
        };
        let workspace = tempfile::tempdir().unwrap();
        let (adapter, worker) =
            spawn_cursor_adapter(event_tx, workspace.path().to_path_buf(), config);

        let req = AgentRequest {
            conversation_id: super::super::ConversationId::new("conv-tc-1308"),
            turn_id: super::super::TurnId::new("turn-tc-1308"),
            prompt: "hello from legacy test".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        adapter.send(req).unwrap();
        wait_for_turn_completion(&mut event_rx).await;

        let spawns = fixture.read_spawns();
        assert!(!spawns.is_empty(), "cursor process should have spawned");
        for spawn in &spawns {
            assert!(
                !spawn.argv.iter().any(|arg| arg == "acp"),
                "legacy cursor argv must not contain 'acp': {:?}",
                spawn.argv
            );
        }

        drop(adapter);
        let _ = timeout(Duration::from_secs(5), worker).await;
    }

    #[tokio::test]
    #[cfg(unix)]
    #[allow(clippy::await_holding_lock)]
    async fn tc_1965_cursor_legacy_uses_supervisor_and_registers_group() {
        let _guard = TEST_CURSOR_MUTEX.lock().await;
        let _env_guard = dmuxai::state_path::test_env_lock();

        // Basic turn with a lingering CLI so the group stays alive while checked.
        {
            let dir = tempfile::tempdir().unwrap();
            let (script_path, log_path) = lingering_cursor_script(dir.path(), 60);
            unsafe {
                std::env::set_var("DMUXAI_CURSOR_BIN", &script_path);
            }
            let (event_tx, mut event_rx) = mpsc::channel(64);
            let config = CursorAdapterConfig {
                protocol: RunnerProtocol::Legacy,
                prewarm: false,
                prewarm_idle_secs: 300,
            };
            let workspace = tempfile::tempdir().unwrap();
            let (adapter, worker) =
                spawn_cursor_adapter(event_tx, workspace.path().to_path_buf(), config);
            adapter.send(linger_request("turn-1", "first")).unwrap();

            // Wait for the leader pid to be logged.
            let mut leader_pid = None;
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(5) && leader_pid.is_none() {
                let pids = logged_pids(&log_path, "LEADER ");
                if !pids.is_empty() {
                    leader_pid = Some(pids[0]);
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let leader_pid = leader_pid.expect("leader pid should be logged");

            let mut registered = false;
            for _ in 0..100 {
                if dmuxai::process::supervisor::live_groups().contains(&leader_pid) {
                    registered = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert!(registered, "cursor group should be registered during turn");

            // Wait for turn completion (grace stops the lingering group).
            let sent_at = Instant::now();
            let mut completed = false;
            while sent_at.elapsed() < TERMINAL_EXIT_GRACE + Duration::from_secs(5) && !completed {
                if let Ok(Some(output)) = timeout(Duration::from_millis(200), event_rx.recv()).await
                    && matches!(output.event, AgentEvent::Completed)
                {
                    completed = true;
                }
            }
            assert!(completed, "turn should complete");
            drop(adapter);
            let _ = worker.await;
            unsafe {
                std::env::remove_var("DMUXAI_CURSOR_BIN");
            }
        }

        // Warm-adopted turn.
        {
            let dir = tempfile::tempdir().unwrap();
            let (script_path, log_path) = lingering_cursor_script(dir.path(), 60);
            unsafe {
                std::env::set_var("DMUXAI_CURSOR_BIN", &script_path);
            }
            let (event_tx, mut event_rx) = mpsc::channel(64);
            let config = CursorAdapterConfig {
                protocol: RunnerProtocol::Legacy,
                prewarm: true,
                prewarm_idle_secs: 300,
            };
            let workspace = tempfile::tempdir().unwrap();
            let (adapter, worker) =
                spawn_cursor_adapter(event_tx, workspace.path().to_path_buf(), config);

            adapter.prewarm().unwrap();
            // Wait for warm spawn.
            tokio::time::sleep(Duration::from_millis(200)).await;

            adapter.send(linger_request("turn-1", "first")).unwrap();

            let mut leader_pid = None;
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(5) && leader_pid.is_none() {
                let pids = logged_pids(&log_path, "LEADER ");
                if !pids.is_empty() {
                    leader_pid = Some(pids[0]);
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let leader_pid = leader_pid.expect("leader pid should be logged");

            let mut registered = false;
            for _ in 0..100 {
                if dmuxai::process::supervisor::live_groups().contains(&leader_pid) {
                    registered = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert!(
                registered,
                "warm-adopted cursor group should be registered during turn"
            );

            let sent_at = Instant::now();
            let mut completed = false;
            while sent_at.elapsed() < TERMINAL_EXIT_GRACE + Duration::from_secs(5) && !completed {
                if let Ok(Some(output)) = timeout(Duration::from_millis(200), event_rx.recv()).await
                    && matches!(output.event, AgentEvent::Completed)
                {
                    completed = true;
                }
            }
            assert!(completed, "turn should complete");
            drop(adapter);
            let _ = worker.await;
            unsafe {
                std::env::remove_var("DMUXAI_CURSOR_BIN");
            }
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(unix)]
    #[allow(clippy::await_holding_lock)]
    async fn tc_1965_cursor_eof_before_exit_is_not_killed() {
        use std::os::unix::fs::PermissionsExt;

        let _guard = TEST_CURSOR_MUTEX.lock().await;
        let _env_guard = dmuxai::state_path::test_env_lock();

        let dir = tempfile::tempdir().unwrap();
        let script_path = dir.path().join("cursor-agent");
        let script = "#!/bin/sh\nread -r line\necho '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"OK\",\"session_id\":\"sess-1\"}'\nexec 1>&-\nsleep 0.3\n";
        std::fs::write(&script_path, script).unwrap();
        std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();

        unsafe {
            std::env::set_var("DMUXAI_CURSOR_BIN", &script_path);
        }

        let request = AgentRequest {
            conversation_id: super::super::ConversationId::new("conv-eof"),
            turn_id: super::super::TurnId::new("turn-eof"),
            prompt: "hello".to_owned(),
            resume_session: None,
            image_paths: vec![],
            policy: TurnPolicy::Agent,
            require_file_edits: false,
            system_prompt: None,
            working_directory: None,
        };
        let (event_tx, mut event_rx) = mpsc::channel(64);
        let cwd = dir.path().to_path_buf();

        let result = run_turn(
            &request,
            None,
            TurnPolicy::Agent,
            &cwd,
            &event_tx,
            RunnerProtocol::Legacy,
        )
        .await;

        assert!(result.is_ok(), "turn should succeed: {result:?}");

        let mut events = Vec::new();
        while let Ok(out) = event_rx.try_recv() {
            events.push(out.event);
        }
        assert!(
            !events.iter().any(|e| matches!(e, AgentEvent::Error(_))),
            "no error event expected: {events:?}"
        );
        assert!(
            events.iter().any(|e| matches!(e, AgentEvent::Completed)),
            "completed event expected: {events:?}"
        );

        unsafe {
            std::env::remove_var("DMUXAI_CURSOR_BIN");
        }
    }
}
