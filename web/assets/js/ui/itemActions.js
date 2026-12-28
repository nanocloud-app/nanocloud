// ui/itemActions.js
// File and directory operations (open in a new tab, download, share,
// rename, move, delete) and whether they are allowed, shared by the list
// and the viewer. Rename, move and delete resolve with
// what happened, so the caller can follow the item.
//
// Move and delete send all chosen items in one request. The server handles
// each item on its own and reports which ones failed and why, so one locked
// file does not stop the rest.

import { listFolder, renameItem, moveItems, deleteItems, contentUrl } from '../api.js';
import { folderLink } from '../nav.js';
import { getCurrentPath, requestRefresh, showHiddenItems, itemId, findVisibleItem, isOperationAllowed } from '../state.js';
import { joinPath } from '../utils.js';
import { MODAL_HIDDEN_CLASS } from '../constants.js';
import { openModal, closeModal } from './modal.js';
import { confirmDialog } from './dialog.js';
import { showSuccess, showError, showWarning, showPending } from './toast.js';
import { setButtonBusy, setDisabled, setItemsPending } from './busy.js';
import { getSelectedItems, deselectAll } from './selection.js';
import { getSearchMode, removeSearchResult, renameSearchResult, moveSearchResult } from './filterSort.js';

/** Per-item failures shown as separate toasts; the rest are summarised. */
const MAX_FAILURE_TOASTS = 3;

/**
 * The storage path of an item: deep search results carry it, items of the
 * open folder are inside the current path.
 * @param {Object} item
 * @returns {string}
 */
export function itemPath(item) {
  return item.fullPath || joinPath(getCurrentPath(), item.name);
}

/** The last segment of a path. */
function baseName(path) {
  return path.slice(path.lastIndexOf('/') + 1);
}

/** "1 item" / "3 items". */
function plural(count, noun = 'item') {
  return `${count} ${noun}${count === 1 ? '' : 's'}`;
}

/**
 * Reports a batch result (`{done, failed}` from api.js) with toasts.
 * @param {{done: string[], failed: Array<{path: string, message: string}>}} result
 * @param {string} pastTense - e.g. 'deleted'
 * @param {ReturnType<typeof showPending>|null} [pending] - When given, the
 *   first message replaces this pending toast.
 */
function reportBatch(result, pastTense, pending = null) {
  const report = (type, message) => {
    if (pending) pending.resolve(type, message);
    else if (type === 'success') showSuccess(message);
    else showError(message);
  };

  const { done, failed } = result;
  if (done.length === 1 && failed.length === 0) {
    report('success', `${capitalize(pastTense)} "${baseName(done[0])}"`);
  } else if (done.length > 0) {
    report('success', `Successfully ${pastTense} ${plural(done.length)}`);
  }

  failed.slice(0, MAX_FAILURE_TOASTS).forEach(failure => {
    report('error', `"${baseName(failure.path)}": ${failure.message}`);
  });
  if (failed.length > MAX_FAILURE_TOASTS) {
    report('error', `${plural(failed.length)} could not be ${pastTense}`);
  }
  pending?.dismiss();
}

/** "Deleting "a.txt"…" / "Deleting 3 items…". */
function pendingMessage(verb, items) {
  return items.length === 1
    ? `${verb} "${items[0].name}"…`
    : `${verb} ${plural(items.length)}…`;
}

function capitalize(text) {
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/**
 * Resolves the selected item IDs (names in a folder, full paths in deep
 * search results) to the item objects.
 * @returns {Array<Object>}
 */
function selectedItemObjects() {
  const items = [];
  for (const id of getSelectedItems()) {
    const item = findVisibleItem(id);
    if (item) items.push(item);
  }
  return items;
}

/**
 * Whether an operation on items can be offered now, and why not: the
 * visitor's permissions (state.js), and no moves out of deep search
 * results.
 * @param {'rename'|'move'|'delete'} operation
 * @returns {{allowed: boolean, reason: string}}
 */
export function checkItemAction(operation) {
  if (operation === 'move' && getSearchMode() === 'deep') {
    return { allowed: false, reason: 'Move not available in deep search' };
  }
  return isOperationAllowed(operation);
}

/** Opens a file in a new tab: the browser shows it, or downloads it. */
export function openInNewTab(item) {
  window.open(contentUrl(itemPath(item)), '_blank', 'noopener');
}

/**
 * Saves a file. The server sends it as an attachment, so the browser
 * downloads it and the page stays where it is.
 * @param {Object} item - A file of the list
 */
export function downloadItem(item) {
  const link = document.createElement('a');
  link.href = contentUrl(itemPath(item), { download: true });
  link.download = '';
  link.rel = 'noopener';
  document.body.appendChild(link);
  link.click();
  link.remove();
}

/**
 * Copy text to clipboard with fallback for older browsers
 * @param {string} text - Text to copy
 * @returns {Promise<boolean>} - Success status
 */
async function copyToClipboard(text) {
  // Try modern Clipboard API first
  if (navigator.clipboard && navigator.clipboard.writeText) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch (err) {
      console.warn('Clipboard API failed, trying fallback:', err);
    }
  }
  
  // Fallback for older browsers or insecure contexts
  try {
    const textarea = document.createElement('textarea');
    textarea.value = text;
    textarea.style.position = 'fixed';
    textarea.style.left = '-9999px';
    textarea.style.top = '-9999px';
    textarea.setAttribute('readonly', '');
    document.body.appendChild(textarea);
    
    textarea.select();
    textarea.setSelectionRange(0, textarea.value.length);
    
    const success = document.execCommand('copy');
    document.body.removeChild(textarea);
    
    return success;
  } catch (err) {
    console.error('Fallback clipboard copy failed:', err);
    return false;
  }
}

/**
 * Generate share URL for an item: a deep link for folders, a download link
 * for files. Either way the server checks the visitor's access when the
 * link is opened.
 * @param {Object} item - Item to share
 * @returns {string} - Share URL
 */
function getShareUrl(item) {
  const path = itemPath(item);
  if (item.type === 'dir') {
    return folderLink(path);
  }
  return new URL(contentUrl(path, { download: true }), window.location.href).href;
}

/**
 * Share selected item (only works with single selection)
 * @param {Object} targetItem - Optional specific item to share
 */
export async function shareSelectedItem(targetItem = null) {
  let item = targetItem;
  
  if (!item) {
    const selectedItems = getSelectedItems();
    if (selectedItems.size !== 1) {
      showWarning('Please select exactly one item to share');
      return;
    }
    
    item = findVisibleItem(Array.from(selectedItems)[0]);

    if (!item) {
      showError('Item not found');
      return;
    }
  }

  try {
    const shareUrl = getShareUrl(item);
    const success = await copyToClipboard(shareUrl);
    
    if (success) {
      const message = item.type === 'dir' ? 'Folder link copied' : 'Download link copied';
      showSuccess(message);
    } else {
      showError('Failed to copy link to clipboard');
    }
  } catch (err) {
    showError(`Error generating share link: ${err.message || err}`);
  }
}

/**
 * Delete a single item (the 🗑️ button on an item).
 * @param {Object} entry - Item to delete
 * @returns {Promise<{deleted: string[]}|null>} The paths deleted, or null
 *   if the user cancelled.
 */
export async function deleteItem(entry) {
  const message = entry.type === 'dir'
    ? `Delete folder "${entry.name}" and all its contents?`
    : `Delete "${entry.name}"?`;
  if (!(await confirmDialog(message, { confirmLabel: 'Delete', danger: true }))) return null;
  return deleteAndReport([entry]);
}

/**
 * Delete the selected items (or the given ones).
 * @param {Array} targetItems - Optional array of specific items to delete
 * @returns {Promise<{deleted: string[]}|null>} As deleteItem.
 */
export async function deleteSelectedItems(targetItems = null) {
  const items = targetItems || selectedItemObjects();
  if (items.length === 0) return null;

  const message = items.length === 1
    ? `Delete "${items[0].name}"?`
    : `Delete ${items.length} selected items?`;
  if (!(await confirmDialog(message, { confirmLabel: 'Delete', danger: true }))) return null;

  const outcome = await deleteAndReport(items);
  deselectAll();
  return outcome;
}

/** Deletes items in one request and updates the UI. Resolves with `{deleted}`. */
async function deleteAndReport(items) {
  const ids = items.map(itemId);
  let deleted = [];
  setItemsPending(ids, true);
  const pending = showPending(pendingMessage('Deleting', items));
  try {
    const result = await deleteItems(items.map(itemPath));
    deleted = result.done;
    reportBatch(result, 'deleted', pending);

    // requestRefresh only reloads the open folder, so deep search results
    // are updated by hand.
    // An item inside a deleted folder is reported only as that folder.
    if (getSearchMode() === 'deep') {
      const isGone = path => result.done.some(done => path === done || path.startsWith(done + '/'));
      items
        .filter(item => isGone(itemPath(item)))
        .forEach(item => removeSearchResult(itemId(item)));
    }
  } catch (err) {
    pending.resolve('error', `Error deleting: ${err.message || err}`);
  }
  // Rows that were not deleted take clicks again; the refresh below
  // redraws the list anyway.
  setItemsPending(ids, false);
  requestRefresh(true);
  return { deleted };
}

/**
 * Rename selected item (only works with single selection)
 * @param {Object} targetItem - Optional specific item to rename
 * @returns {Promise<{renamed: {from: string, to: string}}|null>} Settles
 *   when the rename dialog closes: the old and new path, or null if
 *   nothing was renamed.
 */
export async function renameSelectedItem(targetItem = null) {
  let item = targetItem;

  if (!item) {
    const selectedItems = getSelectedItems();
    if (selectedItems.size !== 1) {
      showWarning('Please select exactly one item to rename');
      return null;
    }

    item = findVisibleItem(Array.from(selectedItems)[0]);

    if (!item) {
      showError('Item not found');
      return null;
    }
  }

  const itemName = item.name;
  
  // Show rename modal
  const renameModal = document.getElementById('renameModal');
  const renameInput = document.getElementById('renameInput');
  const renameConfirmBtn = document.getElementById('renameConfirmBtn');
  const renameCancelBtn = document.getElementById('renameCancelBtn');
  const renameModalClose = document.getElementById('renameModalClose');
  const renameModalMessages = document.getElementById('renameModalMessages');
  
  if (!renameModal || !renameInput) {
    showError('Rename modal not found');
    return null;
  }
  
  // Clear previous messages
  renameModalMessages.innerHTML = '';
  
  // Set current name
  renameInput.value = itemName;
  openModal(renameModal);
  renameInput.focus();
  // Select only the name of a file so typing keeps its extension; folders,
  // dotfiles and names without an extension select in full.
  const dot = item.type === 'dir' ? -1 : itemName.lastIndexOf('.');
  renameInput.setSelectionRange(0, dot > 0 ? dot : itemName.length);

  let settle;
  const outcome = new Promise(resolve => { settle = resolve; });

  // Handle rename confirmation
  // Guards against a second Enter while the first rename is on its way.
  let busy = false;

  const handleRename = async () => {
    if (busy) return;
    const newName = renameInput.value.trim();
    
    if (!newName) {
      const msg = document.createElement('div');
      msg.className = 'upload-error-message';
      msg.textContent = 'Please enter a new name';
      renameModalMessages.replaceChildren(msg);
      return;
    }
    
    if (newName === itemName) {
      handleCancel();
      return;
    }
    
    // While the request runs the modal cannot be closed: its buttons are
    // shared with the next rename, which must not see this one's state.
    busy = true;
    const locked = [renameCancelBtn, renameModalClose, renameInput];
    setButtonBusy(renameConfirmBtn, 'Renaming…');
    setDisabled(locked, true);
    try {
      const from = itemPath(item);
      const { path: to } = await renameItem(from, newName);
      // Done with this modal: its listeners must not fire for the next one.
      cleanup();
      settle({ renamed: { from, to } });

      showSuccess(`Renamed "${itemName}" to "${newName}"`);
      
      // If in deep search, update the item in the search results
      if (getSearchMode() === 'deep') {
        renameSearchResult(itemId(item), newName);
      }
      
      closeModal(renameModal);
      deselectAll();
      requestRefresh(true);
    } catch (err) {
      const msg = document.createElement('div');
      msg.className = 'upload-error-message';
      msg.textContent = `Error: ${err.message || err}`;
      renameModalMessages.replaceChildren(msg);
    } finally {
      busy = false;
      setButtonBusy(renameConfirmBtn, null);
      setDisabled(locked, false);
      // Still open after an error: let the user correct the name.
      if (!renameModal.classList.contains(MODAL_HIDDEN_CLASS)) renameInput.focus();
    }
  };
  
  // Handle cancel
  const handleCancel = () => {
    closeModal(renameModal);
    cleanup();
    settle(null);
  };

  // Cleanup function
  const cleanup = () => {
    renameConfirmBtn.removeEventListener('click', handleRename);
    renameCancelBtn.removeEventListener('click', handleCancel);
    renameModalClose.removeEventListener('click', handleCancel);
    renameInput.removeEventListener('keypress', handleKeyPress);
  };
  
  // Handle Enter key
  const handleKeyPress = (e) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      handleRename();
    }
  };
  
  // Add event listeners
  renameConfirmBtn.addEventListener('click', handleRename);
  renameCancelBtn.addEventListener('click', handleCancel);
  renameModalClose.addEventListener('click', handleCancel);
  renameInput.addEventListener('keypress', handleKeyPress);
  return outcome;
}

/**
 * Move selected items (or the given ones) into a folder chosen in the
 * move modal.
 * @param {Array} targetItems - Optional array of specific items to move
 * @returns {Promise<{moved: string[], to: string}|null>} Settles when the
 *   move dialog closes: the paths moved and the folder they went to, or
 *   null if the user cancelled.
 */
export async function moveSelectedItems(targetItems = null) {
  const items = targetItems || selectedItemObjects();
  if (items.length === 0) return null;

  // Show move modal
  const moveModal = document.getElementById('moveModal');
  const folderTree = document.getElementById('folderTree');
  const moveConfirmBtn = document.getElementById('moveConfirmBtn');
  const moveCancelBtn = document.getElementById('moveCancelBtn');
  const moveModalClose = document.getElementById('moveModalClose');
  const moveModalMessages = document.getElementById('moveModalMessages');

  if (!moveModal || !folderTree) {
    showError('Move modal not found');
    return null;
  }

  /** Shows an error line inside the modal. */
  const showModalError = (text) => {
    const msg = document.createElement('div');
    msg.className = 'upload-error-message';
    msg.textContent = text;
    moveModalMessages.replaceChildren(msg);
  };

  // Clear previous messages and tree
  moveModalMessages.replaceChildren();
  folderTree.innerHTML = '<div class="list-loading">Loading folders...</div>';

  openModal(moveModal);

  let settle;
  const outcome = new Promise(resolve => { settle = resolve; });

  // null until the user picks a folder ('' is the root, a valid choice).
  let selectedPath = null;
  let busy = false;

  // Build folder tree
  try {
    const folders = await loadSubfolders('');
    renderFolderTree(folders, folderTree, (path) => {
      selectedPath = path;
    });
  } catch (err) {
    folderTree.replaceChildren();
    showModalError(`Error loading folders: ${err.message || err}`);
  }

  // Handle move confirmation
  const handleMove = async () => {
    if (busy) return;
    if (selectedPath === null) {
      showModalError('Please select a destination folder');
      return;
    }

    // Items already in the chosen folder would only fail as conflicts.
    const toMove = items.filter(item => parentOf(itemPath(item)) !== selectedPath);
    if (toMove.length === 0) {
      showModalError('Please select a different folder');
      return;
    }

    // As in rename: the modal stays open, and locked, until the request ends.
    busy = true;
    const locked = [moveCancelBtn, moveModalClose];
    setButtonBusy(moveConfirmBtn, toMove.length === 1 ? 'Moving…' : `Moving ${plural(toMove.length)}…`);
    setDisabled(locked, true);
    folderTree.classList.add('is-locked');
    try {
      const result = await moveItems(toMove.map(itemPath), selectedPath);
      reportBatch(result, 'moved');

      if (getSearchMode() === 'deep') {
        const moved = new Set(result.done);
        toMove
          .filter(item => moved.has(itemPath(item)))
          .forEach(item => moveSearchResult(itemId(item), selectedPath));
      }

      closeModal(moveModal);
      cleanup();
      settle({ moved: result.done, to: selectedPath });
      deselectAll();
      requestRefresh(true);
    } catch (err) {
      // The whole request failed (e.g. the destination is gone): keep the
      // modal open so another folder can be picked.
      showModalError(`Error: ${err.message || err}`);
    } finally {
      busy = false;
      setButtonBusy(moveConfirmBtn, null);
      setDisabled(locked, false);
      folderTree.classList.remove('is-locked');
    }
  };

  // Handle cancel
  const handleCancel = () => {
    closeModal(moveModal);
    cleanup();
    settle(null);
  };

  // Cleanup function
  const cleanup = () => {
    moveConfirmBtn.removeEventListener('click', handleMove);
    moveCancelBtn.removeEventListener('click', handleCancel);
    moveModalClose.removeEventListener('click', handleCancel);
  };

  // Add event listeners
  moveConfirmBtn.addEventListener('click', handleMove);
  moveCancelBtn.addEventListener('click', handleCancel);
  moveModalClose.addEventListener('click', handleCancel);
  return outcome;
}

/** The folder containing a path ('' for top-level items). */
function parentOf(path) {
  const slash = path.lastIndexOf('/');
  return slash < 0 ? '' : path.slice(0, slash);
}

/**
 * Lists the subfolders of a folder for the move modal's tree.
 * @param {string} path - Folder to list
 * @returns {Promise<Array<{name: string, path: string, children: Array|null}>>}
 *   `children` is null until the folder has been expanded.
 */
async function loadSubfolders(path) {
  const resp = await listFolder(path, { hidden: showHiddenItems() });
  return resp.items
    .filter(item => item.type === 'dir')
    .map(folder => ({
      name: folder.name,
      path: joinPath(path, folder.name),
      children: null,
    }));
}

/** Deepest level the tree expands to (0 = the top-level folders). */
const MAX_TREE_LEVEL = 4;

/** One clickable row of the folder tree. */
function createTreeRow(label, level) {
  const row = document.createElement('div');
  row.className = 'folder-tree-item';
  row.style.paddingLeft = `${level * 16 + 8}px`;

  const icon = document.createElement('span');
  icon.className = 'folder-icon';
  icon.textContent = '📁';

  const name = document.createElement('span');
  name.className = 'folder-name';
  name.textContent = label;

  row.append(icon, name);
  return row;
}

/**
 * Render folder tree in the move modal. Clicking a folder selects it and
 * loads its subfolders below it.
 * @param {Array} folders - Folder structure
 * @param {HTMLElement} container - Container element
 * @param {Function} onSelect - Callback when folder is selected
 * @param {number} level - Current nesting level
 * @param {HTMLElement} tree - The whole tree (subtrees are rendered into a
 *   detached container first, then moved into it)
 */
function renderFolderTree(folders, container, onSelect, level = 0, tree = container) {
  container.replaceChildren();

  const select = (row, path) => {
    tree.querySelectorAll('.folder-tree-item').forEach(el => el.classList.remove('selected'));
    row.classList.add('selected');
    onSelect(path);
  };

  // Add root option
  if (level === 0) {
    const rootRow = createTreeRow('Home (Root)', 0);
    rootRow.addEventListener('click', () => select(rootRow, ''));
    container.appendChild(rootRow);
  }

  // Add folders
  folders.forEach(folder => {
    const row = createTreeRow(folder.name, level + 1);

    row.addEventListener('click', async (e) => {
      e.stopPropagation();
      select(row, folder.path);

      // Load subfolders the first time a folder is opened
      if (folder.children !== null || level >= MAX_TREE_LEVEL) return;
      folder.children = [];
      try {
        folder.children = await loadSubfolders(folder.path);
      } catch (err) {
        console.warn('Cannot load subfolders:', err);
        return;
      }
      if (folder.children.length > 0) {
        const subtree = document.createElement('div');
        renderFolderTree(folder.children, subtree, onSelect, level + 1, tree);
        row.after(...subtree.children);
      }
    });

    container.appendChild(row);
  });

  if (folders.length === 0 && level === 0) {
    const emptyMsg = document.createElement('div');
    emptyMsg.className = 'empty-state-description';
    emptyMsg.style.padding = '16px';
    emptyMsg.textContent = 'No folders available';
    container.appendChild(emptyMsg);
  }
}
