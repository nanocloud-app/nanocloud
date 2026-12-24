// nav.js
// Deep links. The URL fragment names the open folder, one encoded segment
// per name, and optionally the file open in the viewer:
// `#/Photos/2024?view=IMG_1.jpg`. Segments are percent-encoded, so the
// first raw `?` always starts the query. Such links can be bookmarked and
// shared; the server still decides what the visitor may see.
//
// Every in-app navigation goes through navigateTo(), which adds a history
// entry, so the browser's back button (and swipe-back) goes to the previous
// folder. The viewer adds one entry when it opens (pushView) and replaces it
// while moving through the folder (replaceView). popstate is handled in
// main.js.
//
// History entries carry `{ path, view }`: the folder listed, and the full
// path of the file in the viewer (or null). The two differ in deep search,
// where the list is the search's folder and the URL names the file's own.

import { setCurrentPathWithRefresh } from './state.js';
import { joinPath, parentPath } from './utils.js';

/** Decodes `a%20b/c` → `'a b/c'`; null when the encoding is malformed. */
function decodeSegments(raw) {
  try {
    return raw.split('/').filter(Boolean).map(decodeURIComponent).join('/');
  } catch {
    return null;
  }
}

/**
 * What a fragment names: `{ folder, view }`, where `view` is the full path
 * of the file to show, or null. Anything that is not a folder link is the
 * root. v3's `#path=a/b` links are understood as well.
 */
export function parseLocation(hash = window.location.hash) {
  const root = { folder: '', view: null };
  if (hash.startsWith('#path=')) {
    return { folder: decodeSegments(hash.slice(6)) ?? '', view: null };
  }
  if (!hash.startsWith('#/')) return root;

  const [rawFolder, query = ''] = splitOnce(hash.slice(2), '?');
  const folder = decodeSegments(rawFolder);
  if (folder === null) return root;

  const name = new URLSearchParams(query).get('view');
  const single = name && !name.includes('/') && name !== '.' && name !== '..';
  return { folder, view: single ? joinPath(folder, name) : null };
}

/**
 * The fragment for a location: `{ folder: 'a b/c' }` → `#/a%20b/c`, with
 * `?view=<name>` when a file is shown. The view's own folder is the one
 * written, so the link opens the file wherever it was found.
 */
export function locationHash({ folder = '', view = null } = {}) {
  const dir = view ? parentPath(view) : folder;
  const segments = (dir || '').split('/').filter(Boolean);
  let hash = '#/' + segments.map(encodeURIComponent).join('/');
  if (view) hash += '?view=' + encodeURIComponent(view.split('/').pop());
  return hash;
}

/** The fragment for a folder: `''` → `#/`, `'a b/c'` → `#/a%20b/c`. */
export function folderHash(path) {
  return locationHash({ folder: path });
}

/** An absolute link to a folder, for copying and opening in a new tab. */
export function folderLink(path) {
  const { origin, pathname, search } = window.location;
  return `${origin}${pathname}${search}${folderHash(path)}`;
}

/** Opens a folder in this tab, adding a history entry. */
export function navigateTo(path) {
  const target = path || '';
  history.pushState({ path: target, view: null }, '', folderHash(target));
  setCurrentPathWithRefresh(target);
}

/** Points the current history entry at a folder (no new entry). */
export function replaceFolder(path) {
  const target = path || '';
  history.replaceState({ path: target, view: null }, '', folderHash(target));
}

/**
 * Adds a history entry for a file opened in the viewer over the folder
 * `path`, so Back closes the viewer.
 */
export function pushView(path, view) {
  history.pushState({ path, view, pushed: true }, '', locationHash({ folder: path, view }));
}

/** Points the viewer's history entry at another file (no new entry). */
export function replaceView(path, view) {
  const pushed = Boolean(history.state?.pushed);
  history.replaceState({ path, view, pushed }, '', locationHash({ folder: path, view }));
}

/** Points the current history entry at a folder, or a file over it. */
export function replaceLocation(path, view) {
  if (view) replaceView(path, view);
  else replaceFolder(path);
}

/**
 * Leaves the viewer's history entry for the folder `path`. An entry
 * pushView() added is left with Back, so Forward reopens the file; one the
 * page was loaded with is replaced.
 */
export function leaveView(path) {
  if (history.state?.view && history.state.pushed) {
    history.back();
  } else {
    replaceFolder(path);
  }
}

function splitOnce(text, separator) {
  const at = text.indexOf(separator);
  return at < 0 ? [text] : [text.slice(0, at), text.slice(at + 1)];
}
