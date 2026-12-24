// ui/viewer/renderers/fallback.js
// Shown when the browser cannot display a file (an unsupported format, a
// damaged file, a binary named .txt): the file's icon and name, why, and
// the two ways that still work, Download and Open in new tab.

import { createFileIconElement } from '../../fileIcons.js';
import { downloadItem } from '../../itemActions.js';

const DEFAULT_MESSAGE = 'This file can\u2019t be shown in this browser.';

/**
 * @param {HTMLElement} stage
 * @param {{ item: Object, src: string, message?: string }} context
 * @returns {{ unmount: Function }}
 */
export function mount(stage, { item, src, message = DEFAULT_MESSAGE }) {
  const panel = document.createElement('div');
  panel.className = 'viewer-fallback';

  const name = document.createElement('p');
  name.className = 'viewer-fallback-name';
  name.textContent = item.name;

  const text = document.createElement('p');
  text.className = 'viewer-fallback-text';
  text.textContent = message;

  const download = document.createElement('button');
  download.type = 'button';
  download.className = 'btn btn-primary';
  download.textContent = 'Download';
  download.addEventListener('click', () => downloadItem(item));

  const open = document.createElement('a');
  open.className = 'btn btn-secondary';
  open.href = src;
  open.target = '_blank';
  open.rel = 'noopener';
  open.textContent = 'Open in new tab';

  const actions = document.createElement('div');
  actions.className = 'viewer-fallback-actions';
  actions.append(download, open);

  panel.append(createFileIconElement(item.name, 'file'), name, text, actions);
  stage.append(panel);
  return { unmount: () => panel.remove() };
}
