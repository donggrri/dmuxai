'use strict';

(function () {
  const vscode = acquireVsCodeApi();
  const workItemsApi = window.DmuxWorkItems || null;
  const workUi = workItemsApi ? workItemsApi.createWorkItemsUi(document) : null;
  const changedUi = window.DmuxChangedFiles
    ? window.DmuxChangedFiles.createSidebarChangedFiles(document)
    : null;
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
    specReview: document.getElementById('specReview'),
    specReviewBody: document.getElementById('specReviewBody'),
    interview: document.getElementById('interview'),
    interviewTitle: document.getElementById('interviewTitle'),
    interviewBody: document.getElementById('interviewBody'),
    interviewYes: document.getElementById('interviewYes'),
    interviewConfirm: document.getElementById('interviewConfirm'),
    interviewCancel: document.getElementById('interviewCancel'),
    agent: document.getElementById('agent'),
    model: document.getElementById('model'),
    input: document.getElementById('input'),
    badgeAwaiting: document.getElementById('badgeAwaiting'),
    badgeRunning: document.getElementById('badgeRunning'),
    railBadgeAwaiting: document.getElementById('railBadgeAwaiting'),
    railBadgeRunning: document.getElementById('railBadgeRunning'),
    graphPhase: document.getElementById('graphPhase'),
    graphSummary: document.getElementById('graphSummary'),
    graphStepper: document.getElementById('graphStepper'),
    phaseStepper: document.getElementById('phaseStepper'),
    phaseBadge: document.getElementById('phaseBadge'),
    worktreesTitle: document.getElementById('worktreesTitle'),
    worktreesList: document.getElementById('worktreesList'),
    attachTray: document.getElementById('attachTray'),
    attach: document.getElementById('attach'),
    workflowToggle: document.getElementById('workflowToggle'),
    attachInput: document.getElementById('attachInput'),
    send: document.getElementById('send'),
    composer: document.querySelector('.composer'),
    slashPaletteHost: document.getElementById('slashPaletteHost'),
    workflowConfirm: document.getElementById('workflowConfirm'),
    changedSummary: document.getElementById('changedSummary'),
    wslNotice: document.getElementById('wslNotice'),
    wslNoticeText: document.getElementById('wslNoticeText'),
    wslOnboarding: document.getElementById('wslOnboarding'),
    wslOnboardingText: document.getElementById('wslOnboardingText'),
    wslDistroLabel: document.getElementById('wslDistroLabel'),
    wslDistroPicker: document.getElementById('wslDistroPicker'),
    wslDistroSelect: document.getElementById('wslDistroSelect'),
    wslInstallStatus: document.getElementById('wslInstallStatus'),
    installWslBinary: document.getElementById('installWslBinary'),
    openRunners: document.getElementById('openRunners'),
    runnersPanel: document.getElementById('runnersPanel'),
    runnersRefresh: document.getElementById('runnersRefresh'),
    runnersClose: document.getElementById('runnersClose'),
    runnersLoading: document.getElementById('runnersLoading'),
    runnersError: document.getElementById('runnersError'),
    runnersList: document.getElementById('runnersList'),
    tabChat: document.getElementById('tabChat'),
    tabTodos: document.getElementById('tabTodos'),
    viewTabs: document.getElementById('viewTabs'),
    chatPane: document.getElementById('chatPane'),
    workPane: document.getElementById('workPane'),
    graphBar: document.getElementById('graphBar'),
  };
  const slashPaletteApi = window.DmuxSlashPalette || null;
  const slashPalette = slashPaletteApi && ui.input
    ? slashPaletteApi.createSlashPalette(document, {
        input: ui.input,
        host: ui.slashPaletteHost || ui.composer,
        onChoose: function () {
          updateSendEnabled();
        },
      })
    : null;
  const runnersApi = window.DmuxRunnersPanel;
  const runnersPanel = runnersApi && typeof runnersApi.createRunnersPanel === 'function'
    ? runnersApi.createRunnersPanel(document, {
        panel: ui.runnersPanel,
        loading: ui.runnersLoading,
        error: ui.runnersError,
        list: ui.runnersList,
        refresh: ui.runnersRefresh,
      })
    : null;
  const storedState = typeof vscode.getState === 'function' ? (vscode.getState() || {}) : {};
  let workTab = workItemsApi ? workItemsApi.restoreTab(storedState) : 'chat';
  let workFilter = 'all';
  let selectedWorkId = '';
  const collapsed = {};
  const collapsedSubs = {};
  let railOpen = null;
  const chatMessages = window.DmuxChatMessages;
  const chatScroll = window.DmuxChatScroll;
  const scrollController = chatScroll.createStickyScrollController();
  let lastConversationId = null;
  let lastChangesKey = '';
  let lastView = null;
  let compactPhaseId = '';
  let lastGatePhase = '';
  const gateComposer = window.DmuxGateUx && typeof window.DmuxGateUx.createGateComposer === 'function'
    ? window.DmuxGateUx.createGateComposer()
    : null;
  const interviewComposer = window.DmuxGateUx && typeof window.DmuxGateUx.createInterviewComposer === 'function'
    ? window.DmuxGateUx.createInterviewComposer()
    : null;
  const attachmentsApi = window.DmuxComposerAttachments;
  const pending = attachmentsApi ? attachmentsApi.createPendingStore() : null;

  function post(message) {
    vscode.postMessage(message);
  }

  function persistWorkTab() {
    if (typeof vscode.setState !== 'function') {
      return;
    }
    const prev = typeof vscode.getState === 'function' ? (vscode.getState() || {}) : {};
    const next = workItemsApi ? workItemsApi.persistState(prev, workTab) : Object.assign({}, prev, { workTab: workTab });
    vscode.setState(next);
  }

  function applyWorkTab() {
    const todos = workTab === 'todos';
    if (ui.tabChat) {
      ui.tabChat.setAttribute('aria-selected', todos ? 'false' : 'true');
      ui.tabChat.tabIndex = todos ? -1 : 0;
    }
    if (ui.tabTodos) {
      ui.tabTodos.setAttribute('aria-selected', todos ? 'true' : 'false');
      ui.tabTodos.tabIndex = todos ? 0 : -1;
    }
    setHidden(ui.chatPane, todos);
    setHidden(ui.workPane, !todos);
    if (todos) {
      setHidden(ui.graphBar, true);
    }
  }

  function renderWorkItems(view) {
    if (!workUi || !ui.workPane) {
      return;
    }
    const payload = (view && view.workItems) || {};
    workUi.render(ui.workPane, {
      items: payload.items || [],
      filter: workFilter,
      selectedId: selectedWorkId,
      width: window.innerWidth,
    }, function (message) {
      if (message && message.type === 'workFilter') {
        workFilter = message.filter || 'all';
        renderWorkItems(lastView);
        return;
      }
      if (message && message.type === 'selectWorkItem') {
        selectedWorkId = selectedWorkId === message.id ? '' : message.id;
        renderWorkItems(lastView);
        return;
      }
      if (message && message.type === 'runWorkItem') {
        post(message);
        selectWorkTab(workItemsApi.tabAfterSuccessfulRun());
        return;
      }
      post(message);
    });
  }

  function selectWorkTab(tab, notifyHost) {
    workTab = workItemsApi ? workItemsApi.normalizeTab(tab) : (tab === 'todos' ? 'todos' : 'chat');
    persistWorkTab();
    applyWorkTab();
    if (workTab === 'todos') {
      renderWorkItems(lastView);
    } else if (lastView) {
      render(lastView);
    }
    if (notifyHost !== false) {
      post({ type: 'selectWorkTab', tab: workTab });
    }
  }

  function isNarrow() {
    return window.innerWidth < RAIL_BREAKPOINT_PX;
  }

  function clearElement(element) {
    if (!element) {
      return;
    }
    while (element.firstChild) {
      element.removeChild(element.firstChild);
    }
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

  function clearElement(element) {
    while (element.firstChild) {
      element.removeChild(element.firstChild);
    }
  }

  function fillSelect(select, items, value) {
    clearElement(select);
    items.forEach(function (item) {
      const option = document.createElement('option');
      option.value = item.id;
      option.textContent = item.label || item.id;
      if (item.disabled) {
        option.disabled = true;
      }
      if (item.title) {
        option.title = item.title;
      }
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
    clearElement(ui.wslDistroSelect);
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
    clearElement(ui.worktreesList);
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
          const treeEntry = lastView && lastView.conversationTree && lastView.conversationTree.byId
            ? lastView.conversationTree.byId[conversation.id]
            : null;
          const children = treeEntry && treeEntry.hasSubtasks ? (treeEntry.children || []) : [];
          const selectedStep = lastView && lastView.selection ? lastView.selection.stepId : '';
          const branch = document.createElement('div');
          branch.className = 'conversation-branch';
          if (children.length) {
            const toggle = document.createElement('button');
            toggle.type = 'button';
            toggle.className = 'subtask-toggle';
            const collapsedNow = subtasksCollapsed(conversation.id);
            toggle.textContent = collapsedNow ? '▶' : '▼';
            toggle.setAttribute('aria-expanded', collapsedNow ? 'false' : 'true');
            toggle.setAttribute('aria-label', '하위 작업');
            toggle.addEventListener('click', function (event) {
              event.stopPropagation();
              collapsedSubs[conversation.id] = !collapsedNow;
              renderWorktrees(model);
            });
            branch.appendChild(toggle);
          }
          const row = document.createElement('button');
          row.type = 'button';
          row.className = 'conversation-row';
          if (conversation.active && !selectedStep) {
            row.classList.add('scope-active');
          }
          if (conversation.waiting) {
            row.classList.add('conversation-waiting');
          }
          const marker = document.createElement('span');
          marker.textContent = conversation.marker || (conversation.active ? '●' : '○');
          const title = document.createElement('span');
          title.className = 'conversation-title';
          title.textContent = conversation.title || conversation.id;
          if (conversation.waiting) {
            const waitIcon = document.createElement('span');
            waitIcon.className = 'conversation-waiting-icon';
            waitIcon.textContent = conversation.waitingIcon || '⚠';
            waitIcon.setAttribute('aria-label', 'Waiting');
            row.appendChild(marker);
            row.appendChild(waitIcon);
            row.appendChild(title);
          } else {
            row.appendChild(marker);
            row.appendChild(title);
          }
          const status = document.createElement('span');
          status.className = 'conversation-status';
          status.textContent = conversation.status || 'idle';
          row.appendChild(status);
          row.addEventListener('click', function () {
            if (!conversation.active) {
              post({
                type: 'switchConversation',
                path: group.path,
                current: group.current,
                available: group.available,
                id: conversation.id,
              });
            }
            post({ type: 'selectScope', stepId: '', conversationId: conversation.id });
            closeRailIfNarrow();
          });
          branch.appendChild(row);
          item.appendChild(branch);
          if (children.length && !subtasksCollapsed(conversation.id)) {
            const sub = document.createElement('ul');
            sub.className = 'subtask-list';
            children.forEach(function (child) {
              const subItem = document.createElement('li');
              const subRow = document.createElement('button');
              subRow.type = 'button';
              subRow.className = 'subtask-row';
              if (child.active) {
                subRow.classList.add('scope-active');
              }
              const subMarker = document.createElement('span');
              subMarker.textContent = child.marker || '○';
              const subTitle = document.createElement('span');
              subTitle.className = 'conversation-title';
              subTitle.textContent = child.title || child.id;
              subRow.appendChild(subMarker);
              subRow.appendChild(subTitle);
              if (child.agent) {
                const badge = document.createElement('span');
                badge.className = 'agent-badge';
                badge.textContent = child.agent;
                subRow.appendChild(badge);
              }
              subRow.addEventListener('click', function () {
                post({ type: 'selectScope', stepId: child.id, conversationId: conversation.id });
                closeRailIfNarrow();
              });
              subItem.appendChild(subRow);
              sub.appendChild(subItem);
            });
            item.appendChild(sub);
          }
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

  function subtasksCollapsed(conversationId) {
    if (Object.prototype.hasOwnProperty.call(collapsedSubs, conversationId)) {
      return collapsedSubs[conversationId];
    }
    const selection = lastView && lastView.selection;
    if (selection && selection.stepId && selection.conversationId === conversationId) {
      return false;
    }
    return isNarrow();
  }

  function renderPhaseStepper(model) {
    const stepper = model || { visible: false, phases: [], compact: {} };
    const narrow = isNarrow();
    const showStepper = Boolean(stepper.visible) && !narrow;
    const showBadge = Boolean(stepper.visible) && narrow;
    setHidden(ui.phaseStepper, !showStepper);
    setHidden(ui.phaseBadge, !showBadge);
    clearElement(ui.phaseStepper);
    compactPhaseId = stepper.compact && stepper.compact.phaseId ? stepper.compact.phaseId : '';
    ui.phaseBadge.textContent = showBadge && stepper.compact ? (stepper.compact.text || '') : '';
    ui.phaseBadge.className = 'phase-badge' + (stepper.compact && stepper.compact.status ? ' phase-' + stepper.compact.status : '');
    (stepper.phases || []).forEach(function (phase, index) {
      if (index > 0) {
        const sep = document.createElement('span');
        sep.className = 'phase-sep';
        sep.textContent = '›';
        ui.phaseStepper.appendChild(sep);
      }
      const button = document.createElement('button');
      button.type = 'button';
      button.className = 'phase-pill phase-' + (phase.status || 'pending');
      button.textContent = phase.text || '';
      if (phase.current) {
        button.setAttribute('aria-current', 'step');
      }
      button.addEventListener('click', function () {
        post({ type: 'selectPhase', phaseId: phase.id });
      });
      ui.phaseStepper.appendChild(button);
    });
  }

  function interviewPhaseKey(interview) {
    if (window.DmuxGateUx && typeof window.DmuxGateUx.interviewPhaseKey === 'function') {
      return window.DmuxGateUx.interviewPhaseKey(interview);
    }
    if (!interview) {
      return '';
    }
    return interview.canConfirm === true || interview.next === 'confirm' ? 'confirm' : 'answers';
  }

  function currentGate() {
    if (!lastView || !window.DmuxGateUx || typeof window.DmuxGateUx.activeGate !== 'function') {
      if (lastView && lastView.interview) {
        return { kind: interviewPhaseKey(lastView.interview), interview: lastView.interview };
      }
      if (lastView && lastView.plan) {
        return { kind: 'plan', plan: lastView.plan };
      }
      if (lastView && lastView.specReview) {
        return { kind: 'specReview', specReview: lastView.specReview };
      }
      return { kind: '' };
    }
    const stepScope = lastView.selection && lastView.selection.scope === 'step';
    if (stepScope) {
      return { kind: '' };
    }
    return window.DmuxGateUx.activeGate(lastView);
  }

  function insertComposerText(text) {
    if (!ui.input) {
      return;
    }
    const snippet = String(text == null ? '' : text);
    if (!snippet) {
      ui.input.focus();
      return;
    }
    const value = String(ui.input.value || '');
    let start = ui.input.selectionStart;
    let end = ui.input.selectionEnd;
    if (typeof start !== 'number' || start < 0) {
      start = value.length;
    }
    if (typeof end !== 'number' || end < 0) {
      end = start;
    }
    const before = value.slice(0, start);
    const after = value.slice(end);
    const padBefore = before && !/\s$/.test(before) ? ' ' : '';
    const padAfter = after && !/^\s/.test(after) ? ' ' : '';
    ui.input.value = before + padBefore + snippet + padAfter + after;
    const caret = before.length + padBefore.length + snippet.length + padAfter.length;
    if (typeof ui.input.setSelectionRange === 'function') {
      ui.input.setSelectionRange(caret, caret);
    }
    if (gateComposer) {
      gateComposer.setValue(ui.input.value);
    }
    if (interviewComposer) {
      interviewComposer.setValue(ui.input.value);
    }
    updateSendEnabled();
    ui.input.focus();
  }

  function focusComposer() {
    if (ui.input) {
      ui.input.focus();
    }
  }

  function clearComposerInput() {
    if (ui.input) {
      ui.input.value = '';
    }
    if (gateComposer) {
      gateComposer.setValue('');
    }
    if (interviewComposer) {
      interviewComposer.setValue('');
    }
    updateSendEnabled();
  }

  function applyComposerPlaceholder(gate) {
    if (!ui.input) {
      return;
    }
    if (window.DmuxGateUx && typeof window.DmuxGateUx.composerPlaceholder === 'function') {
      ui.input.placeholder = window.DmuxGateUx.composerPlaceholder(gate);
      return;
    }
    ui.input.placeholder = 'Message the selected agent';
  }

  function syncGateComposer(gate) {
    const nextPhase = gate && gate.kind ? String(gate.kind) : '';
    if (gateComposer) {
      const rendered = gateComposer.render(nextPhase);
      if (rendered.cleared) {
        clearComposerInput();
      } else {
        gateComposer.setValue(ui.input ? ui.input.value : '');
      }
    } else if (nextPhase !== lastGatePhase) {
      clearComposerInput();
    }
    lastGatePhase = nextPhase;
    applyComposerPlaceholder(gate);
  }

  function renderStepper(items) {
    if (!ui.graphStepper) {
      return;
    }
    ui.graphStepper.textContent = '';
    const steps = items || [];
    setHidden(ui.graphStepper, !steps.length);
    steps.forEach(function (step) {
      const item = document.createElement('li');
      item.textContent = step.label || '';
      if (step.current) {
        item.className = 'current';
      }
      ui.graphStepper.appendChild(item);
    });
  }

  function renderInterview(interview) {
    ui.interview.hidden = !interview;
    if (!interview) {
      ui.interviewBody.textContent = '';
      return;
    }
    const card = window.DmuxGateUx
      ? window.DmuxGateUx.interviewCard(interview)
      : null;
    if (ui.interviewTitle) {
      ui.interviewTitle.textContent = card ? card.title : 'Interview waiting for your answer';
    }
    ui.interviewBody.textContent = card ? (card.body || '') : '';
    if (!card) {
      return;
    }
    setHidden(ui.interviewYes, !card.showYes);
    setHidden(ui.interviewConfirm, !card.showConfirm);
    setHidden(ui.interviewCancel, !card.showCancel);
    setHidden(ui.interviewBody, !card.body);
  }

  function renderChangedFiles(card) {
    if (!card || !Array.isArray(card.files) || !card.files.length) {
      return;
    }
    const section = document.createElement('li');
    section.className = 'changed-files-card';
    section.setAttribute('data-slot', card.slot || 'changed-files');
    const title = document.createElement('div');
    title.className = 'role';
    title.textContent = '변경 파일';
    section.appendChild(title);
    const list = document.createElement('ul');
    card.files.forEach(function (file) {
      const item = document.createElement('li');
      const button = document.createElement('button');
      button.type = 'button';
      button.className = 'file-link';
      button.textContent = file.path || '';
      button.addEventListener('click', function () {
        post({ type: 'openFile', path: file.path });
      });
      item.appendChild(button);
      if (file.additions != null || file.deletions != null) {
        const stats = document.createElement('span');
        stats.textContent = ' +' + (file.additions || 0) + ' −' + (file.deletions || 0);
        item.appendChild(stats);
      }
      list.appendChild(item);
    });
    section.appendChild(list);
    ui.transcript.appendChild(section);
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

  function copyCode(text) {
    const value = String(text || '');
    if (navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
      navigator.clipboard.writeText(value).catch(function () {
        post({ type: 'copyText', text: value });
      });
      return;
    }
    post({ type: 'copyText', text: value });
  }

  function openFileLink(part) {
    const message = { type: 'openFile', path: part.path };
    if (part.line) {
      message.line = part.line;
    }
    if (part.column) {
      message.column = part.column;
    }
    post(message);
  }

  function renderMarkdownBody(container, text) {
    container.textContent = '';
    container.classList.add('md-body');
    container.classList.remove('plain');
    if (window.DmuxMarkdown && typeof window.DmuxMarkdown.mountMarkdown === 'function') {
      window.DmuxMarkdown.mountMarkdown(container, text || '', {
        fileLinks: window.DmuxFileLinks,
        onOpenFile: openFileLink,
        onCopy: copyCode,
      });
      return;
    }
    renderLinkedText(container, text, null);
  }

  function renderLinkedText(container, text, segments) {
    container.classList.add('plain');
    container.classList.remove('md-body');
    container.textContent = '';
    fileLinkSegments(text, segments).forEach(function (part) {
      if (part && part.type === 'link' && part.path) {
        const button = document.createElement('button');
        button.type = 'button';
        button.className = 'file-link';
        button.textContent = part.raw || part.path;
        button.addEventListener('click', function () {
          openFileLink(part);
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

  function withProgrammaticScroll(update) {
    scrollController.beginProgrammaticScroll();
    try {
      update();
    } finally {
      const release = function () {
        scrollController.endProgrammaticScroll();
      };
      if (typeof requestAnimationFrame === 'function') {
        requestAnimationFrame(release);
      } else {
        release();
      }
    }
  }

  function changesKeyOf(messages) {
    return (messages || []).map(function (message) {
      const card = message && message.changedFiles;
      if (!card || !card.files || !card.files.length) {
        return '';
      }
      return String(card.messageId || '') + ':' + card.title + ':' + card.files.map(function (file) {
        return [file.path, file.status, file.stats || ''].join('@');
      }).join(',');
    }).join('|');
  }

  function paintTranscript(messages) {
    chatMessages.renderTranscriptMessages(document, ui.transcript, messages, function (body, message) {
      if (window.DmuxMarkdown && window.DmuxMarkdown.assistantRole(message.role)) {
        renderMarkdownBody(body, message.content);
      } else {
        renderLinkedText(body, message.content, message.segments);
      }
    });
    const items = ui.transcript.children;
    (messages || []).forEach(function (message, index) {
      const item = items[index];
      if (item && message && message.streaming) {
        item.classList.add('streaming');
      }
      if (changedUi && item && message && message.changedFiles) {
        changedUi.renderCard(item, message.changedFiles, post);
      }
    });
  }

  function renderTranscript(messages, conversationId) {
    const conversationChanged = lastConversationId !== null && String(conversationId || '') !== String(lastConversationId || '');
    scrollController.onConversationChange(conversationId);
    lastConversationId = conversationId == null ? '' : String(conversationId);
    const metrics = transcriptMetrics();
    const plan = scrollController.planRender(messages, metrics, { conversationChanged: conversationChanged });
    const changesKey = changesKeyOf(messages);
    const changesChanged = changesKey !== lastChangesKey;
    if (!plan.rebuild && !changesChanged) {
      syncJumpButton();
      return;
    }
    lastChangesKey = changesKey;
    const previous = ui.transcript.scrollTop;
    withProgrammaticScroll(function () {
      paintTranscript(messages);
      if (!plan.rebuild) {
        ui.transcript.scrollTop = previous;
        return;
      }
      const result = scrollController.afterRender(messages, transcriptMetrics(), plan);
      if (result.stickToBottom) {
        ui.transcript.scrollTop = ui.transcript.scrollHeight;
      } else {
        ui.transcript.scrollTop = previous;
      }
    });
    syncJumpButton();
  }

  function jumpToLatest() {
    scrollController.onJumpToLatest();
    withProgrammaticScroll(function () {
      ui.transcript.scrollTop = ui.transcript.scrollHeight;
    });
    syncJumpButton();
  }

  function render(view) {
    lastView = view || {};
    if (ui.workflowToggle) {
      const wfOn = !!lastView.workflowEnabled;
      ui.workflowToggle.textContent = wfOn ? 'Workflow: ON' : 'Workflow: OFF';
      ui.workflowToggle.setAttribute('aria-pressed', wfOn ? 'true' : 'false');
      ui.workflowToggle.classList.toggle('is-on', wfOn);
    }
    if (slashPalette) {
      slashPalette.setCommands(lastView.commands || []);
    }
    if (slashPaletteApi && ui.workflowConfirm) {
      slashPaletteApi.renderWorkflowConfirm(
        document,
        ui.workflowConfirm,
        !!lastView.pendingWorkflowConfirm,
        function (answer) {
          resumeStickToBottom();
          post({ type: 'send', text: answer, attachments: [] });
        }
      );
    }
    ui.status.textContent = view.status || '';
    ui.currentWorktree.textContent = view.currentWorktree || '';
    if (view.error) {
      setBanner(view.error);
    } else if (view.runnersNotice) {
      ui.noticeText.textContent = view.runnersNotice;
      ui.notice.className = 'notice notice-info';
      setHidden(ui.notice, false);
    } else {
      setBanner('');
    }
    renderWslOnboarding(view);
    const badges = view.badges || {};
    const gateUx = window.DmuxGateUx;
    const waitingText = gateUx
      ? gateUx.waitingBadgeText({
          phase: badges.phase || '',
          interviewNext: view.interview && view.interview.next,
          count: badges.awaitingApproval,
        })
      : ('awaiting ' + (badges.awaitingLabel || ''));
    setBadge(ui.badgeAwaiting, badges.showAwaiting, waitingText);
    setBadge(ui.badgeRunning, badges.showRunning, 'running ' + badges.runningLabel);
    setBadge(ui.railBadgeAwaiting, badges.showAwaiting, waitingText);
    setBadge(ui.railBadgeRunning, badges.showRunning, badges.runningLabel);
    renderWorktrees(view.worktrees);
    const graph = view.graphBar || { visible: false };
    setHidden(ui.graphBar, workTab === 'todos' || !graph.visible);
    const graphStatus = gateUx
      ? gateUx.graphStatus({
          phase: graph.phase || '',
          progress: graph.progress || '',
          summary: graph.summary || '',
          interviewNext: view.interview && view.interview.next,
        })
      : { phase: graph.phase || '', detail: graph.progress || '', stepper: [] };
    ui.graphPhase.textContent = graphStatus.phase || '';
    ui.graphSummary.textContent = graphStatus.detail || '';
    renderStepper(graphStatus.stepper);
    const lines = Array.isArray(view.scopedTranscript) ? view.scopedTranscript : (view.transcript || []);
    const scopeKey = String(view.conversationId || '') + ':' + ((view.selection && view.selection.stepId) || 'main');
    renderTranscript(lines, scopeKey);
    const existingSlot = ui.transcript.querySelector('.changed-files-card');
    if (existingSlot) {
      existingSlot.remove();
    }
    if (view.selection && view.selection.scope === 'step') {
      renderChangedFiles(view.stepChangedFiles);
    }
    if (changedUi && ui.changedSummary) {
      changedUi.renderSummary(ui.changedSummary, view.changedFiles || { visible: false }, post);
    }
    const agents = view.agents || [];
    fillSelect(ui.agent, agents.map(function (agent) {
      return {
        id: agent.id,
        label: agent.label || agent.id,
        disabled: agent.allowed === false,
        title: agent.allowed === false ? '비활성 러너' : '',
      };
    }), view.selectedAgent);
    const selected = agents.find(function (agent) { return agent.id === view.selectedAgent; }) || agents[0];
    const models = (selected && selected.models) || [];
    fillSelect(ui.model, models.map(function (model) {
      return { id: model.id, label: model.label || model.id };
    }), selected && selected.model);
    const stepScope = view.selection && view.selection.scope === 'step';
    ui.plan.hidden = stepScope || !view.plan;
    if (view.plan) {
      renderLinkedText(ui.planBody, view.plan.text || '', view.plan.segments);
    } else {
      ui.planBody.textContent = '';
    }
    ui.specReview.hidden = stepScope || !view.specReview;
    if (view.specReview) {
      renderLinkedText(ui.specReviewBody, view.specReview.text || '', view.specReview.segments);
    } else {
      ui.specReviewBody.textContent = '';
    }
    renderInterview(stepScope ? null : view.interview);
    syncGateComposer(currentGate());
    applyRail();
    renderPhaseStepper(view.phaseStepper);
    applyWorkTab();
    if (workTab === 'todos') {
      renderWorkItems(view);
    }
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
    if (runnersPanel && runnersPanel.handleKey(event)) {
      post({ type: 'runnersClose' });
      return;
    }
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
    if (lastView) {
      renderPhaseStepper(lastView.phaseStepper);
      renderWorktrees(lastView.worktrees);
    }
  });

  function composerError(text) {
    setBanner(text || '');
    post({ type: 'composerError', text: text || '' });
  }

  function updateSendEnabled() {
    if (!ui.send) {
      return;
    }
    const canSend = pending ? pending.canSend(ui.input.value) : Boolean(ui.input.value.trim());
    ui.send.disabled = !canSend;
  }

  function renderAttachTray() {
    if (!ui.attachTray || !pending) {
      return;
    }
    ui.attachTray.textContent = '';
    const items = pending.items();
    setHidden(ui.attachTray, !items.length);
    items.forEach(function (item, index) {
      const wrap = document.createElement('div');
      wrap.className = 'attach-item';
      const img = document.createElement('img');
      img.className = 'attach-thumb';
      img.alt = 'Attached image ' + (index + 1);
      img.src = item.previewUrl;
      const remove = document.createElement('button');
      remove.type = 'button';
      remove.className = 'attach-remove';
      remove.setAttribute('aria-label', 'Remove image ' + (index + 1));
      remove.textContent = '×';
      remove.addEventListener('click', function () {
        pending.remove(item.id);
        renderAttachTray();
        updateSendEnabled();
      });
      wrap.appendChild(img);
      wrap.appendChild(remove);
      ui.attachTray.appendChild(wrap);
    });
    updateSendEnabled();
  }

  function addImageBytes(bytes, mime, name) {
    if (!pending || !attachmentsApi) {
      composerError('Image attachments are unavailable.');
      return;
    }
    const preview = attachmentsApi.previewDataUrl(mime || 'image/png', bytes);
    const added = pending.addBytes({ bytes: bytes, mime: mime, name: name }, preview);
    if (!added.ok) {
      composerError(added.error);
      return;
    }
    composerError('');
    renderAttachTray();
  }

  function readFileBytes(file, callback) {
    const reader = new FileReader();
    reader.onload = function () {
      callback(new Uint8Array(reader.result), file.type, file.name);
    };
    reader.onerror = function () {
      composerError('Could not read the image file.');
    };
    reader.readAsArrayBuffer(file);
  }

  function addFiles(fileList) {
    const files = Array.prototype.slice.call(fileList || []);
    files.forEach(function (file) {
      if (!file) {
        return;
      }
      readFileBytes(file, addImageBytes);
    });
  }

  function resumeStickToBottom() {
    scrollController.onUserSend();
    withProgrammaticScroll(function () {
      ui.transcript.scrollTop = ui.transcript.scrollHeight;
    });
    syncJumpButton();
  }

  function composerText() {
    const raw = ui.input.value;
    if (slashPaletteApi && slashPaletteApi.isSlashCommand(raw)) {
      return raw.trim();
    }
    return raw;
  }

  function sendComposer() {
    if (slashPalette && slashPalette.isOpen()) {
      slashPalette.close();
    }
    const text = composerText();
    const gate = currentGate();
    if (gate.kind) {
      const routed = window.DmuxGateUx && typeof window.DmuxGateUx.routeComposerSend === 'function'
        ? window.DmuxGateUx.routeComposerSend(gate, text)
        : null;
      if (!routed) {
        return;
      }
      resumeStickToBottom();
      if (gateComposer) {
        gateComposer.setValue(text);
        gateComposer.send(gate, text);
      }
      post(routed);
      clearComposerInput();
      return;
    }
    const images = pending ? pending.payload() : [];
    if (!text.trim() && !images.length) {
      return;
    }
    resumeStickToBottom();
    post({ type: 'send', text: text, attachments: images });
  }
  document.getElementById('send').addEventListener('click', sendComposer);
  ui.input.addEventListener('keydown', function (event) {
    if (slashPalette && slashPalette.handleKey(event)) {
      event.preventDefault();
      updateSendEnabled();
      return;
    }
    if (event.key === 'Enter' && !event.shiftKey) {
      event.preventDefault();
      sendComposer();
    }
  });
  ui.input.addEventListener('input', function () {
    updateSendEnabled();
    if (slashPalette) {
      slashPalette.refresh();
    }
  });
  ui.input.addEventListener('paste', function (event) {
    if (!attachmentsApi || !pending) {
      return;
    }
    const clipboard = event.clipboardData;
    if (!attachmentsApi.clipboardHasImage(clipboard)) {
      return;
    }
    event.preventDefault();
    attachmentsApi.clipboardImageItems(clipboard).forEach(function (item) {
      const file = item.getAsFile ? item.getAsFile() : null;
      if (file) {
        readFileBytes(file, addImageBytes);
        return;
      }
      if (item.bytes) {
        addImageBytes(item.bytes, item.type, item.name);
      }
    });
  });
  if (ui.attach && ui.attachInput) {
    ui.attach.addEventListener('click', function () {
      ui.attachInput.click();
    });
    ui.attachInput.addEventListener('change', function () {
      addFiles(ui.attachInput.files);
      ui.attachInput.value = '';
    });
  }
  if (ui.composer) {
    ui.composer.addEventListener('dragover', function (event) {
      event.preventDefault();
    });
    ui.composer.addEventListener('drop', function (event) {
      event.preventDefault();
      addFiles(event.dataTransfer && event.dataTransfer.files);
    });
  }
  ui.agent.addEventListener('change', function () {
    post({ type: 'selectAgent', agent: ui.agent.value });
  });
  ui.model.addEventListener('change', function () {
    post({ type: 'selectModel', agent: ui.agent.value, model: ui.model.value });
  });
  if (ui.workflowToggle) {
    ui.workflowToggle.addEventListener('click', function () {
      post({ type: 'toggleWorkflow', enabled: !lastView.workflowEnabled });
    });
  }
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
  document.getElementById('specApprove').addEventListener('click', function () {
    post({ type: 'specReviewDecision', decision: 'approve' });
  });
  document.getElementById('specReject').addEventListener('click', function () {
    post({ type: 'specReviewDecision', decision: 'reject' });
  });
  document.getElementById('interviewYes').addEventListener('click', function () {
    resumeStickToBottom();
    post({ type: 'interviewAnswer', text: 'yes', acceptRecommended: true });
    clearComposerInput();
  });
  document.getElementById('interviewConfirm').addEventListener('click', function () {
    const revision = ui.input ? ui.input.value : '';
    const payload = window.DmuxGateUx && typeof window.DmuxGateUx.confirmPayload === 'function'
      ? window.DmuxGateUx.confirmPayload(revision)
      : (interviewComposer ? interviewComposer.confirm(revision) : { type: 'interviewConfirm', revision: revision });
    post(payload);
    clearComposerInput();
  });
  document.getElementById('interviewCancel').addEventListener('click', function () {
    post({ type: 'interviewCancel' });
  });
  document.getElementById('openDashboard').addEventListener('click', function () {
    post({ type: 'openDashboard' });
  });
  document.getElementById('openFullView').addEventListener('click', function () {
    post({ type: 'openFullView' });
  });
  ui.phaseBadge.addEventListener('click', function () {
    if (!compactPhaseId) {
      return;
    }
    post({ type: 'selectPhase', phaseId: compactPhaseId });
  });
  document.getElementById('graphDetails').addEventListener('click', function () {
    post({ type: 'openDashboard' });
  });
  if (ui.openRunners) {
    ui.openRunners.addEventListener('click', function () {
      if (runnersPanel) {
        runnersPanel.open();
      }
      post({ type: 'runnersOpen' });
    });
  }
  if (ui.runnersClose) {
    ui.runnersClose.addEventListener('click', function () {
      if (runnersPanel) {
        runnersPanel.close();
      }
      post({ type: 'runnersClose' });
    });
  }
  if (ui.runnersRefresh) {
    ui.runnersRefresh.addEventListener('click', function () {
      post({ type: 'runnersRefresh' });
    });
  }
  if (runnersPanel) {
    runnersPanel.setHandlers({
      onToggle: function (runner, enabled) {
        post({ type: 'runnersSetEnabled', runner: runner, enabled: enabled });
      },
      onClose: function () {
        post({ type: 'runnersClose' });
      },
    });
  }
  document.getElementById('dismissError').addEventListener('click', function () {
    setBanner('');
    post({ type: 'dismissError' });
  });
  ui.transcript.addEventListener('scroll', function () {
    if (scrollController.isProgrammaticScroll()) {
      return;
    }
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
      clearComposerInput();
      if (pending) {
        pending.clear();
        renderAttachTray();
      }
    }
    if (message.type === 'composerError') {
      setBanner(message.text || '');
    }
    if (message.type === 'runners' && runnersPanel) {
      const panel = message.panel || {};
      if (panel.open) {
        runnersPanel.open();
      } else {
        runnersPanel.close();
      }
      runnersPanel.render(panel);
    }
    if (message.type === 'selectWorkTab') {
      selectWorkTab(message.tab, false);
    }
    if (message.type === 'insertComposerText') {
      insertComposerText(message.text);
    }
    if (message.type === 'focusComposer') {
      focusComposer();
    }
  });

  if (ui.tabChat) {
    ui.tabChat.addEventListener('click', function () {
      selectWorkTab('chat');
    });
  }
  if (ui.tabTodos) {
    ui.tabTodos.addEventListener('click', function () {
      selectWorkTab('todos');
    });
  }
  if (ui.viewTabs) {
    ui.viewTabs.addEventListener('keydown', function (event) {
      if (!workItemsApi) {
        return;
      }
      const next = workItemsApi.nextTab(workTab, event.key);
      if (next !== workTab || event.key === 'Home' || event.key === 'End' || event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
        event.preventDefault();
        selectWorkTab(next);
        if (next === 'todos' && ui.tabTodos) {
          ui.tabTodos.focus();
        } else if (ui.tabChat) {
          ui.tabChat.focus();
        }
      }
    });
  }

  applyRail();
  applyWorkTab();
  updateSendEnabled();
  post({ type: 'ready' });
  post({ type: 'selectWorkTab', tab: workTab });
})();
