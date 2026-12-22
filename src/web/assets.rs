pub const INDEX_HTML: &str = include_str!("assets/index.html");
pub const APP_JS: &str = include_str!("assets/app.js");
pub const MEMORY_JS: &str = include_str!("assets/memory.js");
pub const SKILLS_JS: &str = include_str!("assets/skills.js");
pub const JIRA_TODOS_JS: &str = include_str!("assets/jira-todos.js");
pub const AGENT_PROMPTS_JS: &str = include_str!("assets/agent-prompts.js");
pub const RUNNERS_JS: &str = include_str!("assets/runners.js");
pub const SESSION_JS: &str = include_str!("assets/session.js");
pub const WORKSPACE_JS: &str = include_str!("assets/workspace.js");
pub const RUNS_JS: &str = include_str!("assets/runs.js");
pub const ALL_PROJECTS_JS: &str = include_str!("assets/all-projects.js");
pub const MD_VIEWER_JS: &str = include_str!("assets/md-viewer.js");
pub const BOARD_JS: &str = include_str!("assets/board.js");
pub const BOARD_CSS: &str = include_str!("assets/board.css");
pub const SIDEBAR_RESIZE_JS: &str = include_str!("assets/sidebar-resize.js");
pub const SESSION_CSS: &str = include_str!("assets/session.css");
pub const APP_CSS: &str = include_str!("assets/app.css");
pub const DOCS_JS: &str = include_str!("assets/docs.js");
pub const DOCS_CSS: &str = include_str!("assets/docs.css");
pub const FAVICON_IDLE_SVG: &str = include_str!("assets/favicon-idle.svg");
pub const FAVICON_RUNNING_SVG: &str = include_str!("assets/favicon-running.svg");
pub const FAVICON_DONE_SVG: &str = include_str!("assets/favicon-done.svg");
pub const FAVICON_FAILED_SVG: &str = include_str!("assets/favicon-failed.svg");

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    use crate::web::hub::DashboardHub;
    use crate::web::server::build_router;
    use crate::web::snapshot::SnapshotSource;

    // TC-2331 / FR-2331: the dashboard task header lists spoken agents, marks
    // live bindings, and switches through the existing select_agent command.
    #[test]
    fn tc_2331_task_header_lists_spoken_and_live_agents() {
        assert!(SESSION_JS.contains("session-task-header"));
        assert!(SESSION_JS.contains("session.task.agents"));
        assert!(SESSION_JS.contains("aria-label', 'live session'"));
        assert!(SESSION_JS.contains("no live session"));
        assert!(SESSION_JS.contains("command({ command: 'select_agent', agent: a.agent })"));
        assert!(SESSION_JS.contains("session-task-chip-active"));
        assert!(SESSION_CSS.contains(".session-task-live"));
        assert!(SESSION_CSS.contains("#2ea043"));
        assert!(SESSION_CSS.contains("overflow-x: auto"));
    }

    // TC-2341 / FR-2341: sidebar task rows show the stored agent/model badge
    // (falling back to last_agent) and list spoken agents in the tooltip.
    #[test]
    fn tc_2341_sidebar_task_row_shows_agent_badge() {
        assert!(SESSION_JS.contains("sessions-row-badge"));
        assert!(SESSION_JS.contains("(c.settings && c.settings.agent) || c.last_agent"));
        assert!(SESSION_JS.contains("(c.settings && c.settings.model)"));
        assert!(SESSION_JS.contains("c.spoken_agents.join(', ')"));
        assert!(SESSION_JS.contains("agentDisplayLabel(badgeAgent)"));
        assert!(DOCS_CSS.contains(".sessions-row-badge-agent"));
        assert!(DOCS_CSS.contains(".sessions-row-badge-model"));
    }

    #[test]
    fn tc_2313_sidebar_marks_restricted_folder() {
        assert!(SESSION_JS.contains("sessions-group-restricted"));
    }

    // TC-2315 / FR-2314: a page whose folder closed falls back to the first.
    #[test]
    fn tc_2315_missing_folder_falls_back_to_first() {
        assert!(APP_JS.contains("pageWs"));
        assert!(APP_JS.contains("searchParams.delete('ws')"));
        assert!(APP_JS.contains("location.replace(url.toString())"));
    }

    // TC-1237 / FR-1237: command reply does not overwrite newer live snapshot.
    #[test]
    fn tc_1237_command_reply_does_not_overwrite_newer_snapshot() {
        assert!(SESSION_JS.contains("function command("));
        assert!(SESSION_JS.contains("snapshotSeq"));
        assert!(SESSION_JS.contains("snapshotSeq === seqAtSend"));
    }

    // TC-529: static_page_is_embedded_and_hardened
    #[tokio::test]
    async fn tc_529_static_page_is_embedded_and_hardened() {
        assert!(INDEX_HTML.contains("/assets/app.js"));
        assert!(APP_JS.contains("/api/events"));
        assert_ne!(APP_CSS.len(), 0);

        let hub = DashboardHub::new(SnapshotSource::Tui, "/workspace".to_string());
        let token = "testtoken123".to_string();
        let router = build_router(
            hub,
            token,
            Some(vec![
                "localhost:7420".to_string(),
                "127.0.0.1:7420".to_string(),
            ]),
        );

        // GET /
        let req_root = axum::http::Request::builder()
            .uri("/")
            .header("Host", "localhost:7420")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp_root = router.clone().oneshot(req_root).await.unwrap();
        assert_eq!(resp_root.status(), axum::http::StatusCode::OK);
        assert_eq!(
            resp_root
                .headers()
                .get(axum::http::header::CACHE_CONTROL)
                .unwrap(),
            "no-store"
        );
        assert_eq!(
            resp_root.headers().get("content-security-policy").unwrap(),
            // Only images may also come from blob: object URLs (chat attachments).
            "default-src 'self'; img-src 'self' blob:"
        );
        assert_eq!(
            resp_root.headers().get("referrer-policy").unwrap(),
            "no-referrer"
        );
        assert_eq!(
            resp_root.headers().get("x-content-type-options").unwrap(),
            "nosniff"
        );
        assert!(
            resp_root
                .headers()
                .get(axum::http::header::CONTENT_TYPE)
                .unwrap()
                .to_str()
                .unwrap()
                .contains("text/html")
        );
        let body_root = resp_root.into_body().collect().await.unwrap().to_bytes();
        let body_root_str = String::from_utf8_lossy(&body_root);
        assert!(body_root_str.contains("/assets/app.js"));

        // GET /assets/app.js
        let req_js = axum::http::Request::builder()
            .uri("/assets/app.js")
            .header("Host", "localhost:7420")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp_js = router.clone().oneshot(req_js).await.unwrap();
        assert_eq!(resp_js.status(), axum::http::StatusCode::OK);
        assert_eq!(
            resp_js
                .headers()
                .get(axum::http::header::CACHE_CONTROL)
                .unwrap(),
            "no-store"
        );
        assert_eq!(
            resp_js.headers().get("content-security-policy").unwrap(),
            "default-src 'self'"
        );
        let body_js = resp_js.into_body().collect().await.unwrap().to_bytes();
        let body_js_str = String::from_utf8_lossy(&body_js);
        assert!(body_js_str.contains("/api/events"));
        assert!(body_js_str.contains("/api/state"));
        assert!(body_js_str.contains("token"));

        // GET /assets/app.css
        let req_css = axum::http::Request::builder()
            .uri("/assets/app.css")
            .header("Host", "localhost:7420")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp_css = router.oneshot(req_css).await.unwrap();
        assert_eq!(resp_css.status(), axum::http::StatusCode::OK);
        assert_eq!(
            resp_css
                .headers()
                .get(axum::http::header::CACHE_CONTROL)
                .unwrap(),
            "no-store"
        );
        assert!(
            resp_css
                .headers()
                .get(axum::http::header::CONTENT_TYPE)
                .unwrap()
                .to_str()
                .unwrap()
                .contains("text/css")
        );
    }

    // TC-731 (UX-728): Memory panel markup and client API paths.
    #[test]
    fn tc_731_memory_panel_assets_present() {
        assert!(INDEX_HTML.contains("id=\"memory-toggle\""));
        assert!(INDEX_HTML.contains("id=\"memory-popover\""));
        assert!(INDEX_HTML.contains("/assets/memory.js"));
        assert!(MEMORY_JS.contains("/api/memory"));
        assert!(MEMORY_JS.contains("/api/memory/save"));
        assert!(MEMORY_JS.contains("/approve"));
        assert!(MEMORY_JS.contains("/reject"));
    }

    // TC-786 (FR-782, FR-783, UX-780, NFR-780): the session module is wired
    // into the page and carries the prompt, palette and busy-state behavior.
    #[test]
    fn tc_786_session_module_has_parity_controls() {
        assert!(INDEX_HTML.contains("id=\"session\""));
        assert!(INDEX_HTML.contains("/assets/session.js"));
        assert!(INDEX_HTML.contains("/assets/session.css"));
        // Enter sends, Shift+Enter is a newline, IME composition never sends.
        assert!(SESSION_JS.contains("e.key === 'Enter' && !e.shiftKey"));
        assert!(SESSION_JS.contains("e.isComposing"));
        // Ctrl+K and "/" in an empty prompt open the palette; Esc closes it.
        assert!(SESSION_JS.contains("e.key === 'k'"));
        assert!(SESSION_JS.contains("ui.input.value === '/'"));
        assert!(SESSION_JS.contains("e.key === 'Escape'"));
        // UX-780: composer agent picker and Cancel while busy.
        assert!(SESSION_JS.contains("session-agent-picker"));
        assert!(SESSION_JS.contains("ui.agentPicker.disabled = viewOnly"));
        assert!(SESSION_JS.contains("ui.cancel.hidden = !busy"));
        assert!(SESSION_JS.contains("/api/command"));
        assert!(SESSION_JS.contains("/api/prompt"));
        // CSP: no inline handlers or HTML injection.
        assert!(SESSION_JS.contains("content_html"));
        assert!(SESSION_JS.contains("msg-md"));
        assert!(!SESSION_JS.contains("onclick"));
        assert!(SESSION_CSS.starts_with("/* session"));
        // NFR-780: app.js only re-dispatches snapshots; session.js reuses them
        // instead of opening a second SSE stream.
        assert!(!APP_JS.contains("/assets/session.js"));
        assert!(APP_JS.contains("new CustomEvent('dmuxai:snapshot'"));
        assert!(SESSION_JS.contains("addEventListener('dmuxai:snapshot'"));
        assert!(!SESSION_JS.contains("EventSource"));
    }

    // TC-786 (NFR-780): the module and its stylesheet are served with the
    // same hardened headers as the other assets, without a token.
    #[tokio::test]
    async fn session_assets_are_served_hardened() {
        let hub = crate::web::DashboardHub::new(
            crate::web::SnapshotSource::Tui,
            "/workspace".to_string(),
        );
        let router = build_router(hub, "testtoken123".to_string(), None);
        for (uri, content_type, body) in [
            ("/assets/session.js", "text/javascript", SESSION_JS),
            ("/assets/session.css", "text/css", SESSION_CSS),
        ] {
            let req = axum::http::Request::builder()
                .uri(uri)
                .header("Host", "localhost:7420")
                .body(axum::body::Body::empty())
                .unwrap();
            let resp = router.clone().oneshot(req).await.unwrap();
            assert_eq!(resp.status(), axum::http::StatusCode::OK, "{uri}");
            let headers = resp.headers().clone();
            assert!(
                headers["content-type"]
                    .to_str()
                    .unwrap()
                    .starts_with(content_type)
            );
            assert_eq!(headers["content-security-policy"], "default-src 'self'");
            assert_eq!(headers["x-content-type-options"], "nosniff");
            let bytes = resp.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(bytes.as_ref(), body.as_bytes());
        }
    }

    // TC-2964 / FR-2964
    #[test]
    fn tc_2964_dashboard_assets_work_without_token_and_send_client_header() {
        for source in [
            APP_JS,
            WORKSPACE_JS,
            MEMORY_JS,
            DOCS_JS,
            JIRA_TODOS_JS,
            SESSION_JS,
            SKILLS_JS,
            AGENT_PROMPTS_JS,
            RUNNERS_JS,
            RUNS_JS,
            ALL_PROJECTS_JS,
            MD_VIEWER_JS,
        ] {
            assert!(
                source.contains("X-Dmuxai-Client") || source.contains("'x-dmuxai-client'"),
                "missing client header in embedded asset"
            );
        }
        assert!(!APP_JS.contains("Missing access token"));
    }

    // TC-3310 / FR-3311: dashboard Runners panel loads on demand only.
    #[test]
    fn tc_3310_runners_panel_asset() {
        for needle in [
            "/api/runners/status",
            "/api/runners/enabled",
            "refresh=1",
            "Ready",
            "Not logged in",
            "Not installed",
            "Unknown",
            "Error",
            "Disabled",
            "Checking",
            "textContent",
            "X-Dmuxai-Client",
            "apiUrl",
            "setAttribute('role', 'switch')",
        ] {
            assert!(RUNNERS_JS.contains(needle), "runners.js missing {needle:?}");
        }
        assert!(
            !RUNNERS_JS.contains("innerHTML"),
            "runners.js must not use innerHTML"
        );
        assert!(
            !RUNNERS_JS.contains("setInterval"),
            "runners.js must not poll on a timer"
        );
        // Only the api helper opens a fetch; status GETs come from the open
        // handler and the Refresh handler (one each).
        assert_eq!(RUNNERS_JS.matches("fetch(").count(), 1);
        assert_eq!(RUNNERS_JS.matches("api('GET'").count(), 2);
        for line in RUNNERS_JS.lines() {
            assert_ne!(
                line.trim_start(),
                "load();",
                "runners.js must not load status at page load"
            );
        }

        assert!(INDEX_HTML.contains("id=\"runners-toggle\""));
        assert!(INDEX_HTML.contains("id=\"runners-popover\""));
        assert!(INDEX_HTML.contains("/assets/runners.js"));

        assert!(APP_CSS.contains(".runners-popover"));
        assert!(APP_CSS.contains(".runner-row"));
        for kind in [
            "ready",
            "not-logged-in",
            "not-installed",
            "unknown",
            "error",
            "disabled",
            "checking",
        ] {
            assert!(
                APP_CSS.contains(&format!(".runner-badge-{kind}")),
                "missing .runner-badge-{kind}"
            );
        }
    }

    // TC-543: static_page_has_todo_panel (SPEC-web-dashboard UX-540)
    #[test]
    fn tc_543_static_page_has_todo_panel() {
        assert!(INDEX_HTML.contains("id=\"todos\""));
        assert!(INDEX_HTML.contains("id=\"todo-form\""));
        assert!(APP_JS.contains("/api/todos"));
        // OQ-521: serve mode is view-only; the page explains how to run to-dos.
        assert!(INDEX_HTML.contains("id=\"todo-view-only\""));
        assert!(INDEX_HTML.contains("dmuxai --web"));
        assert!(APP_JS.contains("=== 'files'"));
    }

    // TC-607: static_page_has_theme_controls (SPEC-theme-colors UX-600, FR-603)
    #[tokio::test]
    async fn tc_607_static_page_has_theme_controls() {
        let hub = DashboardHub::new(SnapshotSource::Tui, "/workspace".to_string());
        let router = build_router(hub, "testtoken123".to_string(), None);

        async fn get(router: &axum::Router, uri: &str) -> String {
            let req = axum::http::Request::builder()
                .uri(uri)
                .header("Host", "localhost:7420")
                .body(axum::body::Body::empty())
                .unwrap();
            let resp = router.clone().oneshot(req).await.unwrap();
            assert_eq!(resp.status(), axum::http::StatusCode::OK);
            let body = resp.into_body().collect().await.unwrap().to_bytes();
            String::from_utf8_lossy(&body).into_owned()
        }

        let html = get(&router, "/").await;
        let js = get(&router, "/assets/app.js").await;
        let css = get(&router, "/assets/app.css").await;

        // Header has a labeled Light/Dark/System control plus an accent picker
        // and a reset button.
        assert!(html.contains("id=\"theme-select\""));
        assert!(html.contains("for=\"theme-select\""));
        for value in ["light", "dark", "system"] {
            assert!(html.contains(&format!("value=\"{value}\"")));
        }
        assert!(html.contains("id=\"accent-picker\""));
        assert!(html.contains("type=\"color\""));
        assert!(html.contains("id=\"accent-reset\""));

        // JS applies the choice to <html data-theme=...> and persists it, and
        // "system" follows prefers-color-scheme.
        assert!(js.contains("dataset.theme"));
        // The token lives in sessionStorage only.
        assert!(js.contains("var TOKEN_KEY = 'dmuxai.token';"));
        assert!(js.contains("window.sessionStorage.getItem(key)"));
        assert!(js.contains("window.sessionStorage.setItem(key, value)"));
        assert!(js.contains("storageGet(TOKEN_KEY)"));
        // localStorage holds only the theme/accent keys, the graph view mode,
        // the Settings tab and the saved agent picks (SPEC-dashboard-settings-sidebar
        // FR-4323, FR-4326); every set/remove targets one of them.
        assert!(js.contains("'dmuxai.theme'"));
        assert!(js.contains("'dmuxai.accent'"));
        assert!(js.contains("'dmuxai.graphView'"));
        let mut local_storage_writes = 0;
        for line in js.lines() {
            let line = line.trim();
            if line.contains("window.localStorage.setItem(")
                || line.contains("window.localStorage.removeItem(")
            {
                local_storage_writes += 1;
                assert!(
                    line.contains("THEME_KEY")
                        || line.contains("ACCENT_KEY")
                        || line.contains("GRAPH_VIEW_KEY")
                        || line.contains("SETTINGS_TAB_KEY")
                        || line.contains("ASK_AGENT_KEY_PREFIX + name"),
                    "unexpected localStorage key in app.js: {line}"
                );
            }
        }
        // setItem(THEME_KEY), setItem(ACCENT_KEY) and removeItem(ACCENT_KEY) at least.
        assert!(
            local_storage_writes >= 3,
            "expected localStorage writes for theme/accent only, found {local_storage_writes}"
        );
        // Accent values are guarded to #rrggbb before they touch the DOM.
        assert!(js.contains("/^#[0-9a-fA-F]{6}$/.test(value)"));
        // CSP: styles are set via element style / setProperty, no inline handlers.
        assert!(js.contains("setProperty"));
        assert!(!html.contains("onclick="));
        assert!(!html.contains("<style"));

        // CSS defines both palettes plus the pre-init OS default (no dark flash).
        assert!(css.contains(":root:not([data-theme])"));
        assert!(css.contains("prefers-color-scheme"));
        assert!(css.contains(":root[data-theme=\"dark\"]"));
        assert!(css.contains(":root[data-theme=\"light\"]"));
        // The palettes are chosen by data-theme set from JS, never hardcoded in HTML.
        assert!(!html.contains("data-theme"));
    }

    // TC-757: tc_757_static_page_has_docs_panel (SPEC-docs-preview UX-753, INT-754)
    #[test]
    fn tc_757_static_page_has_docs_panel() {
        // index only gains the docs stylesheet, the deferred docs module and
        // the docs panel section.
        assert!(INDEX_HTML.contains(r#"<link rel="stylesheet" href="/assets/docs.css">"#));
        assert!(INDEX_HTML.contains(r#"<script src="/assets/docs.js" defer></script>"#));
        assert!(
            INDEX_HTML
                .contains(r#"<section id="docs" class="panel panel-collapsible center-view""#)
        );

        // FR-746: the HTML preview iframe is set with an empty sandbox
        // attribute (setAttribute('sandbox', '')) and never grants scripts or
        // same-origin power.
        assert!(DOCS_JS.contains("setAttribute('sandbox', '')"));
        assert!(!DOCS_JS.contains("allow-same-origin"));
        assert!(!DOCS_JS.contains("allow-scripts"));

        // FR-743 render endpoints (GET by path and POST live-preview), the
        // 409 conflict path, and the concurrency base hash all appear.
        assert!(DOCS_JS.contains("/api/docs/render"));
        assert!(DOCS_JS.contains("409"));
        assert!(DOCS_JS.contains("base_sha256"));

        // Review round: the change log's output_tail is a JSON array of
        // lines and must be joined with real newlines before rendering.
        assert!(DOCS_JS.contains("Array.isArray(turn.output_tail)"));
        assert!(DOCS_JS.contains(".join('\\n')"));
        // The sanitized markdown must keep its .md-body wrapper so the
        // GitHub-like typography and hl-* rules in docs.css stay in effect
        // (finding 1), and only .md-body links are routed (finding 2, so
        // /docs/view and /docs/download anchors keep working).
        assert!(DOCS_JS.contains("body.className = 'md-body';"));
        assert!(DOCS_JS.contains("sanitizeInto(body, html);"));
        assert!(DOCS_JS.contains("a.closest('.md-body')"));
        // Ticket URLs carry only expiring /docs/view or /docs/download
        // capabilities; the dashboard token must never be woven into them.
        for line in DOCS_JS.lines() {
            if line.contains("/docs/view") || line.contains("/docs/download") {
                assert!(
                    !line.contains("token"),
                    "docs.js must not put the token into a ticket URL: {line}"
                );
            }
        }
    }

    // TC-759: tc_759_docs_module_exposes_api (SPEC-docs-preview INT-754)
    #[test]
    fn tc_759_docs_module_exposes_api() {
        assert!(DOCS_JS.contains("window.DmuxDocs = {"));
        for member in [
            "open: open",
            "close: close",
            "linkify: linkify",
            "changes: changes",
        ] {
            assert!(DOCS_JS.contains(member), "missing DmuxDocs member {member}");
        }
        assert!(DOCS_JS.contains("function sanitizeInto("));
        let inner_html_assigns = DOCS_JS.matches(".innerHTML =").count();
        assert_eq!(
            inner_html_assigns, 1,
            "server HTML must use a single innerHTML assignment inside sanitizeInto"
        );
    }

    // TC-840: todo_sidebar_assets (SPEC-todo-sidebar FR-840..FR-842, UX-840)
    #[test]
    fn tc_840_todo_sidebar_assets() {
        // Header Workspace button with badge, wired to the shared sidebar.
        assert!(INDEX_HTML.contains(r#"id="workspace-toggle""#));
        assert!(INDEX_HTML.contains(r#"id="todos-count""#));
        // UX-840: the count is part of the button's accessible name.
        assert!(INDEX_HTML.contains(r#"aria-label="Workspace, 0 open to-dos""#));
        assert!(APP_JS.contains("'Workspace, ' + open + ' open to-dos'"));
        let toggle_start = INDEX_HTML.find(r#"id="workspace-toggle""#).unwrap();
        let toggle_tag = &INDEX_HTML[INDEX_HTML[..toggle_start].rfind('<').unwrap()..];
        let toggle_tag = &toggle_tag[..toggle_tag.find('>').unwrap()];
        assert!(toggle_tag.contains(r#"aria-controls="sidebar""#));
        assert!(toggle_tag.contains(r#"aria-expanded="false""#));
        // The whole to-do UI lives inside the To-dos tab panel of the sidebar.
        assert!(INDEX_HTML.contains(r#"id="tab-todos""#));
        let panel = INDEX_HTML
            .find(r#"id="tab-panel-todos""#)
            .expect("to-dos tab panel");
        let sidebar = INDEX_HTML.find(r#"<aside id="sidebar""#).unwrap();
        let sidebar_end = INDEX_HTML[sidebar..].find("</aside>").unwrap() + sidebar;
        assert!(panel > sidebar && panel < sidebar_end);
        for id in [
            "todo-form",
            "todo-title",
            "todo-jira",
            "import-panel",
            "todo-list",
            "todo-filter-state",
            "todo-search",
            "todo-view-only",
        ] {
            let at = INDEX_HTML
                .find(&format!(r#"id="{id}""#))
                .unwrap_or_else(|| panic!("missing #{id}"));
            assert!(
                at > panel && at < sidebar_end,
                "#{id} must be in the to-dos panel"
            );
        }
        assert!(!INDEX_HTML.contains(r#"<section id="todos""#));
        // State filter and search.
        assert!(INDEX_HTML.contains(r#"<option value="done">"#));
        assert!(INDEX_HTML.contains(r#"<option value="all">"#));
        assert!(APP_JS.contains("function todoMatchesFilter("));
        assert!(APP_JS.contains("function updateTodoCount("));
        assert!(APP_JS.contains("bindTodoFilter();"));
        // Tabs and Esc handling in the shared sidebar shell.
        assert!(DOCS_JS.contains("function setActiveTab("));
        assert!(DOCS_JS.contains("function toggleSidebarTab("));
        assert!(DOCS_JS.contains("dmuxai.sidebar.tab."));
        assert!(DOCS_JS.contains("function escapeClosesSidebar("));
        assert!(DOCS_JS.contains("tag === 'TEXTAREA'"));
        assert!(DOCS_JS.contains(r#"[aria-modal="true"]"#));
        // Hidden tab panels really hide (the panel class sets display: flex).
        assert!(DOCS_CSS.contains(".sidebar-tab-panel[hidden]"));
        assert!(DOCS_CSS.contains(".todos-count"));
    }

    // TC-833: tc_833_docs_tree_sidebar_assets (SPEC-docs-tree FR-832, FR-833, UX-830)
    #[test]
    fn tc_833_docs_tree_sidebar_assets() {
        // 1. index.html contains sidebar container, toggle button, role="tree", tabs
        assert!(INDEX_HTML.contains(r#"<aside id="sidebar" class="sidebar""#));
        assert!(INDEX_HTML.contains(r#"aria-controls="sidebar""#));
        assert!(INDEX_HTML.contains("Files"));
        assert!(INDEX_HTML.contains(r#"role="tree""#));
        assert!(INDEX_HTML.contains("tab-files"));

        // 2. docs.js contains lazy-expand fetch of /api/docs/tree, role="treeitem",
        // aria-expanded, localStorage persistence, keyboard handlers, and ticketUrl
        assert!(DOCS_JS.contains("/api/docs/tree"));
        assert!(DOCS_JS.contains("setAttribute('role', 'treeitem')"));
        assert!(DOCS_JS.contains("setAttribute('aria-expanded'"));
        assert!(DOCS_JS.contains("localStorage.getItem('dmuxai.sidebar."));
        assert!(DOCS_JS.contains("key === 'ArrowDown'"));
        assert!(DOCS_JS.contains("key === 'ArrowUp'"));
        assert!(DOCS_JS.contains("key === 'ArrowLeft'"));
        assert!(DOCS_JS.contains("key === 'ArrowRight'"));
        assert!(DOCS_JS.contains("key === 'Enter'"));
        assert!(DOCS_JS.contains("function ticketUrl("));
        // Review fixes: changes panel always refreshes, nested focus restore
        // never steals focus, filter reports truncation, failed loads retry.
        assert!(DOCS_JS.contains("pendingFocusPath"));
        assert!(DOCS_JS.contains("mayRestore"));
        assert!(DOCS_JS.contains("file list truncated"));
        assert!(DOCS_JS.contains("documents unavailable: "));
        assert!(DOCS_JS.contains("group._failed"));

        // 3. docs.css contains sidebar container and narrow-width drawer media query
        assert!(DOCS_CSS.contains(".sidebar"));
        assert!(DOCS_CSS.contains("@media (max-width: 900px)"));
    }

    // TC-608: theme_palettes_meet_wcag_contrast (SPEC-theme-colors NFR-600)
    #[test]
    fn tc_608_theme_palettes_meet_wcag_contrast() {
        type Rgb = [u8; 3];

        fn palette_vars(css: &str, theme: &str) -> Vec<(String, Rgb)> {
            // The dark palette also applies to :root:not([data-theme]) (pre-init
            // OS default), so accept selector lists before the brace.
            let marker = format!(":root[data-theme=\"{theme}\"]");
            let start = css.find(&marker).unwrap_or_else(|| {
                panic!("missing :root[data-theme=\"{theme}\"] palette in APP_CSS")
            });
            let open = css[start + marker.len()..]
                .find('{')
                .expect("palette block is missing {{")
                + start
                + marker.len();
            let body = &css[open + 1..];
            let end = body.find('}').expect("palette block is not closed");

            let mut vars = Vec::new();
            for line in body[..end].lines() {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                if !line.starts_with("--") {
                    // Plain declarations such as `color-scheme: dark;` are allowed.
                    continue;
                }
                // Palette variables must be #rrggbb; anything else fails the test
                // instead of being silently skipped by the parser.
                let (name, value) = line
                    .split_once(':')
                    .unwrap_or_else(|| panic!("palette variable has no value: {line:?}"));
                let hex = value.trim().trim_end_matches(';').trim();
                let hex = hex
                    .strip_prefix('#')
                    .unwrap_or_else(|| panic!("palette values must be #rrggbb hex, got {line:?}"));
                assert!(
                    hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()),
                    "palette values must be #rrggbb hex, got {line:?}"
                );
                vars.push((
                    name.trim_start_matches("--").trim().to_string(),
                    [
                        u8::from_str_radix(&hex[0..2], 16).unwrap(),
                        u8::from_str_radix(&hex[2..4], 16).unwrap(),
                        u8::from_str_radix(&hex[4..6], 16).unwrap(),
                    ],
                ));
            }
            vars
        }

        fn var_value(vars: &[(String, Rgb)], name: &str) -> Rgb {
            vars.iter()
                .find(|(n, _)| n == name)
                .unwrap_or_else(|| panic!("missing --{name} in palette"))
                .1
        }

        // WCAG 2.1 relative luminance and contrast ratio.
        fn linear(c: u8) -> f64 {
            let c = f64::from(c) / 255.0;
            if c <= 0.03928 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }

        fn luminance(rgb: Rgb) -> f64 {
            0.2126 * linear(rgb[0]) + 0.7152 * linear(rgb[1]) + 0.0722 * linear(rgb[2])
        }

        fn contrast(a: Rgb, b: Rgb) -> f64 {
            let (lo, hi) = (luminance(a), luminance(b));
            let (lo, hi) = if lo > hi { (hi, lo) } else { (lo, hi) };
            (hi + 0.05) / (lo + 0.05)
        }

        let statuses = [
            "pending",
            "ready",
            "running",
            "waiting_gate",
            "completed",
            "failed",
            "skipped",
        ];

        for theme in ["dark", "light"] {
            let vars = palette_vars(APP_CSS, theme);

            // NFR-600: body text and muted text on the background >= 4.5:1.
            let bg = var_value(&vars, "bg");
            assert!(
                contrast(var_value(&vars, "text"), bg) >= 4.5,
                "{theme}: --text/--bg below 4.5"
            );
            assert!(
                contrast(var_value(&vars, "muted"), bg) >= 4.5,
                "{theme}: --muted/--bg below 4.5"
            );

            // NFR-600: badge text on its badge background >= 3:1.
            for status in statuses {
                let text = var_value(&vars, &format!("badge-{status}-text"));
                let badge_bg = var_value(&vars, &format!("badge-{status}-bg"));
                assert!(
                    contrast(text, badge_bg) >= 3.0,
                    "{theme}: badge-{status} text below 3.0"
                );
            }

            // SPEC-graph-swimlane UX-880: pending card borders and dashed
            // arrows >= 3:1, and graph text >= 4.5:1, on the canvas, the card
            // fill and the lane label background.
            for surface in ["graph-canvas", "graph-node-fill", "bg-chip"] {
                let bg = var_value(&vars, surface);
                assert!(
                    contrast(var_value(&vars, "graph-pending"), bg) >= 3.0,
                    "{theme}: --graph-pending/--{surface} below 3.0"
                );
                for text in ["text", "muted", "faint"] {
                    assert!(
                        contrast(var_value(&vars, text), bg) >= 4.5,
                        "{theme}: --{text}/--{surface} below 4.5"
                    );
                }
            }

            // NFR-600: button text on the button background >= 3:1.
            let btn_bg = var_value(&vars, "btn-bg");
            assert!(contrast(var_value(&vars, "btn-text"), btn_bg) >= 3.0);
            assert!(contrast(var_value(&vars, "btn-primary-text"), btn_bg) >= 3.0);

            // NFR-600 / FR-4107: accent text, danger/error text, and failed
            // badges meet WCAG AA 4.5:1 against their surfaces in both themes.
            for surface in ["bg", "bg-panel", "bg-chip"] {
                let surface_bg = var_value(&vars, surface);
                for fg in ["accent", "err", "error-text", "danger-text"] {
                    assert!(
                        contrast(var_value(&vars, fg), surface_bg) >= 4.5,
                        "{theme}: --{fg}/--{surface} below 4.5"
                    );
                }
            }
            assert!(
                contrast(
                    var_value(&vars, "badge-failed-text"),
                    var_value(&vars, "badge-failed-bg")
                ) >= 4.5,
                "{theme}: --badge-failed-text/--badge-failed-bg below 4.5"
            );

            // NFR-600: text on the accent is black or white, whichever gives
            // the higher WCAG contrast.
            let accent = var_value(&vars, "accent");
            let on_accent = var_value(&vars, "on-accent");
            assert!(on_accent == [0, 0, 0] || on_accent == [255, 255, 255]);
            let best = contrast([0, 0, 0], accent).max(contrast([255, 255, 255], accent));
            assert!(
                (contrast(on_accent, accent) - best).abs() < 1e-9,
                "{theme}: --on-accent is not the higher-contrast choice on --accent"
            );

            // UX-561: Jira chip text on its chip background >= 4.5:1 and the
            // key link on the strip background >= 4.5:1 (both palettes).
            for chip in ["todo", "progress", "done"] {
                let chip_text = var_value(&vars, &format!("jira-chip-{chip}-text"));
                let chip_bg = var_value(&vars, &format!("jira-chip-{chip}-bg"));
                assert!(
                    contrast(chip_text, chip_bg) >= 4.5,
                    "{theme}: jira chip {chip} text below 4.5"
                );
            }
            let strip_bg = var_value(&vars, "jira-strip-bg");
            assert!(
                contrast(var_value(&vars, "jira-key"), strip_bg) >= 4.5,
                "{theme}: --jira-key on --jira-strip-bg below 4.5"
            );
        }

        // NFR-600: the JS on-accent algorithm must compare both black and white
        // contrast ratios, not hardcode one of them (structural check).
        assert!(APP_JS.contains("var onBlack"));
        assert!(APP_JS.contains("var onWhite"));
        assert!(APP_JS.contains("onBlack >= onWhite ? '#000000' : '#ffffff'"));
        // Relative luminance must weight the sRGB channels, not assume gray.
        assert!(APP_JS.contains("0.2126"));
        assert!(APP_JS.contains("0.7152"));
        assert!(APP_JS.contains("0.0722"));

        // Table-driven mirror of app.js onAccentFor/relativeLuminance/contrastRatio:
        // keep the two implementations in sync (update app.js and this table
        // together) so a future JS change cannot silently regress NFR-600.
        fn js_linear(c: f64) -> f64 {
            if c <= 0.03928 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }

        fn js_relative_luminance(hex: &str) -> f64 {
            let channel = |lo: usize| -> f64 {
                js_linear(u8::from_str_radix(&hex[1 + lo..3 + lo], 16).unwrap() as f64 / 255.0)
            };
            0.2126 * channel(0) + 0.7152 * channel(2) + 0.0722 * channel(4)
        }

        fn js_on_accent(hex: &str) -> &'static str {
            let l = js_relative_luminance(hex);
            let on_black = (l + 0.05) / 0.05;
            let on_white = 1.05 / (l + 0.05);
            if on_black >= on_white {
                "#000000"
            } else {
                "#ffffff"
            }
        }

        // Hand-verified expected choices: dark accents get white text, light
        // accents black; one row sits near the black/white flip point.
        let accents = [
            ("#0b57d0", "#ffffff"),
            ("#0a3d91", "#ffffff"),
            ("#4aa8ff", "#000000"),
            ("#ff8800", "#000000"),
            ("#808080", "#000000"),
            ("#757575", "#ffffff"),
            ("#000000", "#ffffff"),
            ("#ffffff", "#000000"),
        ];
        for (accent_hex, expected) in accents {
            assert_eq!(js_on_accent(accent_hex), expected, "accent {accent_hex}");
            // The chosen text color is exactly the higher-contrast side.
            let l = js_relative_luminance(accent_hex);
            let best = ((l + 0.05) / 0.05).max(1.05 / (l + 0.05));
            let chosen_black = expected == "#000000";
            let chosen_ratio = if chosen_black {
                (l + 0.05) / 0.05
            } else {
                1.05 / (l + 0.05)
            };
            assert!((chosen_ratio - best).abs() < 1e-9, "accent {accent_hex}");
            // Any accent keeps text readable: the better side is always >= ~4.58:1.
            assert!(best >= 4.5, "accent {accent_hex}");
        }
    }

    // TC-572: static_page_has_todo_links (SPEC-web-dashboard UX-561)
    #[test]
    fn tc_572_static_page_has_todo_links() {
        assert!(INDEX_HTML.contains("id=\"todos\""));
        assert!(INDEX_HTML.contains("id=\"todo-list\""));
        // UX-561: form has the Jira ticket field and preview element.
        assert!(INDEX_HTML.contains("id=\"todo-jira\""));
        assert!(INDEX_HTML.contains("id=\"todo-jira-preview\""));
        // JS builds the strip with the key link (noopener + http/https check).
        assert!(APP_JS.contains("'todo-jira-strip'"));
        assert!(APP_JS.contains("noopener noreferrer"));
        assert!(APP_JS.contains("'^https?:\\\\/\\\\/.+'i") || APP_JS.contains("https?:"));
        // Status chip category classes (todo/progress/done/neutral).
        assert!(APP_JS.contains("todo-jira-chip-todo"));
        assert!(APP_JS.contains("todo-jira-chip-progress"));
        assert!(APP_JS.contains("todo-jira-chip-done"));
        assert!(APP_JS.contains("todo-jira-chip-neutral"));
        // Assignee or Unassigned, imported/manual tag, dashed + Jira affordance.
        assert!(APP_JS.contains("'Unassigned'"));
        assert!(APP_JS.contains("'imported'"));
        assert!(APP_JS.contains("manual"));
        assert!(APP_JS.contains("'+ Jira'"));
        assert!(APP_CSS.contains("todo-jira-strip"));
        assert!(APP_CSS.contains(".todo-jira-chip-todo"));
        // The collapsed "+ Jira" form must stay hidden (display rule must not
        // override the `hidden` attribute).
        assert!(APP_CSS.contains(".todo-jira-form[hidden]"));
    }

    // TC-568: static_page_has_import_panel (SPEC-web-dashboard UX-560)
    #[test]
    fn tc_568_static_page_has_import_panel() {
        assert!(INDEX_HTML.contains("id=\"import-form\""));
        assert!(APP_JS.contains("/api/import"));
        assert!(APP_JS.contains("/api/mcp/servers"));
    }

    // TC-704 / UX-702..UX-703, NFR-700 (drawing per SPEC-graph-swimlane): the
    // embedded page builds the inline SVG timeline (g.node[data-id] cards,
    // path.edge lines, state- classes), a
    // percentage progress bar with a timing-guarded ETA, a persisted List/Graph
    // toggle, a running pulse with a reduced-motion override, and no external
    // resources.
    #[test]
    fn tc_704_graph_view_svg_structure() {
        // The renderer creates SVG nodes in the SVG namespace.
        assert!(APP_JS.contains("document.createElementNS(SVG_NS"));
        assert!(APP_JS.contains("var SVG_NS = 'http://www.w3.org/2000/svg';"));
        // Cards: g.node[data-id] with state- classes, focusable and labelled.
        assert!(APP_JS.contains("svgEl('g')"));
        assert!(APP_JS.contains("'node card state-'"));
        assert!(APP_JS.contains("svgEl('circle')"));
        assert!(APP_JS.contains("setAttribute('data-id'"));
        assert!(APP_JS.contains("setAttribute('role', 'button')"));
        assert!(APP_JS.contains("setAttribute('aria-label'"));
        assert!(APP_JS.contains("svgEl('title')"));
        assert!(APP_JS.contains("function nodeTitleText"));
        assert!(APP_JS.contains("svgEl('path')"));
        // Edges: path.edge lines colored by the source state.
        assert!(APP_JS.contains("'edge edge-'"));
        // Toggle default and persistence.
        assert!(APP_JS.contains("var GRAPH_VIEW_KEY = 'dmuxai.graphView';"));
        assert!(APP_JS.contains("window.localStorage.setItem(GRAPH_VIEW_KEY"));
        assert!(APP_JS.contains("layers > 1 ? 'graph' : 'list'"));
        // Progress bar percentage plus a timing-guarded ETA.
        assert!(APP_JS.contains("$('graph-percent')"));
        assert!(APP_JS.contains("Math.round((completed / total) * 100) + '%'"));
        assert!(APP_JS.contains("estimateEtaMs"));
        assert!(APP_JS.contains("finished_at_ms"));
        assert!(APP_JS.contains("$('graph-eta')"));
        // Pan/zoom and the details panel.
        assert!(APP_JS.contains("GRAPH_MIN_SCALE"));
        assert!(APP_JS.contains("GRAPH_MAX_SCALE"));
        assert!(APP_JS.contains("onGraphWheel"));
        assert!(APP_JS.contains("selectGraphNode"));
        assert!(APP_JS.contains("closeGraphDetail"));
        assert!(APP_JS.contains("'Escape'"));

        // The HTML carries the containers the renderer fills.
        assert!(INDEX_HTML.contains("id=\"graph-canvas\""));
        assert!(INDEX_HTML.contains("id=\"graph-view-toggle\""));
        assert!(INDEX_HTML.contains("id=\"view-list\""));
        assert!(INDEX_HTML.contains("id=\"view-graph\""));
        assert!(INDEX_HTML.contains("id=\"graph-detail\""));
        assert!(INDEX_HTML.contains("id=\"graph-fit\""));
        assert!(INDEX_HTML.contains("class=\"graph-legend\""));

        // CSS: state classes, edge colors, pulse keyframes, reduced-motion.
        assert!(APP_CSS.contains(".graph-svg .node.state-completed .card-box"));
        assert!(APP_CSS.contains(".graph-svg .node.state-running .card-box"));
        assert!(APP_CSS.contains("@keyframes dmuxai-node-pulse"));
        assert!(APP_CSS.contains("@media (prefers-reduced-motion: reduce)"));
        assert!(APP_CSS.contains(".graph-svg .edge-completed"));
        assert!(APP_CSS.contains(".graph-svg .edge-failed"));
        assert!(APP_CSS.contains("var(--ok)"));
        assert!(APP_CSS.contains("var(--accent)"));
        assert!(APP_CSS.contains("var(--err)"));

        // CSP-safe: no inline handlers and no <style> blocks in the page.
        assert!(!INDEX_HTML.contains("onclick="));
        assert!(!INDEX_HTML.contains("<style"));

        // No external resource URLs (CDN scripts/styles/fonts/images).
        for asset in [INDEX_HTML, APP_JS, APP_CSS] {
            for needle in [
                "src=\"http",
                "src='http",
                "href=\"http",
                "href='http",
                "@import",
                "url(http",
            ] {
                assert!(
                    !asset.contains(needle),
                    "unexpected external resource reference {needle:?}"
                );
            }
        }
        // app.js only mentions http:// once: the inert SVG namespace.
        assert_eq!(
            APP_JS.matches("http://").count(),
            1,
            "unexpected http:// URLs in app.js"
        );
    }

    // UX-702/UX-703: bar segment order, card state words, auto-fit, and the
    // canvas bounds of the swimlane view.
    #[test]
    fn graph_view_progress_labels_fit_and_routing() {
        // Progress bar order: completed, running, failed, then pending last.
        assert!(APP_JS.contains(
            "'completed', 'running', 'failed', 'pending', 'ready', 'waiting_gate', 'skipped'"
        ));

        // Short runner names in the detail panel, full names on lanes, and
        // state words on the card chips.
        assert!(APP_JS.contains("function runnerShortName"));
        assert!(APP_JS.contains("replace(/^opencode-/i, '')"));
        assert!(APP_JS.contains("=== 'agy'"));
        assert!(APP_JS.contains("function runnerLaneName"));
        assert!(APP_JS.contains("STATION_STATE_WORDS"));
        assert!(APP_JS.contains("completed: 'done'"));
        assert!(APP_JS.contains("waiting_gate: 'waiting'"));
        assert!(APP_JS.contains("stationStateWord"));

        // Auto-fit on first render; user pan/zoom preserved; live rebuilds.
        assert!(APP_JS.contains("function autoFitGraph"));
        assert!(APP_JS.contains("function graphGeometryKey"));
        assert!(APP_JS.contains("function syncGraphCanvas"));
        assert!(APP_JS.contains("function updateRunningGraphCards"));
        assert!(APP_JS.contains("function tickDashboard"));
        assert!(APP_JS.contains("function graphCanvasHeight"));
        assert!(APP_JS.contains("graphUserInteracted"));

        // Canvas bounds.
        assert!(APP_CSS.contains("min-height: 180px;"));
        assert!(APP_CSS.contains("max-height: 70vh;"));
    }

    // TC-880 (SPEC-graph-swimlane FR-880, FR-881, FR-883, FR-885): the
    // swimlane renderer pieces exist, the subway station code is gone, and the
    // detail panel is an overlay drawer.
    #[test]
    fn tc_880_graph_swimlane_assets() {
        for needle in [
            "function buildSwimlaneGeometry",
            "function graphEstimate",
            "function graphTickStep",
            "function graphArrowPath",
            "function graphFreeColumn",
            "function graphCard(",
            "function graphServerNow",
            "LANE_LABEL_W = 170",
            "LANE_ROW_H = 104",
            "CARD_H = 56",
            "SUBROW_GAP = 24",
            "ARROW_MIN_GAP = 24",
            "GRAPH_TEXT_FLOOR = 11",
            "'lane lane-c'",
            "'card-tail'",
            "'now-line'",
            "'graph-future'",
            "est. start +",
            "window.dmuxaiGraph",
        ] {
            assert!(APP_JS.contains(needle), "app.js is missing {needle:?}");
        }
        for gone in [
            "function graphStation",
            "function longEdgePath",
            "station-spinner",
        ] {
            assert!(
                !APP_JS.contains(gone),
                "subway code left in app.js: {gone:?}"
            );
        }
        assert!(!APP_CSS.contains(".station"), "subway CSS left in app.css");
        // FR-885: overlay drawer, not a flex sibling that squeezes the canvas.
        let detail = APP_CSS
            .find("\n.graph-detail {")
            .expect("graph-detail rule");
        let rule = &APP_CSS[detail..detail + 400];
        assert!(rule.contains("position: absolute;"));
        assert!(rule.contains("right: 0;"));
        // Running tail, pulsing dot and its reduced-motion override.
        assert!(APP_CSS.contains(".graph-svg .stripe"));
        assert!(APP_CSS.contains(".graph-svg .run-dot"));
        assert!(APP_CSS.contains(".reduced-motion .graph-svg .run-dot"));
        // UX-880: dedicated pending color in both palettes.
        assert!(APP_CSS.matches("--graph-pending:").count() >= 3);
    }

    #[test]
    // TC-823 / FR-823, UX-821, NFR-820: dashboard_has_run_status_indicators
    fn tc_823_dashboard_has_run_status_indicators() {
        assert!(INDEX_HTML.contains("id=\"run-status\""));
        assert!(INDEX_HTML.contains("role=\"status\""));
        assert!(INDEX_HTML.contains("id=\"favicon\""));
        assert!(APP_CSS.contains(".run-status"));
        assert!(APP_CSS.contains(".spinner"));
        assert!(APP_CSS.contains("@media (prefers-reduced-motion: reduce)"));
        assert!(APP_CSS.contains(".graph-svg .run-dot"));
        assert!(APP_CSS.contains(".chip-failed"));
        assert!(APP_CSS.contains(".chip-cancelled"));
        // The reduced-motion block must come after the base spinner rules so
        // it wins the cascade, and it must stop the graph spinner.
        let base_spinner = APP_CSS
            .find(".graph-svg .run-dot {")
            .expect("base run-dot rule");
        let rm_block = APP_CSS
            .rfind("@media (prefers-reduced-motion: reduce) {")
            .expect("reduced-motion block");
        assert!(
            rm_block > base_spinner,
            "reduced-motion block must follow spinner rules"
        );
        let rm_tail = &APP_CSS[rm_block..];
        let rm_spinner = rm_tail
            .find(".graph-svg .run-dot {")
            .expect("reduced-motion overrides run-dot");
        assert!(
            rm_tail[rm_spinner..]
                .trim_start_matches(".graph-svg .run-dot {")
                .trim_start()
                .starts_with("animation: none")
        );
        assert!(APP_CSS.contains(".reduced-motion .graph-svg .run-dot"));
        assert!(APP_JS.contains("classList.toggle('reduced-motion'"));
        // Pill and chip elapsed use the same clock-skew correction as nodes.
        assert!(APP_JS.contains("function runElapsedMs"));
        assert!(!APP_JS.contains("now - a.run.started_at_ms"));
        assert!(APP_JS.contains("function tickDashboard"));
        assert!(APP_JS.contains("run-dot"));
        assert!(APP_JS.contains("updateFavicon"));
        assert!(APP_JS.contains("baseDocumentTitle"));
        assert!(APP_JS.contains("window.addEventListener('focus'"));
        assert!(APP_JS.contains("started_at_ms"));
        assert!(APP_JS.contains("document.title"));
        assert!(APP_JS.contains("running"));
        assert!(APP_JS.contains("done"));
        assert!(APP_JS.contains("failed"));
        assert!(APP_JS.contains("cancelled"));
    }

    #[test]
    // TC-983 / FR-981: dashboard_shows_agent_activity_detail
    fn tc_983_dashboard_shows_agent_activity_detail() {
        let key_at = APP_JS
            .find("function computeAgentsKey")
            .expect("computeAgentsKey");
        let render_at = APP_JS.find("function renderAgents").expect("renderAgents");
        let status_at = APP_JS
            .find("function updateRunStatus")
            .expect("updateRunStatus");
        let tab_at = APP_JS
            .find("function updateTabTitle")
            .expect("updateTabTitle");
        assert!(key_at < render_at && render_at < status_at && status_at < tab_at);

        let key_body = &APP_JS[key_at..render_at];
        assert!(
            key_body.contains("a.activity"),
            "computeAgentsKey must include a.activity"
        );

        let chip_body = &APP_JS[render_at..status_at];
        assert!(
            chip_body.contains("agent.activity"),
            "agent chip must render agent.activity"
        );

        let pill_body = &APP_JS[status_at..tab_at];
        assert!(
            pill_body.contains("agent.activity"),
            "run-status pill must render agent.activity"
        );
        assert!(pill_body.contains("run-status-activity"));
        assert!(pill_body.contains("textContent"));
        assert!(!pill_body.contains("innerHTML"));
        assert!(APP_CSS.contains(".run-status-activity"));
    }

    // TC-1653 / FR-1653: header shows Waiting for approval with theme-safe styles.
    #[test]
    fn tc_1653_waiting_for_approval_status_assets() {
        assert!(APP_CSS.contains(".run-status-awaiting-approval"));
        assert!(APP_CSS.contains("--badge-waiting_gate-text"));
        assert!(APP_JS.contains("turn.state === 'awaiting_approval'"));
        assert!(APP_JS.contains("Waiting for approval"));
        assert!(SESSION_JS.contains("awaiting_approval"));
    }

    // TC-850: prompt_centering_assets (SPEC-centered-prompt FR-850, UX-850)
    #[test]
    fn tc_850_prompt_centering_assets() {
        // Dock custom properties default to 0px. Above 900px an open sidebar
        // reserves its width. The default width is still 320px (FR-851); the
        // dock follows --left/right-sidebar-width so a resize stays centered.
        assert!(DOCS_CSS.contains("--left-dock: 0px;"));
        assert!(DOCS_CSS.contains("--right-dock: 0px;"));
        assert!(DOCS_CSS.contains("--left-sidebar-width: 320px;"));
        assert!(DOCS_CSS.contains("--right-sidebar-width: 320px;"));
        assert!(DOCS_CSS.contains("@media (min-width: 901px)"));
        assert!(DOCS_CSS.contains("body.left-sidebar-open"));
        assert!(DOCS_CSS.contains("--left-dock: var(--left-sidebar-width);"));
        assert!(DOCS_CSS.contains("body.sidebar-open"));
        assert!(DOCS_CSS.contains("--right-dock: var(--right-sidebar-width);"));

        // Dock space is reserved on body and main stays centered via margin-inline: auto.
        assert!(DOCS_CSS.contains("padding-left: var(--left-dock);"));
        assert!(DOCS_CSS.contains("padding-right: var(--right-dock);"));
        assert!(DOCS_CSS.contains("margin-inline: auto;"));
        // SPEC-dashboard-fullwidth FR-1200 replaced the 880px column.
        assert!(!APP_CSS.contains("max-width: 880px;"));

        // The old per-state margin rule is gone.
        assert!(!DOCS_CSS.contains("margin-right: 320px"));
        assert!(!APP_CSS.contains("margin-right: 320px"));

        // Transition and reduced-motion override (media query + .reduced-motion class).
        assert!(DOCS_CSS.contains("transition: padding 0.2s ease-in-out;"));
        assert!(DOCS_CSS.contains("@media (prefers-reduced-motion: reduce)"));
        assert!(DOCS_CSS.contains(".reduced-motion body"));
        assert!(DOCS_CSS.contains("transition: none;"));
    }

    // TC-862: session_sidebar_assets (SPEC-session-sidebar FR-861, FR-862, FR-863, UX-860)
    #[test]
    fn tc_862_session_sidebar_assets() {
        assert!(INDEX_HTML.contains("id=\"sessions-toggle\""));
        assert!(INDEX_HTML.contains("aria-controls=\"sessions-sidebar\""));
        assert!(INDEX_HTML.contains("id=\"sessions-sidebar\""));
        assert!(INDEX_HTML.contains("aria-label=\"Navigation\""));
        assert!(INDEX_HTML.contains("data-parity=\"conversations\""));
        assert!(INDEX_HTML.contains("id=\"sessions-new\""));
        assert!(INDEX_HTML.contains("id=\"sessions-filter\""));
        assert!(INDEX_HTML.contains("id=\"sessions-list\""));

        // The sidebar toggle sits in the top bar before Workspace (FR-4320).
        let sessions = INDEX_HTML.find("id=\"sessions-toggle\"").unwrap();
        let workspace = INDEX_HTML.find("id=\"workspace-toggle\"").unwrap();
        let top = INDEX_HTML.find("<nav class=\"top-views\"").unwrap();
        assert!(top < sessions && sessions < workspace);

        // Old in-panel aside.session-conversations is removed.
        assert!(!SESSION_JS.contains("session-conversations"));
        assert!(!SESSION_CSS.contains(".session-conversations"));
        assert!(!SESSION_CSS.contains("minmax(0, 1fr) 240px"));

        // Sidebar wiring, persistence, and reduced-motion spinner.
        // FR-4583: the pin prefix replaced the old sessions-open key.
        assert!(SESSION_JS.contains("dmuxai.sessions.pin."));
        assert!(!SESSION_JS.contains("dmuxai.sessions.open."));
        assert!(SESSION_JS.contains("left-sidebar-open"));
        assert!(SESSION_JS.contains("aria-current"));
        assert!(SESSION_JS.contains("load_conversation"));
        assert!(SESSION_JS.contains("new_conversation"));
        assert!(SESSION_JS.contains("spinner"));
        assert!(DOCS_CSS.contains(".sessions-sidebar"));
        assert!(APP_CSS.contains(".spinner"));
        assert!(APP_CSS.contains("@media (prefers-reduced-motion: reduce)"));
    }

    // TC-872: workspace_dir_assets (SPEC-workspace-dir FR-871, FR-872)
    #[tokio::test]
    async fn tc_872_workspace_dir_assets() {
        assert!(INDEX_HTML.contains("id=\"workspace-button\""));
        assert!(INDEX_HTML.contains("aria-haspopup=\"dialog\""));
        assert!(INDEX_HTML.contains("title=\"\""));
        assert!(INDEX_HTML.contains("id=\"workspace-dialog\""));
        assert!(INDEX_HTML.contains("role=\"dialog\""));
        assert!(INDEX_HTML.contains("aria-modal=\"true\""));
        assert!(INDEX_HTML.contains("id=\"workspace-path\""));
        assert!(INDEX_HTML.contains("id=\"workspace-reason\""));
        assert!(INDEX_HTML.contains("id=\"workspace-recent\""));
        assert!(INDEX_HTML.contains("id=\"workspace-browser\""));
        assert!(INDEX_HTML.contains("id=\"workspace-switch\""));
        assert!(INDEX_HTML.contains("id=\"workspace-open\""));
        assert!(WORKSPACE_JS.contains("/api/workspace/open"));
        assert!(INDEX_HTML.contains("/assets/workspace.js"));

        assert!(WORKSPACE_JS.contains("function middleEllipsis"));
        assert!(WORKSPACE_JS.contains("function abbreviateHome"));
        assert!(WORKSPACE_JS.contains("/api/workspace/dirs"));
        assert!(WORKSPACE_JS.contains("/api/workspace/validate"));
        assert!(WORKSPACE_JS.contains("/api/workspace/switch"));
        assert!(!WORKSPACE_JS.contains("innerHTML"));
        assert!(!WORKSPACE_JS.contains("onclick"));

        let hub = DashboardHub::new(SnapshotSource::Tui, "/workspace".to_string());
        let router = build_router(hub, "testtoken123".to_string(), None);
        let req = axum::http::Request::builder()
            .uri("/assets/workspace.js")
            .header("Host", "localhost:7420")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
        let headers = resp.headers().clone();
        assert!(
            headers["content-type"]
                .to_str()
                .unwrap()
                .starts_with("text/javascript")
        );
        assert_eq!(headers["content-security-policy"], "default-src 'self'");
        assert_eq!(headers["x-content-type-options"], "nosniff");
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(bytes.as_ref(), WORKSPACE_JS.as_bytes());
    }

    // TC-970: sidebar_resize_assets (FR-970, FR-971, FR-973, FR-974, UX-970, UX-971)
    #[tokio::test]
    async fn tc_970_sidebar_resize_assets() {
        assert!(INDEX_HTML.contains("id=\"sessions-resize\""));
        assert!(INDEX_HTML.contains("id=\"sidebar-resize\""));
        assert!(INDEX_HTML.contains("class=\"sidebar-resize-handle\""));
        assert!(INDEX_HTML.contains("role=\"separator\""));
        assert!(INDEX_HTML.contains("aria-orientation=\"vertical\""));
        assert!(INDEX_HTML.contains("tabindex=\"0\""));
        assert!(INDEX_HTML.contains("aria-controls=\"sessions-sidebar\""));
        assert!(INDEX_HTML.contains("aria-controls=\"sidebar\""));
        assert!(INDEX_HTML.contains("aria-label=\"Resize sessions sidebar\""));
        assert!(INDEX_HTML.contains("aria-label=\"Resize files sidebar\""));
        assert!(INDEX_HTML.contains("aria-valuenow=\"320\""));
        assert!(INDEX_HTML.contains("aria-valuemin=\"180\""));
        // aria-valuemax in the HTML is a static placeholder; the script overwrites it.
        assert!(INDEX_HTML.contains("<script src=\"/assets/sidebar-resize.js\" defer></script>"));
        let workspace_js = INDEX_HTML
            .find("/assets/workspace.js")
            .expect("workspace.js script");
        let resize_js = INDEX_HTML
            .find("/assets/sidebar-resize.js")
            .expect("sidebar-resize.js script");
        assert!(
            workspace_js < resize_js,
            "sidebar-resize.js must be linked after workspace.js"
        );

        let sessions_at = INDEX_HTML
            .find("id=\"sessions-sidebar\"")
            .expect("sessions sidebar");
        let sessions_end = INDEX_HTML
            .find("id=\"sessions-backdrop\"")
            .expect("sessions backdrop");
        let sessions_handle = INDEX_HTML
            .find("id=\"sessions-resize\"")
            .expect("sessions handle");
        assert!(
            sessions_at < sessions_handle && sessions_handle < sessions_end,
            "#sessions-resize must sit inside #sessions-sidebar"
        );
        let files_at = INDEX_HTML.find("id=\"sidebar\"").expect("files sidebar");
        let files_end = INDEX_HTML
            .find("id=\"sidebar-backdrop\"")
            .expect("files backdrop");
        let files_handle = INDEX_HTML
            .find("id=\"sidebar-resize\"")
            .expect("files handle");
        assert!(
            files_at < files_handle && files_handle < files_end,
            "#sidebar-resize must sit inside #sidebar"
        );

        assert!(DOCS_CSS.contains("--left-sidebar-width: 320px;"));
        assert!(DOCS_CSS.contains("--right-sidebar-width: 320px;"));
        assert!(DOCS_CSS.contains("width: var(--left-sidebar-width);"));
        assert!(DOCS_CSS.contains("width: var(--right-sidebar-width);"));
        assert!(DOCS_CSS.contains("--left-dock: var(--left-sidebar-width);"));
        assert!(DOCS_CSS.contains("--right-dock: var(--right-sidebar-width);"));
        assert!(DOCS_CSS.contains("cursor: col-resize;"));
        assert!(DOCS_CSS.contains(":focus-visible"));
        let resizing_at = DOCS_CSS
            .find("body.sidebar-resizing")
            .expect("body.sidebar-resizing rule");
        let resizing_end = resizing_at
            + DOCS_CSS[resizing_at..]
                .find('}')
                .expect("end of sidebar-resizing block");
        let resizing_css = &DOCS_CSS[resizing_at..=resizing_end];
        assert!(
            resizing_css.contains("transition: none;"),
            "sidebar-resizing block disables transition: {resizing_css}"
        );
        assert!(
            resizing_css.contains("user-select: none;"),
            "sidebar-resizing block suppresses selection: {resizing_css}"
        );
        let instant_at = DOCS_CSS
            .find("body.sidebar-resize-instant")
            .expect("sidebar-resize-instant rule");
        let instant_end = instant_at
            + DOCS_CSS[instant_at..]
                .find('}')
                .expect("end of sidebar-resize-instant block");
        let instant_css = &DOCS_CSS[instant_at..=instant_end];
        assert!(
            instant_css.contains("transition: none;"),
            "sidebar-resize-instant block disables transition: {instant_css}"
        );
        let narrow = DOCS_CSS
            .find("@media (max-width: 900px)")
            .expect("narrow media");
        let narrow_end = DOCS_CSS[narrow..]
            .find("\nbody {")
            .expect("body rule follows the narrow media query")
            + narrow;
        let narrow_css = &DOCS_CSS[narrow..narrow_end];
        assert!(
            narrow_css.contains("width: min(320px, 85vw);"),
            "narrow drawers keep min(320px, 85vw): {narrow_css}"
        );
        let handle_at = narrow_css
            .find(".sidebar-resize-handle")
            .expect("narrow layout must mention the handle");
        let handle_end = handle_at
            + narrow_css[handle_at..]
                .find('}')
                .expect("end of narrow handle rule");
        let handle_css = &narrow_css[handle_at..=handle_end];
        assert!(
            handle_css.contains("display: none;"),
            "@media (max-width: 900px) must hide .sidebar-resize-handle: {handle_css}"
        );

        assert!(SIDEBAR_RESIZE_JS.contains("dmuxai.sidebar.width.left"));
        assert!(SIDEBAR_RESIZE_JS.contains("dmuxai.sidebar.width.right"));
        assert!(SIDEBAR_RESIZE_JS.contains("var MIN_WIDTH = 180"));
        assert!(SIDEBAR_RESIZE_JS.contains("Math.floor(vw * 0.5)"));
        assert!(SIDEBAR_RESIZE_JS.contains("var SHIFT_STEP = 64"));
        assert!(SIDEBAR_RESIZE_JS.contains("key === 'Home'"));
        assert!(SIDEBAR_RESIZE_JS.contains("key === 'End'"));
        assert!(SIDEBAR_RESIZE_JS.contains("key === 'Enter'"));
        assert!(SIDEBAR_RESIZE_JS.contains("dblclick"));
        assert!(SIDEBAR_RESIZE_JS.contains("addEventListener('pointercancel'"));
        assert!(SIDEBAR_RESIZE_JS.contains("addEventListener('lostpointercapture'"));
        assert!(SIDEBAR_RESIZE_JS.contains("document.documentElement.clientWidth"));
        assert!(SIDEBAR_RESIZE_JS.contains("removeItem"));
        assert!(SIDEBAR_RESIZE_JS.contains("ArrowRight"));
        assert!(SIDEBAR_RESIZE_JS.contains("ArrowLeft"));
        assert!(SIDEBAR_RESIZE_JS.contains("setPointerCapture"));
        assert!(SIDEBAR_RESIZE_JS.contains("sidebar-resizing"));
        assert!(SIDEBAR_RESIZE_JS.contains("MutationObserver"));
        assert!(SIDEBAR_RESIZE_JS.contains("shiftKey"));
        assert!(!SIDEBAR_RESIZE_JS.contains("innerHTML"));
        assert!(!SIDEBAR_RESIZE_JS.contains("onclick"));

        let hub = DashboardHub::new(SnapshotSource::Tui, "/workspace".to_string());
        let router = build_router(hub, "testtoken123".to_string(), None);
        let req = axum::http::Request::builder()
            .uri("/assets/sidebar-resize.js")
            .header("Host", "localhost:7420")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
        let headers = resp.headers().clone();
        assert!(
            headers["content-type"]
                .to_str()
                .unwrap()
                .starts_with("text/javascript")
        );
        assert_eq!(headers["cache-control"], "no-store");
        assert_eq!(headers["content-security-policy"], "default-src 'self'");
        assert_eq!(headers["referrer-policy"], "no-referrer");
        assert_eq!(headers["x-content-type-options"], "nosniff");
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(bytes.as_ref(), SIDEBAR_RESIZE_JS.as_bytes());
    }

    fn js_between<'a>(src: &'a str, start: &str, end: &str) -> &'a str {
        let from = src
            .find(start)
            .unwrap_or_else(|| panic!("missing JS marker {start:?}"));
        let tail = &src[from..];
        let to = tail
            .find(end)
            .unwrap_or_else(|| panic!("missing JS marker {end:?} after {start:?}"));
        &tail[..to]
    }

    // TC-952 (FR-945, UX-933): route selector beside send; POST /api/prompt `route`.
    #[test]
    fn prompt_route_selector_present() {
        assert!(SESSION_JS.contains("var PROMPT_ROUTES = ["));
        for label in ["Auto", "Plan", "Direct"] {
            assert!(
                SESSION_JS.contains(&format!("label: '{label}'")),
                "missing route label {label}"
            );
        }
        for value in ["auto", "plan", "direct"] {
            assert!(
                SESSION_JS.contains(&format!("value: '{value}'")),
                "missing route value {value}"
            );
        }
        assert!(SESSION_JS.contains("picker('Route', 'route'"));
        assert!(SESSION_JS.contains("data-parity"));
        assert!(SESSION_JS.contains("body.route = ui.route.value"));
        assert!(SESSION_JS.contains("ui.route.value !== 'auto'"));
        assert!(SESSION_JS.contains("/api/prompt"));
        assert!(SESSION_CSS.contains(".session-send-col"));
    }

    // workflow opt-in UX-001, INT-001: Workflow Enable/Disable toggle button beside composer synced with backend state.
    #[test]
    fn web_workflow_toggle() {
        assert!(SESSION_JS.contains("workflow-toggle"));
        assert!(SESSION_JS.contains("set_workflow_enabled"));
        assert!(SESSION_JS.contains("Workflow: ON"));
        assert!(SESSION_JS.contains("Workflow: OFF"));
        assert!(SESSION_JS.contains("session.workflow_enabled"));
    }

    // TC-957 (UX-930): `#graph-judge-line` from `graph.triage.line`, text nodes only.
    #[test]
    fn tc_957_judge_line_asset() {
        assert!(INDEX_HTML.contains("id=\"graph-judge-line\""));
        assert!(APP_JS.contains("function renderGraphJudgeLine"));
        assert!(APP_JS.contains("function fillJudgeLineContent"));
        assert!(APP_JS.contains("graph.triage"));
        assert!(APP_JS.contains("triage.line"));
        assert!(APP_JS.contains("judge-fallback-word"));
        assert!(APP_JS.contains("replaceChildren"));
        assert!(APP_JS.contains("createTextNode"));
        assert!(APP_CSS.contains(".graph-judge-line"));
        assert!(APP_CSS.contains(".judge-fallback-word"));

        let judge_js = js_between(
            APP_JS,
            "function fillJudgeLineContent",
            "function renderGraphJudgeLine",
        );
        assert!(
            !judge_js.contains("innerHTML"),
            "judge line must not use innerHTML"
        );
        let render_js = js_between(
            APP_JS,
            "function renderGraphJudgeLine",
            "// UX-932 / FR-965",
        );
        assert!(
            !render_js.contains("innerHTML"),
            "renderGraphJudgeLine must not use innerHTML"
        );
    }

    // TC-960 (UX-932, UX-933, INT-930): approval panel, plan commands, parity ids.
    #[test]
    fn tc_960_approval_panel_asset() {
        assert!(INDEX_HTML.contains("id=\"graph-approval\""));
        assert!(SESSION_JS.contains("parityButton"));
        assert!(SESSION_JS.contains("classList.add"));
        assert!(APP_JS.contains("planGateParityButton('Approve', 'plan-approve', 'btn-primary'"));
        assert!(APP_JS.contains("planGateParityButton('Edit', 'plan-edit', ''"));
        assert!(APP_JS.contains("planGateParityButton('Reject', 'plan-reject', 'btn-danger'"));
        assert!(APP_JS.contains("viewOnly: isDashboardViewOnly()"));
        assert!(APP_JS.contains("syncApprovalPanelButtonStates"));
        assert!(APP_JS.contains("panel.querySelectorAll('button[data-plan-gate]')"));
        assert!(APP_JS.contains("position: idx"));
        assert!(APP_JS.contains("if (idx > 0) {"));
        assert!(INDEX_HTML.contains("data-parity=\"plan-history\""));
        assert!(APP_JS.contains("historyBtn.disabled = false"));
        assert!(INDEX_HTML.contains("data-parity=\"plan-replan\""));
        assert!(APP_JS.contains("window.dmuxaiPlanGate"));
        assert!(APP_JS.contains("function renderApprovalPanel"));
        assert!(APP_JS.contains("approvalPanelRenderKey"));
        assert!(APP_JS.contains("approvalPanelLastKey"));
        assert!(APP_JS.contains("approvalPanelFocusFeedback"));
        let approval_render_js = js_between(
            APP_JS,
            "function renderApprovalPanel",
            "// UX-936: task checklist below the swimlane",
        );
        assert!(
            !approval_render_js.contains("|| editOpen"),
            "do not refocus feedback textarea on every render when editOpen"
        );
        assert!(APP_JS.contains("command: 'plan_decision'"));
        assert!(APP_JS.contains("command: 'plan_task_edit'"));
        assert!(APP_JS.contains("graph.phase !== 'awaiting_approval'"));
        assert!(APP_JS.contains("graph-approval-header"));
        assert!(APP_JS.contains("graph-approval-error"));
        assert!(APP_JS.contains("action: 'rename'"));
        assert!(APP_JS.contains("action: 'split'"));
        assert!(APP_JS.contains("action: 'merge'"));
        assert!(APP_JS.contains("action: 'delete'"));
        assert!(APP_JS.contains("action: 'move'"));
        assert!(APP_JS.contains("position: idx + 2"));
        assert!(APP_JS.contains("parse_graph_task_edit"));
        assert!(APP_CSS.contains(".graph-approval"));

        let plan_gate_js = js_between(APP_JS, "// UX-932 / FR-965", "var lastRenderedAgentsKey");
        assert!(
            !plan_gate_js.contains("innerHTML"),
            "plan approval and task-edit paths must not use innerHTML"
        );
        assert!(
            plan_gate_js.contains("textContent") || plan_gate_js.contains("createTextNode"),
            "plan gate UI must render via text nodes"
        );
    }

    // TC-996 (UX-936) / TC-1310 (UX-1310): task checklist panel and progress lines.
    #[test]
    fn tc_996_1310_task_checklist_asset() {
        assert!(INDEX_HTML.contains("id=\"task-checklist\""));
        assert!(INDEX_HTML.contains("data-parity=\"task-checklist\""));
        assert!(INDEX_HTML.contains("graph-stage-layout"));
        let canvas_pos = INDEX_HTML
            .find("id=\"graph-canvas\"")
            .expect("graph-canvas in index");
        let checklist_pos = INDEX_HTML
            .find("id=\"task-checklist\"")
            .expect("task-checklist in index");
        assert!(
            canvas_pos < checklist_pos,
            "task checklist must follow graph canvas in index.html"
        );
        assert!(APP_JS.contains("function renderTaskChecklist"));
        assert!(APP_JS.contains("function taskChecklistStatusIcon"));
        assert!(APP_JS.contains("graph.tasks"));
        assert!(APP_JS.contains("node-task-highlight"));
        assert!(APP_JS.contains("task.done_check"));
        assert!(APP_JS.contains("function taskChecklistStatusClass"));
        assert!(APP_JS.contains("task-checklist-row-expanded"));
        assert!(APP_JS.contains("tasksForChecklist"));
        assert!(APP_JS.contains("data-task-id"));
        assert!(APP_JS.contains("function tasksForChecklist"));
        assert!(APP_JS.contains("list.insertBefore(rowNode"));
        assert!(!APP_JS.contains("taskChecklistEverVisible"));
        assert!(!APP_CSS.contains("max-width: 280px"));
        assert!(APP_CSS.contains("flex-direction: column"));
        assert!(
            !APP_CSS.contains(".graph-stage-layout {\n    flex-direction: row"),
            "graph-stage-layout must not switch to row at wide widths"
        );
        assert!(
            APP_CSS.contains(
                "grid-template-columns: repeat(auto-fill, minmax(min(240px, 100%), 1fr))"
            )
        );
        assert!(!APP_JS.contains("autoFitGraphAfterTaskChecklistLayout"));
        for status in ["pending", "running", "done", "failed"] {
            assert!(
                APP_CSS.contains(&format!(".task-checklist-status-{status}")),
                "missing status style for {status}"
            );
        }
        for icon in ["\\u25CB", "\\u25D0", "\\u2713", "\\u2717"] {
            assert!(
                APP_JS.contains(icon),
                "taskChecklistStatusIcon must define icon {icon}"
            );
        }
        assert!(APP_CSS.contains(".task-checklist"));
        assert!(APP_CSS.contains(".graph-stage-layout"));
        assert!(APP_CSS.contains(".node-task-highlight"));

        let checklist_js = js_between(
            APP_JS,
            "// UX-936: task checklist below the swimlane",
            "// UX-934: replan + revision history in the graph header.",
        );
        assert!(
            !checklist_js.contains("innerHTML"),
            "task checklist must not use innerHTML"
        );
        assert!(
            checklist_js.contains("task-checklist-label") && checklist_js.contains("done_check"),
            "task title and done_check must render via DOM helpers"
        );
        // TC-1310 / UX-1310: a selected task shows the run prompt and node progress.
        assert!(checklist_js.contains("task-checklist-prompt"));
        assert!(checklist_js.contains("user_prompt"));
        assert!(checklist_js.contains("task-checklist-progress"));
        assert!(checklist_js.contains("agent.activity"));
        assert!(checklist_js.contains("agentActivityForRunner(node.runner)"));
        assert!(
            !checklist_js.contains("if (status === 'running') {\n    var activity"),
            "agent activity must not be gated on node running (UX-1310)"
        );
        assert!(checklist_js.contains("\\u00b7 unknown"));
        assert!(
            checklist_js.contains("checklistStatusFromNode(node)")
                && checklist_js.contains("status: checklistStatusFromNode(node)"),
            "single-node fallback task status must derive from node status"
        );
        assert!(
            checklist_js.contains("\\u2014"),
            "missing runner/model/elapsed must use em dash (UX-1310)"
        );
        assert!(
            APP_CSS
                .contains(".task-checklist-row.task-checklist-row-expanded .task-checklist-prompt")
        );
        assert!(APP_JS.contains("if (taskChecklistSelectedId) { renderTaskChecklist(graph); }"));
    }

    // TC-979 (UX-934, UX-935): revision badges on nodes and plan-history list.
    #[test]
    fn revision_badges_and_history_asset() {
        assert!(APP_JS.contains("node.rev_change"));
        assert!(APP_JS.contains("'card-rev-badge card-rev-badge-' + revChange"));
        assert!(APP_JS.contains("revChange === 'added'"));
        assert!(APP_JS.contains("revChange === 'changed'"));
        assert!(APP_JS.contains("function graphNodesRevKey"));
        assert!(INDEX_HTML.contains("id=\"graph-replan\""));
        assert!(INDEX_HTML.contains("data-parity=\"plan-replan\""));
        assert!(INDEX_HTML.contains("id=\"plan-history\""));
        assert!(INDEX_HTML.contains("data-parity=\"plan-history\""));
        assert!(INDEX_HTML.contains("id=\"graph-plan-history\""));
        assert!(APP_JS.contains("function renderPlanHistoryPanel"));
        assert!(APP_JS.contains("graph.plan_history"));
        assert!(APP_JS.contains("command: 'plan_replan'"));
        assert!(APP_JS.contains("panel.scrollTop = scrollTop"));
        for theme in ["dark", "light"] {
            assert!(
                APP_CSS.contains(&format!(":root[data-theme=\"{theme}\"]")),
                "missing {theme} palette for rev badges"
            );
        }
        assert!(APP_CSS.contains(".card-rev-badge-added"));
        assert!(APP_CSS.contains(".card-rev-badge-changed"));
        assert!(APP_CSS.contains(".graph-plan-history-list"));

        let history_js = js_between(
            APP_JS,
            "function renderPlanHistoryPanel",
            "function renderGraphHeaderActions",
        );
        assert!(
            !history_js.contains("innerHTML"),
            "plan history panel must not use innerHTML"
        );
        assert!(history_js.contains("createTextNode"));
    }

    /// The declarations of the first top-level `selector {` rule in `css`.
    fn css_rule<'a>(css: &'a str, selector: &str) -> &'a str {
        let open = format!("\n{selector} {{\n");
        let start = css
            .find(&open)
            .unwrap_or_else(|| panic!("missing CSS rule {selector}"))
            + open.len();
        let end = css[start..].find("\n}").expect("rule closes") + start;
        &css[start..end]
    }

    // TC-1200 (SPEC-dashboard-fullwidth FR-1200, FR-1201): the center column
    // has no width cap and no centered fixed container; the graph re-lays out
    // when the column width changes without a window resize.
    #[test]
    fn tc_1200_center_column_uses_full_width() {
        let main_rule = css_rule(APP_CSS, "main");
        assert!(main_rule.contains("max-width: none;"), "{main_rule}");
        assert!(main_rule.contains("margin: 0;"), "{main_rule}");
        assert!(!main_rule.contains("margin: 0 auto"), "{main_rule}");
        for css in [APP_CSS, DOCS_CSS, SESSION_CSS] {
            assert!(!css.contains("max-width: 880px"));
        }
        // Narrow windows keep the existing small-screen padding.
        assert!(APP_CSS.contains("main { padding: 0 10px 28px; }"));
        // Docked sidebars still reserve their width (SPEC-centered-prompt).
        assert!(DOCS_CSS.contains("padding-left: var(--left-dock);"));
        assert!(DOCS_CSS.contains("padding-right: var(--right-dock);"));
        // The chat transcript grows with the viewport instead of a fixed 26rem.
        assert!(SESSION_CSS.contains("height: clamp(26rem, 55vh, 48rem);"));
        assert!(APP_JS.contains("new window.ResizeObserver("));
    }

    // TC-1201 (SPEC-dashboard-fullwidth FR-1202, FR-1203, UX-1200): the center
    // Documents panel is collapsed in the served HTML, with an accessible
    // toggle button.
    #[test]
    fn tc_1201_documents_panel_is_collapsed_by_default() {
        let start = INDEX_HTML.find("<section id=\"docs\"").expect("docs panel");
        let end = INDEX_HTML[start..].find("</section>").expect("closes") + start;
        let panel = &INDEX_HTML[start..end];
        assert!(panel.contains("data-collapsed=\"true\""), "{panel}");
        assert!(panel.contains("<button id=\"docs-toggle\" type=\"button\""));
        assert!(panel.contains("aria-expanded=\"false\""));
        assert!(panel.contains("aria-controls=\"docs-body\""));
        assert!(panel.contains("<div id=\"docs-body\" class=\"panel-body\" hidden>"));
        // The change list lives inside the collapsed body.
        let body = panel.find("id=\"docs-body\"").unwrap();
        assert!(panel.find("id=\"docs-changes\"").unwrap() > body);
        assert!(APP_CSS.contains(".panel-body[hidden]"));
        assert!(APP_CSS.contains(".panel-toggle:focus-visible"));
        assert!(APP_CSS.contains(".panel-toggle[aria-expanded=\"true\"] .panel-caret"));
    }

    // TC-1202 (SPEC-dashboard-fullwidth FR-1203, FR-1204): the toggle flips
    // aria-expanded and hidden together, defaults to collapsed, keeps the state
    // in sessionStorage only, and the header shows the change count.
    #[test]
    fn tc_1202_documents_toggle_script() {
        let toggle_js = js_between(DOCS_JS, "var DOCS_EXPANDED_KEY", "function docBadge");
        assert!(toggle_js.contains("'dmuxai.docsExpanded'"));
        assert!(toggle_js.contains("window.sessionStorage.getItem(DOCS_EXPANDED_KEY) === '1'"));
        assert!(toggle_js.contains("return false;"));
        assert!(!toggle_js.contains("localStorage"));
        assert!(toggle_js.contains("toggle.setAttribute('aria-expanded'"));
        assert!(toggle_js.contains("body.hidden = !expanded;"));
        assert!(!toggle_js.contains("innerHTML"));
        assert!(DOCS_JS.contains("initDocsToggle();"));
        assert!(DOCS_JS.contains("setDocsCount(shown);"));
    }

    // Chat "copy reply": agent messages get one copy button that copies the
    // raw Markdown (`m.content`), with an execCommand fallback and hover CSS.
    #[test]
    fn copy_reply_button_assets() {
        assert!(SESSION_JS.contains("if (m.role === 'agent') {\n          var actionsBar"));
        assert!(SESSION_JS.contains("node.dmuxRaw = String(m.content || '')"));
        assert!(SESSION_JS.contains("copyText(n.dmuxRaw || '')"));
        assert!(SESSION_JS.contains("navigator.clipboard.writeText(text)"));
        assert!(SESSION_JS.contains("window.isSecureContext"));
        assert!(SESSION_JS.contains("document.execCommand('copy')"));
        assert!(SESSION_JS.contains("'aria-label', 'Copy reply'"));
        assert!(SESSION_JS.contains("'aria-label', 'Copied'"));
        assert!(SESSION_CSS.contains(".msg-agent:hover .msg-actions"));
        assert!(SESSION_CSS.contains("@media (hover: none) { .msg-actions { opacity: 1; } }"));
    }

    // TC-1206 (SPEC-dashboard-fullwidth FR-1206..FR-1210): ChatGPT-style chat
    // and the single place an agent turn's text is rendered.
    #[test]
    fn tc_1206_chatgpt_style_chat_assets() {
        let text_js = js_between(
            SESSION_JS,
            "function renderMessagePlain",
            "function picker(",
        );
        assert!(SESSION_JS.contains("function renderMessageText"));
        assert!(SESSION_JS.contains("content_html"));
        assert!(SESSION_JS.contains("innerHTML"));
        assert!(text_js.contains("el('pre', 'msg-code')"));
        assert!(text_js.contains("'msg-inline-code'"));
        assert!(text_js.contains("document.createTextNode"));
        assert!(SESSION_JS.contains("e.key === 'Enter' && !e.shiftKey"));
        assert!(SESSION_JS.contains("node.setAttribute('data-msg-id', m.id);"));
        assert!(SESSION_JS.contains("'dmuxai:transcript-rendered'"));
        assert!(SESSION_CSS.contains("--chat-col: 860px;"));
        assert!(SESSION_CSS.contains(".session-transcript .msg-user { align-items: flex-end; }"));
        assert!(SESSION_CSS.contains("border-radius: 1.5rem;"));
        assert!(SESSION_CSS.contains("height: calc(100dvh - var(--top-h, 56px) - 32px);"));
        assert!(SESSION_CSS.contains(".msg-doc-card {"));

        let docs_js = js_between(DOCS_JS, "function fillTurnOutput", "function syncChatLinks");
        assert!(!docs_js.contains("innerHTML"));
        // The tail <pre> is only built after the in-chat branch returned.
        let in_chat = docs_js.find("if (inChat) {").expect("in-chat branch");
        let tail = docs_js.find("el('pre', 'doc-tail'").expect("tail pre");
        assert!(in_chat < tail);
        let card_js = js_between(DOCS_JS, "function docCard", "function syncChatLinks");
        assert!(!card_js.contains("output_tail"));
        assert!(!card_js.contains("turnTailText"));
        assert!(card_js.contains("'Open in Diff'"));
        assert!(DOCS_JS.contains("'Show in chat'"));
    }

    // TC-1209 (SPEC-dashboard-fullwidth FR-1211, FR-1212, FR-1213, FR-1214, FR-1215, FR-1216): Diff and Graph are
    // header-button center views, hidden in the served HTML.
    #[test]
    fn tc_1209_diff_and_graph_center_view_assets() {
        for (id, panel, view) in [
            ("diff-toggle", "docs", "diff"),
            ("runs-toggle", "runs", "runs"),
        ] {
            let start = INDEX_HTML
                .find(&format!("<button id=\"{id}\""))
                .unwrap_or_else(|| panic!("missing {id}"));
            let tag = &INDEX_HTML[start..INDEX_HTML[start..].find('>').unwrap() + start];
            assert!(
                tag.contains("class=\"btn sidebar-nav-item view-toggle\""),
                "{tag}"
            );
            assert!(tag.contains(&format!("aria-controls=\"{panel}\"")), "{tag}");
            assert!(tag.contains("aria-expanded=\"false\""), "{tag}");
            assert!(tag.contains(&format!("data-view=\"{view}\"")), "{tag}");
            let section = format!("<section id=\"{panel}\" class=\"panel");
            let at = INDEX_HTML.find(&section).expect("view section");
            let open_tag = &INDEX_HTML[at..INDEX_HTML[at..].find('>').unwrap() + at];
            assert!(open_tag.contains("center-view"), "{open_tag}");
            assert!(open_tag.ends_with(" hidden"), "{open_tag}");
        }
        let graph_start = INDEX_HTML
            .find("<button id=\"graph-toggle\"")
            .expect("graph toggle in the sidebar nav");
        let graph_tag =
            &INDEX_HTML[graph_start..INDEX_HTML[graph_start..].find('>').unwrap() + graph_start];
        assert!(graph_tag.contains("data-view=\"graph\""), "{graph_tag}");
        assert!(graph_tag.contains("aria-controls=\"graph\""), "{graph_tag}");
        assert!(graph_tag.contains("aria-label=\"Graph\""), "{graph_tag}");
        // FR-4580: top bar is the sidebar toggle then Workspace. Settings and
        // the status strip live in the sidebar footer.
        let header_end = INDEX_HTML.find("</header>").expect("header");
        let header = &INDEX_HTML[..header_end];
        let sessions = header
            .find("id=\"sessions-toggle\"")
            .expect("sessions toggle");
        let workspace = header
            .find("id=\"workspace-toggle\"")
            .expect("workspace toggle");
        assert!(sessions < workspace);
        assert!(!header.contains("id=\"settings-toggle\""));
        assert!(!header.contains("id=\"status\""));
        // FR-4321: sidebar nav order Chat | Board | Graph | Runs | Diff | All projects.
        let nav = INDEX_HTML.find("<nav class=\"sidebar-nav\"").unwrap();
        let order: Vec<usize> = [
            "chat-toggle",
            "board-toggle",
            "graph-toggle",
            "runs-toggle",
            "diff-toggle",
            "all-projects-toggle",
        ]
        .iter()
        .map(|id| INDEX_HTML.find(&format!("id=\"{id}\"")).unwrap())
        .collect();
        assert!(nav < order[0] && order.windows(2).all(|w| w[0] < w[1]));
        assert!(INDEX_HTML.contains("id=\"graph-indicator\""));
        // FR-1215: the chat reminder is the inline approval card (FR-1221),
        // not a separate callout.
        assert!(!INDEX_HTML.contains("approval-callout"));

        let views_js = js_between(APP_JS, "var CENTER_VIEW_KEY", "function bindGraphControls");
        assert!(views_js.contains("'dmuxai.centerView'"));
        assert!(views_js.contains("window.sessionStorage"));
        assert!(!views_js.contains("localStorage"));
        assert!(views_js.contains("toggle.setAttribute('aria-expanded'"));
        assert!(views_js.contains("e.key !== 'Escape'"));
        assert!(views_js.contains("graph.phase === 'awaiting_approval'"));
        assert!(views_js.contains("approvalAutoOpened[key]"));
        assert!(!views_js.contains("innerHTML"));
        assert!(APP_JS.contains("bindCenterViews();"));
        assert!(!APP_JS.contains("bindMoreMenu"));
        assert!(APP_JS.contains("syncCenterViewsWithSnapshot(snap);"));
        assert!(DOCS_CSS.contains(".center-view[hidden]"));
        assert!(DOCS_CSS.contains("left: calc(var(--left-dock, 0px) + 14px);"));
        assert!(DOCS_CSS.contains("right: calc(var(--right-dock, 0px) + 14px);"));
        assert!(DOCS_CSS.contains(".view-indicator-approval"));
        assert!(DOCS_CSS.contains(".todos-count[hidden]"));
        assert!(DOCS_JS.contains("window.dmuxaiSetCenterView('diff')"));
        assert!(DOCS_JS.contains("$('diff-count')"));
        assert!(INDEX_HTML.contains("/assets/runs.js"));
        assert!(INDEX_HTML.contains("id=\"runs-toggle\""));
        assert!(RUNS_JS.contains("textContent"));
        assert!(!RUNS_JS.contains("innerHTML"));
        assert!(APP_JS.contains("runs: { panel: 'runs', toggle: 'runs-toggle' }"));
        assert!(APP_JS.contains("setCenterView('runs'"));
        assert!(APP_JS.contains("dmuxai:center-view"));
    }

    // Sidebar nav Chat button: a view tab that returns to the chat from the
    // center views (Diff, Graph, Settings with Memory and Skills).
    #[test]
    fn chat_button_assets() {
        let start = INDEX_HTML
            .find("<button id=\"chat-toggle\"")
            .expect("chat button");
        let tag = &INDEX_HTML[start..INDEX_HTML[start..].find('>').unwrap() + start];
        assert!(tag.contains("aria-pressed=\"true\""), "{tag}");
        assert!(tag.contains("aria-controls=\"session\""), "{tag}");
        // First in the sidebar nav, before Runs/Diff.
        let nav = INDEX_HTML.find("<nav class=\"sidebar-nav\"").unwrap();
        let runs = INDEX_HTML.find("id=\"runs-toggle\"").unwrap();
        let diff = INDEX_HTML.find("id=\"diff-toggle\"").unwrap();
        assert!(nav < start && start < runs && runs < diff);
        for id in ["diff-toggle", "graph-toggle", "settings-toggle"] {
            let at = INDEX_HTML.find(&format!("<button id=\"{id}\"")).unwrap();
            let tag = &INDEX_HTML[at..INDEX_HTML[at..].find('>').unwrap() + at];
            assert!(tag.contains("aria-pressed=\"false\""), "{tag}");
        }
        for id in ["memory-toggle", "skills-toggle"] {
            let at = INDEX_HTML.find(&format!("<button id=\"{id}\"")).unwrap();
            let tag = &INDEX_HTML[at..INDEX_HTML[at..].find('>').unwrap() + at];
            assert!(tag.contains("role=\"tab\""), "{tag}");
            assert!(tag.contains("aria-selected=\"false\""), "{tag}");
        }
        let views_js = js_between(APP_JS, "var CENTER_VIEW_KEY", "function bindGraphControls");
        assert!(views_js.contains("toggle.setAttribute('aria-pressed'"));
        assert!(views_js.contains("function syncChatTab"));
        assert!(views_js.contains("function showChat"));
        assert!(views_js.contains("preventScroll: true"));
        assert!(views_js.contains("syncSettingsTabs();"));
        assert!(APP_JS.contains("'dmuxai:settings-tab'"));
        assert!(MEMORY_JS.contains("'dmuxai:settings-tab'"));
        assert!(SKILLS_JS.contains("'dmuxai:settings-tab'"));
        assert!(DOCS_CSS.contains(".sidebar-toggle[aria-pressed=\"true\"]"));
        assert!(DOCS_CSS.contains(".sidebar-nav .sidebar-nav-item.active"));
    }

    // TC-4327 (SPEC-dashboard-settings-sidebar NFR-4320, FR-4320, FR-4321,
    // FR-4323): no More menu; Settings view with a tablist; nav in the sidebar.
    #[test]
    fn tc_4327_settings_and_sidebar_nav_markup() {
        assert!(!INDEX_HTML.contains("more-toggle"));
        assert!(!INDEX_HTML.contains("more-menu"));
        assert!(!APP_JS.contains("more-menu"));
        assert!(!APP_CSS.contains(".more-menu"));
        assert!(!APP_CSS.contains("more-open"));

        let settings = INDEX_HTML
            .find("<section id=\"settings\" class=\"panel center-view\" aria-label=\"Settings\" hidden>")
            .expect("settings center view");
        let settings_end = settings + INDEX_HTML[settings..].find("</section>").unwrap();
        let settings_html = &INDEX_HTML[settings..settings_end];
        assert!(settings_html.contains("data-view=\"settings\""));
        let tablist = settings_html
            .find("role=\"tablist\"")
            .expect("tablist in Settings");
        let tabs: Vec<usize> = [
            "id=\"settings-tab-general\"",
            "id=\"settings-tab-agent-picks\"",
            "id=\"runners-toggle\"",
            "id=\"memory-toggle\"",
            "id=\"skills-toggle\"",
            "id=\"agent-prompts-toggle\"",
        ]
        .iter()
        .map(|id| settings_html.find(id).unwrap_or_else(|| panic!("{id}")))
        .collect();
        assert!(tablist < tabs[0] && tabs.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(settings_html.matches("role=\"tab\"").count(), 6);
        assert_eq!(settings_html.matches("role=\"tabpanel\"").count(), 6);
        for id in [
            "theme-select",
            "accent-picker",
            "accent-reset",
            "memory-badge",
            "settings-agent-picks",
            "runners-popover",
            "memory-popover",
            "skills-popover",
            "agent-prompts-popover",
        ] {
            assert!(
                settings_html.contains(&format!("id=\"{id}\"")),
                "{id} inside #settings"
            );
        }

        let toggle_at = INDEX_HTML.find("<button id=\"settings-toggle\"").unwrap();
        let toggle = &INDEX_HTML[toggle_at..INDEX_HTML[toggle_at..].find('>').unwrap() + toggle_at];
        assert!(toggle.contains("aria-controls=\"settings\""), "{toggle}");
        assert!(toggle.contains("aria-pressed=\"false\""), "{toggle}");
        let sessions_at = INDEX_HTML.find("<button id=\"sessions-toggle\"").unwrap();
        let sessions_end = sessions_at + INDEX_HTML[sessions_at..].find("</button>").unwrap();
        let sessions = &INDEX_HTML[sessions_at..sessions_end];
        assert!(sessions.contains("aria-label=\"Sidebar\""), "{sessions}");
        assert!(sessions.contains("aria-expanded=\"false\""), "{sessions}");
        assert!(sessions.contains('☰'), "{sessions}");
        assert!(
            sessions.contains("id=\"sessions-toggle-badge\""),
            "{sessions}"
        );

        let sidebar = INDEX_HTML
            .find("<nav id=\"sessions-sidebar\"")
            .expect("sessions sidebar");
        let nav = INDEX_HTML.find("<nav class=\"sidebar-nav\"").unwrap();
        let heading = INDEX_HTML.find("class=\"sessions-heading\"").unwrap();
        assert!(sidebar < nav && nav < heading);

        assert!(APP_JS.contains("'dmuxai.settingsTab'"));
        assert!(APP_JS.contains("settings: { panel: 'settings', toggle: 'settings-toggle' }"));
        assert!(APP_JS.contains("'dmuxai.askAgent.'"));
        assert!(APP_JS.contains("'No saved agent picks.'"));
        assert!(SESSION_JS.contains("var SIDEBAR_WIDE_MIN = 1024;"));
        assert!(SESSION_JS.contains("dmuxai.sessions.pin."));
        for js in [MEMORY_JS, RUNNERS_JS, SKILLS_JS, AGENT_PROMPTS_JS] {
            assert!(js.contains("'dmuxai:settings-tab'"));
            assert!(!js.contains("'Escape'"));
        }
    }

    // TC-4583 / FR-4580, FR-4581, FR-4582, FR-4583: header keeps brand, sidebar
    // toggle and Workspace; Settings and status live in the sidebar footer.
    #[test]
    fn tc_4583_header_sidebar_layout_markup() {
        let header_end = INDEX_HTML.find("</header>").expect("header");
        let header = &INDEX_HTML[..header_end];
        assert!(header.contains("class=\"brand\""));
        assert!(header.contains("id=\"sessions-toggle\""));
        assert!(header.contains("id=\"workspace-toggle\""));
        assert!(!header.contains("id=\"settings-toggle\""));
        assert!(!header.contains("id=\"ws-info-toggle\""));
        assert!(!header.contains("id=\"status\""));
        assert!(!header.contains("id=\"run-status\""));

        let sidebar_at = INDEX_HTML
            .find("<nav id=\"sessions-sidebar\"")
            .expect("sessions sidebar");
        let backdrop_at = INDEX_HTML
            .find("id=\"sessions-backdrop\"")
            .expect("sessions backdrop");
        let side = &INDEX_HTML[sidebar_at..backdrop_at];
        let list_at = side.find("id=\"sessions-list\"").expect("sessions list");
        let footer_at = side
            .find("class=\"sidebar-footer\"")
            .expect("sidebar footer");
        assert!(
            list_at < footer_at,
            "the Sessions list sits above the footer"
        );
        let footer = &side[footer_at..];
        assert!(footer.contains("id=\"settings-toggle\""));
        assert!(footer.contains(">Settings</button>"));
        assert!(footer.contains("aria-controls=\"settings\""));
        assert!(footer.contains("aria-pressed=\"false\""));

        let toggle_at = footer
            .find("<button id=\"ws-info-toggle\"")
            .expect("ws-info toggle");
        let toggle_end = footer[toggle_at..]
            .find("</button>")
            .expect("ws-info toggle end")
            + toggle_at;
        let toggle = &footer[toggle_at..toggle_end];
        assert!(toggle.contains("aria-expanded=\"false\""));
        assert!(toggle.contains("aria-controls=\"ws-info\""));
        assert!(toggle.contains("Alt+W"));
        assert!(toggle.contains("id=\"run-status\""));

        assert!(footer.contains("<div id=\"ws-info\" class=\"ws-info\" hidden>"));
        let info_at = footer.find("id=\"ws-info\"").unwrap();
        let info = &footer[info_at..];
        for id in [
            "workspace-button",
            "source",
            "revision",
            "conn",
            "ws-path-toggle",
        ] {
            assert!(
                info.contains(&format!("id=\"{id}\"")),
                "{id} inside #ws-info"
            );
        }
        assert!(info.contains("Alt+W"));
        assert!(info.contains("title=\"\""));

        assert!(SESSION_JS.contains("dmuxai.sessions.pin."));
        assert!(!SESSION_JS.contains("dmuxai.sessions.open."));
        assert!(!SESSION_JS.contains("e.key === 'Escape' && sessionsOpen"));
        assert!(WORKSPACE_JS.contains("e.code === 'KeyW'"));
        assert!(WORKSPACE_JS.contains("e.altKey && !e.ctrlKey && !e.metaKey"));
        assert!(DOCS_CSS.contains(".sidebar-footer"));
        assert!(DOCS_CSS.contains(".ws-info[hidden]"));
    }

    // TC-1212 (SPEC-dashboard-fullwidth FR-1217, FR-1218, FR-1219, FR-1220,
    // FR-1221, UX-1202): inline agent-processing rows in the chat.
    #[test]
    fn tc_1212_chat_inline_activity_assets() {
        let aux = js_between(
            SESSION_JS,
            "function fmtElapsed",
            "// ---- ChatGPT-style layout",
        );
        // Rows are built with DOM APIs and stay collapsed until clicked.
        assert!(!aux.contains("innerHTML"));
        assert!(aux.contains("head.setAttribute('aria-expanded', open ? 'true' : 'false')"));
        assert!(aux.contains("detail.hidden = !open;"));
        // FR-1217: "Running X · done/total steps · elapsed", live-updated.
        assert!(aux.contains("'Running ' + running.join(', ')"));
        assert!(aux.contains("' steps'"));
        assert!(SESSION_JS.contains("window.setInterval(tickLiveRows, 1000)"));
        // FR-1218: a step opens Graph focused on that node.
        assert!(aux.contains("window.dmuxaiFocusGraphNode(String(n.id))"));
        assert!(APP_JS.contains("window.dmuxaiFocusGraphNode = function (id)"));
        // FR-1219: consecutive activity lines fold into one actions row.
        assert!(aux.contains("' action' : ' actions'"));
        assert!(aux.contains("msg-activity-grouped"));
        // FR-1221: inline approval card with Approve / Edit / Reject.
        for label in [
            "'Approve', 'approve'",
            "'Edit', 'edit'",
            "'Reject', 'reject'",
        ] {
            assert!(aux.contains(label), "{label}");
        }
        assert!(aux.contains("window.dmuxaiChatPlanGate"));
        assert!(APP_JS.contains("window.dmuxaiChatPlanGate = {"));
        // The plan-gate API used elsewhere is still defined once.
        assert_eq!(APP_JS.matches("window.dmuxaiPlanGate = {").count(), 1);
        // FR-1220: doc card file rows open Diff at that file.
        assert!(DOCS_JS.contains("msg-doc-card-file-btn"));
        assert!(DOCS_JS.contains("function revealFile(turnId, path)"));
        // UX-1202: muted one-line rows in both themes, reduced motion honoured.
        assert!(SESSION_CSS.contains(".session-transcript > li.chat-aux {"));
        assert!(SESSION_CSS.contains(".chat-aux-approval"));
        assert!(SESSION_CSS.contains("li.chat-aux { margin-bottom: .5rem; color: var(--muted)"));
        assert!(SESSION_CSS.contains("@media (prefers-reduced-motion: reduce) { .chat-aux-caret"));
    }

    // TC-4805 / FR-4804, FR-4805, UX-4800: chat card summary, counts, toggle, patch route.
    #[test]
    fn tc_4805_chat_turn_diff_assets() {
        let diff_js = js_between(DOCS_JS, "function renderTurnFileDiff", "function docCard");
        assert!(!diff_js.contains("innerHTML"));
        assert!(diff_js.contains("createTextNode"));
        assert!(diff_js.contains("textContent") || diff_js.contains("el('p'"));
        assert!(DOCS_JS.contains("files changed"));
        assert!(DOCS_JS.contains("msg-diff-add"));
        assert!(DOCS_JS.contains("msg-diff-del"));
        assert!(DOCS_JS.contains("\\u2212"));
        assert!(DOCS_JS.contains("aria-expanded"));
        assert!(DOCS_JS.contains("Show diff for "));
        assert!(DOCS_JS.contains("/api/docs/changes/patch?turn="));
        assert!(
            DOCS_JS.contains("Diff truncated (256 KiB limit). Open in Diff for the full file.")
        );
        assert!(DOCS_JS.contains("Binary file, no diff shown."));
        assert!(DOCS_JS.contains("Could not load diff"));
        assert!(DOCS_JS.contains("function revealFile(turnId, path)"));
        let css = SESSION_CSS
            .split("/* FR-4804")
            .nth(1)
            .expect("turn diff css");
        assert!(css.contains(".msg-diff-add"));
        assert!(css.contains("var(--ok)"));
        assert!(css.contains(".msg-diff-del"));
        assert!(css.contains("var(--err)"));
        assert!(css.contains(".msg-diff-hunk"));
        assert!(css.contains("var(--muted)"));
        assert!(css.contains("overflow-x: auto"));
        assert!(css.contains("max-height: 400px"));
        assert!(css.contains("white-space: pre"));
        // FR-4805: `---` / `+++` are muted only before the first hunk of a section.
        // Inside a hunk, `----x` is a removed line (red) and `+++x` is added (green).
        let color_js = js_between(DOCS_JS, "function turnDiffLineClass", "function docCard");
        assert!(color_js.contains("turnDiffLineClass(line, inHunk)"));
        assert!(
            color_js
                .contains("!inHunk && (line.indexOf('---') === 0 || line.indexOf('+++') === 0)")
        );
        assert!(color_js.contains("if (line.indexOf('diff --git') === 0) { inHunk = false; }"));
        assert!(color_js.contains("else if (line.indexOf('@@') === 0) { inHunk = true; }"));
        assert!(color_js.contains("msg-diff-del"));
        assert!(color_js.contains("msg-diff-add"));
    }

    // TC-1219 (SPEC-dashboard-fullwidth FR-1223, FR-1224): one run row per
    // exchange from the turn bands; older runs open through `show_graph_run`.
    #[test]
    fn tc_1219_per_turn_run_row_assets() {
        let aux = js_between(
            SESSION_JS,
            "function fmtElapsed",
            "// ---- ChatGPT-style layout",
        );
        assert!(aux.contains("Array.isArray(graph.turns) ? graph.turns : []"));
        assert!(aux.contains("li.getAttribute('data-msg-id') === String(band.message_id)"));
        assert!(aux.contains("function bandRunRow(band)"));
        assert!(aux.contains("'Open in Graph'"));
        assert!(aux.contains("window.dmuxaiShowGraphRun(runId, nodeId)"));
        // Cancelled, rejected and stored mid-run phases never show a spinner.
        assert!(
            aux.contains("var LIVE_PHASES = ['active', 'waiting_gate', 'triage', 'planning'];")
        );
        assert!(!aux.contains("innerHTML"));
        assert!(APP_JS.contains("command: 'show_graph_run', run_id: runId"));
        assert!(APP_JS.contains("applyPendingRunFocus(snap);"));
        assert!(SESSION_CSS.contains(".chat-aux-open-run {"));
    }

    // TC-1225 / SPEC-dashboard-fullwidth FR-1225..FR-1227
    #[test]
    fn tc_1225_sessions_grouped_by_workspace_assets() {
        let list = js_between(
            SESSION_JS,
            "var SESSIONS_GROUP_VISIBLE = 3;",
            "// ---- palette",
        );
        assert!(list.contains("SESSIONS_COLLAPSED_KEY = 'dmuxai.sessions.collapsed'"));
        assert!(list.contains("window.sessionStorage.setItem(SESSIONS_COLLAPSED_KEY"));
        assert!(list.contains("function compactTime(ms)"));
        assert!(list.contains("expanded ? 'Less' : 'More'"));
        assert!(list.contains("head.title = path;"));
        assert!(
            list.contains("command: 'prepare_open_conversation', workspace: group.path, id: c.id")
        );
        assert!(list.contains("'This workspace folder no longer exists'"));
        assert!(list.contains("if (!list.length && (q || !group.current)) { return; }"));
        assert!(!list.contains("innerHTML"));
        assert!(WORKSPACE_JS.contains("window.dmuxaiSwitchWorkspace = function (path)"));
        assert!(WORKSPACE_JS.contains("apiPost('/api/workspace/switch', { path: path })"));
        assert!(DOCS_CSS.contains(".sessions-group-name {"));
        assert!(DOCS_CSS.contains(".sessions-group-label {"));
    }

    // TC-1473 (FR-1473): "Open in new window" needs a validated path.
    #[test]
    fn tc_1473_open_button_requires_validated_path() {
        let start = WORKSPACE_JS.find("function updateOpenButton").unwrap();
        let body = &WORKSPACE_JS[start..start + 400];
        assert!(body.contains("!state.validPath"), "{body}");
        assert!(!body.contains("|| !target"), "{body}");
    }

    #[test]
    fn api_requests_go_through_api_url_helper() {
        let files = [
            ("APP_JS", APP_JS),
            ("DOCS_JS", DOCS_JS),
            ("MEMORY_JS", MEMORY_JS),
            ("SKILLS_JS", SKILLS_JS),
            ("AGENT_PROMPTS_JS", AGENT_PROMPTS_JS),
            ("RUNNERS_JS", RUNNERS_JS),
            ("SESSION_JS", SESSION_JS),
            ("WORKSPACE_JS", WORKSPACE_JS),
            ("SIDEBAR_RESIZE_JS", SIDEBAR_RESIZE_JS),
        ];

        for (name, content) in files {
            assert!(
                !content.contains("fetch('/api"),
                "{name} contains raw fetch('/api"
            );
            assert!(
                !content.contains("fetch(\"/api"),
                "{name} contains raw fetch(\"/api"
            );
            assert!(
                !content.contains("fetch(`/api"),
                "{name} contains raw fetch(`/api"
            );
            assert!(
                !content.contains("EventSource('/api"),
                "{name} contains raw EventSource('/api"
            );
            assert!(
                !content.contains("EventSource(\"/api"),
                "{name} contains raw EventSource(\"/api"
            );

            // Assert every occurrence of fetch( and new EventSource( is immediately followed by apiUrl(
            // (ignoring occurrences in // comment lines).
            for line in content.lines() {
                let trimmed = line.trim_start();
                if trimmed.starts_with("//") {
                    continue;
                }
                for (idx, _) in line.match_indices("fetch(") {
                    let after = &line[idx + "fetch(".len()..];
                    assert!(
                        after.starts_with("apiUrl("),
                        "{name}: fetch( not followed by apiUrl(: {line}"
                    );
                }
                for (idx, _) in line.match_indices("new EventSource(") {
                    let after = &line[idx + "new EventSource(".len()..];
                    assert!(
                        after.starts_with("apiUrl("),
                        "{name}: new EventSource( not followed by apiUrl(: {line}"
                    );
                }
            }
        }

        assert!(
            APP_JS.contains("window.dmuxaiApiUrl = apiUrl"),
            "APP_JS must export window.dmuxaiApiUrl = apiUrl"
        );
    }

    // TC-1985 (FR-1985): session gate banner assets
    #[test]
    fn session_gate_banner_assets() {
        assert!(SESSION_JS.contains("session-gate-banner"));
        assert!(SESSION_JS.contains("graph_continue"));
        assert!(SESSION_JS.contains("graph_cancel"));
        assert!(SESSION_JS.contains("Waiting for approval: "));
        assert!(SESSION_JS.contains("Continue"));
        assert!(SESSION_JS.contains("Cancel graph"));
        assert!(SESSION_JS.contains("waiting_gate_node"));
        assert!(SESSION_CSS.contains(".session-gate-banner"));
        assert!(SESSION_CSS.contains(".session-gate-continue"));
        assert!(SESSION_CSS.contains(".session-gate-cancel"));
        let banner_builder_js = js_between(
            SESSION_JS,
            "ui.gateBanner = el('div', 'session-gate-banner')",
            "var form = el('div'",
        );
        assert!(
            !banner_builder_js.contains("innerHTML"),
            "session gate banner builder must not use innerHTML"
        );
        let banner_render_js = js_between(
            SESSION_JS,
            "function renderGateBanner",
            "function renderChatAux",
        );
        assert!(
            !banner_render_js.contains("innerHTML"),
            "session gate banner render must not use innerHTML"
        );
    }

    #[test]
    fn tc_2302_api_url_carries_ws() {
        assert!(
            APP_JS.contains("dmuxaiApiUrlFor"),
            "APP_JS must contain dmuxaiApiUrlFor"
        );
        assert!(
            APP_JS.contains("get('ws')"),
            "APP_JS must contain get('ws')"
        );

        let assets = [
            ("APP_JS", APP_JS),
            ("DOCS_JS", DOCS_JS),
            ("SESSION_JS", SESSION_JS),
            ("WORKSPACE_JS", WORKSPACE_JS),
            ("SKILLS_JS", SKILLS_JS),
            ("AGENT_PROMPTS_JS", AGENT_PROMPTS_JS),
            ("RUNNERS_JS", RUNNERS_JS),
            ("MEMORY_JS", MEMORY_JS),
        ];

        for (name, content) in assets {
            assert!(
                !content.contains("apiUrl('/api/events') +"),
                "{name} must not contain apiUrl('/api/events') +"
            );
        }
    }

    #[test]
    fn tc_2306_switch_in_process_navigates() {
        assert!(
            WORKSPACE_JS.contains("in_process"),
            "WORKSPACE_JS must contain 'in_process'"
        );
        assert!(
            WORKSPACE_JS.contains("searchParams"),
            "WORKSPACE_JS must contain 'searchParams'"
        );
        assert!(
            WORKSPACE_JS.contains("dmuxaiApiUrlFor"),
            "WORKSPACE_JS must contain 'dmuxaiApiUrlFor'"
        );
        assert!(
            WORKSPACE_JS.contains("newConversation"),
            "WORKSPACE_JS must contain 'newConversation'"
        );
        assert!(
            SESSION_JS.contains("conversation: c.id"),
            "SESSION_JS must contain 'conversation: c.id'"
        );
    }

    #[test]
    fn tc_2307_sidebar_marks_open_and_running_folders() {
        assert!(
            SESSION_JS.contains("/api/workspaces"),
            "SESSION_JS must contain /api/workspaces"
        );
        assert!(
            SESSION_JS.contains("sessions-group-open"),
            "SESSION_JS must contain sessions-group-open"
        );
        assert!(
            SESSION_JS.contains("sessions-group-running"),
            "SESSION_JS must contain sessions-group-running"
        );
        assert!(
            SESSION_JS.contains("running in this folder"),
            "SESSION_JS must contain running in this folder"
        );
    }

    #[test]
    fn tc_2308_sidebar_new_in_folder() {
        assert!(
            SESSION_JS.contains("sessions-group-new"),
            "SESSION_JS must contain sessions-group-new"
        );
        assert!(
            SESSION_JS.contains("newConversation: true"),
            "SESSION_JS must contain newConversation: true"
        );
        assert!(
            SESSION_CSS.contains(".sessions-group-new"),
            "SESSION_CSS must contain .sessions-group-new"
        );
    }

    #[test]
    fn tc_2310_quit_confirms_running_folders() {
        assert!(
            SESSION_JS.contains("Turns are still running in: "),
            "SESSION_JS must contain Turns are still running in: "
        );
        assert!(
            SESSION_JS.contains("Quitting stops them."),
            "SESSION_JS must contain Quitting stops them."
        );
    }

    #[test]
    fn tc_2311_sidebar_close_folder() {
        assert!(
            SESSION_JS.contains("sessions-group-close"),
            "SESSION_JS must contain sessions-group-close"
        );
        assert!(
            SESSION_JS.contains("/close"),
            "SESSION_JS must contain /close"
        );
        assert!(
            SESSION_JS.contains("force: true"),
            "SESSION_JS must contain force: true"
        );
        assert!(
            SESSION_CSS.contains(".sessions-group-close"),
            "SESSION_CSS must contain .sessions-group-close"
        );
    }

    // TC-2265 (FR-2262)
    #[test]
    fn tc_2265_docs_js_diff_view_uses_text_nodes() {
        assert!(DOCS_JS.contains("'/api/docs/diff?path=' + encodeURIComponent"));
        assert!(DOCS_JS.contains("dmuxai-doc-diff-toggle"));
        assert!(DOCS_JS.contains("doc-diff"));
        let diff_js = js_between(DOCS_JS, "function showDiff()", "function downloadAnchor()");
        assert!(
            !diff_js.contains("innerHTML"),
            "showDiff function must not use innerHTML"
        );
    }

    #[test]
    fn tc_2360_run_controls_grouped() {
        assert!(
            SESSION_JS.contains("session-run-controls"),
            "SESSION_JS must contain session-run-controls"
        );
        assert!(
            SESSION_CSS.contains(".session-run-controls"),
            "SESSION_CSS must contain .session-run-controls"
        );
        assert!(
            SESSION_CSS.contains("flex-wrap: nowrap"),
            "run controls stay on one row"
        );
        assert!(
            SESSION_JS.contains("select.setAttribute('aria-label', label)"),
            "route select uses an aria-label instead of a stacked label"
        );
        assert!(
            !SESSION_JS.contains("el('span', 'field-label', label)"),
            "route label is not stacked above the select"
        );
        assert!(
            SESSION_JS.contains("runControls.appendChild(ui.route.parentNode)"),
            "route selector stays in the run-controls row"
        );
        assert!(
            SESSION_JS.contains("root.appendChild(runControls)"),
            "run controls are appended to root above the prompt form"
        );
        assert!(
            !SESSION_JS.contains("composerTop.appendChild(runControls)"),
            "run controls are not appended inside composerTop"
        );
    }

    // TC-4410
    #[test]
    fn tc_4410_run_controls_above_prompt() {
        let run_idx = SESSION_JS
            .find("root.appendChild(runControls)")
            .expect("SESSION_JS must append runControls to root");
        let form_idx = SESSION_JS
            .find("root.appendChild(form)")
            .expect("SESSION_JS must append form to root");
        assert!(
            run_idx < form_idx,
            "runControls must be appended to root above form"
        );
        assert!(
            !SESSION_JS.contains("composerTop.appendChild(runControls)"),
            "runControls must not be appended inside composerTop"
        );
        assert!(
            SESSION_CSS.contains(".session-input { width: 100%;"),
            "textarea must span the full width of the prompt box"
        );
        assert!(
            !SESSION_CSS.contains(".session-composer-top .session-input"),
            "in-box shrinking textarea override must be removed"
        );
        assert!(
            !SESSION_CSS.contains("min-height: 1.6rem"),
            "old single-line min-height must be raised"
        );
        let aligned_run_controls = SESSION_CSS
            .split(".session-run-controls {")
            .skip(1)
            .filter_map(|s| s.split('}').next())
            .any(|rule| {
                rule.contains("calc(100% - 2rem)") && rule.contains("calc(var(--chat-col) - 2rem)")
            });
        assert!(
            aligned_run_controls,
            "run controls row must align with the prompt box column"
        );
    }

    #[test]
    fn tc_2361_collapsed_shows_agent_and_model() {
        assert!(
            SESSION_JS.contains("span.textContent = label + model;"),
            "agent picker shows agent and model"
        );
        assert!(
            SESSION_JS.contains("ui.agentPicker.title = label + model;"),
            "picker title is the full agent · model text"
        );
        assert!(
            SESSION_JS.contains("session-agent-picker-label"),
            "label lives in an inner span so the ellipsis can show"
        );
        assert!(SESSION_CSS.contains(".session-agent-picker-label"));
        assert!(SESSION_CSS.contains("text-overflow: ellipsis"));
        assert!(SESSION_CSS.contains("max-width: 18rem"));
    }

    #[test]
    fn tc_2362_effort_only_when_supported() {
        assert!(
            SESSION_JS.contains("if (efforts.length)"),
            "effort only when supported"
        );
        assert!(
            SESSION_JS.contains("menuEfforts("),
            "menuEfforts filters efforts"
        );
    }

    #[test]
    fn tc_2363_unavailable_disabled_with_tooltip() {
        assert!(
            SESSION_JS.contains("row.disabled = true; row.title = unavailable;"),
            "unavailable agent row is disabled with a title"
        );
        assert!(
            SESSION_JS.contains("agent.available === false"),
            "missing or uninstalled agents use the snapshot available flag"
        );
        assert!(
            SESSION_JS.contains("agent.allowed === false"),
            "disallowed agents stay visible and disabled"
        );
        assert!(
            APP_JS.contains("src.available === false"),
            "to-do runner select reads availability"
        );
        assert!(
            APP_JS.contains("opt.disabled = true; opt.title = unavailable;"),
            "to-do runner option is disabled with the reason in title"
        );
        assert!(
            SESSION_JS.contains("agent.unavailable_reason"),
            "tooltip uses the snapshot unavailable_reason"
        );
        assert!(SESSION_JS.contains("not allowed by runner policy"));
        assert!(APP_JS.contains("src.unavailable_reason"));
        assert!(APP_JS.contains("not allowed by runner policy"));
        assert!(!SESSION_JS.contains("agent.installed"));
        assert!(!SESSION_JS.contains("agent.missing"));
        assert!(!APP_JS.contains("src.installed"));
        assert!(!APP_JS.contains("src.missing"));
    }

    #[test]
    fn tc_2364_settings_shared_classes() {
        assert!(
            APP_CSS.contains(".settings-group"),
            "APP_CSS must contain .settings-group"
        );
        assert!(
            APP_CSS.contains(".settings-row"),
            "APP_CSS must contain .settings-row"
        );
        assert!(
            MEMORY_JS.contains("settings-group"),
            "MEMORY_JS uses settings-group"
        );
        assert!(
            MEMORY_JS.contains("settings-row-label"),
            "memory label sits in settings-row-label"
        );
        assert!(
            MEMORY_JS.contains("settings-row-hint"),
            "memory hint sits under the label"
        );
        assert!(
            MEMORY_JS.contains("hintEl.title = hint"),
            "settings-row-hint title is the full hint text"
        );
        assert!(MEMORY_JS.contains("Where the entry is saved"));
        assert!(MEMORY_JS.contains("One fact per entry"));
        assert!(
            APP_CSS.contains(".memory-popover .memory-controls.settings-group > .settings-row"),
            "memory row layout beats older panel styles"
        );
        let copy_at = APP_CSS
            .find(".memory-popover .settings-row > .settings-row-copy {")
            .expect("memory copy column rule");
        let copy_rule = &APP_CSS[copy_at..];
        let copy_end = copy_rule.find('}').expect("copy rule end");
        let copy_body = &copy_rule[..copy_end];
        assert!(
            copy_body.contains("flex: 0 0 auto"),
            "copy column does not shrink"
        );
    }

    #[test]
    fn tc_2365_long_help_info_tooltip() {
        assert!(
            APP_CSS.contains(".settings-info"),
            "APP_CSS must contain .settings-info"
        );
        assert!(APP_CSS.contains("cursor: help;"), "info tooltip cursor");
        assert!(
            SKILLS_JS.contains("settings-info"),
            "skills panel uses the info tooltip"
        );
        assert!(
            SKILLS_JS.contains("info.title = help"),
            "info tooltip title holds the long help text"
        );
        assert!(
            SKILLS_JS.contains("info.setAttribute('aria-label', help)"),
            "info tooltip has an aria-label"
        );
    }

    #[test]
    fn tc_2366_button_system() {
        assert!(
            APP_CSS.contains(".btn-secondary"),
            "APP_CSS must contain .btn-secondary"
        );
        assert!(
            APP_CSS.contains(".btn-danger"),
            "APP_CSS must contain .btn-danger"
        );
        assert!(
            APP_CSS.contains(".btn:focus-visible"),
            "APP_CSS must contain .btn:focus-visible"
        );
        assert!(
            APP_CSS.contains(":disabled"),
            "APP_CSS must contain disabled style"
        );
    }

    #[test]
    fn tc_2367_busy_state() {
        assert!(MEMORY_JS.contains("Saving…"), "busy text Saving…");
        assert!(APP_CSS.contains(".is-busy"), "busy class");
    }

    #[test]
    fn tc_2368_inline_confirm() {
        assert!(APP_JS.contains("Confirm"), "APP_JS must contain Confirm");
        assert!(APP_JS.contains("Cancel"), "APP_JS must contain Cancel");
        assert!(
            APP_JS.contains("btn-danger btn-confirm"),
            "to-do Confirm uses the filled danger class"
        );
        assert!(
            APP_CSS.contains(".btn-danger.btn-confirm"),
            "filled danger confirm style exists"
        );
        assert!(
            APP_CSS.contains("background: #c62828;"),
            "confirm button is a filled danger color"
        );
        assert!(
            APP_CSS.contains("color: #ffffff;"),
            "confirm label is white"
        );
    }

    #[test]
    fn tc_2369_keyboard_and_a11y() {
        assert!(APP_CSS.contains("prefers-reduced-motion"), "reduced motion");
        assert!(SESSION_JS.contains("aria-label"), "aria labels");
    }

    // TC-2420 / FR-2420: dashboard node detail shows tool activity.
    #[test]
    fn tc_2420_node_detail_shows_tool_activity() {
        assert!(
            APP_JS.contains("detail.activity"),
            "app.js must read detail.activity"
        );
        assert!(
            APP_JS.contains("activity.duration_ms"),
            "elapsed duration from activity"
        );
        assert!(APP_JS.contains("slice(-3)"), "last 3 output lines");
        assert!(APP_JS.contains("120"), "120 char cap for tool summary");
        assert!(APP_CSS.contains(".activity-tool"), "activity tool style");
    }

    // TC-2422 / FR-2422: running node stall marker.
    #[test]
    fn tc_2422_running_node_stall_marker() {
        assert!(APP_JS.contains("no new output for"), "stall marker text");
        assert!(APP_JS.contains("last_update_ms"), "last update timestamp");
        assert!(APP_JS.contains("5 * 60 * 1000"), "5 minute threshold");
        assert!(
            APP_CSS.contains(".stall-marker"),
            "muted stall marker style"
        );
    }

    // TC-2840 / FR-2840: top status pill reads headless summary exported by runs.js.
    #[test]
    fn tc_2840_status_pill_reads_headless_summary() {
        assert!(APP_JS.contains("dmuxaiHeadlessRunsSummary"));
        assert!(APP_JS.contains("dmuxaiRefreshRunStatus"));
        assert!(RUNS_JS.contains("window.dmuxaiHeadlessRunsSummary"));
        assert!(RUNS_JS.contains("dmuxaiRefreshRunStatus"));
    }

    // TC-2841 / FR-2841: [hidden] beats display rules on runs detail graph section.
    #[test]
    fn tc_2841_hidden_beats_display_rules() {
        assert!(APP_CSS.contains(".runs-graph-section[hidden]"));
        assert!(APP_CSS.contains("display: none !important;"));
    }

    // TC-2845 / FR-2845: human-readable status label map and raw data-status attribute.
    #[test]
    fn tc_2845_status_label_map() {
        assert!(RUNS_JS.contains("Awaiting approval"));
        assert!(RUNS_JS.contains("Process exit"));
        assert!(RUNS_JS.contains("data-status"));
        let runs_css = APP_CSS
            .split("/* FR-2811..FR-2814: headless runs center view */")
            .nth(1)
            .expect("runs css section");
        assert!(!runs_css.contains("text-transform: lowercase;"));
    }

    // TC-3122 / FR-3122: board markup, toggle, lanes, decision cards.
    #[test]
    fn tc_3122_board_view_markup_toggle_lanes_and_decision_cards() {
        assert!(INDEX_HTML.contains("id=\"board-toggle\""));
        assert!(INDEX_HTML.contains("data-view=\"board\""));
        assert!(INDEX_HTML.contains("id=\"board\""));
        assert!(INDEX_HTML.contains("board-my-decisions"));
        assert!(INDEX_HTML.contains("id=\"board-kanban\""));
        assert!(BOARD_JS.contains("'board-lane-' + laneId"));
        assert!(BOARD_JS.contains("Approve"));
        assert!(BOARD_JS.contains("Request changes"));
        assert!(BOARD_JS.contains("Reject"));
        assert!(BOARD_JS.contains("boardUpdateBadge"));
        assert!(BOARD_JS.contains("badge.textContent"));
        assert!(INDEX_HTML.contains("/assets/board.js"));
        assert!(INDEX_HTML.contains("/assets/board.css"));
    }

    // TC-3825 / FR-3825: the board modal renders a "Work session" section
    // (newest first) with Run, Graph, Open in Chat (--web only) and MD links,
    // built with textContent and href-less buttons so no token leaks into a link.
    #[test]
    fn tc_3825_board_work_session_section() {
        let start = BOARD_JS
            .find("function boardRenderWorkSession")
            .expect("work session renderer");
        let end = BOARD_JS[start..]
            .find("\nfunction boardRenderDrawer")
            .map(|i| start + i)
            .expect("renderer end");
        let section = &BOARD_JS[start..end];
        assert!(section.contains("'Work session'"));
        assert!(section.contains("item.sessions.slice().reverse()"));
        assert!(section.contains("'Run'") && section.contains("window.dmuxaiOpenRun"));
        assert!(section.contains("'Graph'") && section.contains("window.dmuxaiShowGraphRun"));
        assert!(section.contains("'Open in Chat'"));
        assert!(section.contains("link.conversation_id && boardLaunchAllowed"));
        assert!(section.contains("if (link.run_id)") && section.contains("if (link.graph_id)"));
        assert!(section.contains("window.dmuxaiOpenMdViewer"));
        assert!(section.contains("boardAgeMs("));
        for forbidden in ["innerHTML", "insertAdjacentHTML", "href", "token"] {
            assert!(
                !section.contains(forbidden),
                "work session uses {forbidden}"
            );
        }
        assert!(BOARD_JS.contains("boardRenderWorkSession(drawer, item);"));
        assert!(BOARD_JS.contains("prepare_open_conversation"));
        assert!(BOARD_JS.contains("switcher(workspace, { conversation: conversation })"));
        assert!(RUNS_JS.contains("window.dmuxaiOpenRun = function"));
        assert!(BOARD_CSS.contains(".board-work-session-list"));
        assert!(BOARD_CSS.contains(".board-session-link"));
    }

    // TC-3836 / FR-3836: the chat selector offers auto/fresh/off, is shown
    // only with a work session in `--web`, sends `resume` with plain asks and
    // the answer shows the mode used.
    #[test]
    fn tc_3836_board_chat_resume_selector() {
        for (value, label) in [
            ("auto", "Work session (auto)"),
            ("fresh", "Fresh with summary"),
            ("off", "Item only"),
        ] {
            assert!(
                BOARD_JS.contains(&format!("['{value}', '{label}']")),
                "missing option {value}"
            );
        }
        assert!(BOARD_JS.contains("resumeSel.id = 'board-chat-resume';"));
        assert!(
            BOARD_JS
                .contains("resumeSel.hidden = !(boardLaunchAllowed && boardHasWorkSession(item));")
        );
        assert!(BOARD_JS.contains("link.kind === 'run' && !!link.conversation_id"));
        assert!(BOARD_JS.contains(
            "if (!draft && !revise && resumeSel && !resumeSel.hidden) { askBody.resume = resumeSel.value; }"
        ));
        assert!(BOARD_JS.contains("(native|summary) resume"));
        assert!(BOARD_JS.contains("'board-chat-mode'"));
        assert!(BOARD_CSS.contains(".board-chat-resume[hidden]"));
        assert!(BOARD_CSS.contains(".board-chat-mode"));
    }

    // TC-3840 / FR-3840, FR-3841, FR-3842, FR-3844, NFR-3840: the viewer docks
    // a chat only for links inside the open item modal in `--web` (board.js
    // context hook); it has the item's thread messages about the path, a
    // textarea, Ask/Edit (default Ask), the FR-3836 resume selector and Send
    // (Ctrl/Cmd+Enter); Send posts `file` (+ `mode: "edit"` with the human
    // header); the poll runs only while an answer is pending and stops when
    // the viewer closes; an edit reloads the file; only the server HTML uses
    // innerHTML.
    #[test]
    fn tc_3840_md_viewer_chat_panel() {
        let ctx_fn = js_between(
            BOARD_JS,
            "window.dmuxaiMdViewerItemContext",
            "function boardRenderWorkSession",
        );
        assert!(ctx_fn.contains("if (!boardLaunchAllowed || !boardSelectedId"));
        assert!(ctx_fn.contains("trigger.closest('#board-drawer')"));
        assert!(ctx_fn.contains("resumeOptions: BOARD_CHAT_RESUME_OPTIONS"));
        assert!(ctx_fn.contains("hasWorkSession: boardHasWorkSession(item)"));
        assert!(ctx_fn.contains("fetchJson: boardFetchJson"));

        assert!(MD_VIEWER_JS.contains("window.dmuxaiMdViewerItemContext(trigger)"));
        assert!(MD_VIEWER_JS.contains("if (ctx) { mountChat(ctx); }"));
        assert!(MD_VIEWER_JS.contains("panel.id = 'md-viewer-chat';"));
        assert!(MD_VIEWER_JS.contains("input.id = 'md-viewer-chat-input';"));
        assert!(MD_VIEWER_JS.contains("'Ask'") && MD_VIEWER_JS.contains("'Edit'"));
        assert!(MD_VIEWER_JS.contains("mode: 'ask',"));
        assert!(MD_VIEWER_JS.contains("resumeSel.hidden = !ctx.hasWorkSession;"));
        assert!(MD_VIEWER_JS.contains("e.key === 'Enter' && (e.ctrlKey || e.metaKey)"));
        assert!(
            MD_VIEWER_JS
                .contains("candidates.some(function (c) { return m.text.indexOf(c) !== -1; })")
        );

        let send_fn = js_between(MD_VIEWER_JS, "function chatSend", "function mountChat");
        assert!(send_fn.contains("var body = { text: text, file: currentPath };"));
        assert!(send_fn.contains("if (edit) { body.mode = 'edit'; }"));
        assert!(send_fn.contains("'/ask', body, edit)"));
        let fetch_fn = js_between(
            BOARD_JS,
            "function boardFetchJson",
            "function boardBasename",
        );
        assert!(fetch_fn.contains("if (humanAction === true)"));
        assert!(fetch_fn.contains("headers['X-Dmuxai-Human'] = '1';"));

        let close_fn = js_between(MD_VIEWER_JS, "function closeViewer", "function showStatus");
        assert!(close_fn.contains("teardownChat();"));
        let poll_fn = js_between(MD_VIEWER_JS, "function startChatPoll", "function chatSend");
        assert!(
            poll_fn.contains("chat !== state || !backdrop || backdrop.hidden || !state.pending")
        );
        assert!(MD_VIEWER_JS.contains("CHAT_POLL_MS = 3000"));
        assert!(!MD_VIEWER_JS.contains("EventSource"));
        assert!(MD_VIEWER_JS.contains("if (wasEdit && currentPath) { loadFile(currentPath); }"));
        assert_eq!(MD_VIEWER_JS.matches("innerHTML").count(), 1);

        assert!(BOARD_CSS.contains(".md-viewer-chat {"));
        assert!(BOARD_CSS.contains(".md-viewer-card.md-viewer-with-chat"));
        assert!(BOARD_CSS.contains("border-top: 1px solid var(--line);"));
    }

    // TC-3123 / FR-3123: drawer plan edit, chat, stale approve notice.
    #[test]
    fn tc_3123_board_drawer_plan_edit_chat_and_stale_approve_conflict() {
        assert!(INDEX_HTML.contains("id=\"board-drawer\""));
        assert!(BOARD_JS.contains("board-plan-steps"));
        assert!(BOARD_JS.contains("board-save-plan"));
        assert!(BOARD_JS.contains("board-add-step"));
        assert!(BOARD_JS.contains("/plan"));
        assert!(BOARD_JS.contains("board-chat-input"));
        assert!(BOARD_JS.contains("board-chat-send"));
        assert!(BOARD_JS.contains("plan_hash"));
        assert!(BOARD_JS.contains("Plan changed"));
        assert!(BOARD_JS.contains("previous_steps"));
        assert!(BOARD_JS.contains("Send answer"));
        assert!(BOARD_JS.contains("window.confirm"));
        assert!(BOARD_JS.contains("No decision yet"));
        assert!(BOARD_JS.contains("board-plan-table-wrap"));
        assert!(BOARD_JS.contains("boardOnBodyClick"));
        assert!(BOARD_JS.contains(".board-card, .board-decision-card, #board-drawer"));
    }

    // TC-3124 / FR-3124: board SSE only while the view is visible.
    #[test]
    fn tc_3124_board_stream_only_while_visible() {
        assert!(BOARD_JS.contains("dmuxai:center-view"));
        assert!(BOARD_JS.contains("boardOpenStream"));
        assert!(BOARD_JS.contains("boardCloseStream"));
        assert!(BOARD_JS.contains("boardUiOpen"));
        assert!(BOARD_JS.contains("dmuxaiOpenEventSource"));
    }

    // TC-3125 / FR-3125: no innerHTML, no token literal, no-store assets.
    #[test]
    fn tc_3125_board_assets_no_innerhtml_no_token() {
        assert!(!BOARD_JS.contains("innerHTML"));
        assert!(!BOARD_JS.contains("token="));
        assert!(BOARD_JS.contains("textContent"));
        assert!(BOARD_JS.contains("Authorization"));
        let mut pos = 0usize;
        while let Some(rel) = BOARD_CSS[pos..].find("var(--") {
            let start = pos + rel + 6;
            let rest = &BOARD_CSS[start..];
            let name_end = rest.find([')', ',', ' ']).unwrap_or(rest.len());
            let name = &rest[..name_end];
            assert!(
                APP_CSS.contains(&format!("--{name}:")),
                "board.css uses var(--{name}) but app.css has no --{name}: definition"
            );
            pos = start + name_end;
        }
    }

    #[tokio::test]
    async fn tc_3125_board_assets_served_no_store() {
        let hub = DashboardHub::new(SnapshotSource::Tui, "/workspace".to_string());
        let router = build_router(hub, "testtoken123".to_string(), None);
        for path in ["/assets/board.js", "/assets/board.css"] {
            let req = axum::http::Request::builder()
                .uri(path)
                .header("Host", "localhost:7420")
                .body(axum::body::Body::empty())
                .unwrap();
            let resp = router.clone().oneshot(req).await.unwrap();
            assert_eq!(resp.status(), axum::http::StatusCode::OK);
            assert_eq!(
                resp.headers()
                    .get(axum::http::header::CACHE_CONTROL)
                    .unwrap(),
                "no-store"
            );
        }
    }

    // TC-3715 / FR-3715, FR-3714: `Plan review` badge and modal title only for
    // a needs_decision item with a plan; `Spec review` badge, section, buttons,
    // human headers and digest; inserted plan steps are marked.
    #[test]
    fn tc_3715_board_plan_and_spec_review_assets() {
        let plan_gate = BOARD_JS
            .split("function boardPlanReviewPending(item) {")
            .nth(1)
            .and_then(|rest| rest.split('}').next())
            .expect("plan review predicate");
        assert!(plan_gate.contains("item.lane === 'needs_decision'"));
        assert!(plan_gate.contains("item.plan"));
        assert!(BOARD_JS.contains("'Plan review'"));
        assert!(BOARD_JS.contains("board-review-badge-plan"));
        assert!(BOARD_JS.contains("board-plan-review-title"));
        assert!(BOARD_JS.contains("if (planReview) {"));
        assert!(BOARD_JS.contains("board-plan-approve"));
        assert!(BOARD_JS.contains("board-plan-reject"));
        assert!(BOARD_JS.contains("'added by spec-first'"));
        assert!(BOARD_JS.contains("spec_first_added"));

        let spec_gate = BOARD_JS
            .split("function boardSpecReviewPending(item) {")
            .nth(1)
            .and_then(|rest| rest.split('}').next())
            .expect("spec review predicate");
        assert!(spec_gate.contains("item.spec_review.status === 'pending'"));
        assert!(BOARD_JS.contains("'Spec review'"));
        assert!(BOARD_JS.contains("'Spec review (round '"));
        assert!(BOARD_JS.contains("'Approve spec'"));
        assert!(BOARD_JS.contains("'Request changes'"));
        assert!(BOARD_JS.contains("'Reject spec'"));
        assert!(BOARD_JS.contains("'/spec-review', body, true)"));
        assert!(BOARD_JS.contains("spec_digest: review.spec_digest"));
        assert!(BOARD_JS.contains("md-path-link"));
        assert!(BOARD_JS.contains("data-md-path"));
        assert!(BOARD_JS.contains("reload to review the new version"));
        assert!(BOARD_JS.contains("err.status === 403"));
        assert!(BOARD_CSS.contains(".board-review-badge"));
        assert!(BOARD_CSS.contains(".board-spec-review"));
    }

    // TC-3762 / FR-3762: the dashboard sends the human header for approvals
    // (and only for them), never on plain reads or saves.
    #[test]
    fn tc_3762_assets_send_human_headers_for_approvals() {
        for (name, js) in [("memory.js", MEMORY_JS), ("skills.js", SKILLS_JS)] {
            assert!(
                js.contains("headers['X-Dmuxai-Human'] = '1'"),
                "{name} must be able to send X-Dmuxai-Human"
            );
            assert!(
                js.contains("if (human === true)"),
                "{name} sends the human header only when asked"
            );
        }
        assert!(
            SKILLS_JS.contains("api('POST', '/api/skills/approve', { source: r.skill }, true)")
        );
        assert!(
            !SKILLS_JS
                .contains("api('POST', '/api/skills', { stage: entry.stage, skills: list }, true)")
        );
        assert!(MEMORY_JS.contains("api('POST', path, undefined, true)"));
        assert!(!MEMORY_JS.contains("{ text: text, target: target }, true)"));
        assert!(!MEMORY_JS.contains("api('GET', '/api/memory', undefined, true)"));
    }

    // TC-3134 / FR-3134: drawer Ask planner & Run controls, hidden in view-only serve.
    #[test]
    fn tc_3134_drawer_ask_and_run_controls_hidden_in_serve() {
        assert!(!BOARD_JS.contains("board-ask-text"));
        assert!(BOARD_JS.contains("board-chat-note-only"));
        assert!(BOARD_JS.contains("Note only (no planner answer)"));
        assert!(BOARD_JS.contains("board-ask-revise"));
        assert!(BOARD_JS.contains("board-ask-busy"));
        assert!(BOARD_JS.contains("aria-live"));
        assert!(BOARD_JS.contains("계획 수정"));
        assert!(
            BOARD_JS.contains("revise.hidden = !(boardLaunchAllowed && !!item.plan && !!text)")
        );
        assert!(BOARD_JS.contains("board-run"));
        assert!(BOARD_JS.contains("boardLaunchAllowed"));
        assert!(BOARD_JS.contains("noteLabel.hidden = !boardLaunchAllowed"));
        assert!(BOARD_JS.contains("boardIsItemRunnable"));
        assert!(BOARD_JS.contains("item.lane === 'auto'"));
        assert!(BOARD_JS.contains("item.lane === 'approved'"));
        assert!(BOARD_JS.contains("item.decision.plan_hash === item.plan.hash"));
        assert!(BOARD_JS.contains("/ask"));
        assert!(BOARD_JS.contains("/run"));
        assert!(BOARD_JS.contains("X-Dmuxai-Human"));
        assert!(BOARD_JS.contains("BOARD_MOVABLE_LANES"));
        assert!(BOARD_JS.contains("Mark checked"));
        assert!(BOARD_JS.contains("To check"));
        assert!(BOARD_JS.contains("board-mark-checked"));
        assert!(BOARD_JS.contains("/check"));
        assert!(INDEX_HTML.contains("id=\"board-notice\""));
        assert!(BOARD_JS.contains("Approved — run started"));
        assert!(BOARD_JS.contains("Approved — auto-run skipped: "));
    }

    // TC-3412 (FR-3412, FR-3413)
    #[test]
    fn tc_3412_board_detail_is_centered_modal_with_close_and_esc() {
        assert!(INDEX_HTML.contains("id=\"board-drawer\""));
        assert!(INDEX_HTML.contains("role=\"dialog\""));
        assert!(INDEX_HTML.contains("aria-modal=\"true\""));
        assert!(INDEX_HTML.contains("aria-labelledby=\"board-drawer-title\""));

        assert!(BOARD_JS.contains("board-modal-close"));
        assert!(BOARD_JS.contains("'aria-label', 'Close'"));
        assert!(BOARD_JS.contains("board-drawer-title"));
        assert!(BOARD_JS.contains("Escape"));
        assert!(BOARD_JS.contains("md-viewer-backdrop"));
        assert!(BOARD_JS.contains("board-modal-open"));
        assert!(BOARD_JS.contains("boardLastFocus"));
        assert!(BOARD_JS.contains("_boardInsideDrawer"));
        assert!(APP_JS.contains("board-drawer-wrap"));

        assert!(BOARD_CSS.contains("align-items: center"));
        assert!(BOARD_CSS.contains("justify-content: center"));
        assert!(BOARD_CSS.contains("min(1600px, 90vw)"));
        assert!(BOARD_CSS.contains("max-height: 90vh"));
        assert!(BOARD_CSS.contains("overflow: auto"));
        assert!(BOARD_CSS.contains("body.board-modal-open"));
        assert!(!BOARD_CSS.contains("justify-content: flex-end"));
        assert!(!BOARD_CSS.contains("border-left: 1px solid var(--line)"));
    }

    // TC-3418 (FR-3418, FR-3419, FR-3420)
    #[test]
    fn tc_3418_board_chat_send_asks_planner_unless_note_only() {
        assert!(!BOARD_JS.contains("board-ask-text"));
        assert!(BOARD_JS.contains("board-chat-input"));
        assert!(BOARD_JS.contains("board-chat-note-only"));
        assert!(BOARD_JS.contains("Note only (no planner answer)"));
        assert!(BOARD_JS.contains("board-ask-revise"));
        assert!(BOARD_JS.contains("board-ask-busy"));
        assert!(BOARD_JS.contains("Asking planner\\u2026"));

        let send_chat_fn = js_between(
            BOARD_JS,
            "function boardSendChat",
            "function boardOpenDrawer",
        );
        assert!(send_chat_fn.contains("board-chat-note-only"));
        assert!(send_chat_fn.contains("if (boardLaunchAllowed && !noteOnly)"));
        assert!(send_chat_fn.contains("boardAskPlanner(id, false)"));
        assert!(send_chat_fn.contains("/messages"));

        assert!(BOARD_JS.contains("계획 수정"));
        assert!(
            BOARD_JS.contains("revise.hidden = !(boardLaunchAllowed && !!item.plan && !!text)")
        );
        assert!(BOARD_JS.contains("noteLabel.hidden = !boardLaunchAllowed"));
        assert!(BOARD_JS.contains("boardAskPlanner(item.id, true)"));
    }

    // TC-3865 / SPEC-board-intake FR-3865, FR-3862: "New task" button + form
    // (title, kind, workspace = current, prompt) posting to `/api/board`, hidden
    // unless launching is allowed (`serve`), and a `Planning…` card / fallback
    // warning from `item.planning`.
    #[test]
    fn tc_3865_board_new_task_form() {
        for id in [
            "board-new-task",
            "board-new-task-form",
            "board-new-title",
            "board-new-kind",
            "board-new-workspace",
            "board-new-prompt",
            "board-new-submit",
        ] {
            assert!(
                INDEX_HTML.contains(&format!("id=\"{id}\"")),
                "missing #{id}"
            );
        }
        let toolbar = INDEX_HTML
            .split("id=\"board-new-task\"")
            .nth(1)
            .and_then(|rest| rest.split('>').next())
            .expect("new task button markup");
        assert!(toolbar.contains("hidden"), "New task must start hidden");

        let sync = js_between(
            BOARD_JS,
            "function boardSyncNewTask",
            "function boardToggleNewTask",
        );
        assert!(sync.contains("btn.hidden = !boardLaunchAllowed"));
        let toggle = js_between(
            BOARD_JS,
            "function boardToggleNewTask",
            "function boardSubmitNewTask",
        );
        assert!(toggle.contains("dmuxaiCurrentWorkspace"));
        let submit = js_between(
            BOARD_JS,
            "function boardSubmitNewTask",
            "function boardRenderKanban",
        );
        assert!(submit.contains("boardFetchJson('POST', '/api/board', body, true)"));
        for field in ["title:", "kind:", "workspace:", "prompt:"] {
            assert!(submit.contains(field), "submit body missing {field}");
        }
        assert!(APP_JS.contains("window.dmuxaiCurrentWorkspace"));

        let label = js_between(
            BOARD_JS,
            "function boardPlanningLabel",
            "function boardAppendPlanningStatus",
        );
        assert!(label.contains("planning.state === 'planning'"));
        assert!(label.contains("Planning\\u2026"));
        assert!(label.contains("planning.warning"));
        let kanban = js_between(
            BOARD_JS,
            "function boardRenderKanban",
            "function boardRenderList",
        );
        assert!(kanban.contains("boardAppendPlanningStatus(card, item"));
        let decisions = js_between(
            BOARD_JS,
            "function boardRenderMyDecisions",
            "function boardPlanningLabel",
        );
        assert!(decisions.contains("boardAppendPlanningStatus(card, item"));
        let drawer = js_between(
            BOARD_JS,
            "function boardRenderDrawer",
            "function boardAskPlanner",
        );
        assert!(drawer.contains("boardAppendPlanningStatus(drawer, item"));
        assert!(BOARD_CSS.contains(".board-new-task-form[hidden]"));
        assert!(BOARD_CSS.contains(".board-planning-warning"));
    }

    // TC-3421 (FR-3421)
    #[test]
    fn tc_3421_readme_documents_board_chat_send() {
        let readme_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("README.md");
        let readme = std::fs::read_to_string(&readme_path).expect("README.md readable");
        assert!(readme.contains("Decision board"));
        assert!(readme.contains("Note only"));
        assert!(readme.contains("[board] planner"));
    }

    // TC-3422 (FR-3422)
    #[test]
    fn tc_3422_tokenless_board_stream_and_client_header() {
        let open_es_fn = js_between(
            APP_JS,
            "window.dmuxaiOpenEventSource",
            "window.dmuxaiWorkspaceId",
        );
        assert!(!open_es_fn.contains("|| !token"));
        assert!(open_es_fn.contains("token ?"));

        let fetch_fn = js_between(
            BOARD_JS,
            "function boardFetchJson",
            "function boardBasename",
        );
        assert!(fetch_fn.contains("X-Dmuxai-Client"));

        assert!(BOARD_JS.contains("BOARD_ASK_POLL_MS = 3000"));
        assert!(BOARD_JS.contains("BOARD_ASK_TIMEOUT_MS = 15 * 60 * 1000"));
        assert!(BOARD_JS.contains("boardStartAskPoll"));
        assert!(BOARD_JS.contains("boardStopAskPoll"));
        assert!(BOARD_JS.contains("No answer yet"));
    }

    // TC-3812 (FR-3812): Save plan starts each row from its original step, so
    // fields the table does not edit (task, sensitive, ...) survive, and new rows
    // join the first task.
    #[test]
    fn tc_3812_board_save_keeps_step_fields() {
        let collect_fn = js_between(
            BOARD_JS,
            "function boardCollectSteps",
            "function boardSavePlan",
        );
        assert!(collect_fn.contains("plan.steps"));
        assert!(collect_fn.contains("row.getAttribute('data-step-index')"));
        assert!(collect_fn.contains("original[parseInt(index, 10)]"));
        assert!(collect_fn.contains("for (var key in base)"));
        assert!(collect_fn.contains("step[key] = base[key]"));
        assert!(collect_fn.contains("tasks[0].id"));
        assert!(collect_fn.contains("step.task = firstTaskId"));
        assert!(
            !collect_fn.contains("task: null"),
            "a fresh step object must not clear the original task"
        );

        let save_fn = js_between(
            BOARD_JS,
            "function boardSavePlan",
            "function boardAddPlanStep",
        );
        assert!(save_fn.contains("boardCollectSteps(plan)"));
        assert!(save_fn.contains("boardSelectedItem.plan"));
        assert!(BOARD_JS.contains("boardSavePlan(item.id, item.plan)"));

        let render_fn = js_between(
            BOARD_JS,
            "function boardRenderPlanTable",
            "function boardCountPlannerMessages",
        );
        assert!(render_fn.contains("tr.setAttribute('data-step-index', String(i))"));
    }

    // TC-3417 (FR-3416, FR-3417)
    #[tokio::test]
    async fn tc_3417_markdown_paths_linkified_and_open_viewer() {
        assert!(MD_VIEWER_JS.contains("md-path-link"));
        assert!(MD_VIEWER_JS.contains("data-md-path"));
        assert!(MD_VIEWER_JS.contains("/api/md/view"));
        assert!(MD_VIEWER_JS.contains("aria-modal"));
        assert!(MD_VIEWER_JS.contains("dmuxaiOpenMdViewer"));
        assert!(MD_VIEWER_JS.contains("dmuxaiLinkifyMdPaths"));
        assert!(MD_VIEWER_JS.contains("createTreeWalker"));
        assert!(MD_VIEWER_JS.contains("'aria-label', 'Close'"));
        assert!(MD_VIEWER_JS.contains("link.textContent = clean"));
        // Only the server-sanitized payload.html may assign innerHTML.
        assert_eq!(MD_VIEWER_JS.matches("innerHTML").count(), 1);
        assert!(MD_VIEWER_JS.contains("bodyEl.innerHTML ="));

        let md_viewer_pos = INDEX_HTML
            .find("/assets/md-viewer.js")
            .expect("index.html must include /assets/md-viewer.js");
        let board_pos = INDEX_HTML
            .find("/assets/board.js")
            .expect("index.html must include /assets/board.js");
        assert!(md_viewer_pos < board_pos);

        assert!(BOARD_JS.contains("dmuxaiLinkifyMdPaths(summaryEl)"));
        assert!(BOARD_JS.contains("dmuxaiLinkifyMdPaths(bubble)"));
        assert!(SESSION_JS.contains("dmuxaiLinkifyMdPaths(target)"));

        let hub = DashboardHub::new(SnapshotSource::Tui, "/workspace".to_string());
        let router = build_router(hub, "testtoken123".to_string(), None);
        let req = axum::http::Request::builder()
            .uri("/assets/md-viewer.js")
            .header("Host", "localhost:7420")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get(axum::http::header::CACHE_CONTROL)
                .unwrap(),
            "no-store"
        );
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(bytes.as_ref(), MD_VIEWER_JS.as_bytes());
    }

    // TC-3871 (FR-3871, #367) + FR-3755/FR-3763 (#387): SSE EventSource uses
    // short-lived tickets instead of `?token=` in URLs, and More panels disable
    // write controls with a view-only hint.
    #[test]
    fn tc_3871_assets_use_sse_tickets_not_query_tokens() {
        assert!(APP_JS.contains("/api/sse-ticket"));
        assert!(APP_JS.contains("'ticket='"));
        assert!(!APP_JS.contains("'token='"));
        assert!(!APP_JS.contains("'?token=' + encodeURIComponent(token)"));
        assert!(!BOARD_JS.contains("token="));
        assert!(!RUNS_JS.contains("?token="));
        assert!(RUNS_JS.contains("dmuxaiOpenEventSource"));
        assert!(!ALL_PROJECTS_JS.contains("?token="));
        assert!(ALL_PROJECTS_JS.contains("dmuxaiOpenEventSource"));

        assert!(APP_JS.contains("window.dmuxaiIsViewOnly"));
        for (name, js) in [
            ("memory.js", MEMORY_JS),
            ("skills.js", SKILLS_JS),
            ("agent-prompts.js", AGENT_PROMPTS_JS),
            ("runners.js", RUNNERS_JS),
        ] {
            assert!(
                js.contains("panel-view-only"),
                "{name} must render a view-only hint"
            );
            assert!(
                js.contains("dmuxai:snapshot"),
                "{name} must react to snapshot view-only transitions"
            );
        }
    }

    // TC-833 / FR-4100 (#403): clearing #docs-filter captures and restores
    // pre-filter expansion state and resets tree._lastSig so the full tree renders.
    #[test]
    fn tc_833_docs_filter_clear_restores_tree() {
        assert!(DOCS_JS.contains("preFilterExpanded"));
        assert!(DOCS_JS.contains("tree._lastSig = null;"));
        assert!(DOCS_JS.contains("loadSidebarState().expanded"));
    }

    // TC-1511 / UX-4100 (#405): built-in skill rows render read-only with source
    // `builtin`, and an explanatory empty state appears when no [stages] skills
    // are configured (but not when the fetch failed).
    #[test]
    fn tc_1511_builtin_skill_rows_and_empty_state() {
        assert!(SKILLS_JS.contains("skills-row-builtin"));
        assert!(SKILLS_JS.contains("skills-source-badge"));
        assert!(SKILLS_JS.contains("skills-empty"));
        assert!(SKILLS_JS.contains("if (!error && !hasConfigured)"));
        assert!(SKILLS_JS.contains("grilling"));
    }

    // TC-862 / FR-4103 / UX-4103 (#407) + FR-4104 (#402) + FR-4105/FR-4106 (#408).
    #[test]
    fn tc_862_session_sidebar_and_layout_fixes_assets() {
        // #407: explicit chevron toggle button with aria-expanded; sessions-toggle
        // opens without closing an already-open sidebar; optimistic header update.
        assert!(SESSION_JS.contains("sessions-group-toggle"));
        assert!(SESSION_JS.contains("sessions-group-chevron"));
        assert!(SESSION_JS.contains("if (!sessionsOpen)"));
        assert!(SESSION_JS.contains("session.conversation_id = c.id;"));

        // #402: board-rules-panel sits before board-kanban and has sticky actions.
        let rules_pos = INDEX_HTML
            .find("id=\"board-rules-panel\"")
            .expect("board-rules-panel in index.html");
        let kanban_pos = INDEX_HTML
            .find("id=\"board-kanban\"")
            .expect("board-kanban in index.html");
        assert!(
            rules_pos < kanban_pos,
            "FR-4104: #board-rules-panel must appear before #board-kanban"
        );
        assert!(BOARD_CSS.contains(".board-rules-actions"));
        assert!(BOARD_JS.contains("scrollIntoView"));

        // #408: All projects sub-col flex column + agent-prompt-preview pre-wrap.
        assert!(APP_CSS.contains(".all-projects-sub-col"));
        assert!(APP_CSS.contains(".agent-prompt-preview"));
        assert!(APP_CSS.contains("white-space: pre-wrap;"));
    }

    // SPEC-spec-review-gate UX-4340, UX-4342 / TC-4342 (#421, #422)
    #[test]
    fn tc_4342_update_run_status_awaiting_spec_review() {
        let start = APP_JS
            .find("function updateRunStatus")
            .expect("updateRunStatus in app.js");
        let snippet = &APP_JS[start..(start + 1500).min(APP_JS.len())];
        assert!(
            snippet.contains("graphPhase === 'awaiting_spec_review'"),
            "updateRunStatus must special-case awaiting_spec_review"
        );
        assert!(
            snippet.contains("Waiting for spec review"),
            "updateRunStatus must show 'Waiting for spec review'"
        );
        assert!(SESSION_JS.contains("/api/spec-reviews/"));
        assert!(SESSION_JS.contains("chat-aux-spec-review"));
    }

    // TC-4310 (SPEC-dashboard-agent-pick FR-4310, FR-4311, FR-4314)
    #[test]
    fn tc_4310_board_and_file_chat_have_agent_picker_and_send_agent() {
        for (name, js, agent_id, model_id) in [
            ("board.js", BOARD_JS, "board-chat-agent", "board-chat-model"),
            (
                "md-viewer.js",
                MD_VIEWER_JS,
                "md-viewer-chat-agent",
                "md-viewer-chat-model",
            ),
        ] {
            assert!(js.contains(agent_id), "{name} missing {agent_id}");
            assert!(js.contains(model_id), "{name} missing {model_id}");
            assert!(
                js.contains("Planner (default)"),
                "{name} missing default option"
            );
            assert!(
                js.contains("model (default)"),
                "{name} missing model placeholder"
            );
            assert!(
                js.contains("/api/runners/status"),
                "{name} missing /api/runners/status"
            );
            assert!(
                js.contains("r.enabled === false"),
                "{name} missing enabled runner filter"
            );
            assert!(
                js.contains("dmuxai.askAgent."),
                "{name} missing localStorage key prefix"
            );
            assert!(
                js.contains("if (chosenAgent)"),
                "{name} must only send agent/model when chosen"
            );
        }
        assert!(BOARD_JS.contains("agentSel.hidden = !boardLaunchAllowed"));
        assert!(BOARD_JS.contains("modelInput.hidden = !boardLaunchAllowed"));
    }

    // TC-4315 (SPEC-dashboard-agent-pick FR-4315)
    #[test]
    fn tc_4315_quota_error_shows_pick_agent_hint() {
        let hint = "Agent unavailable (quota or login). Pick another agent and send again.";
        for (name, js) in [("board.js", BOARD_JS), ("md-viewer.js", MD_VIEWER_JS)] {
            assert!(js.contains(hint), "{name} missing quota/auth hint");
            assert!(
                js.contains("quota|rate\\s*limit|\\b429\\b|\\b401\\b|\\b403\\b|unauthorized|not logged in|sign in|login|auth"),
                "{name} missing quota/auth regex"
            );
            assert!(
                js.contains("/ask failed|error:/i"),
                "{name} missing ask-failed regex"
            );
        }
        assert!(BOARD_JS.contains("var BOARD_ASK_FAILED_RE = /ask failed|error:/i;"));
        assert!(BOARD_JS.contains(
            "lastPlanner && BOARD_ASK_FAILED_RE.test(lastPlanner) && BOARD_ASK_QUOTA_RE.test(lastPlanner)"
        ));
        assert!(MD_VIEWER_JS.contains("var ASK_FAILED_RE = /ask failed|error:/i;"));
        assert!(MD_VIEWER_JS.contains(
            "lastPlanner && ASK_FAILED_RE.test(lastPlanner) && ASK_QUOTA_AUTH_RE.test(lastPlanner)"
        ));
    }

    // TC-4316 (SPEC-dashboard-agent-pick FR-4316, NFR-4310)
    #[test]
    fn tc_4316_board_dialog_is_viewport_sized_and_scrolls_inside() {
        assert!(BOARD_CSS.contains("width: min(1600px, 90vw)"));
        assert!(BOARD_CSS.contains("height: 90vh"));
        assert!(BOARD_CSS.contains("max-height: 90vh"));
        assert!(BOARD_CSS.contains(".board-drawer-body"));
        assert!(BOARD_CSS.contains("min-height: 0"));
        assert!(BOARD_CSS.contains("overflow: auto"));
        assert!(BOARD_CSS.contains("@media (max-width: 640px)"));
        assert!(BOARD_JS.contains("board-drawer-body"));
    }

    // TC-4334 (SPEC-chat-toolbar-move FR-4334, NFR-4330; also FR-4330..FR-4333):
    // the chat header row holds Cancel and ⋯ only; New and Quit moved out; the
    // moved controls are disabled in view-only; the parity ids still exist.
    #[test]
    fn tc_4334_chat_toolbar_moved_markup() {
        let bar = js_between(
            SESSION_JS,
            "var actions = el('div', 'session-actions');",
            "root.appendChild(bar);",
        );
        assert!(bar.contains("ui.more.id = 'session-more';"));
        assert!(bar.contains("'aria-label', 'More chat actions'"));
        assert!(bar.contains("'aria-haspopup', 'menu'"));
        assert!(bar.contains("'aria-expanded', 'false'"));
        assert!(bar.contains("ui.moreMenu.id = 'session-more-menu';"));
        assert!(bar.contains("ui.moreMenu.setAttribute('role', 'menu');"));
        assert!(bar.contains("[ui.cancel, more].forEach"));
        for item in [
            "moreItem('Status', 'status', function",
            "moreItem('Details', 'details', function",
            "moreItem('Share', 'share', function",
            "moreItem('Commands (Ctrl+K)', null, function",
        ] {
            assert!(bar.contains(item), "{item}");
        }
        assert!(!bar.contains("button('New'"));
        assert!(!bar.contains("button('Quit'"));
        assert!(!SESSION_JS.contains("ui.newConv"));
        assert!(SESSION_JS.contains("b.setAttribute('role', 'menuitem');"));
        assert!(bar.contains("ui.quit = document.getElementById('settings-quit');"));
        assert!(bar.contains("ui.quit.addEventListener('click', quitDmuxai)"));
        assert!(SESSION_JS.contains("'/quit': function () { ui.quit.click(); }"));
        assert!(SESSION_JS.contains(
            "[ui.status, ui.details, ui.share, ui.palette, ui.quit, ui.send].forEach(function (b) {\n      if (b) { b.disabled = viewOnly; }"
        ));
        assert!(SESSION_JS.contains("ui.sessionsNew.disabled = viewOnly"));
        assert!(SESSION_JS.contains("ui.details.classList.toggle('btn-on'"));

        let general_at = INDEX_HTML.find("id=\"settings-panel-general\"").unwrap();
        let general_end = general_at
            + INDEX_HTML[general_at..]
                .find("id=\"settings-panel-agent-picks\"")
                .unwrap();
        let general = &INDEX_HTML[general_at..general_end];
        assert!(general.contains("Quit dmuxai"));
        assert!(general.contains(
            "<button id=\"settings-quit\" type=\"button\" class=\"btn btn-danger\" data-parity=\"quit\">Quit</button>"
        ));
        assert!(INDEX_HTML.contains("data-parity=\"new\">+ New conversation</button>"));
        let heading = INDEX_HTML.find("class=\"sessions-heading\"").unwrap();
        let new_btn = INDEX_HTML.find("id=\"sessions-new\"").unwrap();
        let filter = INDEX_HTML.find("class=\"sessions-toolbar\"").unwrap();
        assert!(heading < new_btn && new_btn < filter);
        assert_eq!(INDEX_HTML.matches("data-parity=\"new\"").count(), 1);
        assert!(DOCS_CSS.contains(".sessions-new-row .sessions-new"));
        assert!(SESSION_CSS.contains(".session-more-menu[hidden]"));

        for control in ["new", "status", "details", "share", "quit"] {
            assert!(
                crate::web::parity::dashboard_has_control(SESSION_JS, APP_JS, INDEX_HTML, control),
                "parity control {control}"
            );
        }
    }

    // TC-4603 / UX-4600: Board lists pending spec reviews, including orphans.
    #[test]
    fn tc_4603_board_orphan_spec_review_assets() {
        assert!(BOARD_JS.contains("'/api/spec-reviews?scope=all'"));
        assert!(BOARD_JS.contains("'/api/spec-reviews/'"));
        assert!(BOARD_JS.contains("'Orphaned'"));
        assert!(BOARD_JS.contains("'Dismiss'"));
        assert!(BOARD_JS.contains("The run is gone; approving would not restart it"));
        assert!(BOARD_JS.contains("No items need your decision"));
        let render = BOARD_JS
            .split("function boardRenderMyDecisions")
            .nth(1)
            .expect("my decisions");
        let reviews_at = render.find("boardPendingSpecReviews").expect("reviews");
        let empty_at = render
            .find("No items need your decision")
            .expect("empty state");
        assert!(reviews_at < empty_at);
        assert!(render.contains("if (!any)"));
        assert!(BOARD_CSS.contains(".board-review-badge-orphaned"));
        assert!(BOARD_JS.contains("var BOARD_SPEC_POLL_MS = 15000;"));
        assert!(BOARD_JS.contains("document.hidden"));
        assert!(BOARD_JS.contains("setInterval(boardPollSpecReviews, BOARD_SPEC_POLL_MS)"));
        assert!(BOARD_JS.contains("data-review-id"));
        assert!(BOARD_JS.contains("board-spec-review-card-"));
        assert!(RUNS_JS.contains("Open in Board"));
        assert!(RUNS_JS.contains("Waiting for spec review"));
        assert!(INDEX_HTML.contains(
            "id=\"sessions-toggle-badge\" class=\"board-badge view-indicator\" aria-hidden=\"true\" hidden"
        ));
        assert!(BOARD_JS.contains("getElementById('sessions-toggle-badge')"));
        assert!(BOARD_JS.contains("'Sessions, '"));
        let sig = BOARD_JS
            .split("function boardSpecReviewSig")
            .nth(1)
            .expect("review sig");
        let sig_fn = sig
            .split("function boardPollSpecReviews")
            .next()
            .expect("poll");
        assert!(sig_fn.contains("rec.orphaned"), "{sig_fn}");
        assert!(BOARD_JS.contains(".board-decision-card[data-item-id]"));
        assert!(BOARD_JS.contains("rec.board_item_id"));
        assert!(RUNS_JS.contains("dmuxaiQueueSpecReviewFocus(rec.review_id, rec.board_item_id)"));
    }

    // TC-4604 / FR-4603, UX-4601: Request changes opens Chat and uses the composer.
    #[test]
    fn tc_4604_spec_change_request_uses_composer() {
        assert!(SESSION_JS.contains("window.dmuxaiSpecChangeRequest"));
        assert!(BOARD_JS.contains("window.dmuxaiSpecChangeRequest"));
        assert!(APP_JS.contains("window.dmuxaiShowChat"));
        assert!(SESSION_JS.contains("dmuxaiShowChat"));
        assert!(SESSION_JS.contains("Cancel spec change request"));
        assert!(SESSION_JS.contains("Describe what to change in the spec..."));
        assert!(SESSION_JS.contains("Requested spec changes (round "));
        assert!(SESSION_JS.contains("Waiting for the revised spec."));
        assert!(SESSION_JS.contains("Request changes needs feedback."));
        assert!(SESSION_JS.contains("session-spec-change-chip"));
        assert!(SESSION_CSS.contains(".session-spec-change-chip"));
        assert!(SESSION_CSS.contains(".session-spec-change-chip[hidden]"));
        assert!(SESSION_JS.contains("verdict: 'request_changes'"));
        assert!(SESSION_JS.contains("?scope=all"));
        assert!(SESSION_JS.contains("'X-Dmuxai-Human': '1'"));
        assert!(SESSION_JS.contains("e.key === 'Enter' && !e.shiftKey"));
        assert!(!SESSION_JS.contains("chat-aux-spec-feedback"));
        assert!(!BOARD_JS.contains("board-spec-card-feedback"));
        assert!(BOARD_JS.contains("id = 'board-spec-feedback'"));
        let card = BOARD_JS
            .split("function boardSpecReviewCardDecide")
            .nth(1)
            .expect("card decide");
        let card_fn = card
            .split("function boardAppendSpecReviewCard")
            .next()
            .expect("card fn");
        assert!(card_fn.contains("scope_all: true"));
        assert!(!card_fn.contains("textarea"), "{card_fn}");
        let row = SESSION_JS
            .split("function specReviewRow")
            .nth(1)
            .expect("spec review row");
        let row_fn = row.split("function approvalRow").next().expect("row fn");
        assert!(row_fn.contains("window.dmuxaiSpecChangeRequest"));
        assert!(row_fn.contains("scope_all: false"));
        assert!(row_fn.contains("Reject the spec?"));
        assert!(!row_fn.contains("textarea"), "{row_fn}");
        assert!(!row_fn.contains("chat-aux-spec-feedback"));
        assert!(SESSION_JS.contains("Finish or cancel the spec change request first."));
        assert!(
            SESSION_JS
                .contains("specChangeMode === mode && specChangeMode.review_id === sentReview")
        );
        assert!(SESSION_JS.matches("refusePromptDuringSpecChange()").count() >= 3);
        let action = SESSION_JS
            .split("function specReviewAction")
            .nth(1)
            .expect("specReviewAction");
        let action_fn = action
            .split("function specReviewRow")
            .next()
            .expect("action fn");
        assert!(action_fn.contains("specChangeMode.review_id === record.review_id"));
        assert!(action_fn.contains("exitSpecChangeMode(true)"));
        let transcript = SESSION_JS
            .split("function renderTranscript()")
            .nth(1)
            .expect("transcript");
        let transcript_fn = transcript
            .split("function openSessionsAndFocusFilter")
            .next()
            .expect("transcript fn");
        assert!(
            transcript_fn.contains("conversationChanged || boundToOther"),
            "{transcript_fn}"
        );
        assert!(transcript_fn.contains("specChangeMode.savedText = ''"));
        assert!(transcript_fn.contains("exitSpecChangeMode(false)"));
        assert!(!transcript_fn.contains("exitSpecChangeMode(true)"));
        let palette = SESSION_JS
            .split("function openPalette")
            .nth(1)
            .expect("palette");
        let palette_fn = palette.split("function ask(").next().expect("palette fn");
        assert!(palette_fn.contains("refusePromptDuringSpecChange()"));
    }
}
