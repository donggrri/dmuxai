'use strict';

(function () {
  const vscode = acquireVsCodeApi();
  const ui = {
    status: document.getElementById('status'),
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
    worktreesTitle: document.getElementById('worktreesTitle'),
    worktreesList: document.getElementById('worktreesList'),
    graphBar: document.getElementById('graphBar'),
    graphSummary: document.getElementById('graphSummary'),
  };
  const collapsed = {};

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

  function isCollapsed(group) {
    if (Object.prototype.hasOwnProperty.call(collapsed, group.path)) {
      return collapsed[group.path];
    }
    return !group.defaultExpanded;
  }

  function renderWorktrees(worktrees) {
    const model = worktrees || { title: 'WORKTREES & CONVERSATIONS (0)', groups: [] };
    ui.worktreesTitle.textContent = model.title || 'WORKTREES & CONVERSATIONS (0)';
    ui.worktreesList.innerHTML = '';
    (model.groups || []).forEach(function (group) {
      const wrap = document.createElement('div');
      wrap.className = 'worktree';
      const head = document.createElement('div');
      head.className = 'worktree-head';
      const toggle = document.createElement('button');
      toggle.type = 'button';
      toggle.className = 'worktree-toggle';
      const collapsedNow = isCollapsed(group);
      toggle.textContent = collapsedNow ? '▶' : '▼';
      toggle.addEventListener('click', function (event) {
        event.stopPropagation();
        collapsed[group.path] = !collapsedNow;
        renderWorktrees(model);
      });
      const main = document.createElement('button');
      main.type = 'button';
      main.className = 'worktree-main';
      const name = document.createElement('span');
      name.className = 'worktree-name';
      name.textContent = group.name || group.path || 'Workspace';
      const pathLabel = document.createElement('span');
      pathLabel.className = 'worktree-path';
      pathLabel.textContent = group.shortPath || group.path || '';
      main.appendChild(name);
      main.appendChild(pathLabel);
      main.addEventListener('click', function () {
        post({ type: 'switchWorktree', path: group.path, current: group.current, available: group.available });
      });
      const dot = document.createElement('span');
      dot.className = 'status-dot ' + (group.statusDot || 'idle');
      const badge = document.createElement('span');
      badge.className = 'worktree-badge ' + String(group.badge || 'idle').split(' ')[0];
      badge.textContent = group.badge || 'idle';
      head.appendChild(toggle);
      head.appendChild(dot);
      head.appendChild(main);
      head.appendChild(badge);
      wrap.appendChild(head);
      if (!collapsedNow) {
        const list = document.createElement('ul');
        list.className = 'conversation-list';
        (group.conversations || []).forEach(function (conversation) {
          const item = document.createElement('li');
          const row = document.createElement('button');
          row.type = 'button';
          row.className = 'conversation-row';
          const marker = document.createElement('span');
          marker.textContent = conversation.marker || (conversation.active ? '●' : '○');
          const title = document.createElement('span');
          title.className = 'conversation-title';
          title.textContent = conversation.title || conversation.id;
          const status = document.createElement('span');
          status.className = 'conversation-status';
          status.textContent = conversation.status || 'idle';
          row.appendChild(marker);
          row.appendChild(title);
          row.appendChild(status);
          row.addEventListener('click', function () {
            post({
              type: 'switchConversation',
              path: group.path,
              current: group.current,
              available: group.available,
              id: conversation.id,
            });
          });
          item.appendChild(row);
          list.appendChild(item);
        });
        wrap.appendChild(list);
        const add = document.createElement('button');
        add.type = 'button';
        add.className = 'worktree-new';
        add.textContent = '+ New in this worktree';
        add.addEventListener('click', function () {
          post({
            type: 'newInWorktree',
            path: group.path,
            current: group.current,
            available: group.available,
          });
        });
        wrap.appendChild(add);
      }
      ui.worktreesList.appendChild(wrap);
    });
  }

  function render(view) {
    ui.status.textContent = view.status || '';
    ui.notice.hidden = !view.error;
    ui.noticeText.textContent = view.error || '';
    ui.notice.className = 'notice' + (view.error ? ' error' : '');
    const badges = view.badges || {};
    ui.badgeAwaiting.hidden = !badges.showAwaiting;
    ui.badgeAwaiting.textContent = badges.showAwaiting ? ('awaiting_approval ' + badges.awaitingLabel) : '';
    ui.badgeRunning.hidden = !badges.showRunning;
    ui.badgeRunning.textContent = badges.showRunning ? ('running ' + badges.runningLabel) : '';
    renderWorktrees(view.worktrees);
    const graph = view.graphBar || { visible: false };
    ui.graphBar.hidden = !graph.visible;
    ui.graphSummary.textContent = graph.summary || '';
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
  document.getElementById('worktreesNew').addEventListener('click', function () {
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
