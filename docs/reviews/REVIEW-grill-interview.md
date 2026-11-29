# REVIEW: Grill interview before planning

Status: complete (working tree, not committed)
Spec: [SPEC-grill-interview](../specs/SPEC-grill-interview.md)

## Compliance

| Requirement | Evidence |
| --- | --- |
| FR-3900, FR-3914 trigger and exemptions | `src/app.rs` `tc_3900_plan_and_complex_start_interview`, `tc_3901_exemptions_and_direct` |
| FR-3901, FR-3915 built-in skill, opt-out | `src/stage_skills.rs` `tc_3902_builtin_grilling_attributed`, `src/app.rs` `tc_3916_builtin_cannot_be_removed_except_opt_out` |
| FR-3902, FR-3916, UX-3900 protocol | `tc_3903_grilling_protocol` |
| FR-3903 confirm / cancel | `tc_3904_confirm_and_cancel` |
| FR-3904 persistence | `tc_3905_interview_persists_and_resumes` |
| FR-3905 SPEC+PLAN write | `tc_3906_writes_spec_and_plan` |
| FR-3906 docs linked | `src/board/runner.rs` `tc_3907_docs_linked_to_session` |
| FR-3907, FR-3908 both gates, hash binding | `tc_3908_both_gates_before_execute` (TUI), `src/graph/spec_first.rs` `tc_3909_execution_bound_to_hashes`, `src/graph/spec_review.rs` `tc_3909_approval_binds_reviewed_interview_spec`, and the board path in `tc_3919_board_intake_grill_end_to_end` |
| FR-3909 TUI panel | `tc_3910_tui_interview_panel` |
| FR-3910 dashboard | `src/web/server.rs` `tc_3911_dashboard_human_only_answers` |
| FR-3911 headless exit 8 | `tests/headless_interview.rs` `tc_3912_exit_8_then_exit_7`, `tc_3913_no_skip_via_approve_plan` |
| FR-3912 board intake | `tc_3914_intake_exit_8_is_interviewing` |
| FR-3913 human-only | `src/cli.rs` `tc_3915_interview_human_only`, `tc_3913_no_skip_via_approve_plan` |
| FR-3917 manager-bot relay, steps (1)–(5) | `tests/headless_interview.rs` `tc_3919_board_intake_grill_end_to_end` |
| INT-3900 events | `tc_3914_intake_exit_8_is_interviewing`, `src/cli.rs` `tc_3917_runs_show_interview`, `tc_3919_board_intake_grill_end_to_end` (each `interview_requested` carries `round`) |
| NFR-3900 idle wait, cheap exempt paths | `src/graph/interview.rs` `tc_3918_wait_is_idle`, `src/app.rs` `tc_3918_exempt_paths_add_no_interview_work` |

## FR-3917 board path, steps (4)–(5)

`tc_3919_board_intake_grill_end_to_end` goes on after the owner's confirm with a
three-step plan (implement, implement, test) and a fake runner:

- `board run` before the owner approves Plan review is refused (exit 4); nothing runs.
- After the owner's TTY `board decide … approve --plan-hash H`, `board run` starts
  the approved plan and stops at the Spec review of `docs/specs/SPEC-demo-flow.md`
  (mirrored on the item as `pending`); no implement step has run.
- After the owner's TTY `spec-review approve`, the first implement step runs with
  `Follow the approved SPEC docs/specs/SPEC-demo-flow.md (sha256 <interview spec_hash>)`.
- That step edits the SPEC (an edit outside the review). The next implement start
  fails closed and re-opens the Spec review (round 2); neither the second
  implement step nor the test step runs.
- After the re-approval, the second implement step runs bound to the new hash,
  the test step runs, and `board run` exits 0.

Spec review is opened inside `board run`, after Plan review, as FR-3907 allows
("in sequence"); implement and test never start while either review is pending.

Product change found by this test: the released implement step's prompt was
built before the approved SPEC was re-bound, so it still named the old hash.
The spec review gate now binds the interview SPEC step on approval, before it
releases the held steps, and only when the SPEC still has the reviewed digest;
a SPEC edited after the review was requested stays unbound, so implement fails
closed and asks again (`tc_3909_approval_binds_reviewed_interview_spec`).

## Relayed answers and rounds

A relay must name the round the human was shown: CLI `--round N` and MCP `round`
are required (missing: exit 2 / `isError`), and a round that is not the waiting
one, answered already or not asked yet, is exit 4 / `isError`. The round comes
from `interview_requested` (notify payload, board event, `board show`,
`board pending`, `board wait --any`, MCP `board_wait`). Intake also reads a
child's `round` field when `interview_round` is absent. `docs/API.md` is updated.

## Commands

```text
cargo fmt
cargo clippy --all-targets --all-features -- -D warnings
cargo test --lib
cargo test --bin dmuxai
cargo test --test spec_index
cargo test --test headless_interview
python3 scripts/check-spec.py --all
bash scripts/check-spec.sh docs/specs/SPEC-grill-interview.md
```

All passed on Linux (2026-11-29). No live provider was used. The browser e2e
tests and the whole web suite were not run.

## Not run

- NFR-3900 bench against #301 (orchestration overhead within 10%): **not run**;
  no numbers are recorded. The evidence is the two `tc_3918` tests: the exempt
  paths send the same agent turns with the grill on as with it off and write no
  interview record, and a waiting interview reads its record at most once per
  poll interval and only after it changed.

## Residual risk

- The spec review of a board run opens when `board run` starts (after Plan
  review), not right after the doc write; the owner approves the two reviews in
  sequence.
- A SPEC edited while its review is pending and then approved is not bound; the
  run asks for another review instead of running against unreviewed text.

## Rollback

`[workflow] grill_interview = "off"` or `--no-grill` restores the previous path.
Records in `<state>/graph-interview/` and the new board fields are optional.
