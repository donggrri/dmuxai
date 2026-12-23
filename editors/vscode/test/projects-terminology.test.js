'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');

const root = path.join(__dirname, '..');
const repo = path.join(root, '..', '..');
const {
  worktreeSections,
  conversationPickItems,
} = require('../lib/sidebarView');
const { planWorktreeMessage } = require('../lib/sidebarSession');
const { resolveOpenFile } = require('../lib/fileLinks');
const changed = require('../lib/changedFiles');
const { statusBarModel } = require('../lib/statusBar');
const { formatEditorSelections } = require('../lib/selectionRef');

function tempDir() {
  return fs.mkdtempSync(path.join(os.tmpdir(), 'dmuxai-projects-'));
}

function twoProjectSnapshot() {
  return {
    workspace: '/home/me/alpha',
    session: {
      conversation_id: 'conv-1',
      conversations: [
        { id: 'conv-1', title: 'Plan work', updated_at_ms: 3, running: false },
      ],
      workspaces: [
        {
          path: '/home/me/alpha',
          name: 'alpha',
          current: true,
          available: true,
          conversations: [
            { id: 'conv-1', title: 'Plan work', updated_at_ms: 3, running: false },
          ],
        },
        {
          path: '/home/me/beta',
          name: 'beta',
          current: false,
          available: true,
          conversations: [
            { id: 'conv-b1', title: 'Beta chat', updated_at_ms: 2, running: false },
          ],
        },
      ],
    },
  };
}

function htmlUserFacing(html) {
  const bits = [];
  for (const match of html.matchAll(/\b(?:aria-label|title|placeholder)="([^"]*)"/g)) {
    bits.push(match[1]);
  }
  for (const match of html.matchAll(/>([^<]*)</g)) {
    bits.push(match[1]);
  }
  return bits.join('\n');
}

function jsUserFacing(js) {
  const bits = [];
  for (const match of js.matchAll(/textContent\s*=\s*(['"`])([\s\S]*?)\1/g)) {
    bits.push(match[2]);
  }
  for (const match of js.matchAll(/title:\s*'([^']*)'/g)) {
    bits.push(match[1]);
  }
  for (const match of js.matchAll(/\|\|\s*'([^']*)'/g)) {
    bits.push(match[1]);
  }
  return bits.join('\n');
}

describe('vscode projects terminology', () => {
  it('tc_5360_projects_section_title', () => {
    // TC-5360 / UX-5360
    const sections = worktreeSections(twoProjectSnapshot());
    assert.equal(sections.title, 'Projects (2)');
    assert.equal(sections.count, 2);
    const empty = worktreeSections({});
    assert.equal(empty.title, 'Projects (1)');
    assert.equal(empty.count, 1);
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.match(html, /Projects \(0\)/);
  });

  it('tc_5361_projects_html_and_toggle', () => {
    // TC-5361 / UX-5360, UX-5361
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(html, /id="worktreesTitle">Projects \(0\)</);
    assert.match(html, /aria-label="Toggle projects">Projects</);
    assert.doesNotMatch(html, /Worktrees \(0\)/);
    assert.doesNotMatch(html, /Toggle worktrees/);
    assert.match(script, /Projects \(0\)/);
    assert.doesNotMatch(script, /Worktrees \(0\)/);
  });

  it('tc_5362_new_in_this_project_label', () => {
    // TC-5362 / UX-5361
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(script, /\+ New in this project/);
    assert.doesNotMatch(script, /\+ New in this worktree/);
    assert.match(script, /type: 'newInWorktree'/);
  });

  it('tc_5363_project_path_errors', () => {
    // TC-5363 / UX-5362
    const missingRoot = resolveOpenFile({
      requestPath: 'src/main.rs',
      fs: fs,
      path: path,
    });
    assert.equal(missingRoot.ok, false);
    assert.equal(missingRoot.error, 'No active project or workspace root is available.');

    const project = tempDir();
    fs.writeFileSync(path.join(project, 'inside.txt'), 'ok\n');
    const traversal = resolveOpenFile({
      root: project,
      requestPath: '../secret.md',
      fs: fs,
      path: path,
    });
    assert.equal(traversal.ok, false);
    assert.equal(traversal.error, 'File is outside the active project.');

    const outside = tempDir();
    fs.writeFileSync(path.join(outside, 'secret.txt'), 'nope\n');
    fs.symlinkSync(path.join(outside, 'secret.txt'), path.join(project, 'link.txt'));
    const escaped = resolveOpenFile({
      root: project,
      requestPath: 'link.txt',
      fs: fs,
      path: path,
    });
    assert.equal(escaped.ok, false);
    assert.equal(escaped.error, 'File is outside the active project.');

    const changedEscape = changed.resolveChangedPath({
      root: project,
      requestPath: '../secret.md',
      fs: fs,
      path: path,
    });
    assert.equal(changedEscape.ok, false);
    assert.match(changedEscape.error, /invalid|outside the active project/);
  });

  it('tc_5364_internal_worktree_compatibility', () => {
    // TC-5364 / UX-5363, FR-5364
    const snapshot = twoProjectSnapshot();
    const unknown = planWorktreeMessage(snapshot, { type: 'renameFolder', path: '/home/me/alpha' });
    assert.equal(unknown.ok, false);
    assert.equal(unknown.error, 'Unknown project action.');

    const switched = planWorktreeMessage(snapshot, {
      type: 'switchWorktree',
      path: '/home/me/beta',
      current: false,
      available: true,
    });
    assert.equal(switched.ok, true);
    assert.deepEqual(switched.switch, { path: '/home/me/beta' });

    const created = planWorktreeMessage(snapshot, {
      type: 'newInWorktree',
      path: '/home/me/beta',
      current: false,
      available: true,
    });
    assert.equal(created.ok, true);

    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    const session = fs.readFileSync(path.join(root, 'lib', 'sidebarSession.js'), 'utf8');
    assert.match(script, /type: 'switchWorktree'/);
    assert.match(script, /type: 'newInWorktree'/);
    assert.match(extension, /message\.type === 'switchWorktree'/);
    assert.match(extension, /message\.type === 'newInWorktree'/);
    assert.match(session, /currentWorktree/);
    assert.match(session, /worktrees:/);
  });

  it('tc_5365_readme_projects_terminology', () => {
    // TC-5365 / UX-5365
    const readme = fs.readFileSync(path.join(root, 'README.md'), 'utf8');
    assert.match(readme, /`Projects \(N\)`/);
    assert.match(readme, /current project name/);
    assert.match(readme, /active project/);
    assert.doesNotMatch(readme, /Worktrees \(N\)/);
    assert.doesNotMatch(readme, /[Ww]orktree/);
  });

  it('tc_5366_dom_and_repo_guards', () => {
    // TC-5366 / NFR-5366, NFR-5367
    const files = [
      'media/sidebar.js',
      'media/sidebar.html',
      'lib/sidebarView.js',
      'lib/fileLinks.js',
      'lib/changedFiles.js',
      'lib/sidebarSession.js',
    ];
    files.forEach(function (relative) {
      const source = fs.readFileSync(path.join(root, relative), 'utf8');
      assert.equal(source.includes('innerHTML'), false, relative);
      assert.equal(source.includes('insertAdjacentHTML'), false, relative);
      assert.equal(source.includes('outerHTML'), false, relative);
    });
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(script, /textContent/);
    assert.doesNotMatch(script, /dashboardToken|Authorization|web\.json/);
    const workflows = fs.readdirSync(path.join(repo, '.github', 'workflows'));
    assert.ok(workflows.length > 0);
    const mcpJson = fs.readFileSync(path.join(repo, '.cursor', 'mcp.json'), 'utf8');
    assert.equal(mcpJson.includes('Projects (N)'), false);
  });

  it('tc_5367_herdr_ux_contracts_remain', () => {
    // TC-5367 / UX-5368
    const snapshot = twoProjectSnapshot();
    snapshot.session.workspaces[1].conversations = [
      { id: 'conv-b-wait', title: 'Beta wait', updated_at_ms: 4, running: false },
      { id: 'conv-b1', title: 'Beta chat', updated_at_ms: 2, running: false },
    ];
    const extra = {
      '/home/me/beta': {
        turn: { state: 'awaiting_spec_review', conversation_id: 'conv-b-wait' },
        graph: { phase: 'awaiting_spec_review' },
        session: { conversation_id: 'conv-b-wait' },
      },
    };
    const sections = worktreeSections(snapshot, extra);
    assert.equal(sections.title, 'Projects (2)');
    assert.equal(sections.groups[0].path, '/home/me/alpha');
    assert.equal(sections.groups[1].path, '/home/me/beta');
    assert.equal(sections.groups[1].conversations[0].id, 'conv-b-wait');

    const items = conversationPickItems(snapshot, extra);
    assert.equal(items[0].id, 'conv-b-wait');
    assert.equal(items[0].description.indexOf('beta') !== -1, true);

    const bar = statusBarModel(snapshot, extra, { enabled: true, idle: 'icon' });
    assert.equal(bar.visible, true);
    assert.equal(bar.counts.waiting >= 1, true);

    const refs = formatEditorSelections({
      scheme: 'file',
      fsPath: '/home/me/alpha/src/app.rs',
      workspaceRoots: ['/home/me/alpha'],
      selections: [{ start: { line: 9, character: 0 }, end: { line: 9, character: 4 } }],
    });
    assert.equal(refs.ok, true);
    assert.equal(refs.text, '@src/app.rs#L10');
  });

  it('tc_5368_no_user_facing_worktree_wording', () => {
    // TC-5368 / FR-5369
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    const readme = fs.readFileSync(path.join(root, 'README.md'), 'utf8');
    const view = fs.readFileSync(path.join(root, 'lib', 'sidebarView.js'), 'utf8');
    const fileLinks = fs.readFileSync(path.join(root, 'lib', 'fileLinks.js'), 'utf8');
    const changedFiles = fs.readFileSync(path.join(root, 'lib', 'changedFiles.js'), 'utf8');
    const session = fs.readFileSync(path.join(root, 'lib', 'sidebarSession.js'), 'utf8');
    const statusBar = fs.readFileSync(path.join(root, 'lib', 'statusBar.js'), 'utf8');

    assert.doesNotMatch(htmlUserFacing(html), /worktree/i);
    assert.doesNotMatch(jsUserFacing(script), /worktree/i);
    assert.doesNotMatch(readme, /worktree/i);
    assert.doesNotMatch(view, /title: 'Worktrees/);
    assert.match(view, /title: 'Projects \('/);
    assert.doesNotMatch(fileLinks, /active worktree/);
    assert.doesNotMatch(changedFiles, /active worktree/);
    assert.doesNotMatch(session, /Unknown worktree action/);
    assert.doesNotMatch(statusBar, /worktree/i);
    assert.match(html, /id="worktreesTitle"/);
    assert.match(script, /function renderWorktrees/);
  });
});
