# SPEC: Consolidate human gates into interview confirmation

Status: approved
Owner: dmuxai
Created: 2026-12-21
Baseline: `origin/main`
Related: GitHub #519, SPEC-grill-interview FR-3903..FR-3908, SPEC-cursor-sidebar-mcp UX-5029, SPEC-web-grill-card-palette-board FR-4000
IDs: FR/UX/NFR/BR/TC-5140..5147

## 1. Decision summary

A default graph run asks the human four times: interview answers, interview
confirmation, plan approval, and SPEC review. The human decision that matters
is the interview confirmation, and that step should show the agreed SPEC
summary together with the execution plan. After that confirmation, execution
starts. Plan approval and SPEC review remain only when the human asks for a
revision or turns on strict review. The Cursor sidebar must label each waiting
phase, show Confirm only when confirmation is actually due, and must not print
internal spec-binding instructions in the plan card.

## 2. Scope

### In scope

- The default interview `confirm` step presents the SPEC summary and the
  execution plan (steps and assigned runner) and, once the documents are
  written, starts execution without `awaiting_approval` or `awaiting_spec_review`.
- `--strict-review`, an interview record marked strict, or a non-empty revision
  note keeps both later gates.
- `--plan-only` and plans that did not come from an interview confirmation
  still stop at plan approval.
- Headless `dmuxai run --graph` / `dmuxai interview confirm` and the web
  dashboard, board drawer, and Cursor sidebar use that same transition.
- Sidebar confirm-stage title and actions, the phase badge and graph status
  line, and plan-card text that omits internal directives.

### Out of scope / non-goals

- New MCP tools, MCP tool schema changes, or `.cursor/mcp.json`.
- Changing `.github/workflows/*`.
- Removing sensitive-step gates (`/graph continue`).
- Rewriting an already approved plan's stored interview-spec job. The binding
  text stays in the plan record; only human-facing cards hide it.
- Skipping the interview answers stage.

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| OQ-5140 | Strict review is explicit (`--strict-review`, `interview confirm --strict-review`, or a revision note). There is no new config key. | dmuxai | Spec approval |

No Must requirement depends on an unanswered question.

## 3. Terms and state model

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| Answers stage | `awaiting_interview` with `next: answers` | Confirm stage |
| Confirm stage | `awaiting_interview` with `next: confirm` (or `confirmation_due`) | Plan approval |
| Consolidated confirmation | Confirm accepts the SPEC summary and the plan preview. Execution starts after the doc write | `--approve-plan` |
| Strict review | Plan approval and SPEC review still run after the doc write | `--no-spec-review` |
| Revision note | Text sent with confirm. It keeps strict review and is included in the doc-write prompt | An answer to an open question |

| From | Trigger | To |
| --- | --- | --- |
| Confirm stage, no revision, strict review off, not `--plan-only` | Human confirms and the doc write validates | Execution (sensitive gates may still pause) |
| Confirm stage with revision or strict review | Human confirms and the doc write validates | `awaiting_approval`, then `awaiting_spec_review` on approve |
| Confirm stage | `--plan-only` | `awaiting_approval` (exit 7 for headless) |
| Any other plan | Planner returns a plan | `awaiting_approval`, unchanged |

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| FR-5140 | Must | Given an interview whose next step is confirm, and strict review is off | Then the confirmation card lists a SPEC summary and an execution plan whose steps name the assigned runner (`cursor-agent`, `agy`, and `opencode` when that runner is on the record). After the human confirms and the SPEC/PLAN write succeeds, the run does not enter `awaiting_approval` or `awaiting_spec_review`. Execution starts. Headless `interview confirm` without `--strict-review` or a revision uses the same rule | A failed doc write stays at `awaiting_interview` and can be retried. Nothing outside the spec, plan, and task directories is accepted | TC-5140 |
| FR-5141 | Must | Given the same confirm, and the run was started with `--strict-review`, the interview record has `strict_review`, or confirm includes a non-empty revision | Then the doc write still happens, the revision text is part of the doc-write prompt, and the run stops at `awaiting_approval`. Approving that plan still opens SPEC review before implement | An empty revision does not enable strict review. `--strict-review` does not approve the plan by itself | TC-5141, TC-5145 |
| UX-5142 | Must | Given the Cursor sidebar interview card | Then `next: answers` with `canConfirm: false` shows `yes` / Cancel and does not show Confirm. `next: confirm` with `canConfirm: true` shows `Confirm interview & plan`, Confirm, and Cancel, and hides `yes`. Answers and an optional confirm revision are typed in the main `#input` composer (SPEC-unify-gate-composer UX-5180..UX-5184). The web confirm card shows the summary and plan preview and posts `revision` when that field is non-empty | Confirm is not clickable while `canConfirm` is false. Cancel still posts `/cancel` | TC-5142 |
| UX-5147 | Must | Given the sidebar interview input holds an answers-stage reply such as `1 hello.txt` | Then Send posts that answer and clears the input. A later render of `next: confirm` also leaves the input empty, so Confirm posts `interviewConfirm` with an empty revision and the default confirm starts execution. A revision typed after the confirm stage is showing is posted with Confirm and then cleared | An idle poll that stays on the confirm stage does not erase a revision the human is typing. Stale answers text is never sent as `revision` | TC-5147 |
| UX-5143 | Must | Given a sidebar snapshot waiting on interview answers, interview confirm, plan approval, or SPEC review | Then the header badge reads `Interview`, `Confirm Plan`, `Plan Approval`, or `SPEC Review` (with the count only when it is greater than one). The graph status line does not repeat the raw phase (`awaiting_interview awaiting_interview`). A phase stepper uses those same labels and marks the current phase | A run that is not waiting has no waiting badge. The stepper omits Plan Approval and SPEC Review unless the run is actually on one of those gates | TC-5143 |
| UX-5144 | Must | Given a plan or confirm card whose stored spec step job starts with `Approved interview SPEC:` and contains `Keep it as the spec of this run` | Then the card shows the goal, the step id, role, assigned runner, and `Confirmed SPEC <path>`. The internal instruction is not shown. The stored job still parses as the interview spec binding | A normal implement job is shown unchanged | TC-5144 |
| NFR-5145 | Must | Given this change | Then gate formatting lives in `editors/vscode/lib/gateUx.js`. Sidebar gate rendering uses DOM APIs (`textContent`, `createElement`) and does not assign `innerHTML` for the gate card. No MCP tool is added. `--strict-review` parses on `run` and `todo run` | Rollback is reverting the gate module, the interview auto-continue, and this spec | TC-5145 |
| BR-5146 | Must | Given a plan that was not produced by an interview doc write, including a headless `--plan-only` plan | Then the run still stops at `awaiting_approval` and does not start the graph | Interview confirmation is the only new path that skips the two gates | TC-5146 |

This amends SPEC-cursor-sidebar-mcp UX-5029 and SPEC-web-grill-card-palette-board FR-4000 only for which confirm-stage controls are visible and what they are called. The answer, confirm, and cancel endpoints are unchanged.

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-5140 | FR-5140 | unit | Interview record on `cursor-agent`, `agy`, and `opencode`; app grill harness through confirm and a valid doc write | Build the confirmation card, then confirm | Card contains the SPEC summary, `Execution plan`, and the runner. The run phase is neither `awaiting_approval` nor `awaiting_spec_review`, and no spec-review gate is open | `src/graph/interview.rs` `tc_5140_confirmation_card_shows_spec_plan_and_priority_agents`; `src/app.rs` `tc_5140_interview_confirm_starts_execution` |
| TC-5141 | FR-5141 | unit | One grill with `strict_review`; one grill with a revision note | Confirm and finish the doc write | Both runs stay at `awaiting_approval`. The revision text is in the doc-write prompt | `src/app.rs` `tc_5141_strict_or_revision_keeps_plan_and_spec_gates` |
| TC-5142 | UX-5142 | unit | Interview view models for `answers` (`canConfirm: false`) and `confirm` (`canConfirm: true`) | Build the sidebar card | Answers hide Confirm and show `yes` / Send. Confirm shows `Confirm interview & plan`, Confirm, Cancel, and a revision field, and hides `yes` / Send | `editors/vscode/test/gate-ux.test.js` `tc_5142_confirm_stage_buttons` |
| TC-5143 | UX-5143 | unit | Phases `awaiting_interview` (answers and confirm), `awaiting_approval`, `awaiting_spec_review` | Build the badge, status line, and stepper | Labels are `Interview`, `Confirm Plan`, `Plan Approval`, and `SPEC Review`. The status detail does not repeat the raw phase. The stepper marks the current label | `editors/vscode/test/gate-ux.test.js` `tc_5143_phase_badge_and_status_line` |
| TC-5144 | UX-5144 | unit | Plan whose spec step job is the internal interview spec directive, plus an implement step on `opencode` | Format the plan card and the stored binding | Card shows `Confirmed SPEC` and the implement job. It does not show `Keep it as the spec of this run`. `interview_spec_binding` still parses the stored job | `src/graph/spec_first.rs` `tc_5144_human_step_job_hides_internal_directive`; `editors/vscode/test/gate-ux.test.js` `tc_5144_plan_card_strips_internal_prompt` |
| TC-5145 | NFR-5145, FR-5141 | unit | CLI argv and extension sources | Parse `--strict-review` and read the gate module | `run` and `todo run` set `strict_review`. `gateUx.js` has no `innerHTML`. The extension loads `gateUx.js` and does not register `interview_confirm` | `src/cli.rs` `tc_5145_strict_review_flag_parsed`; `editors/vscode/test/gate-ux.test.js` `tc_5145_gate_helpers_avoid_innerhtml` |
| TC-5146 | BR-5146 | unit | Unit-test app with grill interview off | Finish a complex plan | Phase is `awaiting_approval` and no graph session has started | `src/app.rs` `tc_5146_non_interview_plan_still_awaits_approval` |
| TC-5147 | UX-5147 | unit | Interview composer on `next: answers` | Enter `1 hello.txt`, Send, render `next: confirm`, Confirm; then type a revision on confirm and Confirm again | After Send and the confirm render the input is empty and Confirm posts no revision. The later confirm posts `revision: keep the login copy` and clears the input | `editors/vscode/test/gate-ux.test.js` `tc_5147_answers_send_clears_confirm_revision` |

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| Persistence | Interview records gain `strict_review` (default false) and optional `revision_note`. Older records still load | No migration. Revert the fields to restore the previous waits | TC-5141 |
| Provider protocol | No provider event change. The doc-write prompt includes a revision note only when the human sent one | A note that contains reserved prompt markers fails the doc write the same way other interview data does | TC-5141 |
| Security / permissions | Confirm and revision stay on the existing human interview endpoint. No new MCP tool can confirm or approve | Sidebar uses DOM APIs for the gate card | TC-5145 |
| Platform | Linux and the existing WSL sidebar host. The gate rule does not depend on the editor OS | Same transition in CLI and web | TC-5140, TC-5142 |

## 7. Implementation plan

See [../plans/PLAN-consolidate-human-gates.md](../plans/PLAN-consolidate-human-gates.md) and [../tasks/TASKS-consolidate-human-gates.md](../tasks/TASKS-consolidate-human-gates.md).

| Order | Change | Files / modules | Requirement IDs | Verification |
| --- | --- | --- | --- | --- |
| 1 | Confirmation card and consolidated transition | `src/graph/interview.rs`, `src/app.rs`, `src/cli.rs` | FR-5140, FR-5141, BR-5146 | TC-5140, TC-5141, TC-5146 |
| 2 | Sidebar gate module and web confirm cards | `editors/vscode/lib/gateUx.js`, `editors/vscode/media/sidebar.js`, `src/web/assets/session.js`, `src/web/assets/board.js` | UX-5142, UX-5143, UX-5144, NFR-5145, UX-5147 | TC-5142, TC-5143, TC-5144, TC-5145, TC-5147 |

## 8. Review and test exit criteria

- [ ] All Must requirements map to passing evidence.
- [ ] The diff has been reviewed against scope and non-goals.
- [ ] Required Rust checks pass: format, the named tests, and spec gates.
- [ ] External-provider smoke tests are not required; runners are named in fixtures only.
- [ ] [../reviews/REVIEW-consolidate-human-gates.md](../reviews/REVIEW-consolidate-human-gates.md) records commands, result, residual risk, and rollback notes.
