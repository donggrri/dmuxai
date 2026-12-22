# TASKS: Unify gate input on the main chat composer

Related: [SPEC-unify-gate-composer](../specs/SPEC-unify-gate-composer.md), [PLAN](../plans/PLAN-unify-gate-composer.md).

- [x] UX-5180 / UX-5192 / TC-5180 / TC-5192 — Sidebar and full-view HTML have only `#input`. `node --test editors/vscode/test/gate-ux.test.js`
- [x] UX-5181 / TC-5181 — `#input` placeholder follows the active gate. Same node command.
- [x] UX-5182 / BR-5189 / TC-5182 — Send/Enter route `#input` to answers, confirm, plan, and SPEC review. Same node command.
- [x] UX-5183 / TC-5183 — Compact `yes`/`Confirm`/`Approve`/`Cancel` actions. Empty Confirm still confirms. Same node command.
- [x] UX-5184 / TC-5184 — Clear `#input` on Send and answers→confirm. Confirm poll keeps a typed revision. Same node command.
- [x] UX-5185 / TC-5185 — Answers card does not repeat Q1/Q2. Same node command.
- [x] FR-5186 / UX-5190 / TC-5186 / TC-5190 — No duplicate `SYSTEM` `Grill round` Q1/Q2 block; no `Ctrl+C cancels.` on that wait. `cargo test --locked --bin dmuxai tc_5186_5190`
- [x] FR-5187 / TC-5187 — Resume keeps the agent `**Q1**` reply. `cargo test --locked --bin dmuxai tc_4707 tc_5187`
- [x] NFR-5188 / TC-5188 — Gate rendering stays on DOM APIs; no new MCP tool. Same node command.
- [x] UX-5191 / TC-5191 — `#input` clears after gate send/confirm. Same node command.
- [x] Docs — README, CHANGELOG, review. Spec gates: `python3 scripts/check-spec.py --all` and `python3 scripts/check-tc-links.py`
