// state.js
// Centralized client-side state: the current folder, the names in it, the
// refresh bookkeeping, and who is looking at the page (from api/v1/me).

import { REFRESH_DEBOUNCE_MS } from './constants.js';

/** Current relative path within the uploads tree. Empty string means root. */
let currentPath = '';
let previousPath = '';

/**
 * The visitor, as reported by api/v1/me. Until it has loaded nothing is
 * allowed, so no button flashes up only to disappear again.
 */
let session = {
  principal: 'public',
  user: null,
  permissions: { upload: false, rename: false, move: false, delete: false },
  readOnly: false,
};

/** Set of names (files + dirs) present in the current directory for duplicate checks. */
const nameSet = new Set();

/** Request tracking for preventing duplicate refresh calls */
let currentRequestId = 0;
let lastRefreshTime = 0;

/** Auto-refresh callback - set by list module */
let autoRefreshCallback = null;

/**
 * Get the current relative path ('' for root).
 * @returns {string}
 */
export function getCurrentPath() {
  return currentPath;
}

/**
 * Set the current relative path. Falsy values reset to '' (root).
 * @param {string} path
 */
export function setCurrentPath(path) {
  previousPath = currentPath;
  currentPath = path || '';
}

/**
 * Check if path has changed since last call
 * @returns {boolean}
 */
export function hasPathChanged() {
  return previousPath !== currentPath;
}

/**
 * Access the Set of existing names in the current directory.
 * Note: Do not mutate it directly; prefer helper functions below.
 * @returns {Set<string>}
 */
export function existingNames() {
  return nameSet;
}

/**
 * Replace the existing names set from a listing response (array of {name}).
 * @param {Array<{name:string}>} items
 */
export function setExistingNamesFromList(items) {
  nameSet.clear();
  if (Array.isArray(items)) {
    for (const it of items) {
      if (it && typeof it.name === 'string') {
        nameSet.add(it.name);
      }
    }
  }
}

/**
 * Mark a name as present (e.g., after a successful upload).
 * @param {string} name
 */
export function markExistingName(name) {
  if (name) nameSet.add(name);
}

/**
 * Check if a name already exists in the current directory.
 * @param {string} name
 * @returns {boolean}
 */
export function hasExistingName(name) {
  return !!name && nameSet.has(name);
}

// =====================================
// REQUEST TRACKING & AUTO-REFRESH
// =====================================

/**
 * Register a callback for auto-refresh when state changes.
 * @param {Function} callback
 */
export function registerAutoRefresh(callback) {
  autoRefreshCallback = callback;
}



/**
 * Trigger state change with auto-refresh.
 * @param {string} path
 */
export function setCurrentPathWithRefresh(path) {
  const targetPath = path || '';
  
  // Only request refresh if target path is different from current state
  if (currentPath !== targetPath) {
    // Pass target path to requestRefresh instead of setting state immediately
    requestRefresh(false, targetPath);
  }
}

/**
 * Request a refresh with debouncing and request tracking.
 * @param {boolean} force - Force refresh even if debounced
 * @param {string|null} targetPath - Optional target path to fetch
 * @returns {Promise<boolean>} - True if refresh was initiated
 */
export async function requestRefresh(force = false, targetPath = null) {
  const now = Date.now();
  
  // Check time-based debouncing (only if not forced)
  if (!force && (now - lastRefreshTime < REFRESH_DEBOUNCE_MS)) {
    return false;
  }

  currentRequestId++;
  const requestId = currentRequestId;
  lastRefreshTime = now;

  try {
    if (autoRefreshCallback) {
      await autoRefreshCallback(requestId, targetPath);
    }
    return true;
  } catch (error) {
    console.warn('Auto-refresh failed:', error);
    return false;
  }
}

// =====================================
// SESSION & PERMISSIONS
// =====================================

/** What each permission lets the visitor do, for "not allowed" messages. */
const PERMISSION_VERBS = {
  upload: 'upload or create folders',
  rename: 'rename items',
  move: 'move items',
  delete: 'delete items',
};

/**
 * Store the visitor from an api/v1/me (or login) response.
 * @param {{principal: string, user: Object|null, permissions: Object, readOnly: boolean}} me
 */
export function setSession(me) {
  session = {
    principal: me.principal,
    user: me.user || null,
    permissions: { ...me.permissions },
    readOnly: !!me.readOnly,
  };
}

/** A copy of the stored visitor (see setSession). */
export function getSession() {
  return { ...session, permissions: { ...session.permissions } };
}

/** localStorage key of the admin's "show hidden items" choice. */
const SHOW_HIDDEN_STORAGE_KEY = 'nanocloud.showHidden';

/** The admin's "show hidden items" choice, kept across visits. */
let showHidden = readStoredFlag(SHOW_HIDDEN_STORAGE_KEY);

function readStoredFlag(key) {
  try {
    return localStorage.getItem(key) === '1';
  } catch {
    return false; // Storage blocked (some private modes).
  }
}

/**
 * Whether listings and searches should include hidden items (names starting
 * with a dot). Only admins can see them; for everyone else this is false.
 */
export function showHiddenItems() {
  return isAdmin() && showHidden;
}

/** Change (and remember) the admin's "show hidden items" choice. */
export function setShowHiddenItems(show) {
  showHidden = !!show;
  try {
    if (showHidden) localStorage.setItem(SHOW_HIDDEN_STORAGE_KEY, '1');
    else localStorage.removeItem(SHOW_HIDDEN_STORAGE_KEY);
  } catch {
    // Storage blocked: the choice lasts until the page is closed.
  }
}

/** Whether the visitor is an admin (who also sees hidden items). */
export function isAdmin() {
  return session.principal === 'admin';
}

/**
 * Check whether the visitor may perform an operation. The server enforces
 * the same rules; this only keeps the UI from offering what it would refuse.
 * The reasons match the server's own messages.
 * @param {string} operation - One of: 'upload', 'delete', 'rename', 'move'
 * @returns {{allowed: boolean, reason: string}}
 */
export function isOperationAllowed(operation) {
  const verb = PERMISSION_VERBS[operation];
  if (!verb) return { allowed: true, reason: '' };
  if (session.permissions[operation]) return { allowed: true, reason: '' };

  // `permissions` already has read-only mode applied (admins are exempt).
  let reason;
  if (session.readOnly && !isAdmin()) {
    reason = 'The storage is in read-only mode.';
  } else if (session.principal === 'public') {
    reason = `Log in to ${verb}.`;
  } else {
    reason = `You are not allowed to ${verb}.`;
  }
  return { allowed: false, reason };
}
