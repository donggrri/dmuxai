# REVIEW: Unify gate input on the main chat composer

Status: complete
Related: [SPEC-unify-gate-composer](../specs/SPEC-unify-gate-composer.md), GitHub #524.

## Spec compliance

| ID | Met | Evidence |
| --- | --- | --- |
| UX-5180 | yes | `sidebar.html` has one `<textarea>`, `#input`. Gate-card textareas are gone. TC-5180 |
| UX-5181 | yes | `#input` placeholder follows answers, confirm, plan, SPEC review, and idle chat. TC-5181 |
| UX-5182 | yes | Send/Enter route `#input` to interview answer, confirm revision, plan feedback, or SPEC feedback. TC-5182 |
| UX-5183 | yes | Compact `yes`/Cancel, Confirm/Cancel, Approve/Cancel. Empty Confirm still confirms. TC-5183 |
| UX-5184 | yes | Send and answers→confirm clear `#input`. A confirm-stage poll keeps a typed revision. TC-5184, TC-5147 |
| UX-5185 | yes | Answers card body is empty; agent questions stay in the chat stream. TC-5185 |
| FR-5186 | yes | A waiting round keeps the agent `**Q1**` reply and does not emit `Grill round`. TC-5186 |
| FR-5187 | yes | Resume and same-conversation reload keep `**Q1**` and add no `Grill round` block. TC-4707, TC-5187 |
| NFR-5188 | yes | Gate helpers and sidebar rendering stay on DOM APIs. No new MCP tool. TC-5188 |
| BR-5189 | yes | Interview, plan, and SPEC review endpoints are unchanged. TC-5189, TC-3910 |
| UX-5190 | yes | Waiting-round system text does not include `Ctrl+C cancels.` TC-5190 |
| UX-5191 | yes | `#input` clears after gate send/confirm; host posts `clearInput` after confirm. TC-5191 |
| UX-5192 | yes | Full view loads the same `sidebar.html` composer. TC-5192 |

## Non-goals

No new MCP tool, no `.cursor/mcp.json`, no workflow file change. Web dashboard grill cards in `src/web/assets/session.js` are unchanged. Interview answer/confirm/cancel HTTP endpoints are unchanged.

## Commands

```text
node --test editors/vscode/test/*.test.js
  100 pass, 0 fail

python3 scripts/check-spec.py --all
  SPEC CHECK --all: 154 specs, 154 pass, 0 fail

python3 scripts/check-spec.py docs/specs/SPEC-unify-gate-composer.md
  SPEC CHECK: PASS

bash scripts/check-spec.sh docs/specs/SPEC-unify-gate-composer.md
  SPEC CHECK: PASS

python3 scripts/check-tc-links.py
  TC LINKS: 1823 defined, 1690 strong, 0 comment-only, 133 allowlisted, 0 orphan, 0 undefined-test, 0 stale

cargo fmt --check
  pass

cargo clippy --locked --all-targets --all-features -- -D warnings
  pass

cargo test --locked --lib
  1181 passed, 1 ignored

cargo test --locked --test editor_cursor
  82 passed, 1 ignored (tc_5013 needs Cursor GUI)

cargo test --locked --test headless_interview
  9 passed

cargo test --locked --bin dmuxai
  850 passed, 8 failed, 6 ignored
```

The eight `--bin dmuxai` failures are environmental: this VM has a directory named `/agent`, so `first_token_is_path("/agent")` is true and slash-command tests that type `/agent` fail. They are unrelated to this change. Grill/interview subsets `tc_390`, `tc_391`, `tc_4707`, `tc_5140`, `tc_5141`, `tc_5186_5190`, `tc_5187`, and `tc_3910` passed.

## Residual risk

- Plan and SPEC review `Cancel` posts the existing `reject` decision. Humans who previously used a separate Reject button now use Cancel.
- If an interview round is waiting and the agent reply is missing from the transcript, a short waiting line is shown without repeating Q1/Q2.
- Live Cursor sidebar click-through was not run in this environment. Node tests cover markup, routing helpers, and source wiring.
- The web dashboard still has its own interview textarea; that surface is out of scope.

## Rollback

Revert the commit. No interview JSON, SQLite, MCP, or workflow migration is involved.
