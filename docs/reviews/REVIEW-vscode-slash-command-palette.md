# REVIEW: VS Code/Cursor slash-command palette and gate routing

Status: complete
Reviewer: DmuxAI
Date: 2026-12-22
Spec: [SPEC-vscode-slash-command-palette.md](../specs/SPEC-vscode-slash-command-palette.md)
Issue: GitHub #536

## Scope compliance

- UX-5300: typing `/` in the extension composer opens a palette from `session.commands`, including `/workflow`. Covered by `tc_5300_palette_lists_session_commands`.
- UX-5301: Up/Down/Enter/Tab/Esc and click selection work. Covered by `tc_5301_palette_keyboard_and_click`.
- UX-5302: palette CSS stays within the composer at 420px and 1280px. Covered by `tc_5302_palette_layout_css`. Live GUI click-through was not run.
- FR-5303: `SLASH_COMMANDS` and `session.commands` include `/workflow`; `/quit` is described as TUI exit. Covered by `tc_5303_slash_commands_include_workflow`.
- INT-5304: extension `POST /api/prompt` sends `humanRequestHeaders` and matching `Origin`. The webview still has no token or `/api/` fetch. Covered by `tc_5304_prompt_sends_human_origin_headers`.
- FR-5305: slash text during interview/plan/SPEC-review gates is sent as a command. Covered by `tc_5305_slash_bypasses_gate_routing` and `tc_5312_host_forwards_slash_during_interview`.
- FR-5306: `/interview cancel` during an open grill is accepted; plain text still 409s. Covered by `tc_5306_dashboard_interview_cancel_during_grill` and `tc_5313_dashboard_plain_text_blocked_during_grill`.
- FR-5307: dashboard `/agent`, `/conversations`, and `/details` leave usage/state lines; TUI `/agent` still opens the picker. Covered by `tc_5307_dashboard_tui_only_slash_feedback`.
- FR-5308: leading space and mixed-case command names run; known slash names stay commands even if a same-named path exists. Covered by `tc_5308_slash_trim_and_case`.
- UX-5309: pending workflow confirm shows Yes/No. Covered by `tc_5309_workflow_confirm_actions`.
- FR-5310: dashboard `/quit` does not set `exit`. Covered by `tc_5310_dashboard_quit_does_not_exit`.
- NFR-5311: palette rendering uses DOM/`textContent`; MCP tools, workflows, and `.cursor/mcp.json` are unchanged. Covered by `tc_5311_palette_dom_and_repo_guards`.
- Non-goals held: TUI `/quit` still exits; grill cards still take plain-text answers; no new MCP tool.

## Commands and results

| Command | Result |
| --- | --- |
| `node --test editors/vscode/test/*.test.js` | 152 passed, 0 failed |
| `python3 scripts/check-spec.py --all` | 160 specs, 160 pass, 0 fail |
| `bash scripts/check-spec.sh docs/specs/SPEC-vscode-slash-command-palette.md` | PASS |
| `python3 scripts/check-tc-links.py` | 1899 defined, 1766 strong, 0 orphan, 0 undefined-test, 0 stale |
| `python3 scripts/check-tc-links.py --base origin/main` | pass before commit (ratchet reports 0 changed TCs until commit) |
| `cargo fmt --check` | exit 0 |
| `cargo clippy --locked --all-targets --all-features -- -D warnings` | exit 0 |
| `cargo test --locked --lib` | 1187 passed, 0 failed, 1 ignored |
| `cargo test --locked --bin dmuxai` | 875 passed, 0 failed, 6 ignored |
| `cargo test --locked --test editor_cursor tc_530` / `tc_531` | 8 passed |

Live Cursor GUI click-through at 420px / 1280px was not run. Layout is covered by CSS assertions. External-provider smoke tests were not run.

## Residual risk

- Palette Enter inserts the command plus a space; a second Enter sends it. That matches insert-or-run from the spec.
- `/plugin` interactive classification still depends on `Origin` plus `Sec-Fetch-Site`. Node fetch can set `Origin`; a future fetch restriction would refuse `/plugin` again.
- Dashboard `/quit` guidance is English, matching other slash usage lines.

## Intentionally untested

- Live Cursor / VS Code GUI click-through and viewport screenshots.
- Authenticated provider smoke tests. This change does not alter provider protocol.

## Rollback

Revert the palette helper, host prompt headers, slash normalization, grill slash pass-through, and dashboard feedback. TUI slash commands and grill cards stay as they were.
