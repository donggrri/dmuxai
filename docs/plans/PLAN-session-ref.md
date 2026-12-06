# PLAN: @session references

Spec: [SPEC-session-ref](../specs/SPEC-session-ref.md)

Scope (t864u): core only. Resolution and injection, headless CLI, the shared turn path and a TUI picker. No dashboard (web) UI, no new endpoint, no MCP change. A dashboard picker is a future dashboard-plugin item that reuses the core module.

## Order

1. `src/session_ref.rs` (registered in `src/lib.rs`) — token parser, resolver trait with a real resolver over `ConversationEngine` (`list`, `work_session_digest`) and the run journal (`runs_view::list_manifests`), unique-prefix rule, typed errors, context builders reusing `board::resume::build_work_session_summary` / `summary_steps` and `run_journal::mask_sensitive_tokens`, limits (3 refs / 4 000 per ref / 12 000 total), `expand`, the picker id rule and a recent-sessions list for pickers (FR-4480..FR-4485, FR-4488, FR-4489, FR-4491, NFR-4493). Unit tests first (TC-4480, 4481, 4483, 4484, 4485, 4491).
2. `src/cli.rs` — expand once before routing for single agent, `--graph`, `--agents`, `--conversation` and stdin; `session_refs` in `--json` only when present; exit 3 / 2 before any agent or journal entry; one `run --help` line (FR-4482, FR-4486, NFR-4494). Integration tests in `tests/session_ref.rs` with the fake cursor binary (TC-4482, 4486, 4488, 4489).
3. `src/app.rs` turn path (shared by the TUI and `POST /api/prompt`) — agent gets the expanded text, stored/displayed/queued text stays as typed, local slash commands are not expanded, the route prefix is applied after expansion, errors keep the typed text (FR-4482, FR-4487). Test TC-4487.
4. `src/app.rs` TUI picker — small popup modeled on the slash preview (FR-4490). Test TC-4490.
5. Docs — `README.md` usage, `CHANGELOG.md` Unreleased, this plan, the spec.

## Risks

- A prompt that merely mentions `@run:abcd` now needs that id to exist. Mitigation: strict token rule (FR-4480), clear error, and `x@run:abcd` as the documented way to write it literally.
- Secret leakage through summaries. Mitigation: only the existing summary builder and masking are used, caps are applied per reference and in total, and the block is never persisted (FR-4483, FR-4484, FR-4487).
- Store contention while `serve` runs. Mitigation: read-only access with bounded retry and a distinct `session reference store busy` error (FR-4489).
- Breaking Cursor `@<path>` tokens or image attachments. Mitigation: only `@run:` / `@conv:` are parsed, prompts without references are returned byte-for-byte unchanged (FR-4485).
- TUI picker complexity in a very large `src/app.rs`. Mitigation: model it on `slash_preview`, keep the logic in `session_ref.rs`, and if it grows, split it into a follow-up PR (the core still ships).

## Rollback

No persisted format changes (no manifest field, no table, no file), so reverting the commit restores the previous behavior and older binaries read the same state. A prompt that used a reference then simply carries the literal token again.
