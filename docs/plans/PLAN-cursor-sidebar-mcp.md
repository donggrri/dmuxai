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
3. Node tests with a fake dashboard and a fake MCP stdio server.
4. Rust integration test that starts the real `dmuxai mcp` binary.
5. README / API / CHANGELOG.
6. Review and gates.

## Risks

- Windows needs WSL. This development VM enabled WSL but still needs a reboot
  before a Linux `dmuxai` can run here.
- Cursor GUI is not installed on this VM. TC-5013 stays manual.
- A Windows-drive workspace is a poor WSL cwd; refuse it.

## Rollback

Delete `editors/vscode` and the new docs. No database or MCP protocol rollback.
