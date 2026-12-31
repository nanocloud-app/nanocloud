/**
 * admin/audit.js
 * The audit log tab: who did what, newest first, one page at a time, and
 * optionally only one kind of action.
 */

import { adminAuditLog } from '../../api.js';
import { h, fill, withBusy, dateTime, cell } from '../console.js';

/** The actions the server records (see src/db/audit.rs), as shown here. */
const ACTIONS = [
  ['', 'Everything'],
  ['login.ok', 'Logins'],
  ['login.fail', 'Failed logins'],
  ['logout', 'Logouts'],
  ['password.change', 'Password changes'],
  ['password.reset', 'Password resets'],
  ['user.create', 'Users added'],
  ['user.update', 'Users changed'],
  ['user.delete', 'Users deleted'],
  ['session.revoke', 'Sessions ended'],
  ['settings.change', 'Settings changed'],
  ['fs.upload', 'Uploads'],
  ['fs.mkdir', 'Folders created'],
  ['fs.rename', 'Renames'],
  ['fs.move', 'Moves'],
  ['fs.delete', 'Deletions'],
  ['backup.create', 'Backups'],
  ['backup.restore', 'Restores'],
  ['setup', 'Setup'],
];
const LABELS = Object.fromEntries(ACTIONS.filter(([key]) => key));
const PAGE_SIZE = 100;

/** Where the next page starts (`nextBefore` of the last one), or null. */
let nextBefore = null;
let tbody = null;

export function init() {
  const select = document.getElementById('auditAction');
  for (const [value, label] of ACTIONS) select.append(h('option', { value }, label));
  select.addEventListener('change', () => show());

  const more = document.getElementById('auditMoreBtn');
  more.addEventListener('click', () => withBusy(more, loadPage));
}

/** Shows the newest entries (for the chosen action). */
export async function show() {
  nextBefore = null;
  tbody = h('tbody');
  const list = tbody;
  // Nothing is older than a list that has not loaded yet.
  document.getElementById('auditMoreBtn').hidden = true;
  // The old table stays until the new entries are here: emptying it first
  // would collapse the page and make it jump.
  await withBusy(null, loadPage);
  if (list !== tbody) return;
  fill(document.getElementById('auditList'),
    h('div', { className: 'console-table-wrap' },
      h('table', { className: 'console-table console-table-dense console-table-stack' },
        h('thead', {}, h('tr', {},
          h('th', {}, 'When'),
          h('th', {}, 'Who'),
          h('th', {}, 'What'),
          h('th', {}, 'On'),
          h('th', {}, 'Details'),
          h('th', {}, 'IP address'),
        )),
        list,
      ),
    ),
  );
}

/** Appends the next page of entries. */
async function loadPage() {
  const list = tbody;
  const action = document.getElementById('auditAction').value || undefined;
  const page = await adminAuditLog({ before: nextBefore ?? undefined, action, limit: PAGE_SIZE });
  // `show` replaced the list meanwhile: this answer belongs to the old one.
  if (list !== tbody) return;
  nextBefore = page.nextBefore ?? null;
  document.getElementById('auditMoreBtn').hidden = nextBefore === null;

  if (page.entries.length === 0 && tbody.children.length === 0) {
    tbody.append(h('tr', {}, h('td', { colSpan: 6, className: 'console-empty' }, 'No entries.')));
    return;
  }
  for (const entry of page.entries) {
    tbody.append(h('tr', {},
      cell('When', { className: 'console-nowrap' }, dateTime(entry.ts)),
      cell('Who', {}, entry.actor ?? h('em', {}, 'anonymous')),
      cell('What', {}, LABELS[entry.action] ?? entry.action),
      cell('On', { className: 'console-break' }, entry.target ?? ''),
      cell('Details', { className: 'console-break' }, describeDetail(entry.detail)),
      cell('IP address', {}, entry.ip ?? ''),
    ));
  }
}

/**
 * The detail object in a line, e.g. "role: user → admin, count: 2". An
 * `[old, new]` pair (from user changes) is shown as a change.
 */
function describeDetail(detail) {
  if (!detail || typeof detail !== 'object') return detail == null ? '' : String(detail);
  return Object.entries(detail)
    .map(([key, value]) => {
      if (Array.isArray(value) && value.length === 2) {
        return `${key}: ${brief(value[0])} → ${brief(value[1])}`;
      }
      return `${key}: ${brief(value)}`;
    })
    .join(', ');
}

/** A value in a few characters: permission sets become "upload, rename". */
function brief(value) {
  if (value && typeof value === 'object' && !Array.isArray(value)) {
    const on = Object.entries(value).filter(([, v]) => v === true).map(([k]) => k);
    const all = Object.values(value).every(v => typeof v === 'boolean');
    if (all) return on.length ? on.join(' ') : 'nothing';
    return JSON.stringify(value);
  }
  return String(value);
}
