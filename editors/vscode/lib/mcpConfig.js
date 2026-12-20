'use strict';

const fs = require('fs');
const path = require('path');
const { runtimeCommand, toLinuxWorkspace } = require('./runtime');

// INT-5006 / BR-5010: Cursor chat starts the shipped `dmuxai mcp` server.
// The config never adds an approval tool.

function cursorMcpServer(options) {
  const built = runtimeCommand({
    runtime: options.runtime,
    workspacePath: options.workspacePath,
    binary: options.binary,
    distro: options.distro,
    args: ['mcp'],
  });
  if (!built.ok) {
    return built;
  }
  const server = {
    command: built.spec.command,
    args: built.spec.args,
  };
  if (built.spec.cwd) {
    server.cwd = built.spec.cwd;
  }
  return { ok: true, server, linuxWorkspace: toLinuxWorkspace(options.workspacePath) };
}

function cursorMcpPath(workspaceRoot) {
  return path.join(workspaceRoot, '.cursor', 'mcp.json');
}

function registerCursorMcp(workspaceRoot, server) {
  const file = cursorMcpPath(workspaceRoot);
  let doc = { mcpServers: {} };
  if (fs.existsSync(file)) {
    const raw = fs.readFileSync(file, 'utf8');
    try {
      doc = JSON.parse(raw);
    } catch (error) {
      return {
        ok: false,
        unchanged: true,
        error: 'Existing .cursor/mcp.json is not valid JSON: ' + error.message,
        path: file,
      };
    }
    if (!doc || typeof doc !== 'object' || Array.isArray(doc)) {
      return {
        ok: false,
        unchanged: true,
        error: 'Existing .cursor/mcp.json must be a JSON object.',
        path: file,
      };
    }
  }
  if (!doc.mcpServers || typeof doc.mcpServers !== 'object' || Array.isArray(doc.mcpServers)) {
    doc.mcpServers = {};
  }
  doc.mcpServers.dmuxai = server;
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, JSON.stringify(doc, null, 2) + '\n');
  return { ok: true, path: file, config: doc };
}

function configAddsApproveTool(config) {
  const text = JSON.stringify(config || {});
  return /board_decide|approve_plan|plan_decision/.test(text);
}

module.exports = {
  cursorMcpServer,
  cursorMcpPath,
  registerCursorMcp,
  configAddsApproveTool,
};
