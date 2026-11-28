# SPEC: first-run

Status: Implemented (v0.2.1; FR-983 in v0.2.2)
Created: 2026-10-17
Related: Dongjin dogfood 2026-10-17 23:43 (fresh install: no `~/.config/dmuxai/`, opencode 1.17.20 at `~/.opencode/bin/opencode`, cwd `~/tangled-paws`)

## 1. Decision summary

On a fresh install (no user or workspace `dmuxai.toml`), v0.2.0 shows only the built-in Cursor, Codex and AGY runners. opencode is reachable only as a `[[agents.custom]]` entry, so it never appears, even when `opencode` is on `PATH`. Reproduced with an empty `HOME`: the agent list has no opencode.

Decision:

1. Ship a **built-in opencode preset**. This changes behaviour for v0.2.0 users who have `opencode` on `PATH` and no `opencode` custom agent: a new `opencode` runner appears in chat. It is **not** added to graph routing unless listed in `[graph] allowed_runners`. The CHANGELOG states this. When no custom agent named `opencode` is configured and `opencode` is found on `PATH`, register it automatically. It uses the same command, JSON parsing and permission template as the documented custom agent, plus the existing free-model policy (`^opencode/.*-free$`).
2. Add `dmuxai init`. It writes a commented starter config listing the runners it detected.
3. Document first-run setup and the release tarball layout in the README.

## 4. Requirements

| ID | Priority | Requirement | Tests |
| --- | --- | --- | --- |
| FR-810 | Must | Given no `[[agents.custom]]` entry named `opencode`, `[agents] builtin_opencode` not `false`, and an `opencode` executable on `PATH` (or `DMUXAI_OPENCODE_BIN`), Then the agent registry contains an `opencode` runner built from the preset. It is listed in the TUI, the dashboard, `dmuxai status --json` and the MCP agent list | TC-810, TC-811 |
| FR-811 | Must | A user or workspace `[[agents.custom]]` named `opencode` replaces the preset, so existing configs keep their behaviour. `builtin_opencode = false` hides the preset. When the opencode executable is missing, no preset is registered and no error is shown | TC-810 |
| FR-812 | Must | The preset uses `models_command = ["opencode","models"]`, `models_filter = "-free$"`, `allowed_models = "^opencode/.*-free$"`, and `default_model` = the first allowed model in the listing. When model listing fails or returns no allowed model, the runner still appears. Selecting it or sending a prompt shows a clear message naming the policy and how to override it (`dmuxai init` / `allowed_models`), instead of failing silently | TC-812 |
| FR-813 | Must | Exception to SPEC-graph-allowed-runners (unset `allowed_runners` = every runner): the built-in preset is excluded from the graph runner set unless it is named in `[graph] allowed_runners`. Applies where the allowed set is resolved (`src/graph/policy.rs`, `src/app.rs` graph runner selection, `src/agent_api.rs` status). User-configured custom agents keep the old rule. The CHANGELOG states the exception. Rationale: free opencode models hit quota often, and a fresh install should not silently route graph nodes to them. Preset model listing runs with a timeout (10 s, a parameter so tests can shorten it). On timeout it behaves as a listing failure (FR-812) and never blocks startup (listing is lazy, as for custom agents) | TC-811, TC-812 |
| FR-814 | Must | `dmuxai init [--workspace] [--force]` writes a starter `dmuxai.toml` to the user config dir, or to the workspace with `--workspace`. It holds commented sections for theme, routing, graph, cursor and `[agents]` (including `builtin_opencode`). When opencode is detected, it also holds a commented `[[agents.custom]]` opencode example equal to the preset. It refuses to overwrite an existing file without `--force`, then prints the path and the detected runners | TC-813, TC-814 |
| FR-815 | Must | The README has a "First run" section (no config needed; what `dmuxai init` does; how opencode and its free-model policy are detected) | TC-815 |
| FR-816 | Must | README "Linux / WSL release binary" install steps match the published bare release binaries (`dmuxai-<version>-x86_64-linux-musl`, `dmuxai-<version>-x86_64-linux-gnu`) and `SHA256SUMS` (#320): `curl -LO` for a pinned version's musl binary and `SHA256SUMS`, `sha256sum -c --ignore-missing SHA256SUMS`, `mkdir -p ~/.local/bin`, `install -m 0755 ... ~/.local/bin/dmuxai`, a `PATH` note, and `dmuxai --version` | TC-815 |
| FR-983 | Must | The TUI welcome message (first system line of a new session, also the first dashboard transcript line) names the runners from the loaded runner registry, in picker order: the built-in codex, cursor and agy plus every registered custom runner including the built-in opencode and grok presets, for example `Runners: codex, cursor, agy, opencode, grok.` It no longer hardcodes "Codex, Cursor, and AGY". The rest of the help text (/agent, /mode, /image, /effort, /status, /quit, F2, Ctrl+C) is kept. A runner that is not registered is not named | TC-816 |
| FR-3875 | Must | Docs and root help match shipped code (#217): README describes the Graph view as a horizontal swimlane timeline (not a subway map); root `dmuxai --help` lists `DMUXAI_STATE_DIR` and `DMUXAI_CONFIG`; `docs/API.md` `dmuxai run` row matches `dmuxai run --help` (including `--progress` details and removing the stale `--graph` no-op claim); `docs/ROADMAP.md` points to `CHANGELOG.md` and GitHub issues for releases after v0.3.0 | TC-3875 |
| FR-3876 | Must | `Cargo.toml` sets `rust-version = "1.89"`, `repository = "https://github.com/donggrri/dmuxai"`, `homepage`, and `readme = "README.md"`, and `README.md` + `CONTRIBUTING.md` state the Rust 1.89+ MSRV (#218) | TC-3876 |

## 5. Acceptance scenarios and test design

| ID | Requirement | Level | Fixture | Oracle | Test |
| --- | --- | --- | --- | --- | --- |
| TC-810 | FR-810, FR-811 | unit | temp dir holding a fake `opencode` script; settings with and without a custom `opencode`; `builtin_opencode = false` | Preset present only in the first case; a user entry wins; disabled or missing binary gives no preset | `src/settings.rs` `tc_810_builtin_opencode_preset_registration` |
| TC-811 | FR-810, FR-813 | integration | empty HOME, fake opencode on PATH | `dmuxai status --json` lists `opencode`; the graph runner set without `allowed_runners` does not include it | `tests/agent_api_cli.rs` `tc_811_fresh_install_lists_opencode` |
| TC-812 | FR-812, FR-813 | unit | fake `opencode models` printing no `-free` model, exiting non-zero, or sleeping past the timeout (test timeout shortened) | Runner listed; the model catalog error message names `allowed_models` and `dmuxai init` | `src/custom_agent.rs` `tc_812_preset_without_allowed_models_explains_policy` |
| TC-813 | FR-814 | integration | empty HOME | `dmuxai init` writes the file, parses with `Settings`, and refuses a second run without `--force` | `tests/agent_api_cli.rs` `tc_813_init_writes_starter_config` |
| TC-814 | FR-814 | unit | — | The starter template parses into `Settings` equal to `Settings::default()` (everything is commented) and contains the keys `[theme]`, `[routing]`, `[graph]`, `[cursor]`, `[agents]`, `builtin_opencode` | `src/settings.rs` `tc_814_starter_config_parses` |
| TC-815 | FR-815, FR-816 | unit (doc) | README.md | README names `dmuxai-<version>-x86_64-linux-musl`, `dmuxai-<version>-x86_64-linux-gnu`, `SHA256SUMS`, `sha256sum -c --ignore-missing SHA256SUMS`, `mkdir -p ~/.local/bin`, `install -m 0755`, a PATH note, `dmuxai --version`, and a "First run" heading (no 404 tarball URL) | `tests/readme_install.rs` `tc_815_readme_matches_release_layout` |
| TC-816 | FR-983 | unit | App built with the default adapters plus registered `grok` and `opencode` custom specs; and with no custom runners | The first message names `codex`, `cursor`, `agy`, `grok` and `opencode` in the first case, and does not name `grok` or `opencode` in the second; it no longer contains `Codex, Cursor, and AGY use` | `src/app.rs` `tc_816_welcome_lists_registered_runners` |
| TC-3875 | FR-3875 | unit (doc + CLI) | README.md, docs/API.md, docs/ROADMAP.md, `dmuxai --help` | README uses swimlane wording (no "subway map"); root `--help` lists `DMUXAI_STATE_DIR` and `DMUXAI_CONFIG`; `docs/API.md` `run` row lists all `RUN_USAGE` flags with `--progress` details and no `--graph (no-op)`; `docs/ROADMAP.md` points to CHANGELOG/GitHub issues after v0.3.0 | `tests/readme_install.rs` `tc_3875_docs_and_help_match_current_code` |
| TC-3876 | FR-3876 | unit (doc) | Cargo.toml, README.md, CONTRIBUTING.md | `Cargo.toml` defines `rust-version = "1.89"`, `repository`, `homepage`, `readme = "README.md"`; README and CONTRIBUTING state Rust 1.89+ MSRV | `tests/readme_install.rs` `tc_3876_cargo_metadata_and_msrv_docs` |
