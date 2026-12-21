'use strict';

// UX-5150: one editor-tab full view and one sidebar share this scope state.

const { phaseStepper } = require('./phaseStepper');
const { listSubtasks } = require('./conversationTree');

const FULL_VIEW_COMMAND = 'dmuxai.openFullView';
const FULL_VIEW_TITLE = 'DmuxAI: Open full view';
const FULL_VIEW_BUTTON_LABEL = '↗ 넓게 보기';
const FULL_VIEW_MESSAGE = 'openFullView';
const FULL_VIEW_PANEL_TYPE = 'dmuxai.panel';

function createScopeState() {
  return { conversationId: '', stepId: '' };
}

function knownStep(snapshot, stepId) {
  if (!stepId) {
    return false;
  }
  return listSubtasks(snapshot).some(function (node) {
    return String(node.id) === String(stepId);
  });
}

function reduceScope(state, message, snapshot) {
  const current = state || createScopeState();
  const next = {
    conversationId: current.conversationId || '',
    stepId: current.stepId || '',
  };
  if (!message || !message.type) {
    return next;
  }
  if (
    message.type === 'switchConversation'
    || message.type === 'newConversation'
    || message.type === 'newInWorktree'
    || message.type === 'switchWorktree'
  ) {
    next.stepId = '';
    return next;
  }
  if (message.type === 'selectScope') {
    const raw = message.stepId == null ? '' : String(message.stepId);
    next.stepId = raw && raw !== 'main' ? raw : '';
    return next;
  }
  if (message.type === 'selectPhase') {
    const model = phaseStepper(snapshot);
    const phase = (model.phases || []).find(function (item) {
      return item.id === message.phaseId;
    });
    if (!phase || phase.scope !== 'step' || !phase.stepId) {
      next.stepId = '';
    } else {
      next.stepId = phase.stepId;
    }
    return next;
  }
  return next;
}

function reconcileScope(state, snapshot) {
  const current = state || createScopeState();
  const session = snapshot && snapshot.session;
  const turn = snapshot && snapshot.turn;
  const sessionId = session && session.conversation_id
    ? String(session.conversation_id)
    : (turn && turn.conversation_id ? String(turn.conversation_id) : '');
  let stepId = current.stepId || '';
  if (sessionId && current.conversationId && sessionId !== current.conversationId) {
    stepId = '';
  }
  if (stepId && !knownStep(snapshot, stepId)) {
    stepId = '';
  }
  return {
    conversationId: sessionId || current.conversationId || '',
    stepId: stepId,
  };
}

function viewTargets(hosts) {
  const targets = [];
  if (hosts && hosts.sidebar) {
    targets.push('sidebar');
  }
  if (hosts && hosts.panel) {
    targets.push('panel');
  }
  return targets;
}

module.exports = {
  FULL_VIEW_COMMAND,
  FULL_VIEW_TITLE,
  FULL_VIEW_BUTTON_LABEL,
  FULL_VIEW_MESSAGE,
  FULL_VIEW_PANEL_TYPE,
  createScopeState,
  reduceScope,
  reconcileScope,
  viewTargets,
};
