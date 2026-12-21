# REVIEW: Spec-first casual-chat exemption and pre-SPEC confirmation

Status: complete
Spec: `docs/specs/SPEC-spec-first-confirm.md` (#511)
Date: 2026-12-21

## Spec compliance

| ID | Result | Evidence |
| --- | --- | --- |
| FR-5110 | Met | Casual chat uses positive thanks/farewell/small-talk signals. `board plan runs as approved` and `make the sidebar darker` are not chat. TC-5110, TC-5122 |
| FR-5111 | Met | 4+ word casual chat is exempt on every triage source; headless `--agent` stays one plain turn; no `SPEC-*.md`. TC-5111 |
| FR-5112 | Met | Interactive write request, including `/plan`, asks `이 요청으로 SPEC을 작성하고 기능 구현을 진행할까요?` and starts no graph. TC-5112, TC-5118 |
| FR-5117 | Met | A slash command clears a pending SPEC confirmation so a later `yes` does not resume the stale request. TC-5117 |
| FR-5118 | Met | Interactive `/plan` asks before planning; headless `/plan` does not ask. TC-5118 |
| FR-5113 | Met | Positive replies start `spec-1 → step-1 → test-1`. `아니` / `좀만 나중에` / `cancel` write no SPEC. `그냥 설명만 해줘` and `SPEC 없이 바로 구현해줘` run a plain turn after async judge completion. `아니 바로 구현하지 마` cancels. TC-5113, TC-5114, TC-5119, TC-5122 |
| FR-5120 | Met | New and conversation switch clear a pending SPEC confirmation. TC-5120 |
| FR-5121 | Met | Cancel clears a pending SPEC confirmation and records the cancel notice. TC-5121 |
| FR-5114 | Met | `/spec implement x` and headless write runs skip the question and keep the three-step graph. Empty `/spec` prints usage. TC-5115 |
| UX-5115 | Met | Confirmation and outcome system lines are asserted in TC-5112..TC-5114 |
| NFR-5116 | Met | No MCP tool added; `/spec` listed with dashboard parity. TC-5116, `tests/editor_cursor.rs` `tc_5012_mcp_tool_list_unchanged` |

Non-goals held: default `spec_first` unchanged; no `.github/workflows/*` edits; no `.cursor/mcp.json`; no new MCP tools; `please verify the release notes` remains a write run.

## Residual risks

- Chat detection now treats no-write-verb prompts without work-intent signals as casual chat. A work-like prompt that uses none of those signals can still be classified as chat. Interactive confirmation still blocks the SPEC write until the user answers.
- Planner/board spec-first insertion still follows the plan's write steps. Chat-intent is applied at prompt routing, not by rewriting an already approved plan hash.
- Confirmation replies are a fixed phrase list. An unlisted yes/no keeps the pending question.
- Pending confirmation is in-memory for the live session and is not restored after restart.
- `cargo clippy --all-targets --all-features -- -D warnings` still fails on pre-existing lints in `src/term/serial.rs`, `src/agent_api.rs`, `src/fanout_worktree.rs`, `src/graph/spec_review.rs`, and `src/plugins`. Touched files are clippy-clean.
- This VM has a directory named `/agent`, so `first_token_is_path("/agent")` is true and slash-command tests that type `/agent` fail on unmodified `main` as well. Those failures are environmental.

## Intentionally untested

- Live TUI / Cursor sidebar click-through: covered by app-state tests for the same `submit_prompt` path the web composer uses.
- Live provider smoke: skipped, not passed.

## Test evidence

```text
cargo fmt --check
  pass

cargo test --locked --lib
  1179 passed; 0 failed; 1 ignored

cargo test --locked --bin dmuxai tc_511 -- --test-threads=1
  9 passed (tc_5111..tc_5119)

cargo test --locked --bin dmuxai tc_512 -- --test-threads=1
  3 passed (tc_5120..tc_5122)

cargo test --locked --bin dmuxai tc_3715
  1 passed

cargo test --locked --bin dmuxai
  838 passed; 8 failed; 6 ignored
  Failures are the pre-existing `/agent` path collisions listed above, reproduced on unmodified main.

cargo test --locked --test <each tests/*.rs>
  all integration binaries passed (ignored browser/GUI cases unchanged)

cargo test --locked --test editor_cursor
  36 passed; 1 ignored

cargo test --locked --test spec_first_headless
  7 passed

python3 scripts/check-spec.py --all
  152 specs, 152 pass, 0 fail

python3 scripts/check-tc-links.py
  1762 defined, 1629 strong, 0 orphan, 0 undefined-test

bash scripts/check-spec.sh docs/specs/SPEC-spec-first-confirm.md
  PASS
```

## Rollback

Revert the commit. No SQLite or provider-protocol migration.
