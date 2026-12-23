'use strict';

// UX-5330..UX-5336: status-bar badge model. No vscode dependency.

const { headerBadges } = require('./sidebarView');

const SECRET_RE = /https?:\/\/|Bearer\s+\S+|token|authorization|web\.json/i;

function containsSecret(text) {
  return SECRET_RE.test(String(text || ''));
}

function statusBarCounts(snapshot, extraSnapshots) {
  const badges = headerBadges(snapshot, extraSnapshots);
  return {
    waiting: badges.awaitingApproval,
    running: badges.running,
    badges: badges,
    waitingBreakdown: badges.waitingBreakdown || { plan: 0, spec: 0, interview: 0, workflow: 0 },
  };
}

function statusBarTooltip(counts) {
  const breakdown = (counts && counts.waitingBreakdown) || {};
  const lines = [
    'DmuxAI',
    'Waiting: ' + String((counts && counts.waiting) || 0),
    'Plan: ' + String(breakdown.plan || 0),
    'SPEC: ' + String(breakdown.spec || 0),
    'Interview: ' + String(breakdown.interview || 0),
    'Workflow confirm: ' + String(breakdown.workflow || 0),
    'Running: ' + String((counts && counts.running) || 0),
  ];
  return lines.join('\n');
}

function statusBarText(counts) {
  const waiting = Number(counts && counts.waiting) || 0;
  const running = Number(counts && counts.running) || 0;
  if (waiting === 0 && running === 0) {
    return '$(comment-discussion)';
  }
  const parts = ['$(comment-discussion)'];
  if (waiting > 0) {
    parts.push('$(warning) ' + waiting);
  }
  if (running > 0) {
    parts.push('$(play) ' + running);
  }
  return parts.join(' ');
}

function statusBarModel(snapshot, extraSnapshots, options) {
  const opts = options || {};
  const enabled = opts.enabled !== false;
  const idle = opts.idle === 'hidden' ? 'hidden' : 'icon';
  if (!enabled) {
    return {
      visible: false,
      text: '',
      tooltip: '',
      warning: false,
      command: 'dmuxai.statusBarClick',
    };
  }
  const counts = snapshot ? statusBarCounts(snapshot, extraSnapshots) : {
    waiting: 0,
    running: 0,
    waitingBreakdown: { plan: 0, spec: 0, interview: 0, workflow: 0 },
  };
  const idleNow = counts.waiting === 0 && counts.running === 0;
  if (idleNow && idle === 'hidden') {
    return {
      visible: false,
      text: '',
      tooltip: statusBarTooltip(counts),
      warning: false,
      command: 'dmuxai.statusBarClick',
      counts: counts,
    };
  }
  const tooltip = statusBarTooltip(counts);
  const text = statusBarText(counts);
  return {
    visible: true,
    text: text,
    tooltip: tooltip,
    warning: counts.waiting >= 1,
    command: 'dmuxai.statusBarClick',
    counts: counts,
  };
}

module.exports = {
  containsSecret,
  statusBarCounts,
  statusBarTooltip,
  statusBarText,
  statusBarModel,
};
