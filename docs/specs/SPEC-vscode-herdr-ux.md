# SPEC: VS Code/Cursor status bar, waiting switch, and selection references

Status: complete
Owner: dmuxai
Created: 2026-12-23
Baseline: `6fbc782`
Related: GitHub #539, SPEC-cursor-sidebar-mcp NFR-5011, UX-5015, UX-5016, UX-5026, SPEC-vscode-slash-command-palette UX-5309
IDs: UX/FR/INT/NFR/TC-5330..5350

## 1. Decision summary

The Cursor / VS Code extension already counts awaiting and running conversations
inside the sidebar, but those counts stay hidden until the sidebar is opened.
Waiting conversations can sit below newer idle rows, workflow-confirm waits are
omitted from the badge totals, and the editor cannot insert an `@path#L`
reference into the composer. This change adds a live status-bar badge, waiting-
first conversation order with a QuickPick jump, and a Send Selection command
that inserts workspace-relative `@path#L` text without sending it.

## 2. Scope

### In scope

- A status-bar item that shows waiting and running counts from the existing
  one-second `/api/state` poll, including before the sidebar is first opened.
- Counting `session.pending_workflow_confirm === true` as waiting in
  `awaitingPhase()` / `headerBadges()`.
- Stable waiting → running → rest conversation order, waiting worktree groups
  lifted after the current group, and a visual waiting-row marker.
- Command `dmuxai.goToWaiting` with a QuickPick, plus a direct jump when
  exactly one waiting conversation exists on a waiting-jump invocation.
- Command `dmuxai.sendSelection` that inserts `@relative/path#L…` at the
  composer caret and focuses the sidebar composer.
- `parseFileRef()` recognition of `@path#L10` and `@path#L10-20`.

### Out of scope / non-goals

- Server API, snapshot schema, or `/api/state` query changes.
- New MCP tools, `.github/workflows/*`, or `.cursor/mcp.json` edits.
- Passing dashboard tokens or dashboard URLs into the webview, status bar,
  tooltip, QuickPick, notifications, or logs.
- New `innerHTML`, `insertAdjacentHTML`, or `outerHTML` in `editors/vscode`.
- Changing slash-palette, gate routing (#537), or image-attachment behavior.
- Auto-sending the inserted selection reference.
- Keybindings for the new commands.

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| A-5330 | Empty editor selection inserts the caret line as `@path#L<n>`, matching a single-line selection. | dmuxai | Spec approval |
| A-5331 | `dmuxai.statusBarIdle` defaults to `icon`. `hidden` hides the item only when waiting and running are both 0. | dmuxai | Spec approval |
| A-5332 | A waiting-jump invocation is a status-bar click while waiting ≥ 1, or `dmuxai.goToWaiting`. | dmuxai | Spec approval |

No open questions block implementation.

## 3. Terms and state model

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| Waiting / blocked | Spec review, interview, plan approval, or `pending_workflow_confirm` on that conversation. | A running turn with no human gate. |
| Running | `conversation.running` is true and the conversation is not waiting. | Graph execute after the user already confirmed. |
| Status-bar badge | The extension `StatusBarItem` showing waiting and running counts. | Sidebar header badges from `headerBadges()`. |
| Selection reference | Workspace-relative `@path#Lstart` or `@path#Lstart-end` using `/` separators. | Existing `path:line:col` chat links. |
| Waiting jump | Focusing the waiting conversation, or opening the QuickPick when more than one waiting conversation exists. | Opening the sidebar with no conversation switch. |

Waiting categories for the tooltip are Plan (`awaiting_approval`), SPEC
(`awaiting_spec_review`), Interview (`awaiting_interview` / `interviewing`),
and Workflow confirm (`pending_workflow_confirm`).

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| UX-5330 | Must | Given the extension activates, including `onStartupFinished`, before the DmuxAI sidebar has ever been resolved | Then a status-bar item exists and can show waiting/running counts. | If no workspace folder is open, the item stays idle and does not invent counts. | TC-5330 |
| FR-5331 | Must | Given activation with a workspace folder | Then the existing 1-second `/api/state` poll and `extraSnapshots` refresh run even if the sidebar webview has never been resolved, and they keep running after the sidebar is hidden. | A poll failure leaves the last successful counts or idle; it does not expose the dashboard URL or token. | TC-5330 |
| FR-5332 | Must | Given a focused snapshot and optional `extraSnapshots` | Then status-bar waiting and running counts equal `headerBadges(snapshot, extraSnapshots)`. | Extra snapshots that fail to load are skipped, matching the current sidebar. | TC-5331 |
| FR-5333 | Must | Given `session.pending_workflow_confirm === true` on the focused or extra snapshot | Then `awaitingPhase()` reports waiting for that snapshot's active conversation and `headerBadges()` counts it as waiting. Sidebar header badges use the same totals. | A conversation that is already waiting on Spec/Interview/Plan is counted once. | TC-5331 |
| UX-5334 | Must | Given waiting and/or running counts | Then the status-bar text shows both counts together (warning and running icons plus numbers). When waiting ≥ 1, `backgroundColor` is `statusBarItem.warningBackground`. When both counts are 0, the item is icon-only or hidden according to `dmuxai.statusBarIdle` (`icon` default, `hidden` optional). `dmuxai.statusBar` false hides the item. | Counts of 0 omit that icon. The setting does not hide the item while waiting or running is ≥ 1. | TC-5332 |
| UX-5335 | Must | Given a status-bar tooltip | Then it lists waiting counts by Plan, SPEC, Interview, and Workflow confirm, plus the running total. | The tooltip, text, QuickPick, notifications, and logs contain no dashboard URL, token, or secret. | TC-5333 |
| UX-5336 | Must | Given a status-bar click | Then waiting ≥ 1 performs a waiting jump and focuses the sidebar; waiting === 0 runs `dmuxai.chat.focus`. | If the dashboard is unreachable, the sidebar still focuses and the existing connection error path remains. | TC-5334 |
| UX-5337 | Must | Given a worktree conversation list | Then `worktreeSections()` stably sorts waiting, then running, then the rest, keeping existing `updated_at_ms` descending order inside each tier. | Idle conversations keep their relative order. | TC-5335 |
| UX-5338 | Must | Given worktree groups | Then groups that contain any waiting conversation are listed immediately after the current worktree group, preserving relative order among those waiting groups and among the remaining groups. | The current group stays first even when it has no waiting conversation. | TC-5335 |
| UX-5339 | Must | Given a waiting conversation row | Then the row is visually distinct with a class and icon in addition to the existing `conversation-status` text. Rendering uses `createElement` / `textContent` only. Each conversation row is a separated card with a subtle border and 4–6px gap, including at a 420px sidebar width without horizontal overflow. | Non-waiting rows keep the current marker and status text. Active and waiting states keep distinct border colors. | TC-5336 |
| FR-5340 | Must | Given `dmuxai.goToWaiting` | Then a QuickPick lists conversations waiting → running → rest, including the worktree name. Choosing an item switches through `conversationSwitchPlan` / `worktreeSwitchPlan` (`switchConversation` / `switchWorktree`) and focuses the sidebar. | An empty list shows an information message and does not switch. | TC-5337 |
| UX-5341 | Must | Given a waiting-jump invocation and exactly one waiting conversation | Then the extension switches to that conversation and focuses the sidebar without opening the QuickPick. | Two or more waiting conversations open the QuickPick. Zero waiting conversations on `dmuxai.goToWaiting` still open the QuickPick of remaining conversations. | TC-5334 |
| FR-5342 | Must | Given Command Palette or `editor/context` while the editor has text | Then `dmuxai.sendSelection` ("DmuxAI: Send Selection to DmuxAI") is available. | The context menu is hidden when `editorTextFocus` is false. | TC-5338 |
| FR-5343 | Must | Given an editor selection in a workspace file | Then the inserted text is `@rel/path#Lstart-end` for a multi-line selection and `@rel/path#Lstart` for a single-line selection or empty caret. VS Code 0-based lines become 1-based. If the selection starts at column 0 and ends at column 0 of a later line, the end line is reduced by 1. Multiple selections join with spaces. Paths use `/`. | A single-line range stays `#Lstart` even when start and end columns differ. | TC-5339 |
| UX-5344 | Must | Given an untitled document, or a file whose workspace-relative path cannot be computed | Then the extension shows a warning and inserts nothing. | The composer text is unchanged. | TC-5340 |
| INT-5345 | Must | Given Windows or WSL path forms (`\\wsl$\…`, `\\wsl.localhost\…`, `C:\…`, `/mnt/c/…`) for the file and workspace root | Then the relative path is computed from comparable Linux paths using the existing `fileLinks` helpers. A filename that contains `..` as part of the name, such as `a..b.rs`, stays inside the workspace. | A path outside every workspace root, including `../outside.rs`, is treated as UX-5344. | TC-5340 |
| UX-5346 | Must | Given a successful Send Selection | Then the reference is inserted at the composer `#input` caret, or at the end if the caret is unknown, existing input is kept, the text is not sent, the sidebar opens, and `#input` is focused. | Inserting into a non-empty composer adds a separating space when the caret is not already beside whitespace. | TC-5341 |
| INT-5347 | Must | Given host → webview delivery | Then the host posts `{ type: 'insertComposerText', text }`. If the webview has not sent `ready`, the host queues the message and delivers it after `ready`. | A second insert before `ready` stays queued in order. | TC-5341 |
| FR-5348 | Must | Given chat text `@path#L10` or `@path#L10-20` | Then `parseFileRef()` returns that path and start line, and clicking the link opens the file at the start line. | Existing `path:line:col` parsing stays unchanged. | TC-5342 |
| NFR-5349 | Must | This change | Then new UI uses DOM APIs and `textContent` only, `sidebar.html` CSP stays intact, VS Code engine remains `^1.85.0`, and no new server route is added. | Tokens and dashboard URLs stay in the extension host (NFR-5011). | TC-5343 |
| NFR-5350 | Must | This change | Then existing `headerBadges()` callers, slash palette, gate routing, and image attachments keep their current contracts except for the FR-5333 waiting count. | Deterministic tests need no live provider. | TC-5343 |

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-5330 | UX-5330, FR-5331 | unit | `package.json` and `extension.js` | Read activation, status bar, poll start/stop | `onStartupFinished`; `createStatusBarItem`; poll starts on activate and is not tied only to sidebar resolve/dispose | `editors/vscode/test/herdr-ux.test.js` `tc_5330_status_bar_activation_and_poll` |
| TC-5331 | FR-5332, FR-5333 | unit | Snapshots with plan wait, extra snapshot wait, and `pending_workflow_confirm` | `headerBadges` / status counts | Status counts equal header badges; workflow confirm increments waiting once | `editors/vscode/test/herdr-ux.test.js` `tc_5331_badge_counts_include_workflow_confirm` |
| TC-5332 | UX-5334 | unit | waiting=2 running=1; both 0; setting hidden | Build status-bar model | Text shows both counts; warning background when waiting ≥ 1; idle icon or hide | `editors/vscode/test/herdr-ux.test.js` `tc_5332_status_bar_model` |
| TC-5333 | UX-5335 | unit | Mixed waiting categories | Build tooltip | Category counts present; no `http`, token, or `Bearer` | `editors/vscode/test/herdr-ux.test.js` `tc_5333_status_bar_tooltip_hides_secrets` |
| TC-5334 | UX-5336, UX-5341 | unit | 0, 1, and 2 waiting conversations | Plan status-bar click and waiting jump | 0 focuses chat; 1 jumps; 2 opens QuickPick | `editors/vscode/test/herdr-ux.test.js` `tc_5334_waiting_jump_plan` |
| TC-5335 | UX-5337, UX-5338 | unit | Mixed waiting/running/idle conversations and groups | `worktreeSections` | Waiting rows first; waiting groups after current; stable order in tier | `editors/vscode/test/herdr-ux.test.js` `tc_5335_waiting_priority_sort` |
| TC-5336 | UX-5339 | unit | `sidebar.js` / CSS | Read sources | Waiting class/icon; card border and 5px gap; `overflow-x: hidden`; `createElement`; no `innerHTML` | `editors/vscode/test/herdr-ux.test.js` `tc_5336_waiting_row_dom` |
| TC-5337 | FR-5340 | unit | Conversations across two worktrees | Build QuickPick items | Order waiting → running → rest; labels include worktree name | `editors/vscode/test/herdr-ux.test.js` `tc_5337_quick_pick_order` |
| TC-5338 | FR-5342 | unit | `package.json` | Read commands and menus | `dmuxai.sendSelection` in palette and `editor/context` with `editorTextFocus` | `editors/vscode/test/herdr-ux.test.js` `tc_5338_send_selection_contributions` |
| TC-5339 | FR-5343 | unit | Multi-line, single-line, caret, column-0 boundary, two selections | Format references | `@src/app.rs#L10-20`, `#L10`, caret `#L10`, boundary end line minus 1, space-joined refs | `editors/vscode/test/herdr-ux.test.js` `tc_5339_selection_reference_format` |
| TC-5340 | UX-5344, INT-5345 | unit | Untitled, outside path, `a..b.rs`, `../outside.rs`, WSL UNC, Windows drive, `/mnt/c` | Resolve relative path | Warning for untitled/outside/`../outside.rs`; `a..b.rs` becomes `@a..b.rs#L10`; WSL/Windows resolve to Linux-relative `src/app.rs` | `editors/vscode/test/herdr-ux.test.js` `tc_5340_selection_paths_and_wsl` |
| TC-5341 | UX-5346, INT-5347 | unit | Composer value `hello`, host insert before ready | Insert helper and host queue source | Existing text kept; no send; `{ type: 'insertComposerText' }` queued until ready | `editors/vscode/test/herdr-ux.test.js` `tc_5341_insert_composer_text` |
| TC-5342 | FR-5348 | unit | `@src/app.rs#L10-20` and `@src/app.rs#L10` plus `src/main.rs:42` | `parseFileRef` / tokenize | Start line parsed; old `path:line` still works | `editors/vscode/test/herdr-ux.test.js` `tc_5342_parse_at_path_line_ref` |
| TC-5343 | NFR-5349, NFR-5350 | unit | Extension sources, CSP, engine, slash/gate/attachment files | Read sources | No new HTML sinks; engine `^1.85.0`; no token in status-bar helpers | `editors/vscode/test/herdr-ux.test.js` `tc_5343_dom_security_and_regression_guards` |

Required coverage:

- Happy path: TC-5331, TC-5335, TC-5339, TC-5341.
- Boundary: TC-5332 idle setting, TC-5334 one waiting conversation, TC-5339 caret and column-0 end, TC-5340 WSL paths.
- Failure: TC-5340 untitled/outside file, TC-5333 secret-free tooltip.
- State transition: TC-5330 poll without sidebar, TC-5341 queue until ready.
- Isolation: TC-5333 / TC-5343 keep tokens in the host.

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| Persistence | No schema change | Revert extension files | TC-5343 |
| Provider protocol | Existing `GET /api/state` and `GET /api/state?ws=` only | No server rollback needed | TC-5330 |
| Security / permissions | Host-only dashboard HTTP; no token in status bar, tooltip, QuickPick, or webview messages | Must not weaken NFR-5011 | TC-5333, TC-5343 |
| Platform | Linux paths plus Windows/WSL comparable-path conversion | Untitled and outside-workspace files warn | TC-5340 |

## 7. Implementation plan

See [PLAN-vscode-herdr-ux.md](../plans/PLAN-vscode-herdr-ux.md) and
[TASKS-vscode-herdr-ux.md](../tasks/TASKS-vscode-herdr-ux.md).

| Order | Change | Files / modules | Requirement IDs | Verification |
| --- | --- | --- | --- | --- |
| 1 | Spec, plan, tasks | `docs/specs/SPEC-vscode-herdr-ux.md` | UX-5330..NFR-5350 | `python3 scripts/check-spec.py --all` |
| 2 | Waiting counts, sort, status-bar model, selection refs | `editors/vscode/lib/*` | FR-5332..FR-5348 | TC-5331..TC-5342 |
| 3 | Host status bar, commands, poll, webview insert | `editors/vscode/extension.js`, `package.json`, `media/sidebar.*` | UX-5330, FR-5331, UX-5336, UX-5346, INT-5347 | TC-5330, TC-5336, TC-5341 |
| 4 | Docs, review, gates | README, CHANGELOG, review | NFR-5349, NFR-5350 | repository gates |

## 8. Review and test exit criteria

- [x] All Must requirements map to passing evidence.
- [x] The diff has been reviewed against scope and non-goals.
- [x] Required Rust checks pass: format, all targets test, and clippy.
- [x] External-provider smoke tests are marked run, skipped, or blocked with a
  reason; skipped is never reported as passing.
- [x] `../reviews/REVIEW-vscode-herdr-ux.md` records commands, result, residual risk, and rollback
  notes.
