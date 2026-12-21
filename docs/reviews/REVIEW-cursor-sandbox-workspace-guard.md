# REVIEW: Cursor sandbox check and workspace-boundary guard

Status: complete
Spec: `docs/specs/SPEC-cursor-sandbox-workspace-guard.md` (#486)
Date: 2026-12-21

## Spec compliance

| ID | Result | Evidence |
| --- | --- | --- |
| FR-5050 | Met | Static kernel/Landlock/userns or `sandbox-exec` checks never yield `enforced`; capable hosts are `unverified`. `DMUXAI_CURSOR_SANDBOX` overrides; process cache. TC-5050, TC-5060 |
| FR-5051 | Met | Write-run start warns when status is not `enforced`; headless transcript and CLI stderr. TC-5051, TC-5052 |
| FR-5052 | Met | `runners`, `runners status`, and `status` surface Cursor sandbox status/warning. Default CLI probe is not `enforced`. TC-5053, TC-5060 |
| INT-5053 | Met | Cursor write argv still has `--force --sandbox enabled --trust --workspace <cwd>`. TC-5054 |
| FR-5054 | Met | Out-of-workspace `rm` and `mount`/`umount` fail the Cursor stream turn and ACP permission, including pipes, shell `-c`, `cd`, `xargs`, wrappers, subshells, and symlink canonicalization. TC-5055, TC-5056, TC-5057, TC-5059 |
| FR-5055 | Met | Spec/implement/test prompts and lite directive include the boundary rule. TC-5058 |
| NFR-5056 | Met | No new MCP tools; tests use fixtures and env override. |

Non-goals held: no AppArmor install, no custom-runner boundary (#267), no `.cursor/mcp.json`, no workflow edits, no MCP tools, no Cursor model turn for the sandbox probe.

## Residual risks

- Live Cursor confinement is not probed, because that would start a model turn. Capable hosts stay `unverified` and warn. `enforced` is available only through `DMUXAI_CURSOR_SANDBOX=enforced` until a non-model live check exists.
- The command guard still cannot see fully dynamic paths (`rm -rf "$OUTSIDE"`). The prompt rule and Cursor `--workspace` remain.
- Detection happens when the stream event arrives; a command already started may finish before the process group is stopped.
- `cargo clippy --all-targets --all-features -- -D warnings` currently fails on pre-existing lints outside this change (`src/term/serial.rs`, `src/agent_api.rs:310`, `src/fanout_worktree.rs`, `src/graph/spec_review.rs`, `src/plugins`). New modules are clippy-clean.
- This VM has a directory named `/agent`, so `first_token_is_path("/agent")` is true and slash-command tests that type `/agent` fail on unmodified `main` as well. Those failures are environmental, not from this change.

## Intentionally untested

- Live Cursor `--sandbox enabled` smoke: no authenticated `cursor-agent` in this environment. Skipped, not passed.
- macOS Seatbelt probe: this VM is Linux; classification is unit-tested with injected facts.

## Test evidence

```text
cargo fmt --check
  pass

cargo test --locked --lib tc_505 -- --test-threads=1
  7 passed (tc_5050, tc_5051, tc_5053 x2, tc_5055, tc_5058, tc_5059)

cargo test --locked --bin dmuxai tc_505 -- --test-threads=1
  5 passed (includes unrelated tc_505_agy_result_grace_kills_lingering_child_after_result)

cargo test --locked --bin dmuxai submitting_routes_to_the_selected_agent -- --test-threads=1
  1 passed. The Cursor write-run warning is a system message, so the test finds the user prompt instead of assuming `messages[1]`.

cargo test --locked --test agent_api_cli tc_5053 -- --test-threads=1
  1 passed

cargo test --locked --test agent_api_cli tc_5060 -- --test-threads=1
  1 passed

python3 scripts/check-spec.py --all
  SPEC CHECK --all: 149 specs, 149 pass, 0 fail, 0 allowlisted, 0 stale

python3 scripts/check-tc-links.py
  TC LINKS: 1740 defined, 1607 strong, 0 comment-only, 133 allowlisted, 0 orphan, 0 undefined-test, 0 stale

bash scripts/check-spec.sh docs/specs/SPEC-cursor-sandbox-workspace-guard.md
  SPEC CHECK: PASS

bash scripts/gate.sh
  FAIL at cargo clippy --all-targets --all-features -- -D warnings
  Pre-existing lints only (`src/term/serial.rs`, `src/agent_api.rs:310`,
  `src/fanout_worktree.rs`, `src/graph/spec_review.rs`, `src/plugins`).
  `src/cursor_sandbox.rs` and `src/workspace_guard.rs` are clippy-clean.
```

Live provider tests: skipped (`cursor-agent` not installed).

## Rollback

Revert this commit. No schema or provider protocol migration.
