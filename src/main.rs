mod agent;
mod app;
mod cli;
mod graph_defer;
mod input_command;
mod internal_turn;
mod progress;
mod todo_link;
mod workspace_runtime;

use std::{
    error::Error,
    io::{self, IsTerminal, Stdout, Write},
    net::{IpAddr, Ipv4Addr},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use app::App;
use crossterm::{
    event::{DisableMouseCapture, EnableMouseCapture},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use dmuxai::settings::{DefaultUiMode, DmuxSettings};
use dmuxai::todo::TodoStore;
use dmuxai::web::reuse::AttachOutcome;
use dmuxai::web::{
    DEFAULT_PORT, DashboardHub, DashboardServer, DashboardServices, FileGraphSource, ServerConfig,
    SnapshotSource, check_bind, generate_token, start_server,
};
use dmuxai::workspace_trust::escape_control;
use ratatui::{Terminal, backend::CrosstermBackend};
#[cfg(unix)]
use tokio::signal::unix::SignalKind;

type DmuxTerminal = Terminal<CrosstermBackend<Stdout>>;

/// CLI options for the dashboard server (FR-520, FR-521, FR-524, FR-2971).
#[derive(Debug, Clone, PartialEq, Eq)]
struct WebOptions {
    port: u16,
    port_explicit: bool,
    bind: IpAddr,
    allow_remote: bool,
    bind_explicit: bool,
    new: bool,
}

impl Default for WebOptions {
    fn default() -> Self {
        Self {
            port: DEFAULT_PORT,
            port_explicit: false,
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            allow_remote: false,
            bind_explicit: false,
            new: false,
        }
    }
}

impl WebOptions {
    fn has_explicit_web_flags(&self) -> bool {
        self.new || self.port_explicit || self.bind_explicit || self.allow_remote
    }
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, PartialEq, Eq)]
enum CliAction {
    Help,
    /// Subcommand-local help text printed instead of the root usage (FR-2617).
    HelpTopic(&'static str),
    Version,
    VersionJson,
    Run(WebOptions),
    RunTui,
    Serve(WebOptions),
    RunWeb(WebOptions),
    McpMemory(MemoryOptions),
    MockMcp,
    /// Agent-facing subcommand (SPEC-agent-api FR-760).
    Agent(cli::AgentCommand),
    /// A usage error in an agent-facing subcommand (exit 2).
    Usage(String),
    Unknown(String),
}

/// CLI options for `dmuxai mcp-memory` (INT-729).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct MemoryOptions {
    workspace: Option<PathBuf>,
    vault: Option<PathBuf>,
    dir: Option<String>,
    project: Option<String>,
}

pub const USAGE: &str = "\
DmuxAI - One terminal. Multiple AI coding agents.

Usage:
  dmuxai [--help|--version]
  dmuxai [--port N] [--bind ADDR] [--allow-remote] [--new]
  dmuxai --tui
  dmuxai [-C DIR | --workspace-dir DIR] [--config PATH] [subcommand...]
  dmuxai serve [--port N] [--bind ADDR] [--allow-remote]
  dmuxai --web [--port N] [--bind ADDR] [--allow-remote] [--new]
  dmuxai mcp-memory [--workspace DIR] [--vault PATH] [--dir DIR] [--project NAME]
  dmuxai run <prompt|-> [--agent ID] [--conversation ID] [--agents RUNNERS] [--write] [--keep-worktrees] [--min-ok N] [--judge AGENT[:MODEL]] [--model M] [--approve-plan] [--no-spec-first] [--no-spec-review] [--approve-plan-id HASH] [--allow-sensitive] [--graph] [--plan-only] [--no-grill] [--strict-review] [--interview ID] [--progress] [--requester NAME] [--request-note TEXT] [--json] [--trust-workspace-config]
  dmuxai todo run <id> [--agent ID | --graph] [--model M] [--approve-plan] [--no-spec-first] [--no-spec-review] [--progress] [--json] [--trust-workspace-config]
  dmuxai trust [--status] [--json] [--revoke] [--yes]
  dmuxai todo add <title> [--body TEXT] [--json]
  dmuxai todo list [--status open|running|done] [--json]
  dmuxai status [--json]
  dmuxai runners [--json]
  dmuxai models [--agent ID] [--json]
  dmuxai runs [--limit N] [--failed] [--json]
  dmuxai runs list [--status S]... [--requester R] [--limit N] [--json]
  dmuxai runs show <id> [--progress N] [--json]
  dmuxai memory context|search|list|pending|propose|add|edit|remove [--json]
  dmuxai events [--since N] [--limit N] [--follow] [--json]
  dmuxai term open NAME [--serial DEV --baud N --parity P --data B --stop S --flow F --usbipd-busid ID --wait-for REGEX --timeout DUR --kind shell|cmd|serial --cwd DIR --env K=V] [--]
  dmuxai term send NAME <text|text --keys KEYS> | term read NAME [--since N] [--tail N] [--raw]
  dmuxai term wait NAME --match REGEX|--idle MS --timeout DUR [--since N] | term exec NAME <command> [--timeout DUR]
  dmuxai term approve <id> [--json] | term list|show|resize|close|reopen ...
  dmuxai board add|list|show|…   Coordinator decision board (user-level)
  dmuxai spec-review list|show|approve|request-changes|reject   Human spec review (needs a terminal)
  dmuxai interview show|answer|confirm|continue <id>   Grill interview before planning (exit 8)
  dmuxai skills [list|sync|approve <source>]
  dmuxai mcp
  dmuxai init [--workspace] [--force]
  dmuxai self-update [--check] [--version X.Y.Z] [--force] [--json]
  dmuxai plugin list|info|install|remove|trust|untrust|enable|disable|doctor|new|check

Options:
  -h, --help             Print this help message and exit
  -V, --version          Print version information and exit
  -C, --workspace-dir DIR  Run in DIR instead of the current directory
  --config PATH          Use PATH as the dmuxai.toml config file
  serve            Run the local dashboard server without the TUI
  --web            Run the local dashboard with agents (no TUI; default mode)
  --tui            Run the interactive terminal UI instead of the web dashboard
  --new            Start a separate web dashboard instead of reusing a running one
  --port N         Dashboard port (default 7420)
  --bind ADDR      Dashboard bind address (default 127.0.0.1)
  --allow-remote   Allow binding to a non-loopback address
  mcp-memory       Run the Obsidian memory MCP server on stdio
  --workspace DIR  Workspace directory for mcp-memory (default: current dir)
  --vault PATH     Obsidian vault for mcp-memory (overrides dmuxai.toml)
  --dir DIR        Memory directory inside the vault
  --project NAME   Project name for mcp-memory
  run              Run one prompt headless and exit (exit codes: 0 ok, 1 failed,
                   2 usage, 3 not found, 4 busy, 5 runner not allowed, 6 internal,
                   7 plan approval, sensitive gate, or an agent that stopped at
                   its own plan review (--allow-sensitive or --agent with
                   --approve-plan confirms sensitive gates), 130 cancelled)
  todo             Add, list or run to-dos without the TUI
  status           Print workspace status (agents, to-dos, last graph, events)
  runners          List registered runners, admission, installation and model policy
  models           List available models and runner model policy
  runs             List or inspect recorded execution runs
  memory           Read, propose, or (for a trusted requester) write shared memory
  fanout           Clean leftover write fan-out git worktrees
  events           Print state-change events from .dmuxai/events.jsonl
  term             Manage persistent named terminal sessions
  skills           List, sync, or approve stage skill sources
  mcp              Serve DmuxAI as an MCP server over stdio
  init             Write a commented starter dmuxai.toml to the user config
                   (or the workspace with --workspace); --force overwrites
  self-update      Replace this binary with a checksum-verified GitHub release
                   (x86_64 Linux); --check only compares versions (exit 0 up
                   to date, 10 update available)
  --json           Print machine-readable JSON on stdout
  --progress       Stream one JSON line per agent activity to stderr while the run works

Configuration:
  dmuxai.toml      Optional configuration file in the workspace root or parent directories
                   ([ui] default_mode = \"web\"|\"tui\", [web] max_workspaces = 1..32, default 8)

Environment variables:
  DMUXAI_UI           Default mode for plain `dmuxai` (`web` or `tui`; overrides [ui] default_mode)
  DMUXAI_CONFIG       Path to the dmuxai.toml user config file (overridden by --config)
  DMUXAI_STATE_DIR    Custom root directory for application state and conversation history (overrides XDG_STATE_HOME)
  XDG_STATE_HOME      Directory for application state and conversation history
  DMUXAI_FORCE_COLOR  Force color output on (1) or off (0)
  NO_COLOR            Disable color output unless forced
  DMUXAI_WEB_TOKEN    Fixed dashboard token (32-128 chars of A-Z a-z 0-9 _ -)
  DMUXAI_WEB_REQUIRE_TOKEN=1  Require token on loopback (same as [web] require_token)
";

fn parse_cli<I, S>(args: I) -> CliAction
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let args: Vec<String> = args
        .into_iter()
        .map(|arg| arg.as_ref().to_owned())
        .collect();

    if args.first().map(String::as_str) == Some("__mock-mcp") {
        if args.len() == 1 {
            return CliAction::MockMcp;
        }
        return CliAction::Unknown(args[1].clone());
    }
    // Agent-facing subcommands (FR-760). `--help` anywhere prints usage.
    if args
        .first()
        .is_some_and(|first| cli::SUBCOMMANDS.contains(&first.as_str()))
    {
        // Stop at `--`: anything after it is prompt text.
        let wants_help = args
            .iter()
            .take_while(|arg| arg.as_str() != "--")
            .any(|arg| arg == "-h" || arg == "--help");
        // FR-2617: `term --help` and `term <subcommand> --help` (or `-h`)
        // print their own help, not the root usage. Other subcommands keep
        // the root usage.
        if wants_help && args.first().map(String::as_str) == Some("term") {
            let text = match args.get(1).map(String::as_str) {
                Some(subcommand) => cli::term_subcommand_usage(subcommand),
                None => cli::TERM_USAGE,
            };
            return CliAction::HelpTopic(text);
        }
        if wants_help && args.first().map(String::as_str) == Some("board") {
            let text = match args.get(1).map(String::as_str) {
                Some(subcommand) => cli::board_subcommand_usage(subcommand),
                None => cli::BOARD_USAGE,
            };
            return CliAction::HelpTopic(text);
        }
        if wants_help {
            if let Some(sub) = args.first().map(String::as_str)
                && let Some(text) = cli::subcommand_usage(sub)
            {
                return CliAction::HelpTopic(text);
            }
            return CliAction::Help;
        }
        return match cli::parse(&args) {
            Ok(command) => CliAction::Agent(command),
            Err(message) => CliAction::Usage(message),
        };
    }

    let serve = args.first().map(String::as_str) == Some("serve");
    let web = args.iter().any(|arg| arg == "--web");
    let tui = args.iter().any(|arg| arg == "--tui");
    let mcp = args.first().map(String::as_str) == Some("mcp-memory");
    let has_web_option = args.iter().any(|arg| {
        matches!(
            arg.as_str(),
            "--port" | "--bind" | "--allow-remote" | "--new"
        )
    });

    if !serve && !web && !tui && !mcp && !has_web_option {
        // Preserve the original single-action semantics exactly: `--help`
        // returns immediately, `--version` is honored only while the action is
        // still `Run`, and any other argument returns `Unknown` at that point.
        let mut saw_version = false;
        let mut saw_json = false;
        for arg in &args {
            match arg.as_str() {
                "-h" | "--help" => return CliAction::Help,
                "-V" | "--version" => saw_version = true,
                "--json"
                    if saw_version
                        || args.iter().any(|item| item == "-V" || item == "--version") =>
                {
                    saw_json = true;
                }
                "--json" => return CliAction::Unknown("--json".to_owned()),
                other => return CliAction::Unknown(other.to_owned()),
            }
        }
        if saw_version && saw_json {
            return CliAction::VersionJson;
        }
        if saw_version {
            return CliAction::Version;
        }
        return CliAction::Run(WebOptions::default());
    }

    // With `serve`/`--web`/`--tui`/`mcp-memory`/web flags present, `--help` and
    // `--version` win from any position (FR-520).
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        return CliAction::Help;
    }
    if args.iter().any(|arg| arg == "-V" || arg == "--version") {
        return CliAction::Version;
    }

    if mcp {
        return parse_mcp_memory_cli(&args);
    }

    // `serve` and `--web` are mutually exclusive; `--tui` conflicts with `serve`, `--web`,
    // and web-only flags (FR-2971).
    if serve && web {
        return CliAction::Unknown("--web".to_owned());
    }
    if tui && (serve || web) {
        return CliAction::Usage("--tui cannot be used with --web or serve".to_owned());
    }
    if tui {
        for arg in &args {
            match arg.as_str() {
                "--tui" => {}
                "serve" => {
                    return CliAction::Usage("--tui cannot be used with --web or serve".to_owned());
                }
                "--port" | "--bind" | "--allow-remote" | "--new" => {
                    return CliAction::Usage(format!("{arg} cannot be used with --tui"));
                }
                other => return CliAction::Unknown(other.to_owned()),
            }
        }
        return CliAction::RunTui;
    }

    let mut options = WebOptions::default();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "serve" => {
                if index != 0 {
                    return CliAction::Unknown("serve".to_owned());
                }
            }
            "--web" => {}
            "--new" => {
                if serve {
                    return CliAction::Usage("--new cannot be used with serve".to_owned());
                }
                options.new = true;
            }
            "--port" => {
                index += 1;
                match args.get(index).and_then(|value| value.parse::<u16>().ok()) {
                    Some(port) => {
                        options.port = port;
                        options.port_explicit = true;
                    }
                    None => return CliAction::Unknown("--port".to_owned()),
                }
            }
            "--bind" => {
                index += 1;
                let bind = args
                    .get(index)
                    .map(|value| {
                        let inner = value
                            .strip_prefix('[')
                            .and_then(|rest| rest.strip_suffix(']'))
                            .unwrap_or(value.as_str());
                        inner.parse::<IpAddr>()
                    })
                    .and_then(Result::ok);
                match bind {
                    Some(bind) => {
                        options.bind = bind;
                        options.bind_explicit = true;
                    }
                    None => return CliAction::Unknown("--bind".to_owned()),
                }
            }
            "--allow-remote" => options.allow_remote = true,
            other => return CliAction::Unknown(other.to_owned()),
        }
        index += 1;
    }

    if serve {
        CliAction::Serve(options)
    } else if web {
        CliAction::RunWeb(options)
    } else {
        CliAction::Run(options)
    }
}

/// Parse `dmuxai mcp-memory [--workspace DIR] [--vault PATH] [--dir DIR] [--project NAME]`
/// (INT-729). The subcommand is only valid as the first argument.
fn parse_mcp_memory_cli(args: &[String]) -> CliAction {
    let mut options = MemoryOptions::default();
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--workspace" => {
                index += 1;
                match args.get(index) {
                    Some(value) => options.workspace = Some(PathBuf::from(value)),
                    None => return CliAction::Unknown("--workspace".to_owned()),
                }
            }
            "--vault" => {
                index += 1;
                match args.get(index) {
                    Some(value) => options.vault = Some(PathBuf::from(value)),
                    None => return CliAction::Unknown("--vault".to_owned()),
                }
            }
            "--dir" => {
                index += 1;
                match args.get(index) {
                    Some(value) => options.dir = Some(value.clone()),
                    None => return CliAction::Unknown("--dir".to_owned()),
                }
            }
            "--project" => {
                index += 1;
                match args.get(index) {
                    Some(value) => options.project = Some(value.clone()),
                    None => return CliAction::Unknown("--project".to_owned()),
                }
            }
            other => return CliAction::Unknown(other.to_owned()),
        }
        index += 1;
    }
    CliAction::McpMemory(options)
}

const TUI_INIT_HINT: &str = "run dmuxai in an interactive terminal, or use dmuxai --web / serve / run for non-interactive use";

/// Readable error wrapper for interactive terminal initialisation failures (FR-3883).
#[derive(Debug)]
struct TerminalInitError(io::Error);

impl std::fmt::Display for TerminalInitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "could not initialize interactive terminal: {}; {TUI_INIT_HINT}",
            self.0
        )
    }
}

impl Error for TerminalInitError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.0)
    }
}

/// Formats a top-level `main` error using `Display` (never raw `Debug`) (FR-3883).
fn format_main_error(error: &dyn Error) -> String {
    let message = error.to_string();
    if message.starts_with("error:") {
        message
    } else {
        format!("error: {message}")
    }
}

fn install_broken_pipe_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = info
            .payload()
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| info.payload().downcast_ref::<&str>().copied());
        if msg.is_some_and(|m| m.starts_with("failed printing to stdout")) {
            std::process::exit(0);
        }
        default_hook(info);
    }));
}

fn main() -> std::process::ExitCode {
    install_broken_pipe_panic_hook();
    match run_main() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{}", format_main_error(error.as_ref()));
            std::process::ExitCode::FAILURE
        }
    }
}

/// `plugin new` and `plugin check` do not load the user config (FR-4554, FR-4556).
fn plugin_author_command(args: &[String]) -> bool {
    matches!(
        (
            args.first().map(String::as_str),
            args.get(1).map(String::as_str)
        ),
        (Some("plugin"), Some("new" | "check"))
    )
}

fn run_main() -> Result<(), Box<dyn Error>> {
    let (workspace_flag, remaining_args) =
        match dmuxai::workspace::extract_workspace_dir_flag(std::env::args().skip(1)) {
            Ok(res) => res,
            Err(raw) => {
                eprintln!("error: -C {raw}: invalid path");
                std::process::exit(2);
            }
        };
    let (config_flag, remaining_args) = match dmuxai::workspace::extract_config_flag(remaining_args)
    {
        Ok(res) => res,
        Err(_) => {
            eprintln!("error: --config needs a value");
            std::process::exit(2);
        }
    };
    if let Some(raw_path) = workspace_flag {
        match dmuxai::workspace::validate_workspace_dir(Path::new(&raw_path)) {
            Ok(canonical) => {
                // SAFETY: called at the very start of main before the tokio
                // runtime or any background threads are spawned.
                unsafe {
                    std::env::set_var("DMUXAI_WORKSPACE", &canonical);
                }
            }
            Err(reason) => {
                eprintln!("error: -C {raw_path}: {reason}");
                std::process::exit(2);
            }
        }
    }

    let config_path = config_flag.clone().or_else(|| {
        std::env::var("DMUXAI_CONFIG")
            .ok()
            .filter(|v| !v.is_empty())
    });
    // `plugin new` and `plugin check` must not read the user config (FR-4554, FR-4556).
    // An unreadable `DMUXAI_CONFIG` fails `Path::exists` and would exit here before
    // the author commands run.
    if let Some(raw_path) = &config_path
        && !plugin_author_command(&remaining_args)
        && !std::path::Path::new(raw_path).exists()
    {
        eprintln!("config file not found: {raw_path}");
        std::process::exit(2);
    }
    if let Some(raw_path) = config_flag {
        // SAFETY: called at the very start of main before the tokio runtime
        // or any background threads are spawned.
        unsafe {
            std::env::set_var("DMUXAI_CONFIG", &raw_path);
        }
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async_main(remaining_args))
}

async fn async_main(args: Vec<String>) -> Result<(), Box<dyn Error>> {
    // SPEC-stage-skills FR-1515: `dmuxai skills [list|sync|approve <source>]`.
    if args.first().map(String::as_str) == Some("skills") {
        let workspace = std::env::var_os("DMUXAI_WORKSPACE")
            .map(std::path::PathBuf::from)
            .unwrap_or(std::env::current_dir()?);
        let settings = dmuxai::settings::DmuxSettings::load(&workspace);
        for warning in &settings.config_warnings {
            eprintln!("warning: {warning}");
        }
        let code = dmuxai::stage_skills::run_cli(&args[1..], &workspace, &settings.stage_skills);
        std::process::exit(code);
    }
    if args.first().map(String::as_str) == Some("help")
        && !args.iter().any(|arg| arg == "-h" || arg == "--help")
    {
        print!("{USAGE}");
        if let Some(section) = dmuxai::plugins::help_section_from_process() {
            println!("{section}");
        }
        return Ok(());
    }
    if let Some(word) = args.first()
        && !word.starts_with('-')
        && !cli::SUBCOMMANDS.contains(&word.as_str())
        && word != "serve"
        && word != "mcp-memory"
        && word != "skills"
        && word != "help"
        && let Some(code) = dmuxai::plugins::dispatch_from_process(word, &args[1..]).await
    {
        std::process::exit(code);
    }
    let term_json = args.first().map(String::as_str) == Some("term")
        && args
            .iter()
            .take_while(|arg| arg.as_str() != "--")
            .any(|arg| arg == "--json");
    let action = parse_cli(args);
    match action {
        CliAction::Help => {
            print!("{USAGE}");
            Ok(())
        }
        CliAction::HelpTopic(text) => {
            print!("{text}");
            Ok(())
        }
        CliAction::Version => {
            println!("dmuxai {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        CliAction::VersionJson => {
            let body = serde_json::json!({
                "name": "dmuxai",
                "version": env!("CARGO_PKG_VERSION"),
                "plugin_protocol": dmuxai::plugins::SUPPORTED_PROTOCOL_MAJORS,
            });
            println!("{body}");
            Ok(())
        }
        CliAction::Unknown(flag) => {
            eprintln!("error: unexpected argument '{flag}'\n\n{USAGE}");
            std::process::exit(2);
        }
        CliAction::MockMcp => {
            dmuxai::mcp::mock::serve_stdio().await;
            Ok(())
        }
        CliAction::Usage(message) => {
            if term_json {
                std::process::exit(cli::term_usage_error(message, true));
            }
            eprintln!("error: {message}\n\n{USAGE}");
            std::process::exit(dmuxai::agent_api::exit::USAGE);
        }
        CliAction::Agent(command) => {
            let code = cli::execute(command).await;
            std::process::exit(code);
        }
        CliAction::Serve(options) => run_serve(options).await,
        CliAction::RunWeb(options) => run_entry(Some(DefaultUiMode::Web), options).await,
        CliAction::RunTui => run_entry(Some(DefaultUiMode::Tui), WebOptions::default()).await,
        CliAction::McpMemory(options) => run_mcp_memory(options),
        CliAction::Run(options) => run_entry(None, options).await,
    }
}

/// `dmuxai mcp-memory`: run the Obsidian memory MCP server on stdio (INT-729).
///
/// Never starts the TUI; stdin/stdout carry only JSON-RPC. Config warnings go to
/// stderr. A `--vault` that is not an existing directory, a `--dir` that escapes
/// the vault, or an invalid `--project` all exit 2.
fn run_mcp_memory(options: MemoryOptions) -> Result<(), Box<dyn Error>> {
    let workspace = match &options.workspace {
        Some(path) => path.clone(),
        None => dmuxai::workspace::resolve_workspace_root()?,
    };
    // `--project` overrides apply to both the `--vault` and settings path, so
    // validate once up front (FR-720 name rules).
    if let Some(project) = options.project.as_deref()
        && !dmuxai::memory::is_valid_name(project)
    {
        eprintln!("error: --project \"{project}\" must match [a-z0-9][a-z0-9_-]{{0,47}}");
        std::process::exit(2);
    }
    let config = match &options.vault {
        Some(vault) => {
            let vault = dmuxai::settings::expand_home(&vault.to_string_lossy());
            let (root, dir) = match dmuxai::memory::resolve_root(&vault, options.dir.as_deref()) {
                Ok(resolved) => resolved,
                Err(message) => {
                    eprintln!("error: --vault/--dir: {message}");
                    std::process::exit(2);
                }
            };
            Some(dmuxai::memory::MemoryConfig {
                root,
                dir,
                project: options.project.clone(),
                inject: true,
                trusted_requesters: Vec::new(),
            })
        }
        None => {
            let settings = DmuxSettings::load(&workspace);
            for warning in &settings.config_warnings {
                eprintln!("warning: {warning}");
            }
            let mut config = settings.memory;
            // Apply the `--project` override on top of `[memory]` (if enabled).
            match (options.project.as_ref(), config.as_mut()) {
                (Some(project), Some(config)) => config.project = Some(project.clone()),
                (Some(_), None) => {
                    eprintln!("warning: --project ignored: memory is not configured");
                }
                _ => {}
            }
            config
        }
    };
    let memory = config
        .as_ref()
        .map(|config| dmuxai::memory::MemoryHandle::from_config(config, &workspace));
    dmuxai::memory_mcp::serve(memory, io::stdin().lock(), io::stdout().lock())?;
    Ok(())
}

/// Opens the per-repo to-do store (FR-540). Callers report the error as a
/// warning (`serve`) or a startup notice (`--web`).
pub(crate) fn open_todo_store(workspace_root: &Path) -> Result<Arc<TodoStore>, String> {
    let db_path = dmuxai::state_path::repo_db_path(workspace_root).map_err(|e| e.to_string())?;
    TodoStore::open(&db_path)
        .map(Arc::new)
        .map_err(|e| e.to_string())
}

/// Publishes the persisted to-do list into the hub once at startup so `serve`
/// (which never runs the TUI's `publish_todos`) shows existing to-dos.
fn seed_hub_todos(hub: &DashboardHub, store: &TodoStore) {
    if let Ok(todos) = store.list() {
        hub.set_todos(todos);
    }
}

/// Load settings, offering to trust an untrusted workspace config on an
/// interactive terminal (plain `dmuxai`, `serve`, `--web`).
fn load_settings_with_trust_prompt(workspace_root: &Path) -> DmuxSettings {
    use dmuxai::runtime_env::RuntimeEnv;
    use std::io::{IsTerminal, Write};

    let env = RuntimeEnv::from_process();
    let mut settings = DmuxSettings::load_with_env(workspace_root, &env);
    if let dmuxai::workspace_trust::WorkspaceTrustStatus::Untrusted { .. } =
        settings.workspace_trust.clone()
        && std::io::stdin().is_terminal()
        && std::io::stderr().is_terminal()
    {
        let (_, sha256, ignored, details) =
            dmuxai::settings::inspect_workspace_trust_full(workspace_root, &env);
        let config_path = workspace_root.join("dmuxai.toml");
        let short_sha = &sha256[..sha256.len().min(12)];
        eprintln!(
            "workspace config: {}",
            escape_control(&config_path.display().to_string())
        );
        eprintln!("sha256: {short_sha}");
        eprintln!("ignored: {}", escape_control(&ignored.join(", ")));
        if !details.is_empty() {
            eprintln!("restricted values:");
            for (k, v) in &details {
                eprintln!("  {k} = {v}");
            }
        }
        eprint!("Trust this workspace config? [y/N] ");
        let _ = std::io::stderr().flush();
        let mut line = String::new();
        let answer = if std::io::stdin().read_line(&mut line).is_ok() {
            let a = line.trim().to_ascii_lowercase();
            a == "y" || a == "yes"
        } else {
            false
        };
        if answer {
            let mut store = dmuxai::workspace_trust::TrustStore::load(&env);
            if let Some(warning) = store.corrupt_warning() {
                eprintln!("warning: {}", escape_control(warning));
            }
            store.trust(workspace_root, &sha256);
            match store.save() {
                Ok(()) => {
                    settings = DmuxSettings::load_with_env(workspace_root, &env);
                }
                Err(error) => {
                    eprintln!(
                        "error: could not save workspace trust: {}",
                        escape_control(&error.to_string())
                    );
                }
            }
        }
    }
    // FR-3003: fast opt-in is user-config only and cannot vary per workspace.
    dmuxai::settings::wire_model_policy_switch(&settings);
    settings
}

/// `dmuxai serve`: read-only dashboard over persisted graph runs (FR-520, FR-524).
async fn run_serve(options: WebOptions) -> Result<(), Box<dyn Error>> {
    let workspace_root = match dmuxai::workspace::resolve_workspace_root() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("error: {error}");
            std::process::exit(2);
        }
    };
    let _ = dmuxai::workspace::record_recent_workspace(&workspace_root);
    dmuxai::state_path::warn_write_workspace_metadata(&workspace_root);
    if let Ok(runs_dir) = dmuxai::run_journal::repo_runs_dir(&workspace_root) {
        let state_base = dmuxai::state_path::state_base().ok();
        dmuxai::runs_view::reconcile_runs(
            &dmuxai::run_journal::JournalStore::new(runs_dir),
            state_base.as_deref(),
        );
    }
    let workspace = dmuxai::workspace::normalize_workspace_path(&workspace_root)
        .unwrap_or_else(|_| workspace_root.display().to_string());

    if let Err(error) = check_bind(options.bind, options.allow_remote) {
        eprintln!("error: {error}\n\n{USAGE}");
        std::process::exit(2);
    }

    let settings = load_settings_with_trust_prompt(&workspace_root);
    let memory = settings
        .memory
        .as_ref()
        .map(|config| dmuxai::memory::MemoryHandle::from_config(config, &workspace_root));
    let ws = dmuxai::docs::confine::Workspace::new(&workspace_root).ok();
    let (token, token_required, _) =
        resolve_dashboard_credentials(&settings, &options, |warning| {
            eprintln!("warning: {warning}")
        });
    let open_tickets = Arc::new(std::sync::Mutex::new(dmuxai::web::OpenTickets::new()));
    let docs = ws.map(|workspace| {
        let changes = dmuxai::docs::changes::ChangeLog::default();
        let soffice = dmuxai::docs::office::find_soffice();
        let docs_token = if token_required {
            token.clone()
        } else {
            String::new()
        };
        Arc::new(dmuxai::web::docs_api::DocsService::new(
            workspace,
            true, // read_only
            changes,
            soffice,
            open_tickets.clone(),
            docs_token,
        ))
    });

    for warning in &settings.config_warnings {
        eprintln!("warning: {warning}");
    }
    let mcp_registry = Arc::new(dmuxai::mcp::registry::McpRegistry::from_specs(
        &settings.mcp_servers,
        |k| std::env::var(k).ok(),
    ));
    for warning in mcp_registry.warnings() {
        eprintln!("warning: {warning}");
    }
    let jira = settings.jira.clone().map(|jira| {
        Arc::new(dmuxai::jira::JiraService::new(Some(
            dmuxai::jira::JiraClient::new(jira),
        )))
    });

    let services = match open_todo_store(&workspace_root) {
        Ok(store) => {
            store.set_jira_base_url(settings.todo_jira_base_url.clone());
            DashboardServices {
                todos: Some(store),
                commands: None,
                mcp: Some(mcp_registry),
                web_attached: false,
                memory: memory.clone(),
                jira: jira.clone(),
                events_path: Some(dmuxai::events::events_path(&workspace_root)),
                docs,
                trust_env: None,
                board_base: None,
            }
        }
        Err(error) => {
            eprintln!("warning: to-do board disabled: {error}");
            DashboardServices {
                todos: None,
                commands: None,
                mcp: Some(mcp_registry),
                web_attached: false,
                memory,
                jira,
                // The event log is independent of the to-do database (FR-766).
                events_path: Some(dmuxai::events::events_path(&workspace_root)),
                docs,
                trust_env: None,
                board_base: None,
            }
        }
    };
    // `serve` never runs agents, so it does not write events itself (the
    // processes that run agents do); it only streams the shared log (FR-766).
    let hub = DashboardHub::new(SnapshotSource::Files, workspace);
    hub.set_ui(dmuxai::web::UiTheme {
        theme: settings.web_theme.theme,
        accent: settings.web_theme.accent,
        reduced_motion: Some(settings.reduced_motion || settings.theme.reduced_motion),
    });
    hub.set_jira_base_url(settings.todo_jira_base_url.clone());
    // Seed once so `GET /api/state` / SSE show persisted to-dos before the
    // first mutation (FR-540/FR-541).
    if let Some(store) = services.todos.as_ref() {
        seed_hub_todos(&hub, store);
    }
    let config = ServerConfig {
        bind: options.bind,
        port: options.port,
        allow_remote: options.allow_remote,
        bind_explicit: options.bind_explicit,
        token: token.clone(),
        token_required,
        trust_wsl_host: settings.web_theme.trust_wsl_host,
        discovery_mode: "serve".to_owned(),
        waiting_alert_loop: false,
        max_workspaces: settings.web_theme.max_workspaces,
        peer_source: None,
        services,
        workspace_opener: None,
        workspace_closer: None,
    };
    let token = config.token.clone();
    let server = match start_server(config, hub.clone()).await {
        Ok(server) => server,
        Err(error) => {
            eprintln!("error: could not start the dashboard server: {error}");
            std::process::exit(2);
        }
    };

    print_dashboard_urls(&server);
    io::stdout().flush()?;
    if let Some(warning) = publish_discovery(&workspace_root, &server, &token) {
        eprintln!("warning: {warning}");
    }
    if let Some(warning) = publish_user_discovery(
        &server,
        &token,
        "serve",
        &[("default", workspace_root.as_path())],
    ) {
        eprintln!("warning: {warning}");
    }
    if let Some(warning) = &server.warning {
        eprintln!("{warning}");
    }

    let mut source = FileGraphSource::new(&workspace_root);
    let mut interval = tokio::time::interval(Duration::from_millis(500));
    loop {
        tokio::select! {
            _ = interval.tick() => {
                let graph = source.poll();
                hub.publish(Vec::new(), graph, None);
            }
            _ = tokio::signal::ctrl_c() => break,
        }
    }

    dmuxai::web::discovery::remove_discovery(&workspace_root);
    dmuxai::web::discovery::remove_user_discovery_owned();
    Ok(())
}

fn resolve_dashboard_credentials(
    settings: &dmuxai::settings::DmuxSettings,
    options: &WebOptions,
    mut warn: impl FnMut(String),
) -> (String, bool, bool) {
    let env_token = std::env::var("DMUXAI_WEB_TOKEN").ok();
    let explicit = matches!(
        dmuxai::web::discovery::token_from_env(env_token.as_deref()),
        Ok(Some(_))
    );
    let token = match dmuxai::web::discovery::token_from_env(env_token.as_deref()) {
        Ok(Some(token)) => token,
        Ok(None) => dmuxai::web::generate_token(),
        Err(warning) => {
            warn(warning);
            dmuxai::web::generate_token()
        }
    };
    let token_required = dmuxai::web::resolve_token_required(
        settings.web_theme.require_token,
        options.bind,
        options.allow_remote,
        explicit,
    );
    (token, token_required, explicit)
}

fn print_dashboard_urls(server: &dmuxai::web::DashboardServer) {
    println!("dmuxai dashboard: {}", server.url);
    if let Some(url) = server.windows_url.as_ref() {
        println!("dmuxai dashboard (Windows): {url}");
    }
}

/// The dashboard token: `DMUXAI_WEB_TOKEN` when valid, else random (FR-773).
#[allow(dead_code)]
fn dashboard_token(mut warn: impl FnMut(String)) -> String {
    let env = std::env::var("DMUXAI_WEB_TOKEN").ok();
    match dmuxai::web::discovery::token_from_env(env.as_deref()) {
        Ok(Some(token)) => token,
        Ok(None) => generate_token(),
        Err(warning) => {
            warn(warning);
            generate_token()
        }
    }
}

/// Writes `.dmuxai/web.json` so local agents can find the dashboard (FR-773).
fn publish_discovery(
    workspace_root: &Path,
    server: &DashboardServer,
    token: &str,
) -> Option<String> {
    let discovery = dmuxai::web::discovery::Discovery {
        base_url: dmuxai::web::dashboard_url_plain(server.addr)
            .trim_end_matches('/')
            .to_owned(),
        port: server.addr.port(),
        pid: std::process::id(),
        token_required: server.token_required,
        token_required_explicit: false,
        token: if server.token_required {
            Some(token.to_owned())
        } else {
            None
        },
    };
    dmuxai::web::discovery::write_discovery(workspace_root, &discovery)
        .err()
        .map(|error| format!("could not write the dashboard discovery file: {error}"))
}

fn publish_user_discovery(
    server: &DashboardServer,
    token: &str,
    mode: &str,
    workspaces: &[(&str, &Path)],
) -> Option<String> {
    if !dmuxai::web::discovery::user_discovery_may_overwrite(mode) {
        return None;
    }
    let started_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let user = dmuxai::web::discovery::UserDiscovery {
        base_url: dmuxai::web::dashboard_url_plain(server.addr)
            .trim_end_matches('/')
            .to_owned(),
        windows_url: server.windows_url.clone(),
        port: server.addr.port(),
        pid: std::process::id(),
        uid: dmuxai::web::effective_server_uid(),
        mode: mode.to_owned(),
        token_required: server.token_required,
        token: if server.token_required {
            Some(token.to_owned())
        } else {
            None
        },
        workspaces: workspaces
            .iter()
            .map(|(id, path)| dmuxai::web::discovery::UserWorkspaceRef {
                id: (*id).to_owned(),
                path: path.to_string_lossy().into_owned(),
            })
            .collect(),
        started_at_ms,
    };
    dmuxai::web::discovery::write_user_discovery(&user)
        .err()
        .map(|error| format!("could not write the user-level dashboard discovery file: {error}"))
}

/// Resolve the default UI mode for plain `dmuxai` (FR-2970).
///
/// Order: CLI flag (`--tui` / `--web`) > `DMUXAI_UI` > `[ui] default_mode` > built-in `web`.
fn resolve_default_mode(
    flag: Option<DefaultUiMode>,
    env_ui: Option<&str>,
    settings_mode: Option<DefaultUiMode>,
    settings_mode_error: Option<&str>,
) -> Result<DefaultUiMode, String> {
    if let Some(mode) = flag {
        return Ok(mode);
    }
    if let Some(raw) = env_ui.map(str::trim).filter(|s| !s.is_empty()) {
        if raw.eq_ignore_ascii_case("web") {
            return Ok(DefaultUiMode::Web);
        }
        if raw.eq_ignore_ascii_case("tui") {
            return Ok(DefaultUiMode::Tui);
        }
        return Err(format!(
            "DMUXAI_UI = \"{raw}\" is not valid; expected \"web\" or \"tui\""
        ));
    }
    if let Some(err) = settings_mode_error {
        return Err(err.to_owned());
    }
    Ok(settings_mode.unwrap_or(DefaultUiMode::Web))
}

fn require_tty_or_exit() {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        eprintln!(
            "dmuxai needs an interactive terminal (TTY); run it in a terminal, or see dmuxai --help"
        );
        std::process::exit(1);
    }
}

/// Entry point for plain `dmuxai`, `dmuxai --web`, and `dmuxai --tui` (FR-2970..FR-2978).
async fn run_entry(
    flag_mode: Option<DefaultUiMode>,
    options: WebOptions,
) -> Result<(), Box<dyn Error>> {
    if flag_mode == Some(DefaultUiMode::Tui) {
        require_tty_or_exit();
    }
    let workspace_root = match dmuxai::workspace::resolve_workspace_root() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("error: {error}");
            std::process::exit(2);
        }
    };
    let settings = load_settings_with_trust_prompt(&workspace_root);
    let env_ui = std::env::var("DMUXAI_UI").ok();
    let mode = match resolve_default_mode(
        flag_mode,
        env_ui.as_deref(),
        settings.ui_default_mode,
        settings.ui_default_mode_error.as_deref(),
    ) {
        Ok(mode) => mode,
        Err(error) => {
            eprintln!("error: {error}");
            std::process::exit(2);
        }
    };

    let web = match mode {
        DefaultUiMode::Tui => {
            if options.has_explicit_web_flags() {
                eprintln!(
                    "error: --port, --bind, --allow-remote, and --new cannot be used in tui mode\n\n{USAGE}"
                );
                std::process::exit(2);
            }
            require_tty_or_exit();
            dmuxai::workspace::ensure_directory_writable(&workspace_root)?;
            let _ = dmuxai::workspace::record_recent_workspace(&workspace_root);
            dmuxai::state_path::warn_write_workspace_metadata(&workspace_root);
            None
        }
        DefaultUiMode::Web => {
            if let Err(error) = check_bind(options.bind, options.allow_remote) {
                eprintln!("error: {error}\n\n{USAGE}");
                std::process::exit(2);
            }
            if let Err(reason) = dmuxai::workspace::validate_workspace_dir(&workspace_root) {
                eprintln!("error: {reason}");
                std::process::exit(2);
            }
            dmuxai::workspace::ensure_directory_writable(&workspace_root)?;
            let _ = dmuxai::workspace::record_recent_workspace(&workspace_root);
            dmuxai::state_path::warn_write_workspace_metadata(&workspace_root);
            if !options.has_explicit_web_flags() {
                match dmuxai::web::reuse::try_attach_to_live_dashboard(&workspace_root) {
                    AttachOutcome::Attached { url } => {
                        println!("dmuxai dashboard: {url}");
                        io::stdout().flush()?;
                        return Ok(());
                    }
                    AttachOutcome::Full { message } => {
                        eprintln!("error: {message}");
                        std::process::exit(4);
                    }
                    AttachOutcome::CustomAgentsNotSupported => {
                        eprintln!(
                            "note: running dashboard cannot host this workspace (repo defines custom agents); starting a separate dashboard"
                        );
                    }
                    AttachOutcome::NoLiveDashboard => {}
                }
            }
            Some(options)
        }
    };
    run_tui(workspace_root, settings, web).await
}

/// Run the TUI, optionally alongside the in-process dashboard (FR-520, FR-530).
///
/// FR-1600 / FR-2976: web mode runs headless on its own — no TTY is required.
async fn run_tui(
    workspace_root: PathBuf,
    settings: DmuxSettings,
    web: Option<WebOptions>,
) -> Result<(), Box<dyn Error>> {
    let headless = web.is_some();
    let startup_warning = dmuxai::workspace::normalize_workspace_path(&workspace_root)
        .ok()
        .and_then(|normalized| dmuxai::workspace::wsl_mnt_warning(&normalized));
    let no_color = std::env::var("NO_COLOR").ok();
    let force_env = std::env::var("DMUXAI_FORCE_COLOR").ok();
    let color_enabled = dmuxai::theme::resolve_color_output(
        no_color.as_deref(),
        force_env.as_deref(),
        settings.theme_force_color,
    );
    crossterm::style::force_color_output(color_enabled);
    let custom_warnings = dmuxai::custom_agent::install_registry(settings.custom_agents.clone());
    let (mut app, migration_notice) =
        workspace_runtime::open_workspace_app(&workspace_root, &settings)?;
    let config_warnings = settings.config_warnings.clone();
    // SPEC-dashboard-fullwidth FR-1227: a dashboard switch asked to open one
    // conversation of this workspace.
    if let Ok(id) = std::env::var(OPEN_CONVERSATION_ENV) {
        app.open_conversation_on_startup(&id);
    }
    for warning in config_warnings.into_iter().chain(custom_warnings) {
        app.push_startup_notice(warning);
    }
    if let Some(notice) = migration_notice {
        app.push_startup_notice(notice);
    }
    if !color_enabled {
        app.push_startup_notice(
            "Chat colors are off because NO_COLOR is set. Run with DMUXAI_FORCE_COLOR=1 or set [theme] force_color = true in dmuxai.toml to enable them.".to_owned(),
        );
    }
    if let Some(warning) = startup_warning {
        app.push_startup_notice(warning);
    }
    // FR-1601 regression guard: registering the signal handlers must happen
    // before the dashboard attaches and the URL is printed. Signal stream
    // creation installs the OS handler synchronously, so a SIGINT arriving
    // right after stdout cannot default-kill the process and strand the
    // discovery file behind.
    let mut shutdown = headless.then(ShutdownSignals::register);
    let (dashboard, mut workspace_channels) = if let Some(options) = web {
        let attached = attach_web_dashboard(&mut app, &workspace_root, &settings, options).await;
        // FR-1600: with no TUI to show the local notice, the URL must reach
        // stdout so scripts can find the dashboard; `serve` prints the same
        // line. This branch is always headless.
        if let Some((server, _)) = attached.as_ref() {
            print_dashboard_urls(server);
            io::stdout().flush()?;
        }
        match attached {
            Some((server, channels)) => (Some(server), Some(channels)),
            None => (None, None),
        }
    } else {
        // No server, but a hub still feeds the event log (FR-768).
        let workspace = dmuxai::workspace::normalize_workspace_path(&workspace_root)
            .unwrap_or_else(|_| workspace_root.display().to_string());
        let sink = cli::build_event_sink(&workspace_root, &settings);
        app.attach_dashboard(DashboardHub::new(SnapshotSource::Tui, workspace).with_events(sink));
        (None, None)
    };
    let host_ctx = dashboard.as_ref().map(|server| {
        let (base_url, token) = server
            .url
            .split_once("/?token=")
            .map(|(base, token)| (base.trim_end_matches('/').to_owned(), token.to_owned()))
            .unwrap_or_else(|| (server.url.trim_end_matches('/').to_owned(), String::new()));
        let (opener_rx, closer_rx) = match workspace_channels.take() {
            Some((opener_rx, closer_rx)) => (Some(opener_rx), Some(closer_rx)),
            None => (None, None),
        };
        workspace_runtime::HostContext {
            directory: server.workspaces(),
            token: if server.token_required {
                token
            } else {
                String::new()
            },
            base_url,
            opener_rx,
            closer_rx,
        }
    });
    let mut session = if headless {
        app.set_headless(true);
        None
    } else {
        Some(TerminalSession::start().map_err(TerminalInitError)?)
    };
    // FR-1601: SIGINT/SIGTERM also end a headless `--web` run. When a signal
    // wins, the stop flag ends the run and control continues to the shutdown
    // path below with an `Ok` result.
    let (primary, others, result) = match session.as_mut() {
        Some(session) => {
            let res = app.run(session.terminal_mut()).await;
            (Some(app), Vec::new(), res)
        }
        None => {
            let outcome = tokio::task::LocalSet::new()
                .run_until(workspace_runtime::run_headless_host(
                    app,
                    host_ctx,
                    shutdown.as_mut(),
                ))
                .await;
            (outcome.primary, outcome.others, outcome.result)
        }
    };
    let mut switch_target = None;
    let mut open_conversation = None;
    if let Some(mut app) = primary {
        switch_target = app.take_switch_ready();
        open_conversation = switch_target
            .as_deref()
            .and_then(|target| app.take_switch_open_conversation(target));
        app.shutdown().await;
        drop(app);
    }
    for mut app in others {
        app.shutdown().await;
    }
    drop(session);
    let mut bound_port = None;
    let mut dashboard_tok = None;
    let mut dashboard_token_required = None;
    if let Some(server) = dashboard {
        bound_port = Some(server.addr.port());
        dashboard_tok = server.url.split("/?token=").nth(1).map(str::to_owned);
        dashboard_token_required = Some(server.token_required);
        server.stop().await;
        dmuxai::web::discovery::remove_discovery(&workspace_root);
        dmuxai::web::discovery::remove_user_discovery_owned();
    }
    if let Some(target_workspace) = switch_target {
        exec_workspace_switch(
            &target_workspace,
            bound_port,
            dashboard_tok.as_deref(),
            dashboard_token_required,
            open_conversation.as_deref(),
        );
    }
    result.map_err(Into::into)
}

/// Signal listeners for a headless `--web` run (FR-1601): SIGINT and SIGTERM.
/// Creating the stream registers the OS handler synchronously (see the
/// regression guard in [`run_tui`]); a failed registration for one signal
/// never blocks the other.
pub(crate) struct ShutdownSignals {
    interrupt: Option<tokio::signal::unix::Signal>,
    sigterm: Option<tokio::signal::unix::Signal>,
}

impl ShutdownSignals {
    pub(crate) fn register() -> Self {
        Self {
            interrupt: tokio::signal::unix::signal(SignalKind::interrupt()).ok(),
            sigterm: tokio::signal::unix::signal(SignalKind::terminate()).ok(),
        }
    }

    /// Resolves after SIGINT (Ctrl-C) or SIGTERM; never resolves if neither
    /// stream could be registered.
    pub(crate) async fn recv(&mut self) {
        let sigterm = async {
            match self.sigterm.as_mut() {
                Some(sigterm) => {
                    let _ = sigterm.recv().await;
                }
                None => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            _ = async {
                match self.interrupt.as_mut() {
                    Some(interrupt) => {
                        let _ = interrupt.recv().await;
                    }
                    None => std::future::pending::<()>().await,
                }
            } => {}
            _ = sigterm => {}
        }
    }
}

/// Conversation id the re-exec'd process opens on startup (FR-1227).
const OPEN_CONVERSATION_ENV: &str = "DMUXAI_OPEN_CONVERSATION";

fn exec_workspace_switch(
    target_workspace: &Path,
    bound_port: Option<u16>,
    token: Option<&str>,
    token_required: Option<bool>,
    open_conversation: Option<&str>,
) -> ! {
    use std::os::unix::process::CommandExt;

    let orig_args: Vec<String> = std::env::args().skip(1).collect();
    let new_args = dmuxai::workspace::build_reexec_args(&orig_args, target_workspace, bound_port);
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(err) => {
            let msg = dmuxai::web::format_reexec_failure(Path::new("dmuxai"), &new_args, &err);
            eprint!("{msg}");
            std::process::exit(1);
        }
    };
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(&new_args);
    if let Some(tok) = token {
        cmd.env("DMUXAI_WEB_TOKEN", tok);
    }
    if let Some(required) = token_required {
        cmd.env(
            "DMUXAI_WEB_TOKEN_REQUIRED",
            if required { "1" } else { "0" },
        );
    } else {
        cmd.env_remove("DMUXAI_WEB_TOKEN_REQUIRED");
    }
    cmd.env("DMUXAI_WORKSPACE", target_workspace);
    match open_conversation {
        Some(id) => cmd.env(OPEN_CONVERSATION_ENV, id),
        None => cmd.env_remove(OPEN_CONVERSATION_ENV),
    };
    let err = cmd.exec();
    let msg = dmuxai::web::format_reexec_failure(&exe, &new_args, &err);
    eprint!("{msg}");
    std::process::exit(1);
}

/// Start the TUI-source dashboard and attach it to `app` (FR-521, FR-524, FR-530).
///
/// Returns the running server so the caller can keep it alive for the whole
/// TUI run and abort it afterwards.
type WorkspaceHostChannels = (
    tokio::sync::mpsc::Receiver<dmuxai::web::directory::OpenRequest>,
    tokio::sync::mpsc::Receiver<dmuxai::web::directory::CloseRequest>,
);

async fn attach_web_dashboard(
    app: &mut App,
    workspace_root: &Path,
    settings: &DmuxSettings,
    options: WebOptions,
) -> Option<(DashboardServer, WorkspaceHostChannels)> {
    let mut token_warning = None;
    let (token, token_required, _) =
        resolve_dashboard_credentials(settings, &options, |warning| token_warning = Some(warning));

    let parts = workspace_runtime::build_web_workspace(app, workspace_root, settings, &token);
    for notice in parts.notices {
        app.push_startup_notice(notice);
    }
    if let Some(warning) = token_warning {
        app.push_startup_notice(warning);
    }

    // Pre-register the in-process workspace opener/closer before axum starts
    // listening so an immediate POST /api/workspace/switch or /attach never
    // races ahead of `run_headless_host` (#279).
    let (opener_tx, opener_rx) =
        tokio::sync::mpsc::channel::<dmuxai::web::directory::OpenRequest>(4);
    let (closer_tx, closer_rx) =
        tokio::sync::mpsc::channel::<dmuxai::web::directory::CloseRequest>(4);

    let mut config = ServerConfig {
        bind: options.bind,
        port: options.port,
        allow_remote: options.allow_remote,
        bind_explicit: options.bind_explicit,
        token: token.clone(),
        token_required,
        trust_wsl_host: settings.web_theme.trust_wsl_host,
        discovery_mode: "web".to_owned(),
        waiting_alert_loop: false,
        max_workspaces: settings.web_theme.max_workspaces,
        peer_source: None,
        services: parts.services,
        workspace_opener: Some(opener_tx),
        workspace_closer: Some(closer_tx),
    };
    config.enable_waiting_alert_loop();

    match start_server(config, parts.hub.clone()).await {
        Ok(server) => {
            if let Some(warning) = publish_discovery(workspace_root, &server, &token) {
                app.push_startup_notice(warning);
            }
            if let Some(warning) =
                publish_user_discovery(&server, &token, "web", &[("default", workspace_root)])
            {
                app.push_startup_notice(warning);
            }
            let base_url = dmuxai::web::dashboard_url_plain(server.addr)
                .trim_end_matches('/')
                .to_string();
            workspace_runtime::attach_web_workspace(
                app,
                parts.hub,
                parts.doc_changes,
                parts.open_tickets,
                parts.todos,
                base_url,
            );
            app.push_local_notice(format!("dmuxai dashboard: {}", server.url));
            if let Some(url) = server.windows_url.as_ref() {
                app.push_local_notice(format!("dmuxai dashboard (Windows): {url}"));
            }
            if let Some(warning) = server.warning.clone() {
                app.push_startup_notice(warning);
            }
            Some((server, (opener_rx, closer_rx)))
        }
        Err(error) if error.kind() == io::ErrorKind::InvalidInput => {
            eprintln!("error: {error}");
            std::process::exit(2);
        }
        Err(error) => {
            // Headless `--web` (FR-1600) has no TUI to show a startup notice,
            // so the failure must reach stderr and the process must not keep
            // running with no UI.
            eprintln!("dmuxai dashboard failed to start: {error}");
            std::process::exit(2);
        }
    }
}

/// Owns terminal raw/alternate-screen state and restores it on every return path.
struct TerminalSession {
    terminal: DmuxTerminal,
}

impl TerminalSession {
    fn start() -> io::Result<Self> {
        enable_raw_mode()?;

        let mut stdout = io::stdout();
        if let Err(error) = execute!(stdout, EnterAlternateScreen, EnableMouseCapture) {
            let _ = disable_raw_mode();
            return Err(error);
        }

        match Terminal::new(CrosstermBackend::new(stdout)) {
            Ok(mut terminal) => {
                if let Err(error) = terminal.clear() {
                    let _ = disable_raw_mode();
                    let _ = execute!(
                        terminal.backend_mut(),
                        DisableMouseCapture,
                        LeaveAlternateScreen
                    );
                    return Err(error);
                }
                Ok(Self { terminal })
            }
            Err(error) => {
                let _ = disable_raw_mode();
                let _ = execute!(io::stdout(), DisableMouseCapture, LeaveAlternateScreen);
                Err(error)
            }
        }
    }

    fn terminal_mut(&mut self) -> &mut DmuxTerminal {
        &mut self.terminal
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(
            self.terminal.backend_mut(),
            DisableMouseCapture,
            LeaveAlternateScreen
        );
        let _ = self.terminal.show_cursor();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // TC-1664 / FR-1664
    #[test]
    fn tc_1664_help_documents_allow_sensitive() {
        assert!(USAGE.contains("--allow-sensitive"));
    }

    // The usage block lists each command once; `todo run` keeps the trust flag.
    #[test]
    fn tc_2213_usage_lists_todo_run_and_trust_once() {
        let todo_run: Vec<&str> = USAGE
            .lines()
            .filter(|line| line.contains("dmuxai todo run "))
            .collect();
        assert_eq!(
            todo_run,
            vec![
                "  dmuxai todo run <id> [--agent ID | --graph] [--model M] [--approve-plan] [--no-spec-first] [--no-spec-review] [--progress] [--json] [--trust-workspace-config]",
            ]
        );
        let trust: Vec<&str> = USAGE
            .lines()
            .filter(|line| line.trim_start().starts_with("dmuxai trust"))
            .collect();
        assert_eq!(
            trust,
            vec!["  dmuxai trust [--status] [--json] [--revoke] [--yes]"]
        );
    }

    #[test]
    fn parse_cli_empty_args_defaults_to_run() {
        assert_eq!(
            parse_cli(std::iter::empty::<&str>()),
            CliAction::Run(WebOptions::default())
        );
    }

    #[test]
    fn parse_cli_help_flags() {
        assert_eq!(parse_cli(["--help"]), CliAction::Help);
        assert_eq!(parse_cli(["-h"]), CliAction::Help);
    }

    #[test]
    fn parse_cli_version_flags() {
        assert_eq!(parse_cli(["--version"]), CliAction::Version);
        assert_eq!(parse_cli(["-V"]), CliAction::Version);
    }

    #[test]
    fn parse_cli_unknown_flags() {
        assert_eq!(
            parse_cli(["--unknown"]),
            CliAction::Unknown("--unknown".to_owned())
        );
        assert_eq!(parse_cli(["-x"]), CliAction::Unknown("-x".to_owned()));
        assert_eq!(
            parse_cli(["positional"]),
            CliAction::Unknown("positional".to_owned())
        );
    }

    #[test]
    fn parse_cli_help_takes_precedence_over_version() {
        assert_eq!(parse_cli(["--version", "--help"]), CliAction::Help);
    }

    fn web_default() -> WebOptions {
        WebOptions::default()
    }

    // TC-520 / FR-520: serve and --web flag parsing.
    #[test]
    fn tc_520_parse_cli_serve_and_web_flags() {
        assert_eq!(parse_cli(["serve"]), CliAction::Serve(web_default()));
        assert_eq!(
            parse_cli(["serve", "--port", "9000"]),
            CliAction::Serve(WebOptions {
                port: 9000,
                port_explicit: true,
                ..web_default()
            })
        );
        assert_eq!(
            parse_cli(["serve", "--bind", "127.0.0.1"]),
            CliAction::Serve(WebOptions {
                bind: "127.0.0.1".parse().unwrap(),
                bind_explicit: true,
                ..web_default()
            })
        );
        assert_eq!(
            parse_cli(["serve", "--bind", "[::1]"]),
            CliAction::Serve(WebOptions {
                bind: "::1".parse().unwrap(),
                bind_explicit: true,
                ..web_default()
            })
        );
        assert_eq!(
            parse_cli(["serve", "--bind", "::1"]),
            CliAction::Serve(WebOptions {
                bind: "::1".parse().unwrap(),
                bind_explicit: true,
                ..web_default()
            })
        );
        assert_eq!(
            parse_cli(["serve", "--bind", "0.0.0.0", "--allow-remote"]),
            CliAction::Serve(WebOptions {
                bind: "0.0.0.0".parse().unwrap(),
                allow_remote: true,
                bind_explicit: true,
                ..web_default()
            })
        );
        assert_eq!(parse_cli(["--web"]), CliAction::RunWeb(web_default()));
        assert_eq!(
            parse_cli(["--web", "--port", "0"]),
            CliAction::RunWeb(WebOptions {
                port: 0,
                port_explicit: true,
                ..web_default()
            })
        );
        assert!(matches!(
            parse_cli(["serve", "--port"]),
            CliAction::Unknown(_)
        ));
        assert!(matches!(
            parse_cli(["serve", "--port", "x"]),
            CliAction::Unknown(_)
        ));
        assert!(matches!(
            parse_cli(["serve", "--nope"]),
            CliAction::Unknown(_)
        ));
        assert_eq!(
            parse_cli(["--port", "9000"]),
            CliAction::Run(WebOptions {
                port: 9000,
                port_explicit: true,
                ..web_default()
            })
        );
        assert_eq!(
            parse_cli(["--new"]),
            CliAction::Run(WebOptions {
                new: true,
                ..web_default()
            })
        );
        // `serve` is only valid as the first argument; `--web` excludes `serve`.
        assert!(matches!(
            parse_cli(["--web", "serve"]),
            CliAction::Unknown(_)
        ));
        assert!(matches!(
            parse_cli(["serve", "serve"]),
            CliAction::Unknown(_)
        ));
        assert!(matches!(
            parse_cli(["serve", "--web"]),
            CliAction::Unknown(_)
        ));
        // Original single-action semantics are preserved without serve/--web.
        assert_eq!(
            parse_cli(["foo", "--version"]),
            CliAction::Unknown("foo".to_owned())
        );
        // With --web present, --version wins.
        assert_eq!(parse_cli(["--version", "--web"]), CliAction::Version);
    }

    // TC-729 (INT-729): `mcp-memory` and its options parse like the other
    // subcommands; it is only valid as the first argument.
    #[test]
    fn tc_729_parse_cli_mcp_memory_flags() {
        assert_eq!(
            parse_cli(["mcp-memory"]),
            CliAction::McpMemory(MemoryOptions::default())
        );
        assert_eq!(
            parse_cli(["mcp-memory", "--workspace", "/tmp/ws"]),
            CliAction::McpMemory(MemoryOptions {
                workspace: Some(PathBuf::from("/tmp/ws")),
                ..MemoryOptions::default()
            })
        );
        assert_eq!(
            parse_cli([
                "mcp-memory",
                "--workspace",
                "/tmp/ws",
                "--vault",
                "/tmp/vault",
                "--dir",
                "notes/memory",
                "--project",
                "demo",
            ]),
            CliAction::McpMemory(MemoryOptions {
                workspace: Some(PathBuf::from("/tmp/ws")),
                vault: Some(PathBuf::from("/tmp/vault")),
                dir: Some("notes/memory".to_owned()),
                project: Some("demo".to_owned()),
            })
        );
        assert_eq!(parse_cli(["mcp-memory", "--help"]), CliAction::Help);
        assert_eq!(parse_cli(["mcp-memory", "-V"]), CliAction::Version);
        assert!(matches!(
            parse_cli(["mcp-memory", "--vault"]),
            CliAction::Unknown(_)
        ));
        assert!(matches!(
            parse_cli(["mcp-memory", "--nope"]),
            CliAction::Unknown(_)
        ));
        assert!(matches!(
            parse_cli(["mcp-memory", "--web"]),
            CliAction::Unknown(_)
        ));
    }

    // TC-760 / FR-760: agent subcommands route through `cli::parse`; `--help`
    // before `--` prints usage, after `--` it is prompt text.
    #[test]
    fn parse_cli_routes_agent_subcommands() {
        assert!(matches!(
            parse_cli(["status", "--json"]),
            CliAction::Agent(_)
        ));
        assert_eq!(
            parse_cli(["run", "--help"]),
            CliAction::HelpTopic(cli::RUN_USAGE)
        );
        match parse_cli(["run", "--", "--help"]) {
            CliAction::Agent(cli::AgentCommand::Run(options)) => {
                assert_eq!(options.prompt, "--help")
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(matches!(parse_cli(["todo"]), CliAction::Usage(_)));
        assert!(matches!(parse_cli(["mcp", "x"]), CliAction::Usage(_)));
    }

    // TC-2617 / FR-2617: `term --help`, `term open --help` and every other
    // term subcommand's `--help` / `-h` print subcommand-local help; `dmuxai
    // --help` keeps the root usage.
    #[test]
    fn tc_2617_term_help_topics_are_subcommand_local() {
        assert_eq!(
            parse_cli(["term", "--help"]),
            CliAction::HelpTopic(cli::TERM_USAGE)
        );
        assert_eq!(
            parse_cli(["term", "-h"]),
            CliAction::HelpTopic(cli::TERM_USAGE)
        );
        for subcommand in [
            "open", "send", "read", "wait", "exec", "approve", "list", "show", "resize", "close",
            "reopen",
        ] {
            for flag in ["--help", "-h"] {
                assert_eq!(
                    parse_cli(["term", subcommand, flag]),
                    CliAction::HelpTopic(cli::term_subcommand_usage(subcommand)),
                    "term {subcommand} {flag} must print its own topic"
                );
                assert_ne!(
                    cli::term_subcommand_usage(subcommand),
                    cli::TERM_USAGE,
                    "term {subcommand} help must not be the parent term list"
                );
            }
        }
        assert_eq!(parse_cli(["--help"]), CliAction::Help);
        assert_eq!(
            parse_cli(["run", "--help"]),
            CliAction::HelpTopic(cli::RUN_USAGE)
        );
        // `--help` after `--` is a shell argument, not help.
        match parse_cli(["term", "exec", "sh", "--", "--help"]) {
            CliAction::Agent(cli::AgentCommand::Term(command)) => {
                assert!(matches!(command.op, cli::TermOp::Exec { .. }));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    // TC-2830 / FR-2830: per-subcommand help is local for all agent-facing subcommands
    #[test]
    fn tc_2830_subcommand_help_is_local() {
        let subcommands = [
            "run",
            "todo",
            "status",
            "events",
            "mcp",
            "init",
            "trust",
            "runs",
            "runners",
            "models",
            "fanout",
            "spec-review",
            "self-update",
        ];
        for sub in subcommands {
            for flag in ["--help", "-h"] {
                match parse_cli([sub, flag]) {
                    CliAction::HelpTopic(text) => {
                        assert!(
                            text.starts_with(&format!("Usage: dmuxai {sub}")),
                            "{sub} {flag} must start with Usage: dmuxai {sub}, got: {text}"
                        );
                    }
                    other => panic!("expected HelpTopic for {sub} {flag}, got {other:?}"),
                }
            }
        }

        // `todo add --help` and `todo add -h` print todo usage
        for flag in ["--help", "-h"] {
            match parse_cli(["todo", "add", flag]) {
                CliAction::HelpTopic(text) => {
                    assert!(
                        text.starts_with("Usage: dmuxai todo"),
                        "todo add {flag} must start with Usage: dmuxai todo, got: {text}"
                    );
                }
                other => panic!("expected HelpTopic for todo add {flag}, got {other:?}"),
            }
        }

        // `run -- --help` treats --help as prompt text
        match parse_cli(["run", "--", "--help"]) {
            CliAction::Agent(cli::AgentCommand::Run(options)) => {
                assert_eq!(options.prompt, "--help");
            }
            other => panic!("expected Agent(Run) for run -- --help, got {other:?}"),
        }

        // Both `run` and `todo run` help list the approval and sensitive flags
        for flag in ["--approve-plan", "--approve-plan-id", "--allow-sensitive"] {
            assert!(
                cli::RUN_USAGE.contains(flag),
                "RUN_USAGE must mention {flag}"
            );
            assert!(
                cli::TODO_USAGE.contains(flag),
                "TODO_USAGE must mention {flag}"
            );
        }
    }

    // TC-2617 / FR-2617 content: term help names the operations, every
    // subcommand help documents its own flags, open help names the serial
    // options, wait help names its four flags, and none of them is the root
    // usage or only the parent term list.
    #[test]
    fn tc_2617_term_help_content() {
        assert!(cli::TERM_USAGE != USAGE);
        assert!(cli::TERM_OPEN_USAGE != USAGE);
        for operation in ["open", "send", "read", "wait", "exec", "approve"] {
            assert!(
                cli::TERM_USAGE.contains(&format!("  {operation}")),
                "term help lists {operation}"
            );
        }
        for operation in ["list", "show", "resize", "close", "reopen"] {
            assert!(
                cli::TERM_USAGE.contains(operation),
                "term help lists {operation}"
            );
        }
        for option in ["--serial", "--baud", "--usbipd-busid", "--no-usbipd-attach"] {
            assert!(
                cli::TERM_OPEN_USAGE.contains(option),
                "term open help documents {option}"
            );
        }
        let topics: [(&str, &[&str]); 10] = [
            ("send", &["--keys", "--no-newline", "--secret"]),
            ("read", &["--since", "--tail", "--raw"]),
            ("wait", &["--match", "--idle", "--timeout", "--since"]),
            ("exec", &["--timeout"]),
            ("approve", &["16 lowercase hex"]),
            ("list", &["never starts one"]),
            ("show", &["takeover"]),
            ("resize", &["--cols", "--rows"]),
            ("close", &["--all", "--force"]),
            ("reopen", &["same spec"]),
        ];
        for (subcommand, options) in topics {
            let text = cli::term_subcommand_usage(subcommand);
            assert!(text.contains(&format!("dmuxai term {subcommand}")));
            assert_ne!(text, USAGE, "term {subcommand} help is not the root usage");
            assert_ne!(
                text,
                cli::TERM_USAGE,
                "term {subcommand} help is not only the parent term list"
            );
            for option in options {
                assert!(
                    text.contains(option),
                    "term {subcommand} help documents {option}"
                );
            }
        }
        assert!(
            !USAGE.contains("--no-usbipd-attach"),
            "the root usage is unchanged by FR-2617"
        );
    }

    // FR-540/FR-541: `serve` seeds the hub with persisted to-dos at startup so
    // `GET /api/state` shows them before any mutation.
    #[test]
    fn serve_seeds_hub_with_persisted_todos() {
        let dir = tempfile::tempdir().unwrap();
        let store = TodoStore::open(&dir.path().join("conversations.sqlite3")).unwrap();
        store
            .create(dmuxai::todo::NewTodo {
                title: "seeded to-do".to_owned(),
                body: "from a previous session".to_owned(),
                source: dmuxai::todo::TodoSource::Manual,
                source_ref: None,
            })
            .unwrap();

        let hub = DashboardHub::new(SnapshotSource::Files, "/workspace".to_owned());
        assert!(hub.snapshot().todos.is_empty());

        seed_hub_todos(&hub, &store);

        let todos = hub.snapshot().todos;
        assert_eq!(todos.len(), 1);
        assert_eq!(todos[0].title, "seeded to-do");
    }

    #[test]
    fn parse_cli_mock_mcp_hidden_subcommand() {
        assert_eq!(parse_cli(["__mock-mcp"]), CliAction::MockMcp);
        assert!(matches!(
            parse_cli(["__mock-mcp", "unexpected"]),
            CliAction::Unknown(_)
        ));
    }

    // TC-2970 / FR-2970: Default mode resolution order: flag > DMUXAI_UI > [ui] default_mode > web.
    #[test]
    fn tc_2970_default_mode_resolution_order() {
        assert_eq!(
            resolve_default_mode(None, None, None, None),
            Ok(DefaultUiMode::Web)
        );
        assert_eq!(
            resolve_default_mode(None, None, Some(DefaultUiMode::Tui), None),
            Ok(DefaultUiMode::Tui)
        );
        assert_eq!(
            resolve_default_mode(None, Some("web"), Some(DefaultUiMode::Tui), None),
            Ok(DefaultUiMode::Web)
        );
        assert_eq!(
            resolve_default_mode(None, Some("TUI"), Some(DefaultUiMode::Web), None),
            Ok(DefaultUiMode::Tui)
        );
        assert_eq!(
            resolve_default_mode(
                Some(DefaultUiMode::Tui),
                Some("web"),
                Some(DefaultUiMode::Web),
                None,
            ),
            Ok(DefaultUiMode::Tui)
        );
        assert_eq!(
            resolve_default_mode(
                Some(DefaultUiMode::Web),
                Some("tui"),
                Some(DefaultUiMode::Tui),
                None,
            ),
            Ok(DefaultUiMode::Web)
        );
        let err = resolve_default_mode(None, Some("bogus"), None, None).unwrap_err();
        assert!(err.contains("DMUXAI_UI"), "got: {err}");
        let cfg_err = resolve_default_mode(None, None, None, Some("[ui] default_mode = \"bogus\""))
            .unwrap_err();
        assert!(cfg_err.contains("[ui] default_mode"), "got: {cfg_err}");
    }

    // TC-2971 / FR-2971: --tui flag and conflicts with --web, serve, and web-only flags.
    #[test]
    fn tc_2971_tui_flag_and_conflicts() {
        assert_eq!(parse_cli(["--tui"]), CliAction::RunTui);
        assert!(matches!(parse_cli(["--tui", "--web"]), CliAction::Usage(_)));
        assert!(matches!(parse_cli(["--web", "--tui"]), CliAction::Usage(_)));
        assert!(matches!(parse_cli(["--tui", "serve"]), CliAction::Usage(_)));
        assert!(matches!(parse_cli(["serve", "--tui"]), CliAction::Usage(_)));
        assert!(matches!(
            parse_cli(["--tui", "--port", "9000"]),
            CliAction::Usage(_)
        ));
        assert!(matches!(
            parse_cli(["--tui", "--bind", "127.0.0.1"]),
            CliAction::Usage(_)
        ));
        assert!(matches!(
            parse_cli(["--tui", "--allow-remote"]),
            CliAction::Usage(_)
        ));
        assert!(matches!(parse_cli(["--tui", "--new"]), CliAction::Usage(_)));
        assert!(matches!(parse_cli(["serve", "--new"]), CliAction::Usage(_)));
    }

    // TC-2977 / FR-2977: `dmuxai --help` documents default mode, --tui, --new, DMUXAI_UI, [web] max_workspaces.
    #[test]
    fn tc_2977_help_documents_default_mode_flags() {
        assert!(USAGE.contains("--tui"));
        assert!(USAGE.contains("--new"));
        assert!(USAGE.contains("default mode"));
        assert!(USAGE.contains("DMUXAI_UI"));
        assert!(USAGE.contains("[web] max_workspaces"));
    }

    // TC-3881 / FR-3881 (#173): root --help lists `dmuxai skills [list|sync|approve <source>]`
    // and spec/docs document `subdir` for git skill sources.
    #[test]
    fn tc_3881_help_lists_skills_and_docs_document_subdir() {
        assert!(
            USAGE.contains("dmuxai skills [list|sync|approve <source>]"),
            "root USAGE must list dmuxai skills subcommand"
        );
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let spec = std::fs::read_to_string(root.join("docs/specs/SPEC-stage-skills.md")).unwrap();
        assert!(
            spec.contains(r#"subdir = "grill-me""#),
            "SPEC-stage-skills must use subdir in git source example"
        );
        assert!(
            !spec.contains(r#"git = "https://github.com/mattpocock/skills", path = "grill-me""#),
            "SPEC-stage-skills must not combine git and path in example"
        );
        let readme = std::fs::read_to_string(root.join("README.md")).unwrap();
        assert!(
            readme.contains("subdir"),
            "README.md must document subdir for git skill sources"
        );
        let api = std::fs::read_to_string(root.join("docs/API.md")).unwrap();
        assert!(
            api.contains("subdir"),
            "docs/API.md must document subdir for git skill sources"
        );
    }

    // TC-3883 / FR-3883 (#194): terminal-initialisation errors map to a readable Display
    // message with hint, and top-level main errors format with Display (not Debug).
    #[test]
    fn tc_3883_terminal_init_and_main_errors_use_display_with_hint() {
        let cursor_err = TerminalInitError(io::Error::other(
            "The cursor position could not be read within a normal duration",
        ));
        let formatted = format_main_error(&cursor_err);
        assert!(
            formatted.contains("The cursor position could not be read within a normal duration"),
            "missing root cause: {formatted}"
        );
        assert!(
            formatted.contains(
                "run dmuxai in an interactive terminal, or use dmuxai --web / serve / run for non-interactive use"
            ),
            "missing non-interactive hint: {formatted}"
        );
        assert!(
            !formatted.contains("Custom {") && !formatted.contains("TerminalInitError("),
            "must not leak raw Debug output: {formatted}"
        );

        let busy = dmuxai::conversation::ConversationError::Busy(
            "The workspace conversation database is locked by another process".to_owned(),
        );
        let busy_formatted = format_main_error(&busy);
        assert_eq!(
            busy_formatted,
            "error: The workspace conversation database is locked by another process"
        );
        assert!(
            !busy_formatted.contains("Busy("),
            "must not print Debug variant Busy(...): {busy_formatted}"
        );
    }
}
