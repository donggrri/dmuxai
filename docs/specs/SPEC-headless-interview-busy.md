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
| D2 | If a headless or MCP `run` still takes the GRILL_BUSY path (`maybe_start_grill` returns true because a grill is already open, and the new prompt is not sent), the outcome is exit 8, never exit 0. `ok: false`, `exit_code: 8`, `error_kind: "interview_required"`, `interview_id` of that open interview, `hint` exactly `dmuxai interview continue <id>`, and `error` exactly `the new prompt was not run because interview <id> is open`. The other interview JSON fields stay the existing exit 8 object (`HeadlessInterview` flattened by `outcome_json`). MCP `run` uses the same `HeadlessOutcome`; no MCP schema or tool change. |
| D3 | When the interview turn fails because the runner failed (process exit, provider error, runner not installed, or timeout) and the process is headless, do not park. Set the interview status to `cancelled` (the only existing terminal non-success status; `list_open` already skips `Cancelled`) and the graph run phase to `Failed` (not `AwaitingInterview`, and not `Cancelled`, which headless reports as a user cancel). The outcome is the normal agent failure: exit 1, `error_kind` the runner kind (`process_exit`, `provider`, `runner_not_installed`, `timeout`), `error` the runner error text (the repro text is `fake failed: boom`). It must not be `interview_required` and must not be `grill interview paused: …`. A retry is the same command again; it must not resume the cancelled record. |
| D4 | TUI and dashboard keep today's pause. `grill_fail` still leaves `awaiting_interview` and tells the user `/interview continue` (or `dmuxai interview continue <id>`). `App` already knows `headless` / `headless_run`, so this branch needs no new flag. |
| D5 | A round the runner actually produced, waiting for a human answer or confirmation, stays FR-3911 exit 8. `--no-grill` and `[workflow] grill_interview = "off"` stay the opt-out. Explicit continue stays `--interview ID` and `dmuxai interview continue\|answer`. No new CLI flags, no MCP tool changes, no GitHub Actions changes. |

## 3. Scope

### In scope

- Headless and MCP `dmuxai run` (including `--graph --plan-only`) when GRILL_BUSY would swallow the prompt.
- A new headless process with a new prompt and no `--interview` or `--conversation` not adopting an earlier interview.
- Headless outcome and record status when the interview turn's runner fails.
- TUI/dashboard resume of an interrupted interview in the same conversation (FR-3904) still works.
- One CHANGELOG Unreleased Fixed line, in the existing style: `Headless `run` no longer exits 0 without running when a grill interview is open, and a failed interview turn exits 1 with the runner error instead of leaving an open interview (#480).`

### Out of scope / non-goals

- New flags, new interview statuses, MCP protocol or tool changes, GitHub Actions changes.
- Auto-answering, skipping the grill, or closing an interview that is genuinely waiting for a human.
- Changing `--conversation` direct agent turns (they cannot be combined with `--graph` or `--plan-only` today).
- Deleting old interview files. A cancelled record stays on disk and is not resumed.

### Assumptions and open questions

None. D1–D5 are the behavior to implement.

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| FR-4700 | Must | Given a headless or MCP `run` whose prompt is not sent because a grill is already open (GRILL_BUSY: `maybe_start_grill` returns true, or `/plan` / `/direct` while `grill` is set) | Then the process does not report `ok: true` or exit 0. The JSON is the existing exit 8 interview object with `ok: false`, `exit_code: 8`, `error_kind: "interview_required"`, that interview's `interview_id`, `hint` equal to `dmuxai interview continue <id>`, and `error` equal to `the new prompt was not run because interview <id> is open`. The runner is not given this new prompt | A run that does send the prompt is unchanged. A human-waiting round the runner produced stays FR-3911 exit 8 (its own hint), not this busy error | TC-4700 |
| FR-4701 | Must | Given an earlier headless run left `graph-interview/<id>.json` at `awaiting_interview`, and a new process runs a new prompt with no `--interview` and no `--conversation` | Then this process does not resume that interview and does not take GRILL_BUSY for it. It starts triage or its own grill for the new prompt. The runner is invoked for the new prompt. The earlier record stays `awaiting_interview` with the same id until `dmuxai interview continue\|answer` or `run --interview <id>` | The result is not exit 0 with only `GRILL_BUSY_MSG` and `graph_id: null`. A second process does not create that outcome by adopting the first id | TC-4701 |
| FR-4702 | Must | Given a headless grill turn fails because the runner failed: process exit (repro: exit 3, stderr `boom`), provider error, runner not installed, or timeout | Then the headless result is exit 1 (`exit::FAILED`), `ok: false`, `error_kind` that runner kind, and `error` the runner error text. The interview status is `cancelled`. The graph run phase is `Failed`, not `AwaitingInterview`. `list_open` does not return it. The same command run again starts a new turn (the runner is invoked again) and does not exit 0 | TUI/dashboard still pause via `grill_fail` (`awaiting_interview`, `/interview continue`). User cancel stays cancel. A successful round that is waiting for a human stays exit 8 and `awaiting_interview` | TC-4702 |
| FR-4703 | Must | Given an interrupted interview (`awaiting_interview` or `interviewing`) stored on conversation C | Then opening C in the TUI or dashboard (startup when C is the opened conversation, or `restore_snapshot` of C) resumes that interview in place (FR-3904): same interview id, still open, resume notice. Opening a different conversation does not keep C's in-memory grill | A fresh headless `run` that then creates its own conversation follows FR-4701 and does not keep C's grill | TC-4703 |

## 5. Acceptance scenarios and test design

Test plan. `src/app.rs` tests belong to the `dmuxai` binary (`cargo test --bin dmuxai tc_4700`), not `cargo test --lib`. CLI tests follow `tests/headless_interview.rs` (fake runner, `DMUXAI_TRUST_WORKSPACE_CONFIG=1`, isolated `XDG_*`).

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-4700 | FR-4700 | unit (app) | App with `headless_run`, a grill already open (`awaiting_interview`, known id), no conversation switch after that | Headless `--plan-only` submit of a new non-answer prompt | Exit 8, `ok: false`, `error_kind` `interview_required`, that `interview_id`, `hint` `dmuxai interview continue <id>`, `error` `the new prompt was not run because interview <id> is open`, and no new runner request for this prompt. Not exit 0 | `src/app.rs` `tc_4700_headless_grill_busy_is_exit_8` |
| TC-4701 | FR-4701 | integration | Fake runner returns one grill round and exits 0. First `dmuxai run --graph --plan-only --json` exits 8 and leaves interview I at `awaiting_interview` | Second process, different prompt, `--graph --plan-only --json`, no `--interview`, no `--conversation` | Runner log shows the new prompt's triage or grill turn. JSON is not `ok: true` with only `GRILL_BUSY_MSG` and `graph_id: null`. The new interview id, if any, is not I. Record I is still `awaiting_interview` | `tests/headless_interview.rs` `tc_4701_second_headless_run_does_not_adopt_interview` |
| TC-4702 | FR-4702 | integration + unit | Fake runner exits 3 and writes `boom` on stderr. Separate app case: provider, `runner_not_installed`, and timeout kinds on the same headless failure branch; TUI `grill_fail` still parks | `dmuxai run --graph --plan-only --json` twice; app assertions for the other kinds and for a non-headless failed turn | Both CLI runs exit 1, `error_kind` `process_exit`, `error` contains `boom`, not `interview_required` and not `grill interview paused`. No record stays `awaiting_interview`. The second run invokes the runner again. Other kinds use their own `error_kind` and also cancel. TUI system text still offers `/interview continue` and the record stays `awaiting_interview` | `tests/headless_interview.rs` `tc_4702_failed_interview_turn_exits_1_and_closes`; `src/app.rs` `tc_4702_headless_runner_failure_cancels_interview` |
| TC-4703 | FR-4703 | unit (app) | An `awaiting_interview` run and record stored on conversation C. Existing record resume remains `tc_3905_interview_persists_and_resumes` (FR-3904) | `restore_graph_runs_on_startup` / `restore_snapshot` of C, then open another conversation | C resumes the same interview id and leaves it open. The other conversation does not keep that grill. `tc_3905` still passes | `src/app.rs` `tc_4703_same_conversation_resumes_interrupted_interview`; `src/graph/interview.rs` `tc_3905_interview_persists_and_resumes` |

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| Persistence | No new status and no migration. Headless runner failure writes interview status `cancelled` and graph phase `Failed`. A human-waiting record stays `awaiting_interview`. | Revert the code. Existing open records remain continuable. | TC-4702, TC-4703 |
| Provider protocol | Exit 8 busy case fills the existing interview JSON fields. Exit 1 uses the existing `error` / `error_kind` agent-failure fields. No new MCP tool or argument. | Callers that treated the runner-crash exit 8 as "need a human" must treat exit 1 as an agent failure and run the command again. | TC-4700, TC-4702 |
| Security / permissions | Human-only answer and confirm rules (FR-3913) are unchanged. Cancelling a failed headless interview does not answer it. | Must not weaken FR-3911 or FR-3913. | TC-4701 |
| Platform | Same CLI and MCP outcome on existing platforms. | No new daemon. | TC-4701, TC-4702 |

## 7. Implementation plan

Implement only D1–D5. Smallest edit is in `src/app.rs` (`restore_snapshot`, `maybe_start_grill` / headless idle outcome, `note_grill_turn_end` / `grill_fail`). Reuse `InterviewRecord::cancel`, `GraphRunPhase::Failed`, and `HeadlessOutcome`. Do not add flags.

| Order | Change | Files / modules | Requirement IDs | Verification |
| --- | --- | --- | --- | --- |
| 1 | Clear the in-memory grill when the opened conversation id changes, then resume only that conversation's interview | `src/app.rs` | FR-4701, FR-4703 | TC-4701, TC-4703 |
| 2 | Map headless GRILL_BUSY to the exit 8 object in D2 | `src/app.rs` | FR-4700 | TC-4700 |
| 3 | On headless runner failure, cancel the interview, fail the graph run, and return exit 1 with the runner error. Leave the TUI park path | `src/app.rs` | FR-4702 | TC-4702 |
| 4 | CHANGELOG Unreleased (Fixed), one line, existing style: `Headless `run` no longer exits 0 without running when a grill interview is open, and a failed interview turn exits 1 with the runner error instead of leaving an open interview (#480).` | `CHANGELOG.md` | FR-4700, FR-4702 | review |
| 5 | Tests named in §5 | `src/app.rs`, `tests/headless_interview.rs` | FR-4700..FR-4703 | TC-4700..TC-4703 |

## 8. Review and test exit criteria

- [ ] FR-4700..FR-4703 match TC-4700..TC-4703.
- [ ] Diff stays inside D1–D5 (no new flags, no MCP or GitHub Actions changes).
- [ ] `bash scripts/check-spec.sh docs/specs/SPEC-headless-interview-busy.md` passes.
- [ ] `cargo test --bin dmuxai tc_4700 tc_4702 tc_4703`, `cargo test --test headless_interview tc_470`, and the existing `tc_3905` resume test pass.
