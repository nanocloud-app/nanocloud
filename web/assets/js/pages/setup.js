/**
 * setup.js
 * First-run setup: creates the administrator account.
 *
 * The console prints a link of the form /setup?token=…; the token is taken
 * from the URL (and removed from the address bar, so it does not linger in
 * history or get shared by accident). Without it, the token field is shown.
 */

import { initTheme } from '../ui/theme.js';
import { postJson, showError, setBusy, goHome } from './authForm.js';
import { adoptServerPrefs } from '../prefs.js';

const MIN_PASSWORD_LENGTH = 8;
const USERNAME_PATTERN = /^[A-Za-z0-9][A-Za-z0-9._-]{0,31}$/;

function init() {
  initTheme();

  const form = document.getElementById('setupForm');
  const urlToken = new URLSearchParams(window.location.search).get('token');
  if (urlToken) {
    form.token.value = urlToken;
    document.getElementById('tokenField').hidden = true;
    window.history.replaceState(null, '', window.location.pathname);
    form.username.focus();
  } else {
    form.token.focus();
  }

  form.addEventListener('submit', async (event) => {
    event.preventDefault();
    const token = form.token.value.trim();
    const username = form.username.value.trim();
    const password = form.password.value;

    const problem = validate(token, username, password, form.confirm.value);
    if (problem) {
      showError(problem);
      return;
    }

    showError('');
    setBusy(true, 'Creating…');
    try {
      const me = await postJson('setup', { token, username, password });
      // Paint the file manager in the account's theme from the start.
      adoptServerPrefs(me.preferences, { admin: me.principal === 'admin' });
      goHome();
    } catch (err) {
      // A rejected token from the URL must become editable.
      document.getElementById('tokenField').hidden = false;
      showError(err.message);
      setBusy(false);
    }
  });
}

/** Client-side checks mirroring the server's rules (the server decides). */
function validate(token, username, password, confirm) {
  if (!token) return 'Enter the setup token from the server console.';
  if (!USERNAME_PATTERN.test(username)) {
    return "The username must be 1–32 letters, digits, '.', '_' or '-', starting with a letter or digit.";
  }
  if (password.length < MIN_PASSWORD_LENGTH) {
    return `The password must be at least ${MIN_PASSWORD_LENGTH} characters long.`;
  }
  if (password !== confirm) return 'The passwords do not match.';
  return '';
}

init();
