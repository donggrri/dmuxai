'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { spawnSync } = require('child_process');

const root = path.join(__dirname, '..');
const repo = path.join(root, '..', '..');
const changed = require('../lib/changedFiles');
const { createSessionClient } = require('../lib/session');
const { sharedViews } = require('../lib/sidebarSession');

function turn(fields) {
  return Object.assign({
    id: 'turn',
    finished_ms: 1,
    files: [],
  }, fields);
}

function file(filePath, change, insertions, deletions, binary) {
  const row = { path: filePath, change: change };
  if (insertions != null) {
    row.insertions = insertions;
    row.deletions = deletions;
  }
  if (binary) {
    row.binary = true;
  }
  return row;
}

function message(id, agent, content) {
  return { id: id, role: 'agent', agent: agent, content: content || agent };
}

function viewFor(messages, turns, conversationId) {
  return changed.buildChangedFilesView({
    messages: messages,
    changes: { turns: turns, working_tree: [{ path: 'unscoped.js', change: 'modified' }] },
    conversationId: conversationId || 'conv-1',
  });
}

function createDocument() {
  function Node(tag) {
    this.tagName = tag;
    this.className = '';
    this.textContent = '';
    this.hidden = false;
    this.children = [];
    this.attrs = {};
    this.listeners = {};
  }
  Object.defineProperty(Node.prototype, 'firstChild', {
    get: function () {
      return this.children[0] || null;
    },
  });
  Node.prototype.appendChild = function (child) {
    this.children.push(child);
    return child;
  };
  Node.prototype.removeChild = function (child) {
    const index = this.children.indexOf(child);
    if (index >= 0) {
      this.children.splice(index, 1);
    }
    return child;
  };
  Node.prototype.setAttribute = function (name, value) {
    this.attrs[name] = String(value);
  };
  Node.prototype.addEventListener = function (type, fn) {
    this.listeners[type] = fn;
  };
  return {
    createElement: function (tag) {
      return new Node(tag);
    },
  };
}

function click(node) {
  const handler = node && node.listeners && node.listeners.click;
  if (handler) {
    handler({ preventDefault: function () {}, stopPropagation: function () {} });
  }
}

function byClass(node, className) {
  const found = [];
  if (node && node.className && node.className.split(/\s+/).indexOf(className) !== -1) {
    found.push(node);
  }
  (node && node.children || []).forEach(function (child) {
    byClass(child, className).forEach(function (item) {
      found.push(item);
    });
  });
  return found;
}

function texts(node) {
  const found = [];
  if (node && node.textContent) {
    found.push(node.textContent);
  }
  (node && node.children || []).forEach(function (child) {
    texts(child).forEach(function (text) {
      found.push(text);
    });
  });
  return found;
}

function tempDir() {
  return fs.mkdtempSync(path.join(os.tmpdir(), 'dmuxai-changed-'));
}

function git(dir, args) {
  const result = spawnSync('git', args, {
    cwd: dir,
    encoding: 'utf8',
    env: Object.assign({}, process.env, {
      GIT_AUTHOR_NAME: 'Dmux Test',
      GIT_AUTHOR_EMAIL: 'test@example.com',
      GIT_COMMITTER_NAME: 'Dmux Test',
      GIT_COMMITTER_EMAIL: 'test@example.com',
    }),
  });
  assert.equal(result.status, 0, (result.stderr || result.stdout || 'git failed') + ' ' + args.join(' '));
  return result;
}

describe('cursor sidebar changed files', () => {
  it('tc_5130_turn_card_lists_only_that_agents_files', () => {
    // TC-5130 / FR-5130
    const opencodeId = 'conv-1:2';
    const agyId = 'conv-1:4';
    const built = viewFor([
      { id: 'conv-1:1', role: 'user', agent: '', content: 'please edit' },
      message(opencodeId, 'opencode', 'implemented'),
      message(agyId, 'agy', 'reviewed'),
    ], [
      turn({
        id: 'opencode-step',
        agent: 'opencode',
        message_id: opencodeId,
        finished_ms: 10,
        insertions: 10,
        deletions: 4,
        files: [
          file('src/new.js', 'created', 4, 0),
          file('src/old.js', 'modified', 6, 3),
          file('src/gone.js', 'deleted', 0, 1),
        ],
      }),
      turn({
        id: 'agy-step',
        agent: 'agy',
        message_id: agyId,
        finished_ms: 20,
        insertions: 1,
        deletions: 1,
        files: [file('src/old.js', 'modified', 1, 1)],
      }),
    ]);
    const opencode = built.transcript[1].changedFiles;
    const agy = built.transcript[2].changedFiles;
    assert.equal(built.transcript[0].changedFiles, null);
    assert.equal(opencode.title, '변경된 파일 (3) +10 -4');
    assert.deepEqual(opencode.files.map(function (item) { return item.path; }), [
      'src/gone.js',
      'src/new.js',
      'src/old.js',
    ]);
    assert.deepEqual(opencode.files.map(function (item) { return item.status; }), ['D', 'A', 'M']);
    assert.equal(opencode.files.find(function (item) { return item.path === 'src/old.js'; }).stats, '+6 -3');
    assert.equal(agy.fileCount, 1);
    assert.equal(agy.files[0].path, 'src/old.js');
    assert.equal(opencode.files.some(function (item) { return item.insertions === 1 && item.deletions === 1; }), false);

    const document = createDocument();
    const ui = changed.createSidebarChangedFiles(document);
    const parent = document.createElement('li');
    const posts = [];
    ui.renderCard(parent, opencode, function (message) { posts.push(message); });
    const list = byClass(parent, 'changed-files')[0];
    const toggle = byClass(parent, 'changed-card-toggle')[0];
    assert.equal(list.hidden, true);
    assert.equal(toggle.attrs['aria-expanded'], 'false');
    assert.equal(toggle.textContent, '변경된 파일 (3) +10 -4');
    click(toggle);
    assert.equal(list.hidden, false);
    assert.equal(toggle.attrs['aria-expanded'], 'true');
    assert.deepEqual(texts(list).filter(function (text) { return text === 'A' || text === 'M' || text === 'D'; }).sort(), ['A', 'D', 'M']);
    click(byClass(list, 'changed-file-open')[0]);
    assert.equal(posts[0].type, 'openDiff');
    assert.equal(posts[0].status, 'D');
  });

  it('tc_5131_multi_agent_steps_stay_on_their_own_turns', () => {
    // TC-5131 / FR-5131: cursor-agent (`agent`), agy, and opencode stay separate.
    const ids = {
      cursor: 'conv-1:1',
      agy: 'conv-1:3',
      opencode: 'conv-1:5',
      grok: 'conv-1:7',
    };
    const built = viewFor([
      message(ids.cursor, 'cursor-agent'),
      message(ids.agy, 'agy'),
      message(ids.opencode, 'opencode'),
      message(ids.grok, 'grok'),
    ], [
      turn({
        id: 'cursor-step',
        agent: 'agent',
        message_id: ids.cursor,
        finished_ms: 1,
        insertions: 3,
        deletions: 1,
        files: [file('src/main.js', 'modified', 3, 1)],
      }),
      turn({
        id: 'wrong-agent',
        agent: 'opencode',
        message_id: ids.cursor,
        finished_ms: 2,
        files: [file('should-not-mix.js', 'created', 9, 0)],
      }),
      turn({
        id: 'agy-step',
        agent: 'agy',
        message_id: ids.agy,
        finished_ms: 3,
        insertions: 7,
        deletions: 1,
        files: [
          file('src/main.js', 'modified', 2, 1),
          file('docs/a.md', 'created', 5, 0),
        ],
      }),
      turn({
        id: 'opencode-step',
        agent: 'opencode',
        message_id: ids.opencode,
        finished_ms: 4,
        insertions: 0,
        deletions: 4,
        files: [file('lib/x.js', 'deleted', 0, 4)],
      }),
      turn({
        id: 'grok-step',
        agent: 'grok',
        message_id: ids.grok,
        finished_ms: 5,
        insertions: 1,
        deletions: 0,
        files: [file('notes.js', 'modified', 1, 0)],
      }),
      turn({
        id: 'other-conversation',
        agent: 'opencode',
        message_id: 'conv-2:1',
        finished_ms: 6,
        files: [file('other.js', 'modified', 8, 8)],
      }),
    ]);
    assert.deepEqual(built.transcript[0].changedFiles.files.map(function (item) { return item.path; }), ['src/main.js']);
    assert.equal(built.transcript[0].changedFiles.agent, 'cursor-agent');
    assert.deepEqual(built.transcript[1].changedFiles.files.map(function (item) { return item.path; }), ['docs/a.md', 'src/main.js']);
    assert.deepEqual(built.transcript[2].changedFiles.files.map(function (item) { return item.path; }), ['lib/x.js']);
    assert.equal(built.transcript[2].changedFiles.files[0].status, 'D');
    assert.deepEqual(built.transcript[3].changedFiles.files.map(function (item) { return item.path; }), ['notes.js']);
    const main = built.summary.files.find(function (item) { return item.path === 'src/main.js'; });
    assert.deepEqual(main.agents, ['cursor-agent', 'agy']);
    assert.equal(JSON.stringify(built.summary).includes('"agent"'), false);
    assert.equal(built.summary.files.some(function (item) { return item.path === 'other.js' || item.path === 'should-not-mix.js' || item.path === 'unscoped.js'; }), false);
    assert.equal(changed.canonicalAgentId('agent'), 'cursor-agent');
    assert.equal(changed.canonicalAgentId('cursor'), 'cursor-agent');
    assert.equal(changed.canonicalAgentId('CURSOR-AGENT'), 'cursor-agent');
    assert.equal(changed.canonicalAgentId('agy'), 'agy');
    assert.equal(changed.canonicalAgentId('opencode'), 'opencode');
  });

  it('tc_5132_summary_bar_badges_and_agent_filters', () => {
    // TC-5132 / UX-5132
    const built = viewFor([
      message('conv-1:1', 'opencode'),
      message('conv-1:2', 'agy'),
      message('conv-1:3', 'cursor-agent'),
    ], [
      turn({
        id: 'opencode-step',
        agent: 'opencode',
        message_id: 'conv-1:1',
        finished_ms: 1,
        insertions: 40,
        deletions: 2,
        files: [file('editors/vscode/extension.js', 'modified', 40, 2)],
      }),
      turn({
        id: 'agy-step',
        agent: 'agy',
        message_id: 'conv-1:2',
        finished_ms: 2,
        insertions: 2,
        deletions: 6,
        files: [file('editors/vscode/extension.js', 'modified', 2, 6)],
      }),
      turn({
        id: 'cursor-step',
        agent: 'cursor-agent',
        message_id: 'conv-1:3',
        finished_ms: 3,
        insertions: 4,
        deletions: 1,
        files: [file('editors/vscode/lib/changedFiles.js', 'created', 4, 1)],
      }),
    ]);
    assert.equal(built.summary.visible, true);
    assert.equal(built.summary.title, '2 files changed +46 -9');
    const extension = built.summary.files.find(function (item) { return item.base === 'extension.js'; });
    assert.deepEqual(extension.agents, ['opencode', 'agy']);
    assert.equal(extension.stats, '+42 -8');
    assert.equal(extension.dir, 'editors/vscode');
    assert.deepEqual(built.summary.filters.map(function (item) { return item.label; }), [
      '전체',
      'cursor-agent',
      'agy',
      'opencode',
    ]);

    const aliasOnly = viewFor([
      message('conv-1:1', 'cursor-agent'),
      message('conv-1:2', 'cursor-agent'),
    ], [
      turn({
        id: 'a',
        agent: 'agent',
        message_id: 'conv-1:1',
        finished_ms: 1,
        insertions: 1,
        deletions: 0,
        files: [file('a.js', 'modified', 1, 0)],
      }),
      turn({
        id: 'b',
        agent: 'cursor',
        message_id: 'conv-1:2',
        finished_ms: 2,
        insertions: 2,
        deletions: 1,
        files: [file('b.js', 'modified', 2, 1)],
      }),
    ]);
    assert.equal(aliasOnly.summary.showFilters, false);
    assert.deepEqual(aliasOnly.summary.files[0].agents, ['cursor-agent']);
    assert.deepEqual(aliasOnly.summary.files[1].agents, ['cursor-agent']);

    const document = createDocument();
    const ui = changed.createSidebarChangedFiles(document);
    const bar = document.createElement('div');
    const posts = [];
    ui.renderSummary(bar, built.summary, function (message) { posts.push(message); });
    const toggle = byClass(bar, 'changed-summary-toggle')[0];
    const body = byClass(bar, 'changed-summary-body')[0];
    assert.equal(body.hidden, true);
    assert.equal(toggle.textContent, '2 files changed +46 -9');
    click(toggle);
    assert.equal(body.hidden, false);
    const pills = byClass(bar, 'changed-filter');
    assert.deepEqual(pills.map(function (pill) { return pill.textContent; }), ['전체', 'cursor-agent', 'agy', 'opencode']);
    click(pills[2]);
    const names = byClass(bar, 'changed-file-name').map(function (node) { return node.textContent; });
    assert.deepEqual(names, ['extension.js']);
    const badges = byClass(bar, 'changed-agent').map(function (node) { return node.textContent; });
    assert.deepEqual(badges, ['opencode', 'agy']);
    click(byClass(bar, 'changed-file-open')[0]);
    assert.equal(posts[0].type, 'openFile');
    assert.equal(posts[0].path, 'editors/vscode/extension.js');
    click(byClass(bar, 'changed-diff')[0]);
    assert.equal(posts[1].type, 'openDiff');
    assert.equal(posts[1].status, 'M');
    assert.equal(bar.hidden, false);
  });

  it('tc_5133_open_diff_handles_added_deleted_and_non_git', async () => {
    // TC-5133 / UX-5133
    const dir = tempDir();
    git(dir, ['init']);
    fs.writeFileSync(path.join(dir, 'tracked.txt'), 'head\n');
    git(dir, ['add', 'tracked.txt']);
    git(dir, ['commit', '-m', 'init']);
    fs.writeFileSync(path.join(dir, 'tracked.txt'), 'head\nwork\n');
    fs.writeFileSync(path.join(dir, 'added.txt'), 'new\n');
    fs.writeFileSync(path.join(dir, 'gone.txt'), 'gone\n');
    git(dir, ['add', 'gone.txt']);
    git(dir, ['commit', '-m', 'add gone']);
    fs.unlinkSync(path.join(dir, 'gone.txt'));

    const options = { root: dir, fs: fs, path: path, gitShow: changed.gitShowHead };
    const modified = await changed.planWorkingTreeDiff(Object.assign({ requestPath: 'tracked.txt', status: 'M' }, options));
    assert.equal(modified.ok, true);
    assert.equal(modified.left.content, 'head\n');
    assert.equal(modified.right.fsPath, path.join(dir, 'tracked.txt'));
    assert.match(modified.title, /HEAD ↔ working tree/);

    const added = await changed.planWorkingTreeDiff(Object.assign({ requestPath: 'added.txt', status: 'A' }, options));
    assert.equal(added.ok, true);
    assert.equal(added.left.content, '');
    assert.equal(added.right.virtual, false);
    assert.equal(fs.readFileSync(added.right.fsPath, 'utf8'), 'new\n');

    const deleted = await changed.planWorkingTreeDiff(Object.assign({ requestPath: 'gone.txt', status: 'D' }, options));
    assert.equal(deleted.ok, true);
    assert.equal(deleted.left.content, 'gone\n');
    assert.equal(deleted.right.virtual, true);
    assert.equal(deleted.right.content, '');

    const bare = tempDir();
    fs.writeFileSync(path.join(bare, 'plain.txt'), 'x\n');
    const nonGit = await changed.planWorkingTreeDiff({
      root: bare,
      requestPath: 'plain.txt',
      status: 'M',
      fs: fs,
      path: path,
      gitShow: changed.gitShowHead,
    });
    assert.equal(nonGit.ok, false);
    assert.equal(nonGit.notice, 'Diff unavailable: not a git workspace.');
    const nonGitDeleted = await changed.planWorkingTreeDiff({
      root: bare,
      requestPath: 'missing.txt',
      status: 'D',
      fs: fs,
      path: path,
      gitShow: changed.gitShowHead,
    });
    assert.equal(nonGitDeleted.ok, false);
    assert.equal(nonGitDeleted.notice, 'Diff unavailable: not a git workspace.');

    const missingAdded = await changed.planWorkingTreeDiff(Object.assign({ requestPath: 'nope.txt', status: 'A' }, options));
    assert.equal(missingAdded.ok, false);
    assert.equal(missingAdded.notice, 'File not found: nope.txt');
    const binary = await changed.planWorkingTreeDiff(Object.assign({ requestPath: 'tracked.txt', status: 'M', binary: true }, options));
    assert.equal(binary.ok, false);
    assert.equal(binary.notice, 'Binary file, no diff shown.');

    assert.deepEqual(changed.openFileRequest({ path: 'added.txt', status: 'A' }), { type: 'openFile', path: 'added.txt' });
    assert.equal(changed.openFileRequest({ path: 'gone.txt', status: 'D', turnId: 't' }).type, 'openDiff');

    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.match(extension, /message\.type === 'openDiff'/);
    assert.match(extension, /vscode\.diff/);
    assert.match(extension, /dmuxai-diff/);
    assert.match(extension, /registerTextDocumentContentProvider/);
    assert.match(extension, /pickOpenRoot/);
  });

  it('tc_5134_blocks_traversal_symlinks_and_inner_html', async () => {
    // TC-5134 / NFR-5134
    const dir = tempDir();
    fs.writeFileSync(path.join(dir, 'inside.txt'), 'ok\n');
    fs.symlinkSync('/etc', path.join(dir, 'escape'));
    const outside = await changed.planWorkingTreeDiff({
      root: dir,
      requestPath: 'escape/passwd',
      status: 'M',
      fs: fs,
      path: path,
      gitShow: async function () {
        throw new Error('git should not run');
      },
    });
    assert.equal(outside.ok, false);
    assert.equal(outside.notice, 'File is outside the active worktree.');
    for (const requestPath of ['../secret', '/etc/passwd', 'src/../../etc/passwd', 'foo/../../../etc/passwd']) {
      const blocked = changed.resolveChangedPath({
        root: dir,
        requestPath: requestPath,
        fs: fs,
        path: path,
      });
      assert.equal(blocked.ok, false, requestPath);
      assert.match(blocked.error, /invalid|outside/);
    }
    const source = fs.readFileSync(path.join(root, 'lib', 'changedFiles.js'), 'utf8');
    assert.equal(source.includes('innerHTML'), false);
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(script, /renderCard/);
    assert.match(script, /renderSummary/);
    assert.equal(script.includes('changedSummary.innerHTML'), false);
    assert.equal(script.includes('changed-card.innerHTML'), false);

    const document = createDocument();
    const ui = changed.createSidebarChangedFiles(document);
    const parent = document.createElement('div');
    ui.renderCard(parent, {
      messageId: 'm',
      title: '변경된 파일 (1) +1 -0',
      files: [{
        path: '<img src=x>',
        status: 'M',
        stats: '+1 -0',
        dir: '',
        base: '<img src=x>',
        agents: ['<opencode>'],
        binary: false,
        turnId: 't',
      }],
    }, function () {});
    function tagNames(node, found) {
      const names = found || [];
      if (node && node.tagName) {
        names.push(node.tagName);
      }
      (node && node.children || []).forEach(function (child) {
        tagNames(child, names);
      });
      return names;
    }
    assert.equal(tagNames(parent).indexOf('img'), -1);
    assert.match(texts(parent).join('\n'), /<img src=x>/);
    assert.equal(JSON.stringify(parent).includes('innerHTML'), false);
  });

  it('tc_5135_narrow_sidebar_truncates_paths_above_composer', () => {
    // TC-5135 / UX-5135
    const display = changed.splitDisplayPath('editors/vscode/lib/very-long-changed-file-name.js');
    assert.equal(display.base, 'very-long-changed-file-name.js');
    assert.equal(display.dir, 'editors/vscode/lib');
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    const css = fs.readFileSync(path.join(root, 'media', 'sidebar.css'), 'utf8');
    const summaryAt = html.indexOf('id="changedSummary"');
    const composerAt = html.indexOf('class="composer"');
    const transcriptEnd = html.indexOf('</ol>');
    assert.ok(summaryAt > transcriptEnd);
    assert.ok(summaryAt < composerAt);
    assert.match(css, /\.changed-file-name,\s*\.changed-file-dir\s*\{[^}]*text-overflow:\s*ellipsis/);
    assert.match(css, /\.changed-file-row\s*\{[^}]*min-width:\s*0/);
    assert.match(css, /\.changed-summary\s*\{[^}]*overflow:\s*auto/);
    assert.match(html, /changedFilesUri/);
  });

  it('tc_5136_reuses_changes_api_without_new_mcp_tools', async () => {
    // TC-5136 / NFR-5136
    const calls = [];
    const client = createSessionClient({
      discovery: { base_url: 'http://127.0.0.1:9', token: 'token', token_required: true },
      fetchImpl: async function (url, init) {
        calls.push({ url: url, init: init });
        return {
          ok: true,
          status: 200,
          text: async function () {
            return JSON.stringify({ turns: [] });
          },
        };
      },
    });
    const payload = await client.changes();
    assert.deepEqual(payload, { turns: [] });
    assert.equal(calls.length, 1);
    assert.equal(calls[0].url, 'http://127.0.0.1:9/api/docs/changes');
    assert.equal(calls[0].init.method, 'GET');
    assert.equal(calls[0].init.headers['X-Dmuxai-Client'], '1');
    assert.equal(calls[0].init.headers.Authorization, 'Bearer token');

    const views = sharedViews({
      snapshot: {
        session: {
          conversation_id: 'conv-1',
          transcript: [
            { id: 'conv-1:1', role: 'agent', agent: 'opencode', content: 'edited src/a.js' },
          ],
        },
      },
      changes: {
        turns: [turn({
          id: 't1',
          agent: 'opencode',
          message_id: 'conv-1:1',
          finished_ms: 1,
          insertions: 1,
          deletions: 0,
          files: [file('src/a.js', 'modified', 1, 0)],
        })],
        working_tree: [{ path: 'secret.js', change: 'modified', insertions: 99, deletions: 99 }],
      },
    });
    assert.equal(views.unified.transcript[0].changedFiles.title, '변경된 파일 (1) +1 -0');
    assert.equal(views.unified.changedFiles.title, '1 file changed +1 -0');
    assert.equal(views.unified.changedFiles.files.some(function (item) { return item.path === 'secret.js'; }), false);
    assert.equal(views.chat.changedFiles.visible, true);

    const mcp = fs.readFileSync(path.join(repo, 'src', 'mcp_server.rs'), 'utf8');
    assert.doesNotMatch(mcp, /changed_files|open_diff|docs_changes/);
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.match(extension, /\/api\/docs\/changes|client\.changes\(/);
    assert.doesNotMatch(extension, /tools\/call/);
  });
});
