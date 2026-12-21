# SPEC: Spec-first casual-chat exemption and pre-SPEC confirmation

Status: approved
Owner: dmuxai
Created: 2026-12-21
Baseline: `a276409`
Related: #511, SPEC-spec-first-workflow FR-3505 FR-3506 FR-3507, SPEC-spec-first-read-intent FR-4680..FR-4683

## 1. Decision summary

A casual Korean acknowledgement (`좋아 그러면 다른 에이전트가 대화 나눈거를 잘 파악하는구나`) started the spec-first graph and wrote `docs/specs/SPEC-cross-agent-shared-context-recall.md` with no implementation request. Conversational acknowledgements, exclamations, observations, and questions without write intent stay a normal conversation turn. In an interactive TUI, web composer, or Cursor sidebar session, a write request that would enter spec-first asks the user first and writes no `docs/specs/SPEC-*.md` until they confirm. Headless `dmuxai run` and explicit `/spec` keep the current auto spec-first path.

## 2. Scope

### In scope

- Chat-intent detection and `spec_first_exempt` for conversational prompts.
- Pre-SPEC confirmation in interactive sessions, including natural-language yes/no/defer replies.
- `/spec <prompt>` as explicit opt-in that skips the confirmation.
- Headless and `--agent` auto spec-first unchanged.
- README, CHANGELOG, and the tests named below.

### Out of scope / non-goals

- Changing the default of `[workflow] spec_first`.
- New MCP tools, `.cursor/mcp.json`, or GitHub Actions workflow edits.
- Changing spec-review, grill interview, or plan-approval gates after a confirmed run starts.
- Judging spec quality.
- Treating every prompt without a write verb as chat (`please verify the release notes` stays a write run).

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| OQ-5160 | Confirmation question text is `이 요청으로 SPEC을 작성하고 기능 구현을 진행할까요?` | dmuxai | Spec approval |

No open questions remain. OQ-5160 is the wording used by this spec.

## 3. Terms and state model

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| chat-intent prompt | Acknowledgement, exclamation, observation, or question with no write verb | A write request such as `implement x` |
| interactive session | TUI composer, browser `POST /api/prompt` composer, or Cursor sidebar composer | Headless `dmuxai run`, MCP `run`, or a non-browser dashboard submit |
| pending SPEC confirm | Interactive write request held until the user answers the confirmation | Plan approval (`awaiting_approval`) |
| `/spec` opt-in | Explicit slash command that starts spec-first without asking | `/direct`, which still asks in an interactive session |

Pending SPEC confirm states: `idle` → `awaiting` (question shown, no graph, no SPEC file) → `idle` after yes (original request continues), no/defer/cancel (no SPEC file), or explain-only (original request runs as a normal conversation turn).

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| FR-5160 | Must | `spec_first` is `full` or `lite` | Then `is_chat_intent_prompt` is true only for positive casual signals: acknowledgements, exclamations, observations, questions, thanks, farewells, and small talk with no write verb, including `좋아 그러면 다른 에이전트가 대화 나눈거를 잘 파악하는구나`, `방금 답변 고마워 도움이 많이 됐어`, `수고했어 오늘은 여기까지 하자`, `음 그렇구나 이해했어 다음에 또 보자`, and `the weather is nice today and I feel relaxed`. It is false for `implement x`, `add function foo`, `fix the bug`, `좋아 그러면 이 기능을 구현해줘`, `please verify the release notes`, `board plan runs as approved`, `make the sidebar darker`, empty text, and `hi` (`hi` stays the existing trivial greeting exemption). | A write verb wins. A 4+ word prompt is not chat merely because it lacks a write verb. | TC-5160, TC-5172 |
| FR-5161 | Must | `spec_first = "full"` and a chat-intent prompt of 4+ words | Then `spec_first_exempt` is true for every triage source, including `Override`. The run is one normal conversation turn: no `spec-1`, no `test-1`, and no `docs/specs/SPEC-*.md` write from this routing. Headless `--agent` uses the existing plain-turn branch. | Existing FR-3507 / FR-4681 exemptions stay. A write prompt such as `implement x` is still not exempt on `Override`. | TC-5161 |
| FR-5162 | Must | Interactive session, `spec_first` not `off`, and a write request that is not exempt (`implement the login form`, `/direct implement x`, `/plan implement x`) | Then dmuxai asks `이 요청으로 SPEC을 작성하고 기능 구현을 진행할까요?` before starting the judge, planner, or spec-first graph. No `docs/specs/SPEC-*.md` file is created while the answer is pending. No spec/implement/test node starts. | Chat-intent, questions, greetings, `spec_first = "off"`, `--no-spec-first`, and read-only turns do not ask. | TC-5162, TC-5168 |
| FR-5167 | Must | Pending SPEC confirm and the user enters a slash command (`/status`, `/direct …`, `/plan …`, `/spec …`, `/clear`) | Then the pending confirmation is cleared before that command runs. The next plain message is not treated as the answer to the stale question. | `/direct` and `/plan` may open a new confirmation for their own prompt. `/spec` keeps its opt-in path. | TC-5167 |
| FR-5168 | Must | Interactive session, `spec_first` not `off`, `/plan <write prompt>` | Then `/plan` asks the FR-5162 question and does not start the planner or write a SPEC until a positive confirmation. Headless `/plan` stays unchanged and does not ask. | Empty `/plan` still prints usage. | TC-5168 |
| FR-5163 | Must | Pending SPEC confirm | Then a positive reply (`응 만들어줘`, `진행해`, `좋아`, `ㅇㅇ`, `yes`, `y`, `go ahead`, `proceed`) continues the original request through the spec-first workflow. A negative or defer reply (`아니`, `좀만 나중에`, `취소`, `no`, `n`, `cancel`, `later`) clears the pending request, starts no spec-first graph, and writes no `docs/specs/SPEC-*.md`. `그냥 설명만 해줘` and `SPEC 없이 바로 구현해줘` (including `아니, SPEC 없이 바로 구현해줘`) run the original request as a plain turn with no SPEC file, including after an async judge verdict. | An unclear reply keeps the pending confirm and asks again. A negated implement reply such as `아니 바로 구현하지 마` cancels and does not implement. The confirmation reply itself is not treated as a new write request. | TC-5163, TC-5164, TC-5169, TC-5172 |
| FR-5170 | Must | Pending SPEC confirm | Then `create_conversation` or `select_conversation` clears the pending confirmation. A later `yes` in the new or switched conversation does not run the previous request as spec-first. | The pending record also stores `conversation_id` and is ignored if the active conversation no longer matches. | TC-5170 |
| FR-5171 | Must | Pending SPEC confirm | Then Cancel (`cancel_selected`) clears the pending confirmation and records `SPEC 작성을 취소했습니다.` A later casual message is handled normally. | Cancel with no pending confirm keeps the existing cancel behavior. | TC-5171 |
| FR-5164 | Must | Headless `dmuxai run` / MCP `run`, or interactive `/spec <prompt>` | Then spec-first auto-execution stays as FR-3505/FR-3506: a write prompt becomes `spec-1 → step-1 → test-1` (or lite) with no confirmation question. `/spec` with an empty rest prints `Usage: /spec <prompt>`. | `/spec` is listed with the other slash commands and has a dashboard parity mapping. Headless never enters pending SPEC confirm. | TC-5165, TC-5166 |
| UX-5165 | Must | Interactive confirmation question is showing | Then the transcript contains the FR-5162 question. Positive, negative, and explain-only outcomes each leave a short system line (`SPEC 작성을 진행합니다.`, `SPEC 작성을 취소했습니다.`, or `설명만 진행합니다.`). | The original write prompt is not sent to a provider until a positive confirmation. | TC-5162, TC-5163 |
| NFR-5166 | Must | This change | Then no new MCP tool is added, `.github/workflows/*` is unchanged, and deterministic tests need no live provider. | — | TC-5166 |

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-5160 | FR-5160 | unit | Chat and write fixtures | Call `is_chat_intent_prompt` | Positives and negatives in FR-5160 | `src/graph/judge.rs` `tc_5160_chat_intent_prompt` |
| TC-5161 | FR-5161 | unit (app) | `spec_first = full`, recording app | Submit the dogfooding sentence and other 4+ word chat; also `headless_submit_prompt --agent` | `spec_first_exempt` true; one plain turn or one implement node; no spec/test steps; no SPEC file | `src/app.rs` `tc_5161_casual_chat_does_not_trigger_spec_first` |
| TC-5162 | FR-5162, UX-5165 | unit (app) | Interactive confirm enabled, temp workspace, `spec_first = full` | Submit `implement the login form` | Confirmation question shown; no graph; no provider write turn; `docs/specs` has no `SPEC-*.md` | `src/app.rs` `tc_5162_interactive_write_asks_before_spec` |
| TC-5163 | FR-5163, UX-5165 | unit (app) | Pending confirm from TC-5162 | Reply `응 만들어줘` / `진행해` / `yes` | Spec-first graph starts for the original prompt | `src/app.rs` `tc_5163_positive_confirm_starts_spec_first` |
| TC-5164 | FR-5163 | unit (app) | Pending confirm | Reply `아니`, `좀만 나중에`, `cancel`, then a fresh pending + `그냥 설명만 해줘` | No `SPEC-*.md`; negative replies start no graph; explain-only sends one plain turn of the original prompt | `src/app.rs` `tc_5164_negative_or_explain_skips_spec_file` |
| TC-5165 | FR-5164 | unit (app) | Interactive confirm enabled | `/spec implement x`; separately `headless_run` + write prompt | No confirmation question; three-step graph (or headless graph) starts | `src/app.rs` `tc_5165_slash_spec_and_headless_skip_confirm` |
| TC-5166 | FR-5164, NFR-5166 | unit | Slash list and MCP tool list | Read `/spec` registration and MCP names | `/spec` is listed; MCP tool names unchanged | `src/app.rs` `tc_5166_spec_slash_listed_mcp_unchanged` |
| TC-5167 | FR-5167 | unit (app) | Pending confirm | Submit `/status`, `/clear`, `/direct …`, `/plan …`, `/spec …` | Pending confirm is cleared or replaced by the new command; a later `yes` does not resume the stale request | `src/app.rs` `tc_5167_slash_command_clears_pending_spec_confirm` |
| TC-5168 | FR-5162, FR-5168 | unit (app) | Interactive confirm enabled | `/plan implement the login form`, then `yes`; separately headless `/plan` | Question shown; no planner send and no SPEC before confirm; `yes` starts planning; headless `/plan` does not ask | `src/app.rs` `tc_5168_interactive_plan_asks_before_spec` |
| TC-5169 | FR-5163 | unit (app) | Interactive confirm, judge enabled | Confirm `add function foo`, reply `그냥 설명만 해줘`, complete the judge as `simple` | One implement node; no spec/test; no `SPEC-*.md` | `src/app.rs` `tc_5169_explain_only_survives_async_judge` |
| TC-5170 | FR-5170 | unit (app) | Pending confirm | `create_conversation` and `select_conversation`, then `yes` | Pending confirm cleared; original write request is not resumed | `src/app.rs` `tc_5170_conversation_change_clears_pending_spec_confirm` |
| TC-5171 | FR-5171 | unit (app) | Pending confirm | `cancel_selected`, then a casual sentence | Pending confirm cleared; cancel notice shown; casual sentence does not resume the write request | `src/app.rs` `tc_5171_cancel_clears_pending_spec_confirm` |
| TC-5172 | FR-5160, FR-5163 | unit (app) | Interactive confirm | Four casual declaratives; pending confirm + `아니, SPEC 없이 바로 구현해줘`; pending confirm + `아니 바로 구현하지 마` | No confirmation for casual chat; without-SPEC reply runs a plain turn with no SPEC; negated implement cancels | `src/app.rs` `tc_5172_casual_declaratives_and_without_spec_reply` |

Happy path: confirmed write request enters spec-first. Boundary: 4+ word Korean chat; `/spec` with empty rest. Failure: negative/defer writes no SPEC. Isolation: confirmation is per session; a cancelled confirm does not start a graph.

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| Persistence | No schema change. Pending confirm is in-memory for the live session. | Rollback is revert; leftover `SPEC-*.md` from older builds is untouched. | TC-5162, TC-5164 |
| Provider protocol | No protocol change. Confirmation happens before any spec-step send. | Headless JSON `graph_id` behavior stays FR-3506. | TC-5165 |
| Security / permissions | Confirmation does not weaken sandbox or approval policy. | Implement mode unchanged. | TC-5162 |
| Platform | Linux TUI, `--web` composer, Cursor sidebar composer. | Headless Linux `run` stays auto. | TC-5165 |

## 7. Implementation plan

See `../plans/PLAN-spec-first-confirm.md` and `../tasks/TASKS-spec-first-confirm.md`.

| Order | Change | Files / modules | Requirement IDs | Verification |
| --- | --- | --- | --- | --- |
| 1 | Chat-intent detector | `src/graph/judge.rs`, `src/graph/mod.rs` | FR-5160 | TC-5160 |
| 2 | Exempt chat from spec-first | `src/app.rs` | FR-5161 | TC-5161 |
| 3 | Interactive confirm, replies, `/spec` | `src/app.rs`, `src/web/parity.rs` | FR-5162..FR-5164, UX-5165 | TC-5162..TC-5166 |
| 4 | README, CHANGELOG, review | `README.md`, `CHANGELOG.md`, `docs/reviews/REVIEW-spec-first-confirm.md` | FR-5161, FR-5164 | review |

## 8. Review and test exit criteria

- [x] All Must requirements map to passing evidence.
- [x] The diff has been reviewed against scope and non-goals.
- [x] Required Rust checks pass: format, targeted tests, and the commands in the task.
- [x] External-provider smoke tests are marked run, skipped, or blocked with a reason.
- [x] `../reviews/REVIEW-spec-first-confirm.md` records commands, result, residual risk, and rollback notes.
