# SPEC: Graph step transcript node attribution

Status: approved
Owner: dmuxai
Created: 2026-12-22
Baseline: `f672102`
Related: GitHub #526, SPEC-cursor-sidebar-mcp FR-5153 FR-5154, SPEC-dashboard-parity FR-780
IDs: FR/UX/INT/NFR/BR/TC-5200..5209

## 1. Decision summary

Clicking `step-1` in the Cursor full-view conversation tree currently shows only
the step job line, while the main chat fills with that step's internal prompt,
`SYSTEM` tool logs, and agent output. The tree already routes on `node_id` /
`step_id`, but live `session.transcript` rows do not carry those fields. This
change tags every graph-node execution message with its `node_id`, shows that
step's live logs in the sub-task view, and keeps the main conversation on
high-level progress. Legacy transcripts without `node_id` still group by
`Graph node <id> via ...` markers.

## 2. Scope

### In scope

- Tag live dashboard transcript messages produced while a graph node runs.
- Attribute parallel node messages to each node's own id.
- Show a selected step's prompt, tool logs, streaming/final agent text, and
  test-gate logs in that step view.
- Keep the main conversation on user requests, interview/SPEC/plan text, and
  concise step start/completion summaries.
- Fall back to `Graph node <id> via ...` grouping when `node_id` is absent.

### Out of scope / non-goals

- No SQLite schema change and no rewrite of stored conversation rows.
- No new MCP tools, workflow files, or `.cursor/mcp.json` edits.
- Spec, plan, and route nodes stay in the main conversation; they are not new
  tree children.
- The TUI transcript layout is unchanged.
- Live provider smoke tests are not required.

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| — | None. Issue #526 states the routing contract and the missing `node_id` tag. | dmuxai | — |

## 3. Terms and state model

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| Graph node | One plan node such as `spec-1`, `step-1`, or `test-1` | A conversation or turn |
| Sub-task | An executable tree child (`implement`, `draft`, `test`, `review`, `research`, `explore`) | Spec/plan nodes that stay in main |
| `node_id` | Optional transcript field naming the graph node that produced the row | `conversation_id` |
| Start summary | System line `Graph node <id> via <runner> model <model>` | The node's internal prompt |
| Completion summary | `Graph run completed.`, `Graph failed: ...`, or a cancelled-run notice | Verbose step output |

A transcript row is either untagged (main conversation) or tagged with exactly
one `node_id`. Parallel nodes keep independent tags. Selecting a sub-task is a
view scope; it does not change stored messages.

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| FR-5200 | Must | A graph node (`spec-1`, `step-1`, `step-2`, …) is executing | Every transcript message produced for that node — step prompt (`user`), `SYSTEM` tool/progress logs, activity rows, agent streaming and final text, and test-gate logs — is stored on the live message and serialized on `session.transcript` with that node's `node_id` | Messages that are not produced by a graph node omit `node_id` or set it null. A later snapshot of the same live run keeps the tags | TC-5200, TC-5207, TC-5208 |
| FR-5201 | Must | Two graph nodes run in parallel on different agents | Each message is tagged with the `node_id` of the node that produced it. Attribution uses the per-agent node mapping captured for that turn | A single global current-node value must not overwrite the other parallel node. After one node finishes, the remaining node's later messages keep their own id | TC-5201 |
| UX-5202 | Must | The user selects `step-N` while that step is running or after it finished | The step view shows that step's prompt (or job directive), live `SYSTEM` tool logs, and agent streaming/final responses. Newer snapshots append later log and stream lines | A step with no tagged rows still shows its job directive and `log_tail`. Another step's tagged rows are absent | TC-5202 |
| UX-5203 | Must | A graph run has produced step execution messages | Main chat keeps the user request, interview/SPEC/plan confirmation, and concise step start/completion summaries. Internal step prompts (including `DMUXAI_REPLAN` instructions), `read_file` / `run ...` tool logs, and verbose step agent output stay out of main | Spec/plan node text remains in main. Untagged ordinary chat is unchanged | TC-5203 |
| FR-5204 | Must | A transcript has `Graph node <id> via ...` markers and no `node_id` fields | Rows after a sub-task marker, until the next node marker or a completion summary, belong to that node for main filtering and the matching step view | A marker for `spec-1` does not hide SPEC text from main. Messages before the first marker stay in main | TC-5204 |
| UX-5205 | Must | Sub-tasks `step-1`, `step-2`, and `test-1` exist | Selecting each step shows only that step's scoped chat. Selecting the main conversation restores the high-level transcript. An unknown step id returns to main | Switching steps does not mix another step's tool logs into the selected view | TC-5205 |
| NFR-5206 | Must | This change | No new MCP tool is added. `.github/workflows/*` and `.cursor/mcp.json` stay unchanged. `conversationTree.js` and related webview helpers add no `innerHTML`. Deterministic tests need no live provider | Rollback is reverting the spec rows, transcript tag, and conversation-tree routing | TC-5206 |
| INT-5207 | Must | `session.transcript` is serialized | A tagged row includes `"node_id":"<id>"`. An untagged row omits `node_id`. Legacy JSON without `node_id` still deserializes | Empty `node_id` is treated as untagged | TC-5207 |
| BR-5208 | Must | A test or lite-write node finishes and the test gate runs | `test gate: running ...` and later gate result lines carry that node's `node_id` | A gate that does not run adds no gate line. Spec-gate notices for `spec-1` stay tagged to `spec-1` and remain visible in main | TC-5208 |
| FR-5209 | Must | The live session snapshot is built from in-memory messages | `session_view` copies each message's `node_id` onto the matching `SessionMessage` | Restored SQLite history without tags relies on FR-5204 in the client | TC-5200, TC-5209 |

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-5200 | FR-5200, FR-5209 | unit (app) | Recording app starts `step-1` | Emit a tool activity, a text delta, and complete the turn | Snapshot user/activity/agent rows for that turn have `node_id` `step-1`; a prior user request has no `node_id` | `cargo test --locked --bin dmuxai tc_5200_graph_step_messages_carry_node_id` |
| TC-5201 | FR-5201 | unit (app + lib) | Two parallel nodes on different agents | Interleave tool and text events from both agents | Each snapshot row keeps its own `node_id`; lib cap/serialize keeps both ids | `cargo test --locked --bin dmuxai tc_5201_parallel_nodes_keep_distinct_node_ids` and `cargo test --locked --lib tc_5201_parallel_node_ids_survive_transcript_cap` |
| TC-5202 | UX-5202 | unit (JS) | Snapshot with tagged `step-1` tool, stream, and final agent rows | `scopedChat(..., { stepId: 'step-1' })` | Step view contains the tool log and agent text, including a later streaming snapshot | `node --test editors/vscode/test/*.test.js` `tc_5202_step_view_shows_live_tool_and_agent_output` |
| TC-5203 | UX-5203 | unit (JS) | Same snapshot plus a user request and `Graph node step-1 via ...` | `scopedChat(..., {})` | Main shows the user request and start summary; hides `DMUXAI_REPLAN`, `read_file`, and step agent output | `tc_5203_main_chat_hides_step_execution_noise` |
| TC-5204 | FR-5204 | unit (JS) | Untagged transcript with `Graph node step-1 via cursor-agent model x` then tool and agent rows | Main and step scoped chats | Main hides the grouped step rows; `step-1` shows them | `tc_5204_legacy_graph_node_marker_fallback` |
| TC-5205 | UX-5205 | unit (JS) | Snapshot with tagged `step-1`, `step-2`, and `test-1` rows | Select each step, then main, then a missing id | Each step shows only its rows; main returns; missing id returns to main | `tc_5205_step_switching_and_main_restore` |
| TC-5206 | NFR-5206 | unit (JS) | Extension sources and MCP tool list | Read helpers, workflows constraint, MCP names | No new `innerHTML`; MCP names unchanged | `tc_5206_no_innerhtml_or_new_mcp_tool` |
| TC-5207 | INT-5207, FR-5200 | unit (lib) | `SessionMessage` with and without `node_id` | Serialize and deserialize, including legacy JSON | Tagged JSON has `node_id`; untagged JSON omits it; legacy JSON loads | `cargo test --locked --lib tc_5207_session_message_node_id_json` |
| TC-5208 | BR-5208, FR-5200 | unit (app) | Test node with a configured test command | Finish the node so the gate runs | Gate system lines in the snapshot have that node's `node_id` | `cargo test --locked --bin dmuxai tc_5208_test_gate_logs_carry_node_id` |
| TC-5209 | FR-5209 | unit (app) | In-memory messages tagged and untagged | Build `session_view` | Tagged rows copy `node_id`; untagged rows omit it | `cargo test --locked --bin dmuxai tc_5209_session_view_copies_message_node_id` |

Happy path is TC-5200 / TC-5202. Boundary cases are omitted `node_id`, legacy
markers, and step switching. Failure/isolation is parallel attribution and
unknown step ids. Cancellation of a step still tags the cancel line to that
node when the turn was a graph node.

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| Persistence | No schema change. Tags live on the in-memory session transcript used by the dashboard snapshot | Restored history without tags uses marker fallback. Revert drops the optional JSON field | TC-5204, TC-5207 |
| Provider protocol | No provider protocol change | Unknown events stay unchanged | TC-5200 |
| Security / permissions | No sandbox or approval change. No new MCP tool | — | TC-5206 |
| Platform | Linux dashboard snapshot and Cursor extension helpers | Same JSON on other hosts | TC-5207 |

## 7. Implementation plan

See `../plans/PLAN-step-transcript-node-id.md` and `../tasks/TASKS-step-transcript-node-id.md`.

| Order | Change | Files / modules | Requirement IDs | Verification |
| --- | --- | --- | --- | --- |
| 1 | Spec, plan, tasks | `docs/specs/SPEC-step-transcript-node-id.md` | FR-5200..FR-5209 | `bash scripts/check-spec.sh docs/specs/SPEC-step-transcript-node-id.md` |
| 2 | Tag live messages and serialize `node_id` | `src/app.rs`, `src/web/snapshot.rs` | FR-5200, FR-5201, INT-5207, BR-5208, FR-5209 | TC-5200, TC-5201, TC-5207, TC-5208, TC-5209 |
| 3 | Route tagged and legacy rows in the tree | `editors/vscode/lib/conversationTree.js` | UX-5202, UX-5203, FR-5204, UX-5205 | TC-5202..TC-5205 |
| 4 | Tests, README, CHANGELOG, review | tests and docs | NFR-5206 | TC-5206 and repository gates |

## 8. Review and test exit criteria

- [x] All Must requirements map to passing evidence.
- [x] The diff has been reviewed against scope and non-goals.
- [x] Required Rust checks pass: format, lib tests, binary attribution tests, and clippy.
- [x] External-provider smoke tests are marked run, skipped, or blocked with a
  reason; skipped is never reported as passing.
- [x] `../reviews/REVIEW-step-transcript-node-id.md` records commands, result, residual risk, and rollback
  notes.
