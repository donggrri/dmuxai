# TASKS: Cursor sandbox check and workspace-boundary guard

| Task | Requirements | Test command | Status |
| --- | --- | --- | --- |
| T1 Host sandbox probe, cache, warning text | FR-5050, FR-5051 | `cargo test --locked tc_5050 tc_5051` | done |
| T2 Destructive command classifier | FR-5054 | `cargo test --locked tc_5055 tc_5059` | done |
| T3 Cursor argv, stream abort, ACP deny | INT-5053, FR-5054 | `cargo test --locked tc_5054 tc_5056 tc_5057` | done |
| T4 Run-start warning; runners/status surfaces | FR-5051, FR-5052 | `cargo test --locked tc_5052 tc_5053 tc_5060` | done |
| T5 Boundary rule on spec/impl/test prompts | FR-5055 | `cargo test --locked tc_5058` | done |
| T6 Spec/TC gates and review | all | `python3 scripts/check-spec.py --all` and `python3 scripts/check-tc-links.py` | done |
