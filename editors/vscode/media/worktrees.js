'use strict';

(function () {
  const vscode = acquireVsCodeApi();
  const ui = {
    notice: document.getElementById('notice'),
    noticeText: document.getElementById('noticeText'),
    worktreesTitle: document.getElementById('worktreesTitle'),
    worktreesList: document.getElementById('worktreesList'),
  };
  const collapsed = {};

  function post(message) {
    vscode.postMessage(message);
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

  function isCollapsed(group) {
    if (Object.prototype.hasOwnProperty.call(collapsed, group.path)) {
      return collapsed[group.path];
    }
    return !group.defaultExpanded;
  }

  function renderWorktrees(worktrees) {
    const model = worktrees || { title: 'Worktrees (0)', groups: [] };
    ui.worktreesTitle.textContent = model.title || 'Worktrees (0)';
    ui.worktreesList.innerHTML = '';
    (model.groups || []).forEach(function (group) {
      const wrap = document.createElement('div');
      wrap.className = 'worktree' + (group.missing ? ' worktree-missing' : '');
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
      main.disabled = Boolean(group.missing);
      const name = document.createElement('span');
      name.className = 'worktree-name';
      name.textContent = group.name || group.path || 'Workspace';
      const pathLabel = document.createElement('span');
      pathLabel.className = 'worktree-path';
      pathLabel.textContent = group.shortPath || group.path || '';
      main.appendChild(name);
      main.appendChild(pathLabel);
      main.addEventListener('click', function () {
        if (group.missing) {
          return;
        }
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
      if (!collapsedNow && !group.missing) {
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
    setBanner(view.error);
    renderWorktrees(view.worktrees);
  }

  document.getElementById('worktreesNew').addEventListener('click', function () {
    post({ type: 'newConversation' });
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
  });

  post({ type: 'ready' });
})();
