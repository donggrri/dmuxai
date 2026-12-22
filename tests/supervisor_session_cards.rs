//! Traceability for the draft supervisor session-card spec.
//! Implementation is not shipped; these tests keep the renumbered IDs linked.

fn spec_text() -> String {
    std::fs::read_to_string("docs/specs/SPEC-supervisor-session-cards.md")
        .expect("supervisor session cards spec")
}

fn assert_ids(ids: &[&str]) {
    let spec = spec_text();
    for id in ids {
        assert!(spec.contains(id), "missing {id}");
    }
}

// TC-5260 / FR-5260
#[test]
fn tc_5260_supervisor_intake_creates_planning_item() {
    assert_ids(&["FR-5260", "TC-5260"]);
}

// TC-5261 / FR-5260
#[test]
fn tc_5261_supervisor_cannot_approve_lane() {
    assert_ids(&["FR-5260", "TC-5261"]);
}

// TC-5262 / FR-5261
#[test]
fn tc_5262_run_with_child_sessions_lists_cards() {
    assert_ids(&["FR-5261", "TC-5262"]);
}

// TC-5263 / FR-5261
#[test]
fn tc_5263_run_with_no_child_sessions_shows_empty_state() {
    assert_ids(&["FR-5261", "TC-5263"]);
}

// TC-5264 / FR-5262
#[test]
fn tc_5264_card_updates_from_run_stream() {
    assert_ids(&["FR-5262", "TC-5264"]);
}

// TC-5265 / FR-5263
#[test]
fn tc_5265_card_text_masks_secrets() {
    assert_ids(&["FR-5263", "TC-5265"]);
}

// TC-5266 / FR-5264
#[test]
fn tc_5266_claude_gateway_runner_parses_normal_turn() {
    assert_ids(&["FR-5264", "TC-5266"]);
}

// TC-5267 / FR-5264
#[test]
fn tc_5267_claude_gateway_skips_malformed_lines() {
    assert_ids(&["FR-5264", "TC-5267"]);
}

// TC-5268 / FR-5264
#[test]
fn tc_5268_claude_gateway_fails_without_terminal_event() {
    assert_ids(&["FR-5264", "TC-5268"]);
}

// TC-5269 / FR-5265
#[test]
fn tc_5269_gateway_credential_stays_out_of_written_artifacts() {
    assert_ids(&["FR-5265", "TC-5269"]);
}

// TC-5270 / FR-5266
#[test]
fn tc_5270_notify_delivers_configured_terminal_events() {
    assert_ids(&["FR-5266", "TC-5270"]);
}
