'use strict';

// UX-5015..UX-5018: pure sidebar view helpers. No vscode dependency.

const ACTION_ERROR_TIMEOUT_MS = 9000;
const RAIL_BREAKPOINT_PX = 480;
const RAIL_WIDTH_PX = 240;

function layoutForWidth(width) {
  const value = Number(width) || 0;
  const wide = value >= RAIL_BREAKPOINT_PX;
  return {
    width: value,
    mode: wide ? 'wide' : 'narrow',
    railDefaultOpen: wide,
    railWidthPx: RAIL_WIDTH_PX,
    breakpointPx: RAIL_BREAKPOINT_PX,
  };
}

function sessionOf(snapshot) {
  return (snapshot && snapshot.session) || null;
}

function awaitingPhase(snapshot) {
  if (!snapshot) {
    return '';
  }
  const turn = snapshot.turn && snapshot.turn.state;
  const phase = snapshot.graph && snapshot.graph.phase;
  const states = [turn, phase];
  if (states.indexOf('awaiting_spec_review') !== -1) {
    return 'awaiting_spec_review';
  }
  if (states.indexOf('awaiting_interview') !== -1 || states.indexOf('interviewing') !== -1) {
    return 'awaiting_interview';
  }
  if (states.indexOf('awaiting_approval') !== -1) {
    return 'awaiting_approval';
  }
  return '';
}

function snapshotAwaitsApproval(snapshot) {
  return awaitingPhase(snapshot) === 'awaiting_approval';
}

function snapshotAwaitsHuman(snapshot) {
  return Boolean(awaitingPhase(snapshot));
}

function awaitingConversationId(snapshot) {
  if (!snapshotAwaitsHuman(snapshot)) {
    return '';
  }
  if (snapshot.turn && snapshot.turn.conversation_id) {
    return String(snapshot.turn.conversation_id);
  }
  const session = sessionOf(snapshot);
  return session && session.conversation_id ? String(session.conversation_id) : '';
}

function extraSnapshotFor(group, extraSnapshots) {
  if (!group || !extraSnapshots) {
    return null;
  }
  if (group.path && extraSnapshots[group.path]) {
    return extraSnapshots[group.path];
  }
  if (group.id && extraSnapshots[group.id]) {
    return extraSnapshots[group.id];
  }
  return null;
}

function visibleWorktreeGroups(snapshot) {
  return worktreeGroups(snapshot).filter(function (group) {
    return group.current || group.available !== false;
  });
}

function worktreeGroups(snapshot) {
  const session = sessionOf(snapshot);
  const conversations = (session && session.conversations) || [];
  const workspaces = (session && Array.isArray(session.workspaces) ? session.workspaces : []).slice();
  let current = null;
  const others = [];
  workspaces.forEach(function (group) {
    if (!group) {
      return;
    }
    if (group.current) {
      current = group;
      return;
    }
    others.push(group);
  });
  if (!current) {
    current = {
      path: (snapshot && snapshot.workspace) || '',
      name: 'This workspace',
      label: '',
      current: true,
      available: true,
    };
  }
  const currentGroup = {
    path: current.path || (snapshot && snapshot.workspace) || '',
    name: current.name || current.path || 'This workspace',
    label: current.label || '',
    current: true,
    available: current.available !== false,
    updated_at_ms: current.updated_at_ms || 0,
    conversations: conversations,
  };
  others.sort(function (a, b) {
    return (Number(b.updated_at_ms) || 0) - (Number(a.updated_at_ms) || 0);
  });
  return [currentGroup].concat(others.map(function (group) {
    return {
      path: group.path || '',
      name: group.name || group.path || 'Workspace',
      label: group.label || '',
      current: false,
      available: group.available !== false,
      updated_at_ms: group.updated_at_ms || 0,
      conversations: Array.isArray(group.conversations) ? group.conversations : [],
    };
  }));
}

function shortPath(group) {
  if (!group) {
    return '';
  }
  if (group.label) {
    return String(group.label);
  }
  const raw = String(group.path || '');
  if (!raw) {
    return '';
  }
  const parts = raw.split(/[\\/]/).filter(Boolean);
  if (parts.length <= 2) {
    return raw;
  }
  return parts.slice(-2).join('/');
}

function conversationAwaitsApproval(conversation, group, snapshot, extraSnapshots) {
  if (!conversation || !conversation.id) {
    return false;
  }
  const source = group && group.current ? snapshot : extraSnapshotFor(group, extraSnapshots);
  if (!source) {
    return false;
  }
  return awaitingConversationId(source) === conversation.id;
}

function conversationAwaitingPhase(conversation, group, snapshot, extraSnapshots) {
  if (!conversationAwaitsApproval(conversation, group, snapshot, extraSnapshots)) {
    return '';
  }
  const source = group && group.current ? snapshot : extraSnapshotFor(group, extraSnapshots);
  return awaitingPhase(source) || 'awaiting_approval';
}

function conversationStatus(conversation, group, snapshot, extraSnapshots) {
  const phase = conversationAwaitingPhase(conversation, group, snapshot, extraSnapshots);
  if (phase === 'awaiting_spec_review') {
    return 'Spec 대기';
  }
  if (phase === 'awaiting_interview') {
    return 'Interview 대기';
  }
  if (phase) {
    return 'Plan 대기';
  }
  if (conversation && conversation.running) {
    return 'running';
  }
  return 'idle';
}

function worktreeBadge(group, snapshot, extraSnapshots) {
  const conversations = (group && group.conversations) || [];
  const total = conversations.length;
  let awaiting = 0;
  let awaitingLabel = '';
  let running = 0;
  conversations.forEach(function (conversation) {
    const phase = conversationAwaitingPhase(conversation, group, snapshot, extraSnapshots);
    if (phase) {
      awaiting += 1;
      awaitingLabel = awaitingLabel || phase;
      return;
    }
    if (conversation && conversation.running) {
      running += 1;
    }
  });
  if (!awaiting && group && group.current && snapshotAwaitsHuman(snapshot) && !conversations.length) {
    awaiting = 1;
    awaitingLabel = awaitingPhase(snapshot);
  }
  if (!awaiting && group && !group.current) {
    const extra = extraSnapshotFor(group, extraSnapshots);
    if (extra && snapshotAwaitsHuman(extra) && !conversations.length) {
      awaiting = 1;
      awaitingLabel = awaitingPhase(extra);
    }
  }
  if (awaiting > 0) {
    return awaitingLabel || 'awaiting_approval';
  }
  if (running > 1 || (running >= 1 && total > 1)) {
    return 'running ' + running + '/' + total;
  }
  if (running === 1) {
    return 'running';
  }
  return 'idle';
}

function headerBadges(snapshot, extraSnapshots) {
  const groups = visibleWorktreeGroups(snapshot);
  let awaitingApproval = 0;
  let running = 0;
  groups.forEach(function (group) {
    const conversations = group.conversations || [];
    if (!conversations.length) {
      const source = group.current ? snapshot : extraSnapshotFor(group, extraSnapshots);
      if (snapshotAwaitsHuman(source)) {
        awaitingApproval += 1;
      } else if (source && source.turn && source.turn.state && source.turn.state !== 'idle' && source.turn.state !== 'failed') {
        running += 1;
      }
      return;
    }
    conversations.forEach(function (conversation) {
      if (conversationAwaitsApproval(conversation, group, snapshot, extraSnapshots)) {
        awaitingApproval += 1;
        return;
      }
      if (conversation && conversation.running) {
        running += 1;
      }
    });
  });
  return {
    awaitingApproval: awaitingApproval,
    running: running,
    showAwaiting: awaitingApproval > 0,
    showRunning: running > 0,
    awaitingLabel: String(awaitingApproval),
    runningLabel: String(running),
    phase: awaitingPhase(snapshot),
  };
}

function worktreeSections(snapshot, extraSnapshots) {
  const session = sessionOf(snapshot);
  const activeId = session && session.conversation_id ? session.conversation_id : '';
  const groups = visibleWorktreeGroups(snapshot).map(function (group) {
    const missing = group.available === false;
    const badge = missing ? 'missing' : worktreeBadge(group, snapshot, extraSnapshots);
    return {
      path: group.path,
      name: group.name,
      shortPath: shortPath(group),
      current: Boolean(group.current),
      available: group.available !== false,
      missing: missing,
      defaultExpanded: Boolean(group.current),
      badge: badge,
      statusDot: missing ? 'missing' : badge === 'idle' ? 'idle' : badge.indexOf('running') === 0 ? 'running' : 'awaiting_approval',
      conversations: (group.conversations || []).map(function (conversation) {
        const active = Boolean(group.current && conversation.id === activeId);
        return {
          id: conversation.id,
          title: conversation.title || String(conversation.id || '').slice(0, 8),
          active: active,
          marker: active ? '●' : '○',
          status: conversationStatus(conversation, group, snapshot, extraSnapshots),
        };
      }),
    };
  });
  return {
    title: 'Worktrees (' + groups.length + ')',
    count: groups.length,
    groups: groups,
  };
}

function currentWorktreeName(snapshot) {
  const groups = worktreeGroups(snapshot);
  const current = groups.find(function (group) { return group.current; }) || groups[0];
  if (!current) {
    return '';
  }
  return current.name || current.path || '';
}

function errorBannerModel(error) {
  const text = String(error || '');
  return {
    hidden: !text,
    text: text,
    error: Boolean(text),
  };
}

function nodeStepLabel(node) {
  const id = (node && (node.id || node.job)) || 'step';
  const status = node && node.status;
  if (status === 'completed') {
    return id + ' ✓';
  }
  if (status === 'failed') {
    return id + ' ✗';
  }
  if (status === 'running') {
    return id;
  }
  if (status === 'skipped') {
    return id + ' skip';
  }
  return id + ' 대기';
}

function graphMiniBar(snapshot) {
  const graph = snapshot && snapshot.graph;
  if (!graph) {
    return { visible: false };
  }
  const nodes = Array.isArray(graph.nodes) ? graph.nodes : [];
  const steps = nodes.map(nodeStepLabel);
  const progress = steps.length ? steps.join(' → ') : '';
  const phase = graph.phase ? String(graph.phase) : '';
  const summary = [phase, progress].filter(Boolean).join(' · ');
  return {
    visible: true,
    label: 'Graph',
    phase: phase,
    progress: progress,
    summary: summary,
    detailsLabel: '상세 ↗',
    compact: true,
  };
}

function loadConversationPayload(id) {
  return { command: 'load_conversation', id: String(id || '') };
}

function newConversationPayload() {
  return { command: 'new_conversation' };
}

function prepareOpenConversationPayload(workspace, id) {
  return {
    command: 'prepare_open_conversation',
    workspace: String(workspace || ''),
    id: String(id || ''),
  };
}

function switchWorkspacePayload(path) {
  return { path: String(path || '') };
}

function conversationSwitchPlan(group, conversation) {
  if (!group || !conversation || !conversation.id) {
    return { ok: false, error: 'Conversation is missing.' };
  }
  if (group.current) {
    return {
      ok: true,
      kind: 'load_conversation',
      command: loadConversationPayload(conversation.id),
    };
  }
  if (group.available === false) {
    return { ok: false, error: 'This workspace folder no longer exists.' };
  }
  return {
    ok: true,
    kind: 'switch_and_load',
    prepare: prepareOpenConversationPayload(group.path, conversation.id),
    switch: switchWorkspacePayload(group.path),
    command: loadConversationPayload(conversation.id),
  };
}

function worktreeSwitchPlan(group) {
  if (!group) {
    return { ok: false, error: 'Workspace is missing.' };
  }
  if (group.current) {
    return { ok: true, kind: 'noop' };
  }
  if (group.available === false) {
    return { ok: false, error: 'This workspace folder no longer exists.' };
  }
  return {
    ok: true,
    kind: 'switch',
    switch: switchWorkspacePayload(group.path),
  };
}

function newConversationPlan(group) {
  if (!group || group.current) {
    return {
      ok: true,
      kind: 'new_conversation',
      command: newConversationPayload(),
    };
  }
  if (group.available === false) {
    return { ok: false, error: 'This workspace folder no longer exists.' };
  }
  return {
    ok: true,
    kind: 'switch_and_new',
    switch: switchWorkspacePayload(group.path),
    command: newConversationPayload(),
  };
}

function createSidebarErrorState(options) {
  const timeoutMs = (options && options.timeoutMs) || ACTION_ERROR_TIMEOUT_MS;
  const now = (options && options.now) || Date.now;
  let actionError = '';
  let connectionError = '';
  let actionErrorAt = 0;

  function expireIfNeeded() {
    if (actionError && now() - actionErrorAt >= timeoutMs) {
      actionError = '';
      actionErrorAt = 0;
    }
  }

  return {
    timeoutMs: timeoutMs,
    display: function () {
      expireIfNeeded();
      return connectionError || actionError || '';
    },
    actionError: function () {
      expireIfNeeded();
      return actionError;
    },
    connectionError: function () {
      return connectionError;
    },
    onPollSuccess: function () {
      connectionError = '';
    },
    onPollFailure: function (message) {
      connectionError = String(message || '');
    },
    onUserAction: function () {
      actionError = '';
      actionErrorAt = 0;
    },
    onActionError: function (message) {
      actionError = String(message || '');
      actionErrorAt = now();
    },
    dismiss: function () {
      actionError = '';
      actionErrorAt = 0;
      connectionError = '';
    },
    expireActionError: function () {
      actionError = '';
      actionErrorAt = 0;
    },
  };
}

function sidebarViewModel(snapshot, extras) {
  const extraSnapshots = extras && extras.extraSnapshots;
  return {
    badges: headerBadges(snapshot, extraSnapshots),
    worktrees: worktreeSections(snapshot, extraSnapshots),
    graphBar: graphMiniBar(snapshot),
    currentWorktree: currentWorktreeName(snapshot),
  };
}

function chatViewModel(snapshot, extras) {
  const shared = sidebarViewModel(snapshot, extras);
  return {
    currentWorktree: shared.currentWorktree,
    badges: shared.badges,
    graphBar: shared.graphBar,
  };
}

function worktreesViewModel(snapshot, extras) {
  const shared = sidebarViewModel(snapshot, extras);
  return {
    worktrees: shared.worktrees,
  };
}

module.exports = {
  ACTION_ERROR_TIMEOUT_MS,
  RAIL_BREAKPOINT_PX,
  RAIL_WIDTH_PX,
  layoutForWidth,
  snapshotAwaitsApproval,
  snapshotAwaitsHuman,
  awaitingPhase,
  worktreeGroups,
  visibleWorktreeGroups,
  currentWorktreeName,
  errorBannerModel,
  shortPath,
  conversationStatus,
  worktreeBadge,
  headerBadges,
  worktreeSections,
  graphMiniBar,
  loadConversationPayload,
  newConversationPayload,
  prepareOpenConversationPayload,
  switchWorkspacePayload,
  conversationSwitchPlan,
  worktreeSwitchPlan,
  newConversationPlan,
  createSidebarErrorState,
  sidebarViewModel,
  chatViewModel,
  worktreesViewModel,
};
