# PLAN: Graph step transcript node attribution

Status: implemented
Spec: [SPEC-step-transcript-node-id.md](../specs/SPEC-step-transcript-node-id.md)
Issue: GitHub #526

## Smallest change

Keep conversation persistence, adapters, and process launching unchanged. Tag
in-memory dashboard messages with the graph node that produced them, copy that
tag onto `session.transcript`, and teach the existing conversation-tree helpers
to route those rows. Do not add an MCP tool or a database column.

## Order

1. Spec rows FR-5200..FR-5209, this plan, and the task list.
2. Add optional `node_id` to `Message` and `SessionMessage`. Serialize the field
   only when present.
3. Record the node on messages created while that node runs. Use the existing
   per-agent `graph_agent_nodes` / `ActiveTurn.graph_node_id` mapping so parallel
   nodes do not share one global current id. Tag test-gate lines with the
   finished node's id after the agent mapping is cleared.
4. Copy `node_id` in `session_view`.
5. Update `conversationTree.js` so tagged rows, and untagged rows grouped by
   `Graph node <id> via ...`, feed the matching step view and leave main chat.
   Keep start/completion summaries in main. Spec/plan node ids stay in main.
6. JS, lib, app, and `editor_cursor` tests; README; CHANGELOG; review.

## Risks

- `finish_turn` clears the agent-to-node map before test gates run. Gate lines
  must be tagged from the finished node id, not from a live global.
- Parallel events interleave on one `App`. Tagging must follow the event's
  agent, not the last started node.
- Existing FR-5154 tests expect `log_tail` in the step view. Tagged transcript
  rows must not drop that fallback when no tagged rows exist.
- Marker fallback is sequential and is only for untagged legacy rows.

## Rollback

Revert `src/app.rs` message tagging, `SessionMessage.node_id`,
`editors/vscode/lib/conversationTree.js` routing, the #526 tests, and these
spec rows. No database or MCP protocol rollback.
