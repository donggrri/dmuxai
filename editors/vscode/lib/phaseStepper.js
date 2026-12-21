'use strict';

// UX-5151, UX-5152: live graph phase stepper for the Cursor sidebar and full view.
// Glyphs: completed ✓, running ●, waiting-for-human ◐, pending ○, failed !.

const PHASE_SEPARATOR = ' › ';
const AGENT_SEPARATOR = ' · ';

const PHASES = [
  { id: 'interview', label: '인터뷰·SPEC', roles: ['spec'] },
  { id: 'plan', label: '계획', roles: ['plan', 'orchestrate', 'route'] },
  { id: 'implement', label: '구현', roles: ['implement', 'draft', 'research', 'explore'] },
  { id: 'test', label: '테스트', roles: ['test'] },
  { id: 'review', label: '리뷰', roles: ['review'] },
];

const STATUS_GLYPH = {
  completed: '✓',
  running: '●',
  waiting: '◐',
  pending: '○',
  failed: '!',
};

const STATUS_LABEL = {
  completed: '완료',
  running: '진행 중',
  waiting: '사람 대기',
  pending: '대기',
  failed: '실패',
};

const ROLE_PHASE = {};
PHASES.forEach(function (phase) {
  phase.roles.forEach(function (role) {
    ROLE_PHASE[role] = phase.id;
  });
});

function agentLabel(runner) {
  const raw = String(runner || '').trim();
  const key = raw.toLowerCase();
  if (key === 'agent' || key === 'cursor' || key === 'cursor-agent') {
    return 'cursor-agent';
  }
  if (key === 'agy') {
    return 'agy';
  }
  if (key === 'opencode') {
    return 'opencode';
  }
  return raw;
}

function nodeStatus(node) {
  const status = String((node && node.status) || 'pending').toLowerCase();
  if (status === 'failed') {
    return 'failed';
  }
  if (status === 'running' || status === 'ready') {
    return 'running';
  }
  if (status === 'waiting_gate') {
    return 'waiting';
  }
  if (status === 'completed' || status === 'skipped') {
    return 'completed';
  }
  return 'pending';
}

function statusRank(status) {
  if (status === 'failed') {
    return 5;
  }
  if (status === 'running') {
    return 4;
  }
  if (status === 'waiting') {
    return 3;
  }
  if (status === 'pending') {
    return 1;
  }
  return 0;
}

function strongest(statuses) {
  if (!statuses.length) {
    return null;
  }
  let best = statuses[0];
  let sawCompleted = false;
  let sawPending = false;
  statuses.forEach(function (status) {
    if (status === 'completed') {
      sawCompleted = true;
    }
    if (status === 'pending') {
      sawPending = true;
    }
    if (statusRank(status) > statusRank(best)) {
      best = status;
    }
  });
  if (sawCompleted && sawPending && best !== 'failed' && best !== 'running' && best !== 'waiting') {
    return 'running';
  }
  return best;
}

function humanWaitPhase(graphPhase) {
  if (graphPhase === 'interviewing' || graphPhase === 'awaiting_interview' || graphPhase === 'awaiting_spec_review') {
    return 'interview';
  }
  if (graphPhase === 'awaiting_approval') {
    return 'plan';
  }
  return '';
}

function sourceNodes(graph) {
  if (graph && Array.isArray(graph.nodes) && graph.nodes.length) {
    return graph.nodes;
  }
  const steps = graph && graph.approval && Array.isArray(graph.approval.steps) ? graph.approval.steps : [];
  return steps.map(function (step) {
    return {
      id: step && step.id,
      role: step && step.role,
      job: step && step.job,
      runner: step && step.runner,
      status: 'pending',
      detail: step && step.detail,
    };
  });
}

function phaseOfRole(role) {
  return ROLE_PHASE[String(role || '').toLowerCase()] || '';
}

function nodesForPhase(nodes, phaseId) {
  return nodes.filter(function (node) {
    return phaseOfRole(node && node.role) === phaseId;
  });
}

function phaseStatus(phaseId, nodes, graphPhase) {
  const statuses = nodes.map(nodeStatus);
  let status = strongest(statuses);
  const human = humanWaitPhase(graphPhase);
  if (human === phaseId) {
    if (status !== 'failed' && status !== 'running') {
      status = 'waiting';
    }
  } else if (phaseId === 'plan' && graphPhase === 'planning') {
    if (status !== 'failed' && status !== 'running' && status !== 'waiting') {
      status = 'running';
    }
  } else if (phaseId === 'plan' && graphPhase === 'rejected') {
    status = 'failed';
  }
  return status || 'pending';
}

function focusNode(nodes, currentNodes) {
  const current = {};
  (currentNodes || []).forEach(function (id) {
    current[String(id)] = true;
  });
  const order = ['running', 'waiting', 'failed', 'pending', 'completed'];
  for (let i = 0; i < order.length; i += 1) {
    const matching = nodes.filter(function (node) {
      return nodeStatus(node) === order[i];
    });
    if (!matching.length) {
      continue;
    }
    const preferred = matching.find(function (node) {
      return current[String(node.id)];
    });
    return preferred || matching[0];
  }
  return null;
}

function agentFor(nodes, status, currentNodes) {
  const matching = nodes.filter(function (node) {
    return nodeStatus(node) === status;
  });
  const pool = matching.length ? matching : nodes;
  const focus = focusNode(pool, currentNodes);
  return focus ? agentLabel(focus.runner) : '';
}

function anchorIndex(phases, graphPhase) {
  if (graphPhase === 'completed') {
    return phases.length;
  }
  const hot = phases.findIndex(function (phase) {
    return phase.status === 'running' || phase.status === 'waiting' || phase.status === 'failed';
  });
  if (hot >= 0) {
    return hot;
  }
  if (graphPhase === 'active' || graphPhase === 'waiting_gate' || graphPhase === 'failed' || graphPhase === 'cancelled') {
    const withWork = phases.findIndex(function (phase) {
      return phase.nodes.length > 0 && phase.status === 'pending';
    });
    if (withWork >= 0) {
      return withWork;
    }
    return 2;
  }
  const pending = phases.findIndex(function (phase) {
    return phase.status === 'pending';
  });
  if (pending >= 0) {
    return pending;
  }
  return phases.length;
}

function pickCurrent(phases) {
  return phases.find(function (phase) {
    return phase.status === 'running';
  }) || phases.find(function (phase) {
    return phase.status === 'waiting';
  }) || phases.find(function (phase) {
    return phase.status === 'failed';
  }) || phases.find(function (phase) {
    return phase.status === 'pending';
  }) || phases[phases.length - 1];
}

function showsAgent(status) {
  return status === 'running' || status === 'waiting' || status === 'failed';
}

function phaseText(phase) {
  const agent = showsAgent(phase.status) && phase.agent ? AGENT_SEPARATOR + phase.agent : '';
  return phase.glyph + ' ' + phase.label + agent;
}

function emptyStepper() {
  return {
    visible: false,
    phases: [],
    text: '',
    compact: { visible: false, text: '' },
  };
}

function phaseStepper(snapshot) {
  const graph = snapshot && snapshot.graph;
  if (!graph) {
    return emptyStepper();
  }
  const graphPhase = String(graph.phase || '');
  const allNodes = sourceNodes(graph);
  const currentNodes = Array.isArray(graph.current_nodes) ? graph.current_nodes : [];
  const phases = PHASES.map(function (definition, index) {
    const nodes = nodesForPhase(allNodes, definition.id);
    return {
      id: definition.id,
      label: definition.label,
      index: index + 1,
      nodes: nodes,
      status: phaseStatus(definition.id, nodes, graphPhase),
    };
  });

  if (graphPhase === 'failed' || graphPhase === 'cancelled') {
    const alreadyFailed = phases.some(function (phase) {
      return phase.status === 'failed';
    });
    if (!alreadyFailed) {
      const active = phases.find(function (phase) {
        return phase.status === 'running' || phase.status === 'waiting';
      });
      if (active) {
        active.status = 'failed';
      }
    }
  }

  const anchor = anchorIndex(phases, graphPhase);
  phases.forEach(function (phase, index) {
    if (!phase.nodes.length && phase.status === 'pending' && index < anchor) {
      phase.status = 'completed';
    }
  });
  if (graphPhase === 'completed') {
    phases.forEach(function (phase) {
      if (phase.status !== 'failed') {
        phase.status = 'completed';
      }
    });
  }

  const current = pickCurrent(phases);
  const view = phases.map(function (phase) {
    const focus = focusNode(phase.nodes, currentNodes);
    const navigatesToStep = phase.id !== 'interview' && phase.id !== 'plan';
    const stepId = navigatesToStep && focus && focus.id ? String(focus.id) : '';
    const agent = agentFor(phase.nodes, phase.status, currentNodes);
    const item = {
      id: phase.id,
      label: phase.label,
      index: phase.index,
      status: phase.status,
      statusLabel: STATUS_LABEL[phase.status] || phase.status,
      glyph: STATUS_GLYPH[phase.status] || '○',
      agent: agent,
      scope: stepId ? 'step' : 'main',
      stepId: stepId,
      current: Boolean(current && current.id === phase.id),
    };
    item.text = phaseText(item);
    return item;
  });
  const compactPhase = view.find(function (phase) {
    return phase.current;
  }) || view[0];
  return {
    visible: true,
    phases: view,
    text: view.map(function (phase) {
      return phase.text;
    }).join(PHASE_SEPARATOR),
    compact: {
      visible: true,
      text: compactPhase.glyph + ' ' + compactPhase.index + '/' + view.length + ' ' + compactPhase.label,
      glyph: compactPhase.glyph,
      index: compactPhase.index,
      total: view.length,
      label: compactPhase.label,
      phaseId: compactPhase.id,
      status: compactPhase.status,
    },
  };
}

module.exports = {
  PHASES,
  PHASE_SEPARATOR,
  STATUS_GLYPH,
  STATUS_LABEL,
  agentLabel,
  nodeStatus,
  phaseOfRole,
  sourceNodes,
  phaseStepper,
};
