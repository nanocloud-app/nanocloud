// ui/modal.js
// Shared open/close behaviour for every .modal element, so the
// aria-hidden + focus handling lives in one place. The focus helpers are
// shared with the other overlays (the viewer).

import { MODAL_HIDDEN_CLASS, MODAL_ARIA_HIDDEN } from '../constants.js';

/** Element that had focus when each modal opened, so close can restore it. */
const openers = new WeakMap();

/** Modals currently shown. */
const shown = new Set();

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
