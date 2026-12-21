# TASKS: WSL sidebar onboarding

Spec: [SPEC-cursor-sidebar-mcp.md](../specs/SPEC-cursor-sidebar-mcp.md)
Plan: [PLAN-wsl-sidebar-onboarding.md](../plans/PLAN-wsl-sidebar-onboarding.md)

## Part A (Code)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Decode `wsl.exe` buffers as UTF-16LE or UTF-8 and strip NUL/BOM | NFR-5070 | `node --test editors/vscode/test/*.test.js` (`tc_5070_wsl_utf16le_decode`) |
| [x] | Auto-detect WSL distro from workspace URI/UNC or `wsl.exe -l -q` | FR-5071 | `node --test editors/vscode/test/*.test.js` (`tc_5071_wsl_distro_autodetect`) |
| [x] | Sidebar distro dropdown persists `dmuxai.wslDistro` | UX-5072 | `node --test editors/vscode/test/*.test.js` (`tc_5072_wsl_distro_dropdown_persists`) |
| [x] | Readable no-distro / missing WSL guidance with `wsl --install` | UX-5073 | `node --test editors/vscode/test/*.test.js` (`tc_5075_wsl_missing_distro_guidance`) |
| [x] | **Install dmuxai in WSL** button, verified install, reconnect | UX-5074, FR-5075 | `node --test editors/vscode/test/*.test.js` (`tc_5073_wsl_install_button_reconnects`) |
| [x] | Map Windows-drive folders to `/mnt/<drive>` with a non-blocking notice | FR-5076, FR-5008 | `node --test editors/vscode/test/*.test.js` (`tc_5074_windows_drive_maps_to_mnt`) |

## Part B (Docs)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Spec, README, CHANGELOG, review | NFR-5070, FR-5071, UX-5072, UX-5073, UX-5074, FR-5075, FR-5076 | `python3 scripts/check-spec.py docs/specs/SPEC-cursor-sidebar-mcp.md` |
