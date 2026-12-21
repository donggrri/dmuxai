'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');

const root = path.join(__dirname, '..');
const composer = require('../media/composerAttachments');
const {
  deliverAttachments,
  linuxAttachmentPath,
  pruneLinuxAttachments,
  validateHostAttachment,
  STALE_MS,
} = require('../lib/imageAttachments');
const { createSessionClient } = require('../lib/session');
const { renderSidebarHtml } = require('../lib/sidebarHtml');

const PNG = Uint8Array.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x01]);

function tempDir() {
  return fs.mkdtempSync(path.join(os.tmpdir(), 'dmuxai-attach-'));
}

describe('sidebar image attachments', () => {
  it('tc_5090_clipboard_image_paste_preview_and_remove', () => {
    // TC-5090 / FR-5090
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(html, /id="attachTray"/);
    assert.match(html, /id="attach"/);
    assert.match(script, /addEventListener\('paste'/);
    assert.match(script, /clipboardHasImage/);
    assert.match(script, /preventDefault/);
    assert.match(script, /attach-remove/);
    assert.match(script, /remove\.textContent = '×'/);

    const store = composer.createPendingStore();
    assert.equal(composer.clipboardHasImage({ items: [{ type: 'text/plain' }] }), false);
    assert.equal(composer.clipboardHasImage({ items: [{ type: 'image/png' }] }), true);

    const preview = composer.previewDataUrl('image/png', PNG);
    const added = store.addBytes({ bytes: PNG, mime: 'image/png', name: 'shot.png' }, preview);
    assert.equal(added.ok, true);
    assert.equal(store.count(), 1);
    assert.match(store.items()[0].previewUrl, /^data:image\/png;base64,/);
    assert.equal(store.remove(store.items()[0].id), true);
    assert.equal(store.count(), 0);
  });

  it('tc_5091_attach_button_picks_local_images', () => {
    // TC-5091 / UX-5091
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(html, /id="attachInput"/);
    assert.match(html, /accept="image\/png,image\/jpeg,image\/webp,image\/gif"/);
    assert.match(script, /ui\.attachInput\.click/);
    assert.match(script, /addEventListener\('drop'/);

    const store = composer.createPendingStore();
    const picked = store.addBytes({ bytes: PNG, mime: 'image/png', name: 'local.png' }, 'data:image/png;base64,xx');
    assert.equal(picked.ok, true);
    assert.equal(store.items()[0].name, 'local.png');
    const refused = store.addBytes({ bytes: Uint8Array.from([0x25, 0x50, 0x44, 0x46]), mime: 'application/pdf', name: 'notes.txt' });
    assert.equal(refused.ok, false);
    assert.equal(refused.error, composer.ERROR_TYPE);
    assert.equal(store.count(), 1);
  });

  it('tc_5092_send_text_and_image_including_wsl_path', async () => {
    // TC-5092 / FR-5092, INT-5093, UX-5097
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(html, /id="send"/);
    assert.match(script, /pending\.canSend/);
    assert.match(script, /attachments: images/);

    const store = composer.createPendingStore();
    store.addBytes({ bytes: PNG, mime: 'image/png' }, 'data:image/png;base64,xx');
    assert.equal(store.canSend(''), true);
    assert.equal(store.canSend('look'), true);
    assert.equal(composer.createPendingStore().canSend(''), false);

    const workspace = tempDir();
    const linux = await deliverAttachments({
      items: [{ mime: 'image/png', bytes: Array.from(PNG) }],
      runtime: 'linux',
      workspaceRoot: workspace,
    });
    assert.equal(linux.ok, true);
    assert.equal(linux.names.length, 1);
    assert.match(linux.names[0], /^web-[0-9a-f]{32}\.png$/);
    assert.equal(fs.existsSync(linux.paths[0]), true);
    assert.equal(fs.readFileSync(path.join(workspace, '.dmuxai', '.gitignore'), 'utf8'), '*\n');

    const wslRoot = tempDir();
    const writes = [];
    const wsl = async (distro, args, input) => {
      writes.push({ distro, args, input: input ? Buffer.from(input) : null });
      if (args[0] === 'mkdir') {
        fs.mkdirSync(args[2], { recursive: true });
        return '';
      }
      if (args[0] === 'sh') {
        const ignore = args[args.length - 1];
        fs.mkdirSync(path.dirname(ignore), { recursive: true });
        if (!fs.existsSync(ignore)) {
          fs.writeFileSync(ignore, '*\n');
        }
        return '';
      }
      if (args[0] === 'tee') {
        fs.mkdirSync(path.dirname(args[1]), { recursive: true });
        fs.writeFileSync(args[1], input);
        return '';
      }
      if (args[0] === 'find') {
        return '';
      }
      throw new Error('unexpected wsl args ' + args.join(' '));
    };
    const wslDelivered = await deliverAttachments({
      items: [{ mime: 'image/png', bytes: Array.from(PNG) }],
      runtime: 'wsl',
      workspaceRoot: 'C:\\\\unused',
      linuxWorkspace: wslRoot,
      distro: 'Debian',
      wsl,
    });
    assert.equal(wslDelivered.ok, true);
    assert.match(wslDelivered.paths[0], /^\//);
    assert.equal(wslDelivered.paths[0].includes('\\'), false);
    assert.equal(wslDelivered.paths[0], linuxAttachmentPath(wslRoot, wslDelivered.names[0]));
    assert.equal(fs.existsSync(wslDelivered.paths[0]), true);
    assert.equal(writes.some((entry) => entry.args[0] === 'tee'), true);
    assert.equal(writes.every((entry) => entry.distro === 'Debian'), true);

    const posted = [];
    const client = createSessionClient({
      discovery: { base_url: 'http://example.test', token_required: false },
      platform: 'linux',
      fetchImpl: async (url, init) => {
        posted.push({ url, body: JSON.parse(init.body) });
        return { ok: true, status: 202, text: async () => JSON.stringify({ accepted: true }) };
      },
    });
    const skipped = await client.prompt('   ');
    assert.equal(skipped.skipped, true);
    await client.prompt('look at this', 'codex', linux.names);
    await client.prompt('', 'codex', wslDelivered.names);
    assert.deepEqual(posted[0].body.attachments, linux.names);
    assert.equal(posted[1].body.text, '');
    assert.deepEqual(posted[1].body.attachments, wslDelivered.names);
    assert.equal(posted[1].body.attachments[0].includes('\\'), false);
  });

  it('tc_5093_rejects_non_image_and_oversized_files', async () => {
    // TC-5093 / NFR-5094, FR-5090
    const pdf = composer.validateImage({
      mime: 'application/pdf',
      bytes: Uint8Array.from([0x25, 0x50, 0x44, 0x46, 0x2d]),
    });
    assert.equal(pdf.ok, false);
    assert.equal(pdf.error, 'Only PNG, JPEG, WebP, or GIF images are allowed.');

    const claimedPng = validateHostAttachment({
      mime: 'image/png',
      bytes: Array.from(Buffer.from('not-an-image')),
    });
    assert.equal(claimedPng.ok, false);
    assert.equal(claimedPng.error, composer.ERROR_TYPE);

    const huge = new Uint8Array(composer.MAX_IMAGE_BYTES + 1);
    huge.set(PNG, 0);
    const oversized = composer.validateImage({ mime: 'image/png', bytes: huge });
    assert.equal(oversized.ok, false);
    assert.equal(oversized.error, 'Image is larger than 10 MiB.');

    const workspace = tempDir();
    const refused = await deliverAttachments({
      items: [{ mime: 'image/png', bytes: Array.from(Buffer.from('%PDF-1.4')) }],
      runtime: 'linux',
      workspaceRoot: workspace,
    });
    assert.equal(refused.ok, false);
    assert.equal(refused.error, composer.ERROR_TYPE);
    assert.equal(fs.existsSync(path.join(workspace, '.dmuxai', 'attachments')), false);
  });

  it('tc_5094_csp_prune_and_mcp_tools_unchanged', () => {
    // TC-5094 / NFR-5095, BR-5096, NFR-5098
    const template = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    const rendered = renderSidebarHtml(template, {
      cspSource: 'vscode-webview://nonce',
      styleUri: 'vscode-resource:/media/sidebar.css',
      scriptUri: 'vscode-resource:/media/sidebar.js',
      fileLinksUri: 'vscode-resource:/lib/fileLinks.js',
      composerAttachmentsUri: 'vscode-resource:/media/composerAttachments.js',
    });
    assert.match(rendered, /default-src 'none'/);
    assert.match(rendered, /img-src blob: data:/);
    assert.match(rendered, /script-src vscode-webview:\/\/nonce;/);
    assert.doesNotMatch(rendered, /script-src[^;]*unsafe-inline/);
    assert.doesNotMatch(rendered, /{{[^}]+}}/);

    const workspace = tempDir();
    const dir = path.join(workspace, '.dmuxai', 'attachments');
    fs.mkdirSync(dir, { recursive: true });
    const stale = path.join(dir, 'web-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.png');
    const fresh = path.join(dir, 'web-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.png');
    fs.writeFileSync(stale, Buffer.from(PNG));
    fs.writeFileSync(fresh, Buffer.from(PNG));
    const old = Date.now() - STALE_MS - 1000;
    fs.utimesSync(stale, old / 1000, old / 1000);
    const removed = pruneLinuxAttachments(workspace, Date.now(), STALE_MS);
    assert.deepEqual(removed, ['web-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.png']);
    assert.equal(fs.existsSync(stale), false);
    assert.equal(fs.existsSync(fresh), true);

    const mcp = fs.readFileSync(path.join(root, '..', '..', 'src', 'mcp_server.rs'), 'utf8');
    assert.match(mcp, /"status"/);
    assert.doesNotMatch(mcp, /image_attach|attach_image/);
  });

  it('tc_5095_wsl_attachment_distro_async_cleanup_and_decode', async () => {
    // TC-5095 / INT-5093, BR-5096, NFR-5070
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    const source = fs.readFileSync(path.join(root, 'lib', 'imageAttachments.js'), 'utf8');
    assert.match(extension, /this\.wslDistro \|\| \(resolveConfiguredWslDistro\(\)\.distro \|\| ''\)/);
    assert.doesNotMatch(extension, /wslDistro'\) \|\| 'Ubuntu'/);
    assert.match(source, /WSL_UTF8/);
    assert.match(source, /decodeWslOutput/);
    assert.doesNotMatch(source, /spawnSync/);
    assert.match(source, /require\('child_process'\)/);
    assert.match(source, /spawn/);

    const {
      defaultWsl,
      pruneWslAttachments,
      wslFindPruneArgs,
      wslSpawnEnv,
    } = require('../lib/imageAttachments');
    const { decodeWslOutput } = require('../lib/wsl');

    assert.equal(wslSpawnEnv().WSL_UTF8, '1');
    const findArgs = wslFindPruneArgs('/home/me/proj/.dmuxai/attachments', 1440);
    assert.deepEqual(findArgs.slice(0, 4), ['find', '/home/me/proj/.dmuxai/attachments', '-type', 'f']);
    assert.equal(findArgs.includes('web-*'), true);
    assert.equal(findArgs.includes('clip-*'), true);
    assert.equal(findArgs.includes('attach-*'), true);
    assert.equal(findArgs.includes('-delete'), true);

    const calls = [];
    let resolveSpawn;
    const spawned = new Promise((resolve) => {
      resolveSpawn = resolve;
    });
    const fakeChild = {
      stdout: { on() {} },
      stderr: { on() {} },
      stdin: { end() {} },
      on(event, handler) {
        if (event === 'close') {
          setImmediate(() => handler(0));
        }
      },
    };
    const pending = defaultWsl('Debian', ['tee', '/home/me/proj/.dmuxai/attachments/web-x.png'], Buffer.from(PNG), {
      spawn(command, args, options) {
        calls.push({ command, args, options });
        resolveSpawn();
        return fakeChild;
      },
    });
    await spawned;
    assert.equal(calls[0].command, 'wsl.exe');
    assert.deepEqual(calls[0].args.slice(0, 3), ['-d', 'Debian', '--']);
    assert.equal(calls[0].options.env.WSL_UTF8, '1');
    await pending;

    const pruneCalls = [];
    const pruned = await pruneWslAttachments({
      runtime: 'wsl',
      linuxWorkspace: '/home/me/proj',
      distro: 'Debian',
      wsl: async (distro, args) => {
        pruneCalls.push({ distro, args });
        return '';
      },
    });
    assert.equal(pruned.ok, true);
    assert.equal(pruneCalls[0].distro, 'Debian');
    assert.equal(pruneCalls[0].args.includes('web-*'), true);
    assert.equal(pruneCalls[0].args.includes('-delete'), true);
    assert.equal(pruneCalls[0].args.includes('/home/me/proj/.dmuxai/attachments'), true);

    const missing = await deliverAttachments({
      items: [{ mime: 'image/png', bytes: Array.from(PNG) }],
      runtime: 'wsl',
      linuxWorkspace: '/home/me/proj',
      distro: '',
      wsl: async () => '',
    });
    assert.equal(missing.ok, false);
    assert.match(missing.error, /WSL distro is not resolved/);

    const korean = '지정한 이름의 배포가 없습니다.';
    const utf16 = Buffer.from(korean, 'utf16le');
    const decoded = decodeWslOutput(utf16);
    assert.equal(decoded, korean);
    assert.equal(decoded.includes('\u0000'), false);

    const failing = defaultWsl('Debian', ['tee', '/tmp/x'], Buffer.from(PNG), {
      spawn() {
        const listeners = {};
        return {
          stdout: { on() {} },
          stderr: {
            on(event, handler) {
              if (event === 'data') {
                setImmediate(() => handler(utf16));
              }
            },
          },
          stdin: { end() {} },
          on(event, handler) {
            listeners[event] = handler;
            if (event === 'close') {
              setImmediate(() => handler(1));
            }
          },
        };
      },
    });
    await assert.rejects(failing, (error) => {
      assert.equal(error.message, korean);
      assert.equal(error.message.includes('\u0000'), false);
      return true;
    });
  });
});
