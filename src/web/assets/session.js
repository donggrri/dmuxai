'use strict';
// SPEC-dashboard-parity FR-780..FR-784, UX-780: chat session, pickers,
// command palette and lifecycle controls for `dmuxai --web`. Self-contained:
// it shares only the token in sessionStorage, the <section id="session">
// container and app.js's `dmuxai:snapshot` DOM event (one SSE connection).

(function () {
  var apiUrl = window.dmuxaiApiUrl || function (p) { return p; };
  var TOKEN_KEY = 'dmuxai.token';
  var PROMPT_ROUTES = [
    { value: 'auto', label: 'Auto' },
    { value: 'plan', label: 'Plan' },
    { value: 'direct', label: 'Direct' }
  ];
  var SHARE_TARGETS = ['codex', 'cursor-agent', 'agy'];

  // FR-4583: pin choice per workspace. The previous sessions-open key is not read.
  var SESSIONS_PIN_PREFIX = 'dmuxai.sessions.pin.';
  var SIDEBAR_WIDE_MIN = 1024;

  function storageGet(key) {
    try { return window.sessionStorage.getItem(key); } catch (err) { return null; }
  }

  function storageSet(key, value) {
    try { window.sessionStorage.setItem(key, value); } catch (err) { /* ignore */ }
  }

  function localGet(key) {
    try { return window.localStorage.getItem(key); } catch (err) { return null; }
  }

  function localSet(key, value) {
    try { window.localStorage.setItem(key, value); } catch (err) { /* ignore */ }
  }

  var token = (function () {
    var fromQuery = new URLSearchParams(location.search).get('token');
    if (fromQuery) {
      storageSet(TOKEN_KEY, fromQuery);
      return fromQuery;
    }
    return storageGet(TOKEN_KEY);
  })();

  function authHeaders(extra) {
    var h = Object.assign({ 'X-Dmuxai-Client': '1' }, extra || {});
    if (token) { h.Authorization = 'Bearer ' + token; }
    return h;
  }

  var root = null;
  var ui = {};
  var session = null;
  var viewOnly = false;
  var pending = null;
  // FR-1237 / #155: track snapshots applied from live SSE to prevent stale
  // command replies from overwriting newer live state.
  var snapshotSeq = 0;
  var INPUT_PLACEHOLDER = 'Message the selected agent. Enter sends, Shift+Enter adds a line, / opens commands.';
  // FR-4603, UX-4601: Request changes uses the main composer, not a card textarea.
  var SPEC_CHANGE_PLACEHOLDER = 'Describe what to change in the spec...';
  var specChangeMode = null;
  var specChangeNotes = [];
  var specChangeNoteSeq = 0;
  var conversationShown = null;
  var promptInFlight = false;
  // Optimistic copies of sent prompts, oldest first. Each is replaced by its
  // own server copy (by message id, prompt id, or a new user message with the
  // same text) and dropped when the server reports the prompt went nowhere.
  var pendingEchoes = [];
  var echoSeq = 0;
  // Web image attachments (paste, drop, paperclip) waiting for the next prompt.
  var pendingAttachments = [];
  var ATTACH_ALLOWED = ['image/png', 'image/jpeg', 'image/gif', 'image/webp'];
  var ATTACH_MAX_BYTES = 10 * 1024 * 1024;
  var ATTACH_MAX_COUNT = 10;
  // Object URLs of sent images by attachment name, so re-renders do not refetch.
  var imageUrlCache = {};
  var attachIdCounter = 0;
  var messageNodes = {};
  var stickToBottom = true;
  // Ignore scroll events caused by rebuilding the transcript so a follow
  // decision made before the rebuild is not cleared by it.
  var suppressStick = false;
  // Last full dashboard snapshot (graph, agents) for the inline activity rows.
  var lastSnap = null;
  var gateInFlight = false;
  // Expanded state of inline rows, keyed by data-aux-key (default collapsed).
  var auxExpanded = {};
  var palette = null;
  var agentPopover = null;
  var agentPopoverKeyHandler = null;
  // Composer agent/model menu state; reset each time the menu opens.
  var agentMenu = { query: '', active: '', expanded: {} };
  // Hub agent views (run state, colors) from the latest snapshot.
  var hubAgents = [];
  var workspaceKey = '';
  var workspaceInitialized = null;
  var sessionsOpen = false;
  var sessionsFilter = '';
  var openFolders = [];
  // A toggle made before the first snapshot names the workspace is kept here
  // and saved under the real workspace key once it is known.
  var pendingSessionsOpen = null;

  function sessionsStorageKey() {
    return SESSIONS_PIN_PREFIX + (workspaceKey || 'default');
  }

  function syncSessionsBackdrop() {
    if (!ui.sessionsBackdrop) { return; }
    var narrow = window.innerWidth <= 900;
    ui.sessionsBackdrop.classList.toggle('active', sessionsOpen && narrow);
  }

  function setSessionsOpen(open, persist) {
    sessionsOpen = !!open;
    if (ui.sessionsSidebar) {
      ui.sessionsSidebar.classList.toggle('open', sessionsOpen);
      if (sessionsOpen) {
        ui.sessionsSidebar.removeAttribute('inert');
      } else {
        ui.sessionsSidebar.setAttribute('inert', '');
      }
    }
    if (ui.sessionsToggle) {
      ui.sessionsToggle.classList.toggle('active', sessionsOpen);
      ui.sessionsToggle.setAttribute('aria-expanded', sessionsOpen ? 'true' : 'false');
    }
    document.body.classList.toggle('left-sidebar-open', sessionsOpen);
    syncSessionsBackdrop();
    if (persist) {
      if (workspaceInitialized === 'default') {
        pendingSessionsOpen = sessionsOpen;
      } else {
        localSet(sessionsStorageKey(), sessionsOpen ? '1' : '0');
      }
    }
  }

  function initSessionsSidebarForWorkspace(ws) {
    var key = ws || 'default';
    if (workspaceInitialized === key) { return; }
    workspaceKey = key;
    workspaceInitialized = key;
    if (key !== 'default' && pendingSessionsOpen !== null) {
      var pending = pendingSessionsOpen;
      pendingSessionsOpen = null;
      setSessionsOpen(pending, true);
      return;
    }
    var saved = localGet(sessionsStorageKey());
    if (saved === '1') {
      setSessionsOpen(true, false);
    } else if (saved === '0') {
      setSessionsOpen(false, false);
    } else {
      // FR-4322 / FR-4583: open by default at >=1024px. A stored pin wins.
      setSessionsOpen(window.innerWidth >= SIDEBAR_WIDE_MIN, false);
    }
  }

  function relativeTime(ms) {
    var ts = Number(ms) || 0;
    if (!ts) { return ''; }
    var diffSec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
    if (diffSec < 60) { return diffSec + 's ago'; }
    var diffMin = Math.floor(diffSec / 60);
    if (diffMin < 60) { return diffMin + 'm ago'; }
    var diffHr = Math.floor(diffMin / 60);
    if (diffHr < 24) { return diffHr + 'h ago'; }
    var diffDay = Math.floor(diffHr / 24);
    return diffDay + 'd ago';
  }

  function el(tag, className, text) {
    var node = document.createElement(tag);
    if (className) { node.className = className; }
    if (text !== undefined && text !== null) { node.textContent = text; }
    return node;
  }

  function buildCopyIcon() {
    var ns = 'http://www.w3.org/2000/svg';
    var svg = document.createElementNS(ns, 'svg');
    svg.setAttribute('width', '16');
    svg.setAttribute('height', '16');
    svg.setAttribute('viewBox', '0 0 16 16');
    svg.setAttribute('stroke', 'currentColor');
    svg.setAttribute('fill', 'none');
    svg.setAttribute('aria-hidden', 'true');
    var r1 = document.createElementNS(ns, 'rect');
    r1.setAttribute('x', '5');
    r1.setAttribute('y', '5');
    r1.setAttribute('width', '9');
    r1.setAttribute('height', '9');
    r1.setAttribute('rx', '2');
    var r2 = document.createElementNS(ns, 'rect');
    r2.setAttribute('x', '2');
    r2.setAttribute('y', '2');
    r2.setAttribute('width', '9');
    r2.setAttribute('height', '9');
    r2.setAttribute('rx', '2');
    svg.appendChild(r1);
    svg.appendChild(r2);
    return svg;
  }

  function buildCheckIcon() {
    var ns = 'http://www.w3.org/2000/svg';
    var svg = document.createElementNS(ns, 'svg');
    svg.setAttribute('width', '16');
    svg.setAttribute('height', '16');
    svg.setAttribute('viewBox', '0 0 16 16');
    svg.setAttribute('stroke', 'currentColor');
    svg.setAttribute('fill', 'none');
    svg.setAttribute('aria-hidden', 'true');
    var poly = document.createElementNS(ns, 'polyline');
    poly.setAttribute('points', '3,8 6,11 13,4');
    svg.appendChild(poly);
    return svg;
  }

  function legacyCopyText(text) {
    var ta = document.createElement('textarea');
    ta.value = text;
    ta.readOnly = true;
    ta.setAttribute('readonly', '');
    ta.style.position = 'fixed';
    ta.style.left = '-9999px';
    ta.style.opacity = '0';
    var prev = document.activeElement;
    document.body.appendChild(ta);
    var ok = false;
    try {
      ta.select();
      ta.setSelectionRange(0, ta.value.length);
      ok = document.execCommand('copy');
    } catch (err) {
      ok = false;
    }
    if (ta.parentNode) { ta.parentNode.removeChild(ta); }
    if (prev && typeof prev.focus === 'function') {
      try { prev.focus(); } catch (err) { /* ignore */ }
    }
    return !!ok;
  }

  function copyText(text) {
    return new Promise(function (resolve) {
      if (navigator.clipboard && navigator.clipboard.writeText && window.isSecureContext) {
        navigator.clipboard.writeText(text).then(function () {
          resolve(true);
        }, function () {
          resolve(legacyCopyText(text));
        });
        return;
      }
      resolve(legacyCopyText(text));
    });
  }

  function button(label, parity, onClick, extraClass) {
    var b = el('button', 'btn', label);
    b.type = 'button';
    if (extraClass) {
      extraClass.split(/\s+/).forEach(function (cls) {
        if (cls) { b.classList.add(cls); }
      });
    }
    if (parity) { b.setAttribute('data-parity', parity); }
    b.addEventListener('click', onClick);
    return b;
  }

  function api(path, body) {
    return fetch(apiUrl(path), {
      method: 'POST',
      headers: authHeaders({ 'Content-Type': 'application/json' }),
      cache: 'no-store',
      body: JSON.stringify(body)
    }).then(function (resp) {
      return resp.text().then(function (text) {
        var data = null;
        try { data = text ? JSON.parse(text) : null; } catch (err) { data = null; }
        if (!resp.ok) {
          var message = (data && data.error) ? data.error : ('HTTP ' + resp.status);
          throw new Error(message);
        }
        return data;
      });
    });
  }

  function notify(text, isError) {
    ui.notice.textContent = text || '';
    ui.notice.hidden = !text;
    ui.notice.className = 'session-notice' + (isError ? ' session-notice-error' : '');
  }

  function command(body) {
    if (viewOnly) { return Promise.resolve(null); }
    notify('');
    var seqAtSend = snapshotSeq;
    return api('/api/command', body).then(function (data) {
      // FR-1237 / #155: skip rendering data.session if a live snapshot arrived
      // while the HTTP request was in flight.
      if (data && data.session && snapshotSeq === seqAtSend) {
        render(data.session);
      }
      return data;
    }).catch(function (err) {
      notify(err.message, true);
      return null;
    });
  }

  // UX-2411: prefill the composer from a Jira ticket without sending it.
  window.dmuxaiStartDraft = function (text) {
    var draft = String(text || '');
    if (viewOnly || !draft) { return; }
    function fill() {
      if (!ui.input) { return; }
      ui.input.value = draft;
      ui.input.dispatchEvent(new window.Event('input', { bubbles: true }));
      ui.input.focus();
      var reapply = function () {
        document.removeEventListener('dmuxai:snapshot', reapply);
        if (ui.input && !ui.input.value) { fill(); }
      };
      document.addEventListener('dmuxai:snapshot', reapply);
    }
    var pending = command({ command: 'new_conversation' });
    if (pending && typeof pending.then === 'function') {
      pending.then(fill, fill);
    } else {
      fill();
    }
  };

  // Ctrl+K, the command palette, and any other /api/prompt path stay closed
  // while a spec change request owns the composer. The mode itself stays.
  function refusePromptDuringSpecChange() {
    if (!specChangeMode) { return false; }
    notify('Finish or cancel the spec change request first.', true);
    return true;
  }

  function sendPrompt(text, names) {
    if (refusePromptDuringSpecChange()) { return Promise.resolve(false); }
    if (viewOnly || !text.trim()) { return Promise.resolve(false); }
    notify('');
    var body = { text: text };
    if (names && names.length) { body.attachments = names; }
    if (session && session.selected_agent) { body.agent = session.selected_agent; }
    if (ui.route && ui.route.value && ui.route.value !== 'auto') {
      body.route = ui.route.value;
    }
    return api('/api/prompt', body).then(function (data) {
      stickToBottom = true;
      return data || true;
    }).catch(function (err) {
      notify(err.message, true);
      if (ui.transcript && ui.transcript.querySelector(':scope > li.chat-aux-interview')) {
        scrollInterviewCardIntoView();
      }
      return false;
    });
  }

  function nextAttachId() { attachIdCounter += 1; return 'attach-' + attachIdCounter; }

  function revokeAttachmentUrls(items) {
    (items || []).forEach(function (item) {
      if (item && item.previewUrl) {
        try { URL.revokeObjectURL(item.previewUrl); } catch (err) { /* ignore */ }
      }
    });
  }

  function renderAttachTray() {
    if (!ui.attachTray) { return; }
    ui.attachTray.textContent = '';
    if (!pendingAttachments.length) { ui.attachTray.hidden = true; return; }
    ui.attachTray.hidden = false;
    pendingAttachments.forEach(function (item, index) {
      var div = el('div', 'session-attach-item');
      if (item.status === 'uploading') { div.classList.add('is-uploading'); }
      if (item.status === 'error') { div.classList.add('is-error'); }
      var img = el('img', 'session-attach-thumb');
      img.src = item.previewUrl;
      img.alt = 'Attached image ' + (index + 1);
      div.appendChild(img);
      var removeBtn = button('\u00D7', null, function () {
        removeAttachment(item.id);
      }, 'session-attach-remove');
      removeBtn.textContent = '\u00D7';
      removeBtn.setAttribute('aria-label', 'Remove image ' + (index + 1));
      div.appendChild(removeBtn);
      ui.attachTray.appendChild(div);
    });
  }

  function deleteUploadedAttachment(name) {
    if (!name || viewOnly) { return; }
    fetch(apiUrl('/api/attachments/' + encodeURIComponent(name)), {
      method: 'DELETE',
      headers: authHeaders(),
      cache: 'no-store'
    }).catch(function () { /* ignore cleanup errors */ });
  }

  function removeAttachment(id) {
    var idx = -1;
    for (var i = 0; i < pendingAttachments.length; i++) {
      if (pendingAttachments[i].id === id) { idx = i; break; }
    }
    if (idx < 0) { return; }
    var item = pendingAttachments.splice(idx, 1)[0];
    if (item) {
      item.removed = true;
      if (item.name) { deleteUploadedAttachment(item.name); }
      if (item.previewUrl) {
        try { URL.revokeObjectURL(item.previewUrl); } catch (err) { /* ignore */ }
      }
    }
    renderAttachTray();
  }

  function uploadAttachment(item) {
    fetch(apiUrl('/api/attachments'), {
      method: 'POST',
      headers: authHeaders({ 'Content-Type': item.file.type }),
      cache: 'no-store',
      body: item.file
    }).then(function (resp) {
      return resp.text().then(function (text) {
        var data = null;
        try { data = text ? JSON.parse(text) : null; } catch (err) { data = null; }
        if (!resp.ok) {
          var message = (data && data.error) ? data.error : ('HTTP ' + resp.status);
          throw new Error(message);
        }
        return data;
      });
    }).then(function (data) {
      if (data && data.name) { item.name = data.name; }
      if (item.removed) {
        if (item.name) { deleteUploadedAttachment(item.name); }
        return;
      }
      item.status = 'ready';
      item.error = null;
      renderAttachTray();
    }).catch(function (err) {
      if (item.removed) { return; }
      item.status = 'error';
      item.error = err && err.message ? err.message : String(err);
      notify(item.error, true);
      renderAttachTray();
    });
  }

  function addFiles(fileList) {
    if (viewOnly) { return; }
    var files = [];
    try { files = Array.prototype.slice.call(fileList || []); } catch (err) { files = []; }
    files.forEach(function (file) {
      if (!file) { return; }
      if (ATTACH_ALLOWED.indexOf(file.type) < 0) { notify('Unsupported image type', true); return; }
      if (file.size > ATTACH_MAX_BYTES) { notify('Image too large', true); return; }
      if (pendingAttachments.length + 1 > ATTACH_MAX_COUNT) { notify('Too many images', true); return; }
      var item = { id: nextAttachId(), file: file, previewUrl: URL.createObjectURL(file), name: null, status: 'uploading', error: null };
      pendingAttachments.push(item);
      renderAttachTray();
      uploadAttachment(item);
    });
  }

  function selectedAgent() {
    if (!session) { return null; }
    for (var i = 0; i < session.agents.length; i++) {
      if (session.agents[i].id === session.selected_agent) { return session.agents[i]; }
    }
    return null;
  }

  function agentColor(id) {
    var snap = window.__dmuxSessionAgents || {};
    return snap[id] || null;
  }

  // ---- layout -----------------------------------------------------------

  function bindSessionsSidebar() {
    ui.sessionsSidebar = document.getElementById('sessions-sidebar');
    ui.sessionsToggle = document.getElementById('sessions-toggle');
    ui.sessionsNew = document.getElementById('sessions-new');
    ui.sessionsClose = document.getElementById('sessions-close');
    ui.sessionsFilter = document.getElementById('sessions-filter');
    ui.sessionsViewOnly = document.getElementById('sessions-view-only');
    ui.sessionsList = document.getElementById('sessions-list');
    ui.sessionsBackdrop = document.getElementById('sessions-backdrop');

    if (ui.sessionsToggle) {
      ui.sessionsToggle.addEventListener('click', function () {
        if (!sessionsOpen) {
          setSessionsOpen(true, true);
        }
        if (ui.sessionsSidebar) {
          var target = ui.sessionsSidebar.querySelector('.sessions-row[aria-current="true"], .sessions-row, #sessions-filter, #sessions-new');
          if (target && typeof target.focus === 'function') {
            target.focus();
          } else if (typeof ui.sessionsSidebar.focus === 'function') {
            ui.sessionsSidebar.focus();
          }
        }
      });
    }
    if (ui.sessionsClose) {
      ui.sessionsClose.addEventListener('click', function () {
        setSessionsOpen(false, true);
      });
    }
    // FR-4322: on narrow screens the sidebar overlays the view, so picking a
    // view closes it (without changing the stored state).
    var nav = ui.sessionsSidebar ? ui.sessionsSidebar.querySelector('.sidebar-nav') : null;
    if (nav) {
      nav.addEventListener('click', function (e) {
        var item = e.target && e.target.closest ? e.target.closest('button') : null;
        if (item && sessionsOpen && window.innerWidth < SIDEBAR_WIDE_MIN) {
          setSessionsOpen(false, false);
        }
      });
    }
    // Settings and the workspace button live in the footer, outside that nav.
    // Same overlay close, still without writing the pin. Wide screens are unchanged.
    var footer = ui.sessionsSidebar ? ui.sessionsSidebar.querySelector('.sidebar-footer') : null;
    if (footer) {
      footer.addEventListener('click', function (e) {
        var item = e.target && e.target.closest ? e.target.closest('button') : null;
        if (!item || !sessionsOpen || window.innerWidth >= SIDEBAR_WIDE_MIN) { return; }
        if (item.id === 'settings-toggle' || item.id === 'workspace-button') {
          setSessionsOpen(false, false);
        }
      });
    }
    if (ui.sessionsBackdrop) {
      ui.sessionsBackdrop.addEventListener('click', function () {
        setSessionsOpen(false, true);
      });
    }
    if (ui.sessionsNew) {
      ui.sessionsNew.addEventListener('click', function () {
        command({ command: 'new_conversation' });
      });
    }
    window.addEventListener('dmuxai:workspace-info', function () { renderConversations(); });
    if (ui.sessionsFilter) {
      ui.sessionsFilter.addEventListener('input', function () {
        sessionsFilter = ui.sessionsFilter.value || '';
        renderConversations();
      });
    }
    window.addEventListener('resize', syncSessionsBackdrop);
    initSessionsSidebarForWorkspace('default');
    refreshOpenFolders();
    window.setInterval(refreshOpenFolders, 5000);
  }

  function quitDmuxai() {
    var cachedFolders = (openFolders || []).slice();
    fetch(apiUrl('/api/workspaces'), {
      headers: authHeaders(),
      cache: 'no-store'
    }).then(function (resp) {
      if (!resp.ok) { throw new Error('HTTP ' + resp.status); }
      return resp.json();
    }).then(function (data) {
      var next = (data && Array.isArray(data.workspaces)) ? data.workspaces : cachedFolders;
      openFolders = next;
      var running = (openFolders || []).filter(function (f) { return f && f.running; });
      var text = 'Quit dmuxai? This stops the TUI and the dashboard.';
      if (running.length) {
        text = 'Quit dmuxai? Turns are still running in: ' + running.map(function (f) { return f.name; }).join(', ') + '. Quitting stops them.';
      }
      if (window.confirm(text)) { command({ command: 'quit' }); }
    }).catch(function () {
      var running = cachedFolders.filter(function (f) { return f && f.running; });
      var text = 'Quit dmuxai? This stops the TUI and the dashboard.';
      if (running.length) {
        text = 'Quit dmuxai? Turns are still running in: ' + running.map(function (f) { return f.name; }).join(', ') + '. Quitting stops them.';
      }
      if (window.confirm(text)) { command({ command: 'quit' }); }
    });
  }

  function setMoreOpen(open, refocus) {
    ui.moreMenu.hidden = !open;
    ui.more.setAttribute('aria-expanded', open ? 'true' : 'false');
    ui.more.classList.toggle('btn-on', open);
    if (open) {
      var first = ui.moreMenu.querySelector('[role="menuitem"]:not(:disabled)');
      if (first) { first.focus(); }
    } else if (refocus) {
      ui.more.focus();
    }
  }

  function moreItem(label, parity, onClick) {
    var b = button(label, parity, function () {
      setMoreOpen(false, false);
      onClick();
    }, 'session-more-item');
    b.setAttribute('role', 'menuitem');
    return b;
  }

  function build() {
    root.textContent = '';
    root.classList.add('session');
    bindSessionsSidebar();

    var head = el('div', 'session-head');
    head.appendChild(el('h2', 'panel-title', 'Chat'));
    ui.title = el('span', 'session-title');
    head.appendChild(ui.title);
    root.appendChild(head);

    ui.viewOnly = el('p', 'hint session-view-only',
      'View-only: start dmuxai --web to chat from the browser.');
    ui.viewOnly.hidden = true;
    root.appendChild(ui.viewOnly);

    var bar = el('div', 'session-bar');
    var actions = el('div', 'session-actions');
    ui.cancel = button('Cancel', 'cancel', function () {
      command({ command: 'cancel', agent: session.selected_agent });
    }, 'btn-danger');
    // FR-4330, FR-4331: Status, Details, Share and Commands live in the ⋯ menu.
    var more = el('div', 'session-more-wrap');
    ui.more = button('\u22EF', null, function () { setMoreOpen(ui.moreMenu.hidden, false); }, 'session-more');
    ui.more.id = 'session-more';
    ui.more.setAttribute('aria-label', 'More chat actions');
    ui.more.setAttribute('aria-haspopup', 'menu');
    ui.more.setAttribute('aria-expanded', 'false');
    ui.more.setAttribute('aria-controls', 'session-more-menu');
    ui.moreMenu = el('div', 'session-more-menu');
    ui.moreMenu.id = 'session-more-menu';
    ui.moreMenu.setAttribute('role', 'menu');
    ui.moreMenu.setAttribute('aria-label', 'More chat actions');
    ui.moreMenu.hidden = true;
    ui.status = moreItem('Status', 'status', function () { command({ command: 'status' }); });
    ui.details = moreItem('Details', 'details', function () { command({ command: 'toggle_details' }); });
    ui.share = moreItem('Share', 'share', function () { openShare(); });
    ui.palette = moreItem('Commands (Ctrl+K)', null, function () { openPalette(''); });
    [ui.status, ui.details, ui.share, ui.palette].forEach(function (b) {
      ui.moreMenu.appendChild(b);
    });
    more.appendChild(ui.more);
    more.appendChild(ui.moreMenu);
    more.addEventListener('keydown', function (e) {
      if (e.key === 'Escape' && !ui.moreMenu.hidden) {
        e.preventDefault();
        e.stopPropagation();
        setMoreOpen(false, true);
      }
    });
    document.addEventListener('click', function (e) {
      if (!ui.moreMenu.hidden && !more.contains(e.target)) { setMoreOpen(false, false); }
    });
    // FR-4333: Quit moved to Settings › General.
    ui.quit = document.getElementById('settings-quit');
    if (ui.quit) { ui.quit.addEventListener('click', quitDmuxai); }
    [ui.cancel, more].forEach(function (b) {
      actions.appendChild(b);
    });
    bar.appendChild(actions);
    root.appendChild(bar);

    var body = el('div', 'session-body');
    ui.taskHeader = el('div', 'session-task-header');
    ui.taskHeader.hidden = true;
    body.appendChild(ui.taskHeader);
    ui.transcript = el('ol', 'session-transcript');
    ui.transcript.setAttribute('aria-live', 'polite');
    ui.transcript.addEventListener('scroll', function () {
      if (suppressStick) { return; }
      var t = ui.transcript;
      stickToBottom = t.scrollHeight - t.scrollTop - t.clientHeight < 40;
    });
    body.appendChild(ui.transcript);
    root.appendChild(body);

    ui.notice = el('p', 'session-notice');
    ui.notice.hidden = true;
    ui.notice.setAttribute('role', 'status');
    root.appendChild(ui.notice);

    ui.gateBanner = el('div', 'session-gate-banner');
    ui.gateBanner.hidden = true;
    ui.gateBanner.setAttribute('role', 'status');
    ui.gateIcon = el('span', 'session-gate-icon', '\u23F8');
    ui.gateIcon.setAttribute('aria-hidden', 'true');
    ui.gateText = el('span', 'session-gate-text');
    ui.gateContinue = button('Continue', 'gate-continue', function () {
      if (gateInFlight || viewOnly) { return; }
      gateInFlight = true;
      syncGateButtons();
      command({ command: 'graph_continue' }).then(function () {
        gateInFlight = false;
        syncGateButtons();
      }).catch(function () {
        gateInFlight = false;
        syncGateButtons();
      });
    }, 'btn btn-primary session-gate-continue');
    ui.gateCancel = button('Cancel graph', 'gate-cancel', function () {
      if (gateInFlight || viewOnly) { return; }
      gateInFlight = true;
      syncGateButtons();
      command({ command: 'graph_cancel' }).then(function () {
        gateInFlight = false;
        syncGateButtons();
      }).catch(function () {
        gateInFlight = false;
        syncGateButtons();
      });
    }, 'btn btn-danger session-gate-cancel');
    var gateActions = el('div', 'session-gate-actions');
    gateActions.appendChild(ui.gateContinue);
    gateActions.appendChild(ui.gateCancel);
    ui.gateBanner.appendChild(ui.gateIcon);
    ui.gateBanner.appendChild(ui.gateText);
    ui.gateBanner.appendChild(gateActions);
    root.appendChild(ui.gateBanner);

    var form = el('div', 'session-prompt');
    ui.attachTray = el('div', 'session-attach-tray');
    ui.attachTray.hidden = true;
    form.appendChild(ui.attachTray);

    ui.attachBtn = button('', 'prompt-attach', function () {
      if (ui.attachInput) { ui.attachInput.click(); }
    }, 'btn session-attach');
    ui.attachBtn.textContent = '\uD83D\uDCCE';
    ui.attachBtn.setAttribute('aria-label', 'Attach images');
    ui.attachBtn.setAttribute('title', 'Attach images');

    ui.attachInput = el('input');
    ui.attachInput.type = 'file';
    ui.attachInput.accept = 'image/png,image/jpeg,image/gif,image/webp';
    ui.attachInput.multiple = true;
    ui.attachInput.hidden = true;
    ui.attachInput.addEventListener('change', function () {
      if (ui.attachInput.files && ui.attachInput.files.length) {
        addFiles(ui.attachInput.files);
      }
      ui.attachInput.value = '';
    });
    form.appendChild(ui.attachInput);

    var composerTop = el('div', 'session-composer-top');
    var runControls = el('div', 'session-run-controls');
    ui.agentPicker = el('button', 'session-agent-picker');
    ui.agentPicker.type = 'button';
    ui.agentPicker.setAttribute('data-parity', 'agent');
    ui.agentPicker.setAttribute('aria-haspopup', 'dialog');
    ui.agentPicker.setAttribute('aria-expanded', 'false');
    ui.agentPicker.setAttribute('aria-label', 'Agent and model');
    ui.agentPicker.addEventListener('click', function (e) {
      e.preventDefault();
      if (viewOnly) { return; }
      if (agentPopover) { closeAgentPopover(); } else { openAgentPopover(); }
    });
    runControls.appendChild(ui.agentPicker);
    ui.input = el('textarea', 'session-input');
    ui.input.rows = 1;
    ui.input.placeholder = INPUT_PLACEHOLDER;
    ui.input.setAttribute('data-parity', 'prompt-newline');
    ui.input.setAttribute('aria-label', 'Prompt');
    ui.input.addEventListener('keydown', onPromptKey);
    ui.input.addEventListener('input', function () {
      if (ui.input.value === '/' && !specChangeMode) {
        ui.input.value = '';
        openPalette('', true);
      }
      autoGrowInput();
    });
    ui.input.addEventListener('paste', function (e) {
      if (!e || !e.clipboardData || !e.clipboardData.items) { return; }
      var files = [];
      Array.prototype.forEach.call(e.clipboardData.items, function (item) {
        if (item && item.kind === 'file') {
          var f = item.getAsFile ? item.getAsFile() : null;
          if (f && ATTACH_ALLOWED.indexOf(f.type) >= 0) { files.push(f); }
        }
      });
      if (files.length) {
        e.preventDefault();
        addFiles(files);
      }
    });

    ui.specChangeChip = el('div', 'session-spec-change-chip');
    ui.specChangeChip.hidden = true;
    ui.specChangeLabel = el('span', 'session-spec-change-label');
    ui.specChangeCancel = el('button', 'session-spec-change-cancel', '\u00D7');
    ui.specChangeCancel.type = 'button';
    ui.specChangeCancel.setAttribute('aria-label', 'Cancel spec change request');
    ui.specChangeCancel.addEventListener('click', function () {
      exitSpecChangeMode(true);
      if (ui.input) { try { ui.input.focus(); } catch (err) { /* ignore */ } }
    });
    ui.specChangeChip.appendChild(ui.specChangeLabel);
    ui.specChangeChip.appendChild(ui.specChangeCancel);
    composerTop.appendChild(ui.specChangeChip);
    composerTop.appendChild(ui.input);
    form.appendChild(composerTop);
    var sendCol = el('div', 'session-send-col');
    // ChatGPT-style footer: paperclip and route on the left, Send on the right.
    var sendLeft = el('div', 'session-send-left');
    sendLeft.appendChild(ui.attachBtn);
    ui.workflowToggle = button('Workflow: OFF', 'workflow-toggle', function () {
      var next = !(session && session.workflow_enabled);
      command({
        command: 'set_workflow_enabled',
        conversation_id: (session && session.conversation_id) || null,
        enabled: next
      });
    }, 'btn-workflow-toggle');
    ui.workflowToggle.setAttribute('aria-pressed', 'false');
    ui.workflowToggle.setAttribute('data-parity', 'workflow');
    sendLeft.appendChild(ui.workflowToggle);
    ui.route = picker('Route', 'route', function () { /* value read on send */ });
    setOptions(ui.route, PROMPT_ROUTES, 'auto');
    ui.route.parentNode.classList.add('session-mode-select');
    runControls.appendChild(ui.route.parentNode);
    sendCol.appendChild(sendLeft);
    ui.stop = button('Stop', 'prompt-stop', function () {
      var agent = (session && session.selected_agent) || null;
      if (session && session.agents) {
        for (var i = 0; i < session.agents.length; i++) {
          var a = session.agents[i];
          if (a && (a.busy || (a.run && a.run.state === 'running'))) { agent = a.id; break; }
        }
      }
      command({ command: 'cancel', agent: agent });
    }, 'btn-danger');
    ui.stop.hidden = true;
    sendCol.appendChild(ui.stop);
    ui.send = button('Send', 'prompt-send', submitPrompt, 'btn-primary');
    sendCol.appendChild(ui.send);
    form.appendChild(sendCol);

    form.addEventListener('dragover', function (e) {
      if (e) { e.preventDefault(); }
      form.classList.add('is-dragover');
    });
    form.addEventListener('dragleave', function (e) {
      form.classList.remove('is-dragover');
    });
    form.addEventListener('drop', function (e) {
      if (e) { e.preventDefault(); }
      form.classList.remove('is-dragover');
      if (e && e.dataTransfer && e.dataTransfer.files) {
        addFiles(e.dataTransfer.files);
      }
    });

    root.appendChild(runControls);
    root.appendChild(form);
    var parityModel = el('span', 'session-parity-anchor');
    parityModel.hidden = true;
    parityModel.setAttribute('data-parity', 'model');
    root.appendChild(parityModel);
    var parityEffort = el('span', 'session-parity-anchor');
    parityEffort.hidden = true;
    parityEffort.setAttribute('data-parity', 'effort');
    root.appendChild(parityEffort);
    trackHeaderHeight();
    window.setInterval(tickLiveRows, 1000);

    document.addEventListener('keydown', function (e) {
      if ((e.ctrlKey || e.metaKey) && (e.key === 'k' || e.key === 'K')) {
        e.preventDefault();
        if (refusePromptDuringSpecChange()) { return; }
        openPalette('');
        return;
      }
      if (e.key === 'F3') {
        e.preventDefault();
        openSessionsAndFocusFilter();
      }
    });
  }

  // ---- Inline activity rows (SPEC-dashboard-fullwidth FR-1217..FR-1221) ----
  // Grok-app style: the agent's processing shows in the chat stream as muted,
  // one-line, collapsible rows. They are rebuilt from the current snapshot on
  // every render and live in <li class="chat-aux"> elements between messages.

  var STEP_ICONS = { completed: '\u2713', running: '\u25CF', failed: '\u2717', skipped: '\u2013',
    waiting_gate: '\u23F8', ready: '\u25CB', pending: '\u25CB' };

  function fmtElapsed(ms) {
    var total = Math.max(0, Math.floor(ms / 1000));
    var h = Math.floor(total / 3600);
    var m = Math.floor((total % 3600) / 60);
    var sec = total % 60;
    if (h > 0) { return h + 'h' + (m ? ' ' + m + 'm' : ''); }
    if (m > 0) { return m + 'm' + (sec ? ' ' + sec + 's' : ''); }
    return sec + 's';
  }

  function serverNow() {
    return typeof window.dmuxaiServerNow === 'function' ? window.dmuxaiServerNow() : Date.now();
  }

  // A collapsible row: a one-line header button and an optional detail list.
  function auxRow(key, cls, headParts, detail) {
    var li = el('li', 'chat-aux ' + cls);
    li.setAttribute('data-aux-key', key);
    var head = el(detail ? 'button' : 'div', 'chat-aux-head');
    if (detail) {
      head.type = 'button';
      head.setAttribute('data-aux-key', key);
      var open = !!auxExpanded[key];
      head.setAttribute('aria-expanded', open ? 'true' : 'false');
      head.appendChild(el('span', 'chat-aux-caret'));
      head.lastChild.setAttribute('aria-hidden', 'true');
      head.addEventListener('click', function () {
        auxExpanded[key] = !auxExpanded[key];
        head.setAttribute('aria-expanded', auxExpanded[key] ? 'true' : 'false');
        detail.hidden = !auxExpanded[key];
      });
      detail.hidden = !open;
    }
    headParts.forEach(function (part) { if (part) { head.appendChild(part); } });
    li.appendChild(head);
    if (detail) { li.appendChild(detail); }
    return li;
  }

  // Live rows keep their elapsed time current between snapshots.
  function liveText(lineFn, live) {
    var span = el('span', 'chat-aux-text', lineFn());
    if (live) { span.dmuxLine = lineFn; }
    return span;
  }

  function tickLiveRows() {
    if (!ui.transcript) { return; }
    ui.transcript.querySelectorAll('li.chat-aux-live .chat-aux-text').forEach(function (span) {
      if (typeof span.dmuxLine === 'function') { span.textContent = span.dmuxLine(); }
    });
  }

  function graphElapsed(graph, now) {
    var start = null;
    var end = 0;
    (graph.nodes || []).forEach(function (n) {
      if (typeof n.started_at_ms === 'number' && (start === null || n.started_at_ms < start)) { start = n.started_at_ms; }
      if (typeof n.finished_at_ms === 'number' && n.finished_at_ms > end) { end = n.finished_at_ms; }
    });
    if (start === null) { return null; }
    var finished = graph.phase === 'completed' || graph.phase === 'failed';
    return (finished && end ? end : now) - start;
  }

  // FR-1217, FR-1218: the graph run as one status row with an expandable step
  // list; a step opens the Graph view focused on that node.
  function graphRunRow(graph) {
    var nodes = Array.isArray(graph.nodes) ? graph.nodes : [];
    if (!nodes.length || graph.phase === 'awaiting_approval') { return null; }
    var done = 0;
    var running = [];
    nodes.forEach(function (n) {
      var st = String(n.status || 'pending');
      if (st === 'completed' || st === 'skipped') { done++; }
      if (st === 'running') { running.push(String(n.id) + (n.runner ? ' on ' + n.runner : '')); }
    });
    var active = LIVE_PHASES.indexOf(String(graph.phase)) >= 0;
    var verb = active ? (running.length ? 'Running ' + running.join(', ') : 'Waiting') : finishedVerb(graph.phase);
    var parts = [active ? el('span', 'spinner') : phaseIcon(graph.phase)];
    var lineFn = function () {
      var line = verb + ' \u00b7 ' + done + '/' + nodes.length + ' steps';
      var ms = graphElapsed(graph, serverNow());
      if (ms !== null) { line += ' \u00b7 ' + fmtElapsed(ms); }
      return line;
    };
    parts.push(liveText(lineFn, active));
    var list = el('ul', 'chat-aux-steps');
    nodes.forEach(function (n) {
      var st = String(n.status || 'pending');
      var item = el('li', 'chat-aux-step chat-aux-step-' + st);
      var b = el('button', 'chat-aux-step-btn');
      b.type = 'button';
      b.title = 'Show ' + n.id + ' in the Graph view';
      b.appendChild(el('span', 'chat-aux-icon', STEP_ICONS[st] || '\u25CB'));
      b.lastChild.setAttribute('aria-hidden', 'true');
      b.appendChild(el('span', 'chat-aux-step-id', String(n.id)));
      b.appendChild(el('span', 'chat-aux-step-meta',
        [n.role, n.runner].filter(Boolean).join(' \u00b7 ') + ' \u00b7 ' + st.replace('_', ' ') +
        (typeof n.elapsed_ms === 'number' ? ' \u00b7 ' + fmtElapsed(n.elapsed_ms) : '')));
      b.addEventListener('click', function () {
        if (typeof window.dmuxaiFocusGraphNode === 'function') { window.dmuxaiFocusGraphNode(String(n.id)); }
      });
      item.appendChild(b);
      list.appendChild(item);
    });
    return withOpenButton(auxRow('graph:' + graph.id, 'chat-aux-run' + (active ? ' chat-aux-live' : ''), parts, list),
      graph.id, null);
  }

  // SPEC-dashboard-fullwidth FR-1223: phases where the run is still moving.
  var LIVE_PHASES = ['active', 'waiting_gate', 'triage', 'planning'];

  function finishedVerb(phase) {
    switch (String(phase)) {
      case 'failed': return 'Run failed';
      case 'cancelled': return 'Run stopped';
      case 'rejected': return 'Plan rejected';
      case 'awaiting_approval': return 'Plan waiting for approval';
      case 'awaiting_spec_review': return 'Waiting for spec review';
      default: return 'Ran';
    }
  }

  function phaseIcon(phase) {
    var p = String(phase);
    var bad = p === 'failed';
    var neutral = p === 'cancelled' || p === 'rejected' || p === 'awaiting_approval' || p === 'awaiting_spec_review';
    var icon = el('span', 'chat-aux-icon chat-aux-' + (bad ? 'failed' : neutral ? 'neutral' : 'ok'),
      bad ? '\u2717' : neutral ? '\u2013' : '\u2713');
    icon.setAttribute('aria-hidden', 'true');
    return icon;
  }

  // FR-1224: open the Graph view on a run of this conversation (an older run
  // is fetched by `show_graph_run`), optionally focused on one step.
  function showRun(runId, nodeId) {
    if (typeof window.dmuxaiShowGraphRun !== 'function') { return; }
    window.dmuxaiShowGraphRun(runId, nodeId).then(function (res) {
      if (res && res.error) { notify(res.error, true); }
    });
  }

  function withOpenButton(li, runId, band) {
    var b = el('button', 'chat-aux-open-run', 'Open in Graph');
    b.type = 'button';
    b.setAttribute('data-run-id', runId);
    var older = !!band;
    if (older && viewOnly) {
      b.disabled = true;
      b.title = 'The read-only view (dmuxai serve) shows the latest run only';
    } else {
      b.title = 'Show this run in the Graph view';
    }
    b.addEventListener('click', function () { showRun(runId, null); });
    var head = li.querySelector(':scope > .chat-aux-head');
    if (head && head.nextSibling) { li.insertBefore(b, head.nextSibling); } else { li.appendChild(b); }
    return li;
  }

  // FR-1223: a collapsed run row for an earlier run of this conversation,
  // built from its turn band (`graph.turns[]`).
  function bandRunRow(band) {
    var steps = Array.isArray(band.steps) ? band.steps : [];
    if (!steps.length) { return null; }
    var done = 0;
    var start = null;
    var end = null;
    var allEnded = true;
    steps.forEach(function (st) {
      var status = String(st.status || 'pending');
      if (status === 'completed' || status === 'skipped') { done++; }
      if (typeof st.started_at_ms === 'number' && (start === null || st.started_at_ms < start)) { start = st.started_at_ms; }
      if (typeof st.finished_at_ms === 'number') { end = end === null ? st.finished_at_ms : Math.max(end, st.finished_at_ms); }
      else { allEnded = false; }
    });
    var line = finishedVerb(LIVE_PHASES.indexOf(String(band.phase)) >= 0 ? 'cancelled' : band.phase) +
      ' \u00b7 ' + done + '/' + steps.length + ' steps';
    if (start !== null && end !== null && allEnded) { line += ' \u00b7 ' + fmtElapsed(end - start); }
    var parts = [phaseIcon(LIVE_PHASES.indexOf(String(band.phase)) >= 0 ? 'cancelled' : band.phase),
      el('span', 'chat-aux-text', line)];
    var list = el('ul', 'chat-aux-steps');
    steps.forEach(function (st) {
      var status = String(st.status || 'pending');
      var item = el('li', 'chat-aux-step chat-aux-step-' + status);
      var b = el('button', 'chat-aux-step-btn');
      b.type = 'button';
      b.title = 'Show ' + st.id + ' of this run in the Graph view';
      if (viewOnly) {
        b.disabled = true;
        b.title = 'The read-only view (dmuxai serve) shows the latest run only';
      }
      b.appendChild(el('span', 'chat-aux-icon', STEP_ICONS[status] || '\u25CB'));
      b.lastChild.setAttribute('aria-hidden', 'true');
      b.appendChild(el('span', 'chat-aux-step-id', String(st.id)));
      var ms = typeof st.started_at_ms === 'number' && typeof st.finished_at_ms === 'number'
        ? st.finished_at_ms - st.started_at_ms : null;
      b.appendChild(el('span', 'chat-aux-step-meta',
        [st.role, st.runner].filter(Boolean).join(' \u00b7 ') + ' \u00b7 ' + status.replace('_', ' ') +
        (ms !== null ? ' \u00b7 ' + fmtElapsed(ms) : '')));
      b.addEventListener('click', function () { showRun(String(band.run_id), String(st.id)); });
      item.appendChild(b);
      list.appendChild(item);
    });
    var li = auxRow('graph:' + band.run_id, 'chat-aux-run chat-aux-run-earlier', parts, list);
    li.setAttribute('data-run-id', String(band.run_id));
    return withOpenButton(li, String(band.run_id), band);
  }

  // Single-agent turn in progress: the live activity line from the snapshot.
  function agentRunRow(agent) {
    if (!agent || !agent.run || agent.run.state !== 'running') { return null; }
    var parts = [el('span', 'spinner')];
    var lineFn = function () {
      var line = String(agent.label || agent.id || 'agent');
      var act = agent.activity ? String(agent.activity) : 'working';
      line += ' \u00b7 ' + act.replace(/^\u25B8\s*/, '');
      if (typeof agent.run.started_at_ms === 'number') {
        line += ' \u00b7 ' + fmtElapsed(serverNow() - agent.run.started_at_ms);
      }
      return line;
    };
    parts.push(liveText(lineFn, true));
    return auxRow('agent:' + agent.id, 'chat-aux-run chat-aux-live', parts, null);
  }

  // SPEC-grill-interview FR-3910: the grill round (or confirmation card) of a
  // run that waits before planning. Answers are owner-only POSTs with the
  // FR-3138 human headers; view-only serve shows the questions only.
  var interviewCache = { runId: null, record: null, fetchedMs: 0, inFlight: false, drafts: {}, focused: false, lastSeenRound: null };
  function interviewNextEnum() {
    return window.DMUXAI_INTERVIEW_NEXT || {
      ANSWERS: 'answers', CONFIRM: 'confirm', WRITE_DOCS: 'write_docs', DONE: 'done', CANCELLED: 'cancelled'
    };
  }
  function interviewState(record) {
    if (!record) { return null; }
    return typeof window.dmuxaiInterviewState === 'function'
      ? window.dmuxaiInterviewState(record) : record.next;
  }
  function activeInterviewGraph() {
    var graph = lastSnap && lastSnap.graph;
    if (!graph || (graph.phase !== 'interviewing' && graph.phase !== 'awaiting_interview')) {
      return null;
    }
    return graph;
  }
  function answerableInterview() {
    var graph = activeInterviewGraph();
    if (!graph) { return null; }
    var rec = interviewCache.runId === graph.id ? interviewCache.record : null;
    if (!rec) { return null; }
    return interviewState(rec) === interviewNextEnum().ANSWERS ? rec : null;
  }
  function scrollInterviewCardIntoView() {
    if (!ui.transcript) { return; }
    var card = ui.transcript.querySelector(':scope > li.chat-aux-interview');
    if (card && typeof card.scrollIntoView === 'function') {
      card.scrollIntoView({ block: 'nearest' });
    } else {
      scrollTranscriptToEnd();
    }
  }
  function refreshInterview(graph) {
    var now = Date.now();
    if (interviewCache.inFlight) { return; }
    if (interviewCache.runId === graph.id && now - interviewCache.fetchedMs < 1500) { return; }
    interviewCache.inFlight = true;
    fetch(apiUrl('/api/interviews'), { headers: authHeaders(), cache: 'no-store' })
      .then(function (res) { return res.ok ? res.json() : null; })
      .then(function (body) {
        var list = (body && Array.isArray(body.interviews)) ? body.interviews : [];
        var found = null;
        list.forEach(function (r) { if (!found && r && r.run_id === graph.id) { found = r; } });
        var changed = JSON.stringify(found) !== JSON.stringify(interviewCache.record);
        interviewCache.runId = graph.id;
        interviewCache.record = found;
        interviewCache.fetchedMs = Date.now();
        if (changed) { renderChatAux(); }
      })
      .catch(function () { /* the next snapshot retries */ })
      .then(function () { interviewCache.inFlight = false; });
  }

  function interviewAction(record, action, body) {
    var headers = authHeaders({ 'Content-Type': 'application/json', 'X-Dmuxai-Human': '1' });
    return fetch(apiUrl('/api/interviews/' + encodeURIComponent(record.interview_id) + '/' + action), {
      method: 'POST', headers: headers, body: JSON.stringify(body || {}), cache: 'no-store'
    }).then(function (res) {
      return res.json().catch(function () { return {}; }).then(function (payload) {
        if (!res.ok) {
          var msg = (payload && payload.error) || ('HTTP ' + res.status);
          if (res.status === 403) { msg = 'Refused (403): answer with a click in the dashboard.'; }
          notify(msg, true);
          return false;
        }
        interviewCache.record = payload;
        interviewCache.fetchedMs = Date.now();
        renderChatAux();
        return true;
      });
    }).catch(function (err) {
      notify(String(err && err.message || err), true);
      return false;
    });
  }

  function interviewExampleNums(questions) {
    var nums = [];
    (questions || []).forEach(function (q) {
      if (nums.length < 3 && q && q.n != null) { nums.push(q.n); }
    });
    return nums;
  }

  function interviewAnswerPlaceholder(questions) {
    var nums = interviewExampleNums(questions);
    if (!nums.length) { return '1 yes, 2 the second option, 3 no, because \u2026'; }
    if (nums.length === 1) { return 'Q' + nums[0] + ' yes, or explain \u2026'; }
    if (nums.length === 2) { return 'Q' + nums[0] + ' yes, ' + nums[1] + ' no, because \u2026'; }
    return 'Q' + nums[0] + ' yes, ' + nums[1] + ' no, Q' + nums[2] + ' because \u2026';
  }

  function interviewHintText(questions) {
    var nums = interviewExampleNums(questions);
    var ex = !nums.length ? '1 yes, 2 no, because \u2026'
      : nums.length === 1 ? 'Q' + nums[0] + ' yes, because \u2026'
      : 'Q' + nums[0] + ' yes, ' + nums[1] + ' no, because \u2026';
    return 'Answer by number (' + ex + '). A bare "yes" accepts every recommendation; other text without numbers is saved as one note for this round and accepts nothing.';
  }

  function interviewComposerPlaceholder(questions) {
    var nums = interviewExampleNums(questions);
    var ex = !nums.length ? '1 yes, 2 no \u2026'
      : nums.length === 1 ? 'Q' + nums[0] + ' yes \u2026'
      : 'Q' + nums[0] + ' yes, ' + nums[1] + ' no \u2026';
    return 'Answer the grill round: ' + ex + ' (bare "yes" accepts all, other text is one note)';
  }

  function syncComposerPlaceholder() {
    if (!ui.input) { return; }
    if (specChangeMode) {
      ui.input.placeholder = SPEC_CHANGE_PLACEHOLDER;
      return;
    }
    var graph = lastSnap && lastSnap.graph;
    var active = graph && (graph.phase === 'interviewing' || graph.phase === 'awaiting_interview');
    var record = active && interviewCache.runId === graph.id ? interviewCache.record : null;
    if (record && !viewOnly && interviewState(record) === interviewNextEnum().ANSWERS) {
      ui.input.placeholder = interviewComposerPlaceholder(record.questions);
    } else {
      ui.input.placeholder = (session && session.run_active && !viewOnly) ? 'Send follow-up' : INPUT_PLACEHOLDER;
    }
  }

  function interviewRow(graph) {
    if (!graph || (graph.phase !== 'interviewing' && graph.phase !== 'awaiting_interview')) { return null; }
    refreshInterview(graph);
    var record = interviewCache.runId === graph.id ? interviewCache.record : null;
    var li = el('li', 'chat-aux chat-aux-interview');
    li.setAttribute('data-aux-key', 'interview:' + graph.id);
    li.setAttribute('role', 'group');
    li.setAttribute('aria-label', 'Grill interview');
    li.setAttribute('data-parity', 'interview');
    var head = el('div', 'chat-aux-head');
    var nextEnum = interviewNextEnum();
    var st = interviewState(record);
    var waiting = st === nextEnum.ANSWERS || st === nextEnum.CONFIRM;
    var terminal = st === nextEnum.DONE || st === nextEnum.CANCELLED;
    if (waiting) {
      head.appendChild(el('span', 'chat-aux-icon chat-aux-warn', '?'));
    } else if (terminal) {
      head.appendChild(el('span', 'chat-aux-icon ' + (st === nextEnum.DONE ? 'chat-aux-ok' : 'chat-aux-neutral'),
        st === nextEnum.DONE ? '\u2713' : '\u2013'));
    } else {
      head.appendChild(el('span', 'spinner'));
    }
    var title = !record ? 'Interviewing\u2026'
      : st === nextEnum.CONFIRM ? 'Confirm interview & plan'
      : st === nextEnum.ANSWERS ? 'Grill interview \u00b7 round ' + record.round + ' of ' + record.max_rounds
      : record.next === nextEnum.WRITE_DOCS ? 'Writing the SPEC and PLAN\u2026'
      : st === nextEnum.DONE ? 'Interview complete'
      : st === nextEnum.CANCELLED ? 'Interview cancelled' : 'Interviewing\u2026';
    head.appendChild(el('span', 'chat-aux-text', title));
    li.appendChild(head);
    if (!record) { return li; }
    if (st === nextEnum.ANSWERS) {
      var list = el('ul', 'chat-aux-interview-questions');
      (record.questions || []).forEach(function (q) {
        var item = el('li', 'chat-aux-interview-q');
        var label = (q.n != null ? 'Q' + q.n + ' ' : '') + (q.title || '');
        item.appendChild(el('strong', null, label));
        if (q.body) { item.appendChild(el('div', 'chat-aux-interview-body', q.body)); }
        if (q.recommended) { item.appendChild(el('div', 'chat-aux-interview-rec', '\u27a1\ufe0f ' + q.recommended)); }
        list.appendChild(item);
      });
      li.appendChild(list);
    } else if (st === nextEnum.CONFIRM) {
      if (record.summary) { li.appendChild(el('div', 'chat-aux-note', record.summary)); }
      var lines = (record.plan_preview && record.plan_preview.length) ? record.plan_preview : (record.decisions || []);
      var decisions = el('ul', 'chat-aux-interview-decisions');
      lines.forEach(function (d) { decisions.appendChild(el('li', null, d)); });
      li.appendChild(decisions);
    }
    if (record.error) { li.appendChild(el('div', 'chat-aux-note', record.error)); }
    if (!waiting) { return li; }
    var ta = null;
    if (st === nextEnum.CONFIRM && !viewOnly) {
      ta = document.createElement('textarea');
      ta.className = 'chat-aux-interview-answer';
      ta.rows = 2;
      ta.placeholder = 'Optional revision (keeps plan and SPEC review)';
      ta.setAttribute('aria-label', 'Interview revision');
      li.appendChild(ta);
    }
    if (st === nextEnum.ANSWERS) {
      ta = document.createElement('textarea');
      ta.className = 'chat-aux-interview-answer';
      ta.rows = 2;
      ta.placeholder = interviewAnswerPlaceholder(record.questions);
      ta.setAttribute('aria-label', 'Interview answers');
      ta.disabled = viewOnly;
      // Snapshots re-render the row; keep the draft and the focus.
      var draftKey = record.interview_id + ':' + record.round;
      ta.value = interviewCache.drafts[draftKey] || '';
      ta.addEventListener('input', function () { interviewCache.drafts[draftKey] = ta.value; });
      if (interviewCache.focused) {
        setTimeout(function () {
          if (document.body.contains(ta)) {
            ta.focus();
            ta.selectionStart = ta.selectionEnd = ta.value.length;
          }
        }, 0);
      }
      li.appendChild(ta);
      li.appendChild(el('div', 'chat-aux-interview-hint', interviewHintText(record.questions)));
    }
    var actions = el('div', 'chat-aux-actions');
    var specs = st === nextEnum.ANSWERS
      ? [['Send answers', 'answer', 'btn-primary'], ['Accept all recommended', 'accept', ''],
        ['Wrap up', 'wrap', ''], ['Cancel', 'cancel', 'btn-danger']]
      : [['Confirm', 'confirm', 'btn-primary'], ['Cancel', 'cancel', 'btn-danger']];
    specs.forEach(function (spec) {
      var b = el('button', 'btn btn-small chat-aux-interview-' + spec[1] + (spec[2] ? ' ' + spec[2] : ''), spec[0]);
      b.type = 'button';
      b.disabled = viewOnly;
      b.addEventListener('click', function () {
        if (spec[1] === 'answer') {
          var text = ta ? ta.value.trim() : '';
          if (!text) { notify('Type the answers first (or accept all recommended).', true); return; }
          interviewAction(record, 'answer', { text: text });
        } else if (spec[1] === 'accept') {
          interviewAction(record, 'answer', { accept_recommended: true });
        } else if (spec[1] === 'wrap') {
          if (!window.confirm('Write the SPEC and PLAN from the answers so far?')) { return; }
          interviewAction(record, 'confirm', { wrap_up: true });
        } else if (spec[1] === 'confirm') {
          var revision = ta ? ta.value.trim() : '';
          interviewAction(record, 'confirm', revision ? { revision: revision } : {});
        } else if (window.confirm('Cancel the interview? Nothing is planned.')) {
          interviewAction(record, 'cancel', {});
        }
      });
      actions.appendChild(b);
    });
    li.appendChild(actions);
    if (viewOnly) {
      li.appendChild(el('div', 'chat-aux-note', 'View-only: start dmuxai --web to answer from the browser.'));
    }
    return li;
  }

  // SPEC-spec-review-gate UX-4340, UX-4343: inline spec review card in Chat when a graph
  // run pauses in `awaiting_spec_review`.
  var specReviewCache = { runId: null, record: null, fetchedMs: 0, inFlight: false };

  function specChangeLabel(opts, round) {
    var name = opts && opts.label ? String(opts.label) : '';
    if (!name) {
      name = String((opts && (opts.review_id || opts.run_id || opts.graph_id)) || 'Spec review');
    }
    if (name.indexOf('round ') < 0) { name = name + ' \u00b7 round ' + round; }
    return name;
  }

  function renderSpecChangeChip() {
    if (!ui.specChangeChip) { return; }
    if (!specChangeMode) {
      ui.specChangeChip.hidden = true;
      if (ui.specChangeLabel) { ui.specChangeLabel.textContent = ''; }
      return;
    }
    ui.specChangeChip.hidden = false;
    if (ui.specChangeLabel) { ui.specChangeLabel.textContent = specChangeMode.label || ''; }
  }

  function exitSpecChangeMode(restore) {
    if (!specChangeMode) {
      renderSpecChangeChip();
      return;
    }
    var saved = specChangeMode.savedText || '';
    specChangeMode = null;
    renderSpecChangeChip();
    syncComposerPlaceholder();
    if (restore && ui.input) {
      ui.input.value = saved;
      autoGrowInput();
    }
  }

  function notifySpecChangeUnavailable() {
    var text = 'Chat is not ready for a spec change request.';
    if (ui && ui.notice) { notify(text, true); return; }
    var host = document.getElementById('session') || document.body;
    if (!host) { return; }
    var note = host.querySelector('.session-spec-change-unready');
    if (!note) {
      note = document.createElement('p');
      note.className = 'session-notice session-notice-error session-spec-change-unready';
      note.setAttribute('role', 'status');
      host.appendChild(note);
    }
    note.textContent = text;
    note.hidden = false;
  }

  // FR-4603: Board and chat spec-review cards call this instead of an inline textarea.
  window.dmuxaiSpecChangeRequest = function (opts) {
    opts = opts || {};
    if (!ui.input || !ui.specChangeChip) {
      notifySpecChangeUnavailable();
      return;
    }
    var reviewId = String(opts.review_id || '');
    if (!reviewId) {
      notify('Spec review is missing an id.', true);
      return;
    }
    var round = Number(opts.round) || 1;
    var saved = specChangeMode ? specChangeMode.savedText : ui.input.value;
    specChangeMode = {
      review_id: reviewId,
      round: round,
      spec_digest: String(opts.spec_digest || ''),
      label: specChangeLabel(opts, round),
      scope_all: !!opts.scope_all,
      savedText: saved,
      sessionId: session && session.conversation_id ? session.conversation_id : null
    };
    ui.input.value = '';
    autoGrowInput();
    renderSpecChangeChip();
    syncComposerPlaceholder();
    if (typeof window.dmuxaiShowChat === 'function') { window.dmuxaiShowChat(); }
    try { ui.input.focus(); } catch (err) { /* ignore */ }
  };

  // A full pending list (Board poll / refresh). A graph-scoped fetch must not use this.
  window.dmuxaiSpecChangeReviewSync = function (list) {
    if (!specChangeMode || !Array.isArray(list)) { return; }
    var id = specChangeMode.review_id;
    var found = null;
    for (var i = 0; i < list.length; i++) {
      if (list[i] && list[i].review_id === id) { found = list[i]; break; }
    }
    if (!found || found.status !== 'pending') { exitSpecChangeMode(true); }
  };

  function appendSpecChangeNotes() {
    if (!ui.transcript) { return; }
    var sid = session && session.conversation_id;
    specChangeNotes.forEach(function (note) {
      if (sid && note.sessionId && note.sessionId !== sid) { return; }
      if (ui.transcript.querySelector('li[data-spec-change-note="' + note.id + '"]')) { return; }
      var li = el('li', 'msg msg-system spec-change-note');
      li.setAttribute('data-spec-change-note', note.id);
      li.appendChild(el('span', 'msg-who', 'system'));
      li.appendChild(el('div', 'msg-text', note.text));
      ui.transcript.appendChild(li);
    });
    if (specChangeNotes.length) {
      var empty = ui.transcript.querySelector(':scope > li.session-empty');
      if (empty && empty.parentNode) { empty.parentNode.removeChild(empty); }
    }
  }

  function specChangeConfirm(round) {
    return 'Requested spec changes (round ' + round + '). Waiting for the revised spec.';
  }

  function submitSpecChangeRequest() {
    if (promptInFlight) { return; }
    var mode = specChangeMode;
    if (!mode || !ui.input) { return; }
    if (viewOnly) {
      notify('View-only: start dmuxai --web to decide from the browser.', true);
      return;
    }
    var text = String(ui.input.value || '').trim();
    if (!text) {
      notify('Request changes needs feedback.', true);
      try { ui.input.focus(); } catch (err) { /* ignore */ }
      return;
    }
    promptInFlight = true;
    if (ui.send) { ui.send.disabled = true; }
    var headers = authHeaders({ 'Content-Type': 'application/json', 'X-Dmuxai-Human': '1' });
    var path = '/api/spec-reviews/' + encodeURIComponent(mode.review_id);
    if (mode.scope_all) { path += '?scope=all'; }
    var sentSession = session && session.conversation_id;
    var sentReview = mode.review_id;
    var round = mode.round || 1;
    var scopeAll = !!mode.scope_all;
    fetch(apiUrl(path), {
      method: 'POST',
      headers: headers,
      body: JSON.stringify({ verdict: 'request_changes', spec_digest: mode.spec_digest, text: text }),
      cache: 'no-store'
    }).then(function (res) {
      return res.json().catch(function () { return {}; }).then(function (data) {
        if (!res.ok) {
          var msg = (data && data.error) || ('HTTP ' + res.status);
          if (res.status === 403) {
            msg = 'Refused (403): decide with a click in the dashboard.';
          } else if (res.status === 409) {
            if (scopeAll && /spec changed/i.test(String(msg))) {
              msg = 'The spec changed since it was shown \u2014 reload to review the new version.';
            } else if (!scopeAll) {
              msg = (data && data.error) || 'Spec review changed; reload.';
            }
          }
          notify(msg, true);
          return;
        }
        var sameSession = !sentSession || !session || session.conversation_id === sentSession;
        // Identity, not only review_id: cancel (X) or a newer mode for another
        // review must keep its draft. The sent review still confirms below.
        var sameRequest = specChangeMode === mode && specChangeMode.review_id === sentReview;
        if (sameRequest) {
          exitSpecChangeMode(false);
          if (ui.input) {
            ui.input.value = '';
            autoGrowInput();
          }
        }
        if (sameSession) {
          specChangeNoteSeq += 1;
          specChangeNotes.push({
            id: 'spec-change-' + specChangeNoteSeq,
            text: specChangeConfirm(round),
            sessionId: sentSession || null
          });
          appendSpecChangeNotes();
          stickToBottom = true;
          scrollTranscriptToEnd();
          notify('');
        }
        if (typeof boardRefreshList === 'function') { boardRefreshList(); }
        var graph = lastSnap && lastSnap.graph;
        if (data && graph && (data.graph_id === graph.id || data.review_id === graph.id)) {
          specReviewCache.runId = graph.id;
          specReviewCache.record = data;
          specReviewCache.fetchedMs = Date.now();
          renderChatAux();
        } else {
          specReviewCache.fetchedMs = 0;
          if (graph && graph.phase === 'awaiting_spec_review') { refreshSpecReview(graph); }
        }
      });
    }).catch(function (err) {
      notify(String(err && err.message || err), true);
    }).then(function () {
      promptInFlight = false;
      if (ui.send) { ui.send.disabled = viewOnly; }
      if (specChangeMode && ui.input) { try { ui.input.focus(); } catch (err2) { /* ignore */ } }
    });
  }

  function refreshSpecReview(graph) {
    var now = Date.now();
    if (specReviewCache.inFlight) { return; }
    if (specReviewCache.runId === graph.id && now - specReviewCache.fetchedMs < 1500) { return; }
    specReviewCache.inFlight = true;
    var url = '/api/spec-reviews?graph_id=' + encodeURIComponent(graph.id);
    fetch(apiUrl(url), { headers: authHeaders(), cache: 'no-store' })
      .then(function (res) { return res.ok ? res.json() : null; })
      .then(function (body) {
        if (!body) { return; }
        var list = Array.isArray(body.reviews) ? body.reviews : [];
        var found = null;
        list.forEach(function (r) {
          if (!found && r && (r.graph_id === graph.id || r.review_id === graph.id)) { found = r; }
        });
        if (!found && list.length === 1) { found = list[0]; }
        var previous = specReviewCache.record;
        var changed = specReviewCache.runId !== graph.id
          || JSON.stringify(found) !== JSON.stringify(specReviewCache.record);
        specReviewCache.runId = graph.id;
        specReviewCache.record = found;
        specReviewCache.fetchedMs = Date.now();
        if (specChangeMode) {
          var id = specChangeMode.review_id;
          var match = found && found.review_id === id ? found : null;
          if (match && match.status !== 'pending') {
            exitSpecChangeMode(true);
          } else if (!match && previous && previous.review_id === id && previous.status === 'pending'
              && id === graph.id) {
            exitSpecChangeMode(true);
          }
        }
        if (changed) { renderChatAux(); }
      })
      .catch(function () { /* the next snapshot retries */ })
      .then(function () { specReviewCache.inFlight = false; });
  }

  function specReviewTitle(record) {
    if (!record) { return 'Spec review'; }
    var round = record.round || 1;
    switch (record.status) {
      case 'pending': return 'Spec review (round ' + round + ')';
      case 'approved': return 'Spec review approved (round ' + round + ')';
      case 'changes_requested': return 'Spec review: changes requested (round ' + round + ')';
      case 'rejected': return 'Spec review rejected (round ' + round + ')';
      case 'cancelled': return 'Spec review cancelled';
      default: return 'Spec review: ' + String(record.status || '').replace(/_/g, ' ');
    }
  }

  function specReviewAction(record, verdict, text) {
    var headers = authHeaders({ 'Content-Type': 'application/json', 'X-Dmuxai-Human': '1' });
    var payload = { verdict: verdict, spec_digest: record.spec_digest };
    if (text) { payload.text = text; }
    return fetch(apiUrl('/api/spec-reviews/' + encodeURIComponent(record.review_id)), {
      method: 'POST', headers: headers, body: JSON.stringify(payload), cache: 'no-store'
    }).then(function (res) {
      return res.json().catch(function () { return {}; }).then(function (data) {
        if (!res.ok) {
          var msg = (data && data.error) || ('HTTP ' + res.status);
          if (res.status === 403) { msg = 'Refused (403): decide with a click in the dashboard.'; }
          else if (res.status === 409) { msg = (data && data.error) || 'Spec review changed; reload.'; }
          notify(msg, true);
          return;
        }
        if (specChangeMode && record && specChangeMode.review_id === record.review_id) {
          exitSpecChangeMode(true);
        }
        specReviewCache.runId = record.graph_id || specReviewCache.runId;
        specReviewCache.record = data;
        specReviewCache.fetchedMs = Date.now();
        renderChatAux();
      });
    }).catch(function (err) { notify(String(err && err.message || err), true); });
  }

  function specReviewRow(graph) {
    if (!graph || graph.phase !== 'awaiting_spec_review') { return null; }
    refreshSpecReview(graph);
    var fetched = specReviewCache.runId === graph.id;
    var record = fetched ? specReviewCache.record : null;
    var li = el('li', 'chat-aux chat-aux-spec-review');
    li.setAttribute('data-aux-key', 'spec-review:' + graph.id);
    li.setAttribute('role', 'group');
    li.setAttribute('aria-label', 'Spec review');
    var head = el('div', 'chat-aux-head');
    var pending = !record || record.status === 'pending';
    head.appendChild(el('span', 'chat-aux-icon ' + (pending ? 'chat-aux-warn' : 'chat-aux-ok'),
      pending ? '?' : '\u2713'));
    var round = (record && record.round) || 1;
    head.appendChild(el('span', 'chat-aux-text', specReviewTitle(record)));
    li.appendChild(head);
    if (!record) {
      li.appendChild(el('div', 'chat-aux-note',
        fetched ? 'No spec review record found for this run.' : 'Loading spec review\u2026'));
      return li;
    }
    var paths = Array.isArray(record.spec_paths) ? record.spec_paths : [];
    if (paths.length) {
      var list = el('ul', 'chat-aux-spec-paths');
      paths.forEach(function (p) {
        var item = document.createElement('li');
        var link = el('a', 'md-path-link', p);
        link.href = '#';
        link.setAttribute('data-md-path', p);
        item.appendChild(link);
        list.appendChild(item);
      });
      li.appendChild(list);
    }
    if (record.status !== 'pending') { return li; }
    var actions = el('div', 'chat-aux-actions');
    [
      ['Approve', 'approve', 'btn-primary'],
      ['Request changes', 'request_changes', ''],
      ['Reject', 'reject', 'btn-danger']
    ].forEach(function (spec) {
      var b = el('button', 'btn btn-small chat-aux-spec-' + spec[1].replace(/_/g, '-') + (spec[2] ? ' ' + spec[2] : ''), spec[0]);
      b.type = 'button';
      b.disabled = viewOnly;
      b.addEventListener('click', function () {
        if (spec[1] === 'request_changes') {
          var name = record.prompt_summary || record.run_id || record.graph_id || record.review_id;
          window.dmuxaiSpecChangeRequest({
            review_id: record.review_id,
            round: round,
            spec_digest: record.spec_digest || '',
            label: String(name) + ' \u00b7 round ' + round,
            scope_all: false
          });
        } else if (spec[1] === 'reject') {
          if (!window.confirm('Reject the spec? The run will stop without implementing.')) { return; }
          specReviewAction(record, 'reject');
        } else {
          specReviewAction(record, 'approve');
        }
      });
      actions.appendChild(b);
    });
    li.appendChild(actions);
    if (viewOnly) {
      li.appendChild(el('div', 'chat-aux-note', 'View-only: start dmuxai --web to decide from the browser.'));
    }
    return li;
  }

  // FR-1221: a pending plan is an inline card with Approve / Edit / Reject.
  function approvalRow(graph) {
    if (!graph || graph.phase !== 'awaiting_approval' || !graph.approval) { return null; }
    var gate = window.dmuxaiChatPlanGate || null;
    var approval = graph.approval;
    var steps = Array.isArray(approval.steps) ? approval.steps.length : 0;
    var li = el('li', 'chat-aux chat-aux-approval');
    li.setAttribute('data-aux-key', 'approval:' + graph.id + ':' + approval.rev);
    li.setAttribute('role', 'group');
    li.setAttribute('aria-label', 'Plan approval');
    var head = el('div', 'chat-aux-head');
    head.appendChild(el('span', 'chat-aux-icon chat-aux-warn', '!'));
    head.lastChild.setAttribute('aria-hidden', 'true');
    head.appendChild(el('span', 'chat-aux-text',
      'Plan rev ' + approval.rev + ' is waiting for your approval \u00b7 ' + steps + (steps === 1 ? ' step' : ' steps')));
    li.appendChild(head);
    var actions = el('div', 'chat-aux-actions');
    var disabled = !gate || gate.disabled();
    [['Approve', 'approve', 'btn-primary'], ['Edit', 'edit', ''], ['Reject', 'reject', 'btn-danger'],
      ['Open graph', 'open', '']].forEach(function (spec) {
      var b = el('button', 'btn btn-small chat-aux-approval-' + spec[1] + (spec[2] ? ' ' + spec[2] : ''), spec[0]);
      b.type = 'button';
      b.disabled = spec[1] !== 'open' && disabled;
      b.addEventListener('click', function () { if (gate) { gate.action(spec[1]); } });
      actions.appendChild(b);
    });
    li.appendChild(actions);
    if (disabled && viewOnly) {
      li.appendChild(el('div', 'chat-aux-note', 'View-only: start dmuxai --web to decide from the browser.'));
    }
    return li;
  }

  // FR-1219: consecutive activity messages (tool calls, commands, thinking)
  // fold into one row: "N actions · <latest>"; expanding shows each line.
  function groupActivities() {
    var t = ui.transcript;
    var child = t.firstChild;
    while (child) {
      if (child.classList && child.classList.contains('msg-activity')) {
        var members = [];
        var cur = child;
        while (cur && cur.classList && cur.classList.contains('msg-activity')) {
          members.push(cur);
          cur = cur.nextSibling;
        }
        var key = 'acts:' + members[0].getAttribute('data-msg-id');
        var last = members[members.length - 1].dmuxText ? members[members.length - 1].dmuxText.textContent : '';
        var running = members.some(function (m) {
          var txt = m.dmuxText ? m.dmuxText.textContent : '';
          return txt.indexOf('\u2713') < 0 && txt.indexOf('\u2717') < 0 && /^\u25B8/.test(txt);
        });
        var parts = [];
        parts.push(running ? el('span', 'spinner') : el('span', 'chat-aux-icon', '\u2699'));
        if (!running) { parts[0].setAttribute('aria-hidden', 'true'); }
        parts.push(el('span', 'chat-aux-text',
          members.length + (members.length === 1 ? ' action' : ' actions') + ' \u00b7 ' + last.replace(/^\u25B8\s*/, '')));
        var detail = el('div', 'chat-aux-detail-marker');
        var row = auxRow(key, 'chat-aux-acts', parts, detail);
        // The members stay in place; the row only shows or hides them.
        detail.hidden = true;
        row.removeChild(detail);
        var open = !!auxExpanded[key];
        members.forEach(function (m) { m.hidden = !open; m.classList.add('msg-activity-grouped'); });
        var head = row.querySelector('.chat-aux-head');
        head.addEventListener('click', function () {
          members.forEach(function (m) { m.hidden = !auxExpanded[key]; });
        });
        t.insertBefore(row, members[0]);
        child = cur;
      } else {
        child = child.nextSibling;
      }
    }
  }

  // Index of the chat <li> after which the graph rows go: the last message of
  // the exchange whose user prompt started this graph, else the end.
  function graphAnchor(graph) {
    var t = ui.transcript;
    var prompt = String(graph.user_prompt || '').trim();
    var users = t.querySelectorAll(':scope > li.msg-user');
    var start = null;
    for (var i = users.length - 1; i >= 0 && prompt; i--) {
      if ((users[i].dmuxText ? users[i].dmuxText.textContent : '').trim() === prompt) { start = users[i]; break; }
    }
    return start ? exchangeEnd(start) : null;
  }

  // The last chat message of the exchange that starts at user message `start`.
  function exchangeEnd(start) {
    var anchor = start;
    var next = start.nextSibling;
    while (next && !(next.classList && next.classList.contains('msg-user'))) {
      if (next.classList && next.classList.contains('msg')) { anchor = next; }
      next = next.nextSibling;
    }
    return anchor;
  }

  function insertAfter(node, anchor) {
    var t = ui.transcript;
    if (anchor && anchor.parentNode === t) { t.insertBefore(node, anchor.nextSibling); }
    else { t.appendChild(node); }
  }

  function syncGateButtons() {
    if (ui.gateContinue) { ui.gateContinue.disabled = gateInFlight || viewOnly; }
    if (ui.gateCancel) { ui.gateCancel.disabled = gateInFlight || viewOnly; }
  }

  function renderGateBanner() {
    if (!ui.gateBanner) { return; }
    var snap = lastSnap || {};
    var graph = snap.graph || null;
    var isWaitingGate = !!(graph && graph.phase === 'waiting_gate' && graph.waiting_gate_node);
    if (!isWaitingGate) {
      ui.gateBanner.hidden = true;
      if (ui.gateText) { while (ui.gateText.firstChild) { ui.gateText.removeChild(ui.gateText.firstChild); } }
      return;
    }
    var nodeId = String(graph.waiting_gate_node);
    var nodeRole = '';
    if (Array.isArray(graph.nodes)) {
      for (var i = 0; i < graph.nodes.length; i++) {
        if (graph.nodes[i] && String(graph.nodes[i].id) === nodeId) {
          if (graph.nodes[i].role) { nodeRole = String(graph.nodes[i].role); }
          break;
        }
      }
    }
    if (ui.gateText) {
      while (ui.gateText.firstChild) { ui.gateText.removeChild(ui.gateText.firstChild); }
      ui.gateText.appendChild(document.createTextNode('Waiting for approval: '));
      var codeEl = el('code', '', nodeId);
      ui.gateText.appendChild(codeEl);
      if (nodeRole) {
        ui.gateText.appendChild(document.createTextNode(' (' + nodeRole + ')'));
      }
      ui.gateText.appendChild(document.createTextNode(' is a sensitive step and needs confirmation.'));
    }
    syncGateButtons();
    ui.gateBanner.hidden = false;
  }

  // FR-4012: size the question list from the transcript's visible height so the
  // card header stays inside the chat panel. The CSS max-height is the fallback.
  // Padding and the card's margin sit below the card once it is scrolled to the
  // end, so they come out of the list height along with a 12px gap.
  function fitInterviewQuestionList() {
    var t = ui.transcript;
    if (!t) { return; }
    var card = t.querySelector(':scope > li.chat-aux-interview');
    if (!card) { return; }
    var list = card.querySelector('.chat-aux-interview-questions');
    if (!list) { return; }
    var chrome = card.offsetHeight - list.offsetHeight;
    var tStyle = window.getComputedStyle(t);
    var cStyle = window.getComputedStyle(card);
    var below = (parseFloat(tStyle.paddingBottom) || 0) + (parseFloat(cStyle.marginBottom) || 0);
    var avail = t.clientHeight - chrome - below - 12;
    list.style.maxHeight = Math.max(96, avail) + 'px';
  }

  window.addEventListener('resize', fitInterviewQuestionList);

  function renderChatAux() {
    if (!ui.transcript) { return; }
    // Captured before aux rows are removed. Rebuilding the list fires scroll
    // events that would otherwise clear this and skip the follow-up scroll.
    var follow = stickToBottom;
    suppressStick = true;
    var t = ui.transcript;
    var active = document.activeElement;
    var focusKey = active && active.closest && t.contains(active) && active.getAttribute('data-aux-key');
    interviewCache.focused = !!(active && active.classList && active.classList.contains('chat-aux-interview-answer'));
    Array.prototype.slice.call(t.querySelectorAll(':scope > li.chat-aux')).forEach(function (n) { t.removeChild(n); });
    Array.prototype.slice.call(t.querySelectorAll(':scope > li.msg-activity-grouped')).forEach(function (n) {
      n.hidden = false;
      n.classList.remove('msg-activity-grouped');
    });
    groupActivities();
    var snap = lastSnap || {};
    var graph = snap.graph || null;
    if (graph) {
      // FR-1223: one row per exchange that had a run, from the turn bands.
      var placed = false;
      (Array.isArray(graph.turns) ? graph.turns : []).forEach(function (band) {
        if (!band || !band.message_id) { return; }
        var user = null;
        t.querySelectorAll(':scope > li.msg-user').forEach(function (li) {
          if (li.getAttribute('data-msg-id') === String(band.message_id)) { user = li; }
        });
        if (!user) { return; }
        var end = exchangeEnd(user);
        if (band.run_id === graph.id) {
          placed = true;
          var apprHere = approvalRow(graph) || specReviewRow(graph);
          if (apprHere) { insertAfter(apprHere, end); }
          var cur = graphRunRow(graph);
          if (cur) { cur.setAttribute('data-run-id', String(graph.id)); insertAfter(cur, end); }
        } else {
          var row = bandRunRow(band);
          if (row) { insertAfter(row, end); }
        }
      });
      if (!placed) {
        var anchor = graphAnchor(graph);
        var runRow = graphRunRow(graph);
        var appr = approvalRow(graph) || specReviewRow(graph);
        if (appr) { insertAfter(appr, anchor); }
        if (runRow) { runRow.setAttribute('data-run-id', String(graph.id)); insertAfter(runRow, anchor); }
      }
    }
    var graphLive = graph && graph.phase !== 'completed' && graph.phase !== 'failed';
    if (graphLive && t.querySelector(':scope > li.chat-aux-run.chat-aux-live')) {
      var busy = t.querySelector(':scope > li.msg-working');
      if (busy) { busy.parentNode.removeChild(busy); }
    }
    if (!graphLive) {
      (snap.agents || []).forEach(function (a) {
        var row = agentRunRow(a);
        if (row) {
          var working = t.querySelector(':scope > li.msg-working');
          if (working) { working.parentNode.removeChild(working); }
          t.appendChild(row);
        }
      });
    }
    // SPEC-web-grill-card-palette-board FR-4010: always render the Grill
    // interview card at the end of the transcript, directly above the composer.
    var ivRow = graph ? interviewRow(graph) : null;
    if (ivRow) {
      t.appendChild(ivRow);
      fitInterviewQuestionList();
      var ivRec = interviewCache.runId === graph.id ? interviewCache.record : null;
      var ivNext = interviewNextEnum();
      var ivSt = interviewState(ivRec);
      if (ivRec && (ivSt === ivNext.ANSWERS || ivSt === ivNext.CONFIRM)) {
        var roundKey = ivRec.interview_id + ':' + ivRec.round + ':' + ivSt;
        if (interviewCache.lastSeenRound !== roundKey) {
          interviewCache.lastSeenRound = roundKey;
        }
      }
      // The card is removed and recreated on every snapshot and interview
      // fetch. Follow the latest messages after that rebuild too. A reader
      // who scrolled up (follow === false) stays put.
      if (follow) {
        stickToBottom = true;
        scrollTranscriptToEnd();
      }
    }
    suppressStick = false;
    syncComposerPlaceholder();
    appendSpecChangeNotes();
    if (focusKey) {
      var again = t.querySelector('button[data-aux-key="' + String(focusKey).replace(/["\\]/g, '\\$&') + '"]');
      if (again) { again.focus(); }
    }
  }

  // ---- ChatGPT-style layout (SPEC-dashboard-fullwidth FR-1205..FR-1208) ----

  // The chat panel fills the viewport below the sticky header; the header
  // wraps on narrow windows, so its height is measured, not assumed.
  function trackHeaderHeight() {
    var header = document.querySelector('header.top');
    if (!header) { return; }
    var sync = function () {
      var next = header.offsetHeight + 'px';
      if (document.documentElement.style.getPropertyValue('--top-h') === next) { return; }
      // Measuring the real header shrinks the transcript. Keep a reader who
      // was at the bottom there, and refit the grill card to the new height.
      var follow = stickToBottom;
      suppressStick = true;
      document.documentElement.style.setProperty('--top-h', next);
      fitInterviewQuestionList();
      if (follow) {
        stickToBottom = true;
        scrollTranscriptToEnd();
      }
      suppressStick = false;
    };
    sync();
    if (typeof window.ResizeObserver === 'function') {
      new window.ResizeObserver(sync).observe(header);
    } else {
      window.addEventListener('resize', sync);
    }
  }

  // The composer grows with its text up to the CSS max-height, then scrolls.
  function autoGrowInput() {
    var input = ui.input;
    if (!input) { return; }
    input.style.height = 'auto';
    input.style.height = input.scrollHeight + 'px';
  }

  function scrollTranscriptToEnd() {
    if (ui.transcript) { ui.transcript.scrollTop = ui.transcript.scrollHeight; }
  }

  function hubAgent(id) {
    for (var i = 0; i < hubAgents.length; i++) {
      if (hubAgents[i] && hubAgents[i].id === id) { return hubAgents[i]; }
    }
    return null;
  }

  function runStatusLabel(agent, hub) {
    var run = (hub && hub.run) || (agent && agent.run);
    if (!run) {
      if (agent && agent.busy) { return 'busy'; }
      return '';
    }
    if (run.state === 'running') {
      var ms = typeof run.started_at_ms === 'number'
        ? Math.max(0, serverNow() - run.started_at_ms)
        : 0;
      return fmtElapsed(ms) || 'running';
    }
    if (run.state === 'awaiting_approval') {
      return 'waiting for approval';
    }
    if (run.state === 'done') {
      var dur = typeof run.duration_ms === 'number' ? fmtElapsed(run.duration_ms) : '';
      return dur ? ('✓ ' + dur) : '✓';
    }
    if (run.state === 'failed') {
      return '✗ failed';
    }
    if (run.state === 'cancelled') { return 'cancelled'; }
    return run.state || '';
  }

  function hubRunningAgent() {
    for (var i = 0; i < hubAgents.length; i++) {
      var a = hubAgents[i];
      if (a && (a.busy || (a.run && a.run.state === 'running'))) { return a; }
    }
    return null;
  }

  // Fast model variants are blocked by policy (model_policy.rs); the server
  // already drops them, and the menu drops anything that still says "fast".
  function isFastName(value) {
    return /fast/i.test(String(value || ''));
  }

  function menuModels(agent) {
    return (agent.models || []).filter(function (m) {
      return !isFastName(m.id) && !isFastName(m.label);
    });
  }

  function menuEfforts(model) {
    return (model.efforts || []).filter(function (eff) { return !isFastName(eff); });
  }

  var EFFORT_LABELS = {
    none: 'None', minimal: 'Minimal', low: 'Low', medium: 'Medium',
    high: 'High', xhigh: 'Extra High', max: 'Max',
  };

  function effortLabel(effort) {
    var key = String(effort || '');
    if (EFFORT_LABELS[key]) { return EFFORT_LABELS[key]; }
    return key ? key.charAt(0).toUpperCase() + key.slice(1) : '';
  }

  function modelLabel(agent, id) {
    var found = null;
    (agent.models || []).forEach(function (m) { if (m.id === id) { found = m; } });
    return found ? (found.label || found.id) : id;
  }

  // The effort a model would run with: the chosen one for the selected
  // model, else the runner's default for that model.
  function modelEffort(agent, model) {
    var efforts = menuEfforts(model);
    if (!efforts.length) { return ''; }
    if (agent.model === model.id && agent.effort && efforts.indexOf(agent.effort) >= 0) {
      return agent.effort;
    }
    return model.default_effort && efforts.indexOf(model.default_effort) >= 0 ? model.default_effort : '';
  }

  // Missing or disallowed agents stay in the menu, disabled, with the
  // snapshot reason in the tooltip (FR-2363).
  function agentUnavailableReason(agent) {
    if (!agent) { return ''; }
    if (agent.available === false) {
      return String(agent.unavailable_reason || 'not available');
    }
    if (agent.allowed === false) {
      return 'not allowed by runner policy';
    }
    return '';
  }

  function modelUnavailableReason(model) {
    if (!model) { return ''; }
    if (model.available === false) {
      return String(model.unavailable_reason || 'not available');
    }
    return '';
  }

  function updateAgentPickerLabel() {
    if (!ui.agentPicker) { return; }
    var agent = selectedAgent();
    var running = false;
    if (agent) {
      running = !!(agent.busy || (agent.run && agent.run.state === 'running'));
    } else {
      var hubRun = hubRunningAgent();
      if (hubRun) {
        agent = hubRun;
        running = true;
      }
    }
    ui.agentPicker.classList.toggle('session-agent-picker-running', running);
    var span = ui.agentPicker.querySelector('.session-agent-picker-label');
    if (!span) {
      span = el('span', 'session-agent-picker-label');
      ui.agentPicker.appendChild(span);
    }
    if (!agent) {
      span.textContent = 'Agent';
      ui.agentPicker.title = 'Agent';
      return;
    }
    var label = agent.label || agent.id;
    var model = agent.model ? (' · ' + agent.model) : '';
    // Inner span so the ::before/::after flex children do not swallow the ellipsis.
    span.textContent = label + model;
    ui.agentPicker.title = label + model;
    var color = agentColor(agent.id);
    if (color) {
      ui.agentPicker.style.setProperty('--agent-picker-dot', color);
    }
  }

  function detachAgentPopoverKey() {
    if (agentPopoverKeyHandler) {
      document.removeEventListener('keydown', agentPopoverKeyHandler, true);
      agentPopoverKeyHandler = null;
    }
  }

  function closeAgentPopover(refocusChip) {
    detachAgentPopoverKey();
    if (agentPopover && agentPopover.parentNode) {
      agentPopover.parentNode.removeChild(agentPopover);
    }
    agentPopover = null;
    if (ui.agentPicker) {
      ui.agentPicker.setAttribute('aria-expanded', 'false');
      if (refocusChip) { ui.agentPicker.focus(); }
    }
  }

  function menuMatches(query, values) {
    if (!query) { return true; }
    for (var i = 0; i < values.length; i++) {
      if (String(values[i] || '').toLowerCase().indexOf(query) >= 0) { return true; }
    }
    return false;
  }

  // Selecting a model (or an effort) of another agent first selects that agent;
  // each step is one existing /api/command call. A refused step stops the chain.
  // `reselect` re-sends select_model for the current model: the server then
  // resets the effort to that model's default ("Default model").
  function menuSelectModel(a, modelId, effort, reselect) {
    var chain = Promise.resolve(true);
    if (session && a.id !== session.selected_agent) {
      chain = command({ command: 'select_agent', agent: a.id });
    }
    if (reselect || a.model !== modelId) {
      chain = chain.then(function (ok) {
        return ok ? command({ command: 'select_model', agent: a.id, model: modelId }) : null;
      });
    }
    if (effort) {
      chain = chain.then(function (ok) {
        return ok ? command({ command: 'set_effort', agent: a.id, effort: effort }) : null;
      });
    }
    return chain;
  }

  function menuItem(tag, className, key, activate) {
    var node = el(tag, className);
    if (tag === 'button') { node.type = 'button'; }
    node.setAttribute('data-nav-key', key);
    node.setAttribute('role', 'option');
    node.id = 'session-menu-' + key.replace(/[^A-Za-z0-9_-]/g, '_');
    node.dmuxActivate = activate;
    node.addEventListener('click', function (e) {
      e.preventDefault();
      if (node.disabled) { return; }
      agentMenu.active = key;
      activate();
    });
    return node;
  }

  function buildModelRow(a, m, query, models) {
    var efforts = menuEfforts(m);
    var key = 'model:' + a.id + ':' + m.id;
    var selected = a.id === session.selected_agent && a.model === m.id;
    var row = el('div', 'session-model-line');
    var btn = menuItem('button', 'session-menu-row session-model-row' + (selected ? ' on' : ''), key, function () {
      menuSelectModel(a, m.id, '').then(function (ok) { if (ok) { closeAgentPopover(true); } });
    });
    btn.setAttribute('aria-selected', selected ? 'true' : 'false');
    btn.appendChild(el('span', 'session-menu-check', selected ? '✓' : ''));
    btn.appendChild(el('span', 'session-model-name', m.label || m.id));
    var current = modelEffort(a, m);
    if (current) { btn.appendChild(el('span', 'session-model-effort', effortLabel(current))); }
    var blocked = agentUnavailableReason(a) || modelUnavailableReason(m);
    if (blocked) { btn.disabled = true; btn.title = blocked; }
    row.appendChild(btn);
    if (efforts.length) {
      var open = !!agentMenu.expanded[key];
      var more = el('button', 'session-model-more' + (open ? ' open' : ''), '›');
      more.type = 'button';
      more.tabIndex = -1;
      more.setAttribute('aria-label', 'Effort for ' + (m.label || m.id));
      more.setAttribute('aria-expanded', open ? 'true' : 'false');
      if (blocked) { more.disabled = true; more.title = blocked; }
      more.addEventListener('click', function (e) {
        e.preventDefault();
        agentMenu.expanded[key] = !agentMenu.expanded[key];
        agentMenu.active = key;
        syncAgentPopover();
      });
      row.appendChild(more);
    }
    models.appendChild(row);
    if (efforts.length && agentMenu.expanded[key]) {
      var sub = el('div', 'session-model-sub');
      sub.appendChild(el('p', 'session-model-sub-title', 'Effort'));
      efforts.forEach(function (eff) {
        var on = selected && current === eff;
        var eb = menuItem('button', 'session-menu-row session-effort-row' + (on ? ' on' : ''),
          'effort:' + a.id + ':' + m.id + ':' + eff, function () {
            menuSelectModel(a, m.id, eff).then(function (ok) { if (ok) { closeAgentPopover(true); } });
          });
        eb.setAttribute('aria-selected', on ? 'true' : 'false');
        eb.appendChild(el('span', 'session-menu-check', on ? '✓' : ''));
        eb.appendChild(el('span', 'session-model-name', effortLabel(eff)));
        if (blocked) { eb.disabled = true; eb.title = blocked; }
        sub.appendChild(eb);
      });
      models.appendChild(sub);
    }
  }

  function buildAgentPopoverList() {
    var list = el('div', 'session-agent-list');
    list.setAttribute('role', 'listbox');
    list.setAttribute('aria-label', 'Agents and models');
    if (!session) { return list; }
    var query = (agentMenu.query || '').trim().toLowerCase();
    var shown = 0;
    session.agents.forEach(function (a) {
      var hub = hubAgent(a.id);
      var isSelected = a.id === session.selected_agent;
      var allModels = menuModels(a);
      var agentHit = menuMatches(query, [a.label, a.id]);
      var models = allModels.filter(function (m) {
        return agentHit || menuMatches(query, [m.label, m.id]);
      });
      var showModels = isSelected ? (agentHit || models.length > 0) : (!!query && models.length > 0);
      if (!agentHit && !showModels) { return; }
      shown += 1;
      var group = el('div', 'session-agent-item');
      group.setAttribute('role', 'group');
      group.setAttribute('aria-label', a.label || a.id);
      var unavailable = agentUnavailableReason(a);
      var row = menuItem('button', 'session-menu-row session-agent-row', 'agent:' + a.id, function () {
        if (agentUnavailableReason(a)) { return; }
        command({ command: 'select_agent', agent: a.id }).then(function (ok) {
          if (ok && !a.models.length && !a.models_loading) {
            command({ command: 'load_models', agent: a.id });
          }
        });
      });
      if (isSelected) { row.classList.add('session-agent-row-active'); }
      row.setAttribute('aria-selected', isSelected ? 'true' : 'false');
      if (unavailable) { row.disabled = true; row.title = unavailable; }
      var dot = el('span', 'session-agent-dot');
      var color = (hub && hub.color) || agentColor(a.id);
      if (color) { dot.style.backgroundColor = color; }
      row.appendChild(dot);
      var main = el('span', 'session-agent-main');
      main.appendChild(el('span', 'session-agent-name', a.label || a.id));
      var meta = el('span', 'session-agent-meta', (a.model ? modelLabel(a, a.model) : 'default model') +
        (runStatusLabel(a, hub) ? (' · ' + runStatusLabel(a, hub)) : ''));
      main.appendChild(meta);
      row.appendChild(main);
      group.appendChild(row);

      if (showModels || (isSelected && !query)) {
        var box = el('div', 'session-agent-models');
        if (allModels.length) {
          if (a.default_model && menuMatches(query, ['default model', 'auto'].concat(agentHit ? [a.label, a.id] : []))) {
            var isDefault = a.model === a.default_model;
            var def = menuItem('button', 'session-menu-row session-model-row session-model-default', 'default:' + a.id, function () {
              menuSelectModel(a, a.default_model, '', true).then(function (ok) { if (ok) { closeAgentPopover(true); } });
            });
            def.setAttribute('aria-selected', 'false');
            def.appendChild(el('span', 'session-menu-check', ''));
            def.appendChild(el('span', 'session-model-name', 'Default model'));
            def.appendChild(el('span', 'session-model-effort', modelLabel(a, a.default_model) + (isDefault ? ' · current' : '')));
            if (unavailable) { def.disabled = true; def.title = unavailable; }
            box.appendChild(def);
          }
          models.forEach(function (m) { buildModelRow(a, m, query, box); });
        } else if (isSelected) {
          var load = menuItem('button', 'session-menu-row session-model-load', 'load:' + a.id, function () {
            command({ command: 'load_models', agent: a.id });
          });
          load.appendChild(el('span', 'session-menu-check', ''));
          load.appendChild(el('span', 'session-model-name', a.models_loading ? 'Loading models…' : 'Load models'));
          load.disabled = !!a.models_loading || !!unavailable;
          if (unavailable) { load.title = unavailable; }
          box.appendChild(load);
        }
        if (box.childNodes.length) { group.appendChild(box); }
      }
      list.appendChild(group);
    });
    if (!shown) { list.appendChild(el('p', 'session-menu-empty', 'No matching agents or models')); }
    return list;
  }

  function menuNavItems(panel) {
    return Array.prototype.slice.call(panel.querySelectorAll('[data-nav-key]')).filter(function (n) {
      return !n.disabled;
    });
  }

  function menuDefaultActive(panel) {
    var items = menuNavItems(panel);
    if (!items.length) { return ''; }
    if (!agentMenu.query) {
      var on = panel.querySelector('.session-model-row.on[data-nav-key]') ||
        panel.querySelector('.session-agent-row-active[data-nav-key]');
      if (on && !on.disabled) { return on.getAttribute('data-nav-key'); }
    } else {
      // While searching, Enter should pick the first matching model.
      for (var i = 0; i < items.length; i++) {
        if (items[i].classList.contains('session-model-row') &&
            !items[i].classList.contains('session-model-default')) {
          return items[i].getAttribute('data-nav-key');
        }
      }
    }
    return items[0].getAttribute('data-nav-key');
  }

  function paintMenuActive(panel, scroll) {
    var items = menuNavItems(panel);
    var keys = items.map(function (n) { return n.getAttribute('data-nav-key'); });
    if (keys.indexOf(agentMenu.active) < 0) { agentMenu.active = menuDefaultActive(panel); }
    var search = panel.querySelector('.session-agent-search');
    items.forEach(function (n) {
      var on = n.getAttribute('data-nav-key') === agentMenu.active;
      n.classList.toggle('session-menu-active', on);
      n.tabIndex = on ? 0 : -1;
      if (on && search) { search.setAttribute('aria-activedescendant', n.id); }
    });
    var active = menuItemByKey(panel, agentMenu.active);
    if (scroll && active && active.scrollIntoView) { active.scrollIntoView({ block: 'nearest' }); }
  }

  function menuItemByKey(panel, key) {
    var items = menuNavItems(panel);
    for (var i = 0; i < items.length; i++) {
      if (items[i].getAttribute('data-nav-key') === key) { return items[i]; }
    }
    return null;
  }

  function menuMove(panel, delta) {
    var items = menuNavItems(panel);
    if (!items.length) { return; }
    var keys = items.map(function (n) { return n.getAttribute('data-nav-key'); });
    var i = keys.indexOf(agentMenu.active);
    i = i < 0 ? 0 : (i + delta + keys.length) % keys.length;
    agentMenu.active = keys[i];
    paintMenuActive(panel, true);
    var focused = document.activeElement;
    if (focused && focused.hasAttribute && focused.hasAttribute('data-nav-key')) { items[i].focus(); }
  }

  function menuToggleEffort(panel, open) {
    var key = agentMenu.active || '';
    if (key.indexOf('effort:') === 0 && !open) {
      var parts = key.split(':');
      key = 'model:' + parts[1] + ':' + parts.slice(2, parts.length - 1).join(':');
    }
    if (key.indexOf('model:') !== 0) { return false; }
    var item = menuItemByKey(panel, key);
    if (!item || !item.parentNode.querySelector('.session-model-more')) { return false; }
    agentMenu.expanded[key] = open;
    agentMenu.active = key;
    syncAgentPopover();
    return true;
  }

  function menuKeydown(e) {
    if (!agentPopover) { return; }
    var panel = agentPopover.querySelector('.session-agent-popover');
    if (!panel) { return; }
    var inSearch = e.target && e.target.classList && e.target.classList.contains('session-agent-search');
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      menuMove(panel, e.key === 'ArrowDown' ? 1 : -1);
    } else if (e.key === 'ArrowRight' && (!inSearch || e.target.selectionStart === e.target.value.length)) {
      if (menuToggleEffort(panel, true)) { e.preventDefault(); }
    } else if (e.key === 'ArrowLeft' && (!inSearch || e.target.selectionStart === 0)) {
      if (menuToggleEffort(panel, false)) { e.preventDefault(); }
    } else if (e.key === 'Enter') {
      var item = menuItemByKey(panel, agentMenu.active);
      if (item && item.dmuxActivate) {
        e.preventDefault();
        item.dmuxActivate();
      }
    }
  }

  // Rebuilds the list in place on every snapshot. The search box is kept, so
  // the typed query survives; focus stays on the search box or on the same
  // row (by data-nav-key), and falls back to the search box when that row is
  // gone, never to the panel itself.
  function syncAgentPopover() {
    if (!agentPopover || !session) { return; }
    var panel = agentPopover.querySelector('.session-agent-popover');
    if (!panel) { return; }
    var focused = document.activeElement;
    var hadFocus = !!(focused && panel.contains(focused));
    var focusKey = hadFocus && focused.getAttribute ? focused.getAttribute('data-nav-key') : null;
    var list = buildAgentPopoverList();
    var old = panel.querySelector('.session-agent-list');
    if (old) {
      panel.replaceChild(list, old);
    } else {
      panel.appendChild(list);
    }
    if (focusKey) { agentMenu.active = focusKey; }
    paintMenuActive(panel);
    if (!hadFocus) { return; }
    var search = panel.querySelector('.session-agent-search');
    var again = focusKey ? menuItemByKey(panel, focusKey) : null;
    if (again) {
      again.focus();
    } else if (search && document.activeElement !== search) {
      search.focus();
    }
  }

  function openAgentPopover() {
    if (!session || viewOnly) { return; }
    closeAgentPopover(false);
    agentMenu = { query: '', active: '', expanded: {} };
    var overlay = el('div', 'session-agent-overlay');
    var panel = el('div', 'session-agent-popover');
    panel.setAttribute('role', 'dialog');
    panel.setAttribute('aria-label', 'Choose agent and model');
    panel.tabIndex = -1;
    panel.appendChild(el('p', 'session-agent-popover-title', 'Agent for next message'));
    var search = el('input', 'session-agent-search');
    search.type = 'search';
    search.placeholder = 'Search models';
    search.setAttribute('aria-label', 'Search agents and models');
    search.setAttribute('role', 'combobox');
    search.setAttribute('aria-expanded', 'true');
    search.autocomplete = 'off';
    search.spellcheck = false;
    search.addEventListener('input', function () {
      agentMenu.query = search.value;
      agentMenu.active = '';
      syncAgentPopover();
    });
    panel.appendChild(search);
    panel.appendChild(buildAgentPopoverList());
    panel.addEventListener('keydown', menuKeydown);

    overlay.addEventListener('click', function (e) {
      if (e.target === overlay) { closeAgentPopover(false); }
    });
    overlay.appendChild(panel);
    document.body.appendChild(overlay);
    agentPopover = overlay;
    ui.agentPicker.setAttribute('aria-expanded', 'true');
    paintMenuActive(panel, true);
    search.focus();
    agentPopoverKeyHandler = function (e) {
      if (e.key !== 'Escape' || !agentPopover) { return; }
      e.preventDefault();
      e.stopPropagation();
      closeAgentPopover(true);
    };
    document.addEventListener('keydown', agentPopoverKeyHandler, true);
  }

  // FR-1207: fenced ``` blocks become <pre><code>, `inline` spans become
  // <code>; everything is a text node (no HTML parsing), so agent output can
  // not inject markup. An unclosed fence (still streaming) renders as code.
  function renderMessagePlain(target, content, linkifyMd) {
    if (target.dmuxContent === content && !target.dmuxHtmlKey) { return; }
    target.dmuxContent = content;
    target.dmuxHtmlKey = '';
    target.classList.remove('md-body', 'msg-md');
    target.textContent = '';
    var text = String(content || '');
    var fence = /```([^\n`]*)\n?([\s\S]*?)(?:```|$)/g;
    var last = 0;
    var match;
    while ((match = fence.exec(text)) !== null) {
      // The line breaks around a fence belong to the block, not the prose.
      if (match.index > last) { appendInline(target, text.slice(last, match.index).replace(/\n+$/, '')); }
      var pre = el('pre', 'msg-code');
      var lang = match[1].trim();
      if (lang) { pre.setAttribute('data-lang', lang); }
      pre.appendChild(el('code', null, match[2].replace(/\n$/, '')));
      target.appendChild(pre);
      last = fence.lastIndex;
      if (match[0].length === 0) { fence.lastIndex++; }
      if (text.charAt(last) === '\n') { last++; }
    }
    if (last < text.length) { appendInline(target, text.slice(last).replace(/^\n+/, '')); }
    if (linkifyMd && typeof window.dmuxaiLinkifyMdPaths === 'function') {
      window.dmuxaiLinkifyMdPaths(target);
    }
  }

  function renderMessageText(target, message) {
    var content = String(message.content || '');
    var htmlKey = message.content_html || '';
    if (message.role === 'agent' && htmlKey) {
      if (target.dmuxContent === content && target.dmuxHtmlKey === htmlKey) { return; }
      target.dmuxContent = content;
      target.dmuxHtmlKey = htmlKey;
      target.classList.add('md-body', 'msg-md');
      target.innerHTML = htmlKey;
      if (typeof window.dmuxaiLinkifyMdPaths === 'function') {
        window.dmuxaiLinkifyMdPaths(target);
      }
      return;
    }
    if (message.role === 'user') {
      if (target.dmuxContent === content && !target.dmuxHtmlKey) { return; }
      target.dmuxContent = content;
      target.dmuxHtmlKey = '';
      target.classList.remove('md-body', 'msg-md');
      target.textContent = '';
      target.appendChild(document.createTextNode(content));
      return;
    }
    renderMessagePlain(target, content, message.role === 'agent');
  }

  function appendInline(target, text) {
    var parts = text.split(/`([^`\n]+)`/);
    for (var i = 0; i < parts.length; i++) {
      if (!parts[i]) { continue; }
      if (i % 2 === 1) {
        target.appendChild(el('code', 'msg-inline-code', parts[i]));
      } else {
        target.appendChild(document.createTextNode(parts[i]));
      }
    }
  }

  function picker(label, parity, onChange) {
    var wrap = el('label', 'session-picker');
    var select = el('select', 'session-select');
    select.setAttribute('data-parity', parity);
    select.setAttribute('aria-label', label);
    select.addEventListener('change', onChange);
    wrap.appendChild(select);
    return select;
  }

  function setOptions(select, options, value) {
    var key = JSON.stringify(options) + '|' + value;
    if (select.getAttribute('data-key') === key) { return; }
    select.setAttribute('data-key', key);
    select.textContent = '';
    options.forEach(function (opt) {
      var o = el('option', null, opt.label);
      o.value = opt.value;
      if (opt.disabled) { o.disabled = true; }
      select.appendChild(o);
    });
    select.value = value;
  }

  function userMessageIds() {
    var ids = {};
    ((session && session.transcript) || []).forEach(function (m) {
      if (m.role === 'user') { ids[m.id] = true; }
    });
    return ids;
  }

  function onPromptKey(e) {
    if (e.isComposing || e.keyCode === 229) { return; }
    if (e.key === 'Enter' && !e.shiftKey) {
      e.preventDefault();
      submitPrompt();
    } else if (e.key === 'Escape') {
      closePalette();
    }
  }

  function submitPrompt() {
    if (specChangeMode) {
      submitSpecChangeRequest();
      return;
    }
    if (promptInFlight || viewOnly) { return; }
    var text = ui.input.value;
    if (!text.trim()) { return; }
    var uploading = pendingAttachments.some(function (item) { return item.status === 'uploading'; });
    if (uploading) {
      notify('Images are still uploading\u2026', true);
      return;
    }
    var readyNames = pendingAttachments
      .filter(function (item) { return item.status === 'ready' && item.name; })
      .map(function (item) { return item.name; });
    var isSlashCommand = (text.indexOf('/') === 0) && (text.indexOf('//') !== 0);
    // SPEC-web-grill-card-palette-board FR-4011: plain text in the composer
    // answers an open grill round waiting for answers; other open interview
    // states keep the text and point the user to the card.
    if (!isSlashCommand) {
      var ivRecord = answerableInterview();
      if (ivRecord) {
        ui.send.disabled = true;
        promptInFlight = true;
        notify('');
        interviewAction(ivRecord, 'answer', { text: text.trim() }).then(function (ok) {
          promptInFlight = false;
          ui.send.disabled = viewOnly;
          if (ok) {
            ui.input.value = '';
            autoGrowInput();
            stickToBottom = true;
            scrollTranscriptToEnd();
          }
          ui.input.focus();
        });
        return;
      }
      var ivGraph = activeInterviewGraph();
      if (ivGraph) {
        var openRec = interviewCache.runId === ivGraph.id ? interviewCache.record : null;
        var openState = interviewState(openRec);
        var ivNext = interviewNextEnum();
        if (openRec && openState !== ivNext.ANSWERS && openState !== ivNext.DONE && openState !== ivNext.CANCELLED) {
          var ivMsg = openState === ivNext.CONFIRM
            ? 'A grill interview is open: use the Grill interview card above the composer (confirm or cancel it there).'
            : 'A grill interview is open: wait for the next round or use the Grill interview card above the composer.';
          notify(ivMsg, true);
          scrollInterviewCardIntoView();
          return;
        }
      }
    }
    var echoItems = pendingAttachments.filter(function (item) { return item.status === 'ready'; });
    ui.send.disabled = true;
    promptInFlight = true;
    var echo = null;
    if (!isSlashCommand) {
      echoSeq += 1;
      echo = {
        key: 'echo-' + echoSeq,
        text: text,
        images: echoItems.map(function (item) { return item.previewUrl; }),
        conversationId: session && session.conversation_id,
        baseline: userMessageIds(),
        promptId: null,
        messageId: null,
        items: echoItems,
        // Sent while a run is active: it reads after the working node.
        followup: !!(session && session.run_active)
      };
      pendingEchoes.push(echo);
      ui.input.value = '';
      autoGrowInput();
      pendingAttachments = [];
      renderAttachTray();
      renderPendingEchoes();
      scrollTranscriptToEnd();
    }
    sendPrompt(text, readyNames).then(function (result) {
      promptInFlight = false;
      ui.send.disabled = viewOnly;
      if (result) {
        if (isSlashCommand) {
          ui.input.value = '';
          autoGrowInput();
          revokeAttachmentUrls(pendingAttachments);
          pendingAttachments = [];
          renderAttachTray();
        } else if (echo && typeof result === 'object') {
          // Server outcome of this prompt: once a snapshot reaches promptId,
          // it either shows the prompt's own copy or the prompt went nowhere.
          if (typeof result.prompt_id === 'number') { echo.promptId = result.prompt_id; }
          if (typeof result.message_id === 'string') { echo.messageId = result.message_id; }
          if (reconcilePendingEchoes()) { renderPendingEchoes(); }
        }
        // UX-1203: your own message always brings the view to the latest turn.
        stickToBottom = true;
        scrollTranscriptToEnd();
      } else if (echo) {
        var index = pendingEchoes.indexOf(echo);
        if (index >= 0) { pendingEchoes.splice(index, 1); }
        renderPendingEchoes();
        if (!ui.input.value) {
          ui.input.value = text;
          autoGrowInput();
        }
        pendingAttachments = echo.items.concat(pendingAttachments);
        renderAttachTray();
      }
      ui.input.focus();
    });
  }

  // ---- render -----------------------------------------------------------

  function render(next) {
    if (!next) { return; }
    session = next;
    var agent = selectedAgent();
    var busy = !!(agent && agent.busy);

    ui.title.textContent = session.conversation_title
      ? session.conversation_title + ' · ' + session.conversation_id.slice(0, 8)
      : session.conversation_id.slice(0, 8);

    updateAgentPickerLabel();
    if (ui.agentPicker) { ui.agentPicker.disabled = viewOnly; }
    if (agentPopover) { syncAgentPopover(); }
    ui.cancel.hidden = !busy;
    if (ui.stop) {
      ui.stop.hidden = !(session && session.run_active && !viewOnly);
    }
    syncComposerPlaceholder();
    ui.details.classList.toggle('btn-on', !!session.details_expanded);
    [ui.status, ui.details, ui.share, ui.palette, ui.quit, ui.send].forEach(function (b) {
      if (b) { b.disabled = viewOnly; }
    });
    if (promptInFlight && ui.send) { ui.send.disabled = true; }
    if (ui.attachBtn) { ui.attachBtn.disabled = viewOnly; }
    if (ui.attachInput) { ui.attachInput.disabled = viewOnly; }
    if (ui.workflowToggle) {
      var wfOn = !!(session && session.workflow_enabled);
      ui.workflowToggle.textContent = wfOn ? 'Workflow: ON' : 'Workflow: OFF';
      ui.workflowToggle.setAttribute('aria-pressed', wfOn ? 'true' : 'false');
      ui.workflowToggle.classList.toggle('btn-on', wfOn);
      ui.workflowToggle.disabled = viewOnly;
    }
    if (ui.route) { ui.route.disabled = viewOnly; }
    ui.input.disabled = viewOnly;
    renderGateBanner();
    renderTaskHeader();
    renderTranscript();
    renderConversations();
  }

  function shortModel(id) {
    var text = String(id || '');
    if (!text) { return ''; }
    if (text.length <= 18) { return text; }
    return text.slice(0, 15) + '\u2026';
  }

  function agentDisplayLabel(id) {
    var key = String(id || '');
    var known = { codex: 'Codex', 'cursor-agent': 'Cursor', cursor: 'Cursor', agy: 'AGY' };
    return known[key.toLowerCase()] || key;
  }

  // FR-2331: spoken agents for the active task, with live-session marks.
  // Chips reuse the existing agent picker command; this adds no new route.
  function renderTaskHeader() {
    if (!ui.taskHeader) { return; }
    ui.taskHeader.textContent = '';
    var agents = (session && session.task && session.task.agents) || [];
    ui.taskHeader.hidden = agents.length === 0;
    if (!agents.length) { return; }
    ui.taskHeader.appendChild(el('span', 'session-task-label', 'Task'));
    agents.forEach(function (a) {
      var chip = el('button', 'session-task-chip');
      chip.type = 'button';
      if (a.live) {
        var dot = el('span', 'session-task-live');
        dot.setAttribute('role', 'img');
        dot.setAttribute('aria-label', 'live session');
        chip.appendChild(dot);
      }
      chip.appendChild(el('span', 'session-task-agent', a.label || a.agent));
      if (a.model_id) {
        chip.appendChild(el('span', 'session-task-model', shortModel(a.model_id)));
      }
      chip.title = (a.label || a.agent) + (a.model_id ? ' \u00b7 ' + a.model_id : '') +
        ' \u00b7 ' + (a.live ? 'live session' : 'no live session');
      if (a.agent === session.selected_agent) {
        chip.classList.add('session-task-chip-active');
      }
      chip.disabled = viewOnly;
      chip.addEventListener('click', function () {
        command({ command: 'select_agent', agent: a.agent });
      });
      ui.taskHeader.appendChild(chip);
    });
  }

  function releaseEcho(echo) {
    var trayUrls = {};
    (pendingAttachments || []).forEach(function (item) {
      if (item && item.previewUrl) { trayUrls[item.previewUrl] = true; }
    });
    (echo.images || []).forEach(function (url) {
      if (!trayUrls[url]) {
        try { URL.revokeObjectURL(url); } catch (err) { /* ignore */ }
      }
    });
  }

  // Drops echoes whose server copy arrived or whose prompt went nowhere.
  // Returns whether any echo was dropped.
  function reconcilePendingEchoes() {
    if (!pendingEchoes.length || !session) { return false; }
    var users = (session.transcript || []).filter(function (m) { return m.role === 'user'; });
    var seq = session.prompt_seq || 0;
    var claimed = {};
    var ownedPromptIds = {};
    var done = [];
    pendingEchoes.forEach(function (echo) {
      if (echo.promptId !== null) { ownedPromptIds[echo.promptId] = echo; }
    });
    // Pass 1: copies that name their prompt (message id or prompt id).
    pendingEchoes.forEach(function (echo) {
      if (session.conversation_id !== echo.conversationId) { done.push(echo); return; }
      for (var i = 0; i < users.length; i++) {
        var m = users[i];
        if (claimed[m.id]) { continue; }
        if ((echo.messageId && m.id === echo.messageId) ||
            (echo.promptId !== null && m.prompt_id === echo.promptId)) {
          claimed[m.id] = true; done.push(echo); return;
        }
      }
    });
    // Pass 2: a new user message with the same text (the step posted it).
    pendingEchoes.forEach(function (echo) {
      if (done.indexOf(echo) >= 0) { return; }
      var want = echo.text.trim();
      for (var i = 0; i < users.length; i++) {
        var m = users[i];
        if (claimed[m.id] || echo.baseline[m.id]) { continue; }
        var owner = (typeof m.prompt_id === 'number') ? ownedPromptIds[m.prompt_id] : null;
        if (owner && owner !== echo) { continue; }
        if ((m.content || '').trim() === want) { claimed[m.id] = true; done.push(echo); return; }
      }
      // The snapshot reflects this prompt's outcome and has no copy of it:
      // it was refused after the server accepted it.
      if (echo.promptId !== null && seq >= echo.promptId) { done.push(echo); }
    });
    if (!done.length) { return false; }
    pendingEchoes = pendingEchoes.filter(function (echo) {
      if (done.indexOf(echo) < 0) { return true; }
      releaseEcho(echo);
      return false;
    });
    return true;
  }

  function leaveEditMode(node) {
    if (!node) { return; }
    node.dmuxEditing = false;
    if (node.dmuxText) { node.dmuxText.hidden = false; }
    if (node.dmuxQueuedEditBox && node.dmuxQueuedEditBox.parentNode) {
      node.dmuxQueuedEditBox.parentNode.removeChild(node.dmuxQueuedEditBox);
    }
    node.dmuxQueuedEditBox = null;
    if (node.dmuxQueuedActions) { node.dmuxQueuedActions.hidden = false; }
  }

  function enterEditMode(node, m) {
    if (!node || node.dmuxEditing) { return; }
    node.dmuxEditing = true;
    if (node.dmuxText) { node.dmuxText.hidden = true; }
    if (node.dmuxQueuedActions) { node.dmuxQueuedActions.hidden = true; }
    if (!node.dmuxQueuedTextarea) {
      node.dmuxQueuedTextarea = el('textarea', 'msg-queued-edit');
    }
    node.dmuxQueuedTextarea.value =
      (node.dmuxContentText != null ? String(node.dmuxContentText) : ((m && m.content) ? String(m.content) : ''));
    if (!node.dmuxQueuedSaveBtn) {
      node.dmuxQueuedSaveBtn = button('Save', null, function () {
        var text = node.dmuxQueuedTextarea.value.trim();
        if (text) {
          command({ command: 'queue_edit', id: node.dmuxPromptId, text: text });
        }
        leaveEditMode(node);
      });
    }
    if (!node.dmuxQueuedCancelBtn) {
      node.dmuxQueuedCancelBtn = button('Cancel', null, function () {
        leaveEditMode(node);
      });
    }
    if (!node.dmuxQueuedEditBox) {
      var box = el('div', 'msg-queued-editbox');
      box.appendChild(node.dmuxQueuedTextarea);
      var btnRow = el('div', 'msg-queued-actions');
      btnRow.appendChild(node.dmuxQueuedSaveBtn);
      btnRow.appendChild(node.dmuxQueuedCancelBtn);
      box.appendChild(btnRow);
      node.dmuxQueuedEditBox = box;
    }
    node.dmuxQueuedEditBox.hidden = false;
    if (!node.dmuxQueuedEditBox.parentNode) { node.appendChild(node.dmuxQueuedEditBox); }
    try { node.dmuxQueuedTextarea.focus(); } catch (err) { /* ignore */ }
  }

  function renderPendingEchoes() {
    if (!ui.transcript) { return; }
    var existing = ui.transcript.querySelectorAll('li.msg-pending');
    Array.prototype.forEach.call(existing, function (n) {
      if (n.parentNode) { n.parentNode.removeChild(n); }
    });
    if (!pendingEchoes.length) { return; }
    var empty = ui.transcript.querySelector('.session-empty');
    if (empty && empty.parentNode) { empty.parentNode.removeChild(empty); }
    var hasFollowupEcho = pendingEchoes.some(function (echo) { return !!echo.followup; });
    pendingEchoes.forEach(function (echo) {
      var li = el('li', 'msg msg-user msg-pending');
      li.setAttribute('data-echo', echo.key);
      li.appendChild(el('span', 'msg-who', 'user'));
      var textNode = el('div', 'msg-text');
      textNode.textContent = echo.text;
      li.appendChild(textNode);
      if (echo.images && echo.images.length) {
        var imgWrap = el('div', 'msg-images');
        echo.images.forEach(function (url) {
          var img = el('img', 'msg-image');
          img.src = url;
          img.alt = 'Attached image';
          imgWrap.appendChild(img);
        });
        li.appendChild(imgWrap);
      }
      ui.transcript.appendChild(li);
    });
    if (!hasFollowupEcho) {
      var working = ui.transcript.querySelector('.msg-working');
      if (working && working.parentNode) {
        working.parentNode.removeChild(working);
        ui.transcript.appendChild(working);
      }
    }
  }

  function renderTranscript() {
    reconcilePendingEchoes();
    if (specChangeMode && session && session.conversation_id) {
      var nextConversation = session.conversation_id;
      var conversationChanged = conversationShown !== null && conversationShown !== nextConversation;
      var boundToOther = !!specChangeMode.sessionId && specChangeMode.sessionId !== nextConversation;
      // Also when sessionId was never set: a shown conversation change still ends the mode.
      if (conversationChanged || boundToOther) {
        specChangeMode.savedText = '';
        exitSpecChangeMode(false);
        if (ui.input) {
          ui.input.value = '';
          autoGrowInput();
        }
        specChangeNotes = specChangeNotes.filter(function (n) {
          return n.sessionId === nextConversation;
        });
      } else if (!specChangeMode.sessionId) {
        specChangeMode.sessionId = nextConversation;
      }
    }
    if (conversationShown !== session.conversation_id) {
      conversationShown = session.conversation_id;
      ui.transcript.textContent = '';
      messageNodes = {};
      stickToBottom = true;
    }
    var seen = {};
    var previous = null;
    session.transcript.forEach(function (m) {
      seen[m.id] = true;
      var node = messageNodes[m.id];
      if (!node) {
        var promptChip = (m.role === 'system' && String(m.content || '').indexOf('system prompt applied') === 0);
        node = el('li', promptChip ? 'msg-activity agent-prompt-chip' : ('msg msg-' + m.role));
        node.setAttribute('data-msg-id', m.id);
        node.dmuxWho = el('span', 'msg-who');
        node.dmuxText = el('div', 'msg-text');
        node.appendChild(node.dmuxWho);
        node.appendChild(node.dmuxText);
        if (m.role === 'agent') {
          var actionsBar = el('div', 'msg-actions');
          var copyBtn = el('button', 'msg-copy');
          copyBtn.type = 'button';
          copyBtn.setAttribute('aria-label', 'Copy reply');
          copyBtn.setAttribute('title', 'Copy');
          var copyIcon = buildCopyIcon();
          var checkIcon = buildCheckIcon();
          copyBtn.appendChild(copyIcon);
          copyBtn.dmuxCopyIcon = copyIcon;
          copyBtn.dmuxCheckIcon = checkIcon;
          var copyTip = el('span', 'msg-copy-tip');
          copyTip.setAttribute('role', 'status');
          actionsBar.appendChild(copyBtn);
          actionsBar.appendChild(copyTip);
          node.appendChild(actionsBar);
          node.dmuxCopy = copyBtn;
          node.dmuxActions = actionsBar;
          node.dmuxCopyTip = copyTip;
          copyBtn.dmuxNode = node;
          copyBtn.addEventListener('click', function () {
            var btn = this;
            var n = btn.dmuxNode;
            var tip = n.dmuxCopyTip;
            if (n.dmuxCopyTimer) {
              clearTimeout(n.dmuxCopyTimer);
              n.dmuxCopyTimer = null;
            }
            copyText(n.dmuxRaw || '').then(function (ok) {
              if (ok) {
                btn.classList.add('msg-copy-done');
                while (btn.firstChild) { btn.removeChild(btn.firstChild); }
                btn.appendChild(btn.dmuxCheckIcon);
                btn.setAttribute('aria-label', 'Copied');
                btn.setAttribute('title', 'Copied');
                if (tip) { tip.textContent = 'Copied'; }
              } else {
                if (tip) { tip.textContent = 'Copy failed'; }
              }
              n.dmuxCopyTimer = setTimeout(function () {
                if (ok) {
                  btn.classList.remove('msg-copy-done');
                  while (btn.firstChild) { btn.removeChild(btn.firstChild); }
                  btn.appendChild(btn.dmuxCopyIcon);
                  btn.setAttribute('aria-label', 'Copy reply');
                  btn.setAttribute('title', 'Copy');
                }
                if (tip) { tip.textContent = ''; }
                n.dmuxCopyTimer = null;
              }, 1500);
            });
          });
        }
        messageNodes[m.id] = node;
        if (previous && previous.nextSibling) {
          ui.transcript.insertBefore(node, previous.nextSibling);
        } else if (!previous) {
          ui.transcript.insertBefore(node, ui.transcript.firstChild);
        } else {
          ui.transcript.appendChild(node);
        }
      }
      var queued = !!m.queued;
      node.dmuxPromptId = m.prompt_id;
      node.dmuxContentText = m.content;
      node.classList.toggle('msg-queued', queued);
      // The queued badge and its actions (Edit, x) sit in one row under the
      // bubble; they are removed once the follow-up starts.
      if (node.dmuxQueuedActions && (!queued || node.dmuxQueuedViewOnly !== viewOnly)) {
        if (node.dmuxQueuedActions.parentNode) {
          node.dmuxQueuedActions.parentNode.removeChild(node.dmuxQueuedActions);
        }
        node.dmuxQueuedActions = null;
      }
      if (!queued || viewOnly) {
        if (node.dmuxQueuedEditBox && node.dmuxQueuedEditBox.parentNode) {
          node.dmuxQueuedEditBox.parentNode.removeChild(node.dmuxQueuedEditBox);
        }
        node.dmuxQueuedEditBox = null;
        node.dmuxEditing = false;
        if (node.dmuxText) { node.dmuxText.hidden = false; }
      }
      if (queued && !node.dmuxQueuedActions) {
        var actions = el('div', 'msg-queued-actions');
        actions.appendChild(el('span', 'msg-queued-badge', 'queued'));
        if (!viewOnly) {
          var editBtn = button('Edit', null, function () {
            enterEditMode(node, m);
          });
          var removeBtn = button('\u00D7', null, function () {
            command({ command: 'queue_remove', id: node.dmuxPromptId });
          });
          removeBtn.setAttribute('aria-label', 'Remove queued follow-up');
          actions.appendChild(editBtn);
          actions.appendChild(removeBtn);
        }
        node.dmuxQueuedActions = actions;
        node.dmuxQueuedViewOnly = viewOnly;
        if (node.dmuxEditing) { actions.hidden = true; }
      }
      var who = m.role === 'agent' ? (m.agent || 'agent') : m.role;
      if (node.dmuxWho.textContent !== who) { node.dmuxWho.textContent = who; }
      // The agent color marks the message edge; the label keeps the theme's
      // text color so it stays readable for any configured agent color.
      var color = m.agent ? agentColor(m.agent) : null;
      if (color) { node.style.setProperty('--agent-color', color); } else { node.style.removeProperty('--agent-color'); }
      if (!node.dmuxEditing) { renderMessageText(node.dmuxText, m); }
      // Copy reply: the raw Markdown source, not the rendered HTML.
      if (m.role === 'agent') { node.dmuxRaw = String(m.content || ''); }
      if (node.dmuxActions) {
        node.dmuxActions.classList.toggle('msg-actions-hidden', !!m.streaming || !m.content);
      }
      node.classList.toggle('msg-streaming', !!m.streaming);
      if (queued && node.dmuxQueuedActions && !node.dmuxQueuedActions.parentNode) {
        node.appendChild(node.dmuxQueuedActions);
      }
      if (node.dmuxEditing && node.dmuxQueuedEditBox && !node.dmuxQueuedEditBox.parentNode) {
        node.appendChild(node.dmuxQueuedEditBox);
      }
      var imageKey = (m.images && m.images.length) ? m.images.join(',') : '';
      if (node.dmuxImagesKey !== imageKey) {
        var oldImages = node.querySelector ? node.querySelector('.msg-images') : null;
        if (oldImages && oldImages.parentNode) { oldImages.parentNode.removeChild(oldImages); }
        node.dmuxImagesKey = imageKey;
        if (imageKey) {
          var imgWrap = el('div', 'msg-images');
          m.images.forEach(function (name) {
            var img = el('img', 'msg-image');
            img.alt = 'Attached image';
            if (imageUrlCache[name]) {
              img.src = imageUrlCache[name];
            } else {
              fetch(apiUrl('/api/attachments/' + encodeURIComponent(name)), {
                headers: authHeaders(),
                cache: 'no-store'
              }).then(function (resp) {
                if (!resp.ok) { throw new Error('HTTP ' + resp.status); }
                return resp.blob();
              }).then(function (blob) {
                var url = URL.createObjectURL(blob);
                imageUrlCache[name] = url;
                img.src = url;
              }).catch(function () { /* leave unloaded */ });
            }
            img.addEventListener('click', function () {
              var url = imageUrlCache[name];
              if (url) { window.open(url, '_blank'); }
            });
            imgWrap.appendChild(img);
          });
          if (node.dmuxText && node.dmuxText.parentNode === node) {
            if (node.dmuxText.nextSibling) {
              node.insertBefore(imgWrap, node.dmuxText.nextSibling);
            } else {
              node.appendChild(imgWrap);
            }
          } else {
            node.appendChild(imgWrap);
          }
        }
      }
      previous = node;
    });
    Object.keys(messageNodes).forEach(function (id) {
      if (!seen[id]) {
        var gone = messageNodes[id];
        if (gone.parentNode) { gone.parentNode.removeChild(gone); }
        delete messageNodes[id];
      }
    });
    if (!session.transcript.length && !pendingEchoes.length) {
      if (!ui.transcript.querySelector('.session-empty')) {
        ui.transcript.appendChild(el('li', 'session-empty', 'No messages yet.'));
      }
    } else {
      var empty = ui.transcript.querySelector('.session-empty');
      if (empty) { empty.parentNode.removeChild(empty); }
    }
    var currentAgent = selectedAgent();
    var activeRun = currentAgent && currentAgent.run && currentAgent.run.state === 'running';
    var hasStreaming = session.transcript.some(function (m) { return !!m.streaming; });
    var workingNode = ui.transcript.querySelector('.msg-working');
    if (activeRun && !hasStreaming) {
      if (!workingNode) {
        workingNode = el('li', 'msg msg-agent msg-working');
        workingNode.appendChild(el('span', 'msg-who', currentAgent.label || currentAgent.id));
        var textNode = el('div', 'msg-text');
        textNode.appendChild(el('span', 'spinner'));
        textNode.appendChild(document.createTextNode(' working\u2026'));
        workingNode.appendChild(textNode);
        ui.transcript.appendChild(workingNode);
      }
    } else if (workingNode) {
      workingNode.parentNode.removeChild(workingNode);
    }
    // Queued follow-ups read after the current working node.
    var queuedOrder = [];
    (session.transcript || []).forEach(function (m) {
      if (m.queued && messageNodes[m.id]) { queuedOrder.push(messageNodes[m.id]); }
    });
    queuedOrder.forEach(function (n) { ui.transcript.appendChild(n); });
    renderPendingEchoes();
    renderChatAux();
    // docs.js links agent turns that changed files to their chat message
    // (SPEC-dashboard-fullwidth FR-1209, FR-1210).
    window.dispatchEvent(new window.CustomEvent('dmuxai:transcript-rendered'));
    if (stickToBottom) { scrollTranscriptToEnd(); }
  }

  function openSessionsAndFocusFilter() {
    setSessionsOpen(true, true);
    if (ui.sessionsFilter) { ui.sessionsFilter.focus(); }
  }

  // SPEC-dashboard-fullwidth FR-1225..FR-1227: the Sessions list is grouped
  // by workspace folder (current workspace first), 3 rows per group with
  // More/Less, compact relative times, and per-tab collapse state.
  var SESSIONS_GROUP_VISIBLE = 3;
  var SESSIONS_COLLAPSED_KEY = 'dmuxai.sessions.collapsed';
  var sessionsMore = {};

  function sessionsCollapsed() {
    try {
      var raw = window.sessionStorage.getItem(SESSIONS_COLLAPSED_KEY);
      var parsed = raw ? JSON.parse(raw) : {};
      return parsed && typeof parsed === 'object' ? parsed : {};
    } catch (err) { return {}; }
  }

  function setSessionsCollapsed(path, collapsed) {
    var map = sessionsCollapsed();
    if (collapsed) { map[path] = true; } else { delete map[path]; }
    try { window.sessionStorage.setItem(SESSIONS_COLLAPSED_KEY, JSON.stringify(map)); } catch (err) { /* ignore */ }
  }

  function compactTime(ms) {
    var ts = Number(ms) || 0;
    if (!ts) { return ''; }
    var sec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
    if (sec < 60) { return sec + 's'; }
    var min = Math.floor(sec / 60);
    if (min < 60) { return min + 'm'; }
    var hr = Math.floor(min / 60);
    if (hr < 24) { return hr + 'h'; }
    var day = Math.floor(hr / 24);
    if (day < 7) { return day + 'd'; }
    if (day < 365) { return Math.floor(day / 7) + 'w'; }
    return Math.floor(day / 365) + 'y';
  }

  function folderIcon() {
    var ns = 'http://www.w3.org/2000/svg';
    var svg = document.createElementNS(ns, 'svg');
    svg.setAttribute('class', 'sessions-group-icon');
    svg.setAttribute('viewBox', '0 0 16 16');
    svg.setAttribute('aria-hidden', 'true');
    var path = document.createElementNS(ns, 'path');
    path.setAttribute('d', 'M1.5 3.5h4.2l1.5 1.5h7.3v7.5a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1z');
    path.setAttribute('fill', 'none');
    path.setAttribute('stroke', 'currentColor');
    path.setAttribute('stroke-width', '1.3');
    path.setAttribute('stroke-linejoin', 'round');
    svg.appendChild(path);
    return svg;
  }

  function isOpenFolder(path) {
    return openFolders.some(function (f) { return !!f && f.path === path; });
  }

  function openFolderFor(path) {
    var found = null;
    openFolders.forEach(function (f) { if (f && f.path === path) { found = f; } });
    return found;
  }

  function refreshOpenFolders() {
    var previous = JSON.stringify(openFolders);
    fetch(apiUrl('/api/workspaces'), {
      headers: authHeaders(),
      cache: 'no-store'
    }).then(function (resp) {
      if (!resp.ok) { throw new Error('HTTP ' + resp.status); }
      return resp.json();
    }).then(function (data) {
      var next = (data && Array.isArray(data.workspaces)) ? data.workspaces : [];
      openFolders = next;
      if (JSON.stringify(openFolders) !== previous) { renderConversations(); }
    }).catch(function () {
      openFolders = [];
      if (JSON.stringify(openFolders) !== previous) { renderConversations(); }
    });
  }

  function sessionGroups() {
    var groups = Array.isArray(session.workspaces) ? session.workspaces.slice() : [];
    var current = null;
    groups = groups.filter(function (g) {
      if (g && g.current) { current = g; return false; }
      return !!g;
    });
    if (!current) {
      current = { path: '', name: 'This workspace', label: '', current: true, available: true };
    }
    var currentGroup = {
      path: current.path, name: current.name, label: current.label,
      current: true, available: true, conversations: session.conversations || []
    };
    groups.sort(function (a, b) { return (Number(b.updated_at_ms) || 0) - (Number(a.updated_at_ms) || 0); });
    return [currentGroup].concat(groups);
  }

  function focusSessionRow(from, delta) {
    var rows = Array.prototype.slice.call(ui.sessionsList.querySelectorAll('.sessions-row'));
    var index = rows.indexOf(from);
    var next = rows[index + delta];
    if (next) { next.focus(); }
  }

  function openOtherWorkspaceConversation(group, c) {
    var switcher = window.dmuxaiSwitchWorkspace;
    if (typeof switcher !== 'function') {
      notify('Switching workspace is not available in this dashboard.', true);
      return;
    }
    command({ command: 'prepare_open_conversation', workspace: group.path, id: c.id }).then(function (data) {
      if (!data) { return; }
      notify('Switching to ' + (group.name || group.path) + '\u2026');
      switcher(group.path, { conversation: c.id }).then(function (res) {
        if (!res || !res.ok) { notify((res && res.error) || 'Workspace switch failed.', true); }
      });
    });
  }

  function sessionRow(group, c, canSwitch) {
    var isActive = group.current && c.id === session.conversation_id;
    var reason = '';
    if (viewOnly) {
      reason = 'View-only dashboard';
    } else if (!group.current && !group.available) {
      reason = 'This workspace folder no longer exists';
    } else if (!group.current && !canSwitch) {
      reason = 'Switching workspace is not available in this dashboard';
    }
    var disabled = !!reason;
    var li = el('li', 'sessions-row' + (isActive ? ' sessions-row-active' : '') + (disabled ? ' sessions-row-disabled' : ''));
    li.tabIndex = 0;
    li.setAttribute('data-id', c.id);
    li.setAttribute('data-parity', 'resume');
    li.setAttribute('data-agent', c.last_agent || '');
    if (disabled) { li.setAttribute('aria-disabled', 'true'); }
    if (isActive) { li.setAttribute('aria-current', 'true'); }

    var titleText = c.title || c.id.slice(0, 8);
    var tip = titleText + (c.last_agent ? ' \u00b7 ' + c.last_agent : '');
    if (c.spoken_agents && c.spoken_agents.length) {
      tip += ' \u00b7 agents: ' + c.spoken_agents.join(', ');
    }
    if (!group.current && !disabled) { tip += ' \u00b7 opens in ' + (group.name || group.path); }
    if (!group.current && isOpenFolder(group.path)) { tip += ' \u00b7 open in this dashboard'; }
    if (reason) { tip += ' \u2014 ' + reason; }
    li.title = tip;

    var top = el('div', 'sessions-row-head');
    if (c.running) {
      var spin = el('span', 'spinner');
      spin.setAttribute('role', 'img');
      spin.setAttribute('aria-label', 'running');
      top.appendChild(spin);
    }
    top.appendChild(el('span', 'sessions-row-title', titleText));
    top.appendChild(el('span', 'sessions-row-agent sr-only', c.last_agent || 'none'));
    // FR-2341: stored task agent/model, falling back to last_agent.
    var badgeAgent = (c.settings && c.settings.agent) || c.last_agent;
    var badgeModel = (c.settings && c.settings.model) || '';
    if (badgeAgent) {
      var badge = el('span', 'sessions-row-badge');
      badge.appendChild(el('span', 'sessions-row-badge-agent', agentDisplayLabel(badgeAgent)));
      if (badgeModel) {
        badge.appendChild(el('span', 'sessions-row-badge-model', shortModel(badgeModel)));
      }
      top.appendChild(badge);
    }
    var timeEl = el('span', 'sessions-row-time', compactTime(c.updated_at_ms));
    if (c.updated_at_ms) {
      try { timeEl.title = new Date(c.updated_at_ms).toISOString(); } catch (err) { /* ignore */ }
    }
    top.appendChild(timeEl);
    li.appendChild(top);

    function activateRow() {
      if (disabled || isActive) { return; }
      if (group.current) {
        session.conversation_id = c.id;
        session.conversation_title = c.title || null;
        if (ui.title) {
          ui.title.textContent = c.title
            ? c.title + ' \u00b7 ' + String(c.id || '').slice(0, 8)
            : String(c.id || '').slice(0, 8);
        }
        renderConversations();
        command({ command: 'load_conversation', id: c.id });
      } else {
        openOtherWorkspaceConversation(group, c);
      }
    }
    li.addEventListener('click', activateRow);
    li.addEventListener('keydown', function (e) {
      if (e.isComposing || e.keyCode === 229) { return; }
      if (e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        activateRow();
      } else if (e.key === 'ArrowDown') {
        e.preventDefault();
        focusSessionRow(li, 1);
      } else if (e.key === 'ArrowUp') {
        e.preventDefault();
        focusSessionRow(li, -1);
      }
    });
    return li;
  }

  function renderConversations() {
    if (!ui.sessionsList) { return; }
    if (ui.sessionsNew) { ui.sessionsNew.disabled = viewOnly || !session; }
    if (ui.sessionsViewOnly) { ui.sessionsViewOnly.hidden = !viewOnly; }
    if (!session || !session.conversations) {
      ui.sessionsList.removeAttribute('data-key');
      ui.sessionsList.textContent = '';
      ui.sessionsList.appendChild(el('li', 'sessions-empty', 'No conversations yet.'));
      return;
    }
    var q = (sessionsFilter || '').trim().toLowerCase();
    var canSwitch = typeof window.dmuxaiWorkspaceCanSwitch === 'function' && window.dmuxaiWorkspaceCanSwitch();
    var collapsed = sessionsCollapsed();
    var key = JSON.stringify([session.conversations, session.workspaces || [], session.conversation_id, q,
      viewOnly, canSwitch, collapsed, sessionsMore, Math.floor(Date.now() / 60000), JSON.stringify(openFolders)]);
    if (ui.sessionsList.getAttribute('data-key') === key) { return; }
    ui.sessionsList.setAttribute('data-key', key);
    ui.sessionsList.textContent = '';

    function matches(c) {
      if (!q) { return true; }
      var title = (c.title || '').toLowerCase();
      var id = (c.id || '').toLowerCase();
      var agent = (c.last_agent || '').toLowerCase();
      return title.indexOf(q) >= 0 || id.indexOf(q) >= 0 || agent.indexOf(q) >= 0;
    }

    var shown = 0;
    sessionGroups().forEach(function (group) {
      var list = (group.conversations || []).filter(matches).slice().sort(function (a, b) {
        return (Number(b.updated_at_ms) || 0) - (Number(a.updated_at_ms) || 0);
      });
      if (!list.length && (q || !group.current)) { return; }
      var path = group.path || '';
      var isCollapsed = !q && !!collapsed[path];
      var folder = openFolderFor(path);
      var isOpen = !!folder;
      var isRunning = !!(folder && folder.running);
      var gli = el('li', 'sessions-group' + (group.current ? ' sessions-group-current' : '') + (isCollapsed ? ' sessions-group-collapsed' : '') + (isOpen ? ' sessions-group-open' : '') + (isRunning ? ' sessions-group-running' : ''));
      gli.setAttribute('data-workspace', path);
      var head = el('div', 'sessions-group-head');
      head.title = path;
      if (isOpen) { head.classList.add('sessions-group-open'); }
      if (isRunning) { head.classList.add('sessions-group-running'); }
      var toggleBtn = el('button', 'sessions-group-toggle');
      toggleBtn.type = 'button';
      toggleBtn.setAttribute('aria-expanded', isCollapsed ? 'false' : 'true');
      toggleBtn.setAttribute('aria-label', (isCollapsed ? 'Expand ' : 'Collapse ') + (group.name || path || 'Workspace'));
      var chevron = el('span', 'sessions-group-chevron', isCollapsed ? '\u25b8' : '\u25be');
      chevron.setAttribute('aria-hidden', 'true');
      toggleBtn.appendChild(chevron);
      toggleBtn.addEventListener('click', function (e) {
        e.stopPropagation();
        setSessionsCollapsed(path, !isCollapsed);
        renderConversations();
      });
      head.appendChild(toggleBtn);
      head.appendChild(folderIcon());
      head.appendChild(el('span', 'sessions-group-name', group.name || path || 'Workspace'));
      if (group.label) { head.appendChild(el('span', 'sessions-group-label', group.label)); }
      if (isOpen) { head.appendChild(el('span', 'sessions-group-state', 'open')); }
      if (folder && folder.restricted) {
        var restrictedBadge = el('span', 'sessions-group-restricted', 'restricted');
        restrictedBadge.title = 'This folder\u2019s dmuxai.toml is not trusted; settings that run commands, read secrets or set URLs are not applied. Run dmuxai trust in this folder to use them.';
        head.appendChild(restrictedBadge);
      }
      if (isRunning) {
        var runSpin = el('span', 'spinner');
        runSpin.setAttribute('role', 'img');
        runSpin.setAttribute('aria-label', 'running in this folder');
        head.appendChild(runSpin);
      }
      gli.appendChild(head);

      if (!group.current) {
        var newReason = '';
        if (viewOnly) { newReason = 'View-only dashboard'; }
        else if (!group.available) { newReason = 'This workspace folder no longer exists'; }
        else {
          var canSwitchNew = typeof window.dmuxaiWorkspaceCanSwitch === 'function' && window.dmuxaiWorkspaceCanSwitch();
          if (!canSwitchNew) { newReason = 'Switching workspace is not available in this dashboard'; }
        }
        var newBtn = el('button', 'sessions-group-new', '+');
        newBtn.type = 'button';
        newBtn.title = 'New conversation in ' + (group.name || path || 'Workspace');
        newBtn.setAttribute('aria-label', 'New conversation in ' + (group.name || path || 'Workspace'));
        if (newReason) { newBtn.disabled = true; newBtn.setAttribute('aria-disabled', 'true'); }
        (function (g) {
          newBtn.addEventListener('click', function () {
            var switcher = window.dmuxaiSwitchWorkspace;
            if (typeof switcher !== 'function') {
              notify('Switching workspace is not available in this dashboard.', true);
              return;
            }
            switcher(g.path, { newConversation: true }).then(function (res) {
              if (!res || !res.ok) { notify((res && res.error) || 'Workspace switch failed.', true); }
            });
          });
        })(group);
        gli.appendChild(newBtn);
        if (isOpen && !viewOnly && folder && folder.id && folder.id !== 'default') {
          var closeBtn = el('button', 'sessions-group-close', '\u00d7');
          closeBtn.type = 'button';
          var closeName = (folder && folder.name) || group.name || path || 'Workspace';
          var closeId = folder.id;
          closeBtn.title = 'Close ' + closeName + ' in this dashboard';
          closeBtn.setAttribute('aria-label', 'Close ' + closeName + ' in this dashboard');
          (function (id, name) {
            closeBtn.addEventListener('click', function (e) {
              e.stopPropagation();
              fetch(apiUrl('/api/workspaces/' + encodeURIComponent(id) + '/close'), {
                method: 'POST',
                headers: authHeaders({ 'Content-Type': 'application/json' }),
                cache: 'no-store',
                body: JSON.stringify({})
              }).then(function (resp) {
                return resp.text().then(function (text) {
                  var data = null;
                  try { data = text ? JSON.parse(text) : null; } catch (err) { data = null; }
                  if (resp.status === 409 && data && data.running) {
                    if (window.confirm('Turns are running in ' + name + '. Close it and stop them?')) {
                      return fetch(apiUrl('/api/workspaces/' + encodeURIComponent(id) + '/close'), {
                        method: 'POST',
                        headers: authHeaders({ 'Content-Type': 'application/json' }),
                        cache: 'no-store',
                        body: JSON.stringify({ force: true })
                      }).then(function (resp2) {
                        return resp2.text().then(function (text2) {
                          var data2 = null;
                          try { data2 = text2 ? JSON.parse(text2) : null; } catch (err) { data2 = null; }
                          if (!resp2.ok) {
                            throw new Error((data2 && data2.error) ? data2.error : ('HTTP ' + resp2.status));
                          }
                          return data2;
                        });
                      });
                    }
                    return null;
                  }
                  if (!resp.ok) {
                    throw new Error((data && data.error) ? data.error : ('HTTP ' + resp.status));
                  }
                  return data;
                });
              }).then(function (data) {
                if (!data) { return; }
                refreshOpenFolders();
                notify('Closed ' + name + '.');
                if (window.dmuxaiWorkspaceId && window.dmuxaiWorkspaceId() === id) {
                  var u = new URL(window.location.href);
                  u.searchParams.delete('ws');
                  window.location.href = u.toString();
                }
              }).catch(function (err) {
                notify(err && err.message ? err.message : String(err), true);
              });
            });
          })(closeId, closeName);
          gli.appendChild(closeBtn);
        }
      }

      var ul = el('ul', 'sessions-group-list');
      ul.hidden = isCollapsed;
      var expanded = !!q || !!sessionsMore[path];
      var visible = expanded ? list : list.slice(0, SESSIONS_GROUP_VISIBLE);
      if (!expanded && group.current) {
        var active = list.filter(function (c) { return c.id === session.conversation_id; })[0];
        if (active && visible.indexOf(active) < 0) { visible = visible.concat([active]); }
      }
      visible.forEach(function (c) { ul.appendChild(sessionRow(group, c, canSwitch)); });
      if (!list.length) {
        ul.appendChild(el('li', 'sessions-empty', 'No conversations yet.'));
      }
      if (!q && list.length > SESSIONS_GROUP_VISIBLE) {
        var moreLi = el('li', 'sessions-more');
        var more = el('button', 'sessions-more-btn', expanded ? 'Less' : 'More');
        more.type = 'button';
        more.setAttribute('aria-expanded', expanded ? 'true' : 'false');
        if (!expanded) { more.title = (list.length - visible.length) + ' more'; }
        more.addEventListener('click', function () {
          if (expanded) { delete sessionsMore[path]; } else { sessionsMore[path] = true; }
          renderConversations();
        });
        moreLi.appendChild(more);
        ul.appendChild(moreLi);
      }
      gli.appendChild(ul);
      ui.sessionsList.appendChild(gli);
      shown += list.length;
    });

    if (!shown && q) {
      ui.sessionsList.textContent = '';
      ui.sessionsList.appendChild(el('li', 'sessions-empty', 'No matching sessions.'));
    }
  }

  // ---- palette ----------------------------------------------------------

  var ACTIONS = {
    '/agent': function () { ask('Agent', agentChoices(), function (v) { command({ command: 'select_agent', agent: v }); }); },
    '/mode': function () { notify('Mode selection was removed; every turn runs in agent mode.', true); },
    '/effort': function () {
      var agent = selectedAgent();
      var efforts = [];
      if (agent && agent.model) {
        agent.models.forEach(function (m) { if (m.id === agent.model) { efforts = m.efforts; } });
      }
      if (!efforts.length) { notify('Reasoning effort is available for Codex models that offer it.', true); return; }
      ask('Effort', efforts.map(choice), function (v) { command({ command: 'set_effort', agent: session.selected_agent, effort: v }); });
    },
    '/status': function () { command({ command: 'status' }); },
    '/quit': function () { ui.quit.click(); },
    '/new': function () { command({ command: 'new_conversation' }); },
    '/conversations': function () { openSessionsAndFocusFilter(); },
    '/resume': function () {
      ask('Conversation', session.conversations.map(function (c) {
        return { value: c.id, label: (c.title || c.id.slice(0, 8)) + ' · ' + c.id.slice(0, 8) };
      }), function (v) { command({ command: 'load_conversation', id: v }); });
    },
    '/summarize': function () { askText('Focus (optional)', function (t) { sendPrompt(t ? '/summarize ' + t : '/summarize'); }); },
    '/compact': function () { askText('Focus (optional)', function (t) { sendPrompt(t ? '/compact ' + t : '/compact'); }); },
    '/plan': function () { askText('Prompt (plan first, then approve)', function (t) { if (t) { sendPrompt('/plan ' + t); } }, true); },
    '/direct': function () { askText('Prompt (runs without planning)', function (t) { if (t) { sendPrompt('/direct ' + t); } }, true); },
    '/debug': function () { askText('Describe the bug (reproduce, root cause, fix, verify)', function (t) { if (t) { sendPrompt('/debug ' + t); } }, true); },
    '/share': function () { openShare(); },
    '/image': function () { askText('Image path in the workspace', function (t) { if (t) { sendPrompt('/image ' + t); } }, true); },
    '/details': function () { command({ command: 'toggle_details' }); },
    '/remember': function () {
      askText('Note (prefix --human, --decision <name> or --gotcha <name>)', function (t) {
        if (t) { sendPrompt('/remember ' + t); }
      }, true);
    },
    '/memory': function () {
      ask('Memory', [
        { value: '', label: 'List proposals' },
        { value: 'approve', label: 'Approve a proposal…' },
        { value: 'reject', label: 'Reject a proposal…' }
      ], function (v) {
        if (!v) { sendPrompt('/memory'); return; }
        askText('Proposal id', function (id) { if (id) { sendPrompt('/memory ' + v + ' ' + id); } }, true);
      });
    },
    '/workflow': function () {
      ask('Workflow', [choice('on'), choice('off')], function (v) { sendPrompt('/workflow ' + v); });
    },
    '/graph': function () {
      ask('Graph', [choice('status'), choice('continue'), { value: 'override', label: 'override…' }], function (v) {
        if (v === 'override') {
          askText('Override text', function (t) { if (t) { sendPrompt('/graph override ' + t); } }, true);
        } else {
          sendPrompt('/graph ' + v);
        }
      });
    }
  };

  var PARITY_IDS = {
    '/agent': 'agent', '/mode': 'mode', '/effort': 'effort', '/status': 'status', '/quit': 'quit',
    '/new': 'new', '/conversations': 'conversations', '/resume': 'resume', '/summarize': 'summarize',
    '/compact': 'compact', '/plan': 'route', '/direct': 'route', '/debug': 'debug', '/share': 'share', '/image': 'image', '/details': 'details', '/graph': 'graph',
    '/remember': 'remember', '/memory': 'memory', '/skills': 'skills',
    '/workflow': 'workflow'
  };

  function choice(v) { return { value: v, label: v }; }

  function agentChoices() {
    return session.agents.map(function (a) {
      var reason = agentUnavailableReason(a);
      return { value: a.id, label: a.label || a.id, disabled: !!reason, title: reason };
    });
  }

  function openShare() {
    var targets = session.agents.filter(function (a) {
      return SHARE_TARGETS.indexOf(a.id) >= 0 && a.id !== session.selected_agent;
    }).map(function (a) {
      var reason = agentUnavailableReason(a);
      return { value: a.id, label: 'Share with ' + a.label, disabled: !!reason || a.busy, title: reason };
    });
    ask('Share transcript', targets, function (v) { command({ command: 'share', target: v }); });
  }

  function openPalette(filter, fromSlash) {
    if (viewOnly || !session) { return; }
    var entries = session.commands.map(function (c) {
      return { value: c.name, label: c.name, hint: c.description, parity: PARITY_IDS[c.name] };
    });
    showOverlay('Commands', entries, function (v, args) {
      if (refusePromptDuringSpecChange()) { return; }
      if (fromSlash && args) {
        sendPrompt(v + ' ' + args);
        return;
      }
      var action = ACTIONS[v];
      if (action) { action(); } else { sendPrompt(v); }
    }, filter, true, fromSlash ? function (rawQuery) {
      // FR-4005: Esc/close after typing "/" restores the full typed text.
      var restored = '/' + (rawQuery || '');
      ui.input.value = restored;
      ui.input.selectionStart = ui.input.selectionEnd = restored.length;
      autoGrowInput();
    } : null, !!fromSlash);
  }

  function ask(title, entries, onPick) {
    showOverlay(title, entries, onPick, '', entries.length > 6);
  }

  function askText(title, onDone, required) {
    closePalette();
    var overlay = el('div', 'session-overlay');
    overlay.setAttribute('data-parity', 'escape');
    var box = el('div', 'session-dialog');
    box.appendChild(el('h3', 'session-subtitle', title));
    var input = el('input', 'session-filter');
    input.type = 'text';
    box.appendChild(input);
    var ok = button('OK', null, function () {
      var value = input.value.trim();
      if (required && !value) { input.focus(); return; }
      closePalette();
      onDone(value);
    }, 'btn-primary');
    box.appendChild(ok);
    input.addEventListener('keydown', function (e) {
      if (e.isComposing || e.keyCode === 229) { return; }
      if (e.key === 'Enter') { e.preventDefault(); ok.click(); }
      if (e.key === 'Escape') { e.preventDefault(); closePalette(); }
    });
    overlay.appendChild(box);
    overlay.addEventListener('click', function (e) { if (e.target === overlay) { closePalette(); } });
    document.body.appendChild(overlay);
    palette = overlay;
    input.focus();
  }

  function showOverlay(title, entries, onPick, filter, withFilter, onEscape, fromSlash) {
    closePalette();
    var overlay = el('div', 'session-overlay');
    overlay.setAttribute('data-parity', 'escape');
    overlay.setAttribute('role', 'dialog');
    overlay.setAttribute('aria-label', title);
    var box = el('div', 'session-dialog');
    box.appendChild(el('h3', 'session-subtitle', title));
    var input = el('input', 'session-filter');
    input.type = 'text';
    input.placeholder = 'Type to filter';
    input.value = filter || '';
    input.hidden = !withFilter;
    box.appendChild(input);
    var list = el('ul', 'session-options');
    box.appendChild(list);
    var cursor = 0;
    var visible = [];

    function splitSlashQuery() {
      var raw = input.value;
      var trimmed = raw.trim();
      var sp = trimmed.search(/\s/);
      if (sp < 0) { return { cmd: trimmed.toLowerCase(), args: '' }; }
      return { cmd: trimmed.slice(0, sp).toLowerCase(), args: trimmed.slice(sp + 1).trim() };
    }

    function draw() {
      var q = fromSlash ? splitSlashQuery().cmd : input.value.trim().toLowerCase();
      visible = entries.filter(function (e) {
        if (!q) { return true; }
        var label = e.label.toLowerCase();
        if (fromSlash) {
          var bare = label.charAt(0) === '/' ? label.slice(1) : label;
          return label.indexOf(q) >= 0 || bare.indexOf(q) >= 0;
        }
        return label.indexOf(q) >= 0 || (e.hint || '').toLowerCase().indexOf(q) >= 0;
      });
      if (cursor >= visible.length) { cursor = Math.max(0, visible.length - 1); }
      list.textContent = '';
      visible.forEach(function (entry, i) {
        var li = el('li', 'session-option' + (i === cursor ? ' session-option-active' : '') + (entry.disabled ? ' session-option-disabled' : ''));
        if (entry.parity) { li.setAttribute('data-parity', entry.parity); }
        li.appendChild(el('span', 'session-option-label', entry.label));
        if (entry.hint) { li.appendChild(el('span', 'session-option-hint', entry.hint)); }
        if (entry.title) { li.title = entry.title; }
        if (entry.disabled) { li.setAttribute('aria-disabled', 'true'); }
        li.addEventListener('click', function () { pick(entry); });
        list.appendChild(li);
      });
      if (!visible.length) { list.appendChild(el('li', 'session-empty', 'No matches')); }
    }

    function pick(entry) {
      if (!entry) {
        if (fromSlash && onEscape) {
          var raw = input.value;
          closePalette();
          onEscape(raw);
          ui.input.focus();
        }
        return;
      }
      if (entry.disabled) { return; }
      var args = fromSlash ? splitSlashQuery().args : '';
      closePalette();
      onPick(entry.value, args);
    }

    input.addEventListener('input', function () { cursor = 0; draw(); });
    overlay.addEventListener('keydown', function (e) {
      if (e.isComposing || e.keyCode === 229) { return; }
      if (e.key === 'Escape') {
        e.preventDefault();
        var raw = input.value;
        closePalette();
        if (onEscape) { onEscape(raw); }
        ui.input.focus();
      }
      else if (e.key === 'ArrowDown') { e.preventDefault(); cursor = Math.min(cursor + 1, visible.length - 1); draw(); }
      else if (e.key === 'ArrowUp') { e.preventDefault(); cursor = Math.max(cursor - 1, 0); draw(); }
      else if (e.key === 'Enter') { e.preventDefault(); pick(visible[cursor]); }
    });
    overlay.addEventListener('click', function (e) {
      if (e.target === overlay) {
        var raw = input.value;
        closePalette();
        if (fromSlash && onEscape) { onEscape(raw); }
      }
    });
    overlay.appendChild(box);
    document.body.appendChild(overlay);
    palette = overlay;
    draw();
    overlay.tabIndex = -1;
    if (withFilter) { input.focus(); } else { overlay.focus(); }
  }

  function closePalette() {
    if (palette && palette.parentNode) { palette.parentNode.removeChild(palette); }
    palette = null;
  }

  // ---- data -------------------------------------------------------------

  function applySnapshot(snap) {
    if (!snap) { return; }
    lastSnap = snap;
    if (snap.workspace) {
      initSessionsSidebarForWorkspace(snap.workspace);
    }
    hubAgents = snap.agents || [];
    var colors = {};
    (snap.agents || []).forEach(function (a) { if (a.color) { colors[a.id] = a.color; } });
    window.__dmuxSessionAgents = colors;
    viewOnly = snap.source === 'files';
    if (ui.sessionsNew) { ui.sessionsNew.disabled = viewOnly || !snap.session; }
    if (ui.sessionsViewOnly) { ui.sessionsViewOnly.hidden = !viewOnly; }
    // `--web` publishes the session with its first snapshot; wait for it.
    root.hidden = !viewOnly && !snap.session;
    ui.viewOnly.hidden = !viewOnly;
    if (snap.session) {
      snapshotSeq += 1;
      render(snap.session);
    } else if (viewOnly) {
      root.classList.add('session-disabled');
      session = null;
      [ui.agentPicker, ui.input, ui.send, ui.status, ui.details, ui.share, ui.palette, ui.quit].forEach(function (c) { if (c) { c.disabled = true; } });
      renderGateBanner();
      renderConversations();
      renderChatAux();
    } else {
      renderGateBanner();
    }
  }

  // app.js owns the SSE stream and polling fallback; it re-dispatches every
  // snapshot. Snapshots that arrive before the DOM is ready are kept.
  document.addEventListener('dmuxai:snapshot', function (e) {
    if (!root) { pending = e.detail; return; }
    applySnapshot(e.detail);
  });

  document.addEventListener('DOMContentLoaded', function () {
    root = document.getElementById('session');
    if (!root) { return; }
    build();
    root.hidden = true;
    if (pending) { applySnapshot(pending); pending = null; }
  });

  // Plan-gate approval buttons are rendered in app.js via parityButton (parity ids).
  window.dmuxaiSession = {
    parityButton: button,
    updateAgentRunIndicators: function (agents) {
      if (agents) { hubAgents = agents; }
      updateAgentPickerLabel();
      if (agentPopover) { syncAgentPopover(); }
    },
  };
})();
