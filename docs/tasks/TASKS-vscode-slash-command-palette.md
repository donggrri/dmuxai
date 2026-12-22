# TASKS: VS Code/Cursor slash-command palette and gate routing

Spec: [SPEC-vscode-slash-command-palette.md](../specs/SPEC-vscode-slash-command-palette.md)
Plan: [PLAN-vscode-slash-command-palette.md](../plans/PLAN-vscode-slash-command-palette.md)

## Part A (Code)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Show a `/` palette from `session.commands`, including `/workflow` | UX-5300, FR-5303 | `node --test editors/vscode/test/slash-palette.test.js` |
| [x] | Palette Up/Down/Enter/Tab/Esc and click selection | UX-5301 | `node --test editors/vscode/test/slash-palette.test.js` |
| [x] | Palette layout at sidebar and full-view widths | UX-5302 | `node --test editors/vscode/test/slash-palette.test.js` |
| [x] | Register `/workflow` in `SLASH_COMMANDS` and session commands | FR-5303 | `cargo test --locked --bin dmuxai tc_5303_slash_commands_include_workflow` |
| [x] | Human + Origin headers on extension `POST /api/prompt` | INT-5304 | `node --test editors/vscode/test/slash-palette.test.js` |
| [x] | Slash input during gates is sent as a command | FR-5305 | `node --test editors/vscode/test/gate-ux.test.js editors/vscode/test/slash-palette.test.js` |
| [x] | `/interview cancel` during grill is not 409 | FR-5306 | `cargo test --locked --bin dmuxai tc_5306_dashboard_interview_cancel_during_grill` |
| [x] | Dashboard usage lines for `/agent`, `/conversations`, `/details` | FR-5307 | `cargo test --locked --bin dmuxai tc_5307_dashboard_tui_only_slash_feedback` |
| [x] | Trim leading space and lowercase slash command names | FR-5308 | `cargo test --locked --bin dmuxai tc_5308_slash_trim_and_case` |
| [x] | Yes/No actions while workflow confirm is pending | UX-5309 | `node --test editors/vscode/test/slash-palette.test.js` |
| [x] | Dashboard `/quit` does not stop `--web` | FR-5310 | `cargo test --locked --bin dmuxai tc_5310_dashboard_quit_does_not_exit` |
| [x] | DOM text rendering; MCP/workflows unchanged | NFR-5311 | `node --test editors/vscode/test/slash-palette.test.js` |

## Part B (Docs)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Spec, CHANGELOG, review | UX-5300..NFR-5311 | `python3 scripts/check-spec.py --all` and `python3 scripts/check-tc-links.py` |
