# SPEC: Grokbot panel (external-orchestrator requests + Grok Bot-managed memory)

Status: in progress. PR 1 (FR-4450..FR-4452) shipped the requester tag (#445). PR 2 (FR-4459..FR-4463) adds the memory CLI and write lane. IDs 4453..4458 and 4464..4469 stay reserved for the panel PR and Phase 2; each PR adds its own requirement and test rows with its tests.
Owner: Dongjin
Created: 2026-12-03
Baseline: `d9e14f6` (v0.5.2)
Related: SPEC-decision-board (FR-3101..), SPEC-board-intake (FR-3861), SPEC-coordinator-observability (FR-3135..), SPEC-grill-interview (FR-3917), SPEC-headless-runs-dashboard (FR-2800..FR-2817), SPEC-obsidian-memory (FR-720..FR-733), SPEC-memory-default-dir (FR-878). This spec uses FR/TC-4450..4469 (highest existing ID before it was 4410, checked on origin/main and every remote branch).

## 1. Decision summary

Dongjin uses Grok Bot (a desktop assistant) to plan work and hand coding to dmuxai. He wants a **Grokbot** button in the dashboard that lists what Grok Bot asked dmuxai to do, with status and result, and he wants Grok Bot to manage the shared memory itself. Decisions (t854u, t855u): no new MCP tools (the VISION MCP hold stays), so everything goes through the existing `dmuxai run` CLI plus new CLI subcommands. Grok Bot labels its runs with `--requester grok --request-note "..."` (env equivalents exist) against one shared state base; a read-only panel lists them together with bot-created board items. Memory gets a `dmuxai memory` CLI with a trusted-requester write lane (add, edit, remove) that writes without the approval queue; every other caller can only propose. The secret filter and size limits stay. Nothing is stored in a new database, dmuxai never calls Grok Bot, and plan, spec and grill approval stay human-only.

## 2. Scope

### In scope

- Phase 1 PR 1: `requester` and `request_note` on runs (CLI flags, env vars), stored in the run manifest and shown by `runs list|show` (text and `--json`) and `/api/runs`, masked, note capped at 280 chars.
- Phase 1 PR 2: `dmuxai memory context|search|list|propose|pending` for everyone, and `memory add|edit|remove` as a write lane for trusted requesters (`[memory] trusted_requesters`, user-level config). A write log records every lane write. Proposals record who proposed them.
- Phase 1 PR 3: read-only `GET /api/grokbot`, the **Grokbot** nav button and panel (needs-you strip, requester filter, request list, detail drawer with links into Board and Runs), `docs/GROKBOT.md` with the shared state base recipe.
- Phase 2: auto-queued handoff proposal when a requester run ends, a Memory section in the panel, a reply box for board-backed requests.

### Out of scope / non-goals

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

## Planned (IDs 4453..4458 and 4464..4469 reserved, added by the later PRs)

- **PR 3, panel:** read-only `GET /api/grokbot` (board items with `source.bot` plus requester runs, a needs-you list, a requester filter, at most 200 manifests, no log reads), a **Grokbot** sidebar button and panel with a detail drawer linking to Board and Runs (links only, no approve controls), and `docs/GROKBOT.md` (loop, one shared `XDG_STATE_HOME` for every caller, memory content rules).
- **Phase 2:** auto handoff proposal when a requester run ends, a Memory section in the panel, a reply box for board-backed requests.
- **Not planned:** any MCP change (the VISION MCP hold stays), a request database, network calls to Grok Bot, bot-side approval of plans, specs or grills.

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| Persistence | Run manifest: optional `requester`, `request_note`. Memory proposal: optional `proposedBy`. New append-only `<memory root>/queue/lane-log.jsonl`. Board item: no change. `/api/grokbot` is derived on read; no request database | Old readers ignore unknown fields (serde defaults); old files load; rollback = stop writing the fields | TC-4450 |
| Where it lives | Board: user-level `<state base>/board/`. Runs: per-workspace journal under the state base. Memory: `<vault>/<dir>` (default `<vault>/memory`). With one shared state base the panel lists board items from every workspace and requester runs of the dashboard's workspace | A caller with its own `XDG_STATE_HOME` stays invisible to the dashboard; documented in `docs/GROKBOT.md` | later PRs add the tests |
| Provider protocol | None. Runners and prompts are unchanged; the request note is not sent to agents | n/a | TC-4450 |
| MCP | No change at all (VISION hold stays) | n/a | review: no diff under `src/mcp_server.rs`, `src/memory_mcp.rs`, `src/mcp/` |
| Security / permissions | `--requester` / `DMUXAI_REQUESTER` is a label. Write lane needs the user-level `trusted_requesters` allowlist and no `DMUXAI_RUN_ID`, so an agent child run cannot write memory through it; every lane write is logged without text. `/api/grokbot` is GET-only behind the dashboard token. No Grok Bot network call. Plan/spec/grill/board approvals stay human-only | Must not weaken FR-3108, FR-3913, FR-3917; proposals from non-trusted callers still need FR-725 approval | later PRs add the refusal tests |
| Shared memory contents | Allowed and forbidden lists in FR-4462; the vault is local and outside this public repo; no company, customer or personal data; free models never get company code (owner rule) | The secret filter is a keyword check, so Grok Bot is responsible for what it writes; entries are editable in the vault and via `memory remove` | later PRs add the tests |
| Platform | Linux only; no new dependency | n/a | later PRs add the tests |
| Grok Bot side (not dmuxai code) | Grok Bot calls the CLI; dmuxai never reads Grok Bot's own store | Out of this repo | FR-4469 |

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

### UI sketch (Grokbot panel)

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

Detailed `PLAN-grokbot-panel.md` / `TASKS-grokbot-panel.md` come with the later PRs. Three small PRs for Phase 1, then Phase 2.

| Order | Change | Files / modules | Requirement IDs | Verification |
| --- | --- | --- | --- | --- |
| 1 | Requester tag on runs (CLI flag + env, manifest, masking, 280-char cap, `runs list|show` text and JSON, `/api/runs`) | `src/run_journal.rs`, `src/cli.rs`, `src/runs_view.rs`, `src/web/runs_api.rs` | FR-4450..FR-4452 | PR-tests |
| 2 | `dmuxai memory` CLI, trusted-requester write lane, lane log, `proposedBy`, `[memory] trusted_requesters` | `src/memory.rs`, `src/settings.rs`, `src/cli.rs`, `src/main.rs` | FR-4459..FR-4463 | PR-tests |
| 3 | `/api/grokbot`, Grokbot button and panel, `docs/GROKBOT.md`, VISION memory wording | `src/web/grokbot_api.rs`, `src/web/server.rs`, `src/web/assets/{index.html,app.js,grokbot.js,app.css}`, `docs/GROKBOT.md`, `docs/VISION.md` | FR-4453..FR-4458, NFR-4464, NFR-4465, FR-4469 | PR-tests, , (later PR), (later PR) |
| 4 (Phase 2) | Auto handoff proposal, Memory section, reply box | `src/app.rs`, `src/web/assets/grokbot.js` | FR-4466, UX-4467, UX-4468 | PR-tests |

Rough size: PR 1 about 250 lines of Rust plus tests; PR 2 about 450 plus tests; PR 3 about 500 Rust, 450 JS/CSS, docs and tests. Phase 2 about 400.

## 8. Review and test exit criteria

- [ ] All Must requirements of the PR map to passing evidence.
- [ ] The diff has been reviewed against scope and non-goals (no MCP change, no new store, no network call, no new approval path).
- [ ] Required Rust checks pass: format, all targets test, and clippy.
- [ ] `bash scripts/check-spec.sh docs/specs/SPEC-grokbot-panel.md` passes and the allowlist does not grow.
- [ ] Live check (PR 3): a requester run and a board item appear in the panel, a trusted `memory add` shows in the next run's `<memory>` block, and a non-trusted caller can only propose.
- [ ] `docs/reviews/REVIEW-grokbot-panel.md` records commands, results, residual risk, rollback notes when the feature set is complete.
