'use strict';

const { describe, it, before, after } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const http = require('http');
const os = require('os');
const path = require('path');
const { spawnSync } = require('child_process');

const root = path.join(__dirname, '..');
const { settingsModel, resolveRuntime, runtimeCommand, windowsDrivePath } = require('../lib/runtime');
const { cursorMcpServer, registerCursorMcp, configAddsApproveTool } = require('../lib/mcpConfig');
const { attachSession } = require('../lib/attach');
const {
  createSessionClient,
  requestHeaders,
  humanRequestHeaders,
  transcriptLines,
  planGate,
  specReviewGate,
  interviewGate,
  createModelLoadTracker,
} = require('../lib/session');
const {
  headerBadges,
  awaitingPhase,
  worktreeGroups,
  worktreeSections,
  worktreeBadge,
  conversationSwitchPlan,
  worktreeSwitchPlan,
  newConversationPlan,
  graphMiniBar,
  createSidebarErrorState,
  errorBannerModel,
  currentWorktreeName,
  layoutForWidth,
} = require('../lib/sidebarView');
const { sharedViews, planWorktreeMessage, viewsAfterSnapshot } = require('../lib/sidebarSession');
const { handshake } = require('../lib/mcpClient');
const { renderSidebarHtml } = require('../lib/sidebarHtml');
const {
  resolveBinary,
  createBinaryResolver,
  parseSha256Sums,
  selectReleaseAsset,
  installLinuxBinary,
  resolveBinaryWsl,
} = require('../lib/binaryInstall');
const {
  tokenizeFileLinks,
  parseFileRef,
  openFileMessage,
  resolveOpenFile,
  activeWorktreeRoot,
  pickOpenRoot,
  linkOptionsForSnapshot,
  toComparableLinuxPath,
} = require('../lib/fileLinks');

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
    if (req.url.startsWith('/api/spec-reviews') && req.method === 'GET') {
      send(200, { reviews: state.specReviews || [] });
      return;
    }
    if (req.url.startsWith('/api/spec-reviews/') && req.method === 'POST') {
      state.specDecisions = state.specDecisions || [];
      state.specDecisions.push({ url: req.url, body, headers: req.headers });
      send(200, Object.assign({ status: body.verdict }, body));
      return;
    }
    if (req.url === '/api/interviews' && req.method === 'GET') {
      send(200, { interviews: state.interviews || [] });
      return;
    }
    if (req.url.startsWith('/api/interviews/') && req.method === 'POST') {
      state.interviewActions = state.interviewActions || [];
      state.interviewActions.push({ url: req.url, body, headers: req.headers });
      send(200, { ok: true });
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
    assert.deepEqual(views.map((view) => view.id), ['dmuxai.chat']);
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.match(html, /id="transcript"/);
    assert.match(html, /id="agent"/);
    assert.match(html, /id="model"/);
    assert.match(html, /id="input"/);
    assert.match(html, /id="send"/);
    assert.match(html, /id="worktreesList"/);
    assert.match(html, /id="railToggle"/);
    assert.doesNotMatch(html, /127\.0\.0\.1/);
    assert.doesNotMatch(html, /fetch\(/);
  });

  it('tc_sidebar_html_replaces_all_csp_placeholders', () => {
    // Bug 1: CSP placeholders must be fully replaced for both style-src and script-src.
    const template = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    const rendered = renderSidebarHtml(template, {
      cspSource: 'vscode-webview://nonce',
      styleUri: 'vscode-resource:/media/sidebar.css',
      scriptUri: 'vscode-resource:/media/sidebar.js',
    });
    assert.doesNotMatch(rendered, /{{[^}]+}}/);
    assert.doesNotMatch(rendered, /{{cspSource}}/);
    assert.match(
      rendered,
      /Content-Security-Policy" content="default-src 'none'; img-src blob: data:; style-src vscode-webview:\/\/nonce 'unsafe-inline'; script-src vscode-webview:\/\/nonce;"/
    );
    assert.match(rendered, /href="vscode-resource:\/media\/sidebar.css"/);
    assert.match(rendered, /src="vscode-resource:\/media\/sidebar.js"/);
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

  it('tc_sidebar_load_models_command_and_dedupe', async () => {
    // Bug 2: sidebar must request load_models for the selected agent without poll spam.
    const requests = [];
    const client = createSessionClient({
      discovery: { base_url: 'http://example.test', token_required: false },
      platform: 'linux',
      fetchImpl: async (url, init) => {
        requests.push({ url, method: init.method, body: JSON.parse(init.body) });
        return {
          ok: true,
          status: 200,
          text: async () => JSON.stringify({ ok: true, session: {} }),
        };
      },
    });
    await client.loadModels('codex');
    assert.equal(requests.length, 1);
    assert.equal(requests[0].url, 'http://example.test/api/command');
    assert.deepEqual(requests[0].body, { command: 'load_models', agent: 'codex' });

    const tracker = createModelLoadTracker({ maxFailures: 1 });
    const noModels = { id: 'codex', models: [], models_loading: false };
    const loading = { id: 'codex', models: [], models_loading: true };
    const loaded = { id: 'codex', models: [{ id: 'gpt', label: 'gpt' }], models_loading: false };

    assert.equal(tracker.shouldRequest(noModels), true);
    tracker.markRequested('codex');
    assert.equal(tracker.shouldRequest(noModels), false); // in-flight dedupe
    tracker.markLoaded('codex');
    assert.equal(tracker.shouldRequest(noModels), false); // already requested

    tracker.reset();
    assert.equal(tracker.shouldRequest(loading), false);

    tracker.reset();
    tracker.markRequested('codex');
    tracker.markFailed('codex');
    assert.equal(tracker.shouldRequest(noModels), true); // bounded retry after failure
    tracker.markRequested('codex');
    tracker.markFailed('codex');
    assert.equal(tracker.shouldRequest(noModels), false); // do not loop forever

    tracker.reset();
    assert.equal(tracker.shouldRequest(loaded), false);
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
      binary: '/home/me/.local/share/dmuxai/bin/dmuxai',
    });
    assert.equal(built.ok, true);
    const written = registerCursorMcp(workspace, built.server);
    assert.equal(written.ok, true);
    const config = JSON.parse(fs.readFileSync(written.path, 'utf8'));
    assert.equal(config.mcpServers.other.command, 'other-mcp');
    assert.equal(config.mcpServers.dmuxai.command, '/home/me/.local/share/dmuxai/bin/dmuxai');
    assert.deepEqual(config.mcpServers.dmuxai.args, ['mcp']);

    const wsl = cursorMcpServer({
      runtime: 'wsl',
      workspacePath: '/home/me/proj',
      distro: 'Ubuntu',
      binary: '/home/me/.local/share/dmuxai/bin/dmuxai',
    });
    assert.equal(wsl.ok, true);
    assert.equal(wsl.server.command, 'wsl.exe');
    assert.deepEqual(wsl.server.args, [
      '-d', 'Ubuntu', '--cd', '/home/me/proj', '--', '/home/me/.local/share/dmuxai/bin/dmuxai', 'mcp',
    ]);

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
    const mapped = runtimeCommand({
      runtime: 'wsl',
      workspacePath: 'C:\\agent\\repos\\dmuxai',
      args: ['mcp'],
    });
    assert.equal(mapped.ok, true);
    assert.ok(mapped.spec.args.includes('/mnt/c/agent/repos/dmuxai'));
    assert.equal(windowsDrivePath('/mnt/c/agent/repos/dmuxai'), true);
  });

  it('tc_runtime_linux_refuses_windows_mounted_paths', () => {
    // Bug 3: Linux/Remote-WSL runtime must not run for /mnt/<drive> or Windows paths.
    const mnt = runtimeCommand({
      runtime: 'linux',
      workspacePath: '/mnt/c/agent/repos/dmuxai',
      args: ['mcp'],
    });
    assert.equal(mnt.ok, false);
    assert.match(mnt.error, /Windows-mounted|Linux filesystem/);

    const win = runtimeCommand({
      runtime: 'linux',
      workspacePath: 'C:\\agent\\repos\\dmuxai',
      args: ['mcp'],
    });
    assert.equal(win.ok, false);

    const unc = runtimeCommand({
      runtime: 'linux',
      workspacePath: '\\\\server\\share\\proj',
      args: ['mcp'],
    });
    assert.equal(unc.ok, false);

    const wslUnc = runtimeCommand({
      runtime: 'linux',
      workspacePath: '\\\\wsl$\\Ubuntu\\home\\me\\proj',
      binary: 'dmuxai',
      args: ['mcp'],
    });
    assert.equal(wslUnc.ok, true);
    assert.equal(wslUnc.spec.cwd, '/home/me/proj');

    const normal = runtimeCommand({
      runtime: 'linux',
      workspacePath: '/home/me/proj',
      binary: 'dmuxai',
      args: ['mcp'],
    });
    assert.equal(normal.ok, true);
    assert.equal(normal.spec.command, 'dmuxai');
    assert.equal(normal.spec.cwd, '/home/me/proj');
  });

  it('tc_runtime_linux_attach_refuses_windows_mounted_paths', async () => {
    // Bug 3: attachSession must refuse Windows-mounted paths for the Linux runtime too.
    const refusal = 'This folder is a Windows-mounted path. Open the project from a Linux filesystem path.';
    for (const workspacePath of [
      '/mnt/c/agent/repos/dmuxai',
      'C:\\agent\\repos\\dmuxai',
      '\\\\server\\share\\proj',
    ]) {
      let starts = 0;
      const result = await attachSession({
        runtime: 'linux',
        platform: 'linux',
        workspacePath,
        startDashboard: async () => {
          starts += 1;
          return { ok: true };
        },
      });
      assert.equal(result.ok, false);
      assert.equal(result.error, refusal);
      assert.equal(starts, 0);
    }

    let normalStarts = 0;
    const normal = await attachSession({
      runtime: 'linux',
      platform: 'linux',
      workspacePath: '/home/me/proj',
      readFile: () => {
        throw new Error('no discovery');
      },
      startDashboard: async () => {
        normalStarts += 1;
        return { ok: true };
      },
    });
    assert.equal(normalStarts, 1);
    assert.notEqual(normal.error, refusal);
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
    assert.equal(manifest.contributes.configuration.properties['dmuxai.wslDistro'].default, '');
  });

  it('tc_5010_mcp_config_does_not_add_approve_tool', () => {
    // TC-5010 / BR-5010
    const built = cursorMcpServer({
      runtime: 'linux',
      workspacePath: '/home/me/proj',
      binary: '/abs/path/dmuxai',
    });
    assert.deepEqual(built.server.args, ['mcp']);
    assert.equal(built.server.command, '/abs/path/dmuxai');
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

  it('tc_binary_resolve_uses_path_absolute', async () => {
    // FR-5008/Req4: PATH lookup returns an absolute executable path.
    const dir = tempDir();
    const bin = path.join(dir, 'dmuxai');
    fs.writeFileSync(bin, '#!/bin/sh\nexit 0\n');
    fs.chmodSync(bin, 0o755);
    const resolved = await resolveBinary(
      { runtime: 'linux', binary: 'dmuxai', autoInstall: true },
      { env: { PATH: dir }, platform: 'linux', homedir: () => dir }
    );
    assert.equal(resolved, path.resolve(bin));
  });

  it('tc_binary_resolve_reuses_auto_installed_copy', async () => {
    // Req4: previously auto-installed copy is reused without download.
    const home = tempDir();
    const installed = path.join(home, '.local', 'share', 'dmuxai', 'bin', 'dmuxai');
    fs.mkdirSync(path.dirname(installed), { recursive: true });
    fs.writeFileSync(installed, '#!/bin/sh\nexit 0\n');
    fs.chmodSync(installed, 0o755);
    let downloads = 0;
    const resolved = await resolveBinary(
      { runtime: 'linux', binary: 'dmuxai', autoInstall: true },
      {
        env: { PATH: '/definitely/missing' },
        platform: 'linux',
        homedir: () => home,
        download: async () => { downloads += 1; throw new Error('should not download'); },
      }
    );
    assert.equal(resolved, path.resolve(installed));
    assert.equal(downloads, 0);
  });

  it('tc_binary_auto_install_downloads_verifies_and_installs', async () => {
    // Req4: download+verify+install when missing (mocked network).
    const home = tempDir();
    const tag = 'v0.5.2';
    const asset = 'dmuxai-0.5.2-x86_64-linux-musl';
    const gnuAsset = 'dmuxai-0.5.2-x86_64-linux-gnu';
    const payload = Buffer.from('fake-dmuxai-binary');
    const sums = `${require('crypto').createHash('sha256').update(payload).digest('hex')}  ${asset}\n${'b'.repeat(64)}  ${gnuAsset}\n`;
    const calls = [];
    const resolved = await resolveBinary(
      { runtime: 'linux', binary: 'dmuxai', autoInstall: true },
      {
        env: { PATH: '/missing' },
        platform: 'linux',
        arch: 'x64',
        homedir: () => home,
        download: async (url) => {
          calls.push(url);
          if (url.endsWith('/releases/latest')) {
            return Buffer.from(JSON.stringify({
              tag_name: tag,
              assets: [
                { name: asset, browser_download_url: `https://github.com/donggrri/dmuxai/releases/download/${tag}/${asset}` },
                { name: gnuAsset, browser_download_url: `https://github.com/donggrri/dmuxai/releases/download/${tag}/${gnuAsset}` },
                { name: 'SHA256SUMS', browser_download_url: `https://github.com/donggrri/dmuxai/releases/download/${tag}/SHA256SUMS` },
              ],
            }));
          }
          if (url.endsWith('/SHA256SUMS')) {
            return Buffer.from(sums);
          }
          if (url.endsWith('/' + asset)) {
            return payload;
          }
          throw new Error('unexpected url ' + url);
        },
      }
    );
    const installed = path.join(home, '.local', 'share', 'dmuxai', 'bin', 'dmuxai');
    assert.equal(resolved, path.resolve(installed));
    assert.equal(fs.readFileSync(installed).toString('utf8'), 'fake-dmuxai-binary');
    assert.equal((fs.statSync(installed).mode & 0o777), 0o755);
    assert.ok(calls.some((u) => u.endsWith('/SHA256SUMS')));
    const assetDownload = calls.find((u) => u.includes('x86_64-linux-musl') && !u.endsWith('SHA256SUMS'));
    assert.ok(assetDownload, 'musl asset download expected');
    assert.equal(new URL(assetDownload).pathname, '/donggrri/dmuxai/releases/download/v0.5.2/dmuxai-0.5.2-x86_64-linux-musl');
  });

  it('tc_binary_auto_install_checksum_mismatch_rejected', async () => {
    // Req4: checksum mismatch deletes download and errors.
    const home = tempDir();
    const tag = 'v0.5.2';
    const asset = 'dmuxai-0.5.2-x86_64-linux-musl';
    const payload = Buffer.from('tampered');
    const sums = `${'0'.repeat(64)}  ${asset}\n`;
    await assert.rejects(() => resolveBinary(
      { runtime: 'linux', binary: 'dmuxai', autoInstall: true },
      {
        env: { PATH: '/missing' },
        platform: 'linux',
        arch: 'x64',
        homedir: () => home,
        download: async (url) => {
          if (url.endsWith('/releases/latest')) {
            return Buffer.from(JSON.stringify({
              tag_name: tag,
              assets: [
                { name: asset, browser_download_url: `https://example.invalid/${asset}` },
                { name: 'SHA256SUMS', browser_download_url: 'https://example.invalid/SHA256SUMS' },
              ],
            }));
          }
          if (url.endsWith('/SHA256SUMS')) return Buffer.from(sums);
          if (url.endsWith('/' + asset)) return payload;
          throw new Error('unexpected url ' + url);
        },
      }
    ), /SHA-256 mismatch/);
    const installed = path.join(home, '.local', 'share', 'dmuxai', 'bin', 'dmuxai');
    assert.equal(fs.existsSync(installed), false);
  });

  it('tc_binary_auto_install_unsupported_arch_and_offline_errors', async () => {
    // Req4: unsupported arch and offline failures give actionable errors.
    await assert.rejects(() => resolveBinary(
      { runtime: 'linux', binary: 'dmuxai', autoInstall: true },
      { env: { PATH: '/missing' }, platform: 'linux', arch: 'arm64', homedir: () => tempDir() }
    ), /No prebuilt dmuxai binary.*arm64.*Install dmuxai manually/s);

    await assert.rejects(() => resolveBinary(
      { runtime: 'linux', binary: 'dmuxai', autoInstall: true },
      {
        env: { PATH: '/missing' },
        platform: 'linux',
        arch: 'x64',
        homedir: () => tempDir(),
        download: async () => { throw new Error('ENOTFOUND api.github.com'); },
      }
    ), /Could not fetch dmuxai release metadata|Download failed/);
  });

  it('tc_binary_explicit_setting_respected', async () => {
    // Req4: explicit path is used when present and errors when missing (no download).
    const dir = tempDir();
    const explicit = path.join(dir, 'my-dmuxai');
    fs.writeFileSync(explicit, '#!/bin/sh\nexit 0\n');
    fs.chmodSync(explicit, 0o755);
    const resolved = await resolveBinary(
      { runtime: 'linux', binary: explicit, autoInstall: true },
      { env: { PATH: '/missing' }, platform: 'linux', homedir: () => dir, download: async () => { throw new Error('no'); } }
    );
    assert.equal(resolved, explicit);

    await assert.rejects(() => resolveBinary(
      { runtime: 'linux', binary: path.join(dir, 'missing-dmuxai'), autoInstall: true },
      { env: { PATH: '/missing' }, platform: 'linux', homedir: () => dir, download: async () => { throw new Error('no'); } }
    ), /Configured dmuxai\.binary path was not found/);
  });

  it('tc_binary_wsl_resolves_linux_path_and_never_downloads_windows', async () => {
    // Req4: WSL uses wsl.exe for resolution/install and returns Linux path.
    const calls = [];
    const resolved = await resolveBinaryWsl(
      { runtime: 'wsl', binary: 'dmuxai', distro: 'Ubuntu', autoInstall: true },
      {
        execFileSync: (cmd, args) => {
          calls.push({ cmd, args });
          // probe script: return installed path
          return { status: 0, stdout: '/home/me/.local/share/dmuxai/bin/dmuxai\n', stderr: '' };
        },
      }
    );
    assert.equal(resolved, '/home/me/.local/share/dmuxai/bin/dmuxai');
    assert.equal(calls[0].cmd, 'wsl.exe');
    assert.deepEqual(calls[0].args.slice(0, 3), ['-d', 'Ubuntu', '--']);

    // explicit missing path errors, no install
    await assert.rejects(async () => resolveBinaryWsl(
      { runtime: 'wsl', binary: '/home/me/bin/dmuxai', distro: 'Ubuntu', autoInstall: true },
      {
        execFileSync: () => ({ status: 127, stdout: '', stderr: '' }),
      }
    ), /Configured dmuxai\.binary path was not found in WSL distro/);

    // unsupported arch surfaces actionable error
    await assert.rejects(async () => resolveBinaryWsl(
      { runtime: 'wsl', binary: 'dmuxai', distro: 'Ubuntu', autoInstall: true },
      {
        execFileSync: (_cmd, args) => {
          const script = args[args.length - 1] || '';
          if (script.includes('command -v \"$BIN\"')) {
            return { status: 127, stdout: '', stderr: '' };
          }
          return { status: 90, stdout: '', stderr: 'UNSUPPORTED_ARCH:aarch64' };
        },
      }
    ), /No prebuilt dmuxai binary.*aarch64/);

    // native Windows runtime never downloads
    await assert.rejects(async () => resolveBinary(
      { runtime: 'windows', binary: 'dmuxai', autoInstall: true },
      { download: async () => { throw new Error('should not download'); } }
    ), /Native Windows is unsupported/);
  });

  it('tc_binary_wsl_install_script_quotes_compact_release_json', async () => {
    // TC-5014 / FR-5014, FR-5008: generated WSL sh must detect quoted JSON asset names.
    const calls = [];
    let installScript = '';
    await assert.rejects(async () => resolveBinaryWsl(
      { runtime: 'wsl', binary: 'dmuxai', distro: 'Ubuntu', autoInstall: true },
      {
        execFileSync: (_cmd, args) => {
          calls.push(args);
          if (calls.length === 1) {
            return { status: 127, stdout: '', stderr: '' };
          }
          installScript = args[args.length - 1] || '';
          return { status: 1, stdout: '', stderr: 'STOP_AFTER_CAPTURE' };
        },
      }
    ), /Could not auto-install dmuxai inside WSL distro Ubuntu/);
    assert.notEqual(installScript, '');

    const syntax = spawnSync('/bin/sh', ['-n'], { input: installScript, encoding: 'utf8' });
    assert.equal(syntax.status, 0, syntax.stderr);

    const dir = tempDir();
    const stubDir = path.join(dir, 'bin');
    const home = path.join(dir, 'home');
    fs.mkdirSync(stubDir, { recursive: true });
    fs.mkdirSync(home, { recursive: true });

    const tag = 'v0.5.2';
    const asset = 'dmuxai-0.5.2-x86_64-linux-musl';
    const binaryText = 'fake-dmuxai-binary';
    const expectedSum = require('crypto').createHash('sha256').update(binaryText).digest('hex');
    const releaseJson = JSON.stringify({
      tag_name: tag,
      assets: [{ name: asset }, { name: 'SHA256SUMS' }],
    });
    const fakeCurl = [
      '#!/bin/sh',
      'out=""',
      'url=""',
      'while [ "$#" -gt 0 ]; do',
      '  case "$1" in',
      '    -o) out="$2"; shift 2 ;;',
      '    -H) shift 2 ;;',
      '    -*) shift ;;',
      '    *) url="$1"; shift ;;',
      '  esac',
      'done',
      'case "$url" in',
      '  */releases/latest) printf "%s" "$RELEASE_JSON" > "$out" ;;',
      '  */SHA256SUMS) printf "%s  %s\\n" "$EXPECTED_SUM" "$ASSET_NAME" > "$out" ;;',
      '  */"$ASSET_NAME") printf "%s" "$FAKE_BINARY" > "$out" ;;',
      '  *) echo "UNEXPECTED_URL:$url" >&2; exit 1 ;;',
      'esac',
    ].join('\n');
    fs.writeFileSync(path.join(stubDir, 'curl'), fakeCurl, { mode: 0o755 });
    fs.writeFileSync(path.join(stubDir, 'uname'), '#!/bin/sh\nprintf "%s\\n" x86_64\n', { mode: 0o755 });

    const scriptFile = path.join(dir, 'install.sh');
    fs.writeFileSync(scriptFile, installScript, { mode: 0o755 });
    const run = spawnSync('/bin/sh', [scriptFile], {
      encoding: 'utf8',
      env: {
        ...process.env,
        HOME: home,
        TMPDIR: dir,
        PATH: stubDir + path.delimiter + (process.env.PATH || ''),
        RELEASE_JSON: releaseJson,
        EXPECTED_SUM: expectedSum,
        ASSET_NAME: asset,
        FAKE_BINARY: binaryText,
      },
    });
    assert.equal(run.status, 0, run.stderr || run.stdout);

    const installed = run.stdout.trim().split(/\r?\n/).pop();
    assert.equal(installed, path.posix.join(home, '.local', 'share', 'dmuxai', 'bin', 'dmuxai'));
    assert.equal(fs.readFileSync(installed, 'utf8'), binaryText);
  });

  it('tc_binary_resolver_caches_and_single_flight', async () => {
    // Req4: avoid repeated downloads.
    let count = 0;
    const resolver = createBinaryResolver(
      { runtime: 'linux', binary: 'dmuxai', autoInstall: true },
      {
        env: { PATH: '/missing' },
        platform: 'linux',
        arch: 'x64',
        homedir: () => tempDir(),
        download: async (url) => {
          count += 1;
          const tag = 'v0.5.2';
          const asset = 'dmuxai-0.5.2-x86_64-linux-musl';
          const payload = Buffer.from('bin');
          const sums = `${require('crypto').createHash('sha256').update(payload).digest('hex')}  ${asset}\n`;
          if (url.endsWith('/releases/latest')) {
            return Buffer.from(JSON.stringify({ tag_name: tag, assets: [
              { name: asset, browser_download_url: `https://example.invalid/${asset}` },
              { name: 'SHA256SUMS', browser_download_url: 'https://example.invalid/SHA256SUMS' },
            ] }));
          }
          if (url.endsWith('/SHA256SUMS')) return Buffer.from(sums);
          if (url.endsWith('/' + asset)) return payload;
          throw new Error('unexpected');
        },
      }
    );
    const [a, b] = await Promise.all([resolver.resolve(), resolver.resolve()]);
    assert.equal(a, b);
    // 3 downloads total (release, sums, asset) for one install.
    assert.equal(count, 3);
    const c = await resolver.resolve();
    assert.equal(c, a);
    assert.equal(count, 3);
  });

  it('tc_binary_parse_sha256sums_real_format_and_fallback', () => {
    // Req4: SHA256SUMS parsing accepts the real two-space format.
    const sums = parseSha256Sums(
      '0123456789abcdef'.repeat(4) + '  dmuxai-0.5.2-x86_64-linux-musl\n' +
      'fedcba9876543210'.repeat(4) + '  dmuxai-0.5.2-x86_64-linux-gnu\n'
    );
    assert.equal(sums.get('dmuxai-0.5.2-x86_64-linux-musl'), '0123456789abcdef'.repeat(4));

    const selected = selectReleaseAsset(
      [{ name: 'dmuxai-0.5.2-x86_64-linux-gnu', browser_download_url: 'https://example.invalid/gnu' }],
      'v0.5.2',
      { gnu: 'x86_64-linux-gnu', musl: 'x86_64-linux-musl' }
    );
    assert.equal(selected.asset.name, 'dmuxai-0.5.2-x86_64-linux-gnu');
  });

  function multiWorktreeSnapshot() {
    const snapshot = sampleSnapshot();
    snapshot.workspace = '/home/me/alpha';
    snapshot.session.conversation_id = 'conv-1';
    snapshot.session.conversations = [
      { id: 'conv-1', title: 'Plan work', updated_at_ms: 3, running: true },
      { id: 'conv-2', title: 'Idle chat', updated_at_ms: 2, running: false },
    ];
    snapshot.session.workspaces = [
      {
        path: '/home/me/alpha',
        name: 'alpha',
        label: 'home/me',
        current: true,
        available: true,
        conversations: [],
      },
      {
        path: '/home/me/beta',
        name: 'beta',
        label: 'feature/sidebar',
        current: false,
        available: true,
        updated_at_ms: 9,
        conversations: [
          { id: 'conv-b1', title: 'Beta run', updated_at_ms: 8, running: true },
          { id: 'conv-b2', title: 'Beta idle', updated_at_ms: 7, running: true },
        ],
      },
    ];
    snapshot.graph = {
      id: 'plan-abc',
      phase: 'awaiting_approval',
      approval: { rev: 2, steps: [] },
      nodes: [
        { id: 'step-a', status: 'completed' },
        { id: 'step-b', status: 'pending' },
      ],
    };
    snapshot.turn = { state: 'awaiting_approval', conversation_id: 'conv-1', since_ms: 1 };
    return snapshot;
  }

  it('tc_5015_header_summary_badges', () => {
    // TC-5015 / UX-5015
    const snapshot = multiWorktreeSnapshot();
    const badges = headerBadges(snapshot);
    assert.equal(badges.awaitingApproval, 1);
    assert.equal(badges.running, 2);
    assert.equal(badges.showAwaiting, true);
    assert.equal(badges.showRunning, true);

    const extra = {
      '/home/me/beta': {
        turn: { state: 'awaiting_approval', conversation_id: 'conv-b1', since_ms: 1 },
        graph: { phase: 'awaiting_approval' },
        session: { conversation_id: 'conv-b1' },
      },
    };
    const withExtra = headerBadges(snapshot, extra);
    assert.equal(withExtra.awaitingApproval, 2);
    assert.equal(withExtra.running, 1);

    const idle = sampleSnapshot();
    idle.session.conversations = [{ id: 'conv-1', title: 'Idle', running: false }];
    const idleBadges = headerBadges(idle);
    assert.equal(idleBadges.awaitingApproval, 0);
    assert.equal(idleBadges.running, 0);
    assert.equal(idleBadges.showAwaiting, false);
    assert.equal(idleBadges.showRunning, false);

    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.match(html, /DmuxAI/);
    assert.match(html, /id="status"/);
    assert.match(html, /id="currentWorktree"/);
    assert.match(html, /id="badgeAwaiting"/);
    assert.match(html, /id="badgeRunning"/);
    assert.match(html, /Dashboard ↗/);
    assert.equal(currentWorktreeName(snapshot), 'alpha');
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.match(extension, /dmuxai\.openDashboard/);
    assert.match(extension, /openDashboard/);
  });

  it('tc_5016_worktree_conversation_sections', async () => {
    // TC-5016 / UX-5016
    const snapshot = multiWorktreeSnapshot();
    const groups = worktreeGroups(snapshot);
    assert.equal(groups.length, 2);
    assert.equal(groups[0].current, true);
    assert.equal(groups[0].conversations.length, 2);
    assert.equal(groups[0].conversations[0].id, 'conv-1');
    assert.equal(groups[1].path, '/home/me/beta');
    assert.equal(groups[1].conversations[0].id, 'conv-b1');

    const sections = worktreeSections(snapshot);
    assert.equal(sections.title, 'Worktrees (2)');
    assert.equal(sections.groups[0].badge, 'awaiting_approval');
    assert.equal(sections.groups[0].defaultExpanded, true);
    assert.equal(sections.groups[0].conversations[0].marker, '●');
    assert.equal(sections.groups[0].conversations[0].status, 'Plan 대기');
    assert.equal(sections.groups[0].conversations[1].marker, '○');
    assert.equal(sections.groups[0].conversations[1].status, 'idle');
    assert.equal(worktreeBadge(groups[1], snapshot), 'running 2/2');
    assert.equal(sections.groups[1].badge, 'running 2/2');
    assert.equal(sections.groups[1].defaultExpanded, false);

    const currentLoad = conversationSwitchPlan(groups[0], groups[0].conversations[1]);
    assert.deepEqual(currentLoad.command, { command: 'load_conversation', id: 'conv-2' });
    const otherLoad = conversationSwitchPlan(groups[1], groups[1].conversations[0]);
    assert.deepEqual(otherLoad.prepare, {
      command: 'prepare_open_conversation',
      workspace: '/home/me/beta',
      id: 'conv-b1',
    });
    assert.deepEqual(otherLoad.switch, { path: '/home/me/beta' });
    assert.deepEqual(worktreeSwitchPlan(groups[1]).switch, { path: '/home/me/beta' });
    assert.deepEqual(newConversationPlan(groups[0]).command, { command: 'new_conversation' });
    assert.equal(newConversationPlan(groups[1]).kind, 'switch_and_new');

    const requests = [];
    const client = createSessionClient({
      discovery: { base_url: 'http://example.test', token_required: false },
      platform: 'linux',
      fetchImpl: async (url, init) => {
        requests.push({ url, method: init.method, body: init.body ? JSON.parse(init.body) : null });
        return {
          ok: true,
          status: 200,
          text: async () => JSON.stringify({ ok: true, in_process: true, id: 'w2' }),
        };
      },
    });
    await client.loadConversation('conv-2');
    await client.newConversation();
    await client.prepareOpenConversation('/home/me/beta', 'conv-b1');
    await client.switchWorkspace('/home/me/beta');
    assert.deepEqual(requests.map((item) => item.body || item.url), [
      { command: 'load_conversation', id: 'conv-2' },
      { command: 'new_conversation' },
      { command: 'prepare_open_conversation', workspace: '/home/me/beta', id: 'conv-b1' },
      { path: '/home/me/beta' },
    ]);

    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.match(html, /Worktrees \(0\)/);
    assert.match(html, /\+ New/);
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(script, /\+ New in this worktree/);
    assert.match(script, /▶/);
    assert.match(script, /▼/);
    assert.match(html, /id="worktreesList"/);
  });

  it('tc_5017_mini_graph_status_bar', () => {
    // TC-5017 / UX-5017
    const snapshot = multiWorktreeSnapshot();
    const bar = graphMiniBar(snapshot);
    assert.equal(bar.visible, true);
    assert.equal(bar.label, 'Graph');
    assert.equal(bar.phase, 'awaiting_approval');
    assert.equal(bar.progress, 'step-a ✓ → step-b 대기');
    assert.match(bar.summary, /awaiting_approval/);
    assert.match(bar.summary, /step-a ✓ → step-b 대기/);
    assert.equal(bar.detailsLabel, '상세 ↗');

    const hidden = graphMiniBar(sampleSnapshot());
    assert.equal(hidden.visible, false);
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.match(html, /id="graphBar"/);
    assert.match(html, /상세 ↗/);
  });

  it('tc_5018_action_error_persists_across_poll', async () => {
    // TC-5018 / UX-5018 / FR-5005
    let now = 1000;
    const errors = createSidebarErrorState({ timeoutMs: 9000, now: () => now });
    const client = createSessionClient({
      discovery: { base_url: 'http://example.test', token_required: false },
      platform: 'linux',
      fetchImpl: async () => ({
        ok: true,
        status: 200,
        text: async () => JSON.stringify({ ok: true }),
      }),
    });
    await assert.rejects(() => client.planDecision('plan-abc', 2, 'edit', '  '), /Edit needs feedback/);
    errors.onActionError('Edit needs feedback.');
    errors.onPollSuccess();
    assert.equal(errors.display(), 'Edit needs feedback.');
    errors.onPollSuccess();
    assert.equal(errors.actionError(), 'Edit needs feedback.');

    errors.onUserAction();
    assert.equal(errors.display(), '');

    errors.onActionError('Edit needs feedback.');
    errors.dismiss();
    assert.equal(errors.display(), '');

    errors.onActionError('Edit needs feedback.');
    now = 1000 + 8999;
    assert.equal(errors.display(), 'Edit needs feedback.');
    now = 1000 + 9000;
    assert.equal(errors.display(), '');

    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.match(extension, /onPollSuccess/);
    assert.doesNotMatch(extension, /this\.snapshot = await this\.client\.state\(\);\n\s*this\.error = ''/);
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.match(html, /id="dismissError"/);
  });

  it('tc_5019_unified_worktrees_and_chat_layout', () => {
    // TC-5019 / UX-5019 / FR-5000
    const chatTemplate = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    const chatRendered = renderSidebarHtml(chatTemplate, {
      cspSource: 'vscode-webview://nonce',
      styleUri: 'vscode-resource:/media/sidebar.css',
      scriptUri: 'vscode-resource:/media/sidebar.js',
    });
    assert.doesNotMatch(chatRendered, /{{[^}]+}}/);
    assert.match(chatRendered, /id="worktreesList"/);
    assert.match(chatRendered, /id="transcript"/);
    assert.match(chatRendered, /id="rail"/);
    assert.match(chatRendered, /id="chatColumn"/);

    const before = multiWorktreeSnapshot();
    const after = multiWorktreeSnapshot();
    after.session.conversation_id = 'conv-2';
    after.session.conversations = [
      { id: 'conv-2', title: 'Idle chat', updated_at_ms: 4, running: false },
      { id: 'conv-1', title: 'Plan work', updated_at_ms: 3, running: false },
    ];
    after.session.transcript = [{ id: 't2', role: 'agent', agent: 'codex', content: 'switched conversation' }];
    after.graph = null;
    after.turn = { state: 'idle', conversation_id: 'conv-2', since_ms: 2 };

    const plan = planWorktreeMessage(before, {
      type: 'switchConversation',
      path: '/home/me/alpha',
      current: true,
      available: true,
      id: 'conv-2',
    });
    assert.equal(plan.kind, 'load_conversation');
    assert.deepEqual(plan.command, { command: 'load_conversation', id: 'conv-2' });

    const views = viewsAfterSnapshot(before, after);
    assert.equal(views.before.unified.conversationId, 'conv-1');
    assert.equal(views.after.unified.conversationId, 'conv-2');
    assert.equal(views.after.unified.transcript[0].content, 'switched conversation');
    assert.equal(views.after.unified.worktrees.groups[0].conversations[0].id, 'conv-2');
    assert.equal(views.after.unified.currentWorktree, 'alpha');

    const manifest = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
    assert.deepEqual(manifest.contributes.views.dmuxai.map((view) => view.id), ['dmuxai.chat']);
    const commands = manifest.contributes.commands.map((item) => item.command);
    assert.equal(commands.includes('dmuxai.openWorktrees'), false);
    assert.ok(commands.includes('dmuxai.openChat'));
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.doesNotMatch(extension, /dmuxai\.worktrees/);
    assert.match(extension, /dmuxai\.chat/);
    assert.match(extension, /sharedViews/);
    assert.match(extension, /views\.unified/);
  });

  it('tc_5020_error_banner_hidden_when_empty', () => {
    // TC-5020 / UX-5020 / UX-5018
    assert.deepEqual(errorBannerModel(''), { hidden: true, text: '', error: false });
    assert.deepEqual(errorBannerModel('Edit needs feedback.'), {
      hidden: false,
      text: 'Edit needs feedback.',
      error: true,
    });
    const dismissed = sharedViews({ snapshot: sampleSnapshot(), error: '' });
    assert.equal(dismissed.chat.bannerHidden, true);
    assert.equal(dismissed.worktrees.bannerHidden, true);
    assert.equal(dismissed.chat.error, '');
    const visible = sharedViews({ snapshot: sampleSnapshot(), error: 'Edit needs feedback.' });
    assert.equal(visible.chat.bannerHidden, false);
    assert.equal(visible.chat.error, 'Edit needs feedback.');

    const css = fs.readFileSync(path.join(root, 'media', 'sidebar.css'), 'utf8');
    assert.match(css, /\[hidden\]\s*\{\s*display:\s*none\s*!important;\s*\}/);
    const chatJs = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(chatJs, /setAttribute\('hidden'/);
    const chatHtml = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.match(chatHtml, /id="notice" hidden/);
  });

  it('tc_5021_hide_unavailable_worktrees', () => {
    // TC-5021 / UX-5021 / UX-5016
    const snapshot = multiWorktreeSnapshot();
    snapshot.session.workspaces.push({
      path: '/home/me/gone',
      name: 'gone',
      label: 'removed',
      current: false,
      available: false,
      updated_at_ms: 11,
      conversations: [{ id: 'conv-g1', title: 'Old', updated_at_ms: 10, running: false }],
    });
    const sections = worktreeSections(snapshot);
    assert.equal(sections.title, 'Worktrees (2)');
    assert.equal(sections.groups.some((group) => group.path === '/home/me/gone'), false);
    assert.equal(sections.groups[0].path, '/home/me/alpha');

    snapshot.session.workspaces[0].available = false;
    const currentMissing = worktreeSections(snapshot);
    assert.equal(currentMissing.groups[0].path, '/home/me/alpha');
    assert.equal(currentMissing.groups[0].missing, true);
    assert.equal(currentMissing.groups[0].badge, 'missing');
  });

  it('tc_5022_compact_narrow_sidebar_layout', () => {
    // TC-5022 / UX-5022 / UX-5016 / UX-5017
    const sections = worktreeSections(multiWorktreeSnapshot());
    assert.equal(sections.title, 'Worktrees (2)');
    const bar = graphMiniBar(multiWorktreeSnapshot());
    assert.equal(bar.detailsLabel, '상세 ↗');
    assert.equal(bar.compact, true);

    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.match(html, /Worktrees \(0\)/);
    assert.match(html, /\+ New/);
    assert.match(html, /상세 ↗/);
    const css = fs.readFileSync(path.join(root, 'media', 'sidebar.css'), 'utf8');
    assert.match(css, /white-space:\s*nowrap/);
    assert.match(css, /min-width:\s*0/);
    assert.match(css, /text-overflow:\s*ellipsis/);
    assert.match(css, /\.worktrees-head[\s\S]*white-space:\s*nowrap/);
    assert.match(css, /\.graph-bar[\s\S]*white-space:\s*nowrap/);
  });

  it('tc_5023_wide_two_column_layout', () => {
    // TC-5023 / UX-5023
    const wide = layoutForWidth(480);
    assert.equal(wide.mode, 'wide');
    assert.equal(wide.railDefaultOpen, true);
    assert.equal(wide.railWidthPx, 240);
    const css = fs.readFileSync(path.join(root, 'media', 'sidebar.css'), 'utf8');
    assert.match(css, /\.shell\s*\{[\s\S]*display:\s*flex/);
    assert.match(css, /\.rail\s*\{[\s\S]*width:\s*240px/);
    assert.match(css, /\.chat-column\s*\{[\s\S]*flex:\s*1/);
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.match(html, /id="railToggle"/);
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(script, /railToggle/);
  });

  it('tc_5024_narrow_worktree_drawer', () => {
    // TC-5024 / UX-5024
    const narrow = layoutForWidth(479);
    assert.equal(narrow.mode, 'narrow');
    assert.equal(narrow.railDefaultOpen, false);
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.match(html, /id="railToggle"/);
    assert.match(html, /id="railBackdrop"/);
    assert.match(html, /id="railBadgeAwaiting"/);
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(script, /Escape/);
    assert.match(script, /closeRailIfNarrow/);
    assert.match(script, /railBackdrop/);
    const css = fs.readFileSync(path.join(root, 'media', 'sidebar.css'), 'utf8');
    assert.match(css, /@media \(max-width: 479px\)/);
    assert.match(css, /\.layout-narrow\.rail-open \.rail-backdrop/);
  });

  it('tc_5025_open_editor_panel', () => {
    // TC-5025 / UX-5025
    const manifest = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
    const commands = manifest.contributes.commands.map((item) => item.command);
    assert.ok(commands.includes('dmuxai.openPanel'));
    assert.ok(commands.includes('dmuxai.openChat'));
    assert.ok(commands.includes('dmuxai.openDashboard'));
    assert.equal(commands.includes('dmuxai.openWorktrees'), false);
    const panel = manifest.contributes.commands.find((item) => item.command === 'dmuxai.openPanel');
    assert.equal(panel.title, 'DmuxAI: Open Panel');
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.match(extension, /createWebviewPanel/);
    assert.match(extension, /this\.panel\.reveal/);
    assert.match(extension, /dmuxai\.openPanel/);
    assert.match(extension, /dmuxai\.openChat/);
    assert.match(extension, /dmuxai\.openDashboard/);
    assert.match(extension, /views\.unified/);
  });

  it('tc_5026_file_link_tokenization', () => {
    // TC-5026 / UX-5026
    function links(text) {
      return tokenizeFileLinks(text).filter((part) => part.type === 'link');
    }
    assert.deepEqual(links('see plan.md please').map((part) => part.path), ['plan.md']);
    assert.deepEqual(links('open docs/plan.md now').map((part) => part.path), ['docs/plan.md']);
    assert.deepEqual(links('at src/main.rs:42'), [{
      type: 'link',
      path: 'src/main.rs',
      raw: 'src/main.rs:42',
      line: 42,
    }]);
    assert.deepEqual(links('at src/main.rs:42:5'), [{
      type: 'link',
      path: 'src/main.rs',
      raw: 'src/main.rs:42:5',
      line: 42,
      column: 5,
    }]);
    assert.deepEqual(links('use `plan.md` and `src/main.rs:42`').map((part) => part.raw), [
      '`plan.md`',
      '`src/main.rs:42`',
    ]);
    assert.equal(links('visit https://example.com/docs/plan.md today').length, 0);
    assert.equal(links('visit http://example.com/plan.md today').length, 0);
    assert.equal(links('version v0.5.2 and 1.2.3').length, 0);
    assert.equal(links('plain prose without files').length, 0);
    assert.equal(parseFileRef('v0.5.2'), null);
    assert.deepEqual(openFileMessage({ path: 'src/main.rs', line: 42, column: 5 }), {
      type: 'openFile',
      path: 'src/main.rs',
      line: 42,
      column: 5,
    });
    assert.deepEqual(openFileMessage({ path: 'plan.md' }), { type: 'openFile', path: 'plan.md' });

    const snapshot = sampleSnapshot();
    snapshot.session.transcript = [{
      id: 't1',
      role: 'agent',
      agent: 'codex',
      content: 'Edit docs/plan.md and src/main.rs:42',
    }];
    snapshot.graph = {
      id: 'plan-abc',
      phase: 'awaiting_approval',
      user_prompt: 'Update `plan.md`',
      approval: { rev: 2, notes: ['See src/main.rs:42:5'], steps: [{ job: 'Write docs/plan.md' }] },
    };
    const views = sharedViews({ snapshot });
    assert.equal(views.unified.transcript[0].segments.some((part) => part.path === 'docs/plan.md'), true);
    assert.equal(views.unified.plan.segments.some((part) => part.path === 'plan.md'), true);
    assert.equal(views.unified.plan.segments.some((part) => part.line === 42 && part.column === 5), true);

    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(script, /createTextNode/);
    assert.match(script, /createElement\('button'\)/);
    assert.match(script, /type: 'openFile'/);
    assert.match(script, /renderLinkedText/);
    assert.doesNotMatch(script, /body\.innerHTML/);
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.match(html, /id="planBody"/);
    assert.match(html, /\{\{fileLinksUri\}\}/);
  });

  it('tc_5027_open_file_path_resolution', () => {
    // TC-5027 / UX-5027
    const workspace = tempDir();
    const worktree = tempDir();
    fs.mkdirSync(path.join(worktree, 'src'));
    fs.writeFileSync(path.join(worktree, 'src', 'main.rs'), 'fn main() {}\n');
    fs.writeFileSync(path.join(workspace, 'plan.md'), 'plan\n');

    const snapshot = {
      workspace: workspace,
      session: {
        workspaces: [{ path: worktree, name: 'feature', current: true, available: true }],
      },
    };
    assert.equal(activeWorktreeRoot(snapshot, workspace), worktree);
    assert.equal(pickOpenRoot(snapshot, workspace, fs), worktree);
    assert.equal(activeWorktreeRoot({ workspace: workspace }, workspace), workspace);

    const nested = resolveOpenFile({
      root: worktree,
      requestPath: 'src/main.rs',
      line: 42,
      column: 5,
      fs: fs,
      path: path,
    });
    assert.equal(nested.ok, true);
    assert.equal(nested.fsPath, fs.realpathSync(path.join(worktree, 'src', 'main.rs')));
    assert.equal(nested.line, 42);
    assert.equal(nested.column, 5);

    const fallback = resolveOpenFile({
      root: pickOpenRoot({ workspace: workspace }, workspace, fs),
      requestPath: 'plan.md',
      fs: fs,
      path: path,
    });
    assert.equal(fallback.ok, true);

    const traversal = resolveOpenFile({
      root: worktree,
      requestPath: '../secret.md',
      fs: fs,
      path: path,
    });
    assert.equal(traversal.ok, false);
    assert.match(traversal.error, /outside the active worktree/);

    const absolute = resolveOpenFile({
      root: worktree,
      requestPath: '/etc/passwd',
      fs: fs,
      path: path,
    });
    assert.equal(absolute.ok, false);
    assert.match(absolute.error, /outside the active worktree/);

    const missing = resolveOpenFile({
      root: worktree,
      requestPath: 'missing.md',
      fs: fs,
      path: path,
    });
    assert.equal(missing.ok, false);
    assert.match(missing.error, /File not found: missing\.md/);

    const outside = tempDir();
    fs.writeFileSync(path.join(outside, 'secret.txt'), 'nope\n');
    fs.symlinkSync(path.join(outside, 'secret.txt'), path.join(worktree, 'link.txt'));
    const escaped = resolveOpenFile({
      root: worktree,
      requestPath: 'link.txt',
      fs: fs,
      path: path,
    });
    assert.equal(escaped.ok, false);
    assert.match(escaped.error, /outside the active worktree/);

    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.match(extension, /message\.type === 'openFile'/);
    assert.match(extension, /openTextDocument/);
    assert.match(extension, /showTextDocument/);
    assert.match(extension, /onActionError/);
    const errors = createSidebarErrorState({ timeoutMs: 9000 });
    errors.onActionError(missing.error);
    errors.onPollSuccess();
    assert.equal(errors.display(), 'File not found: missing.md');
    errors.dismiss();
    assert.equal(errors.display(), '');
  });

  it('tc_5028_sidebar_spec_review_gate', async () => {
    // TC-5028 / UX-5028
    const snapshot = sampleSnapshot();
    snapshot.graph = { id: 'run-spec', phase: 'awaiting_spec_review' };
    snapshot.turn = { state: 'awaiting_spec_review', conversation_id: 'conv-1', since_ms: 1 };
    snapshot.session.conversations = [{ id: 'conv-1', title: 'Spec', running: false }];
    const record = {
      review_id: 'rev-1',
      graph_id: 'run-spec',
      status: 'pending',
      spec_digest: 'abc',
      spec_paths: ['docs/specs/SPEC-demo.md'],
      round: 1,
    };
    const gate = specReviewGate(snapshot, record);
    assert.equal(gate.reviewId, 'rev-1');
    assert.deepEqual(gate.paths, ['docs/specs/SPEC-demo.md']);
    const views = sharedViews({ snapshot, specReview: record });
    assert.equal(views.unified.specReview.segments.some((part) => part.path === 'docs/specs/SPEC-demo.md'), true);
    assert.equal(awaitingPhase(snapshot), 'awaiting_spec_review');
    assert.equal(headerBadges(snapshot).awaitingApproval, 1);
    assert.equal(worktreeBadge(worktreeGroups(snapshot)[0], snapshot), 'awaiting_spec_review');
    assert.equal(worktreeSections(snapshot).groups[0].conversations[0].status, 'Spec 대기');

    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.match(html, /id="specReview"/);
    assert.match(html, /id="specApprove"/);
    assert.match(html, /id="specReject"/);
    assert.doesNotMatch(html, /id="specEdit"/);
    assert.doesNotMatch(html, /id="specReviewFeedback"/);
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(script, /specReviewDecision/);
    assert.match(script, /renderLinkedText\(ui\.specReviewBody/);

    const mock = await startMockDashboard({ snapshot });
    mock.state.specReviews = [record];
    const client = createSessionClient({
      discovery: { base_url: mock.baseUrl, token_required: false },
      platform: 'linux',
    });
    const listed = await client.listSpecReviews('run-spec');
    assert.equal(listed.reviews[0].review_id, 'rev-1');
    await client.decideSpecReview('rev-1', 'approve');
    await assert.rejects(() => client.decideSpecReview('rev-1', 'request_changes', '  '), /Edit needs feedback/);
    await client.decideSpecReview('rev-1', 'request_changes', 'tighten FR-1', 'abc');
    await client.decideSpecReview('rev-1', 'reject');
    assert.equal(mock.state.specDecisions[0].body.verdict, 'approve');
    assert.equal(mock.state.specDecisions[1].body.verdict, 'request_changes');
    assert.equal(mock.state.specDecisions[1].body.text, 'tighten FR-1');
    assert.equal(mock.state.specDecisions[2].body.verdict, 'reject');
    assert.equal(mock.state.specDecisions[0].headers['x-dmuxai-human'], '1');
    await mock.close();
  });

  it('tc_5029_sidebar_interview_gate', async () => {
    // TC-5029 / UX-5029
    const snapshot = sampleSnapshot();
    snapshot.graph = { id: 'run-grill', phase: 'awaiting_interview' };
    snapshot.turn = { state: 'awaiting_interview', conversation_id: 'conv-1', since_ms: 1 };
    snapshot.session.conversations = [{ id: 'conv-1', title: 'Grill', running: false }];
    const record = {
      interview_id: 'abcd1234abcd1234',
      run_id: 'run-grill',
      status: 'awaiting_interview',
      next: 'answers',
      round: 1,
      questions: [{ n: 1, title: 'Keep the sidebar gate?', recommended: 'yes' }],
    };
    const gate = interviewGate(snapshot, record);
    assert.equal(gate.interviewId, 'abcd1234abcd1234');
    assert.match(gate.text, /Keep the sidebar gate/);
    assert.equal(awaitingPhase(snapshot), 'awaiting_interview');
    assert.equal(headerBadges(snapshot).awaitingApproval, 1);
    assert.equal(worktreeBadge(worktreeGroups(snapshot)[0], snapshot), 'awaiting_interview');
    assert.equal(worktreeSections(snapshot).groups[0].conversations[0].status, 'Interview 대기');

    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.match(html, /id="interview"/);
    assert.match(html, /id="interviewYes"/);
    assert.match(html, /id="interviewConfirm"/);
    assert.match(html, /id="interviewCancel"/);
    assert.doesNotMatch(html, /id="interviewAnswer"/);
    assert.equal((html.match(/<textarea\b/g) || []).length, 1);
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(script, /interviewAnswer/);
    assert.match(script, /interviewConfirm/);
    assert.match(script, /interviewCancel/);
    assert.match(script, /routeComposerSend/);

    const mock = await startMockDashboard({ snapshot });
    mock.state.interviews = [record];
    const client = createSessionClient({
      discovery: { base_url: mock.baseUrl, token_required: false },
      platform: 'linux',
    });
    const listed = await client.listInterviews();
    assert.equal(listed.interviews[0].interview_id, record.interview_id);
    await assert.rejects(() => client.interviewAction(record.interview_id, 'answer', { text: '  ' }), /empty/);
    await client.interviewAction(record.interview_id, 'answer', { text: 'yes', accept_recommended: true });
    await client.interviewAction(record.interview_id, 'confirm', {});
    await client.interviewAction(record.interview_id, 'cancel', {});
    assert.equal(mock.state.interviewActions[0].url, '/api/interviews/' + record.interview_id + '/answer');
    assert.equal(mock.state.interviewActions[0].body.accept_recommended, true);
    assert.equal(mock.state.interviewActions[1].url.endsWith('/confirm'), true);
    assert.equal(mock.state.interviewActions[2].url.endsWith('/cancel'), true);
    assert.equal(mock.state.interviewActions[0].headers['x-dmuxai-human'], '1');
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.match(extension, /interviewAction/);
    assert.match(extension, /awaiting_interview/);
    await mock.close();
  });

  it('tc_5030_sidebar_runner_error_banner', () => {
    // TC-5030 / FR-5030
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.match(extension, /surfaceRunnerFailure/);
    assert.match(extension, /turn\.state !== 'failed'/);
    const errors = createSidebarErrorState({ timeoutMs: 9000 });
    errors.onActionError('fake failed: Free usage limit reached');
    errors.onPollSuccess();
    assert.equal(errors.display(), 'fake failed: Free usage limit reached');
    const runner = fs.readFileSync(path.join(root, '..', '..', 'src', 'agent', 'custom.rs'), 'utf8');
    assert.match(runner, /tc_5030_runner_error_fails_immediately/);
    assert.match(runner, /Free usage limit reached|fatal_stderr_reason/);
  });

  it('tc_5211_preconfirm_uncreated_paths_are_not_links', () => {
    // TC-5211 / UX-5211
    const workspace = tempDir();
    const card = [
      'Grill interview confirmation — dmuxai writes the SPEC and PLAN from these decisions.',
      '- GitHub OAuth',
      'SPEC: docs/specs/SPEC-login-page.md (created after Confirm) · PLAN: docs/plans/PLAN-login-page.md (created after Confirm)',
      'Confirm with `y` (or /interview confirm) to write the SPEC and PLAN; /interview cancel stops. Nothing is written before you confirm.',
    ].join('\n');
    const options = linkOptionsForSnapshot({ workspace: workspace }, workspace);
    function links(text) {
      return tokenizeFileLinks(text, options).filter((part) => part.type === 'link');
    }
    assert.equal(links(card).length, 0);
    assert.equal(links('see `docs/specs/SPEC-login-page.md` before confirm. Nothing is written before you confirm.').length, 0);

    const snapshot = sampleSnapshot();
    snapshot.workspace = workspace;
    snapshot.session.transcript = [{
      id: 'sys-confirm',
      role: 'system',
      content: card,
    }];
    const views = sharedViews({ snapshot });
    const segments = views.unified.transcript[0].segments || [];
    assert.equal(segments.some((part) => part.path === 'docs/specs/SPEC-login-page.md'), false);
    assert.equal(segments.some((part) => part.path === 'docs/plans/PLAN-login-page.md'), false);
  });

  it('tc_5212_written_spec_plan_paths_open', () => {
    // TC-5212 / UX-5212
    const workspace = tempDir();
    fs.mkdirSync(path.join(workspace, 'docs', 'specs'), { recursive: true });
    fs.mkdirSync(path.join(workspace, 'docs', 'plans'), { recursive: true });
    fs.mkdirSync(path.join(workspace, 'docs', 'tasks'), { recursive: true });
    fs.writeFileSync(path.join(workspace, 'docs', 'specs', 'SPEC-login-page.md'), '# SPEC\n');
    fs.writeFileSync(path.join(workspace, 'docs', 'plans', 'PLAN-login-page.md'), '# PLAN\n');
    fs.writeFileSync(path.join(workspace, 'docs', 'tasks', 'TASKS-login-page.md'), '# TASKS\n');
    const options = linkOptionsForSnapshot({ workspace: workspace }, workspace);
    const card = 'SPEC: docs/specs/SPEC-login-page.md (created after Confirm) · PLAN: docs/plans/PLAN-login-page.md (created after Confirm)';
    const wrote = 'Wrote docs/specs/SPEC-login-page.md (sha256 abc) and docs/plans/PLAN-login-page.md (sha256 def), docs/tasks/TASKS-login-page.md (sha256 ghi).';
    const cardLinks = tokenizeFileLinks(card, options).filter((part) => part.type === 'link').map((part) => part.path);
    const wroteLinks = tokenizeFileLinks(wrote, options).filter((part) => part.type === 'link').map((part) => part.path);
    assert.deepEqual(cardLinks, ['docs/specs/SPEC-login-page.md', 'docs/plans/PLAN-login-page.md']);
    assert.equal(wroteLinks.includes('docs/specs/SPEC-login-page.md'), true);
    assert.equal(wroteLinks.includes('docs/plans/PLAN-login-page.md'), true);
    assert.equal(wroteLinks.includes('docs/tasks/TASKS-login-page.md'), true);

    const opened = resolveOpenFile({
      root: workspace,
      requestPath: 'docs/plans/PLAN-login-page.md',
      fs: fs,
      path: path,
    });
    assert.equal(opened.ok, true);
    assert.equal(opened.fsPath, fs.realpathSync(path.join(workspace, 'docs', 'plans', 'PLAN-login-page.md')));

    const snapshot = sampleSnapshot();
    snapshot.workspace = workspace;
    snapshot.session.transcript = [{ id: 'wrote', role: 'system', content: wrote }];
    const views = sharedViews({ snapshot });
    assert.equal(views.unified.transcript[0].segments.some((part) => part.path === 'docs/specs/SPEC-login-page.md'), true);
  });

  it('tc_5213_missing_planned_path_friendly_notice', () => {
    // TC-5213 / UX-5213
    const workspace = tempDir();
    const missingPlan = resolveOpenFile({
      root: workspace,
      requestPath: 'docs/plans/PLAN-login-page.md',
      fs: fs,
      path: path,
    });
    assert.equal(missingPlan.ok, false);
    assert.equal(
      missingPlan.error,
      'This file is created after you confirm the interview: docs/plans/PLAN-login-page.md'
    );
    assert.equal(/File not found/.test(missingPlan.error), false);

    const missing = resolveOpenFile({
      root: workspace,
      requestPath: 'missing.md',
      fs: fs,
      path: path,
    });
    assert.equal(missing.ok, false);
    assert.match(missing.error, /File not found: missing\.md/);
  });

  it('tc_5214_existing_workspace_file_links_unchanged', () => {
    // TC-5214 / UX-5214
    const workspace = tempDir();
    fs.mkdirSync(path.join(workspace, 'docs'));
    fs.mkdirSync(path.join(workspace, 'src'));
    fs.writeFileSync(path.join(workspace, 'docs', 'plan.md'), 'plan\n');
    fs.writeFileSync(path.join(workspace, 'src', 'main.rs'), 'fn main() {}\n');
    const options = linkOptionsForSnapshot({ workspace: workspace }, workspace);
    function links(text) {
      return tokenizeFileLinks(text, options).filter((part) => part.type === 'link');
    }
    assert.deepEqual(links('open docs/plan.md now').map((part) => part.path), ['docs/plan.md']);
    assert.deepEqual(links('at src/main.rs:42').map((part) => part.path), ['src/main.rs']);
    assert.equal(links('visit https://example.com/docs/plan.md today').length, 0);
    assert.equal(links('version v0.5.2 and 1.2.3').length, 0);
    const opened = resolveOpenFile({
      root: workspace,
      requestPath: 'docs/plan.md',
      fs: fs,
      path: path,
    });
    assert.equal(opened.ok, true);
  });

  it('tc_5215_sidebar_dom_and_mcp_unchanged', () => {
    // TC-5215 / NFR-5215
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    const fileLinks = fs.readFileSync(path.join(root, 'lib', 'fileLinks.js'), 'utf8');
    const session = fs.readFileSync(path.join(root, 'lib', 'sidebarSession.js'), 'utf8');
    assert.doesNotMatch(script, /innerHTML/);
    assert.doesNotMatch(fileLinks, /innerHTML/);
    assert.match(script, /createTextNode/);
    assert.match(script, /type: 'openFile'/);
    assert.match(session, /linkOptionsForSnapshot/);
    const mcp = fs.readFileSync(path.join(root, 'lib', 'mcpConfig.js'), 'utf8');
    assert.doesNotMatch(mcp, /plannedDocMissingNotice|linkOptionsForSnapshot/);
  });

  function mappedHostFs(realRoot, aliases, hostKind) {
    function mapToReal(value) {
      const raw = String(value || '');
      if (raw === realRoot || raw.indexOf(realRoot + path.sep) === 0) {
        return raw;
      }
      const linux = toComparableLinuxPath(raw);
      for (let i = 0; i < aliases.length; i += 1) {
        const aliasLinux = toComparableLinuxPath(aliases[i]);
        if (linux === aliasLinux) {
          return realRoot;
        }
        if (aliasLinux && linux.indexOf(aliasLinux + '/') === 0) {
          return path.join(realRoot, linux.slice(aliasLinux.length + 1));
        }
      }
      return raw;
    }
    function hostVisible(value) {
      const raw = String(value || '');
      if (hostKind === 'windows-drive') {
        return /^[a-zA-Z]:[\\/]/.test(raw);
      }
      if (hostKind === 'windows-unc') {
        return /^[/\\]{2}wsl(?:\$|\.localhost)[/\\]/i.test(raw);
      }
      return raw.charAt(0) === '/';
    }
    return {
      existsSync(value) {
        return hostVisible(value) && fs.existsSync(mapToReal(value));
      },
      statSync(value) {
        return fs.statSync(mapToReal(value));
      },
      realpathSync(value) {
        fs.realpathSync(mapToReal(value));
        return value;
      },
    };
  }

  it('tc_5216_mnt_drive_windows_path_resolution', () => {
    // TC-5216 / UX-5216
    const realRoot = tempDir();
    fs.mkdirSync(path.join(realRoot, 'docs', 'plans'), { recursive: true });
    fs.writeFileSync(path.join(realRoot, 'docs', 'plans', 'PLAN-login-page.md'), '# PLAN\n');
    const linuxRoot = '/mnt/c/work/proj';
    const windowsRoot = 'C:\\work\\proj';
    const hostFs = mappedHostFs(realRoot, [linuxRoot, windowsRoot, 'C:/work/proj'], 'windows-drive');

    assert.equal(toComparableLinuxPath(windowsRoot), linuxRoot);
    assert.equal(
      pickOpenRoot({ workspace: linuxRoot }, windowsRoot, hostFs),
      windowsRoot
    );
    assert.equal(
      pickOpenRoot({ workspace: windowsRoot }, linuxRoot, hostFs),
      windowsRoot
    );

    const fromLinuxRoot = resolveOpenFile({
      root: linuxRoot,
      requestPath: 'docs/plans/PLAN-login-page.md',
      fs: hostFs,
      path: path,
    });
    assert.equal(fromLinuxRoot.ok, true, fromLinuxRoot.error);
    assert.equal(/File not found/.test(fromLinuxRoot.error || ''), false);

    const fromWindowsFile = resolveOpenFile({
      root: windowsRoot,
      requestPath: '/mnt/c/work/proj/docs/plans/PLAN-login-page.md',
      fs: hostFs,
      path: path,
    });
    assert.equal(fromWindowsFile.ok, true, fromWindowsFile.error);
  });

  it('tc_5217_wsl_unc_path_resolution', () => {
    // TC-5217 / UX-5216
    const realRoot = tempDir();
    fs.mkdirSync(path.join(realRoot, 'docs', 'specs'), { recursive: true });
    fs.writeFileSync(path.join(realRoot, 'docs', 'specs', 'SPEC-login-page.md'), '# SPEC\n');
    const linuxRoot = '/home/me/proj';
    const localhostRoot = '\\\\wsl.localhost\\Ubuntu\\home\\me\\proj';
    const dollarRoot = '\\\\wsl$\\Ubuntu\\home\\me\\proj';
    const hostFs = mappedHostFs(realRoot, [linuxRoot, localhostRoot, dollarRoot], 'windows-unc');

    assert.equal(toComparableLinuxPath(localhostRoot), linuxRoot);
    assert.equal(toComparableLinuxPath(dollarRoot), linuxRoot);
    assert.equal(
      pickOpenRoot({ workspace: linuxRoot }, localhostRoot, hostFs),
      localhostRoot
    );
    assert.equal(
      pickOpenRoot({ workspace: linuxRoot }, dollarRoot, hostFs),
      dollarRoot
    );

    const localhostOpen = resolveOpenFile({
      root: localhostRoot,
      requestPath: '/home/me/proj/docs/specs/SPEC-login-page.md',
      fs: hostFs,
      path: path,
    });
    assert.equal(localhostOpen.ok, true, localhostOpen.error);

    const dollarOpen = resolveOpenFile({
      root: pickOpenRoot({ workspace: linuxRoot }, dollarRoot, hostFs),
      requestPath: 'docs/specs/SPEC-login-page.md',
      fs: hostFs,
      path: path,
    });
    assert.equal(dollarOpen.ok, true, dollarOpen.error);
  });

  it('tc_5218_written_docs_open_across_wsl_windows_roots', () => {
    // TC-5218 / UX-5216, UX-5212
    const realRoot = tempDir();
    fs.mkdirSync(path.join(realRoot, 'docs', 'specs'), { recursive: true });
    fs.mkdirSync(path.join(realRoot, 'docs', 'plans'), { recursive: true });
    fs.writeFileSync(path.join(realRoot, 'docs', 'specs', 'SPEC-login-page.md'), '# SPEC\n');
    fs.writeFileSync(path.join(realRoot, 'docs', 'plans', 'PLAN-login-page.md'), '# PLAN\n');

    const driveFs = mappedHostFs(realRoot, ['/mnt/c/work/proj', 'C:\\work\\proj'], 'windows-drive');
    const driveRoot = pickOpenRoot({
      workspace: '/mnt/c/work/proj',
      session: { workspaces: [{ path: '/mnt/c/work/proj', current: true }] },
    }, 'C:\\work\\proj', driveFs);
    const plan = resolveOpenFile({
      root: driveRoot,
      requestPath: 'docs/plans/PLAN-login-page.md',
      fs: driveFs,
      path: path,
    });
    assert.equal(plan.ok, true, plan.error);
    assert.equal(/File not found/.test(plan.error || ''), false);

    const uncFs = mappedHostFs(
      realRoot,
      ['/home/me/proj', '\\\\wsl.localhost\\Ubuntu\\home\\me\\proj'],
      'windows-unc'
    );
    const uncRoot = pickOpenRoot({ workspace: '/home/me/proj' }, '\\\\wsl.localhost\\Ubuntu\\home\\me\\proj', uncFs);
    const spec = resolveOpenFile({
      root: uncRoot,
      requestPath: 'docs/specs/SPEC-login-page.md',
      fs: uncFs,
      path: path,
    });
    assert.equal(spec.ok, true, spec.error);
    assert.equal(/File not found/.test(spec.error || ''), false);
  });
});
