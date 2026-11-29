# SPEC-run-diff-artifact: Per-run diff artifact (patch + diffstat) in the run journal

Status: approved (Dongjin 2026-11-29)
Owner: DmuxAI Team
Created: 2026-11-29
Baseline: main 808d1b6; existing highest FR-4107; this spec adds FR/TC-4300–4308 and NFR-4300
Related: SPEC-run-journal, SPEC-headless-runs-dashboard, SPEC-board-work-session, SPEC-mcp-run-parity, issue #328, #283, #412

## 1. Decision summary

A headless run (`dmuxai run`, `run --graph`, `todo run`, MCP `run`, and board runs, which all go through the headless run path that writes the run journal manifest) records what it changed in the workspace. At run start dmuxai snapshots the git working tree into a tree object without touching the real index, worktree, refs, or stash; at run end it snapshots again and stores the difference between the two trees as `diff.patch` plus a structured diffstat in the manifest. Pre-existing uncommitted changes are therefore excluded, and untracked (non-ignored) files created by the run are included. The artifact is shown by `dmuxai runs show`, MCP `runs_show`, `GET /api/runs/{id}`, and the dashboard Runs detail. Capture is bounded in time and size, masked like other journal content, on by default, and can be turned off with `[runs] capture_diff = false`.

## 2. Scope

### In scope

- Start and end snapshots for the headless run path in `src/cli.rs` (manifest created in the journal begin helper, finalized after `run_headless`).
- Snapshot method: copy the repository index to a temporary file, run `git add -A` with `GIT_INDEX_FILE` pointing at the copy, then `git write-tree`. The real index, HEAD, refs, stash and working tree are never modified. The temporary index is deleted afterwards.
- `diff.patch` (unified, `--binary` off, binary files listed as binary) and manifest field `diff` with diffstat.
- Display in CLI, MCP, HTTP API and dashboard Runs detail.
- `[runs] capture_diff` setting (user config; trusted workspace may also set it).

### Out of scope / non-goals

- Non-headless TUI/dashboard turns (they do not write run manifests today).
- Re-applying or reverting a patch (`runs rerun` is #412).
- Attributing changes between two runs that edit the same workspace at the same time (see OQ-4300).
- Signal-cancelled runs (exit 130 from the signal path): no end snapshot is taken; `diff.skipped_reason = "cancelled"`.

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| OQ-4300 | Concurrent runs in one workspace see each other's changes in their diffs. Recorded as a known limitation; the manifest notes `concurrent_active_runs` count at end so readers can tell. | DmuxAI Team | Later |

## 3. Terms and state model

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| Start tree / end tree | Git tree object ids written from a temporary index snapshot of the working tree at run start / run end. | HEAD commit, the real index. |
| Diff artifact | `diff.patch` in the run directory plus `manifest.diff`. | Dashboard Diff view of the live working tree (SPEC from #409). |

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| FR-4300 | Must | Given a headless run starts in a git work tree with `[runs] capture_diff` true (default) | Then before the agent starts dmuxai records `diff.base_head` (HEAD sha or null for an unborn branch) and `diff.start_tree` using a temporary index copy (`GIT_INDEX_FILE`), `git add -A` and `git write-tree`; the real index file bytes, HEAD, refs, stash list and working tree are unchanged afterwards | Not a git work tree → `diff = {skipped_reason: "not_git"}` and no git write; a git error → `skipped_reason: "git_error"` with a masked one-line `error`; the run itself continues in every case | TC-4300 |
| FR-4301 | Must | Given the run reaches its normal end (any exit code except the signal path) and a start tree exists | Then dmuxai writes the end tree the same way and stores `git diff <start_tree> <end_tree>` as `diff.patch` in the run directory (0600, atomic like the manifest), and `manifest.diff` gets `end_tree`, `files` (count), `insertions`, `deletions`, `file_list` (array of `{path, status, insertions, deletions, binary}` with status one of `added`, `modified`, `deleted`, `renamed`), `patch_bytes`, `patch_truncated`, `masked_count`, `captured_ms` | No change → `files: 0`, empty file list, and no `diff.patch` file; pre-existing uncommitted changes at start are not in the patch; untracked non-ignored files created by the run appear as `added` | TC-4301 |
| FR-4302 | Must | Given the patch or file list is large | Then `diff.patch` is capped at 2 MiB (cut on a line boundary, `patch_truncated: true`) and `file_list` at 500 entries (`file_list_truncated: true`); `files`/`insertions`/`deletions` stay the full totals | The manifest stays under the 128 KiB manifest read bound (FR-2564) in every case | TC-4302 |
| FR-4303 | Must | Before `diff.patch` and `manifest.diff` are written | Then patch text and paths go through the journal masking (`mask_sensitive_tokens`, FR-2564); `masked_count` is the number of lines changed by masking | A masked patch is not guaranteed to apply; this is stated in `runs show` text output when `masked_count > 0` | TC-4303 |
| FR-4304 | Must | Given `[runs] capture_diff = false`, `--read-only`, or the run exits before the agent starts (usage error, exit 2) | Then no git command runs for the artifact and `manifest.diff` is null (disabled/read-only) | Read-only runs never write tree objects | TC-4304 |
| FR-4305 | Must | Given `dmuxai runs show <id>` | Then text output adds a `Changes:` block with the totals and up to 50 `status path +ins -del` lines (or `Changes: none` / `Changes: skipped (<reason>)`); `--json` includes `diff`; `runs show <id> --patch` prints only the (masked) patch to stdout | Unknown id exit 3 as before; `--patch` with no patch prints nothing and exits 0; `--patch` with `--json` is exit 2 | TC-4305 |
| FR-4306 | Must | Given MCP `runs_show` | Then the result includes `diff`; with `include_patch: true` it also includes `patch` (masked, at most 256 KiB, `patch_truncated` set when cut) | Without `include_patch` no patch text is returned | TC-4306 |
| FR-4307 | Must | Given `GET /api/runs/{id}` and the dashboard Runs detail | Then the API response includes `diff`, `GET /api/runs/{id}/patch` returns the masked patch as `text/plain` (404 when none; same auth as other `/api/runs*` routes, view-only `serve` allowed); the Runs detail shows a "Changes" section with totals and the file list, and a "View patch" toggle that loads the patch into a `<pre>` | Skipped or disabled shows a one-line reason; no mutating controls | TC-4307 |
| FR-4308 | Must | Given retention pruning (FR-2565) | Then `diff.patch` counts toward the run directory size and is deleted with its run; symlink rules (FR-2563) apply to `diff.patch` | A symlinked `diff.patch` is never read or followed | TC-4308 |
| NFR-4300 | Must | Given a capture on a repository the size of dmuxai itself | Then each snapshot plus the end diff adds at most 500 ms wall time in total per run (well under the 10% overhead budget for a typical run) and never blocks longer than a 10 s timeout per git command | On timeout the capture is skipped with `skipped_reason: "timeout"` and the run outcome is unchanged | TC-4309 |

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-4300 | FR-4300 | integration | Temp git repo with a dirty tracked file, a staged change and a stash entry | Take a start snapshot | Index file bytes, HEAD, `git stash list`, worktree files identical before/after; `start_tree` is a valid tree; non-git dir gives `not_git` | `tests/run_diff_artifact.rs`: `tc_4300_start_snapshot_is_non_destructive` |
| TC-4301 | FR-4301 | integration | Temp repo with pre-existing dirty file A; run modifies B, deletes C, creates untracked D, edits an ignored file E | Start snapshot, apply edits, end snapshot | `file_list` = B modified, C deleted, D added; A and E absent; totals match; no-change run has `files: 0` and no `diff.patch` | `tests/run_diff_artifact.rs`: `tc_4301_end_snapshot_records_only_run_changes` |
| TC-4302 | FR-4302 | integration | Run that creates 600 files and a 3 MiB text file | Capture | Patch ≤ 2 MiB with `patch_truncated`, 500 entries with `file_list_truncated`, totals full, manifest < 128 KiB | `tests/run_diff_artifact.rs`: `tc_4302_patch_and_file_list_bounds` |
| TC-4303 | FR-4303 | integration | Run that writes `API_KEY=abc123` into a file | Capture | Stored patch has `[REDACTED]`, not `abc123`; `masked_count ≥ 1` | `tests/run_diff_artifact.rs`: `tc_4303_patch_is_masked` |
| TC-4304 | FR-4304 | integration | `capture_diff = false`, and separately a read-only run | Run headless with a fake runner | `diff` null; no new objects in `.git/objects` from capture | `tests/run_diff_artifact.rs`: `tc_4304_disabled_and_read_only_skip_capture` |
| TC-4305 | FR-4305 | integration | Stored run fixture with `diff` and `diff.patch` | `runs show <id>`, `--json`, `--patch`, `--patch --json` | Changes block, JSON field, raw patch, exit 2 | `tests/run_diff_artifact.rs`: `tc_4305_runs_show_changes_and_patch` |
| TC-4306 | FR-4306 | unit | Stored run fixture | MCP `runs_show` with and without `include_patch` | `diff` present; `patch` only with flag, ≤ 256 KiB | `src/runs_view.rs`: `tc_4306_mcp_runs_show_diff_and_patch` |
| TC-4307 | FR-4307 | integration | Stored run fixture; web server in view-only and `--web` | `GET /api/runs/{id}`, `GET /api/runs/{id}/patch`, unknown → 404, no token → 401; dashboard Runs detail renders Changes | Fields and status codes as specified; Runs detail shows totals and file rows | `src/web/runs_api.rs`: `tc_4307_runs_api_diff_and_patch`; `tests/web_runs_diff.rs`: `tc_4307_runs_detail_changes_section_in_headless_chrome` (ignored browser test) |
| TC-4308 | FR-4308 | integration | Terminal run with `diff.patch` over the size budget; a run whose `diff.patch` is a symlink | Prune; `runs show --patch` | Run deleted with patch; symlink not followed, error reported | `tests/run_diff_artifact.rs`: `tc_4308_retention_and_symlink_for_patch` |
| TC-4309 | NFR-4300 | integration | Temp repo with 2,000 tracked files | Time start snapshot + end snapshot + diff | Total < 500 ms on the test machine (generous CI factor allowed via env); forced timeout path yields `timeout` and the run succeeds | `tests/run_diff_artifact.rs`: `tc_4309_capture_overhead_and_timeout` |

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| Manifest | New optional `diff` object (`#[serde(default)]`), schema_version stays 1. Fields: `base_head`, `start_tree`, `end_tree`, `files`, `insertions`, `deletions`, `file_list`, `file_list_truncated`, `patch_bytes`, `patch_truncated`, `masked_count`, `captured_ms`, `concurrent_active_runs`, `skipped_reason`, `error`. | Old manifests load with `diff = null`; old binaries ignore the field. | TC-4301, TC-4305 |
| Git safety | Only `rev-parse`, `add -A` on a temporary index, `write-tree`, `diff`. Loose tree/blob objects are left for normal `git gc`. No commit, ref, stash, or checkout. | Turning `capture_diff` off removes all git calls. | TC-4300, TC-4304 |
| Security | Masking and symlink rules of SPEC-run-journal apply. Patch is local only; no upload. | — | TC-4303, TC-4308 |
| API | `GET /api/runs/{id}` adds `diff`; new `GET /api/runs/{id}/patch`; MCP `runs_show` adds `include_patch`. | Additive. | TC-4306, TC-4307 |

## 7. Implementation plan

| Order | Change | Files / modules | Requirement IDs | Verification |
| --- | --- | --- | --- | --- |
| 1 | Snapshot/diff module (temp index, write-tree, diff, numstat, bounds, masking, timeout) | `src/run_diff.rs` (new), `src/lib.rs` | FR-4300..4303, NFR-4300 | TC-4300..4303, TC-4309 |
| 2 | Manifest field, patch file I/O with symlink/atomic rules, retention | `src/run_journal.rs` | FR-4301, FR-4308 | TC-4308 |
| 3 | Wire start/end capture into the headless run path; `[runs] capture_diff` | `src/cli.rs`, `src/settings.rs` | FR-4300, FR-4301, FR-4304 | TC-4304 |
| 4 | `runs show` text/JSON/`--patch`, MCP `runs_show include_patch` | `src/cli.rs`, `src/runs_view.rs`, `src/mcp_server.rs` | FR-4305, FR-4306 | TC-4305, TC-4306 |
| 5 | HTTP field + patch route + dashboard Runs detail section | `src/web/runs_api.rs`, `src/web/server.rs`, `src/web/access.rs`, `src/web/assets/runs.js` | FR-4307 | TC-4307 |
| 6 | Docs | `docs/API.md`, `README.md` runs section, `CHANGELOG.md` | all | `python3 scripts/check-spec.py --all`, `python3 scripts/check-tc-links.py` |

## 8. Review and test exit criteria

- [ ] FR-4300..FR-4308 and NFR-4300 map to `tc_4300`..`tc_4309` tests.
- [ ] `bash scripts/check-spec.sh docs/specs/SPEC-run-diff-artifact.md` passes.
- [ ] `python3 scripts/check-spec.py --all` and `python3 scripts/check-tc-links.py` pass.
- [ ] Full gate passes.
