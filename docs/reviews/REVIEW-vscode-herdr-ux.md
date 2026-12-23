# REVIEW: VS Code/Cursor status bar, waiting switch, and selection references

Status: complete
Reviewer: DmuxAI
Date: 2026-12-23
Spec: [SPEC-vscode-herdr-ux.md](../specs/SPEC-vscode-herdr-ux.md)
Issue: GitHub #539

## Scope compliance

- UX-5330 / FR-5331: `onStartupFinished` plus a status-bar item; the 1-second poll starts on activate and is not stopped when the sidebar is disposed. Covered by `tc_5330_status_bar_activation_and_poll`.
- FR-5332 / FR-5333: status-bar counts reuse `headerBadges()`, including extra snapshots, and `pending_workflow_confirm` counts as waiting once. Covered by `tc_5331_badge_counts_include_workflow_confirm`.
- UX-5334: waiting and running counts appear together; warning background when waiting ≥ 1; idle icon/hide follows `dmuxai.statusBarIdle`. Covered by `tc_5332_status_bar_model`.
- UX-5335: tooltip lists Plan / SPEC / Interview / Workflow confirm and omits URLs and tokens. Covered by `tc_5333_status_bar_tooltip_hides_secrets`.
- UX-5336 / UX-5341: status-bar click focuses the sidebar when waiting is 0, jumps when one conversation is waiting, and opens the QuickPick when several are waiting. Covered by `tc_5334_waiting_jump_plan`.
- UX-5337 / UX-5338: conversations sort waiting → running → rest; waiting worktrees lift after the current group. Covered by `tc_5335_waiting_priority_sort`.
- UX-5339: waiting rows get a class and icon through `createElement` / `textContent`. Conversation rows are separated cards with a 5px gap and `overflow-x: hidden`. Covered by `tc_5336_waiting_row_dom`.
- FR-5340: `dmuxai.goToWaiting` QuickPick order includes the worktree name and switches through the existing conversation path. Covered by `tc_5337_quick_pick_order`.
- FR-5342: Send Selection is on the palette and `editor/context`. Covered by `tc_5338_send_selection_contributions`.
- FR-5343: `@path#L` formatting covers multi-line, single-line, caret, column-0 boundary, and multiple selections. Empty selection uses the caret line. Covered by `tc_5339_selection_reference_format`.
- UX-5344 / INT-5345: untitled and outside-workspace files warn; WSL UNC, Windows drive, and `/mnt/c` resolve to Linux-relative paths. `a..b.rs` stays inside the workspace; `../outside.rs` is rejected. Covered by `tc_5340_selection_paths_and_wsl`.
- UX-5346 / INT-5347: insert keeps existing composer text, does not send, and queues `{ type: 'insertComposerText' }` until `ready`. Covered by `tc_5341_insert_composer_text`.
- FR-5348: `parseFileRef()` accepts `@path#L10` and `@path#L10-20` and keeps `path:line`. Covered by `tc_5342_parse_at_path_line_ref`.
- NFR-5349 / NFR-5350: no new HTML sinks, CSP and engine stay, slash palette / gate routing / attachments remain. Covered by `tc_5343_dom_security_and_regression_guards`.
- Non-goals held: no server API change, no new MCP tool, no workflow or `.cursor/mcp.json` edits, tokens stay in the host.

## Commands and results

| Command | Result |
| --- | --- |
| `node --test editors/vscode/test/*.test.js` | 166 passed, 0 failed |
| `python3 scripts/check-spec.py --all` | 162 specs, 162 pass, 0 fail |
| `bash scripts/check-spec.sh docs/specs/SPEC-vscode-herdr-ux.md` | PASS |
| `python3 scripts/check-tc-links.py --base origin/main` | 1918 defined, 1785 strong, 0 orphan; 14 changed TCs checked |
| Follow-up `node --test editors/vscode/test/*.test.js` | 166 passed, 0 failed |
| Follow-up `python3 scripts/check-spec.py --all` | 162 specs, 162 pass, 0 fail |
| Follow-up `python3 scripts/check-tc-links.py --base origin/main` | 1918 defined, 1785 strong, 0 orphan; 14 changed TCs checked |
| `cargo fmt --check` | exit 0 (`rustc 1.100.1`) |
| `cargo clippy --locked --all-targets --all-features -- -D warnings` | exit 0 |
| `cargo test --locked --all-targets` | lib 1192 passed, 1 ignored; bin 875 passed, 6 ignored; editor_cursor 148 passed, 1 ignored |
| `bash scripts/gate.sh` | PASS |

Live Cursor / VS Code GUI click-through was not run. Status-bar, QuickPick, and editor-menu behavior is covered by host source assertions and pure helper tests. External-provider smoke tests were not run.

## Residual risk

- Startup polling may attach or auto-start `dmuxai --web` before the sidebar is opened, using the existing `dmuxai.autoStart` setting.
- Extra-snapshot fetch failures still skip that worktree, matching the current sidebar.
- GUI verification of the status-bar warning color and editor context menu depends on the host editor.

## Rollback

Revert the extension helpers, host status bar and commands, sidebar insert handler, and the docs for this issue. Header badges would again ignore `pending_workflow_confirm`.
