# REVIEW: plugins PR 2b author kit

Spec: [SPEC-plugins.md](../specs/SPEC-plugins.md)
Plan: [PLAN-plugins.md](../plans/PLAN-plugins.md)
Date: 2026-12-06

## Spec compliance

| ID | Met | Notes |
| --- | --- | --- |
| FR-4554 | yes | `plugin new` skeleton, service refusal, empty-dir cleanup on write failure. Does not read the user config. `tc_4554_plugin_new` |
| FR-4555 | yes | `docs/PLUGINS.md` plus `hello-command` and `notify-hook`. Masked field example is `"api_key": "[REDACTED]"`. `tc_4555_examples_run` |
| FR-4556 | yes | Static rejects (shell string, `approvals.forward`, reserved name, missing and non-executable). `--run` uses a cleared env and temp dirs, scans stderr up to the 1 MiB stdout cap, and fails when stderr hits that cap or a line exceeds 64 KiB. `tc_4556_plugin_check` |
| FR-4551 | yes | Deprecation table and warning path. `tc_4551_deprecation_warnings` |
| FR-4563 | yes | Doc example `plugin check --run`. `tc_4563_doc_example` |

## Review fixes

- `plugin new` / `plugin check` build `PluginEnv::for_author` (workspace is `DMUXAI_WORKSPACE` or the cwd). They do not call `load_user_workspace_settings` and do not require `HOME` or `XDG_CONFIG_HOME`. `main` does not treat a missing `DMUXAI_CONFIG` as fatal for these two commands.
- `--run` keeps stderr up to the stdout cap and scans that buffer for `host_api_call`. A line over 64 KiB, or a stderr buffer that fills the cap, fails the check.
- A failed `plugin new` deletes the skeleton files it wrote. A pre-existing empty directory is left in place.

## Regression risk

Low for other plugin subcommands: only `new` and `check` use the author environment. `list`, `trust`, and `doctor` still use `PluginEnv::from_process`.

## Test evidence

```text
cargo fmt
cargo clippy --all-targets --all-features -- -D warnings
cargo test --test plugins_author
```

`cargo fmt` and clippy exited 0. `plugins_author`: 5 passed, 0 failed (`tc_4551`, `tc_4554`, `tc_4555`, `tc_4556`, `tc_4563`) in 1.56s.

## Residual risk

- Stderr beyond 1 MiB is not scanned. The check fails when the retained buffer is still at that cap or a line exceeds 64 KiB. Masking that shrinks a full cap of secret-like text can hide a `host_api_call` that was dropped from the front of a larger stream.
- `DMUXAI_TEST_PLUGIN_NEW_FAIL_AFTER=plugin.toml` forces `plugin new` to fail after writing `plugin.toml` (test seam).
- With `HOME` and `XDG_CONFIG_HOME` unset, `plugin new` cannot see the plugin directory, so it does not refuse that path.

## Rollback

Revert the author-kit files (`src/plugins/author.rs`, the `new`/`check` arm in `src/plugins/mod.rs`, `src/main.rs` config skip, `tests/plugins_author.rs`, `docs/PLUGINS.md`). No migration.
