# TASKS: Grill interview before planning

- [x] T1 — Interview record, store, prompts (FR-3902, FR-3904, FR-3916, NFR-3900; `cargo test --lib tc_3903 tc_3905 tc_3918`)
- [x] T2 — Built-in grilling skill (FR-3901, FR-3915; `cargo test --lib tc_3902`, `cargo test --bin dmuxai tc_3916`)
- [x] T3 — TUI trigger, panel, confirm/cancel, both gates (FR-3900, FR-3903, FR-3907, FR-3909, FR-3914; `cargo test --bin dmuxai tc_3900 tc_3901 tc_3904 tc_3908 tc_3910`)
- [x] T4 — SPEC+PLAN doc write and hash binding (FR-3905, FR-3908; `cargo test --lib tc_3906 tc_3909`)
- [x] T5 — Docs linked on run, `runs show` and board work session (FR-3906; `cargo test --lib tc_3907`)
- [x] T6 — Dashboard human-only answers, serve view-only (FR-3910; `cargo test --lib tc_3911`)
- [x] T7 — Headless exit 8 and `interview` CLI (FR-3911, FR-3913, FR-3914; `cargo test --test headless_interview tc_3912 tc_3913`)
- [x] T8 — Board intake exit 8 → interviewing (FR-3912, INT-3900; `cargo test --lib tc_3914`)
- [x] T9 — Human-only CLI/MCP/HTTP (FR-3913; `cargo test --bin dmuxai tc_3915`)
- [x] T10 — `runs show` and `board wait --any` see interview events (INT-3900; `cargo test --bin dmuxai tc_3917`)
- [x] T11 — Manager-bot relay path end to end (FR-3917; `cargo test --test headless_interview tc_3919`)
- [x] T12 — `docs/API.md`, `CHANGELOG.md`, amendment notes (`bash scripts/check-spec.sh` on changed specs, `cargo test --test spec_index`)
- [x] T14 — Board path FR-3917 (4)–(5): `board run` refused before Plan review, waits on Spec review, implement bound to the approved SPEC hash, a later SPEC edit fails closed; the gate binds only reviewed SPEC content (FR-3907, FR-3908, FR-3917; `cargo test --test headless_interview tc_3919`, `cargo test --lib tc_3909`)
- [x] T15 — Relays require `--round` / MCP `round` (missing → exit 2, stale → exit 4); `interview_requested` carries the round (FR-3917, INT-3900; `cargo test --test headless_interview tc_3919`, `cargo test --bin dmuxai tc_3915`)
- [x] T16 — Exempt paths add no interview record or turn (NFR-3900; `cargo test --bin dmuxai tc_3918`); bench vs #301 not run (see review)
- [x] T13 — `cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --lib`, `cargo test --bin dmuxai`
