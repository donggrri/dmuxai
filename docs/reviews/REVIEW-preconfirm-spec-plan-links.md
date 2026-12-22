# REVIEW: Pre-confirm SPEC/PLAN paths are not broken file links

Status: complete
Reviewer: DmuxAI
Date: 2026-12-22
Spec: [SPEC-preconfirm-spec-plan-links.md](../specs/SPEC-preconfirm-spec-plan-links.md)
Issue: GitHub #525

## Scope compliance

- UX-5210: the confirmation card still names the planned SPEC and PLAN paths and marks each one `(created after Confirm)` in English or `(확정 후 생성)` in Korean. Covered by `tc_5210_confirmation_card_marks_planned_paths_pending`.
- UX-5211: an uncreated planned SPEC/PLAN path on the pre-confirm card is not a clickable link, including a backtick-wrapped path. Covered by `tc_5211_preconfirm_uncreated_paths_are_not_links`.
- UX-5212: after the files exist, the confirmation-card paths and `Wrote docs/specs/…` / PLAN / TASKS paths tokenize as links and `resolveOpenFile` opens them. Covered by `tc_5212_written_spec_plan_paths_open`.
- UX-5213: opening a missing planned workflow document returns `This file is created after you confirm the interview: <path>`. A missing `missing.md` still returns `File not found: missing.md`. Covered by `tc_5213_missing_planned_path_friendly_notice`.
- UX-5214: existing `docs/plan.md` and `src/main.rs` links still tokenize and open. Covered by `tc_5214_existing_workspace_file_links_unchanged`.
- NFR-5215: `sidebar.js` is unchanged, rendering stays on DOM APIs, and no MCP tool was added. Covered by `tc_5215_sidebar_dom_and_mcp_unchanged`.
- UX-5216: `pickOpenRoot` and `resolveOpenFile` treat `/mnt/<drive>/…`, `<DRIVE>:\…`, `\\wsl.localhost\<distro>\…`, and `\\wsl$\<distro>\…` as the same root when they name the same folder, then open a written SPEC/PLAN file. Covered by `tc_5216_mnt_drive_windows_path_resolution`, `tc_5217_wsl_unc_path_resolution`, and `tc_5218_written_docs_open_across_wsl_windows_roots`.
- Non-goals held: interview confirm/write state machines are unchanged; no `.github/workflows/*` or `.cursor/mcp.json` change. After merging `origin/main`, the #524 unified `#input` composer and deduplicated `SYSTEM` interview message remain, and this change still does not edit `sidebar.js`.

## Commands and results

| Command | Result |
| --- | --- |
| `node --test editors/vscode/test/*.test.js` | 108 passed, 0 failed |
| `python3 scripts/check-spec.py --all` | 155 specs, 155 pass, 0 fail |
| `bash scripts/check-spec.sh docs/specs/SPEC-preconfirm-spec-plan-links.md` | PASS |
| `python3 scripts/check-tc-links.py` | 1832 defined, 1699 strong, 0 orphan, 0 undefined-test, 0 stale |
| `cargo fmt --check` | exit 0 |
| `cargo clippy --locked --all-targets --all-features -- -D warnings` | exit 0 |
| `cargo test --locked --lib` | 1182 passed, 0 failed, 1 ignored |
| `cargo test --locked --test editor_cursor` | 90 passed, 0 failed, 1 ignored (`tc_5013` Cursor GUI smoke) |
| `cargo test --locked --test headless_interview` | 9 passed, 0 failed |

Live Cursor GUI click-through was not run. Conversion tests inject host `fs` visibility and run on Linux CI.

## Residual risk

- A Windows host with neither the Linux path nor a convertible drive/UNC form still cannot open the file; the existing missing-file notice remains.
- Agent Markdown in the webview retokenizes without a host existence check. A leftover click on an uncreated planned path still gets the UX-5213 notice instead of `File not found`.
- Distro-less `/home/…` roots convert to UNC only when another path already names the distro.

## Intentionally untested

- Live Windows Cursor + WSL `dmuxai` click-through. The conversion helpers and injected-host tests cover the path mapping without a Windows runner.
- External provider smoke tests. This change does not alter provider protocol.

## Rollback

Revert the confirmation-card pending markers, `fileLinks.js` planned-path and WSL/Windows conversion helpers, `sidebarSession.js` existence wiring, and the 5210 tests. UX-5026 / UX-5027 stay as they were.
