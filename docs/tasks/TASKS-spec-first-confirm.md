# TASKS: Spec-first casual-chat exemption and pre-SPEC confirmation

| Task | Requirements | Test command | Status |
| --- | --- | --- | --- |
| T1 Chat-intent detector | FR-5110 | `cargo test --locked --lib tc_5110` | done |
| T2 Exempt casual chat from spec-first | FR-5111 | `cargo test --locked --bin dmuxai tc_5111` | done |
| T3 Interactive pre-SPEC confirmation and replies | FR-5112, FR-5113, UX-5115 | `cargo test --locked --bin dmuxai tc_5112 tc_5113 tc_5114` | done |
| T4 `/spec` opt-in and headless auto path | FR-5114, NFR-5116 | `cargo test --locked --bin dmuxai tc_5115 tc_5116` | done |
| T6 Slash commands clear stale confirm; `/plan` asks first | FR-5117, FR-5118 | `cargo test --locked --bin dmuxai tc_5117 tc_5118` | done |
| T7 ExplainOnly survives judge; conversation/cancel clear; casual chat | FR-5110, FR-5113, FR-5120, FR-5121 | `cargo test --locked --bin dmuxai tc_5119 tc_5120 tc_5121 tc_5122` | done |
| T5 Spec/TC gates, fmt, review | all | `python3 scripts/check-spec.py --all` and `python3 scripts/check-tc-links.py` and `cargo fmt --check` | done |
