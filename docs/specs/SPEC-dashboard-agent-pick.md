# SPEC: Dashboard agent/model picker for board asks and a larger card dialog

Status: approved (Dongjin 2026-11-30, t824u)
Owner: Dongjin
Created: 2026-11-30
Baseline: `main` 596740a
Related: #430, #431, SPEC-board-ux-042 FR-3412 FR-3418, SPEC-md-viewer-chat, SPEC-model-policy FR-2180, SPEC-runner-status

## 1. Decision summary

Board asks (board card dialog `Send` and `Ask & revise plan`, and the file chat `Ask` / `Edit` in the Markdown viewer) always go to the configured planner agent. When that agent is out of quota or logged out, the owner is stuck. The owner decided (t822u, t824u) to strengthen the dashboard: each of those inputs gets one small agent picker (plus an optional model box). `POST /api/board/{id}/ask` already accepts `agent` and `model`; this change validates them, honours them for `revise`, and adds the UI. The card dialog also grows to use most of the screen.

Minimal design: no new runner code, no new endpoint. Options come from the existing `GET /api/runners/status`; validation reuses `validate_model_for_runner`; the last choice is remembered in browser `localStorage` per workspace.

## 2. Scope

### In scope

- Agent picker + optional model input next to board dialog `Send` / `Ask & revise plan` and file chat `Ask` / `Edit`.
- Server validation of `agent` / `model` on `POST /api/board/{id}/ask`; `revise` honours them.
- A short "pick another agent" hint for quota/auth failures.
- Viewport-relative board card dialog size.

### Out of scope / non-goals

- New runners, model discovery, or a model list per runner (the model box is free text, empty = runner default).
- Changing the graph plan-gate editor in the Chat/Graph views.
- A maximize toggle.

## 4. Requirements

| ID | Priority | Requirement |
| --- | --- | --- |
| FR-4310 | Must | In `--web` (`boardLaunchAllowed`), the board card dialog chat and the Markdown viewer file chat each show an agent `<select>` (`#board-chat-agent`, `#md-viewer-chat-agent`) and an optional model `<input>` (`#board-chat-model`, `#md-viewer-chat-model`, placeholder "model (default)"). The first option has value `""` and label "Planner (default)" and means "do not send `agent`". The other options are the enabled runners from `GET /api/runners/status` (`id`, label); disabled runners are not listed. If the list cannot be loaded, only the default option is shown. View-only `serve` shows neither control. |
| FR-4311 | Must | When a non-default agent is selected, `Send`, `Ask & revise plan`, file chat `Ask` and `Edit` include `agent` in the `POST /api/board/{id}/ask` body; a non-empty trimmed model is sent as `model`. With the default option, the body has neither key (behaviour unchanged). |
| FR-4312 | Must | `POST /api/board/{id}/ask` returns 400 `{error}` when `agent` is not a runner known to the workspace settings (same check as `GET /api/runners/status?agent=`), or when `model` is given and `crate::model_policy::validate_model_for_runner(agent, model)` rejects it (agent = the given agent, else the configured `[board] planner` agent; if neither exists, any model id ending in `-fast` is refused); `*-fast` is therefore always refused. A refused request starts no child run. |
| FR-4313 | Must | An explicit `agent` wins over the work-session agent: when it differs from the agent of the session an ask would resume (SPEC-board-ask-resume), the ask does not resume that session and runs a normal read-only ask on the chosen agent. For `revise: true` (`run --graph`, which refuses `--agent`/`--model`), the board passes the chosen agent to the child as env `DMUXAI_ROUTING_DEFAULT_AGENT`; settings loading uses it, only when set and non-empty, as `[routing] default_agent` (same canonicalization and validation, still subject to `[graph] allowed_runners`), so the revised plan is made on that runner. `model` is not used for revise (graph node models keep the model-policy defaults). Without `agent` both paths are unchanged. |
| FR-4314 | Must | The last agent and model chosen are stored in `localStorage` under `dmuxai.askAgent.<workspace>` (JSON `{agent, model}`) and preselected next time in both pickers; an agent no longer listed falls back to the default option. Storage errors are ignored. |
| FR-4315 | Must | When an ask fails (HTTP error, or a new `planner` reply whose text also matches case-insensitive `ask failed` or `error:`, so a normal answer that only mentions login or auth is never flagged) and the error text matches quota/auth wording (case-insensitive `quota`, `rate limit`, `429`, `401`, `403`, `unauthorized`, `not logged in`, `sign in`, `login`, `auth`), the board dialog busy line and the file chat status line append the hint "Agent unavailable (quota or login). Pick another agent and send again." to the shown error. Other errors are shown as before. |
| FR-4316 | Must | The board card dialog (`.board-drawer`) is sized to the viewport: width `min(1600px, 90vw)` and height `90vh` (max-height `90vh`), replacing FR-3412's `min(960px, 92vw)`. It is a flex column; the work-session list and the chat thread are inside a body that takes the remaining height and scrolls inside the dialog, so the page behind never scrolls. On viewports narrower than 640px the dialog uses the full width minus the wrapper padding with no horizontal scroll. |
| NFR-4310 | Must | No new dependencies, endpoints or runner code. The runner list is fetched at most once per dialog/viewer open. |

## 5. Acceptance scenarios and test design

| ID | Covers | Test |
| --- | --- | --- |
| TC-4310 | FR-4310, FR-4311, FR-4314 | `tc_4310_board_and_file_chat_have_agent_picker_and_send_agent` (asset assertions on `board.js` / `md-viewer.js`: element ids, default option, `/api/runners/status`, enabled filter, `agent`/`model` added only when chosen, `localStorage` key) |
| TC-4312 | FR-4312 | `tc_4312_board_ask_rejects_unknown_agent_and_fast_model` (HTTP 400 for unknown agent and for a `*-fast` model, no child run) |
| TC-4313 | FR-4313 | `tc_4313_explicit_agent_overrides_resume_and_revise_routing` (arg/env builder unit tests: differing agent skips resume; revise child gets `DMUXAI_ROUTING_DEFAULT_AGENT`; settings honour the env) |
| TC-4315 | FR-4315 | `tc_4315_quota_error_shows_pick_agent_hint` |
| TC-4316 | FR-4316, NFR-4310 | `tc_4316_board_dialog_is_viewport_sized_and_scrolls_inside` |
