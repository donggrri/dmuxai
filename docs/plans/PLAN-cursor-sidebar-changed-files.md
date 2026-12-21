# PLAN: Cursor sidebar multi-agent changed files

Status: complete
Spec: [SPEC-cursor-sidebar-mcp.md](../specs/SPEC-cursor-sidebar-mcp.md)
Issue: #517
IDs: FR/UX/NFR/TC-5130..5136

## Smallest change

Reuse `GET /api/docs/changes` (`TurnChanges`, per-file `change` / `insertions` /
`deletions` / `binary`, and `message_id` from #485). The sidebar host fetches
that route next to `/api/state`. A pure helper attributes each turn to the
agent message with the same id, so graph steps do not mix. The webview renders
cards and the summary with DOM APIs. `Diff` uses `vscode.diff` plus a read-only
`dmuxai-diff` document for `HEAD` or empty before/after content. `git show` is
`execFile` argv, not a shell.

No new MCP tool. No Rust protocol change. `working_tree` entries stay out of
the badges because they have no agent.

Display ids: `cursor-agent`, `cursor`, and `agent` are one badge,
`cursor-agent`. `agy` and `opencode` are the other primary badges. Any other
runner id is shown as given, lowercased.

## Order

1. Spec rows FR-5130..NFR-5136, plan, and tasks.
2. `editors/vscode/lib/changedFiles.js` for attribution, path checks, diff
   planning, and DOM rendering.
3. Wire the host fetch, the summary element, and `openDiff` without rewriting
   the transcript renderer.
4. Node tests TC-5130..TC-5136 and `editor_cursor` wrappers.
5. CHANGELOG, README, review, and gates.

## Risks

- A changes-log entry from another conversation could attach if message ids
  collided. Mitigation: attach only when `message_id` equals an agent message
  in the current transcript and the canonical agent matches.
- `git show` on a huge file could stall the host. Mitigation: 1 MiB buffer and
  an 8 second timeout, then a notice.
- Symlink escape. Mitigation: realpath each existing segment and reject `..`.

## Rollback

Revert the sidebar changed-file helper, the summary element, and the
`openDiff` handler. `GET /api/docs/changes` stays as it is for the web chat.
