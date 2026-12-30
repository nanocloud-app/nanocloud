// state.js
// Centralized client-side state: the current folder, the names in it, the
// list as shown, the refresh bookkeeping, who is looking at the page (from
// api/v1/me), and which optional features are on (from api/v1/info).

import { REFRESH_DEBOUNCE_MS } from './constants.js';
import { getPref, setPref } from './prefs.js';

/** Current relative path within the uploads tree. Empty string means root. */
let currentPath = '';
let previousPath = '';

/** The folder of the newest listing still loading, or null. */
let loadingPath = null;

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

/** Whether the server makes thumbnails; off until api/v1/info has said so. */
let thumbnails = false;

/** Set of names (files + dirs) present in the current directory for duplicate checks. */
const nameSet = new Set();

/**
 * The list as shown: the current folder after filter and sort, or the deep
 * search results. Published by the list on every render.
 */
let visibleItems = [];
const visibleItemsListeners = new Set();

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
 * Record the folder whose listing is loading (null once the newest load
 * is done). Called by the list.
 * @param {string|null} path
 */
export function setLoadingPath(path) {
  loadingPath = path;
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

/** Store `capabilities.thumbnails` from api/v1/info. */
export function setThumbnailsEnabled(enabled) {
  thumbnails = !!enabled;
}

/** Whether the grid view shows thumbnails. */
export function thumbnailsEnabled() {
  return thumbnails;
}

// =====================================
// THE LIST AS SHOWN
// =====================================

/**
 * An item's id in the list and in the selection: its name in a folder,
 * its full path in deep search results.
 * @param {{name: string, fullPath?: string}} item
 */
export function itemId(item) {
  return item.fullPath || item.name;
}

/**
 * Replace the items shown (in display order) and tell the listeners.
 * @param {Array<Object>} items
 */
export function setVisibleItems(items) {
  visibleItems = items || [];
  for (const listener of visibleItemsListeners) listener(visibleItems);
}

/** The items shown, in display order. Do not mutate. */
export function getVisibleItems() {
  return visibleItems;
}

/** The shown item with this id (see itemId), or null. */
export function findVisibleItem(id) {
  return visibleItems.find(item => itemId(item) === id) || null;
}

/**
 * Call `listener(items)` whenever the items shown change.
 * @returns {Function} Stops the calls.
 */
export function onVisibleItemsChange(listener) {
  visibleItemsListeners.add(listener);
  return () => visibleItemsListeners.delete(listener);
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

  // Only if the list isn't showing or loading that folder already. The
  // folder loading counts: Back pressed before a new folder has arrived
  // returns to the folder still shown, which must be listed again so that
  // the late answer is dropped.
  if ((loadingPath ?? currentPath) !== targetPath) {
    // Forced: the debounce is for background refreshes. A navigation must
    // never be dropped, however soon it follows the last one (two quick
    // Backs); the list ignores answers that arrive after a newer request.
    requestRefresh(true, targetPath);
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

/**
 * Whether listings and searches should include hidden items (names starting
 * with a dot). Only admins can see them; for everyone else this is false.
 */
export function showHiddenItems() {
  return isAdmin() && getPref('showHidden');
}

/** Change (and remember, see prefs.js) the admin's "show hidden items" choice. */
export function setShowHiddenItems(show) {
  setPref('showHidden', !!show);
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
