# SPEC: Headless plan-gate text output

Status: implemented
Owner: dmuxai
Created: 2026-12-09
Baseline: `e12dd0c`
Related: #481, parent [SPEC-plan-gate](SPEC-plan-gate.md) (FR-947 exit 7), [SPEC-graph-plan-approval-269](SPEC-graph-plan-approval-269.md) (FR-2545, FR-2546), [SPEC-board-intake](SPEC-board-intake.md) (FR-3860)

## 1. Problem

A headless graph run that stops at the plan approval gate (exit 7), for example `dmuxai run "research and implement feature z" --graph --plan-only --no-grill`, prints only the step jobs and `error: approval required (headless)`. The `plan_hash` needed by `--approve-plan-id` is only in JSON. Step lines have no id, role, or runner. A one-step fallback plan (`plan_source: "fallback"`, `planner_error` set) is not labeled in text mode. That exit 7 JSON has `error_kind: null`.

Today non-JSON `run` prints `outcome.text` on stdout and, when the run is not ok, `error: {error}` on stderr (`run_and_report` in `src/cli.rs`). At this gate `outcome.text` is the jobs joined by newlines (`headless_plan_text` in `src/app.rs`). `--approve-plan-id` requires `--graph` and the same prompt as the saved plan (a different prompt is exit 2). The prompt is the positional argument or `-` with the prompt on stdin.

## 2. Decisions

| ID | Topic | Decision |
| --- | --- | --- |
| D-4760 | Where | Text mode only, in the non-JSON branch of `run_and_report`. Do not change the JSON `text` value (it stays one job per line). Do not add a JSON field. No new flag, no MCP change, no GitHub Actions change. |
| D-4761 | Which runs | Print the block only when `error` is `approval required (headless)` and `plan_hash` is set. That is the plan gate. Set `error_kind` to `plan_approval_required` only in the `AwaitingApproval` arm of `headless_idle_action` (the arm that calls `headless_plan_text` today). Do not set it inside `headless_outcome_exit_7`. |
| D-4762 | Other exit 7 | The sensitive gate uses a different error string, sets `error_kind` `sensitive_gate`, and does not set `plan_hash`. Leave it. An agent that stops at its own plan review (FR-2121, `HEADLESS_PLAN_ONLY_NOTE`, `error_kind` `policy`) does not set `plan_hash`. Leave it. Grill resume that already has a pending plan uses the same error string and sets `plan_hash`, so it shares the text printer and gets the same block; its `error_kind` stays null because it is not the `AwaitingApproval` arm. |
| D-4763 | Streams | Diagnostics stay on stderr. Write the fallback warning to stderr first, then the plan block to stdout, then the existing `error: approval required (headless)` to stderr. JSON mode prints neither the warning nor the plan block. |
| D-4764 | Approve line | The saved prompt must match on `--approve-plan-id`, but the line does not echo it. The line is exactly `approve: dmuxai run <prompt> --graph --approve-plan-id <hash>` with the literal placeholder `<prompt>` and the 16-hex hash. The operator substitutes the original prompt, or passes `-` and that prompt on stdin. Do not add `--plan-only`, `--no-grill`, `--approve-plan`, or `--json`. |
| D-4765 | Steps | One stdout line per step, revision order, including an empty job: `<id>  <role>  <runner>/<model>  <job>` with two spaces between fields. Model is the step's model, or `-` when missing or blank. The job is `mask_sensitive_tokens` first, then newlines and tabs become spaces, then longer than 120 Unicode scalar values is cut to 119 plus `…` (U+2026). `N` in the plan line is the step count, and the word is always `steps`. |

No open questions.

## 3. Scope

- In scope: non-JSON plan-gate stdout/stderr as in D-4763..D-4765; JSON `error_kind` `plan_approval_required` on that gate only; one sentence in the README **Headless `dmuxai run`** paragraph; one `CHANGELOG.md` `## Unreleased` / `### Fixed` line.
- Non-goals: new flags; MCP or GitHub Actions edits; changing `--approve-plan-id` matching, pending-file format, or exit codes; TUI or dashboard approval UI; sensitive-gate copy; the FR-2121 agent plan-review outcome; adding an `AgentErrorKind` variant; rewriting JSON `text`, `plan`, `plan_hash`, `plan_source`, or `planner_error`.

## 4. Requirements

| ID | Priority | Requirement |
| --- | --- | --- |
| FR-4760 | Must | Given a non-JSON headless run that stops at the graph plan gate with a `plan_hash` (including `dmuxai run --graph --plan-only`), stdout is, in order, `plan <hash> (<N> steps)`, one line per step (FR-4761), and `approve: dmuxai run <prompt> --graph --approve-plan-id <hash>` (D-4764). Stderr ends with `error: approval required (headless)`. The old job-only stdout is not also printed. The prompt text is not printed on the approve line. README, in the **Headless `dmuxai run`** paragraph, gains: text output shows the plan hash, one line per step, and `approve: dmuxai run <prompt> --graph --approve-plan-id <hash>`; JSON `error_kind` is `plan_approval_required`. CHANGELOG `## Unreleased` / `### Fixed` gains: Headless plan gate (exit 7) text output now shows the plan hash, step ids/runners, the approve command and a warning for fallback plans; JSON sets error_kind `plan_approval_required` (#481). |
| FR-4761 | Must | Each step line is `<id>  <role>  <runner>/<model>  <job>` (D-4765). A job containing a secret that `mask_sensitive_tokens` already redacts (for example `sk-` plus 10 or more token characters) does not appear in the line. A job longer than 120 scalar values, or a job that contains a newline, is one physical line of at most 120 scalar values. |
| FR-4762 | Must | When `plan_source` is `fallback`, stderr contains `warning: planner failed; this is a one-step fallback plan: <planner_error>` before the plan block, using the same masked `planner_error` as JSON, flattened to one line. When `planner_error` is absent the warning has no colon suffix. When `plan_source` is `planner`, that warning is absent. `N` counts the printed steps, including spec-first steps added on top of the one-step fallback. |
| FR-4763 | Must | JSON for that same plan gate keeps every existing field and value except `error_kind`, which is the string `plan_approval_required` (not null). `ok` is false, `exit_code` is 7, `error` is `approval required (headless)`, and `plan_hash`, `plan`, `plan_source`, and `planner_error` follow FR-3860 as today. Sensitive-gate exit 7 stays `error_kind` `sensitive_gate`. The FR-2121 agent plan-review exit 7 stays `error_kind` `policy` and its current error string. Grill-resume exit 7 that shares the text printer keeps `error_kind` null (D-4762). |

## 5. Acceptance scenarios and test design

Test plan. Integration tests sit next to the existing headless plan / exit 7 tests. `tests/cli.rs` already runs `fake-agent.sh` (`plan_gate_config`). `tests/headless_fallback_plan.rs` already runs `dmuxai run --graph --plan-only` and a planner that fails. `tests/graph_orchestration.rs` has no `--plan-only` fixture; do not add one there. A pure formatter, if added for D-4765, gets the unit test named below. Do not set `CARGO_TARGET_DIR`.

| ID | Covers | Test |
| --- | --- | --- |
| TC-4760 | FR-4760 | `tests/cli.rs` `tc_4760_plan_gate_text_prints_hash_and_approve`: `plan_gate_config("plan")`, non-JSON `run --graph --plan-only` (spec-first off, as that sandbox already is). Exit 7. Stdout contains `plan <hash> (<N> steps)` and `approve: dmuxai run <prompt> --graph --approve-plan-id <hash>` with that hash, and does not contain the prompt. Stderr contains `error: approval required (headless)`. The same test reads README and CHANGELOG for the FR-4760 sentences. |
| TC-4761 | FR-4761 | `tests/cli.rs` `tc_4761_plan_gate_step_lines_show_id_role_runner`: the same fixture's stdout contains `step-1  research  fake/-  Gather context for the request` and `step-2  implement  fake/-  Apply the requested change` (fake-agent plan JSON has no model). Unit test `tc_4761_plan_gate_line_clips_job_and_masks_secrets` next to the formatter: a newline in the job stays one line, a job longer than 120 scalar values is cut with a final `…`, and `sk-ant-secret1234567890abcdef` is not present. |
| TC-4762 | FR-4762 | `tests/headless_fallback_plan.rs` `tc_4762_fallback_plan_text_warns`: the existing fail-fast planner, non-JSON `run --graph` (or `--plan-only`) on the complex prompt. Stderr contains `warning: planner failed; this is a one-step fallback plan:` plus the masked `planner_error`, and does not contain `sk-ant-secret1234567890abcdef`. A planner-sourced plan's stderr does not contain `planner failed`. |
| TC-4763 | FR-4763 | `tests/cli.rs` or `tests/headless_fallback_plan.rs` `tc_4763_plan_gate_json_error_kind`: `--json` plan gate has `error_kind` `plan_approval_required`, `error` `approval required (headless)`, exit 7, and the same `plan_hash` / `plan` / `plan_source` / `planner_error` rules as today. `run_sensitive_gate_exits_7_headless` still sees `sensitive_gate`. No new assertion is required on the FR-2121 test beyond it still expecting `policy` and `HEADLESS_PLAN_ONLY_NOTE`. |

Implement-step checks, after the code exists: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test --lib tc_476`, `cargo test --test cli`, `cargo test --test headless_fallback_plan`, `cargo test --test graph_orchestration`, and `cargo test --test spec_index`.
