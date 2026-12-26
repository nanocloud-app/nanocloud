/**
 * admin/users.js
 * The Users tab: add accounts, change roles and permissions, disable,
 * rename, reset passwords, sign users out and delete accounts.
 *
 * The server enforces the rules (admins cannot lock themselves out, an
 * enabled admin always remains); this tab only avoids offering what it
 * would refuse, and shows its message when it does.
 */

import {
  adminListUsers, adminCreateUser, adminUpdateUser, adminDeleteUser,
  adminResetPassword, adminRevokeUserSessions, adminGetSettings,
} from '../../api.js';
import { showSuccess } from '../../ui/toast.js';
import { confirmDialog, promptDialog } from '../../ui/dialog.js';
import { h, fill, withBusy, dateTime, timeAgo, cell } from '../console.js';
import { renderPermissions, readPermissions } from './permissions.js';

/** The signed-in admin (from `/me`): their own row offers less. */
let self = null;

export function init(me) {
  self = me.user;
  setupCreateForm();
  setupPasswordDialog();
}

export async function show() {
  await renderUsers();
}

// ------------------------------------------------------------ add a user

function setupCreateForm() {
  const form = document.getElementById('createUserForm');
  const perms = document.getElementById('newUserPerms');
  const role = document.getElementById('newUserRole');
  const submit = document.getElementById('createUserBtn');

  // Start from the configured defaults for new users.
  renderPermissions(perms, {});
  adminGetSettings()
    .then(settings => renderPermissions(perms, settings.defaultUserPermissions))
    .catch(err => console.warn('Could not load the default permissions:', err));

  // Admins may do everything: their permissions do not apply.
  role.addEventListener('change', () => {
    perms.disabled = role.value === 'admin';
  });

  form.addEventListener('submit', async event => {
    event.preventDefault();
    const username = form.username.value.trim();
    if (!username) {
      form.username.focus();
      return;
    }
    const result = await withBusy(submit, () =>
      adminCreateUser({
        username,
        password: form.password.value || undefined,
        role: role.value,
        permissions: readPermissions(perms),
      }),
    );
    if (!result) return;
    form.username.value = '';
    form.password.value = '';
    showSuccess(`Added ${result.user.username}.`);
    if (result.generatedPassword) {
      showPassword(`The password for ${result.user.username} is:`, result.generatedPassword);
    }
    await renderUsers();
  });
}

// ------------------------------------------------------------ the list

async function renderUsers() {
  const users = await withBusy(null, adminListUsers);
  if (!users) return;
  const rows = users.map(userRow);
  fill(document.getElementById('usersList'),
    h('div', { className: 'console-table-wrap' },
      h('table', { className: 'console-table console-table-stack' },
        h('thead', {}, h('tr', {},
          h('th', {}, 'User'),
          h('th', {}, 'Role'),
          h('th', {}, 'May'),
          h('th', {}, 'Last login'),
          h('th', {}, 'Created'),
          h('th', {}, h('span', { className: 'sr-only' }, 'Actions')),
        )),
        h('tbody', {}, rows),
      ),
    ),
  );
}

/** One account's row: its details and what can be done with it. */
function userRow(user) {
  const isSelf = user.id === self?.id;
  const isAdmin = user.role === 'admin';

  const role = h('select', { disabled: isSelf, title: isSelf ? 'You cannot change your own role.' : '' },
    h('option', { value: 'user', selected: !isAdmin }, 'User'),
    h('option', { value: 'admin', selected: isAdmin }, 'Administrator'),
  );
  role.addEventListener('change', () => update(user, { role: role.value }, role));

  // Admins may do everything; their stored flags are kept but unused.
  const perms = h('div', { className: 'console-perms console-perms-compact' });
  renderPermissions(perms, isAdmin ? allPermissions() : user.permissions, {
    disabled: isAdmin,
    onChange: permissions => update(user, { permissions }, perms),
  });

  return h('tr', { className: user.disabled ? 'console-row-muted' : '' },
    cell('User', {},
      h('strong', {}, user.username),
      isSelf && h('span', { className: 'console-badge console-badge-info' }, 'You'),
      user.disabled && h('span', { className: 'console-badge console-badge-warning' }, 'Disabled'),
    ),
    cell('Role', {}, role),
    cell('May', {}, perms),
    cell('Last login', { title: dateTime(user.lastLoginAt) }, timeAgo(user.lastLoginAt)),
    cell('Created', {}, dateTime(user.createdAt)),
    h('td', { className: 'console-actions' }, actionButtons(user, isSelf)),
  );
}

function actionButtons(user, isSelf) {
  const button = (label, title, onClick, { danger = false, hidden = false } = {}) => {
    if (hidden) return null;
    const btn = h('button', {
      type: 'button',
      className: `btn btn-sm ${danger ? 'btn-danger' : 'btn-secondary'}`,
      textContent: label,
      title,
    });
    btn.addEventListener('click', () => onClick(btn));
    return btn;
  };

  return [
    button('Rename', 'Change the username', btn => rename(user, btn)),
    button('Reset password', 'Set a new password and sign the user out everywhere',
      btn => resetPassword(user, btn)),
    button('Sign out', isSelf ? 'Sign out your other devices' : 'Sign the user out everywhere',
      btn => signOut(user, btn, isSelf)),
    button(user.disabled ? 'Enable' : 'Disable',
      user.disabled ? 'Allow the user to log in again' : 'Block logins and end the user\'s sessions',
      btn => update(user, { disabled: !user.disabled }, btn),
      { hidden: isSelf }),
    button('Delete', 'Delete the account (files stay)', btn => remove(user, btn),
      { danger: true, hidden: isSelf }),
  ];
}

// ------------------------------------------------------------ actions

/** Sends `changes`; on failure the list is redrawn, undoing the control. */
async function update(user, changes, control) {
  const updated = await withBusy(control, () => adminUpdateUser(user.id, changes));
  if (updated) showSuccess(`Saved ${updated.username}.`);
  await renderUsers();
}

async function rename(user, button) {
  const name = await promptDialog(`New username for ${user.username}:`, {
    value: user.username,
    confirmLabel: 'Rename',
  });
  if (name === null || name.trim() === '' || name.trim() === user.username) return;
  await update(user, { username: name.trim() }, button);
}

async function resetPassword(user, button) {
  const password = await promptDialog(
    `New password for ${user.username}.\nLeave empty to generate one.\n` +
      'The user is signed out everywhere.',
    { type: 'password', autocomplete: 'new-password', confirmLabel: 'Set password' },
  );
  if (password === null) return;
  const result = await withBusy(button, () => adminResetPassword(user.id, password));
  if (!result) return;
  if (result.generatedPassword) {
    showPassword(`The new password for ${user.username} is:`, result.generatedPassword);
  } else {
    showSuccess(`Password changed for ${user.username}.`);
  }
}

async function signOut(user, button, isSelf) {
  const question = isSelf
    ? 'Sign out all your other devices?'
    : `Sign ${user.username} out on every device?`;
  if (!(await confirmDialog(question, { confirmLabel: 'Sign out' }))) return;
  const result = await withBusy(button, () => adminRevokeUserSessions(user.id));
  if (result) showSuccess(`Ended ${result.revoked} session${result.revoked === 1 ? '' : 's'}.`);
}

async function remove(user, button) {
  const question = `Delete the account ${user.username}? Their files stay. This cannot be undone.`;
  if (!(await confirmDialog(question, { confirmLabel: 'Delete', danger: true }))) return;
  const done = await withBusy(button, () => adminDeleteUser(user.id).then(() => true));
  if (done) showSuccess(`Deleted ${user.username}.`);
  await renderUsers();
}

function allPermissions() {
  return { upload: true, rename: true, move: true, delete: true };
}

// ------------------------------------------------------------ password dialog

function setupPasswordDialog() {
  const dialog = document.getElementById('passwordDialog');
  document.getElementById('passwordDialogClose').addEventListener('click', () => dialog.close());
  document.getElementById('passwordDialogCopy').addEventListener('click', async () => {
    const value = document.getElementById('passwordDialogValue').textContent;
    try {
      await navigator.clipboard.writeText(value);
      showSuccess('Copied.');
    } catch {
      // No clipboard over plain HTTP: select the text for a manual copy.
      const range = document.createRange();
      range.selectNodeContents(document.getElementById('passwordDialogValue'));
      window.getSelection().removeAllRanges();
      window.getSelection().addRange(range);
    }
  });
  // Forget the password once the dialog closes.
  dialog.addEventListener('close', () => {
    document.getElementById('passwordDialogValue').textContent = '';
  });
}

/** Shows a generated password, which the server will not show again. */
function showPassword(text, password) {
  document.getElementById('passwordDialogText').textContent = text;
  document.getElementById('passwordDialogValue').textContent = password;
  document.getElementById('passwordDialog').showModal();
}
