//! Dashboard views (SPEC-dashboard-feature-coverage FR-3754,
//! SPEC-dashboard-settings-sidebar FR-4325, FR-4327).
//!
//! TC-3754 Chat button returns from every view; TC-4325 Settings panels render
//! inline and keep their view-only behaviour. Needs Chrome/Chromium and python
//! Playwright, so the tests are `#[ignore]`d (and print `SKIP`, passing,
//! without them); run with `cargo test --test web_dashboard_views -- --ignored`.

#![cfg(unix)]

mod common;

use common::{prepare, run_probe, setup_env, start_serve, start_web};

const PROBE_COMMON: &str = r##"
import json, sys
from playwright.sync_api import sync_playwright

chrome, url = sys.argv[1], sys.argv[2]

VISIBLE = """(sel) => {
  const el = document.querySelector(sel);
  if (!el || el.hidden) { return false; }
  const cs = getComputedStyle(el);
  return cs.display !== 'none' && cs.visibility !== 'hidden';
}"""

def visible(page, sel):
    return page.evaluate(VISIBLE, sel)

def open_page(p):
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={"width": 1400, "height": 900})
    page.goto(url, wait_until='domcontentloaded', timeout=20000)
    page.wait_for_selector('#session textarea.session-input', timeout=20000)
    # The view buttons are in the navigation sidebar (FR-4321); keep it open.
    if not page.locator('#sessions-sidebar.open').count():
        page.click('#sessions-toggle')
    page.wait_for_selector('#sessions-sidebar.open', timeout=5000)
    return browser, page

def open_settings(page):
    if not visible(page, '#settings'):
        page.click('#settings-toggle')
    page.wait_for_selector('#settings:not([hidden])', timeout=5000)
"##;

// TC-3754 (FR-3754)
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_3754_chat_button_returns_from_every_view() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    env.write_chat_agents_config("");
    let seeded = env.dmuxai(&["run", "seed question", "--agent", "fake"]);
    assert!(
        seeded.status.success(),
        "seed run failed: {}",
        String::from_utf8_lossy(&seeded.stderr)
    );
    let (_guard, url) = start_web(&env, &[]);

    let script = format!(
        r##"{PROBE_COMMON}
# Center views overlay the chat (position: fixed); at most one may be open.
PANELS = ['#docs', '#graph', '#board', '#runs', '#all-projects', '#settings']
# (toggle id, panel selector, Settings tab)
VIEWS = [
    ('board-toggle', '#board', False),
    ('runs-toggle', '#runs', False),
    ('diff-toggle', '#docs', False),
    ('graph-toggle', '#graph', False),
    ('all-projects-toggle', '#all-projects', False),
    ('memory-toggle', '#memory-popover', True),
    ('skills-toggle', '#skills-popover', True),
]

out = {{"views": []}}
with sync_playwright() as p:
    browser, page = open_page(p)
    page.wait_for_function(
        "() => (document.querySelector('#session')?.innerText || '').includes('seed question')",
        timeout=20000)
    out["chat_initial_pressed"] = page.get_attribute('#chat-toggle', 'aria-pressed')
    for toggle, panel, in_settings in VIEWS:
        if in_settings:
            open_settings(page)
        page.click('#' + toggle)
        page.wait_for_function(
            "(sel) => {{ const e = document.querySelector(sel); return e && !e.hidden; }}",
            arg=panel, timeout=10000)
        row = {{"toggle": toggle}}
        # A Settings tab is pressed through the Settings button.
        pressed = 'settings-toggle' if in_settings else toggle
        row["pressed_open"] = page.get_attribute('#' + pressed, 'aria-pressed')
        if in_settings:
            row["tab_selected"] = page.get_attribute('#' + toggle, 'aria-selected')
        row["chat_pressed_open"] = page.get_attribute('#chat-toggle', 'aria-pressed')
        row["panel_visible"] = visible(page, panel)
        row["visible_panels"] = [s for s in PANELS if visible(page, s)]
        page.click('#chat-toggle')
        page.wait_for_function(
            "() => document.getElementById('chat-toggle').getAttribute('aria-pressed') === 'true'",
            timeout=10000)
        row["chat_pressed_after"] = page.get_attribute('#chat-toggle', 'aria-pressed')
        row["toggle_pressed_after"] = page.get_attribute('#' + pressed, 'aria-pressed')
        row["panel_visible_after"] = visible(page, panel)
        row["visible_panels_after"] = [s for s in PANELS if visible(page, s)]
        row["session_visible_after"] = visible(page, '#session')
        row["center_class_after"] = page.evaluate("() => document.body.classList.contains('center-view-open')")
        row["focus_is_composer"] = page.evaluate(
            "() => document.activeElement && document.activeElement.matches('#session textarea.session-input')")
        row["conversation_kept"] = page.evaluate(
            "() => (document.querySelector('#session')?.innerText || '').includes('seed question')")
        out["views"].append(row)
    browser.close()
print(json.dumps(out))
"##
    );

    let result = run_probe(&python, &chrome, &script, &[&url]);
    assert_eq!(result["chat_initial_pressed"], "true", "{result}");
    let views = result["views"].as_array().expect("views");
    assert_eq!(views.len(), 7, "{result}");
    for row in views {
        // Open: the view toggle is pressed, Chat is not, and the view shows
        // (a center view alone; Memory and Skills are tabs of Settings).
        assert_eq!(row["pressed_open"], "true", "{row}");
        assert_eq!(row["chat_pressed_open"], "false", "{row}");
        assert_eq!(row["panel_visible"], true, "{row}");
        let toggle = row["toggle"].as_str().unwrap();
        let settings_tab = toggle == "memory-toggle" || toggle == "skills-toggle";
        if settings_tab {
            // Memory and Skills are tabs inside the Settings center view.
            assert_eq!(row["tab_selected"], "true", "{row}");
            assert_eq!(
                row["visible_panels"],
                serde_json::json!(["#settings"]),
                "{row}"
            );
        } else {
            assert_eq!(
                row["visible_panels"],
                serde_json::json!([format!(
                    "#{}",
                    toggle.trim_end_matches("-toggle").replace("diff", "docs")
                )]),
                "only the opened center view is visible: {row}"
            );
        }
        // Back to chat.
        assert_eq!(row["chat_pressed_after"], "true", "{row}");
        assert_eq!(row["toggle_pressed_after"], "false", "{row}");
        assert_eq!(row["panel_visible_after"], false, "{row}");
        assert_eq!(row["visible_panels_after"], serde_json::json!([]), "{row}");
        assert_eq!(row["session_visible_after"], true, "{row}");
        assert_eq!(row["center_class_after"], false, "{row}");
        assert_eq!(row["focus_is_composer"], true, "{row}");
        assert_eq!(row["conversation_kept"], true, "{row}");
    }
}

// TC-4325 (FR-4325, FR-4327)
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_4325_settings_panels_inline_and_view_only() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    env.write_chat_agents_config("");
    let (guard, url) = start_web(&env, &[]);

    let tabs = r##"
TABS = [('runners-toggle', '#runners-popover'), ('memory-toggle', '#memory-popover'),
        ('skills-toggle', '#skills-popover'), ('agent-prompts-toggle', '#agent-prompts-popover')]

def wait_panel(page, sel):
    page.wait_for_function(
        "(sel) => { const e = document.querySelector(sel); return e && !e.hidden && (e.innerText || '').trim().length > 0; }",
        arg=sel, timeout=10000)
"##;
    let script = format!(
        r##"{PROBE_COMMON}{tabs}
INLINE = """(sel) => {{
  const e = document.querySelector(sel);
  const s = document.getElementById('settings').getBoundingClientRect();
  const r = e.getBoundingClientRect();
  return {{
    in_tabpanel: !!e.closest('#settings [role="tabpanel"]'),
    position: getComputedStyle(e).position,
    inside: r.left >= s.left - 1 && r.right <= s.right + 1 && r.top >= s.top - 1,
    shown_panels: [...document.querySelectorAll('#settings [role="tabpanel"]')].filter(p => !p.hidden).length
  }};
}}"""

out = {{}}
with sync_playwright() as p:
    browser, page = open_page(p)
    open_settings(page)
    out["entries"] = {{
        t: page.locator('#' + t).is_visible() and page.locator('#' + t).is_enabled()
        for t, _ in TABS
    }}
    rows = {{}}
    for t, sel in TABS:
        page.click('#' + t)
        wait_panel(page, sel)
        row = page.evaluate(INLINE, sel)
        row["selected"] = page.get_attribute('#' + t, 'aria-selected')
        # A click elsewhere in the Settings view keeps the panel (no outside-click close).
        page.click('#settings .center-view-title')
        row["after_outside_click"] = visible(page, sel)
        rows[t] = row
    out["rows"] = rows
    page.keyboard.press('Escape')
    page.wait_for_selector('#settings', state='hidden', timeout=5000)
    out["esc_closes"] = not visible(page, '#settings')
    out["hidden_after_close"] = {{t: not visible(page, sel) for t, sel in TABS}}
    browser.close()
print(json.dumps(out))
"##
    );
    let result = run_probe(&python, &chrome, &script, &[&url]);
    for (name, ok) in result["entries"].as_object().unwrap() {
        assert_eq!(
            ok, true,
            "writable --web shows and enables {name}: {result}"
        );
    }
    for (name, row) in result["rows"].as_object().unwrap() {
        assert_eq!(row["in_tabpanel"], true, "{name} inside its tab: {result}");
        assert_ne!(row["position"], "fixed", "{name} is not floating: {result}");
        assert_eq!(row["inside"], true, "{name} within Settings: {result}");
        assert_eq!(
            row["shown_panels"], 1,
            "{name}: one panel at a time: {result}"
        );
        assert_eq!(row["selected"], "true", "{name}: {result}");
        assert_eq!(row["after_outside_click"], true, "{name}: {result}");
    }
    assert_eq!(result["esc_closes"], true, "{result}");
    for (name, hidden) in result["hidden_after_close"].as_object().unwrap() {
        assert_eq!(hidden, true, "{name} hidden with Settings closed: {result}");
    }
    drop(guard);

    // View-only `serve`: controls that change files or start agents stay hidden
    // or disabled; navigation, Settings and browser-local controls stay usable.
    let (_serve, serve_url) = start_serve(&env, &[]);
    let script = format!(
        r##"{PROBE_COMMON}{tabs}
out = {{}}
with sync_playwright() as p:
    browser, page = open_page(p)
    def state(sel):
        loc = page.locator(sel)
        if loc.count() == 0:
            return "absent"
        if not loc.is_visible():
            return "hidden"
        return "disabled" if not loc.is_enabled() else "enabled"
    out["nav"] = {{t: state('#' + t) for t in ['sessions-toggle', 'workspace-toggle', 'settings-toggle',
        'chat-toggle', 'board-toggle', 'graph-toggle', 'runs-toggle', 'diff-toggle', 'all-projects-toggle']}}
    open_settings(page)
    out["general"] = {{t: state('#' + t) for t in ['theme-select', 'accent-picker', 'accent-reset']}}
    panels = {{}}
    hints = {{}}
    for t, sel in TABS:
        page.click('#' + t)
        wait_panel(page, sel)
        page.wait_for_timeout(1200)
        panels[t] = page.evaluate('''(sel) => [...document.querySelectorAll(sel + ' button, ' + sel + ' input, ' + sel + ' textarea, ' + sel + ' select')].map(e => ({{
          tag: e.tagName, label: (e.getAttribute('aria-label') || e.textContent || e.className || '').trim().slice(0, 40),
          shown: !!(e.offsetWidth || e.offsetHeight), disabled: !!e.disabled }}))''', sel)
        hints[t] = page.evaluate('''(sel) => {{ const h = document.querySelector(sel + ' .panel-view-only'); return h && !h.hidden ? (h.textContent || '').trim() : ''; }}''', sel)
    out["panels"] = panels
    out["hints"] = hints
    out["composer_disabled"] = page.evaluate("() => {{ const t = document.querySelector('#session textarea.session-input'); return !t || t.disabled; }}")
    browser.close()
print(json.dumps(out))
"##
    );
    let view_only = run_probe(&python, &chrome, &script, &[&serve_url]);
    assert_eq!(view_only["composer_disabled"], true, "{view_only}");
    for (name, state) in view_only["nav"].as_object().unwrap() {
        assert_eq!(
            state, "enabled",
            "view-only serve keeps {name}: {view_only}"
        );
    }
    for (name, state) in view_only["general"].as_object().unwrap() {
        assert_eq!(
            state, "enabled",
            "browser-local {name} allowed: {view_only}"
        );
    }
    // FR-4327 (FR-3763, #387): every write control in the Settings panels
    // (Save/Clear/inputs/selects in System prompts, Skills, Memory and runner
    // enable switches) stays hidden or disabled in view-only `serve`, with a
    // short view-only hint.
    let mut writable = Vec::new();
    for (panel, controls) in view_only["panels"].as_object().unwrap() {
        for control in controls.as_array().unwrap() {
            let label = control["label"].as_str().unwrap_or("");
            let tag = control["tag"].as_str().unwrap_or("");
            let is_readonly_btn = tag == "BUTTON" && label == "Refresh";
            let writes = !is_readonly_btn
                && (matches!(tag, "INPUT" | "TEXTAREA" | "SELECT")
                    || matches!(label, "Save" | "Clear" | "Approve" | "Reject")
                    || label.starts_with("Enable ")
                    || label.starts_with("Approve "));
            if writes && control["shown"] == true && control["disabled"] == false {
                writable.push(format!("{panel}:{label}"));
            }
        }
    }
    assert!(
        writable.is_empty(),
        "FR-4327: view-only serve must disable every write control in Settings panels, still enabled: {writable:?}\n{view_only}"
    );
    for panel in ["skills-toggle", "agent-prompts-toggle", "runners-toggle"] {
        let hint = view_only["hints"][panel].as_str().unwrap_or("");
        assert!(
            hint.to_ascii_lowercase().contains("view-only"),
            "FR-4327: expected view-only hint in {panel}, got {hint:?}\n{view_only}"
        );
    }
}
