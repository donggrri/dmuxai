# SPEC: Codex runner status probe

Status: approved
Owner: dmuxai
Created: 2026-12-22
Baseline: `60b092d`
Related: GitHub #535, SPEC-runner-status FR-3300..FR-3305 / NFR-3311
IDs: FR/NFR/TC-5280..5286

## 1. Decision summary

`GET /api/runners/status` and the Runners UI currently report Codex as
`probe: false`, `auth: "unknown"`, with the hint `no status probe for this runner yet`,
even when the Codex CLI is installed and signed in. This change adds a
read-only Codex status probe so those surfaces show installed, version, and
login state. grok is excluded from this change: the owner confirmed
`grok == agent` and that runner already works as intended. opencode stays
unprobed so free-model use is never blocked by a not-logged-in warning.

## 2. Scope

### In scope

- Codex probe: resolve the `codex` executable, run `codex --version` and
  `codex login status`, and classify login, API-key, missing, and error states.
- Hints for not installed and not logged in, including the headless
  `codex login --device-auth` command.
- Environment-variable auth detection for `OPENAI_API_KEY` and `CODEX_API_KEY`
  that never returns or logs the variable value.
- Surface the Codex row through the existing `dmuxai runners status`,
  `GET /api/runners/status`, and MCP `runners_status` contract.

### Out of scope / non-goals

- Any grok runner probe, grok CLI invocation, grok dashboard change, or grok
  spec change. grok stays on the existing unprobed status path.
- Signing in or out, or reading `~/.codex/auth.json` or any other credential
  file.
- Adding an opencode auth probe or a not-logged-in warning for opencode.
- New HTTP routes, MCP tools, workflow files, or `.cursor/mcp.json` changes.
- Changing Cursor or AGY probe argv or classification.

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| A-5280 | Observed 2026-12-22: `codex-cli 0.179.0` prints `codex --version` on stdout; `codex login status` prints `Not logged in` on stderr with exit 1, and a saved API-key login prints `API key configured - <masked>` on stderr with exit 0. ChatGPT login is specified by the issue as exit 0 plus `Logged in using ChatGPT`. | dmuxai | Implementation |
| A-5281 | `codex login status` ignores `OPENAI_API_KEY` and `CODEX_API_KEY`. After a not-logged-in status, a non-empty value of either variable is treated as `api_key_env` without copying the value, matching the Cursor env-key presence check. | dmuxai | Implementation |

No implementation starts while a Must requirement depends on an unanswered
question.

## 3. Terms and state model

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| Codex probe | `codex --version` then `codex login status`, stdin null, 10 s timeout. | A Codex model turn or `codex doctor` |
| Env-key auth | A non-empty process environment variable used as a fallback after Codex reports logged out. The value is never copied into a status row. | A saved CLI login |
| Unprobed runner | grok, opencode, and custom agents keep `probe: false`, `auth: "unknown"`, hint `no status probe for this runner yet`. | A missing executable |

## 4. Requirements

| ID | Priority | Preconditions / trigger | Required observable result | Failure or boundary behavior | Evidence |
| --- | --- | --- | --- | --- | --- |
| FR-5280 | Must | Given Codex resolved from `DMUXAI_CODEX_BIN` or PATH, when it is probed | DmuxAI runs `--version` and `login status` only. Combined stdout/stderr `Logged in using ChatGPT` or `Logged in using access token` gives `probe: true`, `installed: true`, `version` from the first `--version` line, `auth: "ok"`, `auth_method: "login"`, `account: null`. `API key configured` gives `auth: "ok"`, `auth_method: "api_key_env"`, `account: null`. | Unparseable output or an unexpected non-zero exit gives `error`. Timeout gives `error` with `timed out`. The masked key fragment on an `API key configured` line is discarded. | TC-5280, TC-5281 |
| FR-5281 | Must | Given Codex is missing, or `login status` reports not logged in | Missing executable: `installed: false`, `path: null`, `auth: "unknown"`, hint `codex not found on PATH; install the Codex CLI`, and no process is spawned. Not logged in and neither `OPENAI_API_KEY` nor `CODEX_API_KEY` is a non-empty value: `auth: "not_logged_in"`, hint `Run \`codex login\` to sign in (headless: \`codex login --device-auth\`)`. | `Not logged in` is detected from stdout or stderr. Exit code alone is not required when that phrase is present. | TC-5281 |
| FR-5282 | Must | Given Codex reports not logged in and `OPENAI_API_KEY` or `CODEX_API_KEY` is a non-empty environment value | The row is `auth: "ok"`, `auth_method: "api_key_env"`, `account: null`, `hint: null`. The variable value is never placed in `account`, `hint`, `error`, logs, or argv. | An empty or whitespace-only variable is treated as unset. Without either variable, `login status` is not followed by another Codex command. | TC-5281, TC-5282 |
| FR-5283 | Must | Given opencode is registered, when runners status is collected | opencode keeps `probe: false`, `auth: "unknown"`, and hint `no status probe for this runner yet`. No opencode auth command is spawned by the status collector. | A missing opencode binary still reports the existing installed resolver result. Free-model use is not blocked by a not-logged-in status warning. | TC-5283 |
| NFR-5284 | Must | Given any Codex probe result | `account`, `hint`, and `error` contain no API key, token, auth-file contents, or unmasked email. Codex `API key configured` lines never copy the masked key into the row. Strings still pass the existing sanitize/mask rules. | A sentinel secret placed in a fake CLI's status output or in an env var is absent from the serialized row. | TC-5282 |
| NFR-5285 | Must | This change | Probe argv is limited to Codex `--version` / `login status`. stdin is null, the existing 10 s timeout applies, and DmuxAI opens no CLI credential file. No new MCP tool is added. `.github/workflows/*` and `.cursor/mcp.json` stay unchanged. grok probe wiring is not added. | None. | TC-5281, TC-5284 |
| FR-5286 | Must | Given `GET /api/runners/status`, `dmuxai runners status`, or MCP `runners_status` | The Codex row uses the FR-5280..FR-5282 fields. Existing Cursor and AGY rows stay as SPEC-runner-status. Cache TTL and refresh limits stay FR-3305. | Unknown `--agent` handling is unchanged. | TC-5281 |

## 5. Acceptance scenarios and test design

| Test ID | Requirement IDs | Type | Setup / Given | Action / When | Oracle / Then | Automated location or command |
| --- | --- | --- | --- | --- | --- | --- |
| TC-5280 | FR-5280, NFR-5284 | unit | Codex login-status samples: ChatGPT login, access token, API key configured with a masked key, Not logged in on stderr, garbage | parse | ok+login / ok+api_key_env / not_logged_in / error; masked key not retained | `src/runner_status.rs` `tc_5280_codex_login_status_parse` |
| TC-5281 | FR-5280, FR-5281, FR-5282, FR-5286, NFR-5285 | integration | fake `codex` scripts recording argv: logged in, logged out, env key, missing binary, hang | probe | expected rows; argv only `--version` and `login status`; env value absent; hang killed | `src/runner_status.rs` `tc_5281_codex_probe_with_fake_binary` |
| TC-5282 | FR-5282, NFR-5284 | integration | sentinel secrets in Codex API-key status output and in `OPENAI_API_KEY` | probe and serialize | sentinel absent from JSON `account`/`hint`/`error` | `src/runner_status.rs` `tc_5282_codex_probe_hides_secrets` |
| TC-5283 | FR-5283 | integration | settings with builtin opencode; fake opencode that would fail if spawned for auth | collect status | opencode `probe: false`, `auth: unknown`, existing hint | `src/runner_status.rs` `tc_5283_opencode_status_probe_unchanged` |
| TC-5284 | NFR-5285 | unit | repository workflow dir and MCP tool list helper | read sources | workflow directory still present; `runners_status` remains the existing tool | `src/runner_status.rs` `tc_5284_no_workflow_or_mcp_surface_change` |

Required coverage:

- Happy path: TC-5280, TC-5281.
- Boundary: TC-5283 opencode stays unprobed.
- Failure: TC-5281 hang/missing.
- Isolation: TC-5282 secrets stay out of the row.

## 6. Data, integration, and safety contracts

| Area | Contract / change | Compatibility and rollback | Evidence |
| --- | --- | --- | --- |
| HTTP / CLI / MCP | Same `runners/status` contract; the Codex row gains probe fields | Additive; removing the Codex probe kind restores `unknown` | TC-5281 |
| Provider protocol | Fixed argv, null stdin, existing timeout | CLI output drift degrades to `error` / `not_logged_in`, never a leaked secret | TC-5280, TC-5281 |
| Security / permissions | No credential file reads; env values never returned | Must not weaken sanitizing | TC-5282 |
| Persistence | No schema change | n/a | — |

## 7. Implementation plan

Link: `../plans/PLAN-codex-runner-status.md` and `../tasks/TASKS-codex-runner-status.md`.

| Order | Change | Files / modules | Requirement IDs | Verification |
| --- | --- | --- | --- | --- |
| 1 | Spec, plan, tasks | `docs/specs/SPEC-codex-runner-status.md` | FR-5280..FR-5286 | `python3 scripts/check-spec.py --all` |
| 2 | Codex probe | `src/runner_status.rs` | FR-5280..FR-5283, NFR-5284, NFR-5285 | TC-5280..TC-5284 |
| 3 | Keep existing runner-status tests honest | `src/runner_status.rs` TC-3303 | FR-3303 | TC-3303 |
| 4 | Docs and review | CHANGELOG, README, SPEC-runner-status, REVIEW | FR-5286 | spec and TC gates |

## 8. Review and test exit criteria

- [x] All Must requirements map to passing evidence.
- [x] The diff has been reviewed against scope and non-goals.
- [x] Required Rust checks pass: format, lib tests, and clippy.
- [x] External-provider smoke tests are marked run, skipped, or blocked with a
  reason; skipped is never reported as passing.
- [x] `../reviews/REVIEW-codex-runner-status.md` records commands, result, residual risk, and rollback
  notes.
- [x] `python3 scripts/check-spec.py --all`, `python3 scripts/check-tc-links.py`, and `python3 scripts/check-tc-links.py --base origin/main` pass.
