# REVIEW: Cursor sidebar chat and MCP bridge

Status: pass with residual manual smoke
Reviewer: DmuxAI
Date: 2026-12-20
Commit under review: `8a74ac4` plus the rustfmt follow-up on `cursor/cursor-sidebar-mcp-c6e4`

## Scope compliance

- FR-5000, UX-5009: `editors/vscode/package.json` contributes view `dmuxai.chat` and settings. Covered by `tc_5000_manifest_and_sidebar_markup` and `tc_5009_settings_defaults`.
- FR-5001, FR-5002: attach reuses a live dashboard or starts one. Covered by `tc_5001_attaches_to_live_dashboard` and `tc_5002_starts_dashboard_when_missing`.
- FR-5003, FR-5004, FR-5005: prompt, transcript, pickers, cancel, new conversation, and human plan decision. Covered by `tc_5003_prompt_and_transcript`, `tc_5004_session_commands_and_busy`, and `tc_5005_plan_decision_from_sidebar`.
- INT-5006, FR-5008, BR-5010, NFR-5011: Cursor MCP config merge, WSL runtime, no invented approve tool, host-only dashboard headers. Covered by `tc_5006_cursor_mcp_config_merge`, `tc_5008_windows_defaults_to_wsl`, `tc_5010_mcp_config_does_not_add_approve_tool`, and `tc_5011_host_sends_client_and_token`.
- INT-5007, NFR-5012: real `dmuxai mcp` handshake and unchanged tool list. Covered by `tc_5007_mcp_stdio_handshake_for_cursor` and `tc_5012_mcp_tool_list_unchanged`.
- Non-goals held: no new MCP tools, no native Windows runtime, no dashboard panel rebuild, no MCP plan approval.

## Commands and results

| Command | Result |
| --- | --- |
| `python3 scripts/check-spec.py docs/specs/SPEC-cursor-sidebar-mcp.md` | PASS |
| `python3 scripts/check-spec.py --all` | 148 specs, 148 pass |
| `python3 scripts/check-tc-links.py` | 1709 defined, 0 orphan, 0 undefined-test, 0 stale |
| `node --test editors/vscode/test/cursor-sidebar.test.js` | 13 passed, 0 failed |
| `cargo test --locked --test editor_cursor -- --nocapture` | 13 passed, 0 failed, 1 ignored. `tc_5007_mcp_stdio_handshake_for_cursor` ok against the real `dmuxai mcp` binary |
| `cargo clippy --locked --all-targets --all-features -- -D warnings` | exit 0 |

`cargo fmt --check` on the Linux verifier initially failed on import order in `tests/editor_cursor.rs`. That file was updated to the rustfmt 1.11 layout.

The Linux verifier's full `cargo test --locked --all-targets --no-fail-fast` failed 8 pre-existing `--bin dmuxai` TUI/slash tests because that VM mounts the workspace at `/agent`, so `/agent ...` is treated as a path. Those files are unchanged. `editor_cursor` still passed in that run.

## Residual risk

- TC-5013 is ignored: this environment has no Cursor GUI, and WSL still needs a reboot before a local Windows Cursor session can start DmuxAI.
- Live Cursor chat using the written `.cursor/mcp.json` was not clicked in the Cursor app. The stdio handshake Cursor uses was tested against the real binary.
- Windows Cursor must open a WSL filesystem workspace. A Windows-drive folder is refused.

## Rollback

Remove `editors/vscode` and the Cursor MCP docs. No database or MCP protocol rollback.
