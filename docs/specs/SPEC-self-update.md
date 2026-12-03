# SPEC: self-update

Status: approved (Dongjin 2026-12-03, t841u: README install fix plus `dmuxai self-update`)
Owner: Dongjin
Created: 2026-12-03
Baseline: `main` at v0.5.1 (`9c13d1c`)
Related: SPEC-first-run FR-816, docs/RELEASE-PROCESS.md (Versioning)

## 1. Decision summary

There is no way to update a release binary except re-downloading it by hand, and the README example for that used a wrong file name (`dmuxai-v0.5.0-...`; real assets have no `v`). Add one subcommand, `dmuxai self-update`, that does what the README steps do: fetch the latest (or a pinned) GitHub release of `donggrri/dmuxai`, download the platform asset and `SHA256SUMS`, verify the checksum, and atomically replace the running executable.

Minimal design: reuse the `reqwest` (rustls, already a dependency) and `sha2` crates; no new dependency, no background checks, no auto-update, no package-manager integration, no token handling.

## 2. Scope

### In scope

- `dmuxai self-update [--check] [--version X.Y.Z] [--force] [--json]`.
- Asset selection for x86_64 Linux (musl asset), `SHA256SUMS` parsing and verification, version comparison, atomic replacement.
- `--help`, root usage, README and CHANGELOG.

### Out of scope / non-goals

- Other platforms (a clear error points to the releases page), the glibc (`gnu`) asset, signature verification beyond `SHA256SUMS`, rollbacks, pre-releases, update notifications, a `GITHUB_TOKEN` header (unauthenticated API only, never any token in output).

### Assumptions and open questions

| ID | Assumption or question | Owner | Needed by |
| --- | --- | --- | --- |
| OQ-4400 | `SHA256SUMS` is downloaded from the same release as the asset, so it protects against corruption and a bad mirror, not against a compromised release. Signing is a later decision | Dongjin | Later |

## 3. Terms and state model

| Term | Meaning | Not to be confused with |
| --- | --- | --- |
| current version | `env!("CARGO_PKG_VERSION")` of the running binary | The tag (which has a leading `v`) |
| latest release | Result of `GET https://api.github.com/repos/donggrri/dmuxai/releases/latest` (never a draft or pre-release) | Highest tag |
| asset | `dmuxai-<X.Y.Z>-x86_64-linux-musl` on tag `v<X.Y.Z>` | The `-gnu` asset |

Exit codes: `0` success or already up to date; `1` runtime failure (network, no such release, missing asset or checksum, checksum mismatch, not writable, unsupported platform); `2` usage error; `10` (only with `--check`) an update is available.

## 4. Requirements

| ID | Priority | Requirement | Tests |
| --- | --- | --- | --- |
| FR-4400 | Must | `dmuxai self-update` is a subcommand listed in `SUBCOMMANDS`, in root `--help`, and has its own `--help` (`Usage: dmuxai self-update [--check] [--version X.Y.Z] [--force] [--json]`) documenting the exit codes. Unknown flags, extra positionals, a `--version` that is not `MAJOR.MINOR.PATCH` (an optional leading `v` is accepted and stripped), and `--check` together with `--force` exit `2` | TC-4400 |
| FR-4401 | Must | Release lookup uses `releases/latest`, or `releases/tags/v<X.Y.Z>` with `--version`. The tag has an optional leading `v` stripped and must parse as three non-negative integers without zero-padding; otherwise the command fails with exit `1` and a message naming the tag. Versions compare numerically per component (`0.5.10` > `0.5.9`) | TC-4401 |
| FR-4402 | Must | `--check` prints the current and latest version and changes nothing: exit `0` when current >= latest, exit `10` when an update is available. Without `--version`, a current version newer than latest counts as up to date | TC-4402 |
| FR-4403 | Must | Asset selection: on x86_64 Linux the asset is exactly `dmuxai-<X.Y.Z>-x86_64-linux-musl` from the release's assets, and `SHA256SUMS` must also be present; either missing fails with exit `1` naming the missing asset. On any other OS or architecture the command fails with exit `1` and a message pointing to the releases page (before any download, but `--check` still works) | TC-4403 |
| FR-4404 | Must | Download URLs are the release assets' `browser_download_url` and must start with `https://github.com/donggrri/dmuxai/releases/download/`; redirects are followed only over https; requests have a timeout; the asset size is capped (256 MiB). No token or credential is read, sent or printed | TC-4404 |
| FR-4405 | Must | `SHA256SUMS` parsing accepts `<64 hex>  <name>` and `<64 hex> *<name>` lines (hex case-insensitive), ignores blank lines, and matches the asset name exactly. The SHA-256 of the downloaded bytes must equal the listed digest. A missing entry, malformed digest, or mismatch fails closed with exit `1` and leaves the installed executable untouched | TC-4405 |
| FR-4406 | Must | Replacement is atomic: the verified bytes are written to a temp file in the same directory as the resolved executable (`std::env::current_exe()` canonicalized, so a symlink's target is replaced), fsynced, set to mode `0755`, then renamed over the executable. The temp file is removed on any failure. A non-writable directory or file fails with exit `1` and a message naming the directory and suggesting a writable install location or `sudo` | TC-4406 |
| FR-4407 | Must | When the target version equals the current version, nothing is downloaded and the command exits `0` with "already up to date", unless `--force` (reinstall). When the target is older than the current (only possible with `--version`), it installs it. A successful update prints `updated <old> -> <new>` and the path | TC-4407 |
| FR-4408 | Must | `--json` prints one JSON object on stdout and nothing else there: `{"current": "X.Y.Z", "latest": "X.Y.Z", "update_available": bool, "action": "up_to_date"\|"available"\|"updated"\|"reinstalled", "path": "<exe path>"\|null}`; failures print `{"error": "<message>"}` and keep the exit code. Human output goes to stdout, diagnostics to stderr | TC-4408 |
| FR-4409 | Must | README "Linux / WSL release binary" documents `dmuxai self-update`, `--check` and its exit codes; CHANGELOG has an entry (under Unreleased, or under the version heading once that release ships) | TC-4409 |

## 5. Acceptance scenarios and test design

No test touches the network: release JSON, `SHA256SUMS` text and asset bytes are fixtures; the replace step takes the target path as a parameter.

| ID | Covers | Level | Fixture | Action | Expected | Test |
| --- | --- | --- | --- | --- | --- | --- |
| TC-4400 | FR-4400 | unit | `cli::parse` | Parse valid forms, `--version v0.6.0`, `--version 0.6`, `--version 0.06.0`, `--check --force`, unknown flag, positional; read usage/help constants | Parsed options; usage errors for the rest; help lists subcommand and exit codes | `src/cli.rs` `tc_4400_*` |
| TC-4401 | FR-4401 | unit | Version helper | Parse `v0.5.1`, `0.5.10`, `0.5.01`, `1.0`, `0.5.1-rc1`; compare `0.5.10` vs `0.5.9`, `1.0.0` vs `0.99.99` | Valid/invalid as specified; numeric ordering | `src/self_update.rs` `tc_4401_*` |
| TC-4402 | FR-4402 | unit | Decision helper with fixture release | Current older, equal, newer than latest, with and without pinned version | `available` only when older; exit code mapping 10/0 | `src/self_update.rs` `tc_4402_*` |
| TC-4403 | FR-4403 | unit | Fixture release JSON with and without the musl asset / `SHA256SUMS`; platform helper with linux/x86_64, linux/aarch64, macos/aarch64 | Select asset | Musl asset chosen; missing asset or sums named in the error; other platforms rejected with the releases URL | `src/self_update.rs` `tc_4403_*` |
| TC-4404 | FR-4404 | unit | URL validator | github.com release URL, http URL, other host, userinfo trick (`https://github.com@evil/...`), another repo | Only the release-download prefix over https accepted | `src/self_update.rs` `tc_4404_*` |
| TC-4405 | FR-4405 | unit | `SHA256SUMS` text with two-space, `*`, uppercase, blank lines, missing entry, short digest | Parse and verify against bytes | Digest found; mismatch, missing or malformed rejected | `src/self_update.rs` `tc_4405_*` |
| TC-4406 | FR-4406 | unit | Temp dir with an old executable, a symlink to it, and a read-only dir (Unix, skipped as root) | Replace with new bytes; replace in read-only dir; simulate failure | New bytes and mode `0755`; symlink target replaced and link kept; clear error; no temp file left | `src/self_update.rs` `tc_4406_*` |
| TC-4407 | FR-4407 | unit | Decision helper | Same version with and without `--force`; older target via `--version` | No-op / reinstall / install as specified | `src/self_update.rs` `tc_4407_*` |
| TC-4408 | FR-4408 | unit | Result renderer | Render each action and an error as JSON | Single object with exactly the specified keys; `error` object on failure | `src/self_update.rs` `tc_4408_*` |
| TC-4409 | FR-4409 | unit (doc) | README.md, CHANGELOG.md | Read files | README names `dmuxai self-update`, `--check`, exit `10`; CHANGELOG mentions self-update (Unreleased or the shipping version section); README uses `VERSION=0.5.1` and `download/v${VERSION}/dmuxai-${VERSION}-` (extends TC-815) | `tests/readme_install.rs` `tc_4409_*` |

## 6. Decisions (Dongjin 2026-12-03)

- Fix the README install example and add `dmuxai self-update` (t841u).
- Implementation runner: Cursor claude-opus-5-5-high via dmuxai.
