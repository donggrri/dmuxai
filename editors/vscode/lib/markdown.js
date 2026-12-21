'use strict';

// FR-5080 / UX-5081 / UX-5082 / NFR-5083: sanitized assistant Markdown for the
// Cursor/VS Code sidebar. No third-party runtime dependency.

(function (root, factory) {
  if (typeof module === 'object' && module.exports) {
    module.exports = factory();
  } else {
    root.DmuxMarkdown = factory();
  }
})(typeof self !== 'undefined' ? self : this, function () {
  const SAFE_SCHEMES = { 'http:': true, 'https:': true, 'mailto:': true };

  function escapeHtml(value) {
    return String(value == null ? '' : value)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }

  function decodeEntities(value) {
    return String(value || '')
      .replace(/&#x([0-9a-f]+);?/gi, function (_, hex) {
        const code = parseInt(hex, 16);
        return Number.isFinite(code) ? String.fromCharCode(code) : '';
      })
      .replace(/&#([0-9]+);?/g, function (_, dec) {
        const code = parseInt(dec, 10);
        return Number.isFinite(code) ? String.fromCharCode(code) : '';
      })
      .replace(/&colon;/gi, ':')
      .replace(/&tab;/gi, '\t')
      .replace(/&newline;/gi, '\n')
      .replace(/&amp;/gi, '&');
  }

  function normalizeUrl(raw) {
    return decodeEntities(String(raw || ''))
      .replace(/[\u0000-\u001F\u007F\s]+/g, '')
      .trim();
  }

  function safeHref(raw) {
    const normalized = normalizeUrl(raw);
    if (!normalized) {
      return null;
    }
    const lower = normalized.toLowerCase();
    const schemeMatch = /^([a-z][a-z0-9+.-]*):/i.exec(lower);
    if (!schemeMatch) {
      return null;
    }
    const scheme = schemeMatch[1] + ':';
    if (!SAFE_SCHEMES[scheme]) {
      return null;
    }
    if (scheme === 'mailto:') {
      return normalized;
    }
    if (!/^https?:\/\//i.test(normalized)) {
      return null;
    }
    return normalized;
  }

  function fileLinksApi(options) {
    if (options && options.fileLinks) {
      return options.fileLinks;
    }
    if (typeof module === 'object' && module.exports) {
      try {
        return require('./fileLinks');
      } catch (error) {
        return null;
      }
    }
    if (typeof window !== 'undefined' && window.DmuxFileLinks) {
      return window.DmuxFileLinks;
    }
    return null;
  }

  function splitFileLinks(text, options) {
    const source = String(text || '');
    const api = fileLinksApi(options);
    if (!api || typeof api.tokenizeFileLinks !== 'function' || !source) {
      return source ? [{ type: 'text', text: source }] : [];
    }
    const segments = api.tokenizeFileLinks(source);
    return segments.length ? segments : [{ type: 'text', text: source }];
  }

  function parseFileRef(raw, options) {
    const api = fileLinksApi(options);
    if (!api || typeof api.parseFileRef !== 'function') {
      return null;
    }
    return api.parseFileRef(raw);
  }

  function isFenceLine(line) {
    return /^ {0,3}```/.test(line);
  }

  function fenceInfo(line) {
    const match = /^ {0,3}```(.*)$/.exec(line);
    return match ? String(match[1] || '').trim() : '';
  }

  function isHrLine(line) {
    return /^ {0,3}(?:-{3,}|\*{3,}|_{3,})\s*$/.test(line);
  }

  function headingMatch(line) {
    return /^ {0,3}(#{1,6})\s+(.*?)(?:\s+#+\s*)?$/.exec(line);
  }

  function isQuoteLine(line) {
    return /^ {0,3}>/.test(line);
  }

  function quoteContent(line) {
    return line.replace(/^ {0,3}> ?/, '');
  }

  function leadingIndent(line) {
    const match = /^([ \t]*)/.exec(String(line || ''));
    return match ? match[1].replace(/\t/g, '    ').length : 0;
  }

  function unorderedMatch(line) {
    return /^([ \t]*)[-*+]\s+(.*)$/.exec(line);
  }

  function orderedMatch(line) {
    return /^([ \t]*)(\d{1,9})[.)]\s+(.*)$/.exec(line);
  }

  function listMarker(line) {
    const ordered = orderedMatch(line);
    if (ordered) {
      return {
        ordered: true,
        indent: leadingIndent(line),
        start: Number(ordered[2]),
        text: ordered[3],
      };
    }
    const unordered = unorderedMatch(line);
    if (unordered) {
      return {
        ordered: false,
        indent: leadingIndent(line),
        start: 1,
        text: unordered[2],
      };
    }
    return null;
  }

  function parseListAt(lines, index) {
    const first = listMarker(lines[index]);
    const items = [];
    let i = index;
    while (i < lines.length) {
      const marker = listMarker(lines[i]);
      if (marker && items.length && marker.indent > first.indent) {
        const nested = parseListAt(lines, i);
        items[items.length - 1].nested.push(nested.block);
        i = nested.next;
        continue;
      }
      if (!marker || marker.ordered !== first.ordered || marker.indent !== first.indent) {
        break;
      }
      const item = { text: marker.text, nested: [] };
      i += 1;
      while (
        i < lines.length &&
        lines[i].trim() &&
        !listMarker(lines[i]) &&
        !isFenceLine(lines[i]) &&
        !headingMatch(lines[i]) &&
        !isHrLine(lines[i])
      ) {
        item.text += '\n' + lines[i].replace(/^[ \t]{2,4}/, '');
        i += 1;
      }
      items.push(item);
    }
    return {
      block: {
        type: first.ordered ? 'ol' : 'ul',
        start: first.start,
        items: items,
      },
      next: i,
    };
  }

  function isTableSeparator(line) {
    return /^\s*\|?(\s*:?-+:?\s*\|)+\s*:?-+:?\s*\|?\s*$/.test(line);
  }

  function splitTableRow(line) {
    let text = String(line || '').trim();
    if (text.charAt(0) === '|') {
      text = text.slice(1);
    }
    if (text.charAt(text.length - 1) === '|') {
      text = text.slice(0, -1);
    }
    return text.split('|').map(function (cell) {
      return cell.trim();
    });
  }

  function looksLikeTable(lines, index) {
    if (index + 1 >= lines.length) {
      return false;
    }
    const header = lines[index];
    const separator = lines[index + 1];
    return header.indexOf('|') !== -1 && isTableSeparator(separator);
  }

  function parseBlocks(source) {
    const lines = String(source || '').replace(/\r\n/g, '\n').split('\n');
    const blocks = [];
    let i = 0;
    while (i < lines.length) {
      const line = lines[i];
      if (!line.trim()) {
        i += 1;
        continue;
      }
      if (isFenceLine(line)) {
        const lang = fenceInfo(line).split(/\s+/)[0] || '';
        const body = [];
        i += 1;
        while (i < lines.length && !isFenceLine(lines[i])) {
          body.push(lines[i]);
          i += 1;
        }
        if (i < lines.length && isFenceLine(lines[i])) {
          i += 1;
        }
        blocks.push({ type: 'code', lang: lang, text: body.join('\n') });
        continue;
      }
      const heading = headingMatch(line);
      if (heading) {
        blocks.push({ type: 'heading', level: heading[1].length, text: heading[2] });
        i += 1;
        continue;
      }
      if (isHrLine(line)) {
        blocks.push({ type: 'hr' });
        i += 1;
        continue;
      }
      if (looksLikeTable(lines, i)) {
        const headers = splitTableRow(lines[i]);
        i += 2;
        const rows = [];
        while (i < lines.length && lines[i].indexOf('|') !== -1 && lines[i].trim()) {
          rows.push(splitTableRow(lines[i]));
          i += 1;
        }
        blocks.push({ type: 'table', headers: headers, rows: rows });
        continue;
      }
      if (isQuoteLine(line)) {
        const quoted = [];
        while (i < lines.length && (isQuoteLine(lines[i]) || (quoted.length && lines[i].trim() && !headingMatch(lines[i]) && !isFenceLine(lines[i])))) {
          quoted.push(isQuoteLine(lines[i]) ? quoteContent(lines[i]) : lines[i]);
          i += 1;
        }
        blocks.push({ type: 'blockquote', blocks: parseBlocks(quoted.join('\n')) });
        continue;
      }
      if (listMarker(line)) {
        const parsed = parseListAt(lines, i);
        blocks.push(parsed.block);
        i = parsed.next;
        continue;
      }
      const para = [line];
      i += 1;
      while (
        i < lines.length &&
        lines[i].trim() &&
        !isFenceLine(lines[i]) &&
        !headingMatch(lines[i]) &&
        !isHrLine(lines[i]) &&
        !isQuoteLine(lines[i]) &&
        !unorderedMatch(lines[i]) &&
        !orderedMatch(lines[i]) &&
        !looksLikeTable(lines, i)
      ) {
        para.push(lines[i]);
        i += 1;
      }
      blocks.push({ type: 'paragraph', text: para.join('\n') });
    }
    return blocks;
  }

  function findClosing(source, start, marker) {
    let index = start;
    while (index < source.length) {
      const found = source.indexOf(marker, index);
      if (found === -1) {
        return -1;
      }
      if (found > 0 && source.charAt(found - 1) === '\\') {
        index = found + marker.length;
        continue;
      }
      return found;
    }
    return -1;
  }

  function parseInline(source, options, inLink) {
    const text = String(source || '');
    const nodes = [];
    let i = 0;
    let buffer = '';

    function flushText() {
      if (!buffer) {
        return;
      }
      if (inLink) {
        nodes.push({ type: 'text', text: buffer });
      } else {
        splitFileLinks(buffer, options).forEach(function (part) {
          if (part && part.type === 'link' && part.path) {
            nodes.push({
              type: 'file',
              path: part.path,
              raw: part.raw || part.path,
              line: part.line,
              column: part.column,
            });
          } else {
            nodes.push({ type: 'text', text: (part && part.text) || '' });
          }
        });
      }
      buffer = '';
    }

    while (i < text.length) {
      const ch = text.charAt(i);
      if (ch === '\\' && i + 1 < text.length) {
        buffer += text.charAt(i + 1);
        i += 2;
        continue;
      }
      if (ch === '`') {
        const close = findClosing(text, i + 1, '`');
        if (close !== -1) {
          flushText();
          const code = text.slice(i + 1, close);
          const parsed = inLink ? null : parseFileRef(code, options);
          if (parsed) {
            nodes.push({
              type: 'file',
              path: parsed.path,
              raw: code,
              line: parsed.line,
              column: parsed.column,
              code: true,
            });
          } else {
            nodes.push({ type: 'code', text: code });
          }
          i = close + 1;
          continue;
        }
      }
      if (ch === '!' && text.charAt(i + 1) === '[') {
        const link = parseLinkAt(text, i + 1);
        if (link) {
          flushText();
          nodes.push({
            type: 'link',
            href: safeHref(link.href),
            children: [{ type: 'text', text: link.label || link.href }],
          });
          i = link.end;
          continue;
        }
      }
      if (ch === '[') {
        const link = parseLinkAt(text, i);
        if (link) {
          flushText();
          nodes.push({
            type: 'link',
            href: safeHref(link.href),
            children: parseInline(link.label, options, true),
          });
          i = link.end;
          continue;
        }
      }
      if ((ch === '*' || ch === '_') && text.charAt(i + 1) === ch) {
        const marker = ch + ch;
        const close = findClosing(text, i + 2, marker);
        if (close !== -1 && close > i + 2) {
          flushText();
          nodes.push({ type: 'strong', children: parseInline(text.slice(i + 2, close), options, inLink) });
          i = close + 2;
          continue;
        }
      }
      if (ch === '~' && text.charAt(i + 1) === '~') {
        const close = findClosing(text, i + 2, '~~');
        if (close !== -1 && close > i + 2) {
          flushText();
          nodes.push({ type: 'del', children: parseInline(text.slice(i + 2, close), options, inLink) });
          i = close + 2;
          continue;
        }
      }
      if ((ch === '*' || ch === '_') && text.charAt(i + 1) !== ch) {
        const prev = i > 0 ? text.charAt(i - 1) : '';
        const intraWord = ch === '_' && /[A-Za-z0-9]/.test(prev);
        const close = intraWord ? -1 : findClosing(text, i + 1, ch);
        const closePrev = close > 0 ? text.charAt(close - 1) : '';
        const closeNext = close !== -1 ? text.charAt(close + 1) : '';
        const closeIntraWord = ch === '_' && /[A-Za-z0-9]/.test(closeNext);
        if (close !== -1 && close > i + 1 && text.charAt(close + 1) !== ch && !closeIntraWord && closePrev !== ' ') {
          flushText();
          nodes.push({ type: 'em', children: parseInline(text.slice(i + 1, close), options, inLink) });
          i = close + 1;
          continue;
        }
      }
      buffer += ch;
      i += 1;
    }
    flushText();
    return nodes;
  }

  function findHrefEnd(text, start) {
    let depth = 0;
    for (let i = start; i < text.length; i += 1) {
      const ch = text.charAt(i);
      if (ch === '\\' && i + 1 < text.length) {
        i += 1;
        continue;
      }
      if (ch === '(') {
        depth += 1;
        continue;
      }
      if (ch === ')') {
        if (depth === 0) {
          return i;
        }
        depth -= 1;
      }
    }
    return -1;
  }

  function parseLinkAt(text, start) {
    if (text.charAt(start) !== '[') {
      return null;
    }
    const labelEnd = findClosing(text, start + 1, ']');
    if (labelEnd === -1 || text.charAt(labelEnd + 1) !== '(') {
      return null;
    }
    const hrefEnd = findHrefEnd(text, labelEnd + 2);
    if (hrefEnd === -1) {
      return null;
    }
    return {
      label: text.slice(start + 1, labelEnd),
      href: text.slice(labelEnd + 2, hrefEnd).trim(),
      end: hrefEnd + 1,
    };
  }

  function parseMarkdown(source, options) {
    return parseBlocks(source).map(function (block) {
      return annotateBlock(block, options);
    });
  }

  function annotateBlock(block, options) {
    if (block.type === 'heading' || block.type === 'paragraph') {
      return Object.assign({}, block, { children: parseInline(block.text, options, false) });
    }
    if (block.type === 'blockquote') {
      return {
        type: 'blockquote',
        blocks: (block.blocks || []).map(function (child) {
          return annotateBlock(child, options);
        }),
      };
    }
    if (block.type === 'ul' || block.type === 'ol') {
      return {
        type: block.type,
        start: block.start || 1,
        items: (block.items || []).map(function (item) {
          const text = item && typeof item === 'object' ? item.text : item;
          return {
            children: parseInline(text, options, false),
            nested: ((item && item.nested) || []).map(function (child) {
              return annotateBlock(child, options);
            }),
          };
        }),
      };
    }
    if (block.type === 'table') {
      return {
        type: 'table',
        headers: (block.headers || []).map(function (cell) {
          return parseInline(cell, options, false);
        }),
        rows: (block.rows || []).map(function (row) {
          return row.map(function (cell) {
            return parseInline(cell, options, false);
          });
        }),
      };
    }
    return block;
  }

  function renderInlineHtml(nodes) {
    return (nodes || []).map(function (node) {
      if (!node) {
        return '';
      }
      if (node.type === 'text') {
        return escapeHtml(node.text).replace(/\n/g, '<br>');
      }
      if (node.type === 'code') {
        return '<code class="md-inline-code">' + escapeHtml(node.text) + '</code>';
      }
      if (node.type === 'strong') {
        return '<strong>' + renderInlineHtml(node.children) + '</strong>';
      }
      if (node.type === 'em') {
        return '<em>' + renderInlineHtml(node.children) + '</em>';
      }
      if (node.type === 'del') {
        return '<del>' + renderInlineHtml(node.children) + '</del>';
      }
      if (node.type === 'file') {
        const attrs = [
          'type="button"',
          'class="file-link' + (node.code ? ' md-inline-code' : '') + '"',
          'data-path="' + escapeHtml(node.path) + '"',
        ];
        if (node.line) {
          attrs.push('data-line="' + escapeHtml(String(node.line)) + '"');
        }
        if (node.column) {
          attrs.push('data-column="' + escapeHtml(String(node.column)) + '"');
        }
        return '<button ' + attrs.join(' ') + '>' + escapeHtml(node.raw || node.path) + '</button>';
      }
      if (node.type === 'link') {
        const label = renderInlineHtml(node.children);
        if (!node.href) {
          return '<span class="md-link-blocked">' + label + '</span>';
        }
        return '<a class="md-link" href="' + escapeHtml(node.href) + '" rel="noopener noreferrer">' + label + '</a>';
      }
      return '';
    }).join('');
  }

  function renderBlockHtml(block) {
    if (!block) {
      return '';
    }
    if (block.type === 'heading') {
      const level = Math.min(6, Math.max(1, Number(block.level) || 1));
      return '<h' + level + ' class="md-heading">' + renderInlineHtml(block.children) + '</h' + level + '>';
    }
    if (block.type === 'paragraph') {
      return '<p class="md-p">' + renderInlineHtml(block.children) + '</p>';
    }
    if (block.type === 'hr') {
      return '<hr class="md-hr">';
    }
    if (block.type === 'code') {
      const lang = block.lang ? ' data-lang="' + escapeHtml(block.lang) + '"' : '';
      return (
        '<div class="md-code-wrap">' +
        '<button type="button" class="md-copy" data-code="' + escapeHtml(block.text) + '">Copy</button>' +
        '<pre class="md-code"' + lang + '><code>' + escapeHtml(block.text) + '</code></pre>' +
        '</div>'
      );
    }
    if (block.type === 'blockquote') {
      return '<blockquote class="md-quote">' + (block.blocks || []).map(renderBlockHtml).join('') + '</blockquote>';
    }
    if (block.type === 'ul' || block.type === 'ol') {
      const tag = block.type;
      const startAttr = tag === 'ol' ? ' start="' + escapeHtml(String(block.start || 1)) + '"' : '';
      return '<' + tag + ' class="md-list"' + startAttr + '>' + (block.items || []).map(function (item) {
        const children = item && item.children ? item.children : item;
        const nested = ((item && item.nested) || []).map(renderBlockHtml).join('');
        return '<li>' + renderInlineHtml(children) + nested + '</li>';
      }).join('') + '</' + tag + '>';
    }
    if (block.type === 'table') {
      const head = '<thead><tr>' + (block.headers || []).map(function (cell) {
        return '<th>' + renderInlineHtml(cell) + '</th>';
      }).join('') + '</tr></thead>';
      const body = '<tbody>' + (block.rows || []).map(function (row) {
        return '<tr>' + row.map(function (cell) {
          return '<td>' + renderInlineHtml(cell) + '</td>';
        }).join('') + '</tr>';
      }).join('') + '</tbody>';
      return '<div class="md-table-wrap"><table class="md-table">' + head + body + '</table></div>';
    }
    return '';
  }

  function renderMarkdownHtml(source, options) {
    return parseMarkdown(source, options).map(renderBlockHtml).join('');
  }

  function appendInlineDom(container, nodes, handlers) {
    (nodes || []).forEach(function (node) {
      if (!node) {
        return;
      }
      if (node.type === 'text') {
        const parts = String(node.text || '').split('\n');
        parts.forEach(function (part, index) {
          if (index) {
            container.appendChild(document.createElement('br'));
          }
          container.appendChild(document.createTextNode(part));
        });
        return;
      }
      if (node.type === 'code') {
        const code = document.createElement('code');
        code.className = 'md-inline-code';
        code.textContent = node.text || '';
        container.appendChild(code);
        return;
      }
      if (node.type === 'strong' || node.type === 'em' || node.type === 'del') {
        const el = document.createElement(node.type === 'strong' ? 'strong' : node.type === 'em' ? 'em' : 'del');
        appendInlineDom(el, node.children, handlers);
        container.appendChild(el);
        return;
      }
      if (node.type === 'file') {
        const button = document.createElement('button');
        button.type = 'button';
        button.className = 'file-link' + (node.code ? ' md-inline-code' : '');
        button.textContent = node.raw || node.path;
        button.addEventListener('click', function () {
          if (handlers && typeof handlers.onOpenFile === 'function') {
            handlers.onOpenFile(node);
          }
        });
        container.appendChild(button);
        return;
      }
      if (node.type === 'link') {
        if (!node.href) {
          const span = document.createElement('span');
          span.className = 'md-link-blocked';
          appendInlineDom(span, node.children, handlers);
          container.appendChild(span);
          return;
        }
        const anchor = document.createElement('a');
        anchor.className = 'md-link';
        anchor.href = node.href;
        anchor.rel = 'noopener noreferrer';
        appendInlineDom(anchor, node.children, handlers);
        container.appendChild(anchor);
      }
    });
  }

  function appendBlockDom(container, block, handlers) {
    if (!block) {
      return;
    }
    if (block.type === 'heading') {
      const level = Math.min(6, Math.max(1, Number(block.level) || 1));
      const heading = document.createElement('h' + level);
      heading.className = 'md-heading';
      appendInlineDom(heading, block.children, handlers);
      container.appendChild(heading);
      return;
    }
    if (block.type === 'paragraph') {
      const p = document.createElement('p');
      p.className = 'md-p';
      appendInlineDom(p, block.children, handlers);
      container.appendChild(p);
      return;
    }
    if (block.type === 'hr') {
      const hr = document.createElement('hr');
      hr.className = 'md-hr';
      container.appendChild(hr);
      return;
    }
    if (block.type === 'code') {
      const wrap = document.createElement('div');
      wrap.className = 'md-code-wrap';
      const copy = document.createElement('button');
      copy.type = 'button';
      copy.className = 'md-copy';
      copy.textContent = 'Copy';
      copy.addEventListener('click', function () {
        if (handlers && typeof handlers.onCopy === 'function') {
          handlers.onCopy(block.text || '');
        }
      });
      const pre = document.createElement('pre');
      pre.className = 'md-code';
      if (block.lang) {
        pre.setAttribute('data-lang', block.lang);
      }
      const code = document.createElement('code');
      code.textContent = block.text || '';
      pre.appendChild(code);
      wrap.appendChild(copy);
      wrap.appendChild(pre);
      container.appendChild(wrap);
      return;
    }
    if (block.type === 'blockquote') {
      const quote = document.createElement('blockquote');
      quote.className = 'md-quote';
      (block.blocks || []).forEach(function (child) {
        appendBlockDom(quote, child, handlers);
      });
      container.appendChild(quote);
      return;
    }
    if (block.type === 'ul' || block.type === 'ol') {
      const list = document.createElement(block.type);
      list.className = 'md-list';
      if (block.type === 'ol') {
        list.setAttribute('start', String(block.start || 1));
      }
      (block.items || []).forEach(function (item) {
        const li = document.createElement('li');
        const children = item && item.children ? item.children : item;
        appendInlineDom(li, children, handlers);
        ((item && item.nested) || []).forEach(function (child) {
          appendBlockDom(li, child, handlers);
        });
        list.appendChild(li);
      });
      container.appendChild(list);
      return;
    }
    if (block.type === 'table') {
      const wrap = document.createElement('div');
      wrap.className = 'md-table-wrap';
      const table = document.createElement('table');
      table.className = 'md-table';
      const thead = document.createElement('thead');
      const headRow = document.createElement('tr');
      (block.headers || []).forEach(function (cell) {
        const th = document.createElement('th');
        appendInlineDom(th, cell, handlers);
        headRow.appendChild(th);
      });
      thead.appendChild(headRow);
      const tbody = document.createElement('tbody');
      (block.rows || []).forEach(function (row) {
        const tr = document.createElement('tr');
        row.forEach(function (cell) {
          const td = document.createElement('td');
          appendInlineDom(td, cell, handlers);
          tr.appendChild(td);
        });
        tbody.appendChild(tr);
      });
      table.appendChild(thead);
      table.appendChild(tbody);
      wrap.appendChild(table);
      container.appendChild(wrap);
    }
  }

  function mountMarkdown(container, source, options) {
    if (!container) {
      return;
    }
    container.textContent = '';
    container.classList.add('md-body');
    parseMarkdown(source, options).forEach(function (block) {
      appendBlockDom(container, block, options || {});
    });
  }

  function assistantRole(role) {
    const value = String(role || '').toLowerCase();
    return value === 'agent' || value === 'assistant';
  }

  return {
    escapeHtml: escapeHtml,
    safeHref: safeHref,
    parseMarkdown: parseMarkdown,
    renderMarkdownHtml: renderMarkdownHtml,
    mountMarkdown: mountMarkdown,
    assistantRole: assistantRole,
  };
});
