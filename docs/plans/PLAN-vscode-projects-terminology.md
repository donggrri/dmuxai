# PLAN: VS Code/Cursor sidebar Projects terminology

Status: complete
Spec: [SPEC-vscode-projects-terminology.md](../specs/SPEC-vscode-projects-terminology.md)
Issue: #541
IDs: UX/FR/NFR/TC-5360..5371

## Smallest change

Replace user-facing `Worktrees` / `worktree` copy in the extension UI, action
errors, and README with `Projects` / `project`. Keep internal helpers, webview
message types, snapshot keys, CSS classes, HTML ids, and `src/` unchanged.

PR #540 already landed on `main`. Its status-bar, waiting sort, QuickPick, and
`@path#L` behavior stay as shipped. README sentences added by that PR that say
`worktree` for the folder list become `project`.

No new MCP tool. No new HTTP route. No `src/` edit.

## Order

1. Spec rows UX-5360..FR-5369, this plan, and the task list.
2. Update titles, fallbacks, toggle label, add-button label, and error strings.
3. Update existing Node test expectations and add `projects-terminology.test.js`.
4. Add `editor_cursor` wrappers for TC-5360..TC-5368.
5. README, CHANGELOG, review, and gates.

## Risks

- A blanket replace would rename `switchWorktree` or `worktrees` keys and break
  the webview. Mitigation: change only user-facing strings; TC-5364 asserts the
  internal names remain.
- Existing TC-5016 / TC-5021 / TC-5022 / TC-5027 / TC-5134 assert the old
  labels. Mitigation: update those oracles to `Projects` / `project`.
- PR #540 README and tests mention worktrees as folder groups. Mitigation:
  update README UI wording; keep herdr-ux function imports unchanged.

## Rollback

Revert the extension UI strings, README, tests, and this feature's docs.
Internal worktree identifiers and the server API stay as they are today.
