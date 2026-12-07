/**
 * authForm.js
 * Helpers shared by the login and setup pages.
 */

import { API_BASE } from '../constants.js';

/**
 * POST a JSON body to the API.
 * Resolves with the parsed response body; rejects with an Error whose
 * message is suitable for showing to the user.
 */
export async function postJson(path, body) {
  let response;
  try {
    response = await fetch(`${API_BASE}/${path}`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
      credentials: 'same-origin',
    });
  } catch {
    throw new Error('Cannot reach the server. Check your connection and try again.');
  }

  const data = await response.json().catch(() => null);
  if (!response.ok) {
    throw new Error(data?.error?.message || `The server answered ${response.status}.`);
  }
  return data;
}

/** Show (or with an empty message, hide) the form's error line. */
export function showError(message) {
  const el = document.getElementById('formError');
  el.textContent = message || '';
  el.hidden = !message;
}

/** Disable the submit button while a request is in flight. */
export function setBusy(busy, busyLabel) {
  const btn = document.getElementById('submitBtn');
  if (busy) {
    btn.dataset.label = btn.textContent;
    btn.textContent = busyLabel;
  } else if (btn.dataset.label) {
    btn.textContent = btn.dataset.label;
  }
  btn.disabled = busy;
}

/** Go to the file manager (relative, so sub-path proxies keep working). */
export function goHome() {
  window.location.replace('./');
}
