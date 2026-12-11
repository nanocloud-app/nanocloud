/**
 * console.js
 * Building blocks shared by the account page and the admin console:
 * a small DOM builder, time and browser descriptions, the sessions table,
 * and the page frame (theme, nav, toasts, Log out).
 *
 * Everything is built with DOM methods and `textContent`; no server value
 * is ever parsed as HTML.
 */

import { initTheme } from '../ui/theme.js';
import { initToast, showError } from '../ui/toast.js';
import { getMe, logout } from '../api.js';
import { adoptServerPrefs } from '../prefs.js';
import { initNav, renderAccountNav } from '../ui/nav.js';

// ------------------------------------------------------------ page frame

/**
 * Starts a console page: theme, toasts and the Log out button, then loads
 * the visitor (`/me`) and adopts their preferences. Resolves with `/me`.
 * (Without a session the API sends the browser to the login page.)
 */
export async function initConsolePage() {
  initTheme();
  initToast({ toastContainer: document.getElementById('toastContainer') });
  initNav();

  const logoutBtn = document.getElementById('logoutBtn');
  logoutBtn?.addEventListener('click', async () => {
    logoutBtn.disabled = true;
    try {
      await logout();
    } catch (err) {
      console.warn('Logout failed:', err);
    }
    window.location.replace('login');
  });

  const me = await getMe();
  adoptServerPrefs(me.preferences, { admin: me.principal === 'admin' });
  renderAccountNav({ user: me.user, admin: me.principal === 'admin' });
  return me;
}

/**
 * Runs `action` with `button` disabled, and shows a failure as an error
 * toast. Resolves with the action's result, or undefined if it failed.
 */
export async function withBusy(button, action) {
  if (button) button.disabled = true;
  try {
    return await action();
  } catch (err) {
    showError(err.message || String(err));
    return undefined;
  } finally {
    if (button) button.disabled = false;
  }
}

// ------------------------------------------------------------ DOM builder

/**
 * Creates an element. `props` are set as properties (`className`,
 * `type`, `onclick`, ...), except `dataset`, `attrs` (set as attributes)
 * and `hidden` handled as usual. Children may be strings, nodes, or
 * null/false (skipped), and arrays of them.
 *
 *     h('button', { className: 'btn', onclick: save }, 'Save')
 */
export function h(tag, props = {}, ...children) {
  const el = document.createElement(tag);
  for (const [key, value] of Object.entries(props || {})) {
    if (value === undefined || value === null) continue;
    if (key === 'dataset') Object.assign(el.dataset, value);
    else if (key === 'attrs') {
      for (const [name, attr] of Object.entries(value)) el.setAttribute(name, attr);
    } else el[key] = value;
  }
  appendChildren(el, children);
  return el;
}

function appendChildren(el, children) {
  for (const child of children) {
    if (child === null || child === undefined || child === false) continue;
    if (Array.isArray(child)) appendChildren(el, child);
    else el.append(child instanceof Node ? child : String(child));
  }
}

/**
 * A table cell that names its column. On small screens the table turns into
 * stacked cards (`console-table-stack`) and this label is shown above the value.
 */
export function cell(label, props, ...children) {
  return h('td', { ...props, dataset: { label } }, ...children);
}

/** Replaces the children of `el`. */
export function fill(el, ...children) {
  el.replaceChildren();
  appendChildren(el, children);
}

// ------------------------------------------------------------ formatting

/** A unix timestamp as local date and time, e.g. "7 Dec 2026, 14:03". */
export function dateTime(ts) {
  if (!ts) return '—';
  return new Date(ts * 1000).toLocaleString([], {
    year: 'numeric', month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit',
  });
}

/** How long ago a unix timestamp was, e.g. "5 min ago". */
export function timeAgo(ts) {
  if (!ts) return 'never';
  const seconds = Math.max(0, Math.round(Date.now() / 1000 - ts));
  if (seconds < 60) return 'just now';
  return `${duration(seconds)} ago`;
}

/** A length of time in seconds, roughly: "3 min", "5 h", "2 days". */
export function duration(seconds) {
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${Math.max(minutes, 1)} min`;
  const hours = Math.floor(minutes / 60);
  if (hours < 48) return `${hours} h`;
  return `${Math.floor(hours / 24)} days`;
}

/**
 * A short description of a browser from its User-Agent, e.g. "Firefox on
 * Linux". Good enough to tell one's devices apart; not a full parser.
 */
export function describeAgent(userAgent) {
  if (!userAgent) return 'Unknown device';
  const ua = userAgent;
  // Order matters: Edge and Opera also say "Chrome", Chrome says "Safari".
  const browser =
    /Edg\//.test(ua) ? 'Edge'
    : /OPR\/|Opera/.test(ua) ? 'Opera'
    : /Firefox\//.test(ua) ? 'Firefox'
    : /Chrome\/|CriOS/.test(ua) ? 'Chrome'
    : /Safari\//.test(ua) ? 'Safari'
    : /curl\//.test(ua) ? 'curl'
    : null;
  const system =
    /Android/.test(ua) ? 'Android'
    : /iPhone|iPad|iPod/.test(ua) ? 'iOS'
    : /Windows/.test(ua) ? 'Windows'
    : /Mac OS X|Macintosh/.test(ua) ? 'macOS'
    : /Linux/.test(ua) ? 'Linux'
    : null;
  if (browser && system) return `${browser} on ${system}`;
  return browser || system || ua.slice(0, 40);
}

// ------------------------------------------------------------ sessions

/**
 * A table of sessions (from `/me/sessions` or `/admin/sessions`), each
 * with a Sign out button that calls `onRevoke(session, button)`.
 * `showUser` adds a column with the account name.
 */
export function sessionsTable(sessions, { showUser = false, onRevoke }) {
  if (sessions.length === 0) {
    return h('p', { className: 'console-empty' }, 'No active sessions.');
  }
  const rows = sessions.map(session => {
    const revokeBtn = h('button', {
      type: 'button',
      className: 'btn btn-secondary btn-sm',
      textContent: session.current ? 'Sign out' : 'Revoke',
      title: session.current ? 'Sign out of this browser' : 'Sign this device out',
    });
    revokeBtn.addEventListener('click', () => onRevoke(session, revokeBtn));
    return h('tr', {},
      showUser && cell('User', {}, session.username),
      cell('Device', {},
        h('span', { title: session.userAgent || '' }, describeAgent(session.userAgent)),
        session.current && h('span', { className: 'console-badge console-badge-info' }, 'This browser'),
      ),
      cell('IP address', {}, session.ip || '—'),
      cell('Signed in', { title: dateTime(session.createdAt) }, timeAgo(session.createdAt)),
      cell('Last active', { title: dateTime(session.lastSeenAt) }, timeAgo(session.lastSeenAt)),
      h('td', { className: 'console-actions' }, revokeBtn),
    );
  });
  return h('div', { className: 'console-table-wrap' },
    h('table', { className: 'console-table console-table-stack' },
      h('thead', {}, h('tr', {},
        showUser && h('th', {}, 'User'),
        h('th', {}, 'Device'),
        h('th', {}, 'IP address'),
        h('th', {}, 'Signed in'),
        h('th', {}, 'Last active'),
        h('th', {}, h('span', { className: 'sr-only' }, 'Actions')),
      )),
      h('tbody', {}, rows),
    ),
  );
}
