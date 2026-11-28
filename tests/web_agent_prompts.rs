//! PR-2.5 part 4: per-agent system prompts dashboard panel. Needs Chrome/Chromium
//! and python Playwright, so it is `#[ignore]`d.

#![cfg(unix)]

mod common;

use common::{prepare, run_probe, setup_env, start_web};

// TC-1720 (FR-1706): panel renders and saves in owner mode (`dmuxai --web`).
// View-only `dmuxai serve` disabling agent-prompts write controls is covered by
// TC-3755 (`tests/web_dashboard_views.rs`).
#[test]
#[ignore = "needs Chrome/Chromium; run with --ignored"]
fn tc_1720_agent_prompts_panel_renders_in_headless_chrome() {
    let Some((chrome, python)) = prepare() else {
        return;
    };
    let env = setup_env();
    let (_guard, url) = start_web(&env, &[]);

    let script = r##"
import sys, json
from playwright.sync_api import sync_playwright
out = {}
with sync_playwright() as p:
    b = p.chromium.launch(executable_path=sys.argv[1], args=["--no-sandbox"])
    pg = b.new_page(viewport={"width": 1400, "height": 900}, bypass_csp=True)
    pg.goto(sys.argv[2])
    pg.wait_for_selector("#more-toggle", timeout=15000)
    pg.eval_on_selector("#more-toggle", "e => e.click()")
    pg.wait_for_selector("#more-menu:not([hidden])", timeout=5000)
    pg.click("#agent-prompts-toggle")
    pg.wait_for_selector("#agent-prompts-popover:not([hidden])", timeout=15000)
    pg.wait_for_function("document.querySelectorAll('.agent-prompt-row').length >= 1", timeout=15000)
    out["row_count"] = pg.eval_on_selector_all(".agent-prompt-row", "els => els.length")
    # save a prompt through the first row's editor
    first = pg.locator(".agent-prompt-row").first
    first.locator("textarea").fill("hello system prompt")
    first.locator("button:has-text('Save')").click()
    pg.wait_for_function("document.querySelector('.agent-prompt-row').getAttribute('data-set') === 'true'", timeout=15000)
    out["first_set"] = pg.eval_on_selector(".agent-prompt-row", "e => e.getAttribute('data-set')")
    pg.screenshot(path=sys.argv[3])
    print(json.dumps(out))
    b.close()
"##;
    let screenshot_file = env.workspace.join("agent_prompts.png");
    let screenshot_arg = screenshot_file.to_string_lossy().into_owned();
    let v = run_probe(&python, &chrome, script, &[&url, &screenshot_arg]);

    assert!(v["row_count"].as_i64().unwrap_or(0) >= 1, "{v}");
    assert_eq!(v["first_set"], "true", "{v}");
    assert!(screenshot_file.exists(), "screenshot was not captured");
}
