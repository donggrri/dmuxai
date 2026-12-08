# SPEC: GitHub-style line diff for agent turns in the web chat

Status: approved (Dongjin 2026-12-08, t946u; merge on green t943u)
Owner: Dongjin
Created: 2026-12-08
Baseline: `main` 0176653
Related: #485, #328, SPEC-docs-preview FR-748 (turn change log), SPEC-dashboard-fullwidth FR-1210 / FR-1220 (chat document card), SPEC-run-diff-artifact FR-4300..FR-4303 (git tree snapshots, masking, caps)

## 1. Decision summary

The chat document card under an agent reply lists the files that turn changed ("Edited src/x.rs"), but the turn change log comes from an mtime scan, so it has no line counts and no content; the Diff view compares against HEAD, so it cannot show what one turn did. The owner asked (t946u) to see, in the chat, what the agent changed the way GitHub shows it: per-file `+N` in green and `-M` in red, and a diff with added lines green and removed lines red.

Minimal design, extending what exists instead of adding a new view:

- At turn start and turn end dmuxai takes the same side-effect-free git tree snapshot the run diff artifact uses (temporary `GIT_INDEX_FILE`, `git add -A`, `git write-tree`; SPEC-run-diff-artifact FR-4300). The difference between the two trees is the turn's change, so earlier uncommitted edits are excluded.
- The turn change record (`TurnChanges`, FR-748) gains per-file `insertions` / `deletions` / `binary` and turn totals. The masked, capped turn patch is kept in memory next to the record and served by a new read-only route.
- The chat document card shows a GitHub-style summary and per-file counts, and each file row can be expanded inline into a coloured diff.

No new run engine, no persisted state, no MCP change, no change to headless run journals.

## 2. Scope

### In scope

- Turn start/end git snapshots for dashboard and TUI agent turns that already record `TurnChanges` (single agent and graph nodes), reusing `src/run_diff.rs` helpers.
- Per-file and total line counts in `GET /api/docs/changes`.
- `GET /api/docs/changes/patch?turn=<id>&path=<p>`: the masked patch of one file in one turn.
- Chat document card: summary line, `+N` / `-M` per file, inline expandable coloured diff.

### Out of scope / non-goals

- Changing the Diff center view, the Runs detail (already has its artifact), or the headless run journal.
- Side-by-side diff, syntax highlighting inside the diff, word-level highlighting, revert/apply buttons.
- Persisting turn patches across a dashboard restart (the change log is in memory today, FR-748).
- Attributing changes between two agents editing the same workspace at the same time (same limitation as OQ-4300).

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| OQ-4800 | Concurrent turns in one workspace see each other's edits in their diffs, as with runs (OQ-4300). Accepted. | Dongjin | Later |
| OQ-4801 | Snapshots write blob/tree objects into the repository object store (unreferenced, collected by `git gc`), like the run artifact. Accepted. | Dongjin | Later |

## 3. Terms

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| Turn diff | Difference between the git tree snapshots taken at the start and end of one agent turn, limited to the workspace directory | The Diff view (working tree vs HEAD), the run diff artifact (whole headless run) |
| Chat document card | The card under an agent chat message that lists the turn's changed files (FR-1210) | The Documents panel row (FR-748) |

## 4. Requirements

| ID | Priority | Requirement |
| --- | --- | --- |
| FR-4800 | Must | When an agent turn that records `TurnChanges` starts in a git work tree, dmuxai takes a start tree snapshot off the UI thread (alongside the existing workspace scan) using the run diff snapshot method; when the turn ends it takes the end snapshot and computes `git diff-tree --numstat` and the unified patch between the two trees, limited to paths inside the workspace directory and reported relative to it. The real index, HEAD, refs, stash and working tree are not modified. Not a git work tree, a git error, or a timeout (10 s per git command, FR-4300 / NFR-4300) leaves the record as today: files without counts. The turn itself is never delayed or failed by this. |
| FR-4801 | Must | Each `files[]` entry in `TurnChanges` gains `insertions` and `deletions` (numbers) and `binary` (bool) when the turn diff has that path; the record gains `insertions`, `deletions` (turn totals over the listed files) and `patch_truncated` (bool). Fields are omitted when the turn diff is unavailable, so old clients and non-git workspaces see the FR-748 shape unchanged. The file list itself (paths, `change`, caps of FR-748) is unchanged. |
| FR-4802 | Must | The turn patch is masked with the journal masking (`mask_sensitive_tokens`) and capped at 256 KiB per turn, cut on a line boundary (`patch_truncated: true`). It is kept in memory with its turn record and dropped when the record is evicted (50 turns, FR-748). Binary files contribute no patch text. |
| FR-4803 | Must | `GET /api/docs/changes/patch?turn=<id>&path=<p>` returns `{"path", "patch", "truncated", "binary"}` with the patch text of that file from that turn (from its `diff --git` header to the next file header). Same auth and open-folder selection as `/api/docs/changes`; view-only `serve` returns 404 like an unknown turn. Unknown turn or a path not in that turn: 404 JSON error. A file whose patch fell past the cap: 200 with empty `patch` and `truncated: true`. The response is `Cache-Control: no-store`. |
| FR-4804 | Must | The chat document card (FR-1210) shows, when counts are present, a summary line `N files changed` with a green `+X` and a red `−Y`, and each file row shows a green `+N` and a red `−M` after the path (binary files show `binary` instead). The existing row click (open the Diff view at that file, FR-1220) is unchanged. Without counts the card renders exactly as before. |
| FR-4805 | Must | Each file row with counts has a separate expand toggle (`aria-expanded`, label "Show diff for <path>"). Expanding fetches FR-4803 once per file and shows the patch inline under the row: lines starting with `+` (not `+++`) are green, lines starting with `-` (not `---`) red, `@@` hunk headers and file headers muted, other lines plain. Rendering uses text nodes only (no `innerHTML`). A truncated turn shows "Diff truncated (256 KiB limit). Open in Diff for the full file."; a binary file shows "Binary file, no diff shown."; a fetch error shows a one-line error and the toggle can retry. Collapsing hides it without refetching. |
| UX-4800 | Must | Colours follow GitHub's convention and the dashboard theme variables (green additions, red deletions, readable in light and dark themes); the inline diff uses the monospace font, scrolls horizontally instead of wrapping, and is height-capped (about 400 px) with vertical scroll. |
| FR-4806 | Must | `docs/API.md` documents the new fields and route; FR-1220's note "Line counts are not shown" is amended by this spec; CHANGELOG entry. |
| NFR-4800 | Must | Both snapshots plus the diff add no time on the UI thread and at most about 500 ms of background work on a repository the size of dmuxai (NFR-4300 budget); the in-memory patches are bounded by 50 × 256 KiB. |

## 5. Acceptance scenarios and test design

Given a git workspace with an uncommitted edit made before the turn, when an agent turn edits `src/a.rs` (2 lines added, 1 removed) and creates `notes.md` (3 lines), then the chat card reads "2 files changed +5 −1", `src/a.rs` shows `+2 −1`, `notes.md` shows `+3 −0`, the earlier edit is not counted, and expanding `src/a.rs` shows two green lines and one red line.

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-4800 | FR-4800, FR-4801, NFR-4800 | unit | Temp git repo with a pre-existing uncommitted edit; start snapshot | Edit one tracked file, add an untracked file, end snapshot and compute the turn diff | Counts match; pre-existing edit excluded; untracked file counted; real index bytes, HEAD and `git status` unchanged | `src/docs/changes.rs` (or `src/run_diff.rs`) `tc_4800_turn_diff_counts_and_isolation` |
| TC-4801 | FR-4800 | unit | Workspace is a subdirectory of the repo; a non-git dir | Change files inside and outside the workspace dir | Only inside paths, relative to the workspace; non-git yields no counts and no error | `tc_4801_turn_diff_workspace_relative_and_non_git` |
| TC-4802 | FR-4802 | unit | Turn diff larger than 256 KiB; a patch line containing a token-like secret; a binary file | Compute | Patch cut on a line boundary with `patch_truncated`; secret masked; binary has `binary: true` and no patch text | `tc_4802_turn_patch_cap_mask_binary` |
| TC-4803 | FR-4801, FR-4803 | unit (router) | Change log with one turn with counts and a stored patch | `GET /api/docs/changes`, `GET /api/docs/changes/patch` with/without token, unknown turn, unknown path, view-only serve | Counts in JSON; patch slice for the file only; 401 without token; 404 cases; `no-store` | `src/web/docs_api.rs` `tc_4803_changes_patch_route` |
| TC-4804 | FR-4800, FR-4801 | unit | App harness turn end in a git temp workspace | `record_turn_doc_changes` | Pushed record carries counts and totals; without a start snapshot the record has no count fields | `src/app.rs` `tc_4804_turn_record_carries_line_counts` |
| TC-4805 | FR-4804, FR-4805, UX-4800 | unit (asset) | JS/CSS assets | Read | Card summary, `+N`/`−M` classes, toggle with `aria-expanded`, patch route used, no `innerHTML` in the new code, CSS colours for add/del/hunk, overflow and max-height | `src/web/assets.rs` `tc_4805_chat_turn_diff_assets` |
| TC-4806 | FR-4804, FR-4805 | browser (ignored, headless Chrome) at 1280px | Dashboard with a chat reply whose message id matches a mocked turn with counts; mocked patch route; a second turn without counts | Load; expand a file; collapse; expand a truncated/binary file | Summary and per-file counts visible with green/red colours; expanded diff has green `+` and red `-` lines; collapse hides; truncated and binary notes; card without counts unchanged | `tests/web_chat_turn_diff.rs` `tc_4806_chat_card_line_diff` |
| TC-4807 | FR-4806 | unit (docs) | `docs/API.md` | Read | Mentions `/api/docs/changes/patch` and `insertions` | `tests/spec_index.rs` or `src/web/docs_api.rs` `tc_4807_turn_diff_docs` |
