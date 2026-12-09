# SPEC: Skip replan when a new plan cannot fix the failure

Status: Implemented
Owner: dmuxai
Created: 2026-12-09
Baseline: `origin/main`
Related: #483, [SPEC-plan-gate](SPEC-plan-gate.md) FR-956, [SPEC-spec-first-workflow](SPEC-spec-first-workflow.md) FR-3508, [SPEC-typed-errors](SPEC-typed-errors.md) FR-3882, [SPEC-runner-auth-error-kind](SPEC-runner-auth-error-kind.md) FR-2282

## Problem

After a graph node fails its last retry, a multi-step run always starts a failure replan. `GraphRunSession::on_node_finished` (`src/graph/executor.rs`) retries while `attempt + 1 < max_retries`, then returns `GraphAction::Failed`. `App::intercept_graph_node_finished` (`src/app.rs`) stores that node id and the original error, then `enqueue_replan_trigger(ReplanTrigger::Failure)` sends a replanner turn and prints `Replan requested:`. A rejected replan ends in `finish_held_graph_failure`, which already builds `graph node <id> failed: <original error>` and, for a multi-step run, `Graph failed: …`.

That replan cannot help in three observed cases, and the same cause is printed again:

1. Runner missing. `dmuxai run "say hi in one word" --agent opencode-glm --json` with `opencode` off `PATH` prints the node error (`runner_not_installed`, `opencode not found on PATH`), then `Replan requested: graph node spec-1 failed`, then `Replan rev 1 rejected: … opencode not found on PATH …`, then `Graph failed: …`. The replanner uses the same runner and fails again.
2. Spec gate. After `spec step changed files outside docs/specs: …` or `spec step did not write a spec under docs/specs`, a full replanner turn runs. A new plan cannot undo those files. The messages come from `check_spec_gate_with_refs` in `src/graph/spec_first.rs` and are applied in `apply_spec_first_node_gates` before the failure replan.
3. A fake runner that writes no spec still gets a replan, rejected as `step replan: replan JSON has no keep:true or steps array`.

## Decisions

1. Classify only the automatic failure replan (FR-956 trigger (a)), at the attempt that produced the error, before another retry is scheduled and before `enqueue_replan_trigger`. An unrecoverable failure does not consume remaining `max_retries` and does not start a replan. The same pattern already used for a read-only workspace write (force the attempt to the last one, then take the terminal branch) is the intended reuse. No new flag, setting, MCP change, or GitHub Actions change.
2. Unrecoverable means a new plan cannot fix it:
   - `AgentErrorKind::RunnerNotInstalled` (`runner_not_installed`).
   - `AgentErrorKind::Auth` (`auth`), the existing login kind. Do not invent a new kind.
   - Runner or model denied by policy, matched on `AgentErrorKind::Policy` plus an existing allow-list phrase: `runner is not allowed`, `is not allowed by graph.allowed_runners`, or `model … is not allowed`. Other `policy` errors (sandbox, read-only write) stay on the retry/replan path.
   - Spec-gate text, which has no agent kind: `spec step did not write a spec under <spec_dir>` and `spec step changed files outside <spec_dir>:`.
3. A test-command failure is not unrecoverable. `run_test_command` reports a spawn error as `test_command failed (exit 127)`, the same string as a command that exits 127, so a missing or non-executable `test_command` is not distinguishable without a new error variant. Timeouts and non-zero exits stay ordinary failures. This change adds no test-gate error string.
4. Plan validation already rejects a disallowed runner (`runner is not allowed` in `check_runner`) and a disallowed model (`validate_model_for_runner`) before a node starts, and FR-957 applies the same checks to a replan revision. A live node therefore does not fail for that reason after preflight. FR-4903 still tests the classifier so a failure that does carry those phrases does not replan.
5. This narrows FR-956(a) and the FR-3508 sentence that sends a spec-gate failure down the normal retry/replan path. It does not change FR-956(b) or (c): a successful node's `DMUXAI_REPLAN:` marker, `/graph replan`, and the dashboard Replan button still replan. An unrecoverable failure wins over a marker on that same failed output. Cancel (FR-1416) and single-node runs (FR-977: no `Graph failed` line) stay as they are. A rejected ordinary replan must keep naming the original node error via `finish_held_graph_failure` (`graph_failure_replan_error`).
6. The implementation change also adds one Unreleased Fixed line to `CHANGELOG.md`, in the existing style: `Graph runs no longer start a replan for failures a new plan cannot fix (runner not installed, runner not allowed, spec gate violations) (#483).`

## Scope

### In scope

- No replanner turn and no `Replan requested` line for the unrecoverable cases above.
- The graph fails on that attempt. Final `error` text is `Graph failed: graph node <id> failed: <original error>` (multi-step). Headless `error_kind` stays the original kind (`runner_not_installed`, `auth`) and is not replaced by a replan failure.
- The cause is the node error line plus that `Graph failed` line. It is not repeated in a replan request or a replan rejection.
- Ordinary failures still retry up to `max_retries`, then replan, exactly as today.
- A pure classifier and the tests below. App tests sit next to `tc_973_replan_only_on_trigger` in `src/app.rs`.

### Out of scope / non-goals

- New configuration, CLI flags, MCP, or GitHub Actions.
- Treating every `policy` error, every test failure, `model_unavailable`, timeout, idle, stall, or `process_exit` as unrecoverable.
- Changing user or dashboard replan, replan budgets, or single-node `Graph failed` suppression.
- A new test-command error kind so a missing binary can be told apart from exit 127.

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| FR-4900 | Must | A multi-step node attempt fails with `AgentErrorKind::RunnerNotInstalled` | No replan turn is sent, `replans_used` stays unchanged, and no system line contains `Replan requested`. The run phase is `failed` on that attempt (remaining `max_retries` are not used). The final error is `Graph failed: graph node <id> failed: <original message>` and headless `error_kind` stays `runner_not_installed` | The node error line is printed once; the cause is not printed again as a replan rejection | TC-4900 |
| FR-4901 | Must | A spec step (or lite write step) fails the spec gate with `spec step did not write a spec under <spec_dir>` or `spec step changed files outside <spec_dir>:` | No replan turn and no `Replan requested` line. The graph fails at once and the final `Graph failed:` line contains that gate sentence | A spec-gate skip (`spec gate skipped (not a git workspace)`) and `spec unchanged` stay successes. Files outside `spec_dir` are not reverted | TC-4901 |
| FR-4902 | Must | A multi-step node fails for an ordinary reason (provider error, timeout, or `test_command failed` / timeout), or a successful node ends with `DMUXAI_REPLAN:`, or the user runs `/graph replan` or dashboard Replan | Behavior is unchanged: ordinary failures retry until `max_retries`, then one failure replan (`Replan requested`, `replans_used` increments). Marker and user replans still send a replan turn | When that failure replan is rejected, the final `Graph failed:` line still contains the original node error (`graph node <id> failed: <original>`), not only the rejection text such as `replan JSON has no keep:true or steps array` | TC-4902 |
| FR-4903 | Must | The failure classifier sees an agent kind and message | It reports unrecoverable for `runner_not_installed`, `auth`, spec-gate sentences in FR-4901, and `policy` whose message contains `runner is not allowed`, `is not allowed by graph.allowed_runners`, or `model … is not allowed`. Those results do not enqueue a failure replan | `policy` with any other message, `provider`, `timeout`, and `test_command failed (exit N)` (including 127) stay recoverable. A disallowed runner or model never reaches a running node after plan preflight (FR-939, FR-957); the classifier test is the evidence for that phrase | TC-4903 |

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-4900 | FR-4900 | integration | Plan-gate app harness, multi-step plan, `graph_max_retries` greater than 1, as in `tc_973_replan_only_on_trigger` | The running node fails with `AgentError::runner_not_installed` whose message contains `opencode not found on PATH` | `replan_requests` is empty, no system line contains `Replan requested`, the node is not started again, phase is `failed`, a system line is `Graph failed: graph node <id> failed:` plus that message, and the recorded kind is `runner_not_installed` | `src/app.rs` `tc_4900_runner_not_installed_skips_replan` |
| TC-4901 | FR-4901 | integration | Same harness, spec-first on, a `spec` node in a git workspace | The node text succeeds but writes no file under `docs/specs`, and a second case changes a file outside `docs/specs` | No replan turn. `Graph failed:` contains `spec step did not write a spec under docs/specs` or `spec step changed files outside docs/specs:` | `src/app.rs` `tc_4901_spec_gate_failure_skips_replan` |
| TC-4902 | FR-4902 | integration | Same harness as `tc_973_replan_only_on_trigger` | A node fails with `AgentError::provider`; separately, a replan response has no `keep:true` or `steps` | Provider failure still retries when attempts remain, then sends a `replan-<n>` turn. After rejection, `Graph failed:` still contains the original provider message | `src/app.rs` `tc_4902_ordinary_node_failure_still_retries_and_replans` |
| TC-4903 | FR-4903 | unit | Classifier inputs: kinds `runner_not_installed`, `auth`, `policy`, `provider`, `timeout`; spec-gate sentences; `runner is not allowed`; `model x is not allowed for agy`; `test_command failed (exit 127)` | Call the classifier | The first group and the allow-list phrases are unrecoverable. Generic `policy`, provider, timeout, and exit 127 are recoverable | `src/graph/replan.rs` `tc_4903_unrecoverable_failure_classifier` |

No current test asserts `Replan requested` or a replan turn for `runner_not_installed` or a spec-gate failure. `tc_973_replan_only_on_trigger` uses a provider error and must stay green (FR-4902).
