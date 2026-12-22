# PLAN: Pre-confirm SPEC/PLAN paths are not broken file links

Status: complete
Spec: [SPEC-preconfirm-spec-plan-links.md](../specs/SPEC-preconfirm-spec-plan-links.md)
Issue: #525
IDs: UX/NFR/TC-5210..5218

## Smallest change

Keep interview confirmation behavior. Change the confirmation card so planned
SPEC/PLAN paths are labeled as created after Confirm. Teach `fileLinks.js` to
treat uncreated planned workflow documents as plain text when workspace
existence is known, and to return a friendly notice if such a missing path is
still opened. `sidebarSession.js` supplies the existence check from the
snapshot worktree. Convert `/mnt/<drive>/…`, `<DRIVE>:\…`,
`\\wsl.localhost\<distro>\…`, and `\\wsl$\<distro>\…` in `pickOpenRoot` and
`resolveOpenFile` so a written SPEC/PLAN/TASKS file opens when Cursor and
`dmuxai` disagree on Windows versus WSL path form. Leave `sidebar.js`
unchanged.

No new MCP tool. No workflow or `.cursor/mcp.json` change. No persistence
change.

## Order

1. Spec rows UX-5210..NFR-5215, plan, and tasks.
2. Confirmation-card pending markers and `tc_5210`.
3. `fileLinks.js` planned-path detection, existence-aware tokenize, friendly
   missing notice.
4. `sidebarSession.js` passes worktree existence into tokenization.
5. Node tests TC-5211..TC-5215 and `editor_cursor` wrappers.
6. Windows ↔ WSL path conversion and TC-5216..TC-5218.
7. CHANGELOG, review, and gates.

## Risks

- A snapshot without a real workspace path would skip the existence check.
  Mitigation: pending confirmation-card text still withholds planned-path
  links when `fs` is unavailable.
- Over-matching ordinary Markdown as a planned workflow document would hide
  valid links. Mitigation: match only `SPEC-*.md`, `PLAN-*.md`, and
  `TASKS-*.md`.
- Issue #524 edits `sidebar.js`. Mitigation: do not edit `sidebar.js`.
- Blindly rewriting every path could open a file outside the worktree.
  Mitigation: convert only equivalent roots, then keep the existing inside-root
  and traversal checks.

## Rollback

Revert the confirmation-card suffix, `fileLinks.js` planned-path helpers,
`sidebarSession.js` existence wiring, and the 5210 tests. Interview confirm
and UX-5026 / UX-5027 stay as they were.
