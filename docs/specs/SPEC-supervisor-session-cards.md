# SPEC: Supervisor bot intake, per-session cards and gateway runner

Status: draft
Owner: Dongjin
Created: 2026-12-02
Baseline: `fdffe92`
Related: SPEC-board-intake (FR-3861, FR-3863, FR-3864), SPEC-headless-runs-dashboard (runs API and Runs view, status proposed), SPEC-agent-api (FR-770, FR-772), SPEC-custom-agent-provider, SPEC-model-policy, SPEC-workspace-config-trust

## 1. Decision summary

A supervising bot (Grok Bot, on the same WSL host) hands a to-do to dmuxai, dmuxai plans it for the owner's approval, and the owner watches the resulting CLI work as cards. Most of the path already exists: `POST /api/board` and MCP `board_add` with `prompt` create planned board items, `[notify]` delivers state changes, and `[[agents.custom]]` runs any headless CLI. This spec closes three gaps: (1) it fixes the supervisor intake contract and tests it, (2) it adds a card per child CLI session to the Runs view, and (3) it makes a `claude-gateway` custom runner a documented, credential-safe configuration. No new dependencies and no change to the sandbox or approval policy.

## 2. Scope

### In scope

- Supervisor intake contract for `POST /api/board` (`prompt`) and MCP `board_add` (`prompt`) when called by a non-owner bot.
- One card per child CLI session inside the Runs view, live-updated from the existing run stream.
- A `claude-gateway` runner declared with `[[agents.custom]]`, plus documentation and fixtures.
- Masking of gateway credentials in every surface dmuxai writes or displays.

### Out of scope / non-goals

- Browser stop, cancel, or approve controls (already out of scope in SPEC-headless-runs-dashboard).
- Native Windows support and any change to platform policy.
- Messenger protocol code for Grok Bot. The bot relay lives outside this repository.
- Changing which models graph nodes default to, and any change to the approval or sandbox policy.
- Shipping the Claude Desktop credential reader inside this repository.

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| OQ-5260 | The supervisor bot runs on the same host, so it reaches the dashboard on loopback without a token. If it runs remotely, `--allow-remote` and a token are required and FR-5260 must be revisited. | Dongjin | Spec approval |
| OQ-5261 | A card represents one child CLI session (one `agent` invocation inside a run or graph node), not a whole run. | Dongjin | Spec approval |
| OQ-5262 | `claude-gateway` may be selected only by the user through F2 on a non-Cursor runner, as the model-policy exception allows. Its current default `us.anthropic.claude-sonnet-5-5` must not become a graph default. | Dongjin | Spec approval |
| OQ-5263 | How the gateway credential is obtained: keep reading the Claude Desktop process environment at launch, or read a user-only file (mode 600) that dmuxai never prints. The requirement FR-5265 holds for both. | Dongjin | Plan |
| OQ-5264 | FR-5261 to FR-5263 build on the runs API and Runs view of SPEC-headless-runs-dashboard, which is still `proposed`. If that spec does not land first, these requirements need its PR A and PR B. | Dongjin | Plan |

No implementation starts while a Must requirement depends on an open question.

## 3. Terms and state model

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| Supervisor | An external bot that creates and follows work through dmuxai. It is never the board owner. | Owner (human who approves plans) |
| Intake | A board item created with `prompt`, whose planner runs detached. | Run (an execution) |
| Run | One headless `run` or `run --graph` invocation with a run id. | Child session |
| Child session | One CLI invocation (agent, model, mode) performed for a run or a graph node. A card shows one child session. | Run |
| Card | The UI rendering of one child session. | Board card (a to-do item) |

Child session states: `running`, `awaiting_approval`, `completed`, `failed`, `cancelled`, `stalled`. Terminal states are `completed`, `failed`, and `cancelled`. `stalled` is set by the existing stall threshold and returns to `running` on new output.

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| FR-5260 | Must | Given a supervisor calls `POST /api/board` with `{title, kind, workspace, prompt}` or MCP `board_add` with `prompt`, and the caller is not the owner | Then the item is created in `planning` state as in FR-3861, the supervisor's `key` is honored for idempotency as in FR-3863, and the supervisor cannot set `approved`, `auto`, or `rejected` lanes | Non-owner lane changes are refused as in FR-3105; a repeated `key` returns the existing item without a second planner run | TC-5260, TC-5261 |
| FR-5261 | Must | Given a run has one or more child sessions, when the Runs view is open | Then each child session is one card, grouped under its run id, showing agent, model, mode, state, start time, elapsed time, and the last progress line | A run with no child sessions shows an explicit empty state and no cards | TC-5262, TC-5263 |
| FR-5262 | Must | Given a card is displayed and its child session changes state or emits output | Then the card updates from `GET /api/runs/{id}/stream` without a page reload | On stream disconnect the card shows a stale marker and the page reconnects; no duplicate card is created | TC-5264 |
| FR-5263 | Must | Given a card or progress line would show text | Then secrets are masked with the same masking used for the run journal | A masked value never appears in the card, progress copy, or API response | TC-5265 |
| FR-5264 | Must | Given the user declares `[[agents.custom]] name = "claude-gateway"` in user config with `output = "jsonl"` | Then the runner appears in `/agent` and F2, runs its declared command with the prompt, and maps text, tool, error, and finish events with the custom-agent rules | A malformed line is skipped with a warning; a missing terminal event fails the turn with a recorded reason | TC-5266, TC-5267, TC-5268 |
| FR-5265 | Must | Given a `claude-gateway` runner is launched | Then the gateway URL and credential are read from the launch environment only and are never written to `dmuxai.toml`, `progress.jsonl`, run manifests, cards, `notify.log`, or webhook payloads | If the credential is unavailable the turn fails with a message that names the variable, not its value | TC-5269 |
| FR-5266 | Should | Given `[notify]` is configured with `events` that include `completed`, `error`, or `awaiting_approval` | Then the supervisor receives those state changes through the existing webhook or command delivery | No new delivery code is added; undelivered events are logged as today | TC-5270 |

Rules:

- The default model of `claude-gateway` must not be used for a graph node or subagent (OQ-5262).
- Cards add no new polling loop; they consume the existing run stream.

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-5260 | FR-5260 | integration | Temporary workspace, owner and supervisor identities | Supervisor POSTs an intake with `prompt` | Item is `planning`; a second POST with the same `key` returns the same item; no second planner run | `tests/supervisor_session_cards.rs` `tc_5260_supervisor_intake_creates_planning_item` |
| TC-5261 | FR-5260 | integration | Supervisor identity | Supervisor sets lane `approved` | Request is refused and the item lane is unchanged | `tests/supervisor_session_cards.rs` `tc_5261_supervisor_cannot_approve_lane` |
| TC-5262 | FR-5261 | integration | Run with two child sessions in fixtures | Load the runs API for the run | Two child-session records with agent, model, mode, state, and last line | `tests/supervisor_session_cards.rs` `tc_5262_run_with_child_sessions_lists_cards` |
| TC-5263 | FR-5261 | UI | Run with no child sessions | Open the Runs view | Empty-state text and zero cards | `tests/supervisor_session_cards.rs` `tc_5263_run_with_no_child_sessions_shows_empty_state` |
| TC-5264 | FR-5262 | UI | Run with a stream that emits one update and one disconnect | Apply the stream events | One card per session; state updated in place; stale marker shown during disconnect | `tests/supervisor_session_cards.rs` `tc_5264_card_updates_from_run_stream` |
| TC-5265 | FR-5263 | unit | Progress line containing a sentinel token value | Render card and progress copy | Sentinel absent; masked placeholder present | `tests/supervisor_session_cards.rs` `tc_5265_card_text_masks_secrets` |
| TC-5266 | FR-5264 | unit | Saved JSONL fixture: normal turn | Parse with the `claude-gateway` custom definition | Text reply assembled; turn completes on terminal event | `tests/supervisor_session_cards.rs` `tc_5266_claude_gateway_runner_parses_normal_turn` |
| TC-5267 | FR-5264 | unit | Saved JSONL fixtures: partial and malformed lines | Parse | Malformed line skipped with warning; partial text kept | `tests/supervisor_session_cards.rs` `tc_5267_claude_gateway_skips_malformed_lines` |
| TC-5268 | FR-5264 | unit | Saved JSONL fixture: stream ends without terminal event | Parse | Turn fails with a recorded reason, not success | `tests/supervisor_session_cards.rs` `tc_5268_claude_gateway_fails_without_terminal_event` |
| TC-5269 | FR-5265 | integration | Sentinel credential set only in the launch environment | Run a turn that fails and a turn that succeeds | Sentinel absent from config, `progress.jsonl`, manifest, `notify.log`, and webhook body | `tests/supervisor_session_cards.rs` `tc_5269_gateway_credential_stays_out_of_written_artifacts` |
| TC-5270 | FR-5266 | integration | `[notify]` with `events = ["completed", "error"]` | Run completes, then a second run errors | Webhook receives both transitions; a `running` transition is not sent | `tests/supervisor_session_cards.rs` `tc_5270_notify_delivers_configured_terminal_events` |

Required coverage prompts:

- Happy path: TC-5260, TC-5262, TC-5266.
- Boundary: TC-5263 (no sessions), TC-5270 (filter).
- Failure: TC-5267, TC-5268, TC-5269.
- State transition: TC-5264 (disconnect and reconnect).
- Isolation: TC-5261 (supervisor cannot cross the owner boundary), TC-5269 (credential does not leak across runs).

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| Persistence | No schema change. Child-session fields are read from existing run progress records. If a field is missing, the card shows `unknown`. | Rollback: remove the card view; records are unchanged. | TC-5262 |
| Provider protocol | `claude-gateway` uses only the existing `[[agents.custom]]` keys. No new protocol code. | Unknown or malformed lines are skipped as in SPEC-custom-agent-provider. | TC-5266, TC-5267, TC-5268 |
| Security / permissions | Board intake by a supervisor stays `planning`/pending; approval remains human-only. Gateway credentials come from the launch environment only. | Must not weaken the sandbox, approval policy, or workspace trust rules (SPEC-workspace-config-trust applies to any workspace `dmuxai.toml` that declares a custom runner). | TC-5261, TC-5269 |
| Platform | Linux and WSL only. | Not applicable to Windows. | — |

## 7. Implementation plan

Plan and task files are not written yet. They wait for the open questions above.

| Order | Change | Files / modules | Requirement IDs | Verification |
| --- | --- | --- | --- | --- |
| 1 | Lock the supervisor intake contract with tests | `src/web/board_api.rs`, `src/board/mcp.rs`, `tests/web_board_intake_supervisor.rs` | FR-5260 | TC-5260, TC-5261 |
| 2 | Card model and masking in the runs API | `src/web/runs_api.rs` | FR-5261, FR-5263 | TC-5262, TC-5265 |
| 3 | Runs view cards and live update | `src/web/assets/runs.js`, `src/web/assets/app.css` | FR-5261, FR-5262 | TC-5263, TC-5264 |
| 4 | Gateway runner: fixtures and documented example | `src/agent/custom.rs`, `docs/agents/custom-agents.md`, fixtures | FR-5264 | TC-5266, TC-5267, TC-5268 |
| 5 | Credential safety checks | `tests/custom_agent_secrets.rs` | FR-5265 | TC-5269 |
| 6 | Notify verification | `tests/notify_webhook.rs` | FR-5266 | TC-5270 |

## 8. Review and test exit criteria

- [ ] All Must requirements map to passing evidence.
- [ ] Open questions OQ-5260 to OQ-5264 are answered and recorded.
- [ ] The diff has been reviewed against scope and non-goals.
- [ ] Required Rust checks pass: `cargo fmt --check`, `cargo test --all-targets`, and `cargo clippy --all-targets --all-features -- -D warnings`.
- [ ] `bash scripts/check-spec.sh docs/specs/SPEC-supervisor-session-cards.md` passes.
- [ ] Live-provider tests for `claude-gateway` are marked run, skipped, or blocked with a reason; skipped is never reported as passing.
- [ ] `docs/reviews/REVIEW-supervisor-session-cards.md` records commands, results, residual risk, and rollback notes.
