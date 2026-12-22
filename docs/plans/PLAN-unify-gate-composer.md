# PLAN: Unify gate input on the main chat composer

Related: [SPEC-unify-gate-composer](../specs/SPEC-unify-gate-composer.md), GitHub #524.
IDs: UX-5180, UX-5181, UX-5182, UX-5183, UX-5184, UX-5185, FR-5186, FR-5187, NFR-5188, BR-5189, UX-5190, UX-5191, UX-5192.

## Order

1. Write the spec, this plan, and the task list (UX-5180..UX-5192).
2. Remove gate-card textareas from `sidebar.html`. Keep compact action bars.
   Route `#input` through helpers in `editors/vscode/lib/gateUx.js`
   (UX-5180..UX-5185, UX-5191, UX-5192, NFR-5188, TC-5180..TC-5185).
3. Clear `#input` on gate Send/Confirm and on answers→confirm. Same-phase
   polls must not wipe a revision the human is typing (UX-5184, TC-5184).
4. Stop emitting the answers-stage `Grill round` system block when the agent
   questions are already in the transcript. Keep the raw `❓ **Qn**` reply on
   resume (FR-5186, FR-5187, UX-5190, TC-5186, TC-5187).
5. Update node tests, `src/app.rs` grill tests, `tests/editor_cursor.rs`
   wrappers, README, and CHANGELOG.

## Risks

- UX-5142 / UX-5028 / UX-5029 tests currently expect a revision field, Edit,
  Reject, and a question summary on the interview card. Those assertions move
  to the main composer and compact Cancel actions.
- `tc_3910` currently reads `Auth provider` from the last system message.
  After this change that text lives on the agent reply.
- FR-4707 tests currently hide `**Q1**` and require one `Grill round` block.
  Resume must keep the agent reply instead.
- Plan/SPEC `Cancel` maps to the existing `reject` decision so humans can
  still stop a waiting plan or review.

## Rollback

Revert this change. No interview JSON, SQLite, MCP, or workflow migration is
involved. Older VSIX builds still show the extra textareas until the extension
is rebuilt.
