# TASKS: plugins PR 2b author kit

Spec: [SPEC-plugins.md](../specs/SPEC-plugins.md)
Plan: [PLAN-plugins.md](../plans/PLAN-plugins.md)

| Done | # | Task | Requirement IDs | Verification |
| --- | --- | --- | --- | --- |
| [x] | T1 | `plugin new` writes a command or hook skeleton and refuses service, bad names, and non-empty dirs. | FR-4554 | `cargo test --test plugins_author tc_4554_plugin_new` |
| [x] | T2 | `plugin check` static mode and `--run` (empty env, temp copy, hang, forbidden Host API, oversized output). | FR-4556 | `cargo test --test plugins_author tc_4556_plugin_check` |
| [x] | T3 | `docs/PLUGINS.md` author guide and examples exercised by tests. | FR-4555, FR-4551, FR-4563 | `cargo test --test plugins_author tc_4555_examples_run tc_4551_deprecation_warnings tc_4563_doc_example` |
| [x] | T4 | `plugin new` and `plugin check` do not read the user config or require `HOME` / `XDG_CONFIG_HOME`. | FR-4554, FR-4556 | `cargo test --test plugins_author tc_4554_plugin_new` |
| [x] | T5 | `--run` scans stderr for `host_api_call` beyond the 64 KiB tail and fails a truncated or over-long line. | FR-4556 | `cargo test --test plugins_author tc_4556_plugin_check` |
| [x] | T6 | `plugin new` into a pre-existing empty directory removes files it wrote when a later write fails. | FR-4554 | `cargo test --test plugins_author tc_4554_plugin_new` |
| [x] | T7 | Static `plugin check` rejects a shell-string `exec.command`, `approvals.forward`, a reserved name, and a missing or non-executable file. `--run` does not see `GH_TOKEN`, `CI_JOB_TOKEN`, `DMUXAI_CONFIG`, or `DMUXAI_MCP_CONFIG`. | FR-4556 | `cargo test --test plugins_author tc_4556_plugin_check` |
