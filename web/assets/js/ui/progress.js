// ui/progress.js
// Modern upload progress tracking and UI management with enhanced visual feedback
// Integrates with the new design system and toast notifications

/** @type {HTMLElement|null} */ let uploadSection = null;
/** @type {HTMLElement|null} */ let uploadProgressList = null;
/** @type {HTMLElement|null} */ let fabBtn = null;
/** @type {HTMLElement|null} */ let uploadModal = null;

/**
 * Initialize progress UI references
 * @param {{uploadSection:HTMLElement, uploadProgressList:HTMLElement, fabBtn:HTMLElement, uploadModal:HTMLElement}} refs
 */
export function initProgress(refs) {
  uploadSection = refs.uploadSection || null;
  uploadProgressList = refs.uploadProgressList || null;
  fabBtn = refs.fabBtn || null;
  uploadModal = refs.uploadModal || null;
}

/**
 * Show the floating action button (FAB)
 */
export function showFab() {
  if (fabBtn) {
    fabBtn.style.display = 'flex';
    fabBtn.classList.add('animate-fade-in');
  }
}

/**
 * Hide the floating action button (FAB)
 */
export function hideFab() {
  if (fabBtn) {
    fabBtn.style.display = 'none';
    fabBtn.classList.remove('animate-fade-in');
  }
}

/**
 * Show the upload progress panel with animation
 */
export function showPanel() {
  if (uploadSection) {
    uploadSection.classList.add('visible');
    uploadSection.classList.add('animate-slide-in-up');
  }
}

/**
 * Hide the upload progress panel with animation
 */
export function hidePanel() {
  if (uploadSection) {
    uploadSection.classList.remove('visible');
    uploadSection.classList.remove('animate-slide-in-up');
  }
}

/**
 * Hide the upload modal
 */
export function hideModal() {
  if (uploadModal) {
    uploadModal.classList.add('hidden');
    uploadModal.setAttribute('aria-hidden', 'true');
  }
}

/**
 * Clear all progress items from the list
 */
export function clearAll() {
  if (uploadProgressList) {
    // Fade out existing items before clearing
    const items = uploadProgressList.querySelectorAll('.upload-progress-item');
    items.forEach(item => {
      item.style.opacity = '0';
      item.style.transform = 'translateX(100%)';
    });
    
    setTimeout(() => {
      uploadProgressList.innerHTML = '';
    }, 300);
  }
}

/**
 * Show the progress of all uploads together in the panel's title.
 * @param {number|null} pct - 0 to 100, or null for the plain title
 */
export function setOverallProgress(pct) {
  const title = uploadSection?.querySelector('.upload-title');
  if (!title) return;
  title.textContent = pct === null
    ? 'Uploading Files'
    : `Uploading Files \u2014 ${Math.floor(Math.max(0, Math.min(100, pct)))}%`;
}

/**
 * Create and return a modern progress item UI controller
 * @param {string} originalName - Original filename
 * @param {string} sanitizedName - Sanitized filename
 * @param {{onPause?:()=>void, onResume?:()=>void, onCancel?:()=>void}} [controls]
 *   When given, the item gets Pause/Resume and Cancel buttons.
 * @returns {{setProgress:(pct:number)=>void, markComplete:()=>void, markError:()=>void,
 *   markCancelled:()=>void, setErrorMessage:(msg:string)=>void, element:HTMLElement}}
 */
export function createItem(originalName, sanitizedName, controls) {
  if (!uploadProgressList) {
    return {
      setProgress: () => {},
      markComplete: () => {},
      markError: () => {},
      markCancelled: () => {},
      setErrorMessage: () => {},
      element: null
    };
  }

  // Create main item container
  const itemEl = document.createElement('div');
  itemEl.className = 'upload-progress-item animate-fade-in';
  itemEl.dataset.orig = originalName;
  itemEl.dataset.sanitized = sanitizedName;

  // Create file info section
  const fileInfoEl = document.createElement('div');
  fileInfoEl.className = 'upload-file-info';

  // File name
  const nameEl = document.createElement('div');
  nameEl.className = 'upload-file-name';
  nameEl.textContent = originalName;
  nameEl.title = originalName; // Tooltip for long names

  // Status indicator
  const statusEl = document.createElement('div');
  statusEl.className = 'upload-status uploading';
  statusEl.textContent = 'Uploading...';

  fileInfoEl.appendChild(nameEl);
  fileInfoEl.appendChild(statusEl);

  // Pause/Resume and Cancel buttons
  let paused = false;
  let lastPct = 0;
  const actionsEl = document.createElement('div');
  actionsEl.className = 'upload-actions';
  if (controls) {
    const pauseBtn = actionButton('Pause', () => {
      paused = !paused;
      pauseBtn.textContent = paused ? 'Resume' : 'Pause';
      statusEl.textContent = paused ? 'Paused' : `${Math.round(lastPct)}%`;
      (paused ? controls.onPause : controls.onResume)?.();
    });
    const cancelBtn = actionButton('Cancel', () => controls.onCancel?.());
    actionsEl.append(pauseBtn, cancelBtn);
    fileInfoEl.appendChild(actionsEl);
  }

  // Create progress bar
  const progressWrapEl = document.createElement('div');
  progressWrapEl.className = 'progress-bar-wrap';

  const progressBarEl = document.createElement('div');
  progressBarEl.className = 'progress-bar';
  progressBarEl.style.width = '0%';

  progressWrapEl.appendChild(progressBarEl);

  // Create error message container (hidden by default)
  const errorMsgEl = document.createElement('div');
  errorMsgEl.className = 'upload-error-message';
  errorMsgEl.style.display = 'none';

  // Assemble the item
  itemEl.appendChild(fileInfoEl);
  itemEl.appendChild(progressWrapEl);
  itemEl.appendChild(errorMsgEl);

  // Add to list with animation
  uploadProgressList.appendChild(itemEl);

  // Trigger entrance animation
  requestAnimationFrame(() => {
    itemEl.style.opacity = '1';
    itemEl.style.transform = 'translateX(0)';
  });

  // Return controller object
  return {
    setProgress(pct) {
      const percentage = Math.max(0, Math.min(100, pct || 0));
      lastPct = percentage;
      progressBarEl.style.width = percentage + '%';
      
      // Update status text
      if (percentage < 100 && !paused) {
        statusEl.textContent = `${Math.round(percentage)}%`;
      }
    },

    markComplete() {
      actionsEl.remove();
      progressBarEl.style.width = '100%';
      progressBarEl.classList.add('complete');
      statusEl.className = 'upload-status complete';
      statusEl.textContent = 'Complete';
      itemEl.classList.add('completed');
      
      // Add success animation
      itemEl.classList.add('animate-pulse');
      setTimeout(() => {
        itemEl.classList.remove('animate-pulse');
      }, 1000);
    },

    markCancelled() {
      actionsEl.remove();
      statusEl.className = 'upload-status error';
      statusEl.textContent = 'Cancelled';
      itemEl.classList.add('error');
    },

    markError() {
      actionsEl.remove();
      progressBarEl.classList.add('error');
      statusEl.className = 'upload-status error';
      statusEl.textContent = 'Failed';
      itemEl.classList.add('error');
      
      // Add error shake animation
      itemEl.style.animation = 'shake 0.5s ease-in-out';
      setTimeout(() => {
        itemEl.style.animation = '';
      }, 500);
    },

    setErrorMessage(msg) {
      if (msg) {
        errorMsgEl.textContent = msg;
        errorMsgEl.style.display = 'block';
        errorMsgEl.classList.add('animate-fade-in');
      } else {
        errorMsgEl.style.display = 'none';
        errorMsgEl.classList.remove('animate-fade-in');
      }
    },

    element: itemEl
  };
}

/** A small text button for an upload item. */
function actionButton(label, onClick) {
  const button = document.createElement('button');
  button.type = 'button';
  button.className = 'upload-action-btn';
  button.textContent = label;
  button.addEventListener('click', onClick);
  return button;
}
