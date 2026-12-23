# PLAN: VS Code/Cursor status bar, waiting switch, and selection references

Status: complete
Spec: [SPEC-vscode-herdr-ux.md](../specs/SPEC-vscode-herdr-ux.md)
Issue: #539
IDs: UX/FR/INT/NFR/TC-5330..5350

## Smallest change

Keep dashboard HTTP in the extension host. Reuse `headerBadges()` after
teaching `awaitingPhase()` that `pending_workflow_confirm` is waiting. Sort
inside `worktreeSections()`. Add pure helpers for the status-bar model,
waiting QuickPick plan, and `@path#L` formatting so Node tests do not need
VS Code. `extension.js` owns the status-bar item, startup poll, commands, and
the `insertComposerText` queue. `media/sidebar.js` inserts text with the
textarea value APIs.

No new MCP tool. No new HTTP route.

## Order

1. Spec rows UX-5330..NFR-5350, this plan, and the task list.
2. `sidebarView.js` waiting/sort/QuickPick helpers; `statusBar.js`;
   `selectionRef.js`; `fileLinks.js` `@path#L` parsing; `gateUx.js` workflow
   confirm badge label.
3. `package.json` activation, commands, menus, settings; `extension.js` status
   bar, startup poll, commands; sidebar insert/focus and waiting-row render.
4. Node tests TC-5330..TC-5343 and `editor_cursor` wrappers.
5. README, CHANGELOG, review, and gates.

## Risks

- Counting workflow confirm in `awaitingPhase()` changes header badge totals.
  Mitigation: FR-5333 requires that change; existing Spec/Interview/Plan
  fixtures stay waiting.
- Sorting conversations can surprise tests that assumed `updated_at_ms` order.
  Mitigation: waiting fixtures already place the waiting row first; add a
  dedicated mixed-order test.
- Startup poll may attach or auto-start `dmuxai --web` before the sidebar
  opens. Mitigation: same `autoStart` setting as today's sidebar connect.
- WSL path mismatch. Mitigation: INT-5345 converts both file and root through
  `toComparableLinuxPath`.

## Rollback

Revert the extension helpers, host status bar/commands, and sidebar insert
handler. Sidebar header badges return to ignoring `pending_workflow_confirm`.
