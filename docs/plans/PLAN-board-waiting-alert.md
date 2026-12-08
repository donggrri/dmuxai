# PLAN: waiting-decision board notify

Status: complete
Spec: [SPEC-board-waiting-alert.md](../specs/SPEC-board-waiting-alert.md)

1. Settings: `[board] waiting_alert_minutes` (default 10, `0` off, clamp at 10080) and `waiting_decision` in `VALID_BOARD_NOTIFY_EVENTS` (FR-4570, FR-4571).
2. `BoardNotifyEvent` optional `waited_minutes`, `excerpt`, `dashboard_path`. Scan waiting items (`updated_ms`), `AwaitAnswers` rounds (`asked_ms`), and pending spec reviews (`SpecReviewStore::list(false)`, clock `updated_ms`), persist `board/waiting-alerts.json` (`spec_reviews` added; older files still load), deliver through `spawn_notify_delivery` (FR-4573..FR-4576, NFR-4570).
3. One tokio task from `start_server` only when the real `dmuxai --web` launch sets `waiting_alert_loop` (default false) and `discovery_mode` is `web`, interval 60 seconds (FR-4572).
4. README, `docs/API.md`, CHANGELOG (FR-4577).

## Risks and rollback

- **Repeat alerts.** An unreadable fired-set is treated as empty for that tick, so the same wait can notify again. Two live `--web` processes can each deliver once before either writes the file.
- **Server tests.** `start_server` does not spawn the scan unless `waiting_alert_loop` is set. That flag is set only by `attach_web_dashboard`. Test configs leave it false.
- **Spec reviews.** The scan reads the spec-review store itself. It does not require a board card. A corrupt review file keeps every spec-review fired-set key. `feedback` is not copied into the payload.
- **Rollback.** Remove the task and the settings field. Delete `waiting-alerts.json` if a repeat after downgrade is unwanted. Item, interview, and spec-review files are unchanged. Set `waiting_alert_minutes = 0` to stop later scans without deleting the file. An older binary ignores the `spec_reviews` key.
