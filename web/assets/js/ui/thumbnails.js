// ui/thumbnails.js
// Previews of pictures in the grid view.
//
// A folder can hold thousands of photos, and the server makes one preview at
// a time. So a tile asks only once it has stayed on screen for a moment
// (scrolling past asks for nothing), the newest wish is served first (what is
// on screen now, not what has scrolled by), and at most two requests are
// under way: over HTTP/1.1 a browser opens only six connections to a server,
// and previews waiting their turn must not use them up, or opening a folder
// or playing a video would wait behind them.

import {
  THUMB_DWELL_MS,
  THUMB_MAX_IN_FLIGHT,
  THUMB_RETRY_DELAYS_MS,
  THUMB_ROOT_MARGIN,
  THUMB_SVG_MAX_BYTES,
} from '../constants.js';
import { contentUrl, thumbnailUrl } from '../api.js';
import { extensionOf } from '../fileTypes.js';

/**
 * Extensions the server makes previews of. (Not every `image` of fileTypes.js:
 * HEIC, TIFF and others keep their icon.)
 */
const SERVER_MADE = new Set(['jpg', 'jpeg', 'jpe', 'png', 'gif', 'webp']);

/** The tiles of the current render still without their preview, by element. */
const tiles = new Map();
/** Tiles waiting for a free request, the newest last. */
const pending = [];
/** Tiles whose preview is loading. */
const loading = new Set();
/** Sources that have loaded in this page: the browser has them cached. */
const seen = new Set();
let observer = null;

/**
 * Where the preview of a list entry comes from, or null when it has none.
 * SVG drawings are shown as they are, if not too large.
 * @param {{type: string, name: string, size: ?number, mtime: ?number}} entry
 * @param {string} path - The entry's full path
 */
export function thumbnailSource(entry, path) {
  if (entry.type !== 'file') return null;
  const ext = extensionOf(entry.name);
  if (SERVER_MADE.has(ext)) return thumbnailUrl(path, entry.size, entry.mtime);
  if (ext === 'svg' && entry.size != null && entry.size <= THUMB_SVG_MAX_BYTES) {
    return contentUrl(path);
  }
  return null;
}

/** Forgets the tiles of the last render and cancels what is loading. */
export function resetThumbnails() {
  observer?.disconnect();
  for (const tile of tiles.values()) {
    clearTimeout(tile.timer);
    cancel(tile);
  }
  tiles.clear();
  pending.length = 0;
}

/**
 * Shows the preview `src` in `iconEl` once `tileEl` is on screen.
 * @param {HTMLElement} tileEl
 * @param {HTMLElement} iconEl - The tile's icon box
 * @param {string} src - From thumbnailSource()
 */
export function observeTile(tileEl, iconEl, src) {
  if (seen.has(src)) {
    showAgain(iconEl, src);
    return;
  }
  observer ||= new IntersectionObserver(onIntersect, { rootMargin: THUMB_ROOT_MARGIN });
  tiles.set(tileEl, {
    tileEl, iconEl, src, visible: false, timer: null, img: null, failures: 0,
  });
  observer.observe(tileEl);
}

function createImage() {
  const img = document.createElement('img');
  img.className = 'file-thumb';
  img.alt = ''; // The name is shown below.
  img.draggable = false;
  img.decoding = 'async';
  return img;
}

/**
 * A preview shown before comes from the browser's cache: at once, so that a
 * redrawn list does not flicker.
 */
function showAgain(iconEl, src) {
  const img = createImage();
  // Should the cache have dropped it, only tiles near the screen ask again.
  img.loading = 'lazy';
  img.onload = () => iconEl.classList.add('has-thumb');
  img.onerror = () => {
    seen.delete(src);
    iconEl.classList.remove('has-thumb');
    img.remove();
  };
  img.src = src;
  if (img.complete && img.naturalWidth) iconEl.classList.add('has-thumb');
  iconEl.append(img);
}

function onIntersect(entries) {
  for (const { target, isIntersecting } of entries) {
    const tile = tiles.get(target);
    if (!tile) continue;
    tile.visible = isIntersecting;
    if (isIntersecting) {
      wait(tile, THUMB_DWELL_MS);
    } else {
      clearTimeout(tile.timer);
      unqueue(tile);
      cancel(tile); // Asked for again when it comes back.
    }
  }
  pump();
}

/** Queues the tile's request after `delay`, if it is still on screen then. */
function wait(tile, delay) {
  clearTimeout(tile.timer);
  tile.timer = setTimeout(() => {
    unqueue(tile);
    pending.push(tile);
    pump();
  }, delay);
}

function unqueue(tile) {
  const index = pending.indexOf(tile);
  if (index >= 0) pending.splice(index, 1);
}

/** Starts the newest waiting requests, as many as may be under way. */
function pump() {
  while (loading.size < THUMB_MAX_IN_FLIGHT && pending.length > 0) {
    const tile = pending.pop();
    if (tile.visible && !tile.img && tile.tileEl.isConnected) load(tile);
  }
}

function load(tile) {
  const img = createImage();
  tile.img = img;
  loading.add(tile);
  img.onload = () => {
    loading.delete(tile);
    seen.add(tile.src);
    tile.iconEl.append(img);
    tile.iconEl.classList.add('has-thumb');
    forget(tile);
    pump();
  };
  // An <img> does not tell why it failed: busy answers pass, so ask again a
  // little later. "No thumbnail" is cached, so asking again costs nothing.
  img.onerror = () => {
    loading.delete(tile);
    tile.img = null;
    const delay = THUMB_RETRY_DELAYS_MS[tile.failures++];
    if (delay === undefined) forget(tile);
    else if (tile.visible) wait(tile, delay);
    pump();
  };
  img.src = tile.src;
}

/** Stops a load that is under way; the browser drops its request. */
function cancel(tile) {
  if (!loading.delete(tile)) return;
  tile.img.onload = null;
  tile.img.onerror = null;
  tile.img.removeAttribute('src');
  tile.img = null;
}

function forget(tile) {
  observer.unobserve(tile.tileEl);
  tiles.delete(tile.tileEl);
}
