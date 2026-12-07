// prefs.js
// The one place display preferences are read and changed: theme, view
// mode, sort order and (for admins) hidden items.
//
// Every preference is mirrored in localStorage, under the keys the pages
// have always used. The mirror is what makes the first paint right: the
// inline anti-flash script in each page's <head> reads the theme from it
// before any module loads.
//
// For a signed-in user the server holds the real copy, so preferences
// follow the user to every browser:
//   * changes are saved to the server (batched, shortly after the last one);
//   * after login, and on every page load (`/me`), the server copy is
//     written into the mirror, and modules re-apply what changed.
// The public visitor has no account: their preferences stay in the browser.

import { savePreferences } from './api.js';
import { VIEW_MODE_STORAGE_KEY } from './constants.js';

/**
 * Each preference: its localStorage key and how its value is stored there.
 * The theme 'system' is stored as no value at all, which is what the
 * anti-flash script and older versions understand as "follow the OS".
 */
const PREFS = {
  theme: {
    key: 'nanocloud-theme',
    valid: value => value === 'light' || value === 'dark' || value === 'system',
    fallback: 'system',
    toStored: value => (value === 'system' ? null : value),
    fromStored: text => text,
  },
  viewMode: {
    key: VIEW_MODE_STORAGE_KEY,
    valid: value => value === 'grid' || value === 'list',
    fallback: null,
    toStored: value => value,
    fromStored: text => text,
  },
  sort: {
    key: 'nanocloud_sort_mode',
    valid: value => /^(name|date|size)-(asc|desc)$/.test(value),
    fallback: 'name-asc',
    toStored: value => value,
    fromStored: text => text,
  },
  showHidden: {
    key: 'nanocloud.showHidden',
    valid: value => typeof value === 'boolean',
    fallback: false,
    toStored: value => (value ? '1' : null),
    fromStored: text => text === '1',
  },
};

/** Wait this long after the last change before saving to the server. */
const SAVE_DELAY_MS = 800;

/** Whether changes go to the server too (set from `/me`). */
let signedIn = false;
/** Changes not yet sent to the server. */
let unsaved = {};
let saveTimer = null;
const listeners = new Set();

/**
 * The current value of preference `name` (see PREFS), or its fallback when
 * none was chosen. `viewMode` falls back to null: the list decides.
 */
export function getPref(name) {
  const pref = PREFS[name];
  const value = pref.fromStored(readStorage(pref.key));
  if (value === null || value === undefined || !pref.valid(value)) return pref.fallback;
  return value;
}

/** Changes a preference, here and (when signed in) on the server. */
export function setPref(name, value) {
  const pref = PREFS[name];
  if (!pref || !pref.valid(value)) return;
  if (getPref(name) === value) return;
  writeStorage(pref.key, pref.toStored(value));
  if (signedIn) {
    unsaved[name] = value;
    scheduleSave();
  }
  notify([name]);
}

/**
 * Calls `listener(changedNames)` whenever preferences change (by
 * `setPref` or from the server). Returns a function that unsubscribes.
 */
export function onPrefsChange(listener) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/**
 * Adopts the server's copy, from `/me` or a login answer. `serverPrefs` is
 * null for the public visitor (nothing to adopt, nothing to save).
 *
 * Preferences the server has overwrite the mirror. Ones it does not have
 * but this browser does (chosen before the user ever logged in, or under
 * NanoCloud 3) are sent up, so the first browser seeds the account.
 * `showHidden` is only kept for admins (the server ignores it for others).
 *
 * @param {object|null} serverPrefs
 * @param {{admin?: boolean}} [who]
 */
export function adoptServerPrefs(serverPrefs, { admin = false } = {}) {
  signedIn = !!serverPrefs;
  if (!serverPrefs) return;

  const changed = [];
  const seed = {};
  for (const [name, pref] of Object.entries(PREFS)) {
    const local = readStorage(pref.key);
    if (name in serverPrefs && pref.valid(serverPrefs[name])) {
      const stored = pref.toStored(serverPrefs[name]);
      if (local !== stored) {
        writeStorage(pref.key, stored);
        changed.push(name);
      }
    } else if (name === 'showHidden' && !admin) {
      continue;
    } else if (local !== null) {
      const value = pref.fromStored(local);
      if (pref.valid(value)) seed[name] = value;
    }
  }
  if (Object.keys(seed).length > 0) {
    Object.assign(unsaved, seed);
    scheduleSave();
  }
  if (changed.length > 0) notify(changed);
}

// ------------------------------------------------------------------ saving

function scheduleSave() {
  clearTimeout(saveTimer);
  saveTimer = setTimeout(() => flush(), SAVE_DELAY_MS);
}

/** Sends the unsaved changes now. */
function flush({ keepalive = false } = {}) {
  clearTimeout(saveTimer);
  saveTimer = null;
  if (!signedIn || Object.keys(unsaved).length === 0) return;
  const changes = unsaved;
  unsaved = {};
  savePreferences(changes, { keepalive }).catch(err => {
    // Not worth bothering the user: the choice still applies here, and the
    // next change sends it again.
    console.warn('Could not save preferences:', err);
    unsaved = { ...changes, ...unsaved };
  });
}

// A change made just before leaving the page is still saved.
window.addEventListener('pagehide', () => flush({ keepalive: true }));

// ----------------------------------------------------------------- helpers

function notify(names) {
  for (const listener of listeners) {
    try {
      listener(names);
    } catch (err) {
      console.error('Preference listener failed:', err);
    }
  }
}

// Storage can be blocked (some private modes): preferences then last
// until the page is closed, and nothing breaks.
const memory = new Map();

function readStorage(key) {
  try {
    return localStorage.getItem(key);
  } catch {
    return memory.has(key) ? memory.get(key) : null;
  }
}

function writeStorage(key, value) {
  try {
    if (value === null) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch {
    if (value === null) memory.delete(key);
    else memory.set(key, value);
  }
}
