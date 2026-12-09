# SPEC: spec-review-error-kind

Status: Implemented
Owner: dmuxai
Created: 2026-12-09
Baseline: `main`
Related: #482, parent [SPEC-spec-review-gate](SPEC-spec-review-gate.md) (FR-3704, FR-3706, FR-3717)

## Problem

When a human rejects a spec review, the review times out, or the review record is cancelled, a headless `dmuxai run` ends with exit code 1 and `error_kind` null. `dmuxai runs list` shows status `failed` and an empty error_kind column. Other failures already carry a kind (`timeout`, `process_exit`, `provider`, `cancelled`, `runner_not_installed`, `interview_required`, …), so automation can tell a deliberate spec-review stop from an agent failure only by matching the `error` string.

Today `SpecReviewGate::poll` returns `GateOutcome::Stopped { reason: StopReason::{Rejected, Cancelled, TimedOut}, message }`, and `poll_spec_review` drops `reason` and dispatches `GraphAction::Failed(message)`. The headless result then copies `last_error_kind` from agent events only, so these stops stay `error_kind: null`. The run journal copies `outcome.error_kind` and `runs list` prints that field (or `-`).

## Decisions

- Map the three stop reasons onto the existing headless string field (`HeadlessOutcome.error_kind`), not new `AgentErrorKind` variants. `timeout` and `cancelled` already mean a runner or turn failure and must not be reused. These stops are not agent errors, so runner fallback is unchanged.
- Carry `StopReason` into that string. Do not classify by matching the `error` text.
- `Rejected` → `spec_rejected`. `TimedOut` (record `expired`) → `spec_review_timeout`. `Cancelled` (record `cancelled`, or a missing or corrupt record, which FR-3704 already treats as cancelled) → `spec_review_cancelled`.
- Exit code stays 1 (`exit::FAILED`). `ok` stays false. The `error` strings stay `spec rejected by reviewer`, `spec review timed out after Ns`, and `spec review cancelled`. The `spec_review` object stays as it is today (`status` `rejected`, `expired`, or `cancelled`, plus the existing id and round). No new run-journal status: exit 1 remains `failed`. There is no matching status to switch to.
- When this stop is why the run failed, its kind wins over an earlier agent `error_kind`.
- A signal while the run is waiting (Ctrl-C) stays exit 130 with `error_kind` `cancelled` and record status `cancelled`. That path is `GraphAction::Cancelled`, not `GateOutcome::Stopped`.
- The journal already stores `outcome.error_kind`, and `dmuxai runs list` already prints it. No new column.
- README: in the headless `dmuxai run` paragraph that documents exit codes, add one sentence listing `spec_rejected`, `spec_review_timeout`, and `spec_review_cancelled`.
- CHANGELOG Unreleased, under Fixed, one bullet in the existing style, this text exactly: "Headless runs stopped by a spec review now report error_kind `spec_rejected`, `spec_review_timeout` or `spec_review_cancelled` (#482)."

## Scope

### In scope

- The three `error_kind` strings on headless JSON and on the run journal for a `dmuxai run` that stops on `StopReason`.
- `dmuxai runs list` showing that kind in the error_kind column (today `-` when the field is empty) while status stays `failed` and the line still shows `exit=1`.
- The README sentence and the CHANGELOG line above.
- Tests named in the test plan.

### Out of scope / non-goals

- Changing exit codes, `error` text, or the `spec_review` object (FR-3704, FR-3706, FR-3717).
- New CLI flags, MCP tools or schema, or GitHub Actions.
- New `AgentErrorKind` variants, fallback changes, or a new journal status.
- Remapping signal cancel (exit 130, kind `cancelled`).
- Editing `docs/API.md` in this change.
- TUI or dashboard copy, beyond whatever they already show from the same record.

## 4. Requirements

| ID | Priority | Given | Then | Edge cases | Tests |
| --- | --- | --- | --- | --- | --- |
| FR-4740 | Must | Headless `dmuxai run` whose spec review is rejected (`StopReason::Rejected`) | JSON `error_kind` is `spec_rejected` and the run journal `error_kind` is `spec_rejected` (`dmuxai runs list` error_kind column, not `-`). Exit code is 1, `ok` is false, `error` is `spec rejected by reviewer`, and `spec_review.status` is `rejected`. README lists the three kinds in one sentence in the headless exit-code paragraph, and CHANGELOG Unreleased Fixed has the bullet in Decisions | An earlier agent error kind does not replace `spec_rejected`. Approve and request-changes do not set it | TC-4740 |
| FR-4741 | Must | Headless `dmuxai run` whose pending spec review expires (`StopReason::TimedOut`) | JSON and the journal `error_kind` are `spec_review_timeout` (not `timeout`). Exit code is 1, `error` still starts with `spec review timed out after`, and `spec_review.status` is `expired`. `runs list` shows `spec_review_timeout`, status `failed`, `exit=1` | The timeout message and the expired record are unchanged | TC-4741 |
| FR-4742 | Must | A spec-review stop with `StopReason::Cancelled` (record `cancelled`, or missing or corrupt) | The kind is `spec_review_cancelled` via the same mapping the headless outcome and the journal use for FR-4740 and FR-4741. Exit code is 1 and `error` is `spec review cancelled` when that stop ends a headless run; `spec_review.status` is `cancelled` | Signal cancel stays exit 130 and `error_kind` `cancelled`. Do not reuse `AgentErrorKind::Cancelled` | TC-4742 |

## 5. Acceptance scenarios and test design

Test plan: extend `tests/spec_first_headless.rs` (fake runner, `SpecReviewStore::decide`, `DMUXAI_SPEC_REVIEW_TIMEOUT_MS` / `DMUXAI_SPEC_REVIEW_POLL_MS`) for TC-4740 and TC-4741. TC-4742 is a unit test of the `StopReason` mapping in `src/graph/spec_review.rs`, the cheapest place, and that function is what the headless path calls.

| Test ID | Requirement | Command |
| --- | --- | --- |
| TC-4740 | FR-4740 | `cargo test --test spec_first_headless tc_4740_reject_sets_spec_rejected_error_kind` — reject the pending record; JSON `error_kind` `spec_rejected`, exit 1, `error` `spec rejected by reviewer`, `spec_review.status` `rejected`; `dmuxai runs list` in that state dir shows `spec_rejected`, status `failed`, `exit=1` |
| TC-4741 | FR-4741 | `cargo test --test spec_first_headless tc_4741_timeout_sets_spec_review_timeout_error_kind` — `DMUXAI_SPEC_REVIEW_TIMEOUT_MS` expires the review; JSON and `runs list` `error_kind` `spec_review_timeout`, exit 1, `spec_review.status` `expired`, `error` still `spec review timed out after …` |
| TC-4742 | FR-4742 | `cargo test --lib tc_4742_cancelled_maps_to_spec_review_cancelled` — `StopReason::Cancelled` maps to `spec_review_cancelled` (the mapping headless JSON and the journal use; not `cancelled`) |
