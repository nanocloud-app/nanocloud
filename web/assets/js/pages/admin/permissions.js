/**
 * admin/permissions.js
 * The four write permissions as a row of checkboxes, used for users, the
 * public visitor and the defaults for new users.
 */

import { h } from '../console.js';

/** The permissions in display order, with their labels. */
export const PERMISSIONS = [
  { key: 'upload', label: 'Upload', title: 'Upload files and create folders' },
  { key: 'rename', label: 'Rename', title: 'Rename files and folders' },
  { key: 'move', label: 'Move', title: 'Move files and folders' },
  { key: 'delete', label: 'Delete', title: 'Delete files and folders' },
];

/**
 * Fills `container` with one checkbox per permission, set from
 * `permissions`. `onChange(permissions)` is called with all four after
 * each click. A `disabled` row shows the values but cannot be changed.
 */
export function renderPermissions(container, permissions, { onChange, disabled = false } = {}) {
  // Keep a fieldset's <legend>; replace everything after it.
  const legend = container.querySelector(':scope > legend');
  container.replaceChildren(...(legend ? [legend] : []));
  for (const { key, label, title } of PERMISSIONS) {
    const box = h('input', {
      type: 'checkbox',
      checked: !!permissions?.[key],
      disabled,
      dataset: { permission: key },
    });
    if (onChange) box.addEventListener('change', () => onChange(readPermissions(container)));
    container.append(h('label', { className: 'checkbox-label', title }, box, h('span', {}, label)));
  }
}

/** The permissions currently ticked in `container`. */
export function readPermissions(container) {
  const permissions = {};
  for (const box of container.querySelectorAll('input[data-permission]')) {
    permissions[box.dataset.permission] = box.checked;
  }
  return permissions;
}

/** Whether two permission sets are the same. */
export function samePermissions(a, b) {
  return PERMISSIONS.every(({ key }) => !!a?.[key] === !!b?.[key]);
}
