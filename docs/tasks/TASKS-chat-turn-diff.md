# TASKS: GitHub-style line diff for agent turns in the web chat

| Task | Requirements | Test command | Status |
| --- | --- | --- | --- |
| T1 Turn diff helpers (snapshot, numstat, masked capped patch, workspace-relative) | FR-4800, FR-4802, NFR-4800 | `cargo test tc_480` | todo |
| T2 Change log fields, patch store, turn hooks in app | FR-4801, FR-4802 | `cargo test tc_4804` | todo |
| T3 Patch route | FR-4803 | `cargo test tc_4803` | todo |
| T4 Chat card summary, counts, inline coloured diff | FR-4804, FR-4805, UX-4800 | `cargo test tc_4805`; `cargo test --test web_chat_turn_diff -- --ignored` | todo |
| T5 API.md, FR-1220 amendment, CHANGELOG | FR-4806 | `cargo test tc_4807` | todo |
| T6 Full gate | all | `fix/fullgate.sh chatdiff` | todo |
