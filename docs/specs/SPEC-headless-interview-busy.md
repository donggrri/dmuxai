# SPEC: Headless run must not succeed when a grill interview swallows the prompt

Status: Draft
Owner: dmuxai
Created: 2026-12-08
Baseline: `203108a` (origin/main)
Related: GitHub issue #480. Parent: [SPEC-grill-interview](SPEC-grill-interview.md) (FR-3900, FR-3904, FR-3909, FR-3911). Amends the headless consequence of a failed interview turn (FR-3900) and stops a fresh headless process from keeping another conversation's resumed grill (FR-3904). Does not change the human-waiting exit 8 of FR-3911.

## 1. Problem

On a clean state dir, `dmuxai run "<prompt>" --graph --plan-only --json` with a custom runner that always exits 3 and prints `boom` on stderr alternates:

1. Exit 8, `error_kind=interview_required`, `error` = `grill interview paused: the interview turn failed: fake failed: boom`, a new `graph-interview/<id>.json` left at `awaiting_interview`, `questions` empty.
2. Exit 0, `ok: true`, `graph_id: null`, `text: ""`, and only the system line `GRILL_BUSY_MSG` (`A grill interview is open: …`). The new prompt was not sent.
3. Exit 8 again (another `awaiting_interview` file).
4. Exit 0 again.

`--no-grill` does not do this. A different prompt shows the same pair of results. Every failed interview turn leaves a record that a later process can treat as open, and every other headless run reports success without running the prompt.

This is not the new run reusing the previous conversation id. `run_headless` without `--interview` or `--conversation` calls `create_conversation` and gets a new id. The leak is:

1. `App::with_runtime`, when there is no live peer, opens `ConversationEngine::list()`'s first card (`ORDER BY updated_at_ms DESC`). That is the previous headless conversation.
2. `restore_snapshot` calls `restore_graph_runs_on_startup`. For an `Interviewing` or `AwaitingInterview` run of **that** conversation it calls `resume_grill_from_run` (FR-3904) and sets `self.grill`.
3. `run_headless` then creates a new conversation. `restore_snapshot` clears `last_graph_run` and does **not** clear `self.grill`, so the resumed `GrillSession` stays attached.
4. `--plan-only` goes to `begin_planning` → `maybe_start_grill`. `self.grill.is_some()` pushes `GRILL_BUSY_MSG` and returns `true`, so the new prompt is not sent. The same return exists for `/plan` and `/direct` while a grill is open.
5. The new conversation has no graph run, so `headless_active_run_phase` is `Active`. The idle loop stops because a system message was added. Exit 8 is only taken when the phase is `AwaitingInterview`, so the tail reports `ok: true`, exit 0, `graph_id: null`.
6. That swallowed run still inserts a newer empty conversation. The next process opens the empty one, starts a new interview, and the process after that adopts it. That is the alternation.

A failed interview turn takes the same park as a human pause. `note_grill_turn_end` on `!success` calls `grill_fail` → `InterviewRecord::fail`, which moves `Interviewing` to `AwaitingInterview` (there is no `failed` status). Headless then maps every `AwaitingInterview` phase to exit 8 `interview_required`, including a runner crash with no parsed questions. The open record is what step 2 adopts.

## 2. Decisions

Closed. No open question blocks these requirements.

| ID | Decision |
| --- | --- |
| D1 | A conversation switch drops the in-memory grill before resume. `restore_snapshot` clears `self.grill` when the opened conversation id changes, then `restore_graph_runs_on_startup` may resume only an interview whose run `conversation_id` is the conversation just opened. A fresh headless `run` (no `--interview`, no `--conversation`) therefore starts triage or its own interview as if none were open. The previous record stays on disk for an explicit continue. |
| D2 | If a headless or MCP `run` still takes the GRILL_BUSY path (`maybe_start_grill` returns true because a grill is already open, and the new prompt is not sent), the outcome is exit 8, never exit 0. `ok: false`, `exit_code: 8`, `error_kind: "interview_required"`, `interview_id` of that open interview, `hint` starting with `dmuxai interview continue <id>`, and `error` exactly `the new prompt was not run because interview <id> is open`. When other interviews are open, D6 appends its sentence to that hint. The other interview JSON fields stay the existing exit 8 object (`HeadlessInterview` flattened by `outcome_json`). MCP `run` uses the same `HeadlessOutcome`; no MCP schema or tool change. |
| D3 | When the interview turn fails because the runner failed (process exit, provider error, runner not installed, or timeout) and the process is headless, do not park and do not keep the record. Delete the `graph-interview/<id>.json` written when the turn started. The graph run phase is `Failed` (not `AwaitingInterview`, and not `Cancelled`, which headless reports as a user cancel). The outcome is the normal agent failure: exit 1, `error_kind` the runner kind (`process_exit`, `provider`, `runner_not_installed`, `timeout`), `error` the runner error text (the repro text is `fake failed: boom`), and `hint` `re-running the same command starts a new interview` (FR-4705). It must not be `interview_required` and must not be `grill interview paused: …`. A retry is the same command again; it starts a new interview. |
| D4 | TUI and dashboard keep today's pause. `grill_fail` still leaves `awaiting_interview` and tells the user `/interview continue` (or `dmuxai interview continue <id>`). `App` already knows `headless` / `headless_run`, so this branch needs no new flag. |
| D5 | A round the runner actually produced, waiting for a human answer or confirmation, stays FR-3911 exit 8. `--no-grill` and `[workflow] grill_interview = "off"` stay the opt-out. Explicit continue stays `--interview ID` and `dmuxai interview continue\|answer`. No new CLI flags, no MCP tool changes, no GitHub Actions changes. |
| D6 | Exit 8 (a waiting round or the D2 busy result) names other `awaiting_interview` records of the same workspace. There is no interview-list subcommand; the existing show command is `dmuxai interview show <id>`. The sentence is "N other open interviews; see `dmuxai interview show <id>`". It is appended to the existing JSON `hint` and printed as a `hint:` line on stderr. N = 0 leaves the hint and stderr unchanged (FR-4706). |

## 3. Scope

### In scope

- Headless and MCP `dmuxai run` (including `--graph --plan-only`) when GRILL_BUSY would swallow the prompt.
- A new headless process with a new prompt and no `--interview` or `--conversation` not adopting an earlier interview.
- Headless outcome when the interview turn's runner fails, including removal of that turn's interview file and the retry hint.
- TUI/dashboard resume of an interrupted interview in the same conversation (FR-3904) still works.
- One CHANGELOG Unreleased Fixed line covering the busy exit, the failed-turn exit 1 with retry hint, removal of that turn's interview file, and the exit 8 note about other open interviews.

### Out of scope / non-goals

- New flags, new interview statuses, MCP protocol or tool changes, GitHub Actions changes.
- Auto-answering, skipping the grill, or closing an interview that is genuinely waiting for a human.
- Changing `--conversation` direct agent turns (they cannot be combined with `--graph` or `--plan-only` today).
- Deleting interview records that are waiting for a human, or that a human cancelled. Those stay on disk. No retention command.
- Known limitation: a runner fallback hop also closes the headless interview and deletes its file. Keeping that interview open for the replacement turn is out of scope.

### Assumptions and open questions

None. D1–D6 are the behavior to implement.

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| FR-4700 | Must | Given a headless or MCP `run` whose prompt is not sent because a grill is already open (GRILL_BUSY: `maybe_start_grill` returns true, or `/plan` / `/direct` while `grill` is set) | Then the process does not report `ok: true` or exit 0. The JSON is the existing exit 8 interview object with `ok: false`, `exit_code: 8`, `error_kind: "interview_required"`, that interview's `interview_id`, `hint` starting with `dmuxai interview continue <id>`, and `error` equal to `the new prompt was not run because interview <id> is open`. The runner is not given this new prompt | A run that does send the prompt is unchanged. A human-waiting round the runner produced stays FR-3911 exit 8 (its own hint), not this busy error. FR-4706 may append its sentence to `hint` | TC-4700 |
| FR-4701 | Must | Given an earlier headless run left `graph-interview/<id>.json` at `awaiting_interview`, and a new process runs a new prompt with no `--interview` and no `--conversation` | Then this process does not resume that interview and does not take GRILL_BUSY for it. It starts triage or its own grill for the new prompt. The runner is invoked for the new prompt. The earlier record stays `awaiting_interview` with the same id until `dmuxai interview continue\|answer` or `run --interview <id>` | The result is not exit 0 with only `GRILL_BUSY_MSG` and `graph_id: null`. A second process does not create that outcome by adopting the first id | TC-4701 |
| FR-4702 | Must | Given a headless grill turn fails because the runner failed: process exit (repro: exit 3, stderr `boom`), provider error, runner not installed, or timeout | Then the headless result is exit 1 (`exit::FAILED`), `ok: false`, `error_kind` that runner kind, and `error` the runner error text. The `graph-interview/<id>.json` for that turn is removed. The graph run phase is `Failed`, not `AwaitingInterview`. `list_open` does not return it. The same command run again starts a new turn (the runner is invoked again) and does not exit 0 | TUI/dashboard still pause via `grill_fail` (`awaiting_interview`, `/interview continue`). User cancel stays cancel and keeps its record. A successful round that is waiting for a human stays exit 8 and `awaiting_interview` | TC-4702, TC-4704 |
| FR-4703 | Must | Given an interrupted interview (`awaiting_interview` or `interviewing`) stored on conversation C | Then opening C in the TUI or dashboard (startup when C is the opened conversation, or `restore_snapshot` of C) resumes that interview in place (FR-3904): same interview id, still open, resume notice. Opening a different conversation does not keep C's in-memory grill | A fresh headless `run` that then creates its own conversation follows FR-4701 and does not keep C's grill | TC-4703 |
| FR-4705 | Must | Given a headless grill turn fails as in FR-4702 | Then stderr is `error: <runner error>` plus `hint: re-running the same command starts a new interview`. `--json` sets that same string on `hint` (the field exit 8 already uses). `error` stays the runner text | The hint is not `interview_required` and does not name a deleted interview id | TC-4705 |
| FR-4706 | Must | Given a headless run exits 8 and N other records of this workspace are `awaiting_interview` (N ≥ 1) | Then stderr includes the line `hint: N other open interviews; see dmuxai interview show <id>` with those backticks around the command, and the JSON `hint` keeps its existing command and ends with `N other open interviews; see dmuxai interview show <id>`. That show command already exists; there is no list subcommand | N = 0 leaves the hint and stderr unchanged. The count ignores the interview this run is waiting on, and ignores `cancelled` and `confirmed` | TC-4706 |
| FR-4707 | Must | Given the TUI resumes an interview whose current round is waiting for answers, and the restored transcript contains that round's raw `❓ **Qn**` reply | Then the chat keeps that agent reply and does not add a duplicate `SYSTEM` `Grill round` block. **Superseded display rule (issue #524 / FR-5187):** the agent questions stay visible | A round that is not waiting for answers is unchanged. The record on disk is unchanged | TC-4707 |

## 5. Acceptance scenarios and test design

Test plan. `src/app.rs` tests belong to the `dmuxai` binary (`cargo test --bin dmuxai tc_4700`), not `cargo test --lib`. CLI tests follow `tests/headless_interview.rs` (fake runner, `DMUXAI_TRUST_WORKSPACE_CONFIG=1`, isolated `XDG_*`).

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-4700 | FR-4700 | unit (app) | App with `headless_run`, a grill already open (`awaiting_interview`, known id), no conversation switch after that | Headless `--plan-only` submit of a new non-answer prompt | Exit 8, `ok: false`, `error_kind` `interview_required`, that `interview_id`, `hint` starting with `dmuxai interview continue <id>`, `error` `the new prompt was not run because interview <id> is open`, and no new runner request for this prompt. Not exit 0 | `src/app.rs` `tc_4700_headless_grill_busy_is_exit_8` |
| TC-4701 | FR-4701 | integration | Fake runner returns one grill round and exits 0. First `dmuxai run --graph --plan-only --json` exits 8 and leaves interview I at `awaiting_interview` | Second process, different prompt, `--graph --plan-only --json`, no `--interview`, no `--conversation` | Runner log shows the new prompt's triage or grill turn. JSON is not `ok: true` with only `GRILL_BUSY_MSG` and `graph_id: null`. The new interview id, if any, is not I. Record I is still `awaiting_interview` | `tests/headless_interview.rs` `tc_4701_second_headless_run_does_not_adopt_interview` |
| TC-4702 | FR-4702 | integration + unit | Fake runner exits 3 and writes `boom` on stderr. A human-waiting `awaiting_interview` file and a user-cancelled file are already in `graph-interview/`. Separate app case: provider, `runner_not_installed`, and timeout kinds on the same headless failure branch; TUI `grill_fail` still parks. A running headless grill hop is handed over | `dmuxai run --graph --plan-only --json` twice; app assertions for the other kinds and for a non-headless failed turn | Both CLI runs exit 1, `error_kind` `process_exit`, `error` contains `boom`, not `interview_required` and not `grill interview paused`. That turn's interview file is gone. The pre-seeded human-waiting file stays `awaiting_interview`, and the user-cancelled file stays. The second run invokes the runner again. Other kinds use their own `error_kind` and also remove that turn's file. TUI system text still offers `/interview continue` and that record stays `awaiting_interview`. A fallback hop also removes that turn's file and fails the run | `tests/headless_interview.rs` `tc_4702_failed_interview_turn_exits_1_and_closes`; `src/app.rs` `tc_4702_headless_runner_failure_cancels_interview`, `tc_4702_fallback_hop_closes_headless_interview` |
| TC-4703 | FR-4703 | unit (app) | An `awaiting_interview` run and record stored on conversation C. Existing record resume remains `tc_3905_interview_persists_and_resumes` (FR-3904) | `restore_graph_runs_on_startup` / `restore_snapshot` of C, then open another conversation | C resumes the same interview id and leaves it open. The other conversation does not keep that grill. `tc_3905` still passes | `src/app.rs` `tc_4703_same_conversation_resumes_interrupted_interview`; `src/graph/interview.rs` `tc_3905_interview_persists_and_resumes` |
| TC-4704 | FR-4702 | unit (app) | A headless grill turn has already written `graph-interview/<id>.json` | The runner then fails (`process_exit`) | That path is gone. `list_open` does not return the id | `src/app.rs` `tc_4704_headless_runner_failure_removes_interview_file` |
| TC-4705 | FR-4705 | integration | Fake runner exits 3 and writes `boom` on stderr | `dmuxai run --graph --plan-only` with and without `--json` | JSON `hint` is `re-running the same command starts a new interview`. Stderr contains `error:` with `boom` and `hint: re-running the same command starts a new interview` | `tests/headless_interview.rs` `tc_4705_failed_interview_turn_hints_retry` |
| TC-4706 | FR-4706 | integration | One headless run left an interview `awaiting_interview`. A second run reaches its own exit 8 | Second `dmuxai run --graph --plan-only` with `--json`, then one more run without `--json` | The first JSON `hint` has no "other open interviews". The second JSON `hint` keeps its command and contains "1 other open interviews; see `dmuxai interview show <id>`". The later stderr `hint:` line contains "2 other open interviews" | `tests/headless_interview.rs` `tc_4706_exit_8_names_other_open_interviews` |
| TC-4707 | FR-4707, FR-5187 | unit (app) | An `awaiting_interview` round whose restored messages are only the raw `❓ **Q1**` reply. A second case has already answered that round (`NextRound`). A third reloads the same conversation while the interview is still waiting for answers | `restore_graph_runs_on_startup`, then `restore_snapshot` of the same conversation | The agent `**Q1**` reply stays visible and no `Grill round` system message is added, while the round waits for answers. An answered round still contains `**Q1**` and does not add a `Grill round` block. Reloading the same conversation keeps `**Q1**` and does not add a `Grill round` block. The record stays `awaiting_interview` | `src/app.rs` `tc_4707_resume_prints_grill_round_once`, `tc_4707_resume_keeps_answered_round_text`, `tc_4707_same_conversation_restore_hides_raw_round` |

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| Persistence | No new status and no migration. Headless runner failure deletes that turn's interview file and sets graph phase `Failed`. A human-waiting record stays `awaiting_interview`. A human cancel still writes `cancelled`. | Revert the code. Existing open records remain continuable. | TC-4702, TC-4703, TC-4704 |
| Provider protocol | Exit 8 busy case fills the existing interview JSON fields. Exit 1 uses the existing `error` / `error_kind` fields and the existing `hint` string. No new JSON field, MCP tool, or argument. | Callers that treated the runner-crash exit 8 as "need a human" must treat exit 1 as an agent failure and run the command again. | TC-4700, TC-4702, TC-4705, TC-4706 |
| Security / permissions | Human-only answer and confirm rules (FR-3913) are unchanged. Cancelling a failed headless interview does not answer it. | Must not weaken FR-3911 or FR-3913. | TC-4701 |
| Platform | Same CLI and MCP outcome on existing platforms. | No new daemon. | TC-4701, TC-4702 |

## 7. Implementation plan

Implement D1–D6. Smallest edit is in `src/app.rs` (`restore_snapshot`, `maybe_start_grill` / headless idle outcome, `note_grill_turn_end` / `grill_fail`, resume of an open round). Reuse `InterviewRecord::cancel`, `GraphRunPhase::Failed`, and `HeadlessOutcome`. Do not add flags.

| Order | Change | Files / modules | Requirement IDs | Verification |
| --- | --- | --- | --- | --- |
| 1 | Clear the in-memory grill when the opened conversation id changes, then resume only that conversation's interview | `src/app.rs` | FR-4701, FR-4703 | TC-4701, TC-4703 |
| 2 | Map headless GRILL_BUSY to the exit 8 object in D2 | `src/app.rs` | FR-4700 | TC-4700 |
| 3 | On a headless runner failure, including a fallback hop, delete that turn's interview file, fail the graph run, and return exit 1 with the runner error and retry hint. Leave the TUI park path. A user cancel and any other human-waiting record stay on disk | `src/app.rs` | FR-4702, FR-4705 | TC-4702, TC-4704, TC-4705 |
| 4 | On exit 8, append the other-open-interviews sentence from D6 | `src/app.rs`, `src/cli.rs` | FR-4706 | TC-4706 |
| 5 | When a resumed round is waiting for answers, show the formatted Grill round once and hide the stored raw `**Qn**` reply, including when the same conversation is restored again. Do not hide a round that is not waiting for answers | `src/app.rs` | FR-4707 | TC-4707 |
| 6 | CHANGELOG Unreleased (Fixed), one line: Headless `run` no longer exits 0 without running when a grill interview is open. A failed interview turn exits 1 with the runner error and a hint that running the same command starts a new interview, and that turn's interview file is removed. Exit 8 names other interviews in the workspace that are still open (`dmuxai interview show <id>`) (#480). | `CHANGELOG.md` | FR-4700, FR-4702, FR-4705, FR-4706 | review |
| 7 | Tests named in §5 | `src/app.rs`, `tests/headless_interview.rs` | FR-4700..FR-4703, FR-4705..FR-4707 | TC-4700..TC-4707 |

## 8. Review and test exit criteria

- [ ] FR-4700..FR-4703 and FR-4705..FR-4707 match TC-4700..TC-4707.
- [ ] Diff stays inside D1–D6 (no new flags, no MCP or GitHub Actions changes).
- [ ] `bash scripts/check-spec.sh docs/specs/SPEC-headless-interview-busy.md` passes.
- [ ] `cargo test --bin dmuxai tc_4700 tc_4702 tc_4703 tc_4704 tc_4707`, `cargo test --test headless_interview tc_470`, and the existing `tc_3905` resume test pass.
