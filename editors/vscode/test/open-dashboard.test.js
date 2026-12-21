'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');

const root = path.join(__dirname, '..');
const {
  NO_DASHBOARD,
  openDashboardExternal,
} = require('../lib/openDashboard');

function fakeUri(value) {
  return {
    value: String(value),
    toString() {
      return this.value;
    },
  };
}

describe('dashboard external uri', () => {
  it('tc_5100_open_dashboard_uses_as_external_uri', async () => {
    // TC-5100 / UX-5100 / NFR-5103
    const calls = [];
    const result = await openDashboardExternal({
      url: 'http://127.0.0.1:8787',
      parseUri: (value) => {
        calls.push(['parse', value]);
        return fakeUri(value);
      },
      asExternalUri: async (uri) => {
        calls.push(['asExternalUri', uri.toString()]);
        return fakeUri('http://localhost:54321');
      },
      openExternal: async (uri) => {
        calls.push(['openExternal', uri.toString()]);
        return true;
      },
      showError: (message) => {
        calls.push(['showError', message]);
      },
    });

    assert.equal(result.ok, true);
    assert.equal(result.uri, 'http://localhost:54321');
    assert.deepEqual(calls.map((item) => item[0]), ['parse', 'asExternalUri', 'openExternal']);
    assert.equal(calls[1][1], 'http://127.0.0.1:8787');
    assert.equal(calls[2][1], 'http://localhost:54321');
  });

  it('tc_5101_open_dashboard_as_external_uri_fallback', async () => {
    // TC-5101 / UX-5101
    const fallbackCalls = [];
    const fallback = await openDashboardExternal({
      url: 'http://127.0.0.1:8787',
      parseUri: (value) => fakeUri(value),
      asExternalUri: async () => {
        throw new Error('port forward unavailable');
      },
      openExternal: async (uri) => {
        fallbackCalls.push(uri.toString());
        return true;
      },
      showError: (message) => {
        fallbackCalls.push('error:' + message);
      },
    });
    assert.equal(fallback.ok, true);
    assert.deepEqual(fallbackCalls, ['http://127.0.0.1:8787']);

    const errors = [];
    const failed = await openDashboardExternal({
      url: 'http://127.0.0.1:8787',
      parseUri: (value) => fakeUri(value),
      asExternalUri: async () => {
        throw new Error('port forward unavailable');
      },
      openExternal: async () => {
        throw new Error('browser blocked');
      },
      showError: (message) => {
        errors.push(message);
      },
    });
    assert.equal(failed.ok, false);
    assert.equal(errors.length, 1);
    assert.match(errors[0], /Could not open the DmuxAI dashboard at http:\/\/127\.0\.0\.1:8787/);
    assert.match(errors[0], /browser blocked/);

    await assert.doesNotReject(() => openDashboardExternal({
      url: 'http://127.0.0.1:8787',
      parseUri: (value) => fakeUri(value),
      asExternalUri: async () => {
        throw new Error('port forward unavailable');
      },
      openExternal: async () => {
        throw new Error('browser blocked');
      },
      showError: () => {},
    }));
  });

  it('tc_5102_open_dashboard_requires_attached_url', async () => {
    // TC-5102 / FR-5102
    const calls = [];
    const missing = await openDashboardExternal({
      url: '',
      parseUri: (value) => {
        calls.push(['parse', value]);
        return fakeUri(value);
      },
      asExternalUri: async (uri) => {
        calls.push(['asExternalUri', uri.toString()]);
        return uri;
      },
      openExternal: async (uri) => {
        calls.push(['openExternal', uri.toString()]);
        return true;
      },
      showError: (message) => {
        calls.push(['showError', message]);
      },
    });
    assert.equal(missing.ok, false);
    assert.equal(missing.error, NO_DASHBOARD);
    assert.deepEqual(calls, [['showError', NO_DASHBOARD]]);

    const absent = await openDashboardExternal({
      parseUri: () => {
        throw new Error('parse should not run');
      },
      asExternalUri: async () => {
        throw new Error('asExternalUri should not run');
      },
      openExternal: async () => {
        throw new Error('openExternal should not run');
      },
      showError: (message) => {
        calls.push(['absent', message]);
      },
    });
    assert.equal(absent.ok, false);
    assert.equal(absent.error, NO_DASHBOARD);
  });

  it('tc_5103_dashboard_open_paths_use_external_uri', () => {
    // TC-5103 / UX-5100 / NFR-5103
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.match(html, /Dashboard ↗/);
    assert.match(html, /id="openDashboard"/);
    assert.match(html, /id="graphDetails"/);

    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(script, /getElementById\('openDashboard'\)/);
    assert.match(script, /getElementById\('graphDetails'\)/);
    assert.match(script, /post\(\{ type: 'openDashboard' \}\)/);

    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.match(extension, /dmuxai\.openDashboard/);
    assert.match(extension, /openDashboardExternal/);
    assert.match(extension, /asExternalUri/);
    assert.match(extension, /openExternal/);
    assert.doesNotMatch(
      extension,
      /openExternal\(vscode\.Uri\.parse\(provider\.client\.baseUrl\)\)/
    );

    const helper = fs.readFileSync(path.join(root, 'lib', 'openDashboard.js'), 'utf8');
    const asExternalAt = helper.indexOf('asExternalUri');
    const openExternalAt = helper.indexOf('openExternal');
    assert.ok(asExternalAt >= 0);
    assert.ok(openExternalAt > asExternalAt);

    const mcp = fs.readFileSync(path.join(root, '..', '..', 'src', 'mcp_server.rs'), 'utf8');
    const names = [...mcp.matchAll(/"name": "([a-z0-9_]+)"/g)].map((match) => match[1]);
    assert.ok(names.includes('status'));
    assert.equal(names.includes('board_decide'), false);
  });
});
