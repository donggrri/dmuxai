# SPEC: docs-tree

Status: Implemented (v0.2.1)
Created: 2026-10-17
Related: Dongjin dogfood 2026-10-17 23:38 ("Documents shows every file flat"); SPEC-docs-preview (FR-741..FR-759)

## 1. Decision summary

The dashboard Documents panel (SPEC-docs-preview FR-741) lists every workspace file as one flat, sorted list. In a real repo that is hundreds of rows.

Decision:

- Add a lazy, per-directory listing API.
- Render the files as a collapsible folder tree in a **right-hand sidebar**: toggleable, with its width persisted.
- Preview and edit keep using the existing `/api/docs/file`, `/api/docs/render` and view-ticket routes.
- Confinement (`docs::confine`), `IGNORED_DIRS`, the symlink rules and the caps are unchanged and reused.

## 4. Requirements

| ID | Priority | Requirement | Tests |
| --- | --- | --- | --- |
| FR-830 | Must | `GET /api/docs/tree?dir=<workspace-relative dir>` (empty = root) returns `{dir, entries, truncated}`. `entries` are the immediate children `{name, path, type: "dir"\|"file", kind, size, mtime_ms, editable, has_children}`, with directories first and then files, each sorted by name. Files use the same `kind`/`editable`/`size` as `/api/docs` (FR-741). Directories have `kind: "dir"`, `size: 0`, `editable: false`, and `has_children` = the directory has at least one non-ignored entry. Ignored directories and symlinked directories are omitted (as in `/api/docs`). File symlinks are listed only when they resolve inside the workspace. `entries` is capped at `MAX_LIST_ENTRIES` (the cap is a parameter of `list_children` so tests can use a small one), and `truncated` is set when the cap applies | TC-830, TC-831 |
| FR-831 | Must | `dir` goes through the same confinement as file reads. The `DocsError` → status mapping is reused: absolute paths, `..` escapes and symlinks leaving the workspace → 403 `path outside workspace`; an ignored directory → 404 (`NotFound`, as if absent); a missing directory → 404; a path that is a file → 400 `not a file`. The route requires dashboard auth like the other docs routes | TC-831, TC-832 |
| FR-832 | Must | Web: the Documents view is a right sidebar with a collapsible tree. Folders expand lazily (one request per first expand, then cached until refresh or a docs-change event invalidates that dir). Clicking a file opens the existing preview/edit pane. The path filter still works: it searches the flat list endpoint and shows the matches with their parent folders expanded | TC-833, TC-834 |
| FR-833 | Should | This SPEC owns the right sidebar shell: a shared region with tabs, Files first. SPEC-todo-sidebar FR-842 adds the To-dos tab to it. Expanded folders and the sidebar's open/closed state persist in `localStorage` per workspace. A header button `Files` toggles the sidebar on its Files tab | TC-833 |
| FR-4000 | Must | Clearing a non-empty `#docs-filter` restores the full tree immediately without a reload, using the expansion state captured before filtering began: folders expanded before filtering stay expanded and collapsed folders stay collapsed, and no filtered subset remains. Clearing an already-empty filter is a no-op; when no pre-filter snapshot exists, the persisted FR-833 expansion state is used. Expanding or collapsing while filtered does not replace the captured state (#403) | TC-833, TC-834 |
| UX-830 | Must | The tree is keyboard accessible (`role="tree"`/`treeitem`, `aria-expanded`, Up/Down/Left/Right/Enter) and readable at narrow widths: below 900px the sidebar becomes an overlay drawer | TC-833, TC-834 |

## 5. Acceptance scenarios and test design

| ID | Requirement | Level | Fixture | Oracle | Test |
| --- | --- | --- | --- | --- | --- |
| TC-830 | FR-830 | unit | temp workspace with nested dirs, `target/`, `.git/`, an in-workspace and an escaping symlink | Children of root and of a subdir have the right order, types, `has_children` and omissions | `src/docs/list.rs` `tc_830_tree_children_lists_one_level` |
| TC-831 | FR-830, FR-831 | integration | axum router + temp workspace | `/api/docs/tree` 200 for root and subdir; 403 for `../`, absolute and escaping symlink; 404 for missing and ignored; 400 for a file; `list_children` with a cap of 3 sets `truncated` | `src/web/docs_api.rs` `tc_831_tree_api_confined_and_bounded` |
| TC-832 | FR-831 | integration | router without token | 401 for `/api/docs/tree` | `src/web/docs_api.rs` `tc_832_docs_tree_requires_auth` |
| TC-833 | FR-832, FR-833, FR-4000, UX-830 | unit (asset) | index.html, docs.js, docs.css | Sidebar container with a toggle button, `role="tree"`, lazy-expand fetch of `/api/docs/tree`, `localStorage` persistence, keyboard handlers, a narrow-width drawer media query; filtering captures the pre-filter expansion state and clearing restores it | `src/web/assets.rs` `tc_833_docs_tree_sidebar_assets`, `tc_833_docs_filter_clear_restores_tree` |
| TC-834 | FR-832, FR-4000, UX-830 | e2e (ignored, headless Chrome) | demo workspace | Expanding a folder shows children; clicking a file opens the preview; typing a filter then clearing it restores the full tree and the pre-filter expansion without a reload; screenshot captured | `tests/web_docs_preview.rs` `tc_834_docs_tree_renders_in_headless_chrome`, `tc_834_docs_filter_clear_in_headless_chrome` |
