'use strict';

// FR-5130..NFR-5136: per-agent changed files for the Cursor sidebar.
// Reuses GET /api/docs/changes (FR-748 / FR-4801). No new MCP tools.

(function (root, factory) {
  const api = factory();
  if (typeof module === 'object' && module.exports) {
    module.exports = api;
  }
  if (root) {
    root.DmuxChangedFiles = api;
  }
})(typeof globalThis !== 'undefined' ? globalThis : this, function () {
  const PRIMARY_AGENTS = ['cursor-agent', 'agy', 'opencode'];

  function canonicalAgentId(value) {
    const id = String(value || '').trim().toLowerCase();
    if (!id) {
      return '';
    }
    if (id === 'cursor-agent' || id === 'cursor' || id === 'agent') {
      return 'cursor-agent';
    }
    return id;
  }

  function statusBadge(change) {
    const value = String(change || '').trim().toLowerCase();
    if (value === 'created' || value === 'a' || value === 'added') {
      return 'A';
    }
    if (value === 'deleted' || value === 'd') {
      return 'D';
    }
    return 'M';
  }

  function finiteCount(value) {
    return typeof value === 'number' && Number.isFinite(value) ? value : null;
  }

  function addCount(current, value) {
    const next = finiteCount(value);
    if (next == null) {
      return current;
    }
    if (current == null) {
      return next;
    }
    return current + next;
  }

  function statsText(insertions, deletions) {
    if (finiteCount(insertions) == null || finiteCount(deletions) == null) {
      return '';
    }
    return '+' + insertions + ' -' + deletions;
  }

  function cardTitle(count, insertions, deletions) {
    const base = '변경된 파일 (' + count + ')';
    const stats = statsText(insertions, deletions);
    return stats ? base + ' ' + stats : base;
  }

  function summaryTitle(count, insertions, deletions) {
    const noun = count === 1 ? 'file' : 'files';
    const base = count + ' ' + noun + ' changed';
    const stats = statsText(insertions, deletions);
    return stats ? base + ' ' + stats : base;
  }

  function splitDisplayPath(filePath) {
    const normalized = String(filePath || '').replace(/\\/g, '/');
    const slash = normalized.lastIndexOf('/');
    if (slash < 0) {
      return { dir: '', base: normalized };
    }
    return {
      dir: normalized.slice(0, slash),
      base: normalized.slice(slash + 1) || normalized,
    };
  }

  function turnsOf(changes) {
    if (!changes) {
      return [];
    }
    if (Array.isArray(changes)) {
      return changes;
    }
    if (Array.isArray(changes.turns)) {
      return changes.turns;
    }
    return [];
  }

  function chronological(turns) {
    return turns.slice().sort(function (left, right) {
      const a = finiteCount(left && left.finished_ms) || 0;
      const b = finiteCount(right && right.finished_ms) || 0;
      return a - b;
    });
  }

  function sortAgents(ids) {
    return ids.slice().sort(function (left, right) {
      const a = PRIMARY_AGENTS.indexOf(left);
      const b = PRIMARY_AGENTS.indexOf(right);
      if (a !== -1 || b !== -1) {
        if (a === -1) {
          return 1;
        }
        if (b === -1) {
          return -1;
        }
        return a - b;
      }
      if (left < right) {
        return -1;
      }
      if (left > right) {
        return 1;
      }
      return 0;
    });
  }

  function fileView(path, status, insertions, deletions, binary, agents, turnId) {
    const display = splitDisplayPath(path);
    return {
      path: path,
      status: status,
      insertions: insertions,
      deletions: deletions,
      stats: statsText(insertions, deletions),
      binary: Boolean(binary),
      dir: display.dir,
      base: display.base,
      agents: agents || [],
      turnId: turnId || '',
    };
  }

  function emptySummary(conversationId) {
    return {
      visible: false,
      conversationId: conversationId || '',
      title: '',
      fileCount: 0,
      insertions: null,
      deletions: null,
      showFilters: false,
      filters: [],
      files: [],
    };
  }

  function buildChangedFilesView(options) {
    const messages = (options && options.messages) || [];
    const conversationId = (options && options.conversationId) || '';
    const byId = {};
    messages.forEach(function (message) {
      if (message && message.id) {
        byId[String(message.id)] = message;
      }
    });
    const grouped = {};
    chronological(turnsOf(options && options.changes)).forEach(function (turn) {
      if (!turn || !Array.isArray(turn.files) || !turn.files.length) {
        return;
      }
      const messageId = turn.message_id == null ? '' : String(turn.message_id);
      const message = byId[messageId];
      if (!message || message.role !== 'agent') {
        return;
      }
      const turnAgent = canonicalAgentId(turn.agent);
      const messageAgent = canonicalAgentId(message.agent);
      if (!turnAgent || !messageAgent || turnAgent !== messageAgent) {
        return;
      }
      if (!grouped[messageId]) {
        grouped[messageId] = [];
      }
      grouped[messageId].push(turn);
    });

    const transcript = messages.map(function (message) {
      const copy = Object.assign({}, message);
      const turns = grouped[String(message && message.id)] || [];
      const card = turns.length ? cardFor(message, turns) : null;
      copy.changedFiles = card && card.files.length ? card : null;
      return copy;
    });

    return {
      transcript: transcript,
      summary: summaryFor(transcript, conversationId),
    };
  }

function cardFor(message, turns) {
  const files = [];
  const indexByPath = {};
  let insertions = null;
  let deletions = null;
  turns.forEach(function (turn) {
    const turnIns = finiteCount(turn.insertions);
    const turnDel = finiteCount(turn.deletions);
    const useTurnTotals = turnIns != null && turnDel != null;
    if (useTurnTotals) {
      insertions = addCount(insertions, turnIns);
      deletions = addCount(deletions, turnDel);
    }
    (turn.files || []).forEach(function (file) {
      if (!file || !file.path) {
        return;
      }
      const path = String(file.path);
      let row = indexByPath[path];
      if (!row) {
        row = fileView(path, statusBadge(file.change), null, null, false, [], turn.id || '');
        indexByPath[path] = row;
        files.push(row);
      }
      row.status = statusBadge(file.change);
      row.binary = Boolean(file.binary);
      row.turnId = turn.id || row.turnId;
      row.insertions = addCount(row.insertions, file.insertions);
      row.deletions = addCount(row.deletions, file.deletions);
      row.stats = statsText(row.insertions, row.deletions);
      if (!useTurnTotals) {
        insertions = addCount(insertions, file.insertions);
        deletions = addCount(deletions, file.deletions);
      }
    });
  });
    files.sort(function (left, right) {
      return left.path < right.path ? -1 : left.path > right.path ? 1 : 0;
    });
    return {
      messageId: String(message.id),
      agent: canonicalAgentId(message.agent),
      title: cardTitle(files.length, insertions, deletions),
      fileCount: files.length,
      insertions: insertions,
      deletions: deletions,
      files: files,
    };
  }

  function summaryFor(transcript, conversationId) {
    const indexByPath = {};
    const files = [];
    let insertions = null;
    let deletions = null;
    (transcript || []).forEach(function (message) {
      const card = message && message.changedFiles;
      if (!card) {
        return;
      }
      insertions = addCount(insertions, card.insertions);
      deletions = addCount(deletions, card.deletions);
      (card.files || []).forEach(function (file) {
        let row = indexByPath[file.path];
        if (!row) {
          row = fileView(file.path, file.status, null, null, false, [], file.turnId);
          indexByPath[file.path] = row;
          files.push(row);
        }
        row.status = file.status;
        row.binary = row.binary || file.binary;
        row.turnId = file.turnId || row.turnId;
        row.insertions = addCount(row.insertions, file.insertions);
        row.deletions = addCount(row.deletions, file.deletions);
        row.stats = statsText(row.insertions, row.deletions);
        if (card.agent && row.agents.indexOf(card.agent) === -1) {
          row.agents.push(card.agent);
        }
      });
    });
    files.sort(function (left, right) {
      return left.path < right.path ? -1 : left.path > right.path ? 1 : 0;
    });
    if (!files.length) {
      return emptySummary(conversationId);
    }
    const agents = [];
    files.forEach(function (file) {
      file.agents.forEach(function (agent) {
        if (agents.indexOf(agent) === -1) {
          agents.push(agent);
        }
      });
    });
    const ordered = sortAgents(agents);
    const filters = [{ id: 'all', label: '전체' }].concat(ordered.map(function (agent) {
      return { id: agent, label: agent };
    }));
    return {
      visible: true,
      conversationId: conversationId,
      title: summaryTitle(files.length, insertions, deletions),
      fileCount: files.length,
      insertions: insertions,
      deletions: deletions,
      showFilters: ordered.length >= 2,
      filters: ordered.length >= 2 ? filters : [],
      files: files,
    };
  }

  function isInsideRoot(rootPath, candidate, pathMod) {
    const relative = pathMod.relative(rootPath, candidate);
    if (relative === '') {
      return true;
    }
    if (pathMod.isAbsolute(relative)) {
      return false;
    }
    return relative.split(pathMod.sep).every(function (part) {
      return part !== '..';
    });
  }

  function splitRelative(requestPath) {
    const text = String(requestPath || '').replace(/\\/g, '/');
    if (!text || text.indexOf('\0') !== -1 || /[\r\n]/.test(text)) {
      return null;
    }
    if (text.charAt(0) === '/' || text.indexOf('//') === 0 || /^[A-Za-z]:/.test(text)) {
      return null;
    }
    const parts = [];
    const raw = text.split('/');
    for (let i = 0; i < raw.length; i += 1) {
      const part = raw[i];
      if (!part || part === '.') {
        continue;
      }
      if (part === '..' || part.charAt(0) === '-') {
        return null;
      }
      parts.push(part);
    }
    return parts.length ? parts : null;
  }

  function resolveChangedPath(options) {
    const fs = options && options.fs;
    const pathMod = options && options.path;
    const rootPath = options && options.root;
    if (!fs || !pathMod) {
      return { ok: false, error: 'File open is unavailable.' };
    }
    if (!rootPath) {
      return { ok: false, error: 'No active worktree or workspace root is available.' };
    }
    const parts = splitRelative(options.requestPath);
    if (!parts) {
      return { ok: false, error: 'File path is invalid.' };
    }
    let realRoot;
    try {
      realRoot = fs.realpathSync(pathMod.resolve(rootPath));
    } catch (error) {
      return { ok: false, error: 'No active worktree or workspace root is available.' };
    }
    let current = realRoot;
    for (let i = 0; i < parts.length; i += 1) {
      const next = pathMod.join(current, parts[i]);
      let exists = false;
      try {
        exists = fs.existsSync(next);
      } catch (error) {
        exists = false;
      }
      if (!exists) {
        const candidate = pathMod.join(current, ...parts.slice(i));
        if (!isInsideRoot(realRoot, candidate, pathMod)) {
          return { ok: false, error: 'File is outside the active worktree.' };
        }
        return {
          ok: true,
          root: realRoot,
          relative: parts.join('/'),
          fsPath: candidate,
          exists: false,
        };
      }
      let realNext;
      try {
        realNext = fs.realpathSync(next);
      } catch (error) {
        return { ok: false, error: 'File is outside the active worktree.' };
      }
      if (!isInsideRoot(realRoot, realNext, pathMod)) {
        return { ok: false, error: 'File is outside the active worktree.' };
      }
      current = realNext;
    }
    return {
      ok: true,
      root: realRoot,
      relative: parts.join('/'),
      fsPath: current,
      exists: true,
    };
  }

  function gitShowHead(root, relative, execFileImpl) {
    const execFile = execFileImpl || require('child_process').execFile;
    return new Promise(function (resolve) {
      execFile('git', ['-C', root, 'rev-parse', '--is-inside-work-tree'], { timeout: 8000 }, function (error, stdout) {
        if (error || String(stdout || '').trim() !== 'true') {
          resolve({ ok: false, code: 'not-git' });
          return;
        }
        execFile(
          'git',
          ['-C', root, 'show', 'HEAD:' + relative],
          { timeout: 8000, maxBuffer: 1024 * 1024, encoding: 'buffer' },
          function (showError, out) {
            if (showError) {
              const message = String(showError.message || '');
              if (/maxBuffer|ENOBUFS/i.test(message)) {
                resolve({ ok: false, code: 'too-large' });
              } else {
                resolve({ ok: false, code: 'missing-head' });
              }
              return;
            }
            const buf = Buffer.isBuffer(out) ? out : Buffer.from(out || '');
            if (buf.includes(0)) {
              resolve({ ok: false, code: 'binary' });
              return;
            }
            resolve({ ok: true, content: buf.toString('utf8') });
          }
        );
      });
    });
  }

  function headNotice(head) {
    if (!head || head.ok) {
      return '';
    }
    if (head.code === 'not-git') {
      return 'Diff unavailable: not a git workspace.';
    }
    if (head.code === 'binary') {
      return 'Binary file, no diff shown.';
    }
    if (head.code === 'too-large') {
      return 'Diff unavailable: file is too large.';
    }
    if (head.code === 'missing-head') {
      return 'Diff unavailable: file is not in HEAD.';
    }
    return 'Diff unavailable: not a git workspace.';
  }

  async function planWorkingTreeDiff(options) {
    const resolved = resolveChangedPath(options || {});
    if (!resolved.ok) {
      return { ok: false, notice: resolved.error };
    }
    const fs = options.fs;
    const status = statusBadge(options.status);
    if (options.binary) {
      return { ok: false, notice: 'Binary file, no diff shown.' };
    }
    if (resolved.exists) {
      let stat;
      try {
        stat = fs.statSync(resolved.fsPath);
      } catch (error) {
        stat = null;
      }
      if (stat && !stat.isFile()) {
        return { ok: false, notice: 'Path is not a file: ' + resolved.relative };
      }
    }
    if (status === 'A') {
      if (!resolved.exists) {
        return { ok: false, notice: 'File not found: ' + resolved.relative };
      }
      return {
        ok: true,
        relative: resolved.relative,
        title: resolved.relative + ' (added)',
        left: { virtual: true, label: 'HEAD', content: '' },
        right: { virtual: false, fsPath: resolved.fsPath },
      };
    }
    const gitShow = options.gitShow || function (root, relative) {
      return gitShowHead(root, relative);
    };
    const head = await gitShow(resolved.root, resolved.relative);
    if (status === 'D') {
      const notice = headNotice(head);
      if (notice) {
        return { ok: false, notice: notice };
      }
      return {
        ok: true,
        relative: resolved.relative,
        title: resolved.relative + ' (deleted)',
        left: { virtual: true, label: 'HEAD', content: head.content },
        right: { virtual: true, label: 'deleted', content: '' },
      };
    }
    if (!resolved.exists) {
      return { ok: false, notice: 'File not found: ' + resolved.relative };
    }
    if (head && head.ok) {
      return {
        ok: true,
        relative: resolved.relative,
        title: resolved.relative + ' (HEAD ↔ working tree)',
        left: { virtual: true, label: 'HEAD', content: head.content },
        right: { virtual: false, fsPath: resolved.fsPath },
      };
    }
    if (head && head.code === 'missing-head') {
      return {
        ok: true,
        relative: resolved.relative,
        title: resolved.relative + ' (working tree)',
        left: { virtual: true, label: 'HEAD', content: '' },
        right: { virtual: false, fsPath: resolved.fsPath },
      };
    }
    return { ok: false, notice: headNotice(head) || 'Diff unavailable: not a git workspace.' };
  }

  function openFileRequest(file) {
    if (file && file.status === 'D') {
      return openDiffRequest(file);
    }
    return { type: 'openFile', path: file && file.path };
  }

  function openDiffRequest(file) {
    return {
      type: 'openDiff',
      path: file && file.path,
      status: file && file.status,
      binary: Boolean(file && file.binary),
      turnId: (file && file.turnId) || '',
    };
  }

  function clearNode(node) {
    while (node.firstChild) {
      node.removeChild(node.firstChild);
    }
  }

  function element(document, tag, className, text) {
    const node = document.createElement(tag);
    if (className) {
      node.className = className;
    }
    if (text != null) {
      node.textContent = text;
    }
    return node;
  }

  function button(document, className, text) {
    const node = element(document, 'button', className, text);
    node.setAttribute('type', 'button');
    return node;
  }

  function appendFileRow(document, parent, file, options) {
    const showAgents = options && options.showAgents;
    const row = element(document, 'li', 'changed-file-row');
    const open = button(document, 'changed-file-open');
    open.setAttribute('aria-label', 'Open ' + file.path);
    open.appendChild(element(document, 'span', 'changed-status changed-status-' + file.status.toLowerCase(), file.status));
    const pathWrap = element(document, 'span', 'changed-path');
    pathWrap.appendChild(element(document, 'span', 'changed-file-name', file.base || file.path));
    if (file.dir) {
      pathWrap.appendChild(element(document, 'span', 'changed-file-dir', file.dir));
    }
    open.appendChild(pathWrap);
    open.addEventListener('click', function (event) {
      if (event && event.preventDefault) {
        event.preventDefault();
      }
      options.post(openFileRequest(file));
    });
    row.appendChild(open);
    if (showAgents && file.agents && file.agents.length) {
      const agents = element(document, 'span', 'changed-agents');
      file.agents.forEach(function (agent) {
        agents.appendChild(element(document, 'span', 'changed-agent', agent));
      });
      row.appendChild(agents);
    }
    if (file.binary) {
      row.appendChild(element(document, 'span', 'changed-binary', 'binary'));
    } else if (file.stats) {
      row.appendChild(element(document, 'span', 'changed-stats', file.stats));
    }
    const diff = button(document, 'changed-diff', 'Diff');
    diff.setAttribute('aria-label', 'Diff ' + file.path);
    diff.addEventListener('click', function (event) {
      if (event && event.preventDefault) {
        event.preventDefault();
      }
      if (event && event.stopPropagation) {
        event.stopPropagation();
      }
      options.post(openDiffRequest(file));
    });
    row.appendChild(diff);
    parent.appendChild(row);
    return row;
  }

  function createSidebarChangedFiles(document) {
    let summaryOpen = false;
    let filter = 'all';
    let conversationId = '';
    const cardOpen = Object.create(null);

    function renderCard(parent, card, post) {
      if (!parent || !card || !card.files || !card.files.length) {
        return;
      }
      const id = card.messageId || '';
      const section = element(document, 'section', 'changed-card');
      const toggle = button(document, 'changed-card-toggle', card.title);
      const open = cardOpen[id] === true;
      toggle.setAttribute('aria-expanded', open ? 'true' : 'false');
      const list = element(document, 'ul', 'changed-files');
      list.hidden = !open;
      card.files.forEach(function (file) {
        appendFileRow(document, list, file, { post: post, showAgents: false });
      });
      toggle.addEventListener('click', function () {
        cardOpen[id] = cardOpen[id] !== true;
        const next = cardOpen[id] === true;
        list.hidden = !next;
        toggle.setAttribute('aria-expanded', next ? 'true' : 'false');
      });
      section.appendChild(toggle);
      section.appendChild(list);
      parent.appendChild(section);
    }

    function visibleFiles(summary) {
      if (!summary || !summary.files) {
        return [];
      }
      if (!summary.showFilters || filter === 'all') {
        return summary.files;
      }
      return summary.files.filter(function (file) {
        return file.agents.indexOf(filter) !== -1;
      });
    }

    function renderSummary(container, summary, post) {
      if (!container) {
        return;
      }
      const model = summary || emptySummary('');
      if (model.conversationId !== conversationId) {
        conversationId = model.conversationId || '';
        summaryOpen = false;
        filter = 'all';
      }
      if (filter !== 'all' && model.filters && !model.filters.some(function (item) { return item.id === filter; })) {
        filter = 'all';
      }
      clearNode(container);
      if (!model.visible) {
        container.hidden = true;
        return;
      }
      container.hidden = false;
      const toggle = button(document, 'changed-summary-toggle', model.title);
      toggle.setAttribute('aria-expanded', summaryOpen ? 'true' : 'false');
      const body = element(document, 'div', 'changed-summary-body');
      body.hidden = !summaryOpen;
      if (model.showFilters) {
        const pills = element(document, 'div', 'changed-filters');
        model.filters.forEach(function (item) {
          const pill = button(document, 'changed-filter' + (item.id === filter ? ' is-active' : ''), item.label);
          pill.setAttribute('aria-pressed', item.id === filter ? 'true' : 'false');
          pill.addEventListener('click', function () {
            filter = item.id;
            renderSummary(container, model, post);
          });
          pills.appendChild(pill);
        });
        body.appendChild(pills);
      }
      const list = element(document, 'ul', 'changed-files');
      const files = visibleFiles(model);
      if (!files.length) {
        list.appendChild(element(document, 'li', 'changed-empty', 'No files for this agent.'));
      }
      files.forEach(function (file) {
        appendFileRow(document, list, file, { post: post, showAgents: true });
      });
      body.appendChild(list);
      toggle.addEventListener('click', function () {
        summaryOpen = !summaryOpen;
        body.hidden = !summaryOpen;
        toggle.setAttribute('aria-expanded', summaryOpen ? 'true' : 'false');
      });
      container.appendChild(toggle);
      container.appendChild(body);
    }

    return {
      renderCard: renderCard,
      renderSummary: renderSummary,
    };
  }

  return {
    PRIMARY_AGENTS: PRIMARY_AGENTS,
    canonicalAgentId: canonicalAgentId,
    statusBadge: statusBadge,
    statsText: statsText,
    cardTitle: cardTitle,
    summaryTitle: summaryTitle,
    splitDisplayPath: splitDisplayPath,
    buildChangedFilesView: buildChangedFilesView,
    resolveChangedPath: resolveChangedPath,
    planWorkingTreeDiff: planWorkingTreeDiff,
    gitShowHead: gitShowHead,
    openFileRequest: openFileRequest,
    openDiffRequest: openDiffRequest,
    createSidebarChangedFiles: createSidebarChangedFiles,
  };
});
