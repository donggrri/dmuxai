# PLAN: VS Code/Cursor slash-command palette and gate routing

Status: complete
Spec: [SPEC-vscode-slash-command-palette.md](../specs/SPEC-vscode-slash-command-palette.md)
Issue: #536
IDs: UX/FR/INT/NFR/TC-5300..5313

## Smallest change

Add `/workflow` to `SLASH_COMMANDS` and normalize slash input (`trim_start` plus
lowercase command name) in `classify` / dashboard detection. Dashboard submits
keep TUI pickers closed and write usage lines for `/agent`, `/conversations`,
and `/details`. `/quit` on a dashboard submit writes guidance and does not set
`exit`. An open grill still 409s plain text, but slash commands proceed.

The extension host sends `humanRequestHeaders` and a matching `Origin` on
`POST /api/prompt`. `lib/slashPalette.js` renders the popup with DOM APIs.
`gateUx.routeComposerSend` and `extension.js` forward slash text as `send`.
`pendingWorkflowConfirm` shows Yes/No composer actions.

`/workflow` also needs a dashboard parity mapping so TC-787 still holds.

No new MCP tool. No new HTTP route.

## Order

1. Spec rows UX-5300..NFR-5311, this plan, and the task list.
2. Backend catalog, normalization, grill slash pass-through, dashboard feedback, `/quit` guard.
3. Extension palette helper, CSS, host prompt headers, gate slash routing, workflow confirm.
4. Node tests TC-5300..TC-5305 and TC-5309..TC-5312, Rust TC-5303/5306/5307/5308/5310/5313, `editor_cursor` wrappers.
5. CHANGELOG, review, and gates.

## Risks

- `/plugin` stays refused if `Origin` is missing. Mitigation: INT-5304 sets `Origin` from the dashboard base URL; Node fetch allows that header.
- Adding `/workflow` to `SLASH_COMMANDS` fails TC-787 without parity. Mitigation: map `/workflow` to the existing workflow toggle.
- Grill cancel currently 409s. Mitigation: FR-5306 lets slash commands through before the grill busy return.
- XSS through command descriptions. Mitigation: `textContent` only (NFR-5311).

## Rollback

Revert the palette helper, host prompt headers, slash normalization, and dashboard feedback. TUI slash commands and grill cards stay as they were.
