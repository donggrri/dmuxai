# PLAN: Spec-first test gate process-group cleanup

Status: implemented
Spec: [SPEC-test-gate-process-group.md](../specs/SPEC-test-gate-process-group.md)
Issue: #465

## Smallest change

Only `src/graph/spec_first.rs` process wait, kill, and pipe-drain helpers. Keep `run_test_command` signatures, `TestGate` fields, timeout strings, and FR-3517 tail size.

## Order

1. Write the spec, this plan, and the task list. Run the spec gate.
2. Add TC-5040..TC-5045. Confirm TC-5040 and TC-5041 fail or hang on current `main` behavior.
3. After the 200 ms SIGTERM grace, always `killpg(pgid, SIGKILL)`. Ignore `ESRCH`.
4. On normal leader exit, clean remaining process-group members the same way.
5. Bound `finish_output_tail` reader joins at 1 s and return the collected tail.
6. Keep the collected tail on `try_wait` error. Saturate timeout and heartbeat deadlines. Stop `drain_pipe` on non-interrupt read errors (already the case; lock it with TC-5045).
7. Review, run gates, update CHANGELOG.

## Risks

- A 1 s join bound can drop late pipe bytes if a reader is still blocked. SIGKILL of the group should close the pipes first; the bound is a last resort.
- Killing leftover descendants on a successful `test_command` changes commands that background a process and exit. The gate already owns that process group; leaving those children running is what stalls join today.
- TC-5040/TC-5041 are Unix-only, matching `killpg`.

## Rollback

Revert `src/graph/spec_first.rs` and the new docs. No persistence or provider protocol rollback.
