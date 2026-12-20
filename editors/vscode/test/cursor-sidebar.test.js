'use strict';

const { describe, it, before, after } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const http = require('http');
const os = require('os');
const path = require('path');

const root = path.join(__dirname, '..');
const { settingsModel, resolveRuntime, runtimeCommand, windowsDrivePath } = require('../lib/runtime');
const { cursorMcpServer, registerCursorMcp, configAddsApproveTool } = require('../lib/mcpConfig');
const { attachSession } = require('../lib/attach');
const {
  createSessionClient,
  requestHeaders,
  transcriptLines,
  planGate,
} = require('../lib/session');
const { handshake } = require('../lib/mcpClient');

function tempDir() {
  return fs.mkdtempSync(path.join(os.tmpdir(), 'dmuxai-editor-'));
}

function writeDiscovery(workspace, discovery) {
  const dir = path.join(workspace, '.dmuxai');
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, 'web.json'), JSON.stringify(discovery));
}

function startMockDashboard(options) {
  const state = {
    prompts: [],
    commands: [],
    snapshot: options.snapshot,
    busy: false,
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
    if (req.headers['x-dmuxai-client'] !== '1') {
      send(403, { error: 'client header required' });
      return;
    }
    if (options.token && req.headers.authorization !== 'Bearer ' + options.token) {
      send(401, { error: 'unauthorized' });
      return;
    }
    if (req.url === '/api/ping') {
      send(200, { schema: 'dmuxai.dashboard/v1', mode: 'web', pid: 1 });
      return;
    }
    if (req.url === '/api/state') {
      send(200, state.snapshot);
      return;
    }
    if (req.url === '/api/prompt' && req.method === 'POST') {
      state.prompts.push(body);
      state.snapshot.session.transcript.push({
        id: 'm' + state.prompts.length,
        role: 'user',
        content: body.text,
      });
      send(200, { ok: true });
      return;
    }
    if (req.url === '/api/command' && req.method === 'POST') {
      if (state.busy) {
        send(409, { error: 'agent is busy' });
        return;
      }
      state.commands.push(body);
      send(200, { ok: true, session: state.snapshot.session });
      return;
    }
    send(404, { error: 'missing' });
  });
  return new Promise((resolve) => {
    server.listen(0, '127.0.0.1', () => {
      const address = server.address();
      resolve({
        server,
        state,
        baseUrl: 'http://127.0.0.1:' + address.port,
        close: () => new Promise((done) => server.close(done)),
      });
    });
  });
}

function sampleSnapshot() {
  return {
    schema: 'dmuxai.dashboard/v1',
    session: {
      conversation_id: 'conv-1',
      selected_agent: 'codex',
      agents: [
        {
          id: 'codex',
          label: 'Codex',
          model: 'gpt',
          models: [{ id: 'gpt', label: 'gpt' }],
        },
      ],
      transcript: [{ id: 't1', role: 'agent', agent: 'codex', content: 'hello from session' }],
    },
    graph: null,
    turn: { state: 'idle', conversation_id: 'conv-1', since_ms: 1 },
  };
}

describe('cursor sidebar and mcp', () => {
  it('tc_5000_manifest_and_sidebar_markup', () => {
    // TC-5000 / FR-5000
    const manifest = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
    const views = manifest.contributes.views.dmuxai;
    assert.equal(views[0].id, 'dmuxai.chat');
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.match(html, /id="transcript"/);
    assert.match(html, /id="agent"/);
    assert.match(html, /id="model"/);
    assert.match(html, /id="input"/);
    assert.match(html, /id="send"/);
    assert.doesNotMatch(html, /127\.0\.0\.1/);
    assert.doesNotMatch(html, /fetch\(/);
  });

  it('tc_5001_attaches_to_live_dashboard', async () => {
    // TC-5001 / FR-5001
    const workspace = tempDir();
    const mock = await startMockDashboard({ snapshot: sampleSnapshot() });
    writeDiscovery(workspace, { base_url: mock.baseUrl, port: 1, pid: 1, token_required: false });
    let starts = 0;
    const result = await attachSession({
      workspacePath: workspace,
      runtime: 'linux',
      platform: 'linux',
      startDashboard: async () => {
        starts += 1;
        return { ok: true };
      },
    });
    assert.equal(result.ok, true);
    assert.equal(result.started, false);
    assert.equal(result.client.baseUrl, mock.baseUrl);
    assert.equal(starts, 0);
    await mock.close();
  });

  it('tc_5002_starts_dashboard_when_missing', async () => {
    // TC-5002 / FR-5002
    const workspace = tempDir();
    const mock = await startMockDashboard({ snapshot: sampleSnapshot() });
    let starts = 0;
    const result = await attachSession({
      workspacePath: workspace,
      runtime: 'linux',
      platform: 'linux',
      startDashboard: async () => {
        starts += 1;
        writeDiscovery(workspace, { base_url: mock.baseUrl, port: 1, pid: 1, token_required: false });
        return { ok: true };
      },
    });
    assert.equal(result.ok, true);
    assert.equal(result.started, true);
    assert.equal(starts, 1);
    await mock.close();
  });

  it('tc_5003_prompt_and_transcript', async () => {
    // TC-5003 / FR-5003
    const mock = await startMockDashboard({ snapshot: sampleSnapshot() });
    const client = createSessionClient({
      discovery: { base_url: mock.baseUrl, token_required: false },
      platform: 'linux',
    });
    const before = await client.state();
    assert.equal(transcriptLines(before)[0].content, 'hello from session');
    const skipped = await client.prompt('   ');
    assert.equal(skipped.skipped, true);
    assert.equal(mock.state.prompts.length, 0);
    await client.prompt('ship the sidebar', 'codex');
    assert.equal(mock.state.prompts[0].text, 'ship the sidebar');
    const after = await client.state();
    assert.equal(transcriptLines(after).at(-1).content, 'ship the sidebar');
    await mock.close();
  });

  it('tc_5004_session_commands_and_busy', async () => {
    // TC-5004 / FR-5004
    const mock = await startMockDashboard({ snapshot: sampleSnapshot() });
    const client = createSessionClient({
      discovery: { base_url: mock.baseUrl, token_required: false },
      platform: 'linux',
    });
    await client.selectAgent('cursor');
    await client.selectModel('cursor', 'composer');
    await client.cancel();
    await client.newConversation();
    assert.deepEqual(mock.state.commands.map((item) => item.command), [
      'select_agent',
      'select_model',
      'cancel',
      'new_conversation',
    ]);
    mock.state.busy = true;
    await assert.rejects(() => client.cancel(), /agent is busy/);
    assert.equal(transcriptLines(await client.state())[0].content, 'hello from session');
    await mock.close();
  });

  it('tc_5005_plan_decision_from_sidebar', async () => {
    // TC-5005 / FR-5005
    const snapshot = sampleSnapshot();
    snapshot.graph = {
      id: 'plan-abc',
      phase: 'awaiting_approval',
      approval: { rev: 2, steps: [] },
    };
    snapshot.turn = { state: 'awaiting_approval', conversation_id: 'conv-1', since_ms: 1 };
    const mock = await startMockDashboard({ snapshot });
    const client = createSessionClient({
      discovery: { base_url: mock.baseUrl, token_required: false },
      platform: 'linux',
    });
    const gate = planGate(await client.state());
    assert.equal(gate.planId, 'plan-abc');
    assert.equal(gate.revision, 2);
    await client.planDecision(gate.planId, gate.revision, 'approve');
    await assert.rejects(() => client.planDecision(gate.planId, gate.revision, 'edit', '  '), /Edit needs feedback/);
    await client.planDecision(gate.planId, gate.revision, 'reject');
    await assert.rejects(() => client.planDecision('', 2, 'approve'), /Plan id is missing/);
    assert.deepEqual(mock.state.commands.map((item) => item.decision), ['approve', 'reject']);
    await mock.close();
  });

  it('tc_5006_cursor_mcp_config_merge', () => {
    // TC-5006 / INT-5006
    const workspace = tempDir();
    const cursorDir = path.join(workspace, '.cursor');
    fs.mkdirSync(cursorDir);
    fs.writeFileSync(
      path.join(cursorDir, 'mcp.json'),
      JSON.stringify({ mcpServers: { other: { command: 'other-mcp' } } }, null, 2)
    );
    const built = cursorMcpServer({
      runtime: 'linux',
      workspacePath: workspace,
      binary: 'dmuxai',
    });
    assert.equal(built.ok, true);
    const written = registerCursorMcp(workspace, built.server);
    assert.equal(written.ok, true);
    const config = JSON.parse(fs.readFileSync(written.path, 'utf8'));
    assert.equal(config.mcpServers.other.command, 'other-mcp');
    assert.equal(config.mcpServers.dmuxai.command, 'dmuxai');
    assert.deepEqual(config.mcpServers.dmuxai.args, ['mcp']);

    const broken = tempDir();
    fs.mkdirSync(path.join(broken, '.cursor'));
    const brokenPath = path.join(broken, '.cursor', 'mcp.json');
    fs.writeFileSync(brokenPath, '{not json');
    const failed = registerCursorMcp(broken, built.server);
    assert.equal(failed.ok, false);
    assert.equal(failed.unchanged, true);
    assert.equal(fs.readFileSync(brokenPath, 'utf8'), '{not json');
  });

  it('tc_5008_windows_defaults_to_wsl', () => {
    // TC-5008 / FR-5008
    assert.equal(resolveRuntime('win32', 'auto').runtime, 'wsl');
    assert.equal(resolveRuntime('linux', 'auto').runtime, 'linux');
    assert.equal(resolveRuntime('win32', 'linux').ok, false);
    const linux = runtimeCommand({
      runtime: 'linux',
      workspacePath: '/home/me/proj',
      binary: 'dmuxai',
      args: ['mcp'],
    });
    assert.equal(linux.spec.command, 'dmuxai');
    const wsl = runtimeCommand({
      runtime: 'wsl',
      workspacePath: '\\\\wsl$\\Ubuntu\\home\\me\\proj',
      binary: 'dmuxai',
      distro: 'Ubuntu',
      args: ['--web'],
    });
    assert.equal(wsl.spec.command, 'wsl.exe');
    assert.ok(wsl.spec.args.includes('/home/me/proj'));
    const refused = runtimeCommand({
      runtime: 'wsl',
      workspacePath: 'C:\\agent\\repos\\dmuxai',
      args: ['mcp'],
    });
    assert.equal(refused.ok, false);
    assert.equal(windowsDrivePath('/mnt/c/agent/repos/dmuxai'), true);
  });

  it('tc_5009_settings_defaults', () => {
    // TC-5009 / UX-5009
    const windows = settingsModel('win32', 'auto');
    const linux = settingsModel('linux', 'auto');
    assert.equal(windows.runtime, 'wsl');
    assert.equal(linux.runtime, 'linux');
    assert.equal(windows.nativeWindowsSupported, false);
    assert.equal(windows.openDashboard, true);
    const manifest = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
    const runtime = manifest.contributes.configuration.properties['dmuxai.runtime'];
    assert.deepEqual(runtime.enum, ['auto', 'linux', 'wsl']);
  });

  it('tc_5010_mcp_config_does_not_add_approve_tool', () => {
    // TC-5010 / BR-5010
    const built = cursorMcpServer({
      runtime: 'linux',
      workspacePath: '/home/me/proj',
      binary: 'dmuxai',
    });
    assert.deepEqual(built.server.args, ['mcp']);
    assert.equal(configAddsApproveTool(built.server), false);
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.doesNotMatch(extension, /approve_plan/);
    assert.match(extension, /planDecision/);
  });

  it('tc_5011_host_sends_client_and_token', () => {
    // TC-5011 / NFR-5011
    const headers = requestHeaders({ token_required: true, token: 'secret-token' });
    assert.equal(headers['X-Dmuxai-Client'], '1');
    assert.equal(headers.Authorization, 'Bearer secret-token');
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.doesNotMatch(html, /\/api\//);
    assert.doesNotMatch(script, /fetch\(/);
    assert.doesNotMatch(script, /\/api\//);
  });

  it('tc_5012_mcp_tool_list_unchanged', () => {
    // TC-5012 / NFR-5012
    const source = fs.readFileSync(path.join(root, '..', '..', 'src', 'mcp_server.rs'), 'utf8');
    const names = [...source.matchAll(/"name": "([a-z0-9_]+)"/g)].map((match) => match[1]);
    const unique = [...new Set(names)];
    assert.ok(unique.includes('status'));
    assert.ok(unique.includes('run'));
    assert.equal(unique.includes('board_decide'), false);
    assert.equal(unique.includes('plan_approve'), false);
    const shipped = [
      'todo_add',
      'todo_list',
      'run',
      'status',
      'events_since',
      'models',
      'runners_status',
      'board_add',
      'board_list',
      'board_show',
      'board_update',
      'board_move',
      'board_plan',
      'board_pending',
      'board_say',
      'board_wait',
      'board_prompt',
      'board_events',
      'board_ask',
      'board_run',
      'board_session',
      'board_link',
      'runs_list',
      'runs_show',
      'interview_show',
      'interview_answer_relay',
    ];
    assert.deepEqual(unique.filter((name) => shipped.includes(name) || name.startsWith('board_') || name.startsWith('todo_') || name.startsWith('runs_') || name.startsWith('interview_') || ['run', 'status', 'events_since', 'models', 'runners_status'].includes(name)).sort(), shipped.slice().sort());
  });

  it('tc_5007_fake_mcp_stdio_handshake', async () => {
    // TC-5007 companion: deterministic fake server using the Cursor stdio client.
    const fake = path.join(__dirname, 'fake-mcp-server.js');
    const result = await handshake(process.execPath, [fake], { timeoutMs: 10000 });
    const names = result.list.result.tools.map((tool) => tool.name);
    assert.equal(result.init.result.serverInfo.name, 'dmuxai');
    assert.ok(names.includes('status'));
    assert.ok(names.includes('run'));
    assert.ok(names.includes('todo_list'));
    assert.ok(names.includes('events_since'));
    assert.equal(names.includes('board_decide'), false);
    assert.equal(result.status.result.structuredContent.ok, true);
    assert.equal(result.unknown.error.code, -32602);
  });
});
