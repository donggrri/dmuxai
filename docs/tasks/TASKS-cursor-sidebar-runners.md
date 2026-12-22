# TASKS: Cursor sidebar Runners panel

Spec: [SPEC-cursor-sidebar-runners.md](../specs/SPEC-cursor-sidebar-runners.md)
Plan: [PLAN-cursor-sidebar-runners.md](../plans/PLAN-cursor-sidebar-runners.md)

## Part A (Code)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Add the header `Runners` button for sidebar and full view | UX-5240 | `node --test editors/vscode/test/runners-panel.test.js` |
| [x] | Open the panel; close with the close button and `Esc` | UX-5241 | `node --test editors/vscode/test/runners-panel.test.js` |
| [x] | Render runner label, installed, auth, version, enabled, and short messages | FR-5242 | `node --test editors/vscode/test/runners-panel.test.js` |
| [x] | `다시 확인` calls `refresh=1` and shows loading | FR-5243 | `node --test editors/vscode/test/runners-panel.test.js` |
| [x] | Toggle enable/disable, disable in flight, replace or roll back | FR-5244 | `node --test editors/vscode/test/runners-panel.test.js` |
| [x] | After toggle, refresh `#agent` / `#model` and notice a disabled selection | FR-5245 | `node --test editors/vscode/test/runners-panel.test.js` |
| [x] | Keep the panel usable at sidebar and full-view widths | UX-5246 | `node --test editors/vscode/test/runners-panel.test.js` |
| [x] | Route runner HTTP through the host; POST uses human headers | INT-5247 | `node --test editors/vscode/test/runners-panel.test.js` |
| [x] | Render runner strings as text; no new `innerHTML` | NFR-5248 | `node --test editors/vscode/test/runners-panel.test.js` |
| [x] | Omit `account` / `path` and redact token-like text | NFR-5249 | `node --test editors/vscode/test/runners-panel.test.js` |
| [x] | Leave MCP tools, workflows, and `.cursor/mcp.json` unchanged | NFR-5250 | `node --test editors/vscode/test/runners-panel.test.js` |
| [x] | Reload live App runner enabled flags after a successful POST | FR-5251 | `cargo test --locked --bin dmuxai tc_5251_reload_runner_enabled_updates_session_allowed` |

## Part B (Docs)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Spec, CHANGELOG, README, review | UX-5240..FR-5251 | `python3 scripts/check-spec.py --all` and `python3 scripts/check-tc-links.py` |
