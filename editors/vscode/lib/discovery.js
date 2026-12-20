'use strict';

const fs = require('fs');
const path = require('path');
const os = require('os');

function joinPath(posix, parts) {
  return posix ? path.posix.join.apply(path.posix, parts) : path.join.apply(path, parts);
}

function workspaceDiscoveryPath(workspaceRoot, posix) {
  return joinPath(posix, [workspaceRoot, '.dmuxai', 'web.json']);
}

function userDiscoveryPath(env, home, posix) {
  const source = env || process.env;
  if (source.DMUXAI_STATE_DIR) {
    return joinPath(posix, [source.DMUXAI_STATE_DIR, 'web.json']);
  }
  if (source.XDG_STATE_HOME) {
    return joinPath(posix, [source.XDG_STATE_HOME, 'dmuxai', 'web.json']);
  }
  return joinPath(posix, [home || os.homedir(), '.local', 'state', 'dmuxai', 'web.json']);
}

function readJsonFile(file, readFile) {
  const reader = readFile || function (target) {
    return fs.readFileSync(target, 'utf8');
  };
  try {
    return JSON.parse(reader(file));
  } catch (error) {
    return null;
  }
}

function normalizePath(value) {
  return String(value || '').replace(/\\/g, '/').replace(/\/$/, '');
}

function userDiscoveryHosts(discovery, workspacePath) {
  if (!discovery) {
    return false;
  }
  const wanted = normalizePath(workspacePath);
  const workspaces = discovery.workspaces || [];
  if (!workspaces.length) {
    return discovery.mode === 'web';
  }
  return workspaces.some(function (entry) {
    return normalizePath(entry.path) === wanted;
  });
}

function loadDiscovery(options) {
  const workspaceFile = workspaceDiscoveryPath(options.workspaceRoot, options.posix);
  const workspace = readJsonFile(workspaceFile, options.readFile);
  if (workspace && workspace.base_url) {
    return { source: 'workspace', discovery: workspace, path: workspaceFile };
  }
  const userFile = options.userDiscoveryPath || userDiscoveryPath(options.env, options.home, options.posix);
  const user = readJsonFile(userFile, options.readFile);
  if (user && user.base_url && userDiscoveryHosts(user, options.linuxWorkspace || options.workspaceRoot)) {
    return { source: 'user', discovery: user, path: userFile };
  }
  return null;
}

module.exports = {
  workspaceDiscoveryPath,
  userDiscoveryPath,
  readJsonFile,
  userDiscoveryHosts,
  loadDiscovery,
};
