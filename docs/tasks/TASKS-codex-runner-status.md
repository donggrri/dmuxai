# TASKS: Codex runner status probe

Spec: [SPEC-codex-runner-status.md](../specs/SPEC-codex-runner-status.md)
Plan: [PLAN-codex-runner-status.md](../plans/PLAN-codex-runner-status.md)

## Part A (Code)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Parse Codex `login status` without retaining a masked API key | FR-5280, NFR-5284 | `cargo test --locked --lib tc_5280_codex_login_status_parse` |
| [x] | Probe Codex version, login, missing binary, env key, hang | FR-5280, FR-5281, FR-5282, FR-5286, NFR-5285 | `cargo test --locked --lib tc_5281_codex_probe_with_fake_binary` |
| [x] | Keep sentinel secrets out of serialized Codex rows | FR-5282, NFR-5284 | `cargo test --locked --lib tc_5282_codex_probe_hides_secrets` |
| [x] | Leave opencode unprobed | FR-5283 | `cargo test --locked --lib tc_5283_opencode_status_probe_unchanged` |
| [x] | Leave workflows, `.cursor/mcp.json`, and MCP tools unchanged | NFR-5285 | `cargo test --locked --lib tc_5284_no_workflow_or_mcp_surface_change` |
| [x] | Update TC-3303 so Codex is probed | FR-3303 | `cargo test --locked --lib tc_3303_probe_with_fake_binaries` |

## Part B (Docs)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Spec, plan, CHANGELOG, README, SPEC-runner-status, review | FR-5280..FR-5286 | `python3 scripts/check-spec.py --all` and `python3 scripts/check-tc-links.py` |
