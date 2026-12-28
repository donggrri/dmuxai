# DmuxAI

One terminal. Multiple AI coding agents.

Licensed under the [MIT License](LICENSE).

Third-party: the built-in planning interview skill [`skills/builtin/grilling`](skills/builtin/grilling/SKILL.md) is Matt Pocock's `grilling` skill from [mattpocock/skills](https://github.com/mattpocock/skills), MIT License, Copyright (c) 2026 Matt Pocock ([license](skills/builtin/grilling/LICENSE), [source](skills/builtin/grilling/SOURCE.md)).

Product direction and model policy: see [MISSION.md](MISSION.md) (primary CLIs: **cursor-agent** then **agy**; graph workflows use **composer-2.5** only).

DmuxAI drives installed coding-agent CLIs with structured protocols and a
durable conversation. It does not scrape ANSI terminal screens and does not
assemble prompts into shell commands. Plain `dmuxai` opens the web dashboard.
`dmuxai --tui` is the terminal UI, which is deprecated (see
[docs/VISION.md](docs/VISION.md)).

| Agent | Transport | Conversation continuity |
| --- | --- | --- |
| Codex | `codex app-server --stdio` JSONL | durable `thread_id` + `thread/resume` |
| Cursor | `--print --output-format stream-json` NDJSON | durable `session_id` + `--resume` |
| AGY | stream-json input/output NDJSON | durable `conversation_id` + `--conversation` |

Built-in presets `grok` (ACP on Linux by default; legacy streaming JSON if
`[agents] grok_protocol = "legacy"`) and `opencode` register when those CLIs
are installed. Any other headless CLI is a `[[agents.custom]]` runner
([below](#attach-any-agent-cli)).

## Core and plugins

The headless CLI (`dmuxai run --json`, plus `status`, `events`, and `runs`)
is the stable control surface for an upper agent. The web dashboard is a
built-in plugin: still compiled in and on by default, and planned to move to
its own repository later. Customization is meant to grow through plugins, not
by growing core. Plugin design is in progress and is not shipped.

`@run:` / `@conv:` session references are core and shipped (see
[usage](#calling-dmuxai-from-an-agent)), and so is the `dmuxai memory` CLI with
its trusted-requester write lane ([usage](#memory-cli)). The Grokbot panel is
a planned plugin, not core ([docs/GROKBOT.md](docs/GROKBOT.md),
[SPEC-grokbot-panel](docs/specs/SPEC-grokbot-panel.md)). See
[docs/CORE.md](docs/CORE.md), [docs/VISION.md](docs/VISION.md), and
[MISSION.md](MISSION.md).

## What it looks like

TUI (`dmuxai --tui` in a project directory; here AGY answering):

![DmuxAI TUI](docs/images/tui.png)

Web dashboard (`dmuxai --web` for dashboard only (no TUI); the URL is printed, or `dmuxai serve` view-only).
From the top: the Chat panel (same session as the TUI), agents, to-dos,
documents changed by agents, the live graph run as a horizontal swimlane timeline, and memory.
The graph in this shot is demo data and the token is redacted:

![DmuxAI web dashboard](docs/images/web-dashboard.png)

```bash
cd /path/to/project
dmuxai                          # web dashboard (default mode; attaches to a live dashboard if one is running)
dmuxai --new                    # start a separate web dashboard instead of reusing a running one
dmuxai --tui                    # interactive terminal UI
dmuxai -C /path/to/project      # run in /path/to/project from any directory (also --workspace-dir DIR)
dmuxai --web                    # explicit web mode (same as plain `dmuxai` when default mode is web)
dmuxai serve                    # view-only dashboard (no TTY needed)
dmuxai serve --port 0           # pick a free port
```

### Default web mode

Plain `dmuxai` starts in **web mode** by default (headless `--web` host, no TTY required). If a live web dashboard owned by your user is already running, running `dmuxai` in another project attaches that project in-process and prints its `?ws=<id>` URL without changing the active browser focus; pass `--new` to start a separate server instead.

Default mode resolution order: `--tui` / `--web` CLI flag > `DMUXAI_UI` (`web` or `tui`) > `[ui] default_mode` in `dmuxai.toml` > `web`:

```toml
[ui]
default_mode = "web"   # "web" (default) or "tui"

[web]
max_workspaces = 8     # workspaces hosted per dashboard (1..32, default 8)
```

### All projects view

The **All projects** view in the web dashboard lists every project of the current OS user across both the state directory (`conversations.sqlite3` and `workspace.json`) and the data directory (`runs/`), showing conversation counts, run counts, and active-run indicators. Selecting a project lets you inspect its conversations and runs read-only (with live SSE streaming for active runs). In `--web` mode, **Open project** attaches the project in-process and loads the selected conversation; in view-only `dmuxai serve` and for missing folders, the open action is disabled.

You can also set a default workspace and extra dashboard browse roots in your
user config (`~/.config/dmuxai/dmuxai.toml`; precedence is `-C` /
`--workspace-dir`, then `DMUXAI_WORKSPACE`, then user-config `[workspace] dir`,
then the current directory):

```toml
[workspace]
dir = "~/projects/my-repo"
browse_roots = ["~/projects", "/srv/repos"]
```

In `dmuxai --web`, click the `workspace` path in the dashboard header to validate
or browse directories and switch the running session to another workspace.

The dashboard binds `127.0.0.1` only and needs the per-start token printed at
startup; other origins/hosts are rejected. Binding elsewhere requires
`--bind ADDR --allow-remote` and prints a warning. On Linux (WSL included),
open the printed URL in the browser (`localhost` is forwarded).
Details: [SPEC-web-dashboard](docs/specs/SPEC-web-dashboard.md).

### Dashboard token

On the default **loopback** bind (`127.0.0.1:7420`), `dmuxai --web` and
`dmuxai serve` print a URL **without** `?token=` (for example
`dmuxai dashboard: http://127.0.0.1:7420/`). Any local process on the same machine can call the dashboard API without a
token. On Linux, peers whose TCP socket is visible in `/proc/net/tcp` with a
uid other than yours (and not root) are rejected. That is the default tradeoff so agents and curl can read `/api/*`
without copying a secret.

To restore the old behaviour (token on every `/api/*` request), set
`[web] require_token = true` in `dmuxai.toml`, export `DMUXAI_WEB_REQUIRE_TOKEN=1`,
set `DMUXAI_WEB_TOKEN`, or bind to a non-loopback address with `--allow-remote`.
When a token is required, the printed URL includes `?token=…`; treat that token
like a password.

**WSL2:** open `http://localhost:<port>/` from a Windows browser, or use the
second line `dmuxai dashboard (Windows): http://<wsl-ip>:<port>/` in WSL2 NAT
mode. Processes on the Windows host (and anything Windows forwards from the NAT
gateway) can use the API without a token; other peers on the WSL IP need the
token. Set `[web] trust_wsl_host = false` to disable the extra listener.

- The printed line can remain in **terminal scrollback**, tmux or screen logs,
  CI job output, and your shell's copy-paste buffer.
- When a token is present, opening the URL in a browser can store it in
  **browser history** (use a private window or clear `?token=` after load).
- **Redact** `?token=…` before sharing logs, screenshots, or bug reports.

`DMUXAI_WEB_TOKEN` pins a fixed token (32–128 characters of `A-Za-z0-9_-`) and
implies token-required mode. Use it only on a machine you trust; do not commit it
or paste it into public issues.

### Graph view

![Graph run as a horizontal swimlane timeline (demo data)](docs/images/graph-swimlane-dark.png)

A graph run can be shown as a horizontal swimlane timeline instead of the step
list (the **List / Graph** toggle is remembered per browser). Each runner has
its own horizontal lane with time running left to right along a time axis. Each
step is a card placed at its start time and sized by duration (overlapping cards
in one lane stack into sub-rows), with dependency arrows connecting cards across
or within lanes. Completed cards show a check, failed ones a cross with attempt
count, running cards pulse with a striped tail up to the vertical **now** line
(no animation with reduced motion), and pending cards are dashed with estimated
start times and durations. Click a card (or focus it and press Enter) to open
the detail overlay drawer with its runner, model, status, attempt, elapsed time,
job, last output lines, and changed files. Use the mouse wheel to zoom, drag to
pan, and **Fit** to reset. It updates live and also works in `dmuxai serve`.

### To-do board

![DmuxAI to-do board (serve mode, view-only)](docs/images/web-todo.png)

The dashboard also keeps a per-project to-do list (stored in the project's
DmuxAI database, so it survives restarts). Add, edit, check off or delete
to-dos in the browser, then send one to an agent (`Run` with an agent picked)
or through the graph planner (`Run as graph`). The to-do shows `running` while
the turn or graph runs, becomes `done` when it completes, and returns to
`open` with the error if it fails or is cancelled. Runs are refused while the
agent is busy or another graph is active, and they respect
`[graph] allowed_runners` and the agent's current mode.

`dmuxai serve` is view-only: you can manage to-dos but the run buttons are
disabled with a hint. Start `dmuxai --web` to run to-dos from the browser.

### Decision board

The **Board** view shows the user-level coordinator decision board across all
workspaces (cards needing your decision, items to check, and kanban lanes).
Click any card to open its detail popup with the plan steps, decision history,
and side chat.

To add a task in one call, give the board the prompt and let it plan:
`dmuxai board add -C <repo> --title "…" --kind feature --prompt - --json`
(prompt on stdin, `--detach` to return immediately; MCP `board_add` with
`prompt`). The board runs `dmuxai run --graph --plan-only` in that workspace and
attaches the plan; the card shows `Planning…` until it arrives. In
`dmuxai --web` the **New task** button opens the same form (title, kind,
workspace, prompt); it is hidden in view-only `dmuxai serve`. When the planner
was unavailable, the attached fallback plan is marked
`planner unavailable — fallback plan`.

In `dmuxai --web`, pressing **보내기** (Send, or Ctrl/Cmd+Enter) in the item chat
posts your message and asks the planner read-only, posting the answer in the
thread. With an empty box on a card that has no plan, the same button reads
**계획 세우기** (Make plan) and drafts a plan from the card title and description;
on a card with a plan, type feedback and use **계획 수정** (Ask & revise plan) to
generate a revised plan. Under **옵션**, check **Note only (no planner answer)**
to leave a store-only message for a waiting bot (`dmuxai board wait`) without
running an agent; in view-only `dmuxai serve`, **보내기** is always store-only.

In `dmuxai --web`, a Markdown file opened from the item popup (summary, thread
or Work session links) shows a chat beside the viewer with the item's messages
about that file. **Ask** (default) asks the planner with the file as context;
**Edit** asks the agent to change the file in the item's work session, then
reloads the viewer and lists the changed files in the thread. Edits never
approve plans or change the item's lane or decision. From a terminal, the
owner can run `dmuxai board ask <id> --edit --file <path> --text …`.

Configure `[board] planner = "<agent>"` (or `"<agent>:<model>"`) in your user
`dmuxai.toml` to choose which planner agent answers board questions; otherwise
the workspace's default routing is used. See
[docs/API.md](docs/API.md#decision-board) for CLI, MCP, and `[board]`
notification settings.

When the owner approves an item that has an attached plan, the deciding process
immediately starts a detached `board run` (`in_progress`) and notifies any
configured `[board]` hook with `bot`, `verdict`, and `auto_run: true`. Set
`[board] auto_run_on_approve = false` in your user config
(`~/.config/dmuxai/dmuxai.toml`) to opt out (default `true`). View-only
`dmuxai serve` never launches runs and logs `auto-run skipped: view-only dashboard`
to the item's thread.

For coordinator bots: after `board wait` returns an `approve` decision, check
the item's `lane`; if it is already `in_progress`, the board started the run —
do **not** call `board run` again (it would fail with a conflict). Only call
`board run` when `auto_run_on_approve = false` or `auto_run.started` is
`false`. Details: [docs/API.md](docs/API.md#decision-board).

While `dmuxai --web` is running, a wait that nobody has answered can notify the
same `[board]` receivers. Set `waiting_alert_minutes` in the user config
(default `10`; `0` turns the check off; the maximum is `10080`, seven days).
After that many minutes, a `needs_decision` item with no decision, a grill
interview round still waiting for an answer, or a pending spec review, sends
one `waiting_decision` event. A new item version, a new interview round, or a
new spec-review round can send another. The event
only informs: approving, rejecting, and answering stay human-only. Point
`notify_command` (one JSON object on stdin, not a shell) or `notify_webhook_url`
(one POST) at the receiver. Leave `notify_events` unset to include this event,
or list `waiting_decision` to allow it.

```toml
[board]
waiting_alert_minutes = 10
notify_command = ["notify-send", "dmuxai"]
notify_webhook_url = "https://example.test/hooks/board"
```

```json
{"schema":"dmuxai.board.event.v1","event":"waiting_decision","item_id":"b0123456789ab","title":"Ship the export","lane":"needs_decision","kind":"feature","bot":"coordinator","workspace_path":"/home/me/repo","by":"dmuxai","at_ms":1700000000000,"waited_minutes":10,"excerpt":"Which format should the export use?","dashboard_path":"/api/board/b0123456789ab"}
```

### Themes and colors

![Dashboard in the light theme with a custom accent](docs/images/web-dashboard-light.png)

The dashboard header has a Light/Dark/System theme switcher and an accent
color picker (with a reset); both are stored in the page's `localStorage`,
`System` follows the OS preference live, and they default from the config:

```toml
[web]
theme = "dark"        # "light" | "dark" | "system" (default: system)
accent = "#3b82f6"    # #rrggbb

[theme]               # TUI surface colors
background = "#0e1116"
foreground = "#dbe4ee"
border = "#232d3c"
accent = "#4aa8ff"

[theme.agents]        # text color per agent, custom agents included
opencode-glm = "#ff8800"
codex = "magenta"
```

Colors accept `#rrggbb` or the named terminal colors; invalid values become
config warnings and the built-in default is used. `NO_COLOR` (without
`force_color = true` or `DMUXAI_FORCE_COLOR=1`) keeps colors off. The
dashboard reuses the `[theme.agents]` agent colors for its agent chips.
Details: [SPEC-theme-colors](docs/specs/SPEC-theme-colors.md).

### Document preview and editing

The dashboard's Documents panel lists the workspace files (`GET /api/docs`),
shows a "Changed by agents" feed of what each agent turn created, modified or
deleted, and opens a preview pane (also directly via `#doc=<path>` links in
agent output). Markdown is rendered GitHub-style (tables, task lists, footnotes,
code highlighting) and is editable in a split view with live preview; plain
text, JSON, YAML, TOML, CSV and code files are editable in a plain editor. Save
uses a hash-based check, so a stale editor answers with a conflict offer to
reload or overwrite. Saved access is what the server grants in `dmuxai --web`.

HTML files are preview-only in an intentionally sandboxed frame (no scripts),
Office files (`docx`, `pptx`, `xlsx`, ...) are converted to PDF for preview
through LibreOffice (`soffice`; without it only a download is offered), and
binary files are download-only. `dmuxai serve` is read-only: editing is hidden
with a hint to start `dmuxai --web`. Details:
[SPEC-docs-preview](docs/specs/SPEC-docs-preview.md).

![Rendered Markdown preview](docs/images/docs-preview.png)

![Edit split view with live preview](docs/images/docs-edit-split.png)

In the TUI, workspace file paths in agent output are OSC 8 hyperlinks; a plain
left click opens the dashboard preview when `--web` runs, else the OS opener.

## Obsidian memory

DmuxAI can keep durable notes in an Obsidian vault and prepend them to every
agent's prompt (Cursor, AGY, Codex, opencode and any custom agent, graph
nodes included). It uses the same layout as the cursor-atomic-workflow
memory. Set `dir` if the notes already live somewhere else in the vault.

```toml
# ~/.config/dmuxai/dmuxai.toml (or the repo's dmuxai.toml, which wins per key)
[memory]
vault = "~/Obsidian/Vault"       # an existing directory; memory is off without it
dir = "memory"                   # default; relative to the vault, no ".."
# project = "my-repo"            # default: the workspace folder name
# inject = false                 # keep saving/searching, stop prompt injection
```

```text
<vault>/memory/
  human.md                 # about you
  projects/<project>.md    # this repo
  decisions/<name>.md
  gotchas/<name>.md
  queue/proposals.json     # agent proposals waiting for approval
```

Each note is one line, `- [YYYY-MM-DD] text` (at most 200 characters). Text
that looks like a password, token, API key or private key is refused. The
injected `<memory>` block is limited to 3000 characters (900 per section),
and it is only re-sent on a resumed session when it changed.

- **Save:** `/remember <text>` in the TUI (project note), or
  `/remember --human <text>`, `--decision <name> <text>`,
  `--gotcha <name> <text>`; or the Save button in the dashboard Memory panel.
- **Approve:** agents can only *propose* notes. Review them with `/memory`,
  then `/memory approve <id>` or `/memory reject <id>`, or use the
  Approve/Reject buttons in the dashboard.
- **MCP:** `dmuxai mcp-memory` is a stdio MCP server with `memory_search`,
  `memory_get_context` and `memory_propose`. DmuxAI does not pass MCP servers to
  agents. To use memory tools in an agent, register `dmuxai mcp-memory` in that
  agent's own MCP configuration:

  ```json
  {
    "mcpServers": {
      "dmuxai-memory": {
        "command": "dmuxai",
        "args": ["mcp-memory", "--workspace", "/path/to/repo"]
      }
    }
  }
  ```

  The subcommand reads `[memory]` settings from the specified workspace directory.
  Standalone use: `dmuxai mcp-memory --workspace DIR`, or override with
  `--vault PATH --dir DIR --project NAME`.

Details: [SPEC-obsidian-memory](docs/specs/SPEC-obsidian-memory.md).

### Memory CLI

`dmuxai memory` reads and writes the same memory from a script or an upper
agent (`-C DIR`, `--json` on every verb; memory not configured exits `3`):

```bash
dmuxai memory context [--project P]                  # the <memory> block
dmuxai memory search "query" [--limit N]             # entries with ids
dmuxai memory list [--target X]
dmuxai memory pending                                # queued proposals (with proposedBy)
dmuxai memory propose --text "..." [--target X]      # queue a proposal for a human
dmuxai memory add --text "..." --requester grok      # trusted requesters only: direct write
dmuxai memory edit --id e1a2b3c4 --text "..." --requester grok
dmuxai memory remove --id e1a2b3c4 --requester grok
```

`add`, `edit` and `remove` need `--requester R` (or `DMUXAI_REQUESTER`) with
`R` listed in the **user** config:

```toml
# ~/.config/dmuxai/dmuxai.toml (a workspace dmuxai.toml value is ignored)
[memory]
trusted_requesters = ["grok"]   # default: empty
```

They also refuse (exit `5`) inside a dmuxai agent run (`DMUXAI_RUN_ID` set).
Everyone else uses `memory propose`; approving or rejecting stays with the
human (dashboard or `/memory`). Lane writes never touch `human.md` and are
logged without the text to `queue/lane-log.jsonl`. Full reference:
[docs/API.md](docs/API.md#dmuxai-memory-memory-cli-and-trusted-write-lane-spec-grokbot-panel).

## Calling dmuxai from an agent

DmuxAI is usable without the terminal, from the repo it runs in. `--json` keeps
stdout machine-readable and sends diagnostics to stderr; `--progress` streams live
progress JSON lines to stderr while a turn runs:

```bash
dmuxai status --json                                  # agents (with last_output_at_ms, allowed, graph_allowed), to-dos, last graph, last event seq
dmuxai runners --json                                 # registered runners, admission, installation and model policy
dmuxai models [--agent ID] [--json]                   # available models and runner model policy
dmuxai run "summarize this repo" --agent agy --json   # one-shot; add --progress for live progress, --graph for the planner
dmuxai run "continue @run:12b3" --agent cursor --json # cite a run or conversation (@conv:<id>); @<path> is unchanged
dmuxai run "summarize this repo" --agent agy --requester bot --request-note "weekly summary" --json
dmuxai todo add "Write docs" --body "API.md first"
dmuxai events --follow --json                         # tail .dmuxai/events.jsonl (agent, activity, node, graph, todo)
dmuxai runs list --status failed --json               # recorded runs (same fields as GET /api/runs)
dmuxai runs list --status abandoned --requester bot --json
dmuxai runs show <run_id> --json                      # manifest, graph view, approval hint, progress tail, diff
dmuxai runs show <run_id> --patch                     # masked unified diff only (when captured)
```

`@run:<id>` and `@conv:<id>` cite an earlier run or conversation. The id may be exact or a unique prefix of at least 4 characters. A prompt accepts at most 3 references; each summary is clipped to 4000 characters and the injected block to 12000. The block is untrusted history, secret-masked, and is not stored on the turn. `@<path>` file tokens are unchanged.

`--requester NAME` and `--request-note TEXT` (or `DMUXAI_REQUESTER` /
`DMUXAI_REQUEST_NOTE`; a flag wins) tag who asked for a `run` or `todo run`
and why. The name is `^[a-z0-9][a-z0-9_-]{0,31}$` and `owner` is reserved.
The note is one line, at most 280 characters, and secret-masked. The tag is
stored on the run and shown by `runs list`, `runs show`, and `GET /api/runs`.
It is not sent to the agent. `todo run` takes the same two flags.

`abandoned` is a terminal run status (`error_kind: "abandoned"`).
`runs list`, `runs show`, `GET /api/runs`, and `dmuxai serve` startup mark a
run abandoned when a `running` or `active` process is gone (on Linux, the PID
plus the process start time; an old manifest without a start time only after
the PID is gone and the last progress is over an hour old), or when a newer
request in the same workspace and conversation replaced an
`awaiting_approval` run, or that pending plan is invalid. A live run is left
alone. Exit 7 followed by `--approve-plan-id` is unchanged. An
`awaiting_approval` run is not abandoned just because its process exited.
Non-Linux builds do not mark runs abandoned. Older binaries cannot load an
`abandoned` manifest.

After that, the status is visible as:

- `dmuxai runs` — second column of `id`, `status`, `created_at_ms` (this
  command prints the stored status; it does not itself reconcile)
- `dmuxai runs list` — `status` column `abandoned`, `error_kind` column
  `abandoned`; filter with `--status abandoned`
- `dmuxai runs show <id>` — `Status: abandoned` and `Error kind: abandoned`

`dmuxai status` is the workspace snapshot (agents, to-dos, last graph,
events). It does not list journal status `abandoned`.

MCP over stdio exposes the same operations as tools; most clients take a
command/args pair:

```json
{ "command": "dmuxai", "args": ["mcp"], "cwd": "<repo>" }
```

The server works on the repo named by `DMUXAI_WORKSPACE`, or on its working
directory when that is unset. Claude Desktop has no `cwd` field, so pass the
repo explicitly. These configs are **not yet tested with Claude Desktop
itself**. The shipped tool list is in
[docs/API.md](docs/API.md#3-mcp-server). New MCP tools are on hold
([docs/CORE.md](docs/CORE.md)).

Claude Desktop on Linux (`claude_desktop_config.json`):

```json
{
  "mcpServers": {
    "dmuxai": {
      "command": "dmuxai",
      "args": ["mcp"],
      "env": { "DMUXAI_WORKSPACE": "/home/<user>/repo" }
    }
  }
}
```

Claude Desktop with dmuxai inside WSL (`--cd` sets the repo):

```json
{
  "mcpServers": {
    "dmuxai": {
      "command": "wsl.exe",
      "args": ["-d", "Ubuntu", "--cd", "/home/<user>/repo", "--", "dmuxai", "mcp"]
    }
  }
}
```

`wsl.exe ... -- dmuxai` does not run your shell profile. If `dmuxai` (for
example `~/.local/bin`) or the agent CLIs and their environment variables are
only set up in `~/.bashrc` or `~/.profile`, run it through a login shell
instead: `"args": ["-d", "Ubuntu", "--cd", "/home/<user>/repo", "--", "bash",
"-lc", "dmuxai mcp"]`.

To drive a dashboard that is already running, read the discovery file it writes
(`.dmuxai/web.json`: `base_url`, `port`, `pid`, `token`) and call the
token-authenticated HTTP API:

```bash
TOKEN="<token from .dmuxai/web.json>"
curl -s -H "Authorization: Bearer $TOKEN" "http://127.0.0.1:7420/api/state"
# Snapshot includes `turn`: { state, conversation_id, graph_id?, since_ms }.
# Poll `turn.state` — use `awaiting_approval` (not agent `run.state` `done`) when a plan waits for approve/reject.
```

With `dmuxai --web` the dashboard's Chat panel does everything the TUI does:
prompt box (Enter sends, Shift+Enter adds a line), streaming transcript,
agent, model, and effort pickers, every slash command (buttons or Ctrl+K), cancel,
new/load conversation and share. Agents can drive the same actions through
`POST /api/command`.

Full reference: [docs/API.md](docs/API.md) — CLI, HTTP, MCP, events and `[notify]`.

## Cursor and VS Code sidebar

The editor extension in [`editors/vscode`](editors/vscode) opens a DmuxAI chat
view in Cursor first, and the same package loads in VS Code. It attaches to the
live `dmuxai --web` session, so the sidebar and the web Chat show the same
conversation. The header **Runners** button opens an in-extension panel for
install/login status and enable switches without leaving Cursor. Cursor's own chat talks to DmuxAI through the shipped
`dmuxai mcp` server. **DmuxAI: Register Cursor MCP** writes `.cursor/mcp.json`.
No new MCP tools are added. Plan approval stays a human click in the sidebar or
the dashboard. Interview answers, confirm revisions, and plan or SPEC feedback
are typed in the main chat composer. Gate cards only show compact actions such
as `yes`, Confirm, Approve, and Cancel.

On Windows the runtime is WSL. Leave `dmuxai.wslDistro` empty to auto-detect the
distro. A Windows-drive folder such as `C:\Users\me\proj` is mapped to
`/mnt/c/Users/me/proj`; the native WSL filesystem is still faster. Native
Windows is unsupported.

During a graph run, the conversation tree lists executable steps such as
`step-1 구현`. Selecting a step shows that node's live tool logs and agent
output. The main conversation keeps the user request, interview/SPEC/plan
text, and short step start/completion lines.

The header `채팅 | 할일` tabs switch the same sidebar and full view between
chat and the current workspace Todos plus Decision Board items. `할일` lists
title, status or lane, and source, with `전체 / 진행 중 / 대기 / 완료`
filters. Click a row for detail, open a Board item's linked session, or press
`실행` to start an open Todo or a runnable Board item. The extension host
calls the dashboard; the webview never receives the dashboard token.

## Attach any agent CLI

Built-in runners are Cursor (id `cursor-agent`; legacy `cursor` is still accepted on input), AGY and Codex. **Any other headless
agent CLI** (opencode, hermes, pi, Claude Code, ...) is attached with an
`[[agents.custom]]` block in `dmuxai.toml` (repo) or `~/.config/dmuxai/dmuxai.toml`
(user) — no Rust code. In a repo `dmuxai.toml`, custom agents require `dmuxai trust`
before execution. Custom agents show up in `/agent` and F2, keep conversation
continuity via their session id, and can run graph nodes:

```toml
[[agents.custom]]
name = "opencode-glm"
command = ["opencode", "run", "--format", "json", "-m", "{model}", "{prompt}"]
default_model = "opencode/glm-5.3-flash-free"
output = "jsonl"                  # required for --format json
text_path = "/part/text"
text_when = { path = "/type", equals = "text" }
text_mode = "last"                # default: final text block after tools; use "concat" to keep every part
session_id_path = "/sessionID"
resume_arg = ["--session", "{session_id}"]

[graph]
allowed_runners = ["agy", "opencode-glm"]   # restrict which runners graph nodes may use
```

More fields and ready-made presets: [docs/agents/custom-agents.md](docs/agents/custom-agents.md),
[docs/agents/presets.toml](docs/agents/presets.toml).

## MCP servers (dashboard and imports)

Define MCP servers under `[[mcp.servers]]` in `~/.config/dmuxai/dmuxai.toml`
(user) or workspace `dmuxai.toml` (which requires `dmuxai trust`). A repo `dmuxai.toml` overrides an entry with the same `name`, and
`enabled = false` removes it from the merged list.

DmuxAI does not pass MCP servers to agents; every agent configures MCP tools in its
own native configuration. `[[mcp.servers]]` is used only by the web dashboard:
- Displaying the configured MCP server list (`GET /api/mcp/servers`).
- Importing Jira issues or Confluence pages into to-dos (`POST /api/import`) when configured with `kind = "jira"` or `kind = "confluence"`.

The `runners` allow-list key in `[[mcp.servers]]` and the `{mcp_config}` placeholder in custom agent commands are deprecated and ignored with a warning.

Secrets are env var names only (`{ env = "VAR" }`); values are never stored, logged, or shown by the dashboard, and a missing env var disables that server with a warning.

```toml
[[mcp.servers]]
name = "everything"                  # stdio transport
command = "npx"
args = ["-y", "@modelcontextprotocol/server-everything"]

[[mcp.servers]]
name = "atlassian"                   # example config only: DmuxAI never
url = "https://mcp.atlassian.com/v1/mcp"   # connects to anything on its own;
kind = "jira"                        # this is the remote Atlassian MCP over
headers = { Authorization = { env = "ATLASSIAN_MCP_AUTH" } }   # streamable HTTP
```

With a `kind = "jira"` or `"confluence"` server configured, the to-do board shows an Import form that pulls issues or pages into to-dos (read-only; re-importing updates instead of duplicating). Details:
[SPEC-web-dashboard](docs/specs/SPEC-web-dashboard.md).

The MCP client never follows HTTP redirects (so auth headers cannot leak to
another host), runs stdio servers in their own process group and kills the
whole group on timeout or exit, and bounds every request with a timeout.

### Jira links on to-dos

Set a base URL once and a to-do can carry a Jira ticket:

```toml
[todo]
jira_base_url = "https://example.atlassian.net"
```

Type a key such as `PROJ-123` in the add form's **Jira ticket** field and the
link becomes `https://example.atlassian.net/browse/PROJ-123`; paste a full
Jira URL and the key is extracted. Linked cards get a thin ticket strip on
top (key link, status chip, assignee or Unassigned, imported/manual tag, link
host); cards without a link show a dashed **+ Jira** button. Only `http`/`https`
links are accepted (validated on the server) and they open in a new tab with
`rel="noopener noreferrer"`. Importing Jira issues over MCP fills the key,
link, status, and assignee, and re-importing updates the card instead of
duplicating it. The screenshot below uses the built-in mock MCP server and
fake fixture data only.

![To-do cards with Jira ticket strips (mock data)](docs/images/web-jira.png)

### Jira tickets in the To-dos sidebar (read-only)

The To-dos tab can also list your Jira Cloud tickets in a collapsible
**Jira** group. Put this in your **user** `dmuxai.toml` (a repo `dmuxai.toml`
`[jira]` table is ignored until the workspace is trusted):

```toml
[jira]
base_url = "https://example.atlassian.net"
email = "you@example.com"
# optional:
# jql = "assignee = currentUser() AND statusCategory != Done ORDER BY updated DESC"
# max_results = 50
# token_env = "DMUXAI_JIRA_TOKEN"
```

Then export a Jira API token in the environment that starts dmuxai, for
example `export DMUXAI_JIRA_TOKEN=...`. The token is read only from that
variable; dmuxai never writes it to config, logs, errors, or the browser.
dmuxai only reads Jira (`/rest/api/3/search/jql`, with `/rest/api/3/search`
as a fallback) and caches results for 60 seconds; the refresh button forces a
new fetch. Each ticket has **Open in Jira**, **Copy to to-do**, and **Start
task**, which opens a new conversation with the key and summary in the draft
but does not send it.

> **Privacy:** once you send ticket text to an agent, it leaves your machine
> and goes to that agent's model provider. Pick a model your organization
> allows for that content before you press Send.

## Requirements

The release binary does not require Rust, Cargo, or Git; coding-agent CLIs
remain independently installed and authenticated tools.

- Codex CLI, authenticated with `codex login`
- Cursor Agent CLI, authenticated with `cursor-agent login`
- AGY CLI with a working account/configuration

`dmuxai runners status` reports install, version, and login state for
cursor-agent, agy, and Codex. Installed CLI status can also be checked with:

```bash
codex --version
codex login status
cursor-agent --version
cursor-agent status
agy --version
agy models
opencode --version
claude --version
pi --version
```

## Install and run in any project

Native Windows is not supported for now; use WSL (Linux). See
[Linux / WSL release binary](#linux--wsl-release-binary) or
[Build from source](#build-from-source).

### Build from source

Rust **1.89+** (MSRV, matching `rust-version` in `Cargo.toml`) and Cargo are
required only when building from source:

```bash
cargo install --path . --locked --force
```

Conversations remain scoped by the canonical project path.

You can start multiple DmuxAI windows from the same project at the same time.
When another live DmuxAI window already owns that workspace, a new window
starts in its own conversation and provider processes; the existing workspace
conversation list remains available from `/conversations` or `F3`.

Generated workspace state lives in `.dmuxai/` (dashboard discovery file and
token, event log, graph/task state, skill caches, notify log and image
attachments). When DmuxAI creates that directory it also creates
`.dmuxai/.gitignore` containing `*`, so `git add` does not stage this state.
DmuxAI does not edit your project root `.gitignore` and never overwrites an
existing `.dmuxai/.gitignore`.

## First run

DmuxAI needs no configuration to start. Run `dmuxai` in a project folder:

- **Built-in runners:** Cursor (`cursor-agent`), AGY (`agy`) and Codex (`codex`)
  are always offered. Each needs its own CLI installed and signed in.
- **opencode:** when the `opencode` executable is on `PATH` (or
  `DMUXAI_OPENCODE_BIN` names one), DmuxAI adds an `opencode` runner. It follows
  the free-model policy: only models matching `^opencode/.*-free$` are offered,
  and the first one listed by `opencode models` is used by default. If the
  listing fails, times out after 10 seconds, or has no free model, the runner
  still appears, and choosing it or sending a prompt shows the policy message.
  The built-in opencode runner takes no graph nodes unless you list `opencode`
  in `[graph] allowed_runners`.
- **Override:** an `[[agents.custom]]` entry named `opencode` in `dmuxai.toml`
  replaces the built-in runner with your own command and model policy.
  `[agents] builtin_opencode = false` hides it.
- **grok:** when `grok` is on `PATH`, `DMUXAI_GROK_BIN` names an existing file,
  or `~/.grok/bin/grok` is executable, DmuxAI adds a `grok` runner. Models must
  match `grok-*` and must not contain `fast`. The default is `grok-4.7`. A
  logged-out CLI still lists the runner, and choosing it or sending a prompt
  asks you to run `grok login`. `[agents] builtin_grok = false` hides it. An
  `[[agents.custom]]` entry named `grok` replaces the built-in runner. The
  built-in grok runner takes no graph nodes unless you list `grok` in
  `[graph] allowed_runners`.
- **Same agent, several conversations:** `[agents] max_sessions_per_agent`
  (default 3, range 1..8) is how many conversations may run one agent at the
  same time. At the limit a new conversation is told to wait or pick another
  agent. An extra session that sits idle for 10 minutes is stopped; the
  agent's startup session is not.

To start from a commented config that lists the runners it detected:

```bash
dmuxai init                # user config: ~/.config/dmuxai/dmuxai.toml
dmuxai init --workspace    # ./dmuxai.toml, for this project only
```

`dmuxai init` refuses to overwrite an existing file unless you add `--force`.
It prints the path it wrote and the runners it found on `PATH`.

### Configuration path and precedence

DmuxAI locates user configuration using the following precedence:
1. `--config <path>` command-line flag
2. `DMUXAI_CONFIG` environment variable
3. `$XDG_CONFIG_HOME/dmuxai/dmuxai.toml`
4. `~/.config/dmuxai/dmuxai.toml` (via `HOME`)

An explicit config path passed via `--config` or `DMUXAI_CONFIG` that does not exist exits immediately with status `2` (`config file not found: <path>`).

Because `--config` and `DMUXAI_CONFIG` select the config file directly, pointing DmuxAI at a separate configuration no longer requires `XDG_CONFIG_HOME` isolation (which previously broke tool credentials such as `gh` or `git` in agent subprocesses). Workspace `dmuxai.toml` still overrides user configuration per key, subject to workspace configuration trust (`dmuxai trust`) for restricted execution settings.

## Linux / WSL release binary

Each release publishes bare x86_64 Linux binaries —
`dmuxai-<version>-x86_64-linux-musl` (statically linked; runs on any x86_64
Linux distro, including WSL) and `dmuxai-<version>-x86_64-linux-gnu` — along
with `SHA256SUMS`. Download a pinned release version and verify its checksum:

```bash
VERSION=0.5.1   # no leading "v"; check https://github.com/donggrri/dmuxai/releases for the latest
curl -LO "https://github.com/donggrri/dmuxai/releases/download/v${VERSION}/dmuxai-${VERSION}-x86_64-linux-musl"
curl -LO "https://github.com/donggrri/dmuxai/releases/download/v${VERSION}/SHA256SUMS"
sha256sum -c --ignore-missing SHA256SUMS
```

Then install the binary into `~/.local/bin`:

```bash
mkdir -p ~/.local/bin
install -m 0755 "dmuxai-${VERSION}-x86_64-linux-musl" ~/.local/bin/dmuxai
```

If `~/.local/bin` is not on your `PATH`, add it, for example in `~/.bashrc`:

```bash
export PATH="$HOME/.local/bin:$PATH"
```

Then check the install:

```bash
dmuxai --version
```

To update later, run `dmuxai self-update`: it downloads the latest release (or
`--version X.Y.Z`), verifies it against `SHA256SUMS`, and replaces the running
binary. `dmuxai self-update --check` only reports whether a newer release
exists (exit `0` up to date, `10` update available). The release assets are
named without the `v` (`dmuxai-0.5.1-...`), while the tag and download path
keep it (`/releases/download/v0.5.1/`).

## Run from source

```bash
cd /path/to/DmuxAI
cargo run

# Open another project without changing directories:
DMUXAI_WORKSPACE=/path/to/project cargo run
```

Controls:

- Type or paste: edit the prompt
- `/image <path>` or paste a single image path (`png`, `jpg`, `webp`, max 10 MiB each): attach files for the next prompt; attachments appear in the prompt title bar
- `Backspace`: delete the previous character
- `Enter`: send to the selected agent
- Type `/`: preview matching slash commands; use `Up` / `Down` and `Enter` or `Tab`
- `/agent`: open the active-agent picker, then use `Up` / `Down` and `Enter`
- `/effort`: choose a supported Codex reasoning effort for later turns
- `/status`: show Codex model/effort plus available token activity and rate limits
- `/new [title]`: create and switch to a durable conversation
- `/conversations` or `F3`: list and load conversations for the current workspace
- `/resume <id-prefix>`: load one conversation by a unique ID prefix
- `/summarize`: compress the completed shared context for the selected agent
- `/share <codex|cursor-agent|agy>`: optionally replay a context import to one agent; ordinary turns are shared automatically (legacy `cursor` alias accepted)
- `/quit`: stop owned child processes, restore the terminal, and exit
- `F2`: load and open that agent's model picker
- Model picker `Up` / `Down`, `Enter`, `Esc`: move, select, or close; on Codex,
  `Tab` selects the highlighted model and opens its effort picker
- Mouse wheel: scroll the chat history without changing the active agent
- Drag across Chat text: highlight and copy the selected text to the system clipboard
- Drag the prompt pane's top border: resize the chat/prompt height ratio
- `Ctrl+C`: cancel the selected agent's active turn
- `Esc`: close an open picker or slash preview; otherwise keep the application running

`/agent` changes which adapter receives the next prompt. Within a DmuxAI
conversation, each provider keeps its own native thread/session binding, while
completed turns are automatically projected into the next request for every
agent. Merely switching agents no longer requires `/share`; the command remains
available only for an explicit replay when desired.
The active agent is shown in the bottom status line; the agent list appears only
inside the `/agent` picker instead of occupying a permanent sidebar.

Model catalogs are loaded lazily only when `F2` is pressed. The chosen model is
kept separately for each agent and passed to subsequent turns. A CLI can list a
model that the current account or team policy does not permit; that provider
error is shown in chat so another model can be selected.

For Codex, `/effort` loads the selected model's advertised reasoning-effort
options and applies the selected value to subsequent turns. In the model picker,
press `Tab` to choose effort for the highlighted model. Changing an idle agent's
mode retires only that agent's native session; the next prompt opens a new
mode-scoped session with DmuxAI's completed shared context. During a Codex turn,
DmuxAI shows concise transient progress for commands, MCP calls, file changes,
searches, and other supported tool items. `/status` displays provider-reported
token activity and quota windows when the current Codex authentication supports
those fields; unavailable fields are labeled rather than estimated.

DmuxAI stores the canonical transcript, turns, provider bindings, context
checkpoints, and runtime-session ownership in SQLite. When no other live window
is using the current workspace, restart restores the latest conversation and
resumes a valid provider-native session. A new window started beside a live
peer receives a fresh conversation, while all completed workspace conversations
remain selectable. If no valid native session covers the common conversation
head, DmuxAI injects the shared rolling summary and recent completed turns from
all agents into a fresh session. The full transcript is retained; summarization
only changes the bounded context projection sent to the provider.

The database is stored at
`$XDG_STATE_HOME/dmuxai/conversations.sqlite3` when `XDG_STATE_HOME` is
set, or `~/.local/state/dmuxai/conversations.sqlite3` otherwise. Conversations
are scoped by the canonical current workspace path.

## Runner fallback

A runner can hand a failed turn to the next runner/model in an ordered chain:

```toml
[runners.agy-flash]
fallback = ["agy-flash:gemini-3.8-flash-low", "opencode-step"]
stall_timeout_secs = 240   # 0 disables the no-progress timer
stall_api_retries = 3      # 0 disables
```

`[runners.<id>]` and `[runners.default]` accept `fallback = ["<runner>", "<runner>:<model>", ...]`
(runner ids like `cursor-agent` (`cursor` alias), `agy`, `codex`, `opencode`, `grok`, or a custom agent name; model optional;
another model of the same runner is allowed). An empty `fallback = []` disables the default chain
for that runner; missing/empty means old behaviour. Workspace `dmuxai.toml` replaces the user entry
per runner id. Invalid targets (unknown runner, disallowed model, duplicates) are dropped with a
config warning.

Fallback triggers: `stalled`; `model_unavailable` (quota/unavailable); provider/process-exit errors
whose message looks like quota/429/rate limit, auth expired/401/403/not logged in, transient
provider/network errors, or a runner that could not start. It never triggers on user cancel,
permission denied, total timeout, plain idle, or normal task failures (tests failing, empty reply,
plan-only, refusal).

Stall detection runs inside the agy and custom command adapters only when the runner has a
non-empty chain: no model progress for `stall_timeout_secs` (keepalive lines do not count; the
timer pauses while a tool runs), or `stall_api_retries` consecutive `API error (attempt N)`
retry lines. Custom agents may set `stall_keepalive = "<regex>"` for keepalive-only stdout lines.
ACP runners (codex/cursor-agent/grok acp) have no stall detection.

One pass through the original runner's chain per user turn; exhausted chains fail normally with a
"fallback chain exhausted" line. Internal turns (planner, judge, triage, replan, summary) do not
fall back.

## Safety and platform behavior

Every user turn runs in **agent mode** (former Implement-equivalent CLI flags).
Internal judge, plan, and replan turns use read-only provider flags only; they
are not selectable from the UI.

| Turn | Codex | Cursor (legacy) | Cursor (ACP, Linux) | AGY |
| --- | --- | --- | --- | --- |
| User (agent) | workspace-write sandbox | `--force --sandbox enabled` | `cursor-agent acp …` | `--mode accept-edits --dangerously-skip-permissions` (no `--sandbox`) |
| Internal read-only | read-only sandbox | `--mode ask` | ACP with read-only policy | `--mode plan --sandbox` |

Agent turns may modify project files (inside the provider workspace/sandbox for
Codex and Cursor). On AGY write turns, DmuxAI adds `--dangerously-skip-permissions`
and omits `--sandbox` because headless AGY auto-rejects tools it cannot prompt
for (such as `run_command`), and its sandbox causes commands like `cargo` to fail
with read-only filesystem errors. DmuxAI never enables Codex `danger-full-access`,
Cursor's unsandboxed mode, or AGY's `--dangerously-skip-permissions` on read-only
turns (AGY read-only turns always pass `--mode plan --sandbox`).

On **Linux**, **grok** defaults to **ACP** (`[agents] grok_protocol = "acp"`).
**Cursor** defaults to **legacy** stream-json (`[cursor] protocol = "legacy"`)
because Cursor ACP currently exposes fast-only composer models; set
`protocol = "acp"` for `cursor-agent acp` (DmuxAI refuses stuck fast models).
Set `grok_protocol = "legacy"` to keep grok streaming-json argv. **ACP is
supported on Linux only** in this release.

Executable overrides:

- `DMUXAI_CODEX_BIN`
- `DMUXAI_CURSOR_BIN`
- `DMUXAI_AGY_BIN`

Prompts are written to child stdin; prompt text is never assembled into
shell command strings (`/bin/sh` included).

### Cursor latency

DmuxAI adds no measurable overhead to Cursor turns; the cold start latency is `cursor-agent`'s own process startup before it reads stdin. In interactive mode (TUI and web dashboard), DmuxAI pre-starts the next `cursor-agent` process in its own process group with piped stdin while you type or review the prior response, hiding an indicative ~1.4–2.1 s of measured cold start latency (the effective reduction depends on typing and idle time between turns).

Pre-warming is enabled by default in interactive sessions and can be configured under `[cursor]`:

```toml
[cursor]
prewarm = true              # set to false to disable pre-start
prewarm_idle_secs = 300     # idle timeout in seconds before unprompted warm processes are reaped
```

## Plugins

Third-party plugins live in `$XDG_CONFIG_HOME/dmuxai/plugins/<name>/` (or `~/.config/dmuxai/plugins/<name>/`). Each directory has a `plugin.toml` with `protocol = 1`.

Author guide: [docs/PLUGINS.md](docs/PLUGINS.md).

```text
dmuxai plugin install <path|tarball|git-url> [--rev REV] [--sha256 HEX] [--name NAME] [--replace]
dmuxai plugin remove <name>
dmuxai plugin list
dmuxai plugin info <name>
dmuxai plugin trust <name>
dmuxai plugin untrust <name>
dmuxai plugin enable <name>
dmuxai plugin disable <name>
dmuxai plugin doctor
dmuxai plugin new <name> --kind command|hook|service [--lang sh|python] [--dir DIR]
dmuxai plugin check <path> [--run] [--json]
```

`plugin install` copies a directory, a `.tar` / `.tar.gz` / `.tgz` archive, or an `https://` or `ssh://` (or scp-form) git URL into that directory. The copy is checked before it is kept: `..` and absolute archive paths, absolute symlinks, symlinks that leave the tree, hardlinks, device/FIFO/socket files, setuid/setgid files, and an `exec.command[0]` that resolves outside the tree are rejected, as is a tree over 64 MiB or 4096 files. `--sha256` checks a tarball. A git URL is cloned with `--depth 1`, no submodules, `core.hooksPath=/dev/null`, and `protocol.allow` limited to https and ssh; `file://`, `ext::`, and a URL that starts with `-` are rejected. The plugin is installed untrusted. On a terminal, install continues into `plugin trust`; otherwise it prints `dmuxai plugin trust <name>`. Installing over an existing name needs `--replace` (the new tree is untrusted again). `plugin install` (including `--replace`) and `plugin untrust` are refused while `DMUXAI_RUN_ID`, `DMUXAI_PLUGIN_NAME`, or `DMUXAI_AGENT_PTY` is set. A source on a WSL Windows drive (`/mnt/<letter>/`) is refused. `plugin remove` deletes the directory, its trust record, and its `[plugins.<name>]` table.

`plugin new` writes a skeleton outside the installed plugin directory. `plugin check --run` executes a temporary copy and does not trust or install the plugin. `--kind service` is refused until service plugins land.

`plugin trust` asks you to type `yes` on a terminal. A pipe, a flag, or an environment variable cannot approve. Trust is refused while `DMUXAI_RUN_ID`, `DMUXAI_PLUGIN_NAME`, or `DMUXAI_AGENT_PTY` is set. A hand-edited `trusted-plugins.json` is reported by `plugin doctor` and treated as untrusted. A trusted plugin runs from a private snapshot of its directory. Its environment is cleared and rebuilt; dashboard tokens, `DMUXAI_CONFIG`, and runner API keys are not passed through.

`list`, `info`, and `doctor` accept `--json`. `dmuxai <command>` runs a trusted, enabled plugin command and returns its exit code. `dmuxai help` lists those commands under `Plugins:` when any plugin is installed.

Third-party plugin: it runs with your user rights. dmuxai does not sandbox plugins in this version. Permissions are not an OS sandbox and this version has no CPU or memory limits: a trusted plugin runs with your privileges and can read your files. Permissions are informational in this version: they are shown and pinned, not enforced; a plugin can also read core data through the dmuxai ... --json CLI, which is not limited by [permissions].

## Agent graph orchestration (default)

Graph engineering is always on. See [docs/specs/SPEC-plan-gate.md](docs/specs/SPEC-plan-gate.md)
and [docs/API.md](docs/API.md). For each normal prompt the **selected agent** judges
(simple → one implement node and run; complex → strict JSON plan, then
`awaiting_approval`).

- `/plan <prompt>` — plan first (skips judge), same approval gate as complex.
- `/direct <prompt>` — selected agent only, no judge (`triage.source: override`).
- `/spec <prompt>` — selected agent spec-first run with no confirmation question (interactive opt-in).
- `/debug <bug>` — selected agent only, no judge, with a built-in prompt that reports reproduce, root cause, minimal fix, and verify (issue #484).
- `/graph continue` — resume after a sensitive step gate (merge/DB/auth-class jobs).
- `/graph override <node> <runner> <model-id>` — change a pending node's runner/model.
- `/graph approve`, `/graph edit <feedback>`, `/graph reject`, `/graph replan [note]` —
  plan decisions (TUI; dashboard has Approve, Edit with feedback, Reject, **Replan**).

While a plan waits: edit tasks (rename, split, merge, delete, move up/down). The
dashboard shows a task checklist next to the swimlane; the TUI graph line shows
`tasks <done>/<total>`. Replans may change **pending** tasks only, triggered by node
failure after retries, a final line `DMUXAI_REPLAN: <reason>`, `/graph replan`, or
dashboard Replan.

Runs persist under `.dmuxai/graphs/`. Optional `[graph] tasks_file = true` writes
`.dmuxai/tasks/TASKS-<run id>.md`. The `[graph] enabled` key is deprecated and
ignored (warning once per settings load).

**Headless `dmuxai run`:** same judge/plan path unless `--agent` is set. Without
`--approve-plan`, a complex plan is printed (JSON or one line per step), the record
is saved `cancelled` with `approval required (headless)`, exit **7**. Text output
shows the plan hash, one line per step, and
`approve: dmuxai run <prompt> --graph --approve-plan-id <hash>`; JSON `error_kind`
is `plan_approval_required`. With
`--approve-plan`, approve with `decided_by: cli` and run through. Sensitive gates
save `waiting_gate` and exit **7** unless you pass `--allow-sensitive`, or you set
`--agent` together with `--approve-plan` on a one-step explicit-agent run (both
confirm the sensitive gate). `--graph` selects the graph planner (required with
`--plan-only` and `--approve-plan-id`). JSON output includes `triage`
and `plan`. Questions, greetings, short prompts, casual chat, and read-only requests
(explain/summarize/list …, 설명/요약/알려줘 …) without a write verb run as one
plain turn; pass `--no-spec-first` to force a plain turn. Interactive TUI, web,
and Cursor sidebar sessions ask before a write request enters spec-first;
`/spec <prompt>` skips that question. Headless `dmuxai run` keeps auto spec-first. A spec review that is rejected, times out, or is cancelled still exits 1, with `error_kind` `spec_rejected`, `spec_review_timeout`, or `spec_review_cancelled`.

Headless `--model M` (requires `--agent`): validated with the runner/model policy;
a disallowed model is rejected before any turn starts (exit **5**; usage errors such as
a missing value exit **2**), and the accepted model is echoed in `triage.model`.

```toml
[graph]
max_parallel = 2
max_retries = 2
```

### Graph allowed runners and user-level config

A machine or workspace can constrain which runners are permitted to execute graph nodes with `allowed_runners`:

```toml
[graph]
allowed_runners = ["agy", "opencode"]
```

A machine can exclude Cursor from the graph globally across all workspaces by setting `[graph] allowed_runners = ["agy", "opencode"]` in the user-level configuration (`cursor-agent` in the list is the same runner):
- `$XDG_CONFIG_HOME/dmuxai/dmuxai.toml` (fallback `~/.config/dmuxai/dmuxai.toml`)

Exception: when `allowed_runners` is unset, every runner may take graph nodes
except the built-in opencode and grok runners (see [First run](#first-run)).
List `opencode` or `grok` explicitly to allow that runner.

User-level configuration is read first, and any keys in the workspace `dmuxai.toml` override user configuration per key. Restricted execution keys in a workspace `dmuxai.toml` require trust via `dmuxai trust` (or `DMUXAI_TRUST_WORKSPACE_CONFIG=1`).

### Stage skills

Map Agent Skills (folders containing `SKILL.md`) to graph stages in `dmuxai.toml`
with `[stages.<stage>]` and optional `[skills.sources]`:

```toml
[skills.sources]
grill-me = { git = "https://github.com/mattpocock/skills", subdir = "grill-me", rev = "<40-char-commit-sha>" }
local-review = { path = "./skills/review-checklist" }

[stages.planner]
skills = ["grill-me"]
```

For git sources, use `git`, a full 40-character `rev` SHA, and optional `subdir`
to point at a subfolder inside the repository (never combine `path` and `git`).
Sync and approve pinned git sources with `dmuxai skills [list|sync|approve <source>]`
(or `/skills` in the TUI). Details: [SPEC-stage-skills](docs/specs/SPEC-stage-skills.md).

## Custom headless agents

Any headless agent CLI (opencode, hermes, pi, ...) can be added via `[[agents.custom]]`
in `dmuxai.toml` — no Rust code. Custom runners appear in `/agent` and F2, keep their own
chat color, and can act as graph runners. See
[docs/agents/custom-agents.md](docs/agents/custom-agents.md) for the fields and
[docs/agents/presets.toml](docs/agents/presets.toml) for ready-made presets.

`NO_COLOR` disables chat colors unless `DMUXAI_FORCE_COLOR=1` is set.

## Image attachments

Attach `png`, `jpg`, or `webp` files (10 MiB per file) before sending a prompt:

- `/image path/to/screenshot.png`
- Paste a single filesystem path into the prompt area
- Mention supported paths in the prompt text (for example `see ./ui.png`)
- Press Ctrl+V or Alt+V with a PNG image in the clipboard

Attached files are copied under `.dmuxai/attachments/` in the workspace. Clipboard
images are saved there as `clip-<uuid>.png`. The prompt title shows `[Image #1]`
chips until the turn is sent successfully.

Cursor and AGY have no `--image` CLI flag, so their prompts carry `@<path>`
tokens appended to the prompt text; Codex keeps `@path` references in the turn
text (the app-server JSON has no separate image field in DmuxAI today).

## Verify

```bash
cargo fmt --check
cargo test --all-targets
cargo clippy --all-targets --all-features -- -D warnings
rustup target add x86_64-unknown-linux-gnu
cargo clippy --target x86_64-unknown-linux-gnu --all-targets --all-features -- -D warnings
```

Before a PR run `scripts/gate.sh` (add `--browser` for UI changes).

## Delivery workflow

프로젝트 방향: [비전과 3단계 로드맵](docs/VISION.md).

All behavior changes follow `Spec -> Plan -> Execute -> Review -> Test`.
The current product contract and test traceability matrix are in
[docs/specs/DMUXAI-BASELINE.md](docs/specs/DMUXAI-BASELINE.md); start a new
feature from [docs/templates/FEATURE-SPEC.md](docs/templates/FEATURE-SPEC.md)
and follow [docs/WORKFLOW.md](docs/WORKFLOW.md).
Planned work and its status are on the [roadmap](docs/ROADMAP.md) (with a
GitHub milestone per release).

Real-provider smoke tests are ignored in the ordinary suite because they need
installed, authenticated CLIs and make real model requests:

```bash
cargo test real_codex_app_server_handshake -- --ignored --nocapture
cargo test real_codex_turn_streams_to_completion -- --ignored --nocapture
cargo test real_codex_turn_can_be_interrupted -- --ignored --nocapture
cargo test real_cursor_turn_streams_to_completion -- --ignored --nocapture
cargo test real_agy_turn_streams_to_completion -- --ignored --nocapture
```

The Cursor smoke test currently names a model allowed by this development
machine's team policy. If that catalog changes, update the ignored smoke-test
model without hard-coding it into production selection behavior.

## Architecture

```text
TUI / keyboard
    -> ConversationEngine
    -> SQLite WAL: runtime_sessions / conversations / turns / messages
        -> per-process session heartbeat and turn ownership
        -> provider bindings by (conversation, agent)
        -> agent-specific summary checkpoint + recent tail
    -> bounded command mpsc (8 per agent)
        -> Codex actor
            -> persistent App Server JSONL process
        -> Cursor actor
            -> one headless NDJSON process per turn
            -> resume with provider session_id
        -> AGY actor
            -> one headless NDJSON process per turn
            -> resume with provider conversation_id
    -> bounded AgentOutput mpsc (64 shared)
    -> provider-independent AgentEvent
        -> correlated conversation/turn persistence
        -> text/model/completion/error state
        -> coalesced rendering (at most every 25 ms)
```

Each adapter owns its process and protocol-specific state. The UI sees only
normalized events. Cursor and AGY close stdin after writing one prompt so their
one-shot processes receive EOF; cancelling aborts the owning task and Tokio's
`kill_on_drop(true)` terminates the provider child. App shutdown closes all
command senders and awaits every adapter actor.

Chat autoscroll uses Ratatui's rendered-line count, so wrapped lines are included
when calculating the bottom of the viewport.

## Rust concepts for a C++ developer

### `async` / `await`

An `async fn` produces a `Future`, conceptually similar to a C++ coroutine state
machine. At `.await`, the task can suspend without blocking an OS thread. This
lets keyboard handling continue while one or more agents stream output.

### `tokio::spawn`

`tokio::spawn` schedules a lightweight task on the runtime. It resembles moving
an owning coroutine onto an executor more than creating one `std::thread` for
every operation. Its `JoinHandle` can be awaited or aborted.

### Bounded `mpsc`

Tokio's multi-producer/single-consumer channel resembles a typed, thread-safe
producer/consumer queue. Fixed capacities make backpressure explicit instead of
allowing memory to grow without limit. UI-facing methods use `try_send`, so an
overloaded runtime reports an error rather than blocking keyboard input.

### `Send`

`Send` proves that ownership of a value may safely move to another thread. It
does not mean “has a `send()` method.” Tokio may move spawned futures between
runtime workers, so values held across `.await` points normally need `Send`.

### `'static`

For `tokio::spawn`, `'static` means the future does not borrow references that
could expire while the task is alive. It does not mean the data lives forever.
The task owns its prompt, path, channel sender, selected model, and session ID,
similar to move-capturing owning C++ values in a task lambda.

## Code map

- `src/main.rs`: Tokio entry point and terminal RAII guard
- `src/app.rs`: event loop, chat rendering, routing, model picker, shutdown
- `src/conversation.rs`: durable SQLite conversations, runtime sessions, and context projection
- `src/agent/mod.rs`: provider-independent events, models, adapter interface
- `src/agent/codex.rs`: Codex App Server client
- `src/agent/cursor.rs`: Cursor NDJSON process and session adapter
- `src/agent/agy.rs`: AGY NDJSON process and conversation adapter
- `src/process/mod.rs`: executable resolution and headless-process boundary
- `src/cli.rs`, `src/agent_api.rs`: headless `run`/`todo`/`status`/`runners`/`models`/`events` subcommands, JSON output and exit codes
- `src/mcp_server.rs`: `dmuxai mcp` stdio MCP server for other agents
- `src/events.rs`, `src/notify.rs`: `.dmuxai/events.jsonl` state-change log, webhooks and command hooks
- `src/graph/`: agent-graph planning and orchestration
- `src/todo.rs`: persistent per-repo to-dos
- `src/mcp/`: `[[mcp.servers]]` config, dashboard MCP client and registry
- `src/memory.rs`, `src/memory_mcp.rs`: Obsidian memory and the `dmuxai mcp-memory` server
- `src/theme.rs`: TUI and dashboard colors
- `src/web/`: local dashboard (`serve`/`--web`): auth, snapshot hub, HTTP/SSE routes, graph layout, parity matrix, embedded assets

Protocol references:

- [OpenAI Codex App Server](https://developers.openai.com/codex/app-server)
- [Cursor headless CLI](https://docs.cursor.com/en/cli/headless)
- [Cursor stream-json output](https://docs.cursor.com/en/cli/reference/output-format)
- [Google Antigravity headless mode](https://antigravity.google/docs/cli/headless/)

The next major step is tool/permission event normalization and richer structured
message parts beyond the current normalized text transcript.

## Code of Conduct

Please read and follow our [Code of Conduct](CODE_OF_CONDUCT.md) in all community spaces.

