'use strict';

(function () {
  const vscode = acquireVsCodeApi();
  const ui = {
    status: document.getElementById('status'),
    notice: document.getElementById('notice'),
    transcript: document.getElementById('transcript'),
    plan: document.getElementById('plan'),
    planFeedback: document.getElementById('planFeedback'),
    agent: document.getElementById('agent'),
    model: document.getElementById('model'),
    input: document.getElementById('input'),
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

  function render(view) {
    ui.status.textContent = view.status || '';
    ui.notice.hidden = !view.error;
    ui.notice.textContent = view.error || '';
    ui.notice.className = 'notice' + (view.error ? ' error' : '');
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
