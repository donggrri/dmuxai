# DmuxAI editor extension

Cursor-first sidebar chat for a live `dmuxai --web` session. The same package
loads in VS Code. Cursor's own chat reaches DmuxAI through the shipped
`dmuxai mcp` server.

## Install for development

1. In Cursor, run **Extensions: Install from Location** and choose `editors/vscode`.
2. Open a project folder. On Windows, open the WSL filesystem path.

The extension resolves the `dmuxai` binary automatically (Linux/WSL only):

- Resolution order: explicit `dmuxai.binary` path (used as-is; missing path errors) -> `dmuxai` on `PATH` (and common locations like `~/.local/bin`) -> previously auto-installed copy -> download a matching prebuilt Linux binary from GitHub Releases (`donggrri/dmuxai`).
- Auto-install downloads the latest release asset for the current Linux architecture (prefers the static `x86_64-linux-musl` build; falls back to `x86_64-linux-gnu`; no aarch64 asset), verifies SHA-256 against `SHA256SUMS`, then installs atomically to `~/.local/share/dmuxai/bin/dmuxai` (mode 0755). Checksum mismatch or missing checksums aborts without running the binary.
- The resolved absolute binary path is used for internal `dmuxai --web` launch and for `.cursor/mcp.json` (`mcpServers.dmuxai.command` on Linux; on WSL `command` stays `wsl.exe` and args include the resolved Linux binary path).
- On Windows/WSL, resolution/install happens inside the selected WSL distro (using `wsl.exe`); no native Windows binary is downloaded or run. Native Windows runtime is unsupported.
- If auto-install is not possible (offline, unsupported arch, missing asset/checksums, no downloader), the sidebar/command shows an actionable error. Set `dmuxai.autoInstallBinary` to `false` to disable auto-install.

The chat view attaches to an existing dashboard when `.dmuxai/web.json` or the
user-level `web.json` is live. Otherwise it starts `dmuxai --web`.

The sidebar header keeps the connection status and adds `awaiting_approval` and
`running` count badges across worktrees, plus **Dashboard ↗** to open the web
dashboard. **WORKTREES & CONVERSATIONS** lists collapsible worktree groups with
status badges even when collapsed. A one-line graph bar appears above the
transcript when the active conversation has a graph; **상세 보기 ↗** opens the
same dashboard. Action errors such as `Edit needs feedback.` stay on the banner
across the one-second poll until the next action, dismiss, or timeout.

**DmuxAI: Register Cursor MCP** writes `.cursor/mcp.json` so Cursor chat can
call `status`, `run`, `todo_list`, and the other shipped tools. Plan approval
stays a human click in the sidebar or the web dashboard.

Native Windows is unsupported. The Windows runtime is WSL.
