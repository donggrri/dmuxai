# REVIEW: Cursor sidebar Todos and Decision Board

Status: complete
Related: [SPEC-vscode-todos-board](../specs/SPEC-vscode-todos-board.md), GitHub #530.

## Spec compliance

| ID | Met | Evidence |
| --- | --- | --- |
| UX-5220 | yes | Shared `sidebar.html` header has `role="tablist"` with `채팅` and `할일`. TC-5220 |
| UX-5221 | yes | Arrow/Home/End move tabs; `getState`/`setState` persist `workTab`. TC-5221 |
| FR-5222 | yes | Tab switch does not clear `#input` or change conversation. TC-5222 |
| FR-5223 | yes | Host loads todos, board, and pending for the current workspace. TC-5223 |
| UX-5224 | yes | Rows show title, status/lane, source, and Jira `external_key`. TC-5224 |
| FR-5225 | yes | Filters match the specified todo/board mapping, including pending. TC-5225 |
| UX-5226 | yes | Click expands body/`last_error`; Board detail can open a session. TC-5226 |
| FR-5227 | yes | `실행` posts Todo/Board run with human headers; view-only hides Board run. TC-5227 |
| UX-5228 | yes | Successful run returns to `채팅`. TC-5228 |
| FR-5229 | yes | `#notice` keeps server phrases and drops tokens/URLs. TC-5229 |
| FR-5230 | yes | Todos tab refreshes on the existing poll; `새로고침` is wired. TC-5230 |
| UX-5231 | yes | 420px is single column with wrapping chips; 1280px can split list/detail. TC-5231 |
| INT-5232 | yes | Webview has no `fetch(` or `/api/`; run POSTs send human headers. TC-5232 |
| NFR-5233 | yes | HTML titles render as `textContent`; no new `innerHTML`. TC-5233 |
| NFR-5234 | yes | View payload and sanitized errors omit tokens and dashboard URLs. Chat or Todo text that mentions `Authorization`, `Bearer`, or `base_url` does not clear `workItems`. TC-5234 |
| NFR-5235 | yes | No new MCP tool; workflows unchanged. TC-5235 |
| BR-5236 | yes | Pending Board ids merge without duplicates. TC-5236 |
| FR-5237 | yes | Board session open switches workspace/conversation through the rail path. TC-5237 |
| UX-5238 | yes | Empty list and empty filter keep chips and show plain-text empty states. TC-5238 |
| NFR-5239 | yes | Deterministic Node tests cover the feature without a live provider. TC-5239 |

## Non-goals

No Kanban drag-and-drop, lane edits, Approve/Reject card actions, Todo CRUD, Dashboard removal, new MCP tools, `.cursor/mcp.json`, or workflow file changes.

## Commands

```text
node --test editors/vscode/test/*.test.js
  133 pass, 0 fail

python3 scripts/check-spec.py --all
  SPEC CHECK --all: 158 specs, 158 pass, 0 fail

python3 scripts/check-spec.py docs/specs/SPEC-vscode-todos-board.md
  SPEC CHECK: PASS

bash scripts/check-spec.sh docs/specs/SPEC-vscode-todos-board.md
  SPEC CHECK: PASS

python3 scripts/check-tc-links.py
  TC LINKS: 1862 defined, 1729 strong, 0 comment-only, 133 allowlisted, 0 orphan, 0 undefined-test, 0 stale

cargo fmt --check
  pass (stable 1.100.1)

cargo clippy --locked --all-targets --all-features -- -D warnings
  pass (stable 1.100.1)

cargo test --locked --lib
  1187 passed, 1 ignored

cargo test --locked --test editor_cursor
  115 passed, 1 ignored (tc_5013 needs Cursor GUI)
```

Live Cursor click-through at 420px and 1280px was not run in this environment. Node tests cover markup, layout CSS, filters, XSS text rendering, run routing, tab switching, and the TC-5234 regression that user text must not wipe `workItems`.

SQA follow-up: `payloadHasSecrets` no longer string-scans free-form chat or Todo/Board text. The host strips forbidden object keys and redacts the live dashboard token, and it does not empty the Todos list.

## Residual risk

- Todo `실행` posts `{ "mode": "graph" }` by default. Agent-mode run remains available on the host API.
- Board `실행` follows the dashboard runnable rule (`auto`/`approved` with a matching plan hash) and `launch_allowed`.
- Current `main` after `dc99894` added `TaskSettings.workflow_enabled` and schema v5. This change updates the leftover test initializers, schema-version assertions, colliding `TC-001`..`TC-007` comments, two clippy `trim_end_matches` calls, unit-test workflow defaults, and draft-spec ID uniqueness so the requested gates can pass on current `main`.
- Live Cursor GUI verification was skipped and is not reported as passing.
- On this VM, `cargo test --locked --bin dmuxai` still fails slash-command cases because the workspace path starts with `/agent`. Those failures are environmental and are not part of the requested gate list.

## Rollback

Revert the extension, docs, and test files. The schema-version and TaskSettings test updates can stay; they match the already shipped v5 migration.
