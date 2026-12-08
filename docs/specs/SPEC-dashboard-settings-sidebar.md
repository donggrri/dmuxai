# SPEC: Dashboard Settings view and navigation sidebar

Status: approved (Dongjin 2026-11-30, t825u)
Owner: Dongjin
Created: 2026-11-30
Baseline: `main` 7b5d4a2
Related: #433, SPEC-dashboard-tab-trim FR-2820 FR-2821 FR-2825, SPEC-dashboard-feature-coverage FR-3755, SPEC-dashboard-settings-ux FR-2364, SPEC-runner-status FR-3311, SPEC-dashboard-agent-pick FR-4314, SPEC-dashboard-fullwidth

## 1. Decision summary

Today the top bar holds the view buttons (Board, Runs, Diff, Chat), Workspace and a `More` menu that mixes navigation (Sessions, Full graph, All projects), settings panels (Memory, Skills, System prompts, Runners) and appearance controls (Theme, Accent, Reset layout). The owner asked (t825u) for a Settings button that opens a Settings tab holding the settings, and for the left sidebar to hold navigation: the chat session list, the board, the graph and the other views.

Minimal design: move existing controls, keep their element ids and behaviour, remove the `More` menu. No new endpoint, no server change, no new setting.

## 2. Scope

### In scope

- Top bar: brand, sidebar toggle, Workspace (Settings and the status strip moved into the sidebar footer by FR-4580 to FR-4584, #471). `More` menu removed.
- Left sidebar (`#sessions-sidebar`): view navigation (Chat, Board, Graph, Runs, Diff, All projects) above the existing session list; open by default on wide screens.
- Settings center view (`#settings`) with tabs: General (Theme, Accent, Reset layout), Agent picks (saved board/file-chat agent choices), Runners, Memory, Skills, System prompts. The four panels are the existing ones, shown inline.

### Out of scope / non-goals

- New settings, new endpoints, editing `dmuxai.toml` from the browser.
- Moving Board rules, Jira, MCP import or the right Workspace sidebar (Files / To-dos).
- Changing what view-only `serve` allows (SPEC-dashboard-tab-trim FR-2827 stays).

## 3. Terms

| Term | Meaning |
| --- | --- |
| Navigation sidebar | The left sidebar `#sessions-sidebar`: view links on top, Sessions below. |
| Settings view | The center view `#settings` (like Board, Runs, Graph), opened from the top bar. |

## 4. Requirements

| ID | Priority | Requirement |
| --- | --- | --- |
| FR-4320 | Must | The top bar (`header.top .top-views`) shows exactly these controls in order: the navigation sidebar toggle `#sessions-toggle` (icon "☰", `aria-label="Sidebar"`, `aria-expanded`), Workspace `#workspace-toggle` (to-do badge unchanged, FR-2822) and Settings `#settings-toggle` (text "Settings", `aria-controls="settings"`, `aria-pressed`). `#more-toggle` and `#more-menu` no longer exist. The status strip is unchanged. Replaces FR-2820 and FR-2821. Amended by FR-4580 (Settings and the status strip move into the sidebar, #471). |
| FR-4321 | Must | The navigation sidebar starts with `<nav class="sidebar-nav" aria-label="Dashboard views">` listing, in order: Chat `#chat-toggle`, Board `#board-toggle` (with `#board-badge`), Graph `#graph-toggle` (label "Graph", with `#graph-indicator`), Runs `#runs-toggle` (with `#runs-indicator`), Diff `#diff-toggle` (with `#diff-count`) and All projects `#all-projects-toggle` (shown only where it is shown today). The buttons keep their ids, `data-view`, `aria-pressed` and click behaviour; the active view's button is marked `active`. The Sessions heading, New, filter, view-only hint and list follow below unchanged. |
| FR-4322 | Must | With no stored open/closed state for the workspace, the navigation sidebar is open when the viewport is at least 1024px wide and closed below. A stored state still wins and the toggle still persists it per workspace. Below 1024px (overlay sidebar) choosing a nav item closes the sidebar. Amended by FR-4583 (#471). |
| FR-4323 | Must | `#settings-toggle` opens (or closes) the center view `<section id="settings" class="panel center-view" aria-label="Settings">` with the usual head and close button (`data-view="settings"`); Esc closes it like other center views and `settings` is a valid `dmuxai.centerView` value. The view has a `role="tablist"` with tabs in order General, Agent picks, Runners (`#runners-toggle`), Memory (`#memory-toggle` with `#memory-badge`), Skills (`#skills-toggle`), System prompts (`#agent-prompts-toggle`); each tab has `role="tab"`, `aria-selected` and `aria-controls` its `role="tabpanel"`. One panel is shown at a time; the last tab is kept in `localStorage` `dmuxai.settingsTab` (default General; storage errors ignored). |
| FR-4324 | Must | The General tab holds Theme `#theme-select`, Accent `#accent-picker` and Reset layout `#accent-reset` with unchanged ids and behaviour (FR-2825), laid out with `.settings-group` / `.settings-row` (FR-2364). |
| FR-4325 | Must | The Runners, Memory, Skills and System prompts tabs show the existing panels `#runners-popover`, `#memory-popover`, `#skills-popover` and `#agent-prompts-popover` inline inside the Settings view (not floating, no outside-click close), with the same content, API calls and view-only behaviour as before; a panel loads or refreshes when its tab is shown, as the old open did. Any code path that opened one of these popovers now opens the Settings view on the matching tab. |
| FR-4326 | Must | The Agent picks tab lists every `localStorage` key starting with `dmuxai.askAgent.` (FR-4314) as a row: workspace name (the key suffix), agent (or "Planner (default)" when empty) and model (or "default"), each with a Clear button that removes that key. With no keys it shows "No saved agent picks." Browser-local only, no request is sent. |
| FR-4327 | Must | In view-only `serve` the top bar, navigation and Settings view are present, and every control that is hidden or disabled in view-only today stays so; no new write control appears. Theme, Accent, Reset layout and Agent picks Clear are browser-local and allowed. |
| FR-4580 | Must | The top bar (`header.top`) holds only the brand, the sidebar toggle `#sessions-toggle` and Workspace `#workspace-toggle`; `#settings-toggle` and the status strip `#status` are no longer in it. `#settings-toggle` (same id, text "Settings", `aria-controls="settings"`, `aria-pressed`, same click behaviour, FR-4323) now sits in a footer at the bottom of `#sessions-sidebar` (`.sidebar-footer`), below the Sessions list, which keeps scrolling above it. Replaces the control list of FR-4320 (#471). |
| FR-4581 | Must | Inside that footer, one compact button `#ws-info-toggle` (aria-expanded, `aria-controls="ws-info"`) shows the run status pill `#run-status` text and expands a region `#ws-info` holding: the workspace switcher button `#workspace-button` (opens the existing workspace dialog, unchanged), `#source`, `#revision` and the connection pill `#conn`. All five keep their ids and the code that updates them. The region is collapsed on load; its state is not stored. The run status stays visible on the collapsed button (class `run-status-*` colors preserved). |
| FR-4582 | Must | The workspace folder path is hidden by default: `#workspace-button` shows only the last folder name and carries no path in its `title`. Pressing `Alt+W` (matched with `event.code === 'KeyW'`, no Ctrl or Meta, not inside an input, textarea or select, and not while the workspace dialog is open) or the `#ws-path-toggle` button inside `#ws-info` toggles the reveal: the button then shows the full path and keeps it in `title`, and revealing also expands `#ws-info` so the path is visible. The shortcut appears in the `title` of `#ws-info-toggle` and `#ws-path-toggle`. The reveal state is per page load and not stored. `Alt+W` must not clash with Ctrl+K, F3 or Esc. The workspace dialog still shows the full current path. |
| FR-4583 | Must | The navigation sidebar is pinned open: with no stored choice it is open at 1024px wide or more (closed below, as an overlay, FR-4322), opening a board card or a center view never closes it, and Esc no longer closes it. The `×` button and the `#sessions-toggle` still close and open it; that choice is stored per workspace under the new key prefix `dmuxai.sessions.pin.` (the old `dmuxai.sessions.open.` values are ignored, so an earlier Esc close does not keep it shut). The board item modal still sits above the sidebar (the #469 rule) and nothing in the header, sidebar footer or modal is covered at 1280x800 and 1920x1080. |
| FR-4584 | Must | View-only `serve` shows the same layout; `#workspace-button` stays disabled or hidden-action as today and the footer adds no write control. Only `src/web/assets/*`, their asset tests and `tests/web_*.rs` change (NFR-4320 still holds). |
| NFR-4320 | Must | No new dependencies, endpoints, server code or runner code; only `src/web/assets/*`, their asset tests and `tests/web_*.rs` change. Existing JS style (ES5, `var`). Every new control is reachable by Tab and icon-only buttons have an `aria-label`. |

### Superseded requirements

- SPEC-dashboard-tab-trim FR-2820 (top-bar controls) and FR-2821 (More menu): removed, replaced by FR-4320, FR-4321, FR-4323.
- SPEC-dashboard-feature-coverage FR-3755 (More menu): removed, replaced by FR-4323, FR-4325, FR-4327.
- SPEC-runner-status FR-3311 and SPEC-board-dashboard-acceptance FR-3609: the Runners panel is reached from Settings → Runners instead of the More menu (text amended, behaviour unchanged).

## 5. Acceptance scenarios and test design

| ID | Covers | Test |
| --- | --- | --- |
| TC-4320 | FR-4320 | browser, `serve` fixture: top-bar controls are exactly sidebar toggle, Workspace, Settings; `#more-toggle` / `#more-menu` absent. `tests/web_tab_trim.rs` `tc_4320_top_bar_has_sidebar_workspace_settings` |
| TC-4321 | FR-4321 | browser: nav order Chat, Board, Graph, Runs, Diff (All projects where enabled) above the Sessions list; clicking each opens its view and marks it active. `tests/web_tab_trim.rs` `tc_4321_sidebar_nav_opens_views` |
| TC-4322 | FR-4322 | browser, fresh storage: sidebar open at 1280x800, closed at 800x800; a stored closed state wins at 1280. `tests/web_tab_trim.rs` `tc_4322_sidebar_default_open_on_wide_viewport` |
| TC-4323 | FR-4323, FR-4324 | browser: Settings opens the view; tabs in order with ARIA; General holds theme/accent/reset; switching tabs shows one panel; reload restores the last tab; Esc closes. `tests/web_tab_trim.rs` `tc_4323_settings_view_tabs_and_general` |
| TC-4325 | FR-4325, FR-4327 | browser, `serve` fixture: Runners, Memory, Skills and System prompts tabs render their panels inline; view-only write controls stay hidden/disabled as before. `tests/web_dashboard_views.rs` `tc_4325_settings_panels_inline_and_view_only` |
| TC-4326 | FR-4326 | browser: with a seeded `dmuxai.askAgent.demo` key the Agent picks tab shows the row and Clear removes it; empty state text. `tests/web_tab_trim.rs` `tc_4326_agent_picks_list_and_clear` |
| TC-4327 | NFR-4320 | unit (asset): `index.html` has no `more-toggle`/`more-menu`, has `#settings`, `.sidebar-nav` inside `#sessions-sidebar`, `role="tablist"` in Settings, and `app.js` uses `dmuxai.settingsTab`. `src/web/assets.rs` `tc_4327_settings_and_sidebar_nav_markup` |
| TC-4580 | FR-4580, FR-4581, FR-4584 | browser, `serve` fixture at 1280x800: the top bar has no `#settings-toggle` and no `#status`; `#sessions-sidebar .sidebar-footer` holds `#settings-toggle` (opens and closes the Settings view; below 1024px clicking it also closes the overlay sidebar) and `#ws-info-toggle`; `#ws-info` starts hidden, expands on click with `#workspace-button`, `#source`, `#revision`, `#conn` inside, and `#run-status` text shows on the collapsed button. `tests/web_tab_trim.rs` `tc_4580_settings_and_status_live_in_sidebar_footer` |
| TC-4581 | FR-4582 | browser: after load the full workspace path appears nowhere in `#workspace-button` text or `title`; `Alt+W` reveals it (text and title), `Alt+W` again hides it; `#ws-path-toggle` does the same; Ctrl+K still opens the palette; `Alt+W` typed in the prompt textarea does nothing. `tests/web_tab_trim.rs` `tc_4581_workspace_path_hidden_until_shortcut` |
| TC-4582 | FR-4583 | browser, fresh storage: sidebar open at 1280x800 and at 1920x1080 with the board card modal open, the modal's left edge is not under the sidebar (`elementFromPoint` on the modal title returns the modal), header and footer controls are all hit-testable; Esc, navigating to Board, Graph and Runs and opening a card leave it open; the `×` close persists across reload under `dmuxai.sessions.pin.<workspace>`; a legacy `dmuxai.sessions.open.<workspace>` = `0` is ignored. `tests/web_tab_trim.rs` `tc_4582_sidebar_pinned_open_by_default` |
| TC-4583 | FR-4580, FR-4581, FR-4582, FR-4583 | unit (asset): `index.html` has `#settings-toggle` and `#ws-info-toggle` inside `#sessions-sidebar`, none inside `header.top`; `session.js` has no Esc branch that closes the sidebar and uses `dmuxai.sessions.pin.`; `Alt+W` / `KeyW` handler present. `src/web/assets.rs` `tc_4583_header_sidebar_layout_markup` |

## 6. Exit criteria

- `python3 scripts/check-spec.py --all` and `python3 scripts/check-tc-links.py` pass.
- `fix/fullgate.sh` gate and `cargo test --test 'web_*' -- --ignored` pass; existing web tests change only where a moved control's selector changed (listed in the PR).
