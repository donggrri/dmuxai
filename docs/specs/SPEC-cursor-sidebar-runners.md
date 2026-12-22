# SPEC: Cursor sidebar Runners panel

Status: complete
Owner: dmuxai
Created: 2026-12-22
Baseline: `91e1fab`
Related: GitHub #531, SPEC-runner-status FR-3309 / FR-3311, SPEC-cursor-sidebar-mcp NFR-5011
IDs: UX/FR/INT/NFR/TC-5240..5251

## 1. Decision summary

Checking whether a runner CLI is installed and signed in, or turning a runner
on or off, currently requires leaving the Cursor / VS Code extension for the
browser dashboard Settings Runners tab. This change adds a compact Runners
panel inside the sidebar and the full view. The panel reuses
`GET /api/runners/status` and `POST /api/runners/enabled`. After a toggle, the
composer Agent and Model dropdowns refresh from `/api/state` without a reload.

## 2. Scope

### In scope

- A `Runners` header button in the sidebar and the full view, next to
  `Dashboard ↗`.
- A compact in-extension panel listing each runner's label, installed state,
  auth state, version, and enable switch, plus `hint` / `error` /
  `sandbox_warning` when present.
- `다시 확인` refresh with `refresh=1` and a loading indicator.
- Enable / disable through `POST /api/runners/enabled`, with in-flight disable,
  success row replacement, and failure rollback.
- Immediate `#agent` / `#model` refresh from `/api/state` after a toggle, and a
  notice when the selected runner was just disabled.
- Close via a close button and `Esc`.
- Host-only HTTP, `humanRequestHeaders` on the enable POST, DOM-only rendering,
  and omission of credential fields.

### Out of scope / non-goals

- Porting dashboard Settings tabs `Agent picks` or `System prompts`.
- Automating runner install or login, or adding / editing custom runners.
- Removing the browser dashboard.
- New MCP tools, workflow files, or `.cursor/mcp.json` changes.

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| OQ-5240 | None. Issue #531 names the routes, fields, and UI outcomes. | dmuxai | Spec approval |

No implementation starts while a Must requirement depends on an unanswered
question.

## 3. Terms and state model

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| Runners panel | In-extension overlay opened from the header `Runners` button | Browser dashboard Settings Runners tab |
| Runner row | Sanitized status for one runner id | Dashboard token or credential file |
| Enable switch | Per-row control that posts `{ runner, enabled }` | Composer Agent dropdown |

Panel states: `closed`, `open-loading`, `open-ready`, `open-error`. Toggle
states: idle, in-flight, success, failed-reverted.

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| UX-5240 | Must | Given the sidebar or full-view chat chrome | Then `header.top` contains a `Runners` button near `Dashboard ↗`. Activating it opens the Runners panel inside the extension. | The button is present in the shared `sidebar.html` used by both views. | TC-5240 |
| UX-5241 | Must | Given the Runners panel is open | Then a close control hides the panel. `Esc` also closes it. | `Esc` closes the panel before it closes the narrow worktrees rail. Closing does not send a runner API call. | TC-5241 |
| FR-5242 | Must | Given the panel opens | Then the host calls `GET /api/runners/status` and the panel lists each runner with `label` (fallback `id`), `installed`, `auth` (`ok` \| `not_logged_in` \| `unknown` \| `error`), `version`, and `enabled`. Non-empty `hint`, `error`, and `sandbox_warning` appear as short text. | A missing `label` uses `id`. A failed status request shows a readable error and keeps the panel open. | TC-5242 |
| FR-5243 | Must | Given the panel is open | Then `다시 확인` calls `GET /api/runners/status?refresh=1` and shows a loading indicator until the request finishes. | A failed refresh shows the error and keeps the previous rows. | TC-5243 |
| FR-5244 | Must | Given a runner row switch | Then the host posts `POST /api/runners/enabled` with `{ "runner": "<id>", "enabled": true\|false }`. The switch is disabled while the request is in flight. Success replaces that row with the returned `runner`. Failure restores the previous switch value and shows the error. | Unknown runner or write failure does not leave the switch in the optimistic state. | TC-5244 |
| FR-5245 | Must | Given a successful enable toggle | Then the host re-reads `/api/state` and the composer `#agent` and `#model` dropdowns update without a webview reload. If the runner that was just disabled is the current `#agent` value, `#notice` tells the user. | A failed toggle does not change the dropdowns. Re-enabling does not show the disabled-selected notice. | TC-5245 |
| UX-5246 | Must | Given a ~420px sidebar or a ~1280px full view | Then the panel stays within the chat column, does not force horizontal page scroll, and leaves a usable chat area. | Long hint / error text wraps. Header actions may wrap. | TC-5246 |
| INT-5247 | Must | Given any Runners panel action | Then every `/api/runners/*` and `/api/state` call goes through the extension host (`session.js`). `POST /api/runners/enabled` uses `humanRequestHeaders` (`X-Dmuxai-Human: 1`, `Sec-Fetch-Site`, `Sec-Fetch-Mode`). The webview never receives the dashboard token and never calls `fetch`. | A missing client or token surfaces a host error; the token is not copied into the webview payload. | TC-5247 |
| NFR-5248 | Must | Given runner labels, hints, or errors that contain HTML or script text | Then the panel inserts that text with DOM APIs (`createElement`, `textContent`). No new `innerHTML` or `insertAdjacentHTML` is added. | Markup in a hint is visible as text, not parsed as HTML. | TC-5248 |
| NFR-5249 | Must | Given a status row that includes `account`, `path`, or token-like strings | Then the webview payload and panel omit `account` and `path`. Displayed `hint` / `error` / notice text redact token-like values. Logs and UI errors do not include dashboard tokens or credential file contents. | A sanitizer drop is silent; the row still shows id, label, and status. | TC-5249 |
| NFR-5250 | Must | This change | Then no new MCP tool is added. `.github/workflows/*` and `.cursor/mcp.json` stay unchanged. Deterministic tests need no live provider. | — | TC-5250 |
| FR-5251 | Must | Given a live `dmuxai --web` session and a successful `POST /api/runners/enabled` | Then the App reloads `[runners.<id>] enabled` from the user config and the next `/api/state` reports `session.agents[].allowed` for that runner. | `dmuxai serve` has no App command channel; the config write still succeeds and the Runners panel still shows the new `enabled` value. | TC-5251 |

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-5240 | UX-5240 | unit | Shared sidebar HTML and CSS | Read header markup | `Runners` button exists in `header-actions` beside `openDashboard` | `editors/vscode/test/runners-panel.test.js` `tc_5240_header_runners_button` |
| TC-5241 | UX-5241 | unit | Fake document panel | Open, click close, open, press Esc | Panel hidden after each close; Esc does not require a host call | `editors/vscode/test/runners-panel.test.js` `tc_5241_close_button_and_escape` |
| TC-5242 | FR-5242 | unit | Status payload with label, missing label, auth variants, hint / error / sandbox_warning | Render rows | Visible text uses label or id; status fields and short messages appear | `editors/vscode/test/runners-panel.test.js` `tc_5242_status_rows_render` |
| TC-5243 | FR-5243 | unit | Mock dashboard recording URLs | Open panel, click `다시 확인` | First GET is `/api/runners/status`; refresh GET includes `refresh=1`; loading flag is true during the call | `editors/vscode/test/runners-panel.test.js` `tc_5243_refresh_uses_refresh_query` |
| TC-5244 | FR-5244 | unit | Mock dashboard; one failing POST | Toggle off, then toggle with HTTP 400 | Success body is `{ runner, enabled }`; row follows returned runner; failure restores switch and shows error; switch disabled in flight | `editors/vscode/test/runners-panel.test.js` `tc_5244_toggle_success_and_rollback` |
| TC-5245 | FR-5245 | unit | Snapshot with selected `agy`; POST disables `agy`; `/api/state` marks `agy` not allowed | Toggle selected runner off | Host reads `/api/state`; Agent options update; notice names the disabled selected runner | `editors/vscode/test/runners-panel.test.js` `tc_5245_toggle_refreshes_agent_model_dropdowns` |
| TC-5246 | UX-5246 | unit | Sidebar CSS | Read panel rules | Panel is `max-width: 100%`, wraps text, and chat column keeps `min-width: 0` | `editors/vscode/test/runners-panel.test.js` `tc_5246_panel_layout_css` |
| TC-5247 | INT-5247, NFR-5011 | unit | Mock dashboard requiring client, token, and human headers on POST | Host client status GET and enabled POST | GET/POST URLs recorded; POST sends `X-Dmuxai-Human` and `Sec-Fetch-*`; `sidebar.js` has no `fetch(` or `/api/` | `editors/vscode/test/runners-panel.test.js` `tc_5247_host_routes_runner_api` |
| TC-5248 | NFR-5248 | unit | Row label / hint containing `<img src=x onerror=alert(1)>` | Render | Text nodes contain the raw string; sources contain no new `innerHTML` / `insertAdjacentHTML` | `editors/vscode/test/runners-panel.test.js` `tc_5248_xss_safe_dom_rendering` |
| TC-5249 | NFR-5249 | unit | Row with `account`, `path`, and a token-like hint | Sanitize and render | Payload and DOM omit account/path; token-like substring is redacted | `editors/vscode/test/runners-panel.test.js` `tc_5249_omits_secrets_and_paths` |
| TC-5250 | NFR-5250 | unit | Extension MCP helper and workflow files | Read sources | MCP tool list helper unchanged; no workflow or `.cursor/mcp.json` edit in this change | `editors/vscode/test/runners-panel.test.js` `tc_5250_mcp_and_workflows_unchanged` |
| TC-5251 | FR-5251 | unit | App with dashboard command channel and isolated user config | Reload runner settings after writing `enabled = false` | `session_view` marks that runner `allowed: false` | `cargo test --locked --bin dmuxai tc_5251_reload_runner_enabled_updates_session_allowed` |

Required coverage:

- Happy path: open, list, refresh, disable, dropdown refresh.
- Boundary: missing label, empty version, omitted optional messages.
- Failure: status GET failure, enable POST failure and rollback.
- State transition: panel open/close, in-flight switch, selected runner disabled.
- Isolation: webview never sees the dashboard token; account/path omitted.

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| Persistence | Reuses existing user-config `[runners.<id>] enabled` write | Revert the panel; config key remains the shipped runner switch | TC-5244, TC-5251 |
| Provider protocol | No provider protocol change | — | TC-5250 |
| HTTP | Reuses `GET /api/runners/status` and `POST /api/runners/enabled`. After a successful POST, `--web` reloads runner enabled flags into the live App | Remove the reload command to roll back session `allowed` refresh | TC-5247, TC-5251 |
| Security / permissions | Host holds the token. POST uses human headers. Rows sent to the webview drop `account` and `path`. Rendering is text-only | Must not weaken NFR-5011 | TC-5247, TC-5248, TC-5249 |
| Platform | Same panel in Linux / WSL Cursor and VS Code webviews | — | TC-5240, TC-5246 |

## 7. Implementation plan

See `../plans/PLAN-cursor-sidebar-runners.md` and `../tasks/TASKS-cursor-sidebar-runners.md`.

| Order | Change | Files / modules | Requirement IDs | Verification |
| --- | --- | --- | --- | --- |
| 1 | Spec, plan, tasks | `docs/specs/SPEC-cursor-sidebar-runners.md` | UX-5240..FR-5251 | `python3 scripts/check-spec.py --all` |
| 2 | Host client + sanitizer + panel DOM | `editors/vscode/lib/session.js`, `editors/vscode/lib/runnersPanel.js` | FR-5242..NFR-5249 | TC-5242..TC-5249 |
| 3 | Header, panel chrome, host messages | `sidebar.html`, `sidebar.js`, `sidebar.css`, `extension.js` | UX-5240, UX-5241, UX-5246, INT-5247 | TC-5240, TC-5241, TC-5246, TC-5247 |
| 4 | Live App reload after enable write | `src/web/commands.rs`, `src/web/server.rs`, `src/app.rs` | FR-5251, FR-5245 | TC-5251, TC-5245 |
| 5 | Docs and gates | CHANGELOG, README, review | NFR-5250 | repository gates |

## 8. Review and test exit criteria

- [ ] All Must requirements map to passing evidence.
- [ ] The diff has been reviewed against scope and non-goals.
- [ ] Required Rust checks pass: format, lib tests, clippy, and `editor_cursor`.
- [ ] External-provider smoke tests are marked run, skipped, or blocked with a
  reason; skipped is never reported as passing.
- [ ] `../reviews/REVIEW-cursor-sidebar-runners.md` records commands, result, residual risk, and rollback
  notes.
