# PLAN: Cursor sidebar chat UX and sticky scroll

Status: implemented, pending Cursor GUI smoke
Spec: [SPEC-cursor-sidebar-mcp.md](../specs/SPEC-cursor-sidebar-mcp.md)
Issue: GitHub #513

## Smallest change

Keep the Cursor extension as a dashboard client. Change only sidebar transcript
presentation and scroll behavior. Do not change dashboard HTTP, MCP tools, or
provider protocols.

## Order

1. Spec, plan, and tasks for UX-5110 through NFR-5115, IDs reserved in
   `5110..5119`.
2. Pure helpers for message role markup and sticky-bottom scroll, usable from
   Node tests and the webview.
3. Sidebar HTML/CSS/JS: user cards, agent badges, compact system rows, jump
   button, fingerprint skip, and scroll restore.
4. Node tests, Rust `editor_cursor` wrappers, README, CHANGELOG, review.

## Modules

- `editors/vscode/lib/chatMessages.js` — role classification, markup model, DOM
  row builder.
- `editors/vscode/lib/chatScroll.js` — 48px near-bottom test, fingerprint,
  sticky controller, jump-button state.
- `editors/vscode/media/sidebar.{html,css,js}` — viewport, jump control, render.
- `editors/vscode/lib/sidebarHtml.js` and `extension.js` — webview script URIs.

## Risks

- Rebuilding the transcript DOM resets `scrollTop` in the webview. Restore the
  previous value whenever auto-scroll is paused.
- Open PRs #509, #510, and #512 reserve IDs `5080..5109`. This change uses only
  `5110..5119`.
- Cursor GUI is not installed on this VM. Visual theme smoke stays manual.

## Rollback

Revert the sidebar chat markup, CSS, and scroll helpers. No database or MCP
protocol rollback.
