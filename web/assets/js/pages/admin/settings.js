/**
 * admin/settings.js
 * The "Access & settings" tab: read-only mode, public access and its
 * permissions, defaults for new users, upload, download and audit limits,
 * and the thumbnail switch.
 *
 * The form holds the settings as the server last sent them; Save sends
 * only what was changed, and every change applies at once on the server.
 * Sizes are shown in MB (1 MB = 1024 × 1024 bytes, as elsewhere in the UI).
 */

import { adminGetSettings, adminUpdateSettings } from '../../api.js';
import { showSuccess } from '../../ui/toast.js';
import { renderPermissions, readPermissions, samePermissions } from './permissions.js';

const MB = 1024 * 1024;

/**
 * How each setting is shown in the form: `toForm` turns the server value
 * into the input's value, `fromForm` back. Checkboxes and permission rows
 * are handled by their kind.
 */
const FIELDS = {
  readOnly: { kind: 'checkbox' },
  publicEnabled: { kind: 'checkbox' },
  updateCheck: { kind: 'checkbox' },
  thumbnails: { kind: 'checkbox' },
  publicPermissions: { kind: 'permissions', container: 'publicPerms' },
  defaultUserPermissions: { kind: 'permissions', container: 'defaultPerms' },
  uploadMaxSize: { kind: 'number', toForm: bytes => bytes / MB, fromForm: mb => Math.round(mb * MB) },
  uploadStaleHours: { kind: 'number' },
  downloadRateLimit: { kind: 'number', toForm: bytes => bytes / MB, fromForm: mb => Math.round(mb * MB) },
  downloadRateLimitPerDownload: {
    kind: 'number', toForm: bytes => bytes / MB, fromForm: mb => Math.round(mb * MB),
  },
  auditRetentionDays: { kind: 'number' },
};

/** The settings as the server last sent them. */
let saved = null;
let form = null;

export function init() {
  form = document.getElementById('settingsForm');
  form.addEventListener('submit', event => {
    event.preventDefault();
    save();
  });
  document.getElementById('settingsResetBtn').addEventListener('click', () => {
    if (saved) fillForm(saved);
    showFormError('');
  });
  // Public permissions only matter while public access is on.
  form.publicEnabled.addEventListener('change', updatePublicPermsState);
}

export async function show() {
  try {
    saved = await adminGetSettings();
    fillForm(saved);
  } catch (err) {
    showFormError(err.message);
  }
}

function fillForm(settings) {
  for (const [name, field] of Object.entries(FIELDS)) {
    const value = settings[name];
    if (field.kind === 'checkbox') form[name].checked = !!value;
    else if (field.kind === 'permissions') {
      renderPermissions(document.getElementById(field.container), value);
    } else {
      const shown = field.toForm ? field.toForm(value) : value;
      // Rounded for display (no 0.30000000000000004). What was shown is
      // remembered: only an edited input counts as a change, so rounding
      // alone never alters a stored value.
      form[name].value = String(Math.round(shown * 100) / 100);
      form[name].dataset.shown = form[name].value;
    }
  }
  updatePublicPermsState();
}

function updatePublicPermsState() {
  document.getElementById('publicPerms').disabled = !form.publicEnabled.checked;
}

/** The settings that differ from `saved`, or an error message. */
function changedSettings() {
  const changes = {};
  for (const [name, field] of Object.entries(FIELDS)) {
    let value;
    if (field.kind === 'checkbox') {
      value = form[name].checked;
      if (value !== saved[name]) changes[name] = value;
    } else if (field.kind === 'permissions') {
      value = readPermissions(document.getElementById(field.container));
      if (!samePermissions(value, saved[name])) changes[name] = value;
    } else {
      const input = form[name];
      if (input.value === input.dataset.shown) continue;
      const number = Number(input.value);
      if (input.value.trim() === '' || !Number.isFinite(number) || number < 0) {
        input.focus();
        return { error: `${labelOf(input)}: enter a number of 0 or more.` };
      }
      value = field.fromForm ? field.fromForm(number) : Math.round(number);
      if (value !== saved[name]) changes[name] = value;
    }
  }
  return { changes };
}

async function save() {
  if (!saved) return;
  const { changes, error } = changedSettings();
  if (error) return showFormError(error);
  if (Object.keys(changes).length === 0) {
    showFormError('');
    showSuccess('Nothing to save.');
    return;
  }

  const button = document.getElementById('settingsSaveBtn');
  button.disabled = true;
  try {
    saved = await adminUpdateSettings(changes);
    fillForm(saved);
    showFormError('');
    showSuccess('Settings saved. They apply at once.');
  } catch (err) {
    // The server checks the ranges and says which value is wrong.
    showFormError(err.message);
  } finally {
    button.disabled = false;
  }
}

function showFormError(message) {
  const el = document.getElementById('settingsError');
  el.textContent = message || '';
  el.hidden = !message;
}

function labelOf(input) {
  return document.querySelector(`label[for="${input.id}"]`)?.textContent || input.name;
}
