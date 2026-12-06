# PLAN: Grokbot panel (requester tag, memory CLI with trusted write lane, dashboard panel)

Spec: [SPEC-grokbot-panel](../specs/SPEC-grokbot-panel.md). Tasks: [TASKS-grokbot-panel](../tasks/TASKS-grokbot-panel.md).

Goal: let an external orchestrator (Grok Bot first) hand work to dmuxai through the existing `dmuxai run` CLI, see its requests in a dashboard panel, and manage shared memory through a CLI. No MCP change (VISION hold), no new store, no network call to the orchestrator, approvals stay human-only.

## Ordering and PRs

| PR | Scope | Requirements | Status |
| --- | --- | --- | --- |
| 1 | `--requester` / `--request-note` on runs, manifest fields, `runs list|show`, `/api/runs` | FR-4450..FR-4452 | merged (#445) |
| 2 | `dmuxai memory` CLI, `[memory] trusted_requesters`, trusted write lane, lane log, `proposedBy` | FR-4459..FR-4463 | in review |
| 3 | `GET /api/grokbot`, Grokbot panel, `docs/GROKBOT.md`, shared state base recipe, VISION memory wording | FR-4453..FR-4458, NFR-4464, NFR-4465, FR-4469 | next |
| 4 (Phase 2) | auto handoff proposal, Memory section in the panel, reply box | FR-4466, UX-4467, UX-4468 | later |

## PR 2 design (smallest change that meets FR-4459..FR-4463)

1. **Settings** (`src/settings.rs`): `MemoryToml.trusted_requesters` -> `MemoryConfig.trusted_requesters: Vec<String>` (default empty). Read from the user config only: a workspace value is dropped with the warning `[memory] trusted_requesters in workspace dmuxai.toml is ignored (user config only)`, following the `[board]` precedent. Invalid labels are ignored with a warning. Reuse the PR 1 requester validator (`src/run_journal.rs`).
2. **Memory core** (`src/memory.rs`): entry id = `e` + 8 hex of sha256(`<target>\n<entry line>`); `list_entries`; lane methods `lane_add`, `lane_edit`, `lane_remove` built on the existing `save` semantics (target rules, frontmatter and index creation, `validate_text`, duplicate detection) with src tag `requester:<R>`; atomic replace (temp file, append lane-log line, rename; on log failure keep the entry file unchanged); `Proposal.proposed_by` as an optional additive field. Never touch `human.md`. Reuse `FILE_MUTEX`.
3. **CLI** (`src/cli.rs`, `src/main.rs`): new `memory` subcommand with `context|search|list|pending|propose|add|edit|remove`, `-C`, `--json`, `--requester` (env fallback `DMUXAI_REQUESTER`), per-subcommand help that carries the allowed/never lists. Not configured -> exit 3; untrusted requester, trusted-only-by-workspace, or `DMUXAI_RUN_ID` set -> exit 5; unknown id 3; duplicate 4; validation and usage 2. There is no approve or reject verb.
4. **Web JSON**: `GET /api/memory` pending proposals carry `proposedBy`; the shape is otherwise unchanged. The panel display of it is PR 3.
5. **Docs by hand**: spec rows (done), this plan, tasks, CHANGELOG, `docs/API.md` section "`dmuxai memory`".

## Risks and mitigations

- **A coding agent writes memory without approval.** The lane refuses when `DMUXAI_RUN_ID` is set and when trust comes from a workspace config; the allowlist is user-level and empty by default; every write is logged without text. A local process that is not a dmuxai child could still claim a trusted label; this is accepted for a single-user box and stated in the spec.
- **Secrets or private data in memory.** The existing keyword filter and the 200-character limit still apply to every path; the help text and docs say it is not DLP. Grok Bot owns the content it writes.
- **Prompt growth.** Context budgets (3000 total, 900 per section) are unchanged.
- **Test isolation.** CLI tests use a temp vault, a temp user config via `XDG_CONFIG_HOME`, and scrub `DMUXAI_RUN_ID` / `DMUXAI_REQUESTER` from the environment.

## Rollback

PR 2 adds an optional manifest-free change: one optional `proposedBy` field, one optional config key and one new subcommand. Reverting the PR removes them; old queue files and configs keep loading (serde defaults, unknown key ignored by older versions). `queue/lane-log.jsonl` is an append-only side file that older versions ignore.

## Verification

Narrow: `cargo test --test memory_cli`, `cargo test --lib tc_4461 tc_4462 tc_4463`. Then the repository gates: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --all-features`, `python3 scripts/check-spec.py --all`, `python3 scripts/check-tc-links.py`.
