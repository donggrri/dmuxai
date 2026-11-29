# SPEC: stage-skills (map skills to graph stages)

Status: Implemented in tree (PR #93). Requested by Dongjin 2026-10-22 KST; open questions decided 2026-10-22 14:25 KST.
Owner: donggrri
Created: 2026-10-22
Baseline: `1b9861a` (origin/main)
Related: SPEC-plan-gate (judge, plan, approval), SPEC-agent-graph-orchestration (NodeRole), SPEC-acp-runners, SPEC-grok-runner, SPEC-model-policy, `src/skills.rs`, design note `ACP-DEFAULT-AND-QUESTIONS` (question card)
Amended: [SPEC-grill-interview](SPEC-grill-interview.md) FR-3915 replaces FR-1512's "only if a question skill is attached" trigger on the complex path with the mandatory built-in grill interview; the 5-round cap (`max_rounds`) is kept.

## 1. Decision summary

Users can attach any Agent Skill (a folder with `SKILL.md`) to a dmuxai stage, for example Matt Pocock's `grill-me` to planning. When a turn for that stage starts, dmuxai hands the skill to the runner, either through the runner's native skill folder or by putting the SKILL.md text into the stage prompt. Runners are decided: Cursor legacy (headless), agy headless, Grok ACP, opencode headless, codex.

## 2. Today on main (`1b9861a`)

- **Stages.** The graph pre-steps are `judge` (simple or complex verdict) and `planner` (strict JSON plan), then `approval`, which runs no model. After that come the node roles in `NodeRole` (`src/graph/types.rs`): `orchestrate`, `research`, `explore`, `test`, `implement`, `draft`, `plan`, `route`, `review`. A simple prompt runs as a single node with no plan.
- **Config.** `dmuxai.toml` in the workspace and the user config, parsed in `src/settings.rs` (`DmuxToml`). There is no stage-level prompt or skill setting.
- **Skills.** `src/skills.rs` discovers `<workspace>/.agents/skills/<id>/SKILL.md`. When the user picks a skill, `app.rs:9778` adds only `[Skill: name]\ndescription` before the prompt. The SKILL.md body is not sent.
- **CLI discovery seen on the box:**
  - cursor-agent 2026.10.19 has slash and skill expansion in print mode (`--disable-slash-commands` turns it off).
  - The grok 1.0.67 binary mentions `.grok/skills`, `.agents/skills` and `.claude/skills`.
  - The agy 1.2.2 binary mentions `.agents/skills` and `~/.gemini/config/skills`.
  - opencode 1.19.3 is listed by its docs as reading `.opencode/skill`, `.claude/skills` and `.agents/skills`. Not yet verified on the box.

## 3. Config

```toml
# dmuxai.toml (workspace) or the user config
[skills.sources]
grill-me = { git = "https://github.com/mattpocock/skills", subdir = "grill-me", rev = "<commit-sha>" }  # pinned
local-review = { path = "./skills/review-checklist" }
```

Git sources set `git` and a full 40-character `rev` SHA (never `path` alongside `git`); use optional `subdir` to point at a subfolder inside the repository (or inside a local `path` source).

```toml

[stages.planner]          # graph pre-step
skills = ["grill-me"]
[stages.judge]
skills = []               # judge stays strict JSON; skills are rejected here unless forced
[stages.review]           # NodeRole
skills = ["local-review"]
[stages.implement]
skills = ["tdd"]          # resolved from discovered dirs
delivery = "auto"         # auto | native | inject
```

```toml
[skills]
chat = false              # FR-1514: true also attaches stage skills to 1-node chat runs

[stages.planner]
max_rounds = 5            # FR-1512: interview cap (1..5)
optional = []             # FR-1507: names that may be missing
```

Per-task override: `/plan --skills grill-me,-implement:tdd,review:local-review <prompt>`. `stage:name` targets a stage; a bare name targets `planner`; `-` removes. The approval card shows the effective skills of each step.

## 4. Requirements

| ID | Requirement |
|---|---|
| FR-1500 | `[stages.<stage>] skills = [..]` is accepted for `judge`, `planner` and every `NodeRole` name. An unknown stage name is a startup config problem, not a crash. The `spec` role (SPEC-spec-first-workflow FR-3501) is a stage too. |
| FR-1501 | A skill reference resolves in this order: an explicit `[skills.sources]` entry, then a workspace path (`./...`), then discovered dirs `.agents/skills`, `.claude/skills`, `.cursor/skills`, `.grok/skills`, then the user-level dirs `~/.agents/skills` and `~/.claude/skills`. The first match wins, and the resolved path is shown. |
| FR-1502 | A git source sets `git` and `rev` as a full 40-character commit SHA (never `path` alongside `git`), and may set `subdir` for a subfolder inside the repository. dmuxai never downloads an unpinned or branch-only source. A fetch is only the explicit `dmuxai skills sync` (or `/skills sync`) command, never automatic at run time; it checks out exactly that commit under `.dmuxai/skills-cache/<name>-<sha>` and verifies `HEAD`. **Every pinned commit also needs a one-time approval** (`/skills approve <source>`, stored in `.dmuxai/skill-approvals.json`); when the pin changes, the skill is blocked until approved again. |
| FR-1503 | Delivery `auto` uses `inject` for every runner. `native` is opt-in per runner (FR-1504). This keeps behaviour identical across Cursor, agy, Grok, opencode and codex. |
| FR-1504 | `native` delivery copies the resolved skill folder into the per-run folder `.dmuxai/run-skills/<run>/<runner skill dir>/<id>` and the prompt only points the agent at that SKILL.md, which it reads with its own file tool. It never writes into the user's repo skill dirs or home dirs. Runners without a mapping fall back to `inject`. |
| FR-1505 | `inject` puts the full SKILL.md body, without frontmatter, into the stage prompt inside a `<skill name=…>` block, before the task text. Referenced files are listed by path, not inlined. |
| FR-1506 | Limits: 32 KB per SKILL.md and 64 KB per stage in total. If either limit is exceeded, preflight fails with a clear message. Nothing is truncated silently. |
| FR-1507 | Preflight runs before the judge. It lists missing, unpinned, oversize or unreadable skills. A missing skill on a required stage blocks the run. With `optional = true`, the run continues with a warning. |
| FR-1508 | Judge output must stay strict JSON, so skills on `judge` are rejected unless `force = true`. A judge with injected skills still uses the existing JSON fallback rules. |
| FR-1509 | Per-task overrides (`/plan --skills a,-stage:b`) add to or remove from the stage mapping for that run only. `stage:name` targets a stage, a bare name targets `planner`, `-` removes. Skills cannot be added to `judge` this way. They are recorded in the run record. |
| FR-1510 | `.dmuxai/skill-runs/<run id>.json` stores, per stage and node, the skill id, runner, origin, SHA-256 of SKILL.md, git commit (if any), delivery mode, the overrides and the interview round count. |
| FR-1511 | The existing `.agents/skills` picker (`app.rs:9778`) switches to `inject` of the full body under the same limits. |
| FR-1512 | A question-asking skill on `planner` (frontmatter `interactive: true`, source `interactive = true`, or a name/description mentioning grill, interview or questions) runs a read-only **planning interview** before the JSON plan turn. Each round is a visible chat turn; the user answers with the next chat message. The interview ends when the agent prints `DMUXAI_INTERVIEW_DONE`, the user types `/skills done`, or **round 5** (or a lower `max_rounds`) is reached; the last round tells the agent not to ask more. The answers and summary go to the plan turn; the question skill is not injected into the JSON plan turn. Cancelling a round cancels the interview and restores the prompt. |
| FR-1513 | The dashboard writes `[stages.<stage>] skills` into the workspace `dmuxai.toml` (other keys kept) after a confirm dialog. Changes apply to the next prompt (settings are re-read at preflight). |
| FR-4101 | Built-in skills are part of the stage map: `GET /api/skills` includes each bundled built-in skill (at least `grilling` from `skills/builtin/grilling/`) as a read-only row with source `builtin` and stages `interview` and `plan`, even when no `[stages]` config exists. A missing bundle is reported as missing or an error, never silently omitted. Saving writes only configured `[stages]` skills and never persists a built-in row; a configured row with the same id is reported separately or marks the built-in as overridden (#405). |
| FR-1514 | Stage skills attach to graph stages by default: judge (forced only), planner, and nodes of multi-step or complex runs. A 1-node run (simple route or `/direct`) gets them only with `[skills] chat = true` or an explicit per-task override. |
| FR-1515 | `dmuxai skills [list\|sync\|approve <source>]` CLI and TUI `/skills [list\|sync\|approve <source>\|done]`. |
| FR-1516 | The read-only policy of an interview round applies to that round only; later graph nodes run with their own policy. Cursor CLI keeps a chat in ask mode once a read-only turn ran in it, so after a read-only Cursor turn the next write turn starts a fresh Cursor chat and gets the transcript as context. Implement and draft steps are told they have write access, so earlier read-only replies in the context are not copied. Interview rounds tell the agent not to run shell commands (agy headless denies them in read-only mode and fails the turn). |
| FR-1517 | Skills, overrides and interview state are per run. In one long conversation, a new `/plan` starts from the stage map again: the overrides, the interview answers and the run-skills folder of an earlier topic are not reused, while the chat context still carries over. |
| FR-3880 | `render_map` (TUI `/skills` and `dmuxai skills list`) computes column widths from the rows with a sane maximum (truncating overlong names with `…`) so status, delivery and origin stay aligned for long skill names, and its hint lists `/skills approve <source>, /skills sync, /skills done` (#102). |
| FR-3881 | Git skill sources document `subdir` (never `path` with `git`) in SPEC-stage-skills, README and `docs/API.md`, and root `dmuxai --help` lists `dmuxai skills [list\|sync\|approve <source>]` (#173). |
| UX-1500 | TUI `/skills` shows the stage→skill map with source and status (ok, missing, unpinned, oversize). The dashboard Settings page shows and edits the same map, writing `dmuxai.toml` after confirmation. |
| UX-4100 | The dashboard `Stage skills` table shows the built-in rows with source `builtin` and no edit or remove controls. With no configured stage skills it shows an explanatory empty state saying that no `[stages]` skills are configured and that built-in skills such as `grilling` are always active. A failed `/api/skills` fetch keeps the existing error state and does not claim there are no skills (#405). |
| UX-1501 | The plan approval card shows the skills of each step and lets the user remove or add them before approving. |
| NFR-1500 | Skill text is treated as untrusted prompt content. It never changes runner permissions, the model policy, the allowed runners or the sandbox. |

## 6. Per-runner delivery

| Runner | Native skill dir (FR-1504, opt-in) | Default (inject) | Notes |
|---|---|---|---|
| Cursor legacy (`cursor-agent --print`, composer-2.5 non-fast) | `.dmuxai/run-skills/<run>/.cursor/skills/<id>` + pointer | yes | |
| Grok ACP | `.dmuxai/run-skills/<run>/.grok/skills/<id>` + pointer | yes | Interview rounds are normal chat turns. |
| agy headless | `.dmuxai/run-skills/<run>/.agents/skills/<id>` + pointer | yes | The home dir (`~/.gemini/config/skills`) is never written. |
| opencode headless | `.dmuxai/run-skills/<run>/.agents/skills/<id>` + pointer | yes | |
| codex | `.dmuxai/run-skills/<run>/.agents/skills/<id>` + pointer | yes | |

## 5. Acceptance scenarios and test design

| ID | Test |
|---|---|
| TC-1500 | Config with stages planner, review and an unknown stage parses, and the unknown one is reported (FR-1500). |
| TC-1501 | Resolution order and resolved path with fixture dirs (FR-1501). |
| TC-1502 | A git source without a SHA is rejected. No network at run time (FR-1502). |
| TC-1503 | Inject block contents and order in the planner prompt, frontmatter stripped (FR-1503, FR-1505). |
| TC-1504 | Native mode creates a temp overlay and leaves the repo and home dirs unchanged (FR-1504). |
| TC-1505 | Size limits block the run with a message (FR-1506). |
| TC-1506 | Preflight blocks on a missing required skill and continues on an optional one (FR-1507). |
| TC-1507 | A judge skill is rejected without `force` (FR-1508). |
| TC-1508 | Override add/remove and the run record (FR-1509, FR-1510). |
| TC-1509 | The picker injects the full body (FR-1511). |
| TC-1510 | Hands-on: grill-me on planner with Grok ACP (card) and Cursor legacy (next-turn chips) (FR-1512). |
| TC-1511 | UI map, the edit round-trip, the approval card skills, the built-in `grilling` row and the no-config empty state (FR-4101, UX-1500, UX-1501, UX-4100; `src/web/server.rs` `tc_1511_builtin_skill_rows`, `src/web/assets.rs` `tc_1511_builtin_skill_rows_and_empty_state`). |
| TC-1512 | Skill text that asks for `--yolo` or a different model changes nothing (NFR-1500). |
| TC-1513 | Sync from a local fixture git repo (no network), approval required, a new pinned commit needs approval again (FR-1502, FR-1515). |
| TC-1514 | Interview round cap, `/skills done`, and no stage skills on a 1-node run (FR-1512, FR-1514). |
| TC-1515 | Interview policy is cleared after the round; a Cursor write turn after a read-only one starts a fresh chat; implement steps get the write note (FR-1516, unit). |
| TC-3880 | `render_map` keeps the status column aligned with long and overlong skill names and lists `/skills approve <source>, /skills sync, /skills done` (FR-3880; `src/stage_skills.rs` `tc_3880_render_map_aligns_long_skill_names_and_lists_all_commands`). |
| TC-3881 | Root `dmuxai --help` lists `dmuxai skills [list\|sync\|approve <source>]` and SPEC/README/`docs/API.md` document `subdir` for git sources (FR-3881; `src/main.rs` `tc_3881_help_lists_skills_and_docs_document_subdir`). |

Hands-on (§8): one long TUI session per agent: Grok ACP, agy headless with `gemini-3.8-flash`, Cursor legacy with composer-2.5 (non-fast only).

| ID | Test |
|---|---|
| TC-1516 | Topic A: `/plan` with grill-me on planner runs a visible interview that follows the skill, stops at `max_rounds` (5, or lower when set) or `/skills done`, and the plan uses the answers (FR-1512, OQ-1500). |
| TC-1517 | Topic A implement: after approval the implement node edits the file (FR-1516). |
| TC-1518 | Topic B, unrelated, `/plan --skills=-grill-me` with the review stage: no interview, the review node follows the local skill (`REVIEW-CHECKLIST-V1`), native delivery creates `.dmuxai/run-skills/<run>/<runner dir>/review-checklist` (FR-1504, FR-1509). |
| TC-1519 | Run records `.dmuxai/skill-runs/<run>.json` hold stage, node, origin, sha256, commit and delivery (FR-1510). |
| TC-1520 | Topic A follow-up after topic B: the agent recalls topic A decisions (context carries over) and no topic B skill or plan leaks into it (FR-1517). |
| TC-1521 | Plain chat question in the same session: a 1-node turn gets no stage skills (FR-1514, OQ-1502). |
| TC-1522 | The status bar keeps the chosen model through all topics (Cursor composer-2.5, agy gemini-3.8-flash, Grok default). |
| TC-1523 | A follow-up sent from the dashboard lands in the same conversation and is answered (dashboard parity). |
| TC-1524 | A changed pin is blocked until `/skills approve` (OQ-1501; covered by TC-1513 with a fixture repo, checked once by hand). |
| TC-1525 | Light-theme screenshots: TUI `/skills`, dashboard Skills map, approval card with a `skills:` line (UX-1500, UX-1501). |

## 7. Decisions (Dongjin 2026-10-22 14:25 KST)

- OQ-1500 → a question skill runs at most 5 rounds; the user can end earlier (`/skills done`).
- OQ-1501 → a git skill needs a full SHA pin **and** a one-time UI approval whenever the pinned commit changes.
- OQ-1502 → skills attach to graph stages by default; 1-node chat runs only when chosen explicitly (`[skills] chat = true` or a per-task override).
