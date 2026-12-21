# PLAN: Consolidate human gates into interview confirmation

Related: [SPEC-consolidate-human-gates](../specs/SPEC-consolidate-human-gates.md), GitHub #519.
IDs: FR-5140, FR-5141, UX-5142, UX-5143, UX-5144, NFR-5145, BR-5146, UX-5147.

## Order

1. Extend the interview confirmation card with the SPEC summary and an
   execution preview assigned to the record's runner (FR-5140, TC-5140).
2. After a successful interview doc write, approve the plan and skip SPEC
   review unless strict review, a revision note, or `--plan-only` is set
   (FR-5140, FR-5141, BR-5146, TC-5140, TC-5141, TC-5146).
3. Parse `--strict-review` on `run`, `todo run`, and `interview confirm`.
   A revision note is stored on the interview record and copied into the
   doc-write prompt (FR-5141, NFR-5145, TC-5141, TC-5145).
4. Add `editors/vscode/lib/gateUx.js` and keep `sidebar.js` to calling it for
   the confirm card, badge, stepper, and plan text (UX-5142..UX-5144, TC-5142..TC-5145).
   Clear the shared interview input on Send and on an answers-to-confirm
   transition so a leftover answer is not posted as `revision` (UX-5147, TC-5147).
5. Show the same confirm summary, plan preview, and optional revision on the
   web session card and the board drawer.

## Risks

- Existing grill tests that expected `awaiting_approval` after a default
  confirm must opt into strict review. `tc_3908` does that.
- `--plan-only` and non-interview plans must keep today's approval stop.
- The stored interview spec job stays unchanged so `interview_spec_binding`
  keeps working. Only display text is rewritten.

## Rollback

Revert this change. Interview JSON written with the new fields still loads
under the old code because unknown fields are ignored and the new fields have
defaults. No schema migration and no workflow file change.
