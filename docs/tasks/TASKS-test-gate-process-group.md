# TASKS: Spec-first test gate process-group cleanup

Spec: [SPEC-test-gate-process-group.md](../specs/SPEC-test-gate-process-group.md)
Plan: [PLAN-test-gate-process-group.md](../plans/PLAN-test-gate-process-group.md)

## Part A (Code)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Add timeout and normal-exit descendant regression tests | FR-5040, FR-5041, FR-5042 | `cargo test --locked --lib tc_5040_timeout_kills_sigterm_ignoring_descendant tc_5041_normal_exit_cleans_pipe_holding_descendant` |
| [x] | Always SIGKILL the process group after grace; clean leftover descendants on normal exit | FR-5040, FR-5041 | same as above |
| [x] | Bound output-tail reader joins at 1 s | FR-5042 | same as above |
| [x] | Keep collected tail on wait error; saturate timeout deadline; stop drain on read error | FR-5043, NFR-5040, FR-5044 | `cargo test --locked --lib tc_5043_wait_error_keeps_collected_tail tc_5044_timeout_deadline_saturates tc_5045_drain_pipe_stops_on_read_error` |
| [x] | Keep existing timeout, drain, and heartbeat coverage green | FR-3509, FR-3517 | `cargo test --locked --lib tc_3509_test_command_gate tc_3518_test_command_drains_large_output_and_emits_heartbeats` |

## Part B (Docs)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Spec, plan, tasks, review, CHANGELOG | FR-5040..FR-5044, NFR-5040 | `python3 scripts/check-spec.py --all` and `python3 scripts/check-tc-links.py` |
