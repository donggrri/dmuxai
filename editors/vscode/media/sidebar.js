'use strict';

(function () {
  const vscode = acquireVsCodeApi();
  const ui = {
    status: document.getElementById('status'),
    currentWorktree: document.getElementById('currentWorktree'),
    notice: document.getElementById('notice'),
    noticeText: document.getElementById('noticeText'),
    transcript: document.getElementById('transcript'),
    plan: document.getElementById('plan'),
    planFeedback: document.getElementById('planFeedback'),
    agent: document.getElementById('agent'),
    model: document.getElementById('model'),
    input: document.getElementById('input'),
    badgeAwaiting: document.getElementById('badgeAwaiting'),
    badgeRunning: document.getElementById('badgeRunning'),
    graphBar: document.getElementById('graphBar'),
    graphPhase: document.getElementById('graphPhase'),
    graphSummary: document.getElementById('graphSummary'),
  };

  function post(message) {
    vscode.postMessage(message);
  }

  function fillSelect(select, items, value) {
    select.innerHTML = '';
    items.forEach(function (item) {
      const option = document.createElement('option');
      option.value = item.id;
      option.textContent = item.label || item.id;
      select.appendChild(option);
    });
    if (value) {
      select.value = value;
    }
  }

  function setBanner(error) {
    const text = error || '';
    ui.notice.hidden = !text;
    ui.noticeText.textContent = text;
    ui.notice.className = 'notice' + (text ? ' error' : '');
    if (!text) {
      ui.notice.setAttribute('hidden', '');
    } else {
      ui.notice.removeAttribute('hidden');
    }
  }

  function render(view) {
    ui.status.textContent = view.status || '';
    ui.currentWorktree.textContent = view.currentWorktree || '';
    setBanner(view.error);
    const badges = view.badges || {};
    ui.badgeAwaiting.hidden = !badges.showAwaiting;
    ui.badgeAwaiting.textContent = badges.showAwaiting ? ('awaiting_approval ' + badges.awaitingLabel) : '';
    ui.badgeRunning.hidden = !badges.showRunning;
    ui.badgeRunning.textContent = badges.showRunning ? ('running ' + badges.runningLabel) : '';
    const graph = view.graphBar || { visible: false };
    ui.graphBar.hidden = !graph.visible;
    if (!graph.visible) {
      ui.graphBar.setAttribute('hidden', '');
    } else {
      ui.graphBar.removeAttribute('hidden');
    }
    ui.graphPhase.textContent = graph.phase || '';
    ui.graphSummary.textContent = graph.progress || graph.summary || '';
    ui.transcript.innerHTML = '';
    (view.transcript || []).forEach(function (message) {
      const item = document.createElement('li');
      const role = document.createElement('div');
      role.className = 'role';
      role.textContent = message.role + (message.agent ? ' · ' + message.agent : '');
      const body = document.createElement('div');
      body.textContent = message.content;
      item.appendChild(role);
      item.appendChild(body);
      ui.transcript.appendChild(item);
    });
    const agents = view.agents || [];
    fillSelect(ui.agent, agents.map(function (agent) {
      return { id: agent.id, label: agent.label || agent.id };
    }), view.selectedAgent);
    const selected = agents.find(function (agent) { return agent.id === view.selectedAgent; }) || agents[0];
    const models = (selected && selected.models) || [];
    fillSelect(ui.model, models.map(function (model) {
      return { id: model.id, label: model.label || model.id };
    }), selected && selected.model);
    ui.plan.hidden = !view.plan;
    ui.transcript.scrollTop = ui.transcript.scrollHeight;
  }

  document.getElementById('send').addEventListener('click', function () {
    post({ type: 'send', text: ui.input.value });
  });
  ui.input.addEventListener('keydown', function (event) {
    if (event.key === 'Enter' && !event.shiftKey) {
      event.preventDefault();
      post({ type: 'send', text: ui.input.value });
    }
  });
  ui.agent.addEventListener('change', function () {
    post({ type: 'selectAgent', agent: ui.agent.value });
  });
  ui.model.addEventListener('change', function () {
    post({ type: 'selectModel', agent: ui.agent.value, model: ui.model.value });
  });
  document.getElementById('cancel').addEventListener('click', function () {
    post({ type: 'cancel' });
  });
  document.getElementById('newChat').addEventListener('click', function () {
    post({ type: 'newConversation' });
  });
  document.getElementById('approve').addEventListener('click', function () {
    post({ type: 'planDecision', decision: 'approve' });
  });
  document.getElementById('reject').addEventListener('click', function () {
    post({ type: 'planDecision', decision: 'reject' });
  });
  document.getElementById('edit').addEventListener('click', function () {
    post({ type: 'planDecision', decision: 'edit', feedback: ui.planFeedback.value });
  });
  document.getElementById('openDashboard').addEventListener('click', function () {
    post({ type: 'openDashboard' });
  });
  document.getElementById('graphDetails').addEventListener('click', function () {
    post({ type: 'openDashboard' });
  });
  document.getElementById('dismissError').addEventListener('click', function () {
    setBanner('');
    post({ type: 'dismissError' });
  });

  window.addEventListener('message', function (event) {
    const message = event.data || {};
    if (message.type === 'view') {
      render(message.view || {});
    }
    if (message.type === 'clearInput') {
      ui.input.value = '';
    }
  });

  post({ type: 'ready' });
})();
