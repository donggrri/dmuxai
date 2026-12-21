'use strict';

// FR-5092 / INT-5093 / NFR-5094 / BR-5096: host validation, Linux/WSL writes, prune.

const crypto = require('crypto');
const fs = require('fs');
const path = require('path');
const { spawnSync } = require('child_process');
const { toLinuxWorkspace } = require('./runtime');
const composer = require('../media/composerAttachments');

const STALE_MS = 24 * 60 * 60 * 1000;
const STATE_GITIGNORE = '*\n';

function attachmentsDir(workspaceRoot, posix) {
  return posix
    ? path.posix.join(workspaceRoot, '.dmuxai', 'attachments')
    : path.join(workspaceRoot, '.dmuxai', 'attachments');
}

function stateDir(workspaceRoot, posix) {
  return posix
    ? path.posix.join(workspaceRoot, '.dmuxai')
    : path.join(workspaceRoot, '.dmuxai');
}

function generateAttachmentName(ext) {
  return 'web-' + crypto.randomUUID().replace(/-/g, '') + '.' + ext;
}

function isValidAttachmentName(name) {
  return /^web-[0-9a-f]{32}\.(png|jpg|jpeg|gif|webp)$/.test(String(name || ''));
}

function decodePayloadBytes(item) {
  if (!item) {
    return new Uint8Array(0);
  }
  if (item.bytes instanceof Uint8Array) {
    return item.bytes;
  }
  if (Array.isArray(item.bytes)) {
    return Uint8Array.from(item.bytes);
  }
  if (typeof item.base64 === 'string' && item.base64) {
    return Uint8Array.from(Buffer.from(item.base64, 'base64'));
  }
  if (typeof item.dataUrl === 'string' && item.dataUrl.indexOf('base64,') >= 0) {
    const raw = item.dataUrl.slice(item.dataUrl.indexOf('base64,') + 7);
    return Uint8Array.from(Buffer.from(raw, 'base64'));
  }
  return new Uint8Array(0);
}

function validateHostAttachment(item) {
  return composer.validateImage({
    mime: item && item.mime,
    name: item && item.name,
    bytes: decodePayloadBytes(item),
  });
}

function linuxAttachmentPath(linuxWorkspace, name) {
  return path.posix.join(toLinuxWorkspace(linuxWorkspace), '.dmuxai', 'attachments', name);
}

function ensureLinuxStateDir(workspaceRoot) {
  const dir = stateDir(workspaceRoot, false);
  fs.mkdirSync(dir, { recursive: true });
  const ignore = path.join(dir, '.gitignore');
  if (!fs.existsSync(ignore)) {
    fs.writeFileSync(ignore, STATE_GITIGNORE);
  }
  fs.mkdirSync(attachmentsDir(workspaceRoot, false), { recursive: true });
}

function defaultWsl(distro, args, input) {
  const result = spawnSync('wsl.exe', ['-d', distro || 'Ubuntu', '--'].concat(args), {
    input: input,
    encoding: input ? null : 'utf8',
    maxBuffer: composer.MAX_IMAGE_BYTES + 1024 * 1024,
  });
  if (result.error) {
    throw result.error;
  }
  if (result.status !== 0) {
    const err = result.stderr ? result.stderr.toString('utf8') : 'WSL command failed.';
    throw new Error(err.trim() || 'WSL command failed.');
  }
  return result.stdout;
}

function ensureWslStateDir(linuxWorkspace, distro, wsl) {
  const run = wsl || defaultWsl;
  const linuxRoot = toLinuxWorkspace(linuxWorkspace);
  const dir = attachmentsDir(linuxRoot, true);
  const ignore = path.posix.join(stateDir(linuxRoot, true), '.gitignore');
  run(distro, ['mkdir', '-p', dir]);
  run(distro, ['sh', '-c', 'test -f "$1" || printf "*\\n" > "$1"', '--', ignore]);
}

function writeLinuxAttachment(workspaceRoot, validated) {
  ensureLinuxStateDir(workspaceRoot);
  const name = generateAttachmentName(validated.ext);
  const dest = path.join(attachmentsDir(workspaceRoot, false), name);
  fs.writeFileSync(dest, Buffer.from(validated.bytes));
  return {
    name: name,
    path: dest,
    linuxPath: dest,
    mime: validated.mime,
    bytes: validated.size,
  };
}

function writeWslAttachment(options) {
  const linuxRoot = toLinuxWorkspace(options.linuxWorkspace || options.workspaceRoot);
  const distro = options.distro || 'Ubuntu';
  const wsl = options.wsl || defaultWsl;
  ensureWslStateDir(linuxRoot, distro, wsl);
  const name = generateAttachmentName(options.validated.ext);
  const linuxPath = linuxAttachmentPath(linuxRoot, name);
  wsl(distro, ['tee', linuxPath], Buffer.from(options.validated.bytes));
  return {
    name: name,
    path: linuxPath,
    linuxPath: linuxPath,
    mime: options.validated.mime,
    bytes: options.validated.size,
  };
}

function pruneLinuxAttachments(workspaceRoot, now, maxAgeMs) {
  const dir = attachmentsDir(workspaceRoot, false);
  if (!fs.existsSync(dir)) {
    return [];
  }
  const cutoff = (now || Date.now()) - (maxAgeMs || STALE_MS);
  const removed = [];
  fs.readdirSync(dir).forEach(function (name) {
    if (!isValidAttachmentName(name) && !/^(web|clip|attach)-/.test(name)) {
      return;
    }
    const file = path.join(dir, name);
    let stat;
    try {
      stat = fs.lstatSync(file);
    } catch (error) {
      return;
    }
    if (!stat.isFile() || stat.mtimeMs > cutoff) {
      return;
    }
    fs.unlinkSync(file);
    removed.push(name);
  });
  return removed;
}

function pruneWslAttachments(options) {
  const linuxRoot = toLinuxWorkspace(options.linuxWorkspace || options.workspaceRoot);
  const dir = attachmentsDir(linuxRoot, true);
  const wsl = options.wsl || defaultWsl;
  const minutes = Math.max(1, Math.round((options.maxAgeMs || STALE_MS) / 60000));
  try {
    wsl(options.distro || 'Ubuntu', [
      'find',
      dir,
      '-type',
      'f',
      '-mmin',
      '+' + minutes,
      '-delete',
    ]);
  } catch (error) {
    return { ok: false, error: error.message };
  }
  return { ok: true };
}

function pruneAttachments(options) {
  try {
    if (options.runtime === 'wsl') {
      return pruneWslAttachments(options);
    }
    return { ok: true, removed: pruneLinuxAttachments(options.workspaceRoot, options.now, options.maxAgeMs) };
  } catch (error) {
    return { ok: false, error: error.message };
  }
}

function deliverAttachments(options) {
  const items = Array.isArray(options.items) ? options.items : [];
  if (items.length > composer.MAX_ATTACHMENTS) {
    return { ok: false, error: composer.ERROR_COUNT };
  }
  const written = [];
  for (let i = 0; i < items.length; i += 1) {
    const validated = validateHostAttachment(items[i]);
    if (!validated.ok) {
      return { ok: false, error: validated.error };
    }
    try {
      const saved = options.runtime === 'wsl'
        ? writeWslAttachment({
          workspaceRoot: options.workspaceRoot,
          linuxWorkspace: options.linuxWorkspace,
          distro: options.distro,
          wsl: options.wsl,
          validated: validated,
        })
        : writeLinuxAttachment(options.workspaceRoot, validated);
      written.push(saved);
    } catch (error) {
      return { ok: false, error: error && error.message ? error.message : String(error) };
    }
  }
  pruneAttachments(options);
  return {
    ok: true,
    names: written.map(function (item) { return item.name; }),
    paths: written.map(function (item) { return item.linuxPath; }),
    files: written,
  };
}

module.exports = {
  STALE_MS,
  attachmentsDir,
  generateAttachmentName,
  isValidAttachmentName,
  decodePayloadBytes,
  validateHostAttachment,
  linuxAttachmentPath,
  writeLinuxAttachment,
  writeWslAttachment,
  pruneLinuxAttachments,
  pruneAttachments,
  deliverAttachments,
  defaultWsl,
};
