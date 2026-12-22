# SPEC: Cursor sidebar Todos and Decision Board

Status: approved
Owner: dmuxai
Created: 2026-12-22
Baseline: `91e1fabe6ec1b1a19d50eccbde3cbfdc3da79a25` (requested start `dc99894`; current `main` at implementation)
Related: GitHub #530, SPEC-cursor-sidebar-mcp NFR-5011, SPEC-decision-board, SPEC-board-work-session FR-3823
IDs: FR/UX/INT/NFR/BR/TC-5220..5239

## 1. Decision summary

The Cursor / VS Code sidebar and full view currently show chat only. Checking
Todos or Decision Board items requires **Dashboard ↗**. This change adds a
`채팅 | 할일` header switcher so the same webview can list the current
workspace Todos and Board items, filter them, open detail or a linked session,
and run an executable item. The extension host remains the only dashboard
client. Dashboard tokens never enter the webview.

## 2. Scope

### In scope

- Header `채팅 | 할일` tabs on the shared sidebar and full-view HTML.
- Keyboard tab movement and webview-state persistence of the selected tab.
- Listing current-workspace Todos and Board items, including pending Board
  items, with title, status/lane badge, and source.
- Status filters `전체 / 진행 중 / 대기 / 완료`.
- Click to expand detail, or open a Board item's linked session through the
  worktree rail.
- `실행` for an open Todo or a runnable Board item, then return to `채팅`.
- Auto-refresh while `할일` is visible, plus a manual `새로고침` button.
- Narrow (~420px) and wide (~1280px) layouts with no horizontal page scroll.
- Host-only API calls, human headers on mutating POSTs, DOM-only rendering,
  and sanitized error text in `#notice`.

### Out of scope / non-goals

- Kanban drag and drop, lane moves, board-rule editing, and Approve/Reject
  card actions.
- Todo create, edit, or delete UI.
- Removing **Dashboard ↗**.
- New MCP tools, `.cursor/mcp.json`, or `.github/workflows/*`.
- Changing dashboard HTTP contracts for Todos or Board.

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| OQ-5220 | Todo `실행` posts `{ "mode": "graph" }` by default. The host also accepts `{ "mode": "agent", "agent": "<runner id>" }` when the webview supplies that body. | dmuxai | Spec approval |
| OQ-5221 | A Board item is executable when `launch_allowed` is true and the dashboard runnable rule holds: lane `auto` with a plan hash, or lane `approved` whose decision `plan_hash` matches the current plan. | dmuxai | Spec approval |
| OQ-5222 | Board lane `unknown` appears only under `전체`. | dmuxai | Spec approval |

No Must requirement depends on an unanswered question.

## 3. Terms and state model

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| Chat tab | The existing transcript, gates, and `#input` composer. | The `할일` list. |
| Todos tab | The `할일` list of Todos and Board items. | The web dashboard Todos page. |
| Work item | One Todo or one Board item shown in `할일`. | A graph step. |
| Filter | `all`, `running`, `waiting`, or `done`. | A Board lane. |
| Launch allowed | `GET /api/board` `launch_allowed`. False means view-only. | Dashboard token presence. |

Tab state is `chat` or `todos`. Filter state is one of the four filter ids.
Selected work-item id is empty or one listed id. Switching tabs does not
change `#input`, the active conversation, or the worktree selection.

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| UX-5220 | Must | Given the sidebar or full-view HTML | Then `header.top` contains a `role="tablist"` with tabs `채팅` and `할일`. Both surfaces use the same markup. | The existing Worktrees toggle, badges, **↗ 넓게 보기**, and **Dashboard ↗** stay available. | TC-5220 |
| UX-5221 | Must | Given the tablist is focused | Then ArrowLeft / ArrowRight move between the two tabs, Home selects `채팅`, and End selects `할일`. The selected tab is stored with `vscode.setState` and restored from `vscode.getState`. | An unknown stored value falls back to `채팅`. | TC-5221 |
| FR-5222 | Must | Given `#input` holds a draft and a conversation is active | When the user switches `채팅` → `할일` → `채팅` | Then the draft text is unchanged and the host does not send `clearInput`, `newConversation`, or `load_conversation`. | TC-5222 |
| FR-5223 | Must | Given a live dashboard and the `할일` tab | Then the host loads `GET /api/todos` (or `/api/state.todos`) and `GET /api/board?workspace=<path>` plus `GET /api/board/pending?workspace=<path>`, and the tab lists those current-workspace items. | An empty workspace shows an empty-state line, not a page error. A failed fetch keeps the previous list when one exists. | TC-5223, TC-5238 |
| UX-5224 | Must | Given a listed work item | Then the row shows the title, a status or lane badge, and the source `todo` or `board`. A Todo with `external_key` also shows that key. | Missing optional fields omit the extra badge; they do not hide the row. | TC-5224 |
| FR-5225 | Must | Given mixed Todos and Board items | When the user picks `전체`, `진행 중`, `대기`, or `완료` | Then `진행 중` keeps Todo `running` and Board `in_progress`; `대기` keeps Todo `open` and Board `needs_decision`, `approved`, and `auto`, including pending items; `완료` keeps Todo `done` and Board `done` and `rejected`; `전체` keeps every listed item. | TC-5225 |
| UX-5226 | Must | Given a listed work item | When the user clicks the row | Then the item expands detail with body or summary and `last_error` when present. A Board item with a linked session can open that session. | TC-5226, TC-5237 |
| FR-5227 | Must | Given an executable work item | When the user clicks `실행` | Then a Todo posts `POST /api/todos/{id}/run` and a Board item posts `POST /api/board/{id}/run`. A successful Todo run updates that Todo toward `running`. | A non-executable item has no `실행` button. View-only Board (`launch_allowed` false) does not offer Board `실행`. | TC-5227 |
| UX-5228 | Must | Given a successful `실행` | Then the webview switches back to `채팅` so progress is visible, and the next refresh shows the updated status. | A failed run stays on `할일` only if the switch already happened; the error still appears in `#notice`. After the click the UI may switch immediately so the user can watch progress. | TC-5228 |
| FR-5229 | Must | Given a run or list request that fails with 409/503 `requires dmuxai --web`, 403 view-only, 404, or another server error | Then `#notice` shows the sanitized server message. | The notice does not include a dashboard token, `Authorization` value, or dashboard URL. | TC-5229 |
| FR-5230 | Must | Given the `할일` tab is visible | Then the list refreshes on the existing `/api/state` poll interval, and `새로고침` reloads Todos and Board immediately. | When `채팅` is selected, the extra Todos/Board poll may pause. Manual refresh still works after returning to `할일`. | TC-5230 |
| UX-5231 | Must | Given a ~420px sidebar or a ~1280px full view | Then the 420px layout is a single-column list with wrapping filter chips and no horizontal page scroll. The 1280px layout may place list and detail side by side. | Long titles wrap or ellipsize inside the column; they do not widen the page. | TC-5231 |
| INT-5232 | Must | Given any Todos or Board read or write | Then the webview posts a message and the extension host calls the dashboard through `session.js`. Mutating POSTs use `humanRequestHeaders` (`X-Dmuxai-Human: 1`, `Sec-Fetch-Site`, `Sec-Fetch-Mode`). | The webview source contains no `fetch(` and no `/api/` URL. Dashboard tokens are not posted to the webview. | TC-5232 |
| NFR-5233 | Must | Given a Todo title, Board title, summary, `external_key`, or `last_error` that contains HTML | Then the sidebar renders that value as plain text through DOM APIs. | New list/detail code does not use `innerHTML` or `insertAdjacentHTML`. | TC-5233 |
| NFR-5234 | Must | Given host logs, `#notice`, and the view payload | Then they do not include the dashboard token, dashboard URL, or `Authorization` header. Ordinary chat text or Todo/Board titles and bodies that mention `Authorization`, `Bearer`, `base_url`, or `"token":` do not clear `workItems`. | Sanitized errors may name the HTTP status or server `error` string. A defensive guard may inspect forbidden object keys or the live token value; it must not regex-scan free-form user text. | TC-5234 |
| NFR-5235 | Must | This change | Then no new MCP tool is added, `.github/workflows/*` and `.cursor/mcp.json` stay unchanged, and deterministic tests need no live provider or Cursor GUI. | — | TC-5235 |
| BR-5236 | Must | Given a pending Board item whose id is already in `GET /api/board` | Then the list shows that id once. A pending-only id is appended with its pending title, lane, and reason. | Duplicate pending rows are not shown. | TC-5236 |
| FR-5237 | Must | Given a Board item whose `GET /api/board/{id}/session` returns a `workspace_path` and `conversation_id` | When the user opens that session | Then the host switches the worktree rail to that workspace when needed and loads the conversation, matching the existing rail switch path. | A session with no conversation still expands detail. A missing session shows a notice and does not change the current conversation. | TC-5237 |
| UX-5238 | Must | Given `할일` with no items, or a filter that matches none | Then the list shows a short empty-state sentence and keeps the filter chips visible. | The empty state is plain text. | TC-5238 |
| NFR-5239 | Must | This change | Then list merge, filter, XSS rendering, run routing, error sanitizing, and tab switching are covered by deterministic Node tests. | Live Cursor click-through is optional and is not reported as passing when skipped. | TC-5239 |

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-5220 | UX-5220 | unit | `sidebar.html` used by sidebar and full view | Read header markup | `role="tablist"` with `채팅` and `할일`; Worktrees and Dashboard controls remain | `editors/vscode/test/todos-board.test.js` `tc_5220_header_tabs` |
| TC-5221 | UX-5221 | unit | Tab helper with stored `todos` | Arrow keys, Home, End, restore unknown state | Keyboard moves as specified; unknown state restores `chat` | `editors/vscode/test/todos-board.test.js` `tc_5221_tab_keyboard_and_persist` |
| TC-5222 | FR-5222 | unit | Fake `#input` value `draft text` and conversation `conv-1` | Switch to `할일` and back | Input stays `draft text`; host messages contain no `clearInput` or conversation change | `editors/vscode/test/todos-board.test.js` `tc_5222_tab_switch_keeps_draft` |
| TC-5223 | FR-5223 | unit | Mock client returning todos, board items, and pending | Build the work-item list | Todos and Board items for the workspace are present | `editors/vscode/test/todos-board.test.js` `tc_5223_lists_todos_and_board` |
| TC-5224 | UX-5224 | unit | Todo with `external_key` `PROJ-9` and a Board item | Render rows | Title, status/lane, source, and `PROJ-9` are visible as text | `editors/vscode/test/todos-board.test.js` `tc_5224_row_title_status_source` |
| TC-5225 | FR-5225 | unit | One item of each mapped status/lane plus pending | Apply each filter | Each filter keeps only the mapped items | `editors/vscode/test/todos-board.test.js` `tc_5225_status_filters` |
| TC-5226 | UX-5226 | unit | Todo with body and `last_error` | Click the row | Detail shows body and `last_error` as text | `editors/vscode/test/todos-board.test.js` `tc_5226_click_expands_detail` |
| TC-5227 | FR-5227 | unit | Open Todo and runnable Board item; mock `fetchImpl` | Host `runTodo` / `runBoard` | POST paths and human headers; Todo body `{ mode: "graph" }` | `editors/vscode/test/todos-board.test.js` `tc_5227_run_todo_and_board` |
| TC-5228 | UX-5228 | unit | Successful run message | Apply post-run tab action | Selected tab becomes `chat` | `editors/vscode/test/todos-board.test.js` `tc_5228_run_returns_to_chat` |
| TC-5229 | FR-5229 | unit | Errors containing a URL, Bearer token, and `requires dmuxai --web` | Sanitize and surface | Notice keeps the server phrase and drops token/URL | `editors/vscode/test/todos-board.test.js` `tc_5229_sanitized_notice_errors` |
| TC-5230 | FR-5230 | unit | Host refresh helpers | Todos tab visible vs chat; manual refresh | Visible tab requests work items; `새로고침` is wired | `editors/vscode/test/todos-board.test.js` `tc_5230_refresh_while_todos_visible` |
| TC-5231 | UX-5231 | unit | CSS and layout helper at 420 and 1280 | Read layout rules | Narrow is single column with wrapping chips; wide can split list/detail; overflow-x is not `scroll` on the work pane | `editors/vscode/test/todos-board.test.js` `tc_5231_responsive_work_layout` |
| TC-5232 | INT-5232, NFR-5011 | unit | `sidebar.js`, `sidebar.html`, session client | Inspect sources and a mutating POST | Webview has no `fetch(` / `/api/`; run POST sends human headers | `editors/vscode/test/todos-board.test.js` `tc_5232_host_only_api_and_human_headers` |
| TC-5233 | NFR-5233 | unit | Title `<img src=x onerror=alert(1)>` | Render the row | `textContent` equals the raw title; sources have no new `innerHTML` | `editors/vscode/test/todos-board.test.js` `tc_5233_plain_text_titles` |
| TC-5234 | NFR-5234 | unit | View payload, chat text, Todo/Board titles, and sanitized error | Inspect payload keys, keep work items, and strip real secret fields | No live token, dashboard URL, or secret object key is posted; user text mentioning `Authorization` / `Bearer` / `base_url` / `"token":` does not wipe `workItems` | `editors/vscode/test/todos-board.test.js` `tc_5234_no_secrets_in_ui_payload` |
| TC-5235 | NFR-5235 | unit | MCP tool list and workflow/mcp files | Read shipped names | No new MCP tool; workflow and mcp config untouched by this feature's required files | `editors/vscode/test/todos-board.test.js` `tc_5235_mcp_and_workflows_unchanged` |
| TC-5236 | BR-5236 | unit | Board list plus pending duplicate and pending-only item | Merge | Duplicate id once; pending-only id appended | `editors/vscode/test/todos-board.test.js` `tc_5236_pending_merge_dedupes` |
| TC-5237 | FR-5237, UX-5226 | unit | Session view with another workspace and conversation | Plan the open-session action | Plan switches workspace then loads the conversation | `editors/vscode/test/todos-board.test.js` `tc_5237_board_session_opens_rail` |
| TC-5238 | UX-5238, FR-5223 | unit | Empty list and a filter with no matches | Render | Empty-state text is shown; chips remain | `editors/vscode/test/todos-board.test.js` `tc_5238_empty_list_and_filter` |
| TC-5239 | NFR-5239 | unit | This test file | Run `node --test editors/vscode/test/todos-board.test.js` | The named cases above exist and do not need a live provider | `editors/vscode/test/todos-board.test.js` `tc_5239_deterministic_node_coverage` |

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| Persistence | No schema change. Tab choice lives in webview state only. | Revert the extension files. | TC-5221 |
| Provider protocol | No adapter or MCP change. | Existing chat protocol unchanged. | TC-5235 |
| Security / permissions | Host-only dashboard calls; human headers on run POSTs; DOM text rendering; sanitized errors. | Must not weaken NFR-5011. | TC-5232, TC-5233, TC-5234 |
| Platform | Same sidebar HTML on Linux and WSL. | View-only dashboard still lists items and refuses Board run with 403. | TC-5227, TC-5229 |

## 7. Implementation plan

See `../plans/PLAN-vscode-todos-board.md` and `../tasks/TASKS-vscode-todos-board.md`.

| Order | Change | Files / modules | Requirement IDs | Verification |
| --- | --- | --- | --- | --- |
| 1 | Spec, plan, tasks | `docs/specs/SPEC-vscode-todos-board.md` and companions | UX-5220..NFR-5239 | `python3 scripts/check-spec.py docs/specs/SPEC-vscode-todos-board.md` |
| 2 | Host client and work-item helpers | `editors/vscode/lib/session.js`, `workItems.js`, `sidebarSession.js` | FR-5223, FR-5225, FR-5227, INT-5232, BR-5236, FR-5237 | TC-5223, TC-5225, TC-5227, TC-5232, TC-5236, TC-5237 |
| 3 | Header tabs, list, filters, run UI | `editors/vscode/media/sidebar.html`, `sidebar.js`, `sidebar.css`, `extension.js` | UX-5220..UX-5231, FR-5222, FR-5229, FR-5230 | TC-5220..TC-5231 |
| 4 | Tests, README, CHANGELOG, review | `editors/vscode/test/todos-board.test.js`, `tests/editor_cursor.rs`, docs | NFR-5233..NFR-5239 | `node --test editors/vscode/test/*.test.js` |

## 8. Review and test exit criteria

- [ ] All Must requirements map to passing evidence.
- [ ] The diff has been reviewed against scope and non-goals.
- [ ] Required Rust checks pass: format, lib test, editor_cursor, and clippy.
- [ ] External-provider smoke tests are marked run, skipped, or blocked with a
  reason; skipped is never reported as passing.
- [ ] `../reviews/REVIEW-vscode-todos-board.md` records commands, result, residual risk, and rollback
  notes.
