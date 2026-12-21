# PLAN: WSL sidebar onboarding

Status: implemented, pending Cursor GUI smoke
Spec: [SPEC-cursor-sidebar-mcp.md](../specs/SPEC-cursor-sidebar-mcp.md)
Issue: GitHub #505

## Smallest change

Keep the Cursor extension as a dashboard client. Fix Windows `wsl.exe` decoding,
stop hardcoding the `Ubuntu` distro, add sidebar install/onboarding controls, and
allow Windows-drive workspaces through `/mnt/<drive>` mapping.

## Order

1. Spec, plan, and tasks for NFR-5070 through FR-5076.
2. Shared `wsl.exe` decode/exec helpers and distro resolution.
3. Binary install, runtime command, discovery reads, and MCP registration use the
   same resolved distro and decoder.
4. Sidebar onboarding UI: distro dropdown, install button, progress, reconnect.
5. Windows-drive `/mnt/<drive>` mapping with a non-blocking notice.
6. Node tests, Rust `editor_cursor` wrappers, README, CHANGELOG, review.

## Risks

- `wsl.exe` output encoding varies by Windows build and `WSL_UTF8`. Decode from
  raw buffers and keep a UTF-8 fallback.
- Distro detection must stay consistent across install, spawn, and MCP config.
- Linux runtime must keep refusing `/mnt/<drive>` workspaces.

## Rollback

Revert `editors/vscode` WSL helpers, sidebar onboarding markup, and the #505 spec
rows. No database or MCP protocol rollback.
