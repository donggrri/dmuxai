# PLAN: Grill interview before planning

Spec: [SPEC-grill-interview](../specs/SPEC-grill-interview.md)

## Order

1. `src/graph/interview.rs` — record, rounds, store, prompt builders, doc verification, relay (`record_relayed_answers`, `source_ref`), bounded questions (FR-3902..FR-3905, FR-3916, FR-3917, NFR-3900).
2. `skills/builtin/grilling` + `src/stage_skills.rs` — built-in skill with attribution (FR-3901, FR-3915).
3. `src/app.rs` — trigger on the complex path, TUI panel and `/interview`, doc-write turn, both gates before execute, headless exit 8 fields, relayed label in the transcript (FR-3900, FR-3903, FR-3907..FR-3909, FR-3914, FR-3917).
4. `src/cli.rs` / `src/main.rs` — exit 8, `interview show|answer|confirm|continue`, `--relayed --source-ref --round`, `--no-grill`, `--interview`, `runs show` interview lines (FR-3911, FR-3913, FR-3917, INT-3900).
5. `src/board/*` — intake exit 8 → `interviewing`, `interview_requested` / `interview_confirmed` with questions, `board pending` reason `interview`, relay thread note, docs linked on the item (FR-3906, FR-3912, FR-3917, INT-3900).
6. `src/mcp_server.rs` — `interview_show` (read-only) and `interview_answer_relay` (FR-3911, FR-3913, FR-3917).
7. `src/web/*` — `/api/interviews` routes behind human headers, session/board card, parity entry (FR-3910).
8. Tests named in the spec §5; `docs/API.md`, `CHANGELOG.md`, amendment notes in SPEC-stage-skills and SPEC-board-intake.

## Risks

- Relay misuse: a bot could relay invented text. Mitigation: `source_ref` is required, the answer is stored as `relay:<bot>` and shown on the board thread, and accept/wrap-up/confirm stay human-only.
- A stale relay could land on the next round. Mitigation: `--round` / MCP `round` is refused (exit 4) unless that round is waiting.
- Board notify delivery from short-lived CLI processes: `interview continue` on a board waits for pending notifications before exit.

## Rollback

`[workflow] grill_interview = "off"` (or `--no-grill`) restores the previous judge → planner path. Interview records live in `<state base>/graph-interview/` and new board fields are optional (`serde(default)`), so reverting the code leaves older readers working.
