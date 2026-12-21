# SPEC: Spec-first test gate process-group cleanup

Status: implemented
Owner: dmuxai
Created: 2026-12-21
Baseline: `f8004de`
Related: #465, [SPEC-spec-first-workflow](SPEC-spec-first-workflow.md) FR-3509 FR-3517, #378
IDs: FR/NFR/TC-5040..5049

## 1. Decision summary

The spec-first `test_command` gate can hang forever after a timeout or a normal leader exit when a descendant ignores SIGTERM and keeps stdout or stderr open. After the SIGTERM grace window, dmuxai always SIGKILLs the command's process group, including leftover descendants after a normal exit. Collecting the output tail is bounded, so a stuck pipe cannot stall the gate. The recorded timeout, exit, and tail contracts of FR-3509 and FR-3517 stay the same.

## 2. Scope

### In scope

- Timeout and wait-error cleanup of the `test_command` process group.
- Normal-exit cleanup when background descendants still hold the pipes.
- A bounded wait for stdout/stderr collection after the command ends.
- Preserving a collected output tail when waiting on the child fails.
- Saturating the timeout deadline so a huge `test_timeout_secs` cannot panic.
- Ending pipe drain on a non-interrupt read error.

### Out of scope / non-goals

- Changing `test_timeout_secs`, heartbeat interval, tail size, masking, or the `test_command failed` / `timed out` strings.
- New MCP tools, CLI flags, GitHub Actions, or `.cursor/mcp.json`.
- Changing board-runner or provider process-group kill helpers.
- Windows process-group semantics. The hang and the Unix `killpg` path are Linux/Unix.

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| OQ-5040 | SIGTERM grace stays 200 ms. Output-tail collection after cleanup is bounded at 1 s. | dmuxai | Answered by #465: a short bound is enough; exact values are implementation constants as long as the gate returns promptly. |

No Must requirement depends on an unanswered question.

## 3. Terms and state model

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| leader | The `sh -c` process started for `test_command` | A background descendant in the same process group |
| process group | The Unix group created with `process_group(0)` for that command | The dmuxai process itself |
| grace window | The 200 ms wait after SIGTERM before SIGKILL | `test_timeout_secs` |
| output-tail bound | The 1 s wait for pipe readers after the command ends | The command timeout |

The gate still ends in one of: exit 0, non-zero exit, timeout (exit 124), spawn failure (exit 127), or wait failure (exit 1).

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| FR-5040 | Must | Given `test_command` is still running at `test_timeout_secs`, and a descendant in its process group ignores SIGTERM and holds stdout or stderr | Then the gate returns with exit 124 and `test_command timed out after Ns` within 3 seconds after the timeout, including the 200 ms grace. After the grace window the whole process group is SIGKILLed even if the leader already exited during grace | A descendant that ignores SIGTERM cannot keep the gate blocked. Collected output tail is still recorded | TC-5040 |
| FR-5041 | Must | Given the leader exits on its own (zero or non-zero) while a background descendant still holds stdout or stderr | Then the gate returns with that leader exit within 3 seconds of the leader exit. Remaining members of the process group are cleaned up so they cannot stall pipe collection | The leader's exit code is preserved. A leftover `sleep` descendant is not left running | TC-5041 |
| FR-5042 | Must | Given the command has ended or been killed | Then stdout/stderr collection waits at most 1 second for the reader threads. If that bound expires, the gate still returns the output tail collected so far | Reader join cannot hang the gate after timeout, wait error, or normal exit | TC-5040, TC-5041 |
| FR-5043 | Must | Given waiting on the child returns an error after some output was collected | Then `test_gate.output_tail` keeps that collected tail (masked and capped as FR-3517). The step still fails with `test_command failed (exit 1)` | If no output was collected, the tail may be the wait-error text | TC-5043 |
| NFR-5040 | Must | Given `run_test_command` is called with a timeout that cannot be added to the start instant | Then the call does not panic. The command still runs and the gate still returns | Heartbeat scheduling also uses saturating time addition | TC-5044 |
| FR-5044 | Must | Given a stdout or stderr drain hits a read error other than `Interrupted` | Then that drain stops. The gate still finishes and records whatever tail was collected | `Interrupted` is retried. EOF still ends the drain | TC-5045 |

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-5040 | FR-5040, FR-5042 | unit | Temp workspace. Unix `test_command` prints a marker, starts `(trap '' TERM; sleep 60)` in the background, and `wait`s. Timeout 1 s | `run_test_command` | Returns in under 4 s. Exit 124. Error contains `timed out`. Tail contains the marker. The background sleep is gone | `src/graph/spec_first.rs` `tc_5040_timeout_kills_sigterm_ignoring_descendant` |
| TC-5041 | FR-5041, FR-5042 | unit | Temp workspace. Unix `test_command` prints a marker, starts the same SIGTERM-ignoring background sleep, writes its pid, and exits 0 without waiting. Timeout 5 s | `run_test_command` | Returns in under 3 s. Exit 0. Tail contains the marker. The background pid is gone | `src/graph/spec_first.rs` `tc_5041_normal_exit_cleans_pipe_holding_descendant` |
| TC-5043 | FR-5043 | unit | Collected tail `kept-tail` and wait error `wait failed` | Choose the recorded tail | Result is `kept-tail`. Empty collected tail yields the error text | `src/graph/spec_first.rs` `tc_5043_wait_error_keeps_collected_tail` |
| TC-5044 | NFR-5040 | unit | Start instant and `Duration::MAX` | Compute the timeout deadline | No panic. Deadline is not before start | `src/graph/spec_first.rs` `tc_5044_timeout_deadline_saturates` |
| TC-5045 | FR-5044 | unit | Reader that returns `Interrupted`, then data, then a non-interrupt error | Drain into a rolling tail | Drain returns. Tail contains the data bytes | `src/graph/spec_first.rs` `tc_5045_drain_pipe_stops_on_read_error` |

Existing TC-3509 and TC-3518 stay green: ordinary timeout, non-zero exit, large output, and heartbeats are unchanged.

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| Persistence | No schema change. `test_gate` fields stay `source`, `command`, `exit`, `duration_ms`, `output_tail` | Older runs remain readable | TC-3509 |
| Provider protocol | No change | — | — |
| Security / permissions | SIGKILL stays inside the command's process group created for `test_command` | Does not signal dmuxai or unrelated groups | TC-5040, TC-5041 |
| Platform | Unix `killpg` after grace. Non-Unix keeps `child.kill()` plus the bounded tail wait | Linux is the supported gate platform | TC-5040 |

## 7. Implementation plan

See [PLAN-test-gate-process-group.md](../plans/PLAN-test-gate-process-group.md) and [TASKS-test-gate-process-group.md](../tasks/TASKS-test-gate-process-group.md).

| Order | Change | Files / modules | Requirement IDs | Verification |
| --- | --- | --- | --- | --- |
| 1 | Spec, plan, tasks | `docs/` | FR-5040..FR-5044, NFR-5040 | `bash scripts/check-spec.sh docs/specs/SPEC-test-gate-process-group.md` |
| 2 | Regression tests | `src/graph/spec_first.rs` | TC-5040..TC-5045 | `cargo test --locked --lib tc_504` |
| 3 | Process-group SIGKILL, bounded join, tail/deadline/drain hardening | `src/graph/spec_first.rs` | FR-5040..FR-5044, NFR-5040 | same tests plus TC-3509, TC-3518 |
| 4 | Review and gates | `docs/reviews/REVIEW-test-gate-process-group.md` | all | spec, TC links, fmt, clippy, tests |

## 8. Review and test exit criteria

- [x] All Must requirements map to passing evidence.
- [x] The diff has been reviewed against scope and non-goals.
- [x] Required Rust checks pass: format, affected tests, and clippy.
- [x] External-provider smoke tests are skipped: this change does not launch a provider.
- [x] `../reviews/REVIEW-test-gate-process-group.md` records commands, result, residual risk, and rollback notes.
