# REVIEW: Cursor sidebar multi-agent changed files

Status: complete
Reviewer: DmuxAI
Date: 2026-12-21
Spec: [SPEC-cursor-sidebar-mcp.md](../specs/SPEC-cursor-sidebar-mcp.md)
Issue: GitHub #517

## Scope compliance

- FR-5130: an agent reply with a matching `GET /api/docs/changes` turn gets a collapsed card titled `변경된 파일 (N) +X -Y` listing only that turn's files, with `M` / `A` / `D` and `+N -M`. Covered by `tc_5130_turn_card_lists_only_that_agents_files`.
- FR-5131: `cursor-agent` (including the `agent` and `cursor` aliases), `agy`, `opencode`, and another runner (`grok`) each keep their own step. A mismatched agent and another conversation's turn are left out. Covered by `tc_5131_multi_agent_steps_stay_on_their_own_turns`.
- UX-5132: the summary bar sits above the composer. Shared files show editor badges in transcript order. Two or more agents add `전체` and agent pills, with `cursor-agent`, `agy`, and `opencode` first. Alias-only runs show one `cursor-agent` badge and no pills. Covered by `tc_5132_summary_bar_badges_and_agent_filters`.
- UX-5133: `M` and `A` rows post `openFile`. `Diff` and a deleted row post `openDiff`. `HEAD` vs the working tree uses a read-only `dmuxai-diff` document. Added, deleted, binary, and non-git cases return a notice and do not throw. Covered by `tc_5133_open_diff_handles_added_deleted_and_non_git`.
- NFR-5134: `..`, absolute paths, and a symlink out of the worktree are rejected. Changed-file rendering uses `createElement` and `textContent`. `editors/vscode/lib/changedFiles.js` has no `innerHTML`. Covered by `tc_5134_blocks_traversal_symlinks_and_inner_html`.
- UX-5135: long paths split into a basename and a muted directory, and CSS ellipsizes them with `min-width: 0`. `#changedSummary` is after the transcript and before the composer. Covered by `tc_5135_narrow_sidebar_truncates_paths_above_composer`.
- NFR-5136: the host reads the existing `GET /api/docs/changes` payload. Unattributed `working_tree` entries are not badged. No MCP tool is added. Covered by `tc_5136_reuses_changes_api_without_new_mcp_tools`.
- Non-goals held: no new MCP tools, no `.github/workflows` change, no `.cursor/mcp.json` commit, no inline sidebar patch viewer.

## Commands and results

| Command | Result |
| --- | --- |
| `node --test editors/vscode/test/*.test.js` | 66 passed, 0 failed |
| `python3 scripts/check-spec.py --all` | 151 specs, 151 pass, 0 fail |
| `python3 scripts/check-tc-links.py` | 1772 defined, 1639 strong, 0 orphan, 0 undefined-test, 0 stale |
| `bash scripts/check-spec.sh docs/specs/SPEC-cursor-sidebar-mcp.md` | PASS |
| `cargo fmt --check` | exit 0 (`rustup run stable`, rustc 1.100.1) |
| `cargo test --locked --test editor_cursor` | 53 passed, 0 failed, 1 ignored (`tc_5013` Cursor GUI smoke) |

Rust source other than `tests/editor_cursor.rs` did not change, so no extra Rust test target was run. The default toolchain on this machine is 1.83 and cannot parse edition 2024; the gates above used stable 1.100.1.

## Residual risk

- Live Cursor GUI click-through was not exercised. Open and diff behavior is covered with a temp git repo and injected editor calls.
- `git show` is capped at 1 MiB and 8 seconds. Larger files show `Diff unavailable: file is too large.`
- A changes fetch that fails after a previous success keeps the last payload. Cards still attach only when `message_id` matches an agent message in the current transcript.
- The runner id `agent` is displayed as `cursor-agent`, matching the Cursor CLI name. A custom runner literally named `agent` would share that badge.

## Intentionally untested

- TC-5013 stays ignored: this environment has no Cursor GUI.
- Live WSL `git show` from a Windows host. Path checks reuse `pickOpenRoot`, and the diff planner is tested on a local git repo.

## Rollback

Revert `editors/vscode/lib/changedFiles.js`, the sidebar summary element, and the `openDiff` handler. `GET /api/docs/changes` stays for the web chat. No database or MCP protocol rollback.
