// main.js
// Modern frontend entrypoint (ES module).
// Wires DOM events, initializes UI modules, loads the visitor (api/v1/me)
// and the folder named in the URL (#/a/b), and delegates uploads to the
// uploader orchestrator.

import {
  DRAG_HOVER_CLASS,
  MODAL_HIDDEN_CLASS,
  MODAL_ARIA_HIDDEN,
} from './constants.js';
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
} from './state.js';
import { deselectAll } from './ui/selection.js';
import { updateSelectionButtonStates } from './ui/list.js';
import { parentPath, sanitizeSegment, formatBytes, extractFilesFromDataTransfer, extractFilesFromFileList } from './utils.js';
import { initProgress, showFab } from './ui/progress.js';
import { initList, fetchAndRenderList, handleItemClick, buildContextMenuItems } from './ui/list.js';
import { initToast, showSuccess, showError, showInfo } from './ui/toast.js';
import { requestRefresh as stateRequestRefresh, setCurrentPathWithRefresh } from './state.js';
import { getMe, logout, createFolder } from './api.js';
import { navigateTo, pathFromHash, replaceFolder } from './nav.js';
import { uploadFiles } from './uploader.js';
import { updateChecker } from './updateChecker.js';
import { isSearchActive, resetSearch } from './ui/filterSort.js';
import { setHideSearchModalCallback, setToastCallbacks } from './ui/filterSort.js';
import { initInputHandlers } from './ui/inputHandlers.js';
import { initTheme } from './ui/theme.js';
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
  userMenu: document.getElementById('userMenu'),
  userName: document.getElementById('userName'),
  logoutBtn: document.getElementById('logoutBtn'),
  loginLink: document.getElementById('loginLink'),
  adminLink: document.getElementById('adminLink'),
  accountLink: document.getElementById('accountLink'),

  // Hidden items option (admins only, in the View Options modal)
  hiddenItemsSection: document.getElementById('hiddenItemsSection'),
  showHiddenCheckbox: document.getElementById('showHiddenCheckbox'),

  // Info modal
  infoBtn: document.getElementById('infoBtn'),
  infoModal: document.getElementById('infoModal'),
  infoModalClose: document.getElementById('infoModalClose'),

  // Search modal
  searchTriggerBtn: document.getElementById('searchTriggerBtn'),
  searchModal: document.getElementById('searchModal'),
  searchModalClose: document.getElementById('searchModalClose'),
  searchInput: document.getElementById('searchInput'),
  clearSearchBtn: document.getElementById('clearSearchBtn'),
  deepSearchCheckbox: document.getElementById('deepSearchCheckbox'),

  // View Options modal
  viewOptionsTriggerBtn: document.getElementById('viewOptionsTriggerBtn'),
  viewOptionsModal: document.getElementById('viewOptionsModal'),
  viewOptionsModalClose: document.getElementById('viewOptionsModalClose'),
};

// =====================================
// MODULE INITIALIZATION
// =====================================
function initializeModules() {
  // Initialize theme system (must be first so the correct theme is
  // applied before any other UI module renders content)
  initTheme();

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

  DOM.uploadModal.classList.remove(MODAL_HIDDEN_CLASS);
  DOM.uploadModal.setAttribute(MODAL_ARIA_HIDDEN, 'false');
}

function hideModal() {
  DOM.uploadModal.classList.add(MODAL_HIDDEN_CLASS);
  DOM.uploadModal.setAttribute(MODAL_ARIA_HIDDEN, 'true');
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

  // View Options modal handlers
  setupViewOptionsModalHandlers();
}

// =====================================
// EVENT HANDLERS - SEARCH MODAL
// =====================================
function showSearchModal() {
  if (DOM.searchModal) {
    DOM.searchModal.classList.remove(MODAL_HIDDEN_CLASS);
    DOM.searchModal.setAttribute(MODAL_ARIA_HIDDEN, 'false');
    // Focus the search input
    if (DOM.searchInput) {
      setTimeout(() => DOM.searchInput.focus(), 100);
    }
  }
}

function hideSearchModal() {
  if (DOM.searchModal) {
    DOM.searchModal.classList.add(MODAL_HIDDEN_CLASS);
    DOM.searchModal.setAttribute(MODAL_ARIA_HIDDEN, 'true');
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
// EVENT HANDLERS - VIEW OPTIONS MODAL
// =====================================
function showViewOptionsModal() {
  if (DOM.viewOptionsModal) {
    DOM.viewOptionsModal.classList.remove(MODAL_HIDDEN_CLASS);
    DOM.viewOptionsModal.setAttribute(MODAL_ARIA_HIDDEN, 'false');
  }
}

function hideViewOptionsModal() {
  if (DOM.viewOptionsModal) {
    DOM.viewOptionsModal.classList.add(MODAL_HIDDEN_CLASS);
    DOM.viewOptionsModal.setAttribute(MODAL_ARIA_HIDDEN, 'true');
  }
}

function setupViewOptionsModalHandlers() {
  // View Options trigger button
  if (DOM.viewOptionsTriggerBtn) {
    DOM.viewOptionsTriggerBtn.addEventListener('click', showViewOptionsModal);
  }

  // View Options modal close button
  if (DOM.viewOptionsModalClose) {
    DOM.viewOptionsModalClose.addEventListener('click', hideViewOptionsModal);
  }

  // Close view options modal when clicking outside
  if (DOM.viewOptionsModal) {
    DOM.viewOptionsModal.addEventListener('click', (e) => {
      if (e.target === DOM.viewOptionsModal) {
        hideViewOptionsModal();
      }
    });
  }
}

// =====================================
// EVENT HANDLERS - INFO MODAL
// =====================================
function showInfoModal() {
  if (DOM.infoModal) {
    DOM.infoModal.classList.remove(MODAL_HIDDEN_CLASS);
    DOM.infoModal.setAttribute(MODAL_ARIA_HIDDEN, 'false');
  }
}

function hideInfoModal() {
  if (DOM.infoModal) {
    DOM.infoModal.classList.add(MODAL_HIDDEN_CLASS);
    DOM.infoModal.setAttribute(MODAL_ARIA_HIDDEN, 'true');
  }
}

function setupInfoModalHandlers() {
  // Info button -> open info modal and initialize update checker
  if (DOM.infoBtn) {
    DOM.infoBtn.addEventListener('click', async () => {
      showInfoModal();
      // Initialize update checker only when modal is opened
      await initializeUpdateChecker();
    });
  }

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

  const name = prompt('New folder name:');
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

  try {
    await createFolder(getCurrentPath(), trimmed);
    showSuccess(`Created folder "${trimmed}".`);
    stateRequestRefresh(true);
  } catch (err) {
    showError(`Error creating folder: ${err.message || err}`);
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
    // Must be called AFTER initList() so handleItemClick / buildContextMenuItems are ready
    initInputHandlers({
      // Global / navigation callbacks
      onUpload:      showModal,
      onRefresh:     () => stateRequestRefresh(true),
      onHelp:        showInfoModal,
      onCloseModals: () => {
        hideModal();
        hideInfoModal();
        hideSearchModal();
        hideViewOptionsModal();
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

      // Touch / click callbacks (from list.js)
      onItemClick:  handleItemClick,
      onMenuBuild:  buildContextMenuItems,

      // File list element for touch event binding
      fileListEl: DOM.fileList,
    });

    // Open the folder named in the URL (#/a/b), if any. Set NOW, before
    // setupGlobalEventHandlers() stamps it into the initial history entry,
    // so browser-back from a subfolder returns to this folder.
    setCurrentPath(pathFromHash());

    // Setup global drag-and-drop and browser history handlers
    setupGlobalEventHandlers();
    setupUserMenu();
    setupHiddenItemsOption();

    // Who is this? Needed before listing: admins may see hidden items.
    await loadSession();

    // Load initial file listing
    await fetchAndRenderList();

    // Ensure FAB is visible on first load
    showFab();

    // Show welcome message
    const greeting = getSession().user ? `Welcome, ${getSession().user.username}!` : 'Welcome to NanoCloud!';
    const hint = isOperationAllowed('upload').allowed
      ? ' Upload files using the + button or drag and drop.'
      : '';
    showInfo(greeting + hint);

  } catch (error) {
    console.error('Failed to initialize app:', error);
    showError('Failed to initialize application');
  }
}

// Track if update checker has been initialized
let updateCheckerInitialized = false;

async function initializeUpdateChecker() {
  if (updateCheckerInitialized) return;
  updateCheckerInitialized = true;

  try {
    await updateChecker.init();

    const versionDisplay = document.getElementById('versionDisplay');
    if (versionDisplay && updateChecker.currentVersion) {
      versionDisplay.textContent = updateChecker.currentVersion;
    }

    const updateContainer = document.getElementById('updateSectionContainer');
    if (updateContainer) {
      updateChecker.renderUpdateUI(updateContainer);
    }
  } catch (error) {
    console.warn('Failed to initialize update checker:', error);
    const versionDisplay = document.getElementById('versionDisplay');
    if (versionDisplay && !versionDisplay.textContent) {
      versionDisplay.textContent = 'unknown';
    }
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
function setupGlobalEventHandlers() {
  // Stamp the initial page-load history entry with the current path.
  // The browser never sets state on the very first entry (state === null).
  // Without this, a mobile swipe-back to the first entry fires popstate with
  // e.state === null and the handler below has nothing to navigate to.
  replaceFolder(getCurrentPath());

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
  // Pressing back pops that state and we navigate to the stored path.
  window.addEventListener('popstate', (e) => {
    // Clear any active selection before navigating — consistent with breadcrumb behaviour
    deselectAll();

    if (e.state && typeof e.state.path === 'string') {
      // An entry added by navigateTo() (or the initial one, see above)
      setCurrentPathWithRefresh(e.state.path);
    } else {
      // The URL fragment was edited by hand (or a #/ link inside the page
      // was followed): it names the folder. Stamp it into the entry so a
      // later back/forward lands here again.
      const path = pathFromHash();
      replaceFolder(path);
      resetSearch();
      setCurrentPathWithRefresh(path);
    }
  });

  // Handle visibility change (refresh when tab becomes visible again)
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible') {
      stateRequestRefresh();
    }
  });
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
 * Shows who is logged in (with Account and Log out, and Admin for
 * admins), or a Log in link for public visitors. Admins also get the
 * hidden-items option.
 */
function renderUserMenu() {
  if (!DOM.userMenu) return;
  const { user } = getSession();

  if (DOM.userName) {
    DOM.userName.textContent = user ? user.username : 'Guest';
    DOM.userName.title = user ? (isAdmin() ? 'Administrator' : 'User') : 'Not logged in';
  }
  if (DOM.logoutBtn) DOM.logoutBtn.hidden = !user;
  if (DOM.loginLink) DOM.loginLink.hidden = !!user;
  if (DOM.accountLink) DOM.accountLink.hidden = !user;
  if (DOM.adminLink) DOM.adminLink.hidden = !isAdmin();
  DOM.userMenu.hidden = false;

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
