# REVIEW: Cursor full view, phase stepper, and conversation tree

Status: complete
Reviewer: DmuxAI
Date: 2026-12-21
Spec: [SPEC-cursor-sidebar-mcp.md](../specs/SPEC-cursor-sidebar-mcp.md)
Issue: GitHub #518

## Scope compliance

- UX-5150: **↗ 넓게 보기** and `dmuxai.openFullView` open the existing editor `WebviewPanel`. The sidebar and the panel receive one shared `view` payload, including sub-task selection. Covered by `tc_5150_full_view_command_syncs_sidebar_and_panel`.
- UX-5151: The stepper text for a cursor-agent / agy / opencode graph is `✓ 인터뷰·SPEC › ✓ 계획 › ● 구현 · opencode › ○ 테스트 › ○ 리뷰`. Waiting-for-human uses `◐` and `사람 대기`. Clicking implement or test selects that step; plan returns to the main chat. A cancelled run marks the active phase failed. Covered by `tc_5151_phase_stepper_shows_agent_and_status` and `tc_5156_phase_click_selects_step_and_isolates_conversations`.
- UX-5152: Narrow layout uses `◐ 2/5 계획` and starts the sub-task list collapsed. Wide layout starts it expanded. Covered by `tc_5152_narrow_sidebar_compact_phase_badge`.
- FR-5153: The active conversation is the parent. Children are `step-1 구현`, `test-1 테스트`, and `review-1 리뷰` with status glyphs and agent badges. Spec is not a child. A conversation with no graph is a single row. Covered by `tc_5153_conversation_tree_main_and_subtasks` and `tc_5156`.
- FR-5154: Main keeps the planning lines and drops the step directive, logs, and tagged output. A step shows its directive, logs, and changed-files card. A longer log tail keeps the newest line streaming and out of main. A failed step stops streaming. Covered by `tc_5154_scoped_chat_main_versus_step_stream` and `tc_5155_changed_files_slot_and_safe_dom`.
- NFR-5155: `phaseStepper.js`, `conversationTree.js`, and `fullViewPanel.js` contain no `innerHTML`. The webview builds pills, rows, and the card with `createElement` and `textContent`. No MCP tool was added. Covered by `tc_5150` and `tc_5155`.
- Non-goals held: no new MCP tools, no `.github/workflows` change, no `.cursor/mcp.json`, no #517 diff renderer. The changed-files slot prefers `step_changes[stepId]`, then `node.detail.changed_files`.

## Commands and results

| Command | Result |
| --- | --- |
| `node --test editors/vscode/test/*.test.js` | 86 passed, 0 failed |
| `python3 scripts/check-spec.py --all` | 152 specs, 152 pass |
| `python3 scripts/check-tc-links.py` | 1802 defined, 1669 strong, 0 orphan, 0 undefined-test, 0 stale |
| `rustup run stable cargo fmt --check` | exit 0 (rustc 1.100.1) |
| `rustup run stable cargo clippy --locked --all-targets -- -D warnings` | exit 0 |
| `rustup run stable cargo test --locked --lib` | 1179 passed, 0 failed, 1 ignored |
| `rustup run stable cargo test --locked --test editor_cursor` | 70 passed, 0 failed, 1 ignored (`tc_5013` Cursor GUI smoke) |

## Residual risk

- Live Cursor was not exercised: this environment has no Cursor GUI, so the webview was not opened in an editor tab. The host posts one payload to both views, and the stepper, tree, and scope are covered as data.
- After merging `origin/main` at `13f8523`, the per-agent changed-file cards and the summary bar from #520 stay on `changedFiles`. The step slot is `stepChangedFiles`, so selecting a sub-task does not replace the #520 summary.
- TC-5013 stays ignored for the same GUI reason.

## Intentionally untested

- Live Cursor sidebar and editor-tab rendering. Skipped, not passed.

## Rollback

Revert `editors/vscode/lib/phaseStepper.js`, `conversationTree.js`, and `fullViewPanel.js`, the sidebar chrome, the #518 tests, and the #518 spec rows. No database or MCP protocol rollback. `dmuxai.openPanel` still opens the editor tab.
