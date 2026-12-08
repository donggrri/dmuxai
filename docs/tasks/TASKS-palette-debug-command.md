# TASKS: Debug command in the Ctrl+K palette

| Task | Requirements | Test command | Status |
| --- | --- | --- | --- |
| T1 Template builder and `/debug` slash handling (one-node run, guards, usage line, transcript text) | FR-4660, FR-4662, FR-4663, FR-4664, FR-4665 | `cargo test tc_466` | done |
| T2 Web palette entry, parity entry | FR-4661, FR-4666 | `cargo test --test web_debug_command -- --ignored` | done |
| T3 README, API.md, CHANGELOG | FR-4666 | `cargo test tc_4665` | done |
| T4 Full gate | all | `fix/fullgate.sh dbgcmd` | done (gate 2347/0, web 115/0) |
