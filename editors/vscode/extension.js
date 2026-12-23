'use strict';

const vscode = require('vscode');
const { spawn } = require('child_process');
const fs = require('fs');
const path = require('path');
const { resolveRuntime, runtimeCommand, toLinuxWorkspace, settingsModel, windowsDriveWslNotice } = require('./lib/runtime');
const { attachSession } = require('./lib/attach');
const { planGate, createModelLoadTracker } = require('./lib/session');
const {
  createRunnersController,
  overlayAgents,
  disabledSelectedNotice,
} = require('./lib/runnersPanel');
const {
  createSidebarErrorState,
  conversationSwitchPlan,
  worktreeSwitchPlan,
  newConversationPlan,
  worktreeGroups,
  waitingJumpPlan,
  headerBadges,
  ACTION_ERROR_TIMEOUT_MS,
} = require('./lib/sidebarView');
const { statusBarModel, containsSecret } = require('./lib/statusBar');
const { formatEditorSelections, NO_EDITOR_WARNING } = require('./lib/selectionRef');
const { sharedViews } = require('./lib/sidebarSession');
const { createScopeState, reduceScope, reconcileScope } = require('./lib/fullViewPanel');
const { pickOpenRoot, resolveOpenFile } = require('./lib/fileLinks');
const { planWorkingTreeDiff, gitShowHead } = require('./lib/changedFiles');
const { cursorMcpServer, registerCursorMcp } = require('./lib/mcpConfig');
const { renderSidebarHtml } = require('./lib/sidebarHtml');
const gateUx = require('./lib/gateUx');
const { createBinaryResolver, resolveBinaryWslAsync, shouldShowWslInstallButton } = require('./lib/binaryInstall');
const { openDashboardExternal } = require('./lib/openDashboard');
const {
  decodeWslOutput,
  resolveWslDistro,
  persistWslDistroSelection,
  wslOnboardingModel,
  runWsl,
} = require('./lib/wsl');
const { deliverAttachments, pruneAttachments } = require('./lib/imageAttachments');
const {
  mergeWorkItems,
  todosFromSnapshot,
  sanitizeWorkError,
  todoRunBody,
  boardRunBody,
  planBoardSessionOpen,
  shouldRefreshWorkItems,
  stripPayloadSecrets,
} = require('./lib/workItems');

function workspaceFolder() {
  const folders = vscode.workspace.workspaceFolders;
  return folders && folders[0] ? folders[0].uri.fsPath : '';
}

function config() {
  return vscode.workspace.getConfiguration('dmuxai');
}

function currentRuntime() {
  return resolveRuntime(process.platform, config().get('runtime') || 'auto');
}

const binaryResolvers = new Map();

function binaryResolverFor(runtime, distro) {
  const binarySetting = config().get('binary') || 'dmuxai';
  const autoInstall = config().get('autoInstallBinary') !== false;
  const key = [runtime.runtime, distro, binarySetting, autoInstall].join('|');
  if (!binaryResolvers.has(key)) {
    binaryResolvers.set(key, createBinaryResolver({
      runtime: runtime.runtime,
      binary: binarySetting,
      distro,
      autoInstall,
    }));
  }
  return binaryResolvers.get(key);
}

function resolveBinaryForConfig(runtime, distro) {
  return binaryResolverFor(runtime, distro).resolve();
}

function workspaceRefs() {
  const folders = vscode.workspace.workspaceFolders || [];
  const refs = [];
  folders.forEach(function (folder) {
    if (folder && folder.uri) {
      refs.push(String(folder.uri.toString()));
      refs.push(String(folder.uri.fsPath || ''));
    }
  });
  return refs.filter(Boolean);
}

function configuredWslDistro() {
  const inspected = config().inspect('wslDistro') || {};
  const explicit = inspected.workspaceFolderValue || inspected.workspaceValue || inspected.globalValue;
  if (explicit != null && String(explicit).trim()) {
    return String(explicit).trim();
  }
  return String(config().get('wslDistro') || '').trim();
}

function resolveConfiguredWslDistro() {
  return resolveWslDistro({
    configured: configuredWslDistro(),
    workspaceRefs: workspaceRefs(),
  });
}

function wslExec(distro, args) {
  const result = runWsl(['-d', distro || 'Ubuntu', '--'].concat(args));
  if (result.status !== 0) {
    const error = new Error(result.stderr || result.stdout || 'wsl.exe failed');
    error.code = result.error && result.error.code;
    throw error;
  }
  return result.stdout;
}

function readMaybeWsl(runtime, distro, linuxPath) {
  if (runtime !== 'wsl') {
    return fs.readFileSync(linuxPath, 'utf8');
  }
  return wslExec(distro, ['cat', linuxPath]);
}

function wslUserDiscoveryPath(distro) {
  const stateDir = wslEnv(distro, 'DMUXAI_STATE_DIR');
  if (stateDir) {
    return stateDir.replace(/\/$/, '') + '/web.json';
  }
  const xdg = wslEnv(distro, 'XDG_STATE_HOME');
  if (xdg) {
    return xdg.replace(/\/$/, '') + '/dmuxai/web.json';
  }
  const home = wslEnv(distro, 'HOME') || '/root';
  return home.replace(/\/$/, '') + '/.local/state/dmuxai/web.json';
}

function wslEnv(distro, name) {
  try {
    return wslExec(distro, ['printenv', name]).trim();
  } catch (error) {
    return '';
  }
}

async function startDashboard(runtime, workspacePath, binary, distro) {
  const built = runtimeCommand({
    runtime: runtime.runtime,
    workspacePath,
    binary: binary || config().get('binary') || 'dmuxai',
    distro: distro || 'Ubuntu',
    args: ['--web'],
  });
  if (!built.ok) {
    return built;
  }
  return new Promise(function (resolve) {
    const child = spawn(built.spec.command, built.spec.args, {
      cwd: built.spec.cwd,
      detached: true,
      stdio: ['ignore', 'pipe', 'pipe'],
      env: Object.assign({}, process.env, built.spec.env || {}),
    });
    const chunks = [];
    child.stdout.on('data', function (chunk) { chunks.push(Buffer.from(chunk)); });
    child.stderr.on('data', function (chunk) { chunks.push(Buffer.from(chunk)); });
    function decodedOutput() {
      return decodeWslOutput(Buffer.concat(chunks));
    }
    child.on('error', function (error) {
      resolve({ ok: false, error: error.message });
    });
    child.unref();
    const started = Date.now();
    const timer = setInterval(function () {
      const discovery = runtime.runtime === 'wsl'
        ? path.posix.join(toLinuxWorkspace(workspacePath), '.dmuxai', 'web.json')
        : path.join(workspacePath, '.dmuxai', 'web.json');
      try {
        readMaybeWsl(runtime.runtime, distro, discovery);
        clearInterval(timer);
        resolve({ ok: true });
      } catch (error) {
        if (Date.now() - started > 20000) {
          clearInterval(timer);
          resolve({ ok: false, error: decodedOutput() || 'Timed out waiting for dmuxai --web.' });
        }
      }
    }, 400);
  });
}

class ChatViewProvider {
  constructor(context) {
    this.context = context;
    this.chatView = null;
    this.panel = null;
    this.client = null;
    this.timer = null;
    this.snapshot = null;
    this.changes = null;
    this.diffTexts = new Map();
    context.subscriptions.push(vscode.workspace.registerTextDocumentContentProvider('dmuxai-diff', {
      provideTextDocumentContent: (uri) => this.diffTexts.get(uri.toString()) || '',
    }));
    this.specReview = null;
    this.interview = null;
    this.lastFailedSince = 0;
    this.extraSnapshots = {};
    this.errors = createSidebarErrorState({ timeoutMs: ACTION_ERROR_TIMEOUT_MS });
    this.errorTimer = null;
    this.status = 'Idle';
    this.modelLoads = createModelLoadTracker({ maxFailures: 1 });
    this.binaryResolvers = new Map();
    this.wslDistro = '';
    this.wslDistros = [];
    this.wslOnboarding = { visible: false };
    this.wslNotice = '';
    this.installingWsl = false;
    this.scope = createScopeState();
    this.runners = null;
    this.runnersNotice = '';
    this.workTab = 'chat';
    this.workItems = { items: [], launchAllowed: true };
    this.dashboardToken = '';
    this.connecting = false;
    this.keepPolling = false;
    this.chatReady = false;
    this.panelReady = false;
    this.pendingChatMessages = [];
    this.pendingPanelMessages = [];
    this.pendingOrphanMessages = [];
    this.statusBarItem = null;
  }

  get error() {
    return this.errors.display();
  }

  set error(value) {
    if (value) {
      this.errors.onActionError(value);
    } else {
      this.errors.dismiss();
    }
  }

  resolveChatView(webviewView) {
    this.chatView = webviewView;
    this.chatReady = false;
    if (this.pendingOrphanMessages.length) {
      this.pendingChatMessages = this.pendingChatMessages.concat(this.pendingOrphanMessages);
      this.pendingOrphanMessages = [];
    }
    this.bindWebview(webviewView.webview);
    webviewView.onDidDispose(() => {
      if (this.chatView === webviewView) {
        this.chatView = null;
        this.chatReady = false;
      }
    });
    this.ensureConnected();
  }

  openPanel() {
    if (this.panel) {
      this.panel.reveal(vscode.ViewColumn.Active);
      this.render();
      return;
    }
    const panel = vscode.window.createWebviewPanel(
      'dmuxai.panel',
      'DmuxAI',
      vscode.ViewColumn.Active,
      {
        enableScripts: true,
        retainContextWhenHidden: true,
        localResourceRoots: [
          vscode.Uri.joinPath(this.context.extensionUri, 'media'),
          vscode.Uri.joinPath(this.context.extensionUri, 'lib'),
        ],
      }
    );
    this.panel = panel;
    this.panelReady = false;
    this.bindWebview(panel.webview);
    panel.onDidDispose(() => {
      if (this.panel === panel) {
        this.panel = null;
        this.panelReady = false;
      }
    });
    this.ensureConnected();
  }

  ensureConnected() {
    if (!this.client) {
      this.connect();
    } else {
      this.render();
    }
  }

  bindWebview(webview) {
    webview.options = {
      enableScripts: true,
      localResourceRoots: [
        vscode.Uri.joinPath(this.context.extensionUri, 'media'),
        vscode.Uri.joinPath(this.context.extensionUri, 'lib'),
      ],
    };
    webview.html = this.html(webview);
    webview.onDidReceiveMessage((message) => {
      if (message && message.type === 'ready') {
        this.markWebviewReady(webview);
        this.render();
        return;
      }
      this.onMessage(message);
    });
  }

  html(webview) {
    const styleUri = webview.asWebviewUri(vscode.Uri.joinPath(this.context.extensionUri, 'media', 'sidebar.css'));
    const scriptUri = webview.asWebviewUri(vscode.Uri.joinPath(this.context.extensionUri, 'media', 'sidebar.js'));
    const fileLinksUri = webview.asWebviewUri(vscode.Uri.joinPath(this.context.extensionUri, 'lib', 'fileLinks.js'));
    const gateUxUri = webview.asWebviewUri(vscode.Uri.joinPath(this.context.extensionUri, 'lib', 'gateUx.js'));
    const changedFilesUri = webview.asWebviewUri(vscode.Uri.joinPath(this.context.extensionUri, 'lib', 'changedFiles.js'));
    const chatMessagesUri = webview.asWebviewUri(vscode.Uri.joinPath(this.context.extensionUri, 'lib', 'chatMessages.js'));
    const chatScrollUri = webview.asWebviewUri(vscode.Uri.joinPath(this.context.extensionUri, 'lib', 'chatScroll.js'));
    const markdownUri = webview.asWebviewUri(vscode.Uri.joinPath(this.context.extensionUri, 'lib', 'markdown.js'));
    const composerAttachmentsUri = webview.asWebviewUri(
      vscode.Uri.joinPath(this.context.extensionUri, 'media', 'composerAttachments.js')
    );
    const runnersPanelUri = webview.asWebviewUri(
      vscode.Uri.joinPath(this.context.extensionUri, 'lib', 'runnersPanel.js')
    );
    const workItemsUri = webview.asWebviewUri(
      vscode.Uri.joinPath(this.context.extensionUri, 'lib', 'workItems.js')
    );
    const slashPaletteUri = webview.asWebviewUri(
      vscode.Uri.joinPath(this.context.extensionUri, 'lib', 'slashPalette.js')
    );
    const raw = fs.readFileSync(path.join(this.context.extensionPath, 'media', 'sidebar.html'), 'utf8');
    return renderSidebarHtml(raw, {
      cspSource: webview.cspSource,
      styleUri: styleUri.toString(),
      scriptUri: scriptUri.toString(),
      fileLinksUri: fileLinksUri.toString(),
      gateUxUri: gateUxUri.toString(),
      changedFilesUri: changedFilesUri.toString(),
      chatMessagesUri: chatMessagesUri.toString(),
      chatScrollUri: chatScrollUri.toString(),
      markdownUri: markdownUri.toString(),
      composerAttachmentsUri: composerAttachmentsUri.toString(),
      runnersPanelUri: runnersPanelUri.toString(),
      workItemsUri: workItemsUri.toString(),
      slashPaletteUri: slashPaletteUri.toString(),
    });
  }

  post(message) {
    this.deliverHostMessage(message);
  }

  deliverHostMessage(message) {
    if (!this.chatView && !this.panel) {
      this.pendingOrphanMessages.push(message);
      return;
    }
    if (this.chatView) {
      if (this.chatReady) {
        this.chatView.webview.postMessage(message);
      } else {
        this.pendingChatMessages.push(message);
      }
    }
    if (this.panel) {
      if (this.panelReady) {
        this.panel.webview.postMessage(message);
      } else {
        this.pendingPanelMessages.push(message);
      }
    }
  }

  flushPendingMessages(kind) {
    if (kind === 'chat' && this.chatView && this.chatReady) {
      const queued = this.pendingChatMessages.splice(0, this.pendingChatMessages.length);
      queued.forEach((message) => this.chatView.webview.postMessage(message));
    }
    if (kind === 'panel' && this.panel && this.panelReady) {
      const queued = this.pendingPanelMessages.splice(0, this.pendingPanelMessages.length);
      queued.forEach((message) => this.panel.webview.postMessage(message));
    }
  }

  markWebviewReady(webview) {
    if (this.chatView && this.chatView.webview === webview) {
      this.chatReady = true;
      this.flushPendingMessages('chat');
    }
    if (this.panel && this.panel.webview === webview) {
      this.panelReady = true;
      this.flushPendingMessages('panel');
    }
  }

  attachStatusBar(item) {
    this.statusBarItem = item;
    this.updateStatusBar();
  }

  updateStatusBar() {
    if (!this.statusBarItem) {
      return;
    }
    const model = statusBarModel(this.snapshot, this.extraSnapshots, {
      enabled: config().get('statusBar') !== false,
      idle: config().get('statusBarIdle') || 'icon',
    });
    if (containsSecret(model.text) || containsSecret(model.tooltip)) {
      this.statusBarItem.text = '$(comment-discussion)';
      this.statusBarItem.tooltip = 'DmuxAI';
      this.statusBarItem.backgroundColor = undefined;
      this.statusBarItem.show();
      return;
    }
    this.statusBarItem.command = model.command;
    this.statusBarItem.text = model.text || '$(comment-discussion)';
    this.statusBarItem.tooltip = model.tooltip || 'DmuxAI';
    this.statusBarItem.backgroundColor = model.warning
      ? new vscode.ThemeColor('statusBarItem.warningBackground')
      : undefined;
    if (model.visible) {
      this.statusBarItem.show();
    } else {
      this.statusBarItem.hide();
    }
  }

  startBackground() {
    this.keepPolling = true;
    this.updateStatusBar();
    if (workspaceFolder()) {
      this.ensureConnected();
      this.startPoll();
    }
  }

  viewModels() {
    this.scope = reconcileScope(this.scope, this.snapshot);
    const views = sharedViews({
      snapshot: this.snapshot,
      changes: this.changes,
      extraSnapshots: this.extraSnapshots,
      specReview: this.specReview,
      interview: this.interview,
      status: this.status,
      error: this.errors.display(),
      wslOnboarding: this.wslOnboarding,
      notice: this.wslNotice,
      selection: this.scope,
      workItems: this.workItems,
    });
    views.unified = stripPayloadSecrets(views.unified, this.dashboardToken);
    return views;
  }

  runnersController() {
    if (!this.client) {
      return null;
    }
    if (!this.runners || this.runnersClient !== this.client) {
      this.runners = createRunnersController({ client: this.client });
      this.runnersClient = this.client;
    }
    return this.runners;
  }

  postRunners() {
    const panel = this.runners ? this.runners.snapshot() : { open: false, rows: [] };
    this.post({ type: 'runners', panel: panel });
  }

  render() {
    const views = this.viewModels();
    const rows = this.runners ? this.runners.snapshot().rows : [];
    views.unified = Object.assign({}, views.unified, {
      runnersNotice: this.runnersNotice || '',
      agents: overlayAgents(views.unified.agents, rows),
    });
    const payload = { type: 'view', view: views.unified };
    if (this.chatView) {
      this.chatView.webview.postMessage(payload);
    }
    if (this.panel) {
      this.panel.webview.postMessage(payload);
    }
    this.postRunners();
    this.updateStatusBar();
  }

  binaryResolver(runtime, distro) {
    const binarySetting = config().get('binary') || 'dmuxai';
    const autoInstall = config().get('autoInstallBinary') !== false;
    const key = [runtime.runtime, distro, binarySetting, autoInstall].join('|');
    if (!this.binaryResolvers.has(key)) {
      this.binaryResolvers.set(key, createBinaryResolver({
        runtime: runtime.runtime,
        binary: binarySetting,
        distro,
        autoInstall,
      }));
    }
    return this.binaryResolvers.get(key);
  }

  async resolveBinary(runtime, distro) {
    return this.binaryResolver(runtime, distro).resolve();
  }

  async connect() {
    if (this.connecting) {
      return;
    }
    this.connecting = true;
    try {
      await this.connectNow();
    } finally {
      this.connecting = false;
    }
  }

  async connectNow() {
    const folder = workspaceFolder();
    if (!folder) {
      this.status = 'No folder';
      this.error = 'Open a folder before starting DmuxAI.';
      this.render();
      return;
    }
    const runtime = currentRuntime();
    if (!runtime.ok) {
      this.status = 'Error';
      this.error = runtime.error;
      this.render();
      return;
    }
    this.status = 'Connecting';
    this.errors.dismiss();
    this.modelLoads.reset();
    this.wslOnboarding = { visible: false };
    this.wslNotice = runtime.runtime === 'wsl' ? windowsDriveWslNotice(folder) : '';
    this.render();
    let distro = '';
    if (runtime.runtime === 'wsl') {
      const resolved = resolveConfiguredWslDistro();
      this.wslDistros = resolved.distros || [];
      if (!resolved.ok) {
        this.status = 'Error';
        this.error = resolved.error;
        this.wslDistro = '';
        this.wslOnboarding = wslOnboardingModel({
          runtime: 'wsl',
          error: resolved.error,
          distros: this.wslDistros,
          noDistro: true,
          message: resolved.error,
        });
        this.client = null;
        this.render();
        return;
      }
      distro = resolved.distro;
      this.wslDistro = distro;
    }
    const linuxWorkspace = toLinuxWorkspace(folder);
    let binary;
    try {
      binary = await this.resolveBinary(runtime, distro);
    } catch (error) {
      const message = error && error.message ? error.message : String(error);
      this.status = 'Error';
      this.error = message;
      this.client = null;
      this.wslOnboarding = wslOnboardingModel({
        runtime: runtime.runtime,
        error: message,
        distro: distro,
        distros: this.wslDistros,
        missingBinary: runtime.runtime === 'wsl' && shouldShowWslInstallButton(config().get('binary') || 'dmuxai'),
        message: message,
      });
      this.render();
      return;
    }
    const result = await attachSession({
      workspacePath: folder,
      discoveryRoot: runtime.runtime === 'wsl' ? linuxWorkspace : folder,
      linuxWorkspace,
      runtime: runtime.runtime,
      platform: process.platform,
      autoStart: config().get('autoStart') !== false,
      readFile: runtime.runtime === 'wsl'
        ? (file) => readMaybeWsl('wsl', distro, file)
        : undefined,
      userDiscoveryPath: runtime.runtime === 'wsl' ? wslUserDiscoveryPath(distro) : undefined,
      posix: runtime.runtime === 'wsl',
      startDashboard: () => startDashboard(runtime, folder, binary, distro),
    });
    if (!result.ok) {
      this.status = 'Error';
      this.error = result.error;
      this.client = null;
      this.render();
      return;
    }
    this.client = result.client;
    this.dashboardToken = (result.discovery && result.discovery.token) || '';
    this.status = result.started ? 'Started dashboard' : 'Attached';
    this.wslOnboarding = { visible: false };
    await pruneAttachments({
      runtime: runtime.runtime,
      workspaceRoot: folder,
      linuxWorkspace,
      distro: distro || this.wslDistro,
    });
    await this.refresh();
    this.startPoll();
  }

  selectedAgent() {
    const session = this.snapshot && this.snapshot.session;
    const agents = (session && session.agents) || [];
    if (!agents.length) {
      return null;
    }
    return agents.find((agent) => agent.id === session.selected_agent) || agents[0];
  }

  async maybeLoadModels(agentId) {
    if (!this.client || !agentId) {
      return;
    }
    const session = this.snapshot && this.snapshot.session;
    const agents = (session && session.agents) || [];
    const agent = agents.find((item) => item.id === agentId);
    if (!this.modelLoads.shouldRequest(agent)) {
      return;
    }
    this.modelLoads.markRequested(agentId);
    try {
      await this.client.loadModels(agentId);
      this.modelLoads.markLoaded(agentId);
    } catch (error) {
      this.modelLoads.markFailed(agentId);
      this.errors.onActionError(error.message);
      this.scheduleActionErrorExpiry();
      this.render();
    }
  }

  scheduleActionErrorExpiry() {
    if (this.errorTimer) {
      clearTimeout(this.errorTimer);
      this.errorTimer = null;
    }
    if (!this.errors.actionError()) {
      return;
    }
    this.errorTimer = setTimeout(() => {
      this.errors.expireActionError();
      this.errorTimer = null;
      this.render();
    }, ACTION_ERROR_TIMEOUT_MS);
  }

  async refreshExtraSnapshots() {
    this.extraSnapshots = {};
    if (!this.client || typeof this.client.listWorkspaces !== 'function') {
      return;
    }
    try {
      const listed = await this.client.listWorkspaces();
      const workspaces = (listed && listed.workspaces) || [];
      for (const workspace of workspaces) {
        if (!workspace || workspace.focused || !workspace.id) {
          continue;
        }
        try {
          const snapshot = await this.client.stateFor(workspace.id);
          if (workspace.path) {
            this.extraSnapshots[workspace.path] = snapshot;
          }
          this.extraSnapshots[workspace.id] = snapshot;
        } catch (error) {
          // Keep focused snapshot data when another open folder cannot be read.
        }
      }
    } catch (error) {
      this.extraSnapshots = {};
    }
  }

  async refreshGates() {
    this.specReview = null;
    this.interview = null;
    if (!this.client || !this.snapshot || !this.snapshot.graph) {
      return;
    }
    const phase = this.snapshot.graph.phase;
    try {
      if (phase === 'awaiting_spec_review' && typeof this.client.listSpecReviews === 'function') {
        const listed = await this.client.listSpecReviews(this.snapshot.graph.id);
        const reviews = (listed && listed.reviews) || [];
        this.specReview = reviews.find((item) => item && (item.graph_id === this.snapshot.graph.id || item.review_id === this.snapshot.graph.id)) || reviews[0] || null;
      }
      if ((phase === 'awaiting_interview' || phase === 'interviewing') && typeof this.client.listInterviews === 'function') {
        const listed = await this.client.listInterviews();
        const interviews = (listed && listed.interviews) || [];
        this.interview = interviews.find((item) => item && item.run_id === this.snapshot.graph.id) || interviews[0] || null;
      }
    } catch (error) {
      this.errors.onActionError(error.message);
      this.scheduleActionErrorExpiry();
    }
  }

  surfaceRunnerFailure() {
    const turn = this.snapshot && this.snapshot.turn;
    if (!turn || turn.state !== 'failed') {
      return;
    }
    if (this.lastFailedSince === turn.since_ms) {
      return;
    }
    const transcript = (this.snapshot.session && this.snapshot.session.transcript) || [];
    for (let i = transcript.length - 1; i >= 0; i -= 1) {
      const content = transcript[i] && transcript[i].content ? String(transcript[i].content) : '';
      if (/error:|failed:/i.test(content)) {
        this.lastFailedSince = turn.since_ms;
        this.errors.onActionError(content);
        this.scheduleActionErrorExpiry();
        return;
      }
    }
  }

  async refresh() {
    if (!this.client) {
      if (this.keepPolling && workspaceFolder() && !this.connecting) {
        await this.connect();
      } else {
        this.updateStatusBar();
      }
      return;
    }
    try {
      this.snapshot = await this.client.state();
      try {
        this.changes = await this.client.changes();
      } catch (changesError) {
        if (!this.changes) {
          this.changes = null;
        }
      }
      this.errors.onPollSuccess();
      await this.refreshGates();
      this.surfaceRunnerFailure();
      await this.refreshExtraSnapshots();
      if (shouldRefreshWorkItems(this.workTab)) {
        try {
          await this.refreshWorkItems();
        } catch (workError) {
          this.errors.onActionError(sanitizeWorkError(workError.message));
          this.scheduleActionErrorExpiry();
        }
      }
      const selected = this.selectedAgent();
      this.render();
      if (selected) {
        await this.maybeLoadModels(selected.id);
      }
    } catch (error) {
      this.status = 'Connecting';
      this.errors.onPollFailure(error.message);
      this.render();
    }
  }

  async focusSidebar() {
    await vscode.commands.executeCommand('dmuxai.chat.focus');
  }

  async jumpToConversation(item) {
    if (!item) {
      return;
    }
    if (!this.client) {
      await this.connect();
    }
    if (!this.client) {
      await this.focusSidebar();
      return;
    }
    await this.switchConversation({
      path: item.path,
      id: item.id,
      current: item.current,
      available: item.available,
    });
    await this.refresh();
    await this.focusSidebar();
  }

  async goToWaiting(options) {
    const plan = waitingJumpPlan(this.snapshot, this.extraSnapshots, options || { waitingJump: true });
    if (plan.kind === 'focus') {
      await this.focusSidebar();
      return;
    }
    if (plan.kind === 'jump') {
      await this.jumpToConversation(plan.item);
      return;
    }
    const items = plan.items || [];
    if (!items.length) {
      vscode.window.showInformationMessage('No DmuxAI conversations are available.');
      await this.focusSidebar();
      return;
    }
    const picked = await vscode.window.showQuickPick(items, {
      placeHolder: 'Go to a DmuxAI conversation',
      matchOnDescription: true,
    });
    if (!picked) {
      return;
    }
    await this.jumpToConversation(picked);
  }

  async sendSelection() {
    const editor = vscode.window.activeTextEditor;
    if (!editor || !editor.document) {
      vscode.window.showWarningMessage(NO_EDITOR_WARNING);
      return;
    }
    const document = editor.document;
    const folders = vscode.workspace.workspaceFolders || [];
    const workspaceRoots = [];
    folders.forEach(function (folder) {
      if (folder && folder.uri && folder.uri.fsPath) {
        workspaceRoots.push(folder.uri.fsPath);
        workspaceRoots.push(toLinuxWorkspace(folder.uri.fsPath));
      }
    });
    if (this.snapshot && this.snapshot.workspace) {
      workspaceRoots.push(this.snapshot.workspace);
    }
    const formatted = formatEditorSelections({
      scheme: document.uri && document.uri.scheme,
      untitled: Boolean(document.isUntitled),
      fsPath: document.uri && (document.uri.fsPath || document.fileName),
      workspaceRoots: workspaceRoots,
      selections: (editor.selections || []).map(function (selection) {
        return {
          start: { line: selection.start.line, character: selection.start.character },
          end: { line: selection.end.line, character: selection.end.character },
        };
      }),
    });
    if (!formatted.ok) {
      vscode.window.showWarningMessage(formatted.error);
      return;
    }
    await this.focusSidebar();
    this.ensureConnected();
    this.deliverHostMessage({ type: 'insertComposerText', text: formatted.text });
    this.deliverHostMessage({ type: 'focusComposer' });
  }

  findGroup(workspacePath) {
    const groups = worktreeGroups(this.snapshot);
    return groups.find((group) => group.path === workspacePath) || null;
  }

  async applySwitchResult(result, options) {
    const opts = options || {};
    if (result && result.in_process && result.id) {
      if (opts.conversationId) {
        await this.client.commandFor(result.id, { command: 'load_conversation', id: opts.conversationId });
      } else if (opts.newConversation) {
        await this.client.commandFor(result.id, { command: 'new_conversation' });
      }
      return;
    }
    await this.connect();
    if (!this.client) {
      return;
    }
    if (opts.conversationId) {
      await this.client.loadConversation(opts.conversationId);
    } else if (opts.newConversation) {
      await this.client.newConversation();
    }
  }

  async switchWorktree(message) {
    const group = this.findGroup(message.path) || {
      path: message.path,
      current: Boolean(message.current),
      available: message.available !== false,
    };
    const plan = worktreeSwitchPlan(group);
    if (!plan.ok) {
      throw new Error(plan.error);
    }
    if (plan.kind === 'noop') {
      return;
    }
    const result = await this.client.switchWorkspace(group.path);
    await this.applySwitchResult(result, {});
  }

  async switchConversation(message) {
    const group = this.findGroup(message.path) || {
      path: message.path,
      current: Boolean(message.current),
      available: message.available !== false,
    };
    const plan = conversationSwitchPlan(group, { id: message.id });
    if (!plan.ok) {
      throw new Error(plan.error);
    }
    if (plan.kind === 'load_conversation') {
      await this.client.loadConversation(message.id);
      return;
    }
    await this.client.prepareOpenConversation(group.path, message.id);
    const result = await this.client.switchWorkspace(group.path);
    await this.applySwitchResult(result, { conversationId: message.id });
  }

  async newInWorktree(message) {
    const group = this.findGroup(message.path) || {
      path: message.path,
      current: Boolean(message.current),
      available: message.available !== false,
    };
    const plan = newConversationPlan(group);
    if (!plan.ok) {
      throw new Error(plan.error);
    }
    if (plan.kind === 'new_conversation') {
      await this.client.newConversation();
      return;
    }
    const result = await this.client.switchWorkspace(group.path);
    await this.applySwitchResult(result, { newConversation: true });
  }

  startPoll() {
    this.stopPoll();
    this.timer = setInterval(() => this.refresh(), 1000);
  }

  stopPoll() {
    if (this.timer) {
      clearInterval(this.timer);
      this.timer = null;
    }
    if (this.errorTimer) {
      clearTimeout(this.errorTimer);
      this.errorTimer = null;
    }
  }

  async onMessage(message) {
    if (!message || !message.type) {
      return;
    }
    if (message.type === 'ready') {
      this.render();
      return;
    }
    if (message.type === 'selectWslDistro') {
      await this.selectWslDistro(message.distro);
      return;
    }
    if (message.type === 'installWslBinary') {
      await this.installWslBinary();
      return;
    }
    if (message.type === 'dismissError') {
      this.errors.dismiss();
      this.render();
      return;
    }
    if (message.type === 'composerError') {
      if (message.text) {
        this.errors.onActionError(message.text);
        this.scheduleActionErrorExpiry();
      }
      this.render();
      return;
    }
    if (message.type === 'openDashboard') {
      await vscode.commands.executeCommand('dmuxai.openDashboard');
      return;
    }
    if (message.type === 'runnersClose') {
      if (this.runners) {
        this.runners.close();
      }
      this.postRunners();
      return;
    }
    if (message.type === 'openFullView') {
      this.openPanel();
      return;
    }
    if (message.type === 'selectScope' || message.type === 'selectPhase') {
      this.scope = reduceScope(this.scope, message, this.snapshot);
      this.render();
      return;
    }
    if (message.type === 'openFile') {
      await this.openFile(message);
      return;
    }
    if (message.type === 'openDiff') {
      await this.openDiff(message);
      return;
    }
    if (message.type === 'copyText') {
      await vscode.env.clipboard.writeText(String(message.text || ''));
      return;
    }
    if (message.type === 'selectWorkTab') {
      this.workTab = message.tab === 'todos' ? 'todos' : 'chat';
      if (this.workTab === 'todos') {
        if (!this.client) {
          await this.connect();
        }
        try {
          await this.refreshWorkItems();
        } catch (error) {
          this.errors.onActionError(sanitizeWorkError(error.message));
          this.scheduleActionErrorExpiry();
        }
        this.render();
      }
      return;
    }
    if (message.type === 'refreshWorkItems') {
      if (!this.client) {
        await this.connect();
      }
      try {
        await this.refreshWorkItems();
      } catch (error) {
        this.errors.onActionError(sanitizeWorkError(error.message));
        this.scheduleActionErrorExpiry();
      }
      this.render();
      return;
    }
    if (!this.client) {
      await this.connect();
      if (!this.client) {
        return;
      }
    }
    this.errors.onUserAction();
    try {
      if (message.type === 'runnersOpen') {
        const runners = this.runnersController();
        this.runnersNotice = '';
        const pending = runners.open();
        this.postRunners();
        await pending;
        this.render();
        return;
      } else if (message.type === 'runnersRefresh') {
        const runners = this.runnersController();
        const pending = runners.refresh();
        this.postRunners();
        await pending;
        this.postRunners();
        return;
      } else if (message.type === 'runnersSetEnabled') {
        const runners = this.runnersController();
        const selected = this.snapshot && this.snapshot.session && this.snapshot.session.selected_agent;
        const pending = runners.setEnabled(message.runner, !!message.enabled);
        this.postRunners();
        const result = await pending;
        if (result.failed) {
          this.postRunners();
          return;
        }
        this.runnersNotice = disabledSelectedNotice(
          selected,
          message.runner,
          !!message.enabled,
          (result.session && result.session.session && result.session.session.agents) || []
        );
        await this.refresh();
        return;
      }
      if (message.type === 'send') {
        const text = String(message.text || '');
        const incoming = Array.isArray(message.attachments) ? message.attachments : [];
        if (!text.trim() && !incoming.length) {
          return;
        }
        const phase = this.snapshot && this.snapshot.graph && this.snapshot.graph.phase;
        const slash = gateUx.isSlashCommand
          ? gateUx.isSlashCommand(text)
          : (/^\s*\//.test(text) && !/^\s*\/\//.test(text));
        if (!slash && (phase === 'awaiting_interview' || phase === 'interviewing')) {
          await this.refreshGates();
          if (!this.interview || !this.interview.interview_id) {
            throw new Error('No interview is waiting.');
          }
          await this.client.interviewAction(this.interview.interview_id, 'answer', { text: text });
          this.post({ type: 'clearInput' });
        } else {
          const session = this.snapshot && this.snapshot.session;
          let names = [];
          if (incoming.length) {
            const runtime = currentRuntime();
            const folder = workspaceFolder();
            const distro = this.wslDistro || (resolveConfiguredWslDistro().distro || '');
            if (runtime.ok && runtime.runtime === 'wsl' && !distro) {
              throw new Error('WSL distro is not resolved. Install WSL with `wsl --install`.');
            }
            const delivered = await deliverAttachments({
              items: incoming,
              runtime: runtime.ok ? runtime.runtime : 'linux',
              workspaceRoot: folder,
              linuxWorkspace: toLinuxWorkspace(folder),
              distro: distro,
            });
            if (!delivered.ok) {
              throw new Error(delivered.error);
            }
            names = delivered.names;
          }
          await this.client.prompt(text, session && session.selected_agent, names);
          this.post({ type: 'clearInput' });
        }
      } else if (message.type === 'selectAgent') {
        await this.client.selectAgent(message.agent);
        this.modelLoads.reset();
        if (message.agent) {
          await this.maybeLoadModels(message.agent);
        }
      } else if (message.type === 'selectModel') {
        await this.client.selectModel(message.agent, message.model);
      } else if (message.type === 'toggleWorkflow') {
        const session = this.snapshot && this.snapshot.session;
        await this.client.setWorkflowEnabled(
          session && session.conversation_id,
          !!message.enabled
        );
      } else if (message.type === 'cancel') {
        await this.client.cancel();
      } else if (message.type === 'newConversation') {
        this.scope = reduceScope(this.scope, message, this.snapshot);
        await this.client.newConversation();
      } else if (message.type === 'switchWorktree') {
        this.scope = reduceScope(this.scope, message, this.snapshot);
        await this.switchWorktree(message);
      } else if (message.type === 'switchConversation') {
        this.scope = reduceScope(this.scope, message, this.snapshot);
        await this.switchConversation(message);
      } else if (message.type === 'newInWorktree') {
        this.scope = reduceScope(this.scope, message, this.snapshot);
        await this.newInWorktree(message);
      } else if (message.type === 'planDecision') {
        const gate = planGate(this.snapshot);
        if (!gate) {
          throw new Error('No plan is waiting for approval.');
        }
        await this.client.planDecision(gate.planId, gate.revision, message.decision, message.feedback);
      } else if (message.type === 'specReviewDecision') {
        await this.refreshGates();
        const gate = this.specReview;
        if (!gate || !gate.review_id) {
          throw new Error('No spec review is waiting.');
        }
        const verdict = message.decision === 'edit' ? 'request_changes' : message.decision;
        await this.client.decideSpecReview(gate.review_id, verdict, message.feedback, gate.spec_digest);
      } else if (message.type === 'interviewAnswer') {
        await this.refreshGates();
        if (!this.interview || !this.interview.interview_id) {
          throw new Error('No interview is waiting.');
        }
        await this.client.interviewAction(this.interview.interview_id, 'answer', {
          text: message.text,
          accept_recommended: Boolean(message.acceptRecommended),
        });
        this.post({ type: 'clearInput' });
      } else if (message.type === 'interviewConfirm') {
        await this.refreshGates();
        if (!this.interview || !this.interview.interview_id) {
          throw new Error('No interview is waiting.');
        }
        const revision = String(message.revision || '').trim();
        await this.client.interviewAction(
          this.interview.interview_id,
          'confirm',
          revision ? { revision: revision } : {}
        );
        this.post({ type: 'clearInput' });
      } else if (message.type === 'interviewCancel') {
        await this.refreshGates();
        if (!this.interview || !this.interview.interview_id) {
          throw new Error('No interview is waiting.');
        }
        await this.client.interviewAction(this.interview.interview_id, 'cancel', {});
      } else if (message.type === 'runWorkItem') {
        await this.runWorkItem(message);
        this.workTab = 'chat';
        this.post({ type: 'selectWorkTab', tab: 'chat' });
      } else if (message.type === 'openBoardSession') {
        await this.openBoardSession(message);
        this.workTab = 'chat';
        this.post({ type: 'selectWorkTab', tab: 'chat' });
      }
      await this.refresh();
    } catch (error) {
      this.errors.onActionError(sanitizeWorkError(error.message));
      this.scheduleActionErrorExpiry();
      this.render();
    }
  }

  async refreshWorkItems() {
    if (!this.client) {
      return;
    }
    const workspace = (this.snapshot && this.snapshot.workspace) || workspaceFolder() || '';
    let todos = [];
    try {
      const listed = await this.client.listTodos();
      todos = Array.isArray(listed) ? listed : todosFromSnapshot(this.snapshot);
    } catch (error) {
      todos = todosFromSnapshot(this.snapshot);
      if (!todos.length) {
        throw error;
      }
    }
    const board = await this.client.listBoard(workspace);
    const pending = await this.client.listBoardPending(workspace);
    const merged = mergeWorkItems(todos, board, pending);
    this.workItems = {
      items: merged.items,
      launchAllowed: merged.launchAllowed,
    };
  }

  async runWorkItem(message) {
    const id = message && message.id ? String(message.id) : '';
    if (!id) {
      throw new Error('Work item id is missing.');
    }
    if (message.kind === 'board') {
      if (this.workItems && this.workItems.launchAllowed === false) {
        throw new Error('view-only dashboard cannot start board runs');
      }
      await this.client.runBoard(id, boardRunBody({ planHash: message.planHash }));
    } else {
      await this.client.runTodo(id, todoRunBody(message));
    }
    await this.refreshWorkItems();
  }

  async openBoardSession(message) {
    const id = message && message.id ? String(message.id) : '';
    if (!id) {
      throw new Error('Board item id is missing.');
    }
    const sessionView = await this.client.boardSession(id);
    const current = (this.snapshot && this.snapshot.workspace) || '';
    const plan = planBoardSessionOpen(sessionView, current);
    if (!plan.ok) {
      throw new Error(plan.error || 'No linked session.');
    }
    if (plan.switchWorkspace) {
      await this.switchConversation({
        path: plan.path,
        id: plan.conversationId,
        current: false,
        available: true,
      });
      return;
    }
    await this.switchConversation({
      path: plan.path || current,
      id: plan.conversationId,
      current: true,
      available: true,
    });
  }

  async selectWslDistro(distro) {
    const persisted = persistWslDistroSelection(distro, this.wslDistros);
    if (!persisted.ok) {
      this.errors.onActionError(persisted.error);
      this.render();
      return;
    }
    await config().update('wslDistro', persisted.value, vscode.ConfigurationTarget.Global);
    this.binaryResolvers.clear();
    binaryResolvers.clear();
    this.client = null;
    await this.connect();
  }

  async installWslBinary() {
    if (this.installingWsl) {
      return;
    }
    const runtime = currentRuntime();
    if (!runtime.ok || runtime.runtime !== 'wsl') {
      return;
    }
    const distro = this.wslDistro || (resolveConfiguredWslDistro().distro || '');
    if (!distro) {
      this.error = 'WSL distro is not resolved. Install WSL with `wsl --install`.';
      this.render();
      return;
    }
    if (!shouldShowWslInstallButton(config().get('binary') || 'dmuxai')) {
      return;
    }
    this.installingWsl = true;
    this.status = 'Installing';
    this.wslOnboarding = wslOnboardingModel({
      runtime: 'wsl',
      distro: distro,
      distros: this.wslDistros,
      missingBinary: true,
      installing: true,
      message: this.errors.display(),
    });
    this.render();
    try {
      await resolveBinaryWslAsync({
        runtime: 'wsl',
        binary: config().get('binary') || 'dmuxai',
        distro: distro,
        autoInstall: true,
      });
      this.binaryResolvers.clear();
      binaryResolvers.clear();
      this.installingWsl = false;
      this.client = null;
      await this.connect();
    } catch (error) {
      const message = error && error.message ? error.message : String(error);
      this.installingWsl = false;
      this.status = 'Error';
      this.error = message;
      this.wslOnboarding = wslOnboardingModel({
        runtime: 'wsl',
        error: message,
        distro: distro,
        distros: this.wslDistros,
        missingBinary: shouldShowWslInstallButton(config().get('binary') || 'dmuxai'),
        message: message,
      });
      this.render();
    }
  }

  virtualDiffUri(label, relative, token) {
    return vscode.Uri.parse(
      'dmuxai-diff:' + encodeURIComponent(label) + '/' + encodeURIComponent(relative) + '?t=' + encodeURIComponent(token)
    );
  }

  async openDiff(message) {
    this.errors.onUserAction();
    try {
      const root = pickOpenRoot(this.snapshot, workspaceFolder(), fs);
      const planned = await planWorkingTreeDiff({
        root: root,
        requestPath: message && message.path,
        status: message && message.status,
        binary: Boolean(message && message.binary),
        fs: fs,
        path: path,
        gitShow: gitShowHead,
      });
      if (!planned.ok) {
        throw new Error(planned.notice);
      }
      const token = String(Date.now());
      const relative = planned.relative || (message && message.path) || 'file';
      const leftUri = this.virtualDiffUri(planned.left.label || 'HEAD', relative, token);
      this.diffTexts.set(leftUri.toString(), planned.left.content || '');
      let rightUri;
      if (planned.right.virtual) {
        rightUri = this.virtualDiffUri(planned.right.label || 'empty', relative, token);
        this.diffTexts.set(rightUri.toString(), planned.right.content || '');
      } else {
        rightUri = vscode.Uri.file(planned.right.fsPath);
      }
      await vscode.commands.executeCommand('vscode.diff', leftUri, rightUri, planned.title);
      this.render();
    } catch (error) {
      this.errors.onActionError(error.message);
      this.scheduleActionErrorExpiry();
      this.render();
    }
  }

  async openFile(message) {
    this.errors.onUserAction();
    try {
      const root = pickOpenRoot(this.snapshot, workspaceFolder(), fs);
      const resolved = resolveOpenFile({
        root: root,
        requestPath: message && message.path,
        line: message && message.line,
        column: message && message.column,
        fs: fs,
        path: path,
      });
      if (!resolved.ok) {
        throw new Error(resolved.error);
      }
      const uri = vscode.Uri.file(resolved.fsPath);
      const document = await vscode.workspace.openTextDocument(uri);
      const editor = await vscode.window.showTextDocument(document);
      if (resolved.line) {
        const line = resolved.line - 1;
        const column = resolved.column ? resolved.column - 1 : 0;
        const position = new vscode.Position(line, column);
        editor.selection = new vscode.Selection(position, position);
        editor.revealRange(new vscode.Range(position, position));
      }
      this.render();
    } catch (error) {
      this.errors.onActionError(error.message);
      this.scheduleActionErrorExpiry();
      this.render();
    }
  }
}

async function registerMcpForWorkspace(show) {
  const folder = workspaceFolder();
  if (!folder) {
    if (show) {
      vscode.window.showErrorMessage('Open a folder before registering DmuxAI MCP.');
    }
    return;
  }
  const runtime = currentRuntime();
  if (!runtime.ok) {
    if (show) {
      vscode.window.showErrorMessage(runtime.error);
    }
    return;
  }
  let distro = '';
  if (runtime.runtime === 'wsl') {
    const resolved = resolveConfiguredWslDistro();
    if (!resolved.ok) {
      if (show) {
        vscode.window.showErrorMessage(resolved.error);
      }
      return;
    }
    distro = resolved.distro;
  }
  let binary;
  try {
    binary = await resolveBinaryForConfig(runtime, distro);
  } catch (error) {
    const message = error && error.message ? error.message : String(error);
    if (show) {
      vscode.window.showErrorMessage(message);
    }
    return;
  }
  const built = cursorMcpServer({
    runtime: runtime.runtime,
    workspacePath: folder,
    binary,
    distro,
  });
  if (!built.ok) {
    if (show) {
      vscode.window.showErrorMessage(built.error);
    }
    return;
  }
  const result = registerCursorMcp(folder, built.server);
  if (!result.ok) {
    vscode.window.showErrorMessage(result.error);
    return;
  }
  if (show) {
    vscode.window.showInformationMessage('Cursor MCP config updated: ' + result.path);
  }
}

function activate(context) {
  const provider = new ChatViewProvider(context);
  context.subscriptions.push(
    vscode.window.registerWebviewViewProvider('dmuxai.chat', {
      resolveWebviewView: (webviewView) => provider.resolveChatView(webviewView),
    }),
    vscode.commands.registerCommand('dmuxai.openChat', () => {
      return vscode.commands.executeCommand('dmuxai.chat.focus');
    }),
    vscode.commands.registerCommand('dmuxai.openPanel', () => provider.openPanel()),
    vscode.commands.registerCommand('dmuxai.openFullView', () => provider.openPanel()),
    vscode.commands.registerCommand('dmuxai.registerCursorMcp', () => registerMcpForWorkspace(true)),
    vscode.commands.registerCommand('dmuxai.openDashboard', async () => {
      try {
        await openDashboardExternal({
          url: provider.client && provider.client.baseUrl,
          parseUri: (value) => vscode.Uri.parse(value),
          asExternalUri: (uri) => vscode.env.asExternalUri(uri),
          openExternal: (uri) => vscode.env.openExternal(uri),
          showError: (message) => vscode.window.showErrorMessage(message),
        });
      } catch (error) {
        const message = error && error.message ? error.message : String(error);
        vscode.window.showErrorMessage(message);
      }
    }),
    vscode.commands.registerCommand('dmuxai.openSettings', () => {
      const model = settingsModel(process.platform, config().get('runtime') || 'auto');
      vscode.window.showInformationMessage(
        'DmuxAI runtime: ' + model.runtime + '. Native Windows is unsupported. Use the DmuxAI settings to change auto-start and MCP registration.'
      );
      vscode.commands.executeCommand('workbench.action.openSettings', 'dmuxai');
    }),
    vscode.commands.registerCommand('dmuxai.refresh', () => provider.connect()),
    vscode.commands.registerCommand('dmuxai.goToWaiting', () => provider.goToWaiting({ waitingJump: true })),
    vscode.commands.registerCommand('dmuxai.sendSelection', () => provider.sendSelection()),
    vscode.commands.registerCommand('dmuxai.statusBarClick', () => {
      const waiting = provider.snapshot
        ? headerBadges(provider.snapshot, provider.extraSnapshots).awaitingApproval
        : 0;
      if (waiting >= 1) {
        return provider.goToWaiting({ waitingJump: true, fromStatusBar: true });
      }
      return provider.focusSidebar();
    })
  );
  const statusBar = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 100);
  statusBar.command = 'dmuxai.statusBarClick';
  statusBar.text = '$(comment-discussion)';
  statusBar.tooltip = 'DmuxAI';
  context.subscriptions.push(statusBar);
  provider.attachStatusBar(statusBar);
  context.subscriptions.push(vscode.workspace.onDidChangeConfiguration((event) => {
    if (event && typeof event.affectsConfiguration === 'function' && event.affectsConfiguration('dmuxai')) {
      provider.updateStatusBar();
    }
  }));
  context.subscriptions.push({
    dispose: function () {
      provider.keepPolling = false;
      provider.stopPoll();
    },
  });
  provider.startBackground();
  if (config().get('autoRegisterMcp') !== false) {
    registerMcpForWorkspace(false);
  }
}

function deactivate() {}

module.exports = { activate, deactivate };
