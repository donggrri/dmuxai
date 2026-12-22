# TASKS: Pre-confirm SPEC/PLAN paths are not broken file links

Spec: [SPEC-preconfirm-spec-plan-links.md](../specs/SPEC-preconfirm-spec-plan-links.md)
Plan: [PLAN-preconfirm-spec-plan-links.md](../plans/PLAN-preconfirm-spec-plan-links.md)

## Part A (Code)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Mark confirmation-card SPEC/PLAN paths as pending creation in English and Korean | UX-5190 | `cargo test --locked --lib tc_5190_confirmation_card_marks_planned_paths_pending` |
| [x] | Keep uncreated planned SPEC/PLAN paths from becoming sidebar file links | UX-5191 | `node --test editors/vscode/test/cursor-sidebar.test.js` |
| [x] | After Confirm writes the files, planned paths and `Wrote` paths open as links | UX-5192 | `node --test editors/vscode/test/cursor-sidebar.test.js` |
| [x] | Missing planned-path open shows a friendly notice; ordinary missing files keep `File not found` | UX-5193 | `node --test editors/vscode/test/cursor-sidebar.test.js` |
| [x] | Existing workspace file links still tokenize and open | UX-5194 | `node --test editors/vscode/test/cursor-sidebar.test.js` |
| [x] | No new `innerHTML`, no new MCP tool, `sidebar.js` unchanged | NFR-5195 | `node --test editors/vscode/test/cursor-sidebar.test.js` |
| [x] | Convert `/mnt/<drive>` and Windows drive roots when opening files | UX-5196 | `node --test editors/vscode/test/cursor-sidebar.test.js` |
| [x] | Convert `\\wsl.localhost` and `\\wsl$` roots when opening files | UX-5196 | `node --test editors/vscode/test/cursor-sidebar.test.js` |
| [x] | After Confirm, written SPEC/PLAN files open across mixed WSL/Windows roots | UX-5196, UX-5192 | `node --test editors/vscode/test/cursor-sidebar.test.js` |

## Part B (Docs)

| Done | Task | Requirement IDs | Test command |
| --- | --- | --- | --- |
| [x] | Spec, CHANGELOG, review | UX-5190..UX-5196 | `python3 scripts/check-spec.py --all` |
