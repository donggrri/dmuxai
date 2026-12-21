'use strict';

// NFR-5070 / FR-5071 / UX-5072 / UX-5073: decode wsl.exe output and resolve the distro.

const { spawnSync } = require('child_process');

const WSL_INSTALL_GUIDANCE =
  'No WSL distribution is installed. Install WSL with `wsl --install`, then reopen this folder.';
const WSL_MISSING_GUIDANCE =
  'wsl.exe was not found. Install WSL with `wsl --install`, then reopen this folder.';
const DOCKER_INTERNAL = /^(docker-desktop|docker-desktop-data)$/i;

function stripNulsAndBom(text) {
  return String(text || '').replace(/^\uFEFF/, '').replace(/\u0000/g, '');
}

function hasUtf16LeBom(buf) {
  return Boolean(buf && buf.length >= 2 && buf[0] === 0xff && buf[1] === 0xfe);
}

function looksLikeUtf16Le(buf) {
  if (!buf || buf.length < 2) {
    return false;
  }
  if (hasUtf16LeBom(buf)) {
    return true;
  }
  if (buf.length >= 4 && buf.length % 2 === 0) {
    let nuls = 0;
    const sample = Math.min(buf.length, 64);
    for (let i = 0; i < sample; i += 1) {
      if (buf[i] === 0) {
        nuls += 1;
      }
    }
    if (nuls / sample >= 0.2) {
      return true;
    }
    let oddNuls = 0;
    let pairs = 0;
    for (let i = 0; i + 1 < sample; i += 2) {
      pairs += 1;
      if (buf[i + 1] === 0) {
        oddNuls += 1;
      }
    }
    if (pairs >= 2 && oddNuls / pairs >= 0.6) {
      return true;
    }
  }
  return false;
}

function decodeUtf8Strict(buf) {
  return new TextDecoder('utf-8', { fatal: true }).decode(buf);
}

function decodeWslOutput(value) {
  if (value == null) {
    return '';
  }
  if (typeof value === 'string') {
    return stripNulsAndBom(value);
  }
  const buf = Buffer.isBuffer(value) ? value : Buffer.from(value);
  if (!buf.length) {
    return '';
  }
  if (looksLikeUtf16Le(buf)) {
    return stripNulsAndBom(buf.toString('utf16le'));
  }
  try {
    return stripNulsAndBom(decodeUtf8Strict(buf));
  } catch (_) {
    if (buf.length >= 2 && buf.length % 2 === 0) {
      return stripNulsAndBom(buf.toString('utf16le'));
    }
    return stripNulsAndBom(buf.toString('utf8'));
  }
}

function wslExecOptions(extra) {
  const env = Object.assign({}, process.env, { WSL_UTF8: '1' }, extra && extra.env);
  return Object.assign({
    encoding: 'buffer',
    windowsHide: true,
    env,
  }, extra || {}, { encoding: 'buffer', env });
}

function normalizeWslResult(result) {
  const raw = result || {};
  const status = typeof raw.status === 'number' ? raw.status : (raw.error ? 1 : 0);
  return {
    status,
    stdout: decodeWslOutput(raw.stdout),
    stderr: decodeWslOutput(raw.stderr),
    error: raw.error,
  };
}

function runWsl(args, deps) {
  const exec = (deps && (deps.execFileSync || deps.spawnSync)) || spawnSync;
  try {
    return normalizeWslResult(exec('wsl.exe', args, wslExecOptions(deps && deps.execOptions)));
  } catch (error) {
    return {
      status: 1,
      stdout: decodeWslOutput(error && error.stdout),
      stderr: decodeWslOutput((error && error.stderr) || (error && error.message) || ''),
      error,
    };
  }
}

function distroFromWorkspaceRef(value) {
  const raw = String(value || '');
  if (!raw) {
    return '';
  }
  let decoded = raw;
  try {
    decoded = decodeURIComponent(raw);
  } catch (_) {
    decoded = raw;
  }
  const remote = decoded.match(/vscode-remote:\/\/wsl\+([^/\\]+)/i);
  if (remote) {
    return remote[1];
  }
  const unc = raw.match(/^\\\\wsl(?:\$|\.localhost)\\([^\\]+)/i)
    || decoded.match(/^\/\/wsl(?:\$|\.localhost)\/([^/]+)/i);
  if (unc) {
    return unc[1];
  }
  return '';
}

function parseWslDistroList(text) {
  return decodeWslOutput(text)
    .split(/\r?\n/)
    .map(function (line) { return line.replace(/\0/g, '').trim(); })
    .filter(Boolean);
}

function isDockerInternalDistro(name) {
  return DOCKER_INTERNAL.test(String(name || '').trim());
}

function usableDistros(list) {
  const names = Array.isArray(list) ? list : [];
  const usable = names.filter(function (name) { return !isDockerInternalDistro(name); });
  return usable.length ? usable : names.slice();
}

function configuredDistro(value) {
  return String(value == null ? '' : value).trim();
}

function listWslDistros(deps) {
  const listed = runWsl(['-l', '-q'], deps);
  if (listed.error && listed.error.code === 'ENOENT') {
    return { ok: false, missingWsl: true, distros: [], error: WSL_MISSING_GUIDANCE };
  }
  if (listed.status !== 0 && !listed.stdout) {
    const detail = listed.stderr || listed.stdout;
    if (/ENOENT|not found/i.test(String((listed.error && listed.error.message) || detail))) {
      return { ok: false, missingWsl: true, distros: [], error: WSL_MISSING_GUIDANCE };
    }
    return {
      ok: false,
      distros: [],
      error: detail || WSL_INSTALL_GUIDANCE,
    };
  }
  return { ok: true, distros: parseWslDistroList(listed.stdout), error: '' };
}

function resolveWslDistro(options, deps) {
  const opts = options || {};
  const explicit = configuredDistro(opts.configured);
  const listed = opts.skipList ? { ok: true, distros: opts.distros || [] } : listWslDistros(deps);
  const distros = listed.ok ? listed.distros : (opts.distros || []);
  if (explicit) {
    return {
      ok: true,
      distro: explicit,
      source: 'setting',
      distros: distros.length ? distros : [explicit],
    };
  }
  const refs = opts.workspaceRefs || [];
  for (let i = 0; i < refs.length; i += 1) {
    const inferred = distroFromWorkspaceRef(refs[i]);
    if (inferred) {
      return {
        ok: true,
        distro: inferred,
        source: 'workspace',
        distros: distros.length ? distros : [inferred],
      };
    }
  }
  if (!listed.ok) {
    return {
      ok: false,
      distro: '',
      distros: [],
      error: listed.error || WSL_INSTALL_GUIDANCE,
      missingWsl: Boolean(listed.missingWsl),
    };
  }
  const usable = usableDistros(listed.distros);
  if (!usable.length) {
    return {
      ok: false,
      distro: '',
      distros: [],
      error: WSL_INSTALL_GUIDANCE,
      empty: true,
    };
  }
  return {
    ok: true,
    distro: usable[0],
    source: 'wsl-list',
    distros: listed.distros,
  };
}

function persistWslDistroSelection(chosen, distros) {
  const name = configuredDistro(chosen);
  if (!name) {
    return { ok: false, error: 'WSL distro is missing.' };
  }
  const allowed = Array.isArray(distros) ? distros : [];
  if (allowed.length && allowed.indexOf(name) === -1) {
    return { ok: false, error: 'Unknown WSL distro: ' + name };
  }
  return { ok: true, key: 'wslDistro', value: name };
}

function wslOnboardingModel(options) {
  const opts = options || {};
  if (opts.runtime !== 'wsl') {
    return { visible: false };
  }
  const distros = usableDistros(opts.distros || []);
  const distro = configuredDistro(opts.distro);
  const installing = Boolean(opts.installing);
  const missingBinary = Boolean(opts.missingBinary);
  const noDistro = Boolean(opts.noDistro);
  const visible = Boolean(opts.error || missingBinary || noDistro || installing || distros.length > 1);
  if (!visible && !missingBinary && !noDistro) {
    return { visible: false };
  }
  return {
    visible: true,
    message: String(opts.message || opts.error || ''),
    distro: distro,
    distroLabel: distro ? ('WSL distro: ' + distro) : '',
    distros: distros,
    showDropdown: distros.length > 1,
    showInstall: missingBinary && !noDistro,
    installLabel: 'Install dmuxai in WSL',
    installing: installing,
    installDisabled: installing,
    status: installing ? 'Installing dmuxai in WSL...' : String(opts.status || ''),
  };
}

function isMissingWslBinaryError(message) {
  return /was not found in WSL|auto-install is disabled|Could not auto-install dmuxai inside WSL|dmuxai was not found/i
    .test(String(message || ''));
}

function createWslInstallController(deps) {
  let installing = false;
  return {
    isInstalling: function () {
      return installing;
    },
    async click() {
      if (installing) {
        return { ok: false, skipped: true };
      }
      installing = true;
      try {
        const binary = await deps.install();
        await deps.reconnect();
        return { ok: true, binary: binary };
      } catch (error) {
        return { ok: false, error: error && error.message ? error.message : String(error) };
      } finally {
        installing = false;
      }
    },
  };
}

module.exports = {
  WSL_INSTALL_GUIDANCE,
  WSL_MISSING_GUIDANCE,
  decodeWslOutput,
  looksLikeUtf16Le,
  wslExecOptions,
  normalizeWslResult,
  runWsl,
  distroFromWorkspaceRef,
  parseWslDistroList,
  isDockerInternalDistro,
  usableDistros,
  configuredDistro,
  listWslDistros,
  resolveWslDistro,
  persistWslDistroSelection,
  wslOnboardingModel,
  isMissingWslBinaryError,
  createWslInstallController,
};
