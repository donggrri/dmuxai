'use strict';

// UX-5111..UX-5114: sticky-bottom transcript scroll that survives idle polls.

(function (root, factory) {
  if (typeof module === 'object' && module.exports) {
    module.exports = factory(typeof require === 'function' ? require('./chatMessages') : root.DmuxChatMessages);
  } else {
    root.DmuxChatScroll = factory(root.DmuxChatMessages);
  }
})(typeof self !== 'undefined' ? self : this, function (chatMessages) {
  const STICKY_BOTTOM_PX = 48;
  const JUMP_LATEST_LABEL = '↓ 최신으로';
  const fingerprintOf = chatMessages && chatMessages.transcriptFingerprint
    ? chatMessages.transcriptFingerprint
    : function (messages) {
      return JSON.stringify(messages || []);
    };

  function metricsOf(viewport) {
    const source = viewport || {};
    return {
      scrollTop: Number(source.scrollTop) || 0,
      clientHeight: Number(source.clientHeight) || 0,
      scrollHeight: Number(source.scrollHeight) || 0,
    };
  }

  function distanceFromBottom(viewport) {
    const metrics = metricsOf(viewport);
    return Math.max(0, metrics.scrollHeight - metrics.clientHeight - metrics.scrollTop);
  }

  function isNearBottom(viewport, thresholdPx) {
    const threshold = thresholdPx == null ? STICKY_BOTTOM_PX : Number(thresholdPx);
    return distanceFromBottom(viewport) <= threshold;
  }

  function createStickyScrollController(options) {
    const thresholdPx = (options && options.thresholdPx) || STICKY_BOTTOM_PX;
    let stickToBottom = true;
    let showJump = false;
    let lastFingerprint = null;
    let lastConversationId = null;
    let rebuildCount = 0;
    let programmaticScroll = 0;

    function snapshot() {
      return {
        stickToBottom: stickToBottom,
        showJump: showJump,
        jumpLabel: JUMP_LATEST_LABEL,
        thresholdPx: thresholdPx,
        rebuildCount: rebuildCount,
        lastFingerprint: lastFingerprint,
        programmaticScroll: programmaticScroll > 0,
      };
    }

    return {
      thresholdPx: thresholdPx,
      jumpLabel: JUMP_LATEST_LABEL,
      state: snapshot,
      stickToBottom: function () {
        return stickToBottom;
      },
      jumpVisible: function () {
        return showJump;
      },
      rebuildCount: function () {
        return rebuildCount;
      },
      beginProgrammaticScroll: function () {
        programmaticScroll += 1;
        return snapshot();
      },
      endProgrammaticScroll: function () {
        programmaticScroll = Math.max(0, programmaticScroll - 1);
        return snapshot();
      },
      isProgrammaticScroll: function () {
        return programmaticScroll > 0;
      },
      onUserScroll: function (viewport) {
        if (programmaticScroll > 0) {
          return snapshot();
        }
        if (isNearBottom(viewport, thresholdPx)) {
          stickToBottom = true;
          showJump = false;
        } else {
          stickToBottom = false;
        }
        return snapshot();
      },
      onUserSend: function () {
        stickToBottom = true;
        showJump = false;
        return snapshot();
      },
      onJumpToLatest: function () {
        stickToBottom = true;
        showJump = false;
        return snapshot();
      },
      onConversationChange: function (conversationId) {
        const next = conversationId == null ? '' : String(conversationId);
        if (lastConversationId !== null && next !== lastConversationId) {
          stickToBottom = true;
          showJump = false;
          lastFingerprint = null;
        }
        lastConversationId = next;
        return snapshot();
      },
      planRender: function (messages, viewport, renderOptions) {
        const fingerprint = fingerprintOf(messages);
        const conversationChanged = Boolean(renderOptions && renderOptions.conversationChanged);
        const forceBottom = Boolean(renderOptions && renderOptions.forceBottom) || conversationChanged;
        const unchanged = lastFingerprint !== null && fingerprint === lastFingerprint && !conversationChanged;
        if (unchanged) {
          return {
            unchanged: true,
            rebuild: false,
            stickToBottom: stickToBottom,
            showJump: showJump,
            restoreScrollTop: metricsOf(viewport).scrollTop,
            forceBottom: false,
          };
        }
        return {
          unchanged: false,
          rebuild: true,
          stickToBottom: forceBottom || stickToBottom,
          showJump: showJump,
          restoreScrollTop: metricsOf(viewport).scrollTop,
          forceBottom: forceBottom,
          contentChanged: lastFingerprint !== null,
        };
      },
      afterRender: function (messages, viewport, plan) {
        const fingerprint = fingerprintOf(messages);
        const contentChanged = lastFingerprint !== null && fingerprint !== lastFingerprint;
        lastFingerprint = fingerprint;
        if (plan && plan.rebuild) {
          rebuildCount += 1;
        }
        if ((plan && plan.forceBottom) || stickToBottom) {
          stickToBottom = true;
          showJump = false;
          return {
            scrollTop: metricsOf(viewport).scrollHeight,
            stickToBottom: true,
            showJump: false,
          };
        }
        if (contentChanged || (plan && plan.contentChanged)) {
          showJump = true;
        }
        return {
          scrollTop: plan && plan.restoreScrollTop != null ? plan.restoreScrollTop : metricsOf(viewport).scrollTop,
          stickToBottom: false,
          showJump: showJump,
        };
      },
    };
  }

  function applyTranscriptUpdate(viewport, controller, messages, renderOptions) {
    const plan = controller.planRender(messages, viewport, renderOptions);
    if (!plan.rebuild) {
      return {
        rebuilt: false,
        scrollTop: viewport.scrollTop,
        showJump: controller.jumpVisible(),
        stickToBottom: controller.stickToBottom(),
      };
    }
    const previous = viewport.scrollTop;
    controller.beginProgrammaticScroll();
    try {
      if (typeof viewport.rebuild === 'function') {
        viewport.rebuild(messages);
      }
      if (typeof viewport.onScroll === 'function') {
        viewport.onScroll();
      }
      if (viewport.scrollTop !== previous && !(plan.stickToBottom || plan.forceBottom)) {
        viewport.scrollTop = previous;
      }
      const result = controller.afterRender(messages, viewport, plan);
      if (result.stickToBottom) {
        viewport.scrollTop = Math.max(0, (viewport.scrollHeight || 0) - (viewport.clientHeight || 0));
      } else {
        viewport.scrollTop = result.scrollTop;
      }
      if (typeof viewport.onScroll === 'function') {
        viewport.onScroll();
      }
      controller.endProgrammaticScroll();
      return {
        rebuilt: true,
        scrollTop: viewport.scrollTop,
        showJump: result.showJump,
        stickToBottom: result.stickToBottom,
      };
    } catch (error) {
      controller.endProgrammaticScroll();
      throw error;
    }
  }

  return {
    STICKY_BOTTOM_PX: STICKY_BOTTOM_PX,
    JUMP_LATEST_LABEL: JUMP_LATEST_LABEL,
    distanceFromBottom: distanceFromBottom,
    isNearBottom: isNearBottom,
    createStickyScrollController: createStickyScrollController,
    applyTranscriptUpdate: applyTranscriptUpdate,
  };
});
