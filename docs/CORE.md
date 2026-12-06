# Core and plugins

This document says what stays in the dmuxai core, what is a plugin, and what
is not growing. It is a classification of the tree as it is, not a removal
plan. Nothing here deletes a feature.

## 1. Purpose

Keep the core small and stable. Headless runs, conversation history, the
safety boundary, and the JSON control surface stay in core so an upper agent
can drive dmuxai without a person at the screen
([MISSION.md](../MISSION.md), [VISION.md](VISION.md)).

User customization goes through plugins, not by adding more to core. Plugin
design is in progress and is not shipped (there is no plugin spec in this
tree yet).

The web dashboard (`src/web`, its routes and panels) is a **built-in plugin**:
still compiled in, and on by default. It is planned to move later to its own
repository, `dmuxai-dashboard`. The Grokbot panel is a separate planned
plugin, not part of that split, and it is not in this tree
([GROKBOT.md](GROKBOT.md), [SPEC-grokbot-panel](specs/SPEC-grokbot-panel.md)).

The terminal UI is deprecated. [VISION.md](VISION.md) says to move its
behavior to the dashboard and the CLI, then remove the TUI in a later change.
This file does not remove it.

MCP is **on hold**. This file does not propose new MCP tools or protocol
changes. The MCP servers that already ship stay documented as shipped and
frozen.

## 2. What "core" means

Core is what you need to run an agent headlessly and safely, keep
context and history, enforce the safety boundary, or be controlled by an
upper agent. The safety boundary itself is core: human-only approvals,
secret masking, and workspace trust.

A change may enter core only when all of these are true:

- It needs the safety boundary or the headless control surface (stable
  `--json`, run ids, events, cancel). A screen, a notification, or a
  third-party integration does not.
- A plugin, or a caller of the public CLI JSON surface, cannot do it.
- It does not add dependency weight without a need.
- It has a spec with `FR`/`TC` ids and follows
  [AGENTS.md](../AGENTS.md) and [WORKFLOW.md](WORKFLOW.md)
  (`Spec -> Plan -> Execute -> Review -> Test`).
- Plugin first is the default. If it can sit on the CLI JSON surface, it
  does not enter core.

Classes used below:

| Class | Meaning |
| --- | --- |
| `core` | Shipped, and it stays in the small core. |
| `core (coming)` | Decided as core. Not shipped. Do not treat it as usable. |
| `built-in plugin (dashboard)` | Shipped inside `src/web`. Compiled in, default on, later split out. |
| `plugin candidate` | Shipped convenience that can sit on the public CLI JSON surface. Not a promise to remove it. |
| `planned plugin` | Not shipped. The plugin design (in progress) is the intended home. |
| `on hold` | Shipped MCP surface. No new MCP work. |
| `deprecated` | Shipped, and [VISION.md](VISION.md) says to retire it after parity. |

`FR` refs below are requirement ids that exist in `docs/specs/`. A blank cell
means this tree has no requirement row for that feature yet.

## 3. Classification

### CLI

Global flags `--config` and `-C` / `--workspace-dir` apply to these commands
(FR-870). Plain `dmuxai` with no subcommand is the dashboard, not the TUI
(FR-2970).

| Feature | Class | Reason | FR refs |
| --- | --- | --- | --- |
| `dmuxai run` headless, including `--json`, `--progress`, exit codes | core | Stable control surface for an upper agent. One prompt, one result, no TTY. | FR-760, FR-761, FR-1764, FR-1810, FR-1813 |
| `--requester` / `--request-note` (env `DMUXAI_REQUESTER` / `DMUXAI_REQUEST_NOTE`) | core | Labels a run for an upper agent. Stored on the manifest, masked, not sent to the model. Shipped. The Grokbot panel that would list these is not. | FR-4450, FR-4451, FR-4452 |
| `run --conversation ID` | core | Continues one stored conversation with a bounded masked summary or a native resume. | FR-3830 |
| `status` | core | One JSON snapshot of workspace, runners, and event seq for a controller. | FR-763 |
| `events` (`--since`, `--follow`) | core | Seq-based progress log the controller polls. | FR-764, FR-768 |
| `runs`, `runs list`, `runs show` (`--patch`) | core | Durable run journal: manifest, progress, masked diff. | FR-2562, FR-3855, FR-4305 |
| Run status `abandoned` | core | Terminal status when the process is gone or an approval wait was replaced. `runs list`, `runs show`, `GET /api/runs`, and `serve` startup reconcile it. Plain `dmuxai runs` prints the stored status and does not reconcile. `dmuxai status` does not list it. A live run is not rewritten. Exit 7 then `--approve-plan-id` stays valid. | FR-4470, FR-4473 |
| `runners`, `runners status`, `runners enable\|disable` | core | Admission: what can run, and a user-level switch that refuses a runner before a turn. | FR-2831, FR-3306, FR-3308 |
| `models` | core | Model policy is enforced before a turn starts. | FR-2832, FR-910 |
| `init` | core | Writes the starter user or workspace config the process loads. | FR-814 |
| `trust` and `--trust-workspace-config` | core | Workspace `dmuxai.toml` trust is the safety boundary for custom agents, hooks, and other restricted keys. | FR-2190, FR-2197, FR-2207, FR-2209 |
| Plan approval and sensitive gates (`--approve-plan`, `--approve-plan-id`, `--allow-sensitive`, exit 7) | core | Human or explicit headless confirmation before writes or sensitive steps. Agents do not bypass it. | FR-1818, FR-1819, FR-2121 |
| Hidden `--read-only` write guard | core | A read-only headless turn that changes files outside `.dmuxai/` fails closed. | FR-2540 |
| Secret masking on the run journal and progress copy | core | Tokens and secret-like assignments are masked before they hit disk. | FR-2564 |
| Cancel (Ctrl+C, SIGTERM, SIGHUP) | core | Stops the owned turn and its child process group. | FR-016, FR-1790 |
| Image paths on a headless turn | core | A run can pass a workspace image path (`@path`, files under `.dmuxai/attachments/`) without a TUI. TUI paste and the dashboard upload are separate rows. | FR-1891, FR-1892 |
| `todo add\|list\|run` | core | Part of the shipped agent control surface (a prompt queue with the same exit codes as `run`). The Jira UI on top of it is not core. | FR-762, FR-540 |
| `term` (PTY and serial sessions, `term approve`) | plugin candidate | Named shells are not required to run an agent. Human approve stays inside this feature. A plugin can own sessions and call `run` for agent work. | FR-2617 |
| `fanout clean` and `run --agents` / `--write` / `--judge` / `--min-ok` | plugin candidate | Parallel legs over the same `run` surface. A single-agent run does not need them. | FR-2910, FR-2920, FR-2930, FR-2934 |
| `skills` and `[stages.*]` / `[skills.sources]` | plugin candidate | Optional skill packs on graph stages. A headless `run` works with no skill source. | FR-1515 |
| `self-update` | plugin candidate | Replaces the binary. Not required to run, approve, or record a turn. | FR-4400 |

`dmuxai memory` is shipped: see the Memory table below and the README
"Memory CLI" section.

### Runners

| Feature | Class | Reason | FR refs |
| --- | --- | --- | --- |
| Built-in cursor-agent, agy, and Codex adapters | core | Launching a structured headless CLI, with prompts passed as argv or stdin, not a shell string. | FR-002, FR-003 |
| Built-in `opencode` preset | core | Same runner registry as the other CLIs when the `opencode` binary is present. | FR-810, FR-1610 |
| Built-in `grok` preset | core | Same registry. Linux default transport is ACP; `grok_protocol = "legacy"` keeps streaming JSON. | FR-890, FR-892 |
| ACP session transport (Linux) | core | How cursor-agent (opt-in) and grok (default) speak to the CLI. Not a second product. | FR-1306, FR-1320 |
| `[[agents.custom]]` headless runners | core | Any declared headless CLI must be runnable. Untrusted workspace entries are stripped. | FR-330, FR-2199 |
| Model policy (`*-fast` blocked, per-runner allow lists) | core | Rejects a disallowed model before a process starts. | FR-910 |
| Runner fallback chains | core | A failed or stalled turn is handed to the next allowed runner inside the same run. Unsure: this is reliability of `run`, and a later plugin could own the chain if `run` reported the failure and stopped. | FR-2100, FR-2104 |
| Permission denial and missing writes | core | A turn that was supposed to edit must not succeed silently when writes are blocked. | FR-300, FR-1860, FR-1861 |

### Orchestration and board

| Feature | Class | Reason | FR refs |
| --- | --- | --- | --- |
| Graph judge, plan, execute, replan, and persisted graph runs | core | Default path for a prompt that is not a direct `--agent` turn, including the approval gate. | FR-930, FR-1885, FR-1887 |
| Spec-first step insertion (`[workflow] spec_first`) | core | The plan ratchet that inserts spec and test steps before the plan hash. `--no-spec-first` opts out per run. | FR-3500, FR-3503 |
| Decision board (`dmuxai board`, user-level store) | plugin candidate | Coordinator inbox that launches `run --graph`. Plan approval does not need the board (`--approve-plan-id` is core). Unsure: bots already wait on `board wait` for a human decision, so some of this store is the approval boundary. | FR-3100, FR-3101 |

### Memory

| Feature | Class | Reason | FR refs |
| --- | --- | --- | --- |
| Obsidian vault inject, `/remember`, proposal queue | plugin candidate | Optional notes prepended to prompts. A run works with no vault. Agents propose; a human approves. | FR-720, FR-722, FR-725, FR-726 |
| `dmuxai memory context\|search\|list\|pending\|propose` and the write lane `add\|edit\|remove --requester R` (`[memory] trusted_requesters`, user config only) | core | Headless access to shared memory for an upper agent. Writes are refused inside agent runs; approve and reject stay human-only. The Obsidian vault injection and `/remember` rows above stay plugin candidates; this CLI is the stable surface. | FR-4459..FR-4463 |
| `@run:<id>` / `@conv:<id>` bounded masked summary | core | Core for `dmuxai run`, the TUI `@` picker, and `POST /api/prompt`. Shipped. A dashboard picker, when it exists, belongs to the dashboard plugin. | FR-4480..FR-4491 |

### Workflow and specs

| Feature | Class | Reason | FR refs |
| --- | --- | --- | --- |
| Human spec review (`dmuxai spec-review`) | core | Pauses a spec-first run until a human decides. An agent run cannot approve, reject, or request changes. | FR-3709 |
| Grill interview (`dmuxai interview`, `--no-grill`, exit 8) | plugin candidate | Question loop before planning. Default on for graph planning, but a run can skip it. Unsure: while it is on, exit 8 is part of the headless contract. | FR-3915 |

### Dashboard and web

These views are the built-in dashboard plugin. They show core state (runs,
approvals, conversations). Moving the UI does not move that state out of core.

| Feature | Class | Reason | FR refs |
| --- | --- | --- | --- |
| `dmuxai` default web mode, `--web`, `serve`, token and loopback rules | built-in plugin (dashboard) | The human UI process. `serve` is view-only and does not start agents. | FR-520, FR-2970, FR-522 |
| Chat session, `POST /api/prompt`, `POST /api/command` | built-in plugin (dashboard) | Browser controls for the same session the TUI drives. | FR-765, FR-784 |
| Runs list, detail, patch, and SSE | built-in plugin (dashboard) | Reads the core journal. | FR-2809, FR-4307 |
| Graph swimlane | built-in plugin (dashboard) | A view of a persisted graph run. | FR-880 |
| Documents preview and editor | built-in plugin (dashboard) | Workspace file view inside the dashboard. | FR-740, FR-741 |
| All-projects view | built-in plugin (dashboard) | Read-only index of repos under the state and data dirs. | FR-2980, FR-2981 |
| Multi-workspace host (`--new`, attach, switch) | built-in plugin (dashboard) | Several folders in one dashboard process. CLI `-C` stays core. | FR-2300, FR-2301 |
| To-do panel | built-in plugin (dashboard) | Browser for the core to-do store. | FR-541, FR-840 |
| Board, memory, skills, interview, and spec-review panels | built-in plugin (dashboard) | Browser for those stores. Decisions that are human-only stay human-only here too. | FR-727, FR-3100 |
| Image upload (`/api/attachments`) | built-in plugin (dashboard) | Browser path for the same attachment dir headless runs already accept. | FR-1890, FR-1892 |
| Light/dark/system theme and accent | plugin candidate | Presentation only. A plugin can theme a client without living in core. | FR-603 |
| Jira ticket sidebar, to-do links, and issue import | plugin candidate | Third-party tracker on top of to-dos. Import today goes through the MCP client, which is on hold for new work. | FR-563, FR-2400 |
| Grokbot panel (`GET /api/grokbot` and its nav) | planned plugin | Not routed in `src/web`. Not usable. Planned as the official `grokbot` plugin on a read-only Host API; see [GROKBOT.md](GROKBOT.md) and [SPEC-grokbot-panel](specs/SPEC-grokbot-panel.md). | SPEC-grokbot-panel (plugin phase) |

### TUI

| Feature | Class | Reason | FR refs |
| --- | --- | --- | --- |
| Interactive TUI (`dmuxai --tui`, `DMUXAI_UI=tui`) and its slash commands | deprecated | [VISION.md](VISION.md): move behavior to the dashboard and CLI, then remove the TUI. Still shipped. Commands: `/agent`, `/plan`, `/direct`, `/effort`, `/status`, `/quit`, `/new`, `/conversations`, `/resume`, `/summarize`, `/compact`, `/share`, `/image`, `/details`, `/remember`, `/memory`, `/skills`, `/interview`, `/graph` (status, continue, approve, edit, reject, replan, override). `/mode` is already removed, not deprecated. | FR-784, UX-011, FR-1306 |
| TUI clipboard image paste (Ctrl+V / Alt+V) | deprecated | TUI input path. Saving a PNG under `.dmuxai/attachments/` and passing the path on a headless turn stays core (FR-1891, FR-1892). | FR-201, FR-202 |
| TUI theme colors | deprecated | Retired with the TUI. Dashboard theme is the plugin-candidate row above. | FR-600, FR-601 |

### MCP

On hold. The rows are the servers that already exist. Do not add tools.

| Feature | Class | Reason | FR refs |
| --- | --- | --- | --- |
| `dmuxai mcp` (stdio) | on hold | Shipped frozen server: `todo_add`, `todo_list`, `run`, `status`, `events_since`, `models`, `runners_status`, `board_*`, `runs_list`, `runs_show`, `interview_show`, `interview_answer_relay`. | FR-767 |
| `dmuxai mcp-memory` | on hold | Shipped Obsidian MCP (`memory_search`, `memory_get_context`, `memory_propose`). New MCP work stays held. | INT-729 |
| `[[mcp.servers]]` dashboard client (server list and Jira/Confluence import) | on hold | DmuxAI does not pass these servers to agents. The client is MCP and stays frozen. | FR-561, FR-562 |

### Ops

| Feature | Class | Reason | FR refs |
| --- | --- | --- | --- |
| Notifications (`[notify]` command or webhook, `[board]` notify) | plugin candidate | Side effect after an event. Delivery can be a hook plugin. Untrusted workspace notify keys are already stripped. `self-update` is the same class; it is listed in the CLI table. | FR-770, FR-771 |

### Planned plugin host

Not shipped. No command, directory, or protocol is implemented.

| Feature | Class | Reason | FR refs |
| --- | --- | --- | --- |
| External plugins: `plugins/<name>/plugin.toml` under the user config dir, JSON over stdin/stdout; v1 kinds `command`, `hook`, `service`; `dmuxai plugin` and `/plugin` | planned plugin | Design in progress. Plugins are third-party code. A human trusts one explicitly from a terminal. v1 has no sandbox. | — |

## 4. Plugin model (planned)

Not shipped. No dates.

- A plugin is an external executable the user placed under the user config
  directory at `plugins/<name>/`, with a `plugin.toml`.
- The process speaks JSON on stdin and stdout.
- v1 kinds are `command`, `hook`, and `service`.
- Management is `dmuxai plugin ...` and a `/plugin` slash command. Neither
  exists yet.
- A plugin is third-party code. Trust is an explicit human action in a
  terminal. v1 does not sandbox the plugin. It runs with the rights of the
  user who trusted it.

Until that exists, optional behavior that is already shipped stays in the
binary and is marked `plugin candidate` above.

## 5. Dashboard split

1. The dashboard stays a built-in plugin: compiled into this crate, on by
   default (`dmuxai`, `--web`, and view-only `serve`).
2. Later it moves to its own repository, `dmuxai-dashboard`.
3. The Grokbot panel is not part of the dashboard core and is not a reason to
   grow this crate. It is a planned plugin (`GET /api/grokbot` is not
   implemented). The requester tag and the memory CLI it would use are already
   core.

## 6. How to keep this file

Update this file when a user-facing feature lands or when its class changes.

A pull request that adds a user-facing feature says whether it is core or a
plugin, and why it passes or fails the checklist in section 2. If it is a
plugin candidate or a planned plugin, it does not add a new core subcommand
just to reach the UI.

`core (coming)` and `planned plugin` rows become `core` or a shipped plugin
class only when the command or route exists. Until then, usage docs must not
describe them as available.
