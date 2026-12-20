'use strict';

const { loadDiscovery } = require('./discovery');
const { createSessionClient, missingToken } = require('./session');
const { refuseWorkspace } = require('./runtime');

// FR-5001 / FR-5002: reuse a live --web dashboard, otherwise start one.

async function pingWeb(client) {
  try {
    const ping = await client.ping();
    return ping && ping.mode === 'web' ? ping : null;
  } catch (error) {
    return null;
  }
}

async function attachSession(options) {
  const workspacePath = options.workspacePath;
  const refused = refuseWorkspace(options.runtime, workspacePath);
  if (!workspacePath) {
    return { ok: false, state: 'error', error: 'Open a folder before starting DmuxAI.' };
  }
  if (refused) {
    return { ok: false, state: 'error', error: refused };
  }

  const found = loadDiscovery({
    workspaceRoot: options.discoveryRoot || workspacePath,
    linuxWorkspace: options.linuxWorkspace || workspacePath,
    readFile: options.readFile,
    userDiscoveryPath: options.userDiscoveryPath,
    env: options.env,
    home: options.home,
    posix: options.posix,
  });

  if (found) {
    if (missingToken(found.discovery)) {
      return { ok: false, state: 'error', error: 'Dashboard token is required.' };
    }
    const client = createSessionClient({
      discovery: found.discovery,
      platform: options.platform,
      fetchImpl: options.fetchImpl,
    });
    const ping = await pingWeb(client);
    if (ping) {
      return {
        ok: true,
        state: 'ready',
        started: false,
        discovery: found.discovery,
        client,
        ping,
      };
    }
  }

  if (options.autoStart === false) {
    return { ok: false, state: 'error', error: 'No live DmuxAI dashboard is reachable.' };
  }
  if (typeof options.startDashboard !== 'function') {
    return { ok: false, state: 'error', error: 'Dashboard start is unavailable.' };
  }

  let started;
  try {
    started = await options.startDashboard();
  } catch (error) {
    return { ok: false, state: 'error', error: String(error && error.message ? error.message : error) };
  }
  if (started && started.ok === false) {
    return { ok: false, state: 'error', error: started.error || 'Failed to start dmuxai --web.' };
  }

  const after = loadDiscovery({
    workspaceRoot: options.discoveryRoot || workspacePath,
    linuxWorkspace: options.linuxWorkspace || workspacePath,
    readFile: options.readFile,
    userDiscoveryPath: options.userDiscoveryPath,
    env: options.env,
    home: options.home,
    posix: options.posix,
  });
  if (!after) {
    return { ok: false, state: 'error', error: 'Dashboard started but discovery file is missing.' };
  }
  if (missingToken(after.discovery)) {
    return { ok: false, state: 'error', error: 'Dashboard token is required.' };
  }
  const client = createSessionClient({
    discovery: after.discovery,
    platform: options.platform,
    fetchImpl: options.fetchImpl,
  });
  const ping = await pingWeb(client);
  if (!ping) {
    return { ok: false, state: 'error', error: 'Dashboard started but /api/ping did not become ready.' };
  }
  return {
    ok: true,
    state: 'ready',
    started: true,
    discovery: after.discovery,
    client,
    ping,
  };
}

module.exports = {
  attachSession,
  pingWeb,
};
