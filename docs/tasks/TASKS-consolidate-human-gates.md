# TASKS: Consolidate human gates into interview confirmation

Related: [SPEC-consolidate-human-gates](../specs/SPEC-consolidate-human-gates.md), [PLAN](../plans/PLAN-consolidate-human-gates.md).

- [x] FR-5140 / TC-5140 — Confirmation card lists SPEC summary, steps, and runner (`cursor-agent`, `agy`, `opencode`). Default confirm starts execution. `cargo test --locked --lib tc_5140`
- [x] FR-5141 / TC-5141 — Strict review and a revision note keep `awaiting_approval`, and the revision is in the doc-write prompt. `cargo test --locked --lib tc_5141`
- [x] BR-5146 / TC-5146 — A non-interview plan still waits at `awaiting_approval`. `cargo test --locked --lib tc_5146`
- [x] UX-5142 / TC-5142 — Answers hide Confirm. Confirm shows Confirm / Cancel and a revision field. `node --test editors/vscode/test/gate-ux.test.js`
- [x] UX-5143 / TC-5143 — Badge and stepper use Interview, Confirm Plan, Plan Approval, SPEC Review. Graph status does not repeat the phase. Same node command.
- [x] UX-5144 / TC-5144 — Plan card drops the internal spec instruction and keeps the binding parseable. `cargo test --locked --lib tc_5144` and the node file.
- [x] NFR-5145 / TC-5145 — `--strict-review` parses. Gate helper has no `innerHTML`. No new MCP tool. `cargo test --locked --bin dmuxai tc_5145` and the node file.
- [x] UX-5147 / TC-5147 — Send clears the interview input. Answers-to-confirm leaves Confirm with an empty revision. A confirm-stage revision is still posted. `node --test editors/vscode/test/gate-ux.test.js`
