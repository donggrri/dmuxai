# SPEC: Unify gate input on the main chat composer

Status: complete
Owner: dmuxai
Created: 2026-12-22
Baseline: `f672102da423535c063cdf4cfdf83a84f06b8bf6`
Related: GitHub #524, SPEC-cursor-sidebar-mcp UX-5028, UX-5029, SPEC-consolidate-human-gates UX-5142, UX-5147, SPEC-headless-interview-busy FR-4707
IDs: FR/UX/NFR/BR/TC-5180..5192

## 1. Decision summary

Interview, plan approval, and SPEC review currently open a second textarea
above the main chat composer, and the interview answers stage also reprints
Q1/Q2 in a card and in a `SYSTEM` `Grill round` message. The human should type
once, in `#input`, and read the agent's questions once, in the chat stream.
Quick actions stay as a compact button bar. Confirm with an empty composer
still confirms immediately.

## 2. Scope

### In scope

- Cursor/VS Code sidebar and full-view panels share one `<textarea>`: `#input`.
- `#input` placeholder and Send/Enter route to the active gate.
- Compact gate actions: `yes` / Cancel, Confirm / Cancel, Approve / Cancel.
- Answers-stage interview card does not repeat Q1/Q2.
- Chat stream keeps the agent question message and does not add a duplicate
  `SYSTEM` `Grill round` block that repeats those questions.
- Resume of a waiting round keeps the agent `❓ **Qn**` reply.

### Out of scope / non-goals

- New MCP tools, MCP schema changes, or `.cursor/mcp.json`.
- Changing `.github/workflows/*`.
- Redesigning the web dashboard grill card in `src/web/assets/session.js`.
- Changing interview answer, confirm, cancel, plan, or SPEC review HTTP
  endpoints.
- Skipping interview answers, confirmation, or strict-review gates.

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| OQ-5180 | Plan and SPEC review `Cancel` posts the existing `reject` decision. Send with text posts the existing `edit` / `request_changes` feedback path. | dmuxai | Spec approval |

No Must requirement depends on an unanswered question.

## 3. Terms and state model

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| Main composer | The bottom `#input` textarea and its Send button | A gate-card textarea |
| Answers stage | Interview `next: answers` | Confirm stage |
| Confirm stage | Interview `next: confirm` or `canConfirm: true` | Plan approval |
| Gate composer phase | `answers`, `confirm`, `plan`, `specReview`, or empty | Graph phase string |
| Agent questions | The interview turn's `❓ **Qn**` reply already in the transcript | The formatted `Grill round` system block |

| From | Trigger | To |
| --- | --- | --- |
| No gate | Interview answers waiting | `#input` answers the round |
| Answers | Answers accepted, confirm due | `#input` cleared; Confirm stage |
| Confirm, empty `#input` | Confirm click | `interviewConfirm` with empty/omitted revision |
| Confirm, text in `#input` | Confirm, Send, or Enter | `interviewConfirm` with that revision; `#input` cleared |
| Plan or SPEC review, text in `#input` | Send or Enter | Feedback/revision; `#input` cleared |
| Any gate | Same-phase poll | `#input` text the human is typing is kept |

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| UX-5180 | Must | Given the sidebar or full-view HTML, including interview answers, interview confirm, plan approval, and SPEC review | Then the document contains exactly one `<textarea>`, and that element is `#input`. `#interviewAnswer`, `#planFeedback`, and `#specReviewFeedback` are absent | A step-scoped transcript still hides the gate cards. The composer remains `#input` | TC-5180 |
| UX-5181 | Must | Given an active gate | Then `#input`'s placeholder names the expected input: interview answer, optional revision before confirming, plan feedback, or SPEC review feedback. With no gate, the placeholder is the ordinary chat prompt | Leaving the gate restores the ordinary chat placeholder | TC-5181 |
| UX-5182 | Must | Given an active gate and text in `#input` | Then Send and Enter route that text to the gate: answers posts `interviewAnswer`, confirm posts `interviewConfirm` with `revision`, plan posts `planDecision` `edit` with `feedback`, SPEC review posts `specReviewDecision` `edit` with `feedback`. After a successful route, `#input` is empty | Empty Send/Enter on confirm, plan, or SPEC review does nothing. Empty answers Send does not post. Ordinary chat Send is unchanged when no gate is open | TC-5182 |
| UX-5183 | Must | Given an active gate | Then the gate shows only a compact action bar: answers `yes` and Cancel; confirm Confirm and Cancel; plan and SPEC review Approve and Cancel. `yes` still accepts every recommendation. Confirm with empty `#input` posts `interviewConfirm` with empty/omitted revision. Confirm with text posts that text as `revision` and clears `#input`. Cancel on interview cancels the interview. Cancel on plan or SPEC review posts `reject` | The answers bar does not show Confirm. The confirm bar does not show `yes`. Plan/SPEC Approve does not require composer text | TC-5183 |
| UX-5184 | Must | Given answers-stage text in `#input` | Then Send posts that answer and clears `#input`. Rendering confirm after answers also leaves `#input` empty, so Confirm posts an empty revision. A revision typed after confirm is showing is kept across a same-phase poll and is posted with Confirm | A leftover answers reply is never sent as `revision`. A poll that stays on confirm does not wipe a revision the human is typing | TC-5184 |
| UX-5185 | Must | Given interview `next: answers` and the agent questions already in the chat stream | Then the interview card does not repeat the Q1/Q2 question body. Confirm, plan, and SPEC review cards keep a short summary without a second input | Confirm still shows the SPEC/plan summary. Plan and SPEC cards still show their existing human-facing summary | TC-5185 |
| FR-5186 | Must | Given an interview round waiting for answers, and the transcript already contains that round's agent `❓ **Qn**` reply | Then the chat does not also append a `SYSTEM` message that repeats those questions as `Grill round N/M (...): Q1 ... Q2 ...`. The agent question message stays | `/interview show` while those agent questions are visible does not add the duplicate block. If the agent reply is missing, a short waiting line may name the round without repeating Q1/Q2 and without `Ctrl+C cancels.` | TC-5186 |
| FR-5187 | Must | Given the TUI resumes an interview whose current round is waiting for answers, and the restored transcript contains that round's raw `❓ **Qn**` reply | Then the chat keeps that agent reply and does not hide it in order to show a formatted `Grill round` block. Reloading the same conversation also keeps `**Q1**` and does not add a `Grill round` system message | An answered round (`NextRound`) still keeps the question text. The record on disk is unchanged. This supersedes FR-4707 | TC-5187 |
| NFR-5188 | Must | Given this change | Then sidebar gate rendering uses DOM APIs and does not assign `innerHTML`. No MCP tool is added. `.github/workflows/*` is unchanged. Deterministic tests need no live provider | Rollback is reverting the gate composer routing, the interview card, and the `show_grill_state` answers branch | TC-5188 |
| BR-5189 | Must | Given a numbered interview answer, `yes`, confirm, plan approve/edit/reject, or SPEC review approve/edit/reject | Then the existing dashboard endpoints and payloads stay the same. Headless `dmuxai interview` and TUI numbered answers still work | A confirm revision still enables strict review as FR-5141 | TC-5189 |
| UX-5190 | Must | Given the GUI/sidebar chat while an interview round is waiting for answers | Then the transcript does not show the TUI-only hint `Ctrl+C cancels.` from the answers-stage system prompt. Round status may appear on the waiting badge or `#input` placeholder | TUI Ctrl+C still cancels the selected turn. Busy-wait notices are unchanged | TC-5190 |
| UX-5191 | Must | Given answers Send, confirm Confirm/Send, or plan/SPEC Send with text | Then `#input` is cleared immediately in the webview, and the host `clearInput` path also clears it after a successful interview answer or confirm | A failed post may leave the typed text so the human can retry | TC-5191 |
| UX-5192 | Must | Given the full-view panel | Then it uses the same `sidebar.html` / `sidebar.js` composer and gate routing as the sidebar, so the single-textarea rule holds there too | Opening full view does not create a second gate textarea | TC-5180, TC-5192 |

This amends SPEC-cursor-sidebar-mcp UX-5028 and UX-5029, SPEC-consolidate-human-gates UX-5142, and SPEC-headless-interview-busy FR-4707 for the composer, card body, and answers-stage transcript. Answer, confirm, cancel, plan, and SPEC review endpoints are unchanged.

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-5180 | UX-5180, UX-5192 | unit | `sidebar.html` used by sidebar and full view | Count `<textarea>` elements and gate ids | Exactly one textarea, `#input`. No `#interviewAnswer`, `#planFeedback`, or `#specReviewFeedback` | `editors/vscode/test/gate-ux.test.js` `tc_5180_single_composer_textarea` |
| TC-5181 | UX-5181 | unit | Gate models for answers, confirm, plan, SPEC review, and idle | Read composer placeholder | Placeholders name interview answer, optional revision, plan feedback, SPEC feedback, or the ordinary chat prompt | `editors/vscode/test/gate-ux.test.js` `tc_5181_gate_composer_placeholder` |
| TC-5182 | UX-5182, BR-5189 | unit | Active gates and `#input` text | Route Send | Answers → `interviewAnswer`; confirm → `interviewConfirm` with revision; plan/SPEC → edit feedback. Empty confirm/plan/SPEC Send is a no-op | `editors/vscode/test/gate-ux.test.js` `tc_5182_input_routes_to_active_gate` |
| TC-5183 | UX-5183 | unit | Answers, confirm, plan, SPEC review cards | Read action flags and Confirm payloads | Answers: `yes`/Cancel, no Confirm. Confirm: Confirm/Cancel. Empty Confirm has empty revision. Text Confirm posts that revision. Plan/SPEC: Approve/Cancel | `editors/vscode/test/gate-ux.test.js` `tc_5183_compact_gate_actions` |
| TC-5184 | UX-5184, UX-5147 | unit | Answers composer with `1 hello.txt` | Send, render confirm, poll confirm, type revision, Confirm | After Send and confirm render, input is empty and Confirm posts no revision. Same-phase poll keeps `keep the login copy`. Confirm posts that revision and clears | `editors/vscode/test/gate-ux.test.js` `tc_5184_clear_input_on_send_and_phase` |
| TC-5185 | UX-5185 | unit | Answers interview with Q1 text, plus confirm/plan/SPEC summaries | Build the cards | Answers body does not contain `Q1` or the question title. Confirm/plan/SPEC summaries stay present and have no second textarea flag | `editors/vscode/test/gate-ux.test.js` `tc_5185_answers_card_omits_question_body` |
| TC-5186 | FR-5186 | unit (app) | Grill harness; finish a round whose agent reply is `GRILL_ROUND` | Inspect transcript; `/interview show` | Agent message still contains `**Q1**` and `Auth provider`. No message contains `Grill round`. `/interview show` does not add that block | `src/app.rs` `tc_5186_5190_no_duplicate_grill_round_system_message` |
| TC-5187 | FR-5187 | unit (app) | Waiting round restored from a transcript that only has the raw `❓ **Q1**` reply; same conversation reload | `restore_graph_runs_on_startup`, then `restore_snapshot` | `**Q1**` remains. `Grill round` count is 0. Record stays `awaiting_interview` | `src/app.rs` `tc_4707_resume_prints_grill_round_once`, `tc_4707_same_conversation_restore_hides_raw_round`, `tc_5187_resume_keeps_agent_questions` |
| TC-5188 | NFR-5188 | unit | Extension sources and MCP config | Read `gateUx.js`, `sidebar.js`, `sidebar.html`, workflows | No new `innerHTML` on gate cards. No `interview_confirm` MCP tool. Workflow files untouched by this spec's file list | `editors/vscode/test/gate-ux.test.js` `tc_5188_gate_composer_avoids_innerhtml` |
| TC-5189 | BR-5189 | unit | Existing interview, plan, and SPEC review client tests | Answer, confirm, approve, edit, reject | Payloads still match `/api/interviews`, plan decision, and SPEC review decision | `editors/vscode/test/cursor-sidebar.test.js` `tc_5029_sidebar_interview_gate`; `src/app.rs` `tc_3910_tui_interview_panel` |
| TC-5190 | UX-5190, FR-5186 | unit (app) | Same waiting round as TC-5186 | Read system messages | No system message for that wait contains `Ctrl+C cancels.` | `src/app.rs` `tc_5186_5190_no_duplicate_grill_round_system_message` |
| TC-5191 | UX-5191 | unit | Composer helpers and sidebar/host sources | Send answers, confirm, plan feedback | Helpers clear after send. `sidebar.js` clears `#input`. Host posts `clearInput` after interview confirm as well as answer | `editors/vscode/test/gate-ux.test.js` `tc_5191_clear_input_after_gate_send` |
| TC-5192 | UX-5192 | unit | Full-view HTML source and panel loader | Read `fullViewPanel` / extension HTML path | Full view loads `sidebar.html`, which has the single `#input` | `editors/vscode/test/gate-ux.test.js` `tc_5192_full_view_uses_shared_composer` |

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| Persistence | No schema change. Interview records stay as they are | Revert restores the previous transcript formatting | TC-5187 |
| Provider protocol | No provider event change. The agent still writes the frontier questions | Parser still reads `❓ **Qn**` | TC-5186 |
| Security / permissions | Human-only answer/confirm/approve rules stay. No new MCP tool | Gate card uses DOM APIs | TC-5188 |
| Platform | Linux Cursor/VS Code sidebar and full view. TUI numbered answers stay | Headless interview CLI unchanged | TC-5189 |

## 7. Implementation plan

See [../plans/PLAN-unify-gate-composer.md](../plans/PLAN-unify-gate-composer.md) and [../tasks/TASKS-unify-gate-composer.md](../tasks/TASKS-unify-gate-composer.md).

| Order | Change | Files / modules | Requirement IDs | Verification |
| --- | --- | --- | --- | --- |
| 1 | Spec, plan, tasks | `docs/specs/SPEC-unify-gate-composer.md` and companions | UX-5180..UX-5192 | `python3 scripts/check-spec.py docs/specs/SPEC-unify-gate-composer.md` |
| 2 | Single composer and gate routing | `editors/vscode/media/sidebar.html`, `sidebar.js`, `lib/gateUx.js`, `extension.js` | UX-5180..UX-5185, UX-5191, UX-5192, NFR-5188 | TC-5180..TC-5185, TC-5188, TC-5191, TC-5192 |
| 3 | Stop duplicate Grill round system text; keep agent questions on resume | `src/app.rs` | FR-5186, FR-5187, UX-5190 | TC-5186, TC-5187, TC-5190 |
| 4 | README, CHANGELOG, review | `README.md`, `CHANGELOG.md`, `docs/reviews/REVIEW-unify-gate-composer.md` | UX-5180, FR-5186 | review |

## 8. Review and test exit criteria

- [x] All Must requirements map to passing evidence.
- [x] The diff has been reviewed against scope and non-goals.
- [x] Required Rust checks pass: format, named tests, clippy, and spec gates.
- [x] External-provider smoke tests are not required.
- [x] [../reviews/REVIEW-unify-gate-composer.md](../reviews/REVIEW-unify-gate-composer.md) records commands, result, residual risk, and rollback notes.
