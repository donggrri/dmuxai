# PLAN: Cursor sidebar image paste and attachments

Status: complete
Spec: [SPEC-cursor-sidebar-mcp.md](../specs/SPEC-cursor-sidebar-mcp.md)
Issue: #508
IDs: FR/UX/INT/NFR/BR/TC-5090..5099

## Smallest change

Reuse the shipped dashboard attachment store and `POST /api/prompt`
`attachments` names. The sidebar becomes another composer for that protocol.
Do not add MCP tools or a second image path convention.

Linux writes `<workspace>/.dmuxai/attachments/web-<uuid>.<ext>`. Windows+WSL
writes the same Linux path through `wsl.exe` stdin so the WSL agent can read
the file. `.dmuxai/` is already gitignored; the writer also ensures
`.dmuxai/.gitignore` contains `*`.

Image-only send needs `POST /api/prompt` and dashboard submit to accept empty
text when attachments are present. Empty text with no attachments stays
rejected.

## Order

1. Spec, plan, and tasks for FR-5090..NFR-5098.
2. Composer helpers, host validation/write/prune, sidebar paste/attach UI.
3. Session prompt payload with attachment names; image-only dashboard submit.
4. Node tests TC-5090..TC-5094 and `editor_cursor` wrappers.
5. CHANGELOG, README, review, and gates.

## Risks

- Writing through a shell would leak paths. Mitigation: `wsl.exe` argv only,
  generated file names, stdin for bytes.
- Pruning the shared attachments directory can hide old dashboard previews.
  Mitigation: 24-hour age gate; document residual risk.
- CSP `img-src` must stay limited to local `blob:` / `data:` previews.

## Rollback

Revert `editors/vscode` attachment UI and the empty-text-with-attachments
prompt allowance. Existing dashboard `/api/attachments` stays.
