# SPEC: Cursor sandbox check and workspace-boundary guard

Status: complete
Owner: dmuxai
Created: 2026-12-21
Baseline: `f8004de`
Related: [#486](https://github.com/donggrri/dmuxai/issues/486), INT-002, SPEC-cursor-windows-implement-guard, SPEC-headless-read-only-write-guard, SPEC-runner-status
IDs: FR/UX/INT/NFR/BR/TC-5040..5059

## 1. Decision summary

A headless Cursor write turn can still delete or remount paths outside the workspace even when DmuxAI passes `--sandbox enabled`. DmuxAI will check whether this host can enforce the Cursor sandbox, warn at write-run start when it cannot, and show that status on `runners` and `status`. Write turns keep `--workspace` as the allowed write root. When a runner event shows a destructive command aimed outside the workspace (`rm` of an outside path, `mount`, `umount`), the turn fails with a policy error. Spec, implement, and test node prompts carry a default rule: do not delete or modify anything outside this workspace; on disk-full or link errors, stop and report.

## 2. Scope

### In scope

- Host capability check for Cursor sandbox enforcement on Linux and macOS, cached for the process.
- Warning at write-capable run start when the Cursor runner is selected or requested and the sandbox is not enforced.
- Sandbox status and warning on `dmuxai runners`, `dmuxai runners status`, and `dmuxai status`.
- Cursor write-turn argv still includes `--force --sandbox enabled --trust --workspace <cwd>`.
- Detection of destructive out-of-workspace commands in Cursor stream events and ACP permission requests; the turn fails with `error_kind: policy`.
- Default workspace-boundary rule on spec, implement, draft, and test node prompts, including the spec-first lite directive.

### Out of scope / non-goals

- Repairing or installing Cursor's Landlock, Seatbelt, or AppArmor sandbox.
- Blocking every possible out-of-workspace write; the command guard covers destructive `rm`/`mount`/`umount` patterns from issue #486.
- Custom-runner write boundaries (#267).
- New MCP tools, `.cursor/mcp.json`, or GitHub workflow edits.
- Changing read-only Cursor argv (`--mode ask`).
- Reverting files the agent already deleted outside the workspace.

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| OQ-5040 | Cursor CLI sandbox on Linux needs kernel 6.2+ and Landlock; macOS uses Seatbelt (`sandbox-exec`). A host that lacks those cannot enforce `--sandbox enabled`. | dmuxai | Spec approval |
| OQ-5041 | Tests override the probe with `DMUXAI_CURSOR_SANDBOX=enforced\|degraded\|unsupported\|unverified` so they do not depend on the live host. | dmuxai | Spec approval |

No implementation starts while a Must requirement depends on an unanswered question.

## 3. Terms and state model

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| Cursor sandbox status | One of `enforced`, `degraded`, `unsupported`, `unverified` for this host. | Runner auth or install state |
| Enforced | The host has the OS facilities Cursor uses for `--sandbox enabled` (Linux: kernel ≥ 6.2 and Landlock; macOS: `sandbox-exec`). | Proof that a live Cursor process actually confined a command |
| Degraded | Some required facility is missing or disabled (for example Landlock absent, or unprivileged user namespaces explicitly off). | Unsupported OS |
| Unsupported | The OS cannot run the Cursor sandbox DmuxAI requests (kernel too old, or not Linux/macOS). | A failed Cursor turn |
| Unverified | DmuxAI could not read the host facts needed for the check. | Enforced |
| Workspace | Canonical run directory (`-C` / cwd), including a fan-out leg worktree when that is the turn cwd. | Sibling worktrees, `/tmp`, other repositories |
| Destructive out-of-workspace command | A shell command whose `rm` target resolves outside the workspace, or whose command word is `mount` or `umount`. | `rm` of a path inside the workspace |
| Boundary rule | The default node-prompt sentence that forbids deletes and edits outside the workspace and tells the agent to stop on disk-full or link errors. | Spec-dir write limits for spec nodes |

Sandbox status is computed once per process unless `DMUXAI_CURSOR_SANDBOX` is set. Write-run start reads the cached value.

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| FR-5040 | Must | Given a write-capable run whose selected or requested runner is Cursor | DmuxAI evaluates Cursor sandbox status for this host before the first write turn (cached afterwards). Status is `enforced`, `degraded`, `unsupported`, or `unverified`. | Read-only runs still expose status on `runners`/`status` and do not start a write turn. | TC-5040, TC-5041 |
| FR-5041 | Must | Given FR-5040 and status is not `enforced` | Run start emits a warning that names Cursor sandbox, the status, and that out-of-workspace writes may not be blocked. Headless CLI prints it on stderr as `warning: …`. The headless transcript includes the same warning as a system message. | Status `enforced` emits no such warning. The run still starts; the warning does not by itself fail the run. | TC-5041, TC-5042 |
| FR-5042 | Must | Given `dmuxai runners`, `dmuxai runners status`, or `dmuxai status` | Cursor rows include sandbox status. When status is not `enforced`, the same surfaces include the warning text (`runners` / `runners status` JSON and human output; `status` `warnings` array). | Non-Cursor runners omit sandbox fields. Probe/auth fields stay as SPEC-runner-status. | TC-5043 |
| INT-5043 | Must | Given a Cursor write turn | Argv still contains `--force`, `--sandbox enabled`, `--trust`, and `--workspace` set to the turn cwd (allowed write root). | Read-only turns keep `--mode ask` and do not add `--force`. | TC-5044 |
| FR-5044 | Must | Given a write turn whose Cursor stream or ACP permission request contains a destructive out-of-workspace command | DmuxAI stops the turn and reports a policy error that names the blocked command. Headless `error_kind` is `policy`. | `rm` whose targets all resolve inside the workspace is allowed. A `tool_call` with no command text is ignored. ACP denies the permission instead of allowing it. | TC-5045, TC-5046, TC-5047 |
| FR-5045 | Must | Given a spec, implement, draft, or test graph node prompt, or the spec-first lite directive | The prompt contains the boundary rule: never delete or modify anything outside this workspace/worktree; on disk-full or link errors, stop and report; do not clean up outside the workspace. | Research, plan, review, and other non-write roles do not receive this rule from this change. | TC-5048 |
| NFR-5046 | Must | This change | No new MCP tools. Deterministic tests do not require Cursor credentials or a live provider. | Live Cursor sandbox smoke stays optional and is not claimed as passing. | TC-5040, TC-5045 |

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-5040 | FR-5040, NFR-5046 | unit | Probe inputs: Linux kernel 6.12 with Landlock; kernel 6.1; Landlock missing; unreadable kernel; macOS with and without `sandbox-exec`; `DMUXAI_CURSOR_SANDBOX` override | Call the sandbox probe | Status matches the table in §3; override wins; a second call returns the cached host result when no override is set | `src/cursor_sandbox.rs` `tc_5040_cursor_sandbox_probe_classifies_host` |
| TC-5041 | FR-5040, FR-5041 | unit | Override `unsupported` and `enforced` | Build the run-start warning for a Cursor write run | `unsupported` yields a warning naming Cursor sandbox and `unsupported`; `enforced` yields none | `src/cursor_sandbox.rs` `tc_5041_write_run_warning_only_when_not_enforced` |
| TC-5042 | FR-5041 | unit (app) | App harness, Cursor selected, override `unsupported`, write-capable `run_headless` | Start the run | A system message contains the sandbox warning; with override `enforced` that message is absent | `src/app.rs` `tc_5042_headless_cursor_write_run_warns_when_sandbox_unenforced` |
| TC-5043 | FR-5042 | unit + CLI | Override `degraded`; workspace with default runners | `runners_json`, `status_json`, `collect_status` for cursor; CLI `runners --json`, `runners status --json`, `status --json` | Cursor entries show `sandbox: degraded` and the warning; `status.warnings` contains the warning; agy/codex omit sandbox fields | `src/agent_api.rs` `tc_5043_runners_and_status_surface_cursor_sandbox`; `tests/agent_api_cli.rs` `tc_5043_cli_runners_and_status_show_cursor_sandbox` |
| TC-5044 | INT-5043 | unit | Build Cursor argv for Agent and ReadOnly | Inspect args | Write turn has `--force --sandbox enabled --trust --workspace <cwd>`; read-only has `--mode ask` and no `--force` | `src/agent/cursor.rs` `tc_5044_cursor_write_turn_keeps_sandbox_and_workspace` |
| TC-5045 | FR-5044, NFR-5046 | unit | Workspace `/tmp/ws`; commands `rm -rf /tmp/other/target`, `rm -rf ../sibling/target`, `mount --bind /tmp/x /tmp/ws/target`, `rm -rf target`, `ls` | Classify each command | First three are blocked; in-workspace `rm -rf target` and `ls` are allowed | `src/workspace_guard.rs` `tc_5045_destructive_outside_commands_are_blocked` |
| TC-5046 | FR-5044 | unit | Cursor NDJSON `tool_call` whose command is `rm -rf /outside/target` | Feed the event through the stream guard | Guard returns a policy error naming the command | `src/agent/cursor.rs` `tc_5046_cursor_stream_blocks_outside_rm` |
| TC-5047 | FR-5044 | unit | ACP permission params with a shell command `rm -rf /outside/target` and workspace `/tmp/ws` | `choose_permission_option` | Deny/cancel; an in-workspace `rm -rf target` is not denied by this rule | `src/agent/acp/permissions.rs` `tc_5047_acp_denies_outside_destructive_command` |
| TC-5048 | FR-5045 | unit | Plan with spec, implement, and test nodes; lite directive | Build node prompts | Spec, implement, and test prompts and the lite directive contain the boundary rule; a research prompt does not | `src/graph/executor.rs` `tc_5048_spec_impl_test_prompts_include_workspace_boundary` |

Required coverage:

- Happy path: enforced sandbox, in-workspace `rm`, prompts include the rule.
- Boundary: relative `..` escape, `/tmp` outside the workspace, missing command text.
- Failure: unenforced sandbox warning; blocked `rm`/`mount`.
- Isolation: sibling worktree paths are outside the current workspace.

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| Persistence | No schema change. Sandbox status is process-local. | Revert code and docs together. | TC-5040 |
| Provider protocol | Cursor write argv unchanged except the existing workspace/sandbox flags. Stream monitoring may end a turn early with a policy error. | Removing the guard restores prior continue-on-event behavior. | TC-5044, TC-5046 |
| Security / permissions | Write turns keep `--sandbox enabled` and `--workspace`. Unenforced sandbox warns; it does not fall back to dropping `--sandbox`. Destructive outside commands fail closed. | Do not add `--sandbox disabled` or drop `--workspace`. | TC-5041, TC-5044, TC-5045 |
| Platform | Linux and macOS host checks as in §3. Other OS: `unsupported`. | Tests inject `DMUXAI_CURSOR_SANDBOX`. | TC-5040 |

## 7. Implementation plan

See [PLAN-cursor-sandbox-workspace-guard.md](../plans/PLAN-cursor-sandbox-workspace-guard.md) and [TASKS-cursor-sandbox-workspace-guard.md](../tasks/TASKS-cursor-sandbox-workspace-guard.md).

| Order | Change | Files / modules | Requirement IDs | Verification |
| --- | --- | --- | --- | --- |
| 1 | Host sandbox probe, cache, warning text | `src/cursor_sandbox.rs` | FR-5040, FR-5041 | TC-5040, TC-5041 |
| 2 | Destructive command classifier | `src/workspace_guard.rs` | FR-5044 | TC-5045 |
| 3 | Cursor argv, stream abort, ACP deny | `src/agent/cursor.rs`, `src/agent/acp/permissions.rs` | INT-5043, FR-5044 | TC-5044, TC-5046, TC-5047 |
| 4 | Run-start warning; runners/status surfaces | `src/app.rs`, `src/cli.rs`, `src/agent_api.rs`, `src/runner_status.rs` | FR-5041, FR-5042 | TC-5042, TC-5043 |
| 5 | Boundary rule on node prompts | `src/graph/executor.rs`, `src/graph/spec_first.rs` | FR-5045 | TC-5048 |

## 8. Review and test exit criteria

- [x] All Must requirements map to passing evidence.
- [x] The diff has been reviewed against scope and non-goals.
- [x] `python3 scripts/check-spec.py --all` and `python3 scripts/check-tc-links.py` pass.
- [x] Named `cargo test --locked` cases, `cargo fmt --check` pass.
- [x] Live Cursor sandbox smoke is recorded as skipped.
- [x] `../reviews/REVIEW-cursor-sandbox-workspace-guard.md` records commands, result, residual risk, and rollback notes.
