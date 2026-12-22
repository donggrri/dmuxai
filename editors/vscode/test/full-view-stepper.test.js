'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');

const root = path.join(__dirname, '..');
const repo = path.join(root, '..', '..');
const { agentLabel, phaseStepper } = require('../lib/phaseStepper');
const {
  conversationTree,
  defaultSubtasksCollapsed,
  readStepChangedFiles,
  scopedChat,
} = require('../lib/conversationTree');
const {
  FULL_VIEW_BUTTON_LABEL,
  FULL_VIEW_COMMAND,
  createScopeState,
  reconcileScope,
  reduceScope,
  viewTargets,
} = require('../lib/fullViewPanel');
const { sharedViews } = require('../lib/sidebarSession');

const RUNNING_TEXT = '✓ 인터뷰·SPEC › ✓ 계획 › ● 구현 · opencode › ○ 테스트 › ○ 리뷰';
const WAITING_TEXT = '✓ 인터뷰·SPEC › ◐ 계획 › ○ 구현 › ○ 테스트 › ○ 리뷰';

function graphSnapshot(overrides) {
  const extra = overrides || {};
  const log = extra.log || ['editing sidebar', 'still writing'];
  return {
    workspace: 'repo',
    session: {
      conversation_id: 'conv-1',
      transcript: extra.transcript || [
        { id: 'm1', role: 'user', content: 'Add a full view panel' },
        { id: 'm2', role: 'agent', agent: 'cursor-agent', content: 'SPEC confirmed' },
        { id: 'm3', role: 'user', content: 'Implement the panel' },
        { id: 'm4', role: 'agent', agent: 'opencode', content: 'editing sidebar' },
        { id: 'm5', role: 'agent', agent: 'opencode', content: 'extra step note', step_id: 'step-1', streaming: true },
      ],
    },
    graph: {
      id: 'run-1',
      phase: extra.phase || 'active',
      current_nodes: extra.currentNodes || ['step-1'],
      nodes: extra.nodes || [
        {
          id: 'spec-1',
          role: 'spec',
          status: 'completed',
          runner: 'cursor-agent',
          job: 'Write the SPEC',
          detail: { log_tail: ['spec draft'], changed_files: [] },
        },
        {
          id: 'step-1',
          role: 'implement',
          status: extra.implementStatus || 'running',
          runner: 'opencode',
          job: 'Implement the panel',
          detail: {
            log_tail: log,
            changed_files: extra.changedFiles || ['editors/vscode/media/sidebar.js'],
          },
        },
        {
          id: 'test-1',
          role: 'test',
          status: 'pending',
          runner: 'agy',
          job: 'Run tests',
          detail: { log_tail: [], changed_files: [] },
        },
        {
          id: 'review-1',
          role: 'review',
          status: 'pending',
          runner: 'agent',
          job: 'Review the diff',
          detail: { log_tail: [], changed_files: [] },
        },
      ],
    },
    step_changes: extra.stepChanges,
  };
}

describe('cursor full view, phase stepper, and conversation tree', () => {
  it('tc_5150_full_view_command_syncs_sidebar_and_panel', () => {
    // TC-5150 / UX-5150 / NFR-5155
    const manifest = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
    const commands = manifest.contributes.commands.map((item) => item.command);
    assert.ok(commands.includes(FULL_VIEW_COMMAND));
    assert.ok(commands.includes('dmuxai.openPanel'));
    assert.ok(manifest.activationEvents.includes('onCommand:' + FULL_VIEW_COMMAND));
    const fullView = manifest.contributes.commands.find((item) => item.command === FULL_VIEW_COMMAND);
    assert.equal(fullView.title, 'DmuxAI: Open full view');

    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.match(html, /id="openFullView"/);
    assert.ok(html.includes(FULL_VIEW_BUTTON_LABEL));
    assert.match(script, /getElementById\('openFullView'\)/);
    assert.match(script, /type: 'openFullView'/);
    assert.match(extension, /dmuxai\.openFullView/);
    assert.match(extension, /message\.type === 'openFullView'/);
    assert.match(extension, /this\.openPanel\(\)/);
    assert.match(extension, /createWebviewPanel/);
    assert.match(extension, /const payload = \{ type: 'view', view: views\.unified \}/);
    assert.match(extension, /this\.chatView\.webview\.postMessage\(payload\)/);
    assert.match(extension, /this\.panel\.webview\.postMessage\(payload\)/);
    assert.match(extension, /reduceScope/);
    assert.deepEqual(viewTargets({ sidebar: true, panel: true }), ['sidebar', 'panel']);

    const snapshot = graphSnapshot();
    const selection = reduceScope(createScopeState(), { type: 'selectScope', stepId: 'step-1' }, snapshot);
    const sidebar = sharedViews({ snapshot, selection, status: 'Attached' });
    const panel = sharedViews({ snapshot, selection, status: 'Attached' });
    assert.deepEqual(sidebar.unified.selection, panel.unified.selection);
    assert.deepEqual(sidebar.unified.scopedTranscript, panel.unified.scopedTranscript);
    assert.equal(sidebar.unified.selection.stepId, 'step-1');
    assert.equal(sidebar.chat.selection.stepId, panel.unified.selection.stepId);
  });

  it('tc_5151_phase_stepper_shows_agent_and_status', () => {
    // TC-5151 / UX-5151 — priority agents cursor-agent, agy, and opencode
    assert.equal(agentLabel('agent'), 'cursor-agent');
    assert.equal(agentLabel('cursor-agent'), 'cursor-agent');
    assert.equal(agentLabel('agy'), 'agy');
    assert.equal(agentLabel('opencode'), 'opencode');

    const stepper = phaseStepper(graphSnapshot());
    assert.equal(stepper.visible, true);
    assert.equal(stepper.text, RUNNING_TEXT);
    assert.deepEqual(stepper.phases.map((phase) => phase.status), [
      'completed',
      'completed',
      'running',
      'pending',
      'pending',
    ]);
    const implement = stepper.phases[2];
    assert.equal(implement.agent, 'opencode');
    assert.equal(implement.glyph, '●');
    assert.equal(implement.current, true);
    assert.equal(implement.scope, 'step');
    assert.equal(implement.stepId, 'step-1');
    assert.equal(stepper.phases[3].agent, 'agy');
    assert.equal(stepper.phases[4].agent, 'cursor-agent');
    assert.equal(stepper.phases[0].scope, 'main');
    assert.equal(stepper.phases[1].scope, 'main');
    assert.equal(stepper.compact.text, '● 3/5 구현');

    const waiting = phaseStepper({
      session: { conversation_id: 'conv-1', transcript: [] },
      graph: { phase: 'awaiting_interview', nodes: [] },
    });
    assert.equal(waiting.phases[0].status, 'waiting');
    assert.equal(waiting.phases[0].statusLabel, '사람 대기');
    assert.equal(waiting.phases[0].glyph, '◐');
    assert.equal(waiting.compact.text, '◐ 1/5 인터뷰·SPEC');
  });

  it('tc_5152_narrow_sidebar_compact_phase_badge', () => {
    // TC-5152 / UX-5152
    const waiting = phaseStepper({
      session: { conversation_id: 'conv-1', transcript: [] },
      graph: { phase: 'awaiting_approval', nodes: [], approval: { rev: 1, steps: [] } },
    });
    assert.equal(waiting.text, WAITING_TEXT);
    assert.equal(waiting.compact.text, '◐ 2/5 계획');
    assert.equal(waiting.compact.index, 2);
    assert.equal(waiting.compact.total, 5);
    assert.equal(defaultSubtasksCollapsed(true), true);
    assert.equal(defaultSubtasksCollapsed(false), false);

    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    const css = fs.readFileSync(path.join(root, 'media', 'sidebar.css'), 'utf8');
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(html, /id="phaseBadge"/);
    assert.match(html, /id="phaseStepper"/);
    assert.match(css, /\.layout-narrow \.phase-stepper/);
    assert.match(css, /\.layout-wide \.phase-badge/);
    assert.match(css, /\.subtask-list\.collapsed/);
    assert.match(script, /function subtasksCollapsed/);
    assert.match(script, /return isNarrow\(\)/);
    assert.match(script, /className = 'phase-pill/);
    assert.match(script, /subtask-toggle/);
    assert.match(script, /aria-expanded/);
  });

  it('tc_5153_conversation_tree_main_and_subtasks', () => {
    // TC-5153 / FR-5153
    const snapshot = graphSnapshot();
    const tree = conversationTree(snapshot, { conversationId: 'conv-1', stepId: '' });
    assert.equal(tree.conversationId, 'conv-1');
    assert.equal(tree.hasSubtasks, true);
    assert.equal(tree.collapsible, true);
    assert.deepEqual(tree.byId['conv-1'].children.map((child) => [child.title, child.marker, child.agent]), [
      ['step-1 구현', '●', 'opencode'],
      ['test-1 테스트', '○', 'agy'],
      ['review-1 리뷰', '○', 'cursor-agent'],
    ]);
    assert.equal(tree.byId['conv-2'], undefined);
    assert.equal(tree.byId['conv-1'].children.some((child) => child.id === 'spec-1'), false);

    const plain = {
      session: {
        conversation_id: 'conv-plain',
        transcript: [{ id: 'u', role: 'user', content: 'hello' }],
      },
      graph: null,
    };
    const plainTree = conversationTree(plain, {});
    assert.equal(plainTree.hasSubtasks, false);
    assert.equal(plainTree.collapsible, false);
    assert.deepEqual(plainTree.byId['conv-plain'].children, []);
    assert.equal(phaseStepper(plain).visible, false);
    const plainChat = scopedChat(plain, {});
    assert.equal(plainChat.scope, 'main');
    assert.deepEqual(plainChat.messages.map((message) => message.content), ['hello']);
    assert.equal(plainChat.changedFiles, null);

    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(script, /hasSubtasks/);
    assert.match(script, /agent-badge/);
    assert.match(script, /type: 'selectScope'/);
  });

  it('tc_5154_scoped_chat_main_versus_step_stream', () => {
    // TC-5154 / FR-5154
    const first = graphSnapshot({ log: ['editing sidebar'] });
    const main = scopedChat(first, { stepId: '' });
    assert.equal(main.scope, 'main');
    assert.deepEqual(main.messages.map((message) => message.content), [
      'Add a full view panel',
      'SPEC confirmed',
    ]);
    assert.equal(main.changedFiles, null);
    assert.equal(main.messages.some((message) => message.content === 'editing sidebar'), false);
    assert.equal(main.messages.some((message) => message.content === 'Implement the panel'), false);

    const step = scopedChat(first, { stepId: 'step-1' });
    assert.equal(step.scope, 'step-1');
    assert.equal(step.messages[0].kind, 'directive');
    assert.equal(step.messages[0].content, 'Implement the panel');
    assert.equal(step.messages[1].kind, 'log');
    assert.equal(step.messages[1].agent, 'opencode');
    assert.equal(step.messages[1].content, 'editing sidebar');
    assert.equal(step.messages[1].streaming, true);
    assert.equal(step.streaming, true);
    assert.equal(step.messages.some((message) => message.content === 'SPEC confirmed'), false);
    assert.equal(step.messages.some((message) => message.content === 'extra step note'), true);

    const second = graphSnapshot({ log: ['editing sidebar', 'still writing'] });
    const live = scopedChat(second, { stepId: 'step-1' });
    const logs = live.messages.filter((message) => message.kind === 'log');
    assert.deepEqual(logs.map((message) => message.content), ['editing sidebar', 'still writing']);
    assert.equal(logs[0].streaming, false);
    assert.equal(logs[1].streaming, true);
    assert.equal(live.streaming, true);
    const stillMain = scopedChat(second, {});
    assert.equal(stillMain.messages.some((message) => message.content === 'still writing'), false);

    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(script, /scopedTranscript/);
    assert.match(script, /classList\.add\('streaming'\)/);
    assert.match(script, /stepScope \|\| !view\.plan/);
  });

  it('tc_5155_changed_files_slot_and_safe_dom', () => {
    // TC-5155 / FR-5154 / NFR-5155
    const node = graphSnapshot().graph.nodes[1];
    const fromDetail = readStepChangedFiles(node, {});
    assert.equal(fromDetail.slot, 'changed-files');
    assert.equal(fromDetail.source, 'node-detail');
    assert.deepEqual(fromDetail.files, [{ path: 'editors/vscode/media/sidebar.js' }]);

    const from517 = readStepChangedFiles(node, {
      step_changes: {
        'step-1': [{ path: 'editors/vscode/lib/phaseStepper.js', additions: 4, deletions: 1 }],
      },
    });
    assert.equal(from517.source, 'step-changes');
    assert.deepEqual(from517.files, [{
      path: 'editors/vscode/lib/phaseStepper.js',
      additions: 4,
      deletions: 1,
    }]);
    const explicitEmpty = readStepChangedFiles(node, { step_changes: { 'step-1': [] } });
    assert.equal(explicitEmpty.source, 'step-changes');
    assert.deepEqual(explicitEmpty.files, []);

    const step = scopedChat(graphSnapshot({
      stepChanges: {
        'step-1': [{ path: 'editors/vscode/lib/conversationTree.js', additions: 2, deletions: 0 }],
      },
    }), { stepId: 'step-1' });
    assert.equal(step.changedFiles.source, 'step-changes');
    assert.equal(step.changedFiles.files[0].path, 'editors/vscode/lib/conversationTree.js');

    const failed = phaseStepper(graphSnapshot({ implementStatus: 'failed', phase: 'failed', log: ['boom'] }));
    assert.equal(failed.phases[2].status, 'failed');
    assert.equal(failed.phases[2].glyph, '!');
    assert.equal(failed.phases[2].text, '! 구현 · opencode');
    assert.equal(failed.compact.text, '! 3/5 구현');
    const failedChat = scopedChat(graphSnapshot({ implementStatus: 'failed', phase: 'failed', log: ['boom'] }), { stepId: 'step-1' });
    assert.equal(failedChat.messages[1].streaming, false);
    assert.equal(failedChat.streaming, false);

    const cancelled = phaseStepper(graphSnapshot({ phase: 'cancelled', implementStatus: 'running' }));
    assert.equal(cancelled.phases[2].status, 'failed');

    ['phaseStepper.js', 'conversationTree.js', 'fullViewPanel.js'].forEach((name) => {
      const source = fs.readFileSync(path.join(root, 'lib', name), 'utf8');
      assert.equal(source.includes('innerHTML'), false);
      assert.doesNotMatch(source, /\/home\/|\/Users\//);
    });
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(script, /function clearElement/);
    assert.match(script, /createElement\('button'\)/);
    assert.match(script, /변경 파일/);
    assert.match(script, /data-slot/);
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.doesNotMatch(extension, /registerTool|new MCP tool/);
  });

  it('tc_5156_phase_click_selects_step_and_isolates_conversations', () => {
    // TC-5156 / UX-5151 / FR-5153
    const snapshot = graphSnapshot();
    let state = reduceScope(createScopeState(), { type: 'selectPhase', phaseId: 'implement' }, snapshot);
    assert.equal(state.stepId, 'step-1');
    let view = sharedViews({ snapshot, selection: state, status: 'Attached' });
    assert.equal(view.unified.selection.scope, 'step');
    assert.equal(view.unified.scopedTranscript[0].content, 'Implement the panel');
    assert.equal(view.unified.conversationTree.byId['conv-1'].children[0].active, true);
    assert.equal(view.unified.conversationTree.byId['conv-other'], undefined);

    state = reduceScope(state, { type: 'selectPhase', phaseId: 'test' }, snapshot);
    assert.equal(state.stepId, 'test-1');
    view = sharedViews({ snapshot, selection: state, status: 'Attached' });
    assert.equal(view.unified.scopedTranscript[0].content, 'Run tests');
    assert.equal(view.unified.stepChangedFiles.stepId, 'test-1');
    assert.deepEqual(view.unified.stepChangedFiles.files, []);

    state = reduceScope(state, { type: 'selectPhase', phaseId: 'plan' }, snapshot);
    assert.equal(state.stepId, '');
    view = sharedViews({ snapshot, selection: state, status: 'Attached' });
    assert.equal(view.unified.selection.scope, 'main');
    assert.equal(view.unified.stepChangedFiles, null);
    assert.equal(view.unified.changedFiles.visible, false);
    assert.ok(view.unified.scopedTranscript.some((message) => message.content === 'SPEC confirmed'));

    state = reduceScope(createScopeState(), { type: 'selectScope', stepId: 'missing-step' }, snapshot);
    assert.equal(reconcileScope(state, snapshot).stepId, '');
    state = reduceScope({ conversationId: 'conv-1', stepId: 'step-1' }, { type: 'switchConversation', id: 'conv-2' }, snapshot);
    assert.equal(state.stepId, '');
    const moved = Object.assign({}, snapshot, {
      session: Object.assign({}, snapshot.session, { conversation_id: 'conv-2', transcript: [] }),
      graph: null,
    });
    const reconciled = reconcileScope({ conversationId: 'conv-1', stepId: 'step-1' }, moved);
    assert.equal(reconciled.conversationId, 'conv-2');
    assert.equal(reconciled.stepId, '');
    assert.equal(conversationTree(moved, reconciled).hasSubtasks, false);
  });

  function taggedGraphSnapshot(overrides) {
    const extra = overrides || {};
    const snapshot = graphSnapshot({
      log: extra.log || [],
      transcript: extra.transcript,
    });
    snapshot.graph.nodes.push({
      id: 'step-2',
      role: 'implement',
      status: extra.step2Status || 'pending',
      runner: 'agy',
      job: 'Implement the second slice',
      detail: { log_tail: extra.step2Log || [], changed_files: [] },
    });
    return snapshot;
  }

  it('tc_5202_step_view_shows_live_tool_and_agent_output', () => {
    // TC-5202 / UX-5202
    const first = taggedGraphSnapshot({
      transcript: [
        { id: 'm1', role: 'user', content: 'Add a full view panel' },
        { id: 'm2', role: 'system', content: 'Graph node step-1 via opencode model default', node_id: 'step-1' },
        { id: 'm3', role: 'user', content: 'DMUXAI_REPLAN implement the panel internals', node_id: 'step-1' },
        { id: 'm4', role: 'activity', content: '▸ read_file editors/vscode/lib/conversationTree.js', node_id: 'step-1' },
        { id: 'm5', role: 'agent', agent: 'opencode', content: 'Reading the tree helper', node_id: 'step-1', streaming: true },
      ],
    });
    const step = scopedChat(first, { stepId: 'step-1' });
    assert.equal(step.scope, 'step-1');
    assert.equal(step.messages.some((message) => message.content.indexOf('read_file') !== -1), true);
    assert.equal(step.messages.some((message) => message.content === 'Reading the tree helper'), true);
    assert.equal(step.messages.some((message) => message.content.indexOf('DMUXAI_REPLAN') !== -1), true);
    assert.equal(step.streaming, true);

    const second = taggedGraphSnapshot({
      transcript: first.session.transcript.concat([
        { id: 'm6', role: 'activity', content: '▸ run rg scopedChat', node_id: 'step-1' },
        { id: 'm7', role: 'agent', agent: 'opencode', content: 'Finished the tree helper', node_id: 'step-1' },
      ]),
    });
    const live = scopedChat(second, { stepId: 'step-1' });
    assert.equal(live.messages.some((message) => message.content.indexOf('run rg') !== -1), true);
    assert.equal(live.messages.some((message) => message.content === 'Finished the tree helper'), true);
    assert.equal(live.messages.some((message) => message.content === 'SPEC confirmed'), false);
  });

  it('tc_5203_main_chat_hides_step_execution_noise', () => {
    // TC-5203 / UX-5203
    const snapshot = taggedGraphSnapshot({
      transcript: [
        { id: 'm1', role: 'user', content: 'Add a full view panel' },
        { id: 'm2', role: 'agent', agent: 'cursor-agent', content: 'SPEC confirmed' },
        { id: 'm3', role: 'system', content: 'Graph node spec-1 via cursor-agent model default', node_id: 'spec-1' },
        { id: 'm4', role: 'agent', agent: 'cursor-agent', content: 'Wrote the SPEC', node_id: 'spec-1' },
        { id: 'm5', role: 'system', content: 'Graph node step-1 via opencode model default', node_id: 'step-1' },
        { id: 'm6', role: 'user', content: 'DMUXAI_REPLAN implement the panel internals', node_id: 'step-1' },
        { id: 'm7', role: 'activity', content: '▸ read_file editors/vscode/lib/conversationTree.js', node_id: 'step-1' },
        { id: 'm8', role: 'activity', content: '▸ run rg scopedChat', node_id: 'step-1' },
        { id: 'm9', role: 'agent', agent: 'opencode', content: 'Reading the tree helper', node_id: 'step-1' },
        { id: 'm10', role: 'system', content: 'Graph run completed.' },
      ],
    });
    const main = scopedChat(snapshot, { stepId: '' });
    const contents = main.messages.map((message) => message.content);
    assert.deepEqual(contents, [
      'Add a full view panel',
      'SPEC confirmed',
      'Graph node spec-1 via cursor-agent model default',
      'Wrote the SPEC',
      'Graph node step-1 via opencode model default',
      'Graph run completed.',
    ]);
    assert.equal(contents.some((content) => content.indexOf('DMUXAI_REPLAN') !== -1), false);
    assert.equal(contents.some((content) => content.indexOf('read_file') !== -1), false);
    assert.equal(contents.some((content) => content.indexOf('run rg') !== -1), false);
  });

  it('tc_5204_legacy_graph_node_marker_fallback', () => {
    // TC-5204 / FR-5204
    const snapshot = taggedGraphSnapshot({
      transcript: [
        { id: 'm1', role: 'user', content: 'Add a full view panel' },
        { id: 'm2', role: 'system', content: 'Graph node spec-1 via cursor-agent model default' },
        { id: 'm3', role: 'agent', agent: 'cursor-agent', content: 'Wrote the SPEC' },
        { id: 'm4', role: 'system', content: 'Graph node step-1 via opencode model default' },
        { id: 'm5', role: 'user', content: 'DMUXAI_REPLAN implement the panel internals' },
        { id: 'm6', role: 'system', content: '▸ read_file editors/vscode/lib/conversationTree.js' },
        { id: 'm7', role: 'agent', agent: 'opencode', content: 'Reading the tree helper' },
        { id: 'm8', role: 'system', content: 'Graph run completed.' },
      ],
    });
    const main = scopedChat(snapshot, {});
    const mainContents = main.messages.map((message) => message.content);
    assert.equal(mainContents.indexOf('Add a full view panel') !== -1, true);
    assert.equal(mainContents.indexOf('Wrote the SPEC') !== -1, true);
    assert.equal(mainContents.indexOf('Graph node step-1 via opencode model default') !== -1, true);
    assert.equal(mainContents.indexOf('Graph run completed.') !== -1, true);
    assert.equal(mainContents.indexOf('Reading the tree helper'), -1);
    assert.equal(mainContents.some((content) => content.indexOf('read_file') !== -1), false);

    const step = scopedChat(snapshot, { stepId: 'step-1' });
    assert.equal(step.messages.some((message) => message.content.indexOf('read_file') !== -1), true);
    assert.equal(step.messages.some((message) => message.content === 'Reading the tree helper'), true);
    assert.equal(step.messages.some((message) => message.content === 'Wrote the SPEC'), false);
  });

  it('tc_5205_step_switching_and_main_restore', () => {
    // TC-5205 / UX-5205
    const snapshot = taggedGraphSnapshot({
      step2Status: 'running',
      transcript: [
        { id: 'm1', role: 'user', content: 'Add a full view panel' },
        { id: 'm2', role: 'agent', agent: 'opencode', content: 'step-1 output', node_id: 'step-1' },
        { id: 'm3', role: 'activity', content: '▸ read_file step-1.js', node_id: 'step-1' },
        { id: 'm4', role: 'agent', agent: 'agy', content: 'step-2 output', node_id: 'step-2' },
        { id: 'm5', role: 'activity', content: '▸ run cargo test', node_id: 'test-1' },
        { id: 'm6', role: 'agent', agent: 'agy', content: 'test-1 output', node_id: 'test-1' },
      ],
    });
    const step1 = scopedChat(snapshot, { stepId: 'step-1' });
    assert.equal(step1.messages.some((message) => message.content === 'step-1 output'), true);
    assert.equal(step1.messages.some((message) => message.content === 'step-2 output'), false);
    assert.equal(step1.messages.some((message) => message.content === 'test-1 output'), false);

    const step2 = scopedChat(snapshot, { stepId: 'step-2' });
    assert.equal(step2.scope, 'step-2');
    assert.equal(step2.messages.some((message) => message.content === 'step-2 output'), true);
    assert.equal(step2.messages.some((message) => message.content === 'step-1 output'), false);

    const testStep = scopedChat(snapshot, { stepId: 'test-1' });
    assert.equal(testStep.messages.some((message) => message.content === 'test-1 output'), true);
    assert.equal(testStep.messages.some((message) => message.content.indexOf('cargo test') !== -1), true);
    assert.equal(testStep.messages.some((message) => message.content === 'step-1 output'), false);

    const main = scopedChat(snapshot, { stepId: '' });
    assert.equal(main.scope, 'main');
    assert.deepEqual(main.messages.map((message) => message.content), ['Add a full view panel']);

    const missing = scopedChat(snapshot, { stepId: 'missing-step' });
    assert.equal(missing.scope, 'main');
    assert.deepEqual(missing.messages.map((message) => message.content), ['Add a full view panel']);
  });

  it('tc_5206_no_innerhtml_or_new_mcp_tool', () => {
    // TC-5206 / NFR-5206
    ['phaseStepper.js', 'conversationTree.js', 'fullViewPanel.js'].forEach((name) => {
      const source = fs.readFileSync(path.join(root, 'lib', name), 'utf8');
      assert.equal(source.includes('innerHTML'), false);
      assert.doesNotMatch(source, /\/home\/|\/Users\//);
    });
    const mcp = fs.readFileSync(path.join(repo, 'src', 'mcp_server.rs'), 'utf8');
    assert.match(mcp, /"name": "todo_add"/);
    assert.doesNotMatch(mcp, /node_id_transcript|route_step_logs/);
    const workflows = fs.readdirSync(path.join(repo, '.github', 'workflows'));
    assert.ok(workflows.length > 0);
  });
});
