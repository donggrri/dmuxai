# SPEC: Spec-first read-intent exemption

Status: draft
Owner: dmuxai
Created: 2026-12-08
Related: #478, SPEC-spec-first-workflow FR-3507 (parent), SPEC-plan-gate FR-1613, FR-1640

## 1. Problem

With `[workflow] spec_first = "full"` (the default), a read-only or chat prompt becomes the three-step graph `spec-1 → step-1 → test-1` and the spec step fails with `spec step did not write a spec under docs/specs`. Verified with a fake runner and a real runner:

- `dmuxai run "hi" --agent fake`, `dmuxai run "안녕하세요" --agent fake`, `dmuxai run "explain calc.py" --agent fake`, and the README example `dmuxai run "summarize this repo" --agent agy` all build that graph.
- Without `--agent`, the judge returns `simple` for `summarize how the add function works` (the judge prompt says simple includes a question), and the prompt is still not exempt.

`spec_first_exempt` in `src/app.rs` exempts only `is_question_prompt` (FR-1640) and a trivial prompt when `source == Heuristic`, `reason == "short prompt"`, and `is_trivial_prompt`. An explicit `--agent` or `/direct` run has `source == Override`, so even `hi` is not exempt. FR-3507 already says questions, greetings, and trivial prompts are exempt. This spec makes that true for these cases.

## 2. Decisions

| ID | Topic | Decision |
| --- | --- | --- |
| D-4680 | Read intent | Add `pub fn is_read_intent_prompt(text: &str) -> bool` in `src/graph/judge.rs` and export it from `src/graph/mod.rs` next to `is_question_prompt`. It is a pure function. Do not change `is_question_prompt` or any caller other than `spec_first_exempt`. |
| D-4681 | Question clause | `is_read_intent_prompt` is true when `is_question_prompt(text)` is true, before any write-verb check. A question that also contains a write verb stays exempt, matching today's FR-3507 question behavior. |
| D-4682 | Read opener | Otherwise true when the trimmed, ASCII-lowercased text starts with one of `explain`, `summarize`, `summarise`, `describe`, `show me`, `tell me`, `list`, `what's`, `can you explain`, `could you explain`, `can `, `could `, `do `, `did `, `should `, or the trimmed text contains one of `설명`, `요약`, `알려`, `뭐야`, `뭐지`, `무엇`, `어떻게`, `왜`, and the text has no write verb (D-4683). |
| D-4683 | Write verbs | On the ASCII-lowercased text, English verbs match as whole words at ASCII word boundaries (`write`, `create`, `fix`, `implement`, `edit`, `change`, `update`, `refactor`, `delete`, `remove`, `rename`, `save`, `generate`, `build`, `code`, `draft`, `add`), not as substrings, so `summarize the changes`, `explain the changelog`, and `list the prefixes` have no write verb. Korean verbs stay substrings: `수정`, `구현`, `추가`, `고쳐`, `고치`, `만들`, `삭제`, `저장`, `작성`, `바꿔`, `변경`, `리팩터`. `add` is not a raw substring (that would reject words such as `address`). A whole-word `add` does not count when the previous word is `the`, `a`, or `an` (for example `summarize how the add function works`); an imperative `add function …` and `explain and add tests` still count. |
| D-4684 | Trivial prompts | `spec_first_exempt` also exempts `is_trivial_prompt(prompt) && heuristic_route(prompt) == Route::Simple` for every triage source, including `Override` (`--agent`, `/direct`). `is_trivial_prompt("implement x")` is true and the heuristic route is `Simple`, which would hide TC-4683. A trivial prompt that contains a D-4683 write verb stays exempt only on the existing path `source == Heuristic && reason == "short prompt"` (FR-1613 / FR-3507, including `fix the typo`). On any other source, including `Override`, a trivial write prompt is not exempt. Greetings with no write verb (`hi`, `안녕하세요`, `thanks!`) are exempt on every source. |
| D-4685 | Exempt run shape | An exempt run keeps the single-turn behavior from before spec-first. It is not given a read-only turn policy, and no new flag, MCP field, or workflow mode is added. Headless `--agent` exemption is the existing plain `try_submit_to_agent` branch, not `submit_direct_run`. A judged simple run that is exempt stays one implement node inside `build_one_node_run` (no `three_step_plan`). |

No open questions. D-4683 and D-4684 are the readings that make TC-4680 through TC-4683 true together with FR-3507.

## 3. Scope

- In scope: `is_read_intent_prompt`; `spec_first_exempt` using that function and D-4684; one README sentence in **Agent graph orchestration** next to the headless `dmuxai run` paragraph; one CHANGELOG line under `## Unreleased` / `### Fixed`; unit and app tests named below.
- Non-goals: changing `is_question_prompt`, `simple_question_turn_active`, or FR-1640 read-only agy question turns; making exempt runs read-only; new flags; MCP changes; GitHub Actions changes; changing the default of `spec_first`; judging spec quality; sandboxing the agent.

## 4. Requirements

| ID | Priority | Requirement |
| --- | --- | --- |
| FR-4680 | Must | `is_read_intent_prompt` follows D-4680 through D-4683. Positives include a FR-1640 question, `explain calc.py`, `summarize this repo`, `summarise the diff`, `describe the module`, `show me the files`, `tell me about main`, `list the tests`, `what's going on`, `can you explain this`, `could you explain this`, a `can ` / `could ` / `do ` / `did ` / `should ` opener with no write verb, Korean text containing `설명`, `요약`, `알려`, `뭐야`, `뭐지`, `무엇`, `어떻게`, or `왜` with no write verb, `summarize how the add function works`, `summarize the changes`, `explain the changelog`, and `list the prefixes`. Negatives include `summarize this repo into docs/summary.md and save it`, `explain and fix the bug`, `list files then delete tmp`, `can you add function foo`, `implement x`, `fix the typo`, `hi`, `안녕하세요`, and empty or whitespace-only text. `hi` and `안녕하세요` are not read-intent; FR-4681 covers them. |
| FR-4681 | Must | With `spec_first = "full"`, `hi` and `안녕하세요` are one plain turn with no `spec-1` and no `test-1` for every triage source, including `Override` (`--agent` and `/direct`). The same is true of any other trivial prompt whose heuristic route is `Simple` and that has no write verb. README, in the **Agent graph orchestration** headless paragraph, gains this sentence: questions, greetings, short prompts and read-only requests (explain/summarize/list …, 설명/요약/알려줘 …) without a write verb run as one plain turn; pass `--no-spec-first` to force a plain turn. CHANGELOG `## Unreleased` / `### Fixed` gains: Spec-first no longer turns greetings, short prompts and read-only requests (explain, summarize, list, 설명, 요약) into a spec → implement → test graph, also with `--agent` (#478). |
| FR-4682 | Must | With `spec_first = "full"`, a judge-simple read request `summarize how the add function works` (not `--agent`, so the judge runs and returns `simple`) is one plain implement turn. The plan has no `spec-1` and no `test-1`. The run is not switched to a read-only policy. |
| FR-4683 | Must | With `spec_first = "full"` and triage source `Override` (`--agent` or `/direct`), the write prompt `implement x` is still the graph `spec-1` → `step-1` → `test-1` on the selected agent. `add function foo` and `build it` are not exempt on that source. A trivial write prompt on the existing heuristic short-prompt path (`fix the typo`, source `Heuristic`, reason `short prompt`) stays one implement node, as FR-3507 requires today. `--no-spec-first` and `spec_first = "off"` still force a plain turn for a write prompt. |

## 5. Acceptance scenarios and test design

| ID | Covers | Test |
| --- | --- | --- |
| TC-4680 | FR-4680 | `src/graph/judge.rs` `tc_4680_*`: positives and negatives from FR-4680, including Korean read requests and the three write-verb negatives. `is_question_prompt` tests (`tc_1640_is_question_prompt`) stay unchanged. |
| TC-4681 | FR-4681 | `src/app.rs` next to `tc_3507_trivial_short_prompt_exempt`, recording app as in `tc_3507_*`: `spec_first = "full"`, source `Override`, prompts `hi` and `안녕하세요`. `spec_first_exempt` is true and `build_one_node_run` has one implement node and no spec or test step. The headless `--agent` path sends one plain turn and does not call `submit_direct_run`. Headless `--agent` for `summarize how the add function works` submits one plain request and starts no graph. README and CHANGELOG sentences in FR-4681 are checked by reading those two files in review. |
| TC-4682 | FR-4682 | `src/app.rs` `tc_4682_*`, same harness as `tc_3505_simple_runs_three_steps`: judge returns `simple` for `summarize how the add function works`. The graph is one implement node, not `spec-1` → `step-1` → `test-1`. |
| TC-4683 | FR-4683 | `src/app.rs` `tc_4683_*`, same harness as `tc_3505_direct_run_three_step_graph`: `submit_direct_run("implement x", …, OverrideKind::Agent)` with `spec_first = "full"` yields node ids `spec-1`, `step-1`, `test-1`. `spec_first_exempt` is false for `add function foo` and `build it` on `Override`. Heuristic `fix the typo` with reason `short prompt` stays one node. |

Update an existing test only when it asserts that an `Override` greeting or a FR-4680 read-intent prompt becomes `spec-1` → `step-1` → `test-1`. `tc_3506_headless_agent_runs_graph` uses `implement feature` and must stay three steps. `tc_1680_single_node_graph_agent_failure_reports_agent_error_first` submits `hi` and asserts the agent error text, not the three-step shape.

Implement-step checks, after the code exists: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test --lib tc_468`, `cargo test --lib tc_350`, `cargo test --lib tc_164`, `cargo test --test spec_first_headless`, and `cargo test --test spec_index`. Do not set `CARGO_TARGET_DIR`.
