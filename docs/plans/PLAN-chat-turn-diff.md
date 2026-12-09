# PLAN: GitHub-style line diff for agent turns in the web chat

Spec: `docs/specs/SPEC-chat-turn-diff.md` (#485)

## Approach

1. `src/run_diff.rs`: expose small `pub` helpers for reuse: start snapshot (`snapshot_tree`-based, returns the tree id or None) and `turn_diff(workspace, start, end, opts)` returning per-file numstat (workspace-relative via `--relative` run from the workspace dir), binary flags and the masked patch capped at 256 KiB on a line boundary. Reuse `run_git`, `parse_numstat_line`, `truncate_patch_on_line_boundary`, `mask_sensitive_tokens`.
2. `src/docs/changes.rs`: optional `insertions`/`deletions`/`binary` on `FileChange` (skip when None/false), turn totals and `patch_truncated` on `TurnChanges`; `ChangeLog` keeps the patch per turn (side map or a non-serialized field) and `patch_for(turn, path)` slices one file's section; evicted with the turn.
3. `src/app.rs`: at turn start, the background thread that does the workspace scan also takes the start snapshot (stored in `ActiveTurn`); `record_turn_doc_changes` takes the end snapshot, computes the turn diff and merges counts by path into the scan-based file list.
4. `src/web/docs_api.rs`: `GET /api/docs/changes/patch` route (same auth/folder selection; read-only → 404; `no-store`).
5. `src/web/assets/docs.js` + `app.css`: `docCard` summary line, per-file `+N`/`−M`, expand toggle that fetches and renders coloured lines with text nodes.
6. Docs: `docs/API.md`, FR-1220 amendment note in SPEC-dashboard-fullwidth, CHANGELOG.
7. Tests per the spec mapping; browser test follows `tests/web_dashboard_fullwidth.rs` (tc_1211) mocking `/api/docs/changes` and the patch route.

## Risks and rollback

- Snapshot cost on big repos: background thread, 10 s timeout, failures fall back to no counts.
- Path mismatch between scan (workspace-relative) and git output: `--relative` from the workspace dir; unmatched paths simply have no counts.
- Rollback: revert the commit; no persisted data, no protocol break (new fields are optional).

## Dependency order

run_diff helpers -> change log fields/patch store -> app turn hooks -> API route -> web card -> docs -> tests.
