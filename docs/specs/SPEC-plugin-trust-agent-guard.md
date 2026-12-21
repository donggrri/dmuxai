# SPEC: Plugin trust refusal in agent contexts and trust-store tamper detection

Status: complete
Owner: Dongjin
Created: 2026-12-21
Baseline: `main` a7f94be
Related: #451, SPEC-plugins FR-4507, FR-4510, FR-4511, FR-4548

## 1. Decision summary

A coding agent running inside a dmuxai PTY can type `yes` at `dmuxai plugin trust` because that PTY is a real terminal. Issue #451 requires trust, install, and untrust to fail with exit 2 in agent contexts, and requires `plugin doctor` to treat a hand-edited `trusted-plugins.json` as untrusted. Most of FR-4507 is already on `main`; this spec closes the remaining holes: `term open --env` must not clear the PTY marker, every install (not only `--replace`) is refused in an agent context, and the four #451 acceptance checks have deterministic tests.

## 2. Scope

### In scope

- Refuse `plugin trust`, `plugin install` (with or without `--replace`), and `plugin untrust` with exit code 2 when `DMUXAI_RUN_ID` or `DMUXAI_PLUGIN_NAME` is non-empty, or when the process is inside a dmuxai-opened PTY (`DMUXAI_AGENT_PTY` non-empty).
- Keep `DMUXAI_AGENT_PTY=1` on every dmuxai PTY child even if `term open --env` tries to override it. A parent `DMUXAI_RUN_ID` is likewise restored after session `--env`.
- Record integrity metadata in `trusted-plugins.json` (per-record `origin` and `trusted_at`, plus a store `digest` and `written_at`) and keep the sidecar digest. `plugin doctor` warns on a mismatch. A mismatched or unverified store is treated as empty, so those plugins are not executed.
- Keep the human TTY trust flow working when none of the agent-context variables are set.

### Out of scope / non-goals

- OS sandboxing of plugins (FR-4517). A same-user process can still clear its environment or rewrite both the store and the sidecar.
- `/plugin new` and `/plugin edit` (already shipped; they stay untrusted until a human TTY trust).
- New MCP tools, `.cursor/mcp.json`, and GitHub workflow edits.
- Changing the human `plugin remove` path beyond the existing agent-context refusal.

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| — | No open questions. Empty env values count as unset. Integrity is a local SHA-256 digest, not a keyed MAC. | Dongjin | — |

## 3. Terms and state model

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| Agent context | `DMUXAI_RUN_ID`, `DMUXAI_PLUGIN_NAME`, or `DMUXAI_AGENT_PTY` is set and non-empty after trim | A human TTY with none of those variables |
| Trust store | `$DMUXAI_STATE_DIR/trusted-plugins.json` plus sidecar `trusted-plugins.json.sha256` | Workspace config trust |
| Digest mismatch | Sidecar missing/wrong, leftover sidecar without a store, or in-file `digest` that does not match the plugin map | A plugin whose tree hash changed after a valid trust |

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| FR-4904 | Must | Given `plugin trust`, `plugin install`, `plugin install --replace`, or `plugin untrust`, when `DMUXAI_RUN_ID` or `DMUXAI_PLUGIN_NAME` is non-empty, or `DMUXAI_AGENT_PTY` is non-empty | The command exits 2, prints that the named variable caused the refusal, and does not create or modify a trust record | Empty or whitespace-only values do not trigger the guard. Human TTY use with those variables unset is unchanged | TC-4904, TC-4905, TC-4907 |
| FR-4905 | Must | Given `dmuxai term open` (shell or cmd), when the child starts | The child environment has `DMUXAI_AGENT_PTY=1`. `term open --env DMUXAI_AGENT_PTY=` or any other override is ignored; the marker stays `1`. If the parent has a non-empty `DMUXAI_RUN_ID`, the child keeps that value after `--env` | Serial sessions do not spawn a shell. A child that later unsets the marker is outside this guardrail (FR-4517) | TC-4905 |
| FR-4906 | Must | Given a `trusted-plugins.json` written by the CLI, when a process edits or appends an entry without going through `plugin trust` / `untrust` | `plugin doctor` exits 1 and reports a trust-store digest mismatch. `plugin list` reports the store as mismatched. Every plugin in that store is untrusted and is not executed | A store written by this CLI includes `written_at` and a `digest` of the plugin map, plus the sidecar file. A legacy store with a matching sidecar and no in-file digest remains valid until the next CLI write | TC-4906 |
| FR-4907 | Must | Given a human TTY with agent-context variables unset, when the user runs `plugin trust <name>` and types `yes` | The plugin is trusted, the store is written 0600, and a later command run of that plugin succeeds | Piped stdin still cannot approve (FR-4511) | TC-4907 |

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-4904 | FR-4904 | integration | Installed plugin; `DMUXAI_RUN_ID` or `DMUXAI_PLUGIN_NAME` set | `plugin trust`, `plugin install`, `plugin install --replace`, `plugin untrust` | Exit 2; trust file unchanged | `cargo test --test plugins_trust_guard tc_4904` |
| TC-4905 | FR-4904, FR-4905 | integration | Plugin installed; `dmuxai term` PTY session, including `--env DMUXAI_AGENT_PTY=` | Send `plugin trust <name>` and `yes` | Command exits 2; no trust record | `cargo test --test plugins_trust_guard tc_4905` |
| TC-4906 | FR-4906 | integration | Trusted plugin, then a fake agent appends or edits `trusted-plugins.json` | `plugin doctor`, `plugin list`, run the plugin command | Doctor warns and exits 1; plugin is untrusted and does not run | `cargo test --test plugins_trust_guard tc_4906` |
| TC-4907 | FR-4907 | integration | Human PTY, agent-context variables unset | `plugin trust <name>` then type `yes` | Exit 0; trust record written; plugin command runs | `cargo test --test plugins_trust_guard tc_4907` |

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| Persistence | Trust writes add `written_at` and `digest` beside `version` and `plugins`. Sidecar digest stays. Mismatch loads as an empty store | Legacy files with a matching sidecar and no in-file digest still load. Rollback: older binaries ignore unknown JSON keys | TC-4906 |
| Security / permissions | Agent contexts cannot trust, install, or untrust. PTY `--env` cannot clear the marker | Guardrail only; not a sandbox | TC-4904, TC-4905 |
| Platform | Linux PTY sessions (`src/term/backend.rs`) | Serial sessions unchanged | TC-4905 |

## 7. Implementation plan

See [PLAN-plugin-trust-agent-guard.md](../plans/PLAN-plugin-trust-agent-guard.md) and [TASKS-plugin-trust-agent-guard.md](../tasks/TASKS-plugin-trust-agent-guard.md).

## 8. Review and test exit criteria

- [ ] All Must requirements map to passing evidence.
- [ ] `bash scripts/check-spec.sh docs/specs/SPEC-plugin-trust-agent-guard.md` passes.
- [ ] Narrow tests, `python3 scripts/check-spec.py --all`, `python3 scripts/check-tc-links.py`, and `cargo fmt --check` pass.
