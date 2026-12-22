# PLAN: Cursor sidebar Todos and Decision Board

Related: [SPEC-vscode-todos-board](../specs/SPEC-vscode-todos-board.md), GitHub #530.
IDs: UX-5220, UX-5221, FR-5222, FR-5223, UX-5224, FR-5225, UX-5226, FR-5227, UX-5228, FR-5229, FR-5230, UX-5231, INT-5232, NFR-5233, NFR-5234, NFR-5235, BR-5236, FR-5237, UX-5238, NFR-5239.

## Order

1. Write the spec, this plan, and the task list (UX-5220..NFR-5239).
2. Add host client methods on `editors/vscode/lib/session.js` for
   `GET /api/todos`, `GET /api/board`, `GET /api/board/pending`,
   `GET /api/board/{id}/session`, `POST /api/todos/{id}/run`, and
   `POST /api/board/{id}/run`. Mutating POSTs pass `human=true`
   (INT-5232, FR-5227).
3. Add `editors/vscode/lib/workItems.js` for merge, filter, executable
   rules, tab keyboard/state, error sanitizing, session-open planning, and
   DOM rendering without `innerHTML` (FR-5223, UX-5224, FR-5225, UX-5226,
   NFR-5233, BR-5236, FR-5237, UX-5238).
4. Extend `sidebarSession.js` so the unified view can carry the work-item
   payload without tokens or dashboard URLs (NFR-5234).
5. Add the header tablist, Todos pane, filters, refresh button, and
   responsive CSS. Persist the tab in webview state. Keep `#input` mounted
   so a tab switch cannot drop the draft (UX-5220, UX-5221, FR-5222,
   UX-5231).
6. Route webview messages in `extension.js`: refresh work items on the
   existing poll while `할일` is visible, run items, open Board sessions
   through the existing worktree switch path, and put sanitized errors in
   `#notice` (FR-5229, FR-5230, UX-5228).
7. Add Node tests, `tests/editor_cursor.rs` wrappers, README, CHANGELOG,
   and the review.

## Risks

- `sidebar.js` currently has no `getState` / `setState`. Tab restore must
  not call `clearInput` or rewrite `#input`.
- Existing 1s `/api/state` polling must not reset the selected tab or the
  expanded work-item id.
- Board `launch_allowed` false must hide Board `실행` and still list items.
- Pending Board rows can duplicate `GET /api/board` ids; merge must keep one
  row.
- Error strings from `readJson` can theoretically include a URL if a fetch
  throws; sanitize before `#notice`.

## Rollback

Revert the extension, docs, and test files. No SQLite, MCP, dashboard HTTP,
or workflow migration is involved.
