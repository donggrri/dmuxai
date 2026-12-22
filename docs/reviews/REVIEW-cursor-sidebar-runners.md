# REVIEW: Cursor sidebar Runners panel

Status: complete
Reviewer: DmuxAI
Date: 2026-12-22
Spec: [SPEC-cursor-sidebar-runners.md](../specs/SPEC-cursor-sidebar-runners.md)
Issue: GitHub #531

## Scope compliance

- UX-5240: sidebar and full view share `sidebar.html`, which now has a `Runners` button in `header.top` beside `Dashboard ↗`. Covered by `tc_5240_header_runners_button`.
- UX-5241: the panel closes with **닫기** and `Esc`. Covered by `tc_5241_close_button_and_escape`.
- FR-5242: opening the panel loads `GET /api/runners/status` and renders label/id, installed, auth, version, enabled, plus hint/error/sandbox_warning. Covered by `tc_5242_status_rows_render`.
- FR-5243: **다시 확인** calls `GET /api/runners/status?refresh=1` and shows a loading state. Covered by `tc_5243_refresh_uses_refresh_query`.
- FR-5244: the enable switch posts `{ runner, enabled }`, disables while in flight, replaces the row on success, and rolls back on failure. Covered by `tc_5244_toggle_success_and_rollback`.
- FR-5245: a successful toggle re-reads `/api/state`, updates Agent options, and shows a notice when the selected runner was disabled. Covered by `tc_5245_toggle_refreshes_agent_model_dropdowns`.
- UX-5246: panel CSS keeps `max-width: 100%`, hides horizontal overflow, and wraps long text. Covered by `tc_5246_panel_layout_css`. Live 420px / 1280px browser layout was not clicked in Cursor GUI.
- INT-5247: runner HTTP stays in the extension host; POST uses `humanRequestHeaders`; the webview has no `fetch(` or `/api/`. Covered by `tc_5247_host_routes_runner_api`.
- NFR-5248: runner strings render with `textContent`; no new `innerHTML` / `insertAdjacentHTML`. Covered by `tc_5248_xss_safe_dom_rendering`.
- NFR-5249: webview rows omit `account` and `path`; token-like hint/error text is redacted. Covered by `tc_5249_omits_secrets_and_paths`.
- NFR-5250: no new MCP tool; workflows and `.cursor/mcp.json` unchanged. Covered by `tc_5250_mcp_and_workflows_unchanged`.
- FR-5251: after a successful enable write, `--web` reloads `[runners.<id>] enabled` so `/api/state` updates `allowed`. Covered by `tc_5251_reload_runner_enabled_updates_session_allowed`.
- Non-goals held: dashboard Settings tabs, runner install/login automation, and dashboard removal are unchanged.

Current `main` also needed small compile/test repairs so the required gates can run: `TaskSettings.workflow_enabled` in conversation tests, schema version 5 assertions, clippy `trim_end_matches` arrays, and workflow comments that reused allowlisted TC-001..007.

Inherited CI repairs on this branch:

- Unit-test harnesses enable `workflow_enabled` so graph/plan tests keep the pre-opt-in path. `workflow_opt_in_tests` turn the flag back off.
- `SPEC-supervisor-session-cards.md` IDs moved from `3900..3910` to `5260..5270` so they no longer collide with SPEC-grill-interview. Draft traceability tests live in `tests/supervisor_session_cards.rs`.
- `poll_grill` applies a dashboard cancel even when `updated_ms` does not increase, and interview saves bump mtime so the poll can see the rewrite (FR-5033).

## Commands and results

| Command | Result |
| --- | --- |
| `node --test editors/vscode/test/*.test.js` | 124 passed, 0 failed |
| `python3 scripts/check-spec.py --all` | 158 specs, 158 pass, 0 fail |
| `bash scripts/check-spec.sh docs/specs/SPEC-cursor-sidebar-runners.md` | PASS |
| `python3 scripts/check-tc-links.py` | 1865 defined, 1732 strong, 0 orphan, 0 undefined-test, 0 stale |
| `python3 scripts/check-tc-links.py --base origin/main` | pass; 23 changed TCs checked |
| `cargo fmt --check` | exit 0 |
| `cargo clippy --locked --all-targets --all-features -- -D warnings` | exit 0 |
| `cargo test --locked --all-targets --no-fail-fast` | all targets except `--bin dmuxai` passed; bin: 860 passed, 8 failed only because this VM has `/agent` as a real directory, so `/agent` is classified as a path. The same 8 tests passed in a chroot without `/agent` (868 passed). |
| `cargo test --locked --lib` | passed on the native VM |
| `cargo test --locked --bin dmuxai tc_5251_reload_runner_enabled_updates_session_allowed` | 1 passed |
| `cargo test --locked --test editor_cursor` | passed on the native VM |
| `cargo test --locked --test conversation` | passed on the native VM |

Live Cursor GUI click-through at 420px / 1280px was not run. Layout is covered by CSS assertions. External-provider smoke tests were not run.

## Residual risk

- `dmuxai serve` has no App command channel, so `/api/state` session `allowed` may stay stale until restart; the Runners panel still reads `GET /api/runners/status`.
- Probe refresh can take several seconds; the panel shows **확인 중…** during that wait.
- Disabled runners stay in the Agent dropdown as disabled options, matching the dashboard picker.

## Intentionally untested

- Live Cursor / VS Code GUI click-through and viewport screenshots.
- Authenticated provider smoke tests. This change does not alter provider protocol.

## Rollback

Revert the Runners button, panel helper, host handlers, and `ReloadRunnerSettings`. Shipped dashboard runner APIs stay as they are.
