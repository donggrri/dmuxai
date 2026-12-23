'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');

const root = path.join(__dirname, '..');
const repo = path.join(root, '..', '..');
const {
  headerBadges,
  awaitingPhase,
  worktreeSections,
  conversationPickItems,
  waitingJumpPlan,
} = require('../lib/sidebarView');
const {
  statusBarCounts,
  statusBarModel,
  statusBarTooltip,
  containsSecret,
} = require('../lib/statusBar');
const {
  formatEditorSelections,
  relativeWorkspacePath,
  insertComposerSnippet,
  UNTITLED_WARNING,
  OUTSIDE_WARNING,
} = require('../lib/selectionRef');
const { parseFileRef, tokenizeFileLinks } = require('../lib/fileLinks');
const { waitingBadgeText } = require('../lib/gateUx');

function sampleSnapshot() {
  return {
    workspace: '/home/me/alpha',
    session: {
      conversation_id: 'conv-1',
      conversations: [
        { id: 'conv-idle', title: 'Idle chat', updated_at_ms: 30, running: false },
        { id: 'conv-run', title: 'Busy chat', updated_at_ms: 20, running: true },
        { id: 'conv-wait', title: 'Plan chat', updated_at_ms: 10, running: false },
      ],
      workspaces: [
        {
          path: '/home/me/alpha',
          name: 'alpha',
          current: true,
          available: true,
          conversations: [],
        },
        {
          path: '/home/me/beta',
          name: 'beta',
          current: false,
          available: true,
          updated_at_ms: 9,
          conversations: [
            { id: 'conv-b-idle', title: 'Beta idle', updated_at_ms: 8, running: false },
            { id: 'conv-b-wait', title: 'Beta wait', updated_at_ms: 7, running: false },
          ],
        },
        {
          path: '/home/me/gamma',
          name: 'gamma',
          current: false,
          available: true,
          updated_at_ms: 40,
          conversations: [
            { id: 'conv-g1', title: 'Gamma idle', updated_at_ms: 6, running: false },
          ],
        },
      ],
    },
    graph: { id: 'plan-abc', phase: 'awaiting_approval' },
    turn: { state: 'awaiting_approval', conversation_id: 'conv-wait', since_ms: 1 },
  };
}

describe('vscode herdr ux', () => {
  it('tc_5330_status_bar_activation_and_poll', () => {
    // TC-5330 / UX-5330, FR-5331
    const manifest = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
    assert.equal(manifest.engines.vscode, '^1.85.0');
    assert.ok(manifest.activationEvents.includes('onStartupFinished'));
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.match(extension, /createStatusBarItem/);
    assert.match(extension, /startBackground/);
    assert.match(extension, /keepPolling/);
    assert.match(extension, /setInterval\(\(\) => this\.refresh\(\), 1000\)/);
    assert.doesNotMatch(extension, /if \(!this\.chatView && !this\.panel\) \{\s*this\.stopPoll\(\);/);
    assert.match(extension, /refreshExtraSnapshots/);
    const session = fs.readFileSync(path.join(root, 'lib', 'session.js'), 'utf8');
    assert.match(session, /\/api\/state/);
    assert.match(extension, /this\.client\.state\(\)/);
  });

  it('tc_5331_badge_counts_include_workflow_confirm', () => {
    // TC-5331 / FR-5332, FR-5333
    const snapshot = sampleSnapshot();
    const extra = {
      '/home/me/beta': {
        turn: { state: 'idle', conversation_id: 'conv-b-wait', since_ms: 1 },
        graph: { phase: 'execute' },
        session: { conversation_id: 'conv-b-wait', pending_workflow_confirm: true },
      },
    };
    const badges = headerBadges(snapshot, extra);
    const counts = statusBarCounts(snapshot, extra);
    assert.equal(counts.waiting, badges.awaitingApproval);
    assert.equal(counts.running, badges.running);
    assert.equal(badges.awaitingApproval, 2);
    assert.equal(badges.running, 1);

    const workflow = sampleSnapshot();
    workflow.graph = { phase: 'execute' };
    workflow.turn = { state: 'idle', conversation_id: 'conv-1', since_ms: 1 };
    workflow.session.conversation_id = 'conv-1';
    workflow.session.conversations = [{ id: 'conv-1', title: 'Confirm', running: false }];
    workflow.session.pending_workflow_confirm = true;
    workflow.session.workspaces = [{
      path: '/home/me/alpha',
      name: 'alpha',
      current: true,
      available: true,
      conversations: [],
    }];
    assert.equal(awaitingPhase(workflow), 'pending_workflow_confirm');
    assert.equal(headerBadges(workflow).awaitingApproval, 1);
    assert.equal(statusBarCounts(workflow).waiting, 1);
    assert.equal(worktreeSections(workflow).groups[0].conversations[0].status, 'Workflow 대기');
    assert.equal(waitingBadgeText({ phase: 'pending_workflow_confirm', count: 1 }), 'Workflow confirm');
  });

  it('tc_5332_status_bar_model', () => {
    // TC-5332 / UX-5334
    const snapshot = sampleSnapshot();
    const model = statusBarModel(snapshot, {}, { enabled: true, idle: 'icon' });
    assert.equal(model.visible, true);
    assert.match(model.text, /\$\(warning\) 1/);
    assert.match(model.text, /\$\(play\) 1/);
    assert.equal(model.warning, true);

    const idle = sampleSnapshot();
    idle.graph = { phase: 'execute' };
    idle.turn = { state: 'idle', conversation_id: 'conv-idle' };
    idle.session.conversations = [{ id: 'conv-idle', title: 'Idle', running: false }];
    idle.session.workspaces = [{ path: '/home/me/alpha', name: 'alpha', current: true, available: true, conversations: [] }];
    const icon = statusBarModel(idle, {}, { enabled: true, idle: 'icon' });
    assert.equal(icon.visible, true);
    assert.equal(icon.text, '$(comment-discussion)');
    assert.equal(icon.warning, false);
    const hidden = statusBarModel(idle, {}, { enabled: true, idle: 'hidden' });
    assert.equal(hidden.visible, false);
    const disabled = statusBarModel(snapshot, {}, { enabled: false, idle: 'icon' });
    assert.equal(disabled.visible, false);
  });

  it('tc_5333_status_bar_tooltip_hides_secrets', () => {
    // TC-5333 / UX-5335
    const snapshot = sampleSnapshot();
    snapshot.session.pending_workflow_confirm = false;
    const extra = {
      '/home/me/beta': {
        turn: { state: 'awaiting_interview', conversation_id: 'conv-b-wait' },
        graph: { phase: 'awaiting_interview' },
        session: { conversation_id: 'conv-b-wait' },
      },
    };
    const counts = statusBarCounts(snapshot, extra);
    const tooltip = statusBarTooltip(counts);
    assert.match(tooltip, /Plan: 1/);
    assert.match(tooltip, /Interview: 1/);
    assert.match(tooltip, /SPEC: 0/);
    assert.match(tooltip, /Workflow confirm: 0/);
    assert.match(tooltip, /Running: 1/);
    assert.equal(containsSecret(tooltip), false);
    assert.equal(containsSecret(statusBarModel(snapshot, extra).text), false);
    assert.doesNotMatch(tooltip, /https?:\/\//);
    assert.doesNotMatch(tooltip, /Bearer /);
    assert.doesNotMatch(tooltip, /token/i);
  });

  it('tc_5334_waiting_jump_plan', () => {
    // TC-5334 / UX-5336, UX-5341
    const none = sampleSnapshot();
    none.graph = { phase: 'execute' };
    none.turn = { state: 'idle', conversation_id: 'conv-idle' };
    none.session.conversations = [{ id: 'conv-idle', title: 'Idle', running: false }];
    none.session.workspaces = [{ path: '/home/me/alpha', name: 'alpha', current: true, available: true, conversations: [] }];
    assert.equal(waitingJumpPlan(none, {}, { fromStatusBar: true, waitingJump: true }).kind, 'focus');

    const one = sampleSnapshot();
    one.session.workspaces = [one.session.workspaces[0]];
    const jump = waitingJumpPlan(one, {}, { waitingJump: true, fromStatusBar: true });
    assert.equal(jump.kind, 'jump');
    assert.equal(jump.item.id, 'conv-wait');

    const two = sampleSnapshot();
    const extra = {
      '/home/me/beta': {
        turn: { state: 'awaiting_spec_review', conversation_id: 'conv-b-wait' },
        graph: { phase: 'awaiting_spec_review' },
        session: { conversation_id: 'conv-b-wait' },
      },
    };
    const pick = waitingJumpPlan(two, extra, { waitingJump: true, fromStatusBar: true });
    assert.equal(pick.kind, 'quickPick');
    assert.ok(pick.items.length >= 2);
  });

  it('tc_5335_waiting_priority_sort', () => {
    // TC-5335 / UX-5337, UX-5338
    const snapshot = sampleSnapshot();
    const extra = {
      '/home/me/beta': {
        turn: { state: 'awaiting_spec_review', conversation_id: 'conv-b-wait' },
        graph: { phase: 'awaiting_spec_review' },
        session: { conversation_id: 'conv-b-wait' },
      },
    };
    const sections = worktreeSections(snapshot, extra);
    assert.equal(sections.groups[0].path, '/home/me/alpha');
    assert.equal(sections.groups[1].path, '/home/me/beta');
    assert.equal(sections.groups[2].path, '/home/me/gamma');
    assert.deepEqual(sections.groups[0].conversations.map((item) => item.id), [
      'conv-wait',
      'conv-run',
      'conv-idle',
    ]);
    assert.deepEqual(sections.groups[1].conversations.map((item) => item.id), [
      'conv-b-wait',
      'conv-b-idle',
    ]);
    assert.equal(sections.groups[0].conversations[0].waiting, true);
    assert.equal(sections.groups[0].conversations[1].waiting, false);
  });

  it('tc_5336_waiting_row_dom', () => {
    // TC-5336 / UX-5339
    const sidebar = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    const css = fs.readFileSync(path.join(root, 'media', 'sidebar.css'), 'utf8');
    assert.match(sidebar, /conversation-waiting/);
    assert.match(sidebar, /conversation-waiting-icon/);
    assert.match(sidebar, /createElement\('span'\)/);
    assert.match(sidebar, /textContent = conversation\.waitingIcon/);
    assert.equal(sidebar.includes('innerHTML'), false);
    assert.equal(sidebar.includes('insertAdjacentHTML'), false);
    assert.match(css, /\.conversation-row\.conversation-waiting/);
    assert.match(css, /\.conversation-list\s*\{[^}]*gap:\s*5px/);
    assert.match(css, /\.conversation-list\s*\{[^}]*overflow-x:\s*hidden/);
    assert.match(css, /\.conversation-row\s*\{[^}]*border:\s*1px solid var\(--border\)/);
    assert.match(css, /\.conversation-row\s*\{[^}]*border-radius:\s*6px/);
    assert.match(css, /\.conversation-row\.scope-active\s*\{[^}]*border-color:\s*var\(--blue\)/);
    assert.match(css, /\.conversation-row\.conversation-waiting\s*\{[^}]*border-color:\s*var\(--amber\)/);
  });

  it('tc_5337_quick_pick_order', () => {
    // TC-5337 / FR-5340
    const snapshot = sampleSnapshot();
    const extra = {
      '/home/me/beta': {
        turn: { state: 'awaiting_spec_review', conversation_id: 'conv-b-wait' },
        graph: { phase: 'awaiting_spec_review' },
        session: { conversation_id: 'conv-b-wait' },
      },
    };
    const items = conversationPickItems(snapshot, extra);
    assert.deepEqual(items.map((item) => item.id), [
      'conv-wait',
      'conv-b-wait',
      'conv-run',
      'conv-idle',
      'conv-b-idle',
      'conv-g1',
    ]);
    assert.equal(items[0].description.indexOf('alpha') !== -1, true);
    assert.equal(items[1].description.indexOf('beta') !== -1, true);
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.match(extension, /showQuickPick/);
    assert.match(extension, /switchConversation/);
    assert.match(extension, /dmuxai\.goToWaiting/);
  });

  it('tc_5338_send_selection_contributions', () => {
    // TC-5338 / FR-5342
    const manifest = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
    const command = manifest.contributes.commands.find((item) => item.command === 'dmuxai.sendSelection');
    assert.equal(command.title, 'DmuxAI: Send Selection to DmuxAI');
    const menu = manifest.contributes.menus['editor/context'].find((item) => item.command === 'dmuxai.sendSelection');
    assert.equal(menu.when, 'editorTextFocus');
    const go = manifest.contributes.commands.find((item) => item.command === 'dmuxai.goToWaiting');
    assert.equal(go.title, 'DmuxAI: Go to waiting conversation');
  });

  it('tc_5339_selection_reference_format', () => {
    // TC-5339 / FR-5343
    const roots = ['/home/me/proj'];
    const multi = formatEditorSelections({
      scheme: 'file',
      fsPath: '/home/me/proj/src/app.rs',
      workspaceRoots: roots,
      selections: [{ start: { line: 9, character: 2 }, end: { line: 19, character: 4 } }],
    });
    assert.equal(multi.ok, true);
    assert.equal(multi.text, '@src/app.rs#L10-20');

    const single = formatEditorSelections({
      scheme: 'file',
      fsPath: '/home/me/proj/src/app.rs',
      workspaceRoots: roots,
      selections: [{ start: { line: 9, character: 0 }, end: { line: 9, character: 8 } }],
    });
    assert.equal(single.text, '@src/app.rs#L10');

    const caret = formatEditorSelections({
      scheme: 'file',
      fsPath: '/home/me/proj/src/app.rs',
      workspaceRoots: roots,
      selections: [{ start: { line: 9, character: 3 }, end: { line: 9, character: 3 } }],
    });
    assert.equal(caret.text, '@src/app.rs#L10');

    const boundary = formatEditorSelections({
      scheme: 'file',
      fsPath: '/home/me/proj/src/app.rs',
      workspaceRoots: roots,
      selections: [{ start: { line: 9, character: 0 }, end: { line: 20, character: 0 } }],
    });
    assert.equal(boundary.text, '@src/app.rs#L10-20');

    const multiCursor = formatEditorSelections({
      scheme: 'file',
      fsPath: '/home/me/proj/src/app.rs',
      workspaceRoots: roots,
      selections: [
        { start: { line: 9, character: 0 }, end: { line: 9, character: 1 } },
        { start: { line: 11, character: 0 }, end: { line: 12, character: 2 } },
      ],
    });
    assert.equal(multiCursor.text, '@src/app.rs#L10 @src/app.rs#L12-13');
  });

  it('tc_5340_selection_paths_and_wsl', () => {
    // TC-5340 / UX-5344, INT-5345
    const untitled = formatEditorSelections({
      scheme: 'untitled',
      untitled: true,
      fsPath: 'Untitled-1',
      workspaceRoots: ['/home/me/proj'],
      selections: [{ start: { line: 0, character: 0 }, end: { line: 0, character: 0 } }],
    });
    assert.equal(untitled.ok, false);
    assert.equal(untitled.error, UNTITLED_WARNING);

    const outside = formatEditorSelections({
      scheme: 'file',
      fsPath: '/tmp/other/src/app.rs',
      workspaceRoots: ['/home/me/proj'],
      selections: [{ start: { line: 0, character: 0 }, end: { line: 0, character: 0 } }],
    });
    assert.equal(outside.ok, false);
    assert.equal(outside.error, OUTSIDE_WARNING);

    const dotted = formatEditorSelections({
      scheme: 'file',
      fsPath: '/home/me/proj/a..b.rs',
      workspaceRoots: ['/home/me/proj'],
      selections: [{ start: { line: 9, character: 0 }, end: { line: 9, character: 4 } }],
    });
    assert.equal(dotted.ok, true);
    assert.equal(dotted.text, '@a..b.rs#L10');
    assert.equal(relativeWorkspacePath('/home/me/proj/a..b.rs', ['/home/me/proj']), 'a..b.rs');

    const escaped = formatEditorSelections({
      scheme: 'file',
      fsPath: '/home/me/proj/../outside.rs',
      workspaceRoots: ['/home/me/proj'],
      selections: [{ start: { line: 0, character: 0 }, end: { line: 0, character: 0 } }],
    });
    assert.equal(escaped.ok, false);
    assert.equal(escaped.error, OUTSIDE_WARNING);
    assert.equal(relativeWorkspacePath('/home/me/proj/../outside.rs', ['/home/me/proj']), '');

    assert.equal(
      relativeWorkspacePath('\\\\wsl.localhost\\Ubuntu\\home\\me\\proj\\src\\app.rs', ['/home/me/proj']),
      'src/app.rs'
    );
    assert.equal(
      relativeWorkspacePath('\\\\wsl$\\Ubuntu\\home\\me\\proj\\src\\app.rs', ['\\\\wsl$\\Ubuntu\\home\\me\\proj']),
      'src/app.rs'
    );
    assert.equal(
      relativeWorkspacePath('C:\\Users\\me\\proj\\src\\app.rs', ['C:\\Users\\me\\proj']),
      'src/app.rs'
    );
    assert.equal(
      relativeWorkspacePath('/mnt/c/Users/me/proj/src/app.rs', ['C:\\Users\\me\\proj']),
      'src/app.rs'
    );
    const wsl = formatEditorSelections({
      scheme: 'file',
      fsPath: '\\\\wsl.localhost\\Ubuntu\\home\\me\\proj\\src\\app.rs',
      workspaceRoots: ['/home/me/proj'],
      selections: [{ start: { line: 9, character: 0 }, end: { line: 19, character: 4 } }],
    });
    assert.equal(wsl.text, '@src/app.rs#L10-20');
  });

  it('tc_5341_insert_composer_text', () => {
    // TC-5341 / UX-5346, INT-5347
    const inserted = insertComposerSnippet('hello', 5, 5, '@src/app.rs#L10');
    assert.equal(inserted.value, 'hello @src/app.rs#L10');
    const kept = insertComposerSnippet('keep this', 4, 4, '@src/app.rs#L10-20');
    assert.equal(kept.value.indexOf('keep') !== -1, true);
    assert.equal(kept.value.indexOf('this') !== -1, true);
    assert.equal(kept.value.indexOf('@src/app.rs#L10-20') !== -1, true);

    const sidebar = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.match(sidebar, /insertComposerText/);
    assert.match(sidebar, /message\.type === 'insertComposerText'/);
    assert.doesNotMatch(sidebar, /insertComposerText[\s\S]{0,200}sendComposer/);
    assert.match(extension, /type: 'insertComposerText'/);
    assert.match(extension, /pendingChatMessages/);
    assert.match(extension, /pendingOrphanMessages/);
    assert.match(extension, /markWebviewReady/);
    assert.match(extension, /focusComposer/);
  });

  it('tc_5342_parse_at_path_line_ref', () => {
    // TC-5342 / FR-5348
    assert.deepEqual(parseFileRef('@src/app.rs#L10-20'), {
      path: 'src/app.rs',
      raw: '@src/app.rs#L10-20',
      line: 10,
      endLine: 20,
    });
    assert.deepEqual(parseFileRef('@src/app.rs#L10'), {
      path: 'src/app.rs',
      raw: '@src/app.rs#L10',
      line: 10,
    });
    assert.deepEqual(parseFileRef('src/main.rs:42'), {
      path: 'src/main.rs',
      raw: 'src/main.rs:42',
      line: 42,
    });
    const links = tokenizeFileLinks('see @src/app.rs#L10-20 please').filter((part) => part.type === 'link');
    assert.equal(links.length, 1);
    assert.equal(links[0].path, 'src/app.rs');
    assert.equal(links[0].line, 10);
  });

  it('tc_5343_dom_security_and_regression_guards', () => {
    // TC-5343 / NFR-5349, NFR-5350
    const files = [
      'extension.js',
      'lib/statusBar.js',
      'lib/selectionRef.js',
      'lib/sidebarView.js',
      'lib/fileLinks.js',
      'media/sidebar.js',
    ];
    files.forEach(function (relative) {
      const source = fs.readFileSync(path.join(root, relative), 'utf8');
      assert.equal(source.includes('innerHTML'), false, relative);
      assert.equal(source.includes('insertAdjacentHTML'), false, relative);
      assert.equal(source.includes('outerHTML'), false, relative);
    });
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.match(html, /Content-Security-Policy/);
    assert.match(html, /default-src 'none'/);
    const manifest = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
    assert.equal(manifest.engines.vscode, '^1.85.0');
    const statusBar = fs.readFileSync(path.join(root, 'lib', 'statusBar.js'), 'utf8');
    assert.doesNotMatch(statusBar, /dashboardToken|baseUrl|Authorization/);
    const session = fs.readFileSync(path.join(root, 'lib', 'session.js'), 'utf8');
    assert.match(session, /\/api\/state/);
    assert.doesNotMatch(session, /\/api\/herdr/);
    const slash = fs.readFileSync(path.join(root, 'lib', 'slashPalette.js'), 'utf8');
    assert.match(slash, /renderWorkflowConfirm/);
    const gate = fs.readFileSync(path.join(root, 'lib', 'gateUx.js'), 'utf8');
    assert.match(gate, /routeComposerSend/);
    const attachments = fs.readFileSync(path.join(root, 'media', 'composerAttachments.js'), 'utf8');
    assert.match(attachments, /createPendingStore/);
    const mcp = fs.readFileSync(path.join(repo, 'src', 'mcp_server.rs'), 'utf8');
    assert.equal(mcp.includes('sendSelection'), false);
    const workflows = fs.readdirSync(path.join(repo, '.github', 'workflows'));
    assert.ok(workflows.length > 0);
  });
});
