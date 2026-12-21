# SPEC: Cursor sandbox check and workspace-boundary guard

Status: complete
Owner: dmuxai
Created: 2026-12-21
Baseline: `f8004de`
Related: [#486](https://github.com/donggrri/dmuxai/issues/486), INT-002, SPEC-cursor-windows-implement-guard, SPEC-headless-read-only-write-guard, SPEC-runner-status
IDs: FR/UX/INT/NFR/BR/TC-5050..5069

## 1. Decision summary

A headless Cursor write turn can still delete or remount paths outside the workspace even when DmuxAI passes `--sandbox enabled`. DmuxAI reports Cursor sandbox status for this host, warns at write-run start unless enforcement is actually verified, and shows that status on `runners` and `status`. Static kernel, Landlock, user-namespace, or `sandbox-exec` checks never classify the sandbox as `enforced`. Write turns keep `--workspace` as the allowed write root. When a runner event shows a destructive command aimed outside the workspace, including wrapped, piped, substituted, `cd`-shifted, `xargs`, or symlink-escaped forms, the turn fails with a policy error. Spec, implement, and test node prompts carry a default rule: do not delete or modify anything outside this workspace; on disk-full or link errors, stop and report.

## 2. Scope

### In scope

- Host capability check for Cursor sandbox enforcement on Linux and macOS, cached for the process. Static heuristics may report `unsupported`, `degraded`, or `unverified`. `enforced` requires a live confinement verification or the test override.
- Warning at write-capable run start when the Cursor runner is selected or requested and the sandbox is not `enforced`.
- Sandbox status and warning on `dmuxai runners`, `dmuxai runners status`, and `dmuxai status`.
- Cursor write-turn argv still includes `--force --sandbox enabled --trust --workspace <cwd>`.
- Detection of destructive out-of-workspace commands in Cursor stream events and ACP permission requests; the turn fails with `error_kind: policy`.
- Default workspace-boundary rule on spec, implement, draft, and test node prompts, including the spec-first lite directive.

### Out of scope / non-goals

- Repairing or installing Cursor's Landlock, Seatbelt, or AppArmor sandbox.
- Blocking every possible out-of-workspace write; the command guard covers destructive `rm`/`mount`/`umount` patterns from issue #486, including the shell wrappers listed in FR-5054.
- Custom-runner write boundaries (#267).
- New MCP tools, `.cursor/mcp.json`, or GitHub workflow edits.
- Changing read-only Cursor argv (`--mode ask`).
- Reverting files the agent already deleted outside the workspace.
- Starting a Cursor model turn solely to probe sandbox confinement.

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| OQ-5050 | Cursor CLI sandbox on Linux needs kernel 6.2+ and Landlock; macOS uses Seatbelt (`sandbox-exec`). Those facilities being present does not prove a live Cursor process confined a command. Issue #486 reproduced an outside-workspace delete on a Linux host with kernel ≥ 6.2, Landlock, and userns enabled. | dmuxai | Spec approval |
| OQ-5051 | Tests override the probe with `DMUXAI_CURSOR_SANDBOX=enforced\|degraded\|unsupported\|unverified` so they do not depend on the live host. | dmuxai | Spec approval |

No implementation starts while a Must requirement depends on an unanswered question.

## 3. Terms and state model

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| Cursor sandbox status | One of `enforced`, `degraded`, `unsupported`, `unverified` for this host. | Runner auth or install state |
| Enforced | Live confinement was verified, or tests set `DMUXAI_CURSOR_SANDBOX=enforced`. Static host heuristics never produce this status. | Kernel ≥ 6.2, Landlock present, or `sandbox-exec` present |
| Degraded | Some required facility is missing or disabled (for example Landlock absent, or unprivileged user namespaces explicitly off). | Unsupported OS |
| Unsupported | The OS cannot run the Cursor sandbox DmuxAI requests (kernel too old, or not Linux/macOS). | A failed Cursor turn |
| Unverified | DmuxAI could not live-verify confinement. This includes hosts whose static heuristics pass, and hosts whose facts could not be read. | Enforced |
| Workspace | Canonical run directory (`-C` / cwd), including a fan-out leg worktree when that is the turn cwd. | Sibling worktrees, `/tmp`, other repositories |
| Destructive out-of-workspace command | A shell command whose `rm` target resolves outside the workspace after wrappers, `cd`, and symlink canonicalization, a `ln -s` whose target or link path resolves outside the workspace, or whose command word is `mount` or `umount`. | `rm -rf ./target` inside the workspace |
| Boundary rule | The default node-prompt sentence that forbids deletes and edits outside the workspace and tells the agent to stop on disk-full or link errors. | Spec-dir write limits for spec nodes |

Sandbox status is computed once per process unless `DMUXAI_CURSOR_SANDBOX` is set. Write-run start reads the cached value. Until a non-model live confinement check exists, a host whose static facts pass is `unverified` and emits the warning.

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| FR-5050 | Must | Given a write-capable run whose selected or requested runner is Cursor | DmuxAI evaluates Cursor sandbox status for this host before the first write turn (cached afterwards). Status is `enforced`, `degraded`, `unsupported`, or `unverified`. Static kernel/Landlock/userns or `sandbox-exec` checks never yield `enforced`. When live confinement is not verified, status is `unverified` if the host is otherwise capable. | Read-only runs still expose status on `runners`/`status` and do not start a write turn. `DMUXAI_CURSOR_SANDBOX` overrides the host result. | TC-5050, TC-5051 |
| FR-5051 | Must | Given FR-5050 and status is not `enforced` | Run start emits a warning that names Cursor sandbox, the status, and that out-of-workspace writes may not be blocked. Headless CLI prints it on stderr as `warning: …`. The headless transcript includes the same warning as a system message. | Status `enforced` emits no such warning. The run still starts; the warning does not by itself fail the run. A capable host that is only statically checked warns with status `unverified`. | TC-5051, TC-5052 |
| FR-5052 | Must | Given `dmuxai runners`, `dmuxai runners status`, or `dmuxai status` | Cursor rows include sandbox status. When status is not `enforced`, the same surfaces include the warning text (`runners` / `runners status` JSON and human output; `status` `warnings` array). | Non-Cursor runners omit sandbox fields. Probe/auth fields stay as SPEC-runner-status. Without an override, a capable host reports `unverified` and the warning. | TC-5053, TC-5060 |
| INT-5053 | Must | Given a Cursor write turn | Argv still contains `--force`, `--sandbox enabled`, `--trust`, and `--workspace` set to the turn cwd (allowed write root). | Read-only turns keep `--mode ask` and do not add `--force`. | TC-5054 |
| FR-5054 | Must | Given a write turn whose Cursor stream or ACP permission request contains a destructive out-of-workspace command | DmuxAI stops the turn and reports a policy error that names the blocked command. Headless `error_kind` is `policy`. The guard inspects pipes, `&&`/`||`/`;`/`&`, subshells, `$(...)`, backticks, `sh`/`bash`/`dash`/`zsh`/`ksh` `-c`, `cd` then a relative `rm`, `xargs rm`, wrappers (`env`, `command`, `nohup`, `timeout`, `sudo`, `nice`, `exec`, leading `VAR=val`), and symlink canonicalization of existing path prefixes. | `rm -rf ./target` whose targets all resolve inside the workspace is allowed. A `tool_call` with no command text is ignored. ACP denies the permission instead of allowing it. | TC-5055, TC-5056, TC-5057, TC-5059 |
| FR-5055 | Must | Given a spec, implement, draft, or test graph node prompt, or the spec-first lite directive | The prompt contains the boundary rule: never delete or modify anything outside this workspace/worktree; on disk-full or link errors, stop and report; do not clean up outside the workspace. | Research, plan, review, and other non-write roles do not receive this rule from this change. | TC-5058 |
| NFR-5056 | Must | This change | No new MCP tools. Deterministic tests do not require Cursor credentials or a live provider. | Live Cursor sandbox smoke stays optional and is not claimed as passing. | TC-5050, TC-5055 |

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-5050 | FR-5050, NFR-5056 | unit | Probe inputs: Linux kernel 6.12 with Landlock and userns; kernel 6.1; Landlock missing; unreadable kernel; macOS with and without `sandbox-exec`; `DMUXAI_CURSOR_SANDBOX` override | Call the sandbox probe | Kernel 6.12 + Landlock is `unverified`, not `enforced`; missing facilities match §3; override wins; a second call returns the cached host result when no override is set; live `report()` is not `enforced` | `src/cursor_sandbox.rs` `tc_5050_cursor_sandbox_probe_classifies_host` |
| TC-5051 | FR-5050, FR-5051 | unit | Override `unsupported`, `unverified`, and `enforced`; then no override | Build the run-start warning for a Cursor write run | `unsupported` and `unverified` yield a warning naming Cursor sandbox and the status; `enforced` yields none; live host report warns | `src/cursor_sandbox.rs` `tc_5051_write_run_warning_only_when_not_enforced` |
| TC-5052 | FR-5051 | unit (app) | App harness, Cursor selected, override `unsupported`, write-capable `run_headless` | Start the run | A system message contains the sandbox warning; with override `enforced` that message is absent | `src/app.rs` `tc_5052_headless_cursor_write_run_warns_when_sandbox_unenforced` |
| TC-5053 | FR-5052 | unit + CLI | Override `degraded`; workspace with default runners | `runners_json`, `status_json`, `collect_status` for cursor; CLI `runners --json`, `runners status --json`, `status --json` | Cursor entries show `sandbox: degraded` and the warning; `status.warnings` contains the warning; agy/codex omit sandbox fields | `src/agent_api.rs` `tc_5053_runners_and_status_surface_cursor_sandbox`; `tests/agent_api_cli.rs` `tc_5053_cli_runners_and_status_show_cursor_sandbox` |
| TC-5054 | INT-5053 | unit | Build Cursor argv for Agent and ReadOnly | Inspect args | Write turn has `--force --sandbox enabled --trust --workspace <cwd>`; read-only has `--mode ask` and no `--force` | `src/agent/cursor.rs` `tc_5054_cursor_write_turn_keeps_sandbox_and_workspace` |
| TC-5055 | FR-5054, NFR-5056 | unit | Workspace `/tmp/ws`; commands `rm -rf /tmp/other/target`, `rm -rf ../sibling/target`, `mount --bind /tmp/x /tmp/ws/target`, `rm -rf target`, `rm -rf ./target`, `ls` | Classify each command | First three are blocked; in-workspace `rm -rf target`, `rm -rf ./target`, and `ls` are allowed | `src/workspace_guard.rs` `tc_5055_destructive_outside_commands_are_blocked` |
| TC-5056 | FR-5054 | unit | Cursor NDJSON `tool_call` whose command is `rm -rf /outside/target` | Feed the event through the stream guard | Guard returns a policy error naming the command | `src/agent/cursor.rs` `tc_5056_cursor_stream_blocks_outside_rm` |
| TC-5057 | FR-5054 | unit | ACP permission params with a shell command `rm -rf /outside/target` and workspace `/tmp/ws` | `choose_permission_option` | Deny/cancel; an in-workspace `rm -rf target` is not denied by this rule | `src/agent/acp/permissions.rs` `tc_5057_acp_denies_outside_destructive_command` |
| TC-5058 | FR-5055 | unit | Plan with spec, implement, and test nodes; lite directive | Build node prompts | Spec, implement, and test prompts and the lite directive contain the boundary rule; a research prompt does not | `src/graph/executor.rs` `tc_5058_spec_impl_test_prompts_include_workspace_boundary` |
| TC-5059 | FR-5054 | unit | Temp workspace and outside dir; bypass commands listed in FR-5054, including a workspace symlink to the outside dir | Classify each command | Every bypass is blocked; `rm -rf ./target` and in-workspace `ln -s ./target ./alias` are allowed | `src/workspace_guard.rs` `tc_5059_command_guard_blocks_shell_bypass_vectors` |
| TC-5060 | FR-5050, FR-5052 | CLI | Workspace with default runners; no `DMUXAI_CURSOR_SANDBOX` override | `runners --json` and `status --json` | Cursor `sandbox` is not `enforced`; `sandbox_warning` and `status.warnings` name Cursor sandbox | `tests/agent_api_cli.rs` `tc_5060_cli_default_cursor_sandbox_is_not_enforced` |

Required coverage:

- Happy path: override `enforced`, in-workspace `rm -rf ./target`, prompts include the rule.
- Boundary: relative `..` escape, `/tmp` outside the workspace, missing command text, static heuristics that previously looked enforced.
- Failure: unverified/unenforced sandbox warning; blocked `rm`/`mount` and the FR-5054 bypass vectors.
- Isolation: sibling worktree paths and symlink targets outside the current workspace.

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| Persistence | No schema change. Sandbox status is process-local. | Revert code and docs together. | TC-5050 |
| Provider protocol | Cursor write argv unchanged except the existing workspace/sandbox flags. Stream monitoring may end a turn early with a policy error. | Removing the guard restores prior continue-on-event behavior. | TC-5054, TC-5056 |
| Security / permissions | Write turns keep `--sandbox enabled` and `--workspace`. Unverified sandbox warns; it does not fall back to dropping `--sandbox`. Destructive outside commands fail closed. | Do not add `--sandbox disabled` or drop `--workspace`. | TC-5051, TC-5054, TC-5055, TC-5059 |
| Platform | Linux and macOS host checks as in §3. Other OS: `unsupported`. Capable hosts stay `unverified` until live confinement is verified. | Tests inject `DMUXAI_CURSOR_SANDBOX`. | TC-5050, TC-5060 |

## 7. Implementation plan

See [PLAN-cursor-sandbox-workspace-guard.md](../plans/PLAN-cursor-sandbox-workspace-guard.md) and [TASKS-cursor-sandbox-workspace-guard.md](../tasks/TASKS-cursor-sandbox-workspace-guard.md).

| Order | Change | Files / modules | Requirement IDs | Verification |
| --- | --- | --- | --- | --- |
| 1 | Host sandbox probe, cache, warning text | `src/cursor_sandbox.rs` | FR-5050, FR-5051 | TC-5050, TC-5051 |
| 2 | Destructive command classifier | `src/workspace_guard.rs` | FR-5054 | TC-5055, TC-5059 |
| 3 | Cursor argv, stream abort, ACP deny | `src/agent/cursor.rs`, `src/agent/acp/permissions.rs` | INT-5053, FR-5054 | TC-5054, TC-5056, TC-5057 |
| 4 | Run-start warning; runners/status surfaces | `src/app.rs`, `src/cli.rs`, `src/agent_api.rs`, `src/runner_status.rs` | FR-5051, FR-5052 | TC-5052, TC-5053, TC-5060 |
| 5 | Boundary rule on node prompts | `src/graph/executor.rs`, `src/graph/spec_first.rs` | FR-5055 | TC-5058 |

## 8. Review and test exit criteria

- [x] All Must requirements map to passing evidence.
- [x] The diff has been reviewed against scope and non-goals.
- [x] `python3 scripts/check-spec.py --all` and `python3 scripts/check-tc-links.py` pass.
- [x] Named `cargo test --locked` cases, `cargo fmt --check` pass.
- [x] Live Cursor sandbox smoke is recorded as skipped.
- [x] `../reviews/REVIEW-cursor-sandbox-workspace-guard.md` records commands, result, residual risk, and rollback notes.
