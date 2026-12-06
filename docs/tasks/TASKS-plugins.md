# TASKS: Plugin install and remove (PR 2a')

Spec: [SPEC-plugins.md](../specs/SPEC-plugins.md) (FR-4548, FR-4508, FR-4507, FR-4509)
Plan: [PLAN-plugins.md](../plans/PLAN-plugins.md) (PR A')

## Part A (Code)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | `install_plugin` / `remove_plugin` in `src/plugins/install.rs`, CLI `plugin install` and `plugin remove` | FR-4548, FR-4507, FR-4509 | `cargo test --test plugins_install tc_4548_plugin_install` |
| [x] | Path and tarball copy rejects `..`, absolute paths, escaping symlinks, hardlinks, FIFO, setuid/setgid, outside `exec.command[0]`, and trees over 64 MiB or 4096 files | FR-4508 | `cargo test --test plugins_install tc_4508_install_hardening` |
| [x] | Git URL validation and exact `git clone` argv (`--` before the URL); no clone in tests | FR-4548, FR-4508 | `cargo test --lib tc_4508` |

## Part B (Docs)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Move TC-4508 and TC-4548 into the main TC table; README and CHANGELOG | FR-4548, FR-4508 | `python3 scripts/check-spec.py docs/specs/SPEC-plugins.md` |
