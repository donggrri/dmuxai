//! Cursor sidebar and MCP bridge. SPEC-cursor-sidebar-mcp.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn run_node_files(files: &[&str], pattern: &str) {
    let mut args = vec!["--test", "--test-name-pattern", pattern];
    args.extend(files.iter().copied());
    let output = Command::new("node")
        .current_dir(repo_root())
        .args(&args)
        .output()
        .expect("node must be available to run the editor extension tests");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "node test {pattern} failed\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
}

fn run_node_file_case(file: &str, pattern: &str) {
    run_node_files(&[file], pattern);
}

fn run_node_case(pattern: &str) {
    run_node_files(
        &[
            "editors/vscode/test/cursor-sidebar.test.js",
            "editors/vscode/test/image-attachments.test.js",
            "editors/vscode/test/wsl-onboarding.test.js",
            "editors/vscode/test/open-dashboard.test.js",
            "editors/vscode/test/sidebar-chat-ux.test.js",
            "editors/vscode/test/changed-files.test.js",
            "editors/vscode/test/full-view-stepper.test.js",
            "editors/vscode/test/runners-panel.test.js",
        ],
        pattern,
    );
}

// TC-5000 / FR-5000
#[test]
fn tc_5000_manifest_and_sidebar_markup() {
    run_node_case("tc_5000_manifest_and_sidebar_markup");
}

// TC-5001 / FR-5001
#[test]
fn tc_5001_attaches_to_live_dashboard() {
    run_node_case("tc_5001_attaches_to_live_dashboard");
}

// TC-5002 / FR-5002
#[test]
fn tc_5002_starts_dashboard_when_missing() {
    run_node_case("tc_5002_starts_dashboard_when_missing");
}

// TC-5003 / FR-5003
#[test]
fn tc_5003_prompt_and_transcript() {
    run_node_case("tc_5003_prompt_and_transcript");
}

// TC-5004 / FR-5004
#[test]
fn tc_5004_session_commands_and_busy() {
    run_node_case("tc_5004_session_commands_and_busy");
}

// TC-5005 / FR-5005
#[test]
fn tc_5005_plan_decision_from_sidebar() {
    run_node_case("tc_5005_plan_decision_from_sidebar");
}

// TC-5006 / INT-5006
#[test]
fn tc_5006_cursor_mcp_config_merge() {
    run_node_case("tc_5006_cursor_mcp_config_merge");
}

// TC-5008 / FR-5008
#[test]
fn tc_5008_windows_defaults_to_wsl() {
    run_node_case("tc_5008_windows_defaults_to_wsl");
}

// TC-5009 / UX-5009
#[test]
fn tc_5009_settings_defaults() {
    run_node_case("tc_5009_settings_defaults");
}

// TC-5010 / BR-5010
#[test]
fn tc_5010_mcp_config_does_not_add_approve_tool() {
    run_node_case("tc_5010_mcp_config_does_not_add_approve_tool");
}

// TC-5011 / NFR-5011
#[test]
fn tc_5011_host_sends_client_and_token() {
    run_node_case("tc_5011_host_sends_client_and_token");
}

// TC-5012 / NFR-5012
#[test]
fn tc_5012_mcp_tool_list_unchanged() {
    run_node_case("tc_5012_mcp_tool_list_unchanged");
}

fn read_line(receiver: &mpsc::Receiver<String>) -> String {
    receiver
        .recv_timeout(Duration::from_secs(20))
        .unwrap_or_else(|error| panic!("timed out waiting for an MCP response: {error}"))
}

fn mcp_exchange(cwd: &Path, requests: &[Value]) -> Vec<Value> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_dmuxai"));
    command
        .arg("mcp")
        .current_dir(cwd)
        .env("DMUXAI_STATE_DIR", cwd.join("state"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().expect("spawn dmuxai mcp");
    let mut stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    for request in requests {
        writeln!(stdin, "{}", serde_json::to_string(request).unwrap()).unwrap();
        stdin.flush().unwrap();
    }
    drop(stdin);
    let mut responses = Vec::new();
    for request in requests {
        if request.get("id").is_none() {
            continue;
        }
        let line = read_line(&receiver);
        responses.push(serde_json::from_str(&line).expect("mcp json"));
    }
    let _ = child.kill();
    let _ = child.wait();
    responses
}

// TC-5007 / INT-5007 / BR-5010: Cursor starts `dmuxai mcp` over stdio.
#[test]
fn tc_5007_mcp_stdio_handshake_for_cursor() {
    let workspace = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(workspace.path().join("state")).unwrap();
    let responses = mcp_exchange(
        workspace.path(),
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"cursor","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"status","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"nope","arguments":{}}}),
        ],
    );
    assert_eq!(responses.len(), 4);
    assert_eq!(responses[0]["result"]["serverInfo"]["name"], "dmuxai");
    let names: Vec<&str> = responses[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    for required in ["status", "run", "todo_list", "events_since"] {
        assert!(names.contains(&required), "missing tool {required}");
    }
    assert!(!names.contains(&"board_decide"));
    let status = &responses[2]["result"];
    assert_ne!(status["isError"], true, "status failed: {status}");
    let status_json = status["structuredContent"].clone();
    let status_json = if status_json.get("workspace").is_some() {
        status_json
    } else {
        status["content"][0]["text"]
            .as_str()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
            .unwrap_or(Value::Null)
    };
    assert!(
        status_json["workspace"].as_str().is_some(),
        "status JSON: {status}"
    );
    assert!(status_json["agents"].is_array(), "status JSON: {status}");
    assert_eq!(responses[3]["error"]["code"], -32602);

    // The Cursor project config written by the extension starts this same server.
    run_node_case("tc_5006_cursor_mcp_config_merge");
}

// TC-5013 / FR-5001 / FR-5003: live Cursor sidebar shares the web chat session.
#[test]
#[ignore = "needs Cursor GUI and a live dmuxai --web dashboard"]
fn tc_5013_cursor_sidebar_shares_web_chat() {
    panic!(
        "manual Cursor smoke: send from the sidebar, then confirm the web Chat shows the same conversation"
    );
}

// TC-5014 / FR-5014 / FR-5002 / INT-5006 / FR-5008: resolve or install dmuxai.
#[test]
fn tc_5014_binary_resolve_and_install() {
    run_node_case("tc_binary_");
}

// TC-5015 / UX-5015: header awaiting_approval and running badges.
#[test]
fn tc_5015_header_summary_badges() {
    run_node_case("tc_5015_header_summary_badges");
}

// TC-5016 / UX-5016: collapsible worktree conversation sections.
#[test]
fn tc_5016_worktree_conversation_sections() {
    run_node_case("tc_5016_worktree_conversation_sections");
}

// TC-5017 / UX-5017: one-line graph status bar.
#[test]
fn tc_5017_mini_graph_status_bar() {
    run_node_case("tc_5017_mini_graph_status_bar");
}

// TC-5018 / UX-5018: action errors survive successful polls.
#[test]
fn tc_5018_action_error_persists_across_poll() {
    run_node_case("tc_5018_action_error_persists_across_poll");
}

// TC-5019 / UX-5019 / FR-5000: unified Worktrees rail and Chat column share one session.
#[test]
fn tc_5019_unified_worktrees_and_chat_layout() {
    run_node_case("tc_5019_unified_worktrees_and_chat_layout");
}

// TC-5020 / UX-5020: dismissed or empty error banner is fully hidden.
#[test]
fn tc_5020_error_banner_hidden_when_empty() {
    run_node_case("tc_5020_error_banner_hidden_when_empty");
}

// TC-5021 / UX-5021: inactive missing worktrees stay out of the list.
#[test]
fn tc_5021_hide_unavailable_worktrees() {
    run_node_case("tc_5021_hide_unavailable_worktrees");
}

// TC-5022 / UX-5022: compact Worktrees header and mini graph bar.
#[test]
fn tc_5022_compact_narrow_sidebar_layout() {
    run_node_case("tc_5022_compact_narrow_sidebar_layout");
}

// TC-5023 / UX-5023: wide two-column layout.
#[test]
fn tc_5023_wide_two_column_layout() {
    run_node_case("tc_5023_wide_two_column_layout");
}

// TC-5024 / UX-5024: narrow worktree drawer.
#[test]
fn tc_5024_narrow_worktree_drawer() {
    run_node_case("tc_5024_narrow_worktree_drawer");
}

// TC-5025 / UX-5025: editor tab panel reuses the unified UI.
#[test]
fn tc_5025_open_editor_panel() {
    run_node_case("tc_5025_open_editor_panel");
}

// TC-5026 / UX-5026: chat and plan file paths become clickable links.
#[test]
fn tc_5026_file_link_tokenization() {
    run_node_case("tc_5026_file_link_tokenization");
}

// TC-5027 / UX-5027: openFile resolves inside the active worktree.
#[test]
fn tc_5027_open_file_path_resolution() {
    run_node_case("tc_5027_open_file_path_resolution");
}

// TC-5028 / UX-5028: sidebar spec review gate.
#[test]
fn tc_5028_sidebar_spec_review_gate() {
    run_node_case("tc_5028_sidebar_spec_review_gate");
}

// TC-5029 / UX-5029: sidebar grill interview gate.
#[test]
fn tc_5029_sidebar_interview_gate() {
    run_node_case("tc_5029_sidebar_interview_gate");
}

// TC-5030 / FR-5030: sidebar surfaces a failed runner message.
#[test]
fn tc_5030_sidebar_runner_error_banner() {
    run_node_case("tc_5030_sidebar_runner_error_banner");
}

// TC-5070 / NFR-5070: wsl.exe UTF-16LE output is decoded without NULs.
#[test]
fn tc_5070_wsl_utf16le_decode() {
    run_node_case("tc_5070_wsl_utf16le_decode");
}

// TC-5071 / FR-5071: auto-detect the WSL distro from URI/UNC or wsl -l -q.
#[test]
fn tc_5071_wsl_distro_autodetect() {
    run_node_case("tc_5071_wsl_distro_autodetect");
}

// TC-5072 / UX-5072: sidebar distro dropdown persists dmuxai.wslDistro.
#[test]
fn tc_5072_wsl_distro_dropdown_persists() {
    run_node_case("tc_5072_wsl_distro_dropdown_persists");
}

// TC-5073 / UX-5074 / FR-5075: install button verifies the binary and reconnects.
#[test]
fn tc_5073_wsl_install_button_reconnects() {
    run_node_case("tc_5073_wsl_install_button_reconnects");
}

// TC-5074 / FR-5076: Windows-drive folders map to /mnt/<drive> on WSL.
#[test]
fn tc_5074_windows_drive_maps_to_mnt() {
    run_node_case("tc_5074_windows_drive_maps_to_mnt");
}

// TC-5075 / UX-5073: missing WSL distro shows readable wsl --install guidance.
#[test]
fn tc_5075_wsl_missing_distro_guidance() {
    run_node_case("tc_5075_wsl_missing_distro_guidance");
}

// TC-5080 / FR-5080: assistant sidebar messages render Markdown elements.
#[test]
fn tc_5080_sidebar_markdown_elements() {
    run_node_file_case(
        "editors/vscode/test/markdown.test.js",
        "tc_5080_sidebar_markdown_elements",
    );
}

// TC-5081 / NFR-5083: assistant Markdown escapes HTML and blocks dangerous URLs.
#[test]
fn tc_5081_sidebar_markdown_xss() {
    run_node_file_case(
        "editors/vscode/test/markdown.test.js",
        "tc_5081_sidebar_markdown_xss",
    );
}

// TC-5082 / UX-5082: Markdown keeps workspace file links and streaming updates.
#[test]
fn tc_5082_sidebar_markdown_file_links_and_stream() {
    run_node_file_case(
        "editors/vscode/test/markdown.test.js",
        "tc_5082_sidebar_markdown_file_links_and_stream",
    );
}

// TC-5083 / UX-5081 / UX-5084: Copy, theme CSS, and CSP stay intact.
#[test]
fn tc_5083_sidebar_markdown_copy_style_csp() {
    run_node_file_case(
        "editors/vscode/test/markdown.test.js",
        "tc_5083_sidebar_markdown_copy_style_csp",
    );
}

// TC-5090 / FR-5090: clipboard image paste shows a removable thumbnail.
#[test]
fn tc_5090_clipboard_image_paste_preview_and_remove() {
    run_node_case("tc_5090_clipboard_image_paste_preview_and_remove");
}

// TC-5091 / UX-5091: attach button picks local images.
#[test]
fn tc_5091_attach_button_picks_local_images() {
    run_node_case("tc_5091_attach_button_picks_local_images");
}

// TC-5092 / FR-5092, INT-5093: send text+image and image-only, including WSL paths.
#[test]
fn tc_5092_send_text_and_image_including_wsl_path() {
    run_node_case("tc_5092_send_text_and_image_including_wsl_path");
}

// TC-5093 / NFR-5094: reject non-image and oversized files.
#[test]
fn tc_5093_rejects_non_image_and_oversized_files() {
    run_node_case("tc_5093_rejects_non_image_and_oversized_files");
}

// TC-5094 / NFR-5095, BR-5096, NFR-5098: CSP, prune, MCP tools unchanged.
#[test]
fn tc_5094_csp_prune_and_mcp_tools_unchanged() {
    run_node_case("tc_5094_csp_prune_and_mcp_tools_unchanged");
}

// TC-5095 / INT-5093, BR-5096, NFR-5070: resolved distro, async WSL I/O, prefix prune, UTF-16LE errors.
#[test]
fn tc_5095_wsl_attachment_distro_async_cleanup_and_decode() {
    run_node_case("tc_5095_wsl_attachment_distro_async_cleanup_and_decode");
}

// TC-5100 / UX-5100: dashboard open maps the URI with asExternalUri first.
#[test]
fn tc_5100_open_dashboard_uses_as_external_uri() {
    run_node_case("tc_5100_open_dashboard_uses_as_external_uri");
}

// TC-5101 / UX-5101: asExternalUri failure falls back or shows a readable error.
#[test]
fn tc_5101_open_dashboard_as_external_uri_fallback() {
    run_node_case("tc_5101_open_dashboard_as_external_uri_fallback");
}

// TC-5102 / FR-5102: missing dashboard URL does not call asExternalUri.
#[test]
fn tc_5102_open_dashboard_requires_attached_url() {
    run_node_case("tc_5102_open_dashboard_requires_attached_url");
}

// TC-5103 / UX-5100: Dashboard and graph details still open through the command.
#[test]
fn tc_5103_dashboard_open_paths_use_external_uri() {
    run_node_case("tc_5103_dashboard_open_paths_use_external_uri");
}

// TC-5142 / TC-5143 / TC-5144 / TC-5145: confirm-stage actions, phase badge,
// unduplicated graph status, and plan text without internal directives.
#[test]
fn tc_5142_5143_5144_5145_sidebar_gate_ux() {
    run_node_file_case("editors/vscode/test/gate-ux.test.js", "tc_514");
}

#[test]
fn tc_5147_answers_send_clears_confirm_revision() {
    run_node_file_case(
        "editors/vscode/test/gate-ux.test.js",
        "tc_5147_answers_send_clears_confirm_revision",
    );
}

// TC-5180 / UX-5180: sidebar HTML has a single `#input` textarea.
#[test]
fn tc_5180_single_composer_textarea() {
    run_node_file_case(
        "editors/vscode/test/gate-ux.test.js",
        "tc_5180_single_composer_textarea",
    );
}

// TC-5181 / UX-5181: `#input` placeholder follows the active gate.
#[test]
fn tc_5181_gate_composer_placeholder() {
    run_node_file_case(
        "editors/vscode/test/gate-ux.test.js",
        "tc_5181_gate_composer_placeholder",
    );
}

// TC-5182 / UX-5182: Send routes `#input` to the active gate.
#[test]
fn tc_5182_input_routes_to_active_gate() {
    run_node_file_case(
        "editors/vscode/test/gate-ux.test.js",
        "tc_5182_input_routes_to_active_gate",
    );
}

// TC-5183 / UX-5183: compact yes/Confirm/Approve/Cancel actions.
#[test]
fn tc_5183_compact_gate_actions() {
    run_node_file_case(
        "editors/vscode/test/gate-ux.test.js",
        "tc_5183_compact_gate_actions",
    );
}

// TC-5184 / UX-5184: clear `#input` on send and answers-to-confirm.
#[test]
fn tc_5184_clear_input_on_send_and_phase() {
    run_node_file_case(
        "editors/vscode/test/gate-ux.test.js",
        "tc_5184_clear_input_on_send_and_phase",
    );
}

// TC-5185 / UX-5185: answers card does not repeat Q1/Q2.
#[test]
fn tc_5185_answers_card_omits_question_body() {
    run_node_file_case(
        "editors/vscode/test/gate-ux.test.js",
        "tc_5185_answers_card_omits_question_body",
    );
}

// TC-5188 / NFR-5188: gate composer rendering avoids innerHTML.
#[test]
fn tc_5188_gate_composer_avoids_innerhtml() {
    run_node_file_case(
        "editors/vscode/test/gate-ux.test.js",
        "tc_5188_gate_composer_avoids_innerhtml",
    );
}

// TC-5189 / BR-5189: interview answer payloads stay on the existing endpoint.
#[test]
fn tc_5189_existing_gate_endpoints_unchanged() {
    run_node_case("tc_5029_sidebar_interview_gate");
}

#[test]
fn tc_5191_clear_input_after_gate_send() {
    run_node_file_case(
        "editors/vscode/test/gate-ux.test.js",
        "tc_5191_clear_input_after_gate_send",
    );
}

#[test]
fn tc_5192_full_view_uses_shared_composer() {
    run_node_file_case(
        "editors/vscode/test/gate-ux.test.js",
        "tc_5192_full_view_uses_shared_composer",
    );
}

// TC-5110 / UX-5110: user, agent, and system rows have distinct markup.
#[test]
fn tc_5110_sidebar_message_role_styling() {
    run_node_case("tc_5110_sidebar_message_role_styling");
}

// TC-5111 / UX-5111: idle polls keep the transcript scroll position.
#[test]
fn tc_5111_idle_poll_preserves_scroll_top() {
    run_node_case("tc_5111_idle_poll_preserves_scroll_top");
}

// TC-5112 / UX-5112 / UX-5113: streaming pause, jump-to-latest, resume at bottom.
#[test]
fn tc_5112_streaming_pause_and_jump_latest() {
    run_node_case("tc_5112_streaming_pause_and_jump_latest");
}

// TC-5113 / UX-5114: sending a message resumes stick-to-bottom.
#[test]
fn tc_5113_send_resumes_stick_to_bottom() {
    run_node_case("tc_5113_send_resumes_stick_to_bottom");
}

// TC-5114 / NFR-5115: transcript rows do not use innerHTML for message text.
#[test]
fn tc_5114_transcript_avoids_untrusted_innerhtml() {
    run_node_case("tc_5114_transcript_avoids_untrusted_innerhtml");
}

// TC-5115 / UX-5112: programmatic redraw scroll events do not clear stick-to-bottom.
#[test]
fn tc_5115_programmatic_scroll_guard_keeps_stick() {
    run_node_case("tc_5115_programmatic_scroll_guard_keeps_stick");
}

// TC-5130 / FR-5130: one agent turn's changed files stay on that card.
#[test]
fn tc_5130_turn_card_lists_only_that_agents_files() {
    run_node_case("tc_5130_turn_card_lists_only_that_agents_files");
}

// TC-5131 / FR-5131: cursor-agent, agy, and opencode steps do not mix.
#[test]
fn tc_5131_multi_agent_steps_stay_on_their_own_turns() {
    run_node_case("tc_5131_multi_agent_steps_stay_on_their_own_turns");
}

// TC-5132 / UX-5132: summary badges and agent filter pills.
#[test]
fn tc_5132_summary_bar_badges_and_agent_filters() {
    run_node_case("tc_5132_summary_bar_badges_and_agent_filters");
}

// TC-5133 / UX-5133: open and diff for added, deleted, and non-git files.
#[test]
fn tc_5133_open_diff_handles_added_deleted_and_non_git() {
    run_node_case("tc_5133_open_diff_handles_added_deleted_and_non_git");
}

// TC-5134 / NFR-5134: path traversal, symlink escape, and no innerHTML.
#[test]
fn tc_5134_blocks_traversal_symlinks_and_inner_html() {
    run_node_case("tc_5134_blocks_traversal_symlinks_and_inner_html");
}

// TC-5135 / UX-5135: narrow path ellipsis and a summary above the composer.
#[test]
fn tc_5135_narrow_sidebar_truncates_paths_above_composer() {
    run_node_case("tc_5135_narrow_sidebar_truncates_paths_above_composer");
}

// TC-5136 / NFR-5136: reuse GET /api/docs/changes and add no MCP tool.
#[test]
fn tc_5136_reuses_changes_api_without_new_mcp_tools() {
    run_node_case("tc_5136_reuses_changes_api_without_new_mcp_tools");
}

// TC-5150 / UX-5150: full-view command and sidebar share one session payload.
#[test]
fn tc_5150_full_view_command_syncs_sidebar_and_panel() {
    run_node_case("tc_5150_full_view_command_syncs_sidebar_and_panel");
}

// TC-5151 / UX-5151: phase stepper shows status and the active agent.
#[test]
fn tc_5151_phase_stepper_shows_agent_and_status() {
    run_node_case("tc_5151_phase_stepper_shows_agent_and_status");
}

// TC-5152 / UX-5152: narrow sidebar uses a compact badge and a collapsible tree.
#[test]
fn tc_5152_narrow_sidebar_compact_phase_badge() {
    run_node_case("tc_5152_narrow_sidebar_compact_phase_badge");
}

// TC-5153 / FR-5153: main conversation parents graph sub-tasks.
#[test]
fn tc_5153_conversation_tree_main_and_subtasks() {
    run_node_case("tc_5153_conversation_tree_main_and_subtasks");
}

// TC-5154 / FR-5154: main and sub-task clicks scope the chat, including live logs.
#[test]
fn tc_5154_scoped_chat_main_versus_step_stream() {
    run_node_case("tc_5154_scoped_chat_main_versus_step_stream");
}

// TC-5155 / FR-5154, NFR-5155: changed-files slot, failed phase, no innerHTML.
#[test]
fn tc_5155_changed_files_slot_and_safe_dom() {
    run_node_case("tc_5155_changed_files_slot_and_safe_dom");
}

// TC-5156 / UX-5151, FR-5153: phase click selects that step; unknown steps clear.
#[test]
fn tc_5156_phase_click_selects_step_and_isolates_conversations() {
    run_node_case("tc_5156_phase_click_selects_step_and_isolates_conversations");
}

// TC-5202 / UX-5202: a selected step shows live tool logs and agent output.
#[test]
fn tc_5202_step_view_shows_live_tool_and_agent_output() {
    run_node_case("tc_5202_step_view_shows_live_tool_and_agent_output");
}

// TC-5203 / UX-5203: main chat hides step internals and keeps progress summaries.
#[test]
fn tc_5203_main_chat_hides_step_execution_noise() {
    run_node_case("tc_5203_main_chat_hides_step_execution_noise");
}

// TC-5204 / FR-5204: untagged transcripts group by Graph node markers.
#[test]
fn tc_5204_legacy_graph_node_marker_fallback() {
    run_node_case("tc_5204_legacy_graph_node_marker_fallback");
}

// TC-5205 / UX-5205: step switching and main restore stay isolated.
#[test]
fn tc_5205_step_switching_and_main_restore() {
    run_node_case("tc_5205_step_switching_and_main_restore");
}

// TC-5206 / NFR-5206: no innerHTML and no new MCP tool.
#[test]
fn tc_5206_no_innerhtml_or_new_mcp_tool() {
    run_node_case("tc_5206_no_innerhtml_or_new_mcp_tool");
}

// TC-5211 / UX-5211: pre-confirm uncreated SPEC/PLAN paths are not clickable links.
#[test]
fn tc_5211_preconfirm_uncreated_paths_are_not_links() {
    run_node_case("tc_5211_preconfirm_uncreated_paths_are_not_links");
}

// TC-5212 / UX-5212: written SPEC/PLAN/TASKS paths open as file links.
#[test]
fn tc_5212_written_spec_plan_paths_open() {
    run_node_case("tc_5212_written_spec_plan_paths_open");
}

// TC-5213 / UX-5213: missing planned path shows a friendly notice.
#[test]
fn tc_5213_missing_planned_path_friendly_notice() {
    run_node_case("tc_5213_missing_planned_path_friendly_notice");
}

// TC-5214 / UX-5214: existing workspace file links stay unchanged.
#[test]
fn tc_5214_existing_workspace_file_links_unchanged() {
    run_node_case("tc_5214_existing_workspace_file_links_unchanged");
}

// TC-5215 / NFR-5215: sidebar DOM and MCP stay unchanged.
#[test]
fn tc_5215_sidebar_dom_and_mcp_unchanged() {
    run_node_case("tc_5215_sidebar_dom_and_mcp_unchanged");
}

// TC-5216 / UX-5216: /mnt/<drive> and Windows drive roots resolve to the same files.
#[test]
fn tc_5216_mnt_drive_windows_path_resolution() {
    run_node_case("tc_5216_mnt_drive_windows_path_resolution");
}

// TC-5217 / UX-5216: wsl.localhost and wsl$ UNC roots resolve to the same files.
#[test]
fn tc_5217_wsl_unc_path_resolution() {
    run_node_case("tc_5217_wsl_unc_path_resolution");
}

// TC-5218 / UX-5216, UX-5212: written SPEC/PLAN files open across mixed WSL/Windows roots.
#[test]
fn tc_5218_written_docs_open_across_wsl_windows_roots() {
    run_node_case("tc_5218_written_docs_open_across_wsl_windows_roots");
}

// TC-5240 / UX-5240: header Runners button is present.
#[test]
fn tc_5240_header_runners_button() {
    run_node_case("tc_5240_header_runners_button");
}

// TC-5241 / UX-5241: close button and Esc hide the panel.
#[test]
fn tc_5241_close_button_and_escape() {
    run_node_case("tc_5241_close_button_and_escape");
}

// TC-5242 / FR-5242: runner status rows render.
#[test]
fn tc_5242_status_rows_render() {
    run_node_case("tc_5242_status_rows_render");
}

// TC-5243 / FR-5243: refresh uses refresh=1.
#[test]
fn tc_5243_refresh_uses_refresh_query() {
    run_node_case("tc_5243_refresh_uses_refresh_query");
}

// TC-5244 / FR-5244: toggle success and rollback.
#[test]
fn tc_5244_toggle_success_and_rollback() {
    run_node_case("tc_5244_toggle_success_and_rollback");
}

// TC-5245 / FR-5245: toggle refreshes agent and model dropdowns.
#[test]
fn tc_5245_toggle_refreshes_agent_model_dropdowns() {
    run_node_case("tc_5245_toggle_refreshes_agent_model_dropdowns");
}

// TC-5246 / UX-5246: panel layout CSS.
#[test]
fn tc_5246_panel_layout_css() {
    run_node_case("tc_5246_panel_layout_css");
}

// TC-5247 / INT-5247: host routes runner API.
#[test]
fn tc_5247_host_routes_runner_api() {
    run_node_case("tc_5247_host_routes_runner_api");
}

// TC-5248 / NFR-5248: XSS-safe DOM rendering.
#[test]
fn tc_5248_xss_safe_dom_rendering() {
    run_node_case("tc_5248_xss_safe_dom_rendering");
}

// TC-5249 / NFR-5249: omit secrets and paths.
#[test]
fn tc_5249_omits_secrets_and_paths() {
    run_node_case("tc_5249_omits_secrets_and_paths");
}

// TC-5250 / NFR-5250: MCP and workflows unchanged.
#[test]
fn tc_5250_mcp_and_workflows_unchanged() {
    run_node_case("tc_5250_mcp_and_workflows_unchanged");
}

// TC-5220 / UX-5220: sidebar header has Chat and Todos tabs.
#[test]
fn tc_5220_header_tabs() {
    run_node_file_case(
        "editors/vscode/test/todos-board.test.js",
        "tc_5220_header_tabs",
    );
}

// TC-5221 / UX-5221: tab keyboard movement and webview-state restore.
#[test]
fn tc_5221_tab_keyboard_and_persist() {
    run_node_file_case(
        "editors/vscode/test/todos-board.test.js",
        "tc_5221_tab_keyboard_and_persist",
    );
}

// TC-5222 / FR-5222: switching tabs keeps the chat draft.
#[test]
fn tc_5222_tab_switch_keeps_draft() {
    run_node_file_case(
        "editors/vscode/test/todos-board.test.js",
        "tc_5222_tab_switch_keeps_draft",
    );
}

// TC-5223 / FR-5223: Todos and Board items are listed.
#[test]
fn tc_5223_lists_todos_and_board() {
    run_node_file_case(
        "editors/vscode/test/todos-board.test.js",
        "tc_5223_lists_todos_and_board",
    );
}

// TC-5224 / UX-5224: rows show title, status, and source.
#[test]
fn tc_5224_row_title_status_source() {
    run_node_file_case(
        "editors/vscode/test/todos-board.test.js",
        "tc_5224_row_title_status_source",
    );
}

// TC-5225 / FR-5225: status filters match the specified mapping.
#[test]
fn tc_5225_status_filters() {
    run_node_file_case(
        "editors/vscode/test/todos-board.test.js",
        "tc_5225_status_filters",
    );
}

// TC-5226 / UX-5226: clicking a row expands detail.
#[test]
fn tc_5226_click_expands_detail() {
    run_node_file_case(
        "editors/vscode/test/todos-board.test.js",
        "tc_5226_click_expands_detail",
    );
}

// TC-5227 / FR-5227: Todo and Board run posts use human headers.
#[test]
fn tc_5227_run_todo_and_board() {
    run_node_file_case(
        "editors/vscode/test/todos-board.test.js",
        "tc_5227_run_todo_and_board",
    );
}

// TC-5228 / UX-5228: a successful run returns to the Chat tab.
#[test]
fn tc_5228_run_returns_to_chat() {
    run_node_file_case(
        "editors/vscode/test/todos-board.test.js",
        "tc_5228_run_returns_to_chat",
    );
}

// TC-5229 / FR-5229: notice errors drop tokens and URLs.
#[test]
fn tc_5229_sanitized_notice_errors() {
    run_node_file_case(
        "editors/vscode/test/todos-board.test.js",
        "tc_5229_sanitized_notice_errors",
    );
}

// TC-5230 / FR-5230: work items refresh while the Todos tab is visible.
#[test]
fn tc_5230_refresh_while_todos_visible() {
    run_node_file_case(
        "editors/vscode/test/todos-board.test.js",
        "tc_5230_refresh_while_todos_visible",
    );
}

// TC-5231 / UX-5231: narrow and wide work-item layouts.
#[test]
fn tc_5231_responsive_work_layout() {
    run_node_file_case(
        "editors/vscode/test/todos-board.test.js",
        "tc_5231_responsive_work_layout",
    );
}

// TC-5232 / INT-5232: the webview never calls dashboard APIs directly.
#[test]
fn tc_5232_host_only_api_and_human_headers() {
    run_node_file_case(
        "editors/vscode/test/todos-board.test.js",
        "tc_5232_host_only_api_and_human_headers",
    );
}

// TC-5233 / NFR-5233: HTML in titles renders as plain text.
#[test]
fn tc_5233_plain_text_titles() {
    run_node_file_case(
        "editors/vscode/test/todos-board.test.js",
        "tc_5233_plain_text_titles",
    );
}

// TC-5234 / NFR-5234: view payloads do not include dashboard secrets.
#[test]
fn tc_5234_no_secrets_in_ui_payload() {
    run_node_file_case(
        "editors/vscode/test/todos-board.test.js",
        "tc_5234_no_secrets_in_ui_payload",
    );
}

// TC-5235 / NFR-5235: MCP tools and workflows stay unchanged.
#[test]
fn tc_5235_mcp_and_workflows_unchanged() {
    run_node_file_case(
        "editors/vscode/test/todos-board.test.js",
        "tc_5235_mcp_and_workflows_unchanged",
    );
}

// TC-5236 / BR-5236: pending Board items merge without duplicate ids.
#[test]
fn tc_5236_pending_merge_dedupes() {
    run_node_file_case(
        "editors/vscode/test/todos-board.test.js",
        "tc_5236_pending_merge_dedupes",
    );
}

// TC-5237 / FR-5237: opening a Board session follows the worktree rail.
#[test]
fn tc_5237_board_session_opens_rail() {
    run_node_file_case(
        "editors/vscode/test/todos-board.test.js",
        "tc_5237_board_session_opens_rail",
    );
}

// TC-5238 / UX-5238: empty lists and empty filters keep the chips visible.
#[test]
fn tc_5238_empty_list_and_filter() {
    run_node_file_case(
        "editors/vscode/test/todos-board.test.js",
        "tc_5238_empty_list_and_filter",
    );
}

// TC-5239 / NFR-5239: deterministic Node coverage for this feature.
#[test]
fn tc_5239_deterministic_node_coverage() {
    run_node_file_case(
        "editors/vscode/test/todos-board.test.js",
        "tc_5239_deterministic_node_coverage",
    );
}

// TC-5300 / UX-5300, FR-5303: `/` lists session commands including `/workflow`.
#[test]
fn tc_5300_palette_lists_session_commands() {
    run_node_file_case(
        "editors/vscode/test/slash-palette.test.js",
        "tc_5300_palette_lists_session_commands",
    );
}

// TC-5301 / UX-5301: palette keyboard and click selection.
#[test]
fn tc_5301_palette_keyboard_and_click() {
    run_node_file_case(
        "editors/vscode/test/slash-palette.test.js",
        "tc_5301_palette_keyboard_and_click",
    );
}

// TC-5302 / UX-5302: palette layout CSS for sidebar and full view.
#[test]
fn tc_5302_palette_layout_css() {
    run_node_file_case(
        "editors/vscode/test/slash-palette.test.js",
        "tc_5302_palette_layout_css",
    );
}

// TC-5304 / INT-5304, NFR-5011: prompt POST sends human and Origin headers.
#[test]
fn tc_5304_prompt_sends_human_origin_headers() {
    run_node_file_case(
        "editors/vscode/test/slash-palette.test.js",
        "tc_5304_prompt_sends_human_origin_headers",
    );
}

// TC-5305 / FR-5305: slash commands bypass gate routing.
#[test]
fn tc_5305_slash_bypasses_gate_routing() {
    run_node_file_case(
        "editors/vscode/test/gate-ux.test.js",
        "tc_5305_slash_bypasses_gate_routing",
    );
}

// TC-5309 / UX-5309: workflow confirm Yes/No actions.
#[test]
fn tc_5309_workflow_confirm_actions() {
    run_node_file_case(
        "editors/vscode/test/slash-palette.test.js",
        "tc_5309_workflow_confirm_actions",
    );
}

// TC-5311 / NFR-5311: DOM text rendering and repo guards.
#[test]
fn tc_5311_palette_dom_and_repo_guards() {
    run_node_file_case(
        "editors/vscode/test/slash-palette.test.js",
        "tc_5311_palette_dom_and_repo_guards",
    );
}

// TC-5312 / FR-5305: host forwards slash commands during interview.
#[test]
fn tc_5312_host_forwards_slash_during_interview() {
    run_node_file_case(
        "editors/vscode/test/slash-palette.test.js",
        "tc_5312_host_forwards_slash_during_interview",
    );
}

// TC-5330 / UX-5330, FR-5331: status bar activates on startup and polls without the sidebar.
#[test]
fn tc_5330_status_bar_activation_and_poll() {
    run_node_file_case(
        "editors/vscode/test/herdr-ux.test.js",
        "tc_5330_status_bar_activation_and_poll",
    );
}

// TC-5331 / FR-5332, FR-5333: badge counts include extra snapshots and workflow confirm.
#[test]
fn tc_5331_badge_counts_include_workflow_confirm() {
    run_node_file_case(
        "editors/vscode/test/herdr-ux.test.js",
        "tc_5331_badge_counts_include_workflow_confirm",
    );
}

// TC-5332 / UX-5334: status-bar text, warning background, and idle setting.
#[test]
fn tc_5332_status_bar_model() {
    run_node_file_case(
        "editors/vscode/test/herdr-ux.test.js",
        "tc_5332_status_bar_model",
    );
}

// TC-5333 / UX-5335: tooltip category counts without secrets.
#[test]
fn tc_5333_status_bar_tooltip_hides_secrets() {
    run_node_file_case(
        "editors/vscode/test/herdr-ux.test.js",
        "tc_5333_status_bar_tooltip_hides_secrets",
    );
}

// TC-5334 / UX-5336, UX-5341: status-bar click and single waiting jump.
#[test]
fn tc_5334_waiting_jump_plan() {
    run_node_file_case(
        "editors/vscode/test/herdr-ux.test.js",
        "tc_5334_waiting_jump_plan",
    );
}

// TC-5335 / UX-5337, UX-5338: waiting-first conversation and worktree order.
#[test]
fn tc_5335_waiting_priority_sort() {
    run_node_file_case(
        "editors/vscode/test/herdr-ux.test.js",
        "tc_5335_waiting_priority_sort",
    );
}

// TC-5336 / UX-5339: waiting conversation row class/icon via DOM APIs.
#[test]
fn tc_5336_waiting_row_dom() {
    run_node_file_case(
        "editors/vscode/test/herdr-ux.test.js",
        "tc_5336_waiting_row_dom",
    );
}

// TC-5337 / FR-5340: go-to-waiting QuickPick order and switch.
#[test]
fn tc_5337_quick_pick_order() {
    run_node_file_case(
        "editors/vscode/test/herdr-ux.test.js",
        "tc_5337_quick_pick_order",
    );
}

// TC-5338 / FR-5342: send selection palette and editor context menu.
#[test]
fn tc_5338_send_selection_contributions() {
    run_node_file_case(
        "editors/vscode/test/herdr-ux.test.js",
        "tc_5338_send_selection_contributions",
    );
}

// TC-5339 / FR-5343: @path#L reference formatting.
#[test]
fn tc_5339_selection_reference_format() {
    run_node_file_case(
        "editors/vscode/test/herdr-ux.test.js",
        "tc_5339_selection_reference_format",
    );
}

// TC-5340 / UX-5344, INT-5345: untitled/outside warning and WSL/Windows relative paths.
#[test]
fn tc_5340_selection_paths_and_wsl() {
    run_node_file_case(
        "editors/vscode/test/herdr-ux.test.js",
        "tc_5340_selection_paths_and_wsl",
    );
}

// TC-5341 / UX-5346, INT-5347: insert composer text, keep draft, queue until ready.
#[test]
fn tc_5341_insert_composer_text() {
    run_node_file_case(
        "editors/vscode/test/herdr-ux.test.js",
        "tc_5341_insert_composer_text",
    );
}

// TC-5342 / FR-5348: parseFileRef accepts @path#L.
#[test]
fn tc_5342_parse_at_path_line_ref() {
    run_node_file_case(
        "editors/vscode/test/herdr-ux.test.js",
        "tc_5342_parse_at_path_line_ref",
    );
}

// TC-5343 / NFR-5349, NFR-5350: DOM/CSP/engine/token guards; existing UX contracts.
#[test]
fn tc_5343_dom_security_and_regression_guards() {
    run_node_file_case(
        "editors/vscode/test/herdr-ux.test.js",
        "tc_5343_dom_security_and_regression_guards",
    );
}

// TC-5360 / UX-5360: left-rail title is Projects (N), including Projects (0).
#[test]
fn tc_5360_projects_section_title() {
    run_node_file_case(
        "editors/vscode/test/projects-terminology.test.js",
        "tc_5360_projects_section_title",
    );
}

// TC-5361 / UX-5360, UX-5361: HTML fallback heading and Projects rail toggle.
#[test]
fn tc_5361_projects_html_and_toggle() {
    run_node_file_case(
        "editors/vscode/test/projects-terminology.test.js",
        "tc_5361_projects_html_and_toggle",
    );
}

// TC-5362 / UX-5361: expanded group button says New in this project.
#[test]
fn tc_5362_new_in_this_project_label() {
    run_node_file_case(
        "editors/vscode/test/projects-terminology.test.js",
        "tc_5362_new_in_this_project_label",
    );
}

// TC-5363 / UX-5362: file-open errors say project.
#[test]
fn tc_5363_project_path_errors() {
    run_node_file_case(
        "editors/vscode/test/projects-terminology.test.js",
        "tc_5363_project_path_errors",
    );
}

// TC-5364 / UX-5363, FR-5364: unknown action uses project; internal messages stay.
#[test]
fn tc_5364_internal_worktree_compatibility() {
    run_node_file_case(
        "editors/vscode/test/projects-terminology.test.js",
        "tc_5364_internal_worktree_compatibility",
    );
}

// TC-5365 / UX-5365: README describes the rail as Projects.
#[test]
fn tc_5365_readme_projects_terminology() {
    run_node_file_case(
        "editors/vscode/test/projects-terminology.test.js",
        "tc_5365_readme_projects_terminology",
    );
}

// TC-5366 / NFR-5366, NFR-5367: DOM text rendering and repo guards.
#[test]
fn tc_5366_dom_and_repo_guards() {
    run_node_file_case(
        "editors/vscode/test/projects-terminology.test.js",
        "tc_5366_dom_and_repo_guards",
    );
}

// TC-5367 / UX-5368: PR #540 waiting sort, QuickPick, status bar, and @path#L remain.
#[test]
fn tc_5367_herdr_ux_contracts_remain() {
    run_node_file_case(
        "editors/vscode/test/projects-terminology.test.js",
        "tc_5367_herdr_ux_contracts_remain",
    );
}

// TC-5368 / FR-5369: no remaining user-facing worktree wording.
#[test]
fn tc_5368_no_user_facing_worktree_wording() {
    run_node_file_case(
        "editors/vscode/test/projects-terminology.test.js",
        "tc_5368_no_user_facing_worktree_wording",
    );
}
