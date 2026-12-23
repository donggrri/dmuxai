# TASKS: VS Code/Cursor status bar, waiting switch, and selection references

Spec: [SPEC-vscode-herdr-ux.md](../specs/SPEC-vscode-herdr-ux.md)
Plan: [PLAN-vscode-herdr-ux.md](../plans/PLAN-vscode-herdr-ux.md)

## Part A (Code)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Status bar activates on startup and polls without the sidebar | UX-5330, FR-5331 | `node --test editors/vscode/test/herdr-ux.test.js` |
| [x] | Header/status counts include extra snapshots and workflow confirm | FR-5332, FR-5333 | `node --test editors/vscode/test/herdr-ux.test.js` |
| [x] | Status-bar text, warning background, and idle setting | UX-5334 | `node --test editors/vscode/test/herdr-ux.test.js` |
| [x] | Tooltip category counts without secrets | UX-5335 | `node --test editors/vscode/test/herdr-ux.test.js` |
| [x] | Status-bar click and single waiting jump | UX-5336, UX-5341 | `node --test editors/vscode/test/herdr-ux.test.js` |
| [x] | Waiting-first conversation and worktree order | UX-5337, UX-5338 | `node --test editors/vscode/test/herdr-ux.test.js` |
| [x] | Waiting conversation row class/icon via DOM APIs | UX-5339 | `node --test editors/vscode/test/herdr-ux.test.js` |
| [x] | `dmuxai.goToWaiting` QuickPick order and switch | FR-5340 | `node --test editors/vscode/test/herdr-ux.test.js` |
| [x] | `dmuxai.sendSelection` palette and editor context menu | FR-5342 | `node --test editors/vscode/test/herdr-ux.test.js` |
| [x] | `@path#L` reference formatting | FR-5343 | `node --test editors/vscode/test/herdr-ux.test.js` |
| [x] | Untitled/outside warning and WSL/Windows relative paths | UX-5344, INT-5345 | `node --test editors/vscode/test/herdr-ux.test.js` |
| [x] | Insert composer text, keep draft, queue until ready | UX-5346, INT-5347 | `node --test editors/vscode/test/herdr-ux.test.js` |
| [x] | `parseFileRef` accepts `@path#L` | FR-5348 | `node --test editors/vscode/test/herdr-ux.test.js` |
| [x] | DOM/CSP/engine/token guards; existing UX contracts | NFR-5349, NFR-5350 | `node --test editors/vscode/test/herdr-ux.test.js` |

## Part B (Docs)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Spec, README, CHANGELOG, review | UX-5330..NFR-5350 | `python3 scripts/check-spec.py --all` and `python3 scripts/check-tc-links.py --base origin/main` |
