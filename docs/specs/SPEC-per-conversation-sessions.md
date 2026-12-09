# SPEC: Per-conversation agent sessions

Status: Implemented
Owner: DmuxAI
Created: 2026-12-08
Baseline: `203108a`
Related: GitHub issue #476; SPEC-concurrent-conversations FR-1620..FR-1625, FR-1669 (#122, #143); SPEC-chat-followup-queue

## 1. Decision summary

One dashboard (or TUI) process can run turns in several conversations at once (SPEC-concurrent-conversations), but only with *different* agents: one adapter per agent, and `active_turns` keyed by agent. A prompt for agent X in conversation B while X runs in conversation A is refused with `agent 'X' is running in another conversation (<title>); wait or pick another agent`.

This change lets the same agent (cursor-agent, agy, codex, opencode, grok, any custom agent) run in several conversations at the same time. Each conversation that runs agent X gets its own adapter session (its own runtime loop and child process). Running-turn state is keyed by `(agent, conversation)`. A small, configurable cap limits how many conversations may run one agent at once. Extra sessions are stopped after they sit idle.

This supersedes the "different conversation" refusal in FR-1623. Everything else in SPEC-concurrent-conversations stays.

## 2. Scope

### In scope

- Dashboard prompt submission (`/api/prompt`, chat box) and the TUI submit path, which share `App`.
- `App` running-turn state, output routing, cancel, activity rows, follow-up queue, busy/run state, and Sessions `running` flags, keyed by `(agent, conversation)` instead of agent.
- A per-agent session pool inside `App`: the existing adapter stays the agent's primary session; extra sessions are spawned on demand for other conversations.
- User/repo config key `[agents] max_sessions_per_agent`.
- Idle cleanup of extra sessions.
- README / CHANGELOG text for the key.
- Agent lifecycle events and the stall timer, keyed by `(agent, conversation)` the same way running turns are.

### Out of scope / non-goals

- Graph runs. A graph run still blocks other sends exactly as before (SPEC-concurrent-conversations scope). Graph nodes keep using the primary session.
- Headless `dmuxai run`, board child runs, fan-out legs: they already run in their own process or their own adapter path and are unchanged.
- Two running turns in the *same* conversation. The follow-up queue behaviour of FR-1623 is unchanged.
- MCP tools and the MCP server. No MCP change.
- Sharing one runner child process between conversations (multiplexing a session id over one process).
- Persisting sessions across restart. Native resume still comes from the stored provider session id in `AgentRequest.resume_session`.
- New dashboard UI. The cap message reuses the existing busy/409 notice.
- `--progress` heartbeats. A runner `OutputLine` still does not reset the heartbeat timer, and collapsed heartbeat rows stay as shipped in #499 (FR-769, FR-2432).

### Decisions

| ID | Decision |
| --- | --- |
| OQ-4640 | The cap counts conversations with a *running* turn for that agent, including the primary session's conversation. An idle kept-alive session does not count. |
| OQ-4641 | Default cap 3. Valid range 1..=8; values outside the range are clamped and a one-line config warning says so (`[agents] max_sessions_per_agent = 0 is outside 1..8; using 1`), and a non-integer value is a config error like other `[agents]` keys. `1` restores the old behaviour (one conversation per agent) but with the cap message below. |
| OQ-4642 | Idle timeout for an extra session is a constant 600 s (not configurable). The primary session is never stopped by idle cleanup. |
| OQ-4643 | The model and effort selected for agent X apply to every session of X. A new extra session receives the current selection before its first turn. Changing the selection updates the primary and every idle extra session; a running turn keeps the model it started with. |
| OQ-4644 | Model catalog requests, status (`request_status`), prewarm and login checks go to the primary session only. |

## 3. Terms

| Term | Meaning |
| --- | --- |
| Primary session | The adapter `App` spawns for each agent at startup (today's only adapter). |
| Extra session | An adapter spawned on demand for agent X when X is already busy in another conversation. Bound to one conversation. |
| Session key | `(agent, conversation id)`. |
| Running conversation count | Number of distinct conversations with a running turn for agent X. |

## 4. Requirements

| ID | Pri | Requirement |
|---|---|---|
| FR-4640 | Must | A prompt for agent X in conversation B starts immediately when X runs a turn in another conversation A and the running conversation count for X is below the cap. It is not queued, not refused, and A keeps running. B's turn runs on a session bound to B (an idle extra session already bound to B, else a free primary session, else a newly spawned extra session). |
| FR-4641 | Must | Running-turn state is keyed by session key. Output events are routed by `(output.agent, output.conversation_id)` (and turn id) to the matching running turn; output of A's turn never lands in B's transcript, streaming message, tool rows, activity rows, usage or run state, and vice versa. |
| FR-4642 | Must | Cancel in conversation B cancels only B's turn (B's session). A keeps running. Ending one turn (completed, cancelled, error, runner exit) clears only that session key's running state, so later prompts in the other conversation are not blocked or queued. |
| FR-4643 | Must | Per-conversation behaviour that exists today keeps working per session key: the follow-up queue (a second prompt in a conversation whose turn is running is still queued), offscreen activity retention (FR-1669), Sessions `running` flags (FR-1624), `session.run_active` for the displayed conversation, busy-retry of a refused start, and runner fallback hand-over. |
| FR-4644 | Must | When the running conversation count for X has reached the cap, a prompt for X in another conversation is refused with `409` (dashboard) / a notice (TUI) and the text `agent 'X' is already running in N conversation(s) ("Title A", "Title B"); wait for one to finish or pick another agent` (`conversation` when N is 1, else `conversations`; titles are the running conversations' titles, at most 3 shown with `+K more`, each cut to 40 characters). The message does not name a config key. Nothing is queued, spawned or written to the transcript. |
| FR-4645 | Must | `[agents] max_sessions_per_agent` (user or repo config, repo wins) sets the cap, default 3, clamped to 1..=8 (OQ-4641). |
| FR-4646 | Must | An extra session that has had no running turn for 600 s is stopped (adapter dropped, worker task ended, child process gone). Starting a new conversation, deleting a conversation or quitting stops that conversation's extra session when it is idle; quitting stops all sessions. A later prompt in that conversation spawns a new session and resumes with the stored provider session id. |
| FR-4647 | Must | A new extra session gets the agent's current model and effort selection before its first turn (OQ-4643); catalog, status and prewarm requests use only the primary session (OQ-4644). |
| FR-4648 | Should | Spawning extra sessions goes through one factory on `App` (the same `spawn_*_adapter` functions used at startup, with a retained event sender), so unit tests can inject fake adapters. |
| FR-4649 | Must | Agent lifecycle events (`pending`, `started`, `running`, `completed`, `error`, `cancelled`) are per (agent, conversation). Each turn emits its own sequence with `task` set to that turn's conversation id. Finishing a turn emits `completed`, `error`, or `cancelled` for that turn even when another conversation's turn of the same agent is still running. |
| FR-4650 | Must | The stall timer is per turn (runner and conversation). Output from one conversation does not reset another conversation's timer. After a turn ends (`completed`, `error`, or `cancelled`), that turn's stall entry is removed, so later activity or ticks emit no `stalled` event for it. A `stalled` event carries that conversation id as `task`. Single-conversation stall reset (FR-769) is unchanged: that turn's own output still resets its timer, and `stall_after_secs = 0` still disables detection. |
| FR-4651 | Must | `dmuxai status --json` tracks each agent run per (runner, conversation `task`). `agents[].run.state` is `running` while any of that runner's conversations is still active (`pending`, `started`, `running`, or `stalled`). It becomes a terminal state only after every one of those conversations has finished. Activity for a conversation that is still running updates that run's `last_output_at_ms`. A single conversation produces the same `run` object as before. |
| FR-4652 | Must | An activity event (tool progress, file edit, or output heartbeat) whose turn is already gone is not written. It is not labelled with the conversation that happens to be open, and it does not reset another conversation's stall timer. |
| FR-4653 | Must | When a runner has any event with a conversation id, a non-terminal entry that has no conversation id does not keep `dmuxai status` `running`. A non-terminal entry that does have a conversation id stays `running` no matter how old it is, including when its last event is `stalled` and when another conversation completed more than 600 s later. A terminal event (`completed`, `error`, `cancelled`) ends only that conversation. A log whose events all omit the conversation id is unchanged. |
| FR-4654 | Must | Cancelling a turn, a runner process-exit error, and shutting dmuxai down each append one terminal agent event (`cancelled` or `error`) whose `task` is that turn's conversation id. After every open turn of a runner has such an event, `dmuxai status` for that runner is not `running`. A kill that never runs shutdown may leave the turn `running`. A `stalled` event is written only while that conversation's stall entry is still busy, in the same lock that a terminal event uses to clear it, so `stalled` cannot be appended after that conversation's `cancelled`. |
| FR-4655 | Must | When a graph run completes or is cancelled, each still-running node turn is removed only after a `cancelled` agent event whose `task` is that turn's conversation id. When the graph fails, that event is `error`. |
| NFR-4640 | Must | No new dependency, no MCP change, no new HTTP route, no dashboard JS change beyond what the existing busy notice already shows. One process per running session; idle sessions above the primary do not live longer than the idle timeout plus one tick. |

## 5. Acceptance scenarios and test design

| TC | Covers | Test |
|---|---|---|
| TC-4640 | FR-4640, FR-4641 | Automated (`src/app.rs` unit, fake adapters): start agent X in conversation A, switch to B, send X. Expected: accepted, not queued; a second session for X exists; both turns run; each conversation's transcript holds only its own reply after both complete. |
| TC-4641 | FR-4641 | Automated: interleave streaming text and activity events for X from A and B (each tagged with its conversation id). Expected: A's text/activity only in A (offscreen retention for the non-displayed one), B's only in B. |
| TC-4642 | FR-4642 | Automated: two running X turns (A, B); cancel B. Expected: only B's session gets `cancel`; A completes normally; B's running state cleared; a new prompt in B starts. |
| TC-4643 | FR-4643 | Automated: with X running in A and B, a second prompt in B is queued (follow-up queue) and starts when B's turn ends, while A still runs; Sessions `running` true for both, then each clears with its own turn. |
| TC-4644 | FR-4644, FR-4645 | Automated: `max_sessions_per_agent = 2`, X running in A and B, send X in C. Expected: `RunTodoError::Busy` with the exact cap text (plural, both titles); no session spawned; C transcript unchanged. With `1`, the second conversation is refused with the singular text (`1 conversation`). |
| TC-4645 | FR-4645 | Automated (settings): missing key → 3; `0` → 1 and `20` → 8, each with the clamp warning; `2` → 2 with no warning; string value → config error. |
| TC-4646 | FR-4646, NFR-4640 | Automated: an extra session idle past the timeout (injected clock or test hook) is dropped on tick; the primary is never dropped; a later prompt in that conversation spawns a new session and passes `resume_session`. |
| TC-4647 | FR-4647 | Automated: select model M for X, then start X in a second conversation. Expected: the new session receives `select_model(M)` before `send`; `request_models` / `request_status` are only sent to the primary. |
| TC-4648 | FR-4640, FR-4644, NFR-4640 | Web (`tests/web_per_conversation_sessions.rs`, fake runner): two conversations run the same fake agent at once; both show the running spinner in Sessions and both replies arrive. Manual (dashboard, fake runner): screenshots of two conversations running the same agent, and the cap-reached notice. |
| TC-4649 | FR-4649 | Automated (`src/app.rs` unit): two conversations run the same agent; finish A, then B. Expected: one `completed` per conversation with `task` equal to that conversation id; A's `running` phase comes from A's text and B's from B's tool. No `stalled` event while the turns are live or immediately after both finish. |
| TC-4650 | FR-4650 | Automated (`src/events.rs` unit, fake clock): two tasks on one runner; A keeps producing output and B is silent for `stall_after`. Expected: one `stalled` for B with `task` = B and none for A. After both turns are idle, the detector holds no entry for them, a later tick emits no `stalled`, and activity for an idle turn does not start the timer again. |
| TC-4651 | FR-4651 | Automated (`src/agent_api.rs`): two conversations on one runner; complete A while B is still started. Expected: `run.state` is `running` and `started_at_ms` is B's start. An activity event for B keeps `running` and sets `last_output_at_ms` to that event. After B completes, `run.state` is `done`. |
| TC-4652 | FR-4652 | Automated (`src/app.rs` unit): two conversations on one agent; finish A, then deliver a tool-progress event for A's turn while B is open. Expected: no new activity event, and B's stall timer does not move. |
| TC-4653 | FR-4653 | Automated (`src/agent_api.rs`): (d) no-id `started` then an id-bearing `completed` → `done`. (b) one conversation has only `started` and another `completed` 700 s later → still `running`; activity after that gap stays `running`. (c) last event `stalled`, then another conversation's `completed` → still `running`. A `cancelled` event for the only open conversation → not `running`. |
| TC-4654 | FR-4654 | Automated (`src/app.rs`): cancel, a process-exit error, and shutdown each write exactly one terminal agent event with `task` equal to that turn's conversation id. With no other open turn, `dmuxai status` is not `running`. |
| TC-4655 | FR-4655 | Automated (`src/app.rs`): two agents have running turns in the graph conversation. Completing or cancelling the graph writes one `cancelled` per turn with that conversation id. Failing the graph writes `error` instead. |

## 6. Amendment to SPEC-concurrent-conversations

FR-1623: the sentence "A prompt for agent X while X runs in a *different* conversation is refused with `409` …" is replaced by FR-4640 and FR-4644 here. "At most one running turn per (conversation, agent)" and the same-conversation follow-up rule stay. TC-1623 (`tc_1623_same_agent_other_conversation_refused`) is updated to the cap case (limit 1) or replaced by TC-4640 / TC-4644. The scope line "running the same agent in two conversations at once" moves from out of scope to this spec.
