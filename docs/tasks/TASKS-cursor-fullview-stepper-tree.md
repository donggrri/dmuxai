# TASKS: Cursor full view, phase stepper, and conversation tree

Spec: [SPEC-cursor-sidebar-mcp.md](../specs/SPEC-cursor-sidebar-mcp.md)
Plan: [PLAN-cursor-fullview-stepper-tree.md](../plans/PLAN-cursor-fullview-stepper-tree.md)

## Part A (Code)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Open `dmuxai.openFullView` from the header button and the command palette, and post one view payload to the sidebar and the editor tab | UX-5150, NFR-5155 | `node --test editors/vscode/test/*.test.js` (`tc_5150_full_view_command_syncs_sidebar_and_panel`) |
| [x] | Show the five-phase stepper with status glyphs and the active agent | UX-5151 | `node --test editors/vscode/test/*.test.js` (`tc_5151_phase_stepper_shows_agent_and_status`) |
| [x] | Collapse the narrow sidebar to a phase badge and a collapsible sub-task list | UX-5152 | `node --test editors/vscode/test/*.test.js` (`tc_5152_narrow_sidebar_compact_phase_badge`) |
| [x] | Render the main conversation as the parent and executable steps as children; keep a plain row when there are no steps | FR-5153 | `node --test editors/vscode/test/*.test.js` (`tc_5153_conversation_tree_main_and_subtasks`) |
| [x] | Scope the chat to the planning transcript or one step, and keep a running step streaming | FR-5154 | `node --test editors/vscode/test/*.test.js` (`tc_5154_scoped_chat_main_versus_step_stream`) |
| [x] | Read the #517 changed-files slot, mark failed and cancelled phases, and avoid `innerHTML` in the new modules | FR-5154, NFR-5155 | `node --test editors/vscode/test/*.test.js` (`tc_5155_changed_files_slot_and_safe_dom`) |
| [x] | Navigate from a phase pill to that step, and clear a missing step or a conversation switch | UX-5151, FR-5153 | `node --test editors/vscode/test/*.test.js` (`tc_5156_phase_click_selects_step_and_isolates_conversations`) |
| [x] | Rust `editor_cursor` wrappers for TC-5150..TC-5156 | UX-5150, UX-5151, UX-5152, FR-5153, FR-5154, NFR-5155 | `cargo test --locked --test editor_cursor` |

## Part B (Docs)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Spec, README, CHANGELOG, review | UX-5150, UX-5151, UX-5152, FR-5153, FR-5154, NFR-5155 | `python3 scripts/check-spec.py docs/specs/SPEC-cursor-sidebar-mcp.md` |
