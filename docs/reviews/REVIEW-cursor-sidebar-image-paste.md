# REVIEW: Cursor sidebar image paste and attachments

Status: complete
Reviewer: DmuxAI
Date: 2026-12-21
Issue: #508
Spec: [SPEC-cursor-sidebar-mcp.md](../specs/SPEC-cursor-sidebar-mcp.md)

## Scope compliance

- FR-5090: Composer paste of PNG/JPEG/WebP/GIF adds a thumbnail strip with `×` remove and does not insert raw clipboard bytes. Covered by `tc_5090_clipboard_image_paste_preview_and_remove`.
- UX-5091: Attach `+` opens a local image picker; drop onto the composer is wired. Covered by `tc_5091_attach_button_picks_local_images`.
- FR-5092 / UX-5097: Text+image and image-only send write `web-<uuid>` files under `.dmuxai/attachments/` and post dashboard attachment names. Empty send without images stays a no-op. Covered by `tc_5092_send_text_and_image_including_wsl_path`.
- INT-5093: WSL writes go through injected `wsl.exe` argv into a Linux attachments path. Covered by the same TC-5092 WSL writer fixture.
- NFR-5094: Webview and host sniff magic bytes, reject non-images and files over 10 MiB with readable errors. Covered by `tc_5093_rejects_non_image_and_oversized_files`.
- NFR-5095 / BR-5096 / NFR-5098: CSP keeps `default-src 'none'` and adds `img-src blob: data:`; files older than 24 hours are pruned; MCP tools stay unchanged. Covered by `tc_5094_csp_prune_and_mcp_tools_unchanged`.
- Non-goals held: no new MCP tools, no native Windows runtime, no `.github/workflows` change, no `.cursor/mcp.json` commit.

## Residual risk

- Cursor GUI paste/drop was not exercised on this VM (`tc_5013` remains a manual smoke).
- Real `wsl.exe` was not available here; WSL writes are covered with an injectable fake that records argv and writes the Linux path.
- After merging PR #506, WSL attachment writes use the resolved distro, async `spawn`, prefix-scoped cleanup, and UTF-16LE-safe error decoding. Covered by `tc_5095_wsl_attachment_distro_async_cleanup_and_decode`.
- Pruning the shared attachments directory after 24 hours can hide older dashboard image previews.
- `cargo clippy --locked --all-targets --all-features -- -D warnings` failed on pre-existing lints in `src/term/serial.rs`, `src/agent_api.rs`, `src/fanout_worktree.rs`, `src/graph/spec_review.rs`, and `src/plugins/*`. Those files are unchanged.

## Commands and results

| Command | Result |
| --- | --- |
| `node --test editors/vscode/test/*.test.js` | 55 passed, 0 failed |
| `python3 scripts/check-spec.py --all` | 151 specs, 151 pass |
| `python3 scripts/check-tc-links.py` | 1761 defined, 0 orphan, 0 undefined-test, 0 stale |
| `cargo fmt --check` | exit 0 (Rust 1.89.0) |
| `cargo test --locked --test spec_index` | 20 passed |
| `cargo test --locked --test editor_cursor` | 42 passed, 1 ignored (`tc_5013` Cursor GUI smoke) |
| `cargo clippy --locked --all-targets --all-features -- -D warnings` | failed on pre-existing unrelated lints; see residual risk |

## Rollback

Revert the sidebar attachment UI and the empty-text-with-attachments prompt allowance. Existing dashboard `/api/attachments` stays.
