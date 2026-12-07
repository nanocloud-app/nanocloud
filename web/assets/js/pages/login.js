/**
 * login.js
 * The login page: submits the credentials and opens the file manager.
 */

import { initTheme } from '../ui/theme.js';
import { postJson, showError, setBusy, goHome } from './authForm.js';
import { adoptServerPrefs } from '../prefs.js';

/** Hosts where an unencrypted connection never leaves this machine. */
const LOCAL_HOSTS = new Set(['localhost', '127.0.0.1', '[::1]']);

function init() {
  initTheme();

  // Over plain HTTP the password travels unencrypted; say so (except for
  // connections to this same machine).
  if (window.location.protocol === 'http:' && !LOCAL_HOSTS.has(window.location.hostname)) {
    document.getElementById('insecureNotice').hidden = false;
  }

  const form = document.getElementById('loginForm');
  form.addEventListener('submit', async (event) => {
    event.preventDefault();
    const username = form.username.value.trim();
    const password = form.password.value;
    if (!username || !password) {
      showError('Enter your username and password.');
      return;
    }

    showError('');
    setBusy(true, 'Logging in…');
    try {
      const me = await postJson('auth/login', { username, password });
      // Paint the file manager in the account's theme from the start.
      adoptServerPrefs(me.preferences, { admin: me.principal === 'admin' });
      goHome();
    } catch (err) {
      showError(err.message);
      form.password.select();
      setBusy(false);
    }
  });
}

init();
