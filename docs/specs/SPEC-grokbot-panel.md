# SPEC: Grokbot panel (external-orchestrator requests + Grok Bot-managed memory)

Status: in progress. PR 1 (FR-4450..FR-4452) shipped the requester tag (#445). PR 2 (FR-4459..FR-4463) added the memory CLI and write lane (#456, merged). **Decision t874u (2026-12-06): the Grokbot panel is a plugin, not core.** The core PR 3 (`GET /api/grokbot`, sidebar panel) is cancelled; PR 3 is docs only and records what the plugin runtime and Host API must provide (section 6.1, FR-4495..FR-4499). IDs 4453..4458 and 4464..4469 stay reserved for the plugin's behavior and Phase 2; each implementing PR adds its own requirement and test rows with its tests.
Owner: Dongjin
Created: 2026-12-03
Baseline: `d9e14f6` (v0.5.2)
Related: SPEC-decision-board (FR-3101..), SPEC-board-intake (FR-3861), SPEC-coordinator-observability (FR-3135..), SPEC-grill-interview (FR-3917), SPEC-headless-runs-dashboard (FR-2800..FR-2817), SPEC-obsidian-memory (FR-720..FR-733), SPEC-memory-default-dir (FR-878). SPEC-plugins (plugin runtime, `dmuxai.host/v1`, service kind). This spec uses FR/TC-4450..4469 and FR-4495..4499 (highest existing ID before it was 4410, checked on origin/main and every remote branch).

## 1. Decision summary

Dongjin uses Grok Bot (a desktop assistant) to plan work and hand coding to dmuxai. He wants a **Grokbot** button in the dashboard that lists what Grok Bot asked dmuxai to do, with status and result, and he wants Grok Bot to manage the shared memory itself. Decisions (t854u, t855u): no new MCP tools (the VISION MCP hold stays), so everything goes through the existing `dmuxai run` CLI plus new CLI subcommands. Grok Bot labels its runs with `--requester grok --request-note "..."` (env equivalents exist) against one shared state base; a read-only panel lists them together with bot-created board items. Memory gets a `dmuxai memory` CLI with a trusted-requester write lane (add, edit, remove) that writes without the approval queue; every other caller can only propose. The secret filter and size limits stay. Nothing is stored in a new database, dmuxai never calls Grok Bot, and plan, spec and grill approval stay human-only. **Plugin decision (t874u):** the panel and its data endpoint do not live in dmuxai core. A `grokbot` plugin (kind `service`, official) reads boards, runs and pending memory proposals through a read-only Host API and shows them in a dashboard panel slot; it has no approve controls. Core keeps only requester tagging and the memory CLI with its write lane.

## 2. Scope

### In scope

- Phase 1 PR 1: `requester` and `request_note` on runs (CLI flags, env vars), stored in the run manifest and shown by `runs list|show` (text and `--json`) and `/api/runs`, masked, note capped at 280 chars.
- Phase 1 PR 2: `dmuxai memory context|search|list|propose|pending` for everyone, and `memory add|edit|remove` as a write lane for trusted requesters (`[memory] trusted_requesters`, user-level config). A write log records every lane write. Proposals record who proposed them.
- Phase 1 PR 3 (docs only, no code): this spec, the plan, the tasks, `docs/GROKBOT.md` (loop, shared state base recipe, memory rules) and the VISION memory wording; section 6.1 states what the plugin runtime and Host API must provide.
- Plugin work (after the plugin runtime): the minimal read-only Host API and panel slot (FR-4496, FR-4497), then the `grokbot` plugin that renders the **Grokbot** panel (needs-you strip, requester filter, request list, detail drawer with links into Board and Runs) from `GET api/grokbot` on its own server.
- Phase 2: auto-queued handoff proposal when a requester run ends, a Memory section in the panel, a reply box for board-backed requests.

### Out of scope / non-goals

- **Grokbot code in dmuxai core**: no `GET /api/grokbot` in the core router, no Grokbot module or sidebar item in `src/web` or the built-in dashboard plugin. The panel is a plugin (t874u).
- **Any MCP change**: no new tool, no change to `dmuxai mcp` or `dmuxai mcp-memory`. The VISION MCP hold sentence stays.
- Network calls from dmuxai to Grok Bot (the user-configured `[board] notify_*` stays the only outbound path).
- A new request database, a second memory store, embeddings, vault sync, reading Grok Bot's own store.
- Bot-side approval of anything except what this spec adds: plan approval, spec review, grill confirm and board decide/check stay human-only (FR-3913, FR-3917). Memory proposals from non-trusted callers still need human approval (FR-725).
- Authenticating the requester name. It is a label; the memory write lane is protected by the user-level allowlist plus the run-originated refusal (FR-4461), not by the label alone.
- Storing domain knowledge in dmuxai memory beyond the allowed kinds in FR-4462.

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| OQ-4450 | Decided (t854u): panel is generic (all requesters) and labelled Grokbot, with a requester filter. | Dongjin | closed |
| OQ-4451 | Decided (t854u): Grok Bot manages memory directly through a trusted-requester write lane; other agents only propose. | Dongjin | closed |
| OQ-4452 | Decided (t854u): one shared state base plus `--requester` / `--request-note` (env `DMUXAI_REQUESTER` / `DMUXAI_REQUEST_NOTE`). run-orch.sh-style callers keep a per-tag scratch dir but point `XDG_STATE_HOME` at the shared base (FR-4469). | Dongjin | closed |
| OQ-4453 | Decided (t855u): no MCP changes at all. | Dongjin | closed |
| OQ-4454 | `[memory] trusted_requesters` default is empty (lane off until set in the user config, for example `["grok"]`), so enabling the lane is an explicit owner step. | Dongjin | PR 2 review |
| OQ-4456 | Decided (t874u): the Grokbot panel is a plugin (service kind, official); core keeps the memory CLI/lane and requester tagging only. | Dongjin | closed |
| OQ-4457 | Decided (t874u): the first version of the panel has no approve, decide or start controls; links into Board and Runs only. | Dongjin | closed |
| OQ-4458 | Where the plugin source lives and how it is written: default `plugins/grokbot/` in this repository, one Python 3 standard-library script plus static files (no build step), installed with `dmuxai plugin install grokbot` from files embedded in the core binary. Alternatives: `examples/plugins/grokbot`, or a Rust binary with its own release asset. | Dongjin | plugin PR spec review |
| OQ-4455 | Shared state base location is not chosen by dmuxai: callers set `XDG_STATE_HOME`; the doc recommends `~/.local/state` (the XDG default). | Dongjin | PR 3 review |

## 3. Terms and state model

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| Request | One thing an external orchestrator asked dmuxai to do. Either a board item whose `source.bot` is set, or a run whose manifest has `requester` and which is not listed in a shown item's `run_ids` | A to-do, a plan |
| Requester | Short label of the caller, `^[a-z0-9][a-z0-9_-]{0,31}$`, e.g. `grok`. `owner` is reserved and refused | An identity or credential |
| Request note | One short line (at most 280 chars) saying why the run was started | The prompt (never stored; FR-2800 stays) |
| Request status | For a board item: its lane plus `planning.state`. For a run: the run status. Rolled up as `needs_you`, `running`, `done`, `failed`, `cancelled` | Run status alone |
| Needs you | Anything waiting for a human: `needs_decision`, `interviewing`, spec review pending, run `awaiting_approval`, pending memory proposal | A bot-actionable state |
| Trusted requester | A requester named in the user-level `[memory] trusted_requesters` | Any caller that types `--requester grok` |
| Write lane | `memory add|edit|remove` by a trusted requester: writes entries directly, logged | The proposal queue (FR-725) |
| Entry id | `e` + the first 8 hex of sha256 of `<target>\n<entry line>`; shown by `memory list` and `memory search` | A line number |

Roll-up (read-only, derived on each read): item lane `needs_decision` / `interviewing` / pending spec review -> `needs_you`; `in_progress` or run `active|running` -> `running`; `done` or run `completed` -> `done`; `unknown` or run `failed` -> `failed`; `rejected` or run `cancelled` -> `cancelled`; `auto` / `approved` (not started) -> `running` shown as "queued".

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| FR-4450 | Must | Given `dmuxai run ... --requester grok --request-note "fix #123"` (also `run --graph` and `todo run`), or env `DMUXAI_REQUESTER` / `DMUXAI_REQUEST_NOTE` (a flag beats its env var) | Then the run manifest gets `requester` and `request_note` (additive optional fields, `schema_version` unchanged), and exit codes and JSON output are otherwise unchanged; the `--json` outcome adds `requester` and `request_note` when set | Without them nothing changes; old manifests without the fields still load | TC-4450 |
| FR-4451 | Must | Given a requester or note | Then requester matches `^[a-z0-9][a-z0-9_-]{0,31}$` and is not `owner`; the note is trimmed, at most 280 chars (Unicode scalars), newlines collapsed to single spaces, and secret-masked with the manifest masking (`mask_sensitive_tokens`) before it is stored | Invalid requester, `owner`, a note over 280 chars, or a note without a requester -> usage error, exit 2, before any run starts or any file is written; empty note counts as absent | TC-4451 |
| FR-4452 | Must | Given runs with requesters | Then `runs list [--requester R]` (text and `--json`), `runs show` (text and `--json`) and `GET /api/runs[?requester=R]` / `GET /api/runs/{id}` include `requester` and `request_note`, masked again at read time; the text list line shows the requester after the runner/model column | An unknown requester filter gives an empty list, not an error; a malformed `--requester` filter value exits 2 | TC-4452 |
| FR-4459 | Must | Given a `[memory]` vault is configured, any caller (flag `-C DIR` selects the workspace like other subcommands) | Then `dmuxai memory context [--project P]`, `memory search QUERY [--limit N]`, `memory list [--target X]`, `memory pending` and `memory propose --text T [--target X] [--requester R]` work, each with `--json`; `list` and `search` print each entry's id (FR-4460), `propose` queues a proposal (FR-725) whose new optional field `proposedBy` is `requester:<R>` (flag, else env `DMUXAI_REQUESTER`) or `cli`, and `pending` and `GET /api/memory` include `proposedBy` | Memory not configured -> exit 3 with `memory is not configured: set [memory] vault in dmuxai.toml`; unknown flag, bad target, invalid requester or `owner` -> exit 2; secret/too long/multi-line text is rejected by the existing filter with exit 2; there is no approve or reject subcommand (human only); `memory propose` never writes an entry | TC-4459 |
| FR-4460 | Must | Given `[memory]` is configured, `--requester R` (or `DMUXAI_REQUESTER`) names a trusted requester, and `DMUXAI_RUN_ID` is unset | Then `dmuxai memory add --text T [--target X]`, `memory edit --id ID --text T` and `memory remove --id ID` write the entry file directly (no queue) in the existing entry format (`- [YYYY-MM-DD] text <!-- src: requester:R -->`, target default `projects/<project>.md`, same target and name rules as FR-723, entry added to a new file's frontmatter and index like `/remember`); `edit` replaces the entry in place with today's date (UTC); `remove` deletes the line; an entry id is `e` + the first 8 hex of sha256 of `<target>\n<entry line>` as printed by `memory list`; `add` and `edit` print the resulting id; every write is appended as one JSON line `{ts, requester, op, target, id}` (no text) to `<memory root>/queue/lane-log.jsonl` | Untrusted or missing requester -> exit 5 with a hint to use `memory propose`; unknown id -> exit 3; duplicate text in the target (add, or edit producing one) -> exit 4; target `human.md` or an id from `human.md` -> exit 2 (the lane never touches `human.md`); the file is replaced atomically (temp file + rename) and if the log line cannot be appended the entry file is left unchanged and the command fails with exit 1 | TC-4460 |
| FR-4461 | Must | Given a lane command (`add`, `edit`, `remove`) | Then it is refused with exit 5 and nothing is written when `DMUXAI_RUN_ID` is set (an agent child of a dmuxai run), or when the requester is trusted only by a workspace `dmuxai.toml`; `[memory] trusted_requesters` (array of requester labels, default empty) is read from the user config only, a workspace `trusted_requesters` is ignored with the warning `[memory] trusted_requesters in workspace dmuxai.toml is ignored (user config only)`; the human actions `/remember` and the dashboard Save are unchanged | A trusted requester without the lane being configured, an empty list, or an unknown label -> exit 5; invalid labels in the list are ignored with a warning | TC-4461 |
| FR-4462 | Must | Given any text going into memory (lane add/edit, propose) | Then the existing validation applies unchanged (FR-723/FR-724): one line, at most 200 chars, keyword secret filter, and the budgets of FR-721 stay; `dmuxai memory --help` states what may be stored (repo conventions, decisions with the reason, gotchas, durable repo facts, one-line handoff facts) and what must never be stored (secrets, tokens, passwords, API keys, private keys, customer or company data, personal data, private chat content, raw logs, long code) and that the filter is a keyword check, not DLP | Rejected text -> exit 2 with the existing rejection message; nothing is written or logged | TC-4462 |
| FR-4463 | Must | Given `[memory] inject = true` | Then an entry written by the lane is in the `<memory>` context block from the next read (and so in the next run's prompt, FR-722) and a removed or edited entry is gone or changed there; the request note and requester never enter the block | `inject = false` -> no block (unchanged) | TC-4463 |

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-4450 | FR-4450 | integration | Fake runner, temp state | `run --requester grok --request-note N` (flags), the env variant, flag-over-env, none; `run --graph`; `todo run` | Manifest has both fields; flag beats env; none -> fields absent; `--json` outcome carries them only when set; old manifest fixture loads | `tests/headless_runs_journal.rs` `tc_4450_requester_tag` |
| TC-4451 | FR-4451 | unit | none | Valid and invalid requesters, `owner`, 280/281-char note (also multibyte), newline, `sk-...` text, note without requester, empty note | exit 2 on invalid / `owner` / over-length / orphan note before any manifest exists; newline collapsed; secret masked in the stored manifest | `src/run_journal.rs` `tc_4451_requester_validation`, `src/cli.rs` `tc_4451_requester_usage_errors` |
| TC-4452 | FR-4452 | integration | Three runs, two requesters, one without | `runs list --requester`, `runs list --json`, `runs show` (text and `--json`), GET `/api/runs?requester=`, GET `/api/runs/{id}` | Fields present and masked; filter exact; unknown -> empty; malformed filter -> exit 2; text list shows the requester | `tests/run_journal_cli.rs`, `tests/serve_runs_api.rs` `tc_4452_*` |
| TC-4459 | FR-4459 | integration | Temp vault via user config (`XDG_CONFIG_HOME`), and a run without a vault | `memory context|search|list|pending`, `propose` with and without `--requester` / env, unknown flag, `owner`, secret text, `memory approve` | Output and exit codes per FR; propose queues with `proposedBy`; `pending --json` and the `/api/memory` JSON carry it; `approve`/`reject` are unknown subcommands; no entry written by propose | `tests/memory_cli.rs` `tc_4459_memory_cli_read_and_propose` |
| TC-4460 | FR-4460 | integration | Same vault, user config `trusted_requesters = ["grok"]` | `memory add|edit|remove` as `grok`; as `other`; without requester; duplicate; unknown id; target `human.md`; unwritable log | Entries added/edited/removed with the expected line format; ids match `list`; lane-log lines without text; exit 5/3/4/2/1 as specified; `human.md` untouched; entry file unchanged when the log fails | `tests/memory_cli.rs` `tc_4460_write_lane` |
| TC-4461 | FR-4461 | integration | Same, plus a variant with `DMUXAI_RUN_ID` set and a variant with `trusted_requesters` only in a workspace `dmuxai.toml` | Lane commands in each variant | Exit 5 and no file change in each; the workspace warning is printed; empty or absent list refuses | `tests/memory_cli.rs` `tc_4461_lane_refusals`, `src/settings.rs` `tc_4461_trusted_requesters_user_only` |
| TC-4462 | FR-4462 | unit + integration | none | add/edit/propose with each forbidden keyword class, a 201-char text, a two-line text; `memory --help` | Rejected with the existing messages, exit 2, no write or log; help text contains the allowed and never lists and the not-DLP note | `tests/memory_cli.rs` `tc_4462_policy_and_help`, `src/memory.rs` `tc_4462_lane_validation` |
| TC-4463 | FR-4463 | unit | Temp memory root | Lane add, edit, remove, then `build_context` | The block contains the entry after add, the new text after edit, nothing after remove; no requester string in the block | `src/memory.rs` `tc_4463_lane_write_in_context` |

## Planned (IDs 4453..4458, 4464..4469 and 4495..4499 reserved, added by the later PRs)

- **Plugin runtime and Host API (FR-4495..FR-4499, section 6.1):** read-only Host API subset with a scoped capability token, the panel slot (registry, proxy, sandboxed iframe, navigate message), token and ticket rules, lifecycle. Owned by the plugin work; each requirement lists the test its PR adds.
- **`grokbot` plugin (FR-4453..FR-4458, NFR-4464, NFR-4465, FR-4469):** `GET api/grokbot` on the plugin's own server builds the request list from `GET /api/board` (items with `source.bot`), `GET /api/runs?requester=` (at most 200 manifests, no log reads, no per-run reads beyond the detail drawer) and `GET /api/memory/pending`, with the roll-up of section 3, a needs-you list and a requester filter; the panel (UI sketch below) shows the list and a detail drawer with links into Board and Runs (links only, no approve controls, no action message); NFR-4465 is the review check that no MCP file changes and the plugin makes no network call except to the Host API; FR-4469 is `docs/GROKBOT.md`.
- **Phase 2:** auto handoff proposal when a requester run ends (core, needs its own spec row), a Memory section in the panel, a reply box for board-backed requests (needs a write scope, so its own decision).
- **Not planned:** any MCP change (the VISION MCP hold stays), a request database, network calls to Grok Bot, bot-side approval of plans, specs or grills, Grokbot code in core.

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| Persistence | Run manifest: optional `requester`, `request_note`. Memory proposal: optional `proposedBy`. New append-only `<memory root>/queue/lane-log.jsonl`. Board item: no change. the plugin derives its list on read from the Host API; no request database | Old readers ignore unknown fields (serde defaults); old files load; rollback = stop writing the fields | TC-4450 |
| Where it lives | Board: user-level `<state base>/board/`. Runs: per-workspace journal under the state base. Memory: `<vault>/<dir>` (default `<vault>/memory`). With one shared state base the plugin lists board items from every workspace and requester runs of the dashboard's workspace (the Host API serves one workspace) | A caller with its own `XDG_STATE_HOME` stays invisible to the dashboard; documented in `docs/GROKBOT.md` | later PRs add the tests |
| Provider protocol | None. Runners and prompts are unchanged; the request note is not sent to agents | n/a | TC-4450 |
| MCP | No change at all (VISION hold stays) | n/a | review: no diff under `src/mcp_server.rs`, `src/memory_mcp.rs`, `src/mcp/` |
| Security / permissions | `--requester` / `DMUXAI_REQUESTER` is a label. Write lane needs the user-level `trusted_requesters` allowlist and no `DMUXAI_RUN_ID`, so an agent child run cannot write memory through it; every lane write is logged without text. The plugin has read-only Host API scopes (`runs.read`, `board.read`, `memory.pending.read`), never receives the dashboard token, and is reached by the browser only through a panel ticket (FR-4498). No Grok Bot network call. Plan/spec/grill/board approvals stay human-only | Must not weaken FR-3108, FR-3913, FR-3917; proposals from non-trusted callers still need FR-725 approval | later PRs add the refusal tests |
| Shared memory contents | Allowed and forbidden lists in FR-4462; the vault is local and outside this public repo; no company, customer or personal data; free models never get company code (owner rule) | The secret filter is a keyword check, so Grok Bot is responsible for what it writes; entries are editable in the vault and via `memory remove` | later PRs add the tests |
| Platform | Linux only; no new dependency in core; the plugin uses the Python 3 standard library | n/a | later PRs add the tests |
| Grok Bot side (not dmuxai code) | Grok Bot calls the CLI; dmuxai never reads Grok Bot's own store | Out of this repo | FR-4469 |

### 6.1 Requirements on the plugin runtime and Host API (hand-off to the plugin work)

Dongjin (t874u): the Grokbot panel is a **plugin**, not core. This section is what the plugin runtime (SPEC-plugins, in progress in `feat/plugin-runtime`) and the dashboard must provide so the `grokbot` plugin can exist. It pulls a minimal subset of SPEC-plugins PR 5 (Host API over loopback, service launcher) and of its reserved panel-extension block (ids 4590..4599) forward. IDs FR-4495..FR-4499 are reserved for it here (checked against origin/main and every remote branch; SPEC-plugins uses 4500..4599, @session uses 4480..4494). No test rows exist yet: each requirement lists the test that its implementing PR must add, and rows are added to this spec by that PR.

**Scope the plugin needs (and nothing more).** The plugin only reads: runs that carry a `requester`, board items created with `--bot`, and pending memory proposals. It renders a list, a "Needs you" strip, a requester filter and a detail drawer with links into Board and Runs. It never approves, decides, confirms, starts a run, writes memory or calls Grok Bot.

**FR-4495 Plugin identity and shipping.**

- Name `grokbot`, kind `service`, source in this repository at `plugins/grokbot/` (OQ-4458), class **official** (SPEC-plugins FR-4553: trust carries over to a new version only while the permissions are unchanged).
- No build step on the user's machine (SPEC-plugins OQ-4515): the plugin is one executable script with a `#!/usr/bin/env python3` shebang, Python 3 standard library only, plus static files next to it. A Rust binary is the alternative if Dongjin prefers; it would need a release asset, so the script is the default.
- Single-binary releases stay: `dmuxai plugin install grokbot` (official name, no path) extracts the plugin files that are embedded in the core binary into the user plugin dir and shows the normal trust prompt (TTY, typed `yes`). The embedded tree hash is compiled in, so the install needs no network.
- Manifest (protocol 1; version and `dmuxai` range are set at release):

  ```toml
  protocol = 1
  name = "grokbot"
  version = "0.1.0"
  description = "Read-only dashboard panel for requests from external orchestrators"
  dmuxai = ">=0.6.0, <0.8.0"
  host_api = "dmuxai.host/v1"

  [exec]
  command = ["./grokbot-plugin"]

  [[provides]]
  kind = "service"
  name = "grokbot"

  [[panels]]                # additive manifest table, FR-4497
  id = "grokbot"
  title = "Grokbot"
  placement = "sidebar"
  after = "board"
  entry = "panel/index.html"   # path on the plugin's own server
  badge = "badge.json"         # optional, {"count": N}

  [permissions]               # informational in v1 (issue #452), shown at trust time, hash-pinned
  host_api = ["runs.read", "board.read", "memory.pending.read"]
  panel = ["embed"]
  net = ["listen:loopback"]
  fs = []
  env = []
  ```

- Test the implementing PR adds: `tc_4495_grokbot_manifest` (the shipped manifest validates against the protocol-1 schema, permissions are exactly the three read scopes plus `embed`, `plugin install grokbot` extracts and the tree hash matches the compiled-in one).

**FR-4496 Host API: read-only subset and scoped capability token.**

| Route (loopback, `dmuxai.host/v1`) | Scope | State | Notes |
| --- | --- | --- | --- |
| `GET /api/ping` | none | SPEC-plugins FR-4535 | `{host_api, core_version, features[]}`; `features` lists `panels` when the slot exists |
| `GET /api/runs?requester=&status=&limit=` | `runs.read` | exists (`requester` filter since #445) | `limit` at most 200; manifest fields masked; no log lines |
| `GET /api/runs/{id}` | `runs.read` | exists | detail drawer; `/patch` and `/stream` are not granted |
| `GET /api/board` | `board.read` | exists | items with `source.bot`, lane, `planning.state`, `run_ids`, pending spec review, thread tail; **never** an `approval_nonce` (that is for the dashboard plugin only, SPEC-plugins FR-4518) |
| `GET /api/memory/pending` | `memory.pending.read` | **new** | `{proposals: [{id, target, text, proposedBy, ts}]}`, masked; CLI equivalent `dmuxai memory pending --json` already exists (FR-4459), which satisfies the parity rule (SPEC-plugins FR-4534). Narrower than the dashboard-only `GET /api/memory` (no config, no vault path) |

- The capability token is minted per launch and carries the granted scope set from the approved manifest. A route outside the set answers `403 {"error":"permission_denied","scope":"..."}`; any method other than `GET`/`HEAD` answers `405` for this token, whatever the scope. No SSE in v1: the plugin polls (at most one request per route every 5 s).
- Scope is enforced in the host, so a buggy plugin cannot write through the Host API. It is **not** a security boundary against a malicious plugin: a user-privileged process can also run the `dmuxai ... --json` CLI or read user files (issue #452; the spec, trust prompt and `plugin info` say so).
- The Host API is bound to `127.0.0.1` only. The host runs the board and the runs of one workspace (the one the dashboard serves); cross-workspace listing is out of scope for v1 (documented limitation: runs of other workspaces are not shown).
- The plugin never reads the run journal, board store or vault directly.
- Test: `tc_4496_host_scope` (each route answers with the golden fixture under its scope, `403` without it, `405` for a POST/PUT/DELETE with every scope, no `approval_nonce` and no config or path fields in any body, a non-loopback bind is a startup error).

**FR-4497 Panel slot contract.**

- *Registry.* The runtime parses `[[panels]]` (id `^[a-z][a-z0-9-]{0,31}$`, title at most 24 characters, `placement = "sidebar"` only, `after` is a hint, `entry` and `badge` are relative paths without `..`). An unknown placement or a bad field makes the panel invalid (reported by `plugin doctor`, plugin otherwise still loads). Only a trusted, enabled, compatible service with `panel = ["embed"]` gets a panel. The dashboard asks the runtime for the panel list (in-process `HostApi` method while the dashboard is built in; after the split a dashboard-class Host API route `GET /api/plugins` with state, port and panel descriptors).
- *Plugin side.* The plugin's own server listens on `127.0.0.1:<port>` and reports the port in the service handshake line (SPEC-plugins FR-4522). It serves static files under `panel/` (HTML, JS, CSS, no inline script or style), plus JSON under `api/` (for Grokbot `GET api/grokbot`, schema `dmuxai.grokbot/v1`: `{schema, generated_at, truncated, requesters[], needs_you[{kind, title, ref:{type:"board"|"run"|"memory", id}, age}], requests[{id, source:"board"|"run", requester, title, note, status, lane, runner, model, created_at, updated_at, run_ids[], result_summary}]}`; the roll-up is §3, no absolute paths, no prompts, no log content, masked again). `badge.json` returns `{count}`.
- *Dashboard side (transport).* The dashboard reverse-proxies `/p/<ticket>/<plugin>/*` to the plugin server. It is `GET`/`HEAD` only, bodies at most 2 MiB, 5 s timeout, content types limited to `text/html`, `text/css`, `text/javascript`, `application/json`, `image/png`, `image/svg+xml`. It strips `Authorization`, `Cookie`, `X-Dmuxai-*` and the ticket from the forwarded request, adds the plugin-server key (FR-4498) and overwrites the response headers with `Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `Cache-Control: no-store`, and `Access-Control-Allow-Origin: *` on ticket paths only (the ticket is the capability; no credentials are involved).
- *Dashboard side (UI).* A sidebar item with the panel title after the item named in `after`, a badge polled every 10 s through the proxy, and an `<iframe sandbox="allow-scripts" referrerpolicy="no-referrer" src="/p/<ticket>/<plugin>/panel/index.html">`. `allow-same-origin`, `allow-forms`, `allow-popups` and `allow-top-navigation` are never set, so plugin script runs in an opaque origin and cannot read dashboard storage or call dashboard APIs. States: plugin stopped or failing -> the panel shows "Grokbot plugin is not running" with the hint `dmuxai plugin info grokbot`; disabled, untrusted or incompatible -> no sidebar item.
- *Messages.* The iframe may post only `{type:"dmuxai.navigate", target:"board"|"runs"|"settings.memory", id?}`; the dashboard checks the target against that list and `id` against `^[A-Za-z0-9_.:-]{1,80}$` and switches view (links only). Every other message type is ignored; there is no action message in v1, so the slot cannot approve, decide, confirm or start anything. The dashboard sends one `{type:"dmuxai.init", theme:"dark"|"light"}` after load.
- Test: `tc_4497_panel_slot` (manifest parse and invalid cases; proxy header rules, limits and method refusal; iframe attributes; navigate allowlist; theme message; stopped-plugin state; disabled plugin has no sidebar item), plus a Playwright check that a sandboxed panel cannot read `localStorage` or `fetch('/api/state')`.

**FR-4498 Token and secret handling (consistent with #452 and #355).**

- Three secrets exist and none is shared: the **dashboard token** (browser to dashboard; the plugin never gets it, SPEC-plugins FR-4543), the **Host API capability token** (plugin to host, scoped, per launch, SPEC-plugins FR-4515), and a **plugin-server key** (dashboard proxy to plugin server, per launch, new). The host mints the last two at service launch and passes them in env var names the host adds to the FR-4513 allowlist (for example `DMUXAI_HOST_TOKEN` and `DMUXAI_PLUGIN_SERVER_KEY`; the capability token is never written to `host.json` or `web.json`, SPEC-plugins FR-4515).
- The plugin server rejects any request without `Authorization: Bearer <plugin-server key>` (constant-time compare) with `401` and serves nothing, so another local user cannot read the panel data by connecting to the loopback port. It does not rely on peer-uid checks. The Host API listener and the proxy follow the same rule: **fail closed** when authentication cannot be established (the lesson of #355, where an unknown peer uid was treated as allowed).
- The browser reaches the plugin only through a **panel ticket**: a random 128-bit value minted by an authenticated `POST /api/plugins/<name>/panel-ticket` (normal dashboard auth), held in memory only, valid until the dashboard process exits or the plugin is disabled or stopped, at most 32 live, bound to one plugin name and to `GET`. It is a path segment, not a query value, so it is not sent in `Referer` and is masked in the access log. It carries no dashboard authority: it cannot reach any `/api/*` route.
- The dashboard token never appears in the iframe URL, in plugin env, in plugin logs or in `plugin info`. Issue #452's decision on `web.json` token exposure (remove it, or move it to a 0600 file with migration) is a prerequisite for claiming the plugin cannot learn the dashboard token; until then the docs state that a user-privileged plugin could read it.
- Test: `tc_4498_token_isolation` (plugin env has the two host-minted vars and no dashboard token; a request without the key gets `401`; a forged ticket gets `404`; the ticket cannot call `/api/state`; no secret value appears in `plugin info`, logs or the iframe HTML), and the loopback fail-closed unit test for an undeterminable peer.

**FR-4499 Lifecycle and failure isolation.**

- The service starts with the dashboard (or `dmuxai host`) when enabled, one instance per host, own process group, SIGTERM then kill after 5 s on stop (SPEC-plugins FR-4526). A crash restarts it with backoff (at most 3 restarts per minute, then `failed` until `plugin enable` again). A plugin that crashes, hangs or answers garbage never changes a run's status or the dashboard's other panels; the panel shows the error state and `plugin doctor` reports it.
- `[plugins.grokbot] enabled = false` hides the panel; core runs, board, memory CLI and requester tagging work with no plugin installed.
- Test: `tc_4499_failure_isolation` (kill, hang and garbage cases).

**What the core keeps.** Requester tagging (FR-4450..FR-4452, merged in #445) and the `dmuxai memory` CLI with the trusted write lane (FR-4459..FR-4463, #456). Core adds no Grokbot code, no `/api/grokbot` and no Grokbot UI. The only additions are the generic, read-only Host API routes and the generic panel slot above, which any plugin can use; the new `GET /api/memory/pending` route is the only one that is new data.

**Order and what it unblocks.** (1) Plugin runtime (SPEC-plugins PR 2a, in progress). (2) Minimal read-only Host API plus service launcher: FR-4496, FR-4498 (Host API and plugin-server key), FR-4499, with SPEC-plugins FR-4515, 4516, 4522, 4533, 4535 pulled forward from PR 5. (3) Panel slot: FR-4497 and the panel part of FR-4498, pulled forward from the reserved ids 4590..4599. (4) The `grokbot` plugin: FR-4495 and the plugin behavior in the Planned section. SPEC-plugins row "0. Prerequisite" and OQ-4501 (Grokbot PR 3 merges into the current dashboard first) no longer apply to the panel and need that update on its side; the Grokbot PR 3 never merged core panel code.

### Request flow

```text
Grok Bot --CLI--> dmuxai run --requester grok --request-note "..."          (direct, fast)
              \-> dmuxai board add --bot grok --prompt ...                  (plan + approval)
dmuxai --manifest / board item--> Grokbot panel (read-only) --links--> Board / Runs / Memory
Human approves plans, specs, grills in Board/Graph only
Grok Bot --runs show / board wait--> reads results
Grok Bot --memory add|edit|remove (trusted, logged)--> vault --inject--> next runs
Other agents --memory propose--> queue --human Approve--> vault
```

### UI sketch (Grokbot panel, rendered by the plugin inside the panel slot)

```text
+-- Sidebar --+  +------------------------------------------------------------------+
| Chat        |  | Grokbot                                  filter: [all v]   [ ⟳ ] |
| Board       |  |------------------------------------------------------------------|
| Grokbot (2) |  | NEEDS YOU (2)                                                    |
| Graph       |  |  ! Approve plan  "grill fix #443"     dmuxai   decision  [Open →]|
| Runs        |  |  ! Memory proposal (requester:ci)  "use semver"           [Open →]|
| Diff        |  |------------------------------------------------------------------|
| Settings    |  | REQUESTS                                                         |
+-------------+  |  ● running  fix: chat layout        dmuxai  grok  cursor/grok-4.7 3m |
                 |  ✓ done     release v0.5.2          dmuxai  grok  cursor/composer  1h |
                 |  ✗ failed   docs: self-update       dmuxai  grok  agy             2h |
                 |  ⏸ interview  feat: grokbot panel   dmuxai  grok  (grill round 2) 5h |
                 |------------------------------------------------------------------|
                 | DETAIL  fix: chat layout            [Open in Board] [Open run]   |
                 |  note : "input box is too small, issue #441"                     |
                 |  state: running · cursor grok-4.7-high · 3m12s                    |
                 |  runs : 8f3a…  running   1c20…  completed (exit 0)               |
                 |  thread (last 10): planner: plan attached · owner: approved       |
                 |  result: 4 files changed (+82 −31)                                |
                 +------------------------------------------------------------------+
```

## 7. Implementation plan

[PLAN-grokbot-panel](../plans/PLAN-grokbot-panel.md) and [TASKS-grokbot-panel](../tasks/TASKS-grokbot-panel.md) carry the detail. PRs 1 and 2 are core and done; PR 3 is docs only; the panel itself waits for the plugin runtime.

| Order | Change | Files / modules | Requirement IDs | Verification |
| --- | --- | --- | --- | --- |
| 1 | Requester tag on runs (CLI flag + env, manifest, masking, 280-char cap, `runs list|show` text and JSON, `/api/runs`) | `src/run_journal.rs`, `src/cli.rs`, `src/runs_view.rs`, `src/web/runs_api.rs` | FR-4450..FR-4452 | PR-tests |
| 2 | `dmuxai memory` CLI, trusted-requester write lane, lane log, `proposedBy`, `[memory] trusted_requesters` | `src/memory.rs`, `src/settings.rs`, `src/cli.rs`, `src/main.rs` | FR-4459..FR-4463 | PR-tests |
| 3 | Docs only: plugin decision in this spec, plan, tasks, `docs/GROKBOT.md`, VISION memory wording, requirements for the plugin work | `docs/` | FR-4495..FR-4499 (requirements) | spec-check |
| 4 | Plugin runtime (SPEC-plugins PR 2a, in progress, not this spec's work) | SPEC-plugins | SPEC-plugins | its own PR |
| 5 | Minimal read-only Host API, scoped token, service launcher (SPEC-plugins PR 5 subset) | plugin runtime modules | FR-4496, FR-4498, FR-4499 | later PR |
| 6 | Dashboard panel slot: registry, proxy, sandboxed iframe, navigate message (SPEC-plugins reserved ids 4590..4599) | dashboard plugin module | FR-4497, FR-4498 | later PR |
| 7 | `grokbot` plugin: `plugins/grokbot/`, official install from embedded files, panel, `docs/GROKBOT.md` update | `plugins/grokbot/` | FR-4453..FR-4458, NFR-4464, NFR-4465, FR-4469, FR-4495 | later PR |
| 8 (Phase 2) | Auto handoff proposal, Memory section, reply box | core + plugin | FR-4466, UX-4467, UX-4468 | later PR |

Rough size: PR 1 about 250 lines of Rust plus tests; PR 2 about 450 plus tests; PR 3 docs only; the plugin about 400 lines of Python and 350 lines of JS/CSS plus tests; the Host API subset and the panel slot are sized by the plugin work.

## 8. Review and test exit criteria

- [ ] All Must requirements of the PR map to passing evidence.
- [ ] The diff has been reviewed against scope and non-goals (no MCP change, no new store, no network call, no new approval path).
- [ ] Required Rust checks pass: format, all targets test, and clippy.
- [ ] `bash scripts/check-spec.sh docs/specs/SPEC-grokbot-panel.md` passes and the allowlist does not grow.
- [ ] Live check (plugin PR): a requester run and a board item appear in the panel, a trusted `memory add` shows in the next run's `<memory>` block, and a non-trusted caller can only propose.
- [ ] `docs/reviews/REVIEW-grokbot-panel.md` records commands, results, residual risk, rollback notes when the feature set is complete.
