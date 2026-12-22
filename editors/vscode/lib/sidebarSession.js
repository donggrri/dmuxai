'use strict';

// UX-5019: shared Worktrees/Chat view models from one dashboard snapshot.

const { transcriptLines, planGate, specReviewGate, interviewGate } = require('./session');
const { tokenizeFileLinks, linkOptionsForSnapshot } = require('./fileLinks');
const { phaseStepper } = require('./phaseStepper');
const { conversationTree, scopedChat } = require('./conversationTree');
const { reconcileScope } = require('./fullViewPanel');
const { buildChangedFilesView } = require('./changedFiles');
const {
  chatViewModel,
  worktreesViewModel,
  errorBannerModel,
  conversationSwitchPlan,
  worktreeSwitchPlan,
  newConversationPlan,
  worktreeGroups,
} = require('./sidebarView');

function withFileLinks(messages, linkOptions) {
  return (messages || []).map(function (message) {
    return Object.assign({}, message, {
      segments: tokenizeFileLinks(message.content || '', linkOptions),
    });
  });
}

function withPlanLinks(plan, linkOptions) {
  if (!plan) {
    return null;
  }
  return Object.assign({}, plan, {
    segments: tokenizeFileLinks(plan.text || '', linkOptions),
  });
}

function graphChrome(snapshot, selection, changes, linkOptions) {
  const scope = reconcileScope(selection, snapshot);
  const scoped = scopedChat(snapshot, scope);
  const linked = buildChangedFilesView({
    messages: withFileLinks(scoped.messages, linkOptions),
    changes: changes,
    conversationId: scope.conversationId,
  });
  return {
    phaseStepper: phaseStepper(snapshot),
    conversationTree: conversationTree(snapshot, scope),
    selection: {
      conversationId: scope.conversationId,
      stepId: scope.stepId,
      scope: scope.stepId ? 'step' : 'main',
    },
    scopedTranscript: linked.transcript,
    stepChangedFiles: scoped.changedFiles,
    streaming: scoped.streaming,
  };
}

function sharedViews(options) {
  const snapshot = options && options.snapshot;
  const extras = { extraSnapshots: options && options.extraSnapshots };
  const session = snapshot && snapshot.session;
  const error = (options && options.error) || '';
  const banner = errorBannerModel(error);
  const chatBits = chatViewModel(snapshot, extras);
  const worktreeBits = worktreesViewModel(snapshot, extras);
  const linkOptions = linkOptionsForSnapshot(snapshot, snapshot && snapshot.workspace);
  const linked = buildChangedFilesView({
    messages: withFileLinks(transcriptLines(snapshot), linkOptions),
    changes: options && options.changes,
    conversationId: (session && session.conversation_id) || '',
  });
  const transcript = linked.transcript;
  const changedFiles = linked.summary;
  const chrome = graphChrome(snapshot, options && options.selection, options && options.changes, linkOptions);
  const plan = withPlanLinks(planGate(snapshot), linkOptions);
  const specReview = withPlanLinks(specReviewGate(snapshot, options && options.specReview), linkOptions);
  const interview = interviewGate(snapshot, options && options.interview);
  return {
    chat: {
      status: (options && options.status) || '',
      error: banner.hidden ? '' : banner.text,
      bannerHidden: banner.hidden,
      transcript: transcript,
      changedFiles: changedFiles,
      agents: (session && session.agents) || [],
      selectedAgent: session && session.selected_agent,
      plan: plan,
      specReview: specReview,
      interview: interview,
      currentWorktree: chatBits.currentWorktree,
      badges: chatBits.badges,
      graphBar: chatBits.graphBar,
      phaseStepper: chrome.phaseStepper,
      conversationTree: chrome.conversationTree,
      selection: chrome.selection,
      scopedTranscript: chrome.scopedTranscript,
      stepChangedFiles: chrome.stepChangedFiles,
      streaming: chrome.streaming,
      conversationId: session && session.conversation_id,
      workflowEnabled: !!(session && session.workflow_enabled),
      pendingWorkflowConfirm: !!(session && session.pending_workflow_confirm),
      commands: (session && session.commands) || [],
      wslOnboarding: (options && options.wslOnboarding) || { visible: false },
      notice: (options && options.notice) || '',
    },
    worktrees: {
      status: (options && options.status) || '',
      error: banner.hidden ? '' : banner.text,
      bannerHidden: banner.hidden,
      worktrees: worktreeBits.worktrees,
      conversationId: session && session.conversation_id,
      wslOnboarding: (options && options.wslOnboarding) || { visible: false },
      notice: (options && options.notice) || '',
    },
    unified: {
      status: (options && options.status) || '',
      error: banner.hidden ? '' : banner.text,
      bannerHidden: banner.hidden,
      wslOnboarding: (options && options.wslOnboarding) || { visible: false },
      notice: (options && options.notice) || '',
      transcript: transcript,
      changedFiles: changedFiles,
      agents: (session && session.agents) || [],
      selectedAgent: session && session.selected_agent,
      plan: plan,
      specReview: specReview,
      interview: interview,
      currentWorktree: chatBits.currentWorktree,
      badges: chatBits.badges,
      graphBar: chatBits.graphBar,
      phaseStepper: chrome.phaseStepper,
      conversationTree: chrome.conversationTree,
      selection: chrome.selection,
      scopedTranscript: chrome.scopedTranscript,
      stepChangedFiles: chrome.stepChangedFiles,
      streaming: chrome.streaming,
      workflowEnabled: !!(session && session.workflow_enabled),
      pendingWorkflowConfirm: !!(session && session.pending_workflow_confirm),
      commands: (session && session.commands) || [],
      worktrees: worktreeBits.worktrees,
      conversationId: session && session.conversation_id,
      workItems: (options && options.workItems) || { items: [], launchAllowed: true },
    },
  };
}

function findGroup(snapshot, path) {
  return worktreeGroups(snapshot).find(function (group) {
    return group.path === path;
  }) || null;
}

function planWorktreeMessage(snapshot, message) {
  const group = findGroup(snapshot, message && message.path) || {
    path: message && message.path,
    current: Boolean(message && message.current),
    available: !(message && message.available === false),
  };
  if (!message || !message.type) {
    return { ok: false, error: 'Message is missing.' };
  }
  if (message.type === 'switchWorktree') {
    return worktreeSwitchPlan(group);
  }
  if (message.type === 'switchConversation') {
    return conversationSwitchPlan(group, { id: message.id });
  }
  if (message.type === 'newConversation') {
    return newConversationPlan({ current: true });
  }
  if (message.type === 'newInWorktree') {
    return newConversationPlan(group);
  }
  return { ok: false, error: 'Unknown worktree action.' };
}

function viewsAfterSnapshot(beforeSnapshot, afterSnapshot, extras) {
  return {
    before: sharedViews({ snapshot: beforeSnapshot, extraSnapshots: extras && extras.extraSnapshots, status: 'Attached' }),
    after: sharedViews({ snapshot: afterSnapshot, extraSnapshots: extras && extras.extraSnapshots, status: 'Attached' }),
  };
}

module.exports = {
  sharedViews,
  findGroup,
  planWorktreeMessage,
  viewsAfterSnapshot,
};
