# PLAN: Cursor sidebar Runners panel

Status: complete
Spec: [SPEC-cursor-sidebar-runners.md](../specs/SPEC-cursor-sidebar-runners.md)
Issue: #531
IDs: UX/FR/INT/NFR/TC-5240..5251

## Smallest change

Reuse the shipped runner status routes. The webview posts `runnersOpen`,
`runnersRefresh`, `runnersClose`, and `runnersSetEnabled`. The extension host
calls `GET /api/runners/status`, `GET /api/runners/status?refresh=1`,
`POST /api/runners/enabled` with `humanRequestHeaders`, then `GET /api/state`.
A sanitizer drops `account` and `path` before the webview sees a row.
`lib/runnersPanel.js` renders with DOM APIs so Node tests can drive a fake
document.

After a successful enable write, `--web` sends `DashboardCommand::ReloadRunnerSettings`
so the live App reloads `[runners.<id>] enabled` and `/api/state` updates
`session.agents[].allowed`. The composer Agent dropdown disables options whose
`allowed` flag is false.

No new MCP tool. No new HTTP route.

## Order

1. Spec rows UX-5240..FR-5251, this plan, and the task list.
2. `session.js` runner methods and `runnersPanel.js` sanitize / render / panel chrome.
3. Header button, CSS, `sidebar.js` messages, `extension.js` host handlers.
4. App reload command after `POST /api/runners/enabled`.
5. Node tests TC-5240..TC-5250, Rust TC-5251, `editor_cursor` wrappers.
6. CHANGELOG, README, review, and gates.

## Risks

- `/api/state` `allowed` stays stale if the live App is not told to reload.
  Mitigation: FR-5251 reload command after a successful write.
- Token or path leak through `hint` / `error`. Mitigation: omit `account` /
  `path` and redact token-like substrings (NFR-5249).
- XSS through runner strings. Mitigation: `textContent` only (NFR-5248).
- Narrow sidebar overflow. Mitigation: panel `max-width: 100%`, wrapped text,
  chat column `min-width: 0` (UX-5246).

## Rollback

Revert the Runners button, panel helper, host handlers, and the reload command.
Shipped dashboard Runners APIs stay as they are.
