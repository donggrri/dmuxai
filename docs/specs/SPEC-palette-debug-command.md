# SPEC: Debug command in the Ctrl+K palette

Status: approved (Dongjin 2026-12-08, t941u, t943u)
Owner: Dongjin
Created: 2026-12-08
Baseline: `main` 203108a
Related: #484, SPEC-web-grill-card-palette-board FR-4005 (slash palette), SPEC-dashboard-parity (palette parity), SPEC-graph-judge FR-937 (`/direct` one-node run)

## 1. Decision summary

dmuxai has no dedicated flow for fixing a bug: a bug report goes through the generic judge/graph route or a one-shot run, so nothing asks the agent to reproduce first or to verify afterwards. The owner asked (t941u) for a Debug command in the dashboard Ctrl+K palette. Minimal design: a `/debug <bug>` slash command (palette entry in the web dashboard, slash command in the TUI) that runs the selected agent once, like `/direct`, with a built-in debug prompt template that walks four stages: reproduce, root cause, minimal fix, verify; each stage is reported under its own heading. No new run engine, no new endpoint, no MCP change.

## 2. Scope

### In scope

- `/debug` in the shared slash command list (TUI palette and web `session.commands`).
- Web palette: the Ctrl+K list shows `/debug`; picking it asks for the bug description, then starts the run.
- A built-in debug prompt template (reproduce, root cause, minimal fix, verify) wrapped around the bug text.
- Run routing: the same quiet one-node run on the selected agent as `/direct` (no judge, no planner).
- README and API docs list the command.

### Out of scope / non-goals

- Routing bug-like prompts to this flow automatically (see OQ-4660).
- A multi-node debug graph, a new run type, a new endpoint, MCP changes, or a user-editable template setting.
- Parsing the agent's stage reports; the stages are plain headings in the agent's reply.

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| OQ-4660 | Auto-routing bug-like prompts to the debug flow is a follow-up; it belongs with the work on the "use graph or not" decision logic | Dongjin | Follow-up |
| OQ-4661 | Template wording may be tuned later without changing the contract below (four headings, order, no edits before a reproduction attempt) | Dongjin | Follow-up |

## 3. Terms

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| Debug flow | One agent turn, started by `/debug`, whose prompt asks for four reported stages | A multi-node graph run |
| Debug template | The built-in prompt text wrapped around the user's bug description | The per-agent system prompt |

## 4. Requirements

| ID | Priority | Requirement |
| --- | --- | --- |
| FR-4660 | Must | The slash command list contains `/debug` with a description that names reproduce, root cause, fix and verify. It appears in the TUI slash palette and in the web session `commands` list. |
| FR-4661 | Must | In the web dashboard, Ctrl+K (and the Commands menu item) opens the palette listing `/debug`. Picking it opens a text dialog titled for the bug description; an empty value is not accepted (the dialog stays open); OK sends the prompt `/debug <text>`. Typing `/debug <text>` in the composer slash palette sends it as typed. |
| FR-4662 | Must | `/debug <bug>` starts the same quiet one-node run on the selected agent as `/direct` (no judge call, no planner), with a prompt built from the debug template and the bug text. Busy-agent, plan-gate-open and grill-open refusals behave as for `/direct`. |
| FR-4663 | Must | The debug template asks for four stages in this order, each reported under its own heading: `1. Reproduce`, `2. Root cause`, `3. Minimal fix`, `4. Verify`. It tells the agent to try to reproduce before editing; if it cannot reproduce, to say so under stage 1 and not to change files; to make the smallest change that fixes the root cause; and in stage 4 to re-run the reproduction and the relevant tests and report the result. The bug text is placed in a delimited data block, so text inside it cannot close the block. |
| FR-4664 | Must | `/debug` with no text does not start a run; it shows `Usage: /debug <bug description>` and keeps the typed input, like `/direct`. |
| FR-4665 | Should | The transcript user message shows what the user typed (`/debug <text>`), not the expanded template. A sensitive-step gate keeps that label, bound to the run and node, until that node's start (`/graph continue` or headless `--allow-sensitive`). Ending the run (completed, cancelled, failed, or gate cancel/reject) or starting a different run drops it. A deferred summary that fails, is cancelled, or overflows restores `/debug <text>` to the input. |
| FR-4666 | Must | The dashboard parity table maps `/debug` to the palette control, and README and `docs/API.md` list `/debug`. |

## 5. Acceptance scenarios and test design

Given the web dashboard is open with a selected agent and no run is active, when the user presses Ctrl+K, picks `/debug`, types a bug description and presses OK, then a one-node run starts whose agent prompt contains the four stage headings and the bug text.

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-4660 | FR-4660, FR-4666 | unit | The shared command list and the parity table | Look up `/debug` | Present once, description names the four stages; parity entry maps to the palette control | `src/app.rs` `tc_4660_debug_in_slash_list_and_parity` |
| TC-4661 | FR-4661 | browser, fixture session | Dashboard open at 1280px | Ctrl+K, check list; pick `/debug`; submit empty; submit text | List shows `/debug`; empty keeps the dialog open; text posts `/debug <text>` to the prompt endpoint | `tests/web_debug_command.rs` `tc_4661_palette_debug_starts_flow` |
| TC-4662 | FR-4662, FR-4664 | unit | App harness with a fake runner | `/debug <bug>` and bare `/debug` | One-node run on the selected agent, no judge call, prompt built from the template; bare form shows the usage line, no run, input kept; busy agent refuses | `src/app.rs` `tc_4662_debug_runs_one_node_without_judge` |
| TC-4663 | FR-4663 | unit | The template builder | Build with normal text and with text containing the closing marker | Four headings in order, reproduce-before-edit and verify wording present; marker text rejected or neutralised | `src/app.rs` `tc_4663_debug_template_stages_and_data_block` |
| TC-4664 | FR-4665 | unit | App harness | `/debug <bug>`, including a sensitive bug and a deferred summary that fails | The user transcript message equals `/debug <bug>`; the agent prompt is the expanded template. After a sensitive-step gate, continue still shows `/debug <bug>` and sends the template; cancelling the gate leaves no label for a later prompt. A failed deferred summary restores `/debug <bug>` to the input. | `src/app.rs` `tc_4664_debug_transcript_shows_typed_text`, `tc_4664_debug_display_survives_sensitive_gate`, `tc_4664_debug_summary_failure_restores_typed_command` |
| TC-4665 | FR-4666 | unit (asset/docs) | README, `docs/API.md` | Read | Both list `/debug` | `tests/spec_index.rs` `tc_4665_debug_command_docs` |
