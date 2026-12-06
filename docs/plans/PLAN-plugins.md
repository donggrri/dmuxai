# PLAN: Plugin runtime, author kit and `/plugin` (phases PR 2, 2b, 2c)

Status: in progress
Spec: [SPEC-plugins.md](../specs/SPEC-plugins.md) (FR/TC-4500..4569; section 7 is the full phase list)
Approved: Dongjin, t867u (implement), t869u (commit spec and plan), t870u (OQ-4519..4522 defaults).
Review: PM/SQA findings of 2026-12-06 are spec section 4.9 (FR-4506..4509, 4519, 4526, 4527) and the PR 2a/2a' split.
Dongjin (t872): git URL install stays in v1 (hardened, done last in A'); `/plugin new`/`edit` are implemented last in their own PR (C).

This plan covers only the first plugin phases. The dashboard boundary (PR 1), the built-in
dashboard plugin (PR 3), hooks at runtime (PR 4), the out-of-process Host API and services
(PR 5) and the dashboard split (PR 6, 7) come later, each with its own plan update. No MCP
changes and no dashboard (`src/web`) changes in these phases.

## PR split

| PR | Branch | Content | Spec rows |
| --- | --- | --- | --- |
| A (2a) | `feat/plugin-runtime` | this spec and plan, plugin runtime without install | FR-4500..4507, 4509..4514, 4517, 4519, 4520, 4523, 4524, 4526, 4527, 4550..4553, 4557, 4558, 4561 |
| A' (2a') | `feat/plugin-install` (stacked on A) | `plugin install` and `remove` with hardening; git URL last | FR-4548, 4508 |
| B (2b) | `feat/plugin-author-tools` (stacked on A') | author kit | FR-4554..4556, 4551 (docs part), 4563 |
| C (2c) | `feat/plugin-slash` (stacked on B) | the `/plugin` slash command; `new`/`edit` last | FR-4564..4569 |

Stacked PRs are opened against the previous branch and rebased onto `main` as each one merges. Neither PR is
merged without Dongjin's explicit OK.

## Steps

### PR A: plugin runtime (phase 2a; step 7 install moves to PR A')

1. `src/plugins/` module: manifest parser for `plugin.toml` (`protocol = 1`, name, semver
   version, `dmuxai` range, `[exec] command` argv without a shell, `[[provides]]`, optional
   `[permissions]`), name rule `[a-z][a-z0-9-]{0,31}`, reserved names, unknown keys kept as
   warnings, bounded scan (64 KiB per manifest, 64 plugins). (FR-4500..4502, 4504, 4550, 4553)
2. Discovery in `~/.config/dmuxai/plugins/<name>/` (override `DMUXAI_PLUGIN_DIR` for tests),
   lazy: only for `plugin *` and an unknown first CLI word. (FR-4503)
3. Enable/disable in the user `dmuxai.toml` `[plugins.<name>] enabled`, edited in place keeping
   comments; a workspace `[plugins]` table is ignored with a warning. (FR-4505)
4. Trust store `trusted-plugins.json` in the user state dir (0600, atomic write) pinned to
   manifest and executable SHA-256 plus permissions; trust only on a TTY by typing `yes`;
   any change makes the plugin untrusted again. Source classes builtin/official/third-party
   and the third-party warning in the prompt, `list` and `info`. Tree hash over the whole plugin
   dir and execution from a verified snapshot copy; trust refused in agent contexts
   (`DMUXAI_RUN_ID`, `DMUXAI_PLUGIN_NAME`, `DMUXAI_AGENT_PTY`); doctor detects trust-store edits.
   (FR-4506, 4507, 4510..4512, 4517, 4553, 4557)
5. Spawn: cleared environment rebuilt from the allowlist plus `DMUXAI_PLUGIN_*`,
   `DMUXAI_WORKSPACE`, `DMUXAI_BIN`; never `DMUXAI_WEB_TOKEN`, config paths or keys; own process
   group, `kill_on_drop`, SIGTERM then group kill; stdout 1 MiB and 64 KiB line caps; stderr
   tail masked in `<state>/plugins/<name>.log`; unsupported protocol majors never run;
   `DMUXAI_PLUGIN_DIR` only in debug/test builds; Windows drives under WSL refused.
   (FR-4509, 4513, 4514, 4519, 4523, 4526, 4527, 4552)
6. `command` kind: `dmuxai <word> ...` dispatches to a trusted, enabled, compatible plugin,
   built-ins always win, exit code passthrough, "Plugins:" in help. (FR-4520, 4504)
7. CLI `dmuxai plugin list|info|install|remove|trust|untrust|enable|disable|doctor` with `--json`
   where the spec says so; install from a path, tarball or git URL with the FR-4548 rules.
   (FR-4524, 4548)
8. Guardrails: runs started from a plugin get `requester = plugin:<name>`; approval CLIs refuse
   with exit 2 when `DMUXAI_PLUGIN_NAME` is set. (FR-4558)
9. Fake plugin fixtures under `tests/fixtures/plugins/` and `tests/plugins_*.rs` with the named
   TCs, temp dirs only. README and CHANGELOG. (FR-4561)

### PR B: author kit (phase 2b), step 4 is PR C (phase 2c)

1. `dmuxai plugin new <name> --kind command|hook|service [--lang sh|python] [--dir DIR]`;
   the service skeleton is refused until PR 5 with the FR-4554 message. (FR-4554)
2. `dmuxai plugin check <path> [--run] [--json]`: static checks; `--run` from a temp copy with an
   empty env (the hook part feeds fixture events to the plugin executable only, it does not
   add a hook runtime to the core). (FR-4556)
3. `docs/PLUGINS.md` (author guide, protocol reference, deprecation table, the no-sandbox
   warning) and `examples/plugins/hello-command` (sh) and `notify-hook` (python), both run by
   tests. (FR-4555, 4551 docs part, 4563)
4. `/plugin` in `SLASH_COMMANDS` and `App::submit_text`, sharing the CLI library functions:
   `new|edit|list|info|install|enable|disable|check`; sources in
   `$XDG_DATA_HOME/dmuxai/plugin-src/<name>/` (local git repo); one confined agent turn with
   before/after hash checks; installed untrusted and disabled; interactive composer only.
   (FR-4564..4569)

## Next phase (planned, not in these PRs)

Dongjin (t874u): the Grokbot panel is the official `grokbot` service plugin, not core
(SPEC-grokbot-panel section 6.1, FR-4495..4499, PR #457). After PR C:

- PR 2d: read-only Host API subset (`runs.read`, `board.read`, `memory.pending.read`, GET/HEAD
  only), per-launch scoped capability token, plugin-server key, minimal service launcher with
  restart/backoff and failure isolation; pulls SPEC-plugins FR-4515, 4516, 4522, 4533, 4535
  forward from PR 5. Fail closed on authentication (#355).
- PR 2e: panel slot (ids 4590..4599: `[[panels]]`, sandboxed iframe, ticketed GET-only proxy,
  navigate-only messages), then the `grokbot` plugin itself.

## Test plan

- Unit and integration tests named `tc_45xx_*` with a `// TC-45xx` comment, one per TC row of
  the phases above, deterministic, temp `DMUXAI_PLUGIN_DIR`/`DMUXAI_STATE_DIR`/`XDG_*` dirs,
  fake plugins and fake runners, no network, no provider credentials.
- TTY-only trust is tested through the library (prompt function with an injected TTY check)
  plus a CLI test proving piped stdin cannot approve.
- `scripts/check-spec.sh`, TC-link and spec-index checks pass.
- Full gate `fix/fullgate.sh` (HOME=/home/box), then `cargo clean`. Results go in the PR body.
- Overhead: built-in subcommands do not scan the plugin dir (TC-4503), so `run` cost is unchanged.

## Risks and mitigations

- A plugin is user-privileged code: no sandbox in v1. Mitigated by human-only TTY trust pinned
  to hashes, an empty environment and the warning on every surface; documented plainly.
- Editing the user `dmuxai.toml`: use a format-preserving edit and atomic write; only the
  `[plugins.<name>]` table changes.
- Git install runs the system `git`: `--depth 1`, no submodules, `core.hooksPath=/dev/null`,
  `protocol.allow` limited to https/ssh.

## Rollback

New module, new subcommand and one new slash command; no schema migration. Reverting the PRs
removes the feature; a leftover `trusted-plugins.json` and `[plugins.*]` tables are ignored by
older binaries (unknown config tables are accepted).
