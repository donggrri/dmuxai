# PLAN: Spec-first casual-chat exemption and pre-SPEC confirmation

Spec: `docs/specs/SPEC-spec-first-confirm.md` (#511)

## Approach

1. Add `is_chat_intent_prompt` next to `is_read_intent_prompt` in `src/graph/judge.rs`. A write verb makes it false. Otherwise true for conversational Korean/English acknowledgements, exclamations (`구나`, `네요`, trailing `!`), observations, and extra question forms (`궁금해`) that FR-1640 does not already catch.
2. `spec_first_exempt` returns true for chat-intent prompts on every triage source, including `Override`. Headless `--agent` then takes the existing plain-turn branch.
3. Production interactive apps (`new_with_prewarm`) enable pre-SPEC confirmation. Before a non-exempt write request starts the judge, `/direct`, or a one-node spec-first graph, hold the prompt and ask `이 요청으로 SPEC을 작성하고 기능 구현을 진행할까요?`. Unit-test apps built with `with_runtime` keep confirmation off so existing spec-first tests stay on the auto path; new tests turn the flag on.
4. The next plain submit is classified as positive, negative/defer, explain-only, or unclear. Positive resumes the held request. Negative/defer clears it. Explain-only resubmits the original prompt as a normal conversation turn.
5. Add `/spec <prompt>`: same selected-agent path as `/direct`, but skip confirmation. Headless `headless_run` never asks. Map `/spec` in dashboard parity like `/direct`.
6. Update README **Agent graph orchestration** and CHANGELOG `## Unreleased`.

## Risks and rollback

- Chat detector false positive: a write verb still wins, and `please verify the release notes` stays a write run.
- Chat detector false negative: residual risk recorded in the review; confirmation still blocks interactive SPEC writes.
- Existing unit tests: confirmation stays off unless a test enables it.
- Rollback: revert the commit. No SQLite or provider-protocol migration.

## Dependency order

Chat-intent helper → `spec_first_exempt` → confirmation state machine and `/spec` → tests → README/CHANGELOG.
