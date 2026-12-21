'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');

const root = path.join(__dirname, '..');
const {
  decodeWslOutput,
  distroFromWorkspaceRef,
  parseWslDistroList,
  resolveWslDistro,
  persistWslDistroSelection,
  wslOnboardingModel,
  createWslInstallController,
  WSL_INSTALL_GUIDANCE,
} = require('../lib/wsl');
const {
  resolveBinaryWsl,
  resolveBinaryWslAsync,
  shouldShowWslInstallButton,
} = require('../lib/binaryInstall');
const {
  runtimeCommand,
  windowsDriveWslNotice,
  toLinuxWorkspace,
} = require('../lib/runtime');
const { sharedViews } = require('../lib/sidebarSession');

function utf16le(text, bom) {
  const body = Buffer.from(String(text), 'utf16le');
  return bom ? Buffer.concat([Buffer.from([0xff, 0xfe]), body]) : body;
}

function assertClean(text) {
  assert.equal(String(text).includes('\u0000'), false);
  assert.equal(String(text).includes('\uFEFF'), false);
  assert.doesNotMatch(String(text), /□/);
}

describe('wsl onboarding', () => {
  it('tc_5070_wsl_utf16le_decode', () => {
    // TC-5070 / NFR-5070
    const korean = '지정된 배포가 없습니다.\r\nWsl/Service/WSL_E_DISTRO_NOT_FOUND';
    const english = 'The specified distribution was not found.\r\nWsl/Service/WSL_E_DISTRO_NOT_FOUND';
    const bom = decodeWslOutput(utf16le(korean, true));
    const alt = decodeWslOutput(utf16le(english, false));
    const utf8 = decodeWslOutput(Buffer.from(english, 'utf8'));
    const pureKorean = '지정한 이름의 배포가 없습니다.';
    const bomlessKorean = decodeWslOutput(Buffer.from(pureKorean, 'utf16le'));
    const utf8Korean = decodeWslOutput(Buffer.from(pureKorean, 'utf8'));
    const emoji = decodeWslOutput(Buffer.from('ready ✅ 한글', 'utf8'));
    assert.equal(bom, korean);
    assert.equal(alt, english);
    assert.equal(utf8, english);
    assert.equal(bomlessKorean, pureKorean);
    assert.equal(utf8Korean, pureKorean);
    assert.equal(emoji, 'ready ✅ 한글');
    assertClean(bom);
    assertClean(alt);
    assertClean(bomlessKorean);
    assertClean(utf8Korean);
    assert.match(bom, /Wsl\/Service\/WSL_E_DISTRO_NOT_FOUND/);
    assert.match(bom, /지정된 배포가 없습니다/);
  });

  it('tc_5071_wsl_distro_autodetect', () => {
    // TC-5071 / FR-5071
    assert.equal(distroFromWorkspaceRef('vscode-remote://wsl+Ubuntu-24.04/home/me/proj'), 'Ubuntu-24.04');
    assert.equal(distroFromWorkspaceRef('vscode-remote://wsl%2BDebian/home/me/proj'), 'Debian');
    assert.equal(distroFromWorkspaceRef('\\\\wsl$\\Ubuntu-22.04\\home\\me\\proj'), 'Ubuntu-22.04');
    assert.equal(distroFromWorkspaceRef('\\\\wsl.localhost\\Debian\\home\\me\\proj'), 'Debian');

    const listed = utf16le('docker-desktop\r\nUbuntu-24.04\r\nDebian\r\n', true);
    const fromList = resolveWslDistro({ configured: '', workspaceRefs: [] }, {
      execFileSync: () => ({ status: 0, stdout: listed, stderr: Buffer.alloc(0) }),
    });
    assert.equal(fromList.ok, true);
    assert.equal(fromList.distro, 'Ubuntu-24.04');
    assert.deepEqual(fromList.distros, ['docker-desktop', 'Ubuntu-24.04', 'Debian']);

    const fromUri = resolveWslDistro({
      configured: '',
      workspaceRefs: ['vscode-remote://wsl+Debian/home/me/proj'],
    }, {
      execFileSync: () => ({ status: 0, stdout: listed, stderr: Buffer.alloc(0) }),
    });
    assert.equal(fromUri.distro, 'Debian');
    assert.equal(fromUri.source, 'workspace');

    const explicit = resolveWslDistro({
      configured: 'Debian',
      workspaceRefs: ['vscode-remote://wsl+Ubuntu-24.04/home/me/proj'],
    }, {
      execFileSync: () => ({ status: 0, stdout: listed, stderr: Buffer.alloc(0) }),
    });
    assert.equal(explicit.distro, 'Debian');
    assert.equal(explicit.source, 'setting');

    const parsed = parseWslDistroList(listed);
    assert.deepEqual(parsed, ['docker-desktop', 'Ubuntu-24.04', 'Debian']);
  });

  it('tc_5072_wsl_distro_dropdown_persists', () => {
    // TC-5072 / UX-5072 / FR-5071
    const model = wslOnboardingModel({
      runtime: 'wsl',
      error: 'dmuxai was not found in WSL distro Ubuntu-24.04 and auto-install is disabled.',
      distro: 'Ubuntu-24.04',
      distros: ['Ubuntu-24.04', 'Debian'],
      missingBinary: true,
    });
    assert.equal(model.visible, true);
    assert.equal(model.showDropdown, true);
    assert.deepEqual(model.distros, ['Ubuntu-24.04', 'Debian']);
    const persisted = persistWslDistroSelection('Debian', model.distros);
    assert.equal(persisted.ok, true);
    assert.equal(persisted.key, 'wslDistro');
    assert.equal(persisted.value, 'Debian');
    const next = resolveWslDistro({ configured: persisted.value, workspaceRefs: [] }, {
      execFileSync: () => ({ status: 0, stdout: 'Ubuntu-24.04\nDebian\n', stderr: '' }),
    });
    assert.equal(next.distro, 'Debian');
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.match(html, /id="wslDistroSelect"/);
    assert.match(script, /selectWslDistro/);
    assert.match(extension, /config\(\)\.update\('wslDistro'/);
    const views = sharedViews({
      snapshot: null,
      status: 'Error',
      error: model.message,
      wslOnboarding: model,
    });
    assert.equal(views.unified.wslOnboarding.showDropdown, true);
  });

  it('tc_5073_wsl_install_button_reconnects', async () => {
    // TC-5073 / UX-5074 / FR-5075
    const disabled = wslOnboardingModel({
      runtime: 'wsl',
      error: 'dmuxai was not found in WSL distro Debian and auto-install is disabled.',
      distro: 'Debian',
      distros: ['Debian'],
      missingBinary: true,
    });
    assert.equal(disabled.showInstall, true);
    assert.equal(disabled.installLabel, 'Install dmuxai in WSL');
    assert.equal(disabled.distroLabel, 'WSL distro: Debian');

    const failed = wslOnboardingModel({
      runtime: 'wsl',
      error: 'Could not auto-install dmuxai inside WSL distro Debian.',
      distro: 'Debian',
      distros: ['Debian'],
      missingBinary: true,
    });
    assert.equal(failed.showInstall, true);

    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    const script = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(html, /Install dmuxai in WSL/);
    assert.match(html, /id="installWslBinary"/);
    assert.match(script, /installWslBinary/);
    assert.match(script, /installWslBinary\.disabled = true/);

    let installs = 0;
    let reconnects = 0;
    const controller = createWslInstallController({
      install: async () => {
        installs += 1;
        await new Promise((resolve) => setTimeout(resolve, 20));
        return '/home/me/.local/share/dmuxai/bin/dmuxai';
      },
      reconnect: async () => {
        reconnects += 1;
      },
    });
    const first = controller.click();
    const duplicate = await controller.click();
    const done = await first;
    assert.equal(duplicate.skipped, true);
    assert.equal(done.ok, true);
    assert.equal(installs, 1);
    assert.equal(reconnects, 1);

    const calls = [];
    const resolved = resolveBinaryWsl(
      { runtime: 'wsl', binary: 'dmuxai', distro: 'Debian', autoInstall: true },
      {
        execFileSync: (_cmd, args) => {
          calls.push(args);
          if (calls.length === 1) {
            return { status: 127, stdout: '', stderr: '' };
          }
          return { status: 0, stdout: '/home/me/.local/share/dmuxai/bin/dmuxai\n', stderr: '' };
        },
      }
    );
    assert.equal(resolved, '/home/me/.local/share/dmuxai/bin/dmuxai');
    assert.deepEqual(calls[1].slice(0, 3), ['-d', 'Debian', '--']);

    const asyncCalls = [];
    let releaseInstall;
    const installGate = new Promise((resolve) => { releaseInstall = resolve; });
    let hostTicked = false;
    const asyncPending = resolveBinaryWslAsync(
      { runtime: 'wsl', binary: 'dmuxai', distro: 'Debian', autoInstall: true },
      {
        execFile: (_cmd, args, options) => {
          asyncCalls.push({ args, options });
          if (asyncCalls.length === 1) {
            return Promise.resolve({ status: 127, stdout: Buffer.alloc(0), stderr: Buffer.alloc(0) });
          }
          return installGate.then(() => ({
            status: 0,
            stdout: Buffer.from('/home/me/.local/share/dmuxai/bin/dmuxai\n', 'utf8'),
            stderr: Buffer.alloc(0),
          }));
        },
      }
    );
    await Promise.resolve();
    hostTicked = true;
    releaseInstall();
    const asyncResolved = await asyncPending;
    assert.equal(hostTicked, true);
    assert.equal(asyncResolved, '/home/me/.local/share/dmuxai/bin/dmuxai');
    assert.equal(asyncCalls[0].options.encoding, 'buffer');
    assert.equal(asyncCalls[0].options.env.WSL_UTF8, '1');
    assert.match(asyncCalls[1].args[asyncCalls[1].args.length - 1], /SHA256SUMS/);

    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.match(extension, /await resolveBinaryWslAsync/);
    assert.doesNotMatch(extension, /resolveBinaryWsl\(/);

    assert.equal(shouldShowWslInstallButton('dmuxai'), true);
    assert.equal(shouldShowWslInstallButton('/home/me/bin/dmuxai'), false);
    const explicitHidden = wslOnboardingModel({
      runtime: 'wsl',
      error: 'Configured dmuxai.binary path was not found in WSL distro Debian: /home/me/bin/dmuxai.',
      distro: 'Debian',
      distros: ['Debian'],
      missingBinary: shouldShowWslInstallButton('/home/me/bin/dmuxai'),
    });
    assert.equal(explicitHidden.showInstall, false);
    const disabledStillShows = wslOnboardingModel({
      runtime: 'wsl',
      error: 'dmuxai was not found in WSL distro Debian and auto-install is disabled.',
      distro: 'Debian',
      distros: ['Debian'],
      missingBinary: shouldShowWslInstallButton('dmuxai'),
    });
    assert.equal(disabledStillShows.showInstall, true);
    await assert.rejects(() => resolveBinaryWslAsync(
      { runtime: 'wsl', binary: '/home/me/bin/dmuxai', distro: 'Debian', autoInstall: true },
      {
        execFile: async () => ({ status: 127, stdout: '', stderr: '' }),
      }
    ), /Configured dmuxai\.binary path was not found/);

    const failController = createWslInstallController({
      install: async () => {
        throw new Error('Downloaded dmuxai binary failed SHA-256 verification and was discarded.');
      },
      reconnect: async () => {
        throw new Error('should not reconnect');
      },
    });
    const failedClick = await failController.click();
    assert.equal(failedClick.ok, false);
    assert.match(failedClick.error, /SHA-256 verification/);
    assertClean(failedClick.error);
  });

  it('tc_5074_windows_drive_maps_to_mnt', () => {
    // TC-5074 / FR-5076 / FR-5008
    assert.equal(toLinuxWorkspace('C:\\Users\\me\\proj'), '/mnt/c/Users/me/proj');
    const wsl = runtimeCommand({
      runtime: 'wsl',
      workspacePath: 'C:\\Users\\me\\proj',
      binary: 'dmuxai',
      distro: 'Ubuntu-24.04',
      args: ['--web'],
    });
    assert.equal(wsl.ok, true);
    assert.equal(wsl.spec.command, 'wsl.exe');
    assert.ok(wsl.spec.args.includes('/mnt/c/Users/me/proj'));
    assert.match(wsl.notice, /\/mnt\/c/);
    assert.match(windowsDriveWslNotice('C:\\Users\\me\\proj'), /slower than the native WSL filesystem/);

    const linux = runtimeCommand({
      runtime: 'linux',
      workspacePath: '/mnt/c/Users/me/proj',
      args: ['mcp'],
    });
    assert.equal(linux.ok, false);
  });

  it('tc_5075_wsl_missing_distro_guidance', () => {
    // TC-5075 / UX-5073 / FR-5071
    const empty = resolveWslDistro({ configured: '', workspaceRefs: [] }, {
      execFileSync: () => ({ status: 0, stdout: utf16le('\r\n', true), stderr: Buffer.alloc(0) }),
    });
    assert.equal(empty.ok, false);
    assert.equal(empty.error, WSL_INSTALL_GUIDANCE);
    assert.match(empty.error, /wsl --install/);
    assertClean(empty.error);

    const missing = resolveWslDistro({ configured: '', workspaceRefs: [] }, {
      execFileSync: () => {
        const error = new Error('spawn wsl.exe ENOENT');
        error.code = 'ENOENT';
        throw error;
      },
    });
    assert.equal(missing.ok, false);
    assert.match(missing.error, /wsl --install/);
    assertClean(missing.error);

    const model = wslOnboardingModel({
      runtime: 'wsl',
      error: empty.error,
      noDistro: true,
      message: empty.error,
    });
    assert.equal(model.visible, true);
    assert.equal(model.showInstall, false);
    assert.match(model.message, /wsl --install/);
  });
});
