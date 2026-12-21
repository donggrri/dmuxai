'use strict';

// UX-5110 / NFR-5115: classify transcript roles and build XSS-safe message rows.

(function (root, factory) {
  if (typeof module === 'object' && module.exports) {
    module.exports = factory();
  } else {
    root.DmuxChatMessages = factory();
  }
})(typeof self !== 'undefined' ? self : this, function () {
  function classifyRole(role) {
    const value = String(role || '').toLowerCase();
    if (value === 'user') {
      return 'user';
    }
    if (value === 'system' || value === 'activity') {
      return 'system';
    }
    return 'agent';
  }

  function messagePresentation(message) {
    const kind = classifyRole(message && message.role);
    const agent = message && message.agent ? String(message.agent) : '';
    if (kind === 'user') {
      return {
        kind: 'user',
        itemClass: 'msg msg-user',
        cardClass: 'msg-card msg-card-user',
        headClass: 'msg-head msg-head-user',
        roleClass: 'role role-user',
        badgeClass: '',
        badgeText: '',
        roleLabel: 'You',
        showCard: true,
        showBadge: false,
      };
    }
    if (kind === 'system') {
      return {
        kind: 'system',
        itemClass: 'msg msg-system',
        cardClass: '',
        headClass: 'msg-head msg-head-system',
        roleClass: 'role role-system',
        badgeClass: '',
        badgeText: '',
        roleLabel: 'System',
        showCard: false,
        showBadge: false,
      };
    }
    return {
      kind: 'agent',
      itemClass: 'msg msg-agent',
      cardClass: '',
      headClass: 'msg-head msg-head-agent',
      roleClass: 'role role-agent',
      badgeClass: 'agent-badge',
      badgeText: agent || 'Agent',
      roleLabel: agent ? 'Agent · ' + agent : 'Agent',
      showCard: false,
      showBadge: true,
    };
  }

  function transcriptFingerprint(messages) {
    return JSON.stringify((messages || []).map(function (message) {
      return [
        message && message.id != null ? String(message.id) : '',
        message && message.role ? String(message.role) : '',
        message && message.agent ? String(message.agent) : '',
        message && message.content ? String(message.content) : '',
      ];
    }));
  }

  function transcriptsEqual(left, right) {
    return transcriptFingerprint(left) === transcriptFingerprint(right);
  }

  function clearChildren(element) {
    if (!element) {
      return;
    }
    while (element.firstChild) {
      element.removeChild(element.firstChild);
    }
  }

  function createMessageElement(doc, message, renderBody) {
    const presentation = messagePresentation(message);
    const item = doc.createElement('li');
    item.className = presentation.itemClass;
    if (message && message.id != null) {
      item.setAttribute('data-message-id', String(message.id));
    }
    item.setAttribute('data-role', presentation.kind);

    const host = presentation.showCard ? doc.createElement('div') : item;
    if (presentation.showCard) {
      host.className = presentation.cardClass;
      item.appendChild(host);
    }

    const head = doc.createElement('div');
    head.className = presentation.headClass;
    if (presentation.showBadge) {
      const badge = doc.createElement('span');
      badge.className = presentation.badgeClass;
      badge.textContent = presentation.badgeText;
      head.appendChild(badge);
    }
    const role = doc.createElement('span');
    role.className = presentation.roleClass;
    role.textContent = presentation.roleLabel;
    head.appendChild(role);
    host.appendChild(head);

    const body = doc.createElement('div');
    body.className = 'message-body';
    if (typeof renderBody === 'function') {
      renderBody(body, message || {});
    } else {
      body.textContent = (message && message.content) || '';
    }
    host.appendChild(body);
    return item;
  }

  function renderTranscriptMessages(doc, list, messages, renderBody) {
    clearChildren(list);
    (messages || []).forEach(function (message) {
      list.appendChild(createMessageElement(doc, message, renderBody));
    });
  }

  return {
    classifyRole: classifyRole,
    messagePresentation: messagePresentation,
    transcriptFingerprint: transcriptFingerprint,
    transcriptsEqual: transcriptsEqual,
    clearChildren: clearChildren,
    createMessageElement: createMessageElement,
    renderTranscriptMessages: renderTranscriptMessages,
  };
});
