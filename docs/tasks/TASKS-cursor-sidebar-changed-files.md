# TASKS: Cursor sidebar multi-agent changed files

Spec: [SPEC-cursor-sidebar-mcp.md](../specs/SPEC-cursor-sidebar-mcp.md)
Plan: [PLAN-cursor-sidebar-changed-files.md](../plans/PLAN-cursor-sidebar-changed-files.md)

## Part A (Code)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Per-turn card for one agent's files, collapsed until opened | FR-5130 | `node --test editors/vscode/test/changed-files.test.js` |
| [x] | Keep `cursor-agent` / `agent`, `agy`, `opencode`, and other runners on their own steps | FR-5131 | `node --test editors/vscode/test/changed-files.test.js` |
| [x] | Sticky summary, editor badges, and filter pills | UX-5132 | `node --test editors/vscode/test/changed-files.test.js` |
| [x] | Open file and `HEAD` diff, including added, deleted, binary, and non-git | UX-5133 | `node --test editors/vscode/test/changed-files.test.js` |
| [x] | Block traversal and symlink escape; render with `textContent` | NFR-5134 | `node --test editors/vscode/test/changed-files.test.js` |
| [x] | Ellipsize long paths above the composer | UX-5135 | `node --test editors/vscode/test/changed-files.test.js` |
| [x] | Read `GET /api/docs/changes` and add no MCP tool | NFR-5136 | `node --test editors/vscode/test/changed-files.test.js` |

## Part B (Docs)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Spec, CHANGELOG, README, review | FR-5130..NFR-5136 | `python3 scripts/check-spec.py --all` |
