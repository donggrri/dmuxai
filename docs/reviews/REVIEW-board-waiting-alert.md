# REVIEW: waiting-decision board notify

Spec: [SPEC-board-waiting-alert.md](../specs/SPEC-board-waiting-alert.md) · Plan: [PLAN-board-waiting-alert.md](../plans/PLAN-board-waiting-alert.md) · Tasks: [TASKS-board-waiting-alert.md](../tasks/TASKS-board-waiting-alert.md)

## Spec compliance

| Requirement | Evidence |
| --- | --- |
| FR-4570 minutes parse, default, clamp | `src/settings.rs` `tc_4570_waiting_alert_minutes_parse_default_and_clamp` |
| FR-4571 `waiting_decision` in `notify_events` | `tc_4570`; filter skip in `tc_4572_no_scan_when_disabled_filtered_or_no_target` |
| FR-4572 `--web` scan, 60s constant, skip when off | `src/board/waiting_alert.rs` `WAITING_ALERT_SCAN_INTERVAL`; `start_server` spawns the loop only when `waiting_alert_loop` is set and `discovery_mode == "web"`; `attach_web_dashboard` is the only caller of `enable_waiting_alert_loop`; `tc_4571`, `tc_4572_default_start_server_does_not_spawn_waiting_alert_loop`, `tc_4572_web_launch_opt_in_spawns_waiting_alert_loop` |
| FR-4573 clocks | Item clock is `updated_ms` (`tc_4571`). Round clock is `asked_ms` for `AwaitAnswers` only (`tc_4575`; confirmation and a 1ms-early round do not alert). Spec-review clock is `updated_ms` on `SpecReviewStore::list(false)` (`tc_4578`; a non-pending review and a 1ms-early new round do not alert) |
| FR-4574 fired set | `board/waiting-alerts.json`, mode `0600`, once per version, prune after a decision (`tc_4573`). Invalid JSON still delivers (`tc_4576`). An unparseable interview file does not prune interview keys (`tc_4576_unparsed_interview_file_does_not_prune_fired_keys`). `spec_reviews` is optional on old files (`tc_4578`). An unparseable spec-review file does not prune spec-review keys (`tc_4579`) |
| FR-4575 payload | `tc_4574` (mask then 240-char excerpt, `/api/board/<id>`, no token query). Linked round fields in `tc_4575`. Spec-review payload in `tc_4585` (`kind` `spec_review`, no feedback, no token, at most 20 workspace-relative `spec_paths`) |
| FR-4576 delivery | `spawn_waiting_decision` → `spawn_notify_delivery`. Command stdin and webhook body match in `tc_4574`. No target, minutes `0`, and a filter spawn no hook (`tc_4572`). Spec-review files and `events.jsonl` stay unchanged (`tc_4585`) |
| FR-4577 docs | `tests/spec_index.rs` `tc_4577_waiting_decision_docs` |
| NFR-4570 cheap off path, no panic | `tc_4572` (no fired-set file, no hook). `tc_4576` (bad fired-set returns; fixture `DMUXAI_WEB_TOKEN` absent from hook output and `notify.log`). `tc_4579` (corrupt spec-review file does not panic or prune) |

Non-goals: no `decide` / interview answer / spec-review verdict, no `events.jsonl` line (`tc_4574`, `tc_4585`), no MCP, no dashboard JS/CSS, no GitHub Actions, no plugin work. `AwaitConfirmation` is not alerted. `dashboard_path` is `/api/board/<item_id>` (OQ-4572). Spec-review `feedback` is not copied into the payload. The scan does not require a board mirror of the review.

## Interpretations

- A waiting item is `needs_decision` with `decision == None`. The clock is the current `updated_ms`, not `created_ms` and not an `events.jsonl` scan (OQ-4570).
- An unlinked interview still notifies: empty `item_id` / `lane` / `kind`, title equal to the excerpt, masked workspace, no `dashboard_path`. TC-4575 covers the linked item only.
- A spec review is waiting only while `status` is `pending`. The clock is `updated_ms` because `SpecReviewStore::update` refreshes it when Request changes reopens the record (OQ-4574). `kind` is always `spec_review`. `item_id` is the valid `board_item_id` or empty. `lane` and `dashboard_path` come from the loaded item, or stay empty / omitted when it does not load (`tc_4578`, `tc_4585`).
- Nonsense `waiting_alert_minutes` deserializes as `Invalid` so the rest of `[board]` still loads.

## Regression risk

- `dmuxai --web` starts one extra task. `serve` does not. A tick with minutes `0`, no notify target, or a filter that drops `waiting_decision` returns before reading the board.
- `start_server` does not spawn the waiting-decision loop unless `waiting_alert_loop` is true. `ServerConfig::for_tests` and `dmuxai serve` leave it false. Only `attach_web_dashboard` (`dmuxai --web`) calls `enable_waiting_alert_loop`.

## Residual risk

- An unreadable fired-set is treated as empty, so that tick may repeat an alert.
- Two live `--web` processes can each deliver once before either writes `waiting-alerts.json`.
- Default `start_server` does not read the process user config for this scan. An unparseable interview file keeps every interview fired-set key until every interview file parses. An unparseable spec-review file keeps every spec-review fired-set key until every spec-review file parses. `SpecReviewStore::list` skips corrupt files, so the scanner records that parse failure before it prunes.
- The spawned loop in unit-test builds parks instead of scanning, so an opted-in `start_server` inside `cargo test --lib` does not touch user config. The `dmuxai --web` binary still scans on the 60 second interval. Integration tests link that production loop but do not opt in.

## Test evidence

Deterministic, this worktree, no live provider. Pending spec reviews (TC-4578, TC-4579, TC-4585):

- `bash scripts/check-spec.sh docs/specs/SPEC-board-waiting-alert.md` — PASS
- `cargo test --lib waiting_alert::tests::tc_45` — 10 passed
- `cargo test --test spec_index tc_4577_waiting_decision_docs -- --exact` — pass
- `cargo fmt --all` — applied
- `cargo clippy --all-targets --all-features -- -D warnings` — pass
- `cargo test --all-targets` was not re-run for this addition

## Rollback

Set `waiting_alert_minutes = 0` to stop later scans. Delete `<state>/board/waiting-alerts.json` to allow the same waits to notify again. Removing the server task stops the scan. Item, interview, and spec-review files are not part of this format. An older binary ignores a `spec_reviews` key in the fired set.
