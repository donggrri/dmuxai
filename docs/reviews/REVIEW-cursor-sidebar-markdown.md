# REVIEW: Cursor sidebar Markdown chat messages

Status: pass with residual manual smoke
Reviewer: DmuxAI
Date: 2026-12-21
Spec: [SPEC-cursor-sidebar-mcp.md](../specs/SPEC-cursor-sidebar-mcp.md)
Issue: #507

## Scope compliance

- FR-5080: Assistant transcript bodies render headings, emphasis, inline code, fences, lists, quotes, rules, links, and tables. Covered by `tc_5080_sidebar_markdown_elements`.
- UX-5081: Fenced code has a Copy control that uses the clipboard API and falls back to host `copyText`. Covered by `tc_5083_sidebar_markdown_copy_style_csp`.
- UX-5082: Workspace file paths stay clickable outside fenced blocks and hrefs; streaming snapshots re-render. Covered by `tc_5082_sidebar_markdown_file_links_and_stream`. User messages still use `renderLinkedText`.
- NFR-5083: Raw HTML is escaped; `javascript:`, `data:`, and `vbscript:` are not clickable; CSP stays `default-src 'none'` with no `unsafe-inline` scripts. Covered by `tc_5081_sidebar_markdown_xss` and `tc_5083_sidebar_markdown_copy_style_csp`.
- UX-5084: Markdown styles use `--vscode-*` theme variables. Covered by `tc_5083_sidebar_markdown_copy_style_csp`.
- Non-goals held: no new MCP tools, no third-party Markdown runtime dependency, user/Plan/spec/interview banners keep plain file-link rendering, `.github/workflows` unchanged.

## Commands and results

| Command | Result |
| --- | --- |
| `node --test editors/vscode/test/*.test.js` | 56 passed, 0 failed |
| `python3 scripts/check-spec.py --all` | 151 specs, 151 pass |
| `python3 scripts/check-tc-links.py` | 1759 defined, 0 orphan, 0 undefined-test, 0 stale |
| `bash scripts/check-spec.sh docs/specs/SPEC-cursor-sidebar-mcp.md` | PASS |
| `cargo fmt --check` | exit 0 (Rust 1.89.0) |
| `cargo test --locked --test spec_index` | 20 passed, 0 failed |
| `cargo test --locked --test editor_cursor` | 40 passed, 0 failed, 1 ignored (`tc_5013` Cursor GUI smoke) |
| `cargo clippy --locked --all-targets --all-features -- -D warnings` | Failed on pre-existing lints in `src/term/serial.rs`, `src/agent_api.rs`, `src/fanout_worktree.rs`, `src/graph/spec_review.rs`, and `src/plugins`. This change does not edit those files. |

## Residual risk

- TC-5013 stays ignored: this environment has no Cursor GUI, so Copy and live streaming were not clicked in the editor webview.
- The Markdown parser is a focused subset, not a full CommonMark implementation. Reference links are outside FR-5080. Nested lists keep parent ordered numbering, and `<ol start="N">` follows the first item number.
- Relative Markdown links without `http:`, `https:`, or `mailto:` render as blocked text.

## Rollback

Remove `editors/vscode/lib/markdown.js` and restore assistant bodies to `renderLinkedText`. No database, dashboard protocol, or MCP change.
