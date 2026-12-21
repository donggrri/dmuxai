'use strict';

const fs = require('fs');
const path = require('path');
const os = require('os');
const crypto = require('crypto');
const https = require('https');
const { spawnSync, execFile } = require('child_process');
const { decodeWslOutput, normalizeWslResult, wslExecOptions } = require('./wsl');

const REPO = 'donggrri/dmuxai';
const DEFAULT_RELEASE_API = 'https://api.github.com/repos/' + REPO + '/releases/latest';
const DEFAULT_RELEASE_BASE = 'https://github.com/' + REPO + '/releases/download';
const INSTALL_RELATIVE = ['.local', 'share', 'dmuxai', 'bin', 'dmuxai'];

function isPathLike(value) {
  const raw = String(value || '').trim();
  if (!raw) {
    return false;
  }
  return raw.includes('/') || raw.includes('\\') || raw.startsWith('.') || path.isAbsolute(raw);
}

function looksLikeWindowsAbs(value) {
  return /^[a-zA-Z]:[\\/]/.test(String(value || '')) || String(value || '').startsWith('\\\\');
}

function normalizeBinarySetting(value) {
  const raw = String(value == null ? 'dmuxai' : value).trim();
  return raw || 'dmuxai';
}

function linuxInstallPath(homeDir) {
  return path.posix.join(homeDir || '~', '.local', 'share', 'dmuxai', 'bin', 'dmuxai');
}

function linuxInstallPathHost(homeDir) {
  return path.join(homeDir || os.homedir(), ...INSTALL_RELATIVE);
}

function fileExists(filePath, deps) {
  const stat = (deps && deps.existsSync) || fs.existsSync;
  try {
    return stat(filePath);
  } catch (error) {
    return false;
  }
}

function isExecutable(filePath, deps) {
  const access = (deps && deps.accessSync) || fs.accessSync;
  try {
    access(filePath, fs.constants.X_OK);
    return true;
  } catch (error) {
    // On some platforms X_OK is unreliable; fall back to existence.
    try {
      return !!((deps && deps.statSync) || fs.statSync)(filePath).isFile();
    } catch (_) {
      return false;
    }
  }
}

function parseSha256Sums(text) {
  const map = new Map();
  String(text || '').split(/\r?\n/).forEach(function (line) {
    const trimmed = line.trim();
    if (!trimmed) {
      return;
    }
    const match = trimmed.match(/^([a-fA-F0-9]{64})\s{2}(.+)$/);
    if (match) {
      map.set(match[2].trim(), match[1].toLowerCase());
    }
  });
  return map;
}

function sha256Hex(buffer) {
  return crypto.createHash('sha256').update(buffer).digest('hex');
}

function pickAssetName(arch) {
  if (arch === 'x64' || arch === 'x86_64' || arch === 'amd64') {
    // Prefer musl (static) for broader Linux/WSL compatibility.
    return { gnu: 'x86_64-linux-gnu', musl: 'x86_64-linux-musl' };
  }
  return null;
}

function versionFromTag(tag) {
  return String(tag || '').trim().replace(/^v/, '');
}

function assetFileName(versionTag, flavor) {
  return 'dmuxai-' + versionFromTag(versionTag) + '-' + flavor;
}

function selectReleaseAsset(assets, tag, pick) {
  const list = Array.isArray(assets) ? assets : [];
  const preferredName = assetFileName(tag, pick.musl);
  const fallbackName = assetFileName(tag, pick.gnu);
  const exactPreferred = list.find((a) => a && a.name === preferredName);
  if (exactPreferred) return { asset: exactPreferred, expectedNames: [preferredName, fallbackName] };
  const exactFallback = list.find((a) => a && a.name === fallbackName);
  if (exactFallback) return { asset: exactFallback, expectedNames: [preferredName, fallbackName] };

  const muslRe = new RegExp('^dmuxai-.*-' + pick.musl.replace(/[.*+?^${}()|[\]\\]/g, '\\$&') + '$');
  const gnuRe = new RegExp('^dmuxai-.*-' + pick.gnu.replace(/[.*+?^${}()|[\]\\]/g, '\\$&') + '$');
  const fuzzyPreferred = list.find((a) => a && typeof a.name === 'string' && muslRe.test(a.name));
  if (fuzzyPreferred) return { asset: fuzzyPreferred, expectedNames: [preferredName, fallbackName] };
  const fuzzyFallback = list.find((a) => a && typeof a.name === 'string' && gnuRe.test(a.name));
  if (fuzzyFallback) return { asset: fuzzyFallback, expectedNames: [preferredName, fallbackName] };
  return { asset: null, expectedNames: [preferredName, fallbackName] };
}

function commandError(message, details) {
  const err = new Error(message);
  err.details = details;
  return err;
}

function installInstructions() {
  return 'Install dmuxai manually (e.g. `cargo install --git https://github.com/donggrri/dmuxai dmuxai` ' +
    'or download a release binary and set `dmuxai.binary` to its absolute path).';
}

function httpGetBuffer(url, deps, redirects) {
  const maxRedirects = 5;
  const count = redirects || 0;
  const fetchImpl = deps && deps.fetch;
  if (fetchImpl) {
    return Promise.resolve(fetchImpl(url, { redirect: 'follow', headers: { 'User-Agent': 'dmuxai-vscode' } }))
      .then(async function (res) {
        if (!res || !res.ok) {
          const status = res ? res.status : 0;
          throw commandError('Download failed (' + status + ') for ' + url + '. ' + installInstructions());
        }
        const arrayBuffer = await res.arrayBuffer();
        return Buffer.from(arrayBuffer);
      });
  }
  return new Promise(function (resolve, reject) {
    const req = https.get(url, { headers: { 'User-Agent': 'dmuxai-vscode' } }, function (res) {
      if (res.statusCode >= 300 && res.statusCode < 400 && res.headers.location) {
        res.resume();
        if (count >= maxRedirects) {
          reject(commandError('Too many redirects downloading ' + url + '. ' + installInstructions()));
          return;
        }
        const next = new URL(res.headers.location, url).toString();
        resolve(httpGetBuffer(next, deps, count + 1));
        return;
      }
      if (res.statusCode !== 200) {
        res.resume();
        reject(commandError('Download failed (' + res.statusCode + ') for ' + url + '. ' + installInstructions()));
        return;
      }
      const chunks = [];
      res.on('data', function (chunk) { chunks.push(chunk); });
      res.on('end', function () { resolve(Buffer.concat(chunks)); });
    });
    req.on('error', function (error) {
      reject(commandError('Download failed for ' + url + ': ' + error.message + '. ' + installInstructions(), error));
    });
  });
}

function findOnPath(binaryName, deps) {
  const env = (deps && deps.env) || process.env;
  const platform = (deps && deps.platform) || process.platform;
  const delimiter = path.delimiter;
  const pathValue = env.PATH || env.Path || '';
  const exts = platform === 'win32'
    ? (env.PATHEXT || '.EXE;.CMD;.BAT;.COM').split(';')
    : [''];
  const parts = pathValue.split(delimiter).filter(Boolean);
  for (const dir of parts) {
    for (const ext of exts) {
      const candidate = path.join(dir, binaryName + ext);
      if (isExecutable(candidate, deps)) {
        return path.resolve(candidate);
      }
    }
  }
  return null;
}

function resolveHome(deps) {
  const h = deps && deps.homedir;
  if (typeof h === 'function') return h();
  if (typeof h === 'string' && h) return h;
  return os.homedir();
}

function findCommonLinuxLocations(binaryName, deps) {
  const home = resolveHome(deps);
  const candidates = [
    path.join(home, '.local', 'bin', binaryName),
    path.join(home, 'bin', binaryName),
    '/usr/local/bin/' + binaryName,
    '/usr/bin/' + binaryName,
  ];
  for (const candidate of candidates) {
    if (isExecutable(candidate, deps)) {
      return path.resolve(candidate);
    }
  }
  return null;
}

function resolveExplicitPath(setting, deps) {
  const raw = String(setting || '').trim();
  if (!isPathLike(raw)) {
    return null;
  }
  const resolved = path.isAbsolute(raw) ? raw : path.resolve((deps && deps.cwd) || process.cwd(), raw);
  if (!fileExists(resolved, deps) || !isExecutable(resolved, deps)) {
    throw commandError(
      'Configured dmuxai.binary path was not found or not executable: ' + raw + '. ' + installInstructions()
    );
  }
  return resolved;
}

async function installLinuxBinary(options, deps) {
  const home = resolveHome(deps);
  const installPath = (options && options.installPath) || linuxInstallPathHost(home);
  if (isExecutable(installPath, deps)) {
    return path.resolve(installPath);
  }

  const arch = (deps && deps.arch) || process.arch;
  const pick = pickAssetName(arch);
  if (!pick) {
    throw commandError(
      'No prebuilt dmuxai binary is available for architecture "' + arch + '". ' + installInstructions()
    );
  }

  const apiUrl = (options && options.releaseApiUrl) || DEFAULT_RELEASE_API;
  const baseUrl = (options && options.releaseBaseUrl) || DEFAULT_RELEASE_BASE;
  const fetchBuffer = (deps && deps.download) || ((url) => httpGetBuffer(url, deps));

  let release;
  try {
    const releaseBuf = await fetchBuffer(apiUrl);
    release = JSON.parse(releaseBuf.toString('utf8'));
  } catch (error) {
    if (error && error.message && error.message.includes('Download failed')) {
      throw error;
    }
    throw commandError('Could not fetch dmuxai release metadata: ' + (error && error.message ? error.message : error) + '. ' + installInstructions(), error);
  }

  const tag = release && release.tag_name;
  const assets = (release && release.assets) || [];
  if (!tag) {
    throw commandError('DmuxAI release metadata missing tag_name. ' + installInstructions());
  }
  const sumsAsset = assets.find((a) => a && a.name === 'SHA256SUMS');
  if (!sumsAsset || !sumsAsset.browser_download_url) {
    throw commandError('DmuxAI release ' + tag + ' is missing SHA256SUMS; refusing to install an unverified binary. ' + installInstructions());
  }

  const selection = selectReleaseAsset(assets, tag, pick);
  const chosen = selection.asset;
  if (!chosen || !chosen.browser_download_url) {
    throw commandError(
      'No matching dmuxai asset found for ' + arch + ' in release ' + tag + ' (expected ' + selection.expectedNames[0] + ' or ' + selection.expectedNames[1] + '). ' + installInstructions()
    );
  }

  const sumsBuf = await fetchBuffer(sumsAsset.browser_download_url);
  const sums = parseSha256Sums(sumsBuf.toString('utf8'));
  const expected = sums.get(chosen.name);
  if (!expected) {
    throw commandError(
      'SHA256SUMS did not contain an entry for ' + chosen.name + '; refusing to install an unverified binary. ' + installInstructions()
    );
  }

  const binBuf = await fetchBuffer(chosen.browser_download_url);
  const actual = sha256Hex(binBuf);
  if (actual !== expected) {
    throw commandError(
      'SHA-256 mismatch for ' + chosen.name + ' (expected ' + expected + ', got ' + actual + '). Download was discarded. ' + installInstructions()
    );
  }

  const mkdir = (deps && deps.mkdirSync) || fs.mkdirSync;
  const writeFile = (deps && deps.writeFileSync) || fs.writeFileSync;
  const rename = (deps && deps.renameSync) || fs.renameSync;
  const chmod = (deps && deps.chmodSync) || fs.chmodSync;
  const unlink = (deps && deps.unlinkSync) || fs.unlinkSync;

  mkdir(path.dirname(installPath), { recursive: true });
  const tmp = installPath + '.tmp-' + process.pid + '-' + Date.now();
  try {
    writeFile(tmp, binBuf);
    chmod(tmp, 0o755);
    rename(tmp, installPath);
  } catch (error) {
    try { unlink(tmp); } catch (_) {}
    throw commandError('Failed to install dmuxai to ' + installPath + ': ' + error.message + '. ' + installInstructions(), error);
  }
  return path.resolve(installPath);
}

function quoteSh(value) {
  return "'" + String(value).replace(/'/g, "'\"'\"'") + "'";
}

function execWsl(exec, args) {
  try {
    return normalizeWslResult(exec('wsl.exe', args, wslExecOptions()));
  } catch (error) {
    return normalizeWslResult({
      status: 1,
      stdout: error && error.stdout,
      stderr: (error && error.stderr) || (error && error.message) || '',
      error,
    });
  }
}

function finishExecFile(error, stdout, stderr) {
  if (error) {
    return normalizeWslResult({
      status: typeof error.code === 'number' ? error.code : 1,
      stdout: stdout || error.stdout,
      stderr: stderr || error.stderr || error.message,
      error,
    });
  }
  return normalizeWslResult({ status: 0, stdout, stderr });
}

function execWslAsync(args, deps) {
  const options = wslExecOptions();
  if (deps && typeof deps.execFile === 'function') {
    return new Promise(function (resolve) {
      let settled = false;
      const injected = deps.execFile('wsl.exe', args, options, function (error, stdout, stderr) {
        if (!settled) {
          settled = true;
          resolve(finishExecFile(error, stdout, stderr));
        }
      });
      if (injected && typeof injected.then === 'function') {
        injected.then(function (result) {
          if (!settled) {
            settled = true;
            resolve(normalizeWslResult(result));
          }
        }, function (error) {
          if (!settled) {
            settled = true;
            resolve(finishExecFile(error, error && error.stdout, error && error.stderr));
          }
        });
      }
    });
  }
  const impl = (deps && deps.execFileImpl) || execFile;
  return new Promise(function (resolve) {
    impl('wsl.exe', args, options, function (error, stdout, stderr) {
      resolve(finishExecFile(error, stdout, stderr));
    });
  });
}

function wslExplicitPathCommand(setting) {
  return 'p=' + quoteSh(setting) + '; if [ -x "$p" ]; then printf "%s" "$p"; else exit 127; fi';
}

function wslProbeScript(setting) {
  return [
    'set -e',
    'BIN=' + quoteSh(setting),
    'if command -v "$BIN" >/dev/null 2>&1; then command -v "$BIN"; exit 0; fi',
    'for p in "$HOME/.local/bin/$BIN" "$HOME/bin/$BIN" "/usr/local/bin/$BIN" "/usr/bin/$BIN" "$HOME/.local/share/dmuxai/bin/$BIN"; do',
    '  if [ -x "$p" ]; then printf "%s" "$p"; exit 0; fi',
    'done',
    'exit 127',
  ].join('\n');
}

function wslInstallScript(setting, releaseApi, releaseBase) {
  return [
    'set -e',
    'BIN=' + quoteSh(setting),
    'REPO=' + quoteSh(REPO),
    'API=' + quoteSh(releaseApi),
    'BASE=' + quoteSh(releaseBase),
    'ARCH=$(uname -m)',
    'case "$ARCH" in x86_64|amd64) FLAVOR=x86_64-linux-musl; FALLBACK=x86_64-linux-gnu ;; *) echo "UNSUPPORTED_ARCH:$ARCH" >&2; exit 90 ;; esac',
    'INSTALL_DIR="$HOME/.local/share/dmuxai/bin"',
    'INSTALL_PATH="$INSTALL_DIR/dmuxai"',
    'if [ -x "$INSTALL_PATH" ]; then printf "%s" "$INSTALL_PATH"; exit 0; fi',
    'TMP=$(mktemp -d "${TMPDIR:-/tmp}/dmuxai-install.XXXXXX")',
    'cleanup() { rm -rf "$TMP"; }',
    'trap cleanup EXIT INT TERM',
    'download() { url="$1"; out="$2"; if command -v curl >/dev/null 2>&1; then curl -fsSL -H "User-Agent: dmuxai-vscode" "$url" -o "$out"; elif command -v wget >/dev/null 2>&1; then wget -q -O "$out" --header="User-Agent: dmuxai-vscode" "$url"; else echo "NO_DOWNLOADER" >&2; exit 91; fi; }',
    'download "$API" "$TMP/release.json"',
    'TAG=$(sed -n \'s/.*"tag_name"[[:space:]]*:[[:space:]]*"\\([^"]*\\)".*/\\1/p\' "$TMP/release.json" | head -n 1)',
    'if [ -z "$TAG" ]; then echo "NO_TAG" >&2; exit 92; fi',
    'VERSION=${TAG#v}',
    'ASSET="dmuxai-${VERSION}-${FLAVOR}"',
    'FALLBACK_ASSET="dmuxai-${VERSION}-${FALLBACK}"',
    'if grep -Fq -- "\\"$ASSET\\"" "$TMP/release.json"; then :;',
    'elif grep -Fq -- "\\"$FALLBACK_ASSET\\"" "$TMP/release.json"; then ASSET="$FALLBACK_ASSET";',
    'else ASSET=$(sed -n "s/.*\\"name\\"[[:space:]]*:[[:space:]]*\\"\\(dmuxai-[^\\"]*-${FLAVOR}\\)\\".*/\\1/p" "$TMP/release.json" | head -n 1);',
    '  if [ -z "$ASSET" ]; then ASSET=$(sed -n "s/.*\\"name\\"[[:space:]]*:[[:space:]]*\\"\\(dmuxai-[^\\"]*-${FALLBACK}\\)\\".*/\\1/p" "$TMP/release.json" | head -n 1); fi;',
    '  if [ -z "$ASSET" ]; then echo "NO_ASSET:dmuxai-${VERSION}-${FLAVOR}" >&2; exit 93; fi;',
    'fi',
    'if ! grep -Fq -- \'"SHA256SUMS"\' "$TMP/release.json"; then echo "NO_SUMS" >&2; exit 94; fi',
    'download "$BASE/$TAG/SHA256SUMS" "$TMP/SHA256SUMS"',
    'download "$BASE/$TAG/$ASSET" "$TMP/$ASSET"',
    'EXPECTED=$(awk -v a="$ASSET" \'$2==a {print tolower($1); exit}\' "$TMP/SHA256SUMS")',
    'if [ -z "$EXPECTED" ]; then echo "SUM_MISSING:$ASSET" >&2; rm -f "$TMP/$ASSET"; exit 95; fi',
    'if command -v sha256sum >/dev/null 2>&1; then ACTUAL=$(sha256sum "$TMP/$ASSET" | awk \'{print tolower($1)}\'); elif command -v shasum >/dev/null 2>&1; then ACTUAL=$(shasum -a 256 "$TMP/$ASSET" | awk \'{print tolower($1)}\'); else echo "NO_SHA256" >&2; rm -f "$TMP/$ASSET"; exit 96; fi',
    'if [ "$EXPECTED" != "$ACTUAL" ]; then echo "SUM_MISMATCH:$ASSET" >&2; rm -f "$TMP/$ASSET"; exit 97; fi',
    'mkdir -p "$INSTALL_DIR"',
    'chmod 0755 "$TMP/$ASSET"',
    'mv "$TMP/$ASSET" "$INSTALL_PATH"',
    'chmod 0755 "$INSTALL_PATH"',
    'printf "%s" "$INSTALL_PATH"',
  ].join('\n');
}

function interpretWslInstallResult(out, distro) {
  if (out.status === 0 && String(out.stdout).trim()) {
    const lines = String(out.stdout).trim().split(/\r?\n/);
    return lines[lines.length - 1].trim();
  }
  const errText = decodeWslOutput(out.stderr || out.stdout || '').trim();
  if (errText.includes('UNSUPPORTED_ARCH:')) {
    const arch = errText.split('UNSUPPORTED_ARCH:')[1].trim().split(/\s+/)[0];
    throw commandError('No prebuilt dmuxai binary is available for WSL architecture "' + arch + '". ' + installInstructions());
  }
  if (errText.includes('NO_ASSET:')) {
    throw commandError('No matching dmuxai Linux release asset was found for this WSL distro. ' + installInstructions());
  }
  if (errText.includes('NO_SUMS')) {
    throw commandError('DmuxAI release is missing SHA256SUMS; refusing to install an unverified binary. ' + installInstructions());
  }
  if (errText.includes('SUM_MISMATCH:')) {
    throw commandError('Downloaded dmuxai binary failed SHA-256 verification and was discarded. ' + installInstructions());
  }
  if (errText.includes('NO_DOWNLOADER')) {
    throw commandError('Neither curl nor wget is available inside WSL distro ' + distro + '. ' + installInstructions());
  }
  if (errText.includes('NO_SHA256')) {
    throw commandError('No sha256sum/shasum tool is available inside WSL distro ' + distro + '; cannot verify download. ' + installInstructions());
  }
  if (out.error && out.error.code === 'ENOENT') {
    throw commandError('wsl.exe was not found. Install WSL or set a Linux runtime.');
  }
  throw commandError('Could not auto-install dmuxai inside WSL distro ' + distro + (errText ? ': ' + errText : '.') + ' ' + installInstructions());
}

function shouldShowWslInstallButton(binarySetting) {
  return !isPathLike(normalizeBinarySetting(binarySetting));
}

function resolveBinaryWsl(options, deps) {
  const distro = String((options && options.distro) || '').trim();
  if (!distro) {
    throw commandError('WSL distro is not resolved. Set dmuxai.wslDistro or install a WSL distribution with `wsl --install`.');
  }
  const setting = normalizeBinarySetting(options && options.binary);
  const exec = (deps && deps.execFileSync) || spawnSync;
  const releaseApi = (options && options.releaseApiUrl) || DEFAULT_RELEASE_API;
  const releaseBase = (options && options.releaseBaseUrl) || DEFAULT_RELEASE_BASE;
  const autoInstall = options ? options.autoInstall !== false : true;

  if (isPathLike(setting)) {
    const out = execWsl(exec, ['-d', distro, '--', 'sh', '-lc', wslExplicitPathCommand(setting)]);
    if (out.status === 0 && String(out.stdout).trim()) {
      return String(out.stdout).trim();
    }
    throw commandError('Configured dmuxai.binary path was not found in WSL distro ' + distro + ': ' + setting + '. ' + installInstructions());
  }

  const probeOut = execWsl(exec, ['-d', distro, '--', 'sh', '-lc', wslProbeScript(setting)]);
  if (probeOut.status === 0 && String(probeOut.stdout).trim()) {
    return String(probeOut.stdout).trim().split(/\r?\n/).pop();
  }

  if (!autoInstall) {
    throw commandError('dmuxai was not found in WSL distro ' + distro + ' and auto-install is disabled. ' + installInstructions());
  }

  const out = execWsl(exec, ['-d', distro, '--', 'sh', '-lc', wslInstallScript(setting, releaseApi, releaseBase)]);
  return interpretWslInstallResult(out, distro);
}

async function resolveBinaryWslAsync(options, deps) {
  const distro = String((options && options.distro) || '').trim();
  if (!distro) {
    throw commandError('WSL distro is not resolved. Set dmuxai.wslDistro or install a WSL distribution with `wsl --install`.');
  }
  const setting = normalizeBinarySetting(options && options.binary);
  const releaseApi = (options && options.releaseApiUrl) || DEFAULT_RELEASE_API;
  const releaseBase = (options && options.releaseBaseUrl) || DEFAULT_RELEASE_BASE;
  const autoInstall = options ? options.autoInstall !== false : true;

  if (isPathLike(setting)) {
    const out = await execWslAsync(['-d', distro, '--', 'sh', '-lc', wslExplicitPathCommand(setting)], deps);
    if (out.status === 0 && String(out.stdout).trim()) {
      return String(out.stdout).trim();
    }
    throw commandError('Configured dmuxai.binary path was not found in WSL distro ' + distro + ': ' + setting + '. ' + installInstructions());
  }

  const probeOut = await execWslAsync(['-d', distro, '--', 'sh', '-lc', wslProbeScript(setting)], deps);
  if (probeOut.status === 0 && String(probeOut.stdout).trim()) {
    return String(probeOut.stdout).trim().split(/\r?\n/).pop();
  }

  if (!autoInstall) {
    throw commandError('dmuxai was not found in WSL distro ' + distro + ' and auto-install is disabled. ' + installInstructions());
  }

  const out = await execWslAsync(['-d', distro, '--', 'sh', '-lc', wslInstallScript(setting, releaseApi, releaseBase)], deps);
  return interpretWslInstallResult(out, distro);
}

async function resolveBinary(options, deps) {
  const opts = options || {};
  const runtime = opts.runtime || 'linux';
  const setting = normalizeBinarySetting(opts.binary);
  const autoInstall = opts.autoInstall !== false;
  const logger = (deps && deps.log) || function () {};

  if (runtime === 'wsl') {
    return resolveBinaryWsl({ ...opts, binary: setting, autoInstall }, deps);
  }

  if (runtime !== 'linux') {
    throw commandError('Native Windows is unsupported. Use WSL.');
  }

  if (isPathLike(setting)) {
    return resolveExplicitPath(setting, deps);
  }

  const pathFound = findOnPath(setting, deps);
  if (pathFound) {
    return pathFound;
  }
  const common = findCommonLinuxLocations(setting, deps);
  if (common) {
    return common;
  }

  const home = resolveHome(deps);
  const installPath = (opts && opts.installPath) || linuxInstallPathHost(home);
  if (isExecutable(installPath, deps)) {
    return path.resolve(installPath);
  }

  if (!autoInstall) {
    throw commandError('dmuxai was not found on PATH and auto-install is disabled. ' + installInstructions());
  }

  logger('dmuxai not found; downloading a verified Linux release binary...');
  return installLinuxBinary({ ...opts, installPath }, deps);
}

function createBinaryResolver(options, deps) {
  let cached = null;
  let inFlight = null;
  return {
    async resolve() {
      if (cached) {
        return cached;
      }
      if (inFlight) {
        return inFlight;
      }
      inFlight = (async () => {
        try {
          const resolved = await resolveBinary(options, deps);
          cached = resolved;
          return resolved;
        } finally {
          inFlight = null;
        }
      })();
      return inFlight;
    },
    reset() {
      cached = null;
      inFlight = null;
    },
    peek() {
      return cached;
    },
  };
}

module.exports = {
  REPO,
  DEFAULT_RELEASE_API,
  DEFAULT_RELEASE_BASE,
  INSTALL_RELATIVE,
  isPathLike,
  looksLikeWindowsAbs,
  normalizeBinarySetting,
  linuxInstallPath,
  linuxInstallPathHost,
  parseSha256Sums,
  sha256Hex,
  pickAssetName,
  versionFromTag,
  assetFileName,
  selectReleaseAsset,
  findOnPath,
  findCommonLinuxLocations,
  resolveExplicitPath,
  installLinuxBinary,
  resolveBinaryWsl,
  resolveBinaryWslAsync,
  resolveBinary,
  createBinaryResolver,
  installInstructions,
  execWsl,
  execWslAsync,
  shouldShowWslInstallButton,
};
