# SPEC: VS Code/Cursor slash-command palette and gate routing

Status: complete
Owner: dmuxai
Created: 2026-12-22
Baseline: `60b092d`
Related: GitHub #536, SPEC-cursor-sidebar-mcp NFR-5011, SPEC-input-command FR-2061, SPEC-grill-interview FR-3910, SPEC-dashboard-parity FR-784, SPEC-plugins FR-4564
IDs: UX/FR/INT/NFR/TC-5300..5313

## 1. Decision summary

The Cursor / VS Code extension composer has no `/` command palette, and several
slash commands fail or look silent: `/plugin` is refused as non-interactive,
gate and grill routing swallows `/interview cancel`, TUI-only commands leave no
transcript line, leading spaces and mixed case miss the command, workflow
opt-in has no confirm action, and `/quit` can stop `dmuxai --web`. This change
adds a `session.commands` palette in the extension, forwards human composer
headers on `POST /api/prompt`, lets slash commands through gates, and returns
clear system feedback for dashboard slash commands.

## 2. Scope

### In scope

- Extension composer `/` autocomplete from `session.commands`, including
  `/workflow`.
- Human headers on extension `POST /api/prompt` so `/plugin` is interactive.
- Slash commands during interview, plan, and SPEC-review gates, including
  `/interview cancel` while a grill interview is open.
- Dashboard/extension feedback for bare `/agent`, `/conversations`, and
  `/details`.
- Leading-whitespace and command-name case normalization.
- Extension confirm actions while `pending_workflow_confirm` is true.
- `/quit` from web or extension chat leaves the `--web` process running.

### Out of scope / non-goals

- Changing TUI `/quit` shutdown, TUI pickers, or TUI slash preview keys.
- Adding MCP tools, editing `.github/workflows/*`, or editing `.cursor/mcp.json`.
- Passing dashboard tokens or dashboard URLs into the webview.
- New `innerHTML` or `insertAdjacentHTML` in webviews.
- Changing grill interview card answers for plain (non-slash) text.

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| OQ-5300 | Safe control slash commands during an open grill interview are every slash command that does not start a new agent turn (`/plan`, `/direct`, `/spec`, `/debug` stay refused with the existing grill-busy system message). | dmuxai | Spec approval |

No open questions block implementation.

## 3. Terms and state model

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| Slash command | Composer text whose first non-whitespace token starts with `/`, is not `//`, and is not a file path. | An interview answer or gate revision that happens to mention a slash. |
| Command palette | The extension popup listing `session.commands` while the composer starts with `/`. | The TUI slash preview or the dashboard Ctrl+K overlay. |
| Human composer prompt | `POST /api/prompt` from the browser dashboard or the extension host with same-origin fetch metadata and a matching `Origin`. | A headless, bot, or token-only scripted prompt. |
| Pending workflow confirm | `session.pending_workflow_confirm` after `/plan <prompt>` while Workflow is OFF. | The Workflow ON/OFF toggle itself. |

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| UX-5300 | Must | Given the extension composer in sidebar or full view, when the user types `/` as the first non-whitespace character | Then a popup lists `session.commands` (name and description), including `/workflow`. Further typing filters by command name. | `//…` and ordinary text do not open the palette. An empty filter match shows `No matching commands`. | TC-5300 |
| UX-5301 | Must | Given an open palette | Then Up/Down move the highlight, Enter or Tab inserts or runs the highlighted command, Esc closes the palette and keeps the typed text, and a click selects a row. | Enter with no visible match sends the composer as today. | TC-5301 |
| UX-5302 | Must | Given the palette CSS | Then the popup stays within the composer at a 420px sidebar width and a 1280px full-view width, with wrapped descriptions and no horizontal overflow. | Long descriptions wrap; the list scrolls vertically when needed. | TC-5302 |
| FR-5303 | Must | Given `/api/state` `session.commands` | Then the list includes `/workflow` with a description of turning the graph workflow on or off. `/quit` is described as TUI exit. | Existing command names stay registered. | TC-5303 |
| INT-5304 | Must | Given a human send from the extension composer | Then the host `POST /api/prompt` uses `humanRequestHeaders` plus `Origin` matching the dashboard base URL, so `/plugin` is treated as an interactive composer. | The webview still has no dashboard token, `fetch(`, or `/api/` call (NFR-5011). A prompt without those headers stays non-interactive. | TC-5304 |
| FR-5305 | Must | Given an interview, plan, or SPEC-review gate is open, when the composer text is a slash command (`/` after trim, excluding `//`) | Then the extension routes it as `send` / `POST /api/prompt`, not as an interview answer or gate revision. | Plain gate text still answers or requests a revision. `//interview cancel` stays literal text. | TC-5305, TC-5312 |
| FR-5306 | Must | Given a grill interview is open, when `POST /api/prompt` submits `/interview cancel` or another non-turn slash command | Then the request is accepted (not 409) and the command runs. | Plain text still returns 409 with the interview-card guidance. `/plan` during the interview still shows the grill-busy system message. | TC-5306, TC-5313 |
| FR-5307 | Must | Given a dashboard or extension prompt of `/agent`, `/conversations`, or `/details` with no args | Then the transcript gains a system line: `/agent` usage with available runner names, `/conversations` usage with `/resume <id>`, and `/details` stating whether details are expanded or collapsed. | TUI bare `/agent` and `/conversations` still open pickers. `/agent <name>` still switches and reports the active agent. | TC-5307 |
| FR-5308 | Must | Given `" /workflow on"` or `"/Workflow on"` from TUI, dashboard, or extension | Then the command runs as `/workflow on`. A known slash command such as `/agent` stays a command even when a same-named filesystem path exists. | `" //workflow on"` stays escaped prompt text. Paths with a second slash, such as `/tmp/file.png`, stay plain prompt text. | TC-5308 |
| UX-5309 | Must | Given `pending_workflow_confirm` is true | Then the extension composer shows Yes and No actions. Yes submits an affirmative workflow answer; No submits a negative answer. | When the flag is false the actions stay hidden. | TC-5309 |
| FR-5310 | Must | Given a dashboard or extension prompt of `/quit` | Then the `--web` process stays up and the transcript explains that `/quit` exits the TUI and that the dashboard server is stopped from the terminal that started it. | TUI `/quit` still exits. `/quit now` stays a usage/unknown-style refusal or ordinary handling already shipped for extra args. | TC-5310 |
| NFR-5311 | Must | This change | Then palette and confirm UI use DOM APIs and `textContent` only. No new MCP tool is added. `.github/workflows/*` and `.cursor/mcp.json` stay unchanged. Deterministic tests need no live provider. | — | TC-5311 |

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-5300 | UX-5300, FR-5303 | unit | Fake document and `session.commands` including `/workflow` | Type `/` then `/wo` | Palette visible with `/workflow`; `//x` does not open it | `editors/vscode/test/slash-palette.test.js` `tc_5300_palette_lists_session_commands` |
| TC-5301 | UX-5301 | unit | Open palette with two matches | Arrow, Enter, Tab, Esc, click | Highlight moves; Enter/Tab choose; Esc keeps text; click selects | `editors/vscode/test/slash-palette.test.js` `tc_5301_palette_keyboard_and_click` |
| TC-5302 | UX-5302 | unit | `sidebar.css` | Read palette rules | `max-width: 100%`, wrap, overflow-x hidden | `editors/vscode/test/slash-palette.test.js` `tc_5302_palette_layout_css` |
| TC-5303 | FR-5303 | unit | Test `App` | `session_view().commands` | `/workflow` present; `/quit` description mentions TUI | `cargo test --locked --bin dmuxai tc_5303_slash_commands_include_workflow` |
| TC-5304 | INT-5304, NFR-5011 | unit | Mock dashboard recording headers | `client.prompt('/plugin list')` | POST has `X-Dmuxai-Human`, `Sec-Fetch-Site: same-origin`, matching `Origin`; `sidebar.js` has no `fetch(` | `editors/vscode/test/slash-palette.test.js` `tc_5304_prompt_sends_human_origin_headers` |
| TC-5305 | FR-5305 | unit | Gate kinds answers/confirm/plan/specReview | `routeComposerSend(gate, '/interview cancel')` | `{ type: 'send', text: '/interview cancel' }`; plain answers still route to the gate | `editors/vscode/test/gate-ux.test.js` `tc_5305_slash_bypasses_gate_routing` |
| TC-5306 | FR-5306 | unit | Open grill on a plan-gate harness | Dashboard `/interview cancel` | Result is Ok; grill is closed | `cargo test --locked --bin dmuxai tc_5306_dashboard_interview_cancel_during_grill` |
| TC-5307 | FR-5307 | unit | Dashboard submit | `/agent`, `/conversations`, `/details` | System usage/state lines; TUI `/agent` still opens the picker | `cargo test --locked --bin dmuxai tc_5307_dashboard_tui_only_slash_feedback` |
| TC-5308 | FR-5308 | unit | Workflow OFF | Submit `" /Workflow on"` from TUI and dashboard | Workflow becomes ON | `cargo test --locked --bin dmuxai tc_5308_slash_trim_and_case` |
| TC-5309 | UX-5309 | unit | View with `pendingWorkflowConfirm` | Render confirm actions; click Yes | Yes/No visible; Yes posts `yes` | `editors/vscode/test/slash-palette.test.js` `tc_5309_workflow_confirm_actions` |
| TC-5310 | FR-5310 | unit | Dashboard submit `/quit` | Inspect `exit` and system text | `exit` is false; guidance mentions TUI and `--web` | `cargo test --locked --bin dmuxai tc_5310_dashboard_quit_does_not_exit` |
| TC-5311 | NFR-5311 | unit | Palette helper, sidebar, workflows, MCP config | Read sources | No `innerHTML` / `insertAdjacentHTML`; MCP and workflows unchanged | `editors/vscode/test/slash-palette.test.js` `tc_5311_palette_dom_and_repo_guards` |
| TC-5312 | FR-5305 | unit | `extension.js` send handler | Read source | Interviewing send of a slash command calls `prompt`, not `interviewAction` answer | `editors/vscode/test/slash-palette.test.js` `tc_5312_host_forwards_slash_during_interview` |
| TC-5313 | FR-5306 | unit | Open grill | Dashboard plain `hello` | 409-equivalent Busy error; grill stays open | `cargo test --locked --bin dmuxai tc_5313_dashboard_plain_text_blocked_during_grill` |

Required coverage:

- Happy path: TC-5300, TC-5304, TC-5306, TC-5308.
- Boundary: TC-5302 (widths), TC-5308 (trim/case/`//`).
- Failure: TC-5313 (plain text during grill), TC-5304 (headers required).
- State transition: TC-5309 (confirm), TC-5310 (`/quit` does not exit).
- Isolation: TC-5304 / NFR-5311 (token stays in the host).

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| Persistence | No schema change. Workflow ON/OFF still uses the existing conversation flag. | Revert restores previous slash routing. | TC-5308 |
| Provider protocol | Slash commands still do not start a provider turn unless they already did (`/plan`, `/direct`, …). | — | TC-5306, TC-5310 |
| Security / permissions | Host-only HTTP; human prompt headers; DOM text rendering; `/plugin` interactive guard stays for non-composer callers. | Must not weaken NFR-5011 or FR-4564. | TC-5304, TC-5311 |
| Platform | Same palette in Linux / WSL Cursor and VS Code webviews. | — | TC-5300, TC-5302 |

## 7. Implementation plan

Link: `../plans/PLAN-vscode-slash-command-palette.md` and `../tasks/TASKS-vscode-slash-command-palette.md`.

| Order | Change | Files / modules | Requirement IDs | Verification |
| --- | --- | --- | --- | --- |
| 1 | Spec, plan, tasks | `docs/specs/SPEC-vscode-slash-command-palette.md` | UX-5300..NFR-5311 | `python3 scripts/check-spec.py --all` |
| 2 | Slash normalize, catalog, dashboard feedback, grill/`/quit` | `src/input_command.rs`, `src/app.rs`, `src/web/parity.rs`, `src/web/assets/session.js` | FR-5303, FR-5306..FR-5310 | TC-5303, TC-5306..TC-5308, TC-5310, TC-5313 |
| 3 | Extension palette, headers, gate routing, workflow confirm | `editors/vscode` | UX-5300..UX-5302, INT-5304, FR-5305, UX-5309, NFR-5311 | TC-5300..TC-5302, TC-5304, TC-5305, TC-5309, TC-5311, TC-5312 |
| 4 | Docs and gates | CHANGELOG, review | NFR-5311 | repository gates |

## 8. Review and test exit criteria

- [x] All Must requirements map to passing evidence.
- [x] The diff has been reviewed against scope and non-goals.
- [x] Required Rust checks pass: format, lib tests, and clippy.
- [x] External-provider smoke tests are marked run, skipped, or blocked with a
  reason; skipped is never reported as passing.
- [x] `../reviews/REVIEW-vscode-slash-command-palette.md` records commands, result, residual risk, and rollback
  notes.
