# SPEC: Runner output liveness

Status: implemented
Created: 2026-12-09
Related: GitHub issue #479. Parent: [SPEC-agent-api](SPEC-agent-api.md) (OQ-762, FR-769, FR-2432). Unchanged transcript rules: [SPEC-cursor-stream-dedupe](SPEC-cursor-stream-dedupe.md) (FR-3892, FR-3893). Run detail stream: [SPEC-dashboard-ui-polish](SPEC-dashboard-ui-polish.md) (`src/web/assets/runs.js`).

## Problem

On a long `cursor-agent` run the dashboard Run detail shows `Stalled` with `no runner output for 600s`, and heartbeats such as `running 2893s; last output 780s ago`, while the agent is editing files and running `cargo test`. A heartbeat row about every 30 s buries the few real `activity` rows. Repro: `dmuxai run "Run the shell command: sleep 80 ; echo finished. After it completes, tell me what it printed?" --agent cursor-agent --json --progress` prints `heartbeat running 71s; last output 60s ago` while the tool call is still running.

`src/agent/cursor.rs` `normalize_event` emits no `AgentEvent` for a cursor stream `tool_call` except flushing prior narration into `Activity`. The cursor read loop never emits `AgentEvent::OutputLine`. `src/agent/custom.rs` and `src/agent/agy.rs` emit `OutputLine` for each parsed stdout JSON line. `ProgressTracker::observe_heartbeat` (`last_output_ms`) and `events.rs` `StallDetector` only move when those events arrive, so only assistant-derived events count as runner output.

## Decisions

- Emit `OutputLine` from the cursor stdout read loop (`stream_child`), beside `normalize_event`, the same way `agy.rs` and `custom.rs` do. Do not add `OutputLine` inside `normalize_event`: existing tests treat some aggregates as an empty event list.
- `type_label` is the stream `type`. When `type` is `tool_call` and `subtype` is non-empty, `type_label` is `tool_call:<subtype>` (for example `tool_call:started`). A parsed object with no `type` still emits `OutputLine` with `type_label: None` so the line counts as output.
- Reuse `ProgressTracker::observe`. `OutputLine` sets `last_output_ms` and, when `type_label` is non-empty, the type on the next `kind:"heartbeat"` summary (`(type=…)` from FR-2432). It does not append its own progress line and does not restart the heartbeat interval. Stdout that arrives more often than every 30 s still produces a heartbeat about every 30 s, so a run is not `stalled` under OQ-2801 only because tool JSON keeps arriving. Do not add a second timer.
- Headless `dmuxai run` and dashboard (`--web`) turns must treat `OutputLine` as stall activity (`EventSink::note_activity` / `StallDetector::activity`). Do not append one `events.jsonl` row per stdout line. `maybe_emit_activity_event` stays limited to tool, file_edit, and the 30 s text-delta output row (FR-1775).
- Run detail collapse is display-only in `src/web/assets/runs.js`. `dmuxai runs show --progress` prints stored `progress.jsonl` lines in `runs_show_output` and does not share that renderer, so its text stays one line per heartbeat. SSE and JSON stay one object per heartbeat.

## Scope

### In scope

- Cursor adapter: every successfully parsed stdout JSON object counts as runner output via `AgentEvent::OutputLine`, including at least `tool_call` (`started` and `completed`), `thinking`, `assistant`, `system`, and `user`.
- Stall activity and heartbeat last-output age for headless and web runs follow those `OutputLine` events. The heartbeat write interval does not.
- Run detail collapses consecutive `heartbeat` progress rows.
- When this behavior is implemented, `CHANGELOG.md` Unreleased (Fixed) gains one line: `cursor-agent tool calls now count as runner output, so busy runs are no longer reported stalled; Run detail collapses consecutive heartbeat rows (#479).`

### Out of scope

- New settings, toggles, MCP tools, or GitHub Actions changes.
- Changing visible transcript text, `TextDelta` / `Activity` results, or the FR-3892 / FR-3893 dedupe rules.
- Per-line `events.jsonl` records, progress lines, or transcript rows for `OutputLine`.
- Collapsing `dmuxai runs show --progress` text or rewriting stored progress history.
- Invalid cursor NDJSON (the turn still fails as it does today).
- Heartbeat interval (still the fixed 30 s from FR-2432).

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| FR-4780 | Must | Given the cursor adapter parses a stdout JSON object | Then it emits `AgentEvent::OutputLine` and that event resets progress last-output. `type_label` is the stream `type`. A `tool_call` with subtype `started` or `completed` uses `tool_call:started` or `tool_call:completed`. The same applies to `thinking`, `assistant`, `system`, and `user` (`type_label` equals that `type`). The next heartbeat summary's last-output age is measured from that line and includes `(type=<type_label>)` when the label is non-empty | A parsed object with no `type` still emits `OutputLine` with an empty label and still resets last-output. `OutputLine` adds no progress line of its own and no transcript text | TC-4780 |
| FR-4781 | Must | Given a runner is busy and parsed cursor stdout lines that emit `OutputLine` keep arriving before `stall_after_secs` | Then the stall detector does not emit `stalled` or `no runner output for Ns` for that busy span. Headless and web turns both apply this reset | A gap of `stall_after_secs` with no `OutputLine` and no other runner output still emits one `stalled` event (FR-769). The reset does not append an `events.jsonl` record. `stall_after_secs = 0` still disables detection | TC-4781 |
| FR-4782 | Must | Given a cursor stream with assistant narration, one or more `tool_call` lines, and a final assistant message | Then `TextDelta` and `Activity` match SPEC-cursor-stream-dedupe FR-3892 / FR-3893: only the final assistant message is `TextDelta`; pre-tool narration is `Activity`; `OutputLine` does not change that text | Late post-`result` text still follows FR-3893. Existing cursor dedupe tests stay green | TC-4782 |
| FR-4783 | Must | Given Run detail renders progress rows and two or more `heartbeat` rows are adjacent in time order | Then those rows are one row. The kind cell is `heartbeat ×N` (N is the count, N ≥ 2) and the text cell is the latest heartbeat summary, for example kind `heartbeat ×12` and text `running 2893s; last output 30s ago` | A single heartbeat stays `heartbeat` plus its summary, with no `×1`. A non-heartbeat row (`activity`, `text`, `stalled`, `tool`, `file_edit`, or any other kind) ends the group and stays visible. The next heartbeat starts a new group. No toggle and no new setting. Stored progress, SSE, and `runs show --progress` text stay one record per heartbeat | TC-4783 |
| FR-4784 | Must | Given a turn has started and `OutputLine` events arrive more often than the heartbeat interval | Then a `kind:"heartbeat"` progress line is still emitted about every interval. Each summary's last-output age is measured from the latest `OutputLine`, and a non-empty `type_label` still appears as `(type=…)`. `OutputLine` does not restart the heartbeat clock | An `OutputLine` adds no progress line of its own. No heartbeat after `completed`, `error`, or `cancelled` (FR-2432). The interval stays the fixed 30 s from FR-2432. A quiet gap after the last line increases last-output age on the next heartbeat | TC-4784 |

## 5. Acceptance scenarios and test design

Test plan: deterministic unit tests for the adapter and the timers, plus one ignored browser test in the existing Runs view style. No live `cursor-agent` and no new credentials.

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-4780 | FR-4780 | unit | Cursor JSON objects for `tool_call`/`started`, `tool_call`/`completed`, `thinking`, `assistant`, `system`, and `user`, plus one object with no `type`. A `ProgressTracker` whose turn has started | Parse each object the way `stream_child` does, then observe the `tool_call:started` `OutputLine` and take a heartbeat | Each listed line emits `OutputLine` with the label above; the unlabeled object emits `OutputLine` with an empty label. The heartbeat summary contains `last output 0s ago` and `(type=tool_call:started)`. No extra progress line is emitted for `OutputLine` | `src/agent/cursor.rs` `tc_4780_cursor_tool_call_emits_output_line`; `src/progress.rs` `tc_4780_output_line_resets_last_output` |
| TC-4781 | FR-4781 | unit | `StallDetector` busy for 10 s, and the note-activity path used by headless and web turns, including a normal turn and a fan-out leg | Deliver activity at 9 s (as an `OutputLine` would), tick at 15 s; then tick again 10 s after that activity with no further activity. Separately, drain one `OutputLine` on a normal turn and on a fan-out leg | No `stalled` draft while activity keeps the timer inside the window. After a full quiet window, one draft with message `no runner output for 10s`. Both drains increase stall last-activity and append no `events.jsonl` row | `src/events.rs` `tc_4781_stall_quiet_while_tool_lines_arrive`; `src/app.rs` `tc_4781_fanout_output_line_reaches_note_activity`, `tc_4781_normal_turn_output_line_reaches_note_activity` |
| TC-4782 | FR-4782 | unit | A cursor tool-call stream shaped like the FR-3892 fixture: narration, `tool_call`, final assistant text, `result` | Run `normalize_event` for transcript events and the read-loop label helper for `OutputLine` | `TextDelta` is only the final assistant message; pre-tool narration is `Activity` once; `OutputLine` labels are present and are not transcript text. Existing `tc_3892` / `tc_3893` / `tc_800` expectations stay the regression oracle | `src/agent/cursor.rs` `tc_4782_tool_call_stream_transcript_unchanged` |
| TC-4783 | FR-4783 | browser (ignored) | Run detail progress tail: 12 consecutive `heartbeat` lines, then one `activity` line, one `stalled` state row (`no runner output for 600s`), then two more `heartbeat` lines | Select the run | One row whose kind is `heartbeat ×12` and whose text is the 12th summary; the `activity` and `Stalled` rows are still present; the later pair is one `heartbeat ×2` row. A fixture with a single heartbeat still shows `heartbeat` and not `×1` | `tests/web_runs_view.rs` `tc_4783_run_detail_collapses_consecutive_heartbeats` |
| TC-4784 | FR-4784, FR-2432 | unit | `ProgressTracker` with a 30 s interval, a turn started at t=0, and an `OutputLine` every 10 s through 120 s | Observe each line, then request a heartbeat at that timestamp. Request one more heartbeat 30 s after the last line | Four heartbeats, at 30 s, 60 s, 90 s, and 120 s. The 120 s summary is `running 120s; last output 0s ago (type=tool_call:started)`. The later heartbeat is `running 150s; last output 30s ago (type=tool_call:started)` | `src/progress.rs` `tc_4784_frequent_output_lines_still_emit_heartbeats` |
