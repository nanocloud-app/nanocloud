// ui/viewer/launcher.js
// The part of the viewer that loads with the page. The viewer's own code
// (viewer.js and its renderers) is fetched the first time a file is shown,
// so page load stays as light as before.

import { viewerKind } from '../../fileTypes.js';
import { showError } from '../toast.js';

/**
 * The renderer for each viewer kind (see fileTypes.js), fetched when a
 * file of that kind is first shown. Every renderer has the same contract:
 * `mount(stage, { item, src, signal, fail }) → { unmount(), ready? }`,
 * where `ready` settles once the file is on screen and `fail(message)`
 * swaps in the "can't be shown" panel. Optional parts the viewer uses
 * when present: `toggleZoom(point)` and `zoomed` (images), `wrapped` and
 * `setWrapped(on)` (text).
 */
export const RENDERERS = {
  image: () => import('./renderers/image.js'),
  video: () => import('./renderers/media.js'),
  audio: () => import('./renderers/media.js'),
  text: () => import('./renderers/text.js'),
};

let viewer = null;

function loadViewer() {
  viewer ??= import('./viewer.js').catch(error => {
    viewer = null;
    throw error;
  });
  return viewer.catch(error => {
    showError(`Cannot open the viewer: ${error.message || error}`);
    throw error;
  });
}

/** Whether a file with this name opens in the viewer. */
export function canView(name) {
  return Object.hasOwn(RENDERERS, viewerKind(name));
}

/**
 * Shows a file of the list in the viewer, with the other viewable files
 * of the list as its gallery.
 * @param {Object} item - An item of the visible list (see state.js).
 */
export function viewFile(item) {
  loadViewer().then(m => m.openViewer(item), () => {});
}

/**
 * Makes the viewer match a history entry: shows `view` (a file's full
 * path) over the folder `path`, or closes when there is no view.
 * @param {string} path
 * @param {string|null} view
 */
export function applyViewLocation(path, view) {
  if (view) {
    loadViewer().then(m => m.showView(path, view), () => {});
  } else {
    // Nothing to close if the viewer was never loaded.
    viewer?.then(m => m.hideViewer(), () => {});
  }
}
