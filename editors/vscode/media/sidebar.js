'use strict';

(function () {
  const vscode = acquireVsCodeApi();
  const RAIL_BREAKPOINT_PX = 480;
  const ui = {
    shell: document.getElementById('shell'),
    rail: document.getElementById('rail'),
    railBackdrop: document.getElementById('railBackdrop'),
    railToggle: document.getElementById('railToggle'),
    status: document.getElementById('status'),
    currentWorktree: document.getElementById('currentWorktree'),
    notice: document.getElementById('notice'),
    noticeText: document.getElementById('noticeText'),
    transcript: document.getElementById('transcript'),
    jumpLatest: document.getElementById('jumpLatest'),
    plan: document.getElementById('plan'),
    planBody: document.getElementById('planBody'),
    planFeedback: document.getElementById('planFeedback'),
    specReview: document.getElementById('specReview'),
    specReviewBody: document.getElementById('specReviewBody'),
    specReviewFeedback: document.getElementById('specReviewFeedback'),
    interview: document.getElementById('interview'),
    interviewBody: document.getElementById('interviewBody'),
    interviewAnswer: document.getElementById('interviewAnswer'),
    agent: document.getElementById('agent'),
    model: document.getElementById('model'),
    input: document.getElementById('input'),
    badgeAwaiting: document.getElementById('badgeAwaiting'),
    badgeRunning: document.getElementById('badgeRunning'),
    railBadgeAwaiting: document.getElementById('railBadgeAwaiting'),
    railBadgeRunning: document.getElementById('railBadgeRunning'),
    graphBar: document.getElementById('graphBar'),
    graphPhase: document.getElementById('graphPhase'),
    graphSummary: document.getElementById('graphSummary'),
    worktreesTitle: document.getElementById('worktreesTitle'),
    worktreesList: document.getElementById('worktreesList'),
    wslNotice: document.getElementById('wslNotice'),
    wslNoticeText: document.getElementById('wslNoticeText'),
    wslOnboarding: document.getElementById('wslOnboarding'),
    wslOnboardingText: document.getElementById('wslOnboardingText'),
    wslDistroLabel: document.getElementById('wslDistroLabel'),
    wslDistroPicker: document.getElementById('wslDistroPicker'),
    wslDistroSelect: document.getElementById('wslDistroSelect'),
    wslInstallStatus: document.getElementById('wslInstallStatus'),
    installWslBinary: document.getElementById('installWslBinary'),
  };
  const collapsed = {};
  let railOpen = null;
  const chatMessages = window.DmuxChatMessages;
  const chatScroll = window.DmuxChatScroll;
  const scrollController = chatScroll.createStickyScrollController();
  let lastConversationId = null;

  function post(message) {
    vscode.postMessage(message);
  }

  function isNarrow() {
    return window.innerWidth < RAIL_BREAKPOINT_PX;
  }

  function setHidden(element, hidden) {
    if (!element) {
      return;
    }
    element.hidden = hidden;
    if (hidden) {
      element.setAttribute('hidden', '');
    } else {
      element.removeAttribute('hidden');
    }
  }

  function applyRail() {
    const narrow = isNarrow();
    if (railOpen === null) {
      railOpen = !narrow;
    }
    ui.shell.classList.toggle('layout-narrow', narrow);
    ui.shell.classList.toggle('layout-wide', !narrow);
    ui.shell.classList.toggle('rail-open', railOpen);
    ui.shell.classList.toggle('rail-closed', !railOpen);
    setHidden(ui.railBackdrop, !(narrow && railOpen));
    ui.railToggle.setAttribute('aria-expanded', railOpen ? 'true' : 'false');
  }

  function closeRailIfNarrow() {
    if (isNarrow()) {
      railOpen = false;
      applyRail();
    }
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
    ui.noticeText.textContent = text;
    ui.notice.className = 'notice' + (text ? ' error' : '');
    setHidden(ui.notice, !text);
  }

  function renderWslOnboarding(view) {
    const notice = view.notice || '';
    ui.wslNoticeText.textContent = notice;
    setHidden(ui.wslNotice, !notice);
    const model = view.wslOnboarding || { visible: false };
    setHidden(ui.wslOnboarding, !model.visible);
    if (!model.visible) {
      return;
    }
    ui.wslOnboardingText.textContent = model.message || '';
    ui.wslDistroLabel.textContent = model.distroLabel || '';
    setHidden(ui.wslDistroLabel, !model.distroLabel);
    setHidden(ui.wslDistroPicker, !model.showDropdown);
    ui.wslDistroSelect.innerHTML = '';
    (model.distros || []).forEach(function (name) {
      const option = document.createElement('option');
      option.value = name;
      option.textContent = name;
      ui.wslDistroSelect.appendChild(option);
    });
    if (model.distro) {
      ui.wslDistroSelect.value = model.distro;
    }
    ui.wslInstallStatus.textContent = model.status || '';
    setHidden(ui.wslInstallStatus, !model.status);
    setHidden(ui.installWslBinary, !model.showInstall);
    ui.installWslBinary.disabled = Boolean(model.installDisabled || model.installing);
    ui.installWslBinary.textContent = model.installLabel || 'Install dmuxai in WSL';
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
        closeRailIfNarrow();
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
            closeRailIfNarrow();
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
          closeRailIfNarrow();
        });
        wrap.appendChild(add);
      }
      ui.worktreesList.appendChild(wrap);
    });
  }

  function setBadge(element, show, text) {
    setHidden(element, !show);
    element.textContent = show ? text : '';
  }

  function fileLinkSegments(text, segments) {
    if (Array.isArray(segments) && segments.length) {
      return segments;
    }
    if (window.DmuxFileLinks && typeof window.DmuxFileLinks.tokenizeFileLinks === 'function') {
      return window.DmuxFileLinks.tokenizeFileLinks(text || '');
    }
    return [{ type: 'text', text: text || '' }];
  }

  function renderLinkedText(container, text, segments) {
    container.textContent = '';
    fileLinkSegments(text, segments).forEach(function (part) {
      if (part && part.type === 'link' && part.path) {
        const button = document.createElement('button');
        button.type = 'button';
        button.className = 'file-link';
        button.textContent = part.raw || part.path;
        button.addEventListener('click', function () {
          const message = { type: 'openFile', path: part.path };
          if (part.line) {
            message.line = part.line;
          }
          if (part.column) {
            message.column = part.column;
          }
          post(message);
        });
        container.appendChild(button);
        return;
      }
      container.appendChild(document.createTextNode((part && part.text) || ''));
    });
  }

  function transcriptMetrics() {
    return {
      scrollTop: ui.transcript.scrollTop,
      clientHeight: ui.transcript.clientHeight,
      scrollHeight: ui.transcript.scrollHeight,
    };
  }

  function syncJumpButton() {
    setHidden(ui.jumpLatest, !scrollController.jumpVisible());
    if (ui.jumpLatest) {
      ui.jumpLatest.textContent = chatScroll.JUMP_LATEST_LABEL;
    }
  }

  function renderTranscript(messages, conversationId) {
    const conversationChanged = lastConversationId !== null && String(conversationId || '') !== String(lastConversationId || '');
    scrollController.onConversationChange(conversationId);
    lastConversationId = conversationId == null ? '' : String(conversationId);
    const metrics = transcriptMetrics();
    const plan = scrollController.planRender(messages, metrics, { conversationChanged: conversationChanged });
    if (!plan.rebuild) {
      syncJumpButton();
      return;
    }
    const previous = ui.transcript.scrollTop;
    chatMessages.renderTranscriptMessages(document, ui.transcript, messages, function (body, message) {
      renderLinkedText(body, message.content, message.segments);
    });
    const result = scrollController.afterRender(messages, transcriptMetrics(), plan);
    if (result.stickToBottom) {
      ui.transcript.scrollTop = ui.transcript.scrollHeight;
    } else {
      ui.transcript.scrollTop = previous;
    }
    syncJumpButton();
  }

  function jumpToLatest() {
    scrollController.onJumpToLatest();
    ui.transcript.scrollTop = ui.transcript.scrollHeight;
    syncJumpButton();
  }

  function render(view) {
    ui.status.textContent = view.status || '';
    ui.currentWorktree.textContent = view.currentWorktree || '';
    setBanner(view.error);
    renderWslOnboarding(view);
    const badges = view.badges || {};
    setBadge(ui.badgeAwaiting, badges.showAwaiting, 'awaiting ' + badges.awaitingLabel);
    setBadge(ui.badgeRunning, badges.showRunning, 'running ' + badges.runningLabel);
    setBadge(ui.railBadgeAwaiting, badges.showAwaiting, badges.awaitingLabel);
    setBadge(ui.railBadgeRunning, badges.showRunning, badges.runningLabel);
    renderWorktrees(view.worktrees);
    const graph = view.graphBar || { visible: false };
    setHidden(ui.graphBar, !graph.visible);
    ui.graphPhase.textContent = graph.phase || '';
    ui.graphSummary.textContent = graph.progress || graph.summary || '';
    renderTranscript(view.transcript || [], view.conversationId);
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
    if (view.plan) {
      renderLinkedText(ui.planBody, view.plan.text || '', view.plan.segments);
    } else {
      ui.planBody.textContent = '';
    }
    ui.specReview.hidden = !view.specReview;
    if (view.specReview) {
      renderLinkedText(ui.specReviewBody, view.specReview.text || '', view.specReview.segments);
    } else {
      ui.specReviewBody.textContent = '';
    }
    ui.interview.hidden = !view.interview;
    if (view.interview) {
      ui.interviewBody.textContent = view.interview.text || '';
    } else {
      ui.interviewBody.textContent = '';
    }
    applyRail();
  }

  ui.railToggle.addEventListener('click', function () {
    railOpen = !railOpen;
    applyRail();
  });
  ui.railBackdrop.addEventListener('click', function () {
    railOpen = false;
    applyRail();
  });
  window.addEventListener('keydown', function (event) {
    if (event.key === 'Escape' && isNarrow() && railOpen) {
      railOpen = false;
      applyRail();
    }
  });
  window.addEventListener('resize', function () {
    if (!isNarrow() && railOpen === false) {
      railOpen = true;
    }
    if (isNarrow() && railOpen === null) {
      railOpen = false;
    }
    applyRail();
  });

  function resumeStickToBottom() {
    scrollController.onUserSend();
    ui.transcript.scrollTop = ui.transcript.scrollHeight;
    syncJumpButton();
  }

  function sendComposer() {
    if (!ui.interview.hidden) {
      if (String(ui.input.value || '').trim()) {
        resumeStickToBottom();
      }
      post({ type: 'interviewAnswer', text: ui.input.value });
      return;
    }
    if (String(ui.input.value || '').trim()) {
      resumeStickToBottom();
    }
    post({ type: 'send', text: ui.input.value });
  }
  document.getElementById('send').addEventListener('click', sendComposer);
  ui.input.addEventListener('keydown', function (event) {
    if (event.key === 'Enter' && !event.shiftKey) {
      event.preventDefault();
      sendComposer();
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
    resumeStickToBottom();
    post({ type: 'newConversation' });
  });
  document.getElementById('worktreesNew').addEventListener('click', function () {
    resumeStickToBottom();
    post({ type: 'newConversation' });
    closeRailIfNarrow();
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
  document.getElementById('specApprove').addEventListener('click', function () {
    post({ type: 'specReviewDecision', decision: 'approve' });
  });
  document.getElementById('specEdit').addEventListener('click', function () {
    post({ type: 'specReviewDecision', decision: 'edit', feedback: ui.specReviewFeedback.value });
  });
  document.getElementById('specReject').addEventListener('click', function () {
    post({ type: 'specReviewDecision', decision: 'reject' });
  });
  document.getElementById('interviewYes').addEventListener('click', function () {
    resumeStickToBottom();
    post({ type: 'interviewAnswer', text: 'yes', acceptRecommended: true });
  });
  document.getElementById('interviewSend').addEventListener('click', function () {
    const answer = ui.interviewAnswer.value || ui.input.value;
    if (String(answer || '').trim()) {
      resumeStickToBottom();
    }
    post({ type: 'interviewAnswer', text: answer });
  });
  document.getElementById('interviewConfirm').addEventListener('click', function () {
    post({ type: 'interviewConfirm' });
  });
  document.getElementById('interviewCancel').addEventListener('click', function () {
    post({ type: 'interviewCancel' });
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
  ui.transcript.addEventListener('scroll', function () {
    scrollController.onUserScroll(transcriptMetrics());
    syncJumpButton();
  });
  ui.jumpLatest.addEventListener('click', function () {
    jumpToLatest();
  });
  ui.installWslBinary.addEventListener('click', function () {
    if (ui.installWslBinary.disabled) {
      return;
    }
    ui.installWslBinary.disabled = true;
    post({ type: 'installWslBinary' });
  });
  ui.wslDistroSelect.addEventListener('change', function () {
    post({ type: 'selectWslDistro', distro: ui.wslDistroSelect.value });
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

  applyRail();
  post({ type: 'ready' });
})();
