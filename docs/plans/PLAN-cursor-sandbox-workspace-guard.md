# PLAN: Cursor sandbox check and workspace-boundary guard

Spec: `docs/specs/SPEC-cursor-sandbox-workspace-guard.md` (#486)

## Approach

1. Add `src/cursor_sandbox.rs`: read Linux kernel + Landlock + userns and macOS `sandbox-exec`, honor `DMUXAI_CURSOR_SANDBOX`, cache the host result, and format the run-start warning. Passing static heuristics classify as `unverified`, never `enforced`.
2. Add `src/workspace_guard.rs`: extract command strings from JSON events and decide whether a command is a destructive out-of-workspace `rm`/`mount`/`umount`, including pipes, shell `-c`, wrappers, `cd`, `xargs`, subshells, and symlink canonicalization.
3. Keep Cursor write argv (`--force --sandbox enabled --trust --workspace <cwd>`). Before a Cursor write turn, read the cached sandbox report. In `stream_child`, inspect each JSON line; on a blocked command, stop the process group and return `AgentError::policy`. ACP `choose_permission_option` denies the same commands.
4. At headless/TUI write-run start, if the runner is Cursor and status is not `enforced`, `push_system` the warning; CLI `run` also prints `warning:` on stderr. Attach sandbox status to `runners_json`, cursor `RunnerStatusRow`, and `status_json` warnings. Human `runners` / `runners status` print the status and warning.
5. Append `WORKSPACE_BOUNDARY_RULE` to spec, implement, draft, and test node prompts and to `lite_directive`.

## Risks and rollback

- Host probe false `enforced`: static heuristics no longer emit `enforced`. Capable hosts warn as `unverified` until live confinement is verified.
- Command parsing misses an obfuscated shell string: residual risk recorded in the review; the prompt rule and Cursor `--workspace` stay.
- Extra JSON fields on runner rows: additive; existing keys unchanged.
- Rollback: revert the commit; no persistent data or provider protocol migration.

## Dependency order

Probe and classifier → Cursor/ACP enforcement → run/status surfaces → node prompts → tests.
