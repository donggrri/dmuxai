//! TC-4648 (FR-4648): two dashboard conversations run the same fake agent at
//! once. Needs Chrome/Chromium and python Playwright, so it is `#[ignore]`d;
//! run with `cargo test --test web_per_conversation_sessions -- --ignored`.

#![cfg(unix)]

mod common;

// TC-4648 / FR-4640, FR-4648: both conversations show running, then both replies.
#[test]
#[ignore = "needs Chrome and playwright; run with --ignored"]
fn tc_4648_two_conversations_run_the_same_agent() {
    let Some((chrome, python)) = common::prepare() else {
        return;
    };
    let env = common::setup_env();
    env.write_chat_agents_config("");
    let (_guard, url) = common::start_web(&env, &[("FAKE_SLOW_SECS", "8")]);

    let script = r##"
import json, sys
from playwright.sync_api import sync_playwright

chrome, url = sys.argv[1], sys.argv[2]
out = {}

def transcript(page):
    return page.evaluate("() => document.querySelector('.session-transcript')?.innerText || ''")

def running_count(page):
    return page.locator('#sessions-list .spinner[aria-label="running"]').count()

with sync_playwright() as p:
    browser = p.chromium.launch(
        executable_path=chrome, headless=True, args=["--no-sandbox"])
    page = browser.new_page(viewport={"width": 1400, "height": 900})
    page.goto(url, wait_until='domcontentloaded', timeout=20000)
    page.wait_for_selector('#session textarea.session-input', timeout=20000)
    if not page.locator('#sessions-sidebar.open').count():
        page.click('#sessions-toggle')
        page.wait_for_selector('#sessions-sidebar.open', timeout=5000)

    page.fill('#session textarea.session-input', 'slow alpha')
    page.press('#session textarea.session-input', 'Enter')
    page.wait_for_function(
        "() => (document.querySelector('.session-transcript')?.innerText || '').includes('part1 for slow alpha')",
        timeout=20000)
    page.wait_for_function(
        "() => document.querySelectorAll('#sessions-list .spinner[aria-label=\"running\"]').length >= 1",
        timeout=10000)

    page.click('#sessions-new')
    page.wait_for_function(
        "() => !(document.querySelector('.session-transcript')?.innerText || '').includes('slow alpha')",
        timeout=15000)
    page.fill('#session textarea.session-input', 'slow beta')
    page.press('#session textarea.session-input', 'Enter')
    page.wait_for_function(
        "() => (document.querySelector('.session-transcript')?.innerText || '').includes('part1 for slow beta')",
        timeout=20000)
    page.wait_for_function(
        "() => document.querySelectorAll('#sessions-list .spinner[aria-label=\"running\"]').length >= 2",
        timeout=10000)
    out['running'] = running_count(page)
    out['beta_live'] = transcript(page)

    page.wait_for_function(
        "() => (document.querySelector('.session-transcript')?.innerText || '').includes('part2-final for slow beta')",
        timeout=20000)
    out['beta_done'] = transcript(page)

    page.locator('#sessions-list .sessions-row', has_text='slow alpha').first.click()
    page.wait_for_function(
        "() => (document.querySelector('.session-transcript')?.innerText || '').includes('part2-final for slow alpha')",
        timeout=20000)
    out['alpha_done'] = transcript(page)
    page.wait_for_timeout(1500)
    out['running_after'] = running_count(page)
    out['sessions'] = page.evaluate("() => document.querySelector('#sessions-list')?.innerText || ''")
    browser.close()
print(json.dumps(out))
"##;
    let result = common::run_probe(&python, &chrome, script, &[&url]);
    let beta_live = result["beta_live"].as_str().unwrap_or("");
    let beta_done = result["beta_done"].as_str().unwrap_or("");
    let alpha_done = result["alpha_done"].as_str().unwrap_or("");
    assert!(
        result["running"].as_u64().unwrap_or(0) >= 2,
        "both conversations running: {result}"
    );
    assert!(
        beta_live.contains("part1 for slow beta"),
        "beta streams while alpha is still in flight: {result}"
    );
    assert!(
        !beta_live.contains("slow alpha"),
        "beta must not show alpha's transcript: {result}"
    );
    assert!(beta_done.contains("part2-final for slow beta"), "{result}");
    assert!(
        alpha_done.contains("part2-final for slow alpha"),
        "{result}"
    );
    assert!(
        !alpha_done.contains("slow beta"),
        "alpha must not show beta's transcript: {result}"
    );
    assert_eq!(
        result["running_after"].as_u64().unwrap_or(1),
        0,
        "both runs finished: {result}"
    );
}
