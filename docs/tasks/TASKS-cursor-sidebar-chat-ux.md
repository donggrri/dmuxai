# TASKS: Cursor sidebar chat UX and sticky scroll

Spec: [SPEC-cursor-sidebar-mcp.md](../specs/SPEC-cursor-sidebar-mcp.md)
Plan: [PLAN-cursor-sidebar-chat-ux.md](../plans/PLAN-cursor-sidebar-chat-ux.md)

## Part A (Code)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Distinct User card, Agent badge/body, and System compact rows | UX-5110, NFR-5115 | `node --test editors/vscode/test/*.test.js` (`tc_5110_sidebar_message_role_styling`) |
| [x] | Idle polls keep `scrollTop` and skip unchanged transcript rebuilds | UX-5111 | `node --test editors/vscode/test/*.test.js` (`tc_5111_idle_poll_preserves_scroll_top`) |
| [x] | Pause auto-scroll when scrolled up; show `↓ 최신으로`; resume at bottom | UX-5112, UX-5113 | `node --test editors/vscode/test/*.test.js` (`tc_5112_streaming_pause_and_jump_latest`) |
| [x] | Composer send scrolls to bottom and resumes auto-scroll | UX-5114 | `node --test editors/vscode/test/*.test.js` (`tc_5113_send_resumes_stick_to_bottom`) |
| [x] | Transcript rows never assign untrusted text through `innerHTML` | NFR-5115, UX-5110 | `node --test editors/vscode/test/*.test.js` (`tc_5114_transcript_avoids_untrusted_innerhtml`) |
| [x] | Ignore synthetic scroll events during transcript redraw and programmatic `scrollTop` updates | UX-5112 | `node --test editors/vscode/test/*.test.js` (`tc_5115_programmatic_scroll_guard_keeps_stick`) |

## Part B (Docs)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Spec, README, CHANGELOG, review, TC links | UX-5110, UX-5111, UX-5112, UX-5113, UX-5114, NFR-5115 | `python3 scripts/check-spec.py docs/specs/SPEC-cursor-sidebar-mcp.md` |
