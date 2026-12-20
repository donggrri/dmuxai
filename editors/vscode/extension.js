'use strict';

const vscode = require('vscode');
const { spawn } = require('child_process');
const fs = require('fs');
const path = require('path');
const { resolveRuntime, runtimeCommand, toLinuxWorkspace, settingsModel } = require('./lib/runtime');
const { attachSession } = require('./lib/attach');
const { transcriptLines, planGate } = require('./lib/session');
const { cursorMcpServer, registerCursorMcp } = require('./lib/mcpConfig');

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

function wslExec(distro, args) {
  const { execFileSync } = require('child_process');
  return execFileSync('wsl.exe', ['-d', distro || 'Ubuntu', '--'].concat(args), {
    encoding: 'utf8',
  });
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

function startDashboard(runtime, workspacePath) {
  const built = runtimeCommand({
    runtime: runtime.runtime,
    workspacePath,
    binary: config().get('binary') || 'dmuxai',
    distro: config().get('wslDistro') || 'Ubuntu',
    args: ['--web'],
  });
  if (!built.ok) {
    return Promise.resolve(built);
  }
  return new Promise(function (resolve) {
    const child = spawn(built.spec.command, built.spec.args, {
      cwd: built.spec.cwd,
      detached: true,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    let output = '';
    child.stdout.on('data', function (chunk) { output += chunk.toString('utf8'); });
    child.stderr.on('data', function (chunk) { output += chunk.toString('utf8'); });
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
        readMaybeWsl(runtime.runtime, config().get('wslDistro'), discovery);
        clearInterval(timer);
        resolve({ ok: true });
      } catch (error) {
        if (Date.now() - started > 20000) {
          clearInterval(timer);
          resolve({ ok: false, error: output || 'Timed out waiting for dmuxai --web.' });
        }
      }
    }, 400);
  });
}

class ChatViewProvider {
  constructor(context) {
    this.context = context;
    this.view = null;
    this.client = null;
    this.timer = null;
    this.snapshot = null;
    this.error = '';
    this.status = 'Idle';
  }

  resolveWebviewView(webviewView) {
    this.view = webviewView;
    const webview = webviewView.webview;
    webview.options = {
      enableScripts: true,
      localResourceRoots: [vscode.Uri.joinPath(this.context.extensionUri, 'media')],
    };
    webview.html = this.html(webview);
    webview.onDidReceiveMessage((message) => this.onMessage(message));
    webviewView.onDidDispose(() => this.stopPoll());
    this.connect();
  }

  html(webview) {
    const styleUri = webview.asWebviewUri(vscode.Uri.joinPath(this.context.extensionUri, 'media', 'sidebar.css'));
    const scriptUri = webview.asWebviewUri(vscode.Uri.joinPath(this.context.extensionUri, 'media', 'sidebar.js'));
    const raw = fs.readFileSync(path.join(this.context.extensionPath, 'media', 'sidebar.html'), 'utf8');
    return raw
      .replace('{{cspSource}}', webview.cspSource)
      .replace('{{styleUri}}', styleUri.toString())
      .replace('{{scriptUri}}', scriptUri.toString());
  }

  post(message) {
    if (this.view) {
      this.view.webview.postMessage(message);
    }
  }

  viewModel() {
    const session = this.snapshot && this.snapshot.session;
    return {
      status: this.status,
      error: this.error,
      transcript: transcriptLines(this.snapshot),
      agents: (session && session.agents) || [],
      selectedAgent: session && session.selected_agent,
      plan: planGate(this.snapshot),
    };
  }

  render() {
    this.post({ type: 'view', view: this.viewModel() });
  }

  async connect() {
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
    this.error = '';
    this.render();
    const distro = config().get('wslDistro') || 'Ubuntu';
    const linuxWorkspace = toLinuxWorkspace(folder);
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
      startDashboard: () => startDashboard(runtime, folder),
    });
    if (!result.ok) {
      this.status = 'Error';
      this.error = result.error;
      this.client = null;
      this.render();
      return;
    }
    this.client = result.client;
    this.status = result.started ? 'Started dashboard' : 'Attached';
    await this.refresh();
    this.startPoll();
  }

  async refresh() {
    if (!this.client) {
      return;
    }
    try {
      this.snapshot = await this.client.state();
      this.error = '';
      this.render();
    } catch (error) {
      this.status = 'Connecting';
      this.error = error.message;
      this.render();
    }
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
  }

  async onMessage(message) {
    if (!message || !message.type) {
      return;
    }
    if (message.type === 'ready') {
      this.render();
      return;
    }
    if (!this.client) {
      await this.connect();
      if (!this.client) {
        return;
      }
    }
    try {
      if (message.type === 'send') {
        const text = String(message.text || '');
        if (!text.trim()) {
          return;
        }
        const session = this.snapshot && this.snapshot.session;
        await this.client.prompt(text, session && session.selected_agent);
        this.post({ type: 'clearInput' });
      } else if (message.type === 'selectAgent') {
        await this.client.selectAgent(message.agent);
      } else if (message.type === 'selectModel') {
        await this.client.selectModel(message.agent, message.model);
      } else if (message.type === 'cancel') {
        await this.client.cancel();
      } else if (message.type === 'newConversation') {
        await this.client.newConversation();
      } else if (message.type === 'planDecision') {
        const gate = planGate(this.snapshot);
        if (!gate) {
          throw new Error('No plan is waiting for approval.');
        }
        await this.client.planDecision(gate.planId, gate.revision, message.decision, message.feedback);
      }
      await this.refresh();
    } catch (error) {
      this.error = error.message;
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
  const built = cursorMcpServer({
    runtime: runtime.runtime,
    workspacePath: folder,
    binary: config().get('binary') || 'dmuxai',
    distro: config().get('wslDistro') || 'Ubuntu',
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
    vscode.window.registerWebviewViewProvider('dmuxai.chat', provider),
    vscode.commands.registerCommand('dmuxai.registerCursorMcp', () => registerMcpForWorkspace(true)),
    vscode.commands.registerCommand('dmuxai.openDashboard', async () => {
      if (provider.client && provider.client.baseUrl) {
        await vscode.env.openExternal(vscode.Uri.parse(provider.client.baseUrl));
        return;
      }
      vscode.window.showErrorMessage('No live DmuxAI dashboard is attached.');
    }),
    vscode.commands.registerCommand('dmuxai.openSettings', () => {
      const model = settingsModel(process.platform, config().get('runtime') || 'auto');
      vscode.window.showInformationMessage(
        'DmuxAI runtime: ' + model.runtime + '. Native Windows is unsupported. Use the DmuxAI settings to change auto-start and MCP registration.'
      );
      vscode.commands.executeCommand('workbench.action.openSettings', 'dmuxai');
    }),
    vscode.commands.registerCommand('dmuxai.refresh', () => provider.connect())
  );
  if (config().get('autoRegisterMcp') !== false) {
    registerMcpForWorkspace(false);
  }
}

function deactivate() {}

module.exports = { activate, deactivate };
