'use strict';

const readline = require('readline');

const tools = [
  { name: 'status' },
  { name: 'run' },
  { name: 'todo_list' },
  { name: 'events_since' },
];

const rl = readline.createInterface({ input: process.stdin });
rl.on('line', (line) => {
  if (!line.trim()) {
    return;
  }
  const message = JSON.parse(line);
  if (message.id === undefined) {
    return;
  }
  let result;
  if (message.method === 'initialize') {
    result = {
      protocolVersion: '2025-03-26',
      capabilities: { tools: { listChanged: false } },
      serverInfo: { name: 'dmuxai', version: '0.0.0' },
    };
  } else if (message.method === 'tools/list') {
    result = { tools };
  } else if (message.method === 'tools/call' && message.params && message.params.name === 'status') {
    result = {
      content: [{ type: 'text', text: '{"ok":true}' }],
      structuredContent: { ok: true },
    };
  } else if (message.method === 'tools/call') {
    process.stdout.write(JSON.stringify({
      jsonrpc: '2.0',
      id: message.id,
      error: { code: -32602, message: 'unknown tool' },
    }) + '\n');
    return;
  } else {
    result = {};
  }
  process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: message.id, result }) + '\n');
});
