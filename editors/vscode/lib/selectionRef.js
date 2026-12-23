'use strict';

// FR-5343 / UX-5344 / INT-5345 / UX-5346: editor selection to @path#L composer text.

const { toComparableLinuxPath } = require('./fileLinks');

const UNTITLED_WARNING = 'Save the file in the workspace before sending a selection to DmuxAI.';
const OUTSIDE_WARNING = 'The selected file is outside the workspace, so DmuxAI cannot build a relative path.';
const NO_EDITOR_WARNING = 'Open a workspace file before sending a selection to DmuxAI.';

function normalizeRoots(roots) {
  return (roots || []).map(function (root) {
    return String(root || '');
  }).filter(Boolean);
}

function isSafeRelativePath(relative) {
  const normalized = String(relative || '').replace(/\\/g, '/');
  if (!normalized || normalized === '..' || normalized.indexOf('../') === 0) {
    return false;
  }
  return normalized.split('/').every(function (segment) {
    return Boolean(segment) && segment !== '..';
  });
}

function relativeWorkspacePath(filePath, workspaceRoots) {
  const fileLinux = toComparableLinuxPath(filePath);
  if (!fileLinux) {
    return '';
  }
  const roots = normalizeRoots(workspaceRoots);
  for (let i = 0; i < roots.length; i += 1) {
    const rootLinux = toComparableLinuxPath(roots[i]);
    if (!rootLinux) {
      continue;
    }
    if (fileLinux === rootLinux) {
      return '';
    }
    const prefix = rootLinux === '/' ? '/' : rootLinux + '/';
    if (fileLinux.indexOf(prefix) === 0) {
      const relative = fileLinux.slice(prefix.length).replace(/^\/+/, '');
      if (isSafeRelativePath(relative)) {
        return relative;
      }
    }
  }
  return '';
}

function adjustedLineRange(selection) {
  const start = (selection && selection.start) || {};
  const end = (selection && selection.end) || start;
  let startLine = Number(start.line) || 0;
  let endLine = Number(end.line);
  if (!Number.isFinite(endLine)) {
    endLine = startLine;
  }
  const startChar = Number(start.character) || 0;
  const endChar = Number(end.character) || 0;
  const empty = startLine === endLine && startChar === endChar;
  if (!empty && startChar === 0 && endChar === 0 && endLine > startLine) {
    endLine -= 1;
  }
  if (endLine < startLine) {
    endLine = startLine;
  }
  return {
    startLine: startLine + 1,
    endLine: endLine + 1,
  };
}

function formatPathRef(relativePath, startLine, endLine) {
  const pathText = String(relativePath || '').replace(/\\/g, '/');
  if (startLine === endLine) {
    return '@' + pathText + '#L' + startLine;
  }
  return '@' + pathText + '#L' + startLine + '-' + endLine;
}

function formatEditorSelections(input) {
  const source = input || {};
  const scheme = String(source.scheme || '');
  const fsPath = String(source.fsPath || '');
  if (!fsPath && scheme !== 'untitled') {
    return { ok: false, error: NO_EDITOR_WARNING };
  }
  if (scheme === 'untitled' || source.untitled === true) {
    return { ok: false, error: UNTITLED_WARNING };
  }
  const relative = relativeWorkspacePath(fsPath, source.workspaceRoots);
  if (!relative) {
    return { ok: false, error: OUTSIDE_WARNING };
  }
  const selections = Array.isArray(source.selections) && source.selections.length
    ? source.selections
    : [{ start: { line: 0, character: 0 }, end: { line: 0, character: 0 } }];
  const refs = selections.map(function (selection) {
    const range = adjustedLineRange(selection);
    return formatPathRef(relative, range.startLine, range.endLine);
  });
  return {
    ok: true,
    text: refs.join(' '),
    relativePath: relative,
    refs: refs,
  };
}

function insertComposerSnippet(value, start, end, snippet) {
  const text = String(value == null ? '' : value);
  const insert = String(snippet == null ? '' : snippet);
  let from = Number(start);
  let to = Number(end);
  if (!Number.isInteger(from) || from < 0) {
    from = text.length;
  }
  if (!Number.isInteger(to) || to < 0) {
    to = from;
  }
  if (from > text.length) {
    from = text.length;
  }
  if (to > text.length) {
    to = text.length;
  }
  if (to < from) {
    const swap = from;
    from = to;
    to = swap;
  }
  const before = text.slice(0, from);
  const after = text.slice(to);
  const padBefore = before && !/\s$/.test(before) ? ' ' : '';
  const padAfter = after && !/^\s/.test(after) ? ' ' : '';
  const next = before + padBefore + insert + padAfter + after;
  const caret = before.length + padBefore.length + insert.length + padAfter.length;
  return {
    value: next,
    caret: caret,
  };
}

module.exports = {
  UNTITLED_WARNING,
  OUTSIDE_WARNING,
  NO_EDITOR_WARNING,
  isSafeRelativePath,
  relativeWorkspacePath,
  adjustedLineRange,
  formatPathRef,
  formatEditorSelections,
  insertComposerSnippet,
};
