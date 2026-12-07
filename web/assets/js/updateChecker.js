/**
 * updateChecker.js
 * The "Version & updates" section of the Info dialog.
 *
 * Everybody sees the running version. Admins also see whether a newer
 * release exists: the server asks GitHub only when this dialog is opened,
 * and keeps the answer for an hour. Nothing is installed from the browser;
 * the section says how to update on the host — `nanocloud update` for a
 * binary install, pulling a new image for Docker.
 *
 * All text from the server is set with textContent, never parsed as HTML.
 */

import { getInfo, getUpdateInfo } from './api.js';
import { isAdmin } from './state.js';

/** Commands shown for each install type. */
const UPDATE_COMMANDS = {
  binary: 'nanocloud update',
  docker: 'docker compose pull && docker compose up -d',
};

/** Set while a check runs, so reopening the dialog does not start another. */
let pending = null;

/**
 * Fills `container` with the section. Called every time the dialog opens:
 * the version is read once, the update status (admins only) each time,
 * which is cheap because the server caches it.
 */
export async function renderUpdateSection(container) {
  if (pending) return pending;
  pending = render(container).finally(() => {
    pending = null;
  });
  return pending;
}

async function render(container) {
  const status = el('div', 'update-status');
  const version = el('span', 'update-value', '…');
  container.replaceChildren(
    el('h3', 'info-section-title', '🔄 Version & updates'),
    el('div', 'update-info',
      el('div', 'update-version', el('span', 'update-label', 'Running version'), version),
      status,
    ),
  );

  try {
    const info = await getInfo();
    version.textContent = `${info.version} (${info.installType}, ${info.platform})`;
  } catch (error) {
    version.textContent = 'unknown';
    console.warn('Could not read the version:', error);
  }

  if (!isAdmin()) {
    status.remove();
    return;
  }

  status.replaceChildren(
    el('div', 'update-checking', el('div', 'loading-spinner'), el('span', '', 'Checking for updates…')),
  );
  try {
    status.replaceChildren(describe(await getUpdateInfo()));
  } catch (error) {
    status.replaceChildren(failed(error.message));
  }
}

/** The box for one answer of `GET /info/update`. */
function describe(update) {
  switch (update.status) {
    case 'available':
      return available(update);
    case 'upToDate':
      return el('div', 'update-current',
        el('span', 'success-icon', '✓'),
        el('span', 'success-text', 'NanoCloud is up to date.'),
      );
    case 'disabled': {
      const link = el('a', '', 'Access & settings');
      link.href = 'admin#settings';
      return el('p', 'update-status-text',
        'Checking for updates is turned off. It can be turned on in ', link, '.');
    }
    default:
      return failed(update.error || 'unknown error');
  }
}

function available(update) {
  const { latest } = update;
  const command = UPDATE_COMMANDS[update.installType] ?? UPDATE_COMMANDS.binary;
  const how = update.installType === 'docker'
    ? 'Pull the new image on the server:'
    : 'Run this on the server to install it:';

  const details = el('div', 'update-details',
    el('div', 'update-version-info',
      el('strong', '', `NanoCloud ${latest.version} is available`),
      el('div', 'version-comparison', `${update.currentVersion} → ${latest.version}`),
    ),
    el('p', 'update-how', how),
    el('code', 'update-command', command),
  );

  const links = el('p', 'update-links');
  if (latest.publishedAt) {
    links.append(`Released ${new Date(latest.publishedAt).toLocaleDateString()}. `);
  }
  if (isWebUrl(latest.url)) {
    const notes = el('a', '', 'Release notes');
    notes.href = latest.url;
    notes.target = '_blank';
    notes.rel = 'noopener noreferrer';
    links.append(notes);
  }
  if (links.childNodes.length) details.append(links);

  if (latest.notes) {
    details.append(el('details', 'release-notes',
      el('summary', '', 'What is new'),
      el('div', 'release-notes-content', latest.notes),
    ));
  }
  return el('div', 'update-available', el('span', 'update-icon', '🎉'), details);
}

function failed(message) {
  return el('div', 'update-error',
    el('span', 'error-icon', '✗'),
    el('span', 'error-text', `Could not check for updates: ${message}`),
  );
}

/** Only http(s) links are followed (never `javascript:` and the like). */
function isWebUrl(url) {
  try {
    return ['https:', 'http:'].includes(new URL(url).protocol);
  } catch {
    return false;
  }
}

/** An element with a class and children (strings become text). */
function el(tag, className, ...children) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  node.append(...children);
  return node;
}
