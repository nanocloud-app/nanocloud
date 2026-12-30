// main.js
// Modern frontend entrypoint (ES module).
// Wires DOM events, initializes UI modules, loads the visitor (api/v1/me)
// and the folder named in the URL (#/a/b), and delegates uploads to the
// uploader orchestrator.

import {
  DRAG_HOVER_CLASS,
} from './constants.js';
import { openModal, closeModal } from './ui/modal.js';
import { promptDialog } from './ui/dialog.js';
import {
  getCurrentPath,
  setCurrentPath,
  hasExistingName,
  setSession,
  getSession,
  isAdmin,
  isOperationAllowed,
  showHiddenItems,
  setShowHiddenItems,
  setThumbnailsEnabled,
} from './state.js';
import { deselectAll } from './ui/selection.js';
import { updateSelectionButtonStates } from './ui/list.js';
import { parentPath, sanitizeSegment, formatBytes, extractFilesFromDataTransfer, extractFilesFromFileList } from './utils.js';
import { initProgress, showFab } from './ui/progress.js';
import { initList, fetchAndRenderList, buildContextMenuItems, redrawThumbnails } from './ui/list.js';
import { initToast, showError, showInfo, showPending } from './ui/toast.js';
import { requestRefresh as stateRequestRefresh, setCurrentPathWithRefresh } from './state.js';
import { getMe, getInfo, logout, createFolder } from './api.js';
import { navigateTo, parseLocation, replaceLocation } from './nav.js';
import { applyViewLocation } from './ui/viewer/launcher.js';
import { uploadFiles } from './uploader.js';
import { renderUpdateSection } from './updateChecker.js';
import { isSearchActive, resetSearch } from './ui/filterSort.js';
import { setHideSearchModalCallback, setToastCallbacks } from './ui/filterSort.js';
import { initInputHandlers } from './ui/inputHandlers.js';
import { initTheme } from './ui/theme.js';
import { initNav, renderAccountNav } from './ui/nav.js';
import { adoptServerPrefs } from './prefs.js';
import { initStaleBuildBanner } from './banners.js';

// =====================================
// DOM REFERENCES (grouped by concern)
// =====================================
const DOM = {
  // Modal & FAB elements
  fabUpload: document.getElementById('fabUpload'),
  uploadModal: document.getElementById('uploadModal'),
  modalClose: document.getElementById('modalClose'),
  modalFileInput: document.getElementById('modalFileInput'),
  modalDropArea: document.getElementById('modalDropArea'),

  // Progress tracking
  uploadSection: document.getElementById('uploadSection'),
  uploadProgressList: document.getElementById('uploadProgressList'),
  closeUploadBtn: document.getElementById('closeUploadBtn'),

  // Message containers
  toastContainer: document.getElementById('toastContainer'),

  // File list & navigation
  fileList: document.getElementById('fileList'),
  emptyState: document.getElementById('emptyState'),
  breadcrumbs: document.getElementById('breadcrumbs'),
  refreshBtn: document.getElementById('refreshBtn'),
  listLoading: document.getElementById('listLoading'),
  upBtn: document.getElementById('upBtn'),
  newFolderBtn: document.getElementById('newFolderBtn'),

  // View controls
  gridViewBtn: document.getElementById('gridViewBtn'),
  listViewBtn: document.getElementById('listViewBtn'),

  // Selection system
  selectionBar: document.getElementById('selectionBar'),
  selectionInfo: document.getElementById('selectionInfo'),

  // Storage meter
  storageText: document.getElementById('storageText'),
  storageBar: document.getElementById('storageBar'),

  // User menu (header)
  logoutBtn: document.getElementById('logoutBtn'),
  loginLink: document.getElementById('loginLink'),
  adminLink: document.getElementById('adminLink'),
  accountLink: document.getElementById('accountLink'),

  // Hidden items option (admins only, in the View group of the header)
  hiddenItemsSection: document.getElementById('hiddenItemsSection'),
  showHiddenCheckbox: document.getElementById('showHiddenCheckbox'),

  // Info modal
  helpGuideBtn: document.getElementById('helpGuideBtn'),
  infoModal: document.getElementById('infoModal'),
  infoModalClose: document.getElementById('infoModalClose'),

  // Search modal
  searchTriggerBtn: document.getElementById('searchTriggerBtn'),
  searchModal: document.getElementById('searchModal'),
  searchModalClose: document.getElementById('searchModalClose'),
  searchInput: document.getElementById('searchInput'),
  clearSearchBtn: document.getElementById('clearSearchBtn'),
  deepSearchCheckbox: document.getElementById('deepSearchCheckbox'),
};

// =====================================
// MODULE INITIALIZATION
// =====================================
function initializeModules() {
  // Initialize theme system (must be first so the correct theme is
  // applied before any other UI module renders content)
  initTheme();
  initNav();

  // Initialize toast notification system
  initToast({
    toastContainer: DOM.toastContainer,
  });

  // Wire toast functions into filterSort.js via explicit setters instead of
  // window globals.  This keeps the dependency visible and testable.
  setToastCallbacks({ showError, showInfo });

  // Initialize progress tracking
  initProgress({
    uploadSection: DOM.uploadSection,
    uploadProgressList: DOM.uploadProgressList,
    fabBtn: DOM.fabUpload,
    uploadModal: DOM.uploadModal,
  });

  // Initialize file list UI
  initList({
    fileListEl: DOM.fileList,
    emptyStateEl: DOM.emptyState,
    breadcrumbsEl: DOM.breadcrumbs,
    refreshBtn: DOM.refreshBtn,
    storageTextEl: DOM.storageText,
    storageBarEl: DOM.storageBar,
    listLoadingEl: DOM.listLoading,
    upBtn: DOM.upBtn,
  });
}

// =====================================
// EVENT HANDLERS - MODAL MANAGEMENT
// =====================================
function showModal() {
  // Check if search is active
  if (isSearchActive()) {
    showError('Cannot upload files while search is active. Clear search first.');
    return;
  }

  // Check if uploads are allowed
  const check = isOperationAllowed('upload');
  if (!check.allowed) {
    showError(check.reason);
    return;
  }

  openModal(DOM.uploadModal);
}

function hideModal() {
  closeModal(DOM.uploadModal);
}

function setupModalEventHandlers() {
  // FAB -> open modal
  if (DOM.fabUpload) {
    DOM.fabUpload.addEventListener('click', showModal);
  }

  // Modal close button
  if (DOM.modalClose) {
    DOM.modalClose.addEventListener('click', hideModal);
  }

  // Upload section close button
  if (DOM.closeUploadBtn) {
    DOM.closeUploadBtn.addEventListener('click', () => {
      if (DOM.uploadSection) {
        DOM.uploadSection.classList.remove('visible');
      }
    });
  }

  const hiddenFileInput = document.createElement('input');
  hiddenFileInput.type = 'file';
  hiddenFileInput.multiple = true;
  hiddenFileInput.style.display = 'none';
  document.body.appendChild(hiddenFileInput);

  const hiddenFolderInput = document.createElement('input');
  hiddenFolderInput.type = 'file';
  hiddenFolderInput.multiple = true;
  hiddenFolderInput.webkitdirectory = true;
  hiddenFolderInput.style.display = 'none';
  document.body.appendChild(hiddenFolderInput);

  // Shared handler for both inputs
  function handleSelectedFiles(files) {
    if (files && files.length > 0) {
      hideModal();
      uploadFiles(extractFilesFromFileList(files));
    }
  }

  hiddenFileInput.addEventListener('change', () => {
    handleSelectedFiles(hiddenFileInput.files);
    hiddenFileInput.value = '';
  });

  hiddenFolderInput.addEventListener('change', () => {
    handleSelectedFiles(hiddenFolderInput.files);
    hiddenFolderInput.value = '';
  });

  // Drop area click → file picker; a separate "Select Folder" element in the HTML
  // should trigger hiddenFolderInput.click() if present.
  if (DOM.modalDropArea) {
    DOM.modalDropArea.addEventListener('click', () => {
      hiddenFileInput.click();
    });
  }

  // Allow any element with data-action="select-folder" to open the folder picker.
  document.querySelectorAll('[data-action="select-folder"]').forEach(el => {
    el.addEventListener('click', (e) => {
      e.stopPropagation();
      hiddenFolderInput.click();
    });
  });

  // Info modal handlers
  setupInfoModalHandlers();

  // Search modal handlers
  setupSearchModalHandlers();
}

// =====================================
// EVENT HANDLERS - SEARCH MODAL
// =====================================
function showSearchModal() {
  if (DOM.searchModal) {
    openModal(DOM.searchModal);
    // Focus the search input
    if (DOM.searchInput) {
      setTimeout(() => DOM.searchInput.focus(), 100);
    }
  }
}

function hideSearchModal() {
  if (DOM.searchModal) {
    closeModal(DOM.searchModal);
  }
}

// Wire hideSearchModal into filterSort.js via explicit setter instead of window global.
setHideSearchModalCallback(hideSearchModal);

function setupSearchModalHandlers() {
  // Search trigger button
  if (DOM.searchTriggerBtn) {
    DOM.searchTriggerBtn.addEventListener('click', showSearchModal);
  }

  // Search modal close button
  if (DOM.searchModalClose) {
    DOM.searchModalClose.addEventListener('click', hideSearchModal);
  }

  // Close search modal when clicking outside
  if (DOM.searchModal) {
    DOM.searchModal.addEventListener('click', (e) => {
      if (e.target === DOM.searchModal) {
        hideSearchModal();
      }
    });
  }
}

// =====================================
// EVENT HANDLERS - INFO MODAL
// =====================================
function showInfoModal() {
  if (DOM.infoModal) {
    openModal(DOM.infoModal);
  }
}

function hideInfoModal() {
  if (DOM.infoModal) {
    closeModal(DOM.infoModal);
  }
}

/** Opens the guide (Help item, F1) and looks up the update status. */
function openGuide() {
  showInfoModal();
  // The update status is only looked up while the dialog is open.
  const container = document.getElementById('updateSectionContainer');
  if (container) renderUpdateSection(container);
}

function setupInfoModalHandlers() {
  DOM.helpGuideBtn?.addEventListener('click', openGuide);

  // Info modal close button
  if (DOM.infoModalClose) {
    DOM.infoModalClose.addEventListener('click', hideInfoModal);
  }

  // Close info modal when clicking outside
  if (DOM.infoModal) {
    DOM.infoModal.addEventListener('click', (e) => {
      if (e.target === DOM.infoModal) {
        hideInfoModal();
      }
    });
  }
}

// =====================================
// EVENT HANDLERS - DRAG & DROP
// =====================================
function setupDragDropHandlers() {
  setupDropArea(DOM.modalDropArea);
}

function setupDropArea(element) {
  if (!element) return;

  ['dragenter', 'dragover'].forEach(eventName => {
    element.addEventListener(eventName, handleDragEnterOver, false);
  });

  ['dragleave', 'drop'].forEach(eventName => {
    element.addEventListener(eventName, handleDragLeaveDrop, false);
  });

  element.addEventListener('drop', handleFileDrop, false);
}

function handleDragEnterOver(event) {
  event.preventDefault();
  event.stopPropagation();
  event.currentTarget.classList.add(DRAG_HOVER_CLASS);
}

function handleDragLeaveDrop(event) {
  event.preventDefault();
  event.stopPropagation();
  event.currentTarget.classList.remove(DRAG_HOVER_CLASS);
}

async function handleFileDrop(event) {
  const dataTransfer = event.dataTransfer;
  if (!dataTransfer) return;

  if (dataTransfer.items && dataTransfer.items.length > 0) {
    hideModal();
    try {
      const fileItems = await extractFilesFromDataTransfer(dataTransfer.items);
      if (fileItems.length > 0) {
        uploadFiles(fileItems);
      }
    } catch (err) {
      console.error('Error extracting files from drop:', err);
      const files = dataTransfer.files;
      if (files && files.length > 0) {
        const fileItems = extractFilesFromFileList(files);
        uploadFiles(fileItems);
      }
    }
  } else if (dataTransfer.files && dataTransfer.files.length > 0) {
    hideModal();
    const fileItems = extractFilesFromFileList(dataTransfer.files);
    uploadFiles(fileItems);
  }
}

// =====================================
// EVENT HANDLERS - NAVIGATION
// =====================================
function setupNavigationEventHandlers() {
  // Up button
  if (DOM.upBtn) {
    DOM.upBtn.addEventListener('click', handleNavigationUp);
  }

  // New folder button
  if (DOM.newFolderBtn) {
    DOM.newFolderBtn.addEventListener('click', handleCreateFolder);
  }

  // Refresh button
  if (DOM.refreshBtn) {
    DOM.refreshBtn.addEventListener('click', () => {
      stateRequestRefresh(true);
    });
  }
}

/**
 * Navigate one directory up.
 * Also pushes a history state so the browser back button stays consistent.
 */
function handleNavigationUp() {
  if (getCurrentPath() === '') return;
  // Clear any active selection before navigating — consistent with breadcrumb behaviour
  deselectAll();
  // Adds a history entry, so browser back / swipe-back stays consistent.
  navigateTo(parentPath(getCurrentPath()));
}

async function handleCreateFolder() {
  // Check if search is active
  if (isSearchActive()) {
    showError('Cannot create folders while search is active. Clear search first.');
    return;
  }

  // Check if uploads are allowed (creating folders is an upload operation)
  const check = isOperationAllowed('upload');
  if (!check.allowed) {
    showError(check.reason);
    return;
  }

  // Close the upload modal if it's open
  hideModal();

  const name = await promptDialog('New folder name:', { confirmLabel: 'Create' });
  if (name == null) return;

  const trimmed = String(name).trim();
  if (trimmed === '') {
    showError('Folder name cannot be empty.');
    return;
  }

  // Client-side duplicate check (raw and sanitized variants)
  const sanitized = sanitizeSegment(trimmed);
  if (hasExistingName(trimmed) || (sanitized && hasExistingName(sanitized))) {
    showError(`Folder "${trimmed}" already exists.`);
    return;
  }

  const pending = showPending(`Creating folder "${trimmed}"…`);
  try {
    await createFolder(getCurrentPath(), trimmed);
    pending.resolve('success', `Created folder "${trimmed}".`);
    stateRequestRefresh(true);
  } catch (err) {
    pending.resolve('error', `Error creating folder: ${err.message || err}`);
  }
}

// =====================================
// APPLICATION BOOTSTRAP
// =====================================
async function initializeApp() {
  // First, so an outdated tab is detected even if the rest fails to start.
  initStaleBuildBanner();

  try {
    // Initialize all UI modules
    initializeModules();

    // Setup all event handlers
    setupModalEventHandlers();
    setupDragDropHandlers();
    setupNavigationEventHandlers();

    // Initialize consolidated input handlers (keyboard + touch + mouse buttons)
    // Must be called AFTER initList() so buildContextMenuItems is ready
    initInputHandlers({
      // Global / navigation callbacks
      onUpload:      showModal,
      onRefresh:     () => stateRequestRefresh(true),
      onHelp:        openGuide,
      onCloseModals: () => {
        hideModal();
        hideInfoModal();
        hideSearchModal();
        // Close rename modal if open — triggers existing handleCancel + cleanup in itemActions.js
        document.getElementById('renameCancelBtn')?.click();
        // Close move modal if open — triggers existing handleCancel + cleanup in itemActions.js
        document.getElementById('moveCancelBtn')?.click();
      },
      onNavigateUp:  handleNavigationUp,

      // Item action callbacks (from itemActions.js, wired through list.js)
      onDelete: () => {
        // Dynamically import to avoid circular dependency at module load time
        import('./ui/itemActions.js').then(m => m.deleteSelectedItems());
      },
      onRename: () => {
        import('./ui/itemActions.js').then(m => m.renameSelectedItem());
      },
      onMove: () => {
        import('./ui/itemActions.js').then(m => m.moveSelectedItems());
      },

      // Long-press menu (from list.js). A tap is an ordinary click, which
      // list.js handles itself.
      onMenuBuild:  buildContextMenuItems,

      // File list element for touch event binding
      fileListEl: DOM.fileList,
    });

    // Open the folder named in the URL (#/a/b), if any. Set NOW, before
    // setupGlobalEventHandlers() stamps it into the initial history entry,
    // so browser-back from a subfolder returns to this folder.
    const start = parseLocation();
    setCurrentPath(start.folder);

    // Setup global drag-and-drop and browser history handlers
    setupGlobalEventHandlers(start);
    setupUserMenu();
    setupHiddenItemsOption();

    // Not awaited: the list does not wait to learn about optional features.
    loadCapabilities();

    // Who is this? Needed before listing: admins may see hidden items.
    await loadSession();

    // Load initial file listing, then the file named in the URL
    // (#/a?view=b.jpg), if any
    await fetchAndRenderList();
    if (start.view) applyViewLocation(start.folder, start.view);

    // Ensure FAB is visible on first load
    showFab();

  } catch (error) {
    console.error('Failed to initialize app:', error);
    showError('Failed to initialize application');
  }
}

/** Asks which optional features are on (api/v1/info). */
async function loadCapabilities() {
  try {
    const { capabilities } = await getInfo();
    setThumbnailsEnabled(capabilities?.thumbnails);
    if (capabilities?.thumbnails) redrawThumbnails();
  } catch (error) {
    console.warn('Failed to load the server information:', error);
  }
}

/**
 * Loads the visitor (api/v1/me) and adapts the UI to what they may do.
 * Until this succeeds, every change is disabled.
 */
async function loadSession() {
  try {
    const me = await getMe();
    setSession(me);
    // The account's saved preferences (theme, view, sort) win over this
    // browser's; the list applies them before its first render.
    adoptServerPrefs(me.preferences, { admin: me.principal === 'admin' });
  } catch (error) {
    console.warn('Failed to load the session:', error);
    showError(`Cannot load your account: ${error.message || error}`);
  }
  renderUserMenu();
  updateUIForConfiguration();
}

/**
 * Update UI controls based on the visitor's permissions.
 */
function updateUIForConfiguration() {
  const getTooltip = (operation) => isOperationAllowed(operation).reason;

  const uploadAllowed = isOperationAllowed('upload').allowed;

  if (DOM.fabUpload) {
    DOM.fabUpload.disabled = !uploadAllowed;
    DOM.fabUpload.title = uploadAllowed ? 'Upload files' : getTooltip('upload');
    if (!uploadAllowed) {
      DOM.fabUpload.style.opacity = '0.5';
      DOM.fabUpload.style.cursor  = 'not-allowed';
    } else {
      DOM.fabUpload.style.opacity = '';
      DOM.fabUpload.style.cursor  = '';
    }
  }

  if (DOM.newFolderBtn) {
    DOM.newFolderBtn.disabled = !uploadAllowed;
    DOM.newFolderBtn.title = uploadAllowed ? 'Create new folder' : getTooltip('upload');
    if (!uploadAllowed) {
      DOM.newFolderBtn.style.opacity = '0.5';
      DOM.newFolderBtn.style.cursor  = 'not-allowed';
    } else {
      DOM.newFolderBtn.style.opacity = '';
      DOM.newFolderBtn.style.cursor  = '';
    }
  }

  if (!uploadAllowed) {
    document.body.classList.add('uploads-disabled');
  } else {
    document.body.classList.remove('uploads-disabled');
  }

  updateSelectionButtonStates();
}

// =====================================
// GLOBAL EVENT HANDLERS
// (drag-and-drop + browser history navigation)
// Note: keyboard shortcuts and mouse back button are handled by inputHandlers.js
// =====================================
function setupGlobalEventHandlers(start) {
  // Stamp the initial page-load history entry with the start location.
  // The browser never sets state on the very first entry (state === null).
  // Without this, a mobile swipe-back to the first entry fires popstate with
  // e.state === null and the handler below has nothing to navigate to.
  replaceLocation(start.folder, start.view);

  // Global drag and drop for the entire page
  let dragCounter = 0;

  document.addEventListener('dragenter', (e) => {
    e.preventDefault();
    dragCounter++;
    if (dragCounter === 1) {
      document.body.classList.add('drag-active');
    }
  });

  document.addEventListener('dragleave', (e) => {
    e.preventDefault();
    dragCounter--;
    if (dragCounter === 0) {
      document.body.classList.remove('drag-active');
    }
  });

  document.addEventListener('dragover', (e) => {
    e.preventDefault();
  });

  document.addEventListener('drop', async (e) => {
    e.preventDefault();
    dragCounter = 0;
    document.body.classList.remove('drag-active');

    if (isSearchActive()) {
      showError('Cannot upload files while search is active. Clear search first.');
      return;
    }

    const check = isOperationAllowed('upload');
    if (!check.allowed) {
      showError(check.reason);
      return;
    }

    const dataTransfer = e.dataTransfer;
    if (!dataTransfer) return;

    if (dataTransfer.items && dataTransfer.items.length > 0) {
      try {
        const fileItems = await extractFilesFromDataTransfer(dataTransfer.items);
        if (fileItems.length > 0) {
          uploadFiles(fileItems);
        }
      } catch (err) {
        console.error('Error extracting files from drop:', err);
        const files = dataTransfer.files;
        if (files && files.length > 0) {
          const fileItems = extractFilesFromFileList(files);
          uploadFiles(fileItems);
        }
      }
    } else if (dataTransfer.files && dataTransfer.files.length > 0) {
      const fileItems = extractFilesFromFileList(dataTransfer.files);
      uploadFiles(fileItems);
    }
  });

  // ── Browser history navigation (back button / swipe-back / touch back) ──
  // When the user navigates into a folder, list.js pushes a history state.
  // Pressing back pops that state and we go where it points.
  window.addEventListener('popstate', (e) => applyLocation(e.state));

  // Handle visibility change (refresh when tab becomes visible again)
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible') {
      stateRequestRefresh();
    }
  });
}

/**
 * Shows what a history entry names (see nav.js for its shape): its folder,
 * and the file in the viewer, if any.
 *
 * @param {{path: string, view: string|null}|null} state - The entry's
 *   state; null when the fragment was edited by hand or a `#/` link inside
 *   the page was followed.
 */
function applyLocation(state) {
  // Clear any active selection before navigating — consistent with breadcrumb behaviour
  deselectAll();

  let path;
  let view;
  if (state && typeof state.path === 'string') {
    // An entry added by navigateTo() or the viewer (or the initial one, see above)
    path = state.path;
    view = typeof state.view === 'string' ? state.view : null;
  } else {
    // The fragment names the location. Stamp it into the entry so a later
    // back/forward lands here again.
    ({ folder: path, view } = parseLocation());
    replaceLocation(path, view);
    resetSearch();
  }

  // The viewer opens, moves or closes; the list shows the folder (a no-op
  // when it already does, as when the viewer opens or closes over it).
  applyViewLocation(path, view);
  setCurrentPathWithRefresh(path);
}

// =====================================
// USER MENU & HIDDEN ITEMS
// =====================================

/** Wires the header's Log out button. */
function setupUserMenu() {
  if (!DOM.logoutBtn) return;
  DOM.logoutBtn.addEventListener('click', async () => {
    DOM.logoutBtn.disabled = true;
    try {
      await logout();
    } catch (error) {
      // The session is gone on the server side either way, or the server
      // is unreachable; the login page will tell.
      console.warn('Logout failed:', error);
    }
    window.location.replace('login');
  });
}

/**
 * Fills the Account group of the header (who is logged in, Account and
 * Admin links, Log out or Log in). Admins also get the hidden-items option.
 */
function renderUserMenu() {
  const { user } = getSession();
  renderAccountNav({ user, admin: isAdmin() });

  if (DOM.hiddenItemsSection) DOM.hiddenItemsSection.hidden = !isAdmin();
  if (DOM.showHiddenCheckbox) DOM.showHiddenCheckbox.checked = showHiddenItems();
}

/** Wires the admin-only "show hidden items" checkbox. */
function setupHiddenItemsOption() {
  if (!DOM.showHiddenCheckbox) return;
  DOM.showHiddenCheckbox.addEventListener('change', () => {
    setShowHiddenItems(DOM.showHiddenCheckbox.checked);
    stateRequestRefresh(true);
  });
}

// =====================================
// SINGLE ENTRY POINT
// =====================================

initializeApp().catch(error => {
  console.error('Application failed to start:', error);
});
