# PLAN: Cursor sidebar chat and MCP bridge

Status: implemented, pending Cursor GUI smoke
Spec: [SPEC-cursor-sidebar-mcp.md](../specs/SPEC-cursor-sidebar-mcp.md)
Approved: owner request 2026-12-20, Cursor first.

## Smallest change

Keep DmuxAI core, dashboard HTTP, and `dmuxai mcp` as they are. Add an editor
extension that is only a client.

## Order

1. Spec artifacts and the spec gate.
2. `editors/vscode` runtime, session client, MCP config writer, sidebar UI.
3. Binary resolver/auto-installer (Linux PATH/common/install-dir + WSL in-distro resolution/install, SHA-256 verified, absolute path) with injectable deps.
4. Node tests with a fake dashboard, fake MCP stdio server, and mocked binary install flows.
5. Rust integration test that starts the real `dmuxai mcp` binary.
6. README / spec / plan / review updates.
7. Review and gates.
8. Follow-up: correct generated WSL sh quoting for compact GitHub release JSON
   and add a POSIX `sh` execution test.
9. Follow-up: header summary badges, collapsible worktree conversation
   sections, a one-line graph status bar, and action-error persistence across
   the one-second poll. Pure helpers stay in `editors/vscode/lib/`.
10. Follow-up: split `dmuxai.worktrees` and `dmuxai.chat`, share one session
    controller, hide inactive missing worktrees, fully hide the error banner,
    and keep compact one-line headers on a narrow sidebar.
11. Follow-up: replace the stacked views with one unified two-column webview,
    a 480px rail/drawer breakpoint, and `DmuxAI: Open Panel` for a wide editor
    tab that reuses the same session.
12. Follow-up: tokenize file paths in chat and Plan text, render them as
    XSS-safe links, and open resolved worktree files in the IDE editor.
13. Follow-up: sidebar spec-review and grill-interview gates, badge counts for
    those awaiting states, and immediate runner failure on JSON/stderr/exit
    errors so `running`/`planning` cannot hang.
14. Follow-up: reconcile plan Edit task dependencies before saving, fail a
    grill interview turn immediately on runner errors, and set `graph.phase`
    to `cancelled` when the interview is cancelled.

## Risks

- Windows needs WSL. This development VM enabled WSL but still needs a reboot
  before a Linux `dmuxai` can run here.
- Cursor GUI is not installed on this VM. TC-5013 stays manual.
- A Windows-drive workspace maps to `/mnt/<drive>` on the WSL runtime, with a
  non-blocking performance notice. Linux runtime still refuses `/mnt/<drive>`.

## Rollback

Delete `editors/vscode` and the new docs. No database or MCP protocol rollback.
