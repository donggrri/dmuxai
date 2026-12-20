'use strict';

// FR-5008 / UX-5009: Linux runs dmuxai directly. Windows runs it in WSL.

function defaultRuntime(platform) {
  return platform === 'win32' ? 'wsl' : 'linux';
}

function resolveRuntime(platform, configured) {
  const value = configured && configured !== 'auto' ? configured : defaultRuntime(platform);
  if (value === 'windows' || value === 'native') {
    return { ok: false, error: 'Native Windows is unsupported. Use WSL.' };
  }
  if (platform === 'win32' && value !== 'wsl') {
    return { ok: false, error: 'Native Windows is unsupported. Use WSL.' };
  }
  if (value !== 'linux' && value !== 'wsl') {
    return { ok: false, error: 'Runtime must be linux or wsl.' };
  }
  return { ok: true, runtime: value };
}

function settingsModel(platform, configured) {
  const runtime = resolveRuntime(platform, configured || 'auto');
  return {
    runtime: runtime.ok ? runtime.runtime : defaultRuntime(platform),
    nativeWindowsSupported: false,
    autoStart: true,
    autoRegisterMcp: true,
    openDashboard: true,
  };
}

function windowsDrivePath(workspacePath) {
  const raw = String(workspacePath || '');
  if (/^[a-zA-Z]:[\\/]/.test(raw) || raw.startsWith('\\\\')) {
    if (/^\\\\wsl\$\\/i.test(raw) || /^\\\\wsl\.localhost\\/i.test(raw)) {
      return false;
    }
    return true;
  }
  return /^\/mnt\/[a-zA-Z](\/|$)/.test(raw);
}

function toLinuxWorkspace(workspacePath) {
  const raw = String(workspacePath || '');
  const wslUnc = raw.match(/^\\\\wsl(?:\$|\.localhost)\\[^\\]+\\(.*)$/i);
  if (wslUnc) {
    return '/' + wslUnc[1].replace(/\\/g, '/');
  }
  const drive = raw.match(/^([a-zA-Z]):[\\/](.*)$/);
  if (drive) {
    return '/mnt/' + drive[1].toLowerCase() + '/' + drive[2].replace(/\\/g, '/');
  }
  return raw.replace(/\\/g, '/');
}

function refuseWorkspace(runtime, workspacePath) {
  if (!workspacePath) {
    return 'Open a folder before starting DmuxAI.';
  }
  if (windowsDrivePath(workspacePath)) {
    if (runtime === 'wsl') {
      return 'This folder is on a Windows drive. Open the project from the WSL filesystem, for example /home/<user>/project.';
    }
    if (runtime === 'linux') {
      return 'This folder is a Windows-mounted path. Open the project from a Linux filesystem path.';
    }
  }
  return null;
}

function linuxCommand(binary, args, workspacePath) {
  return {
    command: binary || 'dmuxai',
    args: args.slice(),
    cwd: workspacePath,
    env: {},
  };
}

function wslCommand(binary, args, workspacePath, distro) {
  const linuxPath = toLinuxWorkspace(workspacePath);
  return {
    command: 'wsl.exe',
    args: ['-d', distro || 'Ubuntu', '--cd', linuxPath, '--', binary || 'dmuxai'].concat(args),
    cwd: undefined,
    env: {},
  };
}

function runtimeCommand(options) {
  const runtime = options.runtime;
  const refused = refuseWorkspace(runtime, options.workspacePath);
  if (refused) {
    return { ok: false, error: refused };
  }
  const args = options.args || [];
  if (runtime === 'wsl') {
    return { ok: true, spec: wslCommand(options.binary, args, options.workspacePath, options.distro) };
  }
  return { ok: true, spec: linuxCommand(options.binary, args, toLinuxWorkspace(options.workspacePath)) };
}

module.exports = {
  defaultRuntime,
  resolveRuntime,
  settingsModel,
  windowsDrivePath,
  toLinuxWorkspace,
  refuseWorkspace,
  runtimeCommand,
};
