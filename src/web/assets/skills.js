'use strict';

// SPEC-stage-skills UX-1500: stage -> skill map in the dashboard.
(function () {
  var apiUrl = window.dmuxaiApiUrl || function (p) { return p; };
  var TOKEN_KEY = 'dmuxai.token';
  var token = (function () {
    var fromQuery = new URLSearchParams(location.search).get('token');
    if (fromQuery) { return fromQuery; }
    try { return window.sessionStorage.getItem(TOKEN_KEY); } catch (err) { return null; }
  })();

  function el(tag, className, text) {
    var node = document.createElement(tag);
    if (className) { node.className = className; }
    if (text !== undefined) { node.textContent = text; }
    return node;
  }

  function api(method, path, body, human) {
    var headers = { 'X-Dmuxai-Client': '1' };
    // FR-3762: approvals are human-only; sent from a click handler only.
    if (human === true) { headers['X-Dmuxai-Human'] = '1'; }
    if (token) { headers.Authorization = 'Bearer ' + token; }
    var init = { method: method, headers: headers, cache: 'no-store' };
    if (body !== undefined) {
      headers['Content-Type'] = 'application/json';
      init.body = JSON.stringify(body);
    }
    return fetch(apiUrl(path), init).then(function (res) {
      return res.json().catch(function () { return null; }).then(function (payload) {
        if (!res.ok) {
          throw new Error(payload && payload.error ? payload.error : 'HTTP ' + res.status);
        }
        return payload;
      });
    });
  }

  var toggle = document.getElementById('skills-toggle');
  var root = document.getElementById('skills-popover');
  if (!toggle || !root) { return; }

  var viewOnly = typeof window.dmuxaiIsViewOnly === 'function' ? !!window.dmuxaiIsViewOnly() : false;
  var lastData = null;
  var lastError = null;

  function currentViewOnly() {
    if (typeof window.dmuxaiIsViewOnly === 'function') {
      viewOnly = !!window.dmuxaiIsViewOnly();
    }
    return viewOnly;
  }

  function statusFor(rows, stage, skill) {
    for (var i = 0; i < rows.length; i++) {
      if (rows[i].stage === stage && rows[i].skill === skill) { return rows[i]; }
    }
    return null;
  }

  function render(data, error) {
    lastData = data;
    lastError = error;
    var ro = currentViewOnly();
    root.replaceChildren();
    var heading = el('div', 'skills-title-row');
    heading.appendChild(el('h2', 'memory-title', 'Stage skills'));
    var help = 'Git sources: dmuxai skills sync, then /skills approve <source>. Changes apply to the next prompt.';
    var info = el('span', 'settings-info', 'i');
    info.title = help;
    info.setAttribute('aria-label', help);
    info.tabIndex = 0;
    heading.appendChild(info);
    root.appendChild(heading);
    if (ro) {
      root.appendChild(el('p', 'hint panel-view-only', 'View-only mode: start dmuxai --web to edit stage skills.'));
    }
    if (error) { root.appendChild(el('p', 'memory-error', error)); }
    var rows = (data && data.rows) || [];
    var stages = (data && data.stages) || [];
    var hasConfigured = stages.some(function (entry) {
      return Array.isArray(entry.skills) && entry.skills.length > 0;
    });
    if (!error && !hasConfigured) {
      root.appendChild(el(
        'p',
        'hint skills-empty',
        'No [stages] skills are configured in dmuxai.toml. Built-in skills such as grilling are always active.'
      ));
    }
    var table = el('table', 'skills-table');
    var head = el('tr');
    ['Stage', 'Skills (comma separated)', 'Status', ''].forEach(function (t) { head.appendChild(el('th', '', t)); });
    table.appendChild(head);
    rows.filter(function (r) { return r.readonly || r.source === 'builtin'; }).forEach(function (r) {
      var tr = el('tr', 'skills-row-builtin');
      tr.dataset.source = r.source || 'builtin';
      tr.appendChild(el('td', 'skills-stage', r.stage));
      var tdSkill = el('td', 'skills-builtin-name');
      tdSkill.appendChild(document.createTextNode(r.skill + ' '));
      tdSkill.appendChild(el('span', 'skills-source-badge', r.source || 'builtin'));
      tr.appendChild(tdSkill);
      var st = r.status + (r.origin ? ' (' + r.origin + ')' : '');
      tr.appendChild(el('td', 'skills-status', st));
      tr.appendChild(el('td', 'skills-actions', ''));
      table.appendChild(tr);
    });
    stages.forEach(function (entry) {
      var tr = el('tr');
      tr.appendChild(el('td', 'skills-stage', entry.stage));
      var input = el('input', 'skills-input');
      input.type = 'text';
      input.value = (entry.skills || []).join(', ');
      input.disabled = ro;
      input.setAttribute('aria-label', 'Skills for ' + entry.stage);
      var tdIn = el('td');
      tdIn.appendChild(input);
      tr.appendChild(tdIn);
      var status = (entry.skills || []).map(function (skill) {
        var row = statusFor(rows, entry.stage, skill);
        return skill + ': ' + (row ? row.status : '?') + (row && row.origin ? ' (' + row.origin + ')' : '');
      }).join('; ');
      tr.appendChild(el('td', 'skills-status', status));
      var save = el('button', 'btn btn-secondary', 'Save');
      save.type = 'button';
      save.disabled = ro;
      save.addEventListener('click', function () {
        if (currentViewOnly()) { return; }
        var list = input.value.split(',').map(function (s) { return s.trim(); }).filter(Boolean);
        if (!window.confirm('Write [stages.' + entry.stage + '] skills = [' + list.join(', ') + '] to dmuxai.toml?')) { return; }
        api('POST', '/api/skills', { stage: entry.stage, skills: list })
          .then(function (d) { render(d, null); })
          .catch(function (err) { render(data, String(err.message || err)); });
      });
      var tdBtn = el('td');
      tdBtn.appendChild(save);
      tr.appendChild(tdBtn);
      table.appendChild(tr);
    });
    var group = el('div', 'skills-group settings-group');
    group.appendChild(table);
    root.appendChild(group);
    rows.filter(function (r) { return r.status === 'needs approval'; }).forEach(function (r) {
      var line = el('p', 'skills-approve');
      line.appendChild(document.createTextNode(r.skill + ': pinned commit changed or new. '));
      var btn = el('button', 'btn btn-primary', 'Approve ' + r.skill);
      btn.type = 'button';
      btn.disabled = ro;
      btn.addEventListener('click', function () {
        if (currentViewOnly()) { return; }
        if (!window.confirm('Approve the pinned commit of ' + r.skill + '? Its SKILL.md will be sent to agents.')) { return; }
        api('POST', '/api/skills/approve', { source: r.skill }, true)
          .then(function (d) { render(d, null); })
          .catch(function (err) { render(data, String(err.message || err)); });
      });
      line.appendChild(btn);
      root.appendChild(line);
    });
  }

  function load() {
    api('GET', '/api/skills').then(function (d) { render(d, null); })
      .catch(function (err) { render(null, String(err.message || err)); });
  }

  function setOpen(open) {
    root.hidden = !open;
    toggle.setAttribute('aria-expanded', open ? 'true' : 'false');
    toggle.setAttribute('aria-pressed', open ? 'true' : 'false');
    toggle.classList.toggle('active', open);
    document.dispatchEvent(new CustomEvent('dmuxai:skills-popover', { detail: { open: open } }));
  }

  // The top bar Chat button (app.js) closes this popover and reads its state.
  window.dmuxaiCloseSkills = function () { if (!root.hidden) { setOpen(false); } };
  window.dmuxaiSkillsOpen = function () { return !root.hidden; };

  toggle.addEventListener('click', function () {
    var open = root.hidden;
    setOpen(open);
    if (open) { load(); root.focus(); }
  });
  document.addEventListener('dmuxai:snapshot', function (ev) {
    var snap = ev && ev.detail;
    var next = !!(snap && String(snap.source || '') === 'files');
    if (next !== viewOnly) {
      viewOnly = next;
      if (!root.hidden && lastData !== null) { render(lastData, lastError); }
    }
  });
  document.addEventListener('keydown', function (event) {
    if (event.key === 'Escape' && !root.hidden) {
      setOpen(false);
    }
  });
})();
