# DmuxAI Agent API

DmuxAI exposes the same operations through four surfaces that share one contract.
All commands run against the workspace (repo) they are started in.

| Surface | Entry point | Use it when |
| --- | --- | --- |
| CLI | `dmuxai run`, `todo`, `status`, `events` | A one-shot prompt, a to-do action or a status/event query from a script. |
| HTTP | `dmuxai serve` (view-only) or `dmuxai --web` | You want to drive a dashboard that is already running (another process owns the writable dashboard). |
| MCP | `dmuxai mcp` (stdio) | An agent client (IDE, chat bot) needs DmuxAI as tools. |
| Events | `.dmuxai/events.jsonl` + HTTP/CLI/MCP readers | Following progress and reconstructing state changes. |

Normative behavior lives in [specs/SPEC-agent-api.md](specs/SPEC-agent-api.md);
this page is the user-facing contract.

## 1. Headless CLI

Subcommands are recognized as the first argument and never start the TUI.
`--help`/`--version` print to stdout and exit `0`; unknown subcommands or flags
print usage to stderr and exit `2`.

### Global options

The following flags can be used before or after subcommands, or with the interactive TUI:

- `--config PATH`: Path to a `dmuxai.toml` user config file. Overrides `DMUXAI_CONFIG` and default XDG/HOME config paths. Exits with status `2` if the file does not exist.
- `-C DIR`, `--workspace-dir DIR`: Run in `DIR` instead of the current directory.

| Command | Flags | stdout |
| --- | --- | --- |
| `dmuxai run <prompt\|->` | `--agent ID` (Cursor keyword: `cursor-agent`; `cursor` alias), `--conversation ID` (needs `--agent`; not with `--graph`/`--plan-only`), `--agents RUNNERS`, `--write`, `--keep-worktrees`, `--judge RUNNER`, `--min-ok N`, `--model M`, `--approve-plan`, `--no-spec-first`, `--no-spec-review`, `--approve-plan-id HASH` (requires `--graph`), `--allow-sensitive`, `--graph` (use the graph planner), `--plan-only` (requires `--graph`), `--no-grill` (skip the grill interview), `--interview ID` (continue grill interview `ID`; requires `--graph`), `--progress` (stream one JSON line per agent activity to stderr), `--requester NAME`, `--request-note TEXT` (needs a requester; env `DMUXAI_REQUESTER` / `DMUXAI_REQUEST_NOTE`, flags win), `--json`, `--trust-workspace-config` | Final agent text, or one JSON object with `--json` |
| `dmuxai todo add <title>` | `--body TEXT`, `--json` | The created to-do (TSV or JSON) |
| `dmuxai todo list` | `--status open\|running\|done`, `--json` | To-dos (TSV lines or a JSON array) |
| `dmuxai todo run <id>` | `--agent ID` (not with `--graph`), `--model M`, `--approve-plan`, `--no-spec-first`, `--no-spec-review`, `--approve-plan-id HASH` (requires `--graph`), `--allow-sensitive`, `--graph`, `--progress`, `--requester NAME`, `--request-note TEXT`, `--json`, `--trust-workspace-config` | Same as `run`; the to-do is marked running then done/open |
| `dmuxai trust` | `[--status]`, `[--json]`, `[--revoke]`, `[--yes]` | Trust management for workspace `dmuxai.toml` |
| `dmuxai status` | `--json` | Workspace status (JSON if `--json`) |
| `dmuxai runners` | `[--json]` | Registered runners, admission, installation and model policy |
| `dmuxai models` | `[--agent ID]`, `[--json]` | Available models and runner policy |
| `dmuxai events` | `--since N`, `--limit N`, `--follow`/`-f`, `--json` | Events (see §4); `--json` prints one object per line |
| `dmuxai runs` | `--limit N` (default 20), `--failed`, `--json` | Recorded run manifests, newest first (TSV lines or a JSON array) |
| `dmuxai runs list` | `--status S` (repeatable; includes `abandoned`), `--requester R`, `--limit N` (default 50, max 200), `--json` | Runs with the `GET /api/runs` fields (status, runner/model, requester, `elapsed_ms`, exit code, `error_kind`, `graph_id`, `stale`, `stalled`): one line per run, or `{runs}` with `--json` |
| `dmuxai runs show <run_id>` | `--progress N` (default 50, max 200), `--json`, `--patch` | Manifest, graph view, `approval {plan_hash, hint}` when awaiting approval, last N progress lines, and a `Changes:` diffstat block; `--json` prints the `GET /api/runs/{id}` object with the manifest fields also at top level; `--patch` prints only the masked unified diff (stdout empty when none; incompatible with `--json`, exit 2) |
| `dmuxai interview show <id>` | `--json` | The grill interview's status, round, questions with recommended answers, decisions and the CLI hint (read-only) |
| `dmuxai interview answer <id>` | `--text T\|-` or `--accept-recommended` (owner on a TTY); or `--relayed --source-ref REF --round N --text T\|-` (manager bot relay; `N` is the `round` of the `interview_requested` the human was shown), `--json` | Owner: the updated interview. Relay: the next round is asked right away (same output as `interview continue`) |
| `dmuxai interview confirm <id>` | `--wrap-up`, `--json` | Owner on a TTY: writes SPEC+PLAN, then ends at plan review (exit `7`, `plan_hash`) |
| `dmuxai interview continue <id>` | `--json` | Asks the next round (exit `8`) or writes the docs after a confirmation (exit `7`) |

Canonical interview `next` values (emitted in `GET /api/interviews`, `GET /api/interviews/{id}`, and headless JSON): `"turn_running"`, `"answers"`, `"continue"`, `"confirm"`, `"write_docs"`, `"done"`, `"cancelled"`.
| `dmuxai board` | see [Decision board](#decision-board) | Coordinator items (user-level store) |
| `dmuxai skills` | `[list\|sync\|approve <source>]` | Stage skill map, git source sync, or commit approval |
| `dmuxai mcp` | — | stdio MCP server (see §3) |
| `dmuxai self-update` | `[--check]`, `[--version X.Y.Z]`, `[--force]`, `[--json]` | Replaces the binary with a `SHA256SUMS`-verified x86_64 Linux release; `--json` prints `{current, latest, update_available, action, path}`; exit `10` with `--check` when an update is available |

Notes:

- Run status `abandoned` (terminal, `error_kind: "abandoned"`): a `running`/`active` run whose process is gone (PID and process start time, Linux; manifest field `pid_start_time`), or an `awaiting_approval` run that a newer request in the same workspace and conversation replaced or whose pending plan is invalid. `runs list`, `runs show`, `/api/runs` and `dmuxai serve` start set it; a live run is never changed, and an `awaiting_approval` run is not abandoned just because its process ended (exit 7, then `--approve-plan-id`). Older dmuxai binaries cannot load an `abandoned` manifest (`invalid run status`): they skip it in lists and `prune` keeps it. Manifests without `pid_start_time` are abandoned only when the PID is gone and the last progress is over an hour old. Non-Linux builds do not mark runs abandoned.
- `--requester NAME` and `--request-note TEXT` on `run` and `todo run` (env `DMUXAI_REQUESTER` / `DMUXAI_REQUEST_NOTE`; the flag wins) store a label and a one-line note on the manifest. The name matches `^[a-z0-9][a-z0-9_-]{0,31}$` and must not be `owner`. The note is at most 280 characters, newlines become spaces, and secrets are masked. A note without a requester is exit 2. The `--json` outcome, `runs list`, `runs show`, and `GET /api/runs` include the fields when set. They are not copied into the agent prompt.
- `run` accepts either `--agent` or `--graph`, not both. `--graph` selects the
  graph planner, conflicts with `--agent`, `--agents`, `--model`, and
  `--conversation`, and is required for `--plan-only` and `--approve-plan-id`.
  `--progress` streams one JSON line per agent activity/heartbeat to stderr while
  the run works (never mixed into stdout). `--read-only` is an internal
  flag (not shown in `dmuxai --help`): runs the prompt's turn with the read-only turn
  policy. `--mode` was removed: any `--mode` on `run` or `todo run` prints a usage
  error to stderr and exits `2` (see [SPEC-acp-runners](specs/SPEC-acp-runners.md)
  FR-1318); the MCP `run` tool rejects a `mode` argument the same way. `--` ends
  flag parsing (`dmuxai run -- --literal prompt`).
- `run --conversation <id> --agent A` continues stored conversation `<id>` of
  this workspace with **one** agent turn (no judge, planner or spec-first graph;
  [SPEC-board-ask-resume](specs/SPEC-board-ask-resume.md) FR-3830). If the
  conversation has an active provider binding for `A` and the unseen delta is
  small, the provider session is resumed natively (`resume.mode = "native"`).
  Otherwise a fresh provider session starts and its prompt begins with a
  `Work session summary` section: at most 12 000 characters, with secrets masked.
  The summary holds the latest stored summary, the plan steps with status and
  each step's last reply (at most 1 500 characters each), the changed Markdown
  paths and the board thread's last 10 messages. Then come the shared projection
  and the request (`resume.mode = "summary"`). A provider that rejects the
  resume retires the binding and retries once in `summary` mode. `--conversation`
  needs `--agent` and cannot be combined with `--graph`, `--agents` or
  `--approve-plan-id`. A malformed id (anything other than 1–128 of
  `A-Z a-z 0-9 _ -`) exits `2` before any store access. An unknown id exits `3`
  (`error_kind: "not_found"`). `board ask` uses three hidden flags with it:
  - `--board-item ID` adds that item's thread and Markdown links to the summary;
  - `--fresh-session` never resumes natively;
  - `--fork-summary` runs in a new conversation seeded with the summary.

  `run` without `--conversation` is unchanged.
- Without `--agent`, headless `run` uses the same judge → plan path as the TUI.
  Exit `7` means plan approval (`--approve-plan`), a sensitive gate, or an agent
  that stopped at its own plan review without editing files. The plan-review case
  needs an explicit approval request together with a plan statement in the
  reply, so an ordinary answer that only mentions a plan still exits `0`. Use
  `--allow-sensitive`, or `--agent` with `--approve-plan` on a one-step run, to
  confirm sensitive gates headlessly. JSON includes `triage` and, when applicable,
  `plan`.
- `run --graph --plan-only` always plans, like the `/plan` slash command: the
  judge's simple route and the trivial-prompt shortcut are skipped, no step is
  executed, and the run ends with exit `7` and `plan_hash` (manifest
  `awaiting_approval`). With `--approve-plan`, `--approve-plan-id`, `--agent` or
  `--agents`, or without `--graph`, it is a usage error (exit `2`). See
  [SPEC-board-intake](specs/SPEC-board-intake.md) FR-3866.
- Grill interview ([SPEC-grill-interview](specs/SPEC-grill-interview.md)): with
  `[workflow] grill_interview = "on"` (the default), a `run --graph` that enters
  planning (complex verdict, `--plan-only`) first interviews the human in the
  Matt Pocock `grilling` style. Headless runs stop at each human step with exit
  `8` (`error_kind: "interview_required"`) instead of planning; the JSON adds
  the interview fields below. `dmuxai interview show|answer|confirm|continue
  <id>` drives it: answers come from the owner on a TTY (`--text`, or
  `--accept-recommended` for the recommended set) or as a manager bot relay of
  the human's verbatim words (`--relayed --source-ref REF --round N`, see
  [Manager bot: grill interview loop](#manager-bot-grill-interview-loop)).
  `continue` asks the next round (exit `8` again) or, after the owner's
  `confirm`, writes `docs/specs/SPEC-<slug>.md` and `docs/plans/PLAN-<slug>.md`
  and ends at plan review (exit `7` with `plan_hash`). A later
  `run --graph --plan-only --interview <id>` reuses the confirmed interview
  without re-grilling. `--approve-plan` and `--approve-plan-id` never answer,
  confirm or skip an interview (a waiting interview still exits `8`;
  `--approve-plan --no-grill` is exit `2`). `--no-grill` (or
  `[workflow] grill_interview = "off"`) skips the interview for automation that
  already has approved docs; the opt-out is recorded on the run. Answers,
  wrap-ups and confirmations from a caller with `DMUXAI_RUN_ID` set, or without
  a TTY (except the relayed answer), exit `5`; a malformed interview id exits
  `2`, an unknown one `3`, and an answer the interview is not waiting for `4`.
- Every exit-`7` plan, including a fallback plan when the judge or planner
  failed, is saved to `graph-pending/<hash>.json` and can be run with
  `--approve-plan-id <hash>` (FR-3860, #375).
- `dmuxai trust` manages workspace configuration trust:
  - `dmuxai trust`: Interactive prompt in a TTY asking to trust the workspace configuration, displaying actual restricted key values (showing secret environment variable names only, never values).
  - `dmuxai trust --status [--json]`: Reports trust status (`trusted`, `untrusted`, `not_needed`, or `no_workspace_config`), SHA-256 hash, restricted keys, and detailed key-value definitions in JSON mode.
  - `dmuxai trust --yes`: Non-interactively trusts the current workspace configuration.
  - `dmuxai trust --revoke`: Revokes trust for the workspace configuration regardless of current file content.
  - The trust hash covers only `dmuxai.toml` itself, not files it references (skills, prompt files); those are confined to the workspace while untrusted and are not hashed.
  - Child processes do not inherit the `DMUXAI_TRUST_WORKSPACE_CONFIG` opt-in.
  - `dmuxai trust --status --json` includes a `warning` field when the trust store or its directory was ignored; text output prints it to stderr. Displayed configuration values have control characters escaped.
  - `POST /api/skills/approve` and `POST /api/memory/proposals/{id}/approve|reject` require the human browser headers (`Sec-Fetch-Site: same-origin`, `Sec-Fetch-Mode`, `X-Dmuxai-Human: 1`), like board decisions; other callers get 403.
  - Dashboard saves of workspace `dmuxai.toml` (`POST /api/skills`, `POST /api/agent-prompts`) on a write-capable `dmuxai --web` dashboard refresh an existing trust record to the new hash only when the on-disk file still matches it right before the write. They never create trust; `dmuxai serve` (view-only) and the one-process opt-in never refresh it.
  - Headless `run` and `todo run` accept `--trust-workspace-config` (or `DMUXAI_TRUST_WORKSPACE_CONFIG=1`) to trust workspace settings for a single process without modifying the persistent trust store.
- `--model M` requires `--agent`; it sets the Explicit model source for the run
  (validated with `validate_model_for_runner` / custom `allowed_models`). A disallowed
  model is rejected before any turn starts with exit `5` (usage errors such as a
  missing value exit `2`); the accepted model is echoed in `triage.model`.
- `dmuxai run -` reads the prompt from stdin:
  `echo "summarize the repo" | dmuxai run - --agent agy --json`. For Cursor use
  `--agent cursor-agent` (or the alias `cursor`).
- With `--json`, stdout carries only the JSON document(s); warnings/diagnostics go
  to stderr.

### `run --json` output

```json
{
  "ok": true,
  "exit_code": 0,
  "conversation_id": "9f1c…",
  "agent": "agy",
  "graph_id": null,
  "text": "The repo is a Rust TUI client…",
  "messages": [
    { "role": "agent", "agent": "agy", "content": "The repo is a Rust TUI client…" }
  ],
  "error": null,
  "error_kind": null,
  "todo": null,
  "triage": { "route": "simple", "source": "judge", "reason": "…", "runner": "agy", "model": "…", "elapsed_ms": 42 },
  "plan": null,
  "events": { "first_seq": 12, "last_seq": 14 }
}
```

| Key | Type | Meaning |
| --- | --- | --- |
| `ok` | bool | Turn/graph succeeded |
| `exit_code` | int | Process exit code the CLI returns |
| `conversation_id` | string | Durable conversation id |
| `agent` | string\|null | Runner that answered (null for graph runs) |
| `graph_id` | string\|null | Graph run id (null for single-agent runs) |
| `text` | string | Final agent text (still returned when the reply could not be saved, see exit code 4) |
| `messages` | array | `{ role, agent, content }` per message |
| `error` | string\|null | Failure detail when `ok` is false |
| `error_kind` | string\|null | Stable failure category next to `error`: `provider`, `model_unavailable`, `auth` (sign-in required; no runner fallback), `runner_not_installed` (runner CLI not found on `PATH` or at its `DMUXAI_*_BIN` override), `process_exit`, `timeout`, `idle`, `stalled`, `cancelled`, `policy`, `sensitive_gate` (exit 7), `interview_required` (exit 8), or `conflict` (exit 4) / `internal` (exit 6); `null` when there is no error |
| `todo` | object\|null | To-do after a `todo run` |
| `triage` | object\|null | Judge/fallback/override verdict (`source`: `judge`, `fallback`, or `override`) when a graph run started |
| `plan` | object\|null | `{steps, tasks}` when a plan was produced (including exit 7 awaiting approval) |
| `plan_hash` | string | Exit 7 plan approval: hash of `graph-pending/<hash>.json` for `--approve-plan-id`; omitted otherwise |
| `plan_source` | string | With `plan_hash`: `"planner"` or `"fallback"` (judge or planner failed; heuristic plan) |
| `planner_error` | string | With a fallback plan: the masked planner/judge failure, at most 500 characters; omitted otherwise |
| `events` | object | `first_seq`/`last_seq` written for this run; both `null` when the run wrote no events |
| `fallbacks` | array | Optional list of handovers: `{from_runner, from_model, reason, detail, to_runner, to_model}` (`to_*` null when the chain is exhausted); omitted when empty |
| `resume` | object | Only for `run --conversation`: `{mode: "native"\|"summary", agent}` |
| `interview_id` | string | Grill interview of this run (exit `8`, and exit `7` after an interview); omitted otherwise |
| `interview_status` | string | `interviewing`, `awaiting_interview`, `confirmed` or `cancelled` |
| `round` / `interview_round` | int | Current round (1-based; at most 5) |
| `confirmation_due` | bool | `true` when the agent reports the frontier empty and the owner must confirm |
| `questions` | array | The round's open questions: `{n, title, body, recommended, ungrillable}` |
| `hint` | string | The CLI to continue (`dmuxai interview answer <id> …`, `confirm`, or `continue`) |
| `interview_path` | string | Path of the persisted record `<state base>/graph-interview/<id>.json` |
| `interview_docs` | object | After the docs are written: `{slug, spec_path, spec_hash, plan_path, plan_hash, tasks_path?, tasks_hash?}` |

Failures with `--json` print `{ "ok": false, "exit_code": <n>, "error": "<message>", "error_kind": "<kind>|null" }`, where `error_kind` is `sensitive_gate` for a headless sensitive gate, `conflict` for exit 4 and `internal` for exit 6.

### Exit codes

| Code | Meaning |
| --- | --- |
| 0 | OK |
| 1 | Turn failed or graph failed |
| 2 | Usage error (unknown flag/subcommand, empty title/prompt) |
| 3 | Not found (to-do id, unknown agent) |
| 4 | Busy / conflict (already running; the workspace conversation database is locked by another process — while it is opened and while a reply is saved) |
| 5 | Runner not in `[graph] allowed_runners` |
| 6 | Internal error (including a non-busy conversation-database error while saving the agent reply, which exits 6 rather than 4) |
| 7 | Plan approval, sensitive gate, or an agent that stopped at its own plan review (headless); `--approve-plan` for plans and for a headless `--agent` run that must edit files; `--allow-sensitive` or `--agent` + `--approve-plan` for sensitive gates |
| 8 | Grill interview waiting for a human (`error_kind: "interview_required"`): answer, confirm or continue with `dmuxai interview …`; never skipped by `--approve-plan` |
| 130 | Cancelled (Ctrl+C) |

A locked workspace conversation database is retried with a bounded backoff
(about 20 s of waiting per turn; after that the database is only probed, so a
lock that is released later still receives the reply). When the reply still
cannot be saved, the run ends with exit code 4 (`error_kind` `conflict`), or
exit 6 (`error_kind` `internal`) for any other database error, `error` says the
reply could not be saved, and `text` still holds the answer the agent produced.
After the retry budget is spent the process closes its session with a short
busy timeout, so shutdown does not wait the default connection timeout again
when the database is still locked.

### Examples

```bash
dmuxai status --json
dmuxai run "summarize this repo" --agent agy --json
dmuxai run "ship the feature" --json
dmuxai run "ship the feature" --json --approve-plan
dmuxai run "ship the feature" --json --progress   # live progress JSON lines on stderr
dmuxai run "plan the migration" --graph --json
dmuxai todo add "Write docs" --body "API.md first" --json
dmuxai todo list --status open --json
dmuxai todo run 3f2a1c9e --agent agy --json --progress
dmuxai events --since 0 --limit 50 --json
dmuxai events --follow --json
```

`status --json` keys: `workspace`, `version`, `agents` (`{id, label, allowed, graph_allowed, run}` where running runs include `started_at_ms` and `last_output_at_ms`),
`allowed_runners`, `graph_enabled`, `todos` (`{open, running, done}` or `null`),
`last_graph` (`{id, phase, counts}` or `null`), `events` (`{path, last_seq}`),
`dashboard` (`{base_url, port, pid, token_file}` or `null`) and `warnings` (array). When the Cursor sandbox is not enforced on this host, `warnings` includes that sandbox warning.

In `agents[]`:
- `id`: runner id (`cursor-agent`, `agy`, `codex`, or custom agent name)
- `label`: display name
- `allowed`: headless `run` admission under `[graph] allowed_runners` (true when unset)
- `graph_allowed`: graph admission (built-in presets excluded when unset)
- `run`: last run state (`{state, started_at_ms?, last_output_at_ms?, ended_at_ms?, duration_ms?, node?}`)

### `runners` and `models` (SPEC-cli-runners-models)

`dmuxai runners [--json]` lists registered runners in `status` order with:
- `id`: runner id (`cursor-agent`, `agy`, `codex`, or custom agent name; `cursor-agent` also reports `"aliases": ["cursor"]`)
- `label`: display name
- `kind`: `"builtin"`, `"preset"`, or `"custom"`
- `allowed`: headless admission under `[graph] allowed_runners` (true when unset)
- `graph_allowed`: graph admission (built-in presets excluded when unset)
- `installed`: bool indicating executable lookup without running a process (or null if unknown)
- `default_model`: default model string or null
- `model_policy`: human-readable policy summary
- `sandbox` / `sandbox_warning`: Cursor only; host sandbox status (`enforced`, `degraded`, `unsupported`, `unverified`) and a warning when it is not `enforced`. Static kernel/Landlock checks report `unverified`, not `enforced`.

`dmuxai models [--agent ID] [--json]` lists models per runner:
- `id`: runner id
- `allowed`: headless admission
- `source`: `"command"`, `"static"`, or `"none"`
- `models`: array of `{ "id", "label"?, "allowed" }` where `allowed` is policy verdict
- `error` / `error_kind`: present when listing failed (e.g. `error_kind: "auth"` when grok is not signed in)

### `term`: persistent terminal sessions (Linux/WSL, SPEC-terminal-sessions)

Named PTY or serial sessions owned by a per-workspace session host. `term` is
Linux/WSL only: there is no Windows ConPTY build, and there is no native `ssh`
session kind (run `ssh` inside a `shell` session). The host starts when a
`term` command needs one (never from `run` or any other command). `term list` and
`term close` do not start a host: with none running, `list` returns `[]` and
`close --all` succeeds with zero sessions closed (exit 0); `close NAME` exits 3
(`not_found`). The host listens on
`$XDG_STATE_HOME/dmuxai/repos/<repo-key>/term/host.sock` (dir 0700, socket 0600, peer uid
checked; a short path under `$XDG_RUNTIME_DIR` or `/tmp/dmuxai-<uid>/` is used when that path
is too long), and exits after its last session ends plus an idle grace (600 s,
`DMUXAI_TERM_IDLE_SECS`). After `term close --all` (including `--force`) of
sessions that were already running, the `dmuxai term __host` process is expected
to stay alive until that grace elapses; this is intentional (FR-2601), not a leak.

```
dmuxai term open   <name> [--kind shell|cmd] [--cwd DIR] [--env K=V]... [--cols N --rows N] [--json] [-- argv...]
dmuxai term open   <name> --serial DEV --baud N [--parity none|even|odd] [--data 8] [--stop 1]
                   [--flow none|rtscts] [--usbipd-busid ID] [--no-usbipd-attach] [--json]
dmuxai term send   <name> <text> [--no-newline] [--secret] [--json]
dmuxai term send   <name> --keys C-c[,Enter,Up,Tab,Esc,F1,...]
dmuxai term read   <name> [--since SEQ] [--tail N] [--raw] [--json]
dmuxai term wait   <name> (--match REGEX | --idle DUR) --timeout DUR [--since SEQ] [--json]
dmuxai term exec   <name> <cmd> [--timeout DUR] [--json]
dmuxai term list   [--all] [--json]
dmuxai term show   <name> [--json]
dmuxai term resize <name> --cols N --rows N
dmuxai term close  <name> [--force] | --all
dmuxai term reopen <name>
```

- Names match `[a-z0-9][a-z0-9-]{0,31}`; a duplicate open exits 4.
- `--serial DEV --baud N` opens the device with serial2 (no extra tool). `--baud` is
  required. WSL1 maps `COMn` to `/dev/ttySn`. On WSL, if the device node is missing,
  the command exits 3 with `error_kind` `needs_usbipd_attach` and does **not** run
  `usbipd.exe`. JSON includes `busid` when known (`--usbipd-busid` or trusted
  `[terminal.serial] usbipd_busid`) and `commands` to type in an elevated Windows
  PowerShell: `usbipd bind --busid <id>` (first time only) and
  `usbipd attach --wsl --busid <id>`. Without a known busid, the commands use a
  `<busid>` placeholder and include `usbipd list`. On native Linux a missing device
  is `serial_not_found` (also exit 3). `--usbipd-busid` only names the id in that
  guidance. `--no-usbipd-attach` is accepted as a deprecated no-op (warn on stderr).
- `term list` hides `closed` and `exited` sessions; `term list --all` includes them.
- `send` returns `{"seq":N}`; pass it to `wait --since N` so a match only looks at output
  that came after your input (without `--since`, wait starts at the current seq and
  does not search earlier buffer text).
- `read`/`wait`/`exec` return `{text, seq_from, seq_to, dropped_bytes}`, plus `reason`
  (`match`, `idle`, `exited`, `marker`, `timeout`) and `exit_code`. Output is ANSI-stripped
  unless `--raw`. The buffer keeps 1 MiB per session.
- `exec` on a `shell` session appends a nonce exit marker and reports the command's
  `exit_code` (the CLI itself exits 0); the marker is removed from `text`. A timeout exits 1
  with `reason: "timeout"`.
- For `wait`, a bare number for `--idle` is milliseconds (`--idle 500` is 500 ms);
  suffixes `ms`/`s`/`m`/`h` are accepted. A bare number for `--timeout` (and for
  `exec --timeout` / `open --timeout`) is seconds (`8` and `8s` are 8 seconds;
  `500ms` is 500 ms).
- `close` sends SIGHUP to the session's whole process tree (including children that moved to
  their own process group), then SIGKILL after 2 s (`--force`: at once). With no host
  running, `close --all` reports zero closed and does not start one.
- While a human holds a session (takeover, dashboard in a later PR), non-human input exits 4
  with `session '<name>' is in human takeover; ask the user to release it`.
- Session children get the same environment scrub as runner children (`DMUXAI_WEB_TOKEN`
  etc. removed); `--env` is added afterwards.
- Every input and output event is journaled, masked, to
  `$XDG_DATA_HOME/dmuxai/repos/<repo-key>/terms/<16hex>/{manifest.json,io.jsonl}` (0700/0600).
  `--secret` input, and input right after a `Password:`/`passphrase`/`PIN:` prompt, is written
  as `[REDACTED input]`.
- With `--json`, stdout is one JSON object; errors are
  `{"ok":false,"error":"…","error_kind":"not_found","exit_code":3}` with the exit codes above.
- Not a sandbox: a session is a real shell with your rights. On non-Unix platforms
  `term` exits 2. There is no Windows ConPTY build and no native `ssh` session kind.

## 2. HTTP API

Start a dashboard, then drive it over HTTP:

```bash
dmuxai serve            # dashboard only, view-only for prompt/run
dmuxai --web            # dashboard only, no TUI; prompt/run enabled, prints the URL
dmuxai serve --port 0   # pick a free port
```

### Auth

On the default loopback bind, `/api/*` is **tokenless**. Send `X-Dmuxai-Client: 1`
on writes from non-browser clients (curl, agents). Browsers use same-origin
`Origin` / `Sec-Fetch-Site` checks. Optional `Authorization: Bearer <token>` or
`?token=<token>` still works for standard API endpoints and is required when
`token_required` is true (`[web] require_token`, `DMUXAI_WEB_REQUIRE_TOKEN=1`,
`DMUXAI_WEB_TOKEN`, or non-loopback `--allow-remote`).

`GET /api/runs/{id}` includes manifest `diff` (diffstat metadata; patch on disk). `GET /api/runs/{id}/patch` returns the masked patch as `text/plain` (404 when absent; same auth as other `/api/runs*` routes).

SSE routes (`/api/events`, `/api/board/events`, `/api/runs/{id}/stream`,
`/api/global/projects/{repo_key}/runs/{run_id}/stream`) do **not** accept
`?token=` in the query string when a token is required (`401`). Non-browser
clients pass `Authorization: Bearer <token>`; browser `EventSource` clients call
`POST /api/sse-ticket` with `{"path":"<sse-route>"}` (using standard API auth)
to obtain a 60 s, single-use, path-bound ticket and open the stream with
`?ticket=<ticket>`. Tokenless loopback SSE works without a ticket. Request
logging never prints query strings of `/api/*` requests.

Discovery:

```json
{ "base_url": "http://127.0.0.1:7420", "port": 7420, "pid": 12345, "token_required": false }
```

Workspace: `<workspace>/.dmuxai/web.json`. User-level: `<state base>/web.json`
(`$DMUXAI_STATE_DIR` or `~/.local/state/dmuxai/web.json`), owner-only on Unix.

### Host and Origin rules (#27)

- Loopback (and WSL NAT listener): `Host` must match the bound address and port
  (port 80 also allows hostnames without `:80`).
- State-changing methods need matching `Origin` or `X-Dmuxai-Client: 1`.
- Tokenless cross-site GET on `/api/*` is `403`. Wrong or missing token when
  required is `401`.

### Routes

`todo` bodies are `{title, body?}`; `PATCH` accepts `{title?, body?, status?}`.
`{id}` is a to-do id. All routes below require the token.

| Method | Path | Request | Success | Errors |
| --- | --- | --- | --- | --- |
| GET | `/api/state` | — | `200` dashboard snapshot | 401, 403 |
| GET | `/api/events` | `?since=N` (`?ticket=T` or Bearer when token required) | `200` SSE | 401, 403 |
| POST | `/api/sse-ticket` | `{path}` (SSE route path) | `200` `{ticket, expires_in_secs}` (60 s, single-use, path-bound) | 400, 401, 403, 415 |
| GET | `/api/events/log` | `?since=N&limit=M` | `200` `{events, last_seq}` | 400, 401, 403 |
| POST | `/api/prompt` | `{text, agent?, mode?, attachments?}` | `202` `{accepted, conversation_id, agent}` | 400, 401, 403, 404, 409, 415, 504 (prompt not accepted within 10 s) |
| POST | `/api/attachments` | raw image bytes (png, jpeg, gif or webp; ≤ 10 MiB) | `201` `{name, bytes, mime}` | 400, 401, 403, 409, 413, 415 |
| GET | `/api/attachments/{name}` | — | `200` image bytes | 401, 403, 404 |
| DELETE | `/api/attachments/{name}` | — | `204` | 400, 401, 403, 404, 409 |
| POST | `/api/command` | `{command, ...}` (see below) | `200` `{ok, session}` | 400, 401, 403, 404, 409, 415, 504 |
| GET | `/api/todos` | — | `200` `[Todo]` | 401, 403, 503 |
| POST | `/api/todos` | `{title, body?}` | `201` `Todo` | 400, 401, 403, 413, 415, 503 |
| PATCH | `/api/todos/{id}` | `{title?, body?, status?}` | `200` `Todo` | 400, 401, 403, 404, 415, 503 |
| DELETE | `/api/todos/{id}` | — | `204` | 401, 403, 404, 503 |
| GET | `/api/jira/issues[?refresh=1]` | — | `200` `{configured, issues, error, fetched_at}` (read-only Jira search, 60 s cache) | 401 |
| POST | `/api/todos/{id}/run` | `{mode: "agent"\|"graph", agent?}` | `202` `Todo` | 400, 401, 403, 404, 409, 500, 503, 504 |
| GET | `/api/mcp/servers` | — | `200` `{servers, warnings}` | 401, 403, 503 |
| POST | `/api/import` | `{server, query}` | `200` `{imported, updated}` | 400, 401, 403, 404, 502, 503 |
| GET | `/api/spec-reviews` | `?graph_id=`, `?all=1`, `?scope=all` | `200` `{reviews}` | 401, 403 |
| POST | `/api/spec-reviews/{review_id}` | `{verdict, text?, spec_digest?}`; `?scope=all` | `200` review record | 400, 401, 403, 404, 409 |
| GET | `/api/docs/changes` | `?node=` optional | `200` `{turns, working_tree, working_tree_truncated}`. A turn diff adds `insertions`, `deletions` and `patch_truncated` on the turn, and `insertions`, `deletions`, `binary` on each file. Those fields are omitted when the turn diff is unavailable. | 401, 403 |
| GET | `/api/docs/changes/patch` | `?turn=<id>&path=<p>` | `200` `{path, patch, truncated, binary}` with `Cache-Control: no-store`. `patch` is that file's masked unified diff (from its `diff --git` header to the next file). | 401, 403, 404 |

`GET /api/docs/changes/patch` reads the in-memory turn patch (not persisted; dropped when the turn is evicted, at most 50 turns). The patch is masked and capped at 256 KiB on a line boundary. A file past that cap is `200` with an empty `patch` and `truncated: true`. A binary file is `200` with `binary: true` and an empty `patch`. Unknown turn, a path that is not in that turn, and view-only `serve` are `404` JSON `{"error":...}`. `insertions` and `deletions` on the turn are totals over the listed files that the turn diff matched.

`GET /api/spec-reviews` lists this workspace's pending reviews (`?graph_id=` or `?all=1` includes decided ones). `?scope=all` skips the workspace filter and adds `orphaned` (bool) and `orphan_reason` (string or null) on each review. It never returns spec file contents. `POST /api/spec-reviews/{review_id}` decides a pending review (`verdict`: `approve`, `request_changes`, `reject`, or `dismiss`) with the same human headers as board writes (`403` without them or on view-only `serve`). Without `?scope=all`, another workspace is `404`. `approve` and `request_changes` on an orphaned review are `409` (`run is no longer running; dismiss it`). `dismiss` sets `cancelled` (`by` = `owner`, `decided_ms` set, no verdict) only when the review is pending and orphaned; a review that may still be live is `409` (`run may still be active; reject it instead`). `reject` stays allowed for an orphan. A linked board item's `spec_review.status` is updated.

`GET /api/mcp/servers` lists configured `[[mcp.servers]]` entries for the dashboard. Each entry returns `name`, `kind` (`"generic"` | `"jira"` | `"confluence"`), `transport` (`"stdio"` | `"http"`), `enabled`, and optional `warnings`. Secret headers/env values and the legacy `runners` field are not returned. DmuxAI does not pass MCP servers to agents; `[[mcp.servers]]` is only used by the dashboard (the server list and Jira/Confluence import). The `runners` key in `[[mcp.servers]]` and `{mcp_config}` in custom agent specs are deprecated and ignored with a warning.

Status meanings:

- `400` invalid body (bad JSON, empty text, invalid status/mode, invalid
  `since`/`limit`); `413` body too large; `415` missing/wrong `Content-Type`.
- `404` unknown to-do or unknown agent, `409` busy agent / already running / a
  `serve` dashboard asked to prompt or run, `503` to-do board unavailable,
  `504` run request timed out (to-do run) or prompt accept timed out (`POST /api/prompt`).

`POST /api/command` runs a picker or lifecycle action the way the matching TUI
command does (`dmuxai --web` only; SPEC-dashboard-parity FR-781). `agent`
defaults to the selected agent:

| `command` | Fields | TUI equivalent |
| --- | --- | --- |
| `select_agent` | `agent` | `/agent` |
| `set_mode` | `agent?`, `mode` (ignored; one notice) | removed `/mode` (SPEC-acp-runners) |
| `load_models` | `agent?` | opening F2 |
| `select_model` | `agent?`, `model` | F2 |
| `set_effort` | `agent?`, `effort` (Codex) | `/effort` |
| `cancel` | `agent?` | Ctrl+C |
| `new_conversation` | `title?` | `/new` |
| `load_conversation` | `id` | `/resume`, F3 |
| `share` | `target` (`codex`/`cursor-agent`/`agy`; `cursor` alias) | `/share` |
| `status`, `toggle_details`, `quit` | — | `/status`, `/details`, `/quit` |

Busy agents refuse mode/model/effort changes (409); runners outside
`allowed_runners` are refused (403). With `dmuxai --web`, `/api/state` and SSE
snapshots also carry `session` (conversation, per-agent pickers, transcript
tail, recent conversations, slash commands).

Each snapshot includes a top-level `turn` object (FR-1650) for polling clients:

| Field | Type | Meaning |
| --- | --- | --- |
| `state` | string | `idle`, `running`, `awaiting_approval`, `needs_input`, `done`, or `failed` |
| `conversation_id` | string | Active conversation |
| `graph_id` | string\|null | Graph run id when a graph turn is in progress or awaiting approval |
| `since_ms` | int | Unix ms when this turn state began (0 when idle) |

`awaiting_approval` means a plan or sensitive replan revision waits for
`/graph approve` (dashboard or `POST /api/command`). `needs_input` means a
sensitive step gate (`waiting_gate`) needs `/graph continue`. While
`awaiting_approval`, the planning runner's `agents[].run.state` is also
`awaiting_approval`, not `done`.

`POST /api/prompt` submits the text exactly like pressing Enter in the TUI
(slash commands included). `/debug <bug description>` runs the selected agent
once, like `/direct` (no judge, no planner), with a built-in prompt that
reports reproduce, root cause, minimal fix, and verify. The dashboard
command palette (Ctrl+K) asks for the bug text and posts `/debug <text>`. `attachments` lists up to 10 names returned by
`POST /api/attachments`; the images join the next turn like `/image` or a
clipboard paste in the TUI (Cursor and AGY get `@<absolute path>` tokens, Codex
an "Attached images" line). Uploads and `DELETE /api/attachments/{name}` need
`dmuxai --web` (`403` on a view-only `serve`); the type is checked by magic
bytes, the server always picks the file name
(`<workspace>/.dmuxai/attachments/web-<uuid>.<ext>`), and only single-component
names of that shape inside the workspace attachments directory are served or
deleted (`400` on invalid names, `404` when missing, `204` on delete). `GET /api/events/log` returns events with
`seq > since` (default `0`), oldest first; `limit` is capped at `1000`.

`GET /api/events` is a Server-Sent Events stream:

- `event: snapshot` frames carry the full dashboard snapshot (as today).
- `event: state-change` frames carry one event record (see §4).
- `?since=N` replays events after `N` as `state-change` frames before live ones.
- The server sends a keep-alive comment every 15 s.

`serve` is view-only: `POST /api/prompt` and `POST /api/todos/{id}/run` return
`409` until DmuxAI runs with `--web`.

### curl examples

```bash
# discover the running dashboard (fields: base_url, port, pid, token)
cat .dmuxai/web.json
TOKEN="<token>"; URL="http://127.0.0.1:7420"

curl -s -H "Authorization: Bearer $TOKEN" "$URL/api/state"
curl -s -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -X POST "$URL/api/prompt" -d '{"text":"summarize the repo","agent":"agy"}'
curl -s -H "Authorization: Bearer $TOKEN" "$URL/api/events/log?since=0&limit=100"
curl -N -H "Authorization: Bearer $TOKEN" "$URL/api/events?since=0"   # SSE: snapshot + state-change
curl -s -H "Authorization: Bearer $TOKEN" "$URL/api/todos"
curl -s -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -X POST "$URL/api/todos" -d '{"title":"Write docs"}'
```

## 3. MCP server

New MCP work is on hold. This section describes the server that already
ships. See [CORE.md](CORE.md).

`dmuxai mcp` speaks MCP over stdio: newline-delimited JSON-RPC 2.0 on
stdin/stdout. Only protocol messages are written to stdout; diagnostics go to
stderr. Supported protocol versions (newest first): `2025-06-18`, `2025-03-26`,
`2024-11-05`.

Tools (`tools/list`):

| Tool | Arguments | Returns |
| --- | --- | --- |
| `todo_add` | `title` (required), `body` | Created to-do |
| `todo_list` | `status` (`open`\|`running`\|`done`) | Array of to-dos |
| `run` | `prompt`, `agent`, `model`, `approve_plan`, `allow_sensitive`, `graph`, `plan_only`, `todo_id`, `conversation_id` | Run outcome JSON (same keys as `run --json`), plus `approval_required: true` when the child exits `7`. The fields forward to the same child flags as the CLI: `model` → `--model` (requires `agent`, conflicts with `graph`), `conversation_id` → `--conversation` (requires `agent`; conflicts with `graph`, `plan_only`, `todo_id` and `approve_plan_id`; the id is validated before the child starts), `approve_plan` → `--approve-plan`, `allow_sensitive` → `--allow-sensitive`, `plan_only` → `--plan-only` (requires `graph`; conflicts with `approve_plan`, `approve_plan_id`, `agent` and `todo_id`). `agent` and `graph` are mutually exclusive. The deprecated `mode` argument is rejected with a removed-mode tool error; the MCP server never passes `--mode` or `--read-only`. |
| `status` | — | Status JSON (see §1) |
| `events_since` | `since` (≥0), `limit` (1–1000, default 200) | `{events, last_seq}` |
| `models` | `agent` (optional) | Available models and runner policy JSON (same as `dmuxai models --json`) |
| `board_add` | `title`, `kind` (required); `summary`, `grade`, `lane`, `plan_hash` or `prompt`, `workspace`, `by`, … | Created board item JSON (`exit_code` in errors); with `prompt` the item is returned in `planning.state = "planning"` and a detached planner attaches the plan |
| `board_list` | `lane[]`, `all`, `workspace` | Item array |
| `board_show` | `id` | One item |
| `board_update` | `id`, optional fields, `if_version` | Updated item |
| `board_move` | `id`, `lane` | Updated item |
| `board_plan` | `id`, `hash` or `steps` (+ optional `tasks`) | Item with plan revision |
| `board_pending` | `workspace` (optional) | `{items, count}` waiting for human action (`needs_decision`, `unknown`, unchecked `done`, a grill interview: `reason: "interview"` with `interview {interview_id, round, questions}`) |
| `board_say` | `id`, `text`, `from` | Item with thread |
| `board_wait` | `id` or global wait, `since_version`, `since_seq`, `timeout_secs` (≤300), `wait_for` | Item or `{timed_out:true,version}` |
| `board_prompt` | `id`, optional `hash` | `{prompt}` unmasked text from `graph-pending/` |
| `board_ask` | `id`, `text` (required); `revise`, `agent`, `model`, `by`, `resume` (`auto`\|`native`\|`fresh`\|`off`) | Item with planner answer or revised plan (blocks up to 900 s), plus `resume: {mode, agent}` for a plain ask |
| `board_run` | `id` (required); `by` | `in_progress` item (detached; records run id and moves to `done`/`unknown` on exit) |
| `board_session` | `id` | Read-only `{item_id, work_session, sessions, bindings, warning?}`; `bindings` are `{agent, status}` only |
| `board_link` | `id`, `run_id` (required); `by` | Item with a `run` session link read from that run's manifest (unknown run → exit 3) |
| `runs_list` | `status` (string or array of run statuses), `limit` (1–200, default 50) | `{runs}` like `dmuxai runs list --json`; invalid status or limit → `exit_code: 2` |
| `runs_show` | `run_id` (required), `progress` (0–200, default 50), `include_patch` (optional) | `{run, manifest, graph, approval, progress, diff}` like `GET /api/runs/{id}`; with `include_patch: true`, also `patch` (≤256 KiB, `patch_truncated` when cut); unknown run → `exit_code: 3`, invalid id → `exit_code: 2` |
| `interview_show` | `interview_id` (required) | The grill interview like `dmuxai interview show --json` (read-only) |
| `interview_answer_relay` | `interview_id`, `text` (the human's verbatim answer), `source_ref` (reference to the human's message), `round` (the `round` of the `interview_requested` the human was shown) (all required) | `{relayed, continued}`: the stored interview (answer by `relay:mcp`) and the result of `interview continue` (the next round, or the board item). Refused (`isError`) without `text`, `source_ref` or `round`, with `accept_recommended`, `wrap_up` or `confirm`, for a stale `round`, and when `DMUXAI_RUN_ID` is set |

`run` spawns a child `dmuxai run --json` (or `dmuxai todo run <id> --json`), adding
the forwarded flags, and blocks until it finishes, so the result is final. Tool
results use `content: [{type:"text", text:"<json>"}]` with `isError: true` on
failure; unknown tools return JSON-RPC `-32602`. A child exit code `7` (plan
approval, sensitive gate, or a plan-only agent reply) is always an `isError: true`
result whose `structuredContent` keeps `exit_code: 7`, the CLI error note and
`plan`/`text`, and adds `approval_required: true`. There is no MCP tool to
answer as the owner, accept recommended answers, wrap up or confirm a grill
interview; those stay human-only (TTY or dashboard).

Client configuration (generic):

```json
{ "command": "dmuxai", "args": ["mcp"], "cwd": "<repo>" }
```

Most clients wrap it, for example:

```json
{ "mcpServers": { "dmuxai": { "command": "dmuxai", "args": ["mcp"], "cwd": "<repo>" } } }
```

Cursor reads the same stdio server from project `.cursor/mcp.json`. The
`editors/vscode` extension writes that entry with **DmuxAI: Register Cursor MCP**.
On Windows the command is `wsl.exe`. An empty `dmuxai.wslDistro` auto-detects
the distro. A Windows-drive workspace is mapped to `/mnt/<drive>`. Cursor chat
can call the shipped tools such as `status` and `run`.
It cannot approve a plan; that stays a human action in the sidebar or dashboard.

## Decision board

The coordinator board is **user-level** state under `<state base>/board/`, not per
repo. Items from every workspace appear together. Bots use the same operations as
the owner through `dmuxai board …` or MCP `board_*` tools.

Typical loop (see [SPEC-decision-board](specs/SPEC-decision-board.md) §7):

1. One-call intake: `dmuxai board add -C <repo> --title … --kind feature --prompt - --bot coordinator --json` (prompt on stdin; add `--detach` to return at once). The board runs `dmuxai -C <repo> run --graph --plan-only --json -` (limit 900 s, one planning run per item) and attaches the plan; `planning.state` goes `planning` → `planned` or `failed`, or `interviewing` while the planner child waits on a grill interview (exit `8`, see [Manager bot: grill interview loop](#manager-bot-grill-interview-loop)). A fallback plan carries the warning `planner unavailable — fallback plan` in `board show`, `board pending` and the dashboard ([SPEC-board-intake](specs/SPEC-board-intake.md)).
2. Two-call alternative: `dmuxai -C <repo> run --graph --json -` — on exit `7`, take `plan_hash` — then `dmuxai board add -C <repo> --title … --kind feature --plan-hash <hash> --bot coordinator --json`. `--prompt` and `--plan-hash` are mutually exclusive (exit `2`); with `--key`, an existing item is returned without a second planning run.
3. Lane `auto`: `dmuxai board run <id>` (replaces the manual `board prompt` pipe).
4. Lane `needs_decision`: `dmuxai board wait <id> --for any` (or `board wait --any`); on `approve`, the board starts the run itself (moving the item to `in_progress`), so only call `dmuxai board run <id>` if `[board] auto_run_on_approve = false` or the lane is still `approved`; on `request_changes` or messages, revise with `dmuxai board ask <id> --revise --text …` (or `board plan --edit`) and reply with `board say`. A failed run moves to `unknown` and can be retried with the same hash from `<state base>/board/plans/<hash>.json`.
5. Bots poll with `dmuxai board events --since S`; plan prompts stay unmasked only under `graph-pending/<hash>.json` (and board plan copies `<state base>/board/plans/<hash>.json`).

Subcommands: `add` (`--key` for idempotency, `--prompt P|-` and `--detach` for
planner intake), `list`, `show`, `update`, `move`
(`--if-version`), `plan`, `prompt`, `decide`, `check` (`--text`), `pending`
(`--workspace`), `say`, `wait`, `events`, `rules`, `ask` (`--text`, `--revise`,
`--resume`, `--edit`, `--file`, `--agent`, `--model`, `--by`), `run` (`--detach`, `--by`), `session`,
`link` (`--run-id`).

Ask in the work session ([SPEC-board-ask-resume](specs/SPEC-board-ask-resume.md)):
`board ask <id> --text T [--resume auto|native|fresh|off]` (MCP `board_ask`
`resume`, HTTP ask body `resume`). The default is `auto`.

- With a work session, the ask runs
  `run --conversation <work conversation> --agent A --read-only --json -` in the
  item workspace. `A` is `--agent`, else the runner of the work session's last
  implement step, else the run's agent.
- `auto` resumes natively when the binding for `A` is active, otherwise it uses
  `summary`.
- `native` requires an active binding; otherwise it is a conflict (exit `4`;
  HTTP `409` with `reason: "no_active_binding"`).
- `fresh` always uses `summary`.
- `off` keeps the item-only ask.
- Without a work session, `auto` behaves as `off`, and `native`/`fresh` are
  usage errors.
- While the item has a live board run (lane `in_progress` with a run lock),
  `auto`/`fresh` run in a new conversation seeded with the summary, and
  `native` is a conflict.
- `--revise` ignores `--resume`.
- The planner thread message starts with `[native resume · A]` or
  `[summary resume · A]`. The ask session link records the conversation used.
- `--json`/MCP results add `resume: {mode: "native"|"summary"|"off", agent}`.
- Asks always pass `--read-only` and never pass `--allow-sensitive` or
  `--trust-workspace-config`.

File context and edit turns ([SPEC-md-viewer-chat](specs/SPEC-md-viewer-chat.md)):
`board ask <id> --text T [--file P] [--edit]` (HTTP ask body `file`, `mode`).

- `--file P` / `file` adds a "File in question" section to the prompt with the
  path and its content, masked and only when the file is at most 64 KiB of
  UTF-8 text; larger files send only the path. The path follows the
  Markdown viewer rules (inside the item workspace, or an allowed `.md` under
  home): out of bounds is `403` / exit `5`, missing is `404` / exit `3`.
- `--edit` / `mode: "edit"` runs one write turn in the work session:
  `dmuxai -C <ws> run --conversation <work conversation> --agent A
  --no-spec-first --json -` with the same hybrid resume, never `--read-only`,
  `--allow-sensitive`, `--trust-workspace-config` or `--approve-plan`. Without
  a work session it starts a new conversation seeded with the item summary.
  Exit `7` is reported as "needs approval — not applied".
- HTTP `mode: "edit"` needs the human browser headers (`Sec-Fetch-Site:
  same-origin`, `Sec-Fetch-Mode`, `X-Dmuxai-Human: 1`), otherwise `403`. CLI
  `--edit` is owner-only (TTY, `DMUXAI_RUN_ID` unset, typed item-id
  confirmation), otherwise exit `5`. MCP `board_ask` has no edit and rejects
  `edit`/`mode`.
- An edit is refused with `409` / exit `4` while the item is `in_progress`
  with a live run, and with `--revise`.
- After the turn the planner thread message lists the changed files (git
  status before/after, at most 50), and the ask session link has
  `mode: "edit"` and the changed `.md` paths. `--json` adds `mode: "edit"` and
  `changed_paths`. Lane, plan, decision and `checked` are unchanged.

Work sessions ([SPEC-board-work-session](specs/SPEC-board-work-session.md)):
every item has `sessions`, a list (at most 50, oldest dropped) of links to
where its board runs and asks did their work: `{kind: "run"|"ask", run_id?,
conversation_id?, graph_id?, workspace_path, agent?, model?, status, exit_code?,
started_ms, ended_ms?, md_paths[]}`. `status` is `running` while the child runs,
then `completed`, `failed`, `cancelled` or `awaiting_approval`. `md_paths` lists
up to 50 workspace-relative `.md` files whose `git status` changed during a run
(empty outside git). `dmuxai board session <id> [--json]` prints the work session
(the latest `run` link with a conversation) and, read from the workspace
conversation database without creating or migrating it, each provider binding's
`agent` and `status` (`active`/`stale`) — never the provider session id. A
missing workspace or database gives `bindings: []` and a `warning`.
`dmuxai board link <id> --run-id R` adds a `run` link from run `R`'s manifest in
the item's workspace (unknown run → exit `3`, invalid id → exit `2`).
Approval is **always human-only**: `decide` (every verdict, in every lane),
`check`, `move` into `auto`, and `rules --set` require `owner` (dashboard browser
request, or CLI with stdin and stdout on a TTY, `DMUXAI_RUN_ID` unset, and typed
item-id confirmation on `/dev/tty`). Nobody may `move` an item into `approved` or
`rejected` (use `board decide`). MCP callers default to `by=bot:mcp`; `by=owner`
over MCP or non-TTY CLI is rejected (exit `5`), and `board_decide` is not
exposed over MCP. Bots may run only `auto` items or items approved by `owner`;
`board run` and `board ask` never write `decision` or `checked`.

User-only `[board]` configuration (`$XDG_CONFIG_HOME/dmuxai/dmuxai.toml`; ignored
with a warning in workspace `dmuxai.toml`):

```toml
[board]
planner = "codex:gpt-5.4"
auto_run_on_approve = true
notify_command = ["notify-send", "dmuxai-board"]
notify_webhook_url = "https://hooks.example.test/board"
notify_webhook_secret_env = "DMUXAI_BOARD_SECRET"
notify_events = ["needs_decision", "decision", "message", "run_finished", "run_started", "awaiting_approval", "spec_review_requested", "interview_requested", "interview_confirmed", "waiting_decision"]
```

Board event kinds (`board events`, `board wait --any`, MCP `board_wait`, SSE
`/api/board/events`, and notify payload `event`; leave `notify_events` unset to
deliver all of them):

| Event | When | Extra fields |
| --- | --- | --- |
| `run_started` | `board run` moved the item to `in_progress` and starts the child | `plan_hash` |
| `awaiting_approval` | An item with a plan enters `needs_decision`, or gets a new plan revision there (once per revision; items without a plan only emit `needs_decision`) | `plan_hash`, `plan_revision` |
| `interview_requested` | A board intake (or a run linked to the item) waits on a grill interview round or confirmation; once per round. The item's `planning` holds `state: "interviewing"`, `interview_id`, `interview_round` and `interview_questions`, and a `grill_interview` thread message carries the hint | `interview_id`, `round`, `hint`, `questions` (≤20; `{n, title, body, recommended}`, each masked and at most 300 characters) |
| `interview_confirmed` | The owner confirmed and the SPEC+PLAN were written; the docs are linked on the item (`planning.interview_docs`, ask session `md_paths`) | `interview_id`, `round`, `spec_paths` |
| `spec_review_requested` | A run paused for a human spec review (`awaiting_spec_review`): the gate calls `board::notify_spec_review_requested` once each time a review becomes pending (each round), for the `in_progress` item named by the review's board item id / `DMUXAI_BOARD_ITEM_ID` (agent children do not inherit it) or for a run listed in the item's `run_ids`; a `spec_review` thread message is added next to the `planner` "Spec review requested" message. It is the only notification for a pending review; the older name `spec_review` in `notify_events` selects it | `review_id`, `spec_paths` (≤20, workspace-relative) |
| `waiting_decision` | `dmuxai --web` only. About once a minute, after `[board] waiting_alert_minutes` (user config; default 10; `0` off; max 10080), a `needs_decision` item with no decision, a grill round still waiting for an answer, or a pending spec review, is sent once per item version, interview round, or spec-review round. It only informs; decisions stay human-only. `notify_command` gets one JSON object on stdin and `notify_webhook_url` gets one POST | `waited_minutes`, `excerpt` (masked, ≤240), `dashboard_path` (`/api/board/<item_id>` when linked), for an interview round `interview_id` and `round`, and for a pending spec review `review_id`, `round`, `kind` `spec_review`, `spec_paths` (≤20, workspace-relative), `item_id` (the review's `board_item_id`, or empty), and `lane` when that item loads. Feedback text is not included |

`wait_for any` wakes on these kinds (even when written by another bot); the
`decision` and `message` filters ignore them, and a waiter never wakes on its own
writes.

### Manager bot loop

A manager bot can follow every workspace without polling each item:

1. Read what needs a human now: MCP `board_pending` (or `dmuxai board pending --json`).
2. Block for the next change: MCP `board_wait` with `since_seq` and `wait_for: "any"`
   (or `dmuxai board wait --any --since-seq S --json`); remember the returned `seq`.
3. On `run_started` / `run_finished`, inspect the run with MCP `runs_show`
   (`run_id` from the item's `run_ids`, or `dmuxai -C <repo> runs show <id> --json`);
   `runs_list` with `status: ["awaiting_approval", "failed"]` finds runs that need
   attention.
4. On `awaiting_approval` or `spec_review_requested`, tell the owner (the
   `approval.hint` from `runs_show` is the approve command); approval itself stays
   human-only.
5. Repeat from step 2 with the new `since_seq`.

### Manager bot: grill interview loop

When intake planning reaches the grill interview
([SPEC-grill-interview](specs/SPEC-grill-interview.md) FR-3917), the manager
bot relays between dmuxai and the human; it never answers on its own.

1. `dmuxai board add -C <repo> --title … --kind feature --prompt - --bot grok --json`
   returns the item with `planning.state = "interviewing"`, `interview_id`,
   `interview_round` and `interview_questions` (each with its `recommended`
   answer). The `interview_requested` notification, `board show`,
   `board pending` (`reason: "interview"`) and MCP `board_wait` carry the same
   `item_id`, `interview_id`, `round` and `questions`.
2. Show the questions and recommended answers to the human and wait for the
   reply. Never invent or summarize an answer.
3. Relay the human's words verbatim with a reference to their message:
   `dmuxai interview answer <id> --relayed --source-ref <message-link> --round <n> --text -`
   (stdin), or MCP `interview_answer_relay {interview_id, text, source_ref, round}`.
   `<n>` is required: it is the `round` of the `interview_requested` whose
   questions the human answered, so a late reply never lands on a newer round.
   The answer is stored as `relay:coordinator` (CLI) or `relay:mcp` (MCP) with
   `source_ref`, and a "Relayed answer for round N" message is posted on the item
   thread. dmuxai then asks the next round at once: a new `interview_requested`
   follows (back to step 2), or the confirmation is due.
4. Confirmation is human-only: ask the owner to run
   `dmuxai interview confirm <id>` on a terminal (or confirm in the dashboard).
   dmuxai writes SPEC+PLAN, attaches the plan (`planning.state = "planned"`),
   links the docs on the item, and emits `interview_confirmed`.
5. From here the normal loop applies: the owner approves Plan review and Spec
   review, and `board run` implements against the approved hashes.

Refusals: a relay without `--source-ref`, without `--round`, or with empty text
is exit `2`; a relay with `--accept-recommended`, `interview confirm --relayed`,
or any relay from an agent run (`DMUXAI_RUN_ID` set) is exit `5`; a relay for a
round that is not the waiting one (already answered, or not asked yet) is exit
`4`. Over MCP the same cases return
`isError: true`.

Dashboard HTTP (user-level, same Bearer token; `serve` and `--web`):

| Method | Path | Body / query | Success | Errors |
| --- | --- | --- | --- | --- |
| GET | `/api/board` | `?lane=`, `?workspace=`, `?all=` | `200` `{items, launch_allowed}` | 400, 401, 403 |
| POST | `/api/board` | `{title, kind, summary?, workspace?, prompt?}` | `201` item; with `prompt` (`--web` only, needs `workspace`) `202` item in `planning` | 400, 401, 403 |
| GET | `/api/board/pending` | `?workspace=` | `200` `{items, count}` | 400, 401, 403 |
| GET | `/api/board/{id}` | — | `200` item (`previous_steps` when present) | 400, 401, 403, 404 |
| GET | `/api/board/{id}/session` | — | `200` `{item_id, work_session, sessions, bindings, warning?}` (read-only) | 400, 401, 403, 404 |
| POST | `/api/board/{id}/decision` | `{verdict,text?,option?,plan_hash?}` (human headers required) | `200` item + `auto_run` | 400, 401, 403, 404, 409, 422 |
| POST | `/api/board/{id}/check` | `{text?}` (human headers required) | `200` item | 400, 401, 403, 404, 409 |
| POST | `/api/board/{id}/messages` | `{text}` | `200` item | 400, 401, 403, 404 |
| POST | `/api/board/{id}/plan` | `{steps, tasks?}` | `200` item | 400, 401, 403, 404, 422 |
| POST | `/api/board/{id}/lane` | `{lane}` (human headers required) | `200` item | 400, 401, 403, 404 |
| GET | `/api/board/rules` | — | `200` rules JSON | 401, 403 |
| PUT | `/api/board/rules` | rules JSON | `200` rules JSON | 400, 401, 403 |
| GET | `/api/board/events` | `?since=SEQ` (SSE) | `event: board` | 400, 401, 403 |
| POST | `/api/board/{id}/ask` | `{text,revise?,agent?,model?,resume?,file?,mode?}` (`mode`: `ask`\|`edit`) | `202` item plus planned `resume`, `mode`, `file` (`--web` only) | 400, 401, 403, 404, 409 |
| POST | `/api/board/{id}/run` | `{plan_hash?}` | `202` item (`--web` only) | 400, 401, 403, 404, 409 |

Dashboard writes act as `owner`. Owner writes (`POST /decision`, `POST /check`,
`POST /lane`, `PUT /rules`) require `Sec-Fetch-Site: same-origin`, `Sec-Fetch-Mode`, and
`X-Dmuxai-Human: 1` (else `403`). On the WSL interface listener only, a request
from the trusted Windows host with no `Sec-Fetch-*` headers is accepted when it
carries `X-Dmuxai-Human: 1` and `Origin: http://<Host>` (browsers send no fetch
metadata to a plain-HTTP non-loopback origin). Invalid item ids return `400`
before any store access.

Dashboard HTTP (user-level, same Bearer token; `serve` and `--web`):

| Method | Path | Body / query | Success | Errors |
| --- | --- | --- | --- | --- |
| GET | `/api/board` | `?lane=`, `?workspace=`, `?all=` | `200` `{items}` | 400, 401, 403 |
| GET | `/api/board/{id}` | — | `200` item (`previous_steps` when present) | 400, 401, 403, 404 |
| GET | `/api/board/{id}/session` | — | `200` `{item_id, work_session, sessions, bindings, warning?}` (read-only) | 400, 401, 403, 404 |
| POST | `/api/board/{id}/decision` | `{verdict,text?,option?,plan_hash?}` | `200` item | 400, 401, 403, 404, 409, 422 |
| POST | `/api/board/{id}/messages` | `{text}` | `200` item | 400, 401, 403, 404 |
| POST | `/api/board/{id}/plan` | `{steps, tasks?}` | `200` item | 400, 401, 403, 404, 422 |
| POST | `/api/board/{id}/lane` | `{lane}` | `200` item | 400, 401, 403, 404 |
| GET | `/api/board/rules` | — | `200` rules JSON | 401, 403 |
| PUT | `/api/board/rules` | rules JSON | `200` rules JSON | 400, 401, 403 |
| GET | `/api/board/events` | `?since=SEQ` (SSE) | `event: board` | 400, 401, 403 |

Dashboard writes act as `owner`. Invalid item ids return `400` before any store
access.

Exit codes match the headless agent API: usage `2`, not found `3`, conflict `4`,
forbidden `5`, validation `1`, internal `6`.

### `dmuxai memory`: memory CLI and trusted write lane (SPEC-grokbot-panel)

The same Obsidian memory as `mcp-memory`, as a plain CLI for any caller (`-C DIR`, `--json` on every verb; not configured -> exit `3`):

| Command | Who | Result |
| --- | --- | --- |
| `memory context [--project P]` | anyone | the `<memory>` block |
| `memory search QUERY [--limit N]` / `memory list [--target X]` | anyone | entries with their id (`e` + 8 hex) |
| `memory pending` | anyone | queued proposals with `proposedBy` |
| `memory propose --text T [--target X] [--requester R]` | anyone | queues a proposal for human approval (`proposedBy` = `requester:<R>` or `cli`) |
| `memory add --text T [--target X]` / `edit --id ID --text T` / `remove --id ID` | trusted requester only | writes the entry directly, no queue |

The write lane needs `--requester R` (or `DMUXAI_REQUESTER`) with `R` in the **user** config `[memory] trusted_requesters = ["grok"]` (default empty; a workspace `dmuxai.toml` value is ignored with a warning), and `DMUXAI_RUN_ID` unset, so an agent child of a dmuxai run cannot use it. Otherwise exit `5`; use `memory propose` instead. The lane never touches `human.md`, keeps the secret filter and the 200-character entry limit, and appends `{ts, requester, op, target, id}` (never the text) to `<memory root>/queue/lane-log.jsonl`. Approve and reject stay human-only (dashboard, `/memory`). Store only repo conventions, decisions with the reason, gotchas, durable repo facts and one-line handoff facts; never secrets, tokens, customer, company or personal data. The filter is a keyword check, not DLP.

### Memory MCP server

`dmuxai mcp-memory` is a stdio MCP server exposing Obsidian memory tools (`memory_get_context`, `memory_search`, `memory_propose`). DmuxAI does not pass MCP servers to agents; every agent configures MCP tools directly in its own native configuration.

Client configuration (generic):

```json
{
  "mcpServers": {
    "dmuxai-memory": {
      "command": "dmuxai",
      "args": ["mcp-memory", "--workspace", "<repo>"]
    }
  }
}
```

## 4. Events

Every agent turn, graph node, graph phase and to-do transition appends one JSON
line to `<workspace>/.dmuxai/events.jsonl`. Deleting the file is safe; `seq`
restarts at 1.

### Schema (version `v` = 1)

```json
{"v":1,"seq":12,"ts":"2026-10-17T11:22:33.456Z","ts_ms":1792236153456,
 "workspace":"/repo","kind":"node","task":"graph-plan-id","todo":null,
 "node":"implement-1","runner":"agy","model":"gemini-3.8-flash-high",
 "from_state":"ready","to_state":"running","message":null}
```

| Field | Type | Meaning |
| --- | --- | --- |
| `v` | int | Schema version (`1`) |
| `seq` | int | Per-workspace, strictly increasing, starts at 1 |
| `ts` | string | RFC 3339 UTC with milliseconds |
| `ts_ms` | int | Epoch milliseconds |
| `workspace` | string | Workspace label |
| `kind` | string | `agent`, `node`, `graph`, `todo` or `fallback` |
| `task` | string\|null | Graph run id |
| `todo` | string\|null | To-do id |
| `node` | string\|null | Graph node id |
| `runner` | string\|null | Runner id |
| `model` | string\|null | Model id |
| `from_state` | string\|null | Previous state |
| `to_state` | string | New state (never null) |
| `message` | string\|null | Detail (e.g. stall or failure text) |

Readers must ignore unknown fields; malformed lines are skipped.

### `kind` / `to_state` vocabulary

| `kind` | `to_state` values emitted |
| --- | --- |
| `agent` | `pending`, `started`, `running`, `completed`, `error`, `cancelled`, `stalled` |
| `activity` | `tool`, `file_edit`, `output` (runner activity and progress heartbeats) |
| `node` | `pending`, `ready`, `running`, `waiting_gate`, `completed`, `failed`, `skipped` |
| `graph` | `active`, `waiting_gate`, `completed`, `failed` |
| `todo` | `started` (→ running), `completed` (→ done), `failed` (running → open with an error), `open` (any other change to open) |
| `fallback` | `<runner>` (handing the turn to that runner) or `exhausted` (chain exhausted) |

Ordering guarantees:

- `seq` is strictly increasing within a workspace and shared across processes:
  each append takes `<workspace>/.dmuxai/events.lock` (created exclusively,
  treated as stale after 5 s, retried up to 2 s) and re-reads the last valid
  `seq` under the lock.
- One transition = exactly one line; unchanged state writes nothing.
- A write failure never blocks or crashes a runner.

### Catch-up patterns

| Reader | How |
| --- | --- |
| CLI | `dmuxai events --since N --limit M --json` (add `--follow` to keep tailing) |
| HTTP | `GET /api/events/log?since=N&limit=M` |
| HTTP SSE | `GET /api/events?since=N` (replays then streams `state-change` frames) |
| MCP | `events_since` with `{ since, limit }` |

## 5. Notifications

Configured under `[notify]` in `dmuxai.toml`. Delivery is best effort and never
blocks a runner. In a workspace `dmuxai.toml`, executable notification settings
(`command`, `webhook_url`, `webhook_secret_env`, and `secret_header`) require
workspace configuration trust (see [specs/SPEC-workspace-config-trust.md](specs/SPEC-workspace-config-trust.md)). Untrusted
workspace configurations have these keys stripped.

| Key | Default | Meaning |
| --- | --- | --- |
| `webhook_url` | — | HTTP(S) URL; each event is POSTed as JSON (redirects are not followed) |
| `webhook_secret_env` | — | Env var name holding the secret value (secrets never live in `dmuxai.toml`) |
| `secret_header` | `X-Dmuxai-Secret` | Header that carries the secret |
| `timeout_secs` | `5` | Per-delivery timeout (webhook and command) |
| `command` | — | argv array run once per event; event JSON on stdin, cwd = workspace, no shell unless configured |
| `events` | all | Only deliver events whose `to_state` is listed (the log keeps everything) |
| `stall_after_secs` | `600` | Busy-runner stall threshold; `0` disables the detector |

Delivery guarantees:

- One bounded queue of 256 events, delivered in order, off the runner/UI thread.
- An event that does not fit is dropped and the drop is logged.
- Failures and timeouts are appended to `<workspace>/.dmuxai/notify.log`; the
  secret and any URL query string are never logged.

```toml
[notify]
webhook_url = "https://example.invalid/hooks/dmuxai"
webhook_secret_env = "DMUXAI_WEBHOOK_SECRET"
secret_header = "X-Dmuxai-Secret"
timeout_secs = 5
events = ["completed", "failed", "stalled"]
stall_after_secs = 600
command = ["tee", "-a", "events.log"]
```

## 6. Configuration (`dmuxai.toml`)

User config loads first; workspace `dmuxai.toml` overrides per key. In a workspace `dmuxai.toml`, settings that run commands (`[[agents.custom]]`, `[notify] command`, external `[[skills.sources]]`), read secret environment variables (`[notify] webhook_secret_env`), or make network connections (`[notify] webhook_url`, git skill sources, `[todo] jira_base_url`) require workspace configuration trust via `dmuxai trust` (see [specs/SPEC-workspace-config-trust.md](specs/SPEC-workspace-config-trust.md)). Untrusted workspace settings are stripped with a warning.

The user config file is located using the following precedence:
1. `--config PATH` CLI flag
2. `DMUXAI_CONFIG` environment variable
3. `$XDG_CONFIG_HOME/dmuxai/dmuxai.toml`
4. `~/.config/dmuxai/dmuxai.toml` (via `HOME`)

An explicit config path passed via `--config` or `DMUXAI_CONFIG` that does not exist exits with status `2` (`config file not found: <path>`). Specifying a config file directly avoids changing `XDG_CONFIG_HOME`, keeping credential files intact. See `dmuxai init` for a commented starter file.

### `[workflow] grill_interview`

| Key | Default | Meaning |
| --- | --- | --- |
| `grill_interview` | `"on"` | `"on"` / `"off"` (or `true` / `false`). When on, every graph run that enters planning (complex verdict, `/plan`, `--plan-only`, board intake) first runs the built-in grill interview and writes SPEC+PLAN from the confirmed answers ([SPEC-grill-interview](specs/SPEC-grill-interview.md)). `/direct`, `--agent` runs and simple verdicts never interview. Other values are ignored with a config warning. `--no-grill` turns it off for one run. |

```toml
[workflow]
grill_interview = "on"
```

### `[graph]`

| Key | Default | Meaning |
| --- | --- | --- |
| `tasks_file` | `false` | When `true`, DmuxAI writes `<workspace>/.dmuxai/tasks/TASKS-<run id>.md` (UTF-8 markdown checklist) at plan approval and after each task status change. Write failures become a system note and never fail the run. |

```toml
[graph]
tasks_file = true
```

### `[skills.sources]` and `[stages.<stage>]`

Map Agent Skills (`SKILL.md` folders) to graph stages (see [specs/SPEC-stage-skills.md](specs/SPEC-stage-skills.md)):

| Key | Applies to | Meaning |
| --- | --- | --- |
| `path` | `[skills.sources.<name>]` | Local folder path containing `SKILL.md` (mutually exclusive with `git`). |
| `git` | `[skills.sources.<name>]` | Git repository URL (mutually exclusive with `path`; requires a full 40-char `rev` SHA). |
| `subdir` | `[skills.sources.<name>]` | Optional subfolder inside a `git` repository (or inside `path`) that holds `SKILL.md`. |
| `rev` | `[skills.sources.<name>]` | Full 40-character commit SHA pinned for a `git` source; sync with `dmuxai skills sync` and approve with `dmuxai skills approve <source>`. |

```toml
[skills.sources]
grill-me = { git = "https://github.com/mattpocock/skills", subdir = "grill-me", rev = "<40-char-commit-sha>" }
local-review = { path = "./skills/review-checklist" }
```

### `[runners.default]` / `[runners.<id>]` / `[runners.<id>.models."<model>"]`

Per-runner and per-model system prompts. User config sets defaults; workspace `dmuxai.toml` overrides per key. In a workspace `dmuxai.toml`, `system_prompt_file` paths that resolve outside the workspace root require workspace configuration trust; otherwise they are stripped when untrusted.

| Key | Default | Meaning |
| --- | --- | --- |
| `system_prompt` | — | Inline prompt text (mutually exclusive with `system_prompt_file`). |
| `system_prompt_file` | — | Path to a prompt file, relative to the config file that sets it unless absolute. |
| `prompt_inject` | `session` | `session` (inject on fresh session or hash change) or `always` (every turn). |
| `prompt_roles` | `["chat", "worker"]` | Roles that may receive the prompt; `judge`/`triage`/`planner`/`replan`/`summary`/`interview` never do. |
| `builtin_prompt` | `true` | Whether the built-in prompt may be used for this runner (or for runners without their own value under `[runners.default]`). `false` disables built-ins; a runner value beats the default value. |
| `models` | — | Per-model prompt tables keyed by model id (`[runners.<id>.models."<model>"]`). Not allowed under `[runners.default]` (warns and is ignored). |
| `model` | — | Per-runner model profile (`[runners.<id>] model = "..."`); validated with `validate_model_for_runner` (built-in) / `allowed_models` (custom). Invalid values are dropped with a config warning. `[runners.default] model` is ignored with a warning. |
| `fallback` | — | Ordered chain of `"<runner>"` or `"<runner>:<model>"` targets tried when the runner fails for provider reasons or stalls; empty array disables the default chain for that runner; missing/empty means old behaviour. Invalid targets are dropped with a config warning. |
| `stall_timeout_secs` | `240` | No-progress seconds that trigger a stall when the runner has a non-empty chain; `0` disables. |
| `stall_api_retries` | `3` | Consecutive `API error (attempt N)` retry lines that trigger a stall; `0` disables. |

Model policy (SPEC-open-model-lists): `cursor-agent` (`cursor`) and `agy` accept any non-fast model id their CLI reports (`dmuxai models --agent cursor-agent|agy`). Ids containing `fast` are blocked for every runner unless the **user** config sets:

```toml
[models]
allow_fast = true   # user config only; a workspace dmuxai.toml [models] table is ignored
hide_flash = true   # user config only (default false); hides flash models from web model menu and TUI F2 picker
```


`[runners.<id>.models."<model>"]` accepts `system_prompt`, `system_prompt_file`, and `prompt_inject` with the same validation, 32 KiB cap, relative-path rules, and warnings as the runner table. Model ids match case-insensitively after trimming. An explicitly empty/whitespace prompt at the model or runner level means "no prompt" and stops resolution; it does not fall through to built-ins or `[runners.default]`.

Resolution order for a turn's prompt (first match wins; built-ins only on write turns):

1. `[runners.<runner>.models."<model>"]`
2. `[runners.<runner>]`
3. Built-in by model (`gemini-*` → AGY/Gemini Flash, `composer-2.5` → Cursor, runner `cursor-agent` + `grok-4.7*` → Cursor Grok)
4. Built-in by runner (`agy` → AGY/Gemini Flash, `cursor-agent` → Cursor, `grok` → Grok Build)
5. `[runners.default]`
6. None

Built-in source labels are `builtin:model:gemini`, `builtin:model:composer-2.5`, `builtin:model:cursor:grok-4.7`, `builtin:runner:agy`, `builtin:runner:cursor`, and `builtin:runner:grok`. `prompt_inject` resolves model entry > runner table > default > `session`; built-ins use the runner/default value. Switching model changes the prompt hash and re-injects on the `session` cadence.

```toml
[runners.default]
builtin_prompt = true
system_prompt = "Follow these rules."
prompt_inject = "session"
prompt_roles = ["chat", "worker"]

[runners.codex]
system_prompt_file = "prompts/codex.md"

[runners.cursor-agent]
builtin_prompt = false

[runners.cursor-agent.models."composer-2.5"]
system_prompt_file = "prompts/composer.md"
prompt_inject = "session"
```

Precedence for a turn's effective model: explicit (`--model` / explicit request) >
selected (F2 picker / `ModelCatalog.selected`) > `[runners.<id>] model` >
custom agent `default_model` > runner default (Cursor → `composer-2.5`) >
provider default (no `--model`).

## 7. Environment variables and child process policy

### Environment variables

| Variable | Meaning |
| --- | --- |
| `DMUXAI_CONFIG` | Path to the user configuration file (`dmuxai.toml`). Overridden by `--config PATH`. |
| `DMUXAI_WORKSPACE` | Canonical workspace directory (defaults to current directory or `-C`). |
| `DMUXAI_STATE_DIR` | Custom root directory for DmuxAI state databases and conversations. |
| `DMUXAI_TRUST_WORKSPACE_CONFIG` | Opt in to trust workspace configuration for the current process (`1`, `true`, or `yes`). Does not write to persistent trust store. |
| `DMUXAI_WEB_TOKEN` | Bearer token for the web dashboard (32–128 characters of `[A-Za-z0-9_-]`). |
| `DMUXAI_MCP_CONFIG` | Legacy MCP configuration path (deprecated; scrubbed from child environments). |
| `DMUXAI_*_BIN` | Explicit executable paths for runner CLIs (`DMUXAI_CURSOR_BIN`, `DMUXAI_AGY_BIN`, `DMUXAI_CODEX_BIN`, `DMUXAI_OPENCODE_BIN`, `DMUXAI_GROK_BIN`). |
| `DMUXAI_FORCE_COLOR` | Force color output even when `NO_COLOR` is set. |
| `DMUXAI_REDUCED_MOTION` | Disable motion animations in the TUI. |

### Child process environment policy

Every child process spawned by DmuxAI (including agents, runner CLIs, custom commands, MCP servers, and notify webhooks/commands) has DmuxAI-internal variables stripped from its environment to prevent unintended privilege escalation or leaking parent settings:

- **Removed from child environments:**
  - `DMUXAI_WEB_TOKEN`: Secret dashboard API token (never leaked to agent processes).
  - `DMUXAI_MCP_CONFIG`: Legacy MCP configuration path (always scrubbed; DmuxAI no longer propagates MCP configs to runners).
  - `DMUXAI_CONFIG`: Config file path (child tools or nested DmuxAI instances use standard workspace/default configuration isolation).
- **Preserved in child environments:**
  - `XDG_*` (such as `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME`) and `HOME` are **always kept untouched**, preserving child access to git, GitHub CLI (`gh`), ssh keys, and system tool configurations.
  - Other `DMUXAI_*` variables (`DMUXAI_STATE_DIR`, `DMUXAI_WORKSPACE`, runner binary paths, `DMUXAI_REDUCED_MOTION`, `DMUXAI_FORCE_COLOR`) are kept so child processes or subcommands can resolve workspace state and user preferences.

