# PLAN: Codex runner status probe

Status: approved
Spec: [SPEC-codex-runner-status.md](../specs/SPEC-codex-runner-status.md)
Issue: #535
IDs: FR/NFR/TC-5280..5286

## Smallest change

Extend `probe_kind()` in `src/runner_status.rs` with `ProbeKind::Codex` only.
Reuse `resolve_executable`, `run_probe_command`, `probe_version`, the status
cache, and sanitizing. Codex auth is `login status` plus a Cursor-style
env-key fallback for non-empty `OPENAI_API_KEY` or `CODEX_API_KEY`.

Resolve Codex with `DMUXAI_CODEX_BIN` / `codex`. grok stays unprobed: the
owner confirmed `grok == agent` already works. opencode stays on the unprobed
path.

No new HTTP route, MCP tool, workflow, grok probe, or credential-file read.

## Order

1. Spec rows FR-5280..FR-5286, this plan, and the task list.
2. Codex parser and probe function, then `collect_one_runner` wiring.
3. Fake-binary tests TC-5280..TC-5284; update TC-3303 so Codex is no longer
   asserted as unprobed.
4. CHANGELOG, README, SPEC-runner-status cross-reference, review, gates.

## Risks and rollback

- **CLI output drift.** The parser keys off observed phrases and degrades to
  `error` / `not_logged_in`.
- **Env-key false Ready.** Codex `login status` ignores `OPENAI_API_KEY`.
  FR-5282 still reports `api_key_env` when the variable is non-empty, matching
  the requested Cursor presence check. The value is never returned.
- **Rollback.** Remove `ProbeKind::Codex`; Codex returns to `probe: false`.
  No data migration.
