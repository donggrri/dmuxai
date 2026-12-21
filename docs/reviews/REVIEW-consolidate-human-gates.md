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

## Non-goals

No new MCP tool, no `.cursor/mcp.json`, no workflow file change. Sensitive-step gates are unchanged. The stored interview spec job is unchanged.

## Commands

```text
node --test editors/vscode/test/*.test.js
  63 pass, 0 fail

python3 scripts/check-spec.py --all
  SPEC CHECK --all: 152 specs, 152 pass, 0 fail

python3 scripts/check-spec.py docs/specs/SPEC-consolidate-human-gates.md
  SPEC CHECK: PASS

python3 scripts/check-tc-links.py
  TC LINKS: 1772 defined, 1639 strong, 0 comment-only, 133 allowlisted, 0 orphan, 0 undefined-test, 0 stale

cargo +1.89.0 fmt --check
  pass

cargo +1.89.0 test --locked --lib tc_514
  2 passed (tc_5140 card, tc_5144 human job)

cargo +1.89.0 test --locked --lib graph::interview
  6 passed

cargo +1.89.0 test --locked --lib graph::spec_first
  17 passed

cargo +1.89.0 test --locked --lib tc_3911
  tc_3911_dashboard_human_only_answers passed

cargo +1.89.0 test --locked --lib tc_4000
  tc_4000_interview_next_vocabulary_matches_server passed

cargo +1.89.0 test --locked --bin dmuxai -- tc_39
  10 passed, including tc_3904, tc_3908, tc_3915, tc_3916, tc_3918

cargo +1.89.0 test --locked --bin dmuxai -- tc_514
  4 passed (tc_5140, tc_5141, tc_5145, tc_5146)

cargo +1.89.0 test --locked --test editor_cursor
  47 passed, 1 ignored (tc_5013 needs Cursor GUI)

cargo +1.89.0 test --locked --test headless_interview
  9 passed, including tc_3912, tc_3913, tc_3919, tc_5140_headless_confirm_executes
```

The full `cargo test --locked --bin dmuxai` suite was not run. The filters above cover interview confirm, strict review, non-interview plan approval, and the headless interview file.

## Residual risk

- A default headless confirm now runs the graph. A sensitive keyword in the prompt can still exit 7 at that gate. That is intentional.
- `interview confirm` on a machine without the selected runner will try to execute and can fail the run instead of stopping at plan approval. `--strict-review` restores the old stop.
- The web board and session cards were updated in source. `tests/web_board_e2e.rs` is `#[ignore]` and was not executed in a browser.

## Rollback

Revert the commit. New interview JSON fields default off, so older binaries ignore them. No migration.
