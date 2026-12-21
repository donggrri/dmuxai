# SPEC: Cursor sidebar chat and MCP bridge

Status: approved
Owner: dmuxai
Created: 2026-12-20
Baseline: `a7f94be`
Related: SPEC-agent-api, SPEC-dashboard-parity, SPEC-web-default-mode, SPEC-web-local-access, VISION MCP hold, GitHub #505, GitHub #507, GitHub #508, GitHub #512, SPEC-consolidate-human-gates (GitHub #519)
IDs: FR/UX/INT/NFR/BR/TC-5000..5039, FR/UX/NFR/TC-5070..5079, FR/UX/NFR/TC-5080..5089, FR/UX/INT/NFR/BR/TC-5090..5099, and UX/FR/NFR/TC-5100..5109

## 1. Decision summary

The owner wants a Roo Code style chat panel in Cursor, with the same DmuxAI
session the web dashboard already uses, and wants Cursor's own chat to reach
DmuxAI through the shipped `dmuxai mcp` server. This change adds a Cursor-first
editor extension under `editors/vscode`. The extension is a client: it does not
reimplement runners, conversations, or approvals. Cursor chat talks to DmuxAI
only through the existing stdio MCP server. No new MCP tools are added.

## 2. Scope

### In scope

- A Cursor / VS Code extension that opens a DmuxAI chat view in the secondary
  sidebar.
- Attach to a live user `dmuxai --web` dashboard, or start one, and share that
  workspace chat session with the web UI.
- Send prompts, stream the session transcript, switch agent and model, cancel,
  start a new conversation, and apply a human plan decision from the sidebar.
- Show header summary badges for `awaiting_approval` and `running` counts
  across worktrees, a `Dashboard ↗` action, collapsible worktree conversation
  groups, a one-line graph status bar, and action errors that survive the
  one-second state poll.
- Keep Worktrees in the primary DmuxAI sidebar view and Chat in a separate
  view that can sit in the secondary sidebar, sharing one `dmuxai --web`
  session. Hide inactive missing worktrees, hide the error banner completely
  when empty, and keep compact headers on a 280–300px sidebar.
- Present one unified DmuxAI sidebar view with a left worktrees rail and a
  right full-height chat column, plus an editor-tab panel that reuses the same
  UI and session.
- Render file paths in chat messages and Plan/approval text as clickable links
  that open the file in the IDE editor, limited to the active worktree.
- Render assistant chat messages, including streaming and completed output, as
  sanitized Markdown in the sidebar while keeping workspace file links.
- Show sidebar controls for `awaiting_spec_review` and `awaiting_interview`,
  and count those states as awaiting human attention.
- Fail a runner turn immediately on a JSON error event, a fatal stderr line,
  a stream read error, or a non-zero exit, and surface the root-cause message
  in the transcript, `/api/state`, and the sidebar error banner.
- Reconcile plan Edit task dependencies before saving a new revision, fail a
  grill interview turn immediately on runner errors, and cancel the graph run
  when the interview is cancelled.
- Write or merge Cursor project MCP config so Cursor chat can call `dmuxai mcp`.
- Auto-resolve/install a verified Linux `dmuxai` binary (Linux/WSL) when missing, and use an absolute binary path for extension launch and Cursor MCP config.
- On Windows, run DmuxAI inside WSL. Native Windows is refused.
- Decode `wsl.exe` stdout/stderr without UTF-16LE mojibake, auto-detect the WSL
  distro when `dmuxai.wslDistro` is unset, offer a sidebar distro dropdown, a
  one-click **Install dmuxai in WSL** action, and map Windows-drive folders to
  `/mnt/<drive>/...` with a non-blocking performance notice (GitHub #505).
- Open the web dashboard from **Dashboard ↗**, graph **상세 ↗**, and
  `DmuxAI: Open dashboard` through the editor's external-URI mapping so a WSL
  or SSH remote loopback URL can reach the host browser (GitHub #512).
- Deterministic tests for MCP handshake, Cursor MCP config, session attach,
  binary resolution/install, and the Windows/WSL runtime choice.
- Sidebar composer image paste (`Ctrl+V` / `Cmd+V`), attach-button and
  drag-and-drop image files, thumbnail strip with per-image remove, and
  delivery of those images through the existing dashboard attachment store
  so the Linux/WSL agent can read them.

### Out of scope / non-goals

- New MCP tools or any change to `dmuxai mcp` / `dmuxai mcp-memory`.
- Rebuilding graph, to-do, docs, board, or memory panels in the sidebar. A
  one-line graph status bar that opens the existing web dashboard is in scope.
- Native Windows DmuxAI.
- Letting Cursor chat, MCP, or an agent approve a plan, spec review, board
  item, or memory proposal.
- Publishing to a marketplace in this change.
- Adding a third-party Markdown or sanitizer runtime dependency to the
  extension.
- Rendering user, Plan, spec-review, or interview banner text as Markdown.
  Those surfaces keep the existing file-link plain-text rendering.
- New MCP tools, native Windows DmuxAI, or a second attachment protocol
  besides `POST /api/attachments` names resolved under
  `<workspace>/.dmuxai/attachments/`.
- Non-image file attachments.

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| OQ-5000 | Cursor first; the same extension package also loads in VS Code. Decided by the 2026-12-20 request. | owner | Spec approval |
| OQ-5001 | Windows default runtime is WSL. Decided: DmuxAI is Linux/WSL only. | owner | Spec approval |
| OQ-5002 | Sidebar v1 is chat only; other dashboard views stay in the web UI. Follow-up SQA split Worktrees into its own view; graph/to-do/docs/board/memory stay in the web UI. | owner | Spec approval |
| OQ-5003 | Reuse a live user dashboard instead of starting `--new`. Decided. | owner | Spec approval |
| OQ-5100 | Remote WSL/SSH dashboards need the editor to rewrite `http://127.0.0.1:<port>` before the host browser opens it. Decided by GitHub #512: use `vscode.env.asExternalUri` before `openExternal`. | owner | Spec approval |

## 3. Terms and state model

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| Editor extension | The Cursor/VS Code package in `editors/vscode` | A DmuxAI `plugin.toml` plugin |
| Live dashboard | A reachable `dmuxai --web` process recorded in discovery files | View-only `dmuxai serve` |
| Chat session | The dashboard `session` object: conversation, transcript, pickers, turn | An MCP `run` child process |
| Cursor MCP config | Project `.cursor/mcp.json` `mcpServers.dmuxai` | DmuxAI `[[mcp.servers]]` |

Sidebar attach states: `idle` → `connecting` → `ready` or `error`. From `ready`,
a lost dashboard returns to `connecting`. A plan wait is a session flag, not a
separate process.

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| FR-5000 | Must | The extension is installed in Cursor | The activity bar shows one DmuxAI sidebar view. That view contains the worktrees rail and the chat area with transcript, agent picker, model picker, composer, and Send | If the workspace folder is missing, the panel shows that a folder must be open and does not start DmuxAI | TC-5000 |
| FR-5001 | Must | A workspace is open and a live user `--web` dashboard already hosts it | The sidebar attaches to that dashboard and does not start a second `--new` server | A stale discovery file or unreachable `/api/ping` is treated as no live dashboard | TC-5001 |
| FR-5002 | Must | No live dashboard is reachable | The extension resolves a runnable `dmuxai` binary (absolute path) and starts `dmuxai --web` for the workspace, waits until `/api/ping` succeeds, then attaches | Start failure leaves the panel in `error` with the command output; it does not retry forever. Binary resolution failure is actionable and does not launch an unverified command | TC-5002, TC-5014 |
| FR-5003 | Must | The sidebar is `ready` | `GET /api/state` session transcript is rendered. Send posts `POST /api/prompt` with the composer text. Later snapshots update the transcript | Empty send is ignored. HTTP errors stay in the panel and keep the composer text | TC-5003 |
| FR-5004 | Must | The sidebar is `ready` | Changing agent or model posts `select_agent` / `select_model`. Cancel posts `cancel`. New conversation posts `new_conversation` | A 409 busy response is shown and does not clear the transcript | TC-5004 |
| FR-5005 | Must | The session turn is `awaiting_approval` | The sidebar shows Approve, Edit, and Reject. A click posts `plan_decision` for the current plan id and revision | MCP, Cursor chat, and a missing plan id cannot approve. Edit with empty feedback is refused | TC-5005 |
| INT-5006 | Must | The user runs Register Cursor MCP, or the extension activates with auto-register on | `.cursor/mcp.json` contains `mcpServers.dmuxai` with a stdio command that starts `dmuxai mcp` in the workspace using a resolved absolute Linux binary path (or `wsl.exe` args that include that resolved Linux path). Existing other servers are kept | Invalid existing JSON is left unchanged and the error is shown | TC-5006, TC-5014 |
| INT-5007 | Must | `dmuxai mcp` is started as Cursor would start it | `initialize` succeeds, `tools/list` includes `status`, `run`, `todo_list`, and `events_since`, and `tools/call` `status` returns the shipped status JSON with `workspace` and `agents` | Unknown tools stay JSON-RPC errors. No new tool names are added | TC-5007 |
| FR-5008 | Must | The editor host is Windows | Runtime commands use `wsl.exe` and a Linux `dmuxai`. The settings default is WSL. Binary resolution/install runs inside the WSL distro and returns an absolute Linux path | Native Windows `dmuxai.exe` is not launched or downloaded. A Windows-drive workspace such as `C:\Users\me\proj` is converted to `/mnt/c/Users/me/proj` and may start; the sidebar may show a non-blocking `/mnt/<drive>` performance notice. Linux runtime still refuses Windows-mounted paths | TC-5008, TC-5014, TC-5074 |
| UX-5009 | Must | The user opens DmuxAI settings | Settings show runtime (`linux` or `wsl`), auto-start, auto-register MCP, and an Open dashboard action | Windows native is shown as unsupported and cannot be selected | TC-5009 |
| BR-5010 | Must | Cursor chat calls MCP `run` | The call uses the shipped MCP server and does not send plan approval unless the human already passed those CLI flags through a human-controlled path. The sidebar never asks MCP to approve | `board_decide` remains absent from `tools/list` | TC-5007, TC-5010 |
| NFR-5011 | Must | Any sidebar HTTP write | The extension host sends `X-Dmuxai-Client: 1` and the discovery token when `token_required` is true. The webview does not call the dashboard origin directly | A missing token when required is an attach error | TC-5011 |
| FR-5014 | Must | `dmuxai` is not available via the configured name/path in Linux/WSL | The extension resolves in order: explicit `dmuxai.binary` path (must exist) -> PATH/common locations -> previously auto-installed copy -> download matching Linux release asset (prefer musl), verify SHA-256 against `SHA256SUMS`, install atomically to `~/.local/share/dmuxai/bin/dmuxai` (0755), and return the resolved absolute path. WSL resolution/install runs inside the distro | Unsupported arch, missing asset/checksums, offline/download failure, or checksum mismatch gives an actionable error and never runs an unverified binary. Native Windows never downloads a Windows binary. Repeated calls reuse the resolved/installed copy | TC-5014 |
| NFR-5012 | Must | This change | MCP tool lists stay unchanged. Runner error handling may change only to fail a turn immediately and surface the root-cause message | Rollback is removing `editors/vscode` and the Cursor MCP docs, and reverting the runner error-exit change | TC-5012, TC-5030 |
| UX-5015 | Must | Chat is `ready` and `/api/state` (plus other open worktree snapshots when available) is known | The Chat header keeps `DmuxAI`, the current worktree name, and the connection status, and shows an amber `awaiting_approval` count pill when that count is greater than 0 and a blue `running` count pill when that count is greater than 0. Counts aggregate conversations across visible worktrees. `Dashboard ↗` runs the existing `dmuxai.openDashboard` command | A count of 0 hides that pill. A missing extra worktree snapshot falls back to that worktree's conversation `running` flags and the focused snapshot's turn/graph | TC-5015 |
| UX-5016 | Must | Worktrees is `ready` | The Worktrees view shows `Worktrees (N)` with `+ New` on one line. Conversations are grouped under collapsible worktree sections (`▶` / `▼`). Each worktree shows name, short path, status dot, and a right-aligned badge (`idle` / `running` / `running X/Y` / `awaiting_approval`) even when collapsed. An expanded worktree lists conversations with active `●` or `○`, title, compact status (`Plan 대기` / `running` / `idle`), and `+ New in this worktree` | Clicking a conversation in the current worktree posts `load_conversation`. Clicking another worktree or its conversation uses `prepare_open_conversation` when needed and `POST /api/workspace/switch`. `+ New` posts `new_conversation` in the current worktree. `+ New in this worktree` starts a new conversation in that worktree after a switch when required. An unavailable inactive worktree is omitted from the list | TC-5016, TC-5021 |
| UX-5017 | Must | The active conversation snapshot has a `graph` object | A one-line bar above the transcript shows `Graph`, `graph.phase`, a step progress summary such as `step-a ✓ → step-b 대기`, and a right-aligned `상세 ↗` control that runs `dmuxai.openDashboard`. The bar stays one line and truncates with ellipsis on a narrow sidebar | When `graph` is absent or null, the bar is hidden | TC-5017, TC-5022 |
| UX-5018 | Must | A sidebar action fails validation or the dashboard, for example Edit with empty feedback showing `Edit needs feedback.` | The error banner keeps that action error across successful one-second `/api/state` polls | The action error clears on the next user action (send, edit, approve, reject, switch, new, and the other composer actions), on the banner dismiss control, or after 9 seconds. After dismiss or when there is no error, the entire banner is hidden, including the `×` control. A poll/connection error may still replace the banner when the dashboard is unreachable | TC-5018, TC-5020 |
| UX-5019 | Must | The extension is installed | The primary `dmuxai` container contributes a single `dmuxai.chat` view. That unified webview shows a left worktrees rail and a right full-height chat column that share one dashboard session. A worktree, conversation, or `+ New` click updates the chat column. `dmuxai.openChat` focuses the sidebar view | The sidebar `views` list does not stack a separate Worktrees view above Chat. Unified HTML replaces every `{{...}}` placeholder | TC-5019 |
| UX-5020 | Must | An error banner is visible | Dismissing the banner or rendering with an empty error hides the whole banner element | An empty banner does not leave a leftover line or `×` button | TC-5020 |
| UX-5021 | Must | `/api/state` includes a worktree with `available: false` | Inactive missing worktrees are omitted from Worktrees. The current worktree stays listed even if it is missing | A missing inactive worktree is not shown as a normal `idle` row | TC-5021 |
| UX-5022 | Must | Worktrees or Chat is about 280–300px wide | The Worktrees header stays one line as `Worktrees (N)` and `+ New`. The mini graph bar stays one line with truncated summary and compact `상세 ↗` | Long titles do not wrap the header onto a second line | TC-5022 |
| UX-5023 | Must | The unified view is at least 480px wide | The worktrees rail and chat column sit side by side. The chat header has a rail collapse/expand toggle | Collapsing the rail leaves the chat column full height | TC-5023 |
| UX-5024 | Must | The unified view is narrower than 480px | Chat is full height by default. A top-left toggle opens the worktrees rail as a drawer/overlay and shows awaiting/running indicators when those counts are greater than 0 | The drawer closes on toggle, backdrop, Escape, or after selecting a conversation | TC-5024 |
| UX-5025 | Must | The user runs `DmuxAI: Open Panel` | An editor tab opens the same unified two-column UI and shares the sidebar session. A second run reveals the existing panel | `dmuxai.openChat` still focuses the sidebar view. `dmuxai.openDashboard` still opens the web dashboard | TC-5025 |
| UX-5026 | Must | A chat message or Plan/approval banner contains a file path such as `plan.md`, `docs/plan.md`, `src/main.rs:42`, `src/main.rs:42:5`, or a backtick-wrapped path | The path is rendered as a clickable link using text nodes and link elements, never `innerHTML` | `http://` and `https://` URLs, version strings such as `v0.5.2`, and plain prose such as `1.2.3` stay ordinary text | TC-5026 |
| UX-5027 | Must | The user clicks a file link | The webview posts `{ type: 'openFile', path, line, column }`, omitting `line`/`column` when absent. The host resolves the path against the active worktree root, falling back to the workspace folder, and opens the file in the editor. A 1-based line and column jump to and reveal that position | Paths that escape the root, including `..` and absolute paths outside the root, and missing files show an action error banner that survives the one-second poll and can be dismissed | TC-5027 |
| UX-5028 | Must | `/api/state` `graph.phase` is `awaiting_spec_review` | The sidebar shows a spec-review banner with the target spec path(s) as clickable file links, plus Approve, Edit, and Reject. Approve posts `POST /api/spec-reviews/{review_id}` with `verdict: approve`. Edit requires feedback and posts `verdict: request_changes`. Reject posts `verdict: reject`. Header and collapsed worktree badges count this state as awaiting human attention | Empty Edit feedback shows `Edit needs feedback.` on the action error banner and posts nothing. MCP and Cursor chat cannot decide the review | TC-5028 |
| UX-5029 | Must | `/api/state` `graph.phase` is `awaiting_interview` or `interviewing` and `GET /api/interviews` has the open record | The sidebar shows the current question summary, an answer field, Send, a quick `yes` button, Confirm, and Cancel. Send and `yes` post `POST /api/interviews/{id}/answer`. Confirm posts `/confirm`. Cancel posts `/cancel`. While this gate is open, the main composer Send is routed to the interview answer instead of `POST /api/prompt`. Header and collapsed worktree badges count this state as awaiting human attention | Empty answer is refused. A 409 from `/api/prompt` is not the interview answer path | TC-5029 |
| FR-5030 | Must | A custom/JSONL runner emits an error event such as `Free usage limit reached`, a fatal stderr line, a stream read error, or a non-zero exit | The turn leaves `running`/`planning` immediately and becomes failed. The exact root-cause message appears in the chat transcript and `/api/state` session transcript. The Cursor sidebar shows that message on the error banner | The runner is not left waiting for idle timeout or EOF after the error is already known. A later successful turn is unaffected | TC-5030 |
| FR-5031 | Must | A plan Edit produces a step in task B whose `depends_on` names a step in task A, while task B's `depends_on` omits A | Before the new revision is saved, A is added to task B's `depends_on` and the same validation Approve uses accepts the plan. Approve then succeeds | If the edited plan is still invalid after reconcile, including a cycle or a missing step/task reference, the previous revision stays current and a clear error is returned | TC-5031 |
| FR-5032 | Must | A grill interview turn hits a runner JSON error, fatal stderr, or non-zero exit | The interview leaves `turn_running` immediately. The root-cause error appears in the transcript and `/api/state`, and the Cursor sidebar error banner can show it | The interview is not left in `next=turn_running` until an idle timeout | TC-5032 |
| FR-5033 | Must | Interview Cancel succeeds | The interview leaves `/api/interviews`, the associated `graph.phase` becomes `cancelled`, and `run_active` is false | A cancelled interview does not stay `interviewing` | TC-5033 |
| NFR-5070 | Must | Any `wsl.exe` stdout or stderr is read by the extension, including Korean or English Windows service text | The bytes are captured as a raw buffer. `WSL_UTF8=1` is set when spawning `wsl.exe`. The decoder treats a UTF-16LE BOM (`FF FE`) or a UTF-16LE NUL-byte pattern as UTF-16LE. Otherwise it tries strict UTF-8; if that fails and the buffer length is even, it decodes UTF-16LE. Leftover BOM and NUL characters are stripped so the displayed text is readable | Valid UTF-8 Korean, English, and emoji stay UTF-8. BOM-less pure-Korean UTF-16LE such as `지정한 이름의 배포가 없습니다.` still decodes. A decoded error never contains NUL bytes or the `□W□s□l` mojibake form of `Wsl/Service/...` | TC-5070 |
| FR-5071 | Must | Windows WSL runtime and `dmuxai.wslDistro` is unset or empty | The extension infers the distro from an open WSL workspace URI (`vscode-remote://wsl+<distro>/...`, `vscode-remote://wsl%2B<distro>/...`) or UNC path (`\\wsl$\<distro>\...`, `\\wsl.localhost\<distro>\...`). Otherwise it lists distros with `wsl.exe -l -q`, decoded by NFR-5070, and picks the first usable name, which is the Windows default distro. Docker internal names `docker-desktop` and `docker-desktop-data` are skipped when another distro exists. Binary resolution, dashboard start, discovery reads, and Cursor MCP registration use that same distro | An explicit non-empty `dmuxai.wslDistro` wins and skips auto-detection. If listing succeeds with no usable distro, the sidebar shows a readable `wsl --install` message and does not surface raw `WSL_E_DISTRO_NOT_FOUND`. Detection that cannot run may fall back to `Ubuntu` only after a readable error is unavailable | TC-5071, TC-5075 |
| UX-5072 | Must | More than one usable WSL distro is installed and the sidebar is in onboarding or error | The sidebar shows a distro `<select>` listing those distros. Choosing a distro writes `dmuxai.wslDistro` and reconnects with that distro | A single installed distro does not require the dropdown. The saved setting is then the explicit override in FR-5071 | TC-5072 |
| UX-5073 | Must | Windows has no installed WSL distro, or `wsl.exe` is missing | The sidebar error/onboarding text is readable and tells the user to install WSL, including `wsl --install` | The message contains no NUL bytes and is not the raw UTF-16LE `WSL_E_DISTRO_NOT_FOUND` dump | TC-5075 |
| UX-5074 | Must | Runtime is WSL and `dmuxai` is missing in the selected distro, auto-install failed, or `dmuxai.autoInstallBinary` is false | The unified sidebar and the editor panel show an **Install dmuxai in WSL** button and, when known, the target distro name | The button is hidden while a session is ready, and also when an explicit `dmuxai.binary` path is missing or invalid. Duplicate clicks are ignored while an install is running | TC-5073 |
| FR-5075 | Must | The user clicks **Install dmuxai in WSL** | The extension downloads the matching GitHub Release Linux asset (prefer `dmuxai-<ver>-x86_64-linux-musl`, else `-gnu`) asynchronously, verifies `SHA256SUMS`, installs atomically to `~/.local/share/dmuxai/bin/dmuxai`, then starts or attaches the sidebar session. The extension host stays responsive during the download | Checksum, download, or distro failure shows a readable error and leaves the button available. Success clears the onboarding state so chat can start. A manual click still installs when `dmuxai.autoInstallBinary` is false | TC-5073 |
| FR-5076 | Must | The WSL runtime opens a Windows-drive folder such as `C:\Users\me\proj` | Startup converts the path to `/mnt/c/Users/me/proj` and continues. The sidebar may show a non-blocking notice that `/mnt/<drive>` I/O is slower than the native WSL filesystem | Linux runtime still refuses `C:\...`, `/mnt/c/...`, and non-WSL UNC paths. A WSL UNC workspace stays on the Linux path inside that distro | TC-5074 |
| FR-5080 | Must | The sidebar transcript contains an assistant message (`role` `agent`) whose content is Markdown, including a still-streaming reply | The message body shows formatted headings, bold, italic, strikethrough, inline code, fenced code blocks, unordered and ordered lists, blockquotes, horizontal rules, safe links, and GFM tables. User messages stay plain text with file links | An unclosed fence or unmatched marker during streaming still renders without throwing. Empty assistant content stays empty | TC-5080, TC-5082 |
| UX-5081 | Must | An assistant message contains a fenced code block | The block is visually distinct and has a Copy control. Activating Copy copies the raw fence body, without the fence markers, through the clipboard API or a host clipboard message | Copy does not execute code and does not require a live dashboard. A missing clipboard API falls back to the host message | TC-5083 |
| UX-5082 | Must | An assistant Markdown message contains a workspace file path such as `plan.md`, `docs/plan.md`, `src/main.rs:42`, or a backtick-wrapped path outside a fenced block or link destination | The path remains a clickable file link that posts the existing `openFile` action. Later streaming snapshots re-render the same message with the updated Markdown | Paths inside fenced code blocks and Markdown `href` values are not turned into file links and are not rewritten. User-message file links stay unchanged | TC-5082 |
| NFR-5083 | Must | Assistant Markdown contains raw HTML or a dangerous URL | Raw tags such as `<script>`, `<img onerror=...>`, and `<svg onload=...>` appear as escaped text. Links allow only `http:`, `https:`, and `mailto:`. `javascript:`, `data:`, `vbscript:`, and similar schemes are not clickable. The webview CSP stays `default-src 'none'` with no `unsafe-inline` scripts | Entity-encoded or mixed-case dangerous schemes are also blocked. The renderer does not interpret message HTML | TC-5081, TC-5083 |
| UX-5084 | Must | Markdown is rendered in the sidebar | Headings, code, quotes, tables, links, and the Copy control use VS Code / Cursor theme variables (`--vscode-*`) and remain readable on the existing sidebar background | Narrow sidebars wrap or scroll long code and tables instead of overflowing the chat column | TC-5083 |
| FR-5090 | Must | The sidebar composer textarea is focused and the clipboard holds one or more `image/png`, `image/jpeg`, `image/webp`, or `image/gif` items | Paste (`Ctrl+V` / `Cmd+V`) does not insert broken binary text. Each accepted image appears in a pending attachments strip with a thumbnail preview and a remove (`×`) control. Removing an image drops only that preview | A clipboard with only text keeps ordinary paste. An unsupported or oversized image is refused with a readable error and is not added | TC-5090, TC-5093 |
| UX-5091 | Must | The sidebar is `ready` | An attach control (`+`) opens a local image picker for PNG/JPEG/WebP/GIF. Chosen files join the same pending strip. Dropping image files onto the composer also adds them | Non-image picks are refused with a readable error. Canceling the picker changes nothing | TC-5091 |
| FR-5092 | Must | The sidebar is `ready` and the composer has text, pending images, or both | Send is allowed when pending images exist even if the text is empty. The host writes each validated image into `<workspace>/.dmuxai/attachments/` using the dashboard name shape `web-<uuid>.<ext>`, then posts `POST /api/prompt` with `{ text, attachments: [names] }`. The dashboard resolves those names to absolute paths the agent can read. Image-only send is accepted | Empty text with no images posts nothing. Interview-open composer Send still answers the interview and does not attach images. HTTP or write failure keeps the composer text and pending images and shows the error | TC-5092 |
| INT-5093 | Must | The editor host is Windows and the runtime is WSL | Image bytes are written asynchronously through `wsl.exe` into the Linux workspace attachments directory, using the resolved distro from `this.wslDistro` / `resolveConfiguredWslDistro()`, never a hard-coded `Ubuntu` fallback. The prompt payload carries attachment names that resolve to Linux paths (`/…/.dmuxai/attachments/web-….ext` or `/mnt/<drive>/…/.dmuxai/attachments/web-….ext`), never a `C:\` or `\\` path. `wsl.exe` is spawned with `WSL_UTF8=1`, and stdout/stderr buffers are decoded with the UTF-16LE-safe decoder | A missing resolved distro or a WSL write failure is shown and the prompt is not posted. Linux runtime still refuses Windows-mounted paths. Korean or English WSL errors stay readable and contain no NUL bytes | TC-5092, TC-5095 |
| NFR-5094 | Must | The user pastes, picks, drops, or sends an image | The webview and the extension host both accept only PNG, JPEG, WebP, and GIF, at most 10 MiB per image, and at most 10 images per prompt. The host sniffs magic bytes and does not trust a claimed MIME type alone | A non-image, a mismatched type, an oversized file, or an 11th image is refused with a readable error such as `Only PNG, JPEG, WebP, or GIF images are allowed.` or `Image is larger than 10 MiB.` | TC-5093 |
| NFR-5095 | Must | The sidebar webview renders attachment thumbnails | CSP keeps `default-src 'none'` and `script-src {{cspSource}}`. `img-src` allows `blob:` and `data:` only so local previews can render | Remote image URLs stay blocked. Scripts stay limited to the extension webview source | TC-5094 |
| BR-5096 | Must | The sidebar connects or sends attachments | Attachment files in the workspace attachments directory older than 24 hours are deleted only when the name starts with `web-`, `clip-`, or `attach-`. Fresh files written for the current send stay. WSL cleanup uses the same prefixes and does not delete unrelated files | A prune error does not block send. Files newer than 24 hours are kept so an in-flight turn can still read them | TC-5094, TC-5095 |
| UX-5097 | Should | Pending images exist and the composer text is empty | The Send button stays enabled | Send stays a no-op when both text and pending images are empty | TC-5092 |
| NFR-5098 | Must | This image-attachment change | `dmuxai mcp` tool names stay unchanged. No new MCP tool is added | Rollback is reverting the sidebar attachment UI and the empty-text-with-attachments prompt allowance | TC-5094 |
| UX-5100 | Must | A live dashboard is attached and the user clicks **Dashboard ↗**, graph **상세 ↗**, or runs `DmuxAI: Open dashboard` | The extension parses the attached dashboard base URL, awaits the editor external-URI mapping for that URI, then opens the mapped URI in the external browser. On a WSL or SSH remote, that mapping is what lets the host browser reach the remote loopback dashboard | Local Linux still opens the dashboard when the mapping returns the same loopback URI. The webview keeps posting `openDashboard`; it does not open the dashboard origin itself | TC-5100, TC-5103 |
| UX-5101 | Must | Opening the dashboard and the external-URI mapping throws or rejects | The command does not leave an unhandled rejection. It falls back to opening the original parsed dashboard URI. If that open also fails or is refused, the user sees a readable error that names the dashboard URL | A mapping failure is not silent. The sidebar session stays attached | TC-5101 |
| FR-5102 | Must | `DmuxAI: Open dashboard` runs with no attached dashboard client or base URL | The user sees `No live DmuxAI dashboard is attached.` External-URI mapping and `openExternal` are not called | An empty URL is treated as no attached dashboard | TC-5102 |
| NFR-5103 | Must | This change | MCP tool lists, dashboard HTTP, and conversation persistence stay unchanged. Deterministic tests inject the editor URI APIs and do not need Cursor GUI or a live WSL browser | Rollback is reverting the dashboard-open helper and the #512 spec rows | TC-5100, TC-5103 |

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-5000 | FR-5000 | unit | Extension manifest and sidebar HTML | Read package contributions and panel markup | Single view id `dmuxai.chat`, worktrees rail, composer, agent and model pickers, Send exist | `node --test editors/vscode/test` `tc_5000_manifest_and_sidebar_markup` |
| TC-5001 | FR-5001 | unit | Fake discovery file and ping server for the workspace | Attach | Uses the discovered `base_url`; start is not called | `tc_5001_attaches_to_live_dashboard` |
| TC-5002 | FR-5002 | unit | No discovery file; start stub becomes healthy | Attach | Start is called once; attach succeeds after ping | `tc_5002_starts_dashboard_when_missing` |
| TC-5003 | FR-5003 | unit | Mock dashboard with a session transcript | Render state, send a prompt, apply a later snapshot | Transcript text appears; prompt body is posted; empty send posts nothing | `tc_5003_prompt_and_transcript` |
| TC-5004 | FR-5004 | unit | Mock dashboard | select_agent, select_model, cancel, new_conversation, then a 409 | Commands are posted; 409 message is returned | `tc_5004_session_commands_and_busy` |
| TC-5005 | FR-5005 | unit | Session `awaiting_approval` with plan id and revision | Approve, empty edit, reject | Approve and reject post `plan_decision`; empty edit is refused | `tc_5005_plan_decision_from_sidebar` |
| TC-5006 | INT-5006 | unit | Temp workspace, existing other MCP server, and a broken JSON file | Register Cursor MCP | `dmuxai` entry is written; other server kept; broken JSON unchanged | `tc_5006_cursor_mcp_config_merge` |
| TC-5007 | INT-5007, BR-5010 | integration | Built `dmuxai` binary | Spawn `dmuxai mcp`, initialize, list tools, call `status` | Protocol succeeds; required tools exist; `board_decide` is absent; status JSON includes `workspace` and `agents` | `cargo test --test editor_cursor tc_5007_mcp_stdio_handshake_for_cursor` |
| TC-5008 | FR-5008 | unit | `win32` and `linux` platform fixtures, Windows-drive workspace path | Resolve runtime command | Linux uses `dmuxai`; Windows uses `wsl.exe`; a WSL `C:\...` workspace maps to `/mnt/c/...`; Linux `/mnt/c/...` stays refused | `tc_5008_windows_defaults_to_wsl` |
| TC-5009 | UX-5009 | unit | Settings model | Read defaults and Windows native option | Default runtime is `wsl` on Windows and `linux` elsewhere; native Windows is unsupported | `tc_5009_settings_defaults` |
| TC-5010 | BR-5010 | unit | MCP config writer and tools list fixture | Inspect generated Cursor config and shipped tool names | Config starts `mcp` only; no approve helper tool is invented | `tc_5010_mcp_config_does_not_add_approve_tool` |
| TC-5011 | NFR-5011 | unit | Token-required discovery | Build request headers | `X-Dmuxai-Client: 1` and bearer token are set; webview markup has no dashboard origin fetch | `tc_5011_host_sends_client_and_token` |
| TC-5012 | NFR-5012 | unit | `src/mcp_server.rs` tool list | Compare to the documented shipped names | No new tool name is introduced by this change | `tc_5012_mcp_tool_list_unchanged` |
| TC-5013 | FR-5001, FR-5003 | manual | Cursor with the extension and a live dashboard | Send from the sidebar, then open the web Chat | Both show the same conversation. Manual: this VM has no Cursor GUI and WSL needs a reboot | manual Cursor smoke |
| TC-5014 | FR-5014, FR-5002, INT-5006, FR-5008 | unit | Mocked fs/network/exec and mocked release metadata/assets | Resolve/install on Linux and WSL | PATH/explicit paths are respected, auto-install verifies checksum and installs atomically, checksum mismatch/unsupported arch/offline are actionable, WSL resolves inside distro, MCP/launch use absolute path, native Windows never downloads, generated WSL sh parses compact release JSON | `cargo test --test editor_cursor tc_5014_binary_resolve_and_install` |
| TC-5015 | UX-5015 | unit | Snapshot fixtures with current and other worktree conversations, including `awaiting_approval` and `running` | Aggregate header badges and read Chat markup | Amber and blue counts match the conversations; zero hides a pill; Chat markup keeps `DmuxAI`, current worktree name, status, badges, and `Dashboard ↗` | `cargo test --test editor_cursor tc_5015_header_summary_badges` |
| TC-5016 | UX-5016 | unit | `/api/state` fixture with `session.workspaces` and `session.conversations` | Group worktrees, format collapsed badges, and build switch/new payloads | Current conversations come from `session.conversations`; other groups keep their own lists; collapsed badges stay visible; payloads match `load_conversation`, `new_conversation`, `prepare_open_conversation`, and `/api/workspace/switch` | `cargo test --test editor_cursor tc_5016_worktree_conversation_sections` |
| TC-5017 | UX-5017 | unit | Snapshot with a graph of completed and waiting steps, and a snapshot with `graph: null` | Format the mini graph bar | With a graph the summary includes phase and `step-a ✓ → step-b 대기`; without a graph the bar is hidden; details label is `상세 ↗` | `cargo test --test editor_cursor tc_5017_mini_graph_status_bar` |
| TC-5018 | UX-5018, FR-5005 | unit | Action error `Edit needs feedback.` then a successful poll | Apply poll success, then a later user action, dismiss, and timeout | The action error remains after poll success and clears on the next user action, dismiss, or 9s timeout | `cargo test --test editor_cursor tc_5018_action_error_persists_across_poll` |
| TC-5019 | UX-5019, FR-5000 | unit | Unified sidebar HTML plus a shared session fixture | Render the template and apply a worktree conversation switch | The rendered view has no leftover `{{...}}` placeholders; the rail and chat column share one view model; after the switch the unified model shows the new conversation | `cargo test --test editor_cursor tc_5019_unified_worktrees_and_chat_layout` |
| TC-5020 | UX-5020, UX-5018 | unit | Error banner markup and dismiss/empty error state | Dismiss or render with no error | The banner model is hidden and CSS keeps `[hidden]` banners `display: none` | `cargo test --test editor_cursor tc_5020_error_banner_hidden_when_empty` |
| TC-5021 | UX-5021, UX-5016 | unit | Snapshot with an inactive `available: false` worktree and a current worktree | Build Worktrees sections | The missing inactive worktree is omitted; the current worktree remains | `cargo test --test editor_cursor tc_5021_hide_unavailable_worktrees` |
| TC-5022 | UX-5022, UX-5016, UX-5017 | unit | Compact header and graph helpers plus CSS | Format `Worktrees (N)` and the mini graph bar | Title is `Worktrees (N)`; graph details label is `상세 ↗`; CSS uses nowrap/ellipsis and `min-width: 0` | `cargo test --test editor_cursor tc_5022_compact_narrow_sidebar_layout` |
| TC-5023 | UX-5023 | unit | Layout helper and CSS for width 480 and above | Compute wide layout | Mode is `wide`, rail defaults open, CSS uses a side-by-side shell and a rail toggle | `cargo test --test editor_cursor tc_5023_wide_two_column_layout` |
| TC-5024 | UX-5024 | unit | Layout helper, markup, and script for width below 480 | Compute narrow layout and inspect drawer controls | Mode is `narrow`, rail defaults closed, markup has toggle/backdrop, script closes on Escape and conversation select | `cargo test --test editor_cursor tc_5024_narrow_worktree_drawer` |
| TC-5025 | UX-5025 | unit | Extension manifest and controller source | Read Open Panel command and panel reuse | `dmuxai.openPanel` exists, `createWebviewPanel` is used, an existing panel is revealed, `dmuxai.openChat` and `dmuxai.openDashboard` remain | `cargo test --test editor_cursor tc_5025_open_editor_panel` |
| TC-5026 | UX-5026 | unit | Message and plan text fixtures | Tokenize file paths | Relative paths, nested paths, `:line`, `:line:col`, and backtick-wrapped paths become links; URLs, `v0.5.2`, and `1.2.3` do not | `cargo test --test editor_cursor tc_5026_file_link_tokenization` |
| TC-5027 | UX-5027 | unit | Temp worktree with a nested file, plus traversal and missing-file requests | Resolve `openFile` paths | Relative paths resolve inside the worktree; `../` and `/etc/passwd` are blocked; a missing file returns a clear error | `cargo test --test editor_cursor tc_5027_open_file_path_resolution` |
| TC-5028 | UX-5028 | unit | Snapshot in `awaiting_spec_review` plus a pending spec-review record | Build the banner, badges, and decision payloads | Spec paths are links; Approve/Edit/Reject payloads match the dashboard; empty Edit is refused; badges count the state | `cargo test --test editor_cursor tc_5028_sidebar_spec_review_gate` |
| TC-5029 | UX-5029 | unit | Snapshot in `awaiting_interview` plus an open interview record | Build the interview banner, badges, and answer payloads | Question summary is shown; `yes`, Send, Confirm, and Cancel payloads match `/api/interviews`; composer send is routed to answer | `cargo test --test editor_cursor tc_5029_sidebar_interview_gate` |
| TC-5030 | FR-5030 | unit | Fake runner that prints `Free usage limit reached` and then sleeps, plus stderr and non-zero exit fixtures; sidebar failed-turn snapshot | Run the custom-agent turn and read the sidebar error helper | The turn fails within a few seconds with the root-cause message and does not stay running until idle timeout; the sidebar banner can keep that message across a poll | `cargo test --locked --bin dmuxai tc_5030_runner_error_fails_immediately` and `cargo test --test editor_cursor tc_5030_sidebar_runner_error_banner` |
| TC-5031 | FR-5031 | unit | Plan with task-2 step depending on a task-1 step, and an unrecoverable cyclic edit | Reconcile, validate, and approve | Task-2 gains task-1 and Approve validation succeeds; a cycle keeps the previous revision | `cargo test --locked --lib tc_5031_plan_edit_reconciles_task_depends_on` and `cargo test --locked --bin dmuxai tc_5031_plan_edit_approve_after_cross_task_dep` |
| TC-5032 | FR-5032 | unit | Grill interview turn whose runner fails with `Free usage limit reached` | Finish the interview turn with that error | `turn_running` is false, transcript and state include the error, phase is `awaiting_interview` | `cargo test --locked --bin dmuxai tc_5032_grill_runner_error_fails_immediately` |
| TC-5033 | FR-5033 | unit | Open grill interview cancelled from the dashboard store | Poll the cancel | `graph.phase` is `cancelled`, interview is closed, `run_active` is false | `cargo test --locked --bin dmuxai tc_5033_interview_cancel_clears_graph_phase` |
| TC-5070 | NFR-5070 | unit | UTF-16LE BOM buffer, alternating-NUL UTF-16LE buffer, BOM-less pure-Korean UTF-16LE `지정한 이름의 배포가 없습니다.`, Korean plus `Wsl/Service/WSL_E_DISTRO_NOT_FOUND` text, and plain UTF-8 Korean/English/emoji | Decode `wsl.exe` output | Decoded text matches the original readable string and contains no NUL or BOM; valid UTF-8 input is unchanged | `node --test editors/vscode/test` `tc_5070_wsl_utf16le_decode` |
| TC-5071 | FR-5071 | unit | Workspace URIs `vscode-remote://wsl+Ubuntu-24.04/...`, encoded `wsl%2B`, `\\wsl$\Debian\...`, `\\wsl.localhost\...`; `wsl.exe -l -q` UTF-16LE list; explicit `dmuxai.wslDistro` | Resolve the distro | URI/UNC wins when unset; otherwise the first usable `wsl -l -q` name is used; explicit setting wins; Docker internal names are skipped when another distro exists | `tc_5071_wsl_distro_autodetect` |
| TC-5072 | UX-5072, FR-5071 | unit | Two usable distros and an onboarding/error view | Render the dropdown and apply a selection | The select lists both distros; selection persists `wslDistro` and the next resolve uses that name | `tc_5072_wsl_distro_dropdown_persists` |
| TC-5073 | UX-5074, FR-5075 | unit | Missing WSL binary, auto-install disabled, auto-install failed, and explicit missing `dmuxai.binary` fixtures; mocked async verified install | Render onboarding and click install | Button label is `Install dmuxai in WSL`; target distro is shown; click runs checksum-verified async install without blocking the host, disables a second click, and reconnects on success; explicit `dmuxai.binary` failure hides the button; auto-install disabled still shows it; failure keeps a readable error | `tc_5073_wsl_install_button_reconnects` |
| TC-5074 | FR-5076, FR-5008 | unit | `C:\Users\me\proj` and `/mnt/c/Users/me/proj` | Resolve WSL and Linux runtime commands | WSL maps the drive path to `/mnt/c/Users/me/proj` and returns ok with a non-blocking notice; Linux `/mnt/c` remains refused | `tc_5074_windows_drive_maps_to_mnt` |
| TC-5075 | UX-5073, FR-5071 | unit | `wsl.exe -l -q` empty list and missing `wsl.exe` | Resolve the distro | Result is not ok; the message is readable and includes `wsl --install`; no NUL bytes | `tc_5075_wsl_missing_distro_guidance` |
| TC-5080 | FR-5080 | unit | Assistant Markdown fixtures covering headings, emphasis, inline code, fences, lists, quotes, `---`, links, and tables | Render Markdown to HTML | The output contains the matching semantic elements and escaped text, not the raw markers as the only representation | `node --test editors/vscode/test/markdown.test.js` `tc_5080_sidebar_markdown_elements` |
| TC-5081 | NFR-5083 | unit | XSS fixtures: `<script>`, `<img onerror=...>`, `<svg onload=...>`, `[x](javascript:alert(1))`, `[x](data:text/html,...)` | Render Markdown to HTML | No executable tag or dangerous `href` survives; the payload text is escaped or the link is neutralized | `node --test editors/vscode/test/markdown.test.js` `tc_5081_sidebar_markdown_xss` |
| TC-5082 | FR-5080, UX-5082 | unit | Assistant Markdown with prose paths, backtick paths, a fenced path, a link href path, and a later streaming snapshot | Render the shared sidebar view and Markdown HTML | Prose and inline-code paths stay file links; fenced and href paths stay literal; the updated stream replaces the previous body | `node --test editors/vscode/test/markdown.test.js` `tc_5082_sidebar_markdown_file_links_and_stream` |
| TC-5083 | UX-5081, UX-5084, NFR-5083 | unit | Fenced code HTML, sidebar CSS, CSP markup, and copy wiring | Inspect Copy control, theme CSS, CSP, and clipboard fallback | Each fence has Copy; CSS uses `--vscode-*`; CSP has `default-src 'none'` and no `unsafe-inline` script; copy uses clipboard API or `copyText` | `node --test editors/vscode/test/markdown.test.js` `tc_5083_sidebar_markdown_copy_style_csp` |
| TC-5090 | FR-5090 | unit | Composer markup, paste helper, and a PNG clipboard fixture | Paste an image, then remove it | The strip shows a thumbnail and `×`; remove drops that image; text-only paste is ignored by the image helper | `node --test editors/vscode/test/*.test.js` `tc_5090_clipboard_image_paste_preview_and_remove` |
| TC-5091 | UX-5091 | unit | Composer markup and a local PNG file fixture | Attach-button pick and drop | The image joins the pending strip; a `.txt` pick is refused | `tc_5091_attach_button_picks_local_images` |
| TC-5092 | FR-5092, INT-5093, UX-5097 | unit | Temp workspace, PNG bytes, Linux and WSL writers, mock dashboard | Send text+image and image-only, including WSL write | Prompt body has attachment names; WSL path is a Linux `/…/.dmuxai/attachments/web-….png` path; empty send without images posts nothing | `tc_5092_send_text_and_image_including_wsl_path` |
| TC-5093 | NFR-5094, FR-5090 | unit | PDF bytes, oversized PNG, and a claimed `image/png` with non-image bytes | Validate on the composer helper and the host | Both sides refuse with readable errors; no file is written | `tc_5093_rejects_non_image_and_oversized_files` |
| TC-5094 | NFR-5095, BR-5096, NFR-5098 | unit | Sidebar CSP, stale attachment fixture, MCP tool list source | Render CSP, prune, inspect tools | CSP keeps `default-src 'none'` and adds preview `img-src`; files older than 24h are removed; MCP tools stay unchanged | `tc_5094_csp_prune_and_mcp_tools_unchanged` |
| TC-5095 | INT-5093, BR-5096, NFR-5070 | unit | Resolved non-Ubuntu distro, async fake WSL writer, mixed attachment directory, UTF-16LE `wsl.exe` error buffer | Write, prune, and decode a WSL attachment error | The write uses the resolved distro; `tee`/`find` run asynchronously; cleanup args include only `web-*`/`clip-*`/`attach-*`; a UTF-16LE Korean error is readable and has no NUL bytes | `tc_5095_wsl_attachment_distro_async_cleanup_and_decode` |
| TC-5100 | UX-5100, NFR-5103 | unit | Attached dashboard URL `http://127.0.0.1:8787` and a mapper that rewrites it to `http://localhost:54321` | Open the dashboard | Parse, then `asExternalUri`, then `openExternal` run in that order; `openExternal` receives the rewritten URI | `node --test editors/vscode/test/*.test.js` `tc_5100_open_dashboard_uses_as_external_uri` |
| TC-5101 | UX-5101 | unit | `asExternalUri` rejects; then a second case where fallback `openExternal` also fails | Open the dashboard | First case opens the original URI; second case shows a readable error naming the URL; neither case rejects the caller | `tc_5101_open_dashboard_as_external_uri_fallback` |
| TC-5102 | FR-5102 | unit | Missing client URL and empty URL | Open the dashboard | Error is `No live DmuxAI dashboard is attached.`; mapper and `openExternal` are not called | `tc_5102_open_dashboard_requires_attached_url` |
| TC-5103 | UX-5100, NFR-5103 | unit | Sidebar markup, webview script, and extension command source | Read Dashboard and graph details open paths | `Dashboard ↗` and `상세 ↗` post `openDashboard`; the host command uses `asExternalUri` before `openExternal`; MCP tool names stay unchanged | `tc_5103_dashboard_open_paths_use_external_uri` |

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| Persistence | No schema change | Remove the extension | TC-5012 |
| Provider protocol | Unchanged | Unchanged | TC-5012 |
| Security / permissions | Sidebar human clicks may `plan_decision`. MCP and Cursor chat cannot approve. Tokens stay in the extension host. File links open only inside the active worktree. Assistant Markdown is sanitized: raw HTML is escaped and only `http:`, `https:`, and `mailto:` links are clickable. Image bytes are sniffed and written only under the workspace attachments directory with generated names | Do not weaken dashboard auth or the webview CSP. Block path traversal, symlink escape, and script injection from transcript text. Do not pass image bytes through a shell command string | TC-5005, TC-5010, TC-5011, TC-5027, TC-5081, TC-5083, TC-5093 |
| Platform | Linux native; Windows only through WSL. `wsl.exe` output is decoded as UTF-16LE or UTF-8. Unset `dmuxai.wslDistro` auto-detects. Windows-drive folders map to `/mnt/<drive>`. WSL image writes use `wsl.exe` stdin into the Linux workspace attachments directory. Dashboard open uses the editor external-URI mapping so WSL/SSH loopback URLs can reach the host browser | Refuse native Windows. Linux runtime still refuses Windows-mounted paths. A mapping failure falls back or shows a readable error | TC-5008, TC-5070, TC-5071, TC-5074, TC-5092, TC-5100, TC-5101 |

## 7. Implementation plan

See [PLAN-cursor-sidebar-mcp.md](../plans/PLAN-cursor-sidebar-mcp.md) and
[TASKS-cursor-sidebar-mcp.md](../tasks/TASKS-cursor-sidebar-mcp.md).
Issue #505 follow-up: [PLAN-wsl-sidebar-onboarding.md](../plans/PLAN-wsl-sidebar-onboarding.md)
and [TASKS-wsl-sidebar-onboarding.md](../tasks/TASKS-wsl-sidebar-onboarding.md).
Markdown follow-up: [PLAN-cursor-sidebar-markdown.md](../plans/PLAN-cursor-sidebar-markdown.md)
and [TASKS-cursor-sidebar-markdown.md](../tasks/TASKS-cursor-sidebar-markdown.md).
Image paste follow-up: [PLAN-cursor-sidebar-image-paste.md](../plans/PLAN-cursor-sidebar-image-paste.md)
and [TASKS-cursor-sidebar-image-paste.md](../tasks/TASKS-cursor-sidebar-image-paste.md).
Issue #512 follow-up: [PLAN-cursor-wsl-dashboard-external-uri.md](../plans/PLAN-cursor-wsl-dashboard-external-uri.md)
and [TASKS-cursor-wsl-dashboard-external-uri.md](../tasks/TASKS-cursor-wsl-dashboard-external-uri.md).

| Order | Change | Files / modules | Requirement IDs | Verification |
| --- | --- | --- | --- | --- |
| 1 | Spec, plan, tasks | `docs/specs`, `docs/plans`, `docs/tasks` | all | `python3 scripts/check-spec.py docs/specs/SPEC-cursor-sidebar-mcp.md` |
| 2 | Extension runtime, session, MCP config, sidebar, binary resolution/install | `editors/vscode` | FR-5000..UX-5009, NFR-5011, FR-5014 | `node --test editors/vscode/test` |
| 3 | Cursor MCP handshake against the real binary, and TC-5014 link to the binary install tests | `tests/editor_cursor.rs` | INT-5007, BR-5010, NFR-5012, FR-5014 | `cargo test --test editor_cursor` |
| 4 | Header badges, worktree sections, mini graph bar, and action-error persistence | `editors/vscode`, `tests/editor_cursor.rs` | UX-5015, UX-5016, UX-5017, UX-5018 | `node --test editors/vscode/test/cursor-sidebar.test.js` |
| 5 | Docs | README, `docs/API.md`, CHANGELOG | INT-5006, UX-5015, UX-5016, UX-5017, UX-5018 | spec gate |
| 6 | Split Worktrees and Chat views, hide missing worktrees, compact narrow layout, fully hide the error banner | `editors/vscode`, `tests/editor_cursor.rs` | UX-5019, UX-5020, UX-5021, UX-5022 | `node --test editors/vscode/test/cursor-sidebar.test.js` |
| 7 | Unified two-column sidebar, responsive rail/drawer, and editor-tab panel | `editors/vscode`, `tests/editor_cursor.rs` | UX-5019, UX-5023, UX-5024, UX-5025 | `node --test editors/vscode/test/cursor-sidebar.test.js` |
| 8 | Clickable file paths in chat and Plan text that open in the IDE | `editors/vscode`, `tests/editor_cursor.rs` | UX-5026, UX-5027 | `node --test editors/vscode/test/cursor-sidebar.test.js` |
| 9 | Sidebar spec-review and interview gates, plus immediate runner error failure | `editors/vscode`, `src/agent/custom.rs`, `src/app.rs` | UX-5028, UX-5029, FR-5030 | `node --test editors/vscode/test/cursor-sidebar.test.js` and `cargo test --locked --bin dmuxai tc_5030_runner_error_fails_immediately` |
| 10 | Plan Edit dependency reconcile, grill runner fail-fast, interview Cancel graph phase | `src/graph/plan_doc.rs`, `src/app.rs` | FR-5031, FR-5032, FR-5033 | `cargo test --locked --bin dmuxai tc_5031 tc_5032 tc_5033` |
| 11 | WSL UTF-16LE decode, distro auto-detect and dropdown, sidebar install button, Windows-drive `/mnt` mapping | `editors/vscode`, `tests/editor_cursor.rs` | NFR-5070, FR-5071, UX-5072, UX-5073, UX-5074, FR-5075, FR-5076, FR-5008 | `node --test editors/vscode/test/*.test.js` |
| 12 | Render sanitized Markdown in assistant sidebar messages, keep file links, add Copy and theme styles | `editors/vscode`, `tests/editor_cursor.rs` | FR-5080, UX-5081, UX-5082, NFR-5083, UX-5084 | `node --test editors/vscode/test/*.test.js` |
| 13 | Sidebar image paste, attach, WSL-readable delivery, validation, and prune | `editors/vscode`, `src/web/server.rs`, `src/app.rs` | FR-5090..NFR-5098 | `node --test editors/vscode/test/*.test.js` |
| 14 | Open Dashboard / graph details through `asExternalUri` before `openExternal` | `editors/vscode`, `tests/editor_cursor.rs` | UX-5100, UX-5101, FR-5102, NFR-5103 | `node --test editors/vscode/test/*.test.js` |

## 8. Review and test exit criteria

- [ ] All Must requirements map to passing evidence.
- [ ] The diff has been reviewed against scope and non-goals.
- [ ] Required Rust checks pass: format, all targets test, and clippy.
- [ ] External-provider smoke tests are marked run, skipped, or blocked with a
  reason; skipped is never reported as passing.
- [ ] `../reviews/REVIEW-cursor-sidebar-mcp.md` records commands, result, residual risk, and rollback
  notes. Image paste follow-up: `../reviews/REVIEW-cursor-sidebar-image-paste.md`.
  Dashboard external URI follow-up: `../reviews/REVIEW-cursor-wsl-dashboard-external-uri.md`.
