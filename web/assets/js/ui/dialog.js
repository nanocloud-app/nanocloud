// ui/dialog.js
// In-page stand-ins for window.confirm and window.prompt. iOS Safari
// doesn't always show the browser's own, which left actions such as
// delete without their question. These are .modal elements (ui/modal.js),
// so they also stay above an on-screen keyboard.
//
// Each call builds its dialog and removes it once answered: Enter (or the
// confirm button) accepts, Escape, Cancel or a click beside it declines.

import { openModal, closeModal } from './modal.js';

let dialogs = 0;

/**
 * Asks a yes/no question.
 * @param {string} message
 * @param {{confirmLabel?: string, danger?: boolean}} [options]
 *   `danger` marks the confirm button as destructive.
 * @returns {Promise<boolean>} Whether the user confirmed.
 */
export function confirmDialog(message, { confirmLabel = 'OK', danger = false } = {}) {
  return ask(message, { confirmLabel, danger, field: null }).then(answer => answer !== null);
}

/**
 * Asks for a line of text.
 * @param {string} message
 * @param {{value?: string, confirmLabel?: string, type?: string, autocomplete?: string}} [options]
 *   `type` is the input type (`password` hides what is typed).
 * @returns {Promise<string|null>} The text, or null if the user declined.
 */
export function promptDialog(message, { value = '', confirmLabel = 'OK', type = 'text', autocomplete = 'off' } = {}) {
  const field = node('input', 'file-input dialog-input');
  field.type = type;
  field.value = value;
  field.autocomplete = autocomplete;
  field.spellcheck = false;
  return ask(message, { confirmLabel, danger: false, field });
}

/** Shows a dialog; resolves with the field's text ('' without one), or null. */
function ask(message, { confirmLabel, danger, field }) {
  const id = `dialogMessage${++dialogs}`;
  const text = node('p', 'dialog-message', message);
  text.id = id;
  const cancel = node('button', 'btn btn-secondary', 'Cancel');
  const accept = node('button', danger ? 'btn btn-danger' : 'btn btn-primary', confirmLabel);
  cancel.type = accept.type = 'button';

  const modal = node('div', 'modal hidden',
    node('div', 'modal-content dialog-content',
      node('div', 'modal-body', text, ...(field ? [field] : [])),
      node('div', 'modal-footer', cancel, accept)));
  modal.setAttribute('role', field ? 'dialog' : 'alertdialog');
  modal.setAttribute('aria-modal', 'true');
  modal.setAttribute('aria-labelledby', id);

  return new Promise(resolve => {
    const finish = answer => {
      closeModal(modal);
      modal.remove();
      resolve(answer);
    };
    accept.addEventListener('click', () => finish(field ? field.value : ''));
    cancel.addEventListener('click', () => finish(null));
    modal.addEventListener('click', event => {
      if (event.target === modal) finish(null);
    });
    // The page's own shortcuts (Escape closes its modals) stay out of it.
    modal.addEventListener('keydown', event => {
      event.stopPropagation();
      if (event.key === 'Escape') {
        event.preventDefault();
        finish(null);
      } else if (event.key === 'Enter' && event.target === field) {
        event.preventDefault();
        accept.click();
      }
    });

    document.body.append(modal);
    openModal(modal);
    if (field) {
      field.focus();
      field.select();
    } else {
      accept.focus();
    }
  });
}

/** An element with a class and children (strings become text). */
function node(tag, className, ...children) {
  const element = document.createElement(tag);
  element.className = className;
  element.append(...children);
  return element;
}
