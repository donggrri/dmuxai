# REVIEW: Plugin install and remove (PR 2a')

Status: complete
Spec: [SPEC-plugins.md](../specs/SPEC-plugins.md) (FR-4548, FR-4508, FR-4507, FR-4509)
Plan: [PLAN-plugins.md](../plans/PLAN-plugins.md) (PR A')
Tasks: [TASKS-plugins.md](../tasks/TASKS-plugins.md)
Reviewed: 2026-12-06

## 1. Result

`dmuxai plugin install` copies a directory, a `.tar`/`.tar.gz`/`.tgz` archive, or an `https://`/`ssh://` git URL into the user plugin directory and leaves the plugin untrusted. `dmuxai plugin remove` deletes the directory, the trust record, and `[plugins.<name>]`. Install reuses the existing trust prompt, tree limits, Windows-drive check, and config editor.

## 2. Requirement review

| Requirement | Evidence | Result |
| --- | --- | --- |
| FR-4548 path/tarball install, untrusted, next-step line, `--sha256`, `--replace`, `remove` | `tc_4548_plugin_install` | Met |
| FR-4548 TTY install ends in the trust prompt and records origin | library `TrustPrompt { is_tty: true }` inside `tc_4548_plugin_install` | Met |
| FR-4507 `--replace` refused while `DMUXAI_RUN_ID`, `DMUXAI_PLUGIN_NAME`, or `DMUXAI_AGENT_PTY` is set | same test, exit 2, files and trust unchanged | Met |
| FR-4509 source on `/mnt/<letter>/` refused | same test, message contains "Windows drives" | Met |
| FR-4508 hardlink, FIFO, setuid/setgid, escaping symlink, absolute `exec.command[0]`, git URL starting with `-`, `--` before the URL | `tc_4508_install_hardening` plus `tc_4508_git_argv_and_urls` and `tc_4508_tar_listing_rules` | Met |
| FR-4508 git checkout checks and pinned commit | `install_from_git` records `git:<url>@<commit>` and copies with `skip_git` | Implemented; not executed (no clone in tests) |

Non-goals: no new crates, no MCP changes, no `src/web` changes, no `/plugin` slash command.

## 3. Test evidence

- `cargo test --lib tc_4508` — 2 passed (`tc_4508_git_argv_and_urls`, `tc_4508_tar_listing_rules`)
- `cargo test --test plugins_install` — 2 passed (`tc_4548_plugin_install`, `tc_4508_install_hardening`)
- `cargo clippy --all-targets --all-features -- -D warnings` — passed
- `python3 scripts/check-spec.py docs/specs/SPEC-plugins.md` — PASS
- `python3 scripts/check-tc-links.py` — 0 undefined-test

## 4. Residual risk

Git clone is implemented and the argv is pinned, but no test clones a repository. A live `https://` or `ssh://` install, hook suppression, and the commit shown in `list`/`info` are unverified. Socket and device rejection are covered by tar-listing unit tests, not by a live socket or device node. Full `cargo test` was not run.
