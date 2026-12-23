'use strict';

// UX-5026 / UX-5027 / UX-5211..UX-5216: tokenize chat file paths and resolve openFile requests.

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
  const AT_REF_RE = /(^|[^A-Za-z0-9_./\\-])(@(?:\.\.?\/)*(?:[A-Za-z0-9._-]+\/)*[A-Za-z0-9._-]+(?:\.[A-Za-z][A-Za-z0-9]{1,10})?#L[1-9]\d*(?:-[1-9]\d*)?)/g;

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
    if (text.charAt(0) === '@') {
      text = text.slice(1).trim();
    }
    const atMatch = /^(.+?)#L([1-9]\d*)(?:-([1-9]\d*))?$/.exec(text);
    if (atMatch) {
      const atPath = atMatch[1];
      if (!atPath || isUrlLike(atPath) || looksLikeVersion(atPath)) {
        return null;
      }
      const atSlash = /[\\/]/.test(atPath);
      const atExt = /\.[A-Za-z][A-Za-z0-9]{1,10}$/.test(atPath);
      if (!atSlash && !atExt) {
        return null;
      }
      const atParsed = {
        path: atPath,
        raw: String(raw),
        line: Number(atMatch[2]),
      };
      if (atMatch[3]) {
        atParsed.endLine = Number(atMatch[3]);
      }
      return atParsed;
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

  function isPlannedWorkflowDoc(filePath) {
    const normalized = String(filePath || '').replace(/\\/g, '/');
    return /(?:^|\/)(?:SPEC|PLAN|TASKS)-[A-Za-z0-9][A-Za-z0-9._-]*\.md$/i.test(normalized);
  }

  function isPendingConfirmMessage(text) {
    const source = String(text || '');
    return /Nothing is written before you confirm/i.test(source)
      || /created after Confirm/i.test(source)
      || source.indexOf('확정 후 생성') !== -1
      || source.indexOf('그릴 인터뷰 확인') !== -1
      || /Grill interview confirmation/i.test(source);
  }

  function plannedDocMissingNotice(requestPath) {
    return 'This file is created after you confirm the interview: ' + requestPath;
  }

  function shouldLinkFileRef(parsed, source, options) {
    if (!parsed || !parsed.path) {
      return false;
    }
    if (!isPlannedWorkflowDoc(parsed.path)) {
      return true;
    }
    const exists = options && typeof options.exists === 'function' ? options.exists : null;
    if (exists) {
      return Boolean(exists(parsed.path));
    }
    return !isPendingConfirmMessage(source);
  }

  function normalizeSlashes(value) {
    return String(value || '').replace(/\\/g, '/');
  }

  function trimTrailingSlash(value) {
    const text = String(value || '');
    if (text === '/' || /^[a-zA-Z]:[\\/]?$/.test(text)) {
      return text;
    }
    return text.replace(/[\\/]+$/, '');
  }

  function parseWslUnc(value) {
    const raw = String(value || '');
    const match = /^[/\\]{2}wsl(?:\$|\.localhost)[/\\]([^/\\]+)(?:[/\\](.*))?$/i.exec(raw);
    if (!match) {
      return null;
    }
    const rest = String(match[2] || '').replace(/\\/g, '/');
    return {
      distro: match[1],
      host: /wsl\$/i.test(raw) ? 'wsl$' : 'wsl.localhost',
      linuxPath: '/' + rest,
    };
  }

  function parseWindowsDrive(value) {
    const match = /^([a-zA-Z]):(?:[\\/](.*))?$/.exec(String(value || ''));
    if (!match) {
      return null;
    }
    return {
      drive: match[1].toLowerCase(),
      rest: String(match[2] || '').replace(/\\/g, '/'),
    };
  }

  function parseMntDrive(value) {
    const match = /^\/mnt\/([a-zA-Z])(?:\/(.*))?$/.exec(normalizeSlashes(value));
    if (!match) {
      return null;
    }
    return {
      drive: match[1].toLowerCase(),
      rest: match[2] || '',
    };
  }

  function toComparableLinuxPath(value) {
    const unc = parseWslUnc(value);
    if (unc) {
      return trimTrailingSlash(unc.linuxPath) || '/';
    }
    const drive = parseWindowsDrive(value);
    if (drive) {
      return trimTrailingSlash('/mnt/' + drive.drive + (drive.rest ? '/' + drive.rest : ''));
    }
    const posix = normalizeSlashes(value);
    return trimTrailingSlash(posix) || posix;
  }

  function windowsDrivePathFromLinux(linuxPath) {
    const mnt = parseMntDrive(linuxPath);
    if (!mnt) {
      return '';
    }
    return mnt.drive.toUpperCase() + ':\\' + String(mnt.rest || '').replace(/\//g, '\\');
  }

  function wslUncPathFromLinux(linuxPath, distro, host) {
    if (!distro) {
      return '';
    }
    const rest = normalizeSlashes(linuxPath).replace(/^\//, '').replace(/\//g, '\\');
    return '\\\\' + (host || 'wsl.localhost') + '\\' + distro + (rest ? '\\' + rest : '');
  }

  function distroFromPaths(paths) {
    for (let i = 0; i < paths.length; i += 1) {
      const unc = parseWslUnc(paths[i]);
      if (unc && unc.distro) {
        return unc.distro;
      }
    }
    return '';
  }

  function isHostAbsolute(value) {
    const text = String(value || '');
    return text.charAt(0) === '/'
      || /^[a-zA-Z]:[\\/]/.test(text)
      || /^[/\\]{2}[^/\\]/.test(text);
  }

  function hostPathCandidates(value, hints) {
    const candidates = [];
    function add(item) {
      if (item && candidates.indexOf(item) === -1) {
        candidates.push(item);
      }
    }
    add(value);
    const linux = toComparableLinuxPath(value);
    add(linux);
    const drivePath = windowsDrivePathFromLinux(linux);
    if (drivePath) {
      add(drivePath);
      add(drivePath.replace(/\\/g, '/'));
    }
    const distro = distroFromPaths([value].concat(hints || []));
    if (distro && linux.charAt(0) === '/') {
      add(wslUncPathFromLinux(linux, distro, 'wsl.localhost'));
      add(wslUncPathFromLinux(linux, distro, 'wsl$'));
    }
    return candidates;
  }

  function firstExistingPath(candidates, fs) {
    if (!fs || typeof fs.existsSync !== 'function') {
      return '';
    }
    for (let i = 0; i < candidates.length; i += 1) {
      try {
        if (candidates[i] && fs.existsSync(candidates[i])) {
          return candidates[i];
        }
      } catch (error) {
        // Ignore host-invalid path forms and keep looking.
      }
    }
    return '';
  }

  function joinRootStyle(rootPath, relativePosix) {
    const rel = String(relativePosix || '').replace(/^\/+/, '');
    if (parseWslUnc(rootPath) || parseWindowsDrive(rootPath) || String(rootPath || '').indexOf('\\') !== -1) {
      const base = trimTrailingSlash(rootPath);
      return rel ? base + '\\' + rel.replace(/\//g, '\\') : base;
    }
    const base = trimTrailingSlash(normalizeSlashes(rootPath));
    return rel ? base + '/' + rel : base;
  }

  function alignPathToRoot(requestPath, rootPath) {
    if (!isHostAbsolute(requestPath)) {
      return requestPath;
    }
    const requestLinux = toComparableLinuxPath(requestPath);
    const rootLinux = toComparableLinuxPath(rootPath);
    if (requestLinux === rootLinux) {
      return rootPath;
    }
    if (rootLinux && requestLinux.indexOf(rootLinux + '/') === 0) {
      return joinRootStyle(rootPath, requestLinux.slice(rootLinux.length + 1));
    }
    return requestPath;
  }

  function pathApiForRoot(rootPath, pathMod) {
    const mod = pathMod || {};
    if ((parseWindowsDrive(rootPath) || parseWslUnc(rootPath)) && mod.win32) {
      return mod.win32;
    }
    if (String(rootPath || '').charAt(0) === '/' && mod.posix) {
      return mod.posix;
    }
    return mod;
  }

  function workspaceFileExists(rootPath, requestPath, io, pathMod) {
    const fs = io || (typeof require === 'function' ? require('fs') : null);
    const paths = pathApiForRoot(rootPath, pathMod || (typeof require === 'function' ? require('path') : null));
    if (!fs || !paths || !rootPath || !requestPath) {
      return false;
    }
    try {
      const aligned = alignPathToRoot(requestPath, rootPath);
      const candidate = isHostAbsolute(aligned)
        ? paths.resolve(aligned)
        : paths.resolve(rootPath, aligned);
      if (fs.existsSync(candidate) && fs.statSync(candidate).isFile()) {
        return true;
      }
      const convertedRoot = firstExistingPath(hostPathCandidates(rootPath, [rootPath]), fs) || rootPath;
      const converted = alignPathToRoot(requestPath, convertedRoot);
      const convertedCandidate = isHostAbsolute(converted)
        ? paths.resolve(converted)
        : paths.resolve(convertedRoot, converted);
      return fs.existsSync(convertedCandidate) && fs.statSync(convertedCandidate).isFile();
    } catch (error) {
      return false;
    }
  }

  function linkOptionsForSnapshot(snapshot, workspaceFolder) {
    if (typeof require !== 'function') {
      return {};
    }
    let fs;
    let pathMod;
    try {
      fs = require('fs');
      pathMod = require('path');
    } catch (error) {
      return {};
    }
    const root = pickOpenRoot(snapshot, workspaceFolder || (snapshot && snapshot.workspace) || '', fs);
    if (!root || !fs.existsSync(root)) {
      return {};
    }
    return {
      exists: function (requestPath) {
        return workspaceFileExists(root, requestPath, fs, pathMod);
      },
    };
  }

  function tokenizeFileLinks(text, options) {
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
        if (parsed && shouldLinkFileRef(parsed, source, options)) {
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
    AT_REF_RE.lastIndex = 0;
    match = AT_REF_RE.exec(source);
    while (match) {
      const raw = match[2];
      const start = match.index + match[1].length;
      const end = start + raw.length;
      if (!overlaps(urlRanges, start, end) && !overlaps(covered, start, end)) {
        const parsed = parseFileRef(raw);
        if (parsed && shouldLinkFileRef(parsed, source, options)) {
          hits.push({
            start: start,
            end: end,
            parsed: parsed,
            display: raw,
          });
          covered.push([start, end]);
        }
      }
      match = AT_REF_RE.exec(source);
    }
    BARE_RE.lastIndex = 0;
    match = BARE_RE.exec(source);
    while (match) {
      const raw = match[2];
      const start = match.index + match[1].length;
      const end = start + raw.length;
      if (!overlaps(urlRanges, start, end) && !overlaps(covered, start, end)) {
        const parsed = parseFileRef(raw);
        if (parsed && shouldLinkFileRef(parsed, source, options)) {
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
    try {
      const resolvedRoot = pathMod.resolve(rootPath);
      const resolvedCandidate = pathMod.resolve(candidate);
      const relative = pathMod.relative(resolvedRoot, resolvedCandidate);
      if (relative === '' || (relative.indexOf('..') !== 0 && !pathMod.isAbsolute(relative))) {
        return true;
      }
    } catch (error) {
      // Fall through to comparable WSL/Windows roots.
    }
    const rootLinux = toComparableLinuxPath(rootPath);
    const candidateLinux = toComparableLinuxPath(candidate);
    return Boolean(rootLinux) && (candidateLinux === rootLinux || candidateLinux.indexOf(rootLinux + '/') === 0);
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
    const hints = [
      preferred,
      workspaceFolder,
      snapshot && snapshot.workspace,
    ];
    const session = snapshot && snapshot.session;
    const workspaces = (session && Array.isArray(session.workspaces) ? session.workspaces : []);
    for (let i = 0; i < workspaces.length; i += 1) {
      if (workspaces[i] && workspaces[i].path) {
        hints.push(workspaces[i].path);
      }
    }
    if (fs && preferred && fs.existsSync(preferred)) {
      return preferred;
    }
    if (fs && workspaceFolder && fs.existsSync(workspaceFolder)) {
      return workspaceFolder;
    }
    const preferredHit = firstExistingPath(hostPathCandidates(preferred, hints), fs);
    if (preferredHit) {
      return preferredHit;
    }
    const folderHit = firstExistingPath(hostPathCandidates(workspaceFolder, hints), fs);
    if (folderHit) {
      return folderHit;
    }
    return preferred || workspaceFolder || '';
  }

  function resolveOpenFile(options) {
    const fs = (options && options.fs) || (typeof require === 'function' ? require('fs') : null);
    const rawPathMod = (options && options.path) || (typeof require === 'function' ? require('path') : null);
    let rootPath = options && options.root;
    const requestPath = String((options && options.pathValue) || (options && options.requestPath) || '');
    if (!fs || !rawPathMod) {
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

    const existingRoot = firstExistingPath(hostPathCandidates(rootPath, [rootPath, requestPath]), fs);
    if (existingRoot) {
      rootPath = existingRoot;
    }
    const pathMod = pathApiForRoot(rootPath, rawPathMod);
    const alignedRequest = alignPathToRoot(requestPath, rootPath);
    const resolvedRoot = pathMod.resolve(rootPath);
    const candidate = isHostAbsolute(alignedRequest)
      ? pathMod.resolve(alignedRequest)
      : pathMod.resolve(resolvedRoot, alignedRequest);
    if (!isInsideRoot(resolvedRoot, candidate, pathMod)) {
      return { ok: false, error: 'File is outside the active worktree.' };
    }
    if (!fs.existsSync(candidate)) {
      if (isPlannedWorkflowDoc(requestPath)) {
        return { ok: false, error: plannedDocMissingNotice(requestPath) };
      }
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
      if (isPlannedWorkflowDoc(requestPath)) {
        return { ok: false, error: plannedDocMissingNotice(requestPath) };
      }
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
    isPlannedWorkflowDoc: isPlannedWorkflowDoc,
    plannedDocMissingNotice: plannedDocMissingNotice,
    linkOptionsForSnapshot: linkOptionsForSnapshot,
    toComparableLinuxPath: toComparableLinuxPath,
    hostPathCandidates: hostPathCandidates,
    alignPathToRoot: alignPathToRoot,
    parseWslUnc: parseWslUnc,
    parseWindowsDrive: parseWindowsDrive,
    parseMntDrive: parseMntDrive,
  };
});
