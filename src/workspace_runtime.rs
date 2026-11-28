//! One workspace's runtime; a later change opens several.

use std::{
    collections::HashMap,
    error::Error,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use dmuxai::conversation::ConversationEngine;
use dmuxai::settings::DmuxSettings;
use dmuxai::todo::TodoStore;
use dmuxai::web::commands::DashboardCommand;
use dmuxai::web::directory::{
    CloseRequest, DirectoryError, OpenError, OpenRequest, WorkspaceDirectory, WorkspaceEntry,
};
use dmuxai::web::{DashboardHub, DashboardServices, SnapshotSource};
use tokio::sync::mpsc::Receiver;

use crate::app::App;
use crate::cli;
use crate::open_todo_store;

/// Opens an interactive workspace app, setting up its conversation engine and repository state directory.
///
/// One workspace's runtime; a later change opens several.
pub(crate) fn open_workspace_app(
    workspace_root: &Path,
    settings: &DmuxSettings,
) -> Result<(App, Option<String>), Box<dyn Error>> {
    let (db_path, migration_notice) = dmuxai::state_path::prepare_repo_db(workspace_root)?;
    let engine = ConversationEngine::open(&db_path, workspace_root)?;
    let mut app = App::new_interactive(engine, workspace_root.to_path_buf(), settings.clone())?;
    app.set_state_repos_dir(
        dmuxai::state_path::state_base()
            .ok()
            .map(|b| b.join("repos")),
    );
    Ok((app, migration_notice))
}

/// The web services and resources constructed for a workspace dashboard.
///
/// One workspace's runtime; a later change opens several.
pub(crate) struct WebWorkspaceParts {
    pub hub: DashboardHub,
    pub services: DashboardServices,
    pub todos: Option<(
        Arc<TodoStore>,
        tokio::sync::mpsc::Receiver<DashboardCommand>,
    )>,
    pub doc_changes: dmuxai::docs::changes::ChangeLog,
    pub open_tickets: Arc<std::sync::Mutex<dmuxai::web::OpenTickets>>,
    pub notices: Vec<String>,
}

/// Builds dashboard services, the hub, and associated resources for a workspace.
///
/// One workspace's runtime; a later change opens several.
pub(crate) fn build_web_workspace(
    app: &App,
    workspace_root: &Path,
    settings: &DmuxSettings,
    token: &str,
) -> WebWorkspaceParts {
    let mut notices = Vec::new();
    let workspace = dmuxai::workspace::normalize_workspace_path(workspace_root)
        .unwrap_or_else(|_| workspace_root.display().to_string());

    let (todos_pair, receiver) = match open_todo_store(workspace_root) {
        Ok(store) => {
            store.set_jira_base_url(settings.todo_jira_base_url.clone());
            let (sender, receiver) = tokio::sync::mpsc::channel::<DashboardCommand>(16);
            (Some((store, sender)), Some(receiver))
        }
        Err(error) => {
            notices.push(format!("to-do board unavailable: {error}"));
            (None, None)
        }
    };
    let ws = dmuxai::docs::confine::Workspace::new(workspace_root).ok();
    let doc_changes = dmuxai::docs::changes::ChangeLog::default();
    let open_tickets = Arc::new(std::sync::Mutex::new(dmuxai::web::OpenTickets::new()));
    let docs = ws.map(|workspace| {
        let soffice = dmuxai::docs::office::find_soffice();
        Arc::new(dmuxai::web::docs_api::DocsService::new(
            workspace,
            false, // read_only
            doc_changes.clone(),
            soffice,
            open_tickets.clone(),
            token.to_string(),
        ))
    });

    let jira = settings.jira.clone().map(|jira| {
        Arc::new(dmuxai::jira::JiraService::new(Some(
            dmuxai::jira::JiraClient::new(jira),
        )))
    });
    let services = DashboardServices {
        todos: todos_pair.as_ref().map(|(store, _)| store.clone()),
        commands: todos_pair.as_ref().map(|(_, sender)| sender.clone()),
        mcp: Some(app.mcp_registry()),
        web_attached: true,
        memory: DmuxSettings::load(workspace_root)
            .memory
            .as_ref()
            .map(|config| dmuxai::memory::MemoryHandle::from_config(config, workspace_root)),
        jira,
        events_path: Some(dmuxai::events::events_path(workspace_root)),
        docs,
        trust_env: None,
        board_base: None,
    };

    let sink = cli::build_event_sink(workspace_root, settings);
    let hub = DashboardHub::new(SnapshotSource::App, workspace).with_events(sink);
    hub.set_jira_base_url(settings.todo_jira_base_url.clone());

    let todos = match (todos_pair, receiver) {
        (Some((store, _)), Some(rx)) => Some((store, rx)),
        _ => None,
    };

    WebWorkspaceParts {
        hub,
        services,
        todos,
        doc_changes,
        open_tickets,
        notices,
    }
}

/// Attaches web workspace components (hub, doc changes, open tickets, base URL, and services) to the app.
///
/// One workspace's runtime; a later change opens several.
pub(crate) fn attach_web_workspace(
    app: &mut App,
    parts_hub: DashboardHub,
    doc_changes: dmuxai::docs::changes::ChangeLog,
    open_tickets: Arc<std::sync::Mutex<dmuxai::web::OpenTickets>>,
    todos: Option<(Arc<TodoStore>, Receiver<DashboardCommand>)>,
    base_url: String,
) {
    app.attach_dashboard(parts_hub);
    app.attach_doc_changes(doc_changes);
    app.attach_open_tickets(open_tickets);
    app.set_dashboard_base_url(base_url);
    if let Some((store, receiver)) = todos {
        app.attach_dashboard_services(store, receiver);
    }
}

/// Shared dashboard state passed to a headless host so it can open folders
/// in-process without re-executing `dmuxai`.
pub(crate) struct HostContext {
    pub directory: Arc<WorkspaceDirectory>,
    pub token: String,
    pub base_url: String,
    pub opener_rx: Option<tokio::sync::mpsc::Receiver<OpenRequest>>,
    pub closer_rx: Option<tokio::sync::mpsc::Receiver<CloseRequest>>,
}

/// The apps and result returned when a headless host ends.
pub(crate) struct HostOutcome {
    /// The app hosting the initial workspace ("default").
    pub primary: Option<App>,
    /// Apps opened later through the dashboard.
    pub others: Vec<App>,
    /// The primary app's result, or `Ok(())` when ended by a signal.
    pub result: std::io::Result<()>,
}

/// Runs a headless host for one or more Apps.
///
/// The first app always hosts the "default" workspace. When a [`HostContext`]
/// is supplied, dashboard switch requests are served by spawning additional
/// apps in this same local set and task loop.
pub(crate) async fn run_headless_host(
    mut app: App,
    mut ctx: Option<HostContext>,
    mut shutdown: Option<&mut crate::ShutdownSignals>,
) -> HostOutcome {
    let mut tasks = tokio::task::JoinSet::new();
    let mut stop_flags: HashMap<String, Arc<AtomicBool>> = HashMap::new();
    let mut closing: HashMap<String, tokio::sync::oneshot::Sender<Result<(), OpenError>>> =
        HashMap::new();
    let mut next_id = 2u32;
    let mut rx = match ctx.as_mut() {
        Some(ctx) => Some(match ctx.opener_rx.take() {
            Some(rx) => rx,
            None => {
                let (tx, rx) = tokio::sync::mpsc::channel::<OpenRequest>(4);
                ctx.directory.set_opener(tx);
                rx
            }
        }),
        None => None,
    };
    let mut close_rx = match ctx.as_mut() {
        Some(ctx) => Some(match ctx.closer_rx.take() {
            Some(rx) => rx,
            None => {
                let (tx, rx) = tokio::sync::mpsc::channel::<CloseRequest>(4);
                ctx.directory.set_closer(tx);
                rx
            }
        }),
        None => None,
    };

    let stop = app.stop_handle();
    stop_flags.insert("default".to_owned(), stop);
    tasks.spawn_local(async move {
        let backend = ratatui::backend::CrosstermBackend::new(std::io::sink());
        let mut terminal = ratatui::Terminal::with_options(
            backend,
            ratatui::TerminalOptions {
                viewport: ratatui::Viewport::Fixed(ratatui::layout::Rect::new(0, 0, 120, 40)),
            },
        )?;
        let result = app.run(&mut terminal).await;
        Ok::<_, std::io::Error>(("default".to_owned(), app, result))
    });

    let mut collected: Vec<(String, App, std::io::Result<()>)> = Vec::new();
    let mut join_error: Option<std::io::Error> = None;
    let mut host_ended = false;

    while !host_ended {
        tokio::select! {
            joined = tasks.join_next() => {
                match joined {
                    Some(Ok(Ok((id, mut app, result)))) => {
                        if let Some(reply) = closing.remove(&id) {
                            app.shutdown().await;
                            if let Some(ctx) = ctx.as_ref() {
                                let _ = ctx.directory.remove(&id);
                                sync_user_workspaces_list(&ctx.directory);
                            }
                            stop_flags.remove(&id);
                            let _ = reply.send(Ok(()));
                        } else {
                            collected.push((id, app, result));
                            host_ended = true;
                        }
                    }
                    Some(Ok(Err(error))) => {
                        join_error = Some(error);
                        host_ended = true;
                    }
                    Some(Err(error)) => {
                        join_error = Some(std::io::Error::other(error));
                        host_ended = true;
                    }
                    None => host_ended = true,
                }
            }
            _ = async {
                match shutdown.as_deref_mut() {
                    Some(signals) => signals.recv().await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                host_ended = true;
            }
            received = async {
                match rx.as_mut() {
                    Some(receiver) => receiver.recv().await,
                    None => std::future::pending::<Option<OpenRequest>>().await,
                }
            } => {
                match received {
                    Some(OpenRequest { path, reply }) => {
                        let Some(ctx) = ctx.as_ref() else {
                            continue;
                        };
                        match open_hosted_workspace(ctx, path, &mut next_id).await {
                            Ok((mut new_app, entry)) => {
                                let id = entry.id.clone();
                                let stop = new_app.stop_handle();
                                stop_flags.insert(id.clone(), stop);
                                tasks.spawn_local(async move {
                                    let backend =
                                        ratatui::backend::CrosstermBackend::new(std::io::sink());
                                    let mut terminal = ratatui::Terminal::with_options(
                                        backend,
                                        ratatui::TerminalOptions {
                                            viewport: ratatui::Viewport::Fixed(
                                                ratatui::layout::Rect::new(0, 0, 120, 40),
                                            ),
                                        },
                                    )?;
                                    let result = new_app.run(&mut terminal).await;
                                    Ok::<_, std::io::Error>((id, new_app, result))
                                });
                                let _ = reply.send(Ok(entry));
                            }
                            Err(error) => {
                                let _ = reply.send(Err(error));
                            }
                        }
                    }
                    None => {
                        rx = None;
                    }
                }
            }
            received_close = async {
                match close_rx.as_mut() {
                    Some(receiver) => receiver.recv().await,
                    None => std::future::pending::<Option<CloseRequest>>().await,
                }
            } => {
                match received_close {
                    Some(CloseRequest { id, reply }) => {
                        if id == "default" {
                            let _ = reply.send(Err(OpenError::new(
                                409,
                                "the first folder closes with Quit",
                            )));
                        } else if let Some(stop) = stop_flags.get(&id) {
                            closing.insert(id, reply);
                            stop.store(true, Ordering::Relaxed);
                        } else {
                            let _ = reply.send(Err(OpenError::new(404, "no such open folder")));
                        }
                    }
                    None => {
                        close_rx = None;
                    }
                }
            }
        }
    }

    for (_, reply) in closing.drain() {
        let _ = reply.send(Err(OpenError::new(503, "dmuxai is shutting down")));
    }

    for stop in stop_flags.values() {
        stop.store(true, Ordering::Relaxed);
    }

    let remaining = async {
        while let Some(joined) = tasks.join_next().await {
            match joined {
                Ok(Ok(item)) => collected.push(item),
                Ok(Err(error)) => join_error = Some(error),
                Err(error) => join_error = Some(std::io::Error::other(error)),
            }
        }
    };
    if tokio::time::timeout(std::time::Duration::from_secs(5), remaining)
        .await
        .is_err()
    {
        tasks.abort_all();
    }

    let mut primary = None;
    let mut others = Vec::new();
    let mut primary_result = None;
    for (id, app, result) in collected {
        if id == "default" {
            primary = Some(app);
            primary_result = Some(result);
        } else {
            others.push(app);
        }
    }
    let result = match primary_result {
        Some(result) => result,
        None => match join_error {
            Some(error) => Err(error),
            None => Ok(()),
        },
    };
    HostOutcome {
        primary,
        others,
        result,
    }
}

/// Opens a workspace inside an existing headless dashboard host.
///
/// The dashboard directory already focuses folders that are open; this
/// function closes the remaining race and performs the validation, app
/// creation, and registration needed to serve a new folder.
async fn open_hosted_workspace(
    ctx: &HostContext,
    path: PathBuf,
    next_id: &mut u32,
) -> Result<(App, Arc<WorkspaceEntry>), OpenError> {
    let key = dmuxai::workspace::normalize_workspace_path(&path)
        .unwrap_or_else(|_| path.display().to_string());
    if ctx.directory.find_by_path(&key).is_some() {
        return Err(OpenError::new(409, "folder is already open"));
    }
    let max_workspaces = ctx.directory.max_workspaces();
    if ctx.directory.len() >= max_workspaces {
        return Err(OpenError::with_code(
            409,
            "full",
            format!("too many open folders (max {max_workspaces}); close one first"),
        ));
    }
    if let Err(error) = dmuxai::workspace::ensure_directory_writable(&path) {
        return Err(OpenError::new(400, error.to_string()));
    }

    let settings = DmuxSettings::load(&path);
    if settings.workspace_defines_custom_agents {
        return Err(OpenError::with_code(
            422,
            "custom_agents_not_supported",
            "Custom agents from this folder's dmuxai.toml cannot be hosted in a shared dashboard; start a separate dashboard to use them.",
        ));
    }
    let restricted = folder_is_restricted(&settings);
    let (mut app, migration_notice) = open_workspace_app(&path, &settings)
        .map_err(|error| OpenError::new(500, error.to_string()))?;
    for warning in &settings.config_warnings {
        app.push_startup_notice(warning.clone());
    }
    if let Some(notice) = migration_notice {
        app.push_startup_notice(notice);
    }
    app.set_headless(true);

    let mut parts = build_web_workspace(&app, &path, &settings, &ctx.token);
    for notice in parts.notices.drain(..) {
        app.push_startup_notice(notice);
    }
    if let Some(first) = ctx.directory.get("default")
        && let Some(config) = first.hub.switch_config()
    {
        parts.hub.set_switch_config(config);
    }

    let storage_path = std::fs::canonicalize(&path)
        .unwrap_or_else(|_| path.clone())
        .to_string_lossy()
        .into_owned();

    let id = format!("w{next_id}");
    *next_id += 1;
    let entry = ctx
        .directory
        .insert(WorkspaceEntry {
            id,
            path: storage_path.clone(),
            hub: parts.hub.clone(),
            services: parts.services,
            restricted,
        })
        .map_err(|error| {
            let status = match error {
                DirectoryError::Full | DirectoryError::Duplicate => 409,
                _ => 500,
            };
            if error == DirectoryError::Full {
                OpenError::with_code(
                    status,
                    "full",
                    format!("too many open folders (max {max_workspaces}); close one first"),
                )
            } else {
                OpenError::new(status, error.to_string())
            }
        })?;

    attach_web_workspace(
        &mut app,
        parts.hub,
        parts.doc_changes,
        parts.open_tickets,
        parts.todos,
        ctx.base_url.clone(),
    );
    app.push_local_notice(format!("Opened {storage_path} in this dashboard."));
    sync_user_workspaces_list(&ctx.directory);
    let _ = dmuxai::workspace::record_recent_workspace(&path);
    dmuxai::state_path::warn_write_workspace_metadata(&path);
    Ok((app, entry))
}

fn sync_user_workspaces_list(directory: &WorkspaceDirectory) {
    let refs: Vec<dmuxai::web::discovery::UserWorkspaceRef> = directory
        .entries()
        .into_iter()
        .map(|entry| dmuxai::web::discovery::UserWorkspaceRef {
            id: entry.id.clone(),
            path: entry.path.clone(),
        })
        .collect();
    let _ = dmuxai::web::discovery::sync_user_discovery_workspaces(&refs);
}

fn folder_is_restricted(settings: &DmuxSettings) -> bool {
    matches!(
        settings.workspace_trust,
        dmuxai::workspace_trust::WorkspaceTrustStatus::Untrusted { .. }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tc_2312_unknown_folder_with_config_is_restricted() {
        let tmp = tempfile::tempdir().unwrap();
        let env = dmuxai::runtime_env::RuntimeEnv {
            dmuxai_state_dir: Some(tmp.path().join("state")),
            ..Default::default()
        };

        let with_config = tmp.path().join("with-config");
        std::fs::create_dir_all(&with_config).unwrap();
        let content = "[notify]\ncommand = [\"true\"]\n";
        std::fs::write(with_config.join("dmuxai.toml"), content).unwrap();

        let untrusted = DmuxSettings::load_with_env(&with_config, &env);
        assert!(folder_is_restricted(&untrusted));

        let mut store = dmuxai::workspace_trust::TrustStore::load(&env);
        store.trust(
            &with_config,
            &dmuxai::workspace_trust::content_hash(content.as_bytes()),
        );
        store.save().unwrap();

        let trusted = DmuxSettings::load_with_env(&with_config, &env);
        assert!(!folder_is_restricted(&trusted));

        let safe = tmp.path().join("safe");
        std::fs::create_dir_all(&safe).unwrap();
        std::fs::write(safe.join("dmuxai.toml"), "[ui]\ntheme = \"dark\"\n").unwrap();
        assert!(!folder_is_restricted(&DmuxSettings::load_with_env(
            &safe, &env
        )));

        let without_config = tmp.path().join("without-config");
        std::fs::create_dir_all(&without_config).unwrap();
        assert!(!folder_is_restricted(&DmuxSettings::load_with_env(
            &without_config,
            &env
        )));
    }
}
