'use strict';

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

  async function request(method, pathname, body) {
    if (!baseUrl) {
      throw new Error('Dashboard URL is missing.');
    }
    if (missingToken(discovery)) {
      throw new Error('Dashboard token is required.');
    }
    const headers = requestHeaders(discovery);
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
    prompt(text, agent) {
      const trimmed = String(text || '');
      if (!trimmed.trim()) {
        return Promise.resolve({ skipped: true });
      }
      const body = { text: trimmed };
      if (agent) {
        body.agent = agent;
      }
      return request('POST', '/api/prompt', body);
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
  const graph = snapshot && snapshot.graph;
  if (!graph) {
    return '';
  }
  const parts = [];
  if (graph.user_prompt) {
    parts.push(String(graph.user_prompt));
  }
  const approval = graph.approval;
  if (approval) {
    (approval.notes || []).forEach(function (note) {
      if (note) {
        parts.push(String(note));
      }
    });
    (approval.steps || []).forEach(function (step) {
      if (step && step.job) {
        parts.push(String(step.job));
      }
    });
  }
  return parts.join('\n');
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
  dashboardBaseUrl,
  missingToken,
  createSessionClient,
  transcriptLines,
  planBannerText,
  planGate,
  createModelLoadTracker,
};
