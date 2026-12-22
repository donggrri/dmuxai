'use strict';

// UX-5300..UX-5302 / UX-5309: extension slash palette and workflow confirm.
// DOM APIs and textContent only.

(function (root, factory) {
  const api = factory();
  if (typeof module === 'object' && module.exports) {
    module.exports = api;
  }
  root.DmuxSlashPalette = api;
})(typeof self !== 'undefined' ? self : this, function () {
  function isSlashCommand(text) {
    const trimmed = String(text == null ? '' : text).trimStart();
    return trimmed.startsWith('/') && !trimmed.startsWith('//');
  }

  function paletteQuery(text) {
    const trimmed = String(text == null ? '' : text).trimStart();
    if (!trimmed.startsWith('/') || trimmed.startsWith('//')) {
      return null;
    }
    const rest = trimmed.slice(1);
    if (/\s/.test(rest)) {
      return null;
    }
    return rest.toLowerCase();
  }

  function matchingCommands(commands, query) {
    const list = Array.isArray(commands) ? commands : [];
    const q = String(query == null ? '' : query).toLowerCase();
    return list.filter(function (command) {
      const name = String((command && command.name) || '').toLowerCase();
      if (!name) {
        return false;
      }
      if (!q) {
        return true;
      }
      const bare = name.charAt(0) === '/' ? name.slice(1) : name;
      return name.indexOf('/' + q) === 0 || bare.indexOf(q) === 0 || name.indexOf(q) >= 0;
    });
  }

  function createSlashPalette(doc, options) {
    const input = options && options.input;
    const host = options && options.host;
    const onChoose = options && options.onChoose;
    let commands = [];
    let visible = [];
    let cursor = 0;
    let open = false;
    let dismissedFor = '';
    let lastQuery = null;

    const popup = doc.createElement('div');
    popup.className = 'slash-palette';
    popup.hidden = true;
    popup.setAttribute('role', 'listbox');
    popup.setAttribute('aria-label', 'Slash commands');
    if (host && typeof host.appendChild === 'function') {
      host.appendChild(popup);
    }

    function setHidden(node, hidden) {
      node.hidden = !!hidden;
    }

    function render() {
      popup.textContent = '';
      if (!visible.length) {
        const empty = doc.createElement('div');
        empty.className = 'slash-palette-empty';
        empty.textContent = 'No matching commands';
        popup.appendChild(empty);
        return;
      }
      visible.forEach(function (command, index) {
        const row = doc.createElement('button');
        row.type = 'button';
        row.className = 'slash-palette-item' + (index === cursor ? ' is-active' : '');
        row.setAttribute('role', 'option');
        row.setAttribute('aria-selected', index === cursor ? 'true' : 'false');
        const name = doc.createElement('span');
        name.className = 'slash-palette-name';
        name.textContent = String(command.name || '');
        const desc = doc.createElement('span');
        desc.className = 'slash-palette-desc';
        desc.textContent = String(command.description || '');
        row.appendChild(name);
        row.appendChild(desc);
        row.addEventListener('mousedown', function (event) {
          if (event && typeof event.preventDefault === 'function') {
            event.preventDefault();
          }
          choose(index);
        });
        popup.appendChild(row);
      });
    }

    function close() {
      open = false;
      cursor = 0;
      lastQuery = null;
      setHidden(popup, true);
      popup.textContent = '';
    }

    function refresh() {
      const value = input ? String(input.value || '') : '';
      const query = paletteQuery(value);
      if (query == null || dismissedFor === value) {
        close();
        return;
      }
      visible = matchingCommands(commands, query);
      if (lastQuery !== query || cursor >= visible.length) {
        cursor = 0;
      }
      lastQuery = query;
      open = true;
      setHidden(popup, false);
      render();
    }

    function choose(index) {
      const command = visible[index];
      if (!command) {
        return false;
      }
      const name = String(command.name || '');
      if (input) {
        input.value = name + ' ';
      }
      close();
      dismissedFor = '';
      if (typeof onChoose === 'function') {
        onChoose(name);
      }
      return true;
    }

    function move(delta) {
      if (!open || !visible.length) {
        return;
      }
      cursor = (cursor + delta + visible.length) % visible.length;
      render();
    }

    return {
      setCommands: function (next) {
        commands = Array.isArray(next) ? next.slice() : [];
        if (open) {
          refresh();
        }
      },
      refresh: refresh,
      close: close,
      isOpen: function () {
        return open;
      },
      handleKey: function (event) {
        if (!event) {
          return false;
        }
        if (event.key === 'Escape' && open) {
          dismissedFor = input ? String(input.value || '') : '';
          close();
          return true;
        }
        if (!open) {
          return false;
        }
        if (event.key === 'ArrowDown') {
          move(1);
          return true;
        }
        if (event.key === 'ArrowUp') {
          move(-1);
          return true;
        }
        if (event.key === 'Enter' || event.key === 'Tab') {
          if (!visible.length) {
            return false;
          }
          choose(cursor);
          return true;
        }
        return false;
      },
      element: popup,
    };
  }

  function renderWorkflowConfirm(doc, host, pending, onAnswer) {
    if (!host) {
      return;
    }
    host.textContent = '';
    host.hidden = !pending;
    if (!pending) {
      return;
    }
    const label = doc.createElement('span');
    label.className = 'workflow-confirm-label';
    label.textContent = 'Turn workflow on for this plan?';
    const yes = doc.createElement('button');
    yes.type = 'button';
    yes.className = 'workflow-confirm-yes';
    yes.textContent = 'Yes';
    yes.addEventListener('click', function () {
      if (typeof onAnswer === 'function') {
        onAnswer('yes');
      }
    });
    const no = doc.createElement('button');
    no.type = 'button';
    no.className = 'workflow-confirm-no';
    no.textContent = 'No';
    no.addEventListener('click', function () {
      if (typeof onAnswer === 'function') {
        onAnswer('no');
      }
    });
    host.appendChild(label);
    host.appendChild(yes);
    host.appendChild(no);
  }

  return {
    isSlashCommand: isSlashCommand,
    paletteQuery: paletteQuery,
    matchingCommands: matchingCommands,
    createSlashPalette: createSlashPalette,
    renderWorkflowConfirm: renderWorkflowConfirm,
  };
});
