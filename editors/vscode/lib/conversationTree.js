'use strict';

// FR-5153, FR-5154: main conversation plus graph sub-tasks, and the chat
// scope for that selection. The changed-files card is the slot issue #517 fills.

const { agentLabel, nodeStatus, sourceNodes, STATUS_GLYPH } = require('./phaseStepper');

const EXECUTION_ROLES = {
  implement: '구현',
  draft: '구현',
  test: '테스트',
  review: '리뷰',
  research: '조사',
  explore: '탐색',
};

function activeConversationId(snapshot) {
  const session = snapshot && snapshot.session;
  if (session && session.conversation_id) {
    return String(session.conversation_id);
  }
  const turn = snapshot && snapshot.turn;
  if (turn && turn.conversation_id) {
    return String(turn.conversation_id);
  }
  return '';
}

function listSubtasks(snapshot) {
  return sourceNodes(snapshot && snapshot.graph).filter(function (node) {
    const role = String((node && node.role) || '').toLowerCase();
    return Object.prototype.hasOwnProperty.call(EXECUTION_ROLES, role);
  });
}

function logTail(node) {
  const detail = node && node.detail;
  if (detail && Array.isArray(detail.log_tail)) {
    return detail.log_tail.map(function (line) {
      return String(line);
    });
  }
  if (node && Array.isArray(node.log_tail)) {
    return node.log_tail.map(function (line) {
      return String(line);
    });
  }
  return [];
}

function normalizeChangedFile(entry) {
  if (typeof entry === 'string' && entry) {
    return { path: entry };
  }
  if (entry && entry.path) {
    const file = { path: String(entry.path) };
    if (entry.additions != null) {
      file.additions = entry.additions;
    }
    if (entry.deletions != null) {
      file.deletions = entry.deletions;
    }
    return file;
  }
  return null;
}

// Integration slot for issue #517. Precedence:
// 1. snapshot.step_changes[stepId] (or stepChanges) when that key is present
// 2. node.detail.changed_files
// 3. node.changed_files
// Entries are path strings or { path, additions, deletions }.
function readStepChangedFiles(node, snapshot) {
  const stepId = node && node.id ? String(node.id) : '';
  const bag = snapshot && (snapshot.step_changes || snapshot.stepChanges);
  let raw = null;
  let source = 'empty';
  if (bag && stepId && Object.prototype.hasOwnProperty.call(bag, stepId)) {
    raw = bag[stepId];
    source = 'step-changes';
  } else if (node && node.detail && Array.isArray(node.detail.changed_files)) {
    raw = node.detail.changed_files;
    source = 'node-detail';
  } else if (node && Array.isArray(node.changed_files)) {
    raw = node.changed_files;
    source = 'node-changed-files';
  }
  const files = [];
  (Array.isArray(raw) ? raw : []).forEach(function (entry) {
    const file = normalizeChangedFile(entry);
    if (file) {
      files.push(file);
    }
  });
  return {
    stepId: stepId,
    files: files,
    source: source,
    slot: 'changed-files',
  };
}

function defaultSubtasksCollapsed(narrow) {
  return Boolean(narrow);
}

function subtaskView(node, selection) {
  const role = String((node && node.role) || '').toLowerCase();
  const status = nodeStatus(node);
  const id = String((node && node.id) || '');
  return {
    id: id,
    kind: 'step',
    role: role,
    title: id + ' ' + (EXECUTION_ROLES[role] || role),
    status: status,
    marker: STATUS_GLYPH[status] || '○',
    agent: agentLabel(node && node.runner),
    active: Boolean(selection && selection.stepId && selection.stepId === id),
  };
}

function conversationTree(snapshot, selection) {
  const conversationId = activeConversationId(snapshot);
  const children = listSubtasks(snapshot).map(function (node) {
    return subtaskView(node, selection);
  });
  const hasSubtasks = children.length > 0;
  const entry = {
    hasSubtasks: hasSubtasks,
    collapsible: hasSubtasks,
    children: children,
    activeScope: selection && selection.stepId ? 'step' : 'main',
  };
  const byId = {};
  if (conversationId) {
    byId[conversationId] = entry;
  }
  return {
    conversationId: conversationId,
    hasSubtasks: hasSubtasks,
    collapsible: hasSubtasks,
    byId: byId,
  };
}

function messageStepId(message) {
  if (!message) {
    return '';
  }
  return String(message.step_id || message.stepId || message.node_id || message.nodeId || '');
}

const GRAPH_NODE_MARKER = /^Graph node (\S+) via /;

function parseGraphNodeMarker(content) {
  const match = String(content || '').match(GRAPH_NODE_MARKER);
  return match ? match[1] : '';
}

function isProgressSummary(message) {
  const content = String((message && message.content) || '');
  if (parseGraphNodeMarker(content)) {
    return true;
  }
  if (content === 'Graph run completed.') {
    return true;
  }
  if (content.indexOf('Graph failed:') === 0) {
    return true;
  }
  if (content.indexOf('Graph run cancelled') === 0 || content.indexOf('Graph cancelled') === 0) {
    return true;
  }
  return false;
}

// FR-5204: untagged rows after `Graph node <id> via ...` belong to that node
// until the next marker or a completion summary. Explicit node_id wins.
function inferredNodeIds(snapshot) {
  const transcript = transcriptOf(snapshot);
  const inferred = [];
  let current = '';
  transcript.forEach(function (message) {
    const explicit = messageStepId(message);
    if (explicit) {
      inferred.push(explicit);
      return;
    }
    const marker = parseGraphNodeMarker(message && message.content);
    if (marker) {
      inferred.push('');
      current = marker;
      return;
    }
    if (isProgressSummary(message)) {
      inferred.push('');
      current = '';
      return;
    }
    inferred.push(current);
  });
  return inferred;
}

function resolvedStepId(message, inferredId) {
  return messageStepId(message) || inferredId || '';
}

function transcriptOf(snapshot) {
  const session = snapshot && snapshot.session;
  return (session && session.transcript) || [];
}

function presentMessage(message, extras) {
  const extra = extras || {};
  const streaming = Object.prototype.hasOwnProperty.call(extra, 'streaming')
    ? Boolean(extra.streaming)
    : Boolean(message && message.streaming);
  return {
    id: message && message.id ? String(message.id) : '',
    role: (message && message.role) || 'agent',
    agent: message && message.agent ? String(message.agent) : '',
    content: message && message.content ? String(message.content) : '',
    kind: extra.kind || (message && message.kind) || 'transcript',
    streaming: streaming,
  };
}

function executionNoise(snapshot) {
  const jobs = {};
  const logs = {};
  const ids = {};
  listSubtasks(snapshot).forEach(function (node) {
    if (node && node.id) {
      ids[String(node.id)] = true;
    }
    if (node && node.job) {
      jobs[String(node.job)] = true;
    }
    logTail(node).forEach(function (line) {
      logs[line] = true;
    });
  });
  return { jobs: jobs, logs: logs, ids: ids };
}

function isExecutionNoise(message, noise, inferredId) {
  if (isProgressSummary(message)) {
    return false;
  }
  const step = resolvedStepId(message, inferredId);
  if (step && noise.ids[step]) {
    return true;
  }
  if (message && (message.kind === 'log' || message.kind === 'directive')) {
    return true;
  }
  const content = String((message && message.content) || '');
  if (message && message.role === 'agent' && noise.logs[content]) {
    return true;
  }
  if (message && (message.role === 'user' || message.role === 'system') && noise.jobs[content]) {
    return true;
  }
  if (message && message.role === 'user' && content.indexOf('DMUXAI_REPLAN') !== -1) {
    return true;
  }
  return false;
}

function mainMessages(snapshot) {
  const noise = executionNoise(snapshot);
  const inferred = inferredNodeIds(snapshot);
  return transcriptOf(snapshot).filter(function (message, index) {
    return !isExecutionNoise(message, noise, inferred[index]);
  }).map(function (message) {
    return presentMessage(message);
  });
}

function findSubtask(snapshot, stepId) {
  if (!stepId) {
    return null;
  }
  return listSubtasks(snapshot).find(function (node) {
    return String(node.id) === String(stepId);
  }) || null;
}

function stepMessages(snapshot, node) {
  const messages = [];
  messages.push({
    id: String(node.id) + ':directive',
    role: 'user',
    agent: '',
    content: node.job ? String(node.job) : '',
    kind: 'directive',
    streaming: false,
  });
  const tail = logTail(node);
  const running = nodeStatus(node) === 'running';
  tail.forEach(function (line, index) {
    messages.push({
      id: String(node.id) + ':log:' + index,
      role: 'agent',
      agent: agentLabel(node.runner),
      content: line,
      kind: 'log',
      streaming: running && index === tail.length - 1,
    });
  });
  const seen = {};
  messages.forEach(function (message) {
    seen[message.content] = true;
  });
  const runner = agentLabel(node.runner);
  const inferred = inferredNodeIds(snapshot);
  transcriptOf(snapshot).forEach(function (message, index) {
    const tagged = resolvedStepId(message, inferred[index]) === String(node.id);
    const live = running && message && message.streaming && agentLabel(message.agent) === runner && !resolvedStepId(message, inferred[index]);
    if (!tagged && !live) {
      return;
    }
    if (isProgressSummary(message) && messageStepId(message) !== String(node.id) && inferred[index] !== String(node.id)) {
      return;
    }
    const content = String((message && message.content) || '');
    if (seen[content]) {
      return;
    }
    seen[content] = true;
    messages.push(presentMessage(message, {
      kind: tagged ? 'transcript' : 'log',
      streaming: running && Boolean(message.streaming),
    }));
  });
  return messages;
}

function scopedChat(snapshot, selection) {
  const stepId = selection && selection.stepId ? String(selection.stepId) : '';
  const node = findSubtask(snapshot, stepId);
  if (!node) {
    return {
      scope: 'main',
      messages: mainMessages(snapshot),
      changedFiles: null,
      streaming: false,
    };
  }
  const messages = stepMessages(snapshot, node);
  return {
    scope: node.id,
    messages: messages,
    changedFiles: readStepChangedFiles(node, snapshot),
    streaming: messages.some(function (message) {
      return message.streaming;
    }),
  };
}

module.exports = {
  EXECUTION_ROLES,
  activeConversationId,
  listSubtasks,
  logTail,
  readStepChangedFiles,
  defaultSubtasksCollapsed,
  conversationTree,
  scopedChat,
  findSubtask,
};
