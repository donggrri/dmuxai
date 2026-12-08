# TASKS: waiting-decision board notify

Spec: [SPEC-board-waiting-alert.md](../specs/SPEC-board-waiting-alert.md) · Plan: [PLAN-board-waiting-alert.md](../plans/PLAN-board-waiting-alert.md)

- [x] T1 settings parse, default, clamp, `waiting_decision` filter — FR-4570, FR-4571 — `cargo test --lib tc_4570`
- [x] T2 scan, payload, fired set, interview rounds — FR-4572..FR-4576, NFR-4570 — `cargo test --lib tc_4571` … `tc_4576`
- [x] T3 `--web` loop only, opt-in on the real launch — FR-4572 — `tc_4572` (`web` vs `serve`, default `start_server` does not spawn, `--web` opt-in does)
- [x] T4 README, API, CHANGELOG — FR-4577 — `cargo test --test spec_index tc_4577`
- [x] T5 pending spec reviews on the same alert — FR-4573..FR-4576, NFR-4570, FR-4577 — `cargo test --lib waiting_alert::tests::tc_45` and `cargo test --test spec_index tc_4577`
