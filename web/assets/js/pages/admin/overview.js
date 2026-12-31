/**
 * admin/overview.js
 * The "Overview & sessions" tab: the state of the server at a glance, and
 * every active session (which can be ended one by one).
 */

import { adminOverview, adminListSessions, adminRevokeSession } from '../../api.js';
import { showSuccess } from '../../ui/toast.js';
import { confirmDialog } from '../../ui/dialog.js';
import { formatBytes } from '../../utils.js';
import { h, fill, withBusy, duration, dateTime, sessionsTable } from '../console.js';

export function init() {
  const refresh = document.getElementById('overviewRefreshBtn');
  refresh.addEventListener('click', () => withBusy(refresh, show));
  // Empty figures hold their room, so the sessions below do not jump when
  // the first answer arrives.
  fill(document.getElementById('overviewStats'),
    ['Version', 'Running for', 'Storage', 'Users', 'Active sessions', 'Unfinished uploads',
      'Thumbnails'].map(label => stat(label, '—', '\u00a0', label === 'Storage' ? 0 : null)));
}

export async function show() {
  await Promise.all([renderStats(), renderSessions()]);
}

// ------------------------------------------------------------ stats

/** Value and detail line for each state of the thumbnail helper. */
const THUMBNAILS = {
  off: ['Off', 'turned off in Access & settings'],
  idle: ['On', 'the helper is idle'],
  running: ['On', 'the helper is running'],
  paused: ['Paused', 'after repeated failures (see the server log)'],
  restartNeeded: ['Unavailable', 'restart NanoCloud to finish the update'],
};

async function renderStats() {
  const overview = await withBusy(null, adminOverview);
  if (!overview) return;
  const { disk, uploads, users } = overview;

  fill(document.getElementById('overviewStats'),
    stat('Version', `NanoCloud ${overview.version}`,
      `${overview.installType === 'docker' ? 'Docker' : 'Binary'} · ${overview.platform}`),
    stat('Running for', duration(overview.uptimeSeconds),
      `since ${dateTime(overview.startedAt)}`),
    disk
      ? stat('Storage', `${formatBytes(disk.freeBytes)} free`,
        `${formatBytes(disk.usedBytes)} of ${formatBytes(disk.totalBytes)} used`,
        disk.totalBytes ? disk.usedBytes / disk.totalBytes : null)
      : stat('Storage', 'Unknown', 'The volume cannot be measured.'),
    stat('Users', String(users.total),
      `${plural(users.admins, 'administrator')}, ${users.disabled} disabled`),
    stat('Active sessions', String(overview.activeSessions), 'signed-in browsers and devices'),
    stat('Unfinished uploads', String(uploads.count),
      uploads.count ? `reserving ${formatBytes(uploads.reservedBytes)}` : 'none in progress'),
    stat('Thumbnails', ...THUMBNAILS[overview.thumbnails.helper]),
  );
}

/** One figure: a label, the value, a detail line and an optional bar (0..1). */
function stat(label, value, detail, fraction = null) {
  return h('div', { className: 'console-stat' },
    h('div', { className: 'console-stat-label' }, label),
    h('div', { className: 'console-stat-value' }, value),
    fraction !== null && h('div', { className: 'console-stat-bar' },
      h('span', { attrs: { style: `width: ${Math.round(Math.min(fraction, 1) * 100)}%` } })),
    h('div', { className: 'console-stat-detail' }, detail),
  );
}

function plural(count, word) {
  return `${count} ${word}${count === 1 ? '' : 's'}`;
}

// ------------------------------------------------------------ sessions

async function renderSessions() {
  const sessions = await withBusy(null, adminListSessions);
  if (!sessions) return;
  fill(document.getElementById('allSessionsList'),
    sessionsTable(sessions, { showUser: true, onRevoke: revoke }));
}

async function revoke(session, button) {
  const question = session.current
    ? 'This is your own session: you will be logged out. Continue?'
    : `Sign ${session.username} out of this device?`;
  if (!(await confirmDialog(question, { confirmLabel: 'Sign out' }))) return;
  const done = await withBusy(button, () => adminRevokeSession(session.id).then(() => true));
  if (!done) return;
  if (session.current) {
    window.location.replace('login');
    return;
  }
  showSuccess('The session has ended.');
  await show();
}
