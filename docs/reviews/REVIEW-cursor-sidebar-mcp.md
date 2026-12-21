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

## Follow-up: WSL install script quoting

- FR-5014, FR-5008, TC-5014: the generated WSL install script now uses fixed-string `grep` checks with correctly escaped/quoted patterns. A captured-script regression test runs `sh -n` and executes the full install under `/bin/sh` with a fake `curl` and compact `{"name":"SHA256SUMS"}` JSON. The test failed with `NO_SUMS` before the fix and passes after it.
- No MCP tools, runtime selection, persistence, or provider boundaries changed.

| Command | Result |
| --- | --- |
| `node --test editors/vscode/test/cursor-sidebar.test.js` | 27 passed, 0 failed |
| `python3 scripts/check-spec.py --all` | 148 specs, 148 pass |

## Follow-up: SQA fixes 1-4 review status (2026-12-20)

- Scope: CSP placeholder replacement, sidebar `load_models`, Linux runtime refusal of `/mnt/<drive>`/Windows paths, and dmuxai binary auto-install with absolute-path MCP/launch.
- Review round 1 (uncommitted fixes 1-3, before fix 4): read-only `opencode-pickle` / `opencode/big-pickle`, verdict PASS. Findings were minor/nit only: models appear on the next 1s poll after `load_models`; no test of the `ChatViewProvider` wiring to `maybeLoadModels`; forward-slash UNC `//server/share` is not treated as Windows-mounted.
- Review round 2 (all fixes 1-4): `opencode/seaglass-alpha-free` and `opencode/tidepool-alpha-free` were unavailable (server error); stand-in `cursor` / `grok-4.7-xhigh` failed (invalid API key); `opencode/big-pickle` produced no output for 1200s and was stopped by the idle timeout, and a retry was stopped because opencode use was paused. So round 2 was skipped: fixes 4 and the later asset-name and WSL quoting fixes have no independent model review.
- Checks instead: `node --test editors/vscode/test/cursor-sidebar.test.js` 27 passed; `cargo test --locked --test editor_cursor` 13 passed, 1 ignored; `python3 scripts/check-spec.py --all` 148 specs pass. Live smoke against the real v0.5.2 release installed the musl binary on both the Linux and the WSL install path, and its SHA-256 matched `SHA256SUMS`.

## Follow-up: TC-5014 traceability

CI on `a8f7c83` failed `tc_4563_doc_example` and `tc_1803_tc_links_have_tests_or_allowlist` because `TC-5014` had no Rust test function. `tests/editor_cursor.rs` now has `tc_5014_binary_resolve_and_install`, which runs the `tc_binary_` node cases.

## Follow-up: sidebar UX badges, worktrees, graph bar, action errors

- UX-5015: header keeps `DmuxAI` and connection status, adds aggregated `awaiting_approval` / `running` pills, and `Dashboard ↗` runs `dmuxai.openDashboard`. Covered by `tc_5015_header_summary_badges`.
- UX-5016: `WORKTREES & CONVERSATIONS` groups `session.conversations` under the current worktree and other `session.workspaces` groups. Collapsed rows keep status badges. Switch/new use `load_conversation`, `prepare_open_conversation`, `new_conversation`, and `POST /api/workspace/switch`. Covered by `tc_5016_worktree_conversation_sections`.
- UX-5017: one-line graph bar shows phase and step progress, hides when `graph` is null, and `상세 보기 ↗` opens the dashboard. Covered by `tc_5017_mini_graph_status_bar`.
- UX-5018: action errors such as `Edit needs feedback.` survive successful `/api/state` polls and clear on the next user action, dismiss, or 9s timeout. Covered by `tc_5018_action_error_persists_across_poll`.
- Non-goals held: no new MCP tools, no `.cursor/mcp.json` commit, Linux/WSL path refusal, CSP replacement, `load_models`, and binary auto-install remain.

| Command | Result |
| --- | --- |
| `node --test editors/vscode/test/cursor-sidebar.test.js` | 31 passed, 0 failed |
| `cargo test --locked --test editor_cursor` | 18 passed, 0 failed, 1 ignored |
| `python3 scripts/check-spec.py --all` | 148 specs, 148 pass |
| `python3 scripts/check-tc-links.py` | 1714 defined, 0 orphan, 0 undefined-test, 0 stale |
| `cargo fmt --check` | exit 0 |
| `cargo clippy --locked --all-targets --all-features -- -D warnings` | failed on pre-existing lints in `src/term/serial.rs`, `src/agent_api.rs`, `src/fanout_worktree.rs`, `src/graph/spec_review.rs`, `src/plugins/manifest.rs`, and `src/plugins/mod.rs`. This change does not edit those files. |
| `cargo test --locked --all-targets` | lib tests 1165 passed. `--bin dmuxai` failed 8 pre-existing TUI/slash tests because this VM mounts the workspace under `/agent`, so `/agent ...` is treated as a path. `editor_cursor` still passed. |

## Follow-up: split Worktrees/Chat views and narrow-sidebar fixes

- UX-5019: `dmuxai.worktrees` and `dmuxai.chat` share one session controller. Worktrees clicks update Chat. Covered by `tc_5019_split_worktrees_and_chat_views`.
- UX-5020: dismiss or an empty error hides the whole banner, including `×`. Covered by `tc_5020_error_banner_hidden_when_empty`.
- UX-5021: inactive `available: false` worktrees are omitted; the current worktree stays listed as `missing` if needed. Covered by `tc_5021_hide_unavailable_worktrees`.
- UX-5022: Worktrees header is `Worktrees (N)` / `+ New` on one line; the graph bar truncates and uses `상세 ↗`. Covered by `tc_5022_compact_narrow_sidebar_layout`.
- Non-goals held: no new MCP tools, no `.cursor/mcp.json` commit, Linux/WSL rules remain.

| Command | Result |
| --- | --- |
| `node --test editors/vscode/test/cursor-sidebar.test.js` | 35 passed, 0 failed |
| `cargo test --locked --test editor_cursor` | 22 passed, 0 failed, 1 ignored |
| `python3 scripts/check-spec.py --all` | 148 specs, 148 pass |
| `python3 scripts/check-tc-links.py` | 1718 defined, 0 orphan, 0 undefined-test, 0 stale |
| `cargo fmt --check` | exit 0 |

## Follow-up: unified two-column layout and editor panel

- UX-5019: one `dmuxai.chat` view contains the worktrees rail and chat column. Covered by `tc_5019_unified_worktrees_and_chat_layout`.
- UX-5023: width 480px and above shows the rail and chat side by side with a collapse toggle. Covered by `tc_5023_wide_two_column_layout`.
- UX-5024: below 480px chat stays full height and the rail opens as a drawer. Covered by `tc_5024_narrow_worktree_drawer`.
- UX-5025: `DmuxAI: Open Panel` opens or reveals the same unified UI in an editor tab. Covered by `tc_5025_open_editor_panel`.
- Non-goals held: no new MCP tools, no `.cursor/mcp.json` commit, Linux/WSL rules remain.

| Command | Result |
| --- | --- |
| `node --test editors/vscode/test/cursor-sidebar.test.js` | 38 passed, 0 failed |
| `cargo test --locked --test editor_cursor` | 25 passed, 0 failed, 1 ignored |
| `python3 scripts/check-spec.py --all` | 148 specs, 148 pass |
| `python3 scripts/check-tc-links.py` | 1721 defined, 0 orphan, 0 undefined-test, 0 stale |
| `cargo fmt --check` | exit 0 |

## Follow-up: clickable file paths in chat and Plan text

- UX-5026: chat messages and Plan/approval text render file paths such as `plan.md`, `docs/plan.md`, `src/main.rs:42`, and backtick-wrapped paths as clickable links. URLs, `v0.5.2`, and `1.2.3` stay ordinary text. Covered by `tc_5026_file_link_tokenization`.
- UX-5027: clicking a link posts `openFile`, resolves against the active worktree root, opens the file in the editor, and shows missing-file or traversal errors on the action banner. Covered by `tc_5027_open_file_path_resolution`.
- Non-goals held: no new MCP tools, no `.cursor/mcp.json` commit, Linux/WSL rules remain.

| Command | Result |
| --- | --- |
| `node --test editors/vscode/test/cursor-sidebar.test.js` | 40 passed, 0 failed |
| `cargo test --locked --test editor_cursor` | 27 passed, 0 failed, 1 ignored |
| `python3 scripts/check-spec.py --all` | 148 specs, 148 pass |
| `python3 scripts/check-tc-links.py` | 1723 defined, 0 orphan, 0 undefined-test, 0 stale |
| `cargo fmt --check` | exit 0 |

## Follow-up: spec review, grill interview, and runner error hang

- UX-5028: `awaiting_spec_review` shows spec path links and Approve / Edit / Reject. Empty Edit shows `Edit needs feedback.` Covered by `tc_5028_sidebar_spec_review_gate`.
- UX-5029: `awaiting_interview` shows the question summary, `yes`, Send, Confirm, and Cancel. Composer Send answers the interview. Covered by `tc_5029_sidebar_interview_gate`.
- FR-5030: JSON error events, fatal stderr, and non-zero exits fail the turn immediately and surface the root-cause message. Covered by `tc_5030_runner_error_fails_immediately` and `tc_5030_sidebar_runner_error_banner`.
- Non-goals held: no new MCP tools, no `.cursor/mcp.json` commit.

| Command | Result |
| --- | --- |
| `node --test editors/vscode/test/cursor-sidebar.test.js` | 43 passed, 0 failed |
| `cargo test --locked --test editor_cursor` | 30 passed, 0 failed, 1 ignored |
| `cargo test --locked --bin dmuxai tc_5030_runner_error_fails_immediately` | 1 passed, 0 failed |
| `cargo test --locked --bin dmuxai agent::custom::tests` | 50 passed, 0 failed, 1 ignored |
| `python3 scripts/check-spec.py --all` | 148 specs, 148 pass |
| `python3 scripts/check-tc-links.py` | 1726 defined, 0 orphan, 0 undefined-test, 0 stale |
| `cargo fmt --check` | exit 0 |

## Follow-up: plan Edit reconcile, grill runner errors, interview Cancel

- FR-5031: plan Edit copies cross-task step dependencies onto task `depends_on` and revalidates before saving. An unrecoverable edit keeps the previous revision. Covered by `tc_5031_plan_edit_reconciles_task_depends_on` and `tc_5031_plan_edit_approve_after_cross_task_dep`.
- FR-5032: a grill interview runner error leaves `turn_running` and surfaces the message. Covered by `tc_5032_grill_runner_error_fails_immediately`.
- FR-5033: dashboard interview Cancel sets `graph.phase` to `cancelled` and clears `run_active`. Covered by `tc_5033_interview_cancel_clears_graph_phase`.
- Non-goals held: no new MCP tools, no `.cursor/mcp.json` commit.

| Command | Result |
| --- | --- |
| `node --test editors/vscode/test/cursor-sidebar.test.js` | 43 passed, 0 failed |
| `cargo test --locked --test editor_cursor` | 30 passed, 0 failed, 1 ignored |
| `cargo test --locked --lib tc_5031_plan_edit_reconciles_task_depends_on` | 1 passed, 0 failed |
| `cargo test --locked --bin dmuxai tc_5031_plan_edit_approve_after_cross_task_dep` | 1 passed, 0 failed |
| `cargo test --locked --bin dmuxai tc_5032_grill_runner_error_fails_immediately` | 1 passed, 0 failed |
| `cargo test --locked --bin dmuxai tc_5033_interview_cancel_clears_graph_phase` | 1 passed, 0 failed |
| `cargo test --locked --bin dmuxai agent::custom::tests` | 50 passed, 0 failed, 1 ignored |
| `python3 scripts/check-spec.py --all` | 148 specs, 148 pass |
| `python3 scripts/check-tc-links.py` | 1729 defined, 0 orphan, 0 undefined-test, 0 stale |
| `cargo fmt --check` | exit 0 |

## Residual risk

- TC-5013 is ignored: this environment has no Cursor GUI, and WSL still needs a reboot before a local Windows Cursor session can start DmuxAI.
- Live Cursor chat using the written `.cursor/mcp.json` was not clicked in the Cursor app. The stdio handshake Cursor uses was tested against the real binary.
- Windows Cursor must open a WSL filesystem workspace. A Windows-drive folder is refused.

## Rollback

Remove `editors/vscode` and the Cursor MCP docs. No database or MCP protocol rollback.
