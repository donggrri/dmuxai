# REVIEW: Cursor sidebar chat UX and sticky scroll

Status: pass with residual manual smoke
Reviewer: DmuxAI
Date: 2026-12-21
Issue: GitHub #513

## Scope compliance

- UX-5110: user rows are rounded `--vscode-*` cards, agent rows have an
  `agent-badge` header, and system/activity rows use compact muted styling.
  Covered by `tc_5110_sidebar_message_role_styling`.
- UX-5111: unchanged transcript fingerprints skip DOM rebuilds and idle polls
  keep `scrollTop`. Covered by `tc_5111_idle_poll_preserves_scroll_top`.
- UX-5112, UX-5113: auto-scroll follows only within 48px of the bottom; paused
  streams show `↓ 최신으로`; clicking the button or returning to the bottom
  resumes stick-to-bottom. Synthetic scroll events during redraw are ignored.
  Covered by `tc_5112_streaming_pause_and_jump_latest` and
  `tc_5115_programmatic_scroll_guard_keeps_stick`.
- UX-5114: composer send resumes stick-to-bottom. Covered by
  `tc_5113_send_resumes_stick_to_bottom`.
- NFR-5115: transcript helpers do not assign message text through `innerHTML`.
  Covered by `tc_5114_transcript_avoids_untrusted_innerhtml`.
- Non-goals held: no new MCP tools, no dashboard protocol change, no workflow
  edits, IDs stay in `5110..5119`.

## Commands and results

| Command | Result |
| --- | --- |
| `node --test editors/vscode/test/*.test.js` | 61 passed, 0 failed |
| `python3 scripts/check-spec.py --all` | 151 specs, 151 pass |
| `python3 scripts/check-tc-links.py` | 1767 defined, 0 orphan, 0 undefined-test, 0 stale |
| `bash scripts/check-spec.sh docs/specs/SPEC-cursor-sidebar-mcp.md` | PASS |
| `cargo fmt --check` | exit 0 |
| `cargo test --locked --test editor_cursor` | 48 passed, 0 failed, 1 ignored (`tc_5013` Cursor GUI smoke) |
| `cargo clippy --locked --all-targets --all-features -- -D warnings` | Failed on pre-existing lints in `src/term/serial.rs`, `src/agent_api.rs`, `src/fanout_worktree.rs`, `src/graph/spec_review.rs`, and `src/plugins/*`. This change does not edit those files. |

## Residual risk

- Cursor GUI is not installed on this VM, so light/dark theme appearance and
  live poll scrolling were not clicked in the editor. Deterministic helper and
  markup tests cover the contracts.
- Worktree list rendering still clears its container with `innerHTML = ''`.
  Transcript message text does not.

## Rollback

Revert the sidebar chat markup, CSS, scroll helpers, and IDs `5110..5119`. No
database or MCP protocol rollback.
