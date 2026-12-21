# PLAN: Cursor full view, phase stepper, and conversation tree

Status: implemented
Spec: [SPEC-cursor-sidebar-mcp.md](../specs/SPEC-cursor-sidebar-mcp.md)
Issue: GitHub #518

## Smallest change

Keep the Cursor extension a client of the live dashboard session. Add a full
editor tab on the existing panel, and derive the phase stepper, the
main/sub-task tree, and the scoped chat from the snapshot the sidebar already
polls. Do not add an MCP tool or a second session.

## Order

1. Spec rows UX-5150, UX-5151, UX-5152, FR-5153, FR-5154, and NFR-5155, plus
   this plan and the task list.
2. Pure modules under `editors/vscode/lib/`:
   - `phaseStepper.js` for the five-phase stepper and compact badge
   - `conversationTree.js` for the main/sub-task tree, scoped chat, and the
     #517 changed-files slot
   - `fullViewPanel.js` for `dmuxai.openFullView` and the shared scope reducer
3. Render the stepper, badge, tree, and changed-files card in the existing
   sidebar webview with `createElement` and `textContent`. Post `openFullView`,
   `selectPhase`, and `selectScope` to the host.
4. Host one scope on `ChatViewProvider` and post the same unified view to the
   sidebar `WebviewView` and the editor `WebviewPanel`.
5. Node tests for cursor-agent, agy, and opencode, Rust `editor_cursor`
   wrappers, README, CHANGELOG, and review.

## Risks

- Sibling sidebar PRs also edit `SPEC-cursor-sidebar-mcp.md` and
  `editors/vscode`. This change uses IDs `5150..5156` and keeps the new model
  in new modules so `extension.js` and `sidebar.js` stay small.
- The webview does not run in unit tests. Markup, CSS, and message names are
  checked from source; the stepper, tree, and scope are checked as data.
- Issue #517 is not merged. The card reads `step_changes[stepId]` first and
  falls back to `node.detail.changed_files`.

## Rollback

Revert `editors/vscode/lib/phaseStepper.js`, `conversationTree.js`, and
`fullViewPanel.js`, the sidebar chrome, and the #518 spec rows. No database or
MCP protocol rollback. `dmuxai.openPanel` keeps opening the editor tab.
