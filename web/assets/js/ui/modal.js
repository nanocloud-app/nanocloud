// ui/modal.js
// Shared open/close behaviour for every .modal element, so the
// aria-hidden + focus handling lives in one place.

import { MODAL_HIDDEN_CLASS, MODAL_ARIA_HIDDEN } from '../constants.js';

/** Element that had focus when each modal opened, so close can restore it. */
const openers = new WeakMap();

/**
 * Show a modal and remember the currently focused element.
 * @param {HTMLElement|null} modal
 */
export function openModal(modal) {
  if (!modal) return;
  openers.set(modal, document.activeElement);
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
  const active = document.activeElement;
  if (active && modal.contains(active)) {
    const opener = openers.get(modal);
    if (opener && opener.isConnected && typeof opener.focus === 'function') {
      opener.focus();
    } else {
      active.blur();
    }
  }
  openers.delete(modal);
  modal.classList.add(MODAL_HIDDEN_CLASS);
  modal.setAttribute(MODAL_ARIA_HIDDEN, 'true');
}
