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
| FR-3907, FR-3908 both gates, hash binding | `tc_3908_both_gates_before_execute`, `tc_3909_execution_bound_to_hashes` |
| FR-3909 TUI panel | `tc_3910_tui_interview_panel` |
| FR-3910 dashboard | `src/web/server.rs` `tc_3911_dashboard_human_only_answers` |
| FR-3911 headless exit 8 | `tests/headless_interview.rs` `tc_3912_exit_8_then_exit_7`, `tc_3913_no_skip_via_approve_plan` |
| FR-3912 board intake | `tc_3914_intake_exit_8_is_interviewing` |
| FR-3913 human-only | `src/cli.rs` `tc_3915_interview_human_only`, `tc_3913_no_skip_via_approve_plan` |
| FR-3917 manager-bot relay | `tests/headless_interview.rs` `tc_3919_board_intake_grill_end_to_end` |
| INT-3900 events | `tc_3914_intake_exit_8_is_interviewing`, `src/cli.rs` `tc_3917_runs_show_interview` |
| NFR-3900 idle wait | `src/graph/interview.rs` `tc_3918_wait_is_idle` |

## Commands

```text
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --lib
cargo test --bin dmuxai
cargo test --test spec_index
cargo test --test headless_interview
python3 scripts/check-spec.py --all
```

All passed on Linux (2026-11-29). No live provider and no browser e2e tests were run.

## Residual risk

- FR-3917 steps (4)–(5) (owner approves Plan review and Spec review, then `board run` implements) are not part of `tc_3919_board_intake_grill_end_to_end`; the test stops after the owner confirms, the plan is attached and docs are linked, and checks that nothing ran. The gates themselves are covered by `tc_3908` and `tc_3909` on the TUI path.
- A relay without `--round` is accepted for whichever round is waiting; only relays that pass `--round` / MCP `round` detect a stale round (exit 4).
- NFR-3900 is covered by the idle-wait unit test only; the bench against #301 was not run.
- Spec Status stays `draft` until the steps above are covered or accepted.
