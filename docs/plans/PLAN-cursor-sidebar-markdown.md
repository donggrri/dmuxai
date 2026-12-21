# PLAN: Cursor sidebar Markdown chat messages

Status: implemented
Spec: [SPEC-cursor-sidebar-mcp.md](../specs/SPEC-cursor-sidebar-mcp.md)
Issue: #507
IDs: FR-5080, UX-5081, UX-5082, NFR-5083, UX-5084, TC-5080..TC-5083

## Smallest change

Keep the dashboard HTTP session, MCP tools, and file-open host path unchanged.
Add a dependency-free Markdown renderer in `editors/vscode` and use it only for
assistant transcript bodies. User messages and Plan/spec/interview banners keep
the current file-link plain-text path.

## Modules

| Area | Files | Notes |
| --- | --- | --- |
| Parser / sanitizer | `editors/vscode/lib/markdown.js` | Dual Node/webview export, like `fileLinks.js`. Escape HTML, allowlist tags, allow only `http:` / `https:` / `mailto:` links. |
| View wiring | `editors/vscode/media/sidebar.js`, `sidebar.html`, `lib/sidebarHtml.js`, `extension.js` | Load the renderer, mount assistant Markdown with DOM nodes, Copy via clipboard API then `copyText`. |
| Styles | `editors/vscode/media/sidebar.css` | Theme variables for Markdown elements. Stop applying `pre-wrap` to rendered Markdown bodies. |
| Tests | `editors/vscode/test/markdown.test.js`, `tests/editor_cursor.rs` | TC-5080..TC-5083. |

## Order

1. Spec, plan, and tasks with IDs 5080..5089.
2. Markdown renderer and XSS/file-link rules.
3. Sidebar mount, Copy host fallback, CSS, CSP-safe script load.
4. Node tests and `editor_cursor` wrappers.
5. CHANGELOG, README, review, and gates.

## Risks

- File-link tokenization currently treats backtick paths as links. After
  Markdown parsing, inline code must still call `parseFileRef` so UX-5026
  stays true for assistant messages.
- `white-space: pre-wrap` on transcript rows would collapse Markdown layout.
- Streaming replies can contain unclosed fences; the renderer must treat the
  rest of the message as code instead of throwing.
- PR #506 owns IDs 5070..5076. This change uses 5080..5089 only.

## Rollback

Remove `editors/vscode/lib/markdown.js` and restore assistant bodies to
`renderLinkedText`. No database, dashboard protocol, or MCP change.
