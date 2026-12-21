# TASKS: WSL dashboard external URI

Spec: [SPEC-cursor-sidebar-mcp.md](../specs/SPEC-cursor-sidebar-mcp.md)
Plan: [PLAN-cursor-wsl-dashboard-external-uri.md](../plans/PLAN-cursor-wsl-dashboard-external-uri.md)

## Part A (Code)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Parse the dashboard URL, await `asExternalUri`, then `openExternal` | UX-5100, NFR-5103 | `node --test editors/vscode/test/*.test.js` (`tc_5100_open_dashboard_uses_as_external_uri`) |
| [x] | Fall back or show a readable error when mapping or open fails | UX-5101 | `node --test editors/vscode/test/*.test.js` (`tc_5101_open_dashboard_as_external_uri_fallback`) |
| [x] | Keep the no-dashboard error and skip mapping/open | FR-5102 | `node --test editors/vscode/test/*.test.js` (`tc_5102_open_dashboard_requires_attached_url`) |
| [x] | Keep Dashboard ↗ and 상세 ↗ on `dmuxai.openDashboard` | UX-5100, NFR-5103 | `node --test editors/vscode/test/*.test.js` (`tc_5103_dashboard_open_paths_use_external_uri`) |
| [x] | Rust `editor_cursor` wrappers for TC-5100..TC-5103 | UX-5100, UX-5101, FR-5102, NFR-5103 | `cargo test --locked --test editor_cursor` |

## Part B (Docs)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Spec, README, CHANGELOG, review | UX-5100, UX-5101, FR-5102, NFR-5103 | `python3 scripts/check-spec.py docs/specs/SPEC-cursor-sidebar-mcp.md` |
