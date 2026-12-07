// nav.js
// Folder deep links. The URL fragment names the open folder, one encoded
// segment per name: `#/Photos/2024`. Such links can be bookmarked and
// shared; the server still decides what the visitor may see.
//
// Every in-app navigation goes through navigateTo(), which adds a history
// entry, so the browser's back button (and swipe-back) goes to the previous
// folder. popstate is handled in main.js.

import { setCurrentPathWithRefresh } from './state.js';

/** The fragment for a folder: `''` → `#/`, `'a b/c'` → `#/a%20b/c`. */
export function folderHash(path) {
  const segments = (path || '').split('/').filter(Boolean);
  return '#/' + segments.map(encodeURIComponent).join('/');
}

/** An absolute link to a folder, for copying and opening in a new tab. */
export function folderLink(path) {
  const { origin, pathname, search } = window.location;
  return `${origin}${pathname}${search}${folderHash(path)}`;
}

/**
 * The folder named by a fragment (`''` for the root, or when the fragment
 * is not a folder link). v3's `#path=a/b` links are understood as well.
 */
export function pathFromHash(hash = window.location.hash) {
  let raw = '';
  if (hash.startsWith('#/')) {
    raw = hash.slice(2);
  } else if (hash.startsWith('#path=')) {
    raw = hash.slice(6);
  } else {
    return '';
  }
  try {
    return raw
      .split('/')
      .filter(Boolean)
      .map(decodeURIComponent)
      .join('/');
  } catch {
    // Malformed percent-encoding: treat as the root.
    return '';
  }
}

/** Opens a folder in this tab, adding a history entry. */
export function navigateTo(path) {
  const target = path || '';
  history.pushState({ path: target }, '', folderHash(target));
  setCurrentPathWithRefresh(target);
}

/** Points the current history entry at a folder (no new entry). */
export function replaceFolder(path) {
  const target = path || '';
  history.replaceState({ path: target }, '', folderHash(target));
}
