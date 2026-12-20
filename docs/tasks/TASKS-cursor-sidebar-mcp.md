# TASKS: Cursor sidebar chat and MCP bridge

Spec: [SPEC-cursor-sidebar-mcp.md](../specs/SPEC-cursor-sidebar-mcp.md)
Plan: [PLAN-cursor-sidebar-mcp.md](../plans/PLAN-cursor-sidebar-mcp.md)

## Part A (Code)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Extension manifest, sidebar markup, settings defaults | FR-5000, UX-5009 | `node --test editors/vscode/test` |
| [x] | Attach to a live dashboard or start `--web` | FR-5001, FR-5002 | `node --test editors/vscode/test` |
| [x] | Prompt, transcript, pickers, cancel, new conversation | FR-5003, FR-5004 | `node --test editors/vscode/test` |
| [x] | Human plan decision buttons | FR-5005 | `node --test editors/vscode/test` |
| [x] | Cursor `.cursor/mcp.json` merge and WSL runtime | INT-5006, FR-5008, BR-5010, NFR-5011 | `node --test editors/vscode/test` |
| [x] | Auto-resolve/install dmuxai binary (checksum, WSL, absolute path) | FR-5014, FR-5002, INT-5006, FR-5008 | `node --test editors/vscode/test/cursor-sidebar.test.js` |
| [x] | Fix generated WSL sh quoting for compact release JSON | FR-5014, FR-5008 | `node --test editors/vscode/test/cursor-sidebar.test.js` (`tc_binary_wsl_install_script_quotes_compact_release_json`) |
| [x] | Real `dmuxai mcp` handshake for Cursor | INT-5007, NFR-5012 | `cargo test --test editor_cursor` |
| [x] | Header badges, Dashboard button, worktree sections, mini graph bar, action-error persistence | UX-5015, UX-5016, UX-5017, UX-5018 | `node --test editors/vscode/test/cursor-sidebar.test.js` |
| [x] | Split Worktrees and Chat views, hide missing worktrees, compact layout, hide empty error banner | UX-5019, UX-5020, UX-5021, UX-5022 | `node --test editors/vscode/test/cursor-sidebar.test.js` |
| [x] | Unified two-column sidebar, responsive rail/drawer, editor-tab panel | UX-5019, UX-5023, UX-5024, UX-5025 | `node --test editors/vscode/test/cursor-sidebar.test.js` |
| [x] | Clickable file paths in chat and Plan text that open in the IDE | UX-5026, UX-5027 | `node --test editors/vscode/test/cursor-sidebar.test.js` |
| [x] | Sidebar spec-review and interview gates, awaiting badges | UX-5028, UX-5029 | `node --test editors/vscode/test/cursor-sidebar.test.js` |
| [x] | Immediate runner failure on JSON/stderr/exit errors | FR-5030 | `cargo test --locked --bin dmuxai tc_5030_runner_error_fails_immediately` |
| [x] | Plan Edit reconciles cross-task step dependencies before Approve | FR-5031 | `cargo test --locked --lib tc_5031_plan_edit_reconciles_task_depends_on` |
| [x] | Grill interview runner errors fail immediately and surface | FR-5032 | `cargo test --locked --bin dmuxai tc_5032_grill_runner_error_fails_immediately` |
| [x] | Interview Cancel sets graph.phase cancelled and clears run_active | FR-5033 | `cargo test --locked --bin dmuxai tc_5033_interview_cancel_clears_graph_phase` |

## Part B (Docs)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | README, API MCP Cursor note, CHANGELOG, review | INT-5006 | `python3 scripts/check-spec.py docs/specs/SPEC-cursor-sidebar-mcp.md` |
