# SPEC: VS Code/Cursor sidebar Projects terminology

Status: complete
Owner: dmuxai
Created: 2026-12-23
Baseline: `7dd5e9d`
Related: GitHub #541, SPEC-cursor-sidebar-mcp UX-5016, UX-5022, UX-5024, UX-5027, NFR-5134, SPEC-vscode-herdr-ux UX-5337, UX-5338, FR-5340, SPEC-cursor-sidebar-mcp NFR-5011
IDs: UX/FR/NFR/TC-5360..5371

## 1. Decision summary

The Cursor / VS Code extension sidebar lists workspace folders, but the left
rail title and related copy say `Worktrees`. Those folders are not presented as
git worktree relationships, so the wording confuses users. This change renames
every user-facing `Worktrees` / `Worktree` / `worktree` label in the extension
UI, errors, and `editors/vscode/README.md` to `Projects` / `Project` /
`project`. Internal function names, webview message types, snapshot keys, and
the server API stay unchanged.

## 2. Scope

### In scope

- Left-rail title `Projects (N)` in the sidebar and full view, including the
  empty fallback `Projects (0)`.
- User-facing buttons, tooltips, empty states, `aria-label`s, and error
  messages that currently say `worktree` / `Worktree` / `Worktrees`.
- README copy that describes the sidebar UI.
- Tests that assert those user-facing strings, plus a guard that internal
  message compatibility remains.

### Out of scope / non-goals

- Renaming internal helpers such as `worktreeGroups`, `worktreeSections`,
  `switchWorktree`, or `newInWorktree`.
- Changing webview message types (`switchWorktree`, `newInWorktree`), snapshot
  keys (`worktrees`, `currentWorktree`), CSS class names, or HTML element ids.
- Changing `src/` server APIs, MCP tools, `.github/workflows/*`, or
  `.cursor/mcp.json`.
- Changing PR #540 behavior: status-bar badge, waiting-first sort, QuickPick,
  and `@path#L` selection refs.
- Rewriting historical CHANGELOG entries or shipped SPEC-cursor-sidebar-mcp
  requirement text.

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| OQ-5360 | User-facing copy is text shown in the webview, host notifications, README UI descriptions, and action-error strings. CSS classes, element ids, comments, and internal identifiers may keep `worktree`. | dmuxai | Spec approval |

No open questions block implementation.

## 3. Terms and state model

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| Project | A workspace folder listed in the extension left rail. | A git worktree relationship. |
| Projects rail | The left list titled `Projects (N)`. | Internal `worktrees` view-model key. |
| Internal worktree identifier | Function, message type, CSS class, or snapshot key kept for compatibility. | User-facing label. |

The rail still groups conversations by workspace folder. Switching a project,
opening a conversation in another project, and creating a conversation keep
the existing message flow.

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| UX-5360 | Must | Given the extension sidebar or full view with N visible workspace folders | Then the left-rail title is `Projects (N)`. | Before the first snapshot the fallback heading is `Projects (0)`. A snapshot with no listed folders still shows the current workspace as `Projects (1)`. The title never says `Worktrees`. | TC-5360, TC-5361 |
| UX-5361 | Must | Given the rendered sidebar HTML and webview script | Then the rail toggle label is `Projects` and its `aria-label` is `Toggle projects`. Expanded groups show `+ New in this project`. | Fallback heading text before the first snapshot is `Projects (0)`. | TC-5361, TC-5362 |
| UX-5362 | Must | Given a file-open or changed-file path that has no active root, or that leaves the active folder | Then the action error says `No active project or workspace root is available.` or `File is outside the active project.` | Traversal, absolute outside paths, and symlink escapes keep the same rejection behavior with the new wording. | TC-5363 |
| UX-5363 | Must | Given an unknown rail action message | Then the host error is `Unknown project action.` | Known `switchWorktree` / `newInWorktree` messages still plan the existing switch or new-conversation flow. | TC-5364 |
| FR-5364 | Must | This change | Then internal function names, webview message types `switchWorktree` and `newInWorktree`, snapshot keys `worktrees` and `currentWorktree`, and `src/` APIs stay unchanged. | A client that still posts `switchWorktree` continues to switch folders. | TC-5364 |
| UX-5365 | Must | Given `editors/vscode/README.md` | Then the sidebar UI is described with `Projects (N)` and `project`. | README UI descriptions do not call the rail `Worktrees`. | TC-5365 |
| NFR-5366 | Must | This change | Then webview rendering still uses DOM APIs and `textContent` only. No new `innerHTML`, `insertAdjacentHTML`, or `outerHTML`. Dashboard tokens, URLs, and secrets stay out of the webview. | — | TC-5366 |
| NFR-5367 | Must | This change | Then `.github/workflows/*`, `.cursor/mcp.json`, MCP tools, and `src/` stay unchanged. Deterministic tests need no live provider. | — | TC-5366 |
| UX-5368 | Must | Given PR #540 waiting sort, status-bar badge, QuickPick, and `@path#L` selection refs | Then those features keep their current behavior after the terminology change. | QuickPick rows still show the folder name; they do not need the word `worktree`. | TC-5367 |
| FR-5369 | Must | Given user-facing HTML text, `aria-label`s, button labels, fallback titles, and action-error strings in `editors/vscode` | Then none of those strings contain `Worktree`, `Worktrees`, or `worktree`. | Internal identifiers, CSS classes, element ids, and comments may keep `worktree`. | TC-5368 |

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-5360 | UX-5360 | unit | Snapshot with two visible folders; empty snapshot; HTML fallback | `worktreeSections()` and `sidebar.html` | Titles are `Projects (2)` and `Projects (1)`; fallback heading is `Projects (0)` | `editors/vscode/test/projects-terminology.test.js` `tc_5360_projects_section_title` |
| TC-5361 | UX-5360, UX-5361 | unit | `sidebar.html` and `sidebar.js` | Read fallback heading, toggle label, `aria-label` | `Projects (0)`, `Projects`, `Toggle projects`; no `Worktrees (0)` | `editors/vscode/test/projects-terminology.test.js` `tc_5361_projects_html_and_toggle` |
| TC-5362 | UX-5361 | unit | `sidebar.js` | Read the expanded-group add button | `+ New in this project`; message type stays `newInWorktree` | `editors/vscode/test/projects-terminology.test.js` `tc_5362_new_in_this_project_label` |
| TC-5363 | UX-5362 | unit | Missing root; `../secret`; symlink escape; changed-file escape | `resolveOpenFile` / `resolveChangedPath` | Errors use `project`; paths still rejected | `editors/vscode/test/projects-terminology.test.js` `tc_5363_project_path_errors` |
| TC-5364 | UX-5363, FR-5364 | unit | Unknown message; `switchWorktree`; sources | `planWorktreeMessage` and source scan | Unknown error uses `project`; `switchWorktree` / `newInWorktree` / `currentWorktree` remain | `editors/vscode/test/projects-terminology.test.js` `tc_5364_internal_worktree_compatibility` |
| TC-5365 | UX-5365 | unit | `editors/vscode/README.md` | Read sidebar UI description | `Projects (N)` and `project`; no `Worktrees (N)` | `editors/vscode/test/projects-terminology.test.js` `tc_5365_readme_projects_terminology` |
| TC-5366 | NFR-5366, NFR-5367 | unit | Extension sources, workflows, MCP config | Read sources | No new HTML sinks; `src/` and workflows unchanged by this feature's UI strings | `editors/vscode/test/projects-terminology.test.js` `tc_5366_dom_and_repo_guards` |
| TC-5367 | UX-5368 | unit | Herdr UX snapshot with waiting conversations | `worktreeSections` / `conversationPickItems` / status-bar helpers | Waiting-first order and QuickPick folder names still work; rail title is `Projects (N)` | `editors/vscode/test/projects-terminology.test.js` `tc_5367_herdr_ux_contracts_remain` |
| TC-5368 | FR-5369 | unit | HTML visible text, JS labels, error strings, README | Scan user-facing copy | No remaining user-facing `worktree` wording | `editors/vscode/test/projects-terminology.test.js` `tc_5368_no_user_facing_worktree_wording` |

Required coverage:

- Happy path: TC-5360, TC-5361, TC-5362.
- Boundary: TC-5360 empty `Projects (0)`.
- Failure: TC-5363 outside-path errors, TC-5364 unknown action.
- State transition: TC-5364 switch message still accepted.
- Isolation: TC-5366 token/DOM guards; TC-5367 PR #540 contracts.

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| Persistence | No schema change | Revert extension UI strings | TC-5364 |
| Provider protocol | No server API change | No `src/` rollback needed | TC-5366 |
| Security / permissions | DOM text rendering; tokens stay in the host | Must not weaken NFR-5011 | TC-5366 |
| Platform | Same labels in Linux / WSL Cursor and VS Code webviews | — | TC-5361 |

## 7. Implementation plan

See [PLAN-vscode-projects-terminology.md](../plans/PLAN-vscode-projects-terminology.md) and
[TASKS-vscode-projects-terminology.md](../tasks/TASKS-vscode-projects-terminology.md).

| Order | Change | Files / modules | Requirement IDs | Verification |
| --- | --- | --- | --- | --- |
| 1 | Spec, plan, tasks | `docs/specs/SPEC-vscode-projects-terminology.md` | UX-5360..FR-5369 | `python3 scripts/check-spec.py --all` |
| 2 | User-facing labels and errors | `editors/vscode/lib/*`, `media/sidebar.*` | UX-5360..UX-5363, FR-5369 | TC-5360..TC-5364, TC-5368 |
| 3 | Tests, README, CHANGELOG | tests, README, CHANGELOG | UX-5365, UX-5368, NFR-5366 | TC-5365..TC-5367 |
| 4 | Review and gates | review | all | repository gates |

## 8. Review and test exit criteria

- [x] All Must requirements map to passing evidence.
- [x] The diff has been reviewed against scope and non-goals.
- [x] Required Rust checks pass: format, all targets test, and clippy.
- [x] External-provider smoke tests are marked run, skipped, or blocked with a
  reason; skipped is never reported as passing.
- [x] `../reviews/REVIEW-vscode-projects-terminology.md` records commands, result, residual risk, and rollback
  notes.
