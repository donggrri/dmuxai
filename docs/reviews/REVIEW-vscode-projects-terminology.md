# REVIEW: VS Code/Cursor sidebar Projects terminology

Status: complete
Reviewer: DmuxAI
Date: 2026-12-23
Spec: [SPEC-vscode-projects-terminology.md](../specs/SPEC-vscode-projects-terminology.md)
Issue: GitHub #541

## Scope compliance

- UX-5360: the left-rail title is `Projects (N)`. An empty snapshot still shows the current workspace as `Projects (1)`. The HTML/JS fallback is `Projects (0)`. Covered by `tc_5360_projects_section_title`.
- UX-5361: the rail toggle is `Projects` with `aria-label` `Toggle projects`, and expanded groups show `+ New in this project`. Covered by `tc_5361_projects_html_and_toggle` and `tc_5362_new_in_this_project_label`.
- UX-5362: file-open and changed-file errors say `project`. Traversal and symlink escapes stay rejected. Covered by `tc_5363_project_path_errors`.
- UX-5363 / FR-5364: unknown rail actions say `Unknown project action.`; `switchWorktree`, `newInWorktree`, `worktrees`, and `currentWorktree` stay unchanged. Covered by `tc_5364_internal_worktree_compatibility`.
- UX-5365: `editors/vscode/README.md` describes the rail as `Projects (N)` and `project`. Covered by `tc_5365_readme_projects_terminology`.
- NFR-5366 / NFR-5367: rendering stays on DOM APIs and `textContent`; `src/`, workflows, and MCP config are unchanged. Covered by `tc_5366_dom_and_repo_guards`.
- UX-5368: PR #540 waiting-first sort, QuickPick folder names, status-bar waiting counts, and `@path#L` refs still work. Covered by `tc_5367_herdr_ux_contracts_remain` and the existing herdr-ux tests.
- FR-5369: user-facing HTML text, labels, error strings, and README copy contain no `worktree` wording. Internal identifiers remain. Covered by `tc_5368_no_user_facing_worktree_wording`.
- Non-goals held: no `src/` API change, no internal message-type rename, no MCP/workflow edits.

## Commands and results

| Command | Result |
| --- | --- |
| `node --test editors/vscode/test/*.test.js` | 175 passed, 0 failed |
| `python3 scripts/check-spec.py --all` | 163 specs, 163 pass, 0 fail |
| `bash scripts/check-spec.sh docs/specs/SPEC-vscode-projects-terminology.md` | PASS |
| `python3 scripts/check-tc-links.py` | 1927 defined, 1794 strong, 0 orphan, 0 undefined-test, 0 stale |
| `cargo fmt --check` | exit 0 (`rustc 1.100.1`) |
| `cargo clippy --locked --all-targets --all-features -- -D warnings` | exit 0 (`rustc 1.100.1`) |
| `cargo test --locked --all-targets` | lib 1192 passed, 1 ignored; bin 875 passed, 6 ignored; editor_cursor 157 passed, 1 ignored |
| `cargo test --locked --test editor_cursor` | 157 passed, 1 ignored |

`python3 scripts/check-tc-links.py --base origin/main` is recorded after the commit that adds TC-5360..TC-5368. Live Cursor / VS Code GUI click-through at 420px / 1280px was not run. Label coverage is source and view-model assertions. External-provider smoke tests were not run.

## Residual risk

- CSS class names, element ids, and helper names still use `worktree`. That is intentional for compatibility.
- Historical CHANGELOG and SPEC-cursor-sidebar-mcp rows still describe the old `Worktrees` label.
- A snapshot with no listed folders still synthesizes the current workspace, so the live title is `Projects (1)` rather than `Projects (0)`.

## Intentionally untested

- Live Cursor / VS Code GUI click-through and viewport screenshots.
- Authenticated provider smoke tests. This change does not alter provider protocol.

## Rollback

Revert the extension UI strings, README, tests, and this feature's docs. Internal worktree identifiers and the server API stay as they are on `main`.
