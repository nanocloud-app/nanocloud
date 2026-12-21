// ui/busy.js
// Shows that an operation is running where the user started it: a busy
// modal button, or list rows that are being changed.

/** Original contents of buttons while they show a busy label. */
const buttonContents = new WeakMap();

/**
 * Puts a button into its busy state (spinner, `label`, disabled) or back.
 * @param {HTMLButtonElement|null} button
 * @param {string|null} label - e.g. 'Renaming…'; null restores the button
 */
export function setButtonBusy(button, label) {
  if (!button) return;
  if (label !== null) {
    if (!buttonContents.has(button)) {
      buttonContents.set(button, [...button.childNodes]);
    }
    const spinner = document.createElement('span');
    spinner.className = 'loading-spinner-inline';
    spinner.setAttribute('aria-hidden', 'true');
    button.replaceChildren(spinner, label);
    button.disabled = true;
    button.setAttribute('aria-busy', 'true');
  } else {
    const contents = buttonContents.get(button);
    if (contents) button.replaceChildren(...contents);
    buttonContents.delete(button);
    button.disabled = false;
    button.removeAttribute('aria-busy');
  }
}

/**
 * Disables or re-enables buttons and inputs, e.g. a modal's Cancel button
 * while its request runs.
 * @param {Array<HTMLElement|null>} elements
 * @param {boolean} disabled
 */
export function setDisabled(elements, disabled) {
  for (const element of elements) {
    if (element) element.disabled = disabled;
  }
}

/**
 * Marks list rows as being changed: they stop taking clicks at once and,
 * if the operation takes a moment, dim and show a spinner (the delay is in
 * CSS so quick operations do not flash).
 * @param {string[]} ids - Row IDs (`data-id`: a name in a folder, a full
 *   path in deep search results)
 * @param {boolean} pending
 */
export function setItemsPending(ids, pending) {
  const wanted = new Set(ids);
  document.querySelectorAll('li[data-id]').forEach(row => {
    if (wanted.has(row.dataset.id)) {
      row.classList.toggle('is-pending', pending);
      if (pending) row.setAttribute('aria-busy', 'true');
      else row.removeAttribute('aria-busy');
    }
  });
}
