# REVIEW: Spec-first test gate process-group cleanup

Status: complete
Reviewer: dmuxai
Date: 2026-12-21
Spec: [SPEC-test-gate-process-group.md](../specs/SPEC-test-gate-process-group.md)
Issue: #465

## Scope compliance

- FR-5040: timeout cleanup always SIGKILLs the process group after the 200 ms grace, even if the leader already exited. TC-5040 failed on the old code after ~60 s and now returns in about 1.2 s with exit 124.
- FR-5041: normal leader exit also cleans leftover process-group members. TC-5041 failed on the old code after ~60 s and now returns immediately with exit 0; the background pid is gone.
- FR-5042: `finish_output_tail` waits at most 1 s for reader threads and then returns the collected tail.
- FR-5043: a wait error keeps a non-empty collected tail. Covered by TC-5043. A live `try_wait` error is not injected; the helper is the evidence.
- NFR-5040: timeout and heartbeat deadlines use saturating addition. TC-5044 calls `deadline_after` with `Duration::MAX`.
- FR-5044: `drain_pipe` already stopped on non-interrupt read errors. TC-5045 locks that behavior.
- Non-goals held: no MCP tools, no `.cursor/mcp.json`, no GitHub Actions edits, no board-runner kill helper change.

## Residual risk

- The 1 s join bound can drop late pipe bytes if a reader is still blocked after SIGKILL. SIGKILL of the group is expected to close the pipes first.
- A `test_command` that backgrounds a process and exits now has that leftover process killed with the group. That is required so pipe collection cannot stall.
- Unix-only process-group tests. Non-Unix still uses `child.kill()` plus the bounded join.

## Commands and results

| Command | Result |
| --- | --- |
| `bash scripts/check-spec.sh docs/specs/SPEC-test-gate-process-group.md` | PASS |
| `bash scripts/check-spec.sh docs/specs/SPEC-spec-first-workflow.md` | PASS |
| `python3 scripts/check-spec.py --all` | 149 specs, 149 pass, 0 fail |
| `python3 scripts/check-tc-links.py` | 1734 defined, 0 orphan, 0 undefined-test, 0 stale |
| `python3 scripts/check-tc-links.py --base origin/main` | ratchet vs origin/main: 0 changed TCs checked |
| `cargo fmt --check` | pass |
| `cargo clippy --locked --all-targets --all-features -- -D warnings` (stable 1.100.1) | pass |
| `cargo test --locked --lib graph::spec_first` | 16 passed, including TC-5040..TC-5045, TC-3509, TC-3518 |
| `cargo test --locked --all-targets --no-fail-fast` | lib 1171 passed. `--bin dmuxai` failed 8 pre-existing TUI/slash tests because this VM mounts the workspace under `/agent`, so `/agent ...` is treated as a path. Those files are unchanged. |
| `cargo test --locked --test spec_index` | 20 passed |
| Live provider smoke | skipped: this change does not launch a provider |

Before the fix, TC-5040 and TC-5041 each ran until the 60 s `sleep` ended (`timeout path hung or ran too long: 60.003163112s`, `normal-exit path hung or ran too long: 60.002795178s`).

## Rollback

Revert `src/graph/spec_first.rs` and the new docs. No persistence or provider protocol rollback.
