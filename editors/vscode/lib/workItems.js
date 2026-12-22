'use strict';

// UX-5220..NFR-5239: Todos and Decision Board list for the Cursor sidebar.
// Host fetches dashboard APIs; this module only shapes and renders plain text.

(function (root, factory) {
  const api = factory();
  if (typeof module === 'object' && module.exports) {
    module.exports = api;
  }
  if (root) {
    root.DmuxWorkItems = api;
  }
})(typeof globalThis !== 'undefined' ? globalThis : this, function () {
  const TABS = ['chat', 'todos'];
  const FILTERS = [
    { id: 'all', label: '전체' },
    { id: 'running', label: '진행 중' },
    { id: 'waiting', label: '대기' },
    { id: 'done', label: '완료' },
  ];
  const WIDE_SPLIT_PX = 880;

  function normalizeTab(value) {
    return value === 'todos' ? 'todos' : 'chat';
  }

  function restoreTab(state) {
    return normalizeTab(state && state.workTab);
  }

  function persistState(prev, tab) {
    const next = Object.assign({}, prev || {});
    next.workTab = normalizeTab(tab);
    return next;
  }

  function nextTab(current, key) {
    const tab = normalizeTab(current);
    if (key === 'Home') {
      return 'chat';
    }
    if (key === 'End') {
      return 'todos';
    }
    if (key === 'ArrowLeft' || key === 'ArrowRight') {
      return tab === 'chat' ? 'todos' : 'chat';
    }
    return tab;
  }

  function tabAfterSuccessfulRun() {
    return 'chat';
  }

  function shouldRefreshWorkItems(tab) {
    return normalizeTab(tab) === 'todos';
  }

  function workItemsLayout(width) {
    const value = Number(width) || 0;
    return {
      width: value,
      mode: value >= WIDE_SPLIT_PX ? 'wide' : 'narrow',
      splitDetail: value >= WIDE_SPLIT_PX,
      wrapFilters: true,
      horizontalScroll: false,
    };
  }

  function asArray(value) {
    return Array.isArray(value) ? value : [];
  }

  function text(value) {
    return value == null ? '' : String(value);
  }

  function todoBucket(status) {
    if (status === 'running') {
      return 'running';
    }
    if (status === 'done') {
      return 'done';
    }
    return 'waiting';
  }

  function boardBucket(lane) {
    if (lane === 'in_progress') {
      return 'running';
    }
    if (lane === 'done' || lane === 'rejected') {
      return 'done';
    }
    if (lane === 'needs_decision' || lane === 'approved' || lane === 'auto') {
      return 'waiting';
    }
    return 'other';
  }

  function todoFromRaw(todo) {
    const status = text(todo && todo.status) || 'open';
    return {
      id: text(todo && todo.id),
      kind: 'todo',
      title: text(todo && todo.title),
      body: text(todo && todo.body),
      status: status,
      lane: '',
      badge: status,
      source: 'todo',
      sourceLabel: text(todo && todo.source) || 'todo',
      externalKey: text(todo && todo.external_key),
      lastError: text(todo && todo.last_error),
      pending: false,
      pendingReason: '',
      bucket: todoBucket(status),
      executable: status === 'open',
      planHash: '',
      workspacePath: '',
    };
  }

  function boardPlanHash(item) {
    return item && item.plan && item.plan.hash ? String(item.plan.hash) : '';
  }

  function boardExecutable(item, launchAllowed) {
    if (!launchAllowed || !item) {
      return false;
    }
    const hash = boardPlanHash(item);
    if (!hash) {
      return false;
    }
    if (item.lane === 'auto') {
      return true;
    }
    return item.lane === 'approved'
      && item.decision
      && String(item.decision.plan_hash || '') === hash;
  }

  function boardFromRaw(item, launchAllowed, pending) {
    const lane = text(item && item.lane) || 'unknown';
    const workspace = item && item.workspace;
    return {
      id: text(item && item.id),
      kind: 'board',
      title: text(item && item.title),
      body: text((item && (item.summary || item.body)) || ''),
      status: '',
      lane: lane,
      badge: lane,
      source: 'board',
      sourceLabel: 'board',
      externalKey: text(item && (item.key || item.external_key)),
      lastError: text(item && (item.last_error || (item.planning && item.planning.error) || '')),
      pending: Boolean(pending),
      pendingReason: text(pending && pending.reason),
      bucket: boardBucket(lane),
      executable: boardExecutable(item, launchAllowed),
      planHash: boardPlanHash(item),
      workspacePath: text(
        (workspace && workspace.path) || (item && item.workspace_path) || ''
      ),
    };
  }

  function pendingFromRaw(pending, launchAllowed) {
    return boardFromRaw({
      id: pending && pending.id,
      title: pending && pending.title,
      summary: pending && pending.reason,
      lane: pending && pending.lane,
      workspace_path: pending && pending.workspace_path,
      key: pending && pending.key,
    }, launchAllowed, pending);
  }

  function mergeWorkItems(todos, boardPayload, pendingPayload) {
    const boardItems = asArray(boardPayload && boardPayload.items ? boardPayload.items : boardPayload);
    const pendingItems = asArray(
      pendingPayload && pendingPayload.items ? pendingPayload.items : pendingPayload
    );
    const launchAllowed = !(boardPayload && boardPayload.launch_allowed === false);
    const items = [];
    const seenBoard = Object.create(null);

    asArray(todos).forEach(function (todo) {
      if (todo && todo.id) {
        items.push(todoFromRaw(todo));
      }
    });

    boardItems.forEach(function (item) {
      if (!item || !item.id) {
        return;
      }
      seenBoard[item.id] = true;
      const pending = pendingItems.find(function (row) {
        return row && row.id === item.id;
      }) || null;
      items.push(boardFromRaw(item, launchAllowed, pending));
    });

    pendingItems.forEach(function (pending) {
      if (!pending || !pending.id || seenBoard[pending.id]) {
        return;
      }
      seenBoard[pending.id] = true;
      items.push(pendingFromRaw(pending, launchAllowed));
    });

    return {
      items: items,
      launchAllowed: launchAllowed,
    };
  }

  function todosFromSnapshot(snapshot) {
    return asArray(snapshot && snapshot.todos);
  }

  function filterWorkItems(items, filter) {
    const id = FILTERS.some(function (row) { return row.id === filter; }) ? filter : 'all';
    if (id === 'all') {
      return asArray(items).slice();
    }
    return asArray(items).filter(function (item) {
      return item && item.bucket === id;
    });
  }

  function sanitizeWorkError(message) {
    let value = text(message) || 'Request failed';
    value = value.replace(/https?:\/\/[^\s]+/gi, '[redacted-url]');
    value = value.replace(/Bearer\s+\S+/gi, 'Bearer [redacted]');
    value = value.replace(/Authorization:\s*\S+/gi, 'Authorization: [redacted]');
    value = value.replace(/token=[^&\s]+/gi, 'token=[redacted]');
    value = value.replace(/X-Dmuxai-[A-Za-z-]+:\s*\S+/gi, '[redacted-header]');
    return value;
  }

  const FORBIDDEN_SECRET_KEYS = {
    token: true,
    authorization: true,
    base_url: true,
    baseurl: true,
  };

  function normalizeSecretKey(key) {
    return String(key || '').toLowerCase().replace(/-/g, '_');
  }

  function isForbiddenSecretKey(key) {
    return Boolean(FORBIDDEN_SECRET_KEYS[normalizeSecretKey(key)]);
  }

  function liveTokenValue(liveToken) {
    const value = text(liveToken);
    return value.length >= 8 ? value : '';
  }

  function payloadHasSecrets(payload, liveToken) {
    const secret = liveTokenValue(liveToken);
    function walk(value) {
      if (value == null) {
        return false;
      }
      if (typeof value === 'string') {
        return Boolean(secret) && value.indexOf(secret) !== -1;
      }
      if (Array.isArray(value)) {
        return value.some(walk);
      }
      if (typeof value === 'object') {
        return Object.keys(value).some(function (key) {
          return isForbiddenSecretKey(key) || walk(value[key]);
        });
      }
      return false;
    }
    return walk(payload);
  }

  function stripPayloadSecrets(payload, liveToken) {
    const secret = liveTokenValue(liveToken);
    function walk(value) {
      if (value == null) {
        return value;
      }
      if (typeof value === 'string') {
        if (secret && value.indexOf(secret) !== -1) {
          return value.split(secret).join('[redacted]');
        }
        return value;
      }
      if (Array.isArray(value)) {
        return value.map(walk);
      }
      if (typeof value === 'object') {
        const next = {};
        Object.keys(value).forEach(function (key) {
          if (isForbiddenSecretKey(key)) {
            return;
          }
          next[key] = walk(value[key]);
        });
        return next;
      }
      return value;
    }
    return walk(payload);
  }

  function todoRunBody(message) {
    if (message && message.mode === 'agent' && String(message.agent || '').trim()) {
      return { mode: 'agent', agent: String(message.agent).trim() };
    }
    return { mode: 'graph' };
  }

  function boardRunBody(item) {
    if (item && item.planHash) {
      return { plan_hash: String(item.planHash) };
    }
    return {};
  }

  function planBoardSessionOpen(sessionView, currentWorkspace) {
    const sessions = asArray(sessionView && sessionView.sessions);
    const link = (sessionView && sessionView.work_session) || sessions[0] || null;
    if (!link || !link.conversation_id) {
      return { ok: false, expandOnly: true, error: 'No linked session.' };
    }
    const path = text(link.workspace_path);
    const current = text(currentWorkspace);
    return {
      ok: true,
      path: path,
      conversationId: String(link.conversation_id),
      switchWorkspace: Boolean(path && path !== current),
    };
  }

  function emptyStateText(filter, count) {
    if (count > 0) {
      return '';
    }
    if (filter && filter !== 'all') {
      return '이 필터에 해당하는 할일이 없습니다.';
    }
    return '표시할 할일이 없습니다.';
  }

  function element(document, tag, className) {
    const node = document.createElement(tag);
    if (className) {
      node.className = className;
    }
    return node;
  }

  function setText(node, value) {
    node.textContent = text(value);
  }

  function clearElement(node) {
    if (!node) {
      return;
    }
    while (node.firstChild) {
      node.removeChild(node.firstChild);
    }
    if (typeof node.textContent === 'string') {
      node.textContent = '';
    }
  }

  function createWorkItemsUi(document) {
    function render(root, model, post) {
      if (!root) {
        return;
      }
      clearElement(root);
      const state = model || {};
      const filter = FILTERS.some(function (row) { return row.id === state.filter; })
        ? state.filter
        : 'all';
      const items = filterWorkItems(state.items || [], filter);
      const layout = workItemsLayout(state.width);
      const selectedId = text(state.selectedId);

      const toolbar = element(document, 'div', 'work-toolbar');
      const filters = element(document, 'div', 'work-filters');
      filters.setAttribute('role', 'group');
      filters.setAttribute('aria-label', '할일 필터');
      FILTERS.forEach(function (row) {
        const chip = element(document, 'button', 'work-filter');
        chip.type = 'button';
        chip.setAttribute('data-filter', row.id);
        chip.setAttribute('aria-pressed', row.id === filter ? 'true' : 'false');
        setText(chip, row.label);
        chip.addEventListener('click', function () {
          if (typeof post === 'function') {
            post({ type: 'workFilter', filter: row.id });
          }
        });
        filters.appendChild(chip);
      });
      const refresh = element(document, 'button', 'work-refresh');
      refresh.type = 'button';
      setText(refresh, '새로고침');
      refresh.addEventListener('click', function () {
        if (typeof post === 'function') {
          post({ type: 'refreshWorkItems' });
        }
      });
      toolbar.appendChild(filters);
      toolbar.appendChild(refresh);
      root.appendChild(toolbar);

      const layoutNode = element(
        document,
        'div',
        'work-layout' + (layout.splitDetail ? ' work-split' : '')
      );
      const list = element(document, 'div', 'work-list');
      const empty = emptyStateText(filter, items.length);
      if (empty) {
        const emptyNode = element(document, 'p', 'work-empty');
        setText(emptyNode, empty);
        list.appendChild(emptyNode);
      }

      let selected = null;
      items.forEach(function (item) {
        const row = element(document, 'div', 'work-row');
        row.setAttribute('data-id', item.id);
        row.setAttribute('data-kind', item.kind);
        if (item.id === selectedId) {
          row.className += ' is-selected';
          selected = item;
        }
        const main = element(document, 'button', 'work-row-main');
        main.type = 'button';
        const title = element(document, 'span', 'work-title');
        setText(title, item.title);
        const badge = element(document, 'span', 'work-badge');
        setText(badge, item.badge);
        const source = element(document, 'span', 'work-source');
        setText(source, item.source);
        main.appendChild(title);
        main.appendChild(badge);
        main.appendChild(source);
        if (item.externalKey) {
          const key = element(document, 'span', 'work-external');
          setText(key, item.externalKey);
          main.appendChild(key);
        }
        main.addEventListener('click', function () {
          if (typeof post === 'function') {
            post({ type: 'selectWorkItem', id: item.id, kind: item.kind });
          }
        });
        row.appendChild(main);
        if (item.executable) {
          const run = element(document, 'button', 'work-run');
          run.type = 'button';
          setText(run, '실행');
          run.addEventListener('click', function (event) {
            if (event && typeof event.stopPropagation === 'function') {
              event.stopPropagation();
            }
            if (typeof post === 'function') {
              post({
                type: 'runWorkItem',
                id: item.id,
                kind: item.kind,
                planHash: item.planHash || '',
              });
            }
          });
          row.appendChild(run);
        }
        list.appendChild(row);
      });

      const detail = element(document, 'div', 'work-detail');
      if (selected) {
        const heading = element(document, 'h2', 'work-detail-title');
        setText(heading, selected.title);
        detail.appendChild(heading);
        if (selected.body) {
          const body = element(document, 'p', 'work-detail-body');
          setText(body, selected.body);
          detail.appendChild(body);
        }
        if (selected.pendingReason) {
          const reason = element(document, 'p', 'work-detail-pending');
          setText(reason, selected.pendingReason);
          detail.appendChild(reason);
        }
        if (selected.lastError) {
          const err = element(document, 'p', 'work-detail-error');
          setText(err, selected.lastError);
          detail.appendChild(err);
        }
        if (selected.kind === 'board') {
          const open = element(document, 'button', 'work-open-session');
          open.type = 'button';
          setText(open, '세션 열기');
          open.addEventListener('click', function () {
            if (typeof post === 'function') {
              post({ type: 'openBoardSession', id: selected.id });
            }
          });
          detail.appendChild(open);
        }
      } else if (layout.splitDetail) {
        const hint = element(document, 'p', 'work-detail-empty');
        setText(hint, '항목을 선택하면 상세가 표시됩니다.');
        detail.appendChild(hint);
      }

      layoutNode.appendChild(list);
      layoutNode.appendChild(detail);
      root.appendChild(layoutNode);
    }

    return { render: render };
  }

  return {
    TABS: TABS,
    FILTERS: FILTERS,
    WIDE_SPLIT_PX: WIDE_SPLIT_PX,
    normalizeTab: normalizeTab,
    restoreTab: restoreTab,
    persistState: persistState,
    nextTab: nextTab,
    tabAfterSuccessfulRun: tabAfterSuccessfulRun,
    shouldRefreshWorkItems: shouldRefreshWorkItems,
    workItemsLayout: workItemsLayout,
    mergeWorkItems: mergeWorkItems,
    todosFromSnapshot: todosFromSnapshot,
    filterWorkItems: filterWorkItems,
    sanitizeWorkError: sanitizeWorkError,
    payloadHasSecrets: payloadHasSecrets,
    stripPayloadSecrets: stripPayloadSecrets,
    todoRunBody: todoRunBody,
    boardRunBody: boardRunBody,
    planBoardSessionOpen: planBoardSessionOpen,
    emptyStateText: emptyStateText,
    createWorkItemsUi: createWorkItemsUi,
    boardExecutable: boardExecutable,
  };
});
