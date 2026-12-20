'use strict';

const { spawn } = require('child_process');

// INT-5007: newline-delimited JSON-RPC, the same stdio Cursor uses.

function handshake(command, args, options) {
  const opts = options || {};
  return new Promise(function (resolve, reject) {
    const child = spawn(command, args, {
      cwd: opts.cwd,
      env: opts.env || process.env,
      stdio: ['pipe', 'pipe', 'pipe'],
    });
    let stdout = '';
    let stderr = '';
    const pending = new Map();
    let nextId = 1;
    const timer = setTimeout(function () {
      child.kill();
      reject(new Error('MCP handshake timed out. stderr: ' + stderr));
    }, opts.timeoutMs || 20000);

    function send(message) {
      child.stdin.write(JSON.stringify(message) + '\n');
    }

    function request(method, params) {
      const id = nextId++;
      return new Promise(function (res, rej) {
        pending.set(id, { res, rej });
        send({ jsonrpc: '2.0', id, method, params: params || {} });
      });
    }

    child.stdout.on('data', function (chunk) {
      stdout += chunk.toString('utf8');
      let index;
      while ((index = stdout.indexOf('\n')) >= 0) {
        const line = stdout.slice(0, index).trim();
        stdout = stdout.slice(index + 1);
        if (!line) {
          continue;
        }
        let message;
        try {
          message = JSON.parse(line);
        } catch (error) {
          continue;
        }
        if (message.id !== undefined && pending.has(message.id)) {
          const waiter = pending.get(message.id);
          pending.delete(message.id);
          waiter.res(message);
        }
      }
    });
    child.stderr.on('data', function (chunk) {
      stderr += chunk.toString('utf8');
    });
    child.on('error', function (error) {
      clearTimeout(timer);
      reject(error);
    });
    child.on('exit', function (code) {
      if (pending.size) {
        clearTimeout(timer);
        reject(new Error('MCP server exited ' + code + '. stderr: ' + stderr));
      }
    });

    request('initialize', {
      protocolVersion: '2025-03-26',
      capabilities: {},
      clientInfo: { name: 'dmuxai-cursor-test', version: '0.1.0' },
    })
      .then(function (init) {
        send({ jsonrpc: '2.0', method: 'notifications/initialized' });
        return request('tools/list').then(function (list) {
          return { init, list };
        });
      })
      .then(function (parts) {
        return request('tools/call', { name: 'status', arguments: {} }).then(function (status) {
          return request('tools/call', { name: 'nope', arguments: {} }).then(function (unknown) {
            clearTimeout(timer);
            child.stdin.end();
            child.kill();
            resolve({
              init: parts.init,
              list: parts.list,
              status,
              unknown,
              stderr,
            });
          });
        });
      })
      .catch(function (error) {
        clearTimeout(timer);
        child.kill();
        reject(error);
      });
  });
}

module.exports = { handshake };
