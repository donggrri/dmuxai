# SPEC: Abandoned runs (dead-process cleanup for the run journal)

Status: in progress (issue #446, v0.5.x patch).
Owner: Dongjin
Created: 2026-12-04
Baseline: `d9e14f6` (v0.5.2). Highest existing ID before this spec was 4410; this spec uses FR/TC-4470..4477 (4450..4469 are reserved by SPEC-grokbot-panel).
Related: SPEC-run-journal (FR-2560..), SPEC-headless-runs-dashboard (FR-2800..FR-2817, FR-2846), SPEC-runner-status, issue #167 (SQLite locking), #162, #325. Follow-ups #447 (`runs clear`) and #448 (dashboard archive and filter) are out of scope.

## 1. Decision summary

A run whose dmuxai process was killed stays `running` (or `active`) in its manifest forever, and an `awaiting_approval` run that nobody can approve any more stays in the approval list forever. This spec adds one terminal status `abandoned` and a conservative, read-time reconcile step. A run is abandoned only when we are sure it is finished or can no longer be approved. Liveness is the PID plus the process start time, so a reused PID does not keep a dead run alive. A headless `run --graph` that ends with exit 7 and `awaiting_approval` is normal and is never abandoned just because its process is gone (FR-2816 / `--approve-plan-id` keeps working).

## 2. Scope

### In scope

- `RunStatus::Abandoned` (`abandoned`, terminal) with `completed_at_ms`, `duration_ms`, `error_kind: "abandoned"` and a short `error_summary`.
- New optional manifest field `pid_start_time` (Linux `/proc/<pid>/stat` starttime in clock ticks), written at run start.
- Liveness rule for `running` / `active` runs, a conservative rule for old manifests without `pid_start_time`, and non-Linux behavior.
- Narrow rules for `awaiting_approval` (superseded by a newer request, or invalid pending plan).
- Reconcile on `runs list`, `runs show`, `GET /api/runs`, `GET /api/runs/{id}`, the per-workspace active run count, and once at `dmuxai serve` start.
- `runs list --status abandoned`, the `parse_status_filter` message, web status label, docs and CHANGELOG, including the old-binary compatibility note.

### Out of scope / non-goals

- `runs clear`, archive, dashboard filters (#447, #448).
- Killing or cleaning up runner child processes (#162).
- Touching `awaiting_interview` runs.
- Touching SQLite state (GraphStore, todo, conversations). The reconcile step only rewrites run journal manifests, so #167 lock rules are not involved.
- Background daemons or timers. Reconcile runs only on the read paths above.

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| OQ-4470 | Decided: old manifests without `pid_start_time` are abandoned only when their PID is gone from `/proc` and the last progress write is older than 1 hour (constant `LEGACY_ABANDON_GRACE_MS`). A live PID without a start time is never touched. | Dongjin | PR review |
| OQ-4471 | Decided: "superseded" means a newer `awaiting_approval` manifest in the same journal with the same `workspace_root`, `origin` and `links.conversation_id` (both absent counts as equal). The prompt is not stored, so it is not compared. | Dongjin | PR review |
| OQ-4472 | The pending plan lives under `<state base>/graph-pending/<hash>.json`. A different `XDG_STATE_HOME` than the one that created the plan cannot see it, so "missing" only counts when the `graph-pending` directory exists. | Dongjin | PR review |

## 3. Terms and state model

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| Live run | `running` / `active` manifest whose PID exists and whose start time equals `pid_start_time` | The `stale` / `stalled` display flags |
| Dead run | `running` / `active` manifest whose PID is gone, or exists with another start time (PID reuse) | A finished run (it never wrote its end state) |
| Superseded | An `awaiting_approval` run replaced by a newer one (OQ-4471) | `approved` (FR-2816, same plan hash) |
| Abandoned | Terminal status written by reconcile for dead or unapprovable runs | `cancelled` (user or system cancel) |

| Current state | Trigger | Resulting state |
| --- | --- | --- |
| `running` / `active` | Liveness says dead (FR-4472) or legacy rule (FR-4473) | `abandoned` |
| `awaiting_approval` | Superseded or pending plan invalid (FR-4474) | `abandoned` |
| `awaiting_approval` | Process gone, nothing else | unchanged |
| `abandoned` | any | unchanged (terminal) |

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| FR-4470 | Must | A run is marked abandoned | `RunStatus::Abandoned` exists and is terminal; the manifest gets `status: "abandoned"`, `completed_at_ms` (now), `duration_ms`, `error_kind: "abandoned"` and a short `error_summary` naming the reason; `runs list --status abandoned`, the `parse_status_filter` error text and the web `RUNS_STATUS_LABELS` know it; it is never counted as active (FR-2846) and `prune` treats it as terminal | Existing fields (`end_summary`, `plan_hash`, links) are kept; `schema_version` stays 1 | TC-4470 |
| FR-4471 | Must | A headless run, MCP run or todo run creates its manifest | The manifest records `pid_start_time` (Linux starttime from `/proc/<pid>/stat`, parsed after the last `)`) next to `pid`; the field is `serde(default, skip_serializing_if = "Option::is_none")`; old manifests still load | Not Linux, or the start time cannot be read: field absent, run unaffected | TC-4471 |
| FR-4472 | Must | A `running` / `active` manifest with `pid` and `pid_start_time`, on Linux | Dead (PID missing, or start time differs) -> abandoned; same PID and same start time -> never changed; `stale` uses the same rule | A PID that was reused by another process counts as dead; an unreadable `/proc/<pid>/stat` of an existing PID counts as alive (do not touch) | TC-4472 |
| FR-4473 | Must | A `running` / `active` manifest without `pid_start_time` (old binary), or without `pid`, or not on Linux | Never judged by the PID alone: with a PID that is gone from `/proc` it is only `stale` until the last progress write (`progress.jsonl` mtime, else `created_at_ms`) is older than `LEGACY_ABANDON_GRACE_MS` (1 hour), then abandoned; a live PID or a missing PID is never abandoned; on non-Linux nothing is abandoned | Clock skew: a future timestamp counts as fresh | TC-4473 |
| FR-4474 | Must | An `awaiting_approval` manifest | Abandoned only if (a) a newer `awaiting_approval` manifest exists in the same journal with the same `workspace_root`, `origin` and `links.conversation_id` (OQ-4471), or (b) `end_summary.plan_hash` is absent or invalid, or the pending plan file is invalid or has a different hash, or the file is missing while `<state base>/graph-pending/` exists (OQ-4472); the reason goes in `error_summary` (`superseded by <run id>` or `pending plan invalid`) | The newest `awaiting_approval` with a valid pending plan stays; a missing process alone changes nothing; `approved` and `awaiting_interview` runs are never touched; exit 7 followed by `--approve-plan-id` (TC-2816) keeps working | TC-4474 |
| FR-4475 | Must | `runs list`, `runs show`, `GET /api/runs`, `GET /api/runs/{id}`, the workspace active run count, or `dmuxai serve` starting | The reconcile step runs first (bounded to the 500 newest run directories, valid ids only, symlinks skipped) so the output already shows `abandoned` | Unreadable or corrupt manifests are skipped and preserved; a save error is a stderr warning, never a failure of the read command; live runs are never changed | TC-4475 |
| FR-4476 | Must | `dmuxai serve` is running and a CLI process reads or reconciles the same journal, or two readers reconcile at once | Manifests are rewritten atomically (temp file + rename, existing store `save`), the manifest is re-read just before the write and only changed if it is still the same dead `running` / `active` or unsuperseded `awaiting_approval` run; no lock is held while waiting; SQLite is not opened | Concurrent reconcile gives one valid `abandoned` manifest, no `database is locked`, no torn file | TC-4476 |
| FR-4477 | Must | An older dmuxai binary reads an `abandoned` manifest | Documented: the old binary fails to load it with `invalid run status` (it is skipped in lists and kept by prune); PR body, CHANGELOG and `docs/` say so | Rollback = run the new binary once more, or delete the run directory by hand | TC-4477 |

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-4470 | FR-4470 | unit + integration | Dead `running` fixture; `awaiting_approval` fixture | Reconcile, `runs list --status abandoned`, `--status bogus`, prune | Status, `error_kind`, `completed_at_ms`, `duration_ms` set; filter works; bogus message lists `abandoned`; prune removes an old abandoned run; not counted active | `src/run_journal.rs` and `src/runs_view.rs` `tc_4470_*`, `tests/run_journal_cli.rs` `tc_4470_runs_status_abandoned` |
| TC-4471 | FR-4471 | unit + integration | Fake runner headless run | Read the manifest during and after the run; load an old manifest JSON | `pid_start_time` present on Linux and equals the live process start time; old JSON loads with `None`; field omitted when `None` | `src/run_journal.rs` `tc_4471_pid_start_time`, `tests/headless_runs_journal.rs` `tc_4471_manifest_records_start_time` |
| TC-4472 | FR-4472 | unit | Fixtures: killed child PID; live PID with a different start time (reuse); live PID with the same start time | Reconcile | Killed and reuse -> abandoned; same start time -> unchanged and `stale == false` | `src/runs_view.rs` `tc_4472_liveness_pid_and_start_time` |
| TC-4473 | FR-4473 | unit | Legacy manifests (no start time): dead PID with old progress, dead PID with fresh progress, live PID, no PID | Reconcile | Only the dead-PID run with old progress is abandoned; the fresh one is `stale` only; the others unchanged | `src/runs_view.rs` `tc_4473_legacy_manifest_conservative` |
| TC-4474 | FR-4474 | unit + integration | Two `awaiting_approval` runs, same workspace and conversation, valid pending plan files; a third with a missing plan file; headless exit 7 then `--approve-plan-id` | Reconcile; list | Older one abandoned (`superseded by <id>`); newest stays; missing/invalid plan abandoned; process-less lone `awaiting_approval` stays; TC-2816 flow still passes; different conversations are not superseded | `src/runs_view.rs` `tc_4474_awaiting_approval_rules`, `tests/headless_runs_journal.rs` `tc_4474_exit7_then_approve_still_works` |
| TC-4475 | FR-4475 | integration | Dead run fixture in a temp journal | `runs list`, `runs show --json`, GET `/api/runs`, GET `/api/runs/{id}`, `serve` start | Each shows `abandoned`; active count 0; corrupt manifest preserved | `tests/run_journal_cli.rs`, `tests/serve_runs_api.rs` `tc_4475_*` |
| TC-4476 | FR-4476 | integration | Dead run fixture; `serve` running on the same state | Many threads reconcile at once; `runs list` while `serve` runs | One valid `abandoned` manifest, no error, no temp file left, a run that became `completed` in between is not overwritten | `src/runs_view.rs` `tc_4476_concurrent_reconcile`, `tests/serve_runs_api.rs` `tc_4476_runs_list_while_serve_runs` |
| TC-4477 | FR-4477 | doc test | Repo docs | Read CHANGELOG and docs | Mentions `invalid run status` for older binaries | `tests/` doc test `tc_4477_abandoned_compat_documented` |

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| Persistence | Manifest: new status string `abandoned`, optional `pid_start_time`. Written with the existing atomic temp-file + rename `save` | Old binaries fail on `abandoned` with `invalid run status` (skipped in lists, kept by prune); they ignore `pid_start_time` (unknown fields are ignored) | TC-4477 |
| Platform | Linux uses `/proc/<pid>/stat` field 22. Not Linux: no start time, nothing is abandoned (cannot judge) | Unchanged behavior elsewhere | TC-4473 |
| Concurrency | Short, lock-free manifest rewrites with re-read check; no SQLite access, so #167 busy timeouts are not needed | A lost race leaves the other writer's result | TC-4476 |
| Security | Manifest text stays masked (`mask_sensitive_tokens`); reconcile reads only manifests, `progress.jsonl` metadata and the pending plan file inside the state base; symlinks are skipped | No new dependency, no network | TC-4475 |
