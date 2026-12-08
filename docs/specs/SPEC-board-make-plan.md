# SPEC: Make plan on a planless board card

Status: draft
Owner: DmuxAI
Created: 2026-12-08
Baseline: `0e42c0c`
Related: GitHub issue #468, SPEC-decision-board (FR-3107 plan attach, FR-3132 ask, FR-3133 run), SPEC-board-approve-autorun (FR-3232 auto-run needs a plan). FR-4570..FR-4575 and TC-4570..TC-4575 are not defined as table-row IDs in any other spec. SPEC-plugins.md only mentions 4570..4599 in prose as reserved for later plugin kinds.

## 1. Problem

The board card modal can ask the planner a question or revise a plan that
already exists. "Ask & revise plan" stays disabled when `item.plan` is empty,
and the revise path refuses with "cannot --revise an item without a plan".
Plain Send is a read-only Q&A turn and never attaches a plan. Approve on a
planless card only records the decision, because auto-run after owner approve
does nothing without `item.plan`. A planless card has no dashboard way to get
a plan.

## 2. Decisions

| ID | Topic | Decision |
| --- | --- | --- |
| OQ-4570 | Where draft lives | One boolean `draft` on the existing `POST /api/board/{id}/ask` body and on `AskExtra`. No new route, no new planner, no new child command, no field on `AskParams`. `AskExtra::new` and `Default` stay source-compatible; `draft` defaults to false. |
| OQ-4571 | Empty text | `text` is optional for this body (serde default empty). Draft with missing or whitespace-only text stores the owner thread message `Draft a plan for this card.` A non-empty draft text is stored like any other ask. Non-draft ask still requires text. |
| OQ-4572 | Child | The child is the revise child: `run --graph --json -` in the item workspace, extra env `revise_child_env(agent)` only. Never `--allow-sensitive`, `--trust-workspace-config`, `--approve-plan`, `--read-only`, or `--conversation`. A selected model is validated and recorded the same way revise records it; it is not a new argv flag. |
| OQ-4573 | Lane and decision | Draft does not decide, approve, check, or start `board run` / auto-run. The only plan write is `attach_plan(..., "planner")`, which already follows FR-3107 (lane becomes `needs_decision` unless the item is `auto`, and a stale decision is cleared). Draft adds no further lane move. The required test starts in `needs_decision` with no decision, and both stay that way. |

## 3. Scope

- In scope: `draft` on the existing ask prepare/execute path; the modal button for a launch-capable dashboard and a planless card; the tests and changelog line named below.
- Non-goals: a new endpoint, CLI flag, or MCP tool; a new planner or child command; GitHub Actions; `src/web/assets/board.css` or any z-index change; changing Send, "Ask & revise plan", or "Note only"; approving, recording a decision, or running the plan from this button.

## 4. Requirements

| ID | Priority | Requirement |
| --- | --- | --- |
| FR-4570 | Must | Given a planless board item with a workspace and no ask or run in progress, `POST /api/board/{id}/ask` with `{"draft":true}` (optional `agent` and `model`, no human-browser headers) is accepted like a non-edit ask (202). The owner thread message is `Draft a plan for this card.` when text is missing or blank, otherwise the given text. The child stdin includes the card title, the summary when it is non-empty, the recent thread in the same form as `format_recent_thread` (last 20 messages, including that owner message), and an instruction to draft an implementation plan for this card. Argv is `-C <workspace> run --graph --json -` plus `revise_child_env(agent)` and nothing else from OQ-4572. Exit 7 with a plan hash calls `attach_plan(id, hash, state_root, "planner")` and posts a planner message `Drafted plan (revision N, <hash>, M steps).` Any other exit, including 7 without a hash, posts `Plan draft failed (exit N); no plan attached.` plus, when the child summary is non-empty, a space and the masked summary clipped to 2000 characters, and leaves `plan` unset. Agent and model validation stays `validate_board_ask_agent_and_model`. Draft does not resume a work session. |
| FR-4571 | Must | Draft is refused before any thread write and before a child starts: usage (HTTP 400) when the item already has a plan (`cannot draft a plan for an item that already has one`), or when the body also sets `revise`, a non-empty `file`, or `mode: "edit"` (`draft cannot be used with edit, file or revise`); conflict (HTTP 409) when the lane is `in_progress` or the item's run lock is held (`cannot draft a plan while a run is in progress for this item`), or when the asks lock is held (existing `an ask is already running for this item`). The item is unchanged on refusal. |
| FR-4572 | Must | A view-only dashboard (`launch_allowed` false, `serve`) answers `POST /api/board/{id}/ask` with `{"draft":true}` with 403 and `view-only dashboard cannot run board asks`, spawns no child, and does not change the item. Missing human-browser headers are not the reason: the same body without those headers is 202 on a launch-capable dashboard, not 403 `human browser headers required`. |
| FR-4573 | Must | On a launch-capable dashboard, the card modal shows `#board-make-plan` next to `#board-ask-revise` only when `boardLaunchAllowed` and the item has no plan. Visible text is `계획 세우기 (Make plan)`, class is `btn btn-small btn-primary`, and the title attribute is `Draft a plan from the card title and description. No typed text is required.` The button is absent or hidden when the item has a plan and when the dashboard is view-only. Send, "Ask & revise plan", and "Note only" keep their current visibility and enable rules. After a draft attaches a plan, the same modal redraw shows that plan and does not show the button. |
| FR-4574 | Must | `#board-make-plan` is disabled while an ask is pending without an error, under the same pending condition as Send. The click does not require textarea text. It POSTs `{draft:true}` plus the same optional `agent` and `model` fields as "Ask & revise plan", and does not send `text`, `revise`, `file`, or `mode`. Busy text stays `Asking planner…`, and the existing ask poll and error line are reused. On error the button is enabled again while the item still has no plan. |
| FR-4575 | Must | A draft, success or failure, does not record a decision, does not append a `decision` event, does not move the item into `approved`, `rejected`, `in_progress`, or `done`, and does not start a board run or auto-run. A planless item that starts in `needs_decision` with no decision is still in `needs_decision` with no decision after the draft. |

## 5. Acceptance scenarios and test design

| ID | Covers | Test |
| --- | --- | --- |
| TC-4570 | FR-4570 | `tc_4570_draft_ask_attaches_plan_with_fake_runner` in `src/board/runner.rs` (next to `tc_3132_board_ask_answer_and_revise_with_fake_runner`): planless card, fake child, exit 7 attaches the plan and the drafted-plan message; a non-7 exit posts the failure message and leaves `plan` unset; stdin has title, summary, and the default owner text; argv is `run --graph --json -` with no forbidden flag. |
| TC-4571 | FR-4571 | `tc_4571_draft_refused_when_plan_exists_or_combined_or_run_active` in `src/board/runner.rs`: existing plan, `edit`, `file`, and `revise` are usage errors; an in-progress run is a conflict; the item is unchanged and no child starts. |
| TC-4572 | FR-4572 | `tc_4572_view_only_dashboard_cannot_draft` in `src/web/board_api.rs` (view-only router as in `board_http_ask_and_run_view_only_vs_web`, launch-capable router as in `web_ask_router`): view-only `{"draft":true}` is 403 with the view-only ask error and no item change; the launch-capable router accepts the same body without human-browser headers (202, not the human-browser 403). |
| TC-4573 | FR-4573 | `tc_4573_4574_make_plan_button_for_planless_card` in `tests/web_board_e2e.rs`, `#[ignore]` like `tc_3600` / `tc_3610`: `#board-make-plan` is shown for a planless card on `--web`, not shown for a card that has a plan, and not shown on view-only `serve`. |
| TC-4574 | FR-4574 | Same ignored test `tc_4573_4574_make_plan_button_for_planless_card`: the button is disabled while the ask is pending, and the click POSTs `draft: true` with no typed `text`. A slow fake child may hold the pending state; otherwise a request probe records the body. When that harness can finish the fake child cheaply, the plan is attached and the button is gone. |
| TC-4575 | FR-4575 | `tc_4575_draft_does_not_record_decision_or_move_lane` in `src/board/runner.rs`: after a successful draft the item is still `needs_decision`, `decision` is unset, and no run was started. |

Changelog line to add under `CHANGELOG.md` Unreleased / Added, with the implementation, not in this spec file's place: `Board item modal: 계획 세우기 (Make plan) button drafts a plan for cards without one (#468).`
