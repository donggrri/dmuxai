# TASKS: Cursor sidebar Todos and Decision Board

Related: [SPEC-vscode-todos-board](../specs/SPEC-vscode-todos-board.md), [PLAN](../plans/PLAN-vscode-todos-board.md).

- [x] UX-5220 / TC-5220 — Header tablist `채팅 | 할일` on shared HTML. `node --test editors/vscode/test/todos-board.test.js`
- [x] UX-5221 / TC-5221 — Keyboard tab movement and webview-state restore. Same node command.
- [x] FR-5222 / TC-5222 — Tab switch keeps `#input` draft and conversation. Same node command.
- [x] FR-5223 / UX-5224 / TC-5223 / TC-5224 — List Todos and Board items with title, badge, source. Same node command.
- [x] FR-5225 / TC-5225 — Filters `전체 / 진행 중 / 대기 / 완료`. Same node command.
- [x] UX-5226 / FR-5237 / TC-5226 / TC-5237 — Expand detail; Board session opens through the worktree rail. Same node command.
- [x] FR-5227 / UX-5228 / TC-5227 / TC-5228 — `실행` posts Todo/Board run and returns to `채팅`. Same node command.
- [x] FR-5229 / NFR-5234 / TC-5229 / TC-5234 — Sanitized `#notice` errors; no tokens or URLs. Same node command.
- [x] FR-5230 / TC-5230 — Poll refresh while `할일` is visible plus `새로고침`. Same node command.
- [x] UX-5231 / TC-5231 — 420px single column and 1280px split layout, no horizontal scroll. Same node command.
- [x] INT-5232 / NFR-5233 / NFR-5235 / TC-5232 / TC-5233 / TC-5235 — Host-only API, human POST headers, plain-text titles, MCP/workflows unchanged. Same node command.
- [x] BR-5236 / UX-5238 / NFR-5239 / TC-5236 / TC-5238 / TC-5239 — Pending merge, empty states, deterministic Node coverage. Same node command.
- [x] Docs — README, CHANGELOG, review. Spec gates: `python3 scripts/check-spec.py --all` and `python3 scripts/check-tc-links.py`
