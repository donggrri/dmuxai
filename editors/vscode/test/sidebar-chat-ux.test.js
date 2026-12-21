'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');

const root = path.join(__dirname, '..');
const {
  classifyRole,
  messagePresentation,
  transcriptFingerprint,
  createMessageElement,
  renderTranscriptMessages,
} = require('../lib/chatMessages');
const {
  STICKY_BOTTOM_PX,
  JUMP_LATEST_LABEL,
  isNearBottom,
  distanceFromBottom,
  createStickyScrollController,
  applyTranscriptUpdate,
} = require('../lib/chatScroll');

function fakeNode(tag) {
  const node = {
    tagName: String(tag || 'div').toUpperCase(),
    className: '',
    attributes: {},
    children: [],
    parentNode: null,
    _text: '',
    get firstChild() {
      return this.children[0] || null;
    },
    get textContent() {
      if (!this.children.length) {
        return this._text;
      }
      return this.children.map(function (child) {
        return child.textContent || '';
      }).join('');
    },
    set textContent(value) {
      this._text = String(value == null ? '' : value);
      this.children = [];
    },
    appendChild(child) {
      child.parentNode = this;
      this.children.push(child);
      return child;
    },
    removeChild(child) {
      this.children = this.children.filter(function (item) {
        return item !== child;
      });
      child.parentNode = null;
      return child;
    },
    setAttribute(name, value) {
      this.attributes[name] = String(value);
    },
    getAttribute(name) {
      return this.attributes[name];
    },
  };
  return node;
}

function fakeDocument() {
  return {
    createElement: fakeNode,
    createTextNode(text) {
      const node = fakeNode('#text');
      node.textContent = text;
      return node;
    },
  };
}

function collectClasses(node, into) {
  const classes = into || [];
  if (node.className) {
    String(node.className).split(/\s+/).forEach(function (name) {
      if (name) {
        classes.push(name);
      }
    });
  }
  (node.children || []).forEach(function (child) {
    collectClasses(child, classes);
  });
  return classes;
}

function fakeViewport(options) {
  const viewport = {
    scrollTop: (options && options.scrollTop) || 0,
    clientHeight: (options && options.clientHeight) || 200,
    scrollHeight: (options && options.scrollHeight) || 200,
    rebuilds: 0,
    rebuild: function (messages) {
      this.rebuilds += 1;
      const chars = (messages || []).reduce(function (sum, message) {
        return sum + String((message && message.content) || '').length;
      }, 0);
      this.scrollHeight = Math.max(this.clientHeight, 40 + chars * 8 + (messages || []).length * 24);
      this.scrollTop = 0;
    },
  };
  return viewport;
}

function longMessages(count) {
  const messages = [];
  for (let i = 0; i < count; i += 1) {
    messages.push({
      id: 'm' + i,
      role: i % 2 === 0 ? 'user' : 'agent',
      agent: i % 2 === 0 ? '' : 'codex',
      content: 'message body ' + i + ' ' + 'x'.repeat(40),
    });
  }
  return messages;
}

describe('sidebar chat ux and sticky scroll', () => {
  it('tc_5110_sidebar_message_role_styling', () => {
    // TC-5110 / UX-5110 / NFR-5115
    assert.equal(classifyRole('user'), 'user');
    assert.equal(classifyRole('agent'), 'agent');
    assert.equal(classifyRole('system'), 'system');
    assert.equal(classifyRole('activity'), 'system');
    assert.equal(classifyRole(''), 'agent');

    const user = messagePresentation({ role: 'user', content: 'hello' });
    assert.equal(user.kind, 'user');
    assert.match(user.itemClass, /\bmsg-user\b/);
    assert.match(user.cardClass, /\bmsg-card-user\b/);
    assert.equal(user.showCard, true);
    assert.equal(user.roleLabel, 'You');

    const agent = messagePresentation({ role: 'agent', agent: 'codex', content: 'reply' });
    assert.equal(agent.kind, 'agent');
    assert.match(agent.itemClass, /\bmsg-agent\b/);
    assert.equal(agent.showBadge, true);
    assert.equal(agent.badgeClass, 'agent-badge');
    assert.equal(agent.badgeText, 'codex');
    assert.equal(agent.showCard, false);

    const system = messagePresentation({ role: 'system', content: 'note' });
    assert.equal(system.kind, 'system');
    assert.match(system.itemClass, /\bmsg-system\b/);
    assert.equal(system.roleLabel, 'System');

    const doc = fakeDocument();
    const userNode = createMessageElement(doc, { id: 'u1', role: 'user', content: 'ship it' });
    const agentNode = createMessageElement(doc, { id: 'a1', role: 'agent', agent: 'cursor', content: 'done' });
    const systemNode = createMessageElement(doc, { id: 's1', role: 'system', content: 'ready' });
    assert.equal(userNode.className, 'msg msg-user');
    assert.equal(userNode.getAttribute('data-role'), 'user');
    assert.ok(collectClasses(userNode).includes('msg-card-user'));
    assert.equal(agentNode.className, 'msg msg-agent');
    assert.ok(collectClasses(agentNode).includes('agent-badge'));
    assert.equal(systemNode.className, 'msg msg-system');
    assert.ok(collectClasses(systemNode).includes('role-system'));

    const css = fs.readFileSync(path.join(root, 'media', 'sidebar.css'), 'utf8');
    assert.match(css, /\.msg-card-user[\s\S]*border-radius:\s*10px/);
    assert.match(css, /\.msg-card-user[\s\S]*--vscode-input-background/);
    assert.match(css, /\.msg-card-user[\s\S]*--vscode-input-border/);
    assert.match(css, /\.agent-badge[\s\S]*--vscode-badge-background/);
    assert.match(css, /\.msg-system[\s\S]*--vscode-descriptionForeground/);
    assert.match(css, /\.jump-latest[\s\S]*--vscode-button-background/);
    assert.match(css, /\.jump-latest[\s\S]*--vscode-button-foreground/);
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.match(html, /id="jumpLatest"/);
    assert.match(html, /↓ 최신으로/);
    assert.match(html, /\{\{chatMessagesUri\}\}/);
    assert.match(html, /\{\{chatScrollUri\}\}/);
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(script, /renderTranscriptMessages/);
    assert.match(script, /createStickyScrollController/);
    assert.match(script, /assistantRole/);
    assert.match(script, /renderMarkdownBody/);
    assert.doesNotMatch(script, /ui\.transcript\.innerHTML/);
  });

  it('tc_5111_idle_poll_preserves_scroll_top', () => {
    // TC-5111 / UX-5111
    const messages = longMessages(12);
    const viewport = fakeViewport();
    const controller = createStickyScrollController();
    applyTranscriptUpdate(viewport, controller, messages);
    assert.ok(viewport.scrollHeight > viewport.clientHeight + 48);
    viewport.scrollTop = 120;
    controller.onUserScroll(viewport);
    assert.equal(controller.stickToBottom(), false);
    const rebuildsAfterFirst = viewport.rebuilds;

    for (let i = 0; i < 3; i += 1) {
      const result = applyTranscriptUpdate(viewport, controller, messages.map(function (message) {
        return Object.assign({}, message);
      }));
      assert.equal(result.rebuilt, false);
      assert.equal(viewport.scrollTop, 120);
    }
    assert.equal(viewport.rebuilds, rebuildsAfterFirst);
    assert.equal(controller.rebuildCount(), 1);
    assert.equal(controller.jumpVisible(), false);

    const headerOnly = messages.slice();
    applyTranscriptUpdate(viewport, controller, headerOnly);
    assert.equal(viewport.scrollTop, 120);
    assert.equal(transcriptFingerprint(messages), transcriptFingerprint(headerOnly));
  });

  it('tc_5112_streaming_pause_and_jump_latest', () => {
    // TC-5112 / UX-5112 / UX-5113
    assert.equal(STICKY_BOTTOM_PX, 48);
    assert.equal(JUMP_LATEST_LABEL, '↓ 최신으로');
    const near = { scrollTop: 552, clientHeight: 200, scrollHeight: 800 };
    assert.equal(distanceFromBottom(near), 48);
    assert.equal(isNearBottom(near), true);
    const far = { scrollTop: 551, clientHeight: 200, scrollHeight: 800 };
    assert.equal(distanceFromBottom(far), 49);
    assert.equal(isNearBottom(far), false);

    const messages = longMessages(10);
    const viewport = fakeViewport();
    const controller = createStickyScrollController();
    applyTranscriptUpdate(viewport, controller, messages);
    viewport.scrollTop = 80;
    controller.onUserScroll(viewport);
    assert.equal(controller.stickToBottom(), false);

    const streamed = messages.concat([{
      id: 'stream',
      role: 'agent',
      agent: 'codex',
      content: 'partial reply chunk',
    }]);
    const paused = applyTranscriptUpdate(viewport, controller, streamed);
    assert.equal(paused.rebuilt, true);
    assert.equal(viewport.scrollTop, 80);
    assert.equal(paused.stickToBottom, false);
    assert.equal(controller.jumpVisible(), true);
    assert.equal(controller.state().jumpLabel, '↓ 최신으로');

    const grown = streamed.map(function (message, index) {
      if (index !== streamed.length - 1) {
        return message;
      }
      return Object.assign({}, message, { content: message.content + ' more tokens' });
    });
    applyTranscriptUpdate(viewport, controller, grown);
    assert.equal(viewport.scrollTop, 80);
    assert.equal(controller.jumpVisible(), true);

    controller.onJumpToLatest();
    viewport.scrollTop = viewport.scrollHeight - viewport.clientHeight;
    assert.equal(controller.stickToBottom(), true);
    assert.equal(controller.jumpVisible(), false);

    const afterJump = grown.concat([{ id: 'n1', role: 'system', content: 'continued' }]);
    applyTranscriptUpdate(viewport, controller, afterJump);
    assert.equal(controller.stickToBottom(), true);
    assert.equal(viewport.scrollTop, viewport.scrollHeight - viewport.clientHeight);

    viewport.scrollTop = 60;
    controller.onUserScroll(viewport);
    const later = afterJump.concat([{ id: 'n2', role: 'agent', agent: 'codex', content: 'later chunk' }]);
    applyTranscriptUpdate(viewport, controller, later);
    assert.equal(viewport.scrollTop, 60);
    assert.equal(controller.jumpVisible(), true);

    viewport.scrollTop = viewport.scrollHeight - viewport.clientHeight;
    controller.onUserScroll(viewport);
    assert.equal(controller.stickToBottom(), true);
    assert.equal(controller.jumpVisible(), false);
    const follow = later.concat([{ id: 'n3', role: 'agent', agent: 'codex', content: 'follow bottom' }]);
    applyTranscriptUpdate(viewport, controller, follow);
    assert.equal(viewport.scrollTop, viewport.scrollHeight - viewport.clientHeight);
  });

  it('tc_5113_send_resumes_stick_to_bottom', () => {
    // TC-5113 / UX-5114
    const messages = longMessages(10);
    const viewport = fakeViewport();
    const controller = createStickyScrollController();
    applyTranscriptUpdate(viewport, controller, messages);
    viewport.scrollTop = 70;
    controller.onUserScroll(viewport);
    applyTranscriptUpdate(viewport, controller, messages.concat([{
      id: 'stream',
      role: 'agent',
      agent: 'codex',
      content: 'still writing',
    }]));
    assert.equal(viewport.scrollTop, 70);
    assert.equal(controller.jumpVisible(), true);

    controller.onUserSend();
    const sent = messages.concat([
      { id: 'stream', role: 'agent', agent: 'codex', content: 'still writing' },
      { id: 'u-new', role: 'user', content: 'please continue' },
    ]);
    const result = applyTranscriptUpdate(viewport, controller, sent, { forceBottom: true });
    assert.equal(result.stickToBottom, true);
    assert.equal(controller.jumpVisible(), false);
    assert.equal(viewport.scrollTop, viewport.scrollHeight - viewport.clientHeight);

    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(script, /onUserSend/);
    assert.match(script, /resumeStickToBottom/);
    assert.match(script, /jumpLatest/);
  });

  it('tc_5114_transcript_avoids_untrusted_innerhtml', () => {
    // TC-5114 / UX-5110 / NFR-5115
    const doc = fakeDocument();
    const list = fakeNode('ol');
    const payload = '<script>alert(1)</script> see docs/plan.md';
    renderTranscriptMessages(doc, list, [{
      id: 'x1',
      role: 'agent',
      agent: 'codex',
      content: payload,
    }], function (body, message) {
      body.textContent = message.content;
    });
    assert.equal(list.children.length, 1);
    assert.match(list.children[0].textContent, /<script>alert\(1\)<\/script>/);
    assert.equal(Object.prototype.hasOwnProperty.call(list, 'innerHTML'), false);

    const helper = fs.readFileSync(path.join(root, 'lib', 'chatMessages.js'), 'utf8');
    assert.doesNotMatch(helper, /innerHTML/);
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(script, /renderLinkedText/);
    assert.match(script, /createTextNode/);
    assert.doesNotMatch(script, /message-body[\s\S]{0,80}innerHTML/);
    assert.doesNotMatch(script, /ui\.transcript\.innerHTML/);
  });

  it('tc_5115_programmatic_scroll_guard_keeps_stick', () => {
    // TC-5115 / UX-5112
    const messages = longMessages(10);
    const viewport = fakeViewport();
    const controller = createStickyScrollController();
    viewport.onScroll = function () {
      controller.onUserScroll(viewport);
    };
    applyTranscriptUpdate(viewport, controller, messages);
    assert.equal(controller.stickToBottom(), true);
    assert.ok(viewport.scrollHeight > viewport.clientHeight + 48);

    const streamed = messages.concat([{
      id: 'stream',
      role: 'agent',
      agent: 'codex',
      content: 'partial reply chunk',
    }]);
    applyTranscriptUpdate(viewport, controller, streamed);
    assert.equal(controller.stickToBottom(), true);
    assert.equal(controller.jumpVisible(), false);
    assert.equal(viewport.scrollTop, viewport.scrollHeight - viewport.clientHeight);

    controller.beginProgrammaticScroll();
    viewport.scrollTop = 0;
    controller.onUserScroll(viewport);
    assert.equal(controller.isProgrammaticScroll(), true);
    assert.equal(controller.stickToBottom(), true);
    controller.endProgrammaticScroll();
    controller.onUserScroll(viewport);
    assert.equal(controller.stickToBottom(), false);

    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(script, /beginProgrammaticScroll/);
    assert.match(script, /isProgrammaticScroll/);
    assert.match(script, /withProgrammaticScroll/);
  });
});
