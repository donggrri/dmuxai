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
- Leave `dmuxai.wslDistro` empty to auto-detect the distro from the open WSL workspace URI/UNC path, otherwise from `wsl.exe -l -q`. `wsl.exe` output is decoded as UTF-16LE or UTF-8 so Korean and English errors stay readable.
- If several WSL distros are installed, the sidebar onboarding view shows a distro dropdown that saves `dmuxai.wslDistro`. If no distro is installed, the sidebar shows `wsl --install` guidance.
- If `dmuxai` is missing in WSL, auto-install failed, or `dmuxai.autoInstallBinary` is `false`, the sidebar shows **Install dmuxai in WSL**. The button downloads the verified release binary asynchronously and reconnects the session. An explicit missing `dmuxai.binary` path does not show that button.
- A Windows-drive folder such as `C:\Users\me\proj` starts through WSL at `/mnt/c/Users/me/proj`. The sidebar may show a non-blocking notice that `/mnt/<drive>` I/O is slower than the native WSL filesystem.
- If auto-install is not possible (offline, unsupported arch, missing asset/checksums, no downloader), the sidebar/command shows an actionable error. Set `dmuxai.autoInstallBinary` to `false` to disable auto-install.

The chat view attaches to an existing dashboard when `.dmuxai/web.json` or the
user-level `web.json` is live. Otherwise it starts `dmuxai --web`.

DmuxAI contributes one sidebar view, `dmuxai.chat`, with a unified two-column
UI that shares one `dmuxai --web` session:

- **Left rail:** `Worktrees (N)` with `+ New`, collapsible groups, and status
  badges. Inactive worktrees whose folders are gone (`available: false`) are
  hidden.
- **Right chat column:** current worktree name, connection status,
  `awaiting_approval` / `running` badges, **Runners**, **Dashboard ↗**, a rail
  toggle, the transcript, and the composer. **Runners** opens a compact panel
  with each runner's install/login status, version, and enable switch. **다시
  확인** re-probes with `refresh=1`. Closing uses **닫기** or `Esc`.
- **`채팅 | 할일` tabs:** `할일` lists current-workspace Todos and Decision
  Board items with status filters, detail, session open, and `실행`. The
  selected tab is kept in webview state. Chat draft text stays in `#input`
  when switching tabs.

At 480px and wider the rail and chat sit side by side. Below 480px, chat stays
full height and the rail opens as a drawer from the top-left toggle. The drawer
closes on the toggle, backdrop, Escape, or after selecting a conversation.

After Cursor or VS Code finishes starting, the DmuxAI status-bar item shows
waiting and running conversation counts even if the sidebar has never been
opened. The counts reuse the same one-second `/api/state` poll as the sidebar,
including other open worktrees. A workflow-confirm prompt counts as waiting.
When at least one conversation is waiting, the item uses the warning
background. Click it to jump to the waiting conversation, or to open a picker
when several are waiting. If nothing is waiting, the click opens the sidebar.
Set `dmuxai.statusBar` to `false` to hide the item. When both counts are 0,
`dmuxai.statusBarIdle` is `icon` (default) or `hidden`. The tooltip lists
Plan, SPEC, Interview, and Workflow confirm counts. It does not show dashboard
URLs or tokens.

Waiting conversations sort to the top of each worktree, then running
conversations, then the rest in recent-activity order. A worktree that has a
waiting conversation is listed immediately after the current worktree. Each
conversation row is a separated card with a small gap. Waiting rows show a
warning icon and amber border next to the existing status text.

**DmuxAI: Go to waiting conversation** opens a picker ordered waiting, running,
then the rest, with the worktree name on each row. If exactly one conversation
is waiting, the command jumps there without the picker. Choosing a row uses
the same conversation and worktree switch path as the sidebar.

**DmuxAI: Send Selection to DmuxAI** is on the Command Palette and the editor
right-click menu. It inserts a workspace-relative reference at the composer
caret and does not send it:

- Multi-line selection: `@src/app.rs#L10-20`
- Single-line selection: `@src/app.rs#L10`
- Empty selection (caret only): `@src/app.rs#L10`
- Several selections: references joined with spaces

If the selection starts at column 0 and ends at column 0 of a later line, the
end line is reduced by one so a whole-line drag matches the highlighted lines.
Untitled files and files outside the workspace show a warning and insert
nothing. Windows and WSL paths (`C:\…`, `/mnt/c/…`, `\\wsl$\…`,
`\\wsl.localhost\…`) are converted to the Linux workspace-relative path.
Chat links in the `@path#L10` / `@path#L10-20` form open at the start line.

Use **DmuxAI: Open Chat** to focus the sidebar view. Use **DmuxAI: Open Panel**
or **↗ 넓게 보기** / **DmuxAI: Open full view** (`dmuxai.openFullView`) to open
the same unified UI in an editor tab; running it again reveals the existing
panel. The sidebar and the editor tab stay on one session: conversation
switches, sub-task selection, sends, and live updates show in both.

When the active conversation has a graph, the top-right stepper shows
`인터뷰·SPEC`, `계획`, `구현`, `테스트`, and `리뷰` with `✓` / `●` / `◐` / `○` / `!`
and the active agent (`cursor-agent`, `agy`, `opencode`, and other runners).
The narrow sidebar collapses that stepper to a badge such as `● 3/5 구현` and
folds the sub-task list. The main row is the planning conversation. Executable
steps sit under it. Clicking the main row shows the planning transcript.
Clicking a step shows that step's directive, log, and changed-files card.

User messages appear in a rounded card, agent replies sit under an agent badge,
and system logs stay compact and muted. The transcript follows new output only
while you are near the bottom. If you scroll up, idle polls keep your place and
a **↓ 최신으로** button jumps back to the latest message.

A one-line graph bar appears above the transcript when the active conversation
has a graph; **상세 ↗** opens the same dashboard. **Dashboard ↗**, **상세 ↗**,
and **DmuxAI: Open dashboard** rewrite the dashboard URL with the editor
external-URI mapping before opening the browser, so a Windows Cursor WSL
remote can reach the loopback dashboard. Action errors such as
`Edit needs feedback.` stay on the banner across the one-second poll until the
next action, dismiss, or timeout. Dismissing the banner hides the whole row.

When an agent turn changes files, the reply gets a collapsible
`변경된 파일 (N) +X -Y` card for that turn only. A summary bar above the
composer lists every file changed in the current conversation, with a badge
for each editor (`cursor-agent`, `agy`, `opencode`, and any other runner).
`agent` and `cursor` are shown as `cursor-agent`. Two or more editors add
filter pills. Click a row to open the file. Click `Diff` to open the editor
diff of `HEAD` against the working tree. Deleted files, new files, and
folders that are not a git checkout show a short notice instead of failing.
The list comes from the dashboard's existing changed-file API. No new MCP
tool is added.

Assistant chat messages, including a reply that is still streaming, render
Markdown: headings, bold/italic/strikethrough, inline code, fenced code with
**Copy**, lists, quotes, `---`, tables, and `http:` / `https:` / `mailto:`
links. Raw HTML is shown as text. User messages stay plain text.

File paths in chat messages and Plan/approval text, such as `plan.md`,
`docs/plan.md`, `src/main.rs:42`, and `` `src/main.rs:42` ``, render as
clickable links. Clicking a link opens that file in the editor, relative to
the active worktree. Paths that leave the worktree, and missing files, show
an action error on the banner. Paths inside fenced code blocks stay code.

When a run waits in `awaiting_spec_review`, the sidebar shows the spec path
links with Approve, Edit, and Reject. When a grill interview is waiting, the
sidebar shows the current questions, a `yes` shortcut, Send, Confirm, and
Cancel. The main composer Send answers the interview instead of posting a new
prompt. Header and worktree badges count both states as awaiting.

If a runner reports an error such as `Free usage limit reached`, the turn
fails immediately and the message appears in the transcript and the sidebar
error banner.

Paste a screenshot into the composer (`Ctrl+V` / `Cmd+V`), use **+** to pick
local PNG/JPEG/WebP/GIF files, or drop images onto the composer. Each image
shows a thumbnail with **×** to remove it. Send works with text and images,
or with images alone. The extension writes validated files under
`<workspace>/.dmuxai/attachments/` (on Windows, through WSL into the Linux
workspace) and sends the dashboard attachment names so the agent reads a
Linux path. Non-images and files over 10 MiB are refused. Attachment files
older than 24 hours are pruned on connect and send.

**DmuxAI: Register Cursor MCP** writes `.cursor/mcp.json` so Cursor chat can
call `status`, `run`, `todo_list`, and the other shipped tools. Plan approval
stays a human click in the sidebar or the web dashboard.

Native Windows is unsupported. The Windows runtime is WSL.
