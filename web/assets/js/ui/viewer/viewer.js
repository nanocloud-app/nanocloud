// ui/viewer/viewer.js
// The file viewer: one overlay over the list that shows a file and moves
// through the viewable files of the list as shown (the gallery).
//
// It owns
// - the gallery and the position in it, kept in step with the list
//   (state.js visible items): a refresh keeps the file shown, a file gone
//   from the list gives way to the one now at its place, an empty gallery
//   closes the viewer;
// - the history entry (nav.js): opening adds one, moving replaces it,
//   closing leaves it, Back closes;
// - the keyboard while open (a key layer, see inputHandlers.js), the
//   pointer gestures, and focus;
// - the bar's file actions (itemActions.js), following what they did: a
//   renamed file stays shown under its new name, a deleted or moved one
//   gives way to the next;
// - choosing and mounting the renderer for each file, and preloading the
//   images next to it.
//
// Loaded on demand through launcher.js, which the rest of the page uses.

import { getCurrentPath, getVisibleItems, onVisibleItemsChange } from '../../state.js';
import { contentUrl } from '../../api.js';
import { viewerKind } from '../../fileTypes.js';
import { pushView, replaceView, leaveView, replaceFolder } from '../../nav.js';
import {
  itemPath, downloadItem, openInNewTab, shareSelectedItem,
  renameSelectedItem, moveSelectedItems, deleteSelectedItems,
} from '../itemActions.js';
import { pushKeyLayer, popKeyLayer } from '../inputHandlers.js';
import { rememberFocus, restoreFocus } from '../modal.js';
import { showError } from '../toast.js';
import { RENDERERS, canView } from './launcher.js';
import { createToolbar } from './toolbar.js';
import { attachGestures } from './gestures.js';
import * as fallback from './renderers/fallback.js';

/** What the viewer covers: made inert while it is open. */
const BACKGROUND = '.site-header, .container, .selection-bar, #fabUpload, .upload-section';

/** Idle time after which the bar hides on short screens (see viewer.css). */
const CHROME_IDLE_MS = 3000;

/** Kinds whose bar may hide: there is nothing to read or press in them. */
const IMMERSIVE_KINDS = new Set(['image', 'video']);

/**
 * The bar's actions (`data-action` in index.html) on the file shown.
 * Rename, move and delete resolve with what happened, or null.
 */
const ACTIONS = {
  download: item => downloadItem(item),
  open: item => openInNewTab(item),
  share: item => shareSelectedItem(item),
  rename: item => renameSelectedItem(item),
  move: item => moveSelectedItems([item]),
  delete: item => deleteSelectedItems([item]),
};

/**
 * The open viewer, or null.
 * @type {null | {
 *   path: string, gallery: Object[], index: number, view: string|null,
 *   opener: Element|null,
 *   listeners: AbortController, toolbar: Object, layer: Object,
 *   stopSync: Function, shown: Object|null, mounted: Object[],
 *   preloads: Map<string, {release: Function}>, idleTimer: number,
 *   acting: boolean, deferred: Object[]|null,
 *   renamed: {from: string, to: string}|null
 * }}
 * `view` is the full path of the file shown: kept apart from the item, which
 * a deep search rename or move changes in place.
 */
let session = null;

const root = () => document.getElementById('viewer');
const stage = () => document.getElementById('viewerStage');

/**
 * The URL a file is shown from. The one place that knows, so another page
 * (a share link) could reuse the viewer with its own URLs.
 */
function sourceFor(item) {
  return contentUrl(itemPath(item));
}

/** The files of `items` the viewer can show, in order. */
function galleryFrom(items) {
  return items.filter(item => item.type !== 'dir' && canView(item.name));
}

function indexOfPath(gallery, path) {
  return gallery.findIndex(item => itemPath(item) === path);
}

// =====================================
// PUBLIC API (through launcher.js)
// =====================================

/**
 * Opens the viewer on a file of the list, adding a history entry.
 * @param {Object} item - An item of the visible list.
 */
export function openViewer(item) {
  const view = itemPath(item);
  if (session) {
    const index = indexOfPath(session.gallery, view);
    if (index >= 0) go(index, { history: true });
    return;
  }
  const gallery = galleryFrom(getVisibleItems());
  const index = indexOfPath(gallery, view);
  if (index < 0) return;
  pushView(getCurrentPath(), view);
  start(gallery, index, getCurrentPath());
}

/**
 * Shows the file a history entry names (Forward, a reload, a bookmark):
 * `view` over the folder `path`. Waits for the folder's listing when it
 * is still loading. A file that is not in the list (deleted, renamed, not
 * viewable) leaves the folder shown, with a notice.
 * @param {string} path
 * @param {string} view - The file's full path.
 */
export async function showView(path, view) {
  if (session) {
    const index = indexOfPath(session.gallery, view);
    if (index >= 0) {
      session.path = path;
      go(index, { history: false });
    } else {
      teardown();
    }
    return;
  }

  await listed(path, view);
  // Back, or another navigation, while the list loaded.
  if (history.state?.view !== view || session) return;

  const gallery = galleryFrom(getVisibleItems());
  const index = indexOfPath(gallery, view);
  if (index >= 0) {
    start(gallery, index, path);
    return;
  }
  replaceFolder(getCurrentPath());
  if (getCurrentPath() === path) {
    showError(`\u201c${view.split('/').pop()}\u201d is not in this folder, or can\u2019t be viewed.`);
  }
}

/** Closes the viewer without touching history (it already moved). */
export function hideViewer() {
  if (session) teardown();
}

/**
 * Resolves once the list shows `view`, or shows the folder `path`, or has
 * changed once (the folder could not be opened).
 */
function listed(path, view) {
  return new Promise(resolve => {
    if (indexOfPath(getVisibleItems(), view) >= 0 || getCurrentPath() === path) {
      resolve();
      return;
    }
    const stop = onVisibleItemsChange(() => {
      stop();
      resolve();
    });
  });
}

// =====================================
// OPEN / CLOSE
// =====================================

function start(gallery, index, path) {
  const el = root();
  const listeners = new AbortController();
  const layer = { onKey: handleKey, onBack: close };

  session = {
    path,
    gallery,
    index,
    view: null,
    opener: rememberFocus(),
    listeners,
    layer,
    toolbar: createToolbar(el, {
      onClose: close,
      onPrevious: () => step(-1),
      onNext: () => step(1),
      onWrap: toggleWrap,
      onAction: act,
    }),
    stopSync: onVisibleItemsChange(syncGallery),
    shown: null,
    mounted: [],
    preloads: new Map(),
    idleTimer: 0,
    acting: false,
    deferred: null,
    renamed: null,
  };

  for (const background of document.querySelectorAll(BACKGROUND)) background.inert = true;
  document.documentElement.classList.add('viewer-open');
  el.hidden = false;
  pushKeyLayer(layer);

  attachGestures(stage(), {
    onSwipe: step,
    onTap: toggleChrome,
    onDoubleTap: point => session?.shown?.renderer?.toggleZoom?.(point),
    canSwipe: () => !session?.shown?.renderer?.zoomed,
  }, listeners.signal);
  el.addEventListener('pointermove', event => {
    if (event.pointerType === 'mouse') wakeChrome();
  }, { signal: listeners.signal });
  el.addEventListener('keydown', wakeChrome, { signal: listeners.signal });

  stage().focus({ preventScroll: true });
  go(index, { history: false });
}

/** Closes the viewer and leaves its history entry. */
function close() {
  if (!session) return;
  const { path } = session;
  teardown();
  // Only while the entry is still the viewer's (see syncGallery).
  if (history.state?.view) leaveView(path);
}

function teardown() {
  const s = session;
  session = null;
  const el = root();

  s.listeners.abort();
  s.shown?.abort.abort();
  for (const renderer of s.mounted) renderer.unmount();
  for (const preload of s.preloads.values()) preload.release();
  clearTimeout(s.idleTimer);
  s.stopSync();
  s.toolbar.destroy();
  popKeyLayer(s.layer);

  for (const background of document.querySelectorAll(BACKGROUND)) background.inert = false;
  document.documentElement.classList.remove('viewer-open');
  el.classList.remove('chrome-hidden');
  restoreFocus(s.opener, el);
  el.hidden = true;
}

// =====================================
// MOVING THROUGH THE GALLERY
// =====================================

function step(delta) {
  if (!session) return;
  const index = session.index + delta;
  if (index >= 0 && index < session.gallery.length) go(index, { history: true });
}

/**
 * Shows the gallery's file at `index`.
 * @param {number} index
 * @param {{ history: boolean }} options - Whether to point the history
 *   entry at it (false when history itself brought us here).
 */
function go(index, { history: updateHistory }) {
  const item = session.gallery[index];
  const view = itemPath(item);
  session.index = index;
  if (updateHistory) replaceView(session.path, view);
  session.toolbar.update({ item, index, count: session.gallery.length });
  if (view !== session.view) {
    session.view = view;
    render(item);
  }
  preloadAround(index);
  wakeChrome();
}

/**
 * Mounts the renderer for `item`. The file shown so far stays until the
 * new one is ready (an image is decoded), so moving never flashes.
 */
async function render(item) {
  const s = session;
  s.shown?.abort.abort();
  const shown = { item, abort: new AbortController(), renderer: null };
  s.shown = shown;
  const src = sourceFor(item);
  const { signal } = shown.abort;

  let renderer;
  try {
    renderer = await RENDERERS[viewerKind(item.name)]();
  } catch {
    renderer = fallback;
  }
  if (signal.aborted) return;

  const fail = message => {
    if (signal.aborted) return;
    shown.renderer.unmount();
    s.mounted = s.mounted.filter(r => r !== shown.renderer);
    mountShown(s, shown, fallback.mount(stage(), { item, src, message }));
  };
  mountShown(s, shown, renderer.mount(stage(), { item, src, signal, fail }));
}

/** Adds the current file's renderer; the rest go once it is ready. */
function mountShown(s, shown, renderer) {
  shown.renderer = renderer;
  s.mounted.push(renderer);
  s.toolbar.setWrap(renderer.setWrapped ? renderer.wrapped : null);
  Promise.resolve(renderer.ready).finally(() => {
    if (session !== s || s.shown !== shown || shown.renderer !== renderer) return;
    for (const old of s.mounted) if (old !== renderer) old.unmount();
    s.mounted = [renderer];
    // The file that went may have had the focus (a text): keep the keys.
    if (!root().contains(document.activeElement)) stage().focus({ preventScroll: true });
  });
}

/** Switches line wrapping for the file shown, when it has lines. */
function toggleWrap() {
  const renderer = session?.shown?.renderer;
  if (!renderer?.setWrapped) return;
  renderer.setWrapped(!renderer.wrapped);
  session.toolbar.setWrap(renderer.wrapped);
}

/** Preloads the images just before and after `index`; drops the rest. */
function preloadAround(index) {
  const s = session;
  const wanted = [index - 1, index + 1]
    .map(i => s.gallery[i])
    .filter(item => item && viewerKind(item.name) === 'image')
    .map(sourceFor);

  for (const [src, preload] of s.preloads) {
    if (!wanted.includes(src)) {
      preload.release();
      s.preloads.delete(src);
    }
  }
  const missing = wanted.filter(src => !s.preloads.has(src));
  if (!missing.length) return;
  RENDERERS.image().then(images => {
    if (session !== s) return;
    for (const src of missing) {
      if (!s.preloads.has(src)) s.preloads.set(src, images.preload(src));
    }
  }, () => {});
}

/**
 * Keeps the gallery in step with the list: the same file stays shown (by
 * its new name after a rename here); a file gone gives way to the one now
 * at its place; nothing left closes.
 */
function syncGallery(items) {
  const s = session;
  if (s.acting) {
    s.deferred = items;
    return;
  }
  let current = s.view;
  if (s.renamed?.from === current) {
    // The list doesn't have the new name yet: wait for its refresh.
    if (indexOfPath(items, current) >= 0) return;
    current = s.renamed.to;
    s.renamed = null;
  }
  const gallery = galleryFrom(items);
  if (!gallery.length) {
    close();
    return;
  }
  const found = indexOfPath(gallery, current);
  const index = found >= 0 ? found : Math.min(s.index, gallery.length - 1);
  const changed = itemPath(gallery[index]) !== s.view;
  s.gallery = gallery;
  go(index, { history: changed });
}

/**
 * Runs a bar action on the file shown, then follows its outcome. Until
 * then the gallery stays as it is: the list can change first (deep search
 * results update at once), and only the outcome tells a rename from a
 * delete.
 * @param {string} name - A key of ACTIONS.
 */
async function act(name) {
  const s = session;
  if (!s || !ACTIONS[name]) return;
  s.acting = true;
  let outcome;
  try {
    outcome = await ACTIONS[name](s.gallery[s.index]);
  } finally {
    s.acting = false;
  }
  if (session !== s || (!outcome && !s.deferred)) return;

  if (outcome?.renamed) s.renamed = outcome.renamed;
  // The list may still show what was deleted or moved: its refresh follows.
  const gone = new Set(outcome?.deleted ?? outcome?.moved ?? []);
  const items = s.deferred ?? getVisibleItems();
  s.deferred = null;
  syncGallery(items.filter(item => !gone.has(itemPath(item))));
}

// =====================================
// KEYBOARD AND CHROME
// =====================================

/** The viewer's keys (a key layer: true when handled). */
function handleKey(event) {
  if (!session || event.ctrlKey || event.metaKey || event.altKey) return false;
  // Inside a player's controls the arrows seek and Home/End jump.
  const inControl = event.target.closest?.('video, audio, input, textarea, select');
  const last = session.gallery.length - 1;

  switch (event.key) {
    case 'Escape':
      close();
      break;
    case 'ArrowLeft':
      if (inControl) return false;
      step(-1);
      break;
    case 'ArrowRight':
      if (inControl) return false;
      step(1);
      break;
    case 'Home':
      if (inControl) return false;
      if (session.index !== 0) go(0, { history: true });
      break;
    case 'End':
      if (inControl) return false;
      if (session.index !== last) go(last, { history: true });
      break;
    default:
      return false;
  }
  event.preventDefault();
  return true;
}

/** Shows the bar, and hides it again after a while on photos and video. */
function wakeChrome() {
  if (!session) return;
  root().classList.remove('chrome-hidden');
  clearTimeout(session.idleTimer);
  const kind = viewerKind(session.gallery[session.index].name);
  if (IMMERSIVE_KINDS.has(kind)) {
    session.idleTimer = setTimeout(() => root().classList.add('chrome-hidden'), CHROME_IDLE_MS);
  }
}

function toggleChrome() {
  if (!session) return;
  if (root().classList.contains('chrome-hidden')) {
    wakeChrome();
  } else {
    clearTimeout(session.idleTimer);
    root().classList.add('chrome-hidden');
  }
}
