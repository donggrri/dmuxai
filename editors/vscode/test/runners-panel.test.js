'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const http = require('http');
const path = require('path');

const root = path.join(__dirname, '..');
const repo = path.join(root, '..', '..');
const { createSessionClient, humanRequestHeaders } = require('../lib/session');
const {
  sanitizeRunnerRow,
  sanitizeRunnersPayload,
  overlayAgents,
  disabledSelectedNotice,
  createRunnersPanel,
  createRunnersController,
} = require('../lib/runnersPanel');

function createDocument() {
  function Node(tag) {
    this.tagName = tag;
    this.className = '';
    this.textContent = '';
    this.hidden = false;
    this.disabled = false;
    this.checked = false;
    this.type = '';
    this.children = [];
    this.attrs = {};
    this.listeners = {};
  }
  Object.defineProperty(Node.prototype, 'firstChild', {
    get: function () {
      return this.children[0] || null;
    },
  });
  Node.prototype.appendChild = function (child) {
    this.children.push(child);
    return child;
  };
  Node.prototype.removeChild = function (child) {
    const index = this.children.indexOf(child);
    if (index >= 0) {
      this.children.splice(index, 1);
    }
    return child;
  };
  Node.prototype.setAttribute = function (name, value) {
    this.attrs[name] = String(value);
  };
  Node.prototype.removeAttribute = function (name) {
    delete this.attrs[name];
  };
  Node.prototype.addEventListener = function (type, fn) {
    this.listeners[type] = fn;
  };
  return {
    createElement: function (tag) {
      return new Node(tag);
    },
  };
}

function byClass(node, className) {
  const found = [];
  if (node && node.className && node.className.split(/\s+/).indexOf(className) !== -1) {
    found.push(node);
  }
  (node && node.children || []).forEach(function (child) {
    byClass(child, className).forEach(function (item) {
      found.push(item);
    });
  });
  return found;
}

function texts(node) {
  const found = [];
  if (node && node.textContent) {
    found.push(node.textContent);
  }
  (node && node.children || []).forEach(function (child) {
    texts(child).forEach(function (text) {
      found.push(text);
    });
  });
  return found;
}

function startMockDashboard(options) {
  const state = {
    urls: [],
    posts: [],
    snapshot: options.snapshot,
    runners: options.runners,
    failEnable: Boolean(options.failEnable),
  };
  const server = http.createServer(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) {
      chunks.push(chunk);
    }
    const raw = Buffer.concat(chunks).toString('utf8');
    const body = raw ? JSON.parse(raw) : null;
    const send = (code, payload) => {
      res.writeHead(code, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify(payload));
    };
    state.urls.push({ method: req.method, url: req.url, headers: req.headers, body: body });
    if (req.headers['x-dmuxai-client'] !== '1') {
      send(403, { error: 'client header required' });
      return;
    }
    if (options.token && req.headers.authorization !== 'Bearer ' + options.token) {
      send(401, { error: 'unauthorized' });
      return;
    }
    if (req.url === '/api/state') {
      send(200, state.snapshot);
      return;
    }
    if (req.url === '/api/runners/status' || req.url === '/api/runners/status?refresh=1') {
      send(200, { ok: true, runners: state.runners });
      return;
    }
    if (req.url === '/api/runners/enabled' && req.method === 'POST') {
      state.posts.push({ body: body, headers: req.headers });
      if (state.failEnable) {
        send(400, { error: 'unknown runner' });
        return;
      }
      const row = Object.assign({}, state.runners.find(function (item) {
        return item.id === body.runner;
      }) || { id: body.runner, label: body.runner }, { enabled: body.enabled });
      state.runners = state.runners.map(function (item) {
        return item.id === row.id ? row : item;
      });
      if (state.snapshot.session && Array.isArray(state.snapshot.session.agents)) {
        state.snapshot.session.agents = state.snapshot.session.agents.map(function (agent) {
          if (agent.id === body.runner) {
            return Object.assign({}, agent, { allowed: body.enabled !== false });
          }
          return agent;
        });
      }
      send(200, { ok: true, runner: row });
      return;
    }
    send(404, { error: 'missing' });
  });
  return new Promise((resolve) => {
    server.listen(0, '127.0.0.1', () => {
      const address = server.address();
      resolve({
        state: state,
        baseUrl: 'http://127.0.0.1:' + address.port,
        close: () => new Promise((done) => server.close(done)),
      });
    });
  });
}

function sampleRunners() {
  return [
    {
      id: 'cursor-agent',
      label: 'Cursor',
      enabled: true,
      installed: true,
      version: '2026.1',
      auth: 'ok',
      hint: '',
      path: '/secret/bin/cursor-agent',
      account: 'd***@example.com',
    },
    {
      id: 'agy',
      label: '',
      enabled: true,
      installed: false,
      version: '',
      auth: 'not_logged_in',
      hint: 'Run agy and sign in',
      error: '',
      sandbox_warning: '',
    },
  ];
}

function sampleSnapshot() {
  return {
    session: {
      conversation_id: 'conv-1',
      selected_agent: 'agy',
      agents: [
        { id: 'cursor-agent', label: 'Cursor', allowed: true, model: 'c1', models: [{ id: 'c1', label: 'c1' }] },
        { id: 'agy', label: 'AGY', allowed: true, model: 'a1', models: [{ id: 'a1', label: 'a1' }] },
      ],
    },
  };
}

describe('cursor sidebar runners panel', () => {
  it('tc_5240_header_runners_button', () => {
    // TC-5240 / UX-5240
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.match(html, /header class="top"/);
    assert.match(html, /id="openRunners"/);
    assert.match(html, />Runners</);
    assert.match(html, /id="openDashboard"/);
    const header = html.slice(html.indexOf('header-actions'), html.indexOf('id="notice"'));
    assert.ok(header.indexOf('openRunners') !== -1);
    assert.ok(header.indexOf('openDashboard') !== -1);
    assert.ok(header.indexOf('openRunners') < header.indexOf('openDashboard'));
    assert.match(html, /id="runnersPanel"/);
  });

  it('tc_5241_close_button_and_escape', () => {
    // TC-5241 / UX-5241
    const document = createDocument();
    const panel = document.createElement('section');
    const ui = createRunnersPanel(document, {
      panel: panel,
      loading: document.createElement('div'),
      error: document.createElement('div'),
      list: document.createElement('div'),
      refresh: document.createElement('button'),
    });
    ui.open();
    assert.equal(ui.isOpen(), true);
    assert.equal(panel.hidden, false);
    ui.close();
    assert.equal(ui.isOpen(), false);
    assert.equal(panel.hidden, true);
    ui.open();
    assert.equal(ui.handleKey({ key: 'Escape' }), true);
    assert.equal(ui.isOpen(), false);
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(script, /runnersClose/);
    assert.match(script, /handleKey/);
  });

  it('tc_5242_status_rows_render', () => {
    // TC-5242 / FR-5242
    const document = createDocument();
    const list = document.createElement('div');
    const ui = createRunnersPanel(document, {
      panel: document.createElement('section'),
      loading: document.createElement('div'),
      error: document.createElement('div'),
      list: list,
      refresh: document.createElement('button'),
    });
    ui.open();
    ui.render({
      loading: false,
      rows: sampleRunners().concat([{
        id: 'codex',
        label: 'Codex',
        enabled: false,
        installed: true,
        version: '1.2.3',
        auth: 'error',
        error: 'probe failed',
        sandbox_warning: 'sandbox degraded',
      }]),
    });
    const rendered = texts(list).join('\n');
    assert.match(rendered, /Cursor/);
    assert.match(rendered, /agy/);
    assert.match(rendered, /설치됨/);
    assert.match(rendered, /설치 안 됨/);
    assert.match(rendered, /로그인됨/);
    assert.match(rendered, /로그인 필요/);
    assert.match(rendered, /2026\.1/);
    assert.match(rendered, /Run agy and sign in/);
    assert.match(rendered, /probe failed/);
    assert.match(rendered, /sandbox degraded/);
    assert.equal(sanitizeRunnerRow({ id: 'agy' }).label, 'agy');
  });

  it('tc_5243_refresh_uses_refresh_query', async () => {
    // TC-5243 / FR-5243
    const mock = await startMockDashboard({
      snapshot: sampleSnapshot(),
      runners: sampleRunners(),
      token: 'tok',
    });
    try {
      const client = createSessionClient({
        discovery: { base_url: mock.baseUrl, token: 'tok', token_required: true },
      });
      const controller = createRunnersController({ client: client });
      const opening = controller.open();
      assert.equal(controller.snapshot().loading, true);
      await opening;
      assert.equal(controller.snapshot().loading, false);
      const refreshing = controller.refresh();
      assert.equal(controller.snapshot().loading, true);
      await refreshing;
      const urls = mock.state.urls.map(function (item) { return item.url; });
      assert.ok(urls.includes('/api/runners/status'));
      assert.ok(urls.includes('/api/runners/status?refresh=1'));
      const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
      assert.match(html, /다시 확인/);
    } finally {
      await mock.close();
    }
  });

  it('tc_5244_toggle_success_and_rollback', async () => {
    // TC-5244 / FR-5244
    const mock = await startMockDashboard({
      snapshot: sampleSnapshot(),
      runners: sampleRunners(),
    });
    try {
      const client = createSessionClient({
        discovery: { base_url: mock.baseUrl, token_required: false },
      });
      const controller = createRunnersController({ client: client });
      await controller.open();
      const pending = controller.setEnabled('agy', false);
      assert.equal(controller.snapshot().pendingId, 'agy');
      const ok = await pending;
      assert.equal(ok.failed, undefined);
      assert.equal(ok.runner.enabled, false);
      assert.equal(controller.snapshot().rows.find(function (row) { return row.id === 'agy'; }).enabled, false);
      assert.deepEqual(mock.state.posts[0].body, { runner: 'agy', enabled: false });

      mock.state.failEnable = true;
      const failed = await controller.setEnabled('agy', true);
      assert.equal(failed.failed, true);
      assert.equal(controller.snapshot().rows.find(function (row) { return row.id === 'agy'; }).enabled, false);
      assert.match(controller.snapshot().error, /unknown runner/);
    } finally {
      await mock.close();
    }
  });

  it('tc_5245_toggle_refreshes_agent_model_dropdowns', async () => {
    // TC-5245 / FR-5245
    const mock = await startMockDashboard({
      snapshot: sampleSnapshot(),
      runners: sampleRunners(),
    });
    try {
      const client = createSessionClient({
        discovery: { base_url: mock.baseUrl, token_required: false },
      });
      const controller = createRunnersController({ client: client });
      await controller.open();
      const result = await controller.setEnabled('agy', false);
      assert.equal(result.session.session.selected_agent, 'agy');
      const agents = overlayAgents(result.session.session.agents, controller.snapshot().rows);
      const agy = agents.find(function (agent) { return agent.id === 'agy'; });
      assert.equal(agy.allowed, false);
      const notice = disabledSelectedNotice('agy', 'agy', false, agents);
      assert.match(notice, /비활성화/);
      assert.equal(disabledSelectedNotice('agy', 'agy', true, agents), '');
      const urls = mock.state.urls.map(function (item) { return item.url; });
      assert.ok(urls.includes('/api/state'));
      const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
      assert.match(script, /agent\.allowed === false/);
      assert.match(script, /runnersNotice/);
    } finally {
      await mock.close();
    }
  });

  it('tc_5246_panel_layout_css', () => {
    // TC-5246 / UX-5246
    const css = fs.readFileSync(path.join(root, 'media', 'sidebar.css'), 'utf8');
    assert.match(css, /\.runners-panel \{[\s\S]*max-width:\s*100%/);
    assert.match(css, /\.runners-panel \{[\s\S]*overflow-x:\s*hidden/);
    assert.match(css, /overflow-wrap:\s*anywhere/);
    assert.match(css, /\.chat-column \{[\s\S]*min-width:\s*0/);
  });

  it('tc_5247_host_routes_runner_api', async () => {
    // TC-5247 / INT-5247
    const mock = await startMockDashboard({
      snapshot: sampleSnapshot(),
      runners: sampleRunners(),
      token: 'secret-token',
    });
    try {
      const client = createSessionClient({
        discovery: { base_url: mock.baseUrl, token: 'secret-token', token_required: true },
      });
      await client.runnersStatus(false);
      await client.setRunnerEnabled('agy', false);
      const post = mock.state.posts[0];
      assert.equal(post.headers['x-dmuxai-human'], '1');
      assert.equal(post.headers['sec-fetch-site'], 'same-origin');
      assert.equal(post.headers['sec-fetch-mode'], 'cors');
      const headers = humanRequestHeaders({ token: 'secret-token' });
      assert.equal(headers['X-Dmuxai-Human'], '1');
      const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
      const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
      assert.doesNotMatch(script, /fetch\(/);
      assert.doesNotMatch(script, /\/api\//);
      assert.doesNotMatch(html, /\/api\//);
      const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
      const session = fs.readFileSync(path.join(root, 'lib', 'session.js'), 'utf8');
      assert.match(extension, /runnersSetEnabled/);
      assert.match(session, /setRunnerEnabled/);
      assert.match(session, /humanRequestHeaders/);
    } finally {
      await mock.close();
    }
  });

  it('tc_5248_xss_safe_dom_rendering', () => {
    // TC-5248 / NFR-5248
    const document = createDocument();
    const list = document.createElement('div');
    const ui = createRunnersPanel(document, {
      panel: document.createElement('section'),
      loading: document.createElement('div'),
      error: document.createElement('div'),
      list: list,
      refresh: document.createElement('button'),
    });
    ui.open();
    const payload = '<img src=x onerror=alert(1)>';
    ui.render({
      rows: [{
        id: 'agy',
        label: payload,
        enabled: true,
        installed: true,
        auth: 'ok',
        hint: payload,
      }],
    });
    const rendered = texts(list).join('\n');
    assert.match(rendered, /<img src=x onerror=alert\(1\)>/);
    const helper = fs.readFileSync(path.join(root, 'lib', 'runnersPanel.js'), 'utf8');
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.equal(helper.includes('innerHTML'), false);
    assert.equal(helper.includes('insertAdjacentHTML'), false);
    assert.equal(script.includes('insertAdjacentHTML'), false);
    assert.doesNotMatch(script, /innerHTML/);
  });

  it('tc_5249_omits_secrets_and_paths', () => {
    // TC-5249 / NFR-5249
    const rows = sanitizeRunnersPayload({
      runners: [{
        id: 'cursor-agent',
        label: 'Cursor',
        enabled: true,
        installed: true,
        auth: 'ok',
        path: '/home/me/.local/bin/cursor-agent',
        account: 'user@example.com',
        hint: 'token=super-secret-token-value',
        error: 'Bearer abc.def.ghi',
      }],
    });
    assert.equal(Object.prototype.hasOwnProperty.call(rows[0], 'path'), false);
    assert.equal(Object.prototype.hasOwnProperty.call(rows[0], 'account'), false);
    assert.doesNotMatch(rows[0].hint, /super-secret-token-value/);
    assert.doesNotMatch(rows[0].error, /abc\.def\.ghi/);
    const document = createDocument();
    const list = document.createElement('div');
    const ui = createRunnersPanel(document, {
      panel: document.createElement('section'),
      loading: document.createElement('div'),
      error: document.createElement('div'),
      list: list,
      refresh: document.createElement('button'),
    });
    ui.open();
    ui.render({ rows: rows });
    const rendered = texts(list).join('\n');
    assert.doesNotMatch(rendered, /\/home\/me\/\.local\/bin/);
    assert.doesNotMatch(rendered, /user@example.com/);
    assert.doesNotMatch(rendered, /super-secret-token-value/);
  });

  it('tc_5250_mcp_and_workflows_unchanged', () => {
    // TC-5250 / NFR-5250
    const mcp = fs.readFileSync(path.join(root, 'lib', 'mcpConfig.js'), 'utf8');
    assert.doesNotMatch(mcp, /runnersSetEnabled|openRunners/);
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.doesNotMatch(extension, /approve_plan/);
    assert.equal(fs.existsSync(path.join(repo, '.cursor', 'mcp.json')), true);
  });
});
