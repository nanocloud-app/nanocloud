/**
 * @file public/assets/js/ui/inputHandlers.js
 * @module UI/InputHandlers
 *
 * @description
 * Single consolidated module for ALL keyboard shortcuts and touch/gesture handling.
 * Replaces the former keyboardShortcuts.js and touchHandlers.js, and absorbs the
 * inline keyboard block that previously lived in main.js.
 *
 * Initialization (called once from main.js after all modules are ready):
 *   initInputHandlers(config)
 *
 * Overlays that take the keyboard while open (the viewer) register as a key
 * layer: pushKeyLayer(layer) / popKeyLayer(layer). The top layer gets every
 * key first and the list shortcuts are off meanwhile. Modals and the context
 * menu opened above a layer still come before it.
 */

import { KEYBOARD_SHORTCUTS, LONG_PRESS_DURATION_MS } from '../constants.js';
import {
  selectAll,
  deselectAll,
  getSelectedItems,
  toggleItemSelection,
  isSelected,
  setPivot
} from './selection.js';
import { showContextMenu, hideContextMenu, isContextMenuVisible } from './contextMenu.js';
import { isModalOpen } from './modal.js';
import { getVisibleItems } from '../state.js';

// =====================================
// MODULE STATE
// =====================================

/**
 * Active key layers, the newest last.
 * @typedef {Object} KeyLayer
 * @property {(event: KeyboardEvent) => boolean} onKey - Handles a key;
 *   true if it did (the key then goes nowhere else).
 * @property {() => void} [onBack] - The mouse Back button.
 * @type {KeyLayer[]}
 */
const keyLayers = [];

/** Callbacks injected at init time */
let callbacks = {
  // Global / navigation
  onUpload: null,
  onRefresh: null,
  onHelp: null,
  onCloseModals: null,
  onNavigateUp: null,

  // Item actions
  onDelete: null,
  onRename: null,
  onMove: null,

  // Touch
  onMenuBuild: null,
};

// =====================================
// TOUCH STATE
// =====================================

let touchTimer = null;
let touchStartItem = null;
let longPressTriggered = false;
let lastTouchEndTime = 0;
let touchInitialized = false;

// =====================================
// PUBLIC API
// =====================================

/**
 * Initialize all input handlers (keyboard + touch).
 * Call once from main.js after all UI modules are ready.
 *
 * @param {Object} config
 * @param {Function} config.onUpload        - Open upload modal
 * @param {Function} config.onRefresh       - Trigger refresh
 * @param {Function} config.onHelp          - Open info/help modal
 * @param {Function} config.onCloseModals   - Close all open modals
 * @param {Function} config.onNavigateUp    - Navigate one directory up
 * @param {Function} config.onDelete        - Delete selected items
 * @param {Function} config.onRename        - Rename selected item
 * @param {Function} config.onMove          - Open move modal for selected items
 * @param {Function} config.onMenuBuild     - Build context menu items array
 * @param {HTMLElement} config.fileListEl   - File list container (for touch binding)
 */
export function initInputHandlers(config) {
  callbacks = { ...callbacks, ...config };

  // Register global keyboard listener
  document.addEventListener('keydown', handleKeyDown);

  // Register mouse back/forward button listener
  document.addEventListener('mousedown', handleMouseButtons);

  // Register touch handlers on the file list element
  if (config.fileListEl) {
    initTouchHandlers(config.fileListEl);
  }
}

/**
 * Give the keyboard (and the mouse Back button) to an overlay until
 * popKeyLayer(layer).
 * @param {KeyLayer} layer
 */
export function pushKeyLayer(layer) {
  keyLayers.push(layer);
}

/** @param {KeyLayer} layer - As given to pushKeyLayer. */
export function popKeyLayer(layer) {
  const index = keyLayers.lastIndexOf(layer);
  if (index >= 0) keyLayers.splice(index, 1);
}

/** The newest key layer, or null. */
function topKeyLayer() {
  return keyLayers[keyLayers.length - 1] || null;
}

/**
 * Cleanup — removes all global listeners (useful for testing / teardown).
 */
export function cleanupInputHandlers() {
  document.removeEventListener('keydown', handleKeyDown);
  document.removeEventListener('mousedown', handleMouseButtons);
}

// =====================================
// KEYBOARD HANDLER
// =====================================

/**
 * Central keyboard shortcut dispatcher.
 * Handles both global shortcuts (upload, refresh, help) and
 * item-focused shortcuts (select, delete, rename, navigate, arrow keys).
 *
 * @param {KeyboardEvent} event
 */
function handleKeyDown(event) {
  const key = event.key;
  const ctrl = event.ctrlKey || event.metaKey;
  const shift = event.shiftKey;

  // Never intercept shortcuts while the user is typing in an input/textarea —
  // EXCEPT for Escape, which must always work so users can dismiss modals
  // regardless of where focus is.
  const tag = event.target.tagName;
  const isInInput = tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT';
  if (isInInput && key !== KEYBOARD_SHORTCUTS.ESCAPE) {
    return;
  }

  // ── The context menu and modals, then a key layer ────────────────────────

  const layer = topKeyLayer();
  if (key === KEYBOARD_SHORTCUTS.ESCAPE && isContextMenuVisible()) {
    hideContextMenu();
    // Over a layer only the menu closes; over the list Escape goes on to
    // close modals and clear the selection, as it always has.
    if (layer) return;
  } else if (layer && !isModalOpen() && !isContextMenuVisible() && layer.onKey(event)) {
    return;
  }

  // ── Global shortcuts (no modifier required for F-keys) ──────────────────

  // Refresh: F5 or Ctrl/Cmd + R
  if (key === KEYBOARD_SHORTCUTS.REFRESH_ALT || (ctrl && key === KEYBOARD_SHORTCUTS.REFRESH)) {
    event.preventDefault();
    callbacks.onRefresh?.();
    return;
  }

  // Help / Info modal: F1
  if (key === KEYBOARD_SHORTCUTS.HELP) {
    event.preventDefault();
    callbacks.onHelp?.();
    return;
  }

  // Close modals / deselect: Escape
  if (key === KEYBOARD_SHORTCUTS.ESCAPE) {
    callbacks.onCloseModals?.();
    if (!layer) deselectAll();
    return;
  }

  // The list's own shortcuts are off while a layer covers the list.
  if (layer) return;

  // Upload: Ctrl/Cmd + U
  if (ctrl && key === KEYBOARD_SHORTCUTS.UPLOAD) {
    event.preventDefault();
    callbacks.onUpload?.();
    return;
  }

  // ── Item-focused shortcuts ───────────────────────────────────────────────

  const selected = getSelectedItems();

  // Select All: Ctrl/Cmd + A
  if (ctrl && key === KEYBOARD_SHORTCUTS.SELECT_ALL) {
    event.preventDefault();
    selectAll(getVisibleItems());
    return;
  }

  // Delete key: always delete selected items (if any)
  if (key === KEYBOARD_SHORTCUTS.DELETE) {
    if (selected.size > 0) {
      event.preventDefault();
      callbacks.onDelete?.();
    }
    return;
  }

  // Backspace: always navigate up one directory (clears selection first).
  // Use Delete key to delete selected items.
  if (key === KEYBOARD_SHORTCUTS.NAVIGATE_UP) {
    event.preventDefault();
    callbacks.onNavigateUp?.();
    return;
  }

  // Rename: F2 (single selection only)
  if (key === KEYBOARD_SHORTCUTS.RENAME) {
    if (selected.size === 1) {
      event.preventDefault();
      callbacks.onRename?.();
    }
    return;
  }

}

// =====================================
// MOUSE BACK / FORWARD BUTTONS
// =====================================

/**
 * Handle mouse extra buttons:
 *   button 3 = browser Back  → the key layer's onBack, else navigate up
 *   button 4 = browser Forward → no-op (prevent default to avoid accidental navigation)
 *
 * @param {MouseEvent} event
 */
function handleMouseButtons(event) {
  if (event.button === 3) {
    event.preventDefault();
    const layer = topKeyLayer();
    if (layer) layer.onBack?.();
    else callbacks.onNavigateUp?.();
  } else if (event.button === 4) {
    // Forward button — prevent default browser forward navigation
    // (we don't implement forward history in this app)
    event.preventDefault();
  }
}

// =====================================
// TOUCH HANDLERS (Long-press selection)
// =====================================

/**
 * Attach touch event listeners to the file list container.
 * Uses event delegation — a single set of listeners on the parent.
 *
 * @param {HTMLElement} fileListEl
 */
function initTouchHandlers(fileListEl) {
  if (touchInitialized) return;
  touchInitialized = true;

  fileListEl.addEventListener('touchstart',  handleTouchStart,  { passive: false });
  fileListEl.addEventListener('touchend',    handleTouchEnd,    { passive: false });
  // passive: true — handleTouchMove never calls preventDefault(), so there is no
  // reason to block the browser's native gesture pipeline.  Marking it passive
  // lets Chrome/Safari commit to scroll and swipe-back gestures immediately
  // without waiting for JS, which is critical for edge-swipe back on Android.
  fileListEl.addEventListener('touchmove',   handleTouchMove,   { passive: true });
  fileListEl.addEventListener('touchcancel', handleTouchCancel, { passive: false });

  // Smart context-menu suppression:
  // Only suppress the native context menu if we are in (or just finished) a touch interaction.
  // This preserves right-click on hybrid/desktop devices.
  fileListEl.addEventListener('contextmenu', (e) => {
    const timeSinceLastTouch = Date.now() - lastTouchEndTime;
    const isTouchInteraction = touchStartItem !== null || timeSinceLastTouch < 500;
    if (isTouchInteraction) {
      e.preventDefault();
      e.stopPropagation();
    }
  });
}

/**
 * Touch start — begin long-press timer.
 * @param {TouchEvent} event
 */
function handleTouchStart(event) {
  const target = event.target.closest('.file-card, .file-list-item, .search-result-item');
  if (!target || event.touches.length > 1) return;

  touchStartItem = target;
  longPressTriggered = false;

  const itemId = target.dataset.id || target.dataset.name;
  const wasSelectedAtStart = isSelected(itemId);

  // Capture touch coordinates immediately (they become invalid after the event)
  const touch = event.touches[0];
  const touchX = touch.clientX;
  const touchY = touch.clientY;

  // Visual feedback
  target.classList.add('selecting');

  touchTimer = setTimeout(() => {
    longPressTriggered = true;
    target.classList.remove('selecting');

    if (wasSelectedAtStart) {
      // Item was already selected → show context menu
      const menuY = Math.max(50, touchY - 50);
      if (callbacks.onMenuBuild) {
        const menuItems = callbacks.onMenuBuild();
        showContextMenu(touchX, menuY, menuItems);
      }
    } else {
      // Item was not selected → select it (enter selection mode)
      toggleItemSelection(itemId, true);
      setPivot(itemId);
    }

    // Haptic feedback
    if (navigator.vibrate) {
      navigator.vibrate(50);
    }

    touchTimer = null;
  }, LONG_PRESS_DURATION_MS);
}

/**
 * Touch end — finish a long press. A short tap is left to the browser's own
 * click, which list.js handles like any other click (open, select, delete
 * button, search results). Opening the item here as well would act on the
 * tap twice: once now, and again when the click lands.
 * @param {TouchEvent} event
 */
function handleTouchEnd(event) {
  lastTouchEndTime = Date.now();

  if (longPressTriggered) {
    event.preventDefault(); // The long press was the action: no click after it
  }

  if (touchTimer) {
    clearTimeout(touchTimer);
    touchTimer = null;
  }

  if (touchStartItem) {
    touchStartItem.classList.remove('selecting');
    touchStartItem = null;
    longPressTriggered = false;
  }
}

/**
 * Touch move — cancel long-press timer (user is scrolling).
 * @param {TouchEvent} event
 */
function handleTouchMove(event) {
  if (touchTimer) {
    clearTimeout(touchTimer);
    touchTimer = null;
  }
  if (touchStartItem) {
    touchStartItem.classList.remove('selecting');
    touchStartItem = null;
    longPressTriggered = false;
  }
}

/**
 * Touch cancel — clean up state.
 * @param {TouchEvent} event
 */
function handleTouchCancel(event) {
  if (touchTimer) {
    clearTimeout(touchTimer);
    touchTimer = null;
  }
  if (touchStartItem) {
    touchStartItem.classList.remove('selecting');
    touchStartItem = null;
    longPressTriggered = false;
  }
}
