# TASKS: Graph step transcript node attribution

Spec: [SPEC-step-transcript-node-id.md](../specs/SPEC-step-transcript-node-id.md)
Plan: [PLAN-step-transcript-node-id.md](../plans/PLAN-step-transcript-node-id.md)

## Part A (Code)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Tag graph-node prompts, tool/activity logs, agent stream/final text, and snapshot `node_id` | FR-5200, FR-5209, INT-5207 | `cargo test --locked --bin dmuxai tc_5200_graph_step_messages_carry_node_id tc_5209_session_view_copies_message_node_id` and `cargo test --locked --lib tc_5207_session_message_node_id_json` |
| [x] | Keep parallel node messages on each node's own id | FR-5201 | `cargo test --locked --bin dmuxai tc_5201_parallel_nodes_keep_distinct_node_ids` and `cargo test --locked --lib tc_5201_parallel_node_ids_survive_transcript_cap` |
| [x] | Show a selected step's live tool logs and agent output | UX-5202 | `node --test editors/vscode/test/*.test.js` (`tc_5202_step_view_shows_live_tool_and_agent_output`) |
| [x] | Keep main chat on high-level progress and hide step internals | UX-5203 | `node --test editors/vscode/test/*.test.js` (`tc_5203_main_chat_hides_step_execution_noise`) |
| [x] | Group untagged legacy rows by `Graph node <id> via ...` | FR-5204 | `node --test editors/vscode/test/*.test.js` (`tc_5204_legacy_graph_node_marker_fallback`) |
| [x] | Switch among steps and back to main | UX-5205 | `node --test editors/vscode/test/*.test.js` (`tc_5205_step_switching_and_main_restore`) |
| [x] | Tag test-gate logs with the finished node id | BR-5208 | `cargo test --locked --bin dmuxai tc_5208_test_gate_logs_carry_node_id` |
| [x] | No new MCP tool, workflow, or `innerHTML` | NFR-5206 | `node --test editors/vscode/test/*.test.js` (`tc_5206_no_innerhtml_or_new_mcp_tool`) and `cargo test --locked --test editor_cursor` |

## Part B (Docs)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Spec, README, CHANGELOG, review | FR-5200, NFR-5206 | `python3 scripts/check-spec.py --all` and `python3 scripts/check-tc-links.py` |
