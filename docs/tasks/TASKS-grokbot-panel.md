# TASKS: Grokbot panel

Plan: [PLAN-grokbot-panel](../plans/PLAN-grokbot-panel.md). Spec: [SPEC-grokbot-panel](../specs/SPEC-grokbot-panel.md).

## PR 1 (merged, #445)

- [x] T1 — FR-4450, FR-4451: `--requester` / `--request-note` flags and env, validation, masking. Test: `cargo test tc_4450 tc_4451`
- [x] T2 — FR-4452: `runs list --requester`, `runs show`, `/api/runs`. Test: `cargo test tc_4452`

## PR 2

- [x] T3 — FR-4461: `[memory] trusted_requesters`, user config only. Test: `cargo test --lib tc_4461_trusted_requesters_user_only`
- [x] T4 — FR-4460, FR-4462: entry ids, lane add/edit/remove, atomic write, lane log, validation. Test: `cargo test --lib tc_4462_lane_validation`
- [x] T5 — FR-4459: `dmuxai memory context|search|list|pending|propose`, `proposedBy`. Test: `cargo test --test memory_cli tc_4459`
- [x] T6 — FR-4460, FR-4461, FR-4462: lane CLI, refusals, help text. Test: `cargo test --test memory_cli tc_4460 tc_4461 tc_4462`
- [x] T7 — FR-4463: lane writes reach the context block. Test: `cargo test --lib tc_4463_lane_write_in_context`
- [x] T8 — docs: API.md section, CHANGELOG. Test: `python3 scripts/check-spec.py --all`

## PR 3 (docs only, this PR)

- [x] T9 — Spec: plugin decision, scope, OQ-4456..OQ-4458, planned plugin behavior, section 6.1 requirements FR-4495..FR-4499. Test: `python3 scripts/check-spec.py --all`
- [x] T10 — Plan and tasks reordered for the plugin path. Test: `python3 scripts/check-tc-links.py`
- [x] T11 — `docs/GROKBOT.md` (loop, shared state base, memory rules, plugin note), VISION memory wording. Test: `python3 scripts/check-spec.py --all`
- [x] T12 — Requirements hand-off for the plugin work (spec section 6.1; copy in the owner's `_specs`).

## Plugin path (planned, order matters)

- [ ] T13 — Plugin runtime (SPEC-plugins PR 2a), owned by the plugin work.
- [ ] T14 — FR-4496, FR-4498, FR-4499: minimal read-only Host API, scoped capability token, plugin-server key, service launcher and lifecycle (SPEC-plugins PR 5 subset), new `GET /api/memory/pending`. Tests: `tc_4496_host_scope`, `tc_4498_token_isolation`, `tc_4499_failure_isolation`.
- [ ] T15 — FR-4497: panel slot (`[[panels]]` registry, proxy, panel ticket, sandboxed iframe, navigate message). Test: `tc_4497_panel_slot` and the Playwright sandbox check.
- [ ] T16 — FR-4495, FR-4453..FR-4458, NFR-4464, NFR-4465, FR-4469: `plugins/grokbot/` plugin, official install, panel, `docs/GROKBOT.md` update. Tests: `tc_4495_grokbot_manifest` plus the plugin's own tests.

## Phase 2 (later)

- [ ] T17 — FR-4466, UX-4467, UX-4468.
