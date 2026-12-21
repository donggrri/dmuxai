# PLAN: WSL dashboard external URI

Status: implemented, pending Cursor GUI smoke
Spec: [SPEC-cursor-sidebar-mcp.md](../specs/SPEC-cursor-sidebar-mcp.md)
Issue: GitHub #512

## Smallest change

Keep the Cursor extension as a dashboard client. Route every dashboard and
graph-details open through the editor external-URI mapping so a WSL or SSH
remote loopback URL can be opened in the host browser.

## Order

1. Spec, plan, and tasks for UX-5100, UX-5101, FR-5102, and NFR-5103.
2. Add a testable `openDashboardExternal` helper that parses the URL, awaits
   `asExternalUri`, then calls `openExternal`.
3. Wire `dmuxai.openDashboard` to that helper. Keep **Dashboard ↗** and
   **상세 ↗** posting `openDashboard`.
4. On mapping failure, fall back to the original URI; if open also fails, show
   a readable error. Never leave an unhandled rejection.
5. Node tests, Rust `editor_cursor` wrappers, README, CHANGELOG, review.

## Risks

- Sibling sidebar PRs also edit `SPEC-cursor-sidebar-mcp.md` and
  `editors/vscode`. Keep this change to the open-dashboard path and IDs
  `5100..5109`.
- `asExternalUri` is an editor API. Unit tests inject it; live WSL browser
  open stays a manual smoke.

## Rollback

Revert `editors/vscode/lib/openDashboard.js`, the `dmuxai.openDashboard`
command wiring, and the #512 spec rows. No database or MCP protocol rollback.
