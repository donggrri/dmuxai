# PLAN: Grokbot panel (requester tag, memory CLI with trusted write lane, panel as a plugin)

Spec: [SPEC-grokbot-panel](../specs/SPEC-grokbot-panel.md). Tasks: [TASKS-grokbot-panel](../tasks/TASKS-grokbot-panel.md).

Goal: let an external orchestrator (Grok Bot first) hand work to dmuxai through the existing `dmuxai run` CLI, see its requests in a dashboard panel, and manage shared memory through a CLI. No MCP change (VISION hold), no new store, no network call to the orchestrator, approvals stay human-only.

**Change of plan (Dongjin, t874u, 2026-12-06): the Grokbot panel is a plugin, not core.** Core keeps requester tagging and the memory CLI with its write lane. The panel and its data endpoint become a `grokbot` plugin (kind `service`, official) that reads through a read-only Host API and renders through a dashboard panel slot. The earlier core PR 3 (`GET /api/grokbot`, sidebar panel) is cancelled and its code was never pushed.

## Ordering and PRs

| Step | Scope | Requirements | Status |
| --- | --- | --- | --- |
| 1 | `--requester` / `--request-note` on runs, manifest fields, `runs list|show`, `/api/runs` | FR-4450..FR-4452 | merged (#445) |
| 2 | `dmuxai memory` CLI, `[memory] trusted_requesters`, trusted write lane, lane log, `proposedBy` | FR-4459..FR-4463 | merged (#456) |
| 3 | Docs only: plugin decision, plan, tasks, `docs/GROKBOT.md`, VISION wording, requirements for the plugin work (spec section 6.1) | FR-4495..FR-4499 (requirements) | this PR |
| 4 | Plugin runtime (SPEC-plugins PR 2a): manifest, trust, env rules, `plugin` subcommands | SPEC-plugins | in progress (`feat/plugin-runtime`, another job; not touched here) |
| 5 | Minimal read-only Host API, scoped capability token, service launcher, plugin-server key, lifecycle: pulled forward from SPEC-plugins PR 5 | FR-4496, FR-4498, FR-4499 | planned |
| 6 | Dashboard panel slot: `[[panels]]` registry, proxy with panel tickets, sandboxed iframe, navigate message: pulled forward from the reserved block 4590..4599 (SPEC-plugins PR 8+) | FR-4497, FR-4498 | planned |
| 7 | `grokbot` plugin in `plugins/grokbot/` (default, OQ-4458), official install from files embedded in the core binary, panel, `docs/GROKBOT.md` update | FR-4453..FR-4458, NFR-4464, NFR-4465, FR-4469, FR-4495 | planned |
| 8 (Phase 2) | auto handoff proposal, Memory section in the panel, reply box (the reply box needs a write scope, so its own decision) | FR-4466, UX-4467, UX-4468 | later |

Steps 5 and 6 are the only core changes the panel needs, and both are generic: any plugin can use the read-only Host API subset and the panel slot. The only new data route is `GET /api/memory/pending` (CLI equivalent `dmuxai memory pending --json` exists). SPEC-plugins' row "0. Prerequisite" and OQ-4501 ("Grokbot PR 3 merges into the dashboard first") no longer apply to the panel and need that update in the plugin spec.

## Plugin design summary (details and tests: spec section 6.1)

- **Shape.** One executable Python 3 standard-library script plus static files, no build step. Manifest permissions are `runs.read`, `board.read`, `memory.pending.read` and `panel = ["embed"]`; nothing writes.
- **Data.** The plugin polls the Host API (`/api/runs?requester=`, `/api/runs/{id}`, `/api/board`, `/api/memory/pending`), derives the request list, needs-you list and requester filter, and serves `api/grokbot` JSON plus `panel/` static files on its own loopback server.
- **Embedding.** The dashboard reverse-proxies the plugin server (GET only, size and time limits, forced CSP) and embeds the panel in `<iframe sandbox="allow-scripts">` with no `allow-same-origin`. The iframe can only post a validated `navigate` message (Board, Runs, Memory settings).
- **Tokens (#452, #355).** The dashboard token never reaches the plugin or the iframe URL. The plugin gets a scoped Host API capability token and a plugin-server key from the host; its server rejects requests without the key (fail closed, no peer-uid reliance); the browser reaches it through an in-memory panel ticket in the URL path that cannot call any dashboard API. Scope is a host-side guard against bugs, not a sandbox (#452).
- **Failure.** A stopped or crashing plugin shows an error state in its panel and never affects runs or other panels.

## Risks and mitigations (plugin split)

- **The plugin slips behind the plugin runtime.** The CLI loop and the memory lane already work without a panel; `docs/GROKBOT.md` documents them. Steps 5 and 6 are small and can ship before the plugin.
- **Panel ticket or plugin data leaks locally.** Tickets are random, in memory, path-scoped and GET-only; the plugin server needs its key; responses are masked and carry no paths or prompts. A user-privileged process can still read user files (#452), which the docs say.
- **Slot design grows.** v1 allows one placement (`sidebar`), one iframe mode and one inbound message type; anything else needs its own decision.

## PR 2 design (smallest change that meets FR-4459..FR-4463)

1. **Settings** (`src/settings.rs`): `MemoryToml.trusted_requesters` -> `MemoryConfig.trusted_requesters: Vec<String>` (default empty). Read from the user config only: a workspace value is dropped with the warning `[memory] trusted_requesters in workspace dmuxai.toml is ignored (user config only)`, following the `[board]` precedent. Invalid labels are ignored with a warning. Reuse the PR 1 requester validator (`src/run_journal.rs`).
2. **Memory core** (`src/memory.rs`): entry id = `e` + 8 hex of sha256(`<target>\n<entry line>`); `list_entries`; lane methods `lane_add`, `lane_edit`, `lane_remove` built on the existing `save` semantics (target rules, frontmatter and index creation, `validate_text`, duplicate detection) with src tag `requester:<R>`; atomic replace (temp file, append lane-log line, rename; on log failure keep the entry file unchanged); `Proposal.proposed_by` as an optional additive field. Never touch `human.md`. Reuse `FILE_MUTEX`.
3. **CLI** (`src/cli.rs`, `src/main.rs`): new `memory` subcommand with `context|search|list|pending|propose|add|edit|remove`, `-C`, `--json`, `--requester` (env fallback `DMUXAI_REQUESTER`), per-subcommand help that carries the allowed/never lists. Not configured -> exit 3; untrusted requester, trusted-only-by-workspace, or `DMUXAI_RUN_ID` set -> exit 5; unknown id 3; duplicate 4; validation and usage 2. There is no approve or reject verb.
4. **Web JSON**: `GET /api/memory` pending proposals carry `proposedBy`; the shape is otherwise unchanged. The panel display of it belongs to the `grokbot` plugin.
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
