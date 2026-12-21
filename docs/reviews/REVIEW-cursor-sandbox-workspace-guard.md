# REVIEW: Cursor sandbox check and workspace-boundary guard

Status: complete
Spec: `docs/specs/SPEC-cursor-sandbox-workspace-guard.md` (#486)
Date: 2026-12-21

## Spec compliance

| ID | Result | Evidence |
| --- | --- | --- |
| FR-5040 | Met | Host probe classifies Linux/macOS sandbox facilities; `DMUXAI_CURSOR_SANDBOX` overrides; process cache. TC-5040 |
| FR-5041 | Met | Write-run start warns when status is not `enforced`; headless transcript and CLI stderr. TC-5041, TC-5042 |
| FR-5042 | Met | `runners`, `runners status`, and `status` surface Cursor sandbox status/warning. TC-5043 |
| INT-5043 | Met | Cursor write argv still has `--force --sandbox enabled --trust --workspace <cwd>`. TC-5044 |
| FR-5044 | Met | Out-of-workspace `rm` and `mount`/`umount` fail the Cursor stream turn and ACP permission. TC-5045, TC-5046, TC-5047 |
| FR-5045 | Met | Spec/implement/test prompts and lite directive include the boundary rule. TC-5048 |
| NFR-5046 | Met | No new MCP tools; tests use fixtures and env override. |

Non-goals held: no AppArmor install, no custom-runner boundary (#267), no `.cursor/mcp.json`, no workflow edits, no MCP tools.

## Residual risks

- The host probe checks OS facilities, not a live Cursor process. A host marked `enforced` can still fail to confine a command if Cursor itself degrades.
- The command guard matches visible `rm`/`mount`/`umount` strings. Obfuscated shells (`bash -c`, variables) can evade it. The prompt rule and Cursor `--workspace` remain.
- Detection happens when the stream event arrives; a command already started may finish before the process group is stopped.
- `cargo clippy --all-targets --all-features -- -D warnings` currently fails on pre-existing lints outside this change (`src/term/serial.rs`, `src/agent_api.rs:310`, `src/fanout_worktree.rs`, `src/graph/spec_review.rs`, `src/plugins`). New modules are clippy-clean.
- This VM has a directory named `/agent`, so `first_token_is_path("/agent")` is true and slash-command tests that type `/agent` fail on unmodified `main` as well. Those failures are environmental, not from this change.

## Intentionally untested

- Live Cursor `--sandbox enabled` smoke: no authenticated `cursor-agent` in this environment. Skipped, not passed.
- macOS Seatbelt probe: this VM is Linux; classification is unit-tested with injected facts.

## Test evidence

```text
cargo test --locked --lib tc_504 -- --test-threads=1
  6 passed

cargo test --locked --bin dmuxai tc_504 -- --test-threads=1
  5 passed (includes unrelated tc_504_implement_plan_only_retries_once_then_fails)

cargo test --locked --bin dmuxai app::tests -- --test-threads=1
  514 passed; remaining failures are `/agent` slash-command cases that also fail on unmodified main in this VM because `/agent` exists as a directory. `tc_5033` passed when rerun alone.

cargo test --locked --test agent_api_cli tc_5043 -- --test-threads=1
  1 passed

cargo test --locked --lib tc_2421 -- --test-threads=1
  1 passed

cargo test --locked --bin dmuxai cursor_execution_modes_use_native_cli_flags -- --test-threads=1
  1 passed

python3 scripts/check-spec.py --all
  SPEC CHECK --all: 149 specs, 149 pass, 0 fail, 0 allowlisted, 0 stale

python3 scripts/check-tc-links.py
  TC LINKS: 1738 defined, 1605 strong, 0 comment-only, 133 allowlisted, 0 orphan, 0 undefined-test, 0 stale

bash scripts/check-spec.sh docs/specs/SPEC-cursor-sandbox-workspace-guard.md
  SPEC CHECK: PASS

cargo fmt --check
  pass
```

Live provider tests: skipped (`cursor-agent` not installed).

## Rollback

Revert this commit. No schema or provider protocol migration.
