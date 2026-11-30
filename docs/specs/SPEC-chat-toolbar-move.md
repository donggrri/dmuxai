# SPEC: Move the chat toolbar buttons out of the chat header

Status: approved (Dongjin 2026-12-01)
Owner: Dongjin
Created: 2026-12-01
Baseline: `main` ee84514
Related: #435, SPEC-dashboard-parity FR-781 FR-783 FR-784, SPEC-dashboard-settings-sidebar FR-4321 FR-4324, SPEC-session-sidebar

## 1. Decision summary

The chat view has a row of buttons above the transcript (`session.js` `build()`: Cancel, New, Status, Details, Share, Commands (Ctrl+K), Quit). It takes space and duplicates things the sidebar, Settings and the command palette already cover. The owner agreed this plan (2026-12-01):

- New: becomes "+ New conversation" at the top of the sidebar session list (the existing `#sessions-new`), and the toolbar New goes away.
- Status, Details, Share, Commands: one small "⋯" button above the chat opens a menu with these four.
- Quit: moves to Settings › General, with the same confirm dialog.
- Cancel: stays where it is, shown only while a turn runs.

Minimal: the same commands and endpoints, no new server code. The palette (Ctrl+K and `/`) keeps every entry.

## 2. Scope

In scope: `src/web/assets/session.js`, `session.css`, `index.html`, `docs.css`/`app.css` where the sidebar button and Settings row are styled, their asset tests and `tests/web_*.rs`.
Out of scope: TUI, `/api/command`, the palette contents, `src/web/parity.rs` mappings (control ids stay).

## 4. Requirements

| ID | Priority | Requirement |
| --- | --- | --- |
| FR-4330 | Must | The chat header row (`.session-bar .session-actions`) shows only Cancel (unchanged: visible only while busy, FR-782/UX-780) and a "⋯" button `#session-more` (`aria-label="More chat actions"`, `aria-haspopup="menu"`, `aria-expanded`). The New, Status, Details, Share, Commands (Ctrl+K) and Quit buttons are no longer in that row. |
| FR-4331 | Must | `#session-more` opens a small menu `#session-more-menu` (`role="menu"`) with items Status, Details, Share and Commands (Ctrl+K) (`role="menuitem"`). Each item does what the old button did (`status`, `toggle_details` with its on state, the Share dialog, the palette) and keeps its `data-parity` id (`status`, `details`, `share`). Esc, a click outside, choosing an item, or a second click on ⋯ closes the menu. |
| FR-4332 | Must | The sidebar `#sessions-new` is labelled "+ New conversation" and sits at the top of the session list area (under the Sessions heading, above the filter), full width; it keeps its id, `data-parity="new"` and the `new_conversation` command. It is the only New conversation button in the dashboard. |
| FR-4333 | Must | Settings › General gets a "Quit dmuxai" row with a danger button `#settings-quit` (`data-parity="quit"`) that runs the existing Quit flow unchanged (refresh `/api/workspaces`, the same confirm text including running workspaces, then the `quit` command). The `/quit` slash command and palette entry still trigger it. |
| FR-4334 | Must | In view-only `serve`, `#session-more` menu items, `#sessions-new` and `#settings-quit` are disabled exactly as the old buttons were (`disabled = viewOnly`); no new write control appears. The Ctrl+K and `/` palette shortcuts are unchanged. |
| NFR-4330 | Must | No new endpoints, server code or dependencies; ES5 style. Every `src/web/parity.rs` control id still exists in the dashboard assets (FR-784). |

## 5. Acceptance scenarios and test design

| ID | Covers | Test |
| --- | --- | --- |
| TC-4330 | FR-4330, FR-4331 | browser: the chat header row has only Cancel (hidden when idle) and ⋯; ⋯ opens the menu with Status, Details, Share, Commands; Commands opens the palette; Esc closes the menu. `tests/web_tab_trim.rs` `tc_4330_chat_header_more_menu` |
| TC-4332 | FR-4332 | browser: `#sessions-new` reads "+ New conversation", sits above the filter, and clicking it starts a new conversation. `tests/web_session_sidebar.rs` `tc_4332_sidebar_new_conversation_button` |
| TC-4333 | FR-4333 | browser: Settings › General shows `#settings-quit`; clicking it shows the confirm dialog (dismissed) and sends no `quit` command. `tests/web_tab_trim.rs` `tc_4333_settings_general_quit_confirms` |
| TC-4334 | FR-4334, NFR-4330 | unit (asset): `session.js` builds `#session-more`/`#session-more-menu`, no longer appends New/Quit to `.session-actions`, sets `disabled = viewOnly` on the moved controls; `index.html` has `#settings-quit` and the "+ New conversation" label; parity ids `new`, `status`, `details`, `share`, `quit` still present. `src/web/assets.rs` `tc_4334_chat_toolbar_moved_markup` |

## 6. Exit criteria

- `python3 scripts/check-spec.py --all` and `python3 scripts/check-tc-links.py` pass.
- `fix/fullgate.sh` gate and `cargo test --test 'web_*' -- --ignored` pass; existing tests change only where a moved button's selector changed.
