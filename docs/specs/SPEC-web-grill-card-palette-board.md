# SPEC: Web dashboard fixes — grill interview card, slash-command palette, and board drawer

Status: draft
Owner: Dongjin
Created: 2026-11-29
Baseline: `bfc0118` (v0.5.0, #397)
Related: #398, #399, #401, FR-4010 FR-4011 (grill card placement and composer answers), SPEC-grill-interview FR-3910 FR-3913, SPEC-decision-board FR-3122..FR-3126 FR-3137 FR-3138, SPEC-board-ux-042, SPEC-board-web-fixes

## 1. Decision summary

A browser click-through of `dmuxai --web` (`bfc0118`) found three regressions:
(1) #398 — the grill interview card never renders in chat or the board drawer
because the web assets branch on `await_answers`/`await_confirmation` while the
server emits `answers`/`confirm`, leaving an endless `Interviewing…` spinner, a
misleading `Done` status chip, and an unhelpful 409 on `POST /api/prompt`;
(2) #399 — typing `/plan <text>` in the composer opens the command palette on `/`
and swallows the rest of the text as an unmatched filter;
(3) #401 — the board drawer omits Approve/Reject/Request changes/Move lane/Open
in Chat for decision items, duplicates `Reject` as an option chip, and hides
`done` items unless **Show closed** is enabled.
This spec aligns the web assets with the server's canonical interview `next`
vocabulary, fixes slash-command argument handling in the composer palette, and
restores full human-only drawer actions and Done-lane visibility on the board.

## 2. Scope

### In scope

- Canonical `next` vocabulary (`turn_running`, `answers`, `continue`, `confirm`,
  `write_docs`, `done`, `cancelled`) shared between the server and both web
  interview surfaces (chat session view and board drawer).
- Non-spinning terminal interview states (`done`, `cancelled`), accurate status
  chip during `awaiting_interview`, and actionable 409 text from
  `POST /api/prompt`.
- Composer slash palette handling for `<command> <args>` (including `/plan
  <text>`) and full-text restoration on Esc/close when unmatched.
- Board drawer actions (Approve, Reject, Request changes, Move lane, Open in
  Chat), deduplication of option chips matching decide verdicts, and Done-lane
  visibility matching board specs while preserving FR-3138 human-only headers.

### Out of scope / non-goals

- Changing the server/CLI/headless/MCP interview `next` string values (they
  remain canonical).
- Changing FR-3138 human-only enforcement or allowing non-human approval or
  direct `move` into `approved`/`rejected`.
- Redesigning the command palette UI or board layout beyond #398, #399, and #401.

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| OQ-4000 | Server `next` vocabulary (`turn_running`, `answers`, `continue`, `confirm`, `write_docs`, `done`, `cancelled`) is canonical; web assets adapt to it rather than renaming the API | Dongjin | Answered 2026-11-29 (#398) |

## 3. Terms and state model

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| Canonical `next` value | One of `"turn_running"`, `"answers"`, `"continue"`, `"confirm"`, `"write_docs"`, `"done"`, `"cancelled"` emitted by `InterviewRecord::to_json` | Deprecated client strings `"await_answers"` / `"await_confirmation"` |
| Waiting interview state | `next` is `"answers"` (frontier round) or `"confirm"` (confirmation card); renders interactive controls, no spinner | Active in-flight state (`"turn_running"`, `"continue"`, `"write_docs"`) which shows a spinner |
| Terminal interview state | `next` is `"done"` or `"cancelled"`; renders a static non-spinning status, no interactive answer controls | Waiting or in-flight states |
| Decide action | One of the human-only board verdicts: Approve, Reject, Request changes (FR-3138) | Free-form answer option chips on a board item |

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| FR-4000 | Must | Given `GET /api/interviews` returns an `InterviewRecord::to_json` payload with `next: "answers"` or `next: "confirm"` | Then both the chat session interview card (`session.js`) and the board drawer interview section (`board.js`) render the interactive card using the shared canonical `next` vocabulary: `"answers"` shows the round header, questions with recommended answers, an answer textarea, and **Send answers / Accept all recommended / Wrap up / Cancel**; `"confirm"` shows the confirmation summary and **Confirm and write SPEC + PLAN** (and **Cancel**). Every mutating action sends FR-3138 human-only headers | Unknown or unrecognized `next` values must not silently hang on an interactive form; every `next` literal checked by the web assets must be in the server's canonical set | TC-4000, TC-4001, TC-4002 |
| FR-4001 | Must | Given an interview record with `next` in `{"turn_running", "continue", "write_docs"}` vs `{"done", "cancelled"}` | Then in-flight states show a progress indicator (`Interviewing…` / `Writing SPEC + PLAN…`), whereas `"done"` and `"cancelled"` render a static non-spinning state and never spin endlessly | View-only `serve` renders read-only status/questions with no mutating buttons (FR-3910) | TC-4000, TC-4002 |
| FR-4002 | Must | Given a session whose `graph.phase` is `awaiting_interview` (or `interviewing`) | Then the chat/session status chip displays an interview-waiting/running label (not `Done`) | Once the run transitions to a completed terminal phase, the status chip returns to `Done` | TC-4002 |
| FR-4003 | Must | Given a user sends `POST /api/prompt` while a grill interview is open for the session | Then the server returns HTTP 409 with an actionable message telling the user where the interview card is and how to cancel it (the Grill interview card's Cancel button above the chat composer / `POST /api/interviews/{id}/cancel`, the TUI, or `dmuxai interview show <id>`) | Does not enqueue or execute the prompt while the interview is open | TC-4003 |
| FR-4004 | Must | Given an empty web composer when the user types `/<cmd> <args>` (such as `/plan add a div function`) character by character and presses Enter | Then opening the palette on lone `/` does not swallow `<args>`: when the palette filter contains a space, the first token matches the slash command and the remaining text is preserved as its argument; for argument-taking commands (`/plan`, `/direct`, `/remember`, `/image`), Enter sends `/<cmd> <args>` directly on that route (e.g. `/plan` submits on the Plan route without opening a second prompt dialog) | Leading/trailing whitespace is normalized; typing `/plan` with no arguments still works as before | TC-4004 |
| FR-4005 | Must | Given the slash command palette is open with typed text `<query>` that matches no command | Then pressing Esc or closing the palette restores the full typed text (`/<query>`) into the composer instead of only `/` | Pressing Enter with no matching command does not silently discard the typed text | TC-4004 |
| FR-4006 | Must | Given the owner opens a board item drawer for an open item (any kind: feature, question, review, debug) | Then the drawer displays **Approve**, **Reject**, **Request changes**, **Move lane**, and **Open in Chat** controls; every mutating call sends FR-3138 human-only headers (`X-Dmuxai-Human: 1` from a click/key handler plus browser fetch metadata) | Closed/view-only contexts hide or disable mutating controls according to FR-3138 / FR-531 | TC-4005, TC-4006 |
| FR-4007 | Must | Given a board item has answer options whose label matches a decide action (e.g. `Approve`, `Reject`, `Request changes`, case-insensitive) | Then duplicate option chips matching a decide action are omitted on both the card face and the drawer so each action appears once | Non-matching answer options remain rendered as clickable option chips | TC-4005, TC-4006 |
| FR-4008 | Must | Given the Move lane control in the board drawer | Then it lists the movable lanes and clearly communicates that `Approved` and `Rejected` are reached via the human Approve / Reject actions (preserving FR-3138's rule that `move` cannot directly target `approved`/`rejected`) | Attempting `POST /api/board/{id}/lane` to `approved` or `rejected` remains refused (FR-3138) | TC-4005 |
| FR-4009 | Must | Given the Board kanban view with **Show closed** unchecked | Then items in the `Done` lane that are unchecked / recent are visible in the Done column (matching SPEC-decision-board FR-3122 / FR-3137) rather than appearing empty, while older checked/closed items remain filtered behind **Show closed** | Toggling **Show closed** on shows all closed items including checked `done` and `rejected` items | TC-4006 |
| FR-4010 | Must | Given a chat-session grill interview (a `graph.phase` of `interviewing` or `awaiting_interview`) whose later rounds add agent and system messages to the transcript | Then the Grill interview card is rendered at the end of the transcript, directly above the chat composer, below the latest round's messages (not under the first prompt), and when its round changes (or it first waits for answers) it is scrolled into view if the reader was following the latest messages | The card never sits thousands of pixels above the composer while the composer's 409 text says it is "above the chat composer"; a reader who has scrolled up on purpose is not yanked down | TC-4010 |
| FR-4011 | Must | Given a grill interview whose frontier round waits for answers (`next: "answers"`) and the human types plain text (not a `/` command) in the web chat composer and presses Enter or Send | Then the text is submitted as that round's answer through `POST /api/interviews/{id}/answer` with the FR-3138 human headers (the same call as the card's **Send answers**), the composer is cleared, no `POST /api/prompt` is made, and the card moves on to the next round | If the interview is not answerable from the composer (confirmation card, a round in flight, view-only) the text is not sent, stays in the composer, and the notice says to use the card, which is scrolled into view; the answer POST failing (403, 409) keeps the text and shows the server error. `/` commands keep their normal path. `POST /api/prompt` still returns the FR-4003 409 for API clients | TC-4011 |
| FR-4012 | Must | Given a grill round with many questions (the live frontier had 9 and 12) so the card is taller than the chat panel | Then the card never extends above the visible chat area (the transcript's own visible rectangle, which starts below the page header, not just the window): the question list has a height cap with its own inner scroll, sized from the transcript's visible height (with a CSS cap and a minimum of about 6 rem), so the card header, the first question lines, the answer box, hint and action buttons are all inside that rectangle directly above the composer | A short card is unchanged; a reader can scroll the question list inside the card to read every question | TC-4010 |
| NFR-4000 | Must | All new and updated web tests | Deterministic, offline (no network, fake runners), and browser e2e tests follow existing `#[ignore]` convention | — | TC-4000..TC-4006 |

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-4000 | FR-4000, FR-4001, NFR-4000 | unit (asset) | Server `next_step_str` canonical set + `session.js` and `board.js` | Assert every `next` value referenced by the web assets is emitted by the server, and neither asset branches on `await_answers` or `await_confirmation` | Passes; zero drifted literals | `src/web/server.rs` `tc_4000_interview_next_vocabulary_matches_server` |
| TC-4001 | FR-4000, NFR-4000 | unit (http + json) | Real `InterviewRecord::to_json` for `AwaitAnswers` (`next: "answers"`) and `AwaitConfirmation` (`next: "confirm"`) | Serve via `GET /api/interviews` and validate payload fields consumed by the card renderer | JSON contains `next: "answers"` / `"confirm"`, `run_id`, `questions`, `round` | `src/web/server.rs` `tc_4001_interviews_api_emits_canonical_next` |
| TC-4002 | FR-4000, FR-4001, FR-4002, NFR-4000 | e2e (browser, ignored) | `--web` session with real `InterviewRecord::to_json` (`answers`, `confirm`, `done`, `cancelled`) and `graph.phase = awaiting_interview` | Render chat interview card and board drawer interview section | Round card renders textarea + Send answers / Accept all recommended / Wrap up / Cancel; confirm card renders Confirm and write SPEC + PLAN; done/cancelled do not spin; status chip does not say `Done` | `tests/web_board_e2e.rs` `tc_4002_web_grill_interview_card_renders` |
| TC-4003 | FR-4003, NFR-4000 | unit (http) | Session with an open grill interview | `POST /api/prompt` | Returns 409 with message naming the interview card and how to cancel | `src/web/server.rs` `tc_4003_prompt_409_during_interview_is_actionable` |
| TC-4004 | FR-4004, FR-4005, NFR-4000 | e2e (browser, ignored) | `--web` chat composer focused and empty | Type `/plan add a div function` char by char + Enter; also type `/unknown foo` + Esc | `/plan add a div function` is submitted on the Plan route without a second dialog; Esc on `/unknown foo` restores `/unknown foo` in the composer | `tests/web_board_e2e.rs` `tc_4004_web_composer_slash_plan_args_and_esc` |
| TC-4005 | FR-4006, FR-4007, FR-4008, NFR-4000 | unit (asset) | `board.js` drawer & card renderer | Inspect drawer action wiring, option chip deduplication, FR-3138 headers, and Move lane guidance | Drawer renders Approve/Reject/Request changes/Move lane/Open in Chat; duplicate verdict chips removed; human headers sent | `src/web/board_api.rs` `tc_4005_board_drawer_actions_and_dedupe` |
| TC-4006 | FR-4006, FR-4007, FR-4009, NFR-4000 | e2e (browser, ignored) | `--web` board with a `needs_decision` item (`--option Approve --option Reject --option Custom`) and an unchecked `done` item | Open Board (Show closed off); open item drawer | Done lane shows the `done` item; card/drawer show Reject once and keep Custom; drawer shows Approve / Reject / Request changes / Move lane / Open in Chat | `tests/web_board_e2e.rs` `tc_4006_board_drawer_actions_dedupe_and_done_lane` |
| TC-4010 | FR-4010, FR-4012, NFR-4000 | e2e (browser, ignored) | `--web` with a fake grill runner answering rounds 1-4 (round 2 asks 12 questions, round 3 ends with a "round 4 will cover" paragraph) | Start a grill from the composer; accept recommended on rounds 1-3 through the card | At each round the card (`li.chat-aux-interview`) is the last transcript item and its whole rectangle lies inside the transcript's visible rectangle (`ol.session-transcript` bounding box, i.e. below the page header) and above the composer, including the 12-question round, whose question list scrolls inside the card | `tests/web_board_e2e.rs` `tc_4010_web_grill_card_stays_above_composer_across_rounds` |
| TC-4011 | FR-4011, FR-4003, NFR-4000 | e2e (browser, ignored) | Same, at round 4 with the card waiting | Type `1 yes, fail fast` in the composer and press Enter; separately type a plain message while the card is on the confirmation step | The first goes to `/api/interviews/{id}/answer` (human header, text as typed), no `/api/prompt`, composer cleared, card advances; the second is not sent, stays in the composer, notice points to the card | `tests/web_board_e2e.rs` `tc_4011_web_composer_text_answers_open_grill_round` |

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| HTTP / JSON | No change to `InterviewRecord::to_json` schema; `POST /api/prompt` 409 error text clarified | Fully backward-compatible with CLI, headless JSON, and manager-bot relay | TC-4001, TC-4003 |
| Security / permissions | All interview answer/confirm/cancel and board decide/lane actions continue to require FR-3138 human-only headers (`X-Dmuxai-Human: 1` + browser fetch metadata) | No weakening of FR-3138 or FR-3913 | TC-4002, TC-4005 |
| Web assets | Shared canonical interview `next` helper used by both `session.js` and `board.js` | Rollback is a single asset revert; no database or state migration | TC-4000, TC-4002 |
