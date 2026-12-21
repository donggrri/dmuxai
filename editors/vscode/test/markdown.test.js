'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');

const root = path.join(__dirname, '..');
const { renderMarkdownHtml, safeHref, assistantRole } = require('../lib/markdown');
const { sharedViews } = require('../lib/sidebarSession');
const { renderSidebarHtml } = require('../lib/sidebarHtml');

function html(source) {
  return renderMarkdownHtml(source);
}

describe('sidebar markdown', () => {
  it('tc_5080_sidebar_markdown_elements', () => {
    // TC-5080 / FR-5080
    const source = [
      '# Title',
      '## Sub',
      '### Head',
      '',
      '**bold** and *italic* and ~~gone~~ plus `inline`.',
      '',
      '- one',
      '- two',
      '',
      '1. first',
      '2. second',
      '',
      '> quoted',
      '',
      '---',
      '',
      '[docs](https://example.com/docs)',
      '',
      '| col | val |',
      '| --- | --- |',
      '| a | 1 |',
      '',
      '```js',
      'const x = 1;',
      '```',
    ].join('\n');
    const rendered = html(source);
    assert.match(rendered, /<h1 class="md-heading">Title<\/h1>/);
    assert.match(rendered, /<h2 class="md-heading">Sub<\/h2>/);
    assert.match(rendered, /<h3 class="md-heading">Head<\/h3>/);
    assert.match(rendered, /<strong>bold<\/strong>/);
    assert.match(rendered, /<em>italic<\/em>/);
    assert.match(rendered, /<del>gone<\/del>/);
    assert.match(rendered, /<code class="md-inline-code">inline<\/code>/);
    assert.match(rendered, /<ul class="md-list">/);
    assert.match(rendered, /<ol class="md-list" start="1">/);
    assert.match(rendered, /<blockquote class="md-quote">/);
    assert.match(rendered, /<hr class="md-hr">/);
    assert.match(rendered, /href="https:\/\/example.com\/docs"/);
    assert.match(rendered, /<table class="md-table">/);
    assert.match(rendered, /<th>col<\/th>/);
    assert.match(rendered, /<td>1<\/td>/);
    assert.match(rendered, /<pre class="md-code" data-lang="js"><code>const x = 1;<\/code><\/pre>/);
    assert.match(rendered, /class="md-copy"/);
    assert.equal(assistantRole('agent'), true);
    assert.equal(assistantRole('user'), false);

    const streaming = html('```js\nconst x = 1;');
    assert.match(streaming, /<pre class="md-code" data-lang="js">/);
    assert.match(streaming, /const x = 1;/);
  });

  it('tc_5081_sidebar_markdown_xss', () => {
    // TC-5081 / NFR-5083
    const source = [
      '<script>alert(1)</script>',
      '<img src=x onerror=alert(1)>',
      '<svg onload=alert(1)></svg>',
      '[x](javascript:alert(1))',
      '[x](data:text/html,hi)',
      '[x](JaVaScRiPt:alert(1))',
      '[x](javascript&#58;alert(1))',
      '[mail](mailto:dev@example.com)',
    ].join('\n\n');
    const rendered = html(source);
    const lower = rendered.toLowerCase();
    assert.equal(lower.includes('<script'), false, rendered);
    assert.equal(lower.includes('<img'), false, rendered);
    assert.equal(lower.includes('<svg'), false, rendered);
    assert.match(rendered, /&lt;script&gt;alert\(1\)&lt;\/script&gt;/);
    assert.match(rendered, /&lt;img src=x onerror=alert\(1\)&gt;/);
    assert.equal(lower.includes('href="javascript:'), false, rendered);
    assert.equal(lower.includes('href="data:'), false, rendered);
    assert.match(rendered, /class="md-link-blocked"/);
    assert.match(rendered, /href="mailto:dev@example.com"/);
    assert.equal(safeHref('javascript:alert(1)'), null);
    assert.equal(safeHref('data:text/html,hi'), null);
    assert.equal(safeHref('vbscript:alert(1)'), null);
    assert.equal(safeHref('https://example.com'), 'https://example.com');
  });

  it('tc_5082_sidebar_markdown_file_links_and_stream', () => {
    // TC-5082 / UX-5082 / FR-5080
    const source = [
      'Edit docs/plan.md and `src/main.rs:42`.',
      '',
      'See [site](https://example.com/docs/plan.md).',
      '',
      '```',
      'docs/plan.md',
      '```',
    ].join('\n');
    const rendered = html(source);
    assert.match(rendered, /data-path="docs\/plan.md"/);
    assert.match(rendered, /data-path="src\/main.rs"/);
    assert.match(rendered, /data-line="42"/);
    assert.match(rendered, /href="https:\/\/example.com\/docs\/plan.md"/);
    const fence = rendered.slice(rendered.indexOf('<pre class="md-code"'));
    assert.equal(fence.includes('data-path="docs/plan.md"'), false, rendered);
    assert.match(fence, /docs\/plan.md/);

    const first = html('### Stream\n\nSee docs/plan.md');
    const second = html('### Stream\n\nSee docs/plan.md and **done**');
    assert.match(first, /<h3 class="md-heading">Stream<\/h3>/);
    assert.equal(first.includes('<strong>done</strong>'), false);
    assert.match(second, /<strong>done<\/strong>/);
    assert.match(second, /data-path="docs\/plan.md"/);

    const snapshot = {
      session: {
        transcript: [
          { id: 'u1', role: 'user', content: 'open docs/plan.md' },
          { id: 'a1', role: 'agent', agent: 'codex', content: 'Edit docs/plan.md\n\n**ok**' },
        ],
      },
    };
    const views = sharedViews({ snapshot });
    assert.equal(views.unified.transcript[0].segments.some((part) => part.path === 'docs/plan.md'), true);
    assert.equal(views.unified.transcript[1].content.includes('**ok**'), true);

    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(script, /renderMarkdownBody/);
    assert.match(script, /assistantRole/);
    assert.match(script, /renderTranscriptMessages/);
    assert.match(script, /msg-agent|renderMarkdownBody/);
    assert.doesNotMatch(script, /ui\.transcript\.innerHTML/);
    const userBranch = script.slice(script.indexOf('assistantRole'));
    assert.match(userBranch, /renderLinkedText\(body, message\.content, message\.segments\)/);
  });

  it('tc_5083_sidebar_markdown_copy_style_csp', () => {
    // TC-5083 / UX-5081 / UX-5084 / NFR-5083
    const rendered = html('```rust\nfn main() {}\n```');
    assert.match(rendered, /<button type="button" class="md-copy" data-code="fn main\(\) \{\}">Copy<\/button>/);

    const css = fs.readFileSync(path.join(root, 'media', 'sidebar.css'), 'utf8');
    assert.match(css, /\.md-body/);
    assert.match(css, /--vscode-textCodeBlock-background/);
    assert.match(css, /--vscode-textLink-foreground/);
    assert.match(css, /--vscode-textBlockQuote-background/);
    assert.match(css, /\.md-copy/);
    assert.match(css, /\.message-body\.plain/);

    const htmlTemplate = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.match(htmlTemplate, /\{\{markdownUri\}\}/);
    assert.match(
      htmlTemplate,
      /default-src 'none'; img-src blob: data:; style-src \{\{cspSource\}\} 'unsafe-inline'; script-src \{\{cspSource\}\};/
    );
    assert.doesNotMatch(htmlTemplate, /script-src[^"]*unsafe-inline/);
    const renderedHtml = renderSidebarHtml(htmlTemplate, {
      cspSource: 'vscode-webview://nonce',
      styleUri: 'vscode-resource:/media/sidebar.css',
      scriptUri: 'vscode-resource:/media/sidebar.js',
      fileLinksUri: 'vscode-resource:/lib/fileLinks.js',
      markdownUri: 'vscode-resource:/lib/markdown.js',
      composerAttachmentsUri: 'vscode-resource:/media/composerAttachments.js',
    });
    assert.doesNotMatch(renderedHtml, /\{\{[^}]+\}\}/);
    assert.match(renderedHtml, /src="vscode-resource:\/lib\/markdown.js"/);

    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(script, /navigator\.clipboard/);
    assert.match(script, /type: 'copyText'/);
    const markdown = fs.readFileSync(path.join(root, 'lib', 'markdown.js'), 'utf8');
    assert.match(markdown, /createTextNode/);
    assert.match(markdown, /mountMarkdown/);
    assert.doesNotMatch(markdown, /innerHTML/);
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.match(extension, /message\.type === 'copyText'/);
    assert.match(extension, /clipboard\.writeText/);
    assert.match(extension, /lib', 'markdown\.js'/);
  });

  it('tc_5080_ordered_list_keeps_numbering_around_nested_items', () => {
    // TC-5080 / FR-5080: nested sub-lists must not restart ordered numbering.
    const rendered = html('1. 항목\n  - 하위\n2. 다음 항목\n3. 세 번째');
    assert.match(rendered, /<ol class="md-list" start="1">/);
    assert.equal((rendered.match(/<ol /g) || []).length, 1, rendered);
    assert.match(rendered, /<li>항목<ul class="md-list"><li>하위<\/li><\/ul><\/li>/);
    assert.match(rendered, /<li>다음 항목<\/li>/);
    assert.match(rendered, /<li>세 번째<\/li>/);
    assert.equal(rendered.includes('<ol class="md-list"><li>다음 항목'), false, rendered);

    const started = html('3. foo\n4. bar');
    assert.match(started, /<ol class="md-list" start="3">/);
    assert.match(started, /<li>foo<\/li><li>bar<\/li>/);
  });

  it('tc_5080_markdown_link_keeps_balanced_parentheses', () => {
    // TC-5080 / FR-5080: URLs with nested parentheses stay intact.
    const rendered = html('[위키](https://en.wikipedia.org/wiki/Rust_(programming_language))');
    assert.match(
      rendered,
      /href="https:\/\/en.wikipedia.org\/wiki\/Rust_\(programming_language\)"/
    );
    assert.match(rendered, />위키<\/a>/);
    assert.equal(rendered.includes('</a>)'), false, rendered);
    assert.equal(rendered.includes('Rust_(programming_language"'), false, rendered);
  });

  it('tc_5082_inline_code_file_links_drop_backticks', () => {
    // TC-5082 / UX-5082: inline-code file paths stay clickable without literal backticks.
    const rendered = html('`src/app.rs:42` and `.vsix`');
    const visible = rendered.replace(/<[^>]+>/g, '');
    assert.equal(visible.includes('`'), false, rendered);
    assert.match(rendered, /data-path="src\/app.rs"/);
    assert.match(rendered, /data-line="42"/);
    assert.match(rendered, />src\/app.rs:42<\/button>/);
    assert.match(rendered, /data-path=".vsix"/);
    assert.match(rendered, />\.vsix<\/button>/);
  });
});
