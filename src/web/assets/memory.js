'use strict';

(function () {
  var apiUrl = window.dmuxaiApiUrl || function (p) { return p; };
  var REFRESH_MS = 15000;
  var TOKEN_KEY = 'dmuxai.token';
  var NAME_RE = /^[a-z0-9][a-z0-9_-]{0,47}$/;
  var TEXT_MAX = 200;
  var NO_TOKEN_MSG =
    'Open the dashboard URL printed by dmuxai (with ?token=…)';
  var MEMORY_OFF_MSG =
    'Memory is off. Set [memory] vault = "~/Obsidian/Vault" in ~/.config/dmuxai/dmuxai.toml';

  function storageGet(key) {
    try { return window.sessionStorage.getItem(key); } catch (err) { return null; }
  }

  function storageSet(key, value) {
    try { window.sessionStorage.setItem(key, value); } catch (err) { /* ignore */ }
  }

  var token = (function () {
    var fromQuery = new URLSearchParams(location.search).get('token');
    if (fromQuery) {
      storageSet(TOKEN_KEY, fromQuery);
      return fromQuery;
    }
    return storageGet(TOKEN_KEY);
  })();

  function el(tag, className, text) {
    var node = document.createElement(tag);
    if (className) { node.className = className; }
    if (text !== undefined) { node.textContent = text; }
    return node;
  }

  function api(method, path, body, human) {
    var headers = { 'X-Dmuxai-Client': '1' };
    // FR-3762: proposal approve/reject are human-only; sent from a click handler only.
    if (human === true) { headers['X-Dmuxai-Human'] = '1'; }
    if (token) { headers.Authorization = 'Bearer ' + token; }
    var init = { method: method, headers: headers, cache: 'no-store' };
    if (body !== undefined) {
      headers['Content-Type'] = 'application/json';
      init.body = JSON.stringify(body);
    }
    return fetch(apiUrl(path), init).then(function (res) {
      return res.text().then(function (text) {
        var payload = null;
        if (text) {
          try { payload = JSON.parse(text); } catch (err) { payload = null; }
        }
        if (!res.ok) {
          var message = payload && typeof payload.error === 'string'
            ? payload.error
            : 'HTTP ' + res.status;
          var err = new Error(message);
          err.status = res.status;
          throw err;
        }
        return payload;
      });
    });
  }

  var toggle = document.getElementById('memory-toggle');
  var badge = document.getElementById('memory-badge');
  var root = document.getElementById('memory-popover');
  if (!root || !toggle) { return; }

  var popoverOpen = false;

  function setPopoverOpen(open) {
    popoverOpen = !!open;
    root.hidden = !popoverOpen;
    toggle.setAttribute('aria-expanded', popoverOpen ? 'true' : 'false');
    toggle.setAttribute('aria-pressed', popoverOpen ? 'true' : 'false');
    toggle.classList.toggle('active', popoverOpen);
    document.dispatchEvent(new CustomEvent('dmuxai:memory-popover', { detail: { open: popoverOpen } }));
    if (popoverOpen) {
      root.focus();
    }
  }

  window.dmuxaiCloseMemory = function () { if (popoverOpen) { setPopoverOpen(false); } };
  window.dmuxaiMemoryOpen = function () { return popoverOpen; };

  function updateBadge(enabled) {
    if (!badge) { return; }
    badge.textContent = enabled ? 'On' : 'Off';
    badge.classList.toggle('memory-badge-on', enabled);
    badge.classList.toggle('memory-badge-off', !enabled);
    badge.hidden = false;
  }

  toggle.addEventListener('click', function (e) {
    e.stopPropagation();
    setPopoverOpen(!popoverOpen);
  });

  document.addEventListener('click', function (e) {
    if (!popoverOpen) { return; }
    if (root.contains(e.target) || toggle.contains(e.target)) { return; }
    setPopoverOpen(false);
  });

  document.addEventListener('keydown', function (e) {
    if (e.key === 'Escape' && popoverOpen) {
      setPopoverOpen(false);
      toggle.focus();
    }
  });

  var state = {
    project: '',
    projectTarget: '',
    pending: [],
    context: ''
  };

  /** @type {'none'|'no-token'|'disabled'|'enabled'} */
  var uiMode = 'none';
  var inFlight = 0;
  var viewOnly = typeof window.dmuxaiIsViewOnly === 'function' ? !!window.dmuxaiIsViewOnly() : false;

  var viewOnlyHintEl = null;
  var statusEl = null;
  var nameField = null;
  var nameInput = null;
  var targetSelect = null;
  var textInput = null;
  var metaEl = null;
  var pendingMount = null;
  var contextDetails = null;
  var contextPre = null;
  var saveBtn = null;
  var refreshTimer = null;

  function syncViewOnlyState() {
    if (viewOnlyHintEl) {
      viewOnlyHintEl.hidden = !viewOnly;
    }
    if (targetSelect) { targetSelect.disabled = viewOnly; }
    if (nameInput) { nameInput.disabled = viewOnly; }
    if (textInput) { textInput.disabled = viewOnly; }
    setBusy();
  }

  function setBusy() {
    var busy = inFlight > 0;
    if (saveBtn) {
      saveBtn.disabled = busy || viewOnly;
      saveBtn.textContent = busy ? 'Saving…' : 'Save';
      saveBtn.classList.toggle('is-busy', busy);
    }
    if (!pendingMount) { return; }
    var buttons = pendingMount.querySelectorAll('.memory-action-btn');
    for (var i = 0; i < buttons.length; i++) {
      buttons[i].disabled = busy || viewOnly;
    }
  }

  function withRequest(promise) {
    inFlight += 1;
    setBusy();
    return promise.finally(function () {
      inFlight -= 1;
      setBusy();
    });
  }

  function setStatus(message, isError) {
    if (!statusEl) { return; }
    statusEl.textContent = message || '';
    statusEl.classList.toggle('memory-status-error', !!isError);
  }

  function targetKindNeedsName(kind) {
    return kind === 'decision' || kind === 'gotcha';
  }

  function buildTarget() {
    var kind = targetSelect ? targetSelect.value : 'project';
    if (kind === 'human') { return 'human.md'; }
    if (kind === 'project') { return state.projectTarget; }
    var name = nameInput ? nameInput.value.trim() : '';
    if (!NAME_RE.test(name)) {
      throw new Error('invalid target name (use a-z, 0-9, _, -)');
    }
    if (kind === 'decision') { return 'decisions/' + name + '.md'; }
    return 'gotchas/' + name + '.md';
  }

  function onTargetChange() {
    if (!nameField || !targetSelect) { return; }
    var show = targetKindNeedsName(targetSelect.value);
    nameField.hidden = !show;
  }

  function renderNoToken() {
    root.textContent = '';
    viewOnlyHintEl = null;
    statusEl = null;
    metaEl = null;
    pendingMount = null;
    contextDetails = null;
    contextPre = null;
    saveBtn = null;
    nameField = null;
    nameInput = null;
    targetSelect = null;
    textInput = null;
    uiMode = 'no-token';
    root.appendChild(el('p', 'memory-popover-title', 'Memory'));
    root.appendChild(el('p', 'memory-off', NO_TOKEN_MSG));
    updateBadge(false);
  }

  function renderMemoryOff() {
    root.textContent = '';
    viewOnlyHintEl = null;
    statusEl = null;
    metaEl = null;
    pendingMount = null;
    contextDetails = null;
    contextPre = null;
    saveBtn = null;
    nameField = null;
    nameInput = null;
    targetSelect = null;
    textInput = null;
    uiMode = 'disabled';
    root.appendChild(el('p', 'memory-popover-title', 'Memory'));
    root.appendChild(el('p', 'memory-off', MEMORY_OFF_MSG));
    updateBadge(false);
  }

  function proposalAction(path, busyLabel, doneLabel) {
    if (viewOnly) { return Promise.resolve(); }
    setStatus(busyLabel, false);
    return withRequest(
      api('POST', path, undefined, true)
        .then(function (payload) {
          setStatus(
            payload && payload.message ? String(payload.message) : doneLabel,
            false
          );
          return refresh();
        })
        .catch(function (err) {
          setStatus(err.message, true);
        })
    );
  }

  function fillPendingList(list) {
    if (!pendingMount) { return; }
    pendingMount.textContent = '';
    pendingMount.appendChild(el('h3', 'memory-pending-title', 'Pending proposals'));
    if (!list.length) {
      pendingMount.appendChild(el('p', 'memory-meta', 'No pending proposals.'));
      return;
    }
    var ul = el('ul', 'memory-pending-list');
    for (var i = 0; i < list.length; i++) {
      (function (item) {
        var li = el('li', 'memory-proposal');
        li.appendChild(el('p', 'memory-proposal-target', String(item.target || '')));
        li.appendChild(el('p', 'memory-proposal-text', String(item.text || '')));
        var actions = el('div', 'memory-proposal-actions');
        var approveBtn = el('button', 'btn btn-primary memory-action-btn', 'Approve');
        approveBtn.type = 'button';
        approveBtn.addEventListener('click', function () {
          var id = String(item.id || '');
          proposalAction(
            '/api/memory/proposals/' + encodeURIComponent(id) + '/approve',
            'Approving…',
            'Approved.'
          );
        });
        var rejectBtn = el('button', 'btn btn-secondary memory-action-btn', 'Reject');
        rejectBtn.type = 'button';
        rejectBtn.addEventListener('click', function () {
          var id = String(item.id || '');
          proposalAction(
            '/api/memory/proposals/' + encodeURIComponent(id) + '/reject',
            'Rejecting…',
            'Rejected.'
          );
        });
        actions.appendChild(approveBtn);
        actions.appendChild(rejectBtn);
        li.appendChild(actions);
        ul.appendChild(li);
      })(list[i]);
    }
    pendingMount.appendChild(ul);
    setBusy();
  }

  function mountEnabledShell() {
    root.textContent = '';
    uiMode = 'enabled';
    if (typeof window.dmuxaiIsViewOnly === 'function') {
      viewOnly = !!window.dmuxaiIsViewOnly();
    }

    root.appendChild(el('p', 'memory-popover-title', 'Memory'));
    viewOnlyHintEl = el('p', 'hint panel-view-only', 'View-only mode: start dmuxai --web to save notes or review proposals.');
    viewOnlyHintEl.hidden = !viewOnly;
    root.appendChild(viewOnlyHintEl);
    metaEl = el('p', 'memory-meta');
    root.appendChild(metaEl);

    var controlsWrap = el('div', 'memory-controls settings-group');

    function settingsCopy(label, hint) {
      var copy = el('div', 'settings-row-copy');
      copy.appendChild(el('div', 'settings-row-label', label));
      var hintEl = el('div', 'settings-row-hint', hint);
      hintEl.title = hint;
      copy.appendChild(hintEl);
      return copy;
    }

    var targetRow = el('div', 'settings-row');
    targetRow.appendChild(settingsCopy('Target', 'Where the entry is saved'));
    var targetControl = el('div', 'settings-row-control');
    targetSelect = el('select', 'memory-target-select');
    targetSelect.setAttribute('aria-label', 'Target');
    [
      ['project', 'Project'],
      ['human', 'User (human.md)'],
      ['decision', 'Decision'],
      ['gotcha', 'Gotcha']
    ].forEach(function (pair) {
      var opt = el('option', '', pair[1]);
      opt.value = pair[0];
      targetSelect.appendChild(opt);
    });
    targetSelect.addEventListener('change', onTargetChange);
    targetControl.appendChild(targetSelect);
    targetRow.appendChild(targetControl);
    controlsWrap.appendChild(targetRow);

    nameField = el('div', 'settings-row');
    nameField.appendChild(settingsCopy('Name', 'File name for a decision or gotcha'));
    var nameControl = el('div', 'settings-row-control');
    nameInput = el('input', 'memory-name-input');
    nameInput.type = 'text';
    nameInput.maxLength = 48;
    nameInput.autocomplete = 'off';
    nameInput.setAttribute('aria-label', 'Name');
    nameControl.appendChild(nameInput);
    nameField.appendChild(nameControl);
    nameField.hidden = true;
    controlsWrap.appendChild(nameField);

    var saveRow = el('div', 'settings-row');
    saveRow.appendChild(settingsCopy('Entry', 'One fact per entry'));
    var entryControl = el('div', 'settings-row-control');
    textInput = el('input', 'memory-text-input');
    textInput.type = 'text';
    textInput.maxLength = TEXT_MAX;
    textInput.autocomplete = 'off';
    textInput.setAttribute('aria-label', 'Entry');
    entryControl.appendChild(textInput);
    saveBtn = el('button', 'btn btn-primary memory-action-btn', 'Save');
    saveBtn.type = 'button';
    saveBtn.addEventListener('click', onSaveClick);
    entryControl.appendChild(saveBtn);
    saveRow.appendChild(entryControl);
    controlsWrap.appendChild(saveRow);

    statusEl = el('p', 'memory-status');
    controlsWrap.appendChild(statusEl);
    root.appendChild(controlsWrap);

    pendingMount = el('div', 'memory-pending');
    root.appendChild(pendingMount);

    contextDetails = el('details', 'memory-context-details');
    contextDetails.appendChild(el('summary', '', 'Injected context preview'));
    contextPre = el('pre', 'memory-context-pre');
    contextDetails.appendChild(contextPre);
    root.appendChild(contextDetails);

    onTargetChange();
    syncViewOnlyState();
  }

  function onSaveClick() {
    if (viewOnly) { return; }
    var text = textInput ? textInput.value.trim() : '';
    if (!text) {
      setStatus('Entry is empty', true);
      return;
    }
    var target;
    try {
      target = buildTarget();
    } catch (err) {
      setStatus(err.message, true);
      return;
    }
    setStatus('Saving…', false);
    withRequest(
      api('POST', '/api/memory/save', { text: text, target: target })
        .then(function (payload) {
          if (payload && payload.message) {
            setStatus(String(payload.message), false);
          }
          if (textInput) { textInput.value = ''; }
          return refresh();
        })
        .catch(function (err) {
          setStatus(err.message, true);
        })
    );
  }

  function applyEnabledData(data) {
    var project = String(data.project || '');
    state.project = project;
    state.projectTarget = 'projects/' + project + '.md';
    state.context = String(data.context || '');
    state.pending = Array.isArray(data.pending) ? data.pending : [];

    if (metaEl) {
      metaEl.textContent = 'Project: ' + project + ' · dir: ' + String(data.dir || '');
    }
    fillPendingList(state.pending);
    if (contextPre) {
      contextPre.textContent = state.context || '(empty)';
    }
  }

  function refresh() {
    return api('GET', '/api/memory')
      .then(function (data) {
        if (!data || data.enabled !== true) {
          if (uiMode !== 'disabled') {
            renderMemoryOff();
          }
          updateBadge(false);
          return;
        }
        if (uiMode !== 'enabled') {
          mountEnabledShell();
        }
        updateBadge(true);
        applyEnabledData(data);
      })
      .catch(function (err) {
        if (err.status === 401) {
          if (uiMode !== 'enabled') {
            renderNoToken();
          }
          setStatus('Unauthorized — open the dashboard URL with ?token=…', true);
          return;
        }
        setStatus(err.message, true);
      });
  }

  function tickRefresh() {
    if (document.hidden) { return; }
    refresh();
  }

  function start() {
    refresh();
    if (refreshTimer) { window.clearInterval(refreshTimer); }
    refreshTimer = window.setInterval(tickRefresh, REFRESH_MS);
  }

  document.addEventListener('dmuxai:snapshot', function (ev) {
    var snap = ev && ev.detail;
    var next = !!(snap && String(snap.source || '') === 'files');
    if (next !== viewOnly) {
      viewOnly = next;
      syncViewOnlyState();
    }
  });

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', start);
  } else {
    start();
  }
})();
