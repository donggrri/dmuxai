'use strict';

// UX-5240..NFR-5249: Cursor sidebar Runners panel. Host fetches the API;
// this helper sanitizes rows and renders with DOM APIs only.

(function (root, factory) {
  const api = factory();
  if (typeof module === 'object' && module.exports) {
    module.exports = api;
  }
  if (root) {
    root.DmuxRunnersPanel = api;
  }
})(typeof globalThis !== 'undefined' ? globalThis : this, function () {
  const TOKEN_LIKE = [
    /bearer\s+[a-z0-9._\-]+/gi,
    /\bsk-[a-z0-9_\-]{8,}/gi,
    /\b(?:api[_-]?key|token|secret|password)\s*[:=]\s*\S+/gi,
    /\b[a-f0-9]{32,}\b/gi,
  ];

  function redactSecrets(value) {
    let text = String(value == null ? '' : value);
    TOKEN_LIKE.forEach(function (pattern) {
      text = text.replace(pattern, '[redacted]');
    });
    if (text.length > 200) {
      text = text.slice(0, 200);
    }
    return text;
  }

  function optionalText(value) {
    const text = redactSecrets(value).trim();
    return text ? text : '';
  }

  function sanitizeRunnerRow(row) {
    const source = row && typeof row === 'object' ? row : {};
    const id = String(source.id || '').trim();
    const auth = String(source.auth || 'unknown');
    const allowedAuth = { ok: true, not_logged_in: true, unknown: true, error: true };
    return {
      id: id,
      label: String(source.label || id || '').trim() || id,
      enabled: source.enabled !== false,
      installed: source.installed === true ? true : source.installed === false ? false : null,
      version: optionalText(source.version),
      auth: allowedAuth[auth] ? auth : 'unknown',
      hint: optionalText(source.hint),
      error: optionalText(source.error),
      sandbox_warning: optionalText(source.sandbox_warning),
    };
  }

  function sanitizeRunnersPayload(payload) {
    const rows = payload && Array.isArray(payload.runners) ? payload.runners : [];
    return rows.map(sanitizeRunnerRow).filter(function (row) {
      return Boolean(row.id);
    });
  }

  function sanitizeErrorMessage(error) {
    const text = redactSecrets(error && error.message ? error.message : error);
    return text || 'Runner request failed.';
  }

  function installedLabel(installed) {
    if (installed === true) {
      return '설치됨';
    }
    if (installed === false) {
      return '설치 안 됨';
    }
    return '설치 여부 알 수 없음';
  }

  function authLabel(auth) {
    if (auth === 'ok') {
      return '로그인됨';
    }
    if (auth === 'not_logged_in') {
      return '로그인 필요';
    }
    if (auth === 'error') {
      return '오류';
    }
    return '알 수 없음';
  }

  function canonicalRunnerId(value) {
    const id = String(value || '').trim().toLowerCase();
    if (id === 'cursor' || id === 'agent') {
      return 'cursor-agent';
    }
    return id;
  }

  function overlayAgents(agents, runners) {
    const disabled = Object.create(null);
    (runners || []).forEach(function (row) {
      if (row && row.enabled === false && row.id) {
        disabled[canonicalRunnerId(row.id)] = true;
      }
    });
    return (agents || []).map(function (agent) {
      const copy = Object.assign({}, agent);
      if (disabled[canonicalRunnerId(agent && agent.id)]) {
        copy.allowed = false;
      }
      return copy;
    });
  }

  function disabledSelectedNotice(selectedAgent, runnerId, enabled, agents) {
    if (enabled !== false) {
      return '';
    }
    if (canonicalRunnerId(selectedAgent) !== canonicalRunnerId(runnerId)) {
      return '';
    }
    const match = (agents || []).find(function (agent) {
      return canonicalRunnerId(agent && agent.id) === canonicalRunnerId(runnerId);
    });
    const name = (match && (match.label || match.id)) || runnerId;
    return '선택한 러너 ' + name + '이(가) 비활성화되었습니다. 다른 Agent를 선택하세요.';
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
      if (element.setAttribute) {
        element.setAttribute('hidden', '');
      }
    } else if (element.removeAttribute) {
      element.removeAttribute('hidden');
    }
  }

  function createRunnersPanel(document, elements) {
    const ui = elements || {};
    let open = false;
    let handlers = {};

    function renderRow(row, pendingId) {
      const card = document.createElement('div');
      card.className = 'runner-row';
      if (card.setAttribute) {
        card.setAttribute('data-runner', row.id || '');
      }

      const head = document.createElement('div');
      head.className = 'runner-row-head';
      const name = document.createElement('div');
      name.className = 'runner-name';
      name.textContent = row.label || row.id || '';
      head.appendChild(name);
      card.appendChild(head);

      const meta = document.createElement('div');
      meta.className = 'runner-meta';
      const installed = document.createElement('span');
      installed.className = 'runner-installed';
      installed.textContent = installedLabel(row.installed);
      meta.appendChild(installed);
      const auth = document.createElement('span');
      auth.className = 'runner-auth';
      auth.textContent = authLabel(row.auth);
      meta.appendChild(auth);
      if (row.version) {
        const version = document.createElement('span');
        version.className = 'runner-version';
        version.textContent = row.version;
        meta.appendChild(version);
      }
      card.appendChild(meta);

      if (row.hint) {
        const hint = document.createElement('p');
        hint.className = 'runner-hint';
        hint.textContent = row.hint;
        card.appendChild(hint);
      }
      if (row.error) {
        const error = document.createElement('p');
        error.className = 'runner-error';
        error.textContent = row.error;
        card.appendChild(error);
      }
      if (row.sandbox_warning) {
        const warning = document.createElement('p');
        warning.className = 'runner-warning';
        warning.textContent = row.sandbox_warning;
        card.appendChild(warning);
      }

      const switchRow = document.createElement('label');
      switchRow.className = 'runner-switch';
      const input = document.createElement('input');
      input.type = 'checkbox';
      if (input.setAttribute) {
        input.setAttribute('role', 'switch');
        input.setAttribute('aria-label', 'Enable ' + (row.label || row.id || 'runner'));
      }
      input.checked = row.enabled !== false;
      input.disabled = Boolean(pendingId);
      input.addEventListener('change', function () {
        if (typeof handlers.onToggle === 'function') {
          handlers.onToggle(row.id, !!input.checked);
        }
      });
      switchRow.appendChild(input);
      const switchLabel = document.createElement('span');
      switchLabel.className = 'runner-switch-label';
      switchLabel.textContent = row.enabled !== false ? '활성' : '비활성';
      switchRow.appendChild(switchLabel);
      card.appendChild(switchRow);
      return card;
    }

    function render(model) {
      const state = model || {};
      setHidden(ui.panel, !open);
      setHidden(ui.loading, !state.loading);
      if (ui.loading) {
        ui.loading.textContent = state.loading ? '확인 중…' : '';
      }
      if (ui.error) {
        ui.error.textContent = state.error || '';
        setHidden(ui.error, !state.error);
      }
      if (ui.refresh) {
        ui.refresh.disabled = Boolean(state.loading);
      }
      clearElement(ui.list);
      (state.rows || []).forEach(function (row) {
        ui.list.appendChild(renderRow(sanitizeRunnerRow(row), state.pendingId || ''));
      });
    }

    function setOpen(next) {
      open = Boolean(next);
      setHidden(ui.panel, !open);
    }

    return {
      setHandlers: function (next) {
        handlers = next || {};
      },
      open: function () {
        setOpen(true);
      },
      close: function () {
        setOpen(false);
      },
      isOpen: function () {
        return open;
      },
      handleKey: function (event) {
        if (event && event.key === 'Escape' && open) {
          setOpen(false);
          if (typeof handlers.onClose === 'function') {
            handlers.onClose();
          }
          return true;
        }
        return false;
      },
      render: render,
    };
  }

  function createRunnersController(options) {
    const client = options.client;
    const state = {
      open: false,
      loading: false,
      error: '',
      rows: [],
      pendingId: '',
      notice: '',
    };

    function snapshot() {
      return {
        open: state.open,
        loading: state.loading,
        error: state.error,
        rows: state.rows.slice(),
        pendingId: state.pendingId,
        notice: state.notice,
      };
    }

    async function load(refresh) {
      state.loading = true;
      state.error = '';
      try {
        const payload = await client.runnersStatus(Boolean(refresh));
        state.rows = sanitizeRunnersPayload(payload);
      } catch (error) {
        state.error = sanitizeErrorMessage(error);
      }
      state.loading = false;
      return snapshot();
    }

    return {
      snapshot: snapshot,
      open: async function () {
        state.open = true;
        state.notice = '';
        return load(false);
      },
      close: function () {
        state.open = false;
        return snapshot();
      },
      refresh: function () {
        return load(true);
      },
      setEnabled: async function (runner, enabled) {
        const previous = state.rows.map(function (row) {
          return Object.assign({}, row);
        });
        state.pendingId = String(runner || '');
        state.error = '';
        state.rows = state.rows.map(function (row) {
          if (row.id === runner) {
            return Object.assign({}, row, { enabled: !!enabled });
          }
          return row;
        });
        try {
          const payload = await client.setRunnerEnabled(runner, enabled);
          const updated = sanitizeRunnerRow(payload && payload.runner);
          if (updated.id) {
            let found = false;
            state.rows = state.rows.map(function (row) {
              if (row.id === updated.id) {
                found = true;
                return updated;
              }
              return row;
            });
            if (!found) {
              state.rows.push(updated);
            }
          }
          const session = await client.state();
          state.pendingId = '';
          return {
            panel: snapshot(),
            session: session,
            runner: updated,
            previous: previous,
          };
        } catch (error) {
          state.rows = previous;
          state.pendingId = '';
          state.error = sanitizeErrorMessage(error);
          return {
            panel: snapshot(),
            session: null,
            runner: null,
            previous: previous,
            failed: true,
          };
        }
      },
    };
  }

  return {
    redactSecrets: redactSecrets,
    sanitizeRunnerRow: sanitizeRunnerRow,
    sanitizeRunnersPayload: sanitizeRunnersPayload,
    sanitizeErrorMessage: sanitizeErrorMessage,
    installedLabel: installedLabel,
    authLabel: authLabel,
    overlayAgents: overlayAgents,
    disabledSelectedNotice: disabledSelectedNotice,
    createRunnersPanel: createRunnersPanel,
    createRunnersController: createRunnersController,
  };
});
