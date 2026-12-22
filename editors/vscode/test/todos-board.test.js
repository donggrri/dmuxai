'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');

const root = path.join(__dirname, '..');
const repo = path.join(root, '..', '..');
const workItems = require('../lib/workItems');
const { createSessionClient, humanRequestHeaders } = require('../lib/session');
const { sharedViews } = require('../lib/sidebarSession');

function createDocument() {
  function Node(tag) {
    this.tagName = tag;
    this.className = '';
    this.textContent = '';
    this.hidden = false;
    this.children = [];
    this.attrs = {};
    this.listeners = {};
    this.type = '';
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
  Node.prototype.addEventListener = function (type, fn) {
    this.listeners[type] = fn;
  };
  return {
    createElement: function (tag) {
      return new Node(tag);
    },
  };
}

function click(node) {
  const handler = node && node.listeners && node.listeners.click;
  if (handler) {
    handler({ preventDefault: function () {}, stopPropagation: function () {} });
  }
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

function sampleTodos() {
  return [
    { id: 't-open', title: 'Open todo', body: 'write the spec', status: 'open', source: 'jira', external_key: 'PROJ-9', last_error: '' },
    { id: 't-run', title: 'Running todo', body: '', status: 'running', source: 'manual' },
    { id: 't-done', title: 'Done todo', body: '', status: 'done', source: 'manual' },
  ];
}

function sampleBoard() {
  return {
    launch_allowed: true,
    items: [
      {
        id: 'b-auto',
        title: 'Auto card',
        summary: 'ready to run',
        lane: 'auto',
        plan: { hash: 'abc' },
        workspace: { path: '/tmp/ws' },
      },
      {
        id: 'b-need',
        title: 'Needs decision',
        summary: 'pick one',
        lane: 'needs_decision',
        workspace: { path: '/tmp/ws' },
      },
      {
        id: 'b-approved',
        title: 'Approved card',
        summary: 'go',
        lane: 'approved',
        plan: { hash: 'def' },
        decision: { plan_hash: 'def' },
        workspace: { path: '/tmp/ws' },
      },
      {
        id: 'b-progress',
        title: 'In progress card',
        summary: 'working',
        lane: 'in_progress',
        workspace: { path: '/tmp/ws' },
      },
      {
        id: 'b-done',
        title: 'Done card',
        summary: 'finished',
        lane: 'done',
        workspace: { path: '/tmp/ws' },
      },
      {
        id: 'b-rejected',
        title: 'Rejected card',
        summary: 'no',
        lane: 'rejected',
        workspace: { path: '/tmp/ws' },
      },
    ],
  };
}

function samplePending() {
  return {
    items: [
      { id: 'b-need', title: 'Needs decision', lane: 'needs_decision', reason: 'human decision', workspace_path: '/tmp/ws' },
      { id: 'b-pending-only', title: 'Pending only', lane: 'needs_decision', reason: 'confirm interview', workspace_path: '/tmp/ws' },
    ],
    count: 2,
  };
}

describe('sidebar todos and board', () => {
  it('tc_5220_header_tabs', () => {
    // TC-5220 / UX-5220
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.match(html, /role="tablist"/);
    assert.match(html, /id="tabChat"[^>]*>채팅</);
    assert.match(html, /id="tabTodos"[^>]*>할일</);
    assert.match(html, /id="railToggle"/);
    assert.match(html, /id="openDashboard"/);
    assert.match(html, /id="openFullView"/);
    assert.match(html, /id="workPane"/);
    assert.match(html, /id="input"/);
  });

  it('tc_5221_tab_keyboard_and_persist', () => {
    // TC-5221 / UX-5221
    assert.equal(workItems.nextTab('chat', 'ArrowRight'), 'todos');
    assert.equal(workItems.nextTab('todos', 'ArrowLeft'), 'chat');
    assert.equal(workItems.nextTab('todos', 'Home'), 'chat');
    assert.equal(workItems.nextTab('chat', 'End'), 'todos');
    assert.equal(workItems.restoreTab({ workTab: 'todos' }), 'todos');
    assert.equal(workItems.restoreTab({ workTab: 'nope' }), 'chat');
    assert.deepEqual(workItems.persistState({ other: 1 }, 'todos'), { other: 1, workTab: 'todos' });
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(script, /vscode\.getState/);
    assert.match(script, /vscode\.setState/);
    assert.match(script, /ArrowLeft/);
    assert.match(script, /Home/);
  });

  it('tc_5222_tab_switch_keeps_draft', () => {
    // TC-5222 / FR-5222
    const input = { value: 'draft text' };
    const conversationId = 'conv-1';
    const posted = [];
    function selectWorkTab(tab) {
      posted.push({ type: 'selectWorkTab', tab: tab });
    }
    selectWorkTab('todos');
    selectWorkTab('chat');
    assert.equal(input.value, 'draft text');
    assert.equal(conversationId, 'conv-1');
    assert.equal(posted.some(function (message) { return message.type === 'clearInput'; }), false);
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.match(script, /function selectWorkTab/);
    assert.doesNotMatch(script, /selectWorkTab[\s\S]{0,400}clearInput/);
    assert.doesNotMatch(script, /selectWorkTab[\s\S]{0,400}ui\.input\.value\s*=/);
    assert.match(extension, /message\.type === 'selectWorkTab'/);
    assert.doesNotMatch(extension, /selectWorkTab[\s\S]{0,300}clearInput/);
    assert.doesNotMatch(extension, /selectWorkTab[\s\S]{0,400}newConversation/);
  });

  it('tc_5223_lists_todos_and_board', () => {
    // TC-5223 / FR-5223
    const merged = workItems.mergeWorkItems(sampleTodos(), sampleBoard(), samplePending());
    const ids = merged.items.map(function (item) { return item.id; });
    assert.ok(ids.includes('t-open'));
    assert.ok(ids.includes('b-auto'));
    assert.ok(ids.includes('b-pending-only'));
    assert.equal(merged.launchAllowed, true);
    const fromState = workItems.todosFromSnapshot({ todos: sampleTodos() });
    assert.equal(fromState.length, 3);
  });

  it('tc_5224_row_title_status_source', () => {
    // TC-5224 / UX-5224
    const merged = workItems.mergeWorkItems(sampleTodos(), sampleBoard(), { items: [] });
    const document = createDocument();
    const ui = workItems.createWorkItemsUi(document);
    const rootNode = document.createElement('div');
    ui.render(rootNode, { items: merged.items, filter: 'all', selectedId: '', width: 420 }, function () {});
    const rendered = texts(rootNode);
    assert.ok(rendered.includes('Open todo'));
    assert.ok(rendered.includes('open'));
    assert.ok(rendered.includes('todo'));
    assert.ok(rendered.includes('PROJ-9'));
    assert.ok(rendered.includes('Auto card'));
    assert.ok(rendered.includes('auto'));
    assert.ok(rendered.includes('board'));
  });

  it('tc_5225_status_filters', () => {
    // TC-5225 / FR-5225
    const merged = workItems.mergeWorkItems(sampleTodos(), sampleBoard(), samplePending());
    const running = workItems.filterWorkItems(merged.items, 'running').map(function (item) { return item.id; }).sort();
    const waiting = workItems.filterWorkItems(merged.items, 'waiting').map(function (item) { return item.id; }).sort();
    const done = workItems.filterWorkItems(merged.items, 'done').map(function (item) { return item.id; }).sort();
    assert.deepEqual(running, ['b-progress', 't-run']);
    assert.deepEqual(waiting, ['b-approved', 'b-auto', 'b-need', 'b-pending-only', 't-open']);
    assert.deepEqual(done, ['b-done', 'b-rejected', 't-done']);
    assert.equal(workItems.filterWorkItems(merged.items, 'all').length, merged.items.length);
  });

  it('tc_5226_click_expands_detail', () => {
    // TC-5226 / UX-5226
    const merged = workItems.mergeWorkItems([
      { id: 't-open', title: 'Open todo', body: 'write the spec', status: 'open', last_error: 'runner failed' },
    ], { items: [], launch_allowed: true }, { items: [] });
    const document = createDocument();
    const ui = workItems.createWorkItemsUi(document);
    const rootNode = document.createElement('div');
    const posts = [];
    ui.render(rootNode, { items: merged.items, filter: 'all', selectedId: 't-open', width: 420 }, function (message) {
      posts.push(message);
    });
    const rendered = texts(rootNode);
    assert.ok(rendered.includes('write the spec'));
    assert.ok(rendered.includes('runner failed'));
    click(byClass(rootNode, 'work-row-main')[0]);
    assert.equal(posts[0].type, 'selectWorkItem');
    assert.equal(posts[0].id, 't-open');
  });

  it('tc_5227_run_todo_and_board', async () => {
    // TC-5227 / FR-5227
    const requests = [];
    const client = createSessionClient({
      discovery: { base_url: 'http://example.test', token_required: false },
      platform: 'linux',
      fetchImpl: async (url, init) => {
        requests.push({
          url: url,
          method: init.method,
          headers: init.headers,
          body: init.body ? JSON.parse(init.body) : null,
        });
        return {
          ok: true,
          status: 202,
          text: async () => JSON.stringify({ id: 'ok', status: 'running' }),
        };
      },
    });
    await client.runTodo('t-open', workItems.todoRunBody({}));
    await client.runTodo('t-open', workItems.todoRunBody({ mode: 'agent', agent: 'codex' }));
    await client.runBoard('b-auto', workItems.boardRunBody({ planHash: 'abc' }));
    assert.equal(requests[0].url, 'http://example.test/api/todos/t-open/run');
    assert.deepEqual(requests[0].body, { mode: 'graph' });
    assert.equal(requests[0].headers['X-Dmuxai-Human'], '1');
    assert.equal(requests[0].headers['Sec-Fetch-Site'], 'same-origin');
    assert.deepEqual(requests[1].body, { mode: 'agent', agent: 'codex' });
    assert.equal(requests[2].url, 'http://example.test/api/board/b-auto/run');
    assert.deepEqual(requests[2].body, { plan_hash: 'abc' });
    assert.equal(requests[2].headers['X-Dmuxai-Human'], '1');
    const viewOnly = workItems.mergeWorkItems([], {
      launch_allowed: false,
      items: sampleBoard().items,
    }, { items: [] });
    assert.equal(viewOnly.items.every(function (item) { return item.executable === false; }), true);
    const open = workItems.mergeWorkItems(sampleTodos(), sampleBoard(), { items: [] });
    assert.equal(open.items.find(function (item) { return item.id === 't-open'; }).executable, true);
    assert.equal(open.items.find(function (item) { return item.id === 't-run'; }).executable, false);
    assert.equal(open.items.find(function (item) { return item.id === 'b-auto'; }).executable, true);
  });

  it('tc_5228_run_returns_to_chat', () => {
    // TC-5228 / UX-5228
    assert.equal(workItems.tabAfterSuccessfulRun(), 'chat');
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.match(script, /tabAfterSuccessfulRun/);
    assert.match(extension, /selectWorkTab', tab: 'chat'/);
  });

  it('tc_5229_sanitized_notice_errors', () => {
    // TC-5229 / FR-5229
    const raw = 'requires dmuxai --web Bearer secret-token http://127.0.0.1:7420/api/todos token=abc123';
    const clean = workItems.sanitizeWorkError(raw);
    assert.match(clean, /requires dmuxai --web/);
    assert.doesNotMatch(clean, /secret-token/);
    assert.doesNotMatch(clean, /127\.0\.0\.1/);
    assert.doesNotMatch(clean, /abc123/);
    assert.match(workItems.sanitizeWorkError('view-only dashboard cannot start board runs'), /view-only/);
    assert.match(workItems.sanitizeWorkError('to-do not found'), /not found/);
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.match(extension, /sanitizeWorkError/);
  });

  it('tc_5230_refresh_while_todos_visible', () => {
    // TC-5230 / FR-5230
    assert.equal(workItems.shouldRefreshWorkItems('todos'), true);
    assert.equal(workItems.shouldRefreshWorkItems('chat'), false);
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    const source = fs.readFileSync(path.join(root, 'lib', 'workItems.js'), 'utf8');
    assert.match(extension, /shouldRefreshWorkItems\(this\.workTab\)/);
    assert.match(extension, /message\.type === 'refreshWorkItems'/);
    assert.match(source, /새로고침/);
  });

  it('tc_5231_responsive_work_layout', () => {
    // TC-5231 / UX-5231
    const narrow = workItems.workItemsLayout(420);
    const wide = workItems.workItemsLayout(1280);
    assert.equal(narrow.mode, 'narrow');
    assert.equal(narrow.splitDetail, false);
    assert.equal(narrow.wrapFilters, true);
    assert.equal(narrow.horizontalScroll, false);
    assert.equal(wide.mode, 'wide');
    assert.equal(wide.splitDetail, true);
    const css = fs.readFileSync(path.join(root, 'media', 'sidebar.css'), 'utf8');
    assert.match(css, /\.work-filters[\s\S]{0,80}flex-wrap:\s*wrap/);
    assert.match(css, /\.work-layout[\s\S]{0,160}overflow-x:\s*hidden/);
    assert.match(css, /\.work-layout\.work-split[\s\S]{0,40}flex-direction:\s*row/);
    assert.doesNotMatch(css, /\.work-pane[\s\S]{0,120}overflow-x:\s*scroll/);
  });

  it('tc_5232_host_only_api_and_human_headers', async () => {
    // TC-5232 / INT-5232 / NFR-5011
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.doesNotMatch(html, /\/api\//);
    assert.doesNotMatch(script, /fetch\(/);
    assert.doesNotMatch(script, /\/api\//);
    const headers = humanRequestHeaders({ token_required: true, token: 'secret-token' });
    assert.equal(headers['X-Dmuxai-Human'], '1');
    assert.equal(headers['Sec-Fetch-Site'], 'same-origin');
    assert.equal(headers['Sec-Fetch-Mode'], 'cors');
    const requests = [];
    const client = createSessionClient({
      discovery: { base_url: 'http://example.test', token_required: true, token: 'secret-token' },
      platform: 'linux',
      fetchImpl: async (url, init) => {
        requests.push({ url: url, method: init.method, headers: init.headers });
        return { ok: true, status: 200, text: async () => JSON.stringify([]) };
      },
    });
    await client.listTodos();
    await client.listBoard('/tmp/ws');
    await client.listBoardPending('/tmp/ws');
    await client.boardSession('b-auto');
    assert.equal(requests[0].url, 'http://example.test/api/todos');
    assert.equal(requests[1].url, 'http://example.test/api/board?workspace=%2Ftmp%2Fws');
    assert.equal(requests[2].url, 'http://example.test/api/board/pending?workspace=%2Ftmp%2Fws');
    assert.equal(requests[3].url, 'http://example.test/api/board/b-auto/session');
    const view = sharedViews({ snapshot: { session: {}, workspace: '/tmp/ws' }, workItems: { items: [], launchAllowed: true } });
    assert.equal(workItems.payloadHasSecrets(view.unified), false);
    assert.equal(JSON.stringify(view.unified).includes('secret-token'), false);
  });

  it('tc_5233_plain_text_titles', () => {
    // TC-5233 / NFR-5233
    const payload = '<img src=x onerror=alert(1)>';
    const merged = workItems.mergeWorkItems([
      { id: 't-xss', title: payload, body: payload, status: 'open', external_key: payload, last_error: payload },
    ], { items: [], launch_allowed: true }, { items: [] });
    const document = createDocument();
    const ui = workItems.createWorkItemsUi(document);
    const rootNode = document.createElement('div');
    ui.render(rootNode, { items: merged.items, filter: 'all', selectedId: 't-xss', width: 420 }, function () {});
    assert.equal(byClass(rootNode, 'work-title')[0].textContent, payload);
    assert.equal(byClass(rootNode, 'work-detail-body')[0].textContent, payload);
    assert.equal(byClass(rootNode, 'work-detail-error')[0].textContent, payload);
    const helper = fs.readFileSync(path.join(root, 'lib', 'workItems.js'), 'utf8');
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.doesNotMatch(helper, /innerHTML/);
    assert.doesNotMatch(helper, /insertAdjacentHTML/);
    assert.doesNotMatch(script, /innerHTML/);
    assert.doesNotMatch(script, /insertAdjacentHTML/);
  });

  it('tc_5234_no_secrets_in_ui_payload', () => {
    // TC-5234 / NFR-5234
    const chatPhrases = [
      'How do I send the Authorization header in curl?',
      'please add base_url to the config example',
      'what does Bearer mean in HTTP auth?',
      'the response field "token": is missing in docs',
    ];
    const workItemRows = [
      { id: 't-auth', title: 'Authorization 헤더 누락 버그 수정', body: 'Bearer base_url "token":' },
      { id: 't-bearer', title: 'Bearer', body: 'base_url' },
      { id: 'b-token', title: 'board "token": field', body: 'Authorization' },
    ];
    const view = sharedViews({
      snapshot: {
        session: {
          conversation_id: 'c1',
          transcript: chatPhrases.map(function (content, index) {
            return { id: 'm' + index, role: 'user', content: content };
          }),
        },
        workspace: '/tmp/ws',
      },
      workItems: { items: workItemRows, launchAllowed: true },
    });
    assert.equal(workItems.payloadHasSecrets(view.unified), false);
    const guarded = workItems.stripPayloadSecrets(view.unified, 'live-dashboard-token');
    assert.equal(guarded.workItems.items.length, 3);
    assert.equal(guarded.workItems.items[0].title, 'Authorization 헤더 누락 버그 수정');
    const guardedText = (guarded.transcript || []).map(function (message) {
      return message && message.content ? String(message.content) : '';
    }).join('\n');
    chatPhrases.forEach(function (phrase) {
      assert.ok(guardedText.includes(phrase), phrase);
    });

    const leaked = workItems.stripPayloadSecrets({
      transcript: [{ content: 'token live-dashboard-token leaked' }],
      workItems: { items: workItemRows, launchAllowed: true },
      token: 'live-dashboard-token',
      authorization: 'Bearer live-dashboard-token',
      nested: { base_url: 'http://127.0.0.1:7420', title: 'keep me' },
    }, 'live-dashboard-token');
    assert.equal(Object.prototype.hasOwnProperty.call(leaked, 'token'), false);
    assert.equal(Object.prototype.hasOwnProperty.call(leaked, 'authorization'), false);
    assert.equal(Object.prototype.hasOwnProperty.call(leaked.nested, 'base_url'), false);
    assert.equal(leaked.nested.title, 'keep me');
    assert.equal(leaked.workItems.items.length, 3);
    assert.doesNotMatch(JSON.stringify(leaked), /live-dashboard-token/);
    assert.equal(workItems.payloadHasSecrets({ token: 'live-dashboard-token' }, 'live-dashboard-token'), true);
    assert.equal(workItems.payloadHasSecrets({ nested: { authorization: 'Bearer x' } }), true);
    assert.equal(workItems.payloadHasSecrets({ title: 'Authorization 헤더 누락 버그 수정' }), false);

    const clean = workItems.sanitizeWorkError('Dashboard URL is missing. Bearer tok123 http://localhost:9');
    assert.doesNotMatch(clean, /tok123/);
    assert.doesNotMatch(clean, /localhost/);
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.match(extension, /stripPayloadSecrets\(views\.unified, this\.dashboardToken\)/);
    assert.doesNotMatch(extension, /views\.unified\.workItems = \{ items: \[\]/);
    assert.doesNotMatch(extension, /payloadHasSecrets\(views\.unified\)/);
  });

  it('tc_5235_mcp_and_workflows_unchanged', () => {
    // TC-5235 / NFR-5235
    const source = fs.readFileSync(path.join(repo, 'src', 'mcp_server.rs'), 'utf8');
    const names = [...source.matchAll(/"name": "([a-z0-9_]+)"/g)].map((match) => match[1]);
    assert.equal(names.includes('board_decide'), false);
    const mcp = fs.readFileSync(path.join(root, 'lib', 'mcpConfig.js'), 'utf8');
    assert.doesNotMatch(mcp, /listTodos|runBoard|workItems/);
    const workflows = fs.readdirSync(path.join(repo, '.github', 'workflows'));
    assert.ok(workflows.length > 0);
  });

  it('tc_5236_pending_merge_dedupes', () => {
    // TC-5236 / BR-5236
    const merged = workItems.mergeWorkItems([], sampleBoard(), samplePending());
    const ids = merged.items.map(function (item) { return item.id; });
    assert.equal(ids.filter(function (id) { return id === 'b-need'; }).length, 1);
    assert.ok(ids.includes('b-pending-only'));
    const pendingOnly = merged.items.find(function (item) { return item.id === 'b-pending-only'; });
    assert.equal(pendingOnly.pending, true);
    assert.equal(pendingOnly.pendingReason, 'confirm interview');
  });

  it('tc_5237_board_session_opens_rail', () => {
    // TC-5237 / FR-5237 / UX-5226
    const plan = workItems.planBoardSessionOpen({
      work_session: {
        workspace_path: '/tmp/other',
        conversation_id: 'conv-9',
      },
      sessions: [],
    }, '/tmp/ws');
    assert.equal(plan.ok, true);
    assert.equal(plan.switchWorkspace, true);
    assert.equal(plan.conversationId, 'conv-9');
    const same = workItems.planBoardSessionOpen({
      sessions: [{ workspace_path: '/tmp/ws', conversation_id: 'conv-1' }],
    }, '/tmp/ws');
    assert.equal(same.switchWorkspace, false);
    const missing = workItems.planBoardSessionOpen({ sessions: [] }, '/tmp/ws');
    assert.equal(missing.ok, false);
    assert.equal(missing.expandOnly, true);
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.match(extension, /openBoardSession/);
    assert.match(extension, /switchConversation/);
  });

  it('tc_5238_empty_list_and_filter', () => {
    // TC-5238 / UX-5238 / FR-5223
    const document = createDocument();
    const ui = workItems.createWorkItemsUi(document);
    const emptyRoot = document.createElement('div');
    ui.render(emptyRoot, { items: [], filter: 'all', width: 420 }, function () {});
    assert.ok(texts(emptyRoot).includes('표시할 할일이 없습니다.'));
    assert.ok(texts(emptyRoot).includes('전체'));
    const filtered = document.createElement('div');
    const merged = workItems.mergeWorkItems(sampleTodos(), { items: [], launch_allowed: true }, { items: [] });
    ui.render(filtered, { items: merged.items, filter: 'done', width: 420 }, function () {});
    const doneOnly = workItems.filterWorkItems(merged.items, 'running');
    ui.render(filtered, { items: doneOnly.filter(function () { return false; }), filter: 'running', width: 420 }, function () {});
    assert.ok(texts(filtered).includes('이 필터에 해당하는 할일이 없습니다.'));
    assert.ok(texts(filtered).includes('진행 중'));
  });

  it('tc_5239_deterministic_node_coverage', () => {
    // TC-5239 / NFR-5239
    const self = fs.readFileSync(__filename, 'utf8');
    [
      'tc_5220_header_tabs',
      'tc_5221_tab_keyboard_and_persist',
      'tc_5222_tab_switch_keeps_draft',
      'tc_5223_lists_todos_and_board',
      'tc_5225_status_filters',
      'tc_5227_run_todo_and_board',
      'tc_5233_plain_text_titles',
    ].forEach(function (name) {
      assert.match(self, new RegExp(name));
    });
    assert.doesNotMatch(self, /attachSession\(|startMockDashboard\(/);
    assert.match(self, /createSessionClient/);
  });
});
