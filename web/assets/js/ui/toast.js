// ui/toast.js
// Modern toast notification system for non-blocking user feedback
// Provides color-coded notifications with auto-dismiss and manual close options

/** @type {HTMLElement|null} */ let toastContainer = null;
/** @type {number} */ let toastIdCounter = 0;

/** How long each kind of toast stays up by default, in milliseconds. */
const DURATIONS = { success: 4000, error: 7000, warning: 5000, info: 4000 };

/**
 * A pending toast appears only once an operation has run this long, so
 * quick operations do not flash a spinner.
 */
export const PENDING_DELAY_MS = 300;

/**
 * Initialize the toast notification system
 * @param {{toastContainer: HTMLElement}} refs
 */
export function initToast(refs) {
  toastContainer = refs.toastContainer || null;
  
  // Create container if it doesn't exist
  if (!toastContainer) {
    toastContainer = document.createElement('div');
    toastContainer.className = 'toast-container';
    toastContainer.id = 'toastContainer';
    document.body.appendChild(toastContainer);
  }
}

/**
 * Show a toast notification
 * @param {string} message - The message to display
 * @param {'success'|'error'|'warning'|'info'} type - The type of notification
 * @param {number} [duration=5000] - Auto-dismiss duration in milliseconds (0 = no auto-dismiss)
 * @param {boolean} [allowClose=true] - Whether to show close button
 * @returns {string} - Toast ID for manual dismissal
 */
export function showToast(message, type = 'info', duration = 5000, allowClose = true) {
  if (!toastContainer) {
    console.warn('Toast container not initialized');
    return '';
  }

  const toastId = `toast-${++toastIdCounter}`;
  
  // Create toast element
  const toast = document.createElement('div');
  toast.className = `toast ${type}`;
  toast.id = toastId;
  toast.setAttribute('role', 'alert');
  toast.setAttribute('aria-live', 'polite');

  // Create toast icon
  const icon = document.createElement('div');
  icon.className = 'toast-icon';
  icon.textContent = getToastIcon(type);

  // Create toast content
  const content = document.createElement('div');
  content.className = 'toast-content';
  
  const messageEl = document.createElement('div');
  messageEl.className = 'toast-message';
  messageEl.textContent = message;
  content.appendChild(messageEl);

  // Assemble toast
  toast.appendChild(icon);
  toast.appendChild(content);
  if (allowClose) toast.appendChild(createCloseButton(toastId));

  // Add to container
  toastContainer.appendChild(toast);

  // Trigger animation
  requestAnimationFrame(() => {
    toast.classList.add('visible');
  });

  scheduleDismiss(toastId, duration);
  return toastId;
}

/** The × button of a toast. */
function createCloseButton(toastId) {
  const closeBtn = document.createElement('button');
  closeBtn.className = 'toast-close';
  closeBtn.textContent = '×';
  closeBtn.setAttribute('aria-label', 'Close notification');
  closeBtn.addEventListener('click', () => dismissToast(toastId));
  return closeBtn;
}

/** Dismisses a toast after `duration` ms (0 = never). */
function scheduleDismiss(toastId, duration) {
  if (duration > 0) {
    setTimeout(() => dismissToast(toastId), duration);
  }
}

/**
 * Shows that an operation is running. Nothing appears unless the operation
 * takes longer than PENDING_DELAY_MS; after that a toast with a spinner
 * stays up until the handle is resolved.
 *
 * `resolve` turns the pending toast into the result in place, or shows the
 * result as a normal toast if the pending one never appeared. Calling it
 * again shows further toasts (e.g. per-item failures). `dismiss` removes
 * the pending toast without a result.
 *
 * @param {string} message - e.g. 'Deleting 3 items…'
 * @returns {{resolve: (type: 'success'|'error'|'warning'|'info', message: string) => string,
 *   dismiss: () => void}}
 */
export function showPending(message) {
  let toastId = null;
  let settled = false;
  const timer = setTimeout(() => {
    toastId = showToast(message, 'pending', 0, false);
  }, PENDING_DELAY_MS);

  const settle = () => {
    settled = true;
    clearTimeout(timer);
  };

  return {
    resolve(type, text) {
      const toast = !settled && toastId ? document.getElementById(toastId) : null;
      settle();
      if (!toast) return showToast(text, type, DURATIONS[type]);

      toast.classList.replace('pending', type);
      toast.querySelector('.toast-icon').textContent = getToastIcon(type);
      toast.querySelector('.toast-message').textContent = text;
      toast.appendChild(createCloseButton(toastId));
      scheduleDismiss(toastId, DURATIONS[type]);
      return toastId;
    },
    dismiss() {
      // After resolve the toast shows the result and dismisses itself.
      if (settled) return;
      settle();
      if (toastId) dismissToast(toastId);
    },
  };
}

/**
 * Dismiss a specific toast notification
 * @param {string} toastId - The ID of the toast to dismiss
 */
export function dismissToast(toastId) {
  const toast = document.getElementById(toastId);
  if (!toast) return;

  toast.classList.remove('visible');
  
  // Remove from DOM after animation
  setTimeout(() => {
    if (toast.parentNode) {
      toast.parentNode.removeChild(toast);
    }
  }, 300);
}

/**
 * Dismiss all toast notifications
 */
export function dismissAllToasts() {
  if (!toastContainer) return;
  
  const toasts = toastContainer.querySelectorAll('.toast');
  toasts.forEach(toast => {
    if (toast.id) {
      dismissToast(toast.id);
    }
  });
}

/**
 * Show success toast
 * @param {string} message
 * @param {number} [duration=4000]
 * @returns {string} Toast ID
 */
export function showSuccess(message, duration = DURATIONS.success) {
  return showToast(message, 'success', duration);
}

/**
 * Show error toast
 * @param {string} message
 * @param {number} [duration=7000]
 * @returns {string} Toast ID
 */
export function showError(message, duration = DURATIONS.error) {
  return showToast(message, 'error', duration);
}

/**
 * Show warning toast
 * @param {string} message
 * @param {number} [duration=5000]
 * @returns {string} Toast ID
 */
export function showWarning(message, duration = DURATIONS.warning) {
  return showToast(message, 'warning', duration);
}

/**
 * Show info toast
 * @param {string} message
 * @param {number} [duration=4000]
 * @returns {string} Toast ID
 */
export function showInfo(message, duration = DURATIONS.info) {
  return showToast(message, 'info', duration);
}

/**
 * Get appropriate icon for toast type
 * @param {'success'|'error'|'warning'|'info'|'pending'} type
 * @returns {string}
 */
function getToastIcon(type) {
  switch (type) {
    case 'pending': return ''; // the icon is a CSS spinner
    case 'success': return '✓';
    case 'error': return '✕';
    case 'warning': return '⚠';
    case 'info': return 'ℹ';
    default: return 'ℹ';
  }
}
