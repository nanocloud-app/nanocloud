// ui/modal.js
// Shared open/close behaviour for every .modal element, so the
// aria-hidden + focus handling lives in one place. The focus helpers are
// shared with the other overlays (the viewer).
//
// A modal fits into the visible part of the window (ui/viewport.js), so
// it moves up when an on-screen keyboard opens.

import { MODAL_HIDDEN_CLASS, MODAL_ARIA_HIDDEN } from '../constants.js';
import { trackVisibleViewport } from './viewport.js';

/** Element that had focus when each modal opened, so close can restore it. */
const openers = new WeakMap();

/** Modals currently shown. */
const shown = new Set();

/** Modals that already follow the visible area. */
const fitted = new WeakSet();

/** The element to give focus back to when an overlay closes. */
export function rememberFocus() {
  return document.activeElement;
}

/**
 * Called as an overlay closes: if focus is still inside it, move focus back
 * to `opener` (from rememberFocus), or drop it when the opener is gone.
 * Focus that has already moved elsewhere is left alone.
 * @param {Element|null} opener
 * @param {HTMLElement} overlay
 */
export function restoreFocus(opener, overlay) {
  const active = document.activeElement;
  if (!active || !overlay.contains(active)) return;
  if (opener && opener.isConnected && typeof opener.focus === 'function') {
    opener.focus();
  }
  // No opener, or one that can't take focus (the page itself).
  if (overlay.contains(document.activeElement)) active.blur();
}

/** Whether any modal is shown. */
export function isModalOpen() {
  return shown.size > 0;
}

/**
 * Show a modal and remember the currently focused element.
 * @param {HTMLElement|null} modal
 */
export function openModal(modal) {
  if (!modal) return;
  fitToVisibleArea(modal);
  openers.set(modal, rememberFocus());
  shown.add(modal);
  modal.classList.remove(MODAL_HIDDEN_CLASS);
  modal.setAttribute(MODAL_ARIA_HIDDEN, 'false');
}

/**
 * Hide a modal. Focus is moved out first: aria-hidden on an ancestor of the
 * focused element is an accessibility violation.
 * @param {HTMLElement|null} modal
 */
export function closeModal(modal) {
  if (!modal) return;
  restoreFocus(openers.get(modal), modal);
  openers.delete(modal);
  shown.delete(modal);
  modal.classList.add(MODAL_HIDDEN_CLASS);
  modal.setAttribute(MODAL_ARIA_HIDDEN, 'true');
}

/**
 * Lets a modal follow the visible area (see .modal in components.css).
 * Once it has moved into a new one (the keyboard opened), the field being
 * typed in is scrolled back into sight if the smaller modal hid it.
 * @param {HTMLElement} modal
 */
function fitToVisibleArea(modal) {
  trackVisibleViewport();
  if (fitted.has(modal)) return;
  fitted.add(modal);
  modal.addEventListener('transitionend', event => {
    if (event.target !== modal || !['top', 'height'].includes(event.propertyName)) return;
    const field = document.activeElement;
    if (field && field !== modal && modal.contains(field)) field.scrollIntoView({ block: 'nearest' });
  });
}
