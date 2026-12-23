# TASKS: VS Code/Cursor sidebar Projects terminology

Spec: [SPEC-vscode-projects-terminology.md](../specs/SPEC-vscode-projects-terminology.md)
Plan: [PLAN-vscode-projects-terminology.md](../plans/PLAN-vscode-projects-terminology.md)

## Part A (Code)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Show `Projects (N)` / `Projects (0)` as the rail title | UX-5360 | `node --test editors/vscode/test/projects-terminology.test.js` |
| [x] | Rename toggle, `aria-label`, fallback, and `+ New in this project` | UX-5361 | `node --test editors/vscode/test/projects-terminology.test.js` |
| [x] | Rename file-open and changed-file action errors to `project` | UX-5362 | `node --test editors/vscode/test/projects-terminology.test.js` |
| [x] | Rename unknown-action error; keep internal message types | UX-5363, FR-5364 | `node --test editors/vscode/test/projects-terminology.test.js` |
| [x] | Keep PR #540 waiting sort, QuickPick, status bar, and `@path#L` | UX-5368 | `node --test editors/vscode/test/herdr-ux.test.js editors/vscode/test/projects-terminology.test.js` |
| [x] | Guard DOM text rendering and repo files | NFR-5366, NFR-5367 | `node --test editors/vscode/test/projects-terminology.test.js` |
| [x] | Scan user-facing copy for leftover `worktree` wording | FR-5369 | `node --test editors/vscode/test/projects-terminology.test.js` |

## Part B (Docs)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | README, CHANGELOG, spec, review | UX-5365, UX-5360..FR-5369 | `python3 scripts/check-spec.py --all` and `python3 scripts/check-tc-links.py --base origin/main` |
