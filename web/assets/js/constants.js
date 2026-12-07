// constants.js
// Centralized configuration constants for the NanoCloud application.
// This module consolidates all magic numbers, strings, and configuration values
// used across the frontend to improve maintainability and consistency.

// =====================================
// API CONFIGURATION
// =====================================

/** Base URL of the v4 JSON API (relative, so sub-path proxies work) */
export const API_BASE = 'api/v1';


// =====================================
// UI TIMING & BEHAVIOR
// =====================================

/** Debounce delay for refresh requests (ms) */
export const REFRESH_DEBOUNCE_MS = 300;

/** Auto-hide delay for upload progress panel (ms) */
export const UPLOAD_PROGRESS_AUTO_HIDE_MS = 5000;

/** Long press duration for mobile selection (ms) */
export const LONG_PRESS_DURATION_MS = 500;

/** Toast notification auto-dismiss duration (ms) */
export const TOAST_AUTO_DISMISS_MS = 5000;

// =====================================
// UPLOAD CONFIGURATION
// =====================================

/** Files uploaded at the same time */
export const MAX_CONCURRENT_UPLOADS = 3;

/** Chunks of one file sent at the same time */
export const PARALLEL_CHUNKS = 3;

/** Preferred chunk size (the server may pick another one for huge files) */
export const CHUNK_SIZE = 8 * 1024 * 1024;

/**
 * Files up to this size are sent in a single request; larger ones in
 * chunks, which can be resumed. Must not exceed the server's limit (8 MiB).
 */
export const WHOLE_UPLOAD_MAX = 8 * 1024 * 1024;

/**
 * Attempts per request when the connection drops or the server is busy,
 * waiting a little longer each time (1 s, 2 s, 4 s ... up to 30 s).
 */
export const MAX_UPLOAD_ATTEMPTS = 8;
export const RETRY_BASE_DELAY_MS = 1000;
export const RETRY_MAX_DELAY_MS = 30 * 1000;

/** localStorage key prefix remembering upload session IDs, for resuming */
export const UPLOAD_SESSION_KEY_PREFIX = 'nanocloud-upload:';

// =====================================
// CSS CLASSES
// =====================================

/** CSS class for drag hover state */
export const DRAG_HOVER_CLASS = 'dragover';

/** CSS class for hidden elements */
export const MODAL_HIDDEN_CLASS = 'hidden';

/** ARIA attribute for modal visibility */
export const MODAL_ARIA_HIDDEN = 'aria-hidden';

/** CSS class for visible elements */
export const VISIBLE_CLASS = 'visible';

/** CSS class for selected items */
export const SELECTED_CLASS = 'selected';

/** CSS class for active view mode */
export const ACTIVE_CLASS = 'active';

// =====================================
// VIEW MODES
// =====================================

/** Grid view mode identifier */
export const VIEW_MODE_GRID = 'grid';

/** List view mode identifier */
export const VIEW_MODE_LIST = 'list';

/** LocalStorage key for view mode preference */
export const VIEW_MODE_STORAGE_KEY = 'nanocloud-view-mode';

// =====================================
// FILE TYPES
// =====================================

/** File extensions that can be viewed inline in browser */
export const VIEWABLE_EXTENSIONS = [
  'jpg', 'jpeg', 'png', 'gif', 'webp', 'bmp', 'svg',
  'mp4', 'webm', 'ogg',
  'mp3', 'wav', 'flac', 'aac',
  'pdf'
];

/** File type categories for icon assignment */
export const FILE_TYPE_CATEGORIES = {
  IMAGE: ['jpg', 'jpeg', 'png', 'gif', 'webp', 'bmp', 'svg', 'ico', 'tiff', 'tif'],
  VIDEO: ['mp4', 'avi', 'mov', 'wmv', 'flv', 'webm', 'mkv', 'mpeg', 'mpg', 'm4v'],
  AUDIO: ['mp3', 'wav', 'ogg', 'flac', 'aac', 'm4a', 'wma', 'opus'],
  DOCUMENT: ['pdf', 'doc', 'docx', 'txt', 'rtf', 'odt', 'xls', 'xlsx', 'ppt', 'pptx', 'csv'],
  ARCHIVE: ['zip', 'rar', '7z', 'tar', 'gz', 'bz2', 'xz', 'iso']
};

// =====================================
// KEYBOARD SHORTCUTS
// =====================================

/** Keyboard shortcut keys */
export const KEYBOARD_SHORTCUTS = {
  UPLOAD: 'u',           // Ctrl/Cmd + U
  REFRESH: 'r',          // Ctrl/Cmd + R
  SELECT_ALL: 'a',       // Ctrl/Cmd + A
  DELETE: 'Delete',      // Delete key → delete selected items
  NAVIGATE_UP: 'Backspace', // Backspace → navigate up one directory
  RENAME: 'F2',
  ESCAPE: 'Escape',
  HELP: 'F1',
  REFRESH_ALT: 'F5',
};
