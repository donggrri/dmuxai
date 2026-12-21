# REVIEW: WSL sidebar onboarding

Status: complete
Reviewer: DmuxAI
Date: 2026-12-21
Spec: [SPEC-cursor-sidebar-mcp.md](../specs/SPEC-cursor-sidebar-mcp.md)
Issue: GitHub #505
PR: #506

## Scope compliance

- NFR-5070: `wsl.exe` output is captured as a buffer, `WSL_UTF8=1` is set, and UTF-16LE BOM / NUL heuristics decode ASCII-heavy service errors. BOM-less pure-Korean UTF-16LE falls back after strict UTF-8 fails. Valid UTF-8 Korean, English, and emoji stay UTF-8. Covered by `tc_5070_wsl_utf16le_decode`.
- FR-5071: empty `dmuxai.wslDistro` infers the distro from WSL workspace URI/UNC, otherwise from `wsl.exe -l -q`. Explicit setting wins. Binary resolve, spawn, discovery, and MCP registration share the resolved distro. Covered by `tc_5071_wsl_distro_autodetect`.
- UX-5072: multiple distros show a sidebar dropdown that writes `dmuxai.wslDistro`. Covered by `tc_5072_wsl_distro_dropdown_persists`.
- UX-5073: missing WSL or an empty distro list shows readable `wsl --install` guidance. Covered by `tc_5075_wsl_missing_distro_guidance`.
- UX-5074 / FR-5075: missing binary, disabled auto-install, or failed auto-install shows **Install dmuxai in WSL**. The click runs the verified download asynchronously and reconnects. An explicit missing `dmuxai.binary` path hides the button. Covered by `tc_5073_wsl_install_button_reconnects`.
- FR-5076 / FR-5008: WSL maps `C:\...` to `/mnt/c/...` and shows a non-blocking performance notice. Linux runtime still refuses `/mnt/c`. Covered by `tc_5074_windows_drive_maps_to_mnt` and `tc_5008_windows_defaults_to_wsl`.
- Non-goals held: no new MCP tools, no native Windows runtime, no `.github/workflows` change.

## Commands and results

| Command | Result |
| --- | --- |
| `node --test editors/vscode/test/*.test.js` | 49 passed, 0 failed |
| `python3 scripts/check-spec.py --all` | 151 specs, 151 pass |
| `python3 scripts/check-tc-links.py` | 1755 defined, 0 orphan, 0 undefined-test, 0 stale |
| `cargo fmt --check` | exit 0 (`rustup run 1.89.0`) |
| `cargo test --locked --test editor_cursor` | 36 passed, 0 failed, 1 ignored |

## Residual risk

- TC-5013 stays ignored: this environment has no Cursor GUI or live Windows WSL session.
- Live `wsl.exe` UTF-16LE output was not captured on a Korean Windows host. Decoding is covered with BOM, alternating-NUL, BOM-less pure-Korean, Korean, and English fixtures.
- `/mnt/<drive>` I/O remains slower than the native WSL filesystem; the notice is informational.
- Startup binary resolution still uses the synchronous WSL helper. The install button path is asynchronous.

## Rollback

Revert the `editors/vscode` WSL helpers, sidebar onboarding markup, and the #505 spec rows. No database or MCP protocol rollback.
