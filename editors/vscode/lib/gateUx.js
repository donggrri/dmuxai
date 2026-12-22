'use strict';

// FR-5140..UX-5144: sidebar gate labels, confirm-stage actions, and plan text.
// Safe DOM callers live in media/sidebar.js. This module only returns data.

(function (root, factory) {
  const api = factory();
  if (typeof module === 'object' && module.exports) {
    module.exports = api;
  }
  root.DmuxGateUx = api;
})(typeof self !== 'undefined' ? self : this, function () {
  const INTERNAL_DIRECTIVE = /Approved interview SPEC:|Keep it as the spec of this run|if reviewer feedback is attached, revise that file|otherwise do not rewrite it/i;

  function phaseKey(phase, interviewNext) {
    if (phase === 'awaiting_interview' || phase === 'interviewing') {
      return interviewNext === 'confirm' ? 'confirm' : 'interview';
    }
    if (phase === 'awaiting_approval') {
      return 'approval';
    }
    if (phase === 'awaiting_spec_review') {
      return 'spec';
    }
    return 'execute';
  }

  function phaseLabel(phase, interviewNext) {
    const key = phaseKey(phase, interviewNext);
    if (key === 'interview') {
      return 'Interview';
    }
    if (key === 'confirm') {
      return 'Confirm Plan';
    }
    if (key === 'approval') {
      return 'Plan Approval';
    }
    if (key === 'spec') {
      return 'SPEC Review';
    }
    return '';
  }

  function waitingBadgeText(input) {
    const phase = input && input.phase ? String(input.phase) : '';
    const label = phaseLabel(phase, input && input.interviewNext);
    if (!label) {
      return '';
    }
    const count = Number(input && input.count) || 0;
    return count > 1 ? label + ' ' + count : label;
  }

  function stepperItems(phase, interviewNext) {
    const key = phaseKey(phase, interviewNext);
    const strict = key === 'approval' || key === 'spec';
    const labels = strict
      ? ['Interview', 'Confirm Plan', 'Plan Approval', 'SPEC Review', 'Execute']
      : ['Interview', 'Confirm Plan', 'Execute'];
    const current = strict
      ? (key === 'approval' ? 'Plan Approval' : 'SPEC Review')
      : (key === 'interview' ? 'Interview' : key === 'confirm' ? 'Confirm Plan' : 'Execute');
    return labels.map(function (label) {
      return { label: label, current: label === current };
    });
  }

  function graphStatus(graph) {
    const rawPhase = String((graph && graph.phase) || '');
    const interviewNext = graph && graph.interviewNext;
    const progress = String((graph && graph.progress) || '');
    let detail = progress;
    if (!detail) {
      const summary = String((graph && graph.summary) || '');
      if (summary.indexOf(' · ') !== -1) {
        detail = summary.split(' · ').slice(1).join(' · ');
      } else if (summary && summary !== rawPhase) {
        detail = summary;
      }
    }
    if (detail === rawPhase || detail.indexOf(rawPhase + ' ' + rawPhase) === 0) {
      detail = '';
    }
    const label = phaseLabel(rawPhase, interviewNext);
    return {
      phase: label || rawPhase,
      detail: detail,
      stepper: rawPhase ? stepperItems(rawPhase, interviewNext) : [],
    };
  }

  function humanJob(job) {
    const text = String(job || '').trim();
    if (!text || !INTERNAL_DIRECTIVE.test(text)) {
      return text;
    }
    const matched = /Approved interview SPEC:\s*(\S+)/i.exec(text);
    const path = matched && matched[1] ? matched[1].replace(/[.)]+$/, '') : '';
    return path ? 'Confirmed SPEC ' + path : 'Confirmed SPEC';
  }

  function stepLine(step, index) {
    if (!step) {
      return '';
    }
    const id = step.id || ('step-' + (index + 1));
    const role = step.role || '';
    const agent = step.runner || step.agent || '';
    const job = humanJob(step.job || step.title || '');
    const head = [id, role, agent].filter(Boolean).join(' · ');
    return job ? head + ': ' + job : head;
  }

  function humanPlanText(snapshot) {
    const graph = snapshot && snapshot.graph;
    if (!graph) {
      return '';
    }
    const lines = [];
    if (graph.user_prompt) {
      lines.push('Goal: ' + String(graph.user_prompt));
    }
    const approval = graph.approval || {};
    (approval.notes || []).forEach(function (note) {
      const text = String(note || '').trim();
      if (text && !INTERNAL_DIRECTIVE.test(text)) {
        lines.push(text);
      }
    });
    const steps = Array.isArray(approval.steps) && approval.steps.length
      ? approval.steps
      : (Array.isArray(graph.nodes) ? graph.nodes : []);
    steps.forEach(function (step, index) {
      const line = stepLine(step, index);
      if (line) {
        lines.push(line);
      }
    });
    return lines.join('\n');
  }

  function confirmBody(record) {
    if (!record) {
      return 'Confirm the interview and plan.';
    }
    const lines = [];
    const goal = String(record.prompt || '').trim();
    if (goal) {
      lines.push('Goal: ' + goal);
    }
    const summary = String(record.summary || '').trim();
    if (summary && !INTERNAL_DIRECTIVE.test(summary)) {
      lines.push('SPEC: ' + summary);
    }
    const preview = Array.isArray(record.plan_preview) ? record.plan_preview : [];
    const decisions = Array.isArray(record.decisions) ? record.decisions : [];
    const steps = preview.length ? preview : decisions;
    if (steps.length) {
      lines.push('Steps:');
      steps.forEach(function (step, index) {
        const text = String(step || '').trim();
        if (!text || INTERNAL_DIRECTIVE.test(text)) {
          return;
        }
        const agent = record.runner ? ' — ' + record.runner : '';
        const numbered = /^\d+\./.test(text) || text.indexOf('—') !== -1;
        lines.push(numbered ? text : (index + 1) + '. ' + text + agent);
      });
    } else if (record.runner) {
      lines.push('1. ' + (goal || 'Confirmed work') + ' — ' + record.runner);
    }
    return lines.join('\n') || 'Confirm the interview and plan.';
  }

  function interviewPhaseKey(interview) {
    if (!interview) {
      return '';
    }
    if (interview.canConfirm === true || String(interview.next || '') === 'confirm') {
      return 'confirm';
    }
    return 'answers';
  }

  function createInterviewComposer() {
    let phase = '';
    let value = '';
    return {
      phase: function () {
        return phase;
      },
      value: function () {
        return value;
      },
      setValue: function (text) {
        value = String(text == null ? '' : text);
      },
      render: function (interview) {
        const next = interviewPhaseKey(interview);
        const cleared = next !== phase;
        if (cleared) {
          value = '';
          phase = next;
        }
        return { phase: phase, value: value, cleared: cleared };
      },
      send: function (text) {
        const answer = text == null ? value : String(text);
        value = '';
        return { type: 'interviewAnswer', text: answer };
      },
      confirm: function (text) {
        const revision = text == null ? value : String(text);
        value = '';
        return { type: 'interviewConfirm', revision: revision };
      },
    };
  }

  function interviewCard(interview) {
    const next = interview && interview.next ? String(interview.next) : '';
    const canConfirm = Boolean(interview && interview.canConfirm === true);
    if (canConfirm) {
      return {
        title: 'Confirm interview & plan',
        body: (interview && interview.text) || '',
        showYes: false,
        showSend: false,
        showConfirm: true,
        showCancel: true,
        showAnswer: false,
        showRevision: true,
        placeholder: 'Optional revision before confirming',
      };
    }
    return {
      title: 'Grill interview waiting for your answer',
      body: (interview && interview.text) || '',
      showYes: true,
      showSend: true,
      showConfirm: false,
      showCancel: true,
      showAnswer: true,
      showRevision: false,
      placeholder: 'Answer the current round',
    };
  }

  return {
    phaseLabel: phaseLabel,
    waitingBadgeText: waitingBadgeText,
    stepperItems: stepperItems,
    graphStatus: graphStatus,
    humanJob: humanJob,
    humanPlanText: humanPlanText,
    confirmBody: confirmBody,
    interviewCard: interviewCard,
    interviewPhaseKey: interviewPhaseKey,
    createInterviewComposer: createInterviewComposer,
  };
});
