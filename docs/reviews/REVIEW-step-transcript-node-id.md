# REVIEW: Graph step transcript node attribution

Status: complete
Reviewer: DmuxAI
Date: 2026-12-22
Spec: [SPEC-step-transcript-node-id.md](../specs/SPEC-step-transcript-node-id.md)
Issue: GitHub #526

## Scope compliance

- FR-5200: Live graph-node prompts, tool/activity logs, agent stream/final text, and test-gate lines carry `node_id`. Covered by `tc_5200_graph_step_messages_carry_node_id` and `tc_5208_test_gate_logs_carry_node_id`.
- FR-5201: Parallel Cursor and Codex nodes keep distinct tags. Covered by `tc_5201_parallel_nodes_keep_distinct_node_ids` and `tc_5201_parallel_node_ids_survive_transcript_cap`.
- UX-5202: Selecting `step-1` shows that step's tool logs and agent output, including a later streaming snapshot. Covered by `tc_5202_step_view_shows_live_tool_and_agent_output`.
- UX-5203: Main chat keeps the user request, SPEC text, and `Graph node ... via ...` / completion summaries, and hides `DMUXAI_REPLAN`, `read_file`, `run ...`, and step agent output. Covered by `tc_5203_main_chat_hides_step_execution_noise`.
- FR-5204: Untagged transcripts group by `Graph node <id> via ...` until the next marker or completion summary. Covered by `tc_5204_legacy_graph_node_marker_fallback`.
- UX-5205: Switching `step-1`, `step-2`, `test-1`, main, and a missing id stays isolated. Covered by `tc_5205_step_switching_and_main_restore`.
- NFR-5206: No new MCP tool, workflow, or `innerHTML`. Covered by `tc_5206_no_innerhtml_or_new_mcp_tool`.
- INT-5207: Tagged JSON includes `node_id`; untagged JSON omits it; legacy JSON deserializes. Covered by `tc_5207_session_message_node_id_json`.
- BR-5208: `test gate: running true` is tagged `test-1`. Covered by `tc_5208_test_gate_logs_carry_node_id`.
- FR-5209: `session_view` copies in-memory `node_id`. Covered by `tc_5209_session_view_copies_message_node_id`.
- Non-goals held: no SQLite schema change, no new MCP tools, no `.github/workflows/*` or `.cursor/mcp.json` edits, TUI layout unchanged.

## Commands and results

| Command | Result |
| --- | --- |
| `node --test editors/vscode/test/*.test.js` | 96 passed, 0 failed |
| `python3 scripts/check-spec.py --all` | 154 specs, 154 pass |
| `python3 scripts/check-tc-links.py` | 1820 defined, 1687 strong, 0 orphan, 0 undefined-test, 0 stale |
| `rustup run stable cargo fmt --check` | exit 0 (rustc 1.100.1) |
| `rustup run stable cargo clippy --locked --all-targets --all-features -- -D warnings` | exit 0 |
| `rustup run stable cargo test --locked --lib` | 1183 passed, 0 failed, 1 ignored |
| `rustup run stable cargo test --locked --bin dmuxai tc_520` | `tc_5200`, `tc_5201`, `tc_5208`, `tc_5209` passed |
| `rustup run stable cargo test --locked --test editor_cursor` | 77 passed, 0 failed, 1 ignored (`tc_5013` Cursor GUI smoke) |

## Residual risk

- Restored SQLite history has no stored `node_id`. The client groups those rows by `Graph node <id> via ...` when the live system markers are still in the snapshot. A restored transcript that dropped those markers cannot regroup step internals.
- Marker fallback is sequential. Parallel live runs rely on recorded `node_id`, not markers.
- Live Cursor was not exercised: this environment has no Cursor GUI.

## Intentionally untested

- Live Cursor sidebar and editor-tab rendering. Skipped, not passed.
- Authenticated provider smoke tests. Not required; deterministic recording adapters cover tagging.

## Rollback

Revert `src/app.rs` message tagging, `SessionMessage.node_id`, `editors/vscode/lib/conversationTree.js` routing, the #526 tests, and these spec rows. No database or MCP protocol rollback.
