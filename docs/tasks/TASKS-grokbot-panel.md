# TASKS: Grokbot panel

Plan: [PLAN-grokbot-panel](../plans/PLAN-grokbot-panel.md). Spec: [SPEC-grokbot-panel](../specs/SPEC-grokbot-panel.md).

## PR 1 (merged, #445)

- [x] T1 — FR-4450, FR-4451: `--requester` / `--request-note` flags and env, validation, masking. Test: `cargo test tc_4450 tc_4451`
- [x] T2 — FR-4452: `runs list --requester`, `runs show`, `/api/runs`. Test: `cargo test tc_4452`

## PR 2 (this PR)

- [ ] T3 — FR-4461: `[memory] trusted_requesters`, user config only. Test: `cargo test --lib tc_4461_trusted_requesters_user_only`
- [ ] T4 — FR-4460, FR-4462: entry ids, lane add/edit/remove, atomic write, lane log, validation. Test: `cargo test --lib tc_4462_lane_validation`
- [ ] T5 — FR-4459: `dmuxai memory context|search|list|pending|propose`, `proposedBy`. Test: `cargo test --test memory_cli tc_4459`
- [ ] T6 — FR-4460, FR-4461, FR-4462: lane CLI, refusals, help text. Test: `cargo test --test memory_cli tc_4460 tc_4461 tc_4462`
- [ ] T7 — FR-4463: lane writes reach the context block. Test: `cargo test --lib tc_4463_lane_write_in_context`
- [ ] T8 — docs: API.md section, CHANGELOG. Test: `python3 scripts/check-spec.py --all`

## PR 3 (planned)

- [ ] T9 — FR-4453..FR-4455, NFR-4464: `GET /api/grokbot`.
- [ ] T10 — UX-4456, UX-4457, FR-4458: Grokbot button and panel.
- [ ] T11 — NFR-4465, FR-4469: no-MCP-change check, `docs/GROKBOT.md`, shared state base recipe, VISION memory wording.

## Phase 2 (later)

- [ ] T12 — FR-4466, UX-4467, UX-4468.
