# TASKS: Spec-first casual-chat exemption and pre-SPEC confirmation

| Task | Requirements | Test command | Status |
| --- | --- | --- | --- |
| T1 Chat-intent detector | FR-5160 | `cargo test --locked --lib tc_5160` | done |
| T2 Exempt casual chat from spec-first | FR-5161 | `cargo test --locked --bin dmuxai tc_5161` | done |
| T3 Interactive pre-SPEC confirmation and replies | FR-5162, FR-5163, UX-5165 | `cargo test --locked --bin dmuxai tc_5162 tc_5163 tc_5164` | done |
| T4 `/spec` opt-in and headless auto path | FR-5164, NFR-5166 | `cargo test --locked --bin dmuxai tc_5165 tc_5166` | done |
| T6 Slash commands clear stale confirm; `/plan` asks first | FR-5167, FR-5168 | `cargo test --locked --bin dmuxai tc_5167 tc_5168` | done |
| T7 ExplainOnly survives judge; conversation/cancel clear; casual chat | FR-5160, FR-5163, FR-5170, FR-5171 | `cargo test --locked --bin dmuxai tc_5169 tc_5170 tc_5171 tc_5172` | done |
| T5 Spec/TC gates, fmt, review | all | `python3 scripts/check-spec.py --all` and `python3 scripts/check-tc-links.py` and `cargo fmt --check` | done |
