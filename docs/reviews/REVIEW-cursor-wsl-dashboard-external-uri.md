# REVIEW: WSL dashboard external URI

Status: complete
Reviewer: DmuxAI
Date: 2026-12-21
Spec: [SPEC-cursor-sidebar-mcp.md](../specs/SPEC-cursor-sidebar-mcp.md)
Issue: GitHub #512

## Scope compliance

- UX-5100: **Dashboard ↗**, graph **상세 ↗**, and `dmuxai.openDashboard` parse the attached dashboard URL, await `asExternalUri`, then call `openExternal` with the mapped URI. Covered by `tc_5100_open_dashboard_uses_as_external_uri` and `tc_5103_dashboard_open_paths_use_external_uri`.
- UX-5101: if `asExternalUri` throws or rejects, the helper opens the original parsed URI. If that open also fails, the user sees `Could not open the DmuxAI dashboard at <url>. …`. The command handler catches remaining errors so the rejection is not unhandled. Covered by `tc_5101_open_dashboard_as_external_uri_fallback`.
- FR-5102: a missing dashboard URL still shows `No live DmuxAI dashboard is attached.` and does not call mapping or `openExternal`. Covered by `tc_5102_open_dashboard_requires_attached_url`.
- NFR-5103: MCP tools, dashboard HTTP, and persistence are unchanged. Tests inject the editor URI APIs. Covered by `tc_5100` and `tc_5103`.
- Non-goals held: no new MCP tools, no `.github/workflows` change, no `.cursor/mcp.json` commit, no native Windows runtime.

## Commands and results

| Command | Result |
| --- | --- |
| `node --test editors/vscode/test/*.test.js` | 53 passed, 0 failed |
| `python3 scripts/check-spec.py --all` | 151 specs, 151 pass |
| `python3 scripts/check-tc-links.py` | 1759 defined, 0 orphan, 0 undefined-test, 0 stale |
| `bash scripts/check-spec.sh docs/specs/SPEC-cursor-sidebar-mcp.md` | PASS |
| `cargo fmt --check` | exit 0 (`rustup run stable`, rustc 1.100.1) |
| `cargo test --locked --test editor_cursor` | 40 passed, 0 failed, 1 ignored (`tc_5013` Cursor GUI smoke) |

## Residual risk

- Live Windows Cursor WSL browser open was not exercised: this environment has no Cursor GUI or Windows host browser. Mapping order and fallback are covered with injected editor APIs.
- TC-5013 stays ignored for the same GUI reason.
- If `asExternalUri` fails on a remote host and the original loopback URL also cannot open, the user sees the readable error rather than a silent failure.

## Intentionally untested

- Live WSL port-forward smoke in Windows Cursor. Skipped, not passed.

## Rollback

Revert `editors/vscode/lib/openDashboard.js`, the `dmuxai.openDashboard` command wiring, the #512 tests, and the #512 spec rows. No database or MCP protocol rollback.
