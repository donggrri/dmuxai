# REVIEW: Consolidate human gates into interview confirmation

Related: [SPEC-consolidate-human-gates](../specs/SPEC-consolidate-human-gates.md), GitHub #519.

## Spec compliance

| ID | Met | Evidence |
| --- | --- | --- |
| FR-5140 | yes | Confirmation card lists the SPEC summary, execution plan, and runner. Default confirm leaves `awaiting_approval` and `awaiting_spec_review`. Headless confirm exits 0 with `Execution started without another approval stop.` |
| FR-5141 | yes | `strict_review` and a revision note stay at `awaiting_approval`. The revision text is in the doc-write prompt. `tc_3908` opts into strict review and still requires both gates before implement. `tc_3912` uses `interview confirm --strict-review` and still exits 7. |
| UX-5142 | yes | `canConfirm: false` hides Confirm. Confirm stage title is `Confirm interview & plan` with Confirm, Cancel, and a revision field. |
| UX-5143 | yes | Badge labels are Interview, Confirm Plan, Plan Approval, SPEC Review. A duplicated `awaiting_interview` summary does not repeat in the status detail. The stepper uses the same labels. |
| UX-5144 | yes | Display text is `Confirmed SPEC <path>`. `interview_spec_binding` still reads the stored job. |
| NFR-5145 | yes | Helpers are in `editors/vscode/lib/gateUx.js`. That file does not use `innerHTML`. `--strict-review` parses on `run` and `todo run`. No new MCP tool. |
| BR-5146 | yes | A non-interview plan still stops at `awaiting_approval` with no graph session. `--plan-only` interview resume in `tc_3912` still exits 7. |
| UX-5147 | yes | Send clears the interview input. Rendering `next: confirm` after answers also clears it, so Confirm posts an empty revision. A revision typed on the confirm stage is posted and then cleared. |

## Non-goals

No new MCP tool, no `.cursor/mcp.json`, no workflow file change. Sensitive-step gates are unchanged. The stored interview spec job is unchanged.

## Commands

```text
node --test editors/vscode/test/*.test.js
  91 pass, 0 fail

python3 scripts/check-spec.py --all
  SPEC CHECK --all: 153 specs, 153 pass, 0 fail

python3 scripts/check-spec.py docs/specs/SPEC-consolidate-human-gates.md
  SPEC CHECK: PASS

bash scripts/check-spec.sh docs/specs/SPEC-consolidate-human-gates.md
  SPEC CHECK: PASS

python3 scripts/check-tc-links.py
  TC LINKS: 1810 defined, 1677 strong, 0 comment-only, 133 allowlisted, 0 orphan, 0 undefined-test, 0 stale

cargo +stable fmt --check
  pass

cargo +stable clippy --locked --all-targets --all-features -- -D warnings
  pass

cargo +stable test --locked --lib
  1181 passed, 1 ignored

cargo +stable test --locked --test editor_cursor
  72 passed, 1 ignored (tc_5013 needs Cursor GUI)

cargo +stable test --locked --test headless_interview
  9 passed, including tc_3912, tc_3913, tc_3919, tc_5140_headless_confirm_executes

cargo +stable test --locked --bin dmuxai tc_1771
  1 passed
```

## Residual risk

- A default headless confirm now runs the graph. A sensitive keyword in the prompt can still exit 7 at that gate. That is intentional.
- `interview confirm` on a machine without the selected runner will try to execute and can fail the run instead of stopping at plan approval. `--strict-review` restores the old stop.
- The web board and session cards were updated in source. `tests/web_board_e2e.rs` is `#[ignore]` and was not executed in a browser.
- The sidebar keeps one interview textarea for answers and confirm. The composer clears it on Send and on a phase change. A confirm-stage poll does not clear a revision the human is still typing.

## Rollback

Revert the commit. New interview JSON fields default off, so older binaries ignore them. No migration.
