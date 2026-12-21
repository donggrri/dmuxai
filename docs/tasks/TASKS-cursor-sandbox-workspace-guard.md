# TASKS: Cursor sandbox check and workspace-boundary guard

| Task | Requirements | Test command | Status |
| --- | --- | --- | --- |
| T1 Host sandbox probe, cache, warning text | FR-5040, FR-5041 | `cargo test --locked tc_5040 tc_5041` | done |
| T2 Destructive command classifier | FR-5044 | `cargo test --locked tc_5045` | done |
| T3 Cursor argv, stream abort, ACP deny | INT-5043, FR-5044 | `cargo test --locked tc_5044 tc_5046 tc_5047` | done |
| T4 Run-start warning; runners/status surfaces | FR-5041, FR-5042 | `cargo test --locked tc_5042 tc_5043` | done |
| T5 Boundary rule on spec/impl/test prompts | FR-5045 | `cargo test --locked tc_5048` | done |
| T6 Spec/TC gates and review | all | `python3 scripts/check-spec.py --all` and `python3 scripts/check-tc-links.py` | done |
