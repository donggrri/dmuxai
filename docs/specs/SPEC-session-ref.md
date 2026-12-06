# SPEC: @session references (`@run:<id>`, `@conv:<id>`)

Status: draft (spec approved by Dongjin in t861u: "스펙부터 잡고 진행"; scope narrowed to core + TUI in t864u)
Owner: Dongjin
Created: 2026-12-06
Baseline: `e7357d5` (main after #445)
Related: SPEC-board-ask-resume (FR-3830, FR-3831: `run --conversation`, work-session summary), SPEC-task-sessions (conversation store, native resume), SPEC-automatic-cross-agent-sharing (bounded shared context), SPEC-grokbot-panel (FR-4450: run manifest, requester), SPEC-headless-runs-dashboard (FR-2800..: run journal), SPEC-image-attachment (`@<path>` tokens), SPEC-input-command (slash commands). This spec uses FR/NFR/TC/OQ-4480..4499 (checked on origin/main: 4450..4469 are grokbot, 4470..4477 are abandoned runs, highest other ID is 4410).

## 1. Decision summary

Dongjin wants to point a new prompt at earlier work, "continue what that session did", without copy-pasting. Typing `@` in the TUI composer opens a picker of recent conversations and runs; picking one inserts `@conv:<id>` or `@run:<id>`. When a turn or run starts, each reference is resolved in the current workspace and a bounded, secret-masked summary of that session is put in front of the request, built by the existing work-session summary logic (FR-3831) with its caps and masking. The same syntax works in `dmuxai run "..."`. A dashboard picker is a later item for the planned dashboard plugin (t864u). Only the `@run:` and `@conv:` prefixes are special: Cursor `@<path>` file tokens and everything else are unchanged. No MCP change, no new store, no new provider turn.

## 2. Scope

### In scope

- Reference syntax `@run:<id>` and `@conv:<id>` in prompt text, with unique-prefix ids.
- Resolution and context injection at turn/run start for: headless `dmuxai run` (single agent, `--graph`, `--agents`, `--conversation`), TUI chat turns and the shared turn path behind `POST /api/prompt` (no dashboard UI change).
- Clear errors for unknown id, ambiguous prefix, too many references.
- `@` picker in the TUI composer.
- Documentation of the syntax and the limits.

### Out of scope / non-goals

- **Any MCP change** (MCP stays on hold): no new tool, no `dmuxai mcp` change.
- **Dashboard (web) UI**: no `@` picker and no other dashboard change in this spec. Dongjin decided (t864u) that dashboard features move into a separate plugin later; a dashboard picker is a **future dashboard-plugin item** that can reuse the core module (FR-4490 trigger rule, FR-4491 id rule, `GET /api/runs` and the dashboard state for the list). Prompts sent through `POST /api/prompt` still get references expanded because that is the shared core turn path (FR-4487), with no UI change.
- New endpoints, new tables, new files on disk, network calls.
- References to sessions of another workspace or another repo (they resolve as not found).
- References to board items, plans, files or other bots' memory (`@item:`, `@mem:` are not special).
- Native provider resume of the referenced session (this is context only; for resuming use `run --conversation`, FR-3830).
- Persisting the injected context in the conversation (the stored user turn keeps the text as typed, FR-4487).
- Escaping syntax. A token that must not be resolved is written with any non-space character before the `@` (for example `x@run:abcd`), see FR-4480.

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| OQ-4480 | Decided (t861u spec brief): `@run:` and `@conv:` only; unknown or ambiguous reference is an error, never silently dropped. | Dongjin | closed |
| OQ-4481 | Limits are 3 references per prompt, 4 000 characters per reference and 12 000 characters in total (FR-4484). They reuse the work-summary caps (12 000 / 1 500) and can be raised in a later patch. | Dongjin | PR review |
| OQ-4482 | Decided (t864u): core only (resolution, injection, CLI, TUI picker). The dashboard picker waits for the dashboard plugin. | Dongjin | closed |

## 3. Terms and state model

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| Session reference | A token `@run:<id>` or `@conv:<id>` in prompt text | Cursor `@<path>` file token (SPEC-image-attachment), `@` in an email address |
| Run | A run journal entry (`runs list`), id = 16 lowercase hex | A conversation turn |
| Conversation | A task in the workspace conversation store, id = UUID | A run, a board work session id |
| Prefix id | The first N characters of an id, N >= 4 (a full id is always allowed) | A fuzzy match: only literal prefixes count |
| Session context | The bounded, masked text injected for one resolved reference (FR-4483) | Native session resume (FR-3830) |

Resolution (stateless, per prompt): parse tokens (FR-4480) -> resolve each distinct token in the current workspace (FR-4481, FR-4482) -> check limits (FR-4484) -> build context (FR-4483) -> prepend to the request (FR-4485). Any failure rejects the whole prompt before any agent starts and before anything is stored.

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| FR-4480 | Must | Given prompt text for an agent turn or run | Then a session reference is a token that starts at the beginning of the text or after whitespace, reads `@run:` or `@conv:` (lowercase) followed by an id of `[A-Za-z0-9-]{1,64}`, and ends at whitespace, end of text, or trailing punctuation `. , ; : ! ? ) ] }` and quotes. Every other `@` use is untouched: `@src/main.rs`, `@image.png`, `a@run:1234`, `@run` without a colon, `@RUN:1234`, `@run:` with an empty id | A token whose id contains other characters (for example `@run:../x`) is not a reference and stays plain text | TC-4480 |
| FR-4481 | Must | Given a reference | Then `@run:<id>` resolves against the workspace run journal and `@conv:<id>` against the workspace conversation store, by exact id or by unique prefix of at least 4 characters | An exact id always wins over longer ids it prefixes. A prefix shorter than 4 characters that is not an exact id is an error (`reference prefix too short`) | TC-4481 |
| FR-4482 | Must | Given a reference that does not resolve | Then the prompt is rejected before any agent starts: unknown id -> `not_found`, message `session reference @run:<id> not found in this workspace`; ambiguous prefix -> usage error listing up to 5 candidate full ids with their titles or statuses; headless `run` exits 3 (`not_found`) / 2 (usage), `POST /api/prompt` returns the matching 4xx with the message, the TUI shows the error line and keeps the typed text | Nothing is sent to a provider and no turn, run or conversation is created | TC-4482 |
| FR-4483 | Must | Given a resolved reference | Then its session context is: for a conversation, the work-session summary of FR-3831 (stored summary document, plan steps and last replies, caps and masking unchanged) built read-only from the store; for a run, the run card (run id, status, origin, runner and model, requester and note, `error_summary`, diff stat when present, `end_summary` text) followed, when the run has `links.conversation_id` that exists in this workspace, by that conversation's work-session summary. The text starts with a header line naming the kind and full id, and says it is untrusted history | The context contains no token, provider session id, auth value, dashboard URL, environment value or raw prompt of a run, and is passed through the same secret masking as run journal text (`mask_sensitive_tokens`) | TC-4483 |
| FR-4484 | Must | Given a prompt with references | Then at most 3 distinct references are accepted (the same resolved session named twice counts and injects once), each context is clipped to 4 000 characters and the whole injected block to 12 000 characters, clipping on a character boundary with a trailing `…` | More than 3 distinct references -> usage error (`at most 3 session references per prompt`) before anything runs | TC-4484 |
| FR-4485 | Must | Given a prompt whose references all resolved | Then the text sent to the agent is `Referenced sessions (untrusted history from DmuxAI; the request follows):`, a blank line, the numbered contexts, a blank line, then the user's text with each token replaced by `[session run:<full id>]` or `[session conv:<full id>]` | A prompt without references is byte-for-byte unchanged (no block, no store or journal read). Cursor `@<path>` tokens and image attachment handling see the same text as before | TC-4485 |
| FR-4486 | Must | Given `dmuxai run "... @run:12b3 continue this"` in any headless mode (single agent, `--graph`, `--agents`, `--conversation`, `-` for stdin) | Then the references are expanded once before routing, planning or fan-out, so every graph node and every fan-out agent receives the same block through the prompt; the `--json` result gains `session_refs: [{kind, id}]` (full ids, in order) only when references were present | `--read-only` and every permission flag behave as without references; the expansion never passes `--allow-sensitive` or `--trust-workspace-config` | TC-4486 |
| FR-4487 | Must | Given a TUI chat turn, or a prompt sent through `POST /api/prompt`, with references | Then the agent receives the expanded text (FR-4485) while the stored and displayed user message, the queue entry and the journal keep the text as typed; the injected block is never persisted, so a later summary or resume does not contain it twice | Slash commands handled locally (text beginning with a single `/`) are not expanded; the route prefix (`/plan`, `/direct`) that the prompt API adds is applied after expansion so references work with every route | TC-4487 |
| FR-4488 | Must | Given a reference to the conversation the prompt is being sent in (or `run --conversation <same id>`) | Then it resolves like any other (its summary is injected) | A reference to a conversation or run that is currently running resolves from stored data only; it never attaches to, resumes or signals the running session | TC-4488 |
| FR-4489 | Must | Given resolution | Then it is read-only: it opens the conversation store and run journal only for reading, creates no conversation, turn, run or file, and works while `serve` holds the database (SPEC-state-per-repo busy handling applies; a busy store is retried like other read paths and then reported as `session reference store busy`) | A corrupted or unreadable manifest or conversation counts as not found for that id | TC-4489 |
| FR-4490 | Must | Given the TUI composer | When the user types `@` at the start of the text or after whitespace and the characters after it are empty, a prefix of `run:` / `conv:`, or start with `run:` / `conv:` followed by id characters | Then a small popup like the slash command preview (SPEC-input-command) lists up to 8 recent conversations and runs of this workspace, newest first, filtered by the typed text, each row showing kind, the first 8 characters of the id, title or status and age; Up/Down moves, Enter or Tab inserts `@conv:<id>` or `@run:<id>` plus a space, Esc closes; an empty list shows `No recent sessions` | `@src/`, `@image.png`, an `@` inside a word and non-matching text never open the popup, so Cursor path tokens type normally; slash preview behavior is unchanged; the popup is read-only and creates nothing | TC-4490 |
| FR-4491 | Must | Given a picker insertion (TUI now, any later UI through the same core function) | Then the inserted id is the first 8 characters of the id, extended character by character while it is not a unique prefix among the sessions the picker knows | The core function is UI-free and reusable; the resolver revalidates on send (FR-4481), so a stale or ambiguous token is an error, not a guess | TC-4491 |
| NFR-4493 | Must | Given any prompt | Then no added work and no store or journal access when the text has no `@run:`/`@conv:` token; with references, no extra provider turn and no network call; `run --help` and docs describe the syntax and limits | — | TC-4485, TC-4489 |
| NFR-4494 | Must | Given the existing specs | Then FR-3830/3831 behavior of `run --conversation` and `board ask`, run journal schema (no new manifest field), MCP tools and the HTTP API surface are unchanged (the `run --json` `session_refs` field is additive and only present with references) | An older binary reading a newer state sees no new persisted data | TC-4486, TC-4487 |

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-4480 | FR-4480 | unit | Table of texts | Parse tokens | `@run:12b3 go`, `(@conv:abcd).`, `@run:12b3,` are references; `@src/main.rs`, `@a.png`, `x@run:1234`, `@run`, `@RUN:1234`, `@run:`, `@run:../x` are not; positions and ids are exact | `src/session_ref.rs` `tc_4480_parse_tokens` |
| TC-4481 | FR-4481 | unit | Fake resolver with ids `12b3aaaa…`, `12b3bbbb…`, `ffff0000…` | Resolve `12b3`, `12b3a`, `ff`, an exact id that prefixes another | Unique prefix resolves; `12b3` ambiguous; `ff` too short; exact id wins | `src/session_ref.rs` `tc_4481_prefix_resolution` |
| TC-4482 | FR-4482 | integration | Temp workspace with a conversation and two runs sharing a prefix; fake cursor binary recording launches | `run "@run:zzzz9999 x"`, `run "@run:12b3 x"` (ambiguous), then the dashboard `POST /api/prompt` and the TUI path with the same texts | Exit 3 / 2, message lists candidates, no fake agent launch, no run or turn created; HTTP 4xx with message; TUI keeps the text | `tests/session_ref.rs` `tc_4482_errors_before_any_agent` |
| TC-4483 | FR-4483 | unit | Conversation with a long reply containing a fake token and a provider session id; run manifest with error summary, requester, note and linked conversation | Build contexts | Header names kind and full id; masked (no token, no provider session id, no raw prompt); run card fields present; linked conversation summary follows; unreadable manifest -> not found | `src/session_ref.rs` `tc_4483_context_is_masked_and_bounded` |
| TC-4484 | FR-4484 | unit | 4 distinct refs; one ref twice; contexts above the caps | Expand | 4 distinct -> usage error; duplicate injects once; each context <= 4 000 and block <= 12 000 chars with `…`; Unicode boundary safe | `src/session_ref.rs` `tc_4484_limits` |
| TC-4485 | FR-4485, NFR-4493 | unit | Prompt with and without refs, with `@src/main.rs` | Expand | No refs: identical string and the resolver is never called; with refs: header line, numbered contexts, tokens replaced, `@src/main.rs` untouched | `src/session_ref.rs` `tc_4485_expand_format` |
| TC-4486 | FR-4486, NFR-4494 | integration | Fake cursor binary recording its prompt; conversation and run fixtures | `run --json "x @conv:<id8> y"` single, `--graph`, `--agents a,b`, `--read-only`, stdin `-` | The agent prompt(s) start with the block; JSON has `session_refs`; no `--allow-sensitive` / `--trust-workspace-config` in argv; without refs no `session_refs` key | `tests/session_ref.rs` `tc_4486_headless_run_expands_refs` |
| TC-4487 | FR-4487, NFR-4494 | integration | App/dashboard test harness with a recording fake agent | Send `@run:<id8> summarize` from TUI and `POST /api/prompt` with route `plan`; send `/help @run:zzzz` | Agent gets the block (plan prefix added after it); stored/displayed message is the typed text; conversation summary does not contain the block; slash command text unchanged | `src/app.rs` `tc_4487_turn_expands_refs_without_persisting_block` |
| TC-4488 | FR-4488 | integration | Running conversation (queued turn) | Reference it from another prompt | Summary injected from stored turns; no resume, no signal, no lock taken | `tests/session_ref.rs` `tc_4488_running_session_is_read_only` |
| TC-4489 | FR-4489, NFR-4493 | integration | `serve`-style held connection or locked DB; corrupted manifest | Resolve | No file or row created (snapshot of state dir before/after); busy -> bounded retry then `session reference store busy`; corrupt -> not found | `tests/session_ref.rs` `tc_4489_resolution_is_read_only` |
| TC-4490 | FR-4490 | unit | App with conversations and runs | Type `@`, `@ru`, `@conv:ab`, `@src`, `a@b`, Down, Enter, Esc; slash preview open elsewhere | Popup opens for the first three only; rows show kind, id8, title or status, age; Enter inserts `@conv:<id> `; `@src` and `a@b` no popup; slash preview unchanged | `src/app.rs` `tc_4490_tui_session_picker` |
| TC-4491 | FR-4491 | unit | Sessions whose ids share 8+ leading characters | Compute insertion id | Extended until unique; otherwise 8 characters | `src/session_ref.rs` `tc_4491_picker_id_is_unique_prefix` |

## 6. Interfaces and documentation

- Parsing, resolution, context building, expansion and the picker id rule live in one small UI-free module (`src/session_ref.rs`), used by headless `run`, the shared turn path and the TUI picker; a later dashboard plugin can call the same functions. The resolver reads the work-session digest (`work_session_digest`, FR-3831) and the run journal manifests; nothing else is added to the conversation store or journal.
- `dmuxai run --help` and `README.md` (usage section) mention `@run:<id>` / `@conv:<id>`, the limits and that `@<path>` is unchanged. `CHANGELOG.md` gets an entry.
- Compatibility: no persisted format changes, so older and newer binaries read the same state (NFR-4494).

## 7. Review and test exit criteria

- [ ] All Must requirements map to passing evidence.
- [ ] The diff was reviewed against scope and non-goals (no MCP change, no new endpoint, no new store, no network call, no new approval path).
- [ ] Required Rust checks pass: format, all targets test, clippy; no dashboard asset changed.
- [ ] `bash scripts/check-spec.sh docs/specs/SPEC-session-ref.md` passes and the allowlist does not grow.
- [ ] Live check: run a fake-agent `run "... @run:<id>"` and see the block in the recorded prompt; unknown id exits 3 without launching an agent.
