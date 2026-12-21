# REVIEW: Plugin trust refusal in agent contexts

Status: complete
Spec: [SPEC-plugin-trust-agent-guard.md](../specs/SPEC-plugin-trust-agent-guard.md)
Plan: [PLAN-plugin-trust-agent-guard.md](../plans/PLAN-plugin-trust-agent-guard.md)
Tasks: [TASKS-plugin-trust-agent-guard.md](../tasks/TASKS-plugin-trust-agent-guard.md)
Reviewed: 2026-12-21

## 1. Result

Issue #451 is closed by keeping the shipped FR-4507 guards and fixing the remaining holes. `main` already refused `plugin trust` when `DMUXAI_RUN_ID`, `DMUXAI_PLUGIN_NAME`, or `DMUXAI_AGENT_PTY` was set, marked PTY children with `DMUXAI_AGENT_PTY=1`, refused `install --replace` and `remove` in that context, and treated a sidecar mismatch as an empty trust store. This change refuses every `plugin install` in an agent context, names `plugin untrust` in the refusal, writes an in-file digest, and stops `term open --env` from clearing the PTY marker.

## 2. Requirement review

| Requirement | Evidence | Result |
| --- | --- | --- |
| FR-4904 refuse trust, install, `--replace`, and untrust in agent context | `tc_4904_agent_env_refuses_trust_install_untrust`; updated `tc_4507_agent_context_skips_trust_and_refuses_remove` | Met |
| FR-4905 PTY marker survives `--env` | `tc_4905_term_pty_trust_yes_is_refused` | Met |
| FR-4906 doctor and runtime treat a hand-edited store as untrusted | `tc_4906_hand_edited_store_is_untrusted` | Met |
| FR-4907 human TTY trust still works | `tc_4907_human_tty_trust_still_works` | Met |

Non-goals: no MCP tools, no `.cursor/mcp.json`, no workflow edits, no plugin sandbox.

## 3. Test evidence

- `cargo test --locked --test plugins_trust_guard -- --test-threads=1` — 4 passed
- `cargo test --locked --test plugins_install --test plugins_runtime --test plugins_author -- --test-threads=1` — 29 passed
- `cargo test --locked --lib plugins -- --test-threads=1` — 14 passed
- `cargo test --locked --bin dmuxai tc_456 -- --test-threads=1` — 7 passed
- `cargo test --locked --test term_cli tc_2632` — passed
- `cargo fmt --check` — passed
- `python3 scripts/check-spec.py --all` — 148 specs, 148 pass
- `bash scripts/check-spec.sh docs/specs/SPEC-plugin-trust-agent-guard.md` — PASS
- `bash scripts/check-spec.sh docs/specs/SPEC-plugins.md` — PASS
- `python3 scripts/check-tc-links.py` — 0 undefined-test

`cargo clippy --all-targets --all-features -- -D warnings` fails on pre-existing lints in `src/term/serial.rs`, `src/agent_api.rs`, `src/fanout_worktree.rs`, `src/graph/spec_review.rs`, `src/plugins/manifest.rs`, and `src/plugins/mod.rs`. None of those lines are part of this change.

## 4. Residual risk

The guards remain a seatbelt, not a sandbox (FR-4517). A same-user process can unset `DMUXAI_AGENT_PTY` after spawn or rewrite both the store and the sidecar, including a recomputed in-file digest. Legacy stores with a matching sidecar and no in-file digest still load until the next CLI write.
