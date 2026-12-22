'use strict';

const gateUx = require('./gateUx');

// NFR-5011: the extension host talks to the dashboard. The webview does not.

function requestHeaders(discovery) {
  const headers = {
    'X-Dmuxai-Client': '1',
    Accept: 'application/json',
  };
  if (discovery && discovery.token) {
    headers.Authorization = 'Bearer ' + discovery.token;
  }
  return headers;
}

function humanRequestHeaders(discovery) {
  const headers = requestHeaders(discovery);
  headers['X-Dmuxai-Human'] = '1';
  headers['Sec-Fetch-Site'] = 'same-origin';
  headers['Sec-Fetch-Mode'] = 'cors';
  return headers;
}

function dashboardBaseUrl(discovery, platform) {
  if (!discovery) {
    return null;
  }
  if (platform === 'win32' && discovery.windows_url) {
    return String(discovery.windows_url).replace(/\/$/, '');
  }
  if (discovery.base_url) {
    return String(discovery.base_url).replace(/\/$/, '');
  }
  return null;
}

function missingToken(discovery) {
  return Boolean(discovery && discovery.token_required && !discovery.token);
}

async function readJson(response) {
  const text = await response.text();
  let data = null;
  try {
    data = text ? JSON.parse(text) : null;
  } catch (error) {
    data = null;
  }
  if (!response.ok) {
    const message = data && data.error ? data.error : 'HTTP ' + response.status;
    const err = new Error(message);
    err.status = response.status;
    err.data = data;
    throw err;
  }
  return data;
}

function createSessionClient(options) {
  const fetchImpl = options.fetchImpl || fetch;
  const discovery = options.discovery;
  const platform = options.platform || 'linux';
  const baseUrl = dashboardBaseUrl(discovery, platform);

  async function request(method, pathname, body, human) {
    if (!baseUrl) {
      throw new Error('Dashboard URL is missing.');
    }
    if (missingToken(discovery)) {
      throw new Error('Dashboard token is required.');
    }
    const headers = human ? humanRequestHeaders(discovery) : requestHeaders(discovery);
    if (human && baseUrl) {
      try {
        headers.Origin = new URL(baseUrl).origin;
      } catch (error) {
        headers.Origin = baseUrl;
      }
    }
    const init = { method, headers, cache: 'no-store' };
    if (body !== undefined) {
      headers['Content-Type'] = 'application/json';
      init.body = JSON.stringify(body);
    }
    const response = await fetchImpl(baseUrl + pathname, init);
    return readJson(response);
  }

  return {
    baseUrl,
    ping() {
      return request('GET', '/api/ping');
    },
    state() {
      return request('GET', '/api/state');
    },
    runnersStatus(refresh) {
      const query = refresh ? '?refresh=1' : '';
      return request('GET', '/api/runners/status' + query);
    },
    setRunnerEnabled(runner, enabled) {
      return request(
        'POST',
        '/api/runners/enabled',
        { runner: String(runner || ''), enabled: !!enabled },
        true
      );
    },
    changes() {
      return request('GET', '/api/docs/changes');
    },
    prompt(text, agent, attachments) {
      const trimmed = String(text || '');
      const names = Array.isArray(attachments) ? attachments.filter(Boolean) : [];
      if (!trimmed.trim() && !names.length) {
        return Promise.resolve({ skipped: true });
      }
      const body = { text: trimmed };
      if (agent) {
        body.agent = agent;
      }
      if (names.length) {
        body.attachments = names;
      }
      return request('POST', '/api/prompt', body, true);
    },
    command(body) {
      return request('POST', '/api/command', body);
    },
    selectAgent(agent) {
      return request('POST', '/api/command', { command: 'select_agent', agent });
    },
    selectModel(agent, model) {
      return request('POST', '/api/command', { command: 'select_model', agent, model });
    },
    setWorkflowEnabled(conversationId, enabled) {
      const body = { command: 'set_workflow_enabled', enabled: !!enabled };
      if (conversationId) {
        body.conversation_id = conversationId;
      }
      return request('POST', '/api/command', body);
    },
    loadModels(agent) {
      if (!agent) {
        return Promise.resolve({ skipped: true });
      }
      return request('POST', '/api/command', { command: 'load_models', agent });
    },
    cancel() {
      return request('POST', '/api/command', { command: 'cancel' });
    },
    newConversation() {
      return request('POST', '/api/command', { command: 'new_conversation' });
    },
    loadConversation(id) {
      return request('POST', '/api/command', { command: 'load_conversation', id });
    },
    prepareOpenConversation(workspace, id) {
      return request('POST', '/api/command', {
        command: 'prepare_open_conversation',
        workspace,
        id,
      });
    },
    listWorkspaces() {
      return request('GET', '/api/workspaces');
    },
    stateFor(wsId) {
      if (!wsId) {
        return request('GET', '/api/state');
      }
      return request('GET', '/api/state?ws=' + encodeURIComponent(wsId));
    },
    commandFor(wsId, body) {
      if (!wsId) {
        return request('POST', '/api/command', body);
      }
      return request('POST', '/api/command?ws=' + encodeURIComponent(wsId), body);
    },
    switchWorkspace(workspacePath) {
      return request('POST', '/api/workspace/switch', { path: workspacePath });
    },
    listSpecReviews(graphId) {
      const query = graphId ? '?graph_id=' + encodeURIComponent(graphId) : '';
      return request('GET', '/api/spec-reviews' + query);
    },
    decideSpecReview(reviewId, verdict, text, specDigest) {
      if (!reviewId) {
        return Promise.reject(new Error('Spec review id is missing.'));
      }
      if (verdict === 'request_changes' && !String(text || '').trim()) {
        return Promise.reject(new Error('Edit needs feedback.'));
      }
      const body = { verdict: verdict };
      if (text && String(text).trim()) {
        body.text = String(text);
      }
      if (specDigest) {
        body.spec_digest = specDigest;
      }
      return request('POST', '/api/spec-reviews/' + encodeURIComponent(reviewId), body, true);
    },
    listInterviews() {
      return request('GET', '/api/interviews');
    },
    interviewAction(interviewId, action, body) {
      if (!interviewId) {
        return Promise.reject(new Error('Interview id is missing.'));
      }
      if (action === 'answer' && !(body && body.accept_recommended) && !String((body && body.text) || '').trim()) {
        return Promise.reject(new Error('Interview answer is empty.'));
      }
      return request(
        'POST',
        '/api/interviews/' + encodeURIComponent(interviewId) + '/' + action,
        body || {},
        true
      );
    },
    planDecision(planId, revision, decision, feedback) {
      if (!planId) {
        return Promise.reject(new Error('Plan id is missing.'));
      }
      if (decision === 'edit' && !String(feedback || '').trim()) {
        return Promise.reject(new Error('Edit needs feedback.'));
      }
      const body = {
        command: 'plan_decision',
        plan_id: planId,
        revision,
        decision,
      };
      if (feedback && String(feedback).trim()) {
        body.feedback = String(feedback);
      }
      return request('POST', '/api/command', body);
    },
    listTodos() {
      return request('GET', '/api/todos');
    },
    listBoard(workspace) {
      const query = workspace ? '?workspace=' + encodeURIComponent(workspace) : '';
      return request('GET', '/api/board' + query);
    },
    listBoardPending(workspace) {
      const query = workspace ? '?workspace=' + encodeURIComponent(workspace) : '';
      return request('GET', '/api/board/pending' + query);
    },
    boardSession(id) {
      if (!id) {
        return Promise.reject(new Error('Board item id is missing.'));
      }
      return request('GET', '/api/board/' + encodeURIComponent(id) + '/session');
    },
    runTodo(id, body) {
      if (!id) {
        return Promise.reject(new Error('To-do id is missing.'));
      }
      const payload = body && typeof body === 'object' ? body : { mode: 'graph' };
      return request('POST', '/api/todos/' + encodeURIComponent(id) + '/run', payload, true);
    },
    runBoard(id, body) {
      if (!id) {
        return Promise.reject(new Error('Board item id is missing.'));
      }
      const payload = body && typeof body === 'object' ? body : {};
      return request('POST', '/api/board/' + encodeURIComponent(id) + '/run', payload, true);
    },
  };
}

function transcriptLines(snapshot) {
  const session = snapshot && snapshot.session;
  const messages = (session && session.transcript) || [];
  return messages.map(function (message) {
    return {
      id: message.id,
      role: message.role,
      agent: message.agent || '',
      content: message.content || '',
    };
  });
}

function planBannerText(snapshot) {
  return gateUx.humanPlanText(snapshot);
}

function specReviewGate(snapshot, record) {
  const graph = snapshot && snapshot.graph;
  if (!graph || graph.phase !== 'awaiting_spec_review') {
    return null;
  }
  const paths = (record && Array.isArray(record.spec_paths) ? record.spec_paths : []).filter(Boolean);
  return {
    reviewId: (record && record.review_id) || graph.id,
    specDigest: (record && record.spec_digest) || '',
    round: (record && record.round) || 1,
    paths: paths,
    text: paths.join('\n'),
    pending: !record || record.status === 'pending',
  };
}

function interviewQuestionSummary(record) {
  const questions = (record && Array.isArray(record.questions) ? record.questions : []);
  if (!questions.length) {
    return (record && (record.summary || record.error || record.hint)) || 'Grill interview is waiting.';
  }
  return questions.map(function (question) {
    const n = question && question.n != null ? 'Q' + question.n + ' ' : '';
    const title = (question && (question.title || question.body)) || '';
    const recommended = question && question.recommended ? ' (recommended: ' + question.recommended + ')' : '';
    return n + title + recommended;
  }).join('\n');
}

function interviewGate(snapshot, record) {
  const graph = snapshot && snapshot.graph;
  if (!graph || (graph.phase !== 'awaiting_interview' && graph.phase !== 'interviewing')) {
    return null;
  }
  const next = record && record.next;
  const canConfirm = next === 'confirm' || Boolean(record && record.confirmation_due);
  return {
    interviewId: (record && record.interview_id) || '',
    round: (record && record.round) || 1,
    next: next || '',
    text: canConfirm ? gateUx.confirmBody(record) : interviewQuestionSummary(record),
    canAnswer: !canConfirm && (!record || next === 'answers' || next === '' || record.status === 'awaiting_interview'),
    canConfirm: canConfirm,
  };
}

function planGate(snapshot) {
  const graph = snapshot && snapshot.graph;
  if (!graph || graph.phase !== 'awaiting_approval' || !graph.approval) {
    return null;
  }
  return {
    planId: graph.id,
    revision: graph.approval.rev,
    text: planBannerText(snapshot),
  };
}

function createModelLoadTracker(options) {
  const maxFailures = (options && options.maxFailures) || 1;
  const requested = new Set();
  const inFlight = new Set();
  const failures = new Map();

  function failureCount(agentId) {
    return failures.get(agentId) || 0;
  }

  return {
    shouldRequest(agent) {
      if (!agent || !agent.id) {
        return false;
      }
      if (agent.models_loading) {
        return false;
      }
      if (Array.isArray(agent.models) && agent.models.length > 0) {
        return false;
      }
      if (inFlight.has(agent.id)) {
        return false;
      }
      if (requested.has(agent.id)) {
        return false;
      }
      if (failureCount(agent.id) > maxFailures) {
        return false;
      }
      return true;
    },
    markRequested(agentId) {
      if (!agentId) {
        return;
      }
      inFlight.add(agentId);
      requested.add(agentId);
    },
    markLoaded(agentId) {
      if (!agentId) {
        return;
      }
      inFlight.delete(agentId);
      requested.add(agentId);
      failures.delete(agentId);
    },
    markFailed(agentId) {
      if (!agentId) {
        return;
      }
      inFlight.delete(agentId);
      requested.delete(agentId);
      failures.set(agentId, failureCount(agentId) + 1);
      if (failureCount(agentId) > maxFailures) {
        requested.add(agentId);
      }
    },
    reset() {
      requested.clear();
      inFlight.clear();
      failures.clear();
    },
    state() {
      return {
        requested: Array.from(requested),
        inFlight: Array.from(inFlight),
        failures: Object.fromEntries(failures.entries()),
      };
    },
  };
}

module.exports = {
  requestHeaders,
  humanRequestHeaders,
  dashboardBaseUrl,
  missingToken,
  createSessionClient,
  transcriptLines,
  planBannerText,
  planGate,
  specReviewGate,
  interviewGate,
  interviewQuestionSummary,
  createModelLoadTracker,
};
