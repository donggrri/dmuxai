# Changelog

All notable changes to dmuxai are listed here. Versions follow
[Semantic Versioning](https://semver.org/) (see
[Versioning](docs/RELEASE-PROCESS.md#versioning)); dates are Asia/Seoul.

## Unreleased

### Changed

- Cursor and VS Code sidebar and full view label the left rail `Projects (N)` and use `project` in the rail toggle, `+ New in this project`, empty states, and file-open errors. Internal worktree message types and the server API are unchanged (issue #541).

### Added

- Cursor and VS Code show a live DmuxAI status-bar badge with waiting and running counts, including before the sidebar is opened. Workflow-confirm waits count as waiting. Waiting conversations sort first, **DmuxAI: Go to waiting conversation** jumps or opens a picker, and **DmuxAI: Send Selection to DmuxAI** inserts `@path#L` references into the composer without sending them. Sidebar conversation rows are separated cards, and filenames such as `a..b.rs` stay valid workspace references (issue #539).
- Codex runner status now reports install, version, and login state on `dmuxai runners status`, `GET /api/runners/status`, and the Runners panels. The probe runs `codex --version` and `codex login status` only, and a not-logged-in Codex row hints `codex login` or headless `codex login --device-auth`. grok status probing is unchanged (issue #535).
- Cursor sidebar and full view show a `/` slash-command palette from `session.commands`, including `/workflow`. Keyboard and click selection work in the narrow sidebar and the full view (issue #536).

### Fixed

- Cursor extension `POST /api/prompt` sends human composer headers so `/plugin` is accepted. Slash commands during interview, plan, and SPEC-review gates are forwarded instead of being treated as answers. Dashboard `/agent`, `/conversations`, and `/details` leave usage lines, leading spaces and mixed-case command names still run, workflow opt-in shows Yes/No in the extension, and `/quit` in web or extension chat does not stop `dmuxai --web` (issue #536).

## [0.5.301] - 2026-12-22

### Changed

- Cursor sidebar and full view use the main chat composer for interview answers, interview confirm, plan approval, and SPEC review. Gate cards no longer open a second textarea. A waiting interview round keeps the agent Q1/Q2 message and does not repeat those questions as a `SYSTEM` `Grill round` block (issue #524).

- Default graph runs confirm the SPEC summary and the execution plan together at the interview confirm step. After that confirmation, execution starts without a separate plan-approval stop or SPEC-review stop. `--strict-review`, `interview confirm --revision`, or a revision note keeps both gates. `--plan-only` and plans that did not come from an interview confirmation are unchanged (issue #519).

### Fixed

- Cursor full view and sidebar route each graph step's live tool logs and agent output into that `step-N` view. Main chat keeps high-level progress and no longer fills with `DMUXAI_REPLAN` prompts, `read_file` / `run ...` logs, or verbose step replies. Transcript rows carry `node_id`; older transcripts still group by `Graph node <id> via ...` (issue #526).
- Cursor sidebar interview confirmation no longer turns uncreated `SPEC`/`PLAN` paths into clickable links that fail with `File not found`. The confirmation card marks those paths as created after Confirm, and a leftover click shows that the file is created after interview confirmation. After Confirm writes the files, the same paths open in the editor, including when Cursor and WSL `dmuxai` disagree on `/mnt/<drive>`, Windows drive, or `\\wsl.localhost` / `\\wsl$` path form (issue #525).
- Cursor sidebar interview confirm shows **Confirm interview & plan** with Confirm, Cancel, and an optional revision field. The answers stage no longer shows Confirm while `canConfirm` is false. The waiting badge names the phase (Interview, Confirm Plan, Plan Approval, SPEC Review) and the graph status line no longer repeats the raw phase. Plan and confirm cards omit the internal `Approved interview SPEC` instruction. Sending an interview answer clears the input, and moving from answers to confirm does not reuse that answer as a revision note (issue #519).
- Spec-first no longer treats casual chat, acknowledgements, and observations such as `좋아 그러면 다른 에이전트가 대화 나눈거를 잘 파악하는구나` as a write run. Interactive TUI, web, and Cursor sidebar sessions ask `이 요청으로 SPEC을 작성하고 기능 구현을 진행할까요?` before writing `docs/specs/SPEC-*.md`; `아니` / `좀만 나중에` / `그냥 설명만 해줘` / `SPEC 없이 바로 구현해줘` leave no SPEC file. A slash command, New, conversation switch, or Cancel clears a pending confirmation, and `/plan` asks the same question. Headless `dmuxai run` stays automatic (#511).
- Cursor sidebar chat keeps the transcript scroll position across idle polls and streaming updates while the user is reading earlier messages, and only follows the bottom when the viewport is already near it. Programmatic redraws no longer treat synthetic scroll events as the user leaving the bottom (issue #513).
- Cursor sidebar **Dashboard ↗**, graph **상세 ↗**, and **DmuxAI: Open dashboard** map the dashboard URL with `vscode.env.asExternalUri` before opening it, so a Windows Cursor WSL remote can forward the loopback port to the host browser (issue #512). If mapping fails, the extension falls back to the original URL or shows a readable error.
- Cursor extension on Windows decodes `wsl.exe` UTF-16LE stdout/stderr (including Korean locale text) without NUL bytes or mojibake, auto-detects the WSL distro when `dmuxai.wslDistro` is empty, and maps a Windows-drive workspace to `/mnt/<drive>` with a non-blocking performance notice (issue #505).
- Cursor sidebar **Install dmuxai in WSL** runs the verified download asynchronously so the extension host stays responsive, and the button stays hidden when an explicit `dmuxai.binary` path is missing.

### Added

- Cursor sidebar and full view add a **Runners** header button that opens an in-extension panel for runner install/login status and enable switches. The panel uses `GET /api/runners/status` and `POST /api/runners/enabled` through the extension host, refreshes with `다시 확인` (`refresh=1`), and updates the composer Agent/Model dropdowns from `/api/state` after a toggle (issue #531).
- Cursor sidebar and full view can switch between `채팅` and `할일` (issue #530). The Todos tab lists the current workspace Todos and Decision Board items, including pending Board rows, with `전체 / 진행 중 / 대기 / 완료` filters. A row expands detail; a Board item can open its linked session through the worktree rail. `실행` posts the existing Todo or Board run APIs through the extension host, then returns to chat. Dashboard tokens stay in the host. Chat text or Todo titles that mention `Authorization`, `Bearer`, or `base_url` no longer clear the list.
- `/spec <prompt>` starts an interactive spec-first run without the pre-SPEC confirmation question (issue #511).
- Cursor extension full view (issue #518): **↗ 넓게 보기** and **DmuxAI: Open full view** open the sidebar session in an editor tab. The sidebar and the tab stay in sync. A top-right phase stepper shows interview, plan, implement, test, and review with the active agent. The narrow sidebar uses a compact badge and a collapsible sub-task tree. Main shows the planning conversation; a sub-task shows that step's directive, log, and changed-files card.
- Cursor sidebar shows the files each agent changed (issue #517). Under an agent reply, a collapsible `변경된 파일 (N) +X -Y` card lists only that turn or graph step, with `M` / `A` / `D` and `+N -M`. A summary bar above the composer stays visible while the transcript scrolls (`N files changed +X -Y`), with an agent badge per editor and `전체` / agent filters when two or more agents edited files. `cursor-agent`, `agent`, and `cursor` share the `cursor-agent` badge. Clicking a row opens the file; `Diff` opens the editor diff of `HEAD` against the working tree. The data is the existing `GET /api/docs/changes` payload. No new MCP tool.
- Cursor sidebar chat distinguishes user cards, agent badge/body rows, and compact system logs, and shows a `↓ 최신으로` button when auto-scroll is paused (issue #513).
- Cursor sidebar WSL onboarding: a distro dropdown when several distros are installed, readable `wsl --install` guidance when none are, and an **Install dmuxai in WSL** button that verifies the GitHub Release binary and reconnects the sidebar session.
- Cursor sidebar assistant messages render sanitized Markdown (issue #507, SPEC-cursor-sidebar-mcp FR-5080..UX-5084): headings, emphasis, lists, quotes, rules, links, tables, and fenced code with Copy. Raw HTML is escaped, only `http:` / `https:` / `mailto:` links stay clickable, and workspace file paths remain openable outside fenced blocks and hrefs.
- Cursor sidebar composer accepts clipboard image paste (`Ctrl+V` / `Cmd+V`), an attach button, and drag-and-drop for PNG/JPEG/WebP/GIF. Thumbnails can be removed before send. Images are written to `<workspace>/.dmuxai/attachments/` (through WSL on Windows) and posted with the existing dashboard attachment names so the agent can read a Linux path. Files over 10 MiB and non-images are refused. Attachments older than 24 hours are pruned (issue #508).

## [0.5.3] - 2026-12-21

### Docs

- [docs/CORE.md](docs/CORE.md) classifies shipped and planned behavior (core, built-in dashboard plugin, plugin candidate, planned plugin, on hold, deprecated). README and [docs/API.md](docs/API.md) now describe `--requester` / `--request-note` and how run status `abandoned` appears in `runs`, `runs list`, and `runs show`.

### Fixed

- Plugin trust, install, and untrust refuse with exit 2 inside a dmuxai PTY or when `DMUXAI_RUN_ID` / `DMUXAI_PLUGIN_NAME` is set (PR #501, #451). `term open --env` cannot clear `DMUXAI_AGENT_PTY`. `plugin doctor` detects a hand-edited `trusted-plugins.json` (sidecar plus in-file digest) and those records are not executed.

### Added

- Cursor sandbox check and workspace-boundary guard (PR #503, issue #486, SPEC-cursor-sandbox-workspace-guard): write runs warn when Cursor `--sandbox enabled` is not live-verified (`unverified` when only static host heuristics pass); `runners` / `status` show the sandbox status; destructive `rm`/`mount` outside the workspace fail the turn, including pipes, shell wrappers, `cd`, `xargs`, and symlink escapes; spec, implement, and test node prompts tell the agent to stay inside the workspace.
- Cursor-first editor extension (`editors/vscode`, SPEC-cursor-sidebar-mcp): a sidebar chat that attaches to the live `dmuxai --web` session, plus Cursor MCP registration for the shipped `dmuxai mcp` server. Windows uses WSL. No new MCP tools.
- Cursor sidebar UX: header `awaiting_approval` / `running` badges, `Dashboard ↗`, collapsible worktree conversation sections, a one-line graph status bar, and action errors that survive the one-second poll.
- Cursor sidebar layout: Worktrees and Chat are separate views that share one session. Inactive missing worktrees are hidden, the error banner hides completely when dismissed, and narrow sidebars keep one-line headers.
- Cursor sidebar unified layout: one DmuxAI view with a left worktrees rail and right full-height chat, a 480px rail/drawer breakpoint, and **DmuxAI: Open Panel** for the same UI in an editor tab.
- Cursor sidebar chat and MCP bridge (PR #500, SPEC-cursor-sidebar-mcp): `awaiting_spec_review` shows spec path links with Approve / Edit / Reject; `awaiting_interview` shows the current questions, `yes`, Send, Confirm, and Cancel, and composer Send answers the interview. Plan Edit copies a cross-task step dependency onto the task `depends_on` and revalidates before saving so Approve no longer 409s. A grill interview runner error fails immediately, leaves `turn_running`, and surfaces the message; interview Cancel sets `graph.phase` to `cancelled` and clears `run_active`. Chat messages and Plan/approval text render workspace file paths as clickable links.
- Same agent, several conversations (#476, SPEC-per-conversation-sessions): `[agents] max_sessions_per_agent` (default 3, range 1..8) lets one agent run in that many conversations at once, each with its own session. At the limit a new conversation is told to wait or pick another agent. An extra session idle for 10 minutes is stopped; the startup session is not.
- `/debug <bug>` in the TUI slash list and the dashboard Ctrl+K palette (issue #484): one quiet run on the selected agent, like `/direct` (no judge, no planner, no spec-first expansion), with a built-in prompt that reports reproduce, root cause, minimal fix, and verify.
- Web chat shows what each agent turn changed, GitHub style (issue #485, SPEC-chat-turn-diff): the document card under a reply gets an `N files changed +X −Y` summary, green `+N` / red `−M` per file, and a per-file toggle that expands the turn's own diff inline (added lines green, removed red). Computed from git tree snapshots at turn start and end (pre-existing edits excluded), masked, capped at 256 KiB per turn, binary files marked; new `GET /api/docs/changes/patch`. Non-git workspaces keep the file list only.
- Board notify event `waiting_decision` (issue #470, SPEC-board-waiting-alert): while `dmuxai --web` is running, a `needs_decision` item with no decision, a grill-interview round waiting for an answer, or a pending spec review, notifies the existing `[board]` command or webhook after `waiting_alert_minutes` (user config, default 10, `0` off, max 10080). One alert per item version, interview round, or spec-review round (`kind` `spec_review`). The event only informs; decisions stay human-only. Feedback text is not included.
- Board item modal: 계획 세우기 drafts a plan for cards without one, and the card modal keeps Approve plus a more menu and one adaptive composer button (#468).
- `/plugin` slash command (SPEC-plugins PR 2c, FR-4564..FR-4569): `new`, `edit`, `list`, `info`, `install`, `enable`, `disable`, and `check` from an interactive composer. `new` and `edit` run one agent turn in `$XDG_DATA_HOME/dmuxai/plugin-src/<name>/`, commit locally, and install the plugin untrusted with `enabled = false` until `dmuxai plugin trust` on a terminal. Chat does not trust, remove, or `check --run`.
- `/plugin` on `POST /api/prompt` runs only for a browser composer (`Sec-Fetch-Site: same-origin` and an `Origin` of `http://{Host}`). Curl, a requester tag, follow-up edits, and `todo run` get "`/plugin` is only available in an interactive composer". `X-Dmuxai-Client` does not decide this. Headers can be forged locally; trust stays on a TTY (OQ-4521).
- Plugin author kit (SPEC-plugins PR 2b): `dmuxai plugin new` writes a command or hook skeleton, and `dmuxai plugin check [--run]` validates it from a temporary copy without trusting or installing it. `docs/PLUGINS.md` is the author guide. `examples/plugins/hello-command` and `examples/plugins/notify-hook` are exercised by tests. Service plugins are not available to third-party authors yet.
- `@run:<id>` and `@conv:<id>` cite a run or conversation from `dmuxai run`, the TUI, and `POST /api/prompt`. A unique prefix of at least 4 characters resolves; at most 3 references are injected, each clipped to 4000 characters and the block to 12000. The agent sees a masked summary; the stored turn keeps the typed text. The TUI `@` picker inserts a reference. `@<path>` is unchanged (SPEC-session-ref FR-4480..FR-4491).
- Plugin runtime (SPEC-plugins PR 2a): `dmuxai plugin list|info|trust|untrust|enable|disable|doctor`, lazy discovery under the user plugin directory, tree-hash trust with a private execution snapshot, and a cleared child environment. Third-party plugins run with the user's rights and are not sandboxed. When `DMUXAI_PLUGIN_NAME` is set, `run` / `todo run` tag the requester `plugin:<name>` unless `--requester` is given, and approval commands exit 2.
- `dmuxai plugin install <path|tarball|git-url>` and `dmuxai plugin remove <name>` (SPEC-plugins PR 2a', FR-4548, FR-4508): copy a directory, `.tar`/`.tar.gz`/`.tgz`, or `https://`/`ssh://` git URL into the plugin directory after rejecting `..`, absolute paths, escaping symlinks, hardlinks, device/FIFO/socket files, setuid/setgid, an outside `exec.command[0]`, and trees over 64 MiB or 4096 files. Git clone uses `--` before the URL, `--depth 1`, no submodules, `core.hooksPath=/dev/null`, and `protocol.allow` limited to https/ssh (`file://`, `ext::`, and a leading `-` are refused). The plugin is installed untrusted (TTY trust prompt, or `dmuxai plugin trust <name>`). `--replace` is required to overwrite and is refused while `DMUXAI_RUN_ID`, `DMUXAI_PLUGIN_NAME`, or `DMUXAI_AGENT_PTY` is set. Sources on `/mnt/<letter>/` are refused. `remove` deletes the directory, the trust record, and `[plugins.<name>]`.
- `dmuxai run --requester NAME --request-note TEXT` (env `DMUXAI_REQUESTER` / `DMUXAI_REQUEST_NOTE`; flags win) labels a run with who asked for it and why, for external orchestrators such as Grok Bot. Both are stored in the run manifest (requester `^[a-z0-9][a-z0-9_-]{0,31}$`, `owner` refused; note at most 280 chars, one line, secret-masked), appear in the `--json` outcome, `runs list [--requester R]`, `runs show` and `GET /api/runs`, and never reach agent prompts (SPEC-grokbot-panel FR-4450..FR-4452, PR 1 of the Grokbot panel).
- `dmuxai memory context|search|list|pending|propose` (any caller) and a write lane `memory add|edit|remove --requester R` for requesters listed in the user config `[memory] trusted_requesters` (default empty; ignored in a workspace config; refused inside dmuxai agent runs). The lane writes entries directly and logs `{ts, requester, op, target, id}` to `queue/lane-log.jsonl`; everyone else can only propose, and proposals now record `proposedBy`. Secret filter and size limits are unchanged; no MCP changes (SPEC-grokbot-panel FR-4459..FR-4463, PR 2 of the Grokbot panel).
- **Docs: Grokbot panel as a plugin (SPEC-grokbot-panel FR-4495..FR-4499, docs only):** the Grokbot dashboard panel will be an official `grokbot` plugin (service kind) fed by a read-only Host API and shown in a dashboard panel slot, not a core feature; no `/api/grokbot` in core. The spec lists what the plugin runtime and Host API must provide; new `docs/GROKBOT.md` describes the CLI loop, the shared state base for wrappers such as `run-orch.sh`, and the shared-memory rules; the VISION memory principles mention the Grok Bot-managed write lane.
- Dashboard layout (#471, SPEC-dashboard-settings-sidebar FR-4580..FR-4584): Settings and the workspace status (status, workspace, source, rev, live) move from the top bar into the left sidebar footer; the workspace folder path is hidden until `Alt+W` or the Show path button; the sidebar is pinned open from 1024px wide (Esc no longer closes it; the choice is stored under `dmuxai.sessions.pin.`).

### Plugin protocol

- No protocol element is deprecated in this version.

### Fixed

- Spec-first `test_command` no longer hangs after timeout or a normal exit when a descendant ignores SIGTERM and holds stdout/stderr. After a 200 ms grace window the process group is SIGKILLed, leftover descendants are cleaned up, and output-tail join is bounded (PR #502, #465, SPEC-test-gate-process-group).
- Two conversations on one agent no longer share lifecycle or stall state (#476): each turn writes its own `completed` (and `error` / `cancelled`), one conversation's output does not reset the other's stall timer, a `stalled` event names that conversation, and a finished turn does not emit `stalled`. `dmuxai status` stays `running` while any of that agent's conversations is still active. A tool-progress event for a turn that already finished is dropped, and ending a turn removes its stall entry. A legacy no-id `started` does not keep status `running` once an id-bearing turn exists. Cancel, a runner crash, quit, and the end of a graph write a terminal event for each open turn.
- cursor-agent tool calls now count as runner output, so busy runs are no longer reported stalled; Run detail collapses consecutive heartbeat rows (#479).
- Headless runs stopped by a spec review now report error_kind `spec_rejected`, `spec_review_timeout` or `spec_review_cancelled` (#482).
- Graph runs no longer start a replan for failures a new plan cannot fix (runner not installed, runner not allowed, spec gate violations) (#483).
- Headless plan gate (exit 7) text output now shows the plan hash, step ids/runners, the approve command and a warning for fallback plans; JSON sets error_kind `plan_approval_required` (#481).
- Pending spec reviews now show on the dashboard Board (My decisions) whatever the workspace or graph phase, with Approve / Request changes / Reject, a Board nav count badge that updates while the Board is closed, and an `Open in Board` link in the Runs detail. A review whose run is gone is marked Orphaned and can only be dismissed (`cancelled`); a dead run is never resumed. `GET`/`POST /api/spec-reviews` take `?scope=all` and the `dismiss` verdict (#472, SPEC-spec-review-gate FR-4600..FR-4602, UX-4600).
- Request changes on a pending spec review (Board card or chat card) now opens the Chat view and uses the main composer in a spec-change-request mode (chip with cancel, multi-line, confirmation in chat) instead of a small inline textarea; Approve and Reject are unchanged (#472, SPEC-spec-review-gate FR-4603, UX-4601).
- Headless `run` no longer exits 0 without running when a grill interview is open. A failed interview turn exits 1 with the runner error and a hint that running the same command starts a new interview, and that turn's interview file is removed. Exit 8 names other interviews in the workspace that are still open (`dmuxai interview show <id>`) (#480).
- Spec-first no longer turns greetings, short prompts and read-only requests (explain, summarize, list, 설명, 요약) into a spec → implement → test graph, also with `--agent` (#478).
- Board item modal no longer hides under the open sessions sidebar (#467).
- Runs whose dmuxai process died no longer stay `running` or `awaiting_approval` forever (#446, SPEC-abandoned-runs). `runs list`, `runs show`, `/api/runs` and `serve` start now mark them with the new terminal status `abandoned` (`error_kind: "abandoned"`). Liveness is the PID plus the process start time (new optional manifest field `pid_start_time`, Linux), so a reused PID does not keep a dead run alive; old manifests without a start time are only abandoned when the PID is gone and the last progress is over 1 hour old; on non-Linux nothing is abandoned. An `awaiting_approval` run is abandoned only when a newer request in the same workspace and conversation replaced it or its pending plan is invalid; exit 7 followed by `--approve-plan-id` is unchanged. Compatibility: older dmuxai binaries cannot read an `abandoned` manifest (`invalid run status`); they skip it in lists and `prune` keeps it.

### Tests

- `src/graph/spec_first.rs`: `tc_3518_test_command_drains_large_output_and_emits_heartbeats` prints the tail marker last on both stdout and stderr. The two streams share one 8 KiB tail and their order is not guaranteed, so a marker on one stream could be pushed out by the other (#465 tracks the process-group kill gap found while reviewing it).

## [0.5.2] - 2026-12-03

### Added

- `dmuxai self-update [--check] [--version X.Y.Z] [--force] [--json]`: downloads the latest (or a pinned) GitHub release asset for x86_64 Linux (musl), verifies it against `SHA256SUMS` (fails closed), and atomically replaces the running executable; `--check` only compares versions (exit `0` up to date, `10` update available). No new dependencies (SPEC-self-update FR-4400..FR-4409).
- `docs/RELEASE-PROCESS.md` has a Versioning section (plain `MAJOR.MINOR.PATCH`, tag `vX.Y.Z`, no zero-padding).

### Changed

- Dashboard chat: the agent/model chip and effort/route select sit in a row above the rounded input box, so the textarea uses the box's full width and can auto-grow; Attach, Stop and Send stay in the box's bottom row (SPEC-dashboard-settings-ux FR-4410, t843u).

### Fixed

- Grill interview numbering: question numbers continue across rounds (round 2 starts at `Q6`), so the dashboard card now labels questions `Q{n}` instead of a list restarting at 1, the placeholder shows the real numbers, and answers accept the real numbers plus `1..k` by position in the current round as a fallback (before, `1 yes` in round 2 silently became one note) (SPEC-grill-interview FR-3930).
- Grill interview card with many questions: the question list scrolls inside the card, so the header, answer box and buttons stay in view above the composer (SPEC-web-grill-card-palette-board FR-4012).
- Grill interview answer box: a hint (and the composer placeholder while a round waits) says that a bare `yes` accepts every recommendation and other text without numbers is one round note (SPEC-grill-interview FR-3931).
- CLI: writing to a closed stdout pipe (`dmuxai interview show <id> | head`) ends quietly instead of panicking with "Broken pipe" (SPEC-grill-interview FR-3932).
- Dashboard grill interview: the Grill interview card now sits at the end of the chat, directly above the composer, and is brought into view for each new round (it used to stay under the first prompt, thousands of pixels above the composer), and plain text typed in the composer while a round waits is sent as that round's answer instead of failing with "a grill interview is open" (SPEC-web-grill-card-palette-board FR-4010, FR-4011).
- README "Linux / WSL release binary" install steps used `VERSION=v0.5.0` and `dmuxai-v0.5.0-...` file names, but release assets are named without the `v`; the example now uses `VERSION=0.5.1` with `/releases/download/v${VERSION}/dmuxai-${VERSION}-...` (SPEC-first-run FR-816).
- Doc test `tc_4409` accepts the `self-update` changelog entry under the version heading after it leaves Unreleased (SPEC-self-update FR-4409).

## [0.5.1] - 2026-12-02

### Added

- Dashboard: pick the agent (and optional model) for board card Send / Ask & revise plan and file chat Ask / Edit; options are the enabled runners, `*-fast` models are refused, the last choice is remembered per workspace, and quota/login errors suggest switching agents (SPEC-dashboard-agent-pick FR-4310..FR-4315, #430).
- Run diff artifact (SPEC-run-diff-artifact, #328): headless runs record workspace changes as `diff.patch` plus manifest `diff` (diffstat, capped file list, optional masked patch); disable with `[runs] capture_diff = false`. `dmuxai runs show` gains a `Changes:` block and `--patch`; MCP `runs_show` accepts `include_patch`; HTTP adds `diff` on `GET /api/runs/{id}` and `GET /api/runs/{id}/patch` (`text/plain`); dashboard Runs detail shows Changes with a View patch toggle.

- Web model menu & TUI picker: add user-config-only `[models] hide_flash = true` (default `false`) to hide flash models from the model menu (including after **Load models**) and TUI F2 picker without changing the existing fast-model block policy (SPEC-open-model-lists FR-3921, #400).
- Web Diff view: `GET /api/docs/changes` now includes uncommitted `working_tree` changes (staged, unstaged, and untracked against `HEAD`), and the Diff view displays a separate **Working tree (uncommitted)** section instead of "no agent changes yet" when uncommitted edits exist (SPEC-docs-preview FR-3920, #404).

- Grill interview before planning (SPEC-grill-interview FR-3900..FR-3917): every graph run that enters planning (complex verdict, `/plan`, `--plan-only`, board intake) first interviews the human in the Matt Pocock `grilling` style (built-in skill, MIT, at most 5 rounds), then writes `docs/specs/SPEC-<slug>.md` and `docs/plans/PLAN-<slug>.md` from the confirmed answers; Plan review and Spec review approve those docs and execution is bound to their hashes. TUI panel and `/interview`, dashboard card (`/api/interviews`, human headers required to answer or confirm; view-only in `serve`), headless exit `8` (`error_kind: "interview_required"`) with `dmuxai interview show|answer|confirm|continue`, `run --interview <id>`, `--no-grill` and `[workflow] grill_interview = "on"|"off"`. Board intake keeps `planning.state = interviewing` on exit 8, emits `interview_requested` / `interview_confirmed` (with the round's questions and recommended answers) and links the written docs on the item; `runs show` prints the interview hint and SPEC/PLAN links. Manager bots relay the human's verbatim answers with `dmuxai interview answer <id> --relayed --source-ref <ref>` or MCP `interview_answer_relay` (stored as `relay:<bot>`, shown on the board thread; the next round is asked at once); MCP adds read-only `interview_show`, and accepting recommendations, wrapping up and confirming stay human-only.

### Changed

- Dashboard chat: the button row above the chat is reduced to Cancel (while running) and a ⋯ menu with Status, Details, Share and Commands (Ctrl+K); New moved to "+ New conversation" at the top of the sidebar session list, and Quit moved to Settings › General with the same confirm dialog (SPEC-chat-toolbar-move FR-4330..FR-4334, #435).
- Dashboard: a **Settings** button opens a Settings view with tabs (General: theme, accent, reset layout; Agent picks; Runners; Memory; Skills; System prompts), and the left sidebar becomes navigation (Chat, Board, Graph, Runs, Diff, All projects above the session list, open by default on wide screens); the top bar is now sidebar toggle, Workspace, Settings and the More menu is gone (SPEC-dashboard-settings-sidebar FR-4320..FR-4327, #433).
- Dashboard: the board card dialog now uses most of the screen (`min(1600px, 90vw)` x `90vh`) and its work-session log and chat scroll inside it (SPEC-dashboard-agent-pick FR-4316, #431).
- MISSION model policy: Cursor may run any non-fast model the user picks (Sonnet, Opus, Gemini Neon, flash models, etc.); `composer-2.5` stays the default for graph nodes, subagents, routing and repo graph files, and `*-fast` stays blocked. Docs only; the runtime policy already allowed this (SPEC-model-policy FR-310, FR-2180).

### Security

- Settings: `[web] require_token`, `[web] trust_wsl_host`, and `[web] max_workspaces` are now user-config-only (like `[models]` and `[board]`); workspace `dmuxai.toml` entries for those keys are ignored with a warning naming the key (SPEC-web-local-access FR-3870, #356).
- Dashboard SSE: `EventSource` connections now exchange an authenticated `POST /api/sse-ticket` call for a 60 s, single-use, path-bound `?ticket=` instead of passing `?token=` in the URL; SSE routes reject `?token=` with 401 when a token is required while keeping `Authorization: Bearer` and tokenless loopback unchanged (SPEC-web-local-access FR-3871, #367).

### Fixed

- Spec IDs: SPEC-spec-review-gate FR/UX/TC-4300..4304 were renumbered to 4340..4344 so they no longer collide with SPEC-run-diff-artifact (`tc_471`, #437).
- Spec review after a restart: a stored graph run left in `awaiting_spec_review` by a previous dashboard/TUI process (no live owner) is now shown as cancelled (stored file untouched) with a one-time notice to start it again with `/plan`, instead of looking stuck while approvals are ignored; a live waiting run still resumes after a dashboard decision. The dashboard spec-review card renders the decided state instead of an endless "Loading spec review…", `GET /api/spec-reviews?graph_id=` returns decided records, and `POST /api/spec-reviews/{id}` rejects reviews from another workspace (SPEC-spec-review-gate FR-4342, FR-4343, UX-4343).

- Web dashboard (#421, #422; SPEC-spec-review-gate FR-4340..FR-4341, UX-4340..UX-4342): add `GET /api/spec-reviews` and `POST /api/spec-reviews/{review_id}` (human-only headers, view-only `serve` 403, `SpecReviewStore::decide` semantics, board item sync when linked), render a `Spec review (round N)` card in Chat (and a link banner in Graph) when `graph.phase === "awaiting_spec_review"`, and show `Waiting for spec review` in the header run pill instead of `✓ Done`.
- Web dashboard (#398, #399, #401; SPEC-web-grill-card-palette-board FR-4000..FR-4009): align chat and board-drawer grill interview cards with the server's canonical `next` values (`answers`, `confirm`, `done`, `cancelled`, etc.) via a shared helper, stop the endless `Interviewing…` spinner and misleading `Done` status chip during `awaiting_interview`, and make the `POST /api/prompt` 409 message actionable; preserve arguments when typing `/plan <text>` (or other `/command args`) in the web composer slash palette and restore full typed text on Esc; add Approve / Reject / Request changes / Move lane (with Approved/Rejected guidance) / Open in Chat to the board drawer, dedupe verdict option chips, and keep unchecked `done` items visible in the Done lane with Show closed off.
- Web dashboard UI polish: restore the full Files tree and pre-filter expansion state when clearing `#docs-filter` (#403); include built-in `grilling` skill as read-only `builtin` rows in `GET /api/skills` and show an empty state when no `[stages]` skills are configured (#405); include the current workspace and its parent in browse roots so the Workspace dialog starts at the current workspace with Up enabled even outside `$HOME` (#406); update the Sessions header immediately on click, move workspace group collapse to an explicit chevron button, and keep `More > Sessions` from closing an open sidebar (#407); place the Board rules panel directly below the toolbar with a sticky Save footer (#402); stack All projects headings directly above their lists, preserve line breaks in System prompts previews, and raise dark-theme red accent/badge contrast to WCAG AA (#408).
- Spec-first test gate: drain stdout and stderr concurrently into a bounded 8 KiB rolling tail while `test_command` runs so large output (> 64 KiB pipe buffer) no longer deadlocks until timeout, preserve the collected tail on failure/timeout, and emit `"gate"` progress heartbeats with elapsed seconds (#378).
- Spec-first spec gate & replan notices: allow a spec step that changed nothing to pass as `spec unchanged` (recorded on the node's `spec_gate`, in run messages, and fed to human spec review) when the prompt or plan names an existing spec under `spec_dir`, while still rejecting unnamed/missing specs and non-lite edits outside `spec_dir`; stop clipping `Replan rev N rejected: <message>` to terminal width so headless JSON `messages`/`error` keep the full validation error (#376).
- View-only `dmuxai serve`: `POST /api/skills` now returns `403 Forbidden` without modifying `dmuxai.toml` (SPEC-dashboard-feature-coverage FR-3761, #386).
- View-only `dmuxai serve`: write controls in the More menu panels (Memory, Skills, System prompts, Runners) are now disabled with a short view-only hint (SPEC-dashboard-feature-coverage FR-3755/FR-3763, #387).
- Board rules panel: show the server's error message next to the rules textarea on a rejected save and clear it on the next edit or successful save (#388).
- Dashboard attachments: add `DELETE /api/attachments/{name}` (204 on removal, 404 when missing, 400/404 on invalid or traversal names, 403 in view-only `serve`, same auth and write guard as upload) and call it when removing an attachment chip so removed uploads do not remain in `.dmuxai/attachments` (#389).
- TUI `/skills` (`render_map`): compute column widths dynamically (capped with ellipsis) so long skill names keep the status column aligned, and list all subcommands (`/skills approve <source>, /skills sync, /skills done`) in the hint (#102).
- Stage skills docs and CLI help: fix `[skills.sources]` git example in `SPEC-stage-skills.md` to use `subdir` instead of `path`, document `subdir` in `README.md` and `docs/API.md`, and list `dmuxai skills [list|sync|approve <source>]` in `dmuxai --help` (#173).
- Missing runner CLI errors: spawning an uninstalled runner binary (`cursor-agent`, `agy`, `codex`, `opencode`, `grok`, or custom) now returns `error_kind: "runner_not_installed"` with an actionable per-runner message naming install/sign-in guidance, its `DMUXAI_*_BIN` override when applicable, and `--agent` (#190).
- TUI startup and top-level CLI errors: map interactive terminal initialisation errors (such as cursor-position query failures) to a readable `Display` message with a non-interactive hint (`run dmuxai in an interactive terminal, or use dmuxai --web / serve / run for non-interactive use`), and print top-level `main` errors (including `ConversationError::Busy`) with `Display` instead of raw `Debug` (#194).
- README safety table: document AGY write turns accurately (`--mode accept-edits --dangerously-skip-permissions`, no `--sandbox`) with the rationale (headless `run_command` auto-reject; sandbox breaks `cargo`) (#215).
- Documentation and root `--help` alignment: update README Graph view wording/screenshot from subway map to horizontal swimlane timeline, add `DMUXAI_STATE_DIR` and `DMUXAI_CONFIG` to `dmuxai --help`, align `docs/API.md` `dmuxai run` flags (including `--progress` details and accurate `--graph` docs) with `dmuxai run --help`, and note in `docs/ROADMAP.md` that post-v0.3.0 releases are tracked in `CHANGELOG.md` and GitHub issues (#217).
- Package metadata and MSRV: set `rust-version = "1.89"`, `repository`, `homepage`, and `readme = "README.md"` in `Cargo.toml`, and document Rust 1.89+ in `README.md` and `CONTRIBUTING.md` (#218).
- README Linux / WSL release binary install steps: replace 404 tarball URLs with the real bare binary assets (`dmuxai-<version>-x86_64-linux-musl`, `dmuxai-<version>-x86_64-linux-gnu`) and `SHA256SUMS` verification (`sha256sum -c --ignore-missing SHA256SUMS`) (#320).
- Web (`--web`): register the in-process workspace opener/closer before the HTTP server starts accepting connections so early `POST /api/workspace/switch` requests do not race onto the re-exec 202 path; `TC-876` also accepts 200 or 202 and polls until the new workspace is served (#279).

- Headless `dmuxai run` without `--approve-plan` (including read-only and unapproved runs) no longer injects built-in write-turn system prompts telling the agent to edit files now; `--approve-plan` write runs continue to receive them (#323).
- Cursor runner: turn `text` now contains only the final assistant message after the last tool call (keeping mid-turn narration in activity instead of concatenating it into `text`), and late post-completion messages after `result` are reported in activity instead of being appended to the final answer (#377).


### Tests

- `tests/term_cli.rs`: pass an explicit `--since` cursor taken before emitting split ANSI/CR prompt writes in `tc_2622_wait_match_prompt_across_writes_with_ansi_and_cr` (#335).
- `tests/web_dashboard_fullwidth.rs`: assert compact relative time format and ordering instead of exact `"2m"` values in `tc_1224_sessions_grouped_by_workspace_in_headless_chrome` and `tc_1211_inline_activity_rows_in_headless_chrome` (#255).
- `tests/web_session_sidebar.rs`: isolate per-invocation temp state/data/config directories (`XDG_STATE_HOME`, `XDG_DATA_HOME`, `DMUXAI_STATE_DIR`, `DMUXAI_DATA_DIR`, `XDG_CONFIG_HOME`, `HOME`) (#288) and use auto-re-resolving Playwright locators instead of detached `query_selector` handles (#204).
- `tests/web_runs_view.rs`: wait deterministically for the initial runs default check (`data-default-settled`) in `tc_2811_no_runs_keeps_chat_default` (#339) and use atomic manifest writes plus deadline waits for stream/approval/graph/exit state in `tc_2813_run_detail_live_and_approval` (#344).
- `src/web/board_api.rs`: wait for background ask lock release and poll `POST /api/board/{id}/run` past transient 409 responses in `board_http_ask_and_run_view_only_vs_web` (#351).
- `tests/web_workspace_open.rs`: use `common::PROBE_DEADLINE` for clean quit exit in `tc_1985_graph_continue_without_waiting_gate_errors` and `tc_1471_open_in_new_window_starts_headless_dashboard` (#352).
## [0.5.0] - 2026-11-28

### Added

- Dashboard: Markdown file paths in agent and board messages open in a read-only viewer (workspace files, and `.md` files under your home folder).
- Board: approving an item wakes the posting bot (decision event and notify payload with `bot`/`verdict`) and starts the approved plan right away (`[board] auto_run_on_approve`, default on).
- **Coordinator observability (SPEC-coordinator-observability).** New board and notify events `run_started` (with `plan_hash`), `awaiting_approval` (with `plan_hash`/`plan_revision`, once per plan revision) and `spec_review_requested` (with `review_id`/`spec_paths`, raised by the new `board::notify_spec_review_requested` hook when a run pauses for spec review; it is the single notification for a pending review and `notify_events = ["spec_review"]` still selects it). `[board] notify_events` accepts the new names, and `board wait --any` / MCP `board_wait` wake on them. `dmuxai runs list [--status S]... [--limit N] [--json]` and `dmuxai runs show <id> [--progress N] [--json]`, plus the MCP tools `runs_list`/`runs_show`, give the same run data as `GET /api/runs` and `GET /api/runs/{id}` without the dashboard. docs/API.md gains a "Manager bot loop" section.
- Board work sessions (SPEC-board-work-session): every board run and ask records where it worked (`sessions` on the item: run, conversation and graph ids, agent/model, status and the `.md` files the run changed). `dmuxai board session <id>`, MCP `board_session` and `GET /api/board/{id}/session` show the work session and its provider bindings (agent and status only, read-only); `dmuxai board link <id> --run-id R` (MCP `board_link`) links an existing run. The item popup has a "Work session" section with Run, Graph, Open in Chat and Markdown links.
- **Board intake (SPEC-board-intake).** `dmuxai board add --prompt P|- [--detach]`, MCP `board_add` with `prompt`, and the new `POST /api/board` create an item and let the board plan it (`dmuxai run --graph --plan-only`, one planning run per item, 900 s limit); the item carries `planning` (`planning` → `planned`/`failed`) and a fallback plan shows `planner unavailable — fallback plan` in `board show`, `board pending` and the dashboard. The dashboard Board view has a **New task** form (`--web` only). `run --graph --plan-only` (MCP `run` `plan_only`) always plans and stops at the approval gate with exit 7.
- Ask in the work session (SPEC-board-ask-resume): `dmuxai run --conversation <id> --agent A` continues a stored conversation with one agent turn. It resumes the provider session when its binding is active; otherwise it starts a fresh session whose prompt begins with a bounded, masked "Work session summary". JSON `resume {mode, agent}`; MCP `run` `conversation_id`. `board ask --resume auto|native|fresh|off` (MCP `board_ask` `resume`, HTTP ask `resume`) continues the item's work session read-only by default. During a live board run it uses a new summary-seeded conversation. The answer is tagged `[native resume · A]` / `[summary resume · A]`. The board chat has a "Work session (auto) / Fresh with summary / Item only" selector when the item has a work session.
- Chat beside the Markdown viewer (SPEC-md-viewer-chat): in `--web`, a `.md` file opened from a board item shows the item's messages about it, an Ask/Edit toggle, the resume selector and Send. Ask sends the file as context (HTTP ask `file`, `board ask --file`; at most 64 KiB, masked). Edit (HTTP `mode: "edit"` with human headers, owner-only `board ask --edit`) runs one write turn in the work session without approval flags, lists the changed files in the thread and reloads the viewer; exit 7 shows "needs approval — not applied". MCP `board_ask` has no edit.
- **Runner status and enable switch (SPEC-runner-status).** `dmuxai runners status [--json] [--agent ID]` shows, for cursor-agent and agy, whether the CLI is installed, its version and whether it is signed in (account masked, login hint), using only `--version`, `status --format json`, `models` style probes that never start a model turn. `dmuxai runners enable|disable <id>` writes `[runners.<id>] enabled` to the user config; a disabled runner is refused by `run` and graph routing. The same status is available at `GET /api/runners/status`, the MCP tool `runners_status`, and a new Runners panel in the dashboard More menu (status badge, Refresh, enable switch). Nothing is probed at startup or during runs.
- **Human spec review and plan review on the board (SPEC-spec-review-gate).** With spec-first on, a run pauses after the spec step until a person approves the spec (`awaiting_spec_review`); steps after it do not start. Decide on the board (`Spec review` badge, spec links in the Markdown viewer, Approve spec / Request changes / Reject spec), in the TUI panel (`a` / `c` / `x`), or with `dmuxai spec-review list|show|approve|request-changes|reject` from a terminal. Agents, MCP and `--approve-plan` cannot approve a spec review. Settings: `[workflow] spec_review`, `spec_review_timeout_secs`, `spec_review_max_rounds`; per run `--no-spec-review` (MCP `no_spec_review`). Board items waiting on a plan show a `Plan review` badge.

### Changed

- Dashboard: `POST /api/skills/approve` and `POST /api/memory/proposals/{id}/approve|reject` now require the same human browser headers as board decisions (`Sec-Fetch-Site: same-origin`, `Sec-Fetch-Mode`, `X-Dmuxai-Human: 1`); scripted calls get 403 (SPEC-dashboard-feature-coverage FR-3762).
- Board item detail opens as a centered popup instead of a side drawer.
- Board chat can edit from the Markdown viewer: SPEC-board-ux-042 FR-3420 is amended so asks stay read-only while owner edit turns (viewer Edit or `board ask --edit`) may change workspace files, never a decision or check.

### Fixed

- Board: the plan the owner approves is now the plan that runs. `board plan --edit`, dashboard Save plan and `board add --plan-hash` store the spec-first expanded plan (spec-1 / test-1 marked `added by spec-first`), so the approved hash matches the executed graph (#374).
- Headless `run --graph`: a fallback plan (judge or planner failed) at the approval gate is now saved to `graph-pending/<hash>.json` like a planner plan, and the exit-7 JSON carries `plan_hash`, `plan_source` and a masked `planner_error`, so `--approve-plan-id` and `board add --plan-hash` work for it (#375).
- Board: a finished run no longer overwrites a newer lane or plan (it adds a `run` note instead); plan attach/edit, `POST /plan` and `ask --revise` are refused (exit 4 / 409) while a run is in progress; detached board run children are reaped and the run lock records the child pid (#361).
- `run --read-only` without `--agent` no longer stops at the sensitive gate (exit 7), so board Ask planner works without `[board] planner` (#353).
- Board item chat: Send now asks the planner and posts its answer ("Note only" keeps the old store-only message).
- Board: live updates and planner answers now work on tokenless dashboards; Ask no longer sticks on "Asking planner…" (#357).
- Board (SPEC-board-web-fixes): a Windows browser using the WSL dashboard address can approve, check, move and edit rules again instead of getting 403 (#358); Save plan keeps each step's `task` and `sensitive` and puts new steps in the first task (#359); plans with `[graph] dynamic_nodes` attach and edit with the planner's hash and keep their `dynamic_cap` (#360); a stale Approve now shows "Plan changed — reload" in the item popup (#369).

### Security

- Board runs (SPEC-board-approval-hardening, #354, #361, #362): the detached `board run --exec-prepared` step now needs a one-time launch token (only its SHA-256 is stored in the 0600 run lock; the token travels in the environment, never argv) and checks the owner approval or `auto` lane again; the recorded actor comes from the run lock, not `--by`. A non-owner `board move` into `in_progress` is refused unless the item is approved for its current plan or in `auto`. Custom, ACP, fan-out leg and notify hook children now carry `DMUXAI_RUN_ID`, and `term send`/`exec` from a run into a session opened outside a run exits 5 (`forbidden`).

### Tests

- Board and dashboard acceptance spec (SPEC-board-dashboard-acceptance, FR/TC-3600..3610) with 11 headless-Chrome end-to-end tests (`tests/web_board_e2e.rs`, run with `--ignored`).

## [0.4.1] - 2026-11-27

### Added

- **Per-node turn policy by role (SPEC-node-turn-policy, opt-in).** `[graph] enforce_read_only_roles = true` runs planning/research/review graph nodes read-only regardless of the App-wide turn policy.
- **Read-only fan-out: `dmuxai run <prompt> --agents a,b[:model],c [--min-ok N]` (SPEC-fanout-readonly).** Runs the same prompt on several distinct runners concurrently, each leg read-only in a fresh conversation, with per-leg status in `--json`.
- **Fan-out judge: `--judge <agent[:model]>` (SPEC-fanout-judge).** One extra read-only turn compares the leg answers (passed as nonce-delimited DATA blocks) and writes the aggregate.
- **Write fan-out: `--write [--keep-worktrees]` and `dmuxai fanout clean [<run_id>|--all]` (SPEC-fanout-worktree).** Each leg runs with write access in its own git worktree under `.dmuxai/fanout/<run_id>/<agent>/`; patches are collected per leg.
- **Dynamic graph nodes (SPEC-graph-dynamic-nodes, opt-in).** A running node may request extra nodes with a `DMUXAI_ADD_NODES` marker within a cap approved with the plan.
- **Decision board (v0.4.1, PR 1):** User-level coordinator board under `<state base>/board/` with lanes, rules, graph plan attach/edit, decisions, thread messages, blocking `board wait`, `dmuxai board` CLI, and MCP `board_*` tools (SPEC-decision-board FR-3100..FR-3115).
- **Decision board dashboard (v0.4.1, PR 2):** Board center view (My decisions cards, kanban lanes, item drawer with plan editor, diff, chat, rules panel), HTTP `/api/board*` routes and live `GET /api/board/events` SSE on `dmuxai serve` and `dmuxai --web` (SPEC-decision-board FR-3120..FR-3126).
- **Decision board runner & notifications (v0.4.1, PR 3 part A):** `board ask` / `board_ask`, `board run` / `board_run`, HTTP `POST /api/board/{id}/ask` and `/run` (`--web` only), board plan copies under `<state base>/board/plans/<hash>.json`, user-only `[board]` config, and background board notifications (`dmuxai.board.event.v1`) (SPEC-decision-board FR-3130..FR-3133, FR-3135, NFR-3130).
- **Decision board drawer Ask planner & Run controls (v0.4.1, PR 3 part B):** Added Ask planner (`#board-ask-text`, `#board-ask`, `#board-ask-revise`, `#board-ask-busy`) and `#board-run` drawer controls in `--web`, hidden in view-only `serve` via `GET /api/board` `launch_allowed` (SPEC-decision-board FR-3134).
- **Decision board human-only enforcement, `pending`, and `check` (v0.4.1, PR 3 part C):** Enforced human-only `owner` decisions/checks/moves into `auto`, refused `move` into `approved`/`rejected`, required `/dev/tty` item-id confirmation in CLI, removed MCP `board_decide`, required `Sec-Fetch-Site`/`Sec-Fetch-Mode`/`X-Dmuxai-Human: 1` on HTTP owner writes, and added `dmuxai board pending` / `board check` (`board_pending`, `GET /api/board/pending`, `POST /api/board/{id}/check`, dashboard "To check" group and "Mark checked" button) (SPEC-decision-board OQ-3104, FR-3137, FR-3138).
- **Cursor runner id `cursor-agent` (SPEC-cursor-agent-keyword, FR-3200..FR-3209).** The canonical Cursor
  runner id is now `cursor-agent` everywhere DmuxAI emits or stores an id (JSON, web API, events, run
  journal, new conversation rows). The legacy spelling `cursor` is still accepted on read at every parse
  boundary and normalizes to `cursor-agent`; existing on-disk data is not rewritten.
  `dmuxai runners --json` reports `"id": "cursor-agent"` with `"aliases": ["cursor"]`. Config may use
  `[runners.cursor-agent]` or legacy `[runners.cursor]`; when both tables set a key, `cursor-agent` wins
  with one warning.

### Changed

- **All projects global view (SPEC-web-all-projects).** Added `<state base>/repos/<key>/workspace.json` index (0700/0600, written on workspace open and headless run start) and `workspace_root` on new run manifests; added read-only `GET /api/global/projects*` endpoints with 5s caching, bounded queries, and secret/token masking; added the "All projects" dashboard view with read-only conversation/run inspection (live SSE stream for active runs) and "Open project" (`POST /api/workspace/attach` + `load_conversation`, disabled in `serve` and for missing folders).
- **Web dashboard is now the default mode (SPEC-web-default-mode).** Plain `dmuxai` starts web mode by default (`--tui`, `DMUXAI_UI=tui`, or `[ui] default_mode = "tui"` restores the TUI). When a live web dashboard of the same user is already running, starting `dmuxai` in another project attaches that workspace in-process via `POST /api/workspace/attach` and prints its `?ws=<id>` URL (`--new` starts a separate dashboard). `[web] max_workspaces` (default 8, 1..32) configures the per-dashboard workspace limit.
- **Loopback dashboard is tokenless by default (SPEC-web-local-access).** Local
  agents and curl can call `/api/*` without `?token=`; CSRF guards, Host checks,
  and optional `[web] require_token` / WSL host trust restore stricter modes.
  User-level `web.json` discovery under the state directory; `status --json`
  reports `token_required` and `source`.

- **Breaking-ish: Cursor runner id in output (SPEC-cursor-agent-keyword, FR-3207).** Consumers that parsed
  the Cursor runner as `"cursor"` in `runners`/`models`/`status` JSON, headless outcome fields, events,
  progress lines, run-journal manifests, web snapshots and graph plans must expect `cursor-agent` instead.
  Input and config may still use `cursor`; downgrade note: binaries older than this change do not treat
  `cursor-agent` conversation rows or manifests as the Cursor runner—keep a backup before downgrading.

- **Open model lists for Cursor and AGY (SPEC-open-model-lists, FR-3000..FR-3011).** Cursor and AGY now accept
  and list every model their CLIs report (for example `claude-sonnet-5-5-high`, `grok-4.7-high`,
  `gemini-4-carbon-high`). `dmuxai models`, the MCP `models` tool and the pickers use
  `cursor-agent --list-models` / `agy models` with a 10 s timeout, a 60 s cache and a verified static
  fallback. The Cursor default stays `composer-2.5`. Models whose id contains `fast` stay blocked for every
  runner unless the **user** config sets `[models] allow_fast = true` (a workspace `[models]` table is
  ignored; the dashboard and F2 pickers never offer fast ids). AGY `SelectModel` now validates through the
  policy. Opencode, Codex, Grok and custom-agent policies are unchanged.

## [0.4.0] - 2026-11-24

### Added

- **Subcommands `dmuxai runners [--json]` and `dmuxai models [--agent ID] [--json]` (FR-2831..FR-2833).** Added runner discovery, admission status, installation lookup without spawning processes, and model policies; added MCP `models` tool. `models` reports `error_kind: "auth"` when a runner such as grok is not signed in.
- **Per-subcommand help (FR-2830).** `dmuxai <subcommand> --help` / `-h` prints that subcommand's own usage and flags for all agent-facing subcommands.

- **Headless runs are visible to `dmuxai serve` (PR A of SPEC-headless-runs-dashboard,
  FR-2800..2810).** Headless `run` / `run --graph` / MCP runs write a run-journal manifest
  (active before dispatch, then completed / failed / awaiting_approval / cancelled) and a
  masked `progress.jsonl`; the `--json` outcome adds `run_id`; events carry `run_id`. New
  read-only `GET /api/runs`, `/api/runs/{id}` and `/api/runs/{id}/stream` (SSE) behind the
  dashboard token. The event tail reads by byte offset instead of re-reading the file. While a run is active its manifest already
  carries the resolved runner/model and graph id (FR-2815, #326); approving a plan with
  `--approve-plan-id` marks the earlier `awaiting_approval` run as `approved` with
  `approved_by_run_id` (FR-2816, #325).

- **Runs view in the `dmuxai serve` dashboard (PR B of SPEC-headless-runs-dashboard,
  FR-2811..2814, FR-2817).** A view-only Runs panel (open by default under serve) lists headless runs
  with status, origin, runner/model, elapsed and stale flag; selecting one shows the live
  progress stream, graph node detail, the approval banner with the `--approve-plan-id` CLI
  hint, and the final exit code; graph nodes and runner/model fill in while a run is active,
  and an approved run links to the run that continued it. All run text is rendered as text,
  never HTML.

- **Persistent terminal sessions: `dmuxai term` (PR1a of SPEC-terminal-sessions,
  FR-2600..2609, FR-2620, FR-2621, FR-2632).** Named Linux PTY sessions (`shell` or `cmd`)
  owned by a per-workspace session host on a private Unix socket: `open`, `send`
  (text or named keys), `read`, `wait` (regex, idle, timeout), `exec` (exit code via a nonce
  marker), `list`, `show`, `resize`, `close`, `reopen`, all with `--json`. Every input and
  output event goes to a masked local journal under `terms/`. `dmuxai run` never starts the
  host. Agent integration and the dashboard view follow in later PRs.
- **Terminal sessions PR1b (FR-2610..2616, FR-2630).** `term open --serial DEV --baud N`
  opens the device with serial2 (parity/data/stop/flow; no extra tool). Missing, permission,
  and busy failures use distinct `error_kind` values and the FR-2611 hint text (never
  `chmod 666`). WSL1 maps `COMn` to `/dev/ttySn`. On WSL a missing path never invokes
  `usbipd.exe`; the command exits 3 with `error_kind` `needs_usbipd_attach`, `busid`
  when known (`--usbipd-busid` or trusted `[terminal.serial] usbipd_busid`), and the
  elevated Windows PowerShell commands `usbipd bind --busid <id>` (first time only)
  and `usbipd attach --wsl --busid <id>`. Without a known busid the commands use a
  `<busid>` placeholder and `usbipd list`. `--no-usbipd-attach` is a deprecated no-op;
  `[terminal.serial] usbipd_attach` is ignored if present. Native Linux missing devices
  use `serial_not_found`.
  Unplug (EIO/ENXIO) moves the
  session to `lost`; `term reopen` drops the old file descriptor before retrying.
  `open --wait-for REGEX --timeout` waits for a banner. `term wait` without `--since`
  starts at the current seq so older buffer text cannot match. `term exec` `text` is only
  the command output (no echo, nonce marker, or trailing prompt). A seatbelt (not a
  sandbox) blocks default-denied `send`/`exec` text until `term approve <id>` (refused
  when `DMUXAI_RUN_ID` is set); trusted `[terminal.policy]` can add allow/deny patterns
  and `approve_timeout`. `scripts/bench-term.sh` prints p50/p95 for status, send+read,
  and exec versus `bash -c`.
- **`dmuxai term --help` and `dmuxai term <subcommand> --help` print topic-specific usage (FR-2617, #309, #311),**
  not the root help and not only the parent term list. `term wait --help` documents
  `--match`, `--idle`, `--timeout`, and `--since`. `dmuxai --help` and `dmuxai run --help`
  are unchanged.

### Changed

- **Dashboard top bar is trimmed to Runs | Diff | Chat | Workspace | More (#329).**
  Workspace holds Files and To-dos; More holds Sessions, Memory, Skills, System prompts,
  and Theme/Accent. The run graph is shown inside the Runs detail with a "Full graph"
  button. `dmuxai serve` opens Runs when runs exist; `--web` opens Chat.
- **Dashboard run status pill for headless runs (#332).** The Runs view shows a status
  pill, hides an empty graph, streams cleaner progress text, and uses readable labels.

### Fixed

- **`term wait --match` searches accumulated output after a stronger CSI strip (#315).**
  A prompt split across reads, or wrapped in private-mode CSI (for example ESC [ ? 2004 h) or CR, now matches. Without `--since`, text already in the buffer still does not match (FR-2615). `term read --raw` is unchanged.
- **`term list` hides closed and exited sessions (#316).** They remain history: `show NAME` still works, and `term list --all` includes them.
- **The terminal host idle-exits even when launched with `-C` on a non-Linux cwd (#317).**
  After binding the socket it chdirs to the socket directory (failure ignored). Idle expiry is decided before session I/O log flush, and flush is skipped once no live sessions remain.
- **`term open --serial` never runs usbipd from WSL (#319, supersedes #308 and #310).**
  A missing device on WSL exits 3 with `error_kind` `needs_usbipd_attach`. JSON includes
  `busid` when known and the elevated Windows PowerShell commands `usbipd bind --busid <id>`
  (first time only) and `usbipd attach --wsl --busid <id>`. Without a known busid the
  guidance uses a `<busid>` placeholder and `usbipd list`. Native Linux still reports
  `serial_not_found`. `--no-usbipd-attach` is accepted as a deprecated no-op (warn on
  stderr). `[terminal.serial] usbipd_attach` is ignored.
- **Every `dmuxai term <subcommand> --help` prints that subcommand's help (#311),**
  not the parent `term` list. `term wait --help` names `--match`, `--idle`, `--timeout`,
  and `--since`.
- **`term wait --idle` succeeds when output has already stopped (#312).** The idle clock
  starts when the wait starts (and resets if new output arrives). It does not require new
  bytes after `--since`; `--since` still applies only to `--match`.
- **`term wait --idle 500` (no unit) is 500 milliseconds (#313).** A bare number for
  `--idle` is milliseconds as documented; suffixes `ms`/`s`/`m`/`h` still work.
  `--timeout` (and other duration flags) still treat a bare number as seconds. Help
  for wait, open, and exec states each flag's unit.
- **`term close --all` does not start a host when none is running (#314).** It exits 0
  with an empty `closed` list. `close NAME` with no host exits 3 (`not_found`) and
  also does not spawn one. `term list` already behaved this way.
- **Local gates work again on Rust/Cargo 1.100 (#330).**

## [0.3.1] - 2026-11-09

### Added

- **Busy headless runs are distinguishable from stalled ones (#166, FR-2430..2433).**
  `dmuxai run --progress` now emits `tool` lines for opencode/JSONL tool events,
  `file_edit` lines with workspace-relative paths (never file content), and a
  `heartbeat` line about every 30 s with turn age, last-output age and the last
  JSONL `type`/`event`. Custom `[[agents.custom]]` runners can map their own tool
  lines with `tool_when`, `tool_name_path` and `tool_title_path`.
- **Task header and sidebar agent badge (FR-2331, FR-2341).** The dashboard and
  TUI list the agents that have spoken in the active task and mark those with an
  `active` native session live; the existing agent picker still switches agents.
  Sidebar task rows show the task's stored agent and model as a short badge
  (falling back to the last agent) and list spoken agents in the tooltip.
- **Graph node detail shows tool activity and stall markers (#228, FR-2420, FR-2422).**
  Dashboard graph node details reuse `ActivityItem`/`ToolStatus` to show
  the current tool or command summary (first line, max 120 chars), elapsed time,
  and the last 3 output lines; a muted "no new output for N min" marker appears for
  running nodes whose log tail and activity are unchanged for 5 minutes without
  stopping or failing the node. The TUI keeps its one-line graph status.
- **Test and verify nodes cannot wait forever (#228, FR-2421).** Graph `test` and
  `verify` node prompts now require confirming that external work was accepted (via
  a job id or queue response) before waiting, bound every wait/poll loop to about
  10 minutes, and fail with a clear message instead of waiting indefinitely.
- **Jira tickets in the To-dos sidebar, read-only (SPEC-jira-todos, FR-2400..2408,
  UX-2409..2411).** A `[jira]` table in `dmuxai.toml` (`base_url`, `email`, `jql`,
  `max_results`, `token_env`) lists matching Jira Cloud issues in a collapsible
  **Jira** group with Open in Jira, Start task (prefilled, unsent draft), and Copy to
  to-do. The API token comes only from the `DMUXAI_JIRA_TOKEN` environment variable
  (or the one named by `token_env`) and never reaches config, logs, or the browser.
- **Agents keep their own native session inside a task (FR-2323..FR-2326).**
  When another agent adds completed turns, the original agent resumes its own
  provider session and receives only the unseen turns, labelled with source
  agent and model, inside the existing untrusted shared-context envelope.
  Deltas over 200 turns or 65,536 UTF-8 bytes, stale or retired bindings, and
  provider-rejected resume ids fall back to a fresh session with the bounded
  projection; rejected resumes are retried once. `known_through_seq` advances
  only after a completed turn is saved, so failed, cancelled and interrupted
  attempts re-deliver the same delta.
- **Tasks remember their picker (FR-2322).** Each conversation stores its last
  selected agent, model and reasoning effort; selecting it in the TUI (F3,
  `/conversations`, `/resume`) or dashboard restores those values after runner
  availability and model-policy validation, falling back to the global default
  with a notice when they are no longer available. The dashboard snapshot also
  exposes each conversation's `settings`.
- **Gate approval banner in the session chat (FR-1985).** While a graph run waits at
  a sensitive-step gate, the dashboard session view shows a banner above the composer
  naming the node and role, with **Continue** (`graph_continue`) and **Cancel graph**
  (`graph_cancel`) buttons, so queued prompts no longer look stuck.
- **One dashboard process for several folders (SPEC-multi-workspace-host,
  in progress).** Dashboard API requests take an optional `ws=<id>` query
  parameter to pick an open folder, and `GET /api/workspaces` lists the open
  folders with their running state (FR-2300..2302).
- **Open another folder without stopping running turns (FR-2303..2306).**
  In headless `dmuxai --web`, switching to another folder opens it inside the
  same process (up to 4 folders) instead of restarting dmuxai, so it is no longer
  refused while a turn or graph runs elsewhere. Switching to an open folder only
  focuses it; the tab follows with `?ws=<id>`.
- **Open and running folders in the sidebar (FR-2307, FR-2308).** Folder
  groups that are open in this dashboard are marked, a spinner shows folders
  with a running turn, and a `+` button starts a new conversation in that
  folder.
- **Close a folder and confirm Quit (FR-2309..2311).** `POST
  /api/workspaces/{id}/close` stops one open folder (running folders need
  `force`), the sidebar has a close button per open folder, and Quit lists the
  folders whose turns it would stop.
- **Untrusted folders open restricted (FR-2312, FR-2313).** A folder opened in
  the dashboard whose `dmuxai.toml` needs trust and is not in the workspace
  trust store (`dmuxai trust`) has its command, secret and URL settings
  ignored, and shows a warning and a `restricted` badge.
- **A tab for a closed folder falls back to the first folder (FR-2314).** If a
  dashboard tab's `ws` folder is no longer open, the page reloads once on the
  first folder instead of polling a missing folder.
- **Git diff for any text file in the doc viewer (FR-2260..FR-2262).** Files with an
  unrecognized extension (for example Yocto `.bbappend`) are now previewed as plain text
  when their content is text, decided like git (no NUL byte in the first 8000 bytes).
  A new read-only `GET /api/docs/diff?path=` returns the exact `git diff HEAD` output for
  one file (untracked and deleted files included, 2 MiB cap), and the viewer's **Diff**
  toggle shows it line for line with **Copy raw**. Files opened from the Diff view open
  straight in their diff, and real binaries show git's `Binary files ... differ` line.

- **Dashboard settings UX (FR-2360..FR-2369).** Run controls grouped next to the
  prompt box, consistent settings rows, a small button system with busy state,
  inline confirm for destructive actions, and accessibility improvements.

### Changed

- In `status --json`, `agents[].allowed` now means headless `run` admission (true for every runner when `[graph] allowed_runners` is unset), and the new `graph_allowed` field reports graph admission (built-in presets excluded when unset) (FR-2838).
- grok/ACP login failures now report error_kind "auth" instead of "provider".
- Workspace `dmuxai.toml` settings that run commands, read secret environment variables, or set outbound URLs now require `dmuxai trust` (pinned to the file hash); headless runs opt in with `DMUXAI_TRUST_WORKSPACE_CONFIG=1`.
- Hardened workspace config trust checks (path confinement, trust store permissions, revoke, and clearer approval prompts).
- Saving workspace settings from a write-capable dashboard keeps an existing trust record current when the file on disk still matches it; untrusted folders and one-process opt-in stay untrusted (FR-2226..FR-2231).
- Dashboard saves of the workspace `dmuxai.toml` (stage skills, agent prompts) now hold a per-folder lock and write the file atomically, so saves made at the same time no longer drop each other's changes (FR-2242, FR-2243).
- Skill and memory paths inside the workspace are confined to it in every trust state; trust output escapes control characters; the trust state directory permissions are checked (FR-2234..FR-2241).

### Fixed

- **opencode compaction no longer leaks into the reply or fakes success (#185, FR-2440..2443).**
  The opencode preset skips synthetic parts (`text_skip_when`), drops the
  auto-compaction summary of the open message when opencode's compaction
  continuation arrives (`compaction_when`, grouped by `message_id_path`) and
  shows a `context compacted` notice instead. A turn whose stream ends right
  after a compaction without a final answer now fails with `error_kind`
  `compacted_unfinished` (no runner fallback) instead of reporting `ok: true`
  with the summary as the answer. Custom runners without the new options are
  unchanged.
- **Dashboard Stop no longer leaves a stale chat (#155, FR-1237).** The reply of
  a session command (Stop, queue remove/edit, picker) could arrive after a newer
  live snapshot and overwrite it, so the next follow-up kept showing as queued
  with no run active until something else changed. The reply is now ignored when
  a live snapshot was applied while it was in flight. This was the root cause of
  the flaky `web_followup_queue` browser test, which now also holds the next
  follow-up open until its `after_stop` check (no wall-clock race).
- **`web_chat_single_send` no longer fails when the browser driver stalls (#251).**
  The sampling window used `time.time()` and ended without a sample after a
  pause; it now uses a monotonic clock, keeps sampling until the expected reply
  shows (30 s cap), and always takes a final sample.

- **`dmuxai run --read-only` (and the MCP legacy `ask`/`plan` mode) now actually
  runs read-only (#212, FR-1824).** Creating the headless conversation cleared
  the pending turn policy, so the turn reached the runner as write-capable.
  Cursor now gets `--mode ask` without `--force`, custom/opencode temp configs
  get `edit`/`bash` `deny`, and grok gets `--permission-mode plan`, including
  with `--agent`/`--model` and on the triage/graph path. Runs without
  `--read-only` stay write-capable.

- **Headless sensitive-gate failures now name the headless way out and report
  `error_kind: "sensitive_gate"` (#213).** A `dmuxai run` stopped at a
  sensitive-step gate no longer suggests the TUI-only `/graph continue`; it says
  to rerun with `--allow-sensitive` (or `--agent <name> --approve-plan`), and
  automation can detect the stop from JSON. Read-only turns skip the gate
  because they cannot perform the sensitive write it protects.

- An idle-timeout (or cancel) failure no longer inherits the
  "model ... is not offered by ..." hint. That hint is now attached only when
  the launched model is genuinely absent from a successfully loaded runner model
  list, judged against the model the runner actually launched (#214).

- `[runners.cursor] model` is now used by the Cursor runner: `dmuxai run --agent cursor` launches `cursor-agent` with the configured model and reports it in `triage.model`; an explicit `--model` still wins (#211).

- `dmuxai run` / `dmuxai todo run` now start the runner with the model given by `--model`, and `--json` reports the model actually used.

- ACP runners no longer end a turn early when the agent sends a request whose id matches dmuxai's pending prompt (#242).

- **Stop now also stops an agent's shell commands (#230, FR-2270, FR-2271).**
  Stopping a running turn or graph step (dashboard **Stop**, TUI Ctrl+C) on the
  Cursor (ACP and legacy) and custom runners now also ends processes the agent
  started in their own session, such as a shell loop waiting on an external
  result. Before, only the runner's process group was signalled, so those
  commands kept running after Stop. Normal turn endings are unchanged.

- **Headless `--agent agy` plan-only replies are no longer a silent success
  (#164, FR-2121).** When AGY stops at its own plan review (it writes
  `implementation_plan.md` to its private artifact directory and asks for
  approval) without editing the workspace, a headless run now exits `7`
  (approval required) with the plan text kept in `text`. With `--approve-plan`
  the run requires file edits: AGY retries once with a stricter edit
  instruction and the run fails with exit `1` if it still only plans. A turn
  that changed workspace files (through a write tool or a shell command) is
  never treated as plan-only, and ordinary answers to questions keep exit `0`.
  Interactive TUI and dashboard runs are unchanged.

## [0.3.0] - 2026-10-27

### Changed

- **Cursor runner accepts any non-fast model (FR-2180..2182).** Lifted the built-in
  Cursor runner model block so it accepts non-fast model IDs including `grok-*`
  and `claude-sonnet-5-5-*` IDs; user configuration, custom agent `allowed_models`,
  or model catalogs dictate what is offered. Default model when unset remains `composer-2.5`,
  and models containing `fast` remain blocked across all runners.

### Added

- **Per-model system prompts and built-in prompts (SPEC-agent-system-prompt
  FR-2150..FR-2156, FR-2160..FR-2162).** Configure prompts per model with
  `[runners.<id>.models."<model>"]` (`system_prompt`, `system_prompt_file`,
  `prompt_inject`), set `builtin_prompt = false` to disable built-ins, and
  resolve prompts in order: model entry > runner table > built-in by model >
  built-in by runner > `[runners.default]` > none. Built-in prompts cover
  AGY/Gemini Flash, Cursor `composer-2.5`, runner-scoped Cursor `grok-4.7`, and
  Grok Build (`grok` runner), apply only on write turns, and
  re-inject when a model switch changes the prompt hash. The AGY efficiency
  rules now come from the built-in prompt instead of `agy_prompt`.

- Dashboard: run turns in several conversations at once (different agents; the
  same agent in a second conversation is refused with 409). Background turns keep
  running when you switch conversations, the Sessions list marks every running
  conversation, and a background turn that ends no longer wedges the follow-up
  queue (#124, FR-1620..1625).

- **Runner fallback (SPEC-runner-fallback).** A runner can hand a failed turn to
  the next runner/model in an ordered `[runners.<id>]`/`[runners.default]`
  `fallback` chain on provider errors or stalls, with `stall_timeout_secs` and
  `stall_api_retries`. Stalled runners (no model progress or repeated API retries) are stopped and handed over too.

### Fixed

- **Grok CLI v1.0.62 model listing recognized as authenticated (#207, FR-2170).**
  `grok_models_authenticated` now accepts `grok models` output from newer grok CLI
  versions that print only the model list without `"logged in"`, recognizing
  exit code 0 with at least one parseable `grok-` model id while retaining
  compatibility with the older `"logged in"` banner.
- **A reply that cannot be saved no longer disappears silently (FR-2140,
  #203).** When the workspace conversation database is locked by another
  process *during* a turn, saving the agent's reply now waits for the lock with
  the same bounded backoff the database open uses (about 20 s of waiting per
  turn; after that the database is only probed, without waiting, so a released
  lock still receives the reply). If the reply still cannot be saved, the
  headless run fails with exit code 4 (conflict; exit 6 for other database
  errors) and an error that says the reply could not be saved, instead of
  reporting `ok: true` with an empty `text`. The answer itself is never lost:
  it stays in the JSON `text`, in the transcript, and next to the "Could not
  save <agent> output" system note. The JSON now reports `error_kind`
  `conflict` for exit 4 and `internal` for exit 6 (also for the locked open of
  #196), and once the retry budget is spent the process closes its session with
  a short busy timeout, so a headless run exits without waiting the default
  connection timeout a second time.

- **A second `dmuxai run` in a busy workspace no longer fails with "database is
  locked" (FR-2120, #167).** Opening the conversation database waits for the
  other process (bounded backoff of about 20 s), takes no write transaction
  while the schema is current, and skips the WAL switch on a database that is
  already in WAL mode. A database that stays locked ends the headless run with
  exit code 4 (conflict) and a message that asks the caller to retry, instead
  of exit code 6.

### Removed

- **Removed: MCP propagation to runners (SPEC-mcp-propagation-removal).** DmuxAI
  no longer passes its `[[mcp.servers]]` list to any runner (Codex
  `-c mcp_servers.*` overrides, OpenCode `mcp` key in temp configs, custom agent
  per-run JSON and `{mcp_config}`, Cursor legacy notice and `.cursor/mcp.json`
  guard, AGY notice, and Cursor/Grok ACP `mcpServers` parameter). Every agent CLI
  configures MCP tools directly in its own native configuration. `[[mcp.servers]]`
  in `dmuxai.toml` is retained exclusively for the web dashboard (`GET /api/mcp/servers`
  and Jira/Confluence to-do import via `POST /api/import`). The automatic built-in
  `dmuxai-memory` MCP entry when `[memory]` is enabled is removed; users add
  `dmuxai mcp-memory --workspace <dir>` to their agent's own MCP config.
- **Deprecated:** `[[mcp.servers]] runners` allow-list is deprecated and ignored
  with a single warning per settings load (never a parse error). Custom agent
  `{mcp_config}` placeholder is deprecated and ignored with one warning per agent
  (the placeholder and preceding flag are dropped; `DMUXAI_MCP_CONFIG` remains
  scrubbed from child environments).
- Removed: native Windows support (packaging, launcher, docs). WSL keeps
  working. Revertable in one commit.

### Added

- **Follow-ups while a reply streams (SPEC-chat-followup-queue).** During a
  run the dashboard composer says "Send follow-up" and shows a Stop button. A
  prompt sent then is queued (marked `queued` in the chat) and starts on its
  own, in order, when the run ends. Queued follow-ups can be edited or removed
  (x) before they start, and Stop keeps the queue. View-only dashboards cannot
  queue.
- **Image attachments in the dashboard chat.** Paste an image (Ctrl/Cmd+V),
  drop it on the composer, or pick files with the paperclip button. Thumbnails
  (with a remove button) show before sending, and the sent message keeps them.
  Images are uploaded to `POST /api/attachments` (png, jpeg, gif or webp checked
  by magic bytes, up to 10 MiB each and 10 per prompt), saved under
  `.dmuxai/attachments/`, and reach the runner the same way as TUI clipboard
  images.
- **Chat button in the dashboard top bar.** One click (or Enter) goes back to
  the chat from the Diff or Graph view and closes the Memory and Skills
  popovers. The chat keeps its scroll position and the composer keeps its
  draft. Chat, Diff, Graph, Memory and Skills show which one is active
  (`aria-pressed`).

### Changed

- **ACP runners for Cursor and grok (SPEC-acp-runners).** grok defaults to
  ACP (`grok agent -m <model> stdio`); read-only internal turns start it as
  `grok --permission-mode plan agent ... stdio` and dmuxai also denies write and
  exec permissions itself. `[agents] grok_protocol = "legacy"` keeps
  streaming-json. Cursor stays on **legacy** stream-json with non-fast
  `composer-2.5` by default, because Cursor ACP only offers
  `composer-2.5[fast=true]`; with `[cursor] protocol = "acp"` a fast session is
  refused before any prompt is sent. Read-only turns use `session/set_mode` or a
  mode `configOptions` entry when the agent offers one. Configured MCP servers
  are passed as ACP `mcpServers`. A disallowed model is an error, not silently
  dropped. A denied permission or cancel ends the turn as cancelled (graph shows
  "Graph cancelled"). Execute activity rows show the command. agy and opencode
  keep their headless CLI modes (`[agents] opencode_protocol` is ignored with a
  warning).
- **CLI:** `dmuxai run` / `todo run` reject `--mode` with an error instead of
  running write-capable turns silently.
- **AGY:** normal agent turns no longer require observed file writes to succeed.
- **Single agent turn mode.** Removed `/mode`, the mode picker, and per-agent
  mode state. Every user turn runs in agent mode; judge/plan/replan use
  read-only adapter flags internally. CLI `--mode` and dashboard `set_mode` are
  ignored with a notice.

- **Dashboard center column uses the full width (SPEC-dashboard-fullwidth FR-1200..FR-1204).**
  The chat, graph and task checklist now fill the whole area between the
  sidebars instead of an 880px column, and the Documents panel is collapsible
  and collapsed by default.
- **ChatGPT-style dashboard chat (FR-1205..FR-1208).** The chat fills the
  window height with its own scrolling transcript, a rounded composer pinned at
  the bottom (Send inside), right-aligned user bubbles, plain agent text with
  styled code blocks, and a centered ~860px reading column.

- **Diff and Graph open from header buttons (FR-1211..FR-1216).** The change
  list (Diff) and the graph run (swimlane, plan approval, task checklist) are no
  longer inline in the center. `Diff` and `Graph` buttons next to To-dos open
  them over the center area (Esc or a second click closes; kept per tab). The
  Graph button shows `!` while a plan waits for approval and a dot while a run
  is active; a pending plan opens the Graph view once, and the chat always
  shows an inline approval card.

- **Agent processing inline in the chat (FR-1217..FR-1221).** Compact, muted,
  collapsible one-line rows: a live "Running <step> on <runner> · 2/8 steps ·
  29s" row whose steps open the Graph view at that node; "N actions" rows that
  fold the turn's tool activity; per-file rows on the document card that open
  Diff at that file; and an inline plan approval card with Approve / Edit /
  Reject. Line counts (+N/−M) are not shown because change records do not
  carry them.

- **Graphs follow the conversation (FR-1222..FR-1224).** Opening or switching
  to a conversation shows its latest stored graph run again (read-only; never
  another conversation's; a live run still wins; a run left mid-run shows as
  cancelled and is not resumed). Every chat exchange that started a run gets
  its own collapsed run row, and "Open in Graph" on an earlier run loads that
  run into the Graph view (`show_graph_run` command).

- **Sessions grouped by workspace folder (FR-1225..FR-1227).** The Sessions
  sidebar lists every workspace's sessions from the state dir (read-only),
  one group per folder: folder icon, bold name, muted parent path (or WSL
  distro), full path on hover. Rows are newest first with a compact time
  ("5h"); 3 per group with More/Less; the current workspace and the active
  session are highlighted; the filter spans all groups; collapsed groups are
  remembered per tab. Opening another workspace's session switches workspace
  and opens it there.

### Fixed

- **Custom agents that edit files but send no final message no longer fail
  (#146, FR-2125).** An agent turn that exits 0 with no reply, no JSONL error
  and no `failure_stderr` match used to be reported as "empty reply text". In
  an Implement (edit-allowed) turn, DmuxAI now compares `git status --porcelain`
  before and after the run: when the workspace changed, the turn completes with
  the notice "<label> finished without a final message; workspace files
  changed" instead of an error. An empty reply without a workspace change, and
  every read-only turn, still fail.

- **A model-catalog warning no longer turns unrelated failures into a runner
  handover (FR-2126).** The "model <m> is not offered by ..." hint is still
  attached to a failed turn, but the error kind becomes `model_unavailable` only
  when the error message itself reports an unknown or unavailable model. Other
  provider or process failures keep their kind and are no longer handed to the
  next runner in the fallback chain.

- **AGY keeps results after a recovered provider error (#151).** A transient
  provider error reported after AGY's final answer step no longer fails the
  turn; the result is kept with a Notice. Same behaviour for custom agents
  when the error arrives right after the final text. Mid-turn errors still fail.
- **AGY agent turns no longer pass `--sandbox`** (it made `cargo fmt`/`cargo test`
  fail with "Read-only file system"); read-only turns keep `--mode plan --sandbox`.
  AGY agent turns also get a short "Work efficiently" rule block.
- **Approving a fallback plan works again (FR-941, FR-950, TC-1011).** The
  1-node fallback revision (heuristic complex route, invalid plan twice, plan
  turn error/timeout, busy agent) stored its step without the implicit
  `task-1` reference, so `/graph approve` and the dashboard Approve were
  refused with "Approved plan steps are invalid: step must reference a task".

- **Agent replies no longer show twice (FR-1209, FR-1210).** The Documents
  panel printed each turn's output tail, which is the same text as the chat
  reply. Change records now carry the chat `message_id`; the reply stays in the
  chat with a compact document card ("Open in Diff"), and the Documents row
  keeps the changed files plus a one-line "Show in chat" reference.

## [0.2.2] - 2026-10-19

Dashboard layout, workspace and graph view changes requested by Dongjin on
2026-10-18, PRs #57-#60, #62-#66 and #70-#74 (milestone [v0.2.2](https://github.com/donggrri/dmuxai/milestone/2),
issues #54-#56 and #61, plus the grok runner Dongjin added on 2026-10-19). Linux is the supported platform. The Windows target
still compiles and passes clippy, but the live workspace switch returns 501 on
Windows (see ROADMAP "Later").

### Added

- **Built-in grok runner (SPEC-grok-runner FR-890..FR-900, SPEC-model-policy FR-910..FR-912, #66).** When `grok` is on
  `PATH`, `DMUXAI_GROK_BIN` names it, or `~/.grok/bin/grok` is executable, DmuxAI
  adds a headless `grok` chat runner (`grok -p` with streaming-json). Models are
  `grok-*` without `fast` and default to `grok-4.7`. A logged-out CLI still lists
  the runner and asks for `grok login`. `[agents] builtin_grok = false` hides it,
  and an `[[agents.custom]]` entry named `grok` replaces it. With
  `allowed_runners` unset, this built-in preset takes no graph nodes until
  `grok` is listed. A machine that has grok installed gains the chat runner and
  does not gain grok graph nodes until that list includes it. Model policy:
  any id containing `fast` is rejected for every runner, `grok-*` ids only on
  the grok runner, and Cursor stays `composer-2.5` only.

- **Horizontal swimlane graph view (SPEC-graph-swimlane FR-880..FR-885, UX-880, UX-881, #61).**
  The Graph view's subway map is replaced by a timeline: one lane per runner
  (with its latest model), time left to right with nice ticks, and each step as
  a card placed at its start and as wide as its duration. Close cards stack
  into sub-rows. A "now" line shades the future; running cards pulse and have
  a striped tail. Pending cards show `est. start +…` and `~duration` (median of
  finished steps of the same role), and a step after a failed dependency is
  marked `BLOCKED`. Dependency arrows never loop back over their source card,
  and their vertical legs avoid other cards. The detail panel is now an overlay
  drawer, so the timeline keeps its width. Fit never shrinks text below 11px.
  The light theme gets a dedicated pending color (`--graph-pending`, at least
  3:1). Graph nodes now persist `started_at_ms` / `finished_at_ms`.

- **Workspace directory selection and live switch (SPEC-workspace-dir FR-870..FR-875, NFR-870, #56).**
  A global `-C DIR` / `--workspace-dir DIR` flag and user-config `[workspace] dir`
  set the active workspace for every mode (flag > `DMUXAI_WORKSPACE` > user
  config `[workspace] dir` > current directory). Paths are canonicalized and
  validated (must be a writable directory and not `/`, the DmuxAI state/config
  dirs, or credential directories such as `~/.ssh`, `~/.aws`, `~/.gnupg`, or
  runner credential folders); invalid paths exit with code 2. The web dashboard
  header shows the `~`-abbreviated, middle-ellipsized workspace path as a button
  that opens `#workspace-dialog` with live validation (`POST /api/workspace/validate`),
  an MRU recent-paths list (`recent-workspaces.json`, max 10), and a directory-only
  browser (`GET /api/workspace/dirs`) confined to `$HOME` and `[workspace] browse_roots`.
  Confirming a switch (`POST /api/workspace/switch`) guards against busy turns,
  performs a preflight check, cleanly shuts down warm processes and session
  state, and on Unix `exec`s `dmuxai` into the new workspace on the same port,
  bind address and token while the browser reconnects automatically.

- **Left sessions sidebar and running conversation marks (SPEC-session-sidebar FR-860..FR-864, UX-860, #55).**
  The conversation list moves from the in-panel box into a collapsible 320px
  left sidebar (`#sessions-sidebar`, header toggle `Sessions`) with a filter
  input and `New` button. Each row shows the conversation title, last agent,
  relative updated time (with ISO timestamp tooltip), and a reduced-motion-aware
  spinner while a turn is running; the active conversation is listed first with
  `aria-current="true"`. Collapse state persists per workspace in `localStorage`
  (default open above 1200px, overlay drawer at 900px and below). Snapshot
  `SessionConversation` entries gain `last_agent`, `turn_count` and `running`
  (capped at 200, 2s cache TTL while any conversation is running), and the TUI
  conversation picker (`F3` / `/conversations`) shows a `● running` mark on
  in-flight conversations.

- **Resizable dashboard sidebars (SPEC-sidebar-resize FR-970..FR-974, UX-970..UX-971, #71).**
  On viewports wider than 900px, the left sessions sidebar and the right
  Files/To-dos sidebar each get a drag handle on their inner edge (pointer,
  pen or touch). Widths are clamped to 180px..min(50% of the viewport, the
  space left after the other sidebar and a 360px content area), re-clamped on
  window resize, and stored in `localStorage` (`dmuxai.sidebar.width.left` /
  `.right`). The prompt box stays centered between the open sidebars at any
  width. Handles are keyboard accessible (`role="separator"`, arrows 16px,
  Shift 64px, Home/End, Enter or double-click resets to 320px). At 900px and
  below the handles are hidden and the overlay drawers are unchanged.

### Changed

- **Centered prompt box across sidebar states (SPEC-centered-prompt FR-850..FR-852, UX-850, #54).**
  On viewports above 900px, the dashboard reserves space for open docked
  sidebars via `--left-dock` and `--right-dock` on `body` and keeps `main`
  (`max-width: 880px; margin-inline: auto`) and `.session-prompt` centered in
  the remaining content area instead of shifting off-centre with a fixed right
  margin. At 900px and below, sidebars stay overlay drawers and the prompt box
  remains centered in the viewport.

### Fixed

- **TUI conversation picker width (SPEC-session-sidebar FR-865, #70).** The F3
  picker was a fixed 76 columns, so the agent and time were cut off in wide
  terminals. It now takes about 90% of the terminal width (60 to 160 columns,
  never wider than the terminal or the rows need) and shortens long titles
  with `…`, so the running mark, id, turn count, agent and time stay visible
  at 80, 120 and 200 columns.

- **TUI picker rows never overflow (SPEC-session-sidebar FR-865, #73).** With a
  long custom agent label or a terminal under 60 columns, the agent and time
  were still clipped. Fields now give way in a fixed order (title, then the
  agent label with `…`, then the id, the turn count, the title, the agent, and
  `● running` becomes `●`), so the time and the running mark always fit.
  Control, zero-width and bidi characters in titles become spaces, so each
  conversation stays on one row.

- **Process-group kill on Unix (#63 for the MCP server, #64 for the rest).** `kill` now receives `--` before
  the negative process-group id when DmuxAI stops a custom agent, a Cursor
  warm process, the MCP server's children, or an Office conversion. Without
  it, some `kill` builds read `-<pgid>` as an option and left the group running.

- **grok turns no longer hang after the final reply (SPEC-grok-runner FR-913..FR-917, #72).**
  In grok 1.0.62, a background command that finished during a turn queued an
  auto-wake prompt that headless `grok -p` never ran, so the process idled
  forever after its `end` line. The grok preset now sets `GROK_AUTO_WAKE=0` and
  passes `--no-wait-for-background`. Custom agents gain `done_when`: the grok
  `end` line now ends the turn, and DmuxAI then stops the process group, so a
  child left holding stdout cannot keep the turn open. The 900 s timeout
  remains only as a last resort. Text before and after a tool call is now
  separated by a blank line instead of running together (`text_break_when`).
  [docs/agents/grok-build-delegation.md](docs/agents/grok-build-delegation.md)
  explains how to delegate work to Grok Build with fewer tokens.

- **grok tool calls show as activity (SPEC-grok-runner FR-980, #74).** grok's
  streaming-json `tool_call` / `tool_call_update` lines now become activity
  rows (`▸ read src/app.rs`, `▸ run cargo test ✓ 4.2s`) and the TUI status
  detail, the same way agy and cursor tools do. A long grok turn no longer
  shows only "running".
- **Dashboard shows the live activity (SPEC-running-indicators FR-981, #74).**
  `agents[].activity` carries the TUI status detail; the agent chip and the
  `Running` pill show it while the turn runs.
- **Cancelled turns are marked (SPEC-running-indicators FR-982, #74).** After a
  cancel (Ctrl+C, dashboard Cancel, `/api/command cancel`) the transcript gets
  one `<agent> turn cancelled.` line after the partial reply, for every runner,
  and the stored turn is `cancelled`. Before, the adapter's late `Cancelled`
  event was dropped and no line appeared.
- **Welcome text lists the registered runners (SPEC-first-run FR-983, #74)**, for
  example `Runners: cursor, agy, codex, grok.`, instead of a hardcoded
  "Codex, Cursor, and AGY".
- **The dashboard token stays in the TUI (SPEC-web-dashboard FR-984, #74).** The
  `dmuxai dashboard: http://…/?token=…` notice is TUI-only; it is no longer in
  dashboard snapshots, `/api/state`, SSE, headless output or agent context.

### CI

- Verify runs on `ubuntu-latest`, cancels superseded runs, and skips the Rust
  job for docs-only changes and for draft PRs (it runs when a PR is marked
  ready) (#63).

## [0.2.1] - 2026-10-18

Dogfood fixes from the 2026-10-17 Linux trial of v0.2.0, PRs #39 and #47-#52
(milestone [v0.2.1](https://github.com/donggrri/dmuxai/milestone/1), issues
#40-#46). Linux is the supported platform for this release. Windows builds
still compile, but the new features are not re-checked on Windows, and the
Cursor pre-start has no Windows job object yet (see ROADMAP "Later").

### Added

- **Built-in opencode runner (SPEC-first-run FR-810..FR-812).** When `opencode`
  is on `PATH` (or `DMUXAI_OPENCODE_BIN` names it) and no `[[agents.custom]]`
  entry is named `opencode`, DmuxAI registers an `opencode` runner. It uses the
  documented opencode command and the free-model policy
  (`allowed_models = "^opencode/.*-free$"`); the first allowed listed model is
  the default. Model listing times out after 10 seconds. A failed or empty
  listing still shows the runner, and selecting it or sending a prompt names
  the policy and how to override it. A user `[[agents.custom]]` named
  `opencode` replaces the preset; `[agents] builtin_opencode = false` hides it.
- **`dmuxai init [--workspace] [--force]` (FR-814).** Writes a commented starter
  `dmuxai.toml` to the user config, or to the workspace with `--workspace`. It
  lists the runners found on `PATH` and refuses to overwrite without `--force`.
- **Running indicators (SPEC-running-indicators FR-820..FR-824).** Each agent
  has a run state (`idle`, `running`, `done`, `failed`, `cancelled`) with start
  and end times, exposed in the dashboard snapshot and `/api/status`. The TUI
  status bar shows a spinner and live elapsed seconds while a turn runs, then
  `✓`, `✗` or `■`; `reduced_motion` shows a static mark. The web dashboard adds
  a header status pill, spinners on agent chips and running graph nodes, and a
  tab-title prefix.

- **Documents folder tree in a right sidebar (SPEC-docs-tree, #43).**
  `GET /api/docs/tree?dir=` lists one directory at a time, with the same
  confinement, ignore and symlink rules as the flat list (FR-830, FR-831). The
  dashboard has a toggleable right sidebar (header `Files` button) with a
  collapsible, lazily loaded tree; the path filter, preview and edit work as
  before. Expanded folders persist per workspace; it is keyboard accessible and
  becomes an overlay drawer below 900px (FR-832, FR-833, UX-830).

- **To-dos in the sidebar (SPEC-todo-sidebar, #44).** The to-do UI (list,
  add form, Jira field, MCP import) moved from the main column into a `To-dos`
  tab of the right sidebar, opened from a header `To-dos (n)` button whose badge
  counts open to-dos. The list can be filtered by state (open, done, all) and
  searched. Files and To-dos share the sidebar as tabs; the active tab persists
  per workspace, and Esc closes the sidebar unless you are typing or the
  preview is open (FR-840..FR-842, UX-840).

- **Cursor pre-start (SPEC-cursor-latency FR-805..FR-807).** In the TUI and
  dashboard, DmuxAI starts the next `cursor-agent` process while you type and
  hands it the prompt on send, saving an indicative ~1.4–2.1 s of measured
  latency per turn (depending on typing and idle time between turns). The process
  is reused only when its program, arguments, working directory and environment
  match, and is reaped on a mode or model change, `/new`, idle expiry
  (`[cursor] prewarm_idle_secs`, default 300) or quit. Headless `dmuxai run` and
  graph nodes never pre-start; `[cursor] prewarm = false` turns it off.

### Changed

- **Graph routing exception for the built-in opencode runner (FR-813).** With
  `[graph] allowed_runners` unset, every runner may take graph nodes except the
  built-in opencode preset. List `opencode` in `allowed_runners` to allow it.
  Your own `[[agents.custom]]` agents keep the previous rule. Single-agent runs
  and TUI or dashboard selection are unchanged. Existing v0.2.0 users who have
  `opencode` on `PATH` and no `opencode` custom agent will see a new `opencode`
  runner in chat.
- `[agents]` without `[[agents.custom]]` (for example, only
  `builtin_opencode`) no longer clears the custom agents from the other config.

### Fixed

- **Cursor text shown twice (SPEC-cursor-stream-dedupe FR-800, FR-801, #40).**
  With `--stream-partial-output`, cursor-agent repeats each text segment as an
  aggregate event before a tool call. DmuxAI showed that segment a second time
  in the TUI and the dashboard. Aggregates now add only text that was not
  already streamed; streams without partial deltas show each segment once.

### Docs

- README: new "First run" section covering the built-in runners, opencode
  detection and its free-model policy, and `dmuxai init`.
- README: the Linux/WSL install steps match the release archive
  (`dmuxai-linux-x86_64/{dmuxai,README.md,CHANGELOG.md}`), with
  `mkdir -p ~/.local/bin`, the `install` command, a `tar --strip-components=1`
  one-liner, and a PATH note.

## [0.2.0] - 2026-10-17

Changes since v0.1.1 (2026-08-24), PRs #1-#38.

### Added

- **Local web dashboard (slices A-H).** `dmuxai --web` runs the TUI with a
  dashboard beside it. `dmuxai serve` runs the dashboard view-only. The
  dashboard binds to 127.0.0.1, needs a per-start access token, and rejects
  foreign Origin/Host. Binding elsewhere requires `--allow-remote`, which
  prints a warning.
  - **Slice A, live graph (#27):** running, done and pending nodes with
    runner and model, live elapsed time, and agent busy chips over SSE.
  - **Slice B, to-do board (#29):** persistent per-repo to-dos with a CRUD
    API. A to-do can run as a single agent turn or as a graph, and its status
    follows the run.
  - **Slice C, shared MCP servers (#31):** a merged `[[mcp.servers]]` config
    from user and repo files, passed to every runner (codex, cursor,
    opencode, custom agents). Jira/Confluence import into to-dos, Jira key and
    link strips on cards, secrets redacted in `/api/mcp/servers`.
  - **Slice D, themes (#30):** dashboard light/dark/system with an accent
    color. TUI background, foreground, border and per-agent colors, shared
    with the dashboard.
  - **Slice E, Obsidian memory (#33):** `[memory]` vault integration with
    `/remember` and `/memory`, an approval queue for agent-proposed notes,
    memory context injection, and a `dmuxai mcp-memory` stdio server.
  - **Memory MCP auto-registration (FR-733, #38):** when `[memory]` is
    configured, a built-in `dmuxai-memory` entry is added to the shared MCP
    server list, so every runner can use the vault. A user or repo entry with
    the same name overrides it, and `enabled = false` turns it off.
  - **Slice F, document preview and edit (#34):**
    - workspace file browser and per-turn changed-files feed;
    - clickable file links in agent output and in the TUI (OSC 8);
    - GitHub-style Markdown with a split edit view, saved with a sha256
      conflict check;
    - HTML preview in a sandboxed iframe;
    - Office files rendered through headless LibreOffice.
  - **Slice G1, agent API (#35):**
    - headless `dmuxai run|todo|status|events` with `--json` and stable exit
      codes;
    - `POST /api/prompt` and the token HTTP API, documented in
      `docs/API.md`;
    - a stdio MCP server (`dmuxai mcp`);
    - state-change events in `.dmuxai/events.jsonl`, available over SSE and
      `GET /api/events/log?since=`;
    - optional `[notify]` webhooks and command hooks, with stall detection.
  - **Slice G2, dashboard parity (#36):** a chat panel with a streaming
    transcript and a prompt box, plus agent/mode/model/effort pickers. Every
    slash command is reachable from a button or the Ctrl+K palette, along
    with cancel, new/load conversation and share (`POST /api/command`). A
    parity test fails when a TUI command has no dashboard control.
  - **Slice H, graph view (#32):** the graph run drawn as a subway map, with
    a layered layout, dependency edges, and a per-node log tail and changed
    files.
- **Custom agents (#8):** `[[agents.custom]]` attaches any headless agent CLI
  (command template, prompt via argument or stdin, JSONL or text output,
  resume, per-run temp config). The built-in opencode presets use it.
- **`/compact` (#9):** an alias for `/summarize`, with an optional focus
  argument.
- **Graph on by default, with a live status line (#11).** `[graph]
  allowed_runners` and a user-level config at `~/.config/dmuxai/dmuxai.toml`
  (#19). The plan header shows the effective model per runner (#23).
- **Tool and thinking activity display (#13):** collapsed by default,
  toggled with Ctrl+O and `/details`, and configured with `[ui] show_tools`
  and `show_thinking`.
- **Windows:**
  - WSL launcher `dmuxai-launcher`, with environment checks, path
    conversion, and argv-only launch (#14).
  - A zip package with per-user install/uninstall and a Start-menu shortcut
    (#15).
- **Per-repo conversation DB and `DMUXAI_STATE_DIR` (#20).**
- **Spec tooling:** a SPEC index generator, plus cross-spec ID uniqueness
  checks (#22).
- **Agent test helpers (#25).**
- **Earlier work since v0.1.1:**
  - agent-graph orchestration and multi-model policy (#4)
  - speaker colors and `[theme]` (#5)
  - image attachments (#3)
  - MISSION.md and permission hardening (#2)
  - the spec-driven test plan (#7)
  - docs (#1, #10)

### Changed

- **Cursor runner:** always pinned to `composer-2.5` (#16).
- **AGY:**
  - idle timeout
  - a foreground-only Implement prompt (#21)
  - a terminal lifecycle fix (#26)
- **Release workflow:** now also builds a static (musl)
  `dmuxai-linux-x86_64.tar.gz` with a SHA-256 checksum for WSL and Linux users. It is published to the same
  GitHub release as the Windows zip. The tarball holds only `dmuxai` (run it
  inside WSL or on Linux). The Windows zip adds `dmuxai-launcher.exe`, which
  opens DmuxAI inside WSL.
- **Docs:**
  - README section "Calling dmuxai from an agent", with Claude Desktop MCP
    examples for Linux and for Windows via WSL (not yet tested with Claude
    Desktop itself);
  - refreshed dashboard screenshot and an updated code map;
  - personal paths removed from the README and review notes;
  - SPEC, PLAN and TASKS statuses for the v0.2.0 slices, recorded in
    `docs/reviews/REVIEW-v0.2.0-release.md`.

### Fixed

- **TUI stabilization (#12):**
  - `--help` works without a TTY
  - the status line fits the terminal
  - the AGY model cache
  - Enter after a paste
- **Slash commands (#18):** command parsing, an unknown-command guard, and
  the redraw tick.
- **Implement mode (#26):** plan-only detection, and cancelling while busy.
- **F2 model selection (#6):** the model is honored per runner, and colors
  can be forced under `NO_COLOR`.
- **Event log on Windows (#37):** an append no longer fails when it finds the
  `.dmuxai/events.lock` file pending deletion by another handle (Windows
  reports "Access is denied"). It now retries.
- **Builds:**
  - the non-Windows `dmuxai-launcher` stub (#17)
  - bash-only spec-index tests are gated on Windows (#24)

[0.5.301]: https://github.com/donggrri/dmuxai/compare/v0.5.3...v0.5.301
[0.5.3]: https://github.com/donggrri/dmuxai/compare/v0.5.2...v0.5.3
[0.5.2]: https://github.com/donggrri/dmuxai/compare/v0.5.1...v0.5.2
[0.5.1]: https://github.com/donggrri/dmuxai/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/donggrri/dmuxai/compare/v0.4.1...v0.5.0
[0.4.1]: https://github.com/donggrri/dmuxai/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/donggrri/dmuxai/compare/v0.3.1...v0.4.0
[0.3.1]: https://github.com/donggrri/dmuxai/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/donggrri/dmuxai/compare/v0.2.2...v0.3.0
[0.2.2]: https://github.com/donggrri/dmuxai/compare/v0.2.1...v0.2.2
[0.2.1]: https://github.com/donggrri/dmuxai/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/donggrri/dmuxai/compare/v0.1.1...v0.2.0
