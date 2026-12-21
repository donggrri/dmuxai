# TASKS: Cursor sidebar Markdown chat messages

Spec: [SPEC-cursor-sidebar-mcp.md](../specs/SPEC-cursor-sidebar-mcp.md)
Plan: [PLAN-cursor-sidebar-markdown.md](../plans/PLAN-cursor-sidebar-markdown.md)

## Part A (Code)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Render assistant Markdown elements without a new runtime dependency | FR-5080 | `node --test editors/vscode/test/markdown.test.js` |
| [x] | Escape raw HTML and block dangerous URL schemes; keep CSP | NFR-5083 | `node --test editors/vscode/test/markdown.test.js` |
| [x] | Keep workspace file links outside fences and hrefs; re-render streams | UX-5082, FR-5080 | `node --test editors/vscode/test/markdown.test.js` |
| [x] | Fenced-code Copy control with clipboard API and host fallback | UX-5081 | `node --test editors/vscode/test/markdown.test.js` |
| [x] | Theme Markdown styles with `--vscode-*` | UX-5084 | `node --test editors/vscode/test/markdown.test.js` |
| [x] | Link TC-5080..TC-5083 from `tests/editor_cursor.rs` | FR-5080, UX-5081, UX-5082, NFR-5083, UX-5084 | `cargo test --locked --test editor_cursor` |

## Part B (Docs)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Update SPEC-cursor-sidebar-mcp, CHANGELOG, README, review | FR-5080, NFR-5083 | `python3 scripts/check-spec.py --all` and `python3 scripts/check-tc-links.py` |
