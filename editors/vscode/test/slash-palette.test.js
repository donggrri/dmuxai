'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');

const root = path.join(__dirname, '..');
const repo = path.join(root, '..', '..');
const paletteApi = require('../lib/slashPalette');
const { createSessionClient } = require('../lib/session');

function createDocument() {
  function Node(tag) {
    this.tagName = tag;
    this.className = '';
    this._text = '';
    this.hidden = false;
    this.type = '';
    this.children = [];
    this.attrs = {};
    this.listeners = {};
    this.value = '';
  }
  Object.defineProperty(Node.prototype, 'textContent', {
    get: function () {
      if (this.children.length) {
        return this.children.map(function (child) { return child.textContent; }).join('');
      }
      return this._text;
    },
    set: function (value) {
      this._text = String(value == null ? '' : value);
      this.children = [];
    },
  });
  Node.prototype.appendChild = function (child) {
    this.children.push(child);
    return child;
  };
  Node.prototype.setAttribute = function (name, value) {
    this.attrs[name] = String(value);
  };
  Node.prototype.addEventListener = function (name, handler) {
    this.listeners[name] = this.listeners[name] || [];
    this.listeners[name].push(handler);
  };
  Node.prototype.dispatch = function (name, event) {
    (this.listeners[name] || []).forEach(function (handler) {
      handler(event || {});
    });
  };
  return {
    createElement: function (tag) {
      return new Node(tag);
    },
  };
}

const COMMANDS = [
  { name: '/workflow', description: 'Turn the graph workflow on or off' },
  { name: '/agent', description: 'Switch the active agent' },
  { name: '/quit', description: 'Exit the TUI' },
];

describe('slash palette', () => {
  it('tc_5300_palette_lists_session_commands', () => {
    // TC-5300 / UX-5300, FR-5303
    const doc = createDocument();
    const host = doc.createElement('div');
    const input = doc.createElement('textarea');
    const palette = paletteApi.createSlashPalette(doc, { input: input, host: host });
    palette.setCommands(COMMANDS);
    input.value = '/';
    palette.refresh();
    assert.equal(palette.isOpen(), true);
    assert.match(palette.element.textContent, /\/workflow/);
    input.value = '/wo';
    palette.refresh();
    assert.match(palette.element.textContent, /\/workflow/);
    assert.doesNotMatch(palette.element.textContent, /\/agent/);
    input.value = '//workflow';
    palette.refresh();
    assert.equal(palette.isOpen(), false);
    input.value = '/zzz';
    palette.refresh();
    assert.match(palette.element.textContent, /No matching commands/);
    const sidebar = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(sidebar, /DmuxSlashPalette/);
    assert.match(sidebar, /session.commands|lastView.commands/);
  });

  it('tc_5301_palette_keyboard_and_click', () => {
    // TC-5301 / UX-5301
    const doc = createDocument();
    const host = doc.createElement('div');
    const input = doc.createElement('textarea');
    let chosen = '';
    const palette = paletteApi.createSlashPalette(doc, {
      input: input,
      host: host,
      onChoose: function (name) { chosen = name; },
    });
    palette.setCommands(COMMANDS);
    input.value = '/';
    palette.refresh();
    assert.equal(palette.handleKey({ key: 'ArrowDown' }), true);
    assert.equal(palette.handleKey({ key: 'Enter' }), true);
    assert.equal(chosen, '/agent');
    assert.equal(input.value, '/agent ');

    chosen = '';
    input.value = '/';
    palette.refresh();
    assert.equal(palette.handleKey({ key: 'Tab' }), true);
    assert.equal(chosen, '/workflow');

    input.value = '/qu';
    palette.refresh();
    assert.equal(palette.handleKey({ key: 'Escape' }), true);
    assert.equal(palette.isOpen(), false);
    assert.equal(input.value, '/qu');

    input.value = '/';
    palette.refresh();
    const first = palette.element.children[0];
    first.dispatch('mousedown', { preventDefault: function () {} });
    assert.equal(input.value, '/workflow ');
  });

  it('tc_5302_palette_layout_css', () => {
    // TC-5302 / UX-5302
    const css = fs.readFileSync(path.join(root, 'media', 'sidebar.css'), 'utf8');
    assert.match(css, /\.slash-palette\s*\{[^}]*max-width:\s*100%/);
    assert.match(css, /\.slash-palette\s*\{[^}]*overflow-x:\s*hidden/);
    assert.match(css, /overflow-wrap:\s*anywhere/);
    assert.match(css, /@media \(max-width: 420px\)/);
    assert.match(css, /@media \(min-width: 1280px\)/);
  });

  it('tc_5304_prompt_sends_human_origin_headers', async () => {
    // TC-5304 / INT-5304, NFR-5011
    const requests = [];
    const client = createSessionClient({
      discovery: { base_url: 'http://127.0.0.1:7420', token_required: false },
      platform: 'linux',
      fetchImpl: async (url, init) => {
        requests.push({ url: url, headers: init.headers, body: JSON.parse(init.body) });
        return {
          ok: true,
          status: 200,
          text: async () => JSON.stringify({ ok: true }),
        };
      },
    });
    await client.prompt('/plugin list');
    assert.equal(requests.length, 1);
    assert.equal(requests[0].url, 'http://127.0.0.1:7420/api/prompt');
    assert.equal(requests[0].headers['X-Dmuxai-Human'], '1');
    assert.equal(requests[0].headers['Sec-Fetch-Site'], 'same-origin');
    assert.equal(requests[0].headers.Origin, 'http://127.0.0.1:7420');
    assert.equal(requests[0].body.text, '/plugin list');
    const sidebar = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.doesNotMatch(sidebar, /fetch\(/);
    assert.doesNotMatch(html, /\/api\//);
    assert.doesNotMatch(sidebar, /Authorization/);
  });

  it('tc_5309_workflow_confirm_actions', () => {
    // TC-5309 / UX-5309
    const doc = createDocument();
    const host = doc.createElement('div');
    const answers = [];
    paletteApi.renderWorkflowConfirm(doc, host, true, function (answer) {
      answers.push(answer);
    });
    assert.equal(host.hidden, false);
    assert.match(host.textContent, /Yes/);
    assert.match(host.textContent, /No/);
    const yes = host.children.find(function (child) { return child.className === 'workflow-confirm-yes'; });
    yes.dispatch('click');
    assert.deepEqual(answers, ['yes']);
    paletteApi.renderWorkflowConfirm(doc, host, false, function () {});
    assert.equal(host.hidden, true);
    const sidebar = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(sidebar, /pendingWorkflowConfirm/);
    assert.match(sidebar, /renderWorkflowConfirm/);
  });

  it('tc_5311_palette_dom_and_repo_guards', () => {
    // TC-5311 / NFR-5311
    const helper = fs.readFileSync(path.join(root, 'lib', 'slashPalette.js'), 'utf8');
    const sidebar = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.equal(helper.includes('innerHTML'), false);
    assert.equal(helper.includes('insertAdjacentHTML'), false);
    assert.equal(sidebar.includes('insertAdjacentHTML'), false);
    assert.doesNotMatch(sidebar, /slash-palette[\s\S]{0,80}innerHTML/);
    const mcp = fs.readFileSync(path.join(repo, 'src', 'mcp_server.rs'), 'utf8');
    assert.equal(mcp.includes('slash_palette'), false);
    const workflows = fs.readdirSync(path.join(repo, '.github', 'workflows'));
    assert.ok(workflows.length > 0);
    const mcpJson = fs.readFileSync(path.join(repo, '.cursor', 'mcp.json'), 'utf8');
    assert.equal(mcpJson.includes('slash'), false);
  });

  it('tc_5312_host_forwards_slash_during_interview', () => {
    // TC-5312 / FR-5305
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.match(extension, /isSlashCommand/);
    assert.match(extension, /!slash && \(phase === 'awaiting_interview'/);
    const sidebar = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(sidebar, /trimStart|composerText/);
  });
});
