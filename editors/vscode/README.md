# DmuxAI editor extension

Cursor-first sidebar chat for a live `dmuxai --web` session. The same package
loads in VS Code. Cursor's own chat reaches DmuxAI through the shipped
`dmuxai mcp` server.

## Install for development

1. Build or install the Linux/WSL `dmuxai` binary.
2. In Cursor, run **Extensions: Install from Location** and choose `editors/vscode`.
3. Open a project folder. On Windows, open the WSL filesystem path.

The chat view attaches to an existing dashboard when `.dmuxai/web.json` or the
user-level `web.json` is live. Otherwise it starts `dmuxai --web`.

**DmuxAI: Register Cursor MCP** writes `.cursor/mcp.json` so Cursor chat can
call `status`, `run`, `todo_list`, and the other shipped tools. Plan approval
stays a human click in the sidebar or the web dashboard.

Native Windows is unsupported. The Windows runtime is WSL.
