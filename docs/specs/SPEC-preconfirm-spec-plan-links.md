# SPEC: Pre-confirm SPEC/PLAN paths are not broken file links

Status: complete
Owner: dmuxai
Created: 2026-12-22
Baseline: `6c89333a0ffd6119bbfa337b72d26318adc53b90`
Related: GitHub #525, SPEC-grill-interview FR-3903, SPEC-cursor-sidebar-mcp UX-5026, UX-5027, SPEC-consolidate-human-gates FR-5140
IDs: UX/NFR/TC-5210..5218

## 1. Decision summary

During grill interview confirmation, the confirmation card names the SPEC and
PLAN files that will be written after the human confirms. Those paths are not
on disk yet, but the Cursor sidebar currently turns them into blue file links.
Clicking a link fails with `File not found`. The card must say the files are
created after Confirm, the sidebar must not render uncreated planned SPEC,
PLAN, or TASKS paths as clickable links, and a leftover click must show a
friendly notice instead of `File not found`. After Confirm writes the files,
the same paths open in the editor as ordinary workspace file links.
When Cursor runs on Windows and `dmuxai` runs in WSL, or the reverse, open-file
resolution converts `/mnt/<drive>/…`, `<DRIVE>:\…`, `\\wsl.localhost\<distro>\…`,
and `\\wsl$\<distro>\…` so a written SPEC/PLAN/TASKS file still opens.

## 2. Scope

### In scope

- Confirmation-card wording for planned `SPEC` and `PLAN` paths, in English
  and Korean.
- Cursor sidebar tokenization and open-file handling for planned workflow
  documents (`SPEC-*.md`, `PLAN-*.md`, `TASKS-*.md` under the spec, plan, and
  task directories).
- Friendly open-file notice when a planned workflow document is still missing.
- Keeping ordinary existing workspace file links unchanged.
- Windows Cursor ↔ WSL path conversion when picking the open root and
  resolving a clicked file path.

### Out of scope / non-goals

- Changing interview confirmation, doc-write, or plan-approval state machines.
- New MCP tools, MCP schema changes, or `.cursor/mcp.json`.
- Changing `.github/workflows/*`.
- Rewriting the sidebar composer, `#input`, or gate controls (Issue #524).
- Making every missing chat path unlinkable. A missing non-workflow path such
  as `missing.md` still reports `File not found`.

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| OQ-5210 | Planned workflow documents are `SPEC-*.md`, `PLAN-*.md`, and `TASKS-*.md` under the workspace spec, `docs/plans`, and `docs/tasks` directories, including a configured spec directory. | dmuxai | Spec approval |

No Must requirement depends on an unanswered question.

## 3. Terms and state model

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| Confirm stage | Interview `next: confirm` before SPEC/PLAN files are written | Plan approval or SPEC review |
| Planned workflow document | A `SPEC-*.md`, `PLAN-*.md`, or `TASKS-*.md` path named before or after the interview doc write | An arbitrary Markdown path such as `docs/plan.md` |
| Pending planned path | A planned workflow document that does not yet exist as a file in the active worktree | A written SPEC/PLAN/TASKS file after Confirm |

| From | Trigger | To |
| --- | --- | --- |
| Confirm stage, planned files absent | Sidebar renders the confirmation card | Planned paths are plain text, not links |
| Confirm stage, planned files written | Human confirms and the doc write succeeds | The same paths, and `Wrote …` paths, are clickable links |
| Any chat path that exists | User clicks the link | Editor opens the file |

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| UX-5210 | Must | Given an interview whose next step is confirm | Then `confirmation_card` still names `SPEC-<slug>.md` and `PLAN-<slug>.md`, and each planned path is marked as pending creation: English `(created after Confirm)`, Korean `(확정 후 생성)`. The card does not claim the files already exist | A custom spec directory still appears in the SPEC path. Decision text, SPEC summary, and execution plan stay on the card | TC-5210 |
| UX-5211 | Must | Given a Cursor sidebar system message that is the pre-confirm card, and the named SPEC/PLAN files are not on disk | Then those planned paths are not rendered as clickable file links. Tokenizing the card yields no `link` segments for the uncreated SPEC or PLAN path | Backtick wrapping does not make an uncreated planned path a link. Other existing workspace file paths in the same transcript stay links | TC-5211, TC-5214 |
| UX-5212 | Must | Given Confirm has written the SPEC and PLAN (and TASKS when present) | Then chat paths for those written files, including `Wrote docs/specs/SPEC-….md` and the earlier confirmation-card paths, tokenize as clickable links and `resolveOpenFile` opens them inside the worktree | A written TASKS path follows the same rule. Line and column suffixes stay supported for ordinary files | TC-5212, TC-5214 |
| UX-5213 | Must | Given an open-file request for a planned workflow document that is not on disk | Then the host does not return `File not found: <path>`. It returns a friendly notice that the file is created after interview Confirm and names the path | A missing non-workflow file such as `missing.md` still returns `File not found: missing.md`. Traversal and outside-root errors stay unchanged | TC-5213 |
| UX-5214 | Must | Given a chat message that names an existing workspace file such as `docs/plan.md` or `src/main.rs` | Then the path remains a clickable link and opens as UX-5026 / UX-5027 already require | URLs, version strings, and plain prose stay ordinary text | TC-5214 |
| NFR-5215 | Must | This change | Then sidebar rendering still uses DOM APIs and text nodes, with no new `innerHTML`. No new MCP tool is added. `.github/workflows/*` and `.cursor/mcp.json` stay unchanged. `editors/vscode/media/sidebar.js` is not modified by this change, so the #524 unified `#input` composer stays intact | Deterministic tests need no live provider or Cursor GUI | TC-5215 |
| UX-5216 | Must | Given `pickOpenRoot` or `resolveOpenFile` receives a workspace, worktree, or file path as `/mnt/<drive>/…`, `<DRIVE>:\…`, `\\wsl.localhost\<distro>\…`, or `\\wsl$\<distro>\…` | Then the host treats those forms as the same root when they name the same folder, picks a root that exists on the current host, and opens a written `SPEC`/`PLAN`/`TASKS` file after Confirm | A converted path that escapes the aligned root is still rejected. A missing converted planned path still uses the UX-5213 notice. Conversion tests run on Linux CI with injected `fs`/`path` and do not need Windows | TC-5216, TC-5217, TC-5218 |

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-5210 | UX-5210 | unit | English and Korean interview records on confirm | Build `confirmation_card("login-page", "docs/specs")` | Card contains both planned paths and the matching pending-creation marker; it still contains the SPEC summary heading when a summary exists | `src/graph/interview.rs` `tc_5210_confirmation_card_marks_planned_paths_pending` |
| TC-5211 | UX-5211 | unit | Temp worktree with no SPEC/PLAN files; confirmation-card text plus `Nothing is written before you confirm.` | Tokenize with workspace existence and build `sharedViews` segments | No link segment for `docs/specs/SPEC-….md` or `docs/plans/PLAN-….md` | `editors/vscode/test/cursor-sidebar.test.js` `tc_5211_preconfirm_uncreated_paths_are_not_links` |
| TC-5212 | UX-5212 | unit | Same worktree after writing the SPEC and PLAN files | Tokenize the confirmation card and a `Wrote docs/specs/…` line; resolve open | Both written paths are links and `resolveOpenFile` succeeds | `editors/vscode/test/cursor-sidebar.test.js` `tc_5212_written_spec_plan_paths_open` |
| TC-5213 | UX-5213 | unit | Temp worktree without the planned files | `resolveOpenFile` for missing `docs/plans/PLAN-….md` and for `missing.md` | Planned path error is the friendly Confirm notice and does not match `File not found`; `missing.md` still returns `File not found: missing.md` | `editors/vscode/test/cursor-sidebar.test.js` `tc_5213_missing_planned_path_friendly_notice` |
| TC-5214 | UX-5214, UX-5211, UX-5212 | unit | Worktree with `docs/plan.md` and `src/main.rs` | Tokenize ordinary chat paths and open the existing file | Existing paths stay links and open; UX-5026 URL/version exclusions still hold | `editors/vscode/test/cursor-sidebar.test.js` `tc_5214_existing_workspace_file_links_unchanged` |
| TC-5215 | NFR-5215 | unit | Extension sources | Read `sidebar.js`, `fileLinks.js`, and MCP registration | No new `innerHTML` assignment; `sidebar.js` still posts `openFile`; MCP tool helper is unchanged | `editors/vscode/test/cursor-sidebar.test.js` `tc_5215_sidebar_dom_and_mcp_unchanged` |
| TC-5216 | UX-5216 | unit | Fake host `fs` where only `C:\work\proj\docs\plans\PLAN-login-page.md` exists | `pickOpenRoot` with snapshot `/mnt/c/work/proj` and folder `C:\work\proj`; `resolveOpenFile` with mixed `/mnt/c` and `C:\` paths | Root is the existing Windows path; the written PLAN opens; the reverse mapping also opens | `editors/vscode/test/cursor-sidebar.test.js` `tc_5216_mnt_drive_windows_path_resolution` |
| TC-5217 | UX-5216 | unit | Fake host `fs` where only `\\wsl.localhost\Ubuntu\home\me\proj\docs\specs\SPEC-login-page.md` exists | `pickOpenRoot` / `resolveOpenFile` with Linux `/home/me/proj` and both `\\wsl.localhost\Ubuntu\…` and `\\wsl$\Ubuntu\…` | The written SPEC opens through either UNC form | `editors/vscode/test/cursor-sidebar.test.js` `tc_5217_wsl_unc_path_resolution` |
| TC-5218 | UX-5216, UX-5212 | unit | Converted roots after Confirm writes SPEC/PLAN | Open `docs/plans/PLAN-login-page.md` against a WSL Linux snapshot root while the host folder is Windows or UNC | Open succeeds and does not return `File not found` | `editors/vscode/test/cursor-sidebar.test.js` `tc_5218_written_docs_open_across_wsl_windows_roots` |

Required coverage:

- Happy path: written SPEC/PLAN links open after Confirm.
- Boundary: Korean and English pending markers; custom existence after the files appear.
- Failure: missing planned path click/open shows the friendly notice.
- Isolation: ordinary missing files keep `File not found`.

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| Persistence | No schema change. Interview records stay as they are | Rollback is reverting the card wording and file-link helpers | TC-5210 |
| Provider protocol | No provider protocol change. Doc write still happens only after Confirm | Headless confirm card text gains the pending marker only | TC-5210 |
| Security / permissions | Open-file still resolves inside the active worktree and rejects traversal | Friendly notice does not open a missing path | TC-5213 |
| Platform | Linux Cursor/VS Code extension host checks workspace file existence with Node `fs`. Windows Cursor converts WSL `/mnt/<drive>` and `\\wsl.localhost` / `\\wsl$` roots before open | Webview fallback without `fs` still withholds links on a pending confirmation card. Linux CI covers conversion with injected host paths | TC-5211, TC-5216, TC-5217 |

## 7. Implementation plan

See `../plans/PLAN-preconfirm-spec-plan-links.md` and `../tasks/TASKS-preconfirm-spec-plan-links.md`.

| Order | Change | Files / modules | Requirement IDs | Verification |
| --- | --- | --- | --- | --- |
| 1 | Mark planned card paths pending | `src/graph/interview.rs` | UX-5210 | TC-5210 |
| 2 | Existence-aware planned-path links and friendly missing notice | `editors/vscode/lib/fileLinks.js`, `editors/vscode/lib/sidebarSession.js` | UX-5211..UX-5214, NFR-5215 | TC-5211..TC-5215 |
| 3 | Windows ↔ WSL root and file path conversion | `editors/vscode/lib/fileLinks.js` | UX-5216 | TC-5216..TC-5218 |
| 4 | Regression tests and editor_cursor wrappers | `editors/vscode/test/cursor-sidebar.test.js`, `tests/editor_cursor.rs`, `tests/headless_interview.rs` | UX-5210..UX-5216 | TC-5210..TC-5218 |

## 8. Review and test exit criteria

- [x] All Must requirements map to passing evidence.
- [x] The diff has been reviewed against scope and non-goals.
- [x] Required Rust checks pass: format, lib tests, editor_cursor, headless_interview, and clippy.
- [x] External-provider smoke tests are marked run, skipped, or blocked with a reason.
- [x] `../reviews/REVIEW-preconfirm-spec-plan-links.md` records commands, result, residual risk, and rollback notes.
