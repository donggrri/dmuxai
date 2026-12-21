'use strict';

// UX-5100 / UX-5101 / FR-5102: open the dashboard through asExternalUri so
// WSL and SSH remotes can forward the loopback port to the host browser.

const NO_DASHBOARD = 'No live DmuxAI dashboard is attached.';

function uriText(uri) {
  if (!uri) {
    return '';
  }
  if (typeof uri === 'string') {
    return uri;
  }
  if (typeof uri.toString === 'function') {
    return uri.toString();
  }
  return String(uri);
}

function errorDetail(error) {
  if (!error) {
    return 'unknown error';
  }
  if (error.message) {
    return String(error.message);
  }
  return String(error);
}

function openFailedMessage(url, error) {
  return 'Could not open the DmuxAI dashboard at ' + url + '. ' + errorDetail(error);
}

async function openDashboardExternal(options) {
  const opts = options || {};
  const url = opts.url ? String(opts.url) : '';
  const parseUri = opts.parseUri;
  const asExternalUri = opts.asExternalUri;
  const openExternal = opts.openExternal;
  const showError = typeof opts.showError === 'function' ? opts.showError : function () {};

  if (!url) {
    showError(NO_DASHBOARD);
    return { ok: false, error: NO_DASHBOARD };
  }

  let parsed;
  try {
    parsed = parseUri(url);
  } catch (error) {
    const message = openFailedMessage(url, error);
    showError(message);
    return { ok: false, error: message };
  }

  let target = parsed;
  try {
    const mapped = await asExternalUri(parsed);
    if (mapped) {
      target = mapped;
    }
  } catch (error) {
    // Local Linux can still open the original loopback URI.
    target = parsed;
  }

  try {
    const opened = await openExternal(target);
    if (opened === false) {
      const message = openFailedMessage(url, new Error('The editor did not open the dashboard URL.'));
      showError(message);
      return { ok: false, error: message, uri: uriText(target) };
    }
    return { ok: true, uri: uriText(target) };
  } catch (error) {
    const message = openFailedMessage(url, error);
    showError(message);
    return { ok: false, error: message };
  }
}

module.exports = {
  NO_DASHBOARD,
  openDashboardExternal,
  openFailedMessage,
};
