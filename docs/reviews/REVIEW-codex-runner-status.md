# REVIEW: Codex runner status probe

Status: complete
Reviewer: DmuxAI
Date: 2026-12-22
Spec: [SPEC-codex-runner-status.md](../specs/SPEC-codex-runner-status.md)
Issue: GitHub #535

## Scope compliance

- FR-5280: Codex probe runs `--version` and `login status` only. ChatGPT / access-token login maps to `auth: ok` / `auth_method: login`. `API key configured` maps to `api_key_env` and drops the masked key. Covered by `tc_5280_codex_login_status_parse` and `tc_5281_codex_probe_with_fake_binary`.
- FR-5281: missing Codex reports `installed: false` and an install hint; logged-out Codex reports `not_logged_in` with `codex login` / `codex login --device-auth`. Covered by `tc_5281_codex_probe_with_fake_binary`.
- FR-5282: a not-logged-in Codex row with non-empty `OPENAI_API_KEY` or `CODEX_API_KEY` reports `api_key_env` and never returns the value. Covered by `tc_5281_codex_probe_with_fake_binary` and `tc_5282_codex_probe_hides_secrets`.
- FR-5283: opencode stays `probe: false` with the existing unknown-auth hint. Covered by `tc_5283_opencode_status_probe_unchanged`.
- NFR-5284: sentinel secrets and masked API-key fragments stay out of serialized rows. Covered by `tc_5282_codex_probe_hides_secrets`.
- NFR-5285: argv is limited to Codex `--version` / `login status`; no new MCP tool. Covered by `tc_5281_codex_probe_with_fake_binary` and `tc_5284_no_workflow_or_mcp_surface_change`. Workflow files and `.cursor/mcp.json` were not edited.
- FR-5286: existing status surfaces reuse `collect_status`, so the Codex row appears on CLI, HTTP, and MCP. Covered by the Codex fake-binary probe and `tc_3308_runners_status_http`.
- Non-goals held: grok probe wiring was not added. The owner confirmed `grok == agent` already works, so grok stays on the unprobed status path. No credential file is read.

## Commands and results

| Command | Result |
| --- | --- |
| `bash scripts/check-spec.sh docs/specs/SPEC-codex-runner-status.md` | PASS |
| `bash scripts/check-spec.sh docs/specs/SPEC-runner-status.md` | PASS |
| `python3 scripts/check-spec.py --all` | 160 specs, 160 pass, 0 fail |
| `python3 scripts/check-tc-links.py` | 1890 defined, 1757 strong, 0 orphan, 0 undefined-test, 0 stale |
| `cargo fmt --check` | exit 0 (stable 1.100.1, matching CI) |
| `cargo clippy --locked --all-targets --all-features -- -D warnings` | exit 0 (stable 1.100.1, matching CI) |
| `cargo test --locked --lib` | 1192 passed, 0 failed, 1 ignored |
| `cargo test --locked --lib tc_3303_probe_with_fake_binaries` | 1 passed |
| `cargo test --locked --lib tc_3308_runners_status_http` | 1 passed |
| Live smoke: `DMUXAI_CODEX_BIN=... dmuxai runners status --json --agent codex` | `probe: true`, `installed: true`, `version: "codex-cli 0.179.0"`, `auth: "not_logged_in"`, hint names `codex login` and `codex login --device-auth` |

`python3 scripts/check-tc-links.py --base origin/main` is re-run after commit.

Authenticated Codex login was not available in this environment, so the live smoke covers the logged-out path only. Logged-in ChatGPT / API-key classification is covered by fake-binary tests.

## Residual risks

- Codex `login status` output drift degrades to `error` or `not_logged_in`, never to a leaked secret.
- FR-5282 treats a non-empty `OPENAI_API_KEY` as `api_key_env` even though current Codex `login status` ignores that variable. The value is never returned. A false Ready badge is possible until the user runs `codex login --with-api-key`.
- grok remains unprobed in this change.

## Rollback

Remove `ProbeKind::Codex`. Codex returns to `probe: false`. No data migration.
