'use strict';

function renderSidebarHtml(template, options) {
  const values = {
    cspSource: options.cspSource,
    styleUri: options.styleUri,
    scriptUri: options.scriptUri,
    fileLinksUri: options.fileLinksUri || options.scriptUri,
    gateUxUri: options.gateUxUri || options.scriptUri,
    changedFilesUri: options.changedFilesUri || options.scriptUri,
    chatMessagesUri: options.chatMessagesUri || options.scriptUri,
    chatScrollUri: options.chatScrollUri || options.scriptUri,
    markdownUri: options.markdownUri || options.scriptUri,
    composerAttachmentsUri: options.composerAttachmentsUri || options.scriptUri,
    runnersPanelUri: options.runnersPanelUri || options.scriptUri,
    workItemsUri: options.workItemsUri || options.scriptUri,
    slashPaletteUri: options.slashPaletteUri || options.scriptUri,
  };
  let html = String(template);
  for (const [key, value] of Object.entries(values)) {
    html = html.replaceAll('{{' + key + '}}', String(value));
  }
  return html;
}

module.exports = { renderSidebarHtml };
