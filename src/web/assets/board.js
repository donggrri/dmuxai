'use strict';

/* Decision board dashboard (FR-3122..FR-3126). */

var BOARD_TOKEN_KEY = 'dmuxai.token';
var BOARD_LANES = [
  'auto', 'needs_decision', 'approved', 'in_progress', 'done', 'rejected', 'unknown'
];
var BOARD_MOVABLE_LANES = [
  'auto', 'needs_decision', 'in_progress', 'done', 'unknown'
];
var BOARD_LANE_LABELS = {
  auto: 'Auto',
  needs_decision: 'Needs decision',
  approved: 'Approved',
  in_progress: 'In progress',
  done: 'Done',
  rejected: 'Rejected',
  unknown: 'Unknown'
};

var boardItems = [];
var boardSpecReviews = [];
var BOARD_SPEC_POLL_MS = 15000;
var boardSpecPollTimer = null;
var boardSpecPollBusy = false;
var boardFocusReviewId = '';
var boardFocusItemId = '';
var boardFocusReviewTimer = null;
var boardSelectedId = null;
var boardSelectedItem = null;
var boardStream = null;
var boardStreamSince = 0;
var boardUiOpen = false;
var boardShowClosed = false;
var boardWorkspaceFilter = '';
var boardRulesOpen = false;
var boardPlanConflictId = null;
var boardLaunchAllowed = false;
var boardAskPending = {};
var BOARD_ASK_POLL_MS = 3000;
var BOARD_ASK_TIMEOUT_MS = 15 * 60 * 1000;
var boardAskPollTimer = null;
var boardAskPollId = null;
var boardLastFocus = null;
var boardLastFocusItemId = null;
var boardNeedsFocus = false;
var boardSpecNotice = null;
var BOARD_ASK_AGENT_PREFIX = 'dmuxai.askAgent.';
var BOARD_ASK_QUOTA_RE = /quota|rate\s*limit|\b429\b|\b401\b|\b403\b|unauthorized|not logged in|sign in|login|auth/i;
var BOARD_ASK_FAILED_RE = /ask failed|error:/i;
var BOARD_ASK_QUOTA_HINT = 'Agent unavailable (quota or login). Pick another agent and send again.';
var boardAskRunners = null;
var boardAskRunnersFetched = false;
var boardRequestFlight = 0;
var boardRequestInFlightId = null;
var boardRequestHeldDraft = {};
var boardInterviewMovedDraft = {};
var boardRequestFlightNotice = {};
var boardInterviewEpoch = 0;
var BOARD_SPEC_VERDICT_LABELS = {
  approved: 'Spec approved',
  changes_requested: 'Changes requested',
  rejected: 'Spec rejected',
  expired: 'Spec review expired',
  cancelled: 'Spec review cancelled'
};

function boardToken() {
  try { return window.sessionStorage.getItem(BOARD_TOKEN_KEY); } catch (err) { return null; }
}

function boardApiUrl(path) {
  if (typeof window.dmuxaiApiUrl === 'function') {
    return window.dmuxaiApiUrl(path);
  }
  return path;
}

function boardAskAgentKey(item) {
  var ws = item && item.workspace && item.workspace.path ? String(item.workspace.path) : '';
  var name = ws ? boardBasename(ws) : '';
  return BOARD_ASK_AGENT_PREFIX + (name || 'default');
}

function boardLoadAskAgent(item) {
  try {
    var raw = window.localStorage.getItem(boardAskAgentKey(item));
    if (raw) {
      var parsed = JSON.parse(raw);
      if (parsed && typeof parsed === 'object') {
        return {
          agent: typeof parsed.agent === 'string' ? parsed.agent : '',
          model: typeof parsed.model === 'string' ? parsed.model : ''
        };
      }
    }
  } catch (err) { /* ignore */ }
  return { agent: '', model: '' };
}

function boardSaveAskAgent(item, agent, model) {
  try {
    window.localStorage.setItem(
      boardAskAgentKey(item),
      JSON.stringify({ agent: agent || '', model: model || '' })
    );
  } catch (err) { /* ignore */ }
}

function boardFormatAskError(msg) {
  var text = msg ? String(msg) : 'Ask failed';
  if (BOARD_ASK_QUOTA_RE.test(text) && text.indexOf(BOARD_ASK_QUOTA_HINT) === -1) {
    return text + ' \u2014 ' + BOARD_ASK_QUOTA_HINT;
  }
  return text;
}

function boardPopulateAskAgentSelect(sel, runners, preferred) {
  if (!sel) { return; }
  sel.textContent = '';
  var defOpt = document.createElement('option');
  defOpt.value = '';
  defOpt.textContent = 'Planner (default)';
  sel.appendChild(defOpt);
  var found = false;
  if (Array.isArray(runners)) {
    for (var i = 0; i < runners.length; i++) {
      var r = runners[i];
      if (!r || !r.id || r.enabled === false) { continue; }
      var opt = document.createElement('option');
      opt.value = r.id;
      opt.textContent = r.label || r.id;
      sel.appendChild(opt);
      if (preferred && r.id === preferred) { found = true; }
    }
  }
  sel.value = found ? preferred : '';
}

function boardFetchAskRunnersOnce() {
  if (!boardLaunchAllowed || boardAskRunnersFetched) { return; }
  boardAskRunnersFetched = true;
  boardFetchJson('GET', '/api/runners/status').then(function (data) {
    var list = data && Array.isArray(data.runners) ? data.runners : (Array.isArray(data) ? data : []);
    boardAskRunners = list;
    var sel = document.getElementById('board-chat-agent');
    if (sel && boardSelectedItem) {
      var saved = boardLoadAskAgent(boardSelectedItem);
      boardPopulateAskAgentSelect(sel, boardAskRunners, saved.agent);
    }
  }).catch(function () {
    boardAskRunners = [];
  });
}

function boardEl(tag, className, text) {
  var node = document.createElement(tag);
  if (className) { node.className = className; }
  if (text !== undefined && text !== null) {
    node.textContent = String(text);
  }
  return node;
}

function boardFetchJson(method, path, body, humanAction) {
  var tok = boardToken();
  var headers = { 'X-Dmuxai-Client': '1' };
  if (tok) {
    headers.Authorization = 'Bearer ' + tok;
  }
  if (humanAction === true) {
    headers['X-Dmuxai-Human'] = '1';
  }
  var init = { method: method || 'GET', headers: headers, cache: 'no-store' };
  if (body !== undefined) {
    headers['Content-Type'] = 'application/json';
    init.body = JSON.stringify(body);
  }
  return fetch(boardApiUrl(path), init).then(function (res) {
    return res.text().then(function (text) {
      var payload = null;
      if (text) {
        try { payload = JSON.parse(text); } catch (err) { payload = null; }
      }
      if (!res.ok) {
        var err = new Error((payload && payload.error) || ('HTTP ' + res.status));
        err.status = res.status;
        err.payload = payload;
        throw err;
      }
      return payload;
    });
  });
}

function boardBasename(path) {
  if (!path) { return ''; }
  var parts = String(path).split(/[/\\]/);
  return parts[parts.length - 1] || path;
}

function boardAgeMs(ms) {
  if (!ms) { return ''; }
  var delta = Date.now() - ms;
  if (delta < 60000) { return 'just now'; }
  var mins = Math.floor(delta / 60000);
  if (mins < 60) { return mins + 'm'; }
  var hrs = Math.floor(mins / 60);
  if (hrs < 48) { return hrs + 'h'; }
  return Math.floor(hrs / 24) + 'd';
}

/* SPEC-spec-review-gate FR-3714: a run paused for a human spec review. */
function boardSpecReviewPending(item) {
  return !!(item && item.spec_review && item.spec_review.status === 'pending');
}

/* FR-3715: a plan awaiting the owner's decision. */
function boardPlanReviewPending(item) {
  return !!(item && item.lane === 'needs_decision' && item.plan);
}

function boardReviewBadges(item) {
  var wrap = boardEl('div', 'board-review-badges');
  if (boardPlanReviewPending(item)) {
    wrap.appendChild(boardEl('span', 'board-review-badge board-review-badge-plan', 'Plan review'));
  }
  if (boardSpecReviewPending(item)) {
    wrap.appendChild(boardEl('span', 'board-review-badge board-review-badge-spec', 'Spec review'));
  }
  return wrap.childNodes.length ? wrap : null;
}

function boardSpecPathTarget(item, path) {
  var ws = item && item.workspace && item.workspace.path ? String(item.workspace.path) : '';
  if (!ws || path.charAt(0) === '/') { return path; }
  return ws.replace(/[/\\]+$/, '') + '/' + path;
}

function boardRenderSpecReview(drawer, item, draft) {
  var review = item.spec_review;
  if (!review) { return; }
  var section = boardEl('section', 'board-spec-review');
  section.id = 'board-spec-review';
  var title = boardEl('h4', 'board-review-title', 'Spec review (round ' + (review.round || 1) + ')');
  title.id = 'board-spec-review-title';
  section.appendChild(title);
  var list = boardEl('ul', 'board-spec-paths');
  var paths = review.spec_paths || [];
  for (var i = 0; i < paths.length; i++) {
    var li = document.createElement('li');
    var link = boardEl('a', 'md-path-link', paths[i]);
    link.href = '#';
    link.setAttribute('data-md-path', boardSpecPathTarget(item, paths[i]));
    li.appendChild(link);
    list.appendChild(li);
  }
  section.appendChild(list);
  if (review.status === 'pending') {
    var ta = document.createElement('textarea');
    ta.id = 'board-spec-feedback';
    ta.className = 'board-spec-feedback';
    ta.rows = 3;
    ta.placeholder = 'Feedback (required for Request changes)';
    ta.setAttribute('aria-label', 'Spec review feedback');
    if (draft) { ta.value = draft; }
    section.appendChild(ta);
    var actions = boardEl('div', 'board-spec-review-actions');
    [
      { id: 'board-spec-approve', label: 'Approve spec', verdict: 'approve', cls: 'btn btn-small btn-primary' },
      { id: 'board-spec-request-changes', label: 'Request changes', verdict: 'request_changes', cls: 'btn btn-small' },
      { id: 'board-spec-reject', label: 'Reject spec', verdict: 'reject', cls: 'btn btn-small btn-danger' }
    ].forEach(function (spec) {
      var btn = boardEl('button', spec.cls, spec.label);
      btn.type = 'button';
      btn.id = spec.id;
      btn.addEventListener('click', function () { boardSpecReviewDecide(item, spec.verdict); });
      actions.appendChild(btn);
    });
    section.appendChild(actions);
  } else {
    var verdict = boardEl('p', 'board-spec-verdict',
      (BOARD_SPEC_VERDICT_LABELS[review.status] || review.status) + ' (round ' + (review.round || 1) + ')');
    verdict.id = 'board-spec-verdict';
    section.appendChild(verdict);
  }
  var notice = boardEl('p', 'board-plan-notice board-spec-notice');
  notice.id = 'board-spec-notice';
  notice.setAttribute('aria-live', 'polite');
  if (boardSpecNotice && boardSpecNotice.id === item.id) {
    notice.textContent = boardSpecNotice.text;
  } else {
    notice.hidden = true;
  }
  section.appendChild(notice);
  drawer.appendChild(section);
}

/* SPEC-grill-interview FR-3910 / FR-3912: the intake's grill round in the
   modal. Answers are owner clicks (human headers); the planner continues with
   `dmuxai interview continue <id>`. */
function boardRenderInterview(drawer, item) {
  var planning = item && item.planning;
  if (!planning || planning.state !== 'interviewing' || !planning.interview_id) { return; }
  var id = String(planning.interview_id);
  var section = boardEl('section', 'board-interview');
  section.id = 'board-interview';
  section.appendChild(boardEl('h4', 'board-review-title',
    'Grill interview' + (planning.interview_round ? ' (round ' + planning.interview_round + ')' : '')));
  var body = boardEl('div', 'board-interview-body', 'Loading the questions\u2026');
  section.appendChild(body);
  var notice = boardEl('p', 'board-plan-notice board-interview-notice');
  notice.id = 'board-interview-notice';
  notice.setAttribute('aria-live', 'polite');
  notice.hidden = true;
  section.appendChild(notice);
  drawer.appendChild(section);
  var itemId = item && item.id ? item.id : '';
  var epoch = ++boardInterviewEpoch;
  /* FR-4730: a late interview response must not paint another card or
     rewrite that card's draft. */
  function interviewStillCurrent() {
    if (epoch !== boardInterviewEpoch) { return false; }
    if (!section.isConnected) { return false; }
    if (boardSelectedId !== itemId) { return false; }
    var open = boardSelectedItem;
    if (open && open.id === itemId) {
      var planningNow = open.planning;
      var openInterview = planningNow && planningNow.interview_id ? String(planningNow.interview_id) : '';
      if (openInterview !== id) { return false; }
    }
    return true;
  }
  function say(text) { notice.textContent = text; notice.hidden = false; }
  function render(record) {
    if (!interviewStillCurrent()) { return; }
    var previousAnswer = section.querySelector('#board-interview-answer');
    if (previousAnswer && itemId) {
      boardRememberInterviewAnswer(itemId, previousAnswer.value);
    }
    body.textContent = '';
    var nextEnum = window.DMUXAI_INTERVIEW_NEXT || {
      ANSWERS: 'answers', CONFIRM: 'confirm', WRITE_DOCS: 'write_docs', DONE: 'done', CANCELLED: 'cancelled'
    };
    var st = record && (typeof window.dmuxaiInterviewState === 'function'
      ? window.dmuxaiInterviewState(record) : record.next);
    if (st === nextEnum.ANSWERS) {
      var list = boardEl('ol', 'board-interview-questions');
      (record.questions || []).forEach(function (q) {
        var li = boardEl('li', null);
        li.appendChild(boardEl('strong', null, q.title || ''));
        if (q.body) { li.appendChild(boardEl('div', null, q.body)); }
        if (q.recommended) { li.appendChild(boardEl('div', 'board-interview-rec', '\u27a1\ufe0f ' + q.recommended)); }
        list.appendChild(li);
      });
      body.appendChild(list);
    } else if (st === nextEnum.CONFIRM) {
      if (record.summary) { body.appendChild(boardEl('p', 'board-interview-status', record.summary)); }
      var lines = (record.plan_preview && record.plan_preview.length) ? record.plan_preview : (record.decisions || []);
      var ul = boardEl('ul', 'board-interview-decisions');
      lines.forEach(function (d) { ul.appendChild(boardEl('li', null, d)); });
      body.appendChild(ul);
    } else if (st === nextEnum.DONE) {
      body.appendChild(boardEl('p', 'board-interview-status', 'Interview complete.'));
    } else if (st === nextEnum.CANCELLED) {
      body.appendChild(boardEl('p', 'board-interview-status', 'Interview cancelled.'));
    } else {
      body.appendChild(boardEl('p', 'board-interview-status',
        record && record.next === nextEnum.WRITE_DOCS ? 'Writing the SPEC and PLAN\u2026' : 'Interviewing\u2026'));
    }
    var ta = null;
    if (st === nextEnum.ANSWERS) {
      ta = document.createElement('textarea');
      ta.id = 'board-interview-answer';
      ta.rows = 2;
      ta.placeholder = '1 yes, 2 the second option, 3 no, because \u2026';
      ta.setAttribute('aria-label', 'Interview answers');
      boardApplyInterviewAnswerDraft(ta, item);
      ta.addEventListener('input', function () {
        if (itemId) { boardRememberInterviewAnswer(itemId, ta.value); }
      });
      body.appendChild(ta);
    }
    if (st === nextEnum.CONFIRM) {
      ta = document.createElement('textarea');
      ta.id = 'board-interview-revision';
      ta.rows = 2;
      ta.placeholder = 'Optional revision (keeps plan and SPEC review)';
      ta.setAttribute('aria-label', 'Interview revision');
      body.appendChild(ta);
    }
    var actions = boardEl('div', 'board-spec-review-actions');
    var specs = st === nextEnum.ANSWERS
      ? [['Send answers', 'answer', 'btn btn-small btn-primary'], ['Accept all recommended', 'accept', 'btn btn-small'],
        ['Wrap up', 'wrap', 'btn btn-small'], ['Cancel', 'cancel', 'btn btn-small btn-danger']]
      : st === nextEnum.CONFIRM
        ? [['Confirm', 'confirm', 'btn btn-small btn-primary'], ['Cancel', 'cancel', 'btn btn-small btn-danger']]
        : [];
    specs.forEach(function (spec) {
      var btn = boardEl('button', spec[2], spec[0]);
      btn.type = 'button';
      btn.addEventListener('click', function () {
        var action = 'answer';
        var payload = {};
        if (spec[1] === 'answer') {
          var text = ta ? ta.value.trim() : '';
          if (!text) { say('Type the answers first (or accept all recommended).'); return; }
          payload.text = text;
        } else if (spec[1] === 'accept') {
          payload.accept_recommended = true;
        } else if (spec[1] === 'cancel') {
          if (!window.confirm('Cancel the interview? Nothing is planned.')) { return; }
          action = 'cancel';
        } else {
          action = 'confirm';
          payload.wrap_up = spec[1] === 'wrap';
          if (spec[1] === 'confirm' && ta && ta.value.trim()) {
            payload.revision = ta.value.trim();
          }
        }
        boardFetchJson('POST', '/api/interviews/' + encodeURIComponent(id) + '/' + action, payload, true)
          .then(function (updated) {
            /* FR-4730: a moved-on drawer must not change that other item's
               draft, and the generation token blocks DOM writes from this
               callback. FR-4731: a successful answer for the interview still
               on screen clears the held draft even when a same-card
               re-render bumped the token. Blank those boxes so the next
               render cannot copy the submitted text back. Accept-all,
               wrap-up, and cancel do not clear a held draft. */
            var openItem = boardSelectedItem;
            var sameItem = !!(itemId && boardSelectedId === itemId && openItem && String(openItem.id) === String(itemId));
            var openInterview = sameItem && openItem.planning && openItem.planning.interview_id
              ? String(openItem.planning.interview_id) : '';
            var sameInterview = sameItem && (!openInterview || openInterview === id);
            if (action === 'answer' && payload.text && sameInterview) {
              delete boardRequestHeldDraft[itemId];
              delete boardInterviewMovedDraft[itemId];
              var sections = document.querySelectorAll('#board-interview');
              for (var si = 0; si < sections.length; si++) {
                var box = sections[si].querySelector('#board-interview-answer');
                if (box) { box.value = ''; }
              }
            }
            if (!interviewStillCurrent()) { return; }
            if (updated) { render(updated); }
            say(action === 'cancel' ? 'Interview cancelled.' : 'Saved. Continue planning with: dmuxai interview continue ' + id);
          })
          .catch(function (err) {
            if (!interviewStillCurrent()) { return; }
            say(err && err.status === 403 ? 'Refused (403): answer with a click in the dashboard.'
              : (err && err.message) || 'Interview answer failed');
          });
      });
      actions.appendChild(btn);
    });
    if (specs.length) { body.appendChild(actions); }
    if (record.hint) { body.appendChild(boardEl('p', 'board-interview-hint', 'Next: ' + record.hint)); }
  }
  boardFetchJson('GET', '/api/interviews/' + encodeURIComponent(id))
    .then(function (record) {
      if (!record || !interviewStillCurrent()) { return; }
      render(record);
    })
    .catch(function () {
      if (!interviewStillCurrent()) { return; }
      body.textContent = 'Open the interview with: dmuxai interview show ' + id;
    });
}

function boardShowSpecNotice(id, text) {
  boardSpecNotice = { id: id, text: text };
  var notice = document.getElementById('board-spec-notice');
  if (notice && boardSelectedId === id) {
    notice.textContent = text;
    notice.hidden = false;
  }
}

function boardSpecReviewDecide(item, verdict) {
  var review = item && item.spec_review;
  if (!review) { return; }
  var body = { verdict: verdict, spec_digest: review.spec_digest || '' };
  var ta = document.getElementById('board-spec-feedback');
  var text = ta ? ta.value.trim() : '';
  if (verdict === 'request_changes' && !text) {
    boardShowSpecNotice(item.id, 'Request changes needs feedback.');
    if (ta) { try { ta.focus(); } catch (err) { /* ignore */ } }
    return;
  }
  if (text && verdict !== 'approve') { body.text = text; }
  if (verdict === 'reject' && !window.confirm('Reject this spec? The run stops.')) { return; }
  boardFetchJson('POST', '/api/board/' + encodeURIComponent(item.id) + '/spec-review', body, true)
    .then(function (updated) {
      boardSpecNotice = null;
      if (ta) { ta.value = ''; }
      if (updated && boardSelectedId === item.id) {
        boardSelectedItem = updated;
        boardRenderDrawer(updated);
      }
      boardRefreshList();
    })
    .catch(function (err) {
      var msg = (err && err.message) ? err.message : 'Spec review decision failed';
      if (err && err.status === 409 && /spec changed/i.test(msg)) {
        msg = 'The spec changed since it was shown \u2014 reload to review the new version.';
      } else if (err && err.status === 403) {
        msg = 'Refused (403): decide with a click in the dashboard.';
      }
      boardShowSpecNotice(item.id, msg);
    });
}

function boardUpdateBadge() {
  var toggle = document.getElementById('board-toggle');
  var badge = document.getElementById('board-badge');
  if (!toggle || !badge) { return; }
  var count = 0;
  var seenReviews = {};
  for (var i = 0; i < boardItems.length; i++) {
    var item = boardItems[i];
    if (item.lane !== 'needs_decision' && !boardSpecReviewPending(item)) { continue; }
    count += 1;
    if (boardSpecReviewPending(item) && item.spec_review.review_id) {
      seenReviews[item.spec_review.review_id] = true;
    }
  }
  var reviews = boardSpecReviews || [];
  for (var r = 0; r < reviews.length; r++) {
    var rec = reviews[r];
    if (!rec || rec.status !== 'pending' || !rec.review_id || seenReviews[rec.review_id]) {
      continue;
    }
    seenReviews[rec.review_id] = true;
    count += 1;
  }
  var sessionsToggle = document.getElementById('sessions-toggle');
  var sessionsBadge = document.getElementById('sessions-toggle-badge');
  if (count > 0) {
    badge.hidden = false;
    badge.textContent = String(count);
    badge.title = count + ' need decision';
    toggle.setAttribute('aria-label', 'Board, ' + count + ' need decision');
    if (sessionsBadge) {
      sessionsBadge.hidden = false;
      sessionsBadge.textContent = String(count);
    }
    if (sessionsToggle) {
      var sessionsLabel = 'Sessions, ' + count + ' need decision';
      sessionsToggle.setAttribute('aria-label', sessionsLabel);
      sessionsToggle.title = sessionsLabel;
    }
  } else {
    badge.hidden = true;
    badge.textContent = '';
    badge.removeAttribute('title');
    toggle.setAttribute('aria-label', 'Board');
    if (sessionsBadge) {
      sessionsBadge.hidden = true;
      sessionsBadge.textContent = '';
    }
    if (sessionsToggle) {
      sessionsToggle.setAttribute('aria-label', 'Sidebar');
      sessionsToggle.title = 'Open the navigation sidebar';
    }
  }
}

function boardSpecReviewSig(reviews) {
  var parts = [];
  var list = reviews || [];
  for (var i = 0; i < list.length; i++) {
    var rec = list[i];
    if (!rec || !rec.review_id) { continue; }
    parts.push(String(rec.review_id) + ':' + String(rec.status || '') + ':' + (rec.orphaned ? '1' : '0'));
  }
  parts.sort();
  return parts.join('\n');
}

/* UX-4600: one poll so the nav badge updates while the Board view is closed. */
function boardPollSpecReviews() {
  if (document.hidden || boardSpecPollBusy) { return; }
  boardSpecPollBusy = true;
  var prev = boardSpecReviewSig(boardSpecReviews);
  boardFetchJson('GET', '/api/spec-reviews?scope=all').then(function (data) {
    var next = (data && data.reviews) ? data.reviews : [];
    var changed = boardSpecReviewSig(next) !== prev;
    boardSpecReviews = next;
    if (typeof window.dmuxaiSpecChangeReviewSync === 'function') {
      window.dmuxaiSpecChangeReviewSync(boardSpecReviews);
    }
    boardUpdateBadge();
    if (boardUiOpen && changed) { boardRenderList(); }
  }).catch(function () {
    /* ignore */
  }).then(function () {
    boardSpecPollBusy = false;
  });
}

function boardStartSpecPoll() {
  if (boardSpecPollTimer !== null) { return; }
  document.addEventListener('visibilitychange', function () {
    if (!document.hidden) { boardPollSpecReviews(); }
  });
  boardPollSpecReviews();
  boardSpecPollTimer = window.setInterval(boardPollSpecReviews, BOARD_SPEC_POLL_MS);
}

function boardFocusQueuedReview() {
  if (!boardFocusReviewId || !boardUiOpen) { return; }
  var card = document.getElementById('board-spec-review-card-' + boardFocusReviewId);
  if (!card) {
    var itemId = boardFocusItemId;
    if (!itemId) {
      var reviews = boardSpecReviews || [];
      for (var i = 0; i < reviews.length; i++) {
        var rec = reviews[i];
        if (rec && String(rec.review_id) === boardFocusReviewId && rec.board_item_id) {
          itemId = String(rec.board_item_id);
          break;
        }
      }
    }
    if (!itemId) {
      for (var j = 0; j < boardItems.length; j++) {
        var item = boardItems[j];
        if (item && item.spec_review && String(item.spec_review.review_id) === boardFocusReviewId && item.id) {
          itemId = String(item.id);
          break;
        }
      }
    }
    if (itemId) {
      var cards = document.querySelectorAll('.board-decision-card[data-item-id]');
      for (var c = 0; c < cards.length; c++) {
        if (cards[c].getAttribute('data-item-id') === itemId) {
          card = cards[c];
          break;
        }
      }
    }
  }
  if (!card) { return; }
  try { card.scrollIntoView({ block: 'center' }); } catch (err) { /* ignore */ }
  try { card.focus(); } catch (err2) { /* ignore */ }
}

window.dmuxaiPendingSpecReviews = function () {
  return (boardSpecReviews || []).slice();
};

window.dmuxaiQueueSpecReviewFocus = function (reviewId, boardItemId) {
  boardFocusReviewId = reviewId ? String(reviewId) : '';
  boardFocusItemId = boardItemId ? String(boardItemId) : '';
  if (boardFocusReviewTimer !== null) { window.clearTimeout(boardFocusReviewTimer); }
  boardFocusReviewTimer = window.setTimeout(function () {
    boardFocusReviewId = '';
    boardFocusItemId = '';
    boardFocusReviewTimer = null;
  }, 5000);
};

function boardIsVerdictOption(label) {
  var norm = String(label || '').trim().toLowerCase().replace(/_/g, ' ');
  return norm === 'approve' || norm === 'reject' || norm === 'request changes';
}

function boardFilteredItems() {
  var out = [];
  for (var i = 0; i < boardItems.length; i++) {
    var item = boardItems[i];
    if (!boardShowClosed) {
      if (item.lane === 'rejected') { continue; }
      if (item.lane === 'done' && item.checked) { continue; }
    }
    if (boardWorkspaceFilter) {
      var ws = item.workspace && item.workspace.path ? item.workspace.path : '';
      if (ws.indexOf(boardWorkspaceFilter) < 0) { continue; }
    }
    out.push(item);
  }
  return out;
}

function boardReviewWorkspaceOk(workspace) {
  if (!boardWorkspaceFilter) { return true; }
  return String(workspace || '').indexOf(boardWorkspaceFilter) >= 0;
}

function boardSpecReviewRepresented(items, reviewId) {
  if (!reviewId) { return false; }
  for (var i = 0; i < items.length; i++) {
    var item = items[i];
    if (boardSpecReviewPending(item) && item.spec_review.review_id === reviewId) {
      return true;
    }
  }
  return false;
}

function boardPendingSpecReviews(items) {
  var out = [];
  var seen = {};
  var reviews = boardSpecReviews || [];
  for (var i = 0; i < reviews.length; i++) {
    var rec = reviews[i];
    if (!rec || rec.status !== 'pending' || !rec.review_id || seen[rec.review_id]) { continue; }
    if (boardSpecReviewRepresented(items, rec.review_id)) { continue; }
    if (!boardReviewWorkspaceOk(rec.workspace)) { continue; }
    seen[rec.review_id] = true;
    out.push(rec);
  }
  return out;
}

function boardShowReviewCardNotice(card, text) {
  if (!card) { return; }
  var notice = card.querySelector('.board-review-card-notice');
  if (!notice) { return; }
  notice.textContent = text;
  notice.hidden = false;
}

function boardSpecReviewCardDecide(card, record, verdict) {
  var body = { verdict: verdict, spec_digest: record.spec_digest || '' };
  if (verdict === 'request_changes') {
    if (typeof window.dmuxaiSpecChangeRequest !== 'function') {
      boardShowReviewCardNotice(card, 'Chat is not ready for a spec change request.');
      return;
    }
    var name = record.prompt_summary || record.run_id || record.graph_id || record.review_id;
    window.dmuxaiSpecChangeRequest({
      review_id: record.review_id,
      round: record.round || 1,
      spec_digest: record.spec_digest || '',
      label: String(name) + ' \u00b7 round ' + (record.round || 1),
      scope_all: true
    });
    return;
  }
  boardFetchJson(
    'POST',
    '/api/spec-reviews/' + encodeURIComponent(record.review_id) + '?scope=all',
    body,
    true
  ).then(function () {
    boardRefreshList();
  }).catch(function (err) {
    var msg = (err && err.message) ? err.message : 'Spec review decision failed';
    if (err && err.status === 409 && /spec changed/i.test(msg)) {
      msg = 'The spec changed since it was shown \u2014 reload to review the new version.';
    } else if (err && err.status === 403) {
      msg = 'Refused (403): decide with a click in the dashboard.';
    }
    boardShowReviewCardNotice(card, msg);
  });
}

function boardAppendSpecReviewCard(row, record) {
  var card = boardEl('div', 'board-decision-card');
  card.setAttribute('data-review-id', record.review_id);
  card.setAttribute('id', 'board-spec-review-card-' + record.review_id);
  card.setAttribute('tabindex', '0');
  card.appendChild(boardEl('div', 'board-decision-title', record.prompt_summary || record.review_id));
  var badges = boardEl('div', 'board-review-badges');
  badges.appendChild(boardEl('span', 'board-review-badge board-review-badge-spec', 'Spec review'));
  if (record.orphaned) {
    badges.appendChild(boardEl('span', 'board-review-badge board-review-badge-orphaned', 'Orphaned'));
  }
  card.appendChild(badges);
  if (record.orphaned && record.orphan_reason) {
    card.appendChild(boardEl('div', 'board-decision-meta', record.orphan_reason));
  }
  var meta = [
    boardBasename(record.workspace),
    'round ' + (record.round || 1),
    boardAgeMs(record.created_ms)
  ].filter(Boolean).join(' \u00b7 ');
  card.appendChild(boardEl('div', 'board-decision-meta', meta));
  var paths = record.spec_paths || [];
  if (paths.length) {
    var list = boardEl('ul', 'board-spec-paths');
    var pathItem = { workspace: { path: record.workspace } };
    for (var i = 0; i < paths.length; i++) {
      var li = document.createElement('li');
      var link = boardEl('a', 'md-path-link', paths[i]);
      link.href = '#';
      link.setAttribute('data-md-path', boardSpecPathTarget(pathItem, paths[i]));
      li.appendChild(link);
      list.appendChild(li);
    }
    card.appendChild(list);
  }
  var actions = boardEl('div', 'board-decision-actions');
  var specs = record.orphaned
    ? [{ label: 'Dismiss', verdict: 'dismiss', cls: 'btn btn-small', title: 'The run is gone; approving would not restart it' }]
    : [
      { label: 'Approve spec', verdict: 'approve', cls: 'btn btn-small btn-primary' },
      { label: 'Request changes', verdict: 'request_changes', cls: 'btn btn-small' },
      { label: 'Reject spec', verdict: 'reject', cls: 'btn btn-small btn-danger' }
    ];
  specs.forEach(function (spec) {
    var btn = boardEl('button', spec.cls, spec.label);
    btn.type = 'button';
    if (spec.title) { btn.title = spec.title; }
    btn.addEventListener('click', function (ev) {
      ev.stopPropagation();
      boardSpecReviewCardDecide(card, record, spec.verdict);
    });
    actions.appendChild(btn);
  });
  card.appendChild(actions);
  var notice = boardEl('p', 'board-plan-notice board-review-card-notice');
  notice.setAttribute('aria-live', 'polite');
  notice.hidden = true;
  card.appendChild(notice);
  row.appendChild(card);
}

function boardRenderMyDecisions(container, items) {
  container.textContent = '';
  var row = boardEl('div', 'board-my-row');
  var any = false;
  for (var i = 0; i < items.length; i++) {
    var item = items[i];
    var specPending = boardSpecReviewPending(item);
    if (item.lane !== 'needs_decision' && !specPending) { continue; }
    any = true;
    var card = boardEl('div', 'board-decision-card');
    card.setAttribute('tabindex', '0');
    card.setAttribute('data-item-id', item.id);
    card.appendChild(boardEl('div', 'board-decision-title', item.title));
    var myBadges = boardReviewBadges(item);
    if (myBadges) { card.appendChild(myBadges); }
    var meta = [
      boardBasename(item.workspace && item.workspace.path),
      item.kind,
      item.grade || '',
      item.source && item.source.bot ? item.source.bot : '',
      boardAgeMs(item.updated_ms)
    ].filter(Boolean).join(' · ');
    card.appendChild(boardEl('div', 'board-decision-meta', meta));
    boardAppendPlanningStatus(card, item, 'board-decision-planning');
    if (item.recommendation) {
      card.appendChild(boardEl('div', 'board-decision-recommendation', item.recommendation));
    }
    var actions = boardEl('div', 'board-decision-actions');
    if (item.lane !== 'needs_decision') {
      var reviewBtn = boardEl('button', 'btn btn-small btn-primary', 'Review spec');
      reviewBtn.type = 'button';
      reviewBtn.setAttribute('data-board-action', 'open_spec_review');
      reviewBtn.setAttribute('data-item-id', item.id);
      actions.appendChild(reviewBtn);
      card.appendChild(actions);
      row.appendChild(card);
      continue;
    }
    if (item.options && item.options.length) {
      for (var oi = 0; oi < item.options.length; oi++) {
        if (boardIsVerdictOption(item.options[oi])) { continue; }
        var optBtn = boardEl('button', 'btn btn-small', item.options[oi]);
        optBtn.type = 'button';
        optBtn.setAttribute('data-board-action', 'select_option');
        optBtn.setAttribute('data-option', String(oi));
        optBtn.setAttribute('data-item-id', item.id);
        optBtn.setAttribute('aria-pressed', 'false');
        actions.appendChild(optBtn);
      }
    }
    var approve = boardEl('button', 'btn btn-small btn-primary', 'Approve');
    approve.type = 'button';
    approve.setAttribute('data-board-action', 'approve');
    approve.setAttribute('data-item-id', item.id);
    actions.appendChild(approve);
    var changes = boardEl('button', 'btn btn-small', 'Request changes');
    changes.type = 'button';
    changes.setAttribute('data-board-action', 'request_changes');
    changes.setAttribute('data-item-id', item.id);
    actions.appendChild(changes);
    var reject = boardEl('button', 'btn btn-small btn-danger', 'Reject');
    reject.type = 'button';
    reject.setAttribute('data-board-action', 'reject');
    reject.setAttribute('data-item-id', item.id);
    actions.appendChild(reject);
    card.appendChild(actions);
    row.appendChild(card);
  }
  /* UX-4600: empty only when there is no board decision and no review card. */
  var pendingReviews = boardPendingSpecReviews(items);
  for (var ri = 0; ri < pendingReviews.length; ri++) {
    any = true;
    boardAppendSpecReviewCard(row, pendingReviews[ri]);
  }
  if (!any) {
    row.appendChild(boardEl('p', 'empty', 'No items need your decision'));
  }
  container.appendChild(row);

  var cutoffMs = Date.now() - 30 * 86400 * 1000;
  var toCheck = [];
  for (var ci = 0; ci < boardItems.length; ci++) {
    var cItem = boardItems[ci];
    if ((cItem.lane !== 'done' && cItem.lane !== 'unknown') || cItem.checked) { continue; }
    if (!cItem.updated_ms || cItem.updated_ms < cutoffMs) { continue; }
    if (boardWorkspaceFilter) {
      var cWs = cItem.workspace && cItem.workspace.path ? cItem.workspace.path : '';
      if (cWs.indexOf(boardWorkspaceFilter) < 0) { continue; }
    }
    toCheck.push(cItem);
  }
  toCheck.sort(function (a, b) {
    var diff = (a.updated_ms || 0) - (b.updated_ms || 0);
    if (diff !== 0) { return diff; }
    return String(a.id || '').localeCompare(String(b.id || ''));
  });
  if (toCheck.length) {
    var checkGroup = boardEl('div', 'board-to-check-group');
    checkGroup.id = 'board-to-check-group';
    checkGroup.appendChild(boardEl('h4', 'board-to-check-head', 'To check'));
    var checkRow = boardEl('div', 'board-my-row');
    for (var ti = 0; ti < toCheck.length; ti++) {
      var chk = toCheck[ti];
      var chkCard = boardEl('div', 'board-decision-card board-check-card');
      chkCard.setAttribute('tabindex', '0');
      chkCard.setAttribute('data-item-id', chk.id);
      chkCard.appendChild(boardEl('div', 'board-decision-title', chk.title));
      var chkMeta = [
        boardBasename(chk.workspace && chk.workspace.path),
        BOARD_LANE_LABELS[chk.lane] || chk.lane,
        boardAgeMs(chk.updated_ms)
      ].filter(Boolean).join(' · ');
      chkCard.appendChild(boardEl('div', 'board-decision-meta', chkMeta));
      var chkActions = boardEl('div', 'board-decision-actions');
      var chkBtn = boardEl('button', 'btn btn-small btn-primary', 'Mark checked');
      chkBtn.type = 'button';
      chkBtn.setAttribute('data-board-action', 'check');
      chkBtn.setAttribute('data-item-id', chk.id);
      chkActions.appendChild(chkBtn);
      chkCard.appendChild(chkActions);
      checkRow.appendChild(chkCard);
    }
    checkGroup.appendChild(checkRow);
    container.appendChild(checkGroup);
  }
}

/* SPEC-board-intake FR-3862, FR-3865: planning status and fallback warning. */
function boardPlanningLabel(item) {
  var planning = item && item.planning;
  if (!planning) { return null; }
  if (planning.state === 'planning') {
    return { cls: 'board-planning', text: 'Planning\u2026' };
  }
  if (planning.state === 'interviewing') {
    return {
      cls: 'board-planning-interviewing',
      text: 'Interviewing' + (planning.interview_round ? ' \u00b7 round ' + planning.interview_round : '')
        + ' \u2014 answer the grill questions before planning'
    };
  }
  if (planning.state === 'failed') {
    return { cls: 'board-planning-failed', text: 'Planning failed' + (planning.error ? ': ' + planning.error : '') };
  }
  if (planning.warning && item.plan) {
    return { cls: 'board-planning-warning', text: planning.warning };
  }
  return null;
}

function boardAppendPlanningStatus(container, item, baseClass) {
  var label = boardPlanningLabel(item);
  if (!label) { return; }
  var node = boardEl('div', baseClass + ' ' + label.cls, label.text);
  node.setAttribute('role', 'status');
  container.appendChild(node);
}

function boardSyncNewTask() {
  var btn = document.getElementById('board-new-task');
  var form = document.getElementById('board-new-task-form');
  if (btn) { btn.hidden = !boardLaunchAllowed; }
  if (form && !boardLaunchAllowed) {
    form.hidden = true;
    if (btn) { btn.setAttribute('aria-expanded', 'false'); }
  }
}

function boardToggleNewTask(open) {
  var btn = document.getElementById('board-new-task');
  var form = document.getElementById('board-new-task-form');
  if (!form) { return; }
  var show = open && boardLaunchAllowed;
  form.hidden = !show;
  if (btn) { btn.setAttribute('aria-expanded', show ? 'true' : 'false'); }
  if (!show) { return; }
  var ws = document.getElementById('board-new-workspace');
  if (ws && !ws.value && typeof window.dmuxaiCurrentWorkspace === 'function') {
    ws.value = window.dmuxaiCurrentWorkspace();
  }
  var title = document.getElementById('board-new-title');
  if (title) { title.focus(); }
}

function boardSubmitNewTask(ev) {
  if (ev) { ev.preventDefault(); }
  if (!boardLaunchAllowed) { return; }
  var title = document.getElementById('board-new-title');
  var kind = document.getElementById('board-new-kind');
  var ws = document.getElementById('board-new-workspace');
  var prompt = document.getElementById('board-new-prompt');
  var errEl = document.getElementById('board-new-error');
  var submit = document.getElementById('board-new-submit');
  var body = {
    title: title ? title.value.trim() : '',
    kind: kind ? kind.value : 'feature',
    workspace: ws ? ws.value.trim() : '',
    prompt: prompt ? prompt.value : ''
  };
  if (!body.title || !body.workspace || !body.prompt.trim()) {
    if (errEl) {
      errEl.textContent = 'Title, workspace and prompt are required';
      errEl.hidden = false;
    }
    return;
  }
  if (errEl) { errEl.hidden = true; errEl.textContent = ''; }
  if (submit) { submit.disabled = true; }
  boardFetchJson('POST', '/api/board', body, true).then(function (item) {
    if (submit) { submit.disabled = false; }
    if (title) { title.value = ''; }
    if (prompt) { prompt.value = ''; }
    boardToggleNewTask(false);
    if (item && item.id) {
      var replaced = false;
      for (var i = 0; i < boardItems.length; i++) {
        if (boardItems[i].id === item.id) { boardItems[i] = item; replaced = true; }
      }
      if (!replaced) { boardItems.unshift(item); }
      boardRenderList();
    }
    boardRefreshList().catch(function () { /* ignore */ });
  }).catch(function (err) {
    if (submit) { submit.disabled = false; }
    if (errEl) {
      errEl.textContent = err && err.message ? err.message : 'Could not create the task';
      errEl.hidden = false;
    }
  });
}

function boardRenderKanban(root, items) {
  var kanban = root.querySelector('#board-kanban');
  if (!kanban) { return; }
  kanban.textContent = '';
  for (var li = 0; li < BOARD_LANES.length; li++) {
    var laneId = BOARD_LANES[li];
    var lane = boardEl('div', 'board-lane board-lane-' + laneId);
    lane.id = 'board-lane-' + laneId;
    lane.appendChild(boardEl('div', 'board-lane-head', BOARD_LANE_LABELS[laneId] || laneId));
    var cards = boardEl('div', 'board-lane-cards');
    for (var i = 0; i < items.length; i++) {
      var item = items[i];
      if (item.lane !== laneId) { continue; }
      var card = boardEl('div', 'board-card');
      card.setAttribute('data-item-id', item.id);
      card.appendChild(boardEl('div', 'board-card-title', item.title));
      var sub = boardBasename(item.workspace && item.workspace.path) + ' · ' + item.kind;
      card.appendChild(boardEl('div', 'board-card-meta board-decision-meta', sub));
      var badges = boardReviewBadges(item);
      if (badges) { card.appendChild(badges); }
      boardAppendPlanningStatus(card, item, 'board-card-planning');
      var menu = document.createElement('select');
      menu.className = 'board-card-menu';
      menu.setAttribute('aria-label', 'Move lane');
      menu.setAttribute('data-item-id', item.id);
      if (item.lane === 'approved' || item.lane === 'rejected') {
        var curOpt = document.createElement('option');
        curOpt.value = '';
        curOpt.textContent = BOARD_LANE_LABELS[item.lane] || item.lane;
        curOpt.disabled = true;
        curOpt.selected = true;
        menu.appendChild(curOpt);
      }
      for (var mi = 0; mi < BOARD_MOVABLE_LANES.length; mi++) {
        var opt = document.createElement('option');
        opt.value = BOARD_MOVABLE_LANES[mi];
        opt.textContent = BOARD_LANE_LABELS[BOARD_MOVABLE_LANES[mi]] || BOARD_MOVABLE_LANES[mi];
        if (BOARD_MOVABLE_LANES[mi] === item.lane) { opt.selected = true; }
        menu.appendChild(opt);
      }
      menu.addEventListener('change', function (ev) {
        var sel = ev.target;
        if (!sel.value) { return; }
        var id = sel.getAttribute('data-item-id');
        boardFetchJson('POST', '/api/board/' + encodeURIComponent(id) + '/lane', { lane: sel.value }, true)
          .then(function () { boardRefreshList(); })
          .catch(function () { /* ignore */ });
      });
      card.appendChild(menu);
      cards.appendChild(card);
    }
    lane.appendChild(cards);
    kanban.appendChild(lane);
  }
}

function boardRenderList() {
  var my = document.getElementById('board-my-decisions');
  var root = document.getElementById('board');
  if (!my || !root) { return; }
  var items = boardFilteredItems();
  boardRenderMyDecisions(my, items);
  boardRenderKanban(root, items);
  boardUpdateBadge();
  boardFocusQueuedReview();
}

function boardRefreshList() {
  var reviewsReady = boardFetchJson('GET', '/api/spec-reviews?scope=all').then(function (data) {
    boardSpecReviews = (data && data.reviews) ? data.reviews : [];
    if (typeof window.dmuxaiSpecChangeReviewSync === 'function') {
      window.dmuxaiSpecChangeReviewSync(boardSpecReviews);
    }
  }).catch(function () {
    /* A failed review list must not blank the board. */
  });
  return Promise.all([
    boardFetchJson('GET', '/api/board?all=1'),
    reviewsReady
  ]).then(function (results) {
    var data = results[0];
    if (data && typeof data.launch_allowed === 'boolean') {
      boardLaunchAllowed = data.launch_allowed;
    }
    boardSyncNewTask();
    boardItems = data && data.items ? data.items : [];
    boardRenderList();
    if (boardSelectedId) {
      boardOpenDrawer(boardSelectedId, true);
    }
  });
}

function boardCloseStream() {
  if (boardStream) {
    boardStream.close();
    boardStream = null;
  }
}

function boardOpenStream() {
  boardCloseStream();
  if (!boardUiOpen) { return; }
  if (typeof window.dmuxaiOpenEventSource !== 'function') { return; }
  var path = '/api/board/events?since=' + encodeURIComponent(String(boardStreamSince));
  boardStream = window.dmuxaiOpenEventSource(path);
  if (!boardStream) { return; }
  boardStream.addEventListener('board', function (ev) {
    if (!ev.data) { return; }
    try {
      var payload = JSON.parse(ev.data);
      if (payload && typeof payload.seq === 'number') {
        boardStreamSince = Math.max(boardStreamSince, payload.seq);
      }
    } catch (err) { /* ignore */ }
    boardRefreshList();
  });
}

function boardSyncViewState() {
  var panel = document.getElementById('board');
  boardUiOpen = !!(panel && !panel.hidden);
  if (boardUiOpen) {
    boardRefreshList();
    boardOpenStream();
  } else {
    boardFocusReviewId = '';
    boardFocusItemId = '';
    boardCloseStream();
    boardCloseDrawer();
  }
}

function boardStopAskPoll(id) {
  if (id !== undefined && boardAskPollId !== id) { return; }
  if (boardAskPollTimer !== null) {
    window.clearInterval(boardAskPollTimer);
    boardAskPollTimer = null;
  }
  boardAskPollId = null;
}

function boardStartAskPoll(id) {
  boardStopAskPoll();
  boardAskPollId = id;
  var inFlight = false;
  boardAskPollTimer = window.setInterval(function () {
    var wrap = document.getElementById('board-drawer-wrap');
    if (!boardUiOpen || boardSelectedId !== id || !wrap || wrap.hidden || !wrap.classList.contains('open')) {
      boardStopAskPoll(id);
      return;
    }
    var pending = boardAskPending[id];
    if (!pending || pending.error) {
      boardStopAskPoll(id);
      return;
    }
    if (Date.now() - pending.startedAtMs >= BOARD_ASK_TIMEOUT_MS) {
      boardStopAskPoll(id);
      pending.error = 'No answer yet \u2014 check the thread later';
      if (boardSelectedItem && boardSelectedItem.id === id) {
        boardRenderDrawer(boardSelectedItem);
      } else {
        var curBusy = document.getElementById('board-ask-busy');
        if (curBusy) {
          curBusy.classList.add('board-ask-error');
          curBusy.hidden = false;
          curBusy.textContent = pending.error;
        }
      }
      return;
    }
    if (inFlight) { return; }
    inFlight = true;
    boardFetchJson('GET', '/api/board/' + encodeURIComponent(id)).then(function (item) {
      inFlight = false;
      if (boardSelectedId !== id) {
        boardStopAskPoll(id);
        return;
      }
      boardSelectedItem = item;
      if (boardCountPlannerMessages(item) > pending.baselineCount) {
        delete boardAskPending[id];
        boardStopAskPoll(id);
        boardRenderDrawer(item);
        boardRefreshList();
      } else if (Date.now() - pending.startedAtMs >= BOARD_ASK_TIMEOUT_MS) {
        boardStopAskPoll(id);
        pending.error = 'No answer yet \u2014 check the thread later';
        boardRenderDrawer(item);
      }
    }).catch(function () {
      inFlight = false;
    });
  }, BOARD_ASK_POLL_MS);
}

function boardFindCardForItem(id) {
  if (!id) { return null; }
  var cards = document.querySelectorAll('[data-item-id]');
  for (var i = 0; i < cards.length; i++) {
    if (cards[i].getAttribute('data-item-id') === id &&
        (cards[i].classList.contains('board-decision-card') || cards[i].classList.contains('board-card'))) {
      return cards[i];
    }
  }
  return null;
}

function boardCloseDrawer() {
  boardStopAskPoll();
  var wrap = document.getElementById('board-drawer-wrap');
  if (wrap) {
    wrap.classList.remove('open');
    wrap.hidden = true;
  }
  document.body.classList.remove('board-modal-open');
  var focusTarget = boardLastFocus;
  var fallbackId = boardLastFocusItemId;
  boardLastFocus = null;
  boardLastFocusItemId = null;
  boardNeedsFocus = false;
  boardSelectedId = null;
  boardSelectedItem = null;
  boardPlanConflictId = null;
  boardRequestFlight += 1;
  boardRequestInFlightId = null;
  boardRequestFlightNotice = {};
  boardAskRunnersFetched = false;
  boardAskRunners = null;
  if (focusTarget && focusTarget.isConnected && typeof focusTarget.focus === 'function') {
    try { focusTarget.focus(); } catch (err) { /* ignore */ }
  } else if (fallbackId) {
    var card = boardFindCardForItem(fallbackId);
    if (card && typeof card.focus === 'function') {
      try { card.focus(); } catch (err) { /* ignore */ }
    }
  }
}

function boardPlanFieldInput(field, val) {
  if (field === 'job') {
    var area = document.createElement('textarea');
    area.className = 'board-plan-job';
    area.rows = 2;
    area.value = val == null ? '' : String(val);
    area.setAttribute('data-field', field);
    return area;
  }
  var input = document.createElement('input');
  input.type = 'text';
  input.value = val == null ? '' : String(val);
  input.setAttribute('data-field', field);
  return input;
}

function boardFormatChatTime(ms) {
  if (!ms) { return ''; }
  try {
    return new Date(ms).toLocaleString();
  } catch (err) {
    return '';
  }
}

function boardRenderPlanTable(tbody, plan) {
  tbody.textContent = '';
  if (!plan || !plan.steps) { return; }
  var added = plan.spec_first_added || [];
  for (var i = 0; i < plan.steps.length; i++) {
    var step = plan.steps[i];
    var tr = document.createElement('tr');
    tr.setAttribute('data-step-index', String(i));
    var fields = ['id', 'role', 'runner', 'model', 'depends_on', 'job'];
    for (var fi = 0; fi < fields.length; fi++) {
      var td = document.createElement('td');
      var val = step[fields[fi]];
      if (fields[fi] === 'depends_on' && Array.isArray(val)) {
        val = val.join(',');
      }
      td.appendChild(boardPlanFieldInput(fields[fi], val));
      if (fields[fi] === 'job' && added.indexOf(step.id) >= 0) {
        tr.classList.add('board-plan-step-added');
        td.appendChild(boardEl('span', 'board-plan-step-note', 'added by spec-first'));
      }
      tr.appendChild(td);
    }
    var delTd = document.createElement('td');
    var delBtn = boardEl('button', 'btn btn-small', 'Remove');
    delBtn.type = 'button';
    delBtn.setAttribute('data-board-remove-step', String(i));
    delTd.appendChild(delBtn);
    tr.appendChild(delTd);
    tbody.appendChild(tr);
  }
}

function boardCountPlannerMessages(item) {
  if (!item || !item.thread) { return 0; }
  var count = 0;
  for (var i = 0; i < item.thread.length; i++) {
    if (item.thread[i] && item.thread[i].from === 'planner') {
      count += 1;
    }
  }
  return count;
}

function boardIsItemRunnable(item) {
  if (!boardLaunchAllowed || !item || !item.plan || !item.plan.hash) {
    return false;
  }
  if (item.lane === 'auto') {
    return true;
  }
  if (item.lane === 'approved' && item.decision && item.decision.plan_hash === item.plan.hash) {
    return true;
  }
  return false;
}

/* SPEC-board-work-session FR-3825: where the item's runs and asks did their
   work. Text goes through textContent only; links are buttons without an
   href, so the dashboard token can never end up in one. */
var BOARD_SESSION_STATUS_LABELS = {
  running: 'Running',
  completed: 'Completed',
  failed: 'Failed',
  cancelled: 'Cancelled',
  awaiting_approval: 'Awaiting approval'
};

function boardSessionLinkButton(label, className, onClick) {
  var btn = boardEl('button', 'board-session-link ' + className, label);
  btn.type = 'button';
  btn.addEventListener('click', function (e) {
    e.preventDefault();
    e.stopPropagation();
    onClick(btn);
  });
  return btn;
}

function boardSessionMdPath(link, rel) {
  var ws = String(link.workspace_path || '');
  if (!ws) { return rel; }
  return ws.replace(/[\\/]+$/, '') + '/' + rel;
}

/* FR-4726: the header Open in Chat button has no work-session error node.
   A missing errEl must not throw; the drawer status line or a note beside
   the button carries the message instead. */
function boardShowSessionChatError(errEl, message) {
  var text = message || '';
  if (errEl) {
    errEl.textContent = text;
    return;
  }
  var busy = document.getElementById('board-ask-busy');
  if (busy) {
    if (!text) {
      if (busy.getAttribute('data-open-chat-error') === '1') {
        busy.textContent = '';
        busy.hidden = true;
        busy.classList.remove('board-ask-error');
        busy.removeAttribute('data-open-chat-error');
      }
      return;
    }
    busy.hidden = false;
    busy.classList.add('board-ask-error');
    busy.setAttribute('data-open-chat-error', '1');
    busy.textContent = text;
    return;
  }
  var note = document.getElementById('board-drawer-open-chat-error');
  if (!text) {
    if (note) {
      note.textContent = '';
      note.hidden = true;
    }
    return;
  }
  var btn = document.getElementById('board-drawer-open-chat');
  if (!note && btn && btn.parentNode) {
    note = boardEl('span', 'board-open-chat-error', '');
    note.id = 'board-drawer-open-chat-error';
    note.setAttribute('role', 'status');
    btn.insertAdjacentElement('afterend', note);
  }
  if (note) {
    note.hidden = false;
    note.textContent = text;
  }
}

function boardOpenSessionChat(link, errEl) {
  if (!boardLaunchAllowed || !link || !link.conversation_id) { return; }
  boardShowSessionChatError(errEl, '');
  var conversation = String(link.conversation_id);
  var workspace = String(link.workspace_path || '');
  boardFetchJson('GET', '/api/workspace').then(function (info) {
    if (info && info.current === workspace) {
      return boardFetchJson('POST', '/api/command', { command: 'load_conversation', id: conversation })
        .then(function () {
          if (typeof window.dmuxaiShowChat === 'function') { window.dmuxaiShowChat(); }
        });
    }
    var switcher = window.dmuxaiSwitchWorkspace;
    if (typeof switcher !== 'function') {
      throw new Error('Switching workspace is not available in this dashboard.');
    }
    return boardFetchJson('POST', '/api/command', {
      command: 'prepare_open_conversation', workspace: workspace, id: conversation
    }).then(function () {
      return switcher(workspace, { conversation: conversation });
    }).then(function (res) {
      if (!res || !res.ok) {
        throw new Error((res && res.error) || 'Workspace switch failed.');
      }
    });
  }).catch(function (err) {
    boardShowSessionChatError(errEl, (err && err.message) || 'Could not open the conversation.');
  });
}

// SPEC-board-ask-resume FR-3836: the chat can continue the work session only
// when the item has a run link with a conversation.
var BOARD_CHAT_RESUME_OPTIONS = [
  ['auto', 'Work session (auto)'],
  ['fresh', 'Fresh with summary'],
  ['off', 'Item only']
];
var BOARD_CHAT_MODE_RE = /^\[(native|summary) resume \u00b7 ([^\]]+)\] /;

function boardHasWorkSession(item) {
  var sessions = item && Array.isArray(item.sessions) ? item.sessions : [];
  return sessions.some(function (link) { return link && link.kind === 'run' && !!link.conversation_id; });
}

// SPEC-md-viewer-chat FR-3840: the Markdown viewer docks a chat only for a
// link inside the open item modal, and only in `--web`.
window.dmuxaiMdViewerItemContext = function (trigger) {
  if (!boardLaunchAllowed || !boardSelectedId || !trigger || !trigger.closest) { return null; }
  if (!trigger.closest('#board-drawer')) { return null; }
  var item = boardSelectedItem || boardFindItem(boardSelectedId);
  if (!item || item.id !== boardSelectedId) { return null; }
  return {
    itemId: item.id,
    workspace: (item.workspace && item.workspace.path) || '',
    thread: Array.isArray(item.thread) ? item.thread : [],
    hasWorkSession: boardHasWorkSession(item),
    resumeOptions: BOARD_CHAT_RESUME_OPTIONS,
    fetchJson: boardFetchJson,
    onItem: function (fresh) {
      if (!fresh || boardSelectedId !== fresh.id) { return; }
      boardSelectedItem = fresh;
      boardRenderDrawer(fresh);
      boardRefreshList();
    }
  };
};

function boardRenderWorkSession(drawer, item) {
  var sessions = Array.isArray(item.sessions) ? item.sessions.slice().reverse() : [];
  if (!sessions.length) { return; }
  var section = boardEl('section', 'board-work-session');
  section.id = 'board-work-session';
  section.setAttribute('aria-label', 'Work session');
  section.appendChild(boardEl('h3', 'board-work-session-title', 'Work session'));
  var errEl = boardEl('div', 'board-work-session-error');
  errEl.setAttribute('aria-live', 'polite');
  var list = boardEl('ul', 'board-work-session-list');
  sessions.forEach(function (link) {
    var status = String(link.status || 'unknown');
    var row = boardEl('li', 'board-session');
    row.setAttribute('data-kind', String(link.kind || ''));
    row.setAttribute('data-status', status);
    var head = boardEl('div', 'board-session-head');
    head.appendChild(boardEl('span', 'board-session-kind', link.kind === 'ask' ? 'Ask' : 'Run'));
    var statusEl = boardEl('span', 'board-session-status', BOARD_SESSION_STATUS_LABELS[status] || status);
    if (/^[a-z_]+$/.test(status)) { statusEl.classList.add('board-session-status-' + status); }
    head.appendChild(statusEl);
    var who = [link.agent, link.model].filter(Boolean).join(' / ');
    if (who) { head.appendChild(boardEl('span', 'board-session-agent', who)); }
    var age = boardAgeMs(link.ended_ms || link.started_ms);
    if (age) { head.appendChild(boardEl('span', 'board-session-age', age)); }
    row.appendChild(head);

    var links = boardEl('div', 'board-session-links');
    if (link.run_id) {
      links.appendChild(boardSessionLinkButton('Run', 'board-session-run', function () {
        if (typeof window.dmuxaiOpenRun === 'function') { window.dmuxaiOpenRun(String(link.run_id)); }
      }));
    }
    if (link.graph_id) {
      links.appendChild(boardSessionLinkButton('Graph', 'board-session-graph', function () {
        if (typeof window.dmuxaiShowGraphRun === 'function') { window.dmuxaiShowGraphRun(String(link.graph_id)); }
      }));
    }
    if (link.conversation_id && boardLaunchAllowed) {
      links.appendChild(boardSessionLinkButton('Open in Chat', 'board-session-chat', function () {
        boardOpenSessionChat(link, errEl);
      }));
    }
    var mdPaths = Array.isArray(link.md_paths) ? link.md_paths : [];
    mdPaths.forEach(function (rel) {
      var path = String(rel);
      var btn = boardSessionLinkButton(path, 'board-session-md', function (trigger) {
        if (typeof window.dmuxaiOpenMdViewer === 'function') {
          window.dmuxaiOpenMdViewer(boardSessionMdPath(link, path), trigger);
        }
      });
      btn.setAttribute('data-md-path', path);
      links.appendChild(btn);
    });
    if (links.childNodes.length) { row.appendChild(links); }
    list.appendChild(row);
  });
  section.appendChild(list);
  section.appendChild(errEl);
  drawer.appendChild(section);
}

function boardDrawerMenuOpen() {
  var more = document.getElementById('board-drawer-more');
  return !!(more && more.getAttribute('aria-expanded') === 'true');
}

function boardPlaceDrawerMenu() {
  var menu = document.getElementById('board-drawer-menu');
  var more = document.getElementById('board-drawer-more');
  if (!menu || !more) { return; }
  var rect = more.getBoundingClientRect();
  var width = Math.max(220, Math.round(rect.width));
  var left = Math.round(rect.left);
  if (left + width > window.innerWidth - 8) {
    left = Math.max(8, window.innerWidth - 8 - width);
  }
  menu.style.inset = 'auto';
  menu.style.position = 'fixed';
  menu.style.margin = '0';
  menu.style.width = width + 'px';
  menu.style.left = left + 'px';
  menu.style.top = Math.round(rect.bottom + 4) + 'px';
  menu.style.zIndex = '40';
  var menuRect = menu.getBoundingClientRect();
  if (menuRect.bottom > window.innerHeight - 8) {
    var flipped = Math.round(rect.top - menuRect.height - 4);
    if (flipped < 8) { flipped = 8; }
    menu.style.top = flipped + 'px';
  }
}

function boardCloseDrawerMenu() {
  var menu = document.getElementById('board-drawer-menu');
  var more = document.getElementById('board-drawer-more');
  if (menu && typeof menu.hidePopover === 'function' && menu.matches && menu.matches(':popover-open')) {
    try { menu.hidePopover(); } catch (err) { /* ignore */ }
  }
  if (menu) {
    menu.hidden = true;
    menu.style.display = '';
  }
  if (more) { more.setAttribute('aria-expanded', 'false'); }
}

function boardOpenDrawerMenu() {
  var menu = document.getElementById('board-drawer-menu');
  var more = document.getElementById('board-drawer-more');
  if (!menu || !more) { return; }
  menu.hidden = false;
  if (typeof menu.showPopover === 'function') {
    try {
      if (!(menu.matches && menu.matches(':popover-open'))) { menu.showPopover(); }
    } catch (err) { /* stay in place when popover is unavailable */ }
  }
  menu.style.display = 'flex';
  boardPlaceDrawerMenu();
  more.setAttribute('aria-expanded', 'true');
}

function boardToggleDrawerMenu() {
  if (boardDrawerMenuOpen()) { boardCloseDrawerMenu(); }
  else { boardOpenDrawerMenu(); }
}

function boardRemoveRequestBox() {
  var box = document.getElementById('board-request-box');
  if (box && box.parentNode) { box.parentNode.removeChild(box); }
}

function boardDismissRequestBox() {
  boardRequestFlight += 1;
  boardRequestInFlightId = null;
  boardRemoveRequestBox();
}

function boardShowRequestNotice(message) {
  var notice = document.getElementById('board-request-notice');
  if (!notice) { return; }
  notice.textContent = message ? String(message) : '';
  notice.hidden = !message;
}

function boardBuildRequestBox(item, text, noticeText, sendDisabled) {
  var box = boardEl('div', 'board-request-box');
  box.id = 'board-request-box';
  var area = document.createElement('textarea');
  area.id = 'board-request-text';
  area.className = 'board-spec-feedback board-request-feedback';
  area.rows = 3;
  area.placeholder = '무엇을 바꿀지 적어줘 (Request changes)';
  area.setAttribute('aria-label', 'Change request');
  area.value = text || '';
  area.addEventListener('input', function () { boardShowRequestNotice(''); });
  box.appendChild(area);
  var actions = boardEl('div', 'board-request-actions');
  var send = boardEl('button', 'btn btn-small btn-primary', '요청 보내기');
  send.type = 'button';
  send.id = 'board-request-send';
  send.disabled = !!sendDisabled;
  send.addEventListener('click', function () { boardSubmitRequestChanges(item); });
  actions.appendChild(send);
  var cancel = boardEl('button', 'btn btn-small', '취소');
  cancel.type = 'button';
  cancel.id = 'board-request-cancel';
  cancel.addEventListener('click', function () { boardDismissRequestBox(); });
  actions.appendChild(cancel);
  box.appendChild(actions);
  var notice = boardEl('p', '', noticeText || '');
  notice.id = 'board-request-notice';
  notice.setAttribute('role', 'status');
  notice.setAttribute('aria-live', 'polite');
  notice.hidden = !noticeText;
  box.appendChild(notice);
  return box;
}

function boardSubmitRequestChanges(item) {
  var area = document.getElementById('board-request-text');
  var raw = area && area.value ? area.value : '';
  var text = raw.trim();
  if (!text) {
    boardShowRequestNotice('변경 요청 내용을 적어줘.');
    return;
  }
  var send = document.getElementById('board-request-send');
  if (send) { send.disabled = true; }
  var flight = ++boardRequestFlight;
  boardRequestInFlightId = item.id;
  boardDecide(item.id, 'request_changes', { text: text }).then(function () {
    if (flight !== boardRequestFlight) { return; }
    boardRequestInFlightId = null;
    boardClearRequestFlightNotice(item.id);
    boardRemoveRequestBox();
  }).catch(function (err) {
    if (flight !== boardRequestFlight) { return; }
    boardRequestInFlightId = null;
    var message = (err && err.message) ? err.message : 'Request failed';
    var notice = document.getElementById('board-request-notice');
    if (notice) {
      var btn = document.getElementById('board-request-send');
      if (btn) { btn.disabled = false; }
      boardShowRequestNotice(message);
      return;
    }
    /* FR-4732: the box is already gone, so the drawer status line keeps the error. */
    if (boardSelectedId === item.id) {
      boardRequestFlightNotice[item.id] = message;
      boardApplyRequestFlightNotice(item.id);
    }
  });
}

function boardClearRequestFlightNotice(itemId) {
  var message = boardRequestFlightNotice[itemId];
  if (!message) { return; }
  delete boardRequestFlightNotice[itemId];
  if (boardSelectedId !== itemId) { return; }
  var busy = document.getElementById('board-ask-busy');
  if (busy && busy.textContent === message) {
    busy.textContent = '';
    busy.hidden = true;
    busy.classList.remove('board-ask-error');
  }
}

function boardApplyRequestFlightNotice(itemId) {
  var message = boardRequestFlightNotice[itemId];
  if (!message || boardSelectedId !== itemId) { return; }
  var busy = document.getElementById('board-ask-busy');
  if (!busy || busy.textContent === 'Asking planner\u2026') { return; }
  busy.hidden = false;
  busy.classList.add('board-ask-error');
  busy.textContent = message;
}

/* FR-4729: the only pending-question rule. (a) grill interview is open.
   (b) the latest thread entry is from the planner or a bot, so the owner
   has not replied yet. */
function boardPendingAnswerId(item) {
  if (!item) { return ''; }
  var planning = item.planning;
  if (planning && planning.state === 'interviewing' && planning.interview_id) {
    return 'board-interview-answer';
  }
  if (!Array.isArray(item.thread) || item.thread.length === 0) { return ''; }
  var last = item.thread[item.thread.length - 1];
  var from = last && typeof last.from === 'string' ? last.from : '';
  if (from === 'planner' || from.indexOf('bot:') === 0) {
    return 'board-chat-input';
  }
  return '';
}

function boardItemHasPendingQuestion(item) {
  return boardPendingAnswerId(item) !== '';
}

function boardRememberInterviewAnswer(id, value) {
  if (!id) { return; }
  if (value) {
    boardInterviewMovedDraft[id] = value;
    boardRequestHeldDraft[id] = value;
  } else {
    delete boardInterviewMovedDraft[id];
    delete boardRequestHeldDraft[id];
  }
}

function boardApplyInterviewAnswerDraft(ta, item) {
  if (!ta || ta.value !== '' || !item || !item.id) { return; }
  if (boardInterviewMovedDraft[item.id]) {
    ta.value = boardInterviewMovedDraft[item.id];
    return;
  }
  if (boardRequestHeldDraft[item.id]) {
    ta.value = boardRequestHeldDraft[item.id];
    boardInterviewMovedDraft[item.id] = ta.value;
  }
}

function boardParkRequestDraft(item, requestText, chatDraft) {
  if (!item || !item.id || requestText === '') { return chatDraft; }
  var answerId = boardPendingAnswerId(item);
  var answer = null;
  if (answerId === 'board-interview-answer') {
    var section = document.getElementById('board-interview');
    answer = section ? section.querySelector('#board-interview-answer') : null;
  } else if (answerId) {
    answer = document.getElementById(answerId);
  }
  if (answer && answer.value === '') {
    if (answerId === 'board-interview-answer') {
      answer.value = requestText;
      boardInterviewMovedDraft[item.id] = requestText;
      boardRequestHeldDraft[item.id] = requestText;
      return chatDraft;
    }
    delete boardRequestHeldDraft[item.id];
    return requestText;
  }
  boardRequestHeldDraft[item.id] = requestText;
  return chatDraft;
}

function boardOpenRequestBox(item, anchor) {
  if (boardItemHasPendingQuestion(item)) {
    boardCloseDrawerMenu();
    return;
  }
  boardCloseDrawerMenu();
  var area = document.getElementById('board-request-text');
  if (area) {
    try { area.focus(); } catch (err) { /* ignore */ }
    return;
  }
  if (!anchor) { return; }
  var seeded = '';
  if (item && item.id && boardRequestHeldDraft[item.id]) {
    seeded = boardRequestHeldDraft[item.id];
    delete boardRequestHeldDraft[item.id];
  }
  anchor.insertAdjacentElement('afterend', boardBuildRequestBox(item, seeded, '', false));
  var opened = document.getElementById('board-request-text');
  if (opened) {
    try { opened.focus(); } catch (err) { /* ignore */ }
  }
}

function boardSyncChatPrimary(item) {
  var send = document.getElementById('board-chat-send');
  if (!send || !item) { return; }
  var revise = document.getElementById('board-ask-revise');
  var ta = document.getElementById('board-chat-input');
  var text = ta && ta.value ? ta.value.trim() : '';
  var pending = boardAskPending[item.id];
  var isBusy = !!(boardLaunchAllowed && pending && !pending.error);
  var mode = 'send';
  var label = '보내기';
  if (boardLaunchAllowed && !item.plan && !text) {
    mode = 'draft';
    label = '계획 세우기';
  }
  send.textContent = label;
  send.setAttribute('data-mode', mode);
  if (!boardLaunchAllowed) {
    send.disabled = false;
  } else if (isBusy || (item.plan && !text)) {
    send.disabled = true;
  } else {
    send.disabled = false;
  }
  if (revise) {
    revise.hidden = !(boardLaunchAllowed && !!item.plan && !!text);
    revise.disabled = revise.hidden || isBusy;
  }
}

function boardRenderDrawer(item) {
  var wrap = document.getElementById('board-drawer-wrap');
  var drawer = document.getElementById('board-drawer');
  if (!wrap || !drawer) { return; }
  wrap.hidden = false;
  wrap.classList.add('open');
  document.body.classList.add('board-modal-open');

  var existingInput = document.getElementById('board-chat-input');
  var prevItemId = boardSelectedItem ? boardSelectedItem.id : null;
  var preserveDraft = !!(existingInput && prevItemId === item.id);
  var draftText = preserveDraft ? existingInput.value : '';
  var existingNote = document.getElementById('board-chat-note-only');
  var draftNoteOnly = preserveDraft && existingNote ? !!existingNote.checked : false;
  var existingResume = document.getElementById('board-chat-resume');
  var draftResume = preserveDraft && existingResume ? existingResume.value : 'auto';
  var focusWasInput = preserveDraft && document.activeElement === existingInput;
  var existingRequest = document.getElementById('board-request-box');
  if (prevItemId && prevItemId !== item.id) {
    boardRequestFlight += 1;
    boardRequestInFlightId = null;
    delete boardRequestFlightNotice[prevItemId];
  }
  var preserveRequest = !!(existingRequest && prevItemId === item.id);
  var requestDraft = '';
  var requestNotice = '';
  var focusWasRequest = false;
  if (preserveRequest) {
    var existingRequestText = document.getElementById('board-request-text');
    var existingRequestNotice = document.getElementById('board-request-notice');
    requestDraft = existingRequestText ? existingRequestText.value : '';
    if (existingRequestNotice && !existingRequestNotice.hidden) {
      requestNotice = existingRequestNotice.textContent || '';
    }
    focusWasRequest = existingRequest.contains(document.activeElement);
  }
  var existingSpecFeedback = document.getElementById('board-spec-feedback');
  var specDraft = existingSpecFeedback && prevItemId === item.id ? existingSpecFeedback.value : '';

  var pendingAsk = boardAskPending[item.id];
  if (pendingAsk && !pendingAsk.error) {
    if (boardCountPlannerMessages(item) > pendingAsk.baselineCount) {
      delete boardAskPending[item.id];
      boardStopAskPoll(item.id);
      var lastPlanner = null;
      if (Array.isArray(item.thread)) {
        for (var pi = item.thread.length - 1; pi >= 0; pi--) {
          if (item.thread[pi] && item.thread[pi].from === 'planner') {
            lastPlanner = item.thread[pi].text || '';
            break;
          }
        }
      }
      if (lastPlanner && BOARD_ASK_FAILED_RE.test(lastPlanner) && BOARD_ASK_QUOTA_RE.test(lastPlanner)) {
        pendingAsk = {
          baselineCount: pendingAsk.baselineCount,
          error: boardFormatAskError(lastPlanner),
          startedAtMs: pendingAsk.startedAtMs
        };
        boardAskPending[item.id] = pendingAsk;
      } else {
        pendingAsk = null;
      }
    } else if (Date.now() - pendingAsk.startedAtMs >= BOARD_ASK_TIMEOUT_MS) {
      boardStopAskPoll(item.id);
      pendingAsk.error = 'No answer yet \u2014 check the thread later';
    } else if (boardUiOpen && boardSelectedId === item.id && boardAskPollId !== item.id) {
      boardStartAskPoll(item.id);
    }
  }
  var interviewRoot = document.getElementById('board-interview');
  var existingInterview = interviewRoot ? interviewRoot.querySelector('#board-interview-answer') : null;
  if (prevItemId === item.id && existingInterview && item.id) {
    boardRememberInterviewAnswer(item.id, existingInterview.value);
  }
  if (preserveRequest && prevItemId === item.id && boardItemHasPendingQuestion(item)) {
    draftText = boardParkRequestDraft(item, requestDraft, draftText);
    preserveRequest = false;
    focusWasRequest = false;
  }
  drawer.textContent = '';
  var header = boardEl('div', 'board-modal-header');
  var heading = boardEl('div', 'board-drawer-heading');
  var titleEl = boardEl('h3', 'board-drawer-title', item.title);
  titleEl.id = 'board-drawer-title';
  heading.appendChild(titleEl);
  if (item.lane !== 'done' && item.lane !== 'rejected') {
    var dChat = boardEl('button', 'btn btn-primary board-open-chat-btn', 'Open in Chat');
    dChat.type = 'button';
    dChat.id = 'board-drawer-open-chat';
    dChat.addEventListener('click', function () {
      var sessions = Array.isArray(item.sessions) ? item.sessions : [];
      var withConv = null;
      for (var si = sessions.length - 1; si >= 0; si--) {
        if (sessions[si] && sessions[si].conversation_id) { withConv = sessions[si]; break; }
      }
      if (boardLaunchAllowed && withConv && typeof boardOpenSessionChat === 'function') {
        boardOpenSessionChat(withConv, null);
      } else {
        boardCloseDrawer();
        var chatBtn = document.querySelector('[data-view="chat"]');
        if (chatBtn) {
          chatBtn.click();
        } else if (typeof window.dmuxaiShowChat === 'function') {
          window.dmuxaiShowChat();
        } else {
          var chatToggle = document.getElementById('chat-toggle');
          if (chatToggle) { chatToggle.click(); }
        }
      }
    });
    heading.appendChild(dChat);
  }
  header.appendChild(heading);
  var closeBtn = boardEl('button', 'btn sidebar-close board-modal-close', '\u00D7');
  closeBtn.type = 'button';
  closeBtn.id = 'board-modal-close';
  closeBtn.setAttribute('aria-label', 'Close');
  closeBtn.addEventListener('click', function (e) {
    e.stopPropagation();
    boardCloseDrawer();
  });
  header.appendChild(closeBtn);
  drawer.appendChild(header);
  var summaryEl = boardEl('p', 'board-drawer-summary', item.summary || '');
  drawer.appendChild(summaryEl);
  boardAppendPlanningStatus(drawer, item, 'board-drawer-planning');
  if (typeof window.dmuxaiLinkifyMdPaths === 'function') {
    window.dmuxaiLinkifyMdPaths(summaryEl);
  }
  boardRenderSpecReview(drawer, item, specDraft);
  boardRenderInterview(drawer, item);
  var planReview = boardPlanReviewPending(item);
  if (item.plan) {
    if (planReview) {
      var planTitle = boardEl('h4', 'board-review-title', 'Plan review');
      planTitle.id = 'board-plan-review-title';
      drawer.appendChild(planTitle);
    }
    drawer.appendChild(boardEl('p', 'board-plan-meta',
      (item.plan.hash || '—') + ' · revision ' + item.plan.revision));
    if (boardPlanConflictId === item.id) {
      drawer.appendChild(boardEl('p', 'board-plan-notice', 'Plan changed — reload'));
    }
    var planScroll = boardEl('div', 'board-plan-table-wrap');
    var table = document.createElement('table');
    table.className = 'board-plan-table';
    table.setAttribute('id', 'board-plan-steps');
    var colgroup = document.createElement('colgroup');
    [
      { w: '90px', cls: 'board-plan-col-id' },
      { w: '110px', cls: 'board-plan-col-role' },
      { w: '110px', cls: 'board-plan-col-runner' },
      { w: '150px', cls: 'board-plan-col-model' },
      { w: '120px', cls: 'board-plan-col-deps' },
      { w: 'auto', cls: 'board-plan-col-job' },
      { w: '80px', cls: 'board-plan-col-actions' }
    ].forEach(function (col) {
      var cg = document.createElement('col');
      cg.className = col.cls;
      if (col.w !== 'auto') { cg.style.width = col.w; }
      colgroup.appendChild(cg);
    });
    table.appendChild(colgroup);
    var thead = document.createElement('thead');
    var hrow = document.createElement('tr');
    ['id', 'role', 'runner', 'model', 'depends_on', 'job', ''].forEach(function (h) {
      var th = document.createElement('th');
      th.textContent = h;
      hrow.appendChild(th);
    });
    thead.appendChild(hrow);
    table.appendChild(thead);
    var tbody = document.createElement('tbody');
    boardRenderPlanTable(tbody, item.plan);
    table.appendChild(tbody);
    planScroll.appendChild(table);
    drawer.appendChild(planScroll);
    var planActions = boardEl('div', 'board-plan-actions');
    var addStep = boardEl('button', 'btn btn-small', 'Add step');
    addStep.type = 'button';
    addStep.id = 'board-add-step';
    planActions.appendChild(addStep);
    var savePlan = boardEl('button', 'btn btn-small btn-primary', 'Save plan');
    savePlan.type = 'button';
    savePlan.id = 'board-save-plan';
    planActions.appendChild(savePlan);
    drawer.appendChild(planActions);
    savePlan.addEventListener('click', function () { boardSavePlan(item.id, item.plan); });
    addStep.addEventListener('click', function () { boardAddPlanStep(); });
    var errBox = boardEl('div', 'board-plan-errors');
    errBox.id = 'board-plan-errors';
    drawer.appendChild(errBox);
    if (planReview) {
      var reviewActions = boardEl('div', 'board-plan-review-actions');
      reviewActions.setAttribute('aria-label', 'Plan review');
      var planApprove = boardEl('button', 'btn btn-small btn-primary', 'Approve');
      planApprove.type = 'button';
      planApprove.id = 'board-plan-approve';
      planApprove.addEventListener('click', function () { boardDecide(item.id, 'approve'); });
      reviewActions.appendChild(planApprove);
      var planReject = boardEl('button', 'btn btn-small btn-danger', 'Reject');
      planReject.type = 'button';
      planReject.id = 'board-plan-reject';
      planReject.addEventListener('click', function () {
        if (!window.confirm('Reject this item?')) { return; }
        boardDecide(item.id, 'reject');
      });
      reviewActions.appendChild(planReject);
      drawer.appendChild(reviewActions);
    }
    if (item.plan.previous_steps && item.plan.previous_steps.length) {
      var diff = boardEl('details', 'board-plan-diff');
      var sum = document.createElement('summary');
      sum.textContent = 'Diff vs previous revision';
      diff.appendChild(sum);
      var pre = boardEl('pre', 'board-plan-diff-body');
      var lines = [];
      for (var di = 0; di < item.plan.previous_steps.length; di++) {
        var prev = item.plan.previous_steps[di];
        var cur = item.plan.steps[di];
        if (!cur || prev.job !== cur.job) {
          lines.push((prev.id || di) + ': ' + (prev.job || '') + ' → ' + (cur ? cur.job : '(removed)'));
        }
      }
      pre.textContent = lines.join('\n');
      diff.appendChild(pre);
      drawer.appendChild(diff);
    }
  }
  var decisionLine = 'No decision yet';
  if (item.decision) {
    var dParts = [item.decision.verdict, item.decision.by ? 'by ' + item.decision.by : ''];
    if (item.decision.text) {
      dParts.push(item.decision.text);
    } else if (
      item.decision.option !== undefined &&
      item.decision.option !== null &&
      item.options &&
      item.options[item.decision.option]
    ) {
      dParts.push(item.options[item.decision.option]);
    }
    decisionLine = dParts.filter(Boolean).join(' · ');
  }
  drawer.appendChild(boardEl('p', 'board-decision-record', decisionLine));
  var isOpenItem = item.lane !== 'done' && item.lane !== 'rejected';
  if (isOpenItem) {
    var drawerActions = boardEl('div', 'board-drawer-actions');
    drawerActions.id = 'board-drawer-actions';
    drawerActions.setAttribute('aria-label', 'Item actions');
    if (item.options && item.options.length) {
      for (var doi = 0; doi < item.options.length; doi++) {
        if (boardIsVerdictOption(item.options[doi])) { continue; }
        (function (optIndex, optLabel) {
          var optBtn = boardEl('button', 'btn btn-small', optLabel);
          optBtn.type = 'button';
          optBtn.setAttribute('data-drawer-option', String(optIndex));
          optBtn.addEventListener('click', function () {
            boardDecide(item.id, 'answer', { option: optIndex });
          });
          drawerActions.appendChild(optBtn);
        })(doi, item.options[doi]);
      }
    }
    if (!planReview) {
      var dApprove = boardEl('button', 'btn btn-small btn-primary', 'Approve');
      dApprove.type = 'button';
      dApprove.id = 'board-drawer-approve';
      dApprove.addEventListener('click', function () { boardDecide(item.id, 'approve'); });
      drawerActions.appendChild(dApprove);
    }
    var dMore = boardEl('button', 'btn btn-small', '\u22EF');
    dMore.type = 'button';
    dMore.id = 'board-drawer-more';
    dMore.setAttribute('aria-label', 'More actions');
    dMore.setAttribute('aria-haspopup', 'menu');
    dMore.setAttribute('aria-expanded', 'false');
    dMore.setAttribute('aria-controls', 'board-drawer-menu');
    dMore.addEventListener('click', function (e) {
      e.stopPropagation();
      boardToggleDrawerMenu();
    });
    drawerActions.appendChild(dMore);
    var dMenu = boardEl('div', 'board-drawer-menu');
    dMenu.id = 'board-drawer-menu';
    dMenu.setAttribute('role', 'menu');
    dMenu.setAttribute('popover', 'manual');
    dMenu.hidden = true;
    if (!boardItemHasPendingQuestion(item)) {
      var dChanges = boardEl('button', 'btn btn-small', 'Request changes');
      dChanges.type = 'button';
      dChanges.id = 'board-drawer-request-changes';
      dChanges.addEventListener('click', function () {
        boardOpenRequestBox(item, drawerActions);
      });
      dMenu.appendChild(dChanges);
    }
    if (!planReview) {
      var dReject = boardEl('button', 'btn btn-small btn-danger', 'Reject');
      dReject.type = 'button';
      dReject.id = 'board-drawer-reject';
      dReject.addEventListener('click', function () {
        boardCloseDrawerMenu();
        if (!window.confirm('Reject this item?')) { return; }
        boardDecide(item.id, 'reject');
      });
      dMenu.appendChild(dReject);
    }
    var laneSel = document.createElement('select');
    laneSel.className = 'board-lane-menu board-drawer-lane';
    laneSel.id = 'board-drawer-lane';
    laneSel.setAttribute('aria-label', 'Move lane');
    if (BOARD_MOVABLE_LANES.indexOf(item.lane) < 0) {
      var dCur = document.createElement('option');
      dCur.value = '';
      dCur.textContent = BOARD_LANE_LABELS[item.lane] || item.lane;
      dCur.disabled = true;
      dCur.selected = true;
      laneSel.appendChild(dCur);
    }
    for (var dmi = 0; dmi < BOARD_MOVABLE_LANES.length; dmi++) {
      var dOpt = document.createElement('option');
      dOpt.value = BOARD_MOVABLE_LANES[dmi];
      dOpt.textContent = BOARD_LANE_LABELS[BOARD_MOVABLE_LANES[dmi]] || BOARD_MOVABLE_LANES[dmi];
      if (BOARD_MOVABLE_LANES[dmi] === item.lane) { dOpt.selected = true; }
      laneSel.appendChild(dOpt);
    }
    var dHintOpt = document.createElement('option');
    dHintOpt.value = '';
    dHintOpt.disabled = true;
    dHintOpt.textContent = 'Approved / Rejected (use Approve or Reject)';
    laneSel.appendChild(dHintOpt);
    laneSel.addEventListener('change', function (ev) {
      var sel = ev.target;
      if (!sel.value) { return; }
      boardCloseDrawerMenu();
      boardFetchJson('POST', '/api/board/' + encodeURIComponent(item.id) + '/lane', { lane: sel.value }, true)
        .then(function () { boardRefreshList(); boardOpenDrawer(item.id, true); })
        .catch(function () { /* ignore */ });
    });
    dMenu.appendChild(laneSel);
    var menuShown = false;
    for (var mvi = 0; mvi < dMenu.children.length; mvi++) {
      if (!dMenu.children[mvi].hidden) { menuShown = true; break; }
    }
    if (!menuShown) { dMore.hidden = true; }
    drawerActions.appendChild(dMenu);
    drawer.appendChild(drawerActions);
    if (preserveRequest) {
      drawerActions.insertAdjacentElement(
        'afterend',
        boardBuildRequestBox(
          item,
          requestDraft,
          requestNotice,
          boardRequestInFlightId === item.id
        )
      );
    }
  }
  if ((item.lane === 'done' || item.lane === 'unknown') && !item.checked) {
    var checkWrap = boardEl('div', 'board-check-actions');
    var checkBtn = boardEl('button', 'btn btn-small btn-primary', 'Mark checked');
    checkBtn.type = 'button';
    checkBtn.id = 'board-mark-checked';
    checkBtn.addEventListener('click', function () { boardCheckItem(item.id); });
    checkWrap.appendChild(checkBtn);
    drawer.appendChild(checkWrap);
  } else if (item.checked) {
    var chkLine = 'Checked by ' + (item.checked.by || 'owner');
    if (item.checked.text) { chkLine += ' · ' + item.checked.text; }
    drawer.appendChild(boardEl('p', 'board-checked-record', chkLine));
  }
  var runWrap = boardEl('div', 'board-run-actions');
  var runnable = boardIsItemRunnable(item);
  runWrap.hidden = !runnable;
  var runBtn = boardEl('button', 'btn btn-small btn-primary', 'Run');
  runBtn.type = 'button';
  runBtn.id = 'board-run';
  runBtn.hidden = !runnable;
  runWrap.appendChild(runBtn);
  var runErr = boardEl('div', 'board-run-error');
  runErr.id = 'board-run-error';
  runErr.setAttribute('aria-live', 'polite');
  runWrap.appendChild(runErr);
  drawer.appendChild(runWrap);
  runBtn.addEventListener('click', function () { boardRunItem(item); });
  boardRenderWorkSession(drawer, item);

  var chat = boardEl('section', 'board-chat');
  chat.setAttribute('aria-label', 'Side chat');
  var thread = boardEl('div', 'board-chat-thread');
  thread.id = 'board-chat-thread';
  if (item.thread) {
    for (var ti = 0; ti < item.thread.length; ti++) {
      var msg = item.thread[ti];
      var line = boardEl('div', 'board-chat-msg');
      if (msg.from === 'owner') {
        line.classList.add('board-chat-msg-owner');
      }
      line.appendChild(boardEl('div', 'board-chat-sender', msg.from || 'unknown'));
      line.appendChild(boardEl('div', 'board-chat-time', boardFormatChatTime(msg.at_ms)));
      var msgText = msg.text || '';
      var modeMatch = msg.from === 'planner' ? BOARD_CHAT_MODE_RE.exec(msgText) : null;
      if (modeMatch) {
        var modeLabel = (modeMatch[1] === 'native' ? 'Native resume' : 'Summary resume') + ' \u00b7 ' + modeMatch[2];
        var modeEl = boardEl('div', 'board-chat-mode', modeLabel);
        modeEl.setAttribute('data-mode', modeMatch[1]);
        line.appendChild(modeEl);
        msgText = msgText.slice(modeMatch[0].length);
      }
      var bubble = boardEl('div', 'board-chat-bubble', msgText);
      line.appendChild(bubble);
      if (typeof window.dmuxaiLinkifyMdPaths === 'function') {
        window.dmuxaiLinkifyMdPaths(bubble);
      }
      thread.appendChild(line);
    }
  }
  chat.appendChild(thread);
  var ta = document.createElement('textarea');
  ta.id = 'board-chat-input';
  ta.className = 'board-chat-input';
  ta.rows = 3;
  ta.setAttribute('aria-label', 'Message');
  if (draftText) { ta.value = draftText; }
  chat.appendChild(ta);

  var chatActions = boardEl('div', 'board-chat-actions');
  var send = boardEl('button', 'btn btn-small btn-primary', '보내기');
  send.type = 'button';
  send.id = 'board-chat-send';
  send.setAttribute('data-mode', 'send');
  chatActions.appendChild(send);

  var savedAskAgent = boardLoadAskAgent(item);
  var agentSel = document.createElement('select');
  agentSel.id = 'board-chat-agent';
  agentSel.className = 'board-chat-agent';
  agentSel.setAttribute('aria-label', 'Agent');
  boardPopulateAskAgentSelect(agentSel, boardAskRunners, savedAskAgent.agent);
  agentSel.hidden = !boardLaunchAllowed;

  var modelInput = document.createElement('input');
  modelInput.type = 'text';
  modelInput.id = 'board-chat-model';
  modelInput.className = 'board-chat-model';
  modelInput.placeholder = 'model (default)';
  modelInput.setAttribute('aria-label', 'Model');
  modelInput.value = savedAskAgent.model || '';
  modelInput.hidden = !boardLaunchAllowed;

  agentSel.addEventListener('change', function () {
    boardSaveAskAgent(item, agentSel.value, modelInput.value.trim());
  });
  modelInput.addEventListener('change', function () {
    boardSaveAskAgent(item, agentSel.value, modelInput.value.trim());
  });

  var resumeSel = document.createElement('select');
  resumeSel.id = 'board-chat-resume';
  resumeSel.className = 'board-chat-resume';
  resumeSel.setAttribute('aria-label', 'Ask mode');
  BOARD_CHAT_RESUME_OPTIONS.forEach(function (opt) {
    var option = document.createElement('option');
    option.value = opt[0];
    option.textContent = opt[1];
    resumeSel.appendChild(option);
  });
  resumeSel.value = draftResume;
  resumeSel.hidden = !(boardLaunchAllowed && boardHasWorkSession(item));

  var reviseBtn = boardEl('button', 'btn btn-small', '계획 수정');
  reviseBtn.type = 'button';
  reviseBtn.id = 'board-ask-revise';
  chatActions.appendChild(reviseBtn);

  var noteLabel = boardEl('label', 'board-chat-note-only');
  noteLabel.hidden = !boardLaunchAllowed;
  var noteChk = document.createElement('input');
  noteChk.type = 'checkbox';
  noteChk.id = 'board-chat-note-only';
  noteChk.checked = draftNoteOnly;
  noteLabel.appendChild(noteChk);
  noteLabel.appendChild(document.createTextNode('Note only (no planner answer)'));

  var options = document.createElement('details');
  options.id = 'board-chat-options';
  options.className = 'board-chat-options';
  var optionsSummary = document.createElement('summary');
  optionsSummary.textContent = '옵션';
  options.appendChild(optionsSummary);
  options.appendChild(agentSel);
  options.appendChild(modelInput);
  options.appendChild(resumeSel);
  options.appendChild(noteLabel);
  chat.appendChild(chatActions);
  chat.appendChild(options);

  var isBusy = !!(boardLaunchAllowed && pendingAsk && !pendingAsk.error);

  var askBusy = boardEl('div', 'board-ask-busy');
  askBusy.id = 'board-ask-busy';
  askBusy.setAttribute('aria-live', 'polite');
  askBusy.setAttribute('role', 'status');
  if (isBusy) {
    askBusy.hidden = false;
    askBusy.textContent = 'Asking planner\u2026';
  } else if (boardRequestFlightNotice[item.id]) {
    askBusy.hidden = false;
    askBusy.classList.add('board-ask-error');
    askBusy.textContent = boardRequestFlightNotice[item.id];
  } else if (!boardLaunchAllowed) {
    askBusy.hidden = true;
  } else if (pendingAsk && pendingAsk.error) {
    askBusy.hidden = false;
    askBusy.classList.add('board-ask-error');
    askBusy.textContent = pendingAsk.error;
  } else {
    askBusy.hidden = true;
  }
  chat.appendChild(askBusy);
  drawer.appendChild(chat);

  var drawerBody = boardEl('div', 'board-drawer-body');
  while (drawer.children.length > 1) {
    drawerBody.appendChild(drawer.children[1]);
  }
  drawer.appendChild(drawerBody);
  drawerBody.addEventListener('scroll', function () {
    if (boardDrawerMenuOpen()) { boardPlaceDrawerMenu(); }
  });
  boardSyncChatPrimary(item);

  send.addEventListener('click', function () {
    if (send.getAttribute('data-mode') === 'draft') {
      boardAskPlanner(item.id, false, true);
    } else {
      boardSendChat(item.id);
    }
  });
  reviseBtn.addEventListener('click', function () { boardAskPlanner(item.id, true); });
  ta.addEventListener('input', function () { boardSyncChatPrimary(item); });
  ta.addEventListener('keydown', function (e) {
    if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      boardSendChat(item.id);
    }
  });

  if (boardNeedsFocus) {
    boardNeedsFocus = false;
    if (typeof closeBtn.focus === 'function') {
      try { closeBtn.focus(); } catch (err) { /* ignore */ }
    }
  } else if (focusWasInput) {
    try { ta.focus(); } catch (err) { /* ignore */ }
  } else if (focusWasRequest) {
    var keptRequest = document.getElementById('board-request-text');
    if (keptRequest) {
      try { keptRequest.focus(); } catch (err) { /* ignore */ }
    }
  }
}

function boardAskPlanner(id, revise, draft) {
  if (!boardLaunchAllowed) { return; }
  if (boardAskPending[id] && !boardAskPending[id].error) { return; }
  var ta = document.getElementById('board-chat-input');
  var text = ta && ta.value ? ta.value.trim() : '';
  if (!draft && !text) { return; }
  var item = boardFindItem(id);
  var baselineCount = boardCountPlannerMessages(item);
  boardAskPending[id] = {
    baselineCount: baselineCount,
    error: null,
    startedAtMs: Date.now()
  };
  boardSyncChatPrimary(item || { id: id });
  var busy = document.getElementById('board-ask-busy');
  if (busy) {
    busy.classList.remove('board-ask-error');
    busy.hidden = false;
    busy.textContent = 'Asking planner\u2026';
  }
  boardStartAskPoll(id);
  var askBody = draft ? { draft: true } : { text: text, revise: !!revise };
  var agentSel = document.getElementById('board-chat-agent');
  var modelInput = document.getElementById('board-chat-model');
  var chosenAgent = agentSel && !agentSel.hidden ? agentSel.value : '';
  var chosenModel = modelInput && !modelInput.hidden ? modelInput.value.trim() : '';
  if (chosenAgent) {
    askBody.agent = chosenAgent;
    if (chosenModel) { askBody.model = chosenModel; }
  }
  if (item) { boardSaveAskAgent(item, chosenAgent, chosenModel); }
  var resumeSel = document.getElementById('board-chat-resume');
  if (!draft && !revise && resumeSel && !resumeSel.hidden) { askBody.resume = resumeSel.value; }
  boardFetchJson('POST', '/api/board/' + encodeURIComponent(id) + '/ask', askBody).then(function () {
    var curTa = document.getElementById('board-chat-input');
    if (curTa) { curTa.value = ''; }
    if (boardSelectedId === id) {
      boardOpenDrawer(id, true);
    }
  }).catch(function (err) {
    boardStopAskPoll(id);
    var msg = boardFormatAskError((err && err.message) ? err.message : 'Ask failed');
    boardAskPending[id] = {
      baselineCount: baselineCount,
      error: msg,
      startedAtMs: Date.now()
    };
    var curBusy = document.getElementById('board-ask-busy');
    var curItem = boardFindItem(id);
    boardSyncChatPrimary(curItem || { id: id });
    if (curBusy) {
      curBusy.classList.add('board-ask-error');
      curBusy.hidden = false;
      curBusy.textContent = msg;
    }
  });
}

function boardRunItem(item) {
  if (!boardLaunchAllowed || !boardIsItemRunnable(item)) { return; }
  if (!window.confirm('Run this plan now?')) { return; }
  var errEl = document.getElementById('board-run-error');
  if (errEl) { errEl.textContent = ''; }
  var body = item.plan && item.plan.hash ? { plan_hash: item.plan.hash } : {};
  boardFetchJson('POST', '/api/board/' + encodeURIComponent(item.id) + '/run', body)
    .then(function () {
      boardRefreshList();
    })
    .catch(function (err) {
      if (errEl) {
        errEl.textContent = (err && err.message) ? err.message : 'Run failed';
      }
    });
}

/* Rows keep every field of their original plan step that the table does not
   edit (task, sensitive, ...); new rows join the first task (FR-3812). */
function boardCollectSteps(plan) {
  var tbody = document.querySelector('#board-plan-steps tbody');
  if (!tbody) { return []; }
  var original = plan && Array.isArray(plan.steps) ? plan.steps : [];
  var tasks = plan && Array.isArray(plan.tasks) ? plan.tasks : [];
  var firstTaskId = tasks.length && tasks[0] && tasks[0].id ? tasks[0].id : null;
  var steps = [];
  var rows = tbody.querySelectorAll('tr');
  for (var i = 0; i < rows.length; i++) {
    var row = rows[i];
    var index = row.getAttribute('data-step-index');
    var base = index !== null ? original[parseInt(index, 10)] : null;
    var step = { id: '', role: '', runner: '', depends_on: [], job: '' };
    if (base) {
      for (var key in base) {
        if (Object.prototype.hasOwnProperty.call(base, key)) { step[key] = base[key]; }
      }
    } else if (firstTaskId) {
      step.task = firstTaskId;
    }
    var inputs = row.querySelectorAll('input, textarea');
    for (var j = 0; j < inputs.length; j++) {
      var field = inputs[j].getAttribute('data-field');
      var val = inputs[j].value.trim();
      if (field === 'depends_on') {
        step.depends_on = val ? val.split(',').map(function (s) { return s.trim(); }).filter(Boolean) : [];
      } else if (field === 'model') {
        step.model = val || null;
      } else if (field) {
        step[field] = val;
      }
    }
    steps.push(step);
  }
  return steps;
}

function boardSavePlan(id, plan) {
  if (!plan && boardSelectedItem && boardSelectedItem.id === id) {
    plan = boardSelectedItem.plan;
  }
  var steps = boardCollectSteps(plan);
  var errBox = document.getElementById('board-plan-errors');
  if (errBox) { errBox.textContent = ''; }
  boardFetchJson('POST', '/api/board/' + encodeURIComponent(id) + '/plan', { steps: steps })
    .then(function () {
      boardOpenDrawer(id, true);
      boardRefreshList();
    })
  .catch(function (err) {
    if (errBox) {
      errBox.textContent = err.message || 'Plan save failed';
    }
  });
}

function boardAddPlanStep() {
  var tbody = document.querySelector('#board-plan-steps tbody');
  if (!tbody) { return; }
  var tr = document.createElement('tr');
  ['id', 'role', 'runner', 'model', 'depends_on', 'job'].forEach(function (field) {
    var td = document.createElement('td');
    td.appendChild(boardPlanFieldInput(field, ''));
    tr.appendChild(td);
  });
  var delTd = document.createElement('td');
  var delBtn = boardEl('button', 'btn btn-small', 'Remove');
  delBtn.type = 'button';
  delBtn.setAttribute('data-board-remove-step', 'new');
  delTd.appendChild(delBtn);
  tr.appendChild(delTd);
  tbody.appendChild(tr);
}

function boardRemovePlanStep(index) {
  var tbody = document.querySelector('#board-plan-steps tbody');
  if (!tbody) { return; }
  var row = tbody.querySelector('tr[data-step-index="' + index + '"]');
  if (row) { row.remove(); }
}

function boardSendChat(id) {
  var ta = document.getElementById('board-chat-input');
  if (!ta || !ta.value.trim()) { return; }
  var noteChk = document.getElementById('board-chat-note-only');
  var noteOnly = !!(noteChk && noteChk.checked);
  if (boardLaunchAllowed && !noteOnly) {
    boardAskPlanner(id, false);
    return;
  }
  var text = ta.value.trim();
  boardFetchJson('POST', '/api/board/' + encodeURIComponent(id) + '/messages', { text: text })
    .then(function () {
      ta.value = '';
      boardOpenDrawer(id, true);
    })
    .catch(function () { /* ignore */ });
}

function boardOpenDrawer(id, skipPush) {
  var wrap = document.getElementById('board-drawer-wrap');
  var wasOpen = !!(wrap && !wrap.hidden && wrap.classList.contains('open'));
  if (!wasOpen) {
    boardLastFocus = document.activeElement;
    boardLastFocusItemId = id;
    boardNeedsFocus = true;
    boardAskRunnersFetched = false;
    boardAskRunners = null;
    boardFetchAskRunnersOnce();
  }
  if (boardPlanConflictId !== id) {
    boardPlanConflictId = null;
  }
  boardSelectedId = id;
  if (wrap) {
    wrap.hidden = false;
    wrap.classList.add('open');
  }
  document.body.classList.add('board-modal-open');
  var cached = !skipPush ? boardFindItem(id) : null;
  if (cached) {
    boardRenderDrawer(cached);
  } else if (!skipPush) {
    var drawer = document.getElementById('board-drawer');
    if (drawer) { drawer.textContent = ''; }
  }
  boardFetchJson('GET', '/api/board/' + encodeURIComponent(id)).then(function (item) {
    if (boardSelectedId !== id) { return; }
    boardSelectedItem = item;
    boardRenderDrawer(item);
  }).catch(function () {
    if (boardSelectedId === id) {
      boardCloseDrawer();
    }
  });
}

function boardFindItem(id) {
  for (var i = 0; i < boardItems.length; i++) {
    if (boardItems[i].id === id) { return boardItems[i]; }
  }
  return boardSelectedItem && boardSelectedItem.id === id ? boardSelectedItem : null;
}

function boardCheckItem(id) {
  return boardFetchJson('POST', '/api/board/' + encodeURIComponent(id) + '/check', {}, true)
    .then(function () {
      boardRefreshList();
    })
    .catch(function () { /* ignore */ });
}

function boardShowDecisionNotice(autoRun) {
  var text = 'Approved';
  if (autoRun && autoRun.started) {
    text = 'Approved — run started';
  } else if (autoRun && autoRun.reason) {
    text = 'Approved — auto-run skipped: ' + autoRun.reason;
  }
  var el = document.getElementById('board-notice');
  if (el) {
    el.textContent = text;
    el.hidden = false;
  }
  if (typeof window.showMsg === 'function') {
    window.showMsg(text, false);
  }
}

function boardDecide(id, verdict, extra) {
  extra = extra || {};
  var body = { verdict: verdict };
  if (extra.text) { body.text = extra.text; }
  if (extra.option !== undefined) { body.option = extra.option; }
  var src = boardFindItem(id);
  if (src && src.plan && src.plan.hash) {
    body.plan_hash = src.plan.hash;
  }
  var pending = boardFetchJson('POST', '/api/board/' + encodeURIComponent(id) + '/decision', body, true)
    .then(function (data) {
      if (boardPlanConflictId === id) {
        boardPlanConflictId = null;
      }
      if (verdict === 'approve') {
        boardShowDecisionNotice(data && data.auto_run);
      }
      boardRefreshList();
    });
  pending.catch(function (err) {
    if (err.status === 409) {
      /* FR-3814: reload the item in the modal and keep the notice until a
         new decision, closing the modal, or opening another item. */
      boardPlanConflictId = id;
      boardOpenDrawer(id, boardSelectedId === id);
      boardRefreshList();
    }
  });
  return pending;
}

function boardBindToolbar() {
  var closed = document.getElementById('board-show-closed');
  if (closed) {
    closed.addEventListener('change', function () {
      boardShowClosed = !!closed.checked;
      boardRenderList();
    });
  }
  var ws = document.getElementById('board-workspace-filter');
  if (ws) {
    ws.addEventListener('change', function () {
      boardWorkspaceFilter = ws.value || '';
      boardRenderList();
    });
  }
  var rulesToggle = document.getElementById('board-rules-toggle');
  var rulesPanel = document.getElementById('board-rules-panel');
  if (rulesToggle && rulesPanel) {
    rulesToggle.addEventListener('click', function () {
      boardRulesOpen = !boardRulesOpen;
      rulesPanel.hidden = !boardRulesOpen;
      if (boardRulesOpen) {
        if (typeof rulesPanel.scrollIntoView === 'function') {
          rulesPanel.scrollIntoView({ block: 'nearest' });
        }
        boardLoadRules(rulesPanel);
      }
    });
  }
  var rulesArea = document.getElementById('board-rules-json');
  if (rulesArea) {
    rulesArea.addEventListener('input', function () {
      boardSetRulesError(rulesPanel, '');
    });
  }
  var saveRules = document.getElementById('board-rules-save');
  if (saveRules) {
    saveRules.addEventListener('click', function () {
      boardSaveRules(rulesPanel);
    });
  }
  var newTask = document.getElementById('board-new-task');
  var newForm = document.getElementById('board-new-task-form');
  if (newTask && newForm) {
    newTask.addEventListener('click', function () {
      boardToggleNewTask(newForm.hidden);
    });
    newForm.addEventListener('submit', boardSubmitNewTask);
    var cancel = document.getElementById('board-new-cancel');
    if (cancel) {
      cancel.addEventListener('click', function () { boardToggleNewTask(false); });
    }
  }
}

function boardSetRulesError(panel, message) {
  if (!panel) { return; }
  var area = panel.querySelector('#board-rules-json');
  var errEl = panel.querySelector('#board-rules-error');
  var text = message ? String(message) : '';
  if (area) {
    if (text) {
      area.classList.add('board-rules-error');
    } else {
      area.classList.remove('board-rules-error');
    }
  }
  if (errEl) {
    errEl.textContent = text;
    errEl.hidden = !text;
  }
}

function boardLoadRules(panel) {
  boardSetRulesError(panel, '');
  boardFetchJson('GET', '/api/board/rules').then(function (rules) {
    var area = panel.querySelector('#board-rules-json');
    if (area) {
      area.value = JSON.stringify(rules, null, 2);
    }
  }).catch(function () { /* ignore */ });
}

function boardSaveRules(panel) {
  var area = panel.querySelector('#board-rules-json');
  if (!area) { return; }
  try {
    var body = JSON.parse(area.value);
    boardFetchJson('PUT', '/api/board/rules', body, true).then(function () {
      boardSetRulesError(panel, '');
    }).catch(function (err) {
      boardSetRulesError(panel, (err && err.message) ? err.message : 'Failed to save rules');
    });
  } catch (err) {
    boardSetRulesError(panel, (err && err.message) ? err.message : 'Invalid JSON');
  }
}

function boardEnsureAnswerSendForm(card, id) {
  if (!card) { return; }
  var form = card.querySelector('.board-answer-send-form');
  if (!form) {
    form = boardEl('div', 'board-answer-send-form');
    var ta = document.createElement('textarea');
    ta.className = 'board-answer-note-input';
    ta.rows = 2;
    ta.setAttribute('aria-label', 'Optional note with answer');
    ta.setAttribute('data-item-id', id);
    ta.placeholder = 'Optional note';
    form.appendChild(ta);
    var send = boardEl('button', 'btn btn-small btn-primary', 'Send answer');
    send.type = 'button';
    send.setAttribute('data-board-action', 'submit_answer');
    send.setAttribute('data-item-id', id);
    form.appendChild(send);
    card.appendChild(form);
  }
  form.hidden = false;
}

function boardClearAnswerSendForm(card) {
  if (!card) { return; }
  var form = card.querySelector('.board-answer-send-form');
  if (form) {
    form.hidden = true;
    var ta = form.querySelector('.board-answer-note-input');
    if (ta) { ta.value = ''; }
  }
}

function boardEnsureRequestChangesForm(card, id) {
  if (!card || card.querySelector('.board-request-changes-form')) { return; }
  var form = boardEl('div', 'board-request-changes-form');
  var ta = document.createElement('textarea');
  ta.className = 'board-request-changes-input';
  ta.rows = 3;
  ta.setAttribute('aria-label', 'Direction for changes');
  ta.setAttribute('data-item-id', id);
  form.appendChild(ta);
  var row = boardEl('div', 'board-decision-actions');
  var send = boardEl('button', 'btn btn-small btn-primary', 'Send');
  send.type = 'button';
  send.setAttribute('data-board-action', 'submit_changes');
  send.setAttribute('data-item-id', id);
  row.appendChild(send);
  var cancel = boardEl('button', 'btn btn-small', 'Cancel');
  cancel.type = 'button';
  cancel.setAttribute('data-board-action', 'cancel_changes');
  cancel.setAttribute('data-item-id', id);
  row.appendChild(cancel);
  form.appendChild(row);
  card.appendChild(form);
  ta.focus();
}

function boardOnActionClick(e) {
  var btn = e.target && e.target.closest ? e.target.closest('[data-board-action]') : null;
  if (!btn) { return false; }
  var action = btn.getAttribute('data-board-action');
  var id = btn.getAttribute('data-item-id');
  if (!action || !id) { return false; }
  e.stopPropagation();
  var card = btn.closest('.board-decision-card');
  if (action === 'open_spec_review') {
    boardOpenDrawer(id);
    return true;
  }
  if (action === 'request_changes') {
    boardEnsureRequestChangesForm(card, id);
    return true;
  }
  if (action === 'cancel_changes') {
    var form = card && card.querySelector('.board-request-changes-form');
    if (form) { form.remove(); }
    return true;
  }
  if (action === 'submit_changes') {
    var area = card && card.querySelector('.board-request-changes-input');
    if (area && area.value.trim()) {
      boardDecide(id, 'request_changes', { text: area.value.trim() });
    }
    return true;
  }
  if (action === 'select_option') {
    var optBtns = card ? card.querySelectorAll('[data-board-action="select_option"]') : [];
    for (var si = 0; si < optBtns.length; si++) {
      var selected = optBtns[si] === btn;
      optBtns[si].setAttribute('aria-pressed', selected ? 'true' : 'false');
      optBtns[si].classList.toggle('board-option-selected', selected);
    }
    boardEnsureAnswerSendForm(card, id);
    return true;
  }
  if (action === 'submit_answer') {
    var picked = card && card.querySelector('[data-board-action="select_option"][aria-pressed="true"]');
    if (!picked) { return true; }
    var answerOpt = parseInt(picked.getAttribute('data-option'), 10);
    var noteArea = card && card.querySelector('.board-answer-note-input');
    var answerText = noteArea && noteArea.value.trim()
      ? noteArea.value.trim()
      : picked.textContent;
    boardDecide(id, 'answer', { option: answerOpt, text: answerText });
    boardClearAnswerSendForm(card);
    return true;
  }
  if (action === 'approve') {
    boardDecide(id, 'approve');
    return true;
  }
  if (action === 'reject') {
    if (!window.confirm('Reject this item?')) { return true; }
    boardDecide(id, 'reject');
    return true;
  }
  if (action === 'check') {
    boardCheckItem(id);
    return true;
  }
  return false;
}

function boardOnBodyClick(e) {
  if (boardOnActionClick(e)) { return; }
  var target = e.target;
  if (!target || !target.closest) { return; }
  if (target.closest('select, input, textarea, button, a')) { return; }
  var card = target.closest('.board-card, .board-decision-card');
  if (!card) { return; }
  var id = card.getAttribute('data-item-id');
  if (id) {
    boardOpenDrawer(id);
  }
}

function boardInit() {
  boardBindToolbar();
  var body = document.getElementById('board-body');
  if (body) {
    body.addEventListener('click', boardOnBodyClick);
  }
  var drawer = document.getElementById('board-drawer');
  if (drawer) {
    drawer.addEventListener('click', function (e) {
      e._boardInsideDrawer = true;
      var t = e.target;
      var inMenu = t && t.closest && t.closest('#board-drawer-menu');
      var onMore = t && t.closest && t.closest('#board-drawer-more');
      if (!inMenu && !onMore) { boardCloseDrawerMenu(); }
      var btn = t && t.closest ? t.closest('[data-board-remove-step]') : null;
      if (btn) {
        boardRemovePlanStep(btn.getAttribute('data-board-remove-step'));
      }
    });
  }
  var backdrop = document.getElementById('board-drawer-backdrop');
  if (backdrop) {
    backdrop.addEventListener('click', boardCloseDrawer);
  }
  document.addEventListener('click', function (e) {
    if (e._boardInsideDrawer) { return; }
    var mdBackdrop = document.getElementById('md-viewer-backdrop');
    if (mdBackdrop && !mdBackdrop.hidden) { return; }
    var wrap = document.getElementById('board-drawer-wrap');
    if (!wrap || wrap.hidden || !wrap.classList.contains('open')) { return; }
    var target = e.target;
    if (target && target.closest && target.closest('.board-card, .board-decision-card, #board-drawer')) {
      return;
    }
    boardCloseDrawer();
  });
  document.addEventListener('keydown', function (e) {
    if (e.key !== 'Escape') { return; }
    var mdBackdrop = document.getElementById('md-viewer-backdrop');
    if (mdBackdrop && !mdBackdrop.hidden) { return; }
    var requestBox = document.getElementById('board-request-box');
    if (requestBox && requestBox.contains(document.activeElement)) {
      e.preventDefault();
      e.stopPropagation();
      boardDismissRequestBox();
      return;
    }
    if (boardDrawerMenuOpen()) {
      e.preventDefault();
      e.stopPropagation();
      boardCloseDrawerMenu();
      return;
    }
    if (requestBox) {
      e.preventDefault();
      e.stopPropagation();
      boardDismissRequestBox();
      return;
    }
    var wrap = document.getElementById('board-drawer-wrap');
    if (wrap && !wrap.hidden && wrap.classList.contains('open')) {
      e.preventDefault();
      e.stopPropagation();
      boardCloseDrawer();
    }
  });
  document.addEventListener('dmuxai:center-view', function () {
    boardSyncViewState();
  });
  window.setTimeout(boardSyncViewState, 0);
  boardStartSpecPoll();
}

if (document.readyState === 'loading') {
  document.addEventListener('DOMContentLoaded', boardInit);
} else {
  boardInit();
}