'use strict';

// UX-5019: shared Worktrees/Chat view models from one dashboard snapshot.

const { transcriptLines, planGate } = require('./session');
const {
  chatViewModel,
  worktreesViewModel,
  errorBannerModel,
  conversationSwitchPlan,
  worktreeSwitchPlan,
  newConversationPlan,
  worktreeGroups,
} = require('./sidebarView');

function sharedViews(options) {
  const snapshot = options && options.snapshot;
  const extras = { extraSnapshots: options && options.extraSnapshots };
  const session = snapshot && snapshot.session;
  const error = (options && options.error) || '';
  const banner = errorBannerModel(error);
  const chatBits = chatViewModel(snapshot, extras);
  const worktreeBits = worktreesViewModel(snapshot, extras);
  return {
    chat: {
      status: (options && options.status) || '',
      error: banner.hidden ? '' : banner.text,
      bannerHidden: banner.hidden,
      transcript: transcriptLines(snapshot),
      agents: (session && session.agents) || [],
      selectedAgent: session && session.selected_agent,
      plan: planGate(snapshot),
      currentWorktree: chatBits.currentWorktree,
      badges: chatBits.badges,
      graphBar: chatBits.graphBar,
      conversationId: session && session.conversation_id,
    },
    worktrees: {
      status: (options && options.status) || '',
      error: banner.hidden ? '' : banner.text,
      bannerHidden: banner.hidden,
      worktrees: worktreeBits.worktrees,
      conversationId: session && session.conversation_id,
    },
    unified: {
      status: (options && options.status) || '',
      error: banner.hidden ? '' : banner.text,
      bannerHidden: banner.hidden,
      transcript: transcriptLines(snapshot),
      agents: (session && session.agents) || [],
      selectedAgent: session && session.selected_agent,
      plan: planGate(snapshot),
      currentWorktree: chatBits.currentWorktree,
      badges: chatBits.badges,
      graphBar: chatBits.graphBar,
      worktrees: worktreeBits.worktrees,
      conversationId: session && session.conversation_id,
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
