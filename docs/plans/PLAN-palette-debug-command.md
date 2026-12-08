# PLAN: Debug command in the Ctrl+K palette

Spec: `docs/specs/SPEC-palette-debug-command.md` (#484)

## Approach

1. `src/app.rs`: add `SlashAction::Debug` and a `/debug` entry in `SLASH_COMMANDS` (count 19 -> 20); handle it next to `/direct` and reuse `submit_direct_run` with the template-expanded prompt. Same guards as `/direct` (grill open, plan gate, busy agent).
2. Debug template: a small builder (`debug_prompt(bug)`) next to the other prompt helpers, reusing the existing DATA-block delimiting (`reject_data` pattern in `src/graph/judge.rs`). Four stage headings and the reproduce-first / no-edit-if-not-reproduced / verify rules.
3. `src/web/assets/session.js`: add `'/debug'` to `ACTIONS` (askText, required, `sendPrompt('/debug ' + t)`) and to `PARITY_IDS`. `src/web/parity.rs`: add the entry. The palette list comes from `session.commands`, so no other web change.
4. Docs: README and `docs/API.md` slash command lists; CHANGELOG entry.
5. Tests per the spec mapping. The browser test follows `tests/web_tab_trim.rs`.

## Risks and rollback

- Transcript shows expanded template instead of typed text: set the displayed text separately from the agent prompt (FR-4665 is Should).
- Slash command count assertions elsewhere: update the counts in the same change.
- Rollback: revert the commit; no persistent data or protocol changes.

## Dependency order

Template builder -> slash handler -> web palette entry -> docs -> tests.
