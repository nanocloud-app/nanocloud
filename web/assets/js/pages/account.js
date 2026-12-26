/**
 * account.js
 * The account page: change one's password, and see and end one's own
 * sessions.
 */

import { changePassword, mySessions, revokeMySession, revokeMyOtherSessions } from '../api.js';
import { showSuccess } from '../ui/toast.js';
import { confirmDialog } from '../ui/dialog.js';
import { initConsolePage, sessionsTable, withBusy, fill } from './console.js';

const MIN_PASSWORD_LENGTH = 8;

async function init() {
  const me = await initConsolePage();
  document.getElementById('accountUsername').value = me.user?.username || '';
  setupPasswordForm();
  setupRevokeOthers();
  await renderSessions();
}

// ------------------------------------------------------------ password

function setupPasswordForm() {
  const form = document.getElementById('passwordForm');
  const submit = document.getElementById('passwordSubmit');
  const errorEl = document.getElementById('passwordError');
  const showFormError = message => {
    errorEl.textContent = message || '';
    errorEl.hidden = !message;
  };

  form.addEventListener('submit', async event => {
    event.preventDefault();
    const current = form.current.value;
    const next = form.new.value;
    if (!current || !next) return showFormError('Fill in both passwords.');
    if (next.length < MIN_PASSWORD_LENGTH) {
      return showFormError(`The new password needs at least ${MIN_PASSWORD_LENGTH} characters.`);
    }
    if (next !== form.confirm.value) return showFormError('The new passwords do not match.');

    showFormError('');
    submit.disabled = true;
    try {
      await changePassword(current, next);
      form.reset();
      showSuccess('Password changed. Other devices have been signed out.');
      await renderSessions();
    } catch (err) {
      // A wrong current password is a 403 (not 401), so we stay here.
      showFormError(err.message);
      form.current.select();
    } finally {
      submit.disabled = false;
    }
  });
}

// ------------------------------------------------------------ sessions

async function renderSessions() {
  const container = document.getElementById('sessionsList');
  const sessions = await withBusy(null, mySessions);
  if (!sessions) return;
  document.getElementById('revokeOthersBtn').hidden = sessions.length < 2;
  fill(container, sessionsTable(sessions, { onRevoke: revoke }));
}

async function revoke(session, button) {
  if (session.current && !(await confirmDialog('Sign out of this browser?', { confirmLabel: 'Sign out' }))) return;
  const done = await withBusy(button, () => revokeMySession(session.id).then(() => true));
  if (!done) return;
  if (session.current) {
    window.location.replace('login');
    return;
  }
  showSuccess('The device has been signed out.');
  await renderSessions();
}

function setupRevokeOthers() {
  const button = document.getElementById('revokeOthersBtn');
  button.addEventListener('click', async () => {
    if (!(await confirmDialog('Sign out on every other device?', { confirmLabel: 'Sign out' }))) return;
    const result = await withBusy(button, revokeMyOtherSessions);
    if (!result) return;
    showSuccess(result.revoked === 1 ? 'Signed out 1 other session.' : `Signed out ${result.revoked} other sessions.`);
    await renderSessions();
  });
}

init().catch(err => console.error('The account page failed to start:', err));
