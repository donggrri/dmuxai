# SPEC: Model policy (composer-2.5) and per-runner model selection

Status: Implemented (PR #2, #4, #6); grok rows implemented (SPEC-grok-runner) 
Owner: DmuxAI  
Created: 2026-10-17  
Baseline: `73e3f4d`  
Related: MISSION §7, SPEC-agent-graph-orchestration, SPEC-grok-runner, dogfood #3

## 1. Decision summary

Repository graph definitions, subagents and DmuxAI routing defaults use only `composer-2.5`. At runtime a model the user picked with F2 for an agent always wins. The composer-2.5 graph default applies only to the Cursor runner. Cursor accepts any non-fast model id; user config or the agent's catalog decides what is offered. AGY accepts any non-fast model id (SPEC-open-model-lists FR-3000), opencode accepts `opencode/*-free`, and grok and cursor runners accept `grok-*` ids that do not contain `fast`. Any id containing `fast` is rejected for every runner unless the user config sets `[models] allow_fast = true` (SPEC-open-model-lists FR-3003). Other runners reject `grok-*` ids. Cursor with no model still defaults to composer-2.5. Repo graph files stay composer-2.5 only, and `docs/dmuxai-graph.yaml` keeps `*grok*` in `disallow_patterns`.

## 2. Scope

### In scope

- `src/model_policy.rs` `validate_model_for_runner`
- `App::effective_model_for` / `apply_runner_and_model`
- `tests/model_policy_repo.rs` repo scans
- `/graph override` validation
- The grok amendment: reject `fast` for every runner, allow `grok-*` only on the grok runner, and comment `disallow_patterns` in `docs/dmuxai-graph.yaml` without changing its node models

### Out of scope / non-goals

- Model pricing / quota
- Assigning a `grok-*` model to a node in `docs/dmuxai-graph.yaml` (those nodes stay `composer-2.5`)

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| Q-1 | Proposed TCs (marked *proposed*) have no code yet and must be implemented before this spec is Approved. | DmuxAI | Release gate |

### Code-vs-spec mismatches

| ID | Spec says | Code does (file:function) | Proposed resolution |
| --- | --- | --- | --- |
| OQ-1848 | FR-314 states "AGY: gemini flash only" | `src/model_policy.rs` `validate_model_for_runner` allows `gemini-*-flash-*` and also allows `composer-2.5` via fallback to `validate_model_id` | Clarify that AGY accepts both `gemini-*-flash-*` and the repo baseline `composer-2.5` |

## 3. Terms and state model

- F2 selection: per-agent model chosen in the model picker.
- Runner-aware policy: allowed model pattern per runner.

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| FR-310 | Must | Repo graph/agent definitions and MISSION are scanned. | Only composer-2.5 appears as a model in `docs/dmuxai-graph.yaml` and `.cursor/agents/*`; MISSION names composer-2.5 as the default and cursor-agent as the primary CLI. MISSION may name runtime models a user can pick on Cursor (any non-fast id, FR-2180). | Any haiku/grok/sonnet/gpt/gemini/`*-fast` model in a graph or agent definition fails the test. | TC-310 |
| FR-311 | Must | Model id validated for graph roles. | Only `composer-2.5` accepted. | Ids containing `fast` or foreign models rejected. | TC-311 |
| FR-312 | Must | User picked a model with F2 for the selected agent; planner proposes composer-2.5. | Request uses the F2 model. | — | TC-312 |
| FR-313 | Must | No F2 selection; graph default composer-2.5. | Applied only when the runner is Cursor; AGY/others use provider default. | — | TC-313 |
| FR-314 | Must | `/graph override` or runtime validation per runner. | AGY: any non-fast model id (SPEC-open-model-lists FR-3000, supersedes OQ-1848); opencode: `*-free` only; Cursor: any non-fast model id. | Disallowed model rejected with a message. | TC-314, TC-315 |
| FR-910 | Must | `validate_model_for_runner` is called for any runner, including agy, opencode, grok, cursor, codex, and a custom agent. | An id whose trimmed lowercase form contains `fast` is rejected before any runner-specific allowance. The error text contains `fast` and the model id (the existing `fast models are blocked by policy` wording). `gemini-3.8-flash-medium` stays allowed on agy, and `opencode/glm-5.3-flash-free` stays allowed on opencode, because `flash` does not contain `fast`. | `composer-2.5-fast`, `grok-4.7-build-fast`, `gemini-3-flash-fast`, and `opencode/glm-fast-free` are rejected on every runner. | TC-910 |
| FR-911 | Must | `validate_model_for_runner` is called with a trimmed id that matches `(?i)^grok-[a-z0-9][a-z0-9._-]*$` and does not contain `fast`. | The id is accepted when the runner id is `grok` or `cursor` (ASCII case-insensitive). `grok-4.7` and `grok-4.6` pass for `grok` and `cursor`. AGY flash and opencode free allowances are unchanged aside from FR-910. | The same id is rejected for agy, codex, opencode, and any other runner, including when that runner's `allowed_models` would match it. `composer-2.5` is rejected for the grok runner even when the custom-agent registry is empty. `grok` with no hyphen suffix is rejected. | TC-911 |
| FR-912 | Must | `docs/dmuxai-graph.yaml` is updated for the grok runner. | Every node `model` stays `composer-2.5`. `allowed_only` stays `composer-2.5`. `disallow_patterns` still contains `*grok*` and `*-fast`. A comment immediately above `disallow_patterns` states that this repo graph stays composer-2.5 on every node, that runtime policy allows `^grok-` models on the grok runner only, and that `*grok*` stays so this file does not assign a grok model. | The comment must not contain the substring `model: grok`. Removing `*grok*` from `disallow_patterns`, or setting a node model to a grok id, fails TC-912 and TC-310. | TC-912 |
| FR-1852 | Must | `validate_model_for_runner` validates model ids for a given runner (`src/model_policy.rs`). | Fast models are rejected for all runners. Sentinel `provider default` is allowed for every non-Cursor runner and rejected for Cursor. Grok models (`(?i)^grok-[a-z0-9][a-z0-9._-]*$`) are allowed for runners `grok` and `cursor`. AGY accepts any non-fast model id (SPEC-open-model-lists FR-3000). Opencode accepts `opencode/*-free`. Cursor accepts any non-fast model id. Codex accepts only `composer-2.5`. Custom agents validate against `allowed_models` regex if present. | Non-matching or disallowed models return `Err(String)`. | TC-1852 |
| FR-1853 | Must | Provider default model resolution per runner (`src/model_policy.rs` `default_model_for_runner`). | Cursor resolves to `Some("composer-2.5")`. All other runners (agy, codex, opencode, grok, custom) resolve to `None`, meaning provider default (omitting `--model` on CLI execution). | Cursor never falls back to provider default. | TC-1853 |
| FR-1854 | Must | Rejection error messages produced by `validate_model_for_runner` (`src/model_policy.rs`). | Rejection messages specify: `"fast models are blocked by policy: <id>"` for fast models; `"model <id> is not allowed for <runner>; only grok and cursor runners accept grok models"` for misrouted grok models; `"model <id> is not allowed for grok; only grok-* models without fast are permitted"` for non-grok models on grok; `"model provider default is not allowed for cursor; only composer-2.5 is permitted"` for provider default on Cursor; `"model <id> is not allowed for <runner> (allowed_models = <regex>)"` for custom runners. | Empty model id returns `"model id must not be empty"`. | TC-1854 |
| FR-2180 | Must | Built-in Cursor runner accepts non-fast models (`src/model_policy.rs`). | `validate_model_for_runner("cursor", model)` accepts any non-empty, non-fast model id, including `grok-*`, `claude-sonnet-5-5-*`, `claude-opus-*`, `gemini-4-neon-*`, flash ids such as `gemini-3.8-flash-medium`, `composer-2.5`, etc. (owner decision 2026-11-29: every Cursor model except `*-fast`). User config, custom agent `allowed_models`, or catalog choices govern what is offered. | Empty model id or any model id containing `fast` returns `Err(String)`. | TC-2180 |
| FR-2181 | Must | Rejection of fast models on Cursor and Grok runners (`src/model_policy.rs`). | Any model id containing case-insensitive `fast` is rejected for Cursor and Grok. | Returns `Err("fast models are blocked by policy: ...")`. | TC-2181 |
| FR-2182 | Must | Cursor argv generation preserves selected models and defaults to composer-2.5 (`src/agent/cursor.rs`). | `configure_command` with `None` or invalid model passes `--model composer-2.5`. When a valid model (such as `grok-4.7`) is selected, it passes `--model grok-4.7` without replacing it. | Disallowed/fast models fall back to `composer-2.5`. | TC-2182 |

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-310 | FR-310 | integration | repository files | scan | composer-only | `cargo test tc_310_graph_agent_definitions_use_composer_only`; `dmuxai_graph_yaml_declares_composer_only_policy`; `mission_doc_states_composer_policy` |
| TC-311 | FR-311 | unit | model ids | validate | only composer-2.5 passes | `cargo test tc_311_only_composer_2_5_is_allowed`; `validate_rejects_fast_and_foreign_models`; `validate_rejects_fast_and_non_composer_models` |
| TC-312 | FR-312 | unit | AGY + F2 Gemini Flash | submit | AGY request model = F2 model | `cargo test user_selected_agy_model_wins_over_graph_default` |
| TC-313 | FR-313 | unit | no F2 selection | submit to Cursor / AGY | composer-2.5 only on Cursor | `cargo test tc_313_graph_default_model_only_applies_to_cursor` |
| TC-314 | FR-314 | unit | runner-aware policy | validate per runner | AGY accepts flash and other non-fast ids; opencode free ids stay runner-specific | `cargo test tc_314_runner_aware_policy_allows_agy_flash_only_on_agy` |
| TC-315 | FR-314 | unit | opencode runner; `/graph override` | validate free/non-free model | free allowed, others rejected | *proposed*: `opencode_policy_allows_free_models_only`, `graph_override_validates_runner_policy` |
| TC-910 | FR-910 | unit | Ids `composer-2.5`, `composer-2.5-fast`, `grok-4.7-build-fast`, `gemini-3.8-flash-medium`, `gemini-3-flash-fast`, `opencode/glm-5.3-flash-free`, `opencode/glm-fast-free` | `validate_model_for_runner` for cursor, agy, opencode, grok, and codex | Every id containing `fast` is an error on every runner; flash and free ids that do not contain `fast` stay allowed on their runners; `composer-2.5` stays allowed on cursor | `src/model_policy.rs` `tc_910_fast_models_are_rejected_for_every_runner` |
| TC-911 | FR-911 | unit | `grok-4.7`, `grok-4.6`, `Grok-4.7`, `composer-2.5`, `grok`, `opencode/glm-5.3-flash-free` | `validate_model_for_runner` with runner `grok`, `GROK`, `cursor`, `agy`, `codex`, `opencode` | `grok-*` without `fast` passes only for runner `grok`; cursor still accepts `composer-2.5` and rejects `grok-4.7`; grok rejects `composer-2.5` with an empty registry | `src/model_policy.rs` `tc_911_grok_models_are_allowed_only_for_the_grok_runner` |
| TC-912 | FR-912 | integration | `docs/dmuxai-graph.yaml` | Read the file | `allowed_only: composer-2.5` remains; `disallow_patterns` still lists `*grok*`; no node line is `model: grok`; the comment above `disallow_patterns` names the grok runner and says the file stays composer-2.5 | `tests/model_policy_repo.rs` `tc_912_dmuxai_graph_yaml_keeps_grok_disallow_and_explains_why` |
| TC-1852 | FR-1852 | unit | runner and candidate model ids | `validate_model_for_runner` | model policy per runner enforced; fast rejected; runner-specific allowed | `src/model_policy.rs` `fast_models_are_rejected_for_every_runner`, `grok_models_are_allowed_only_for_the_grok_runner`, `runner_aware_policy_allows_agy_flash_only_on_agy` |
| TC-1853 | FR-1853 | unit | runner names ("cursor", "grok", "agy", "opencode", "codex") | `default_model_for_runner` | Cursor returns Some("composer-2.5"); other runners return None | `src/model_policy.rs` `tc_1461_default_model_for_runner_is_per_runner` |
| TC-1854 | FR-1854 | unit | disallowed models per runner | `validate_model_for_runner` error strings | error message matches exact diagnostic phrasing | `src/model_policy.rs` `fast_models_are_rejected_for_every_runner`, `grok_models_are_allowed_only_for_the_grok_runner` |
| TC-2180 | FR-2180 | unit | `grok-4.7`, `grok-4.7-high`, `claude-sonnet-5-5-high` on Cursor | `validate_model_for_runner` with runner `cursor` | Cursor accepts any non-fast model id | `src/model_policy.rs` `tc_2180_cursor_accepts_non_fast_models` |
| TC-2181 | FR-2181 | unit | `grok-4.7-build-fast`, `composer-2.5-fast`, fast model ids on Cursor and Grok | `validate_model_for_runner` with runners `cursor` and `grok` | `fast` models blocked by policy | `src/model_policy.rs` `tc_2181_cursor_and_grok_reject_fast_models` |
| TC-2182 | FR-2182 | unit | Cursor configure_command with None and Some("grok-4.7") | argv generation | Unset defaults to composer-2.5; grok-4.7 reaches argv without being replaced | `src/agent/cursor.rs` `tc_2182_cursor_defaults_to_composer_and_preserves_selected_grok` |

## 6. Data, integration, and safety contracts

- Model ids are passed to CLIs as argv, never interpolated into a shell.
- `docs/dmuxai-graph.yaml` node models stay `composer-2.5`. The grok amendment adds a comment on `disallow_patterns` and does not add a grok model (FR-912). The comment immediately above `disallow_patterns` is:

```yaml
  # This repo graph stays composer-2.5 on every node. Runtime policy allows
  # ^grok- models on the grok runner only (SPEC-model-policy FR-911).
  # *grok* stays here so this file does not assign a grok model.
```

## 7. Implementation plan

Shipped rows stay as they are. FR-910..FR-912 and TC-910..TC-912 are implemented with the grok runner: [PLAN-grok-runner.md](../plans/PLAN-grok-runner.md) and [TASKS-grok-runner.md](../tasks/TASKS-grok-runner.md). TC-315 remains proposed.

## 8. Review and test exit criteria

- All non-proposed TCs pass. TC-315 stays proposed until an opencode override test is added.
- TC-910, TC-911, and TC-912 pass. The grok runner is implemented (SPEC-grok-runner).
- `cargo test --test model_policy_repo` still passes after the yaml comment lands.
