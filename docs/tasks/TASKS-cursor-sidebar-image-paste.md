# TASKS: Cursor sidebar image paste and attachments

Spec: [SPEC-cursor-sidebar-mcp.md](../specs/SPEC-cursor-sidebar-mcp.md)
Plan: [PLAN-cursor-sidebar-image-paste.md](../plans/PLAN-cursor-sidebar-image-paste.md)

## Part A (Code)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Composer paste preview, remove, attach button, drop, CSP | FR-5090, UX-5091, NFR-5095 | `node --test editors/vscode/test/*.test.js` |
| [x] | Host MIME/size sniff, Linux and WSL writes, prompt names | FR-5092, INT-5093, NFR-5094 | `node --test editors/vscode/test/*.test.js` |
| [x] | Image-only dashboard prompt and 24h attachment prune | FR-5092, BR-5096, UX-5097 | `node --test editors/vscode/test/*.test.js` |
| [x] | MCP tool list unchanged | NFR-5098 | `node --test editors/vscode/test/*.test.js` |

## Part B (Docs)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Spec, CHANGELOG, README, review | FR-5090..NFR-5098 | `python3 scripts/check-spec.py --all` |
