'use strict';

// UX-5026 / UX-5027: tokenize chat file paths and resolve openFile requests.

(function (root, factory) {
  if (typeof module === 'object' && module.exports) {
    module.exports = factory();
  } else {
    root.DmuxFileLinks = factory();
  }
})(typeof self !== 'undefined' ? self : this, function () {
  const URL_RE = /https?:\/\/[^\s]+/gi;
  const BACKTICK_RE = /`([^`\n]+)`/g;
  const BARE_RE = /(^|[^A-Za-z0-9_./\\-])((?:\.\.?\/)*(?:\/)?(?:[A-Za-z0-9._-]+\/)+[A-Za-z0-9._-]+(?::[1-9]\d*(?::[1-9]\d*)?)?|(?:\.\.?\/)*[A-Za-z0-9._-]+\.[A-Za-z][A-Za-z0-9]{1,10}(?::[1-9]\d*(?::[1-9]\d*)?)?)/g;

  function looksLikeVersion(value) {
    return /^v?\d+(?:\.\d+)+$/i.test(String(value || ''));
  }

  function isUrlLike(value) {
    const text = String(value || '');
    return /^https?:\/\//i.test(text) || text.indexOf('://') !== -1;
  }

  function parseFileRef(raw) {
    let text = String(raw || '').trim();
    if (!text) {
      return null;
    }
    if (text.charAt(0) === '`' && text.charAt(text.length - 1) === '`' && text.length >= 2) {
      text = text.slice(1, -1).trim();
    }
    if (!text || isUrlLike(text) || looksLikeVersion(text)) {
      return null;
    }
    const match = /^(.+?)(?::([1-9]\d*)(?::([1-9]\d*))?)?$/.exec(text);
    if (!match) {
      return null;
    }
    const filePath = match[1];
    if (!filePath || isUrlLike(filePath) || looksLikeVersion(filePath)) {
      return null;
    }
    const hasSlash = /[\\/]/.test(filePath);
    const hasExt = /\.[A-Za-z][A-Za-z0-9]{1,10}$/.test(filePath);
    if (!hasSlash && !hasExt) {
      return null;
    }
    const parsed = {
      path: filePath,
      raw: String(raw),
    };
    if (match[2]) {
      parsed.line = Number(match[2]);
    }
    if (match[3]) {
      parsed.column = Number(match[3]);
    }
    return parsed;
  }

  function collectRanges(source, regex) {
    const ranges = [];
    regex.lastIndex = 0;
    let match = regex.exec(source);
    while (match) {
      ranges.push([match.index, match.index + match[0].length]);
      match = regex.exec(source);
    }
    return ranges;
  }

  function overlaps(ranges, start, end) {
    return ranges.some(function (range) {
      return start < range[1] && end > range[0];
    });
  }

  function tokenizeFileLinks(text) {
    const source = String(text || '');
    if (!source) {
      return [];
    }
    const urlRanges = collectRanges(source, URL_RE);
    const hits = [];

    BACKTICK_RE.lastIndex = 0;
    let match = BACKTICK_RE.exec(source);
    while (match) {
      const start = match.index;
      const end = start + match[0].length;
      if (!overlaps(urlRanges, start, end)) {
        const parsed = parseFileRef(match[1]);
        if (parsed) {
          hits.push({
            start: start,
            end: end,
            parsed: parsed,
            display: match[0],
          });
        }
      }
      match = BACKTICK_RE.exec(source);
    }

    const covered = hits.map(function (hit) {
      return [hit.start, hit.end];
    });
    BARE_RE.lastIndex = 0;
    match = BARE_RE.exec(source);
    while (match) {
      const raw = match[2];
      const start = match.index + match[1].length;
      const end = start + raw.length;
      if (!overlaps(urlRanges, start, end) && !overlaps(covered, start, end)) {
        const parsed = parseFileRef(raw);
        if (parsed) {
          hits.push({
            start: start,
            end: end,
            parsed: parsed,
            display: raw,
          });
          covered.push([start, end]);
        }
      }
      match = BARE_RE.exec(source);
    }

    hits.sort(function (a, b) {
      return a.start - b.start;
    });

    const segments = [];
    let cursor = 0;
    hits.forEach(function (hit) {
      if (hit.start < cursor) {
        return;
      }
      if (hit.start > cursor) {
        segments.push({ type: 'text', text: source.slice(cursor, hit.start) });
      }
      const link = {
        type: 'link',
        path: hit.parsed.path,
        raw: hit.display,
      };
      if (hit.parsed.line) {
        link.line = hit.parsed.line;
      }
      if (hit.parsed.column) {
        link.column = hit.parsed.column;
      }
      segments.push(link);
      cursor = hit.end;
    });
    if (cursor < source.length) {
      segments.push({ type: 'text', text: source.slice(cursor) });
    }
    return segments;
  }

  function openFileMessage(link) {
    const message = {
      type: 'openFile',
      path: link && link.path,
    };
    if (link && link.line) {
      message.line = link.line;
    }
    if (link && link.column) {
      message.column = link.column;
    }
    return message;
  }

  function isInsideRoot(rootPath, candidate, pathMod) {
    const resolvedRoot = pathMod.resolve(rootPath);
    const resolvedCandidate = pathMod.resolve(candidate);
    const relative = pathMod.relative(resolvedRoot, resolvedCandidate);
    return relative === '' || (relative.indexOf('..') !== 0 && !pathMod.isAbsolute(relative));
  }

  function activeWorktreeRoot(snapshot, workspaceFolder) {
    const session = snapshot && snapshot.session;
    const workspaces = (session && Array.isArray(session.workspaces) ? session.workspaces : []);
    for (let i = 0; i < workspaces.length; i += 1) {
      const group = workspaces[i];
      if (group && group.current && group.path) {
        return group.path;
      }
    }
    if (snapshot && snapshot.workspace) {
      return snapshot.workspace;
    }
    return workspaceFolder || '';
  }

  function pickOpenRoot(snapshot, workspaceFolder, io) {
    const fs = io || (typeof require === 'function' ? require('fs') : null);
    const preferred = activeWorktreeRoot(snapshot, workspaceFolder);
    if (fs && preferred && fs.existsSync(preferred)) {
      return preferred;
    }
    if (fs && workspaceFolder && fs.existsSync(workspaceFolder)) {
      return workspaceFolder;
    }
    return preferred || workspaceFolder || '';
  }

  function resolveOpenFile(options) {
    const fs = (options && options.fs) || (typeof require === 'function' ? require('fs') : null);
    const pathMod = (options && options.path) || (typeof require === 'function' ? require('path') : null);
    const rootPath = options && options.root;
    const requestPath = String((options && options.pathValue) || (options && options.requestPath) || '');
    if (!fs || !pathMod) {
      return { ok: false, error: 'File open is unavailable.' };
    }
    if (!rootPath) {
      return { ok: false, error: 'No active worktree or workspace root is available.' };
    }
    if (!requestPath) {
      return { ok: false, error: 'File path is missing.' };
    }
    if (requestPath.indexOf('\0') !== -1) {
      return { ok: false, error: 'File path is invalid.' };
    }

    const resolvedRoot = pathMod.resolve(rootPath);
    const candidate = pathMod.isAbsolute(requestPath)
      ? pathMod.resolve(requestPath)
      : pathMod.resolve(resolvedRoot, requestPath);
    if (!isInsideRoot(resolvedRoot, candidate, pathMod)) {
      return { ok: false, error: 'File is outside the active worktree.' };
    }
    if (!fs.existsSync(candidate)) {
      return { ok: false, error: 'File not found: ' + requestPath };
    }

    let realRoot = resolvedRoot;
    try {
      if (fs.existsSync(resolvedRoot)) {
        realRoot = fs.realpathSync(resolvedRoot);
      }
    } catch (error) {
      realRoot = resolvedRoot;
    }
    let realFile;
    try {
      realFile = fs.realpathSync(candidate);
    } catch (error) {
      return { ok: false, error: 'File not found: ' + requestPath };
    }
    if (!isInsideRoot(realRoot, realFile, pathMod)) {
      return { ok: false, error: 'File is outside the active worktree.' };
    }
    const stat = fs.statSync(realFile);
    if (!stat.isFile()) {
      return { ok: false, error: 'Path is not a file: ' + requestPath };
    }

    const result = {
      ok: true,
      fsPath: realFile,
      path: requestPath,
    };
    if (options.line != null && options.line !== '') {
      const line = Number(options.line);
      if (!Number.isInteger(line) || line < 1) {
        return { ok: false, error: 'Line number is invalid.' };
      }
      result.line = line;
    }
    if (options.column != null && options.column !== '') {
      const column = Number(options.column);
      if (!Number.isInteger(column) || column < 1) {
        return { ok: false, error: 'Column number is invalid.' };
      }
      result.column = column;
    }
    return result;
  }

  return {
    parseFileRef: parseFileRef,
    tokenizeFileLinks: tokenizeFileLinks,
    openFileMessage: openFileMessage,
    activeWorktreeRoot: activeWorktreeRoot,
    pickOpenRoot: pickOpenRoot,
    resolveOpenFile: resolveOpenFile,
  };
});
