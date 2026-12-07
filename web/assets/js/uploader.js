// uploader.js
// High-level upload orchestrator focusing on readability and low nesting.
// Validates files, shows a progress panel, uploads with limited concurrency,
// updates UI on completion, and refreshes the listing. Uploading one file
// (chunks, retries, resume) is done by upload/chunked.js.

import { MAX_CONCURRENT_UPLOADS, UPLOAD_PROGRESS_AUTO_HIDE_MS } from './constants.js';
import { getCurrentPath, hasExistingName, markExistingName, requestRefresh } from './state.js';
import { sanitizeFilename, sanitizeSegment } from './utils.js';
import { showError } from './ui/toast.js';
import {
  showPanel, hidePanel, hideModal, hideFab, showFab, clearAll, createItem, setOverallProgress,
} from './ui/progress.js';
import { UploadTask, UploadCancelled } from './upload/chunked.js';

/** Uploads running in this page; leaving the page asks for confirmation. */
let running = 0;
window.addEventListener('beforeunload', event => {
  if (running > 0) event.preventDefault();
});

/**
 * The task uploading `sanitizedPath` (relative to folder `base`): the
 * file goes to the path's folder part, created as needed.
 */
function taskFor(file, base, sanitizedPath) {
  const segments = sanitizedPath.split('/');
  const name = segments.pop();
  const dir = [base, ...segments].filter(Boolean).join('/');
  return new UploadTask(file, { dir, name, createFolders: segments.length > 0 });
}

/**
 * Sanitize a relative path by sanitizing each segment.
 * Preserves spaces in folder and file names.
 * @param {string} relativePath - Path like "folder/subfolder/file.txt" or "my folder/my file.txt"
 * @returns {string} - Sanitized path
 */
function sanitizeRelativePath(relativePath) {
  if (!relativePath) return '';
  
  // Split by forward slash only (preserve spaces)
  const segments = relativePath.split('/');
  const sanitizedSegments = [];
  
  for (let i = 0; i < segments.length; i++) {
    const segment = segments[i];
    // Skip empty segments
    if (!segment) continue;
    
    // Last segment is the filename, others are folder names
    const isLastSegment = (i === segments.length - 1);
    const sanitized = isLastSegment ? sanitizeFilename(segment) : sanitizeSegment(segment);
    
    // Only add if sanitization didn't remove everything
    if (sanitized) {
      sanitizedSegments.push(sanitized);
    }
  }
  
  return sanitizedSegments.join('/');
}

/**
 * Validate files with relative paths against duplicates.
 * @param {Array<{file: File, relativePath: string}>} fileItems
 * @returns {{selected: Array<{file: File, relativePath: string, sanitizedPath: string}>, invalidFiles: Array<{file: File, relativePath: string, error: string}>}}
 */
function validateFiles(fileItems) {
  const selected = [];
  const invalidFiles = [];
  
  for (const { file, relativePath } of fileItems) {
    const sanitizedPath = sanitizeRelativePath(relativePath);
    const pathSegments = sanitizedPath.split('/');
    
    // Client-side duplicate check - only check top-level items in current directory
    const topLevelName = pathSegments[0];
    if (pathSegments.length === 1 && hasExistingName(topLevelName)) {
      const error = `Skipped "${relativePath}": a file or folder with the same name already exists.`;
      invalidFiles.push({ file, relativePath, error });
      continue;
    }
    
    selected.push({ file, relativePath, sanitizedPath });
  }
  
  return { selected, invalidFiles };
}

/**
 * Upload files with progress and concurrency limiting.
 * Supports both simple file uploads and folder uploads with relative paths.
 * @param {Array<{file: File, relativePath: string}>} fileItems - Array of file items with relative paths
 * @param {number} [concurrency] how many uploads to run in parallel (defaults to MAX_CONCURRENT_UPLOADS)
 */
export async function uploadFiles(fileItems, concurrency = MAX_CONCURRENT_UPLOADS) {
  if (!fileItems || fileItems.length === 0) {
    return;
  }

  const { selected: toUpload, invalidFiles } = validateFiles(fileItems);
  
  if (toUpload.length === 0 && invalidFiles.length === 0) {
    return;
  }

  // Prepare UI: show progress panel, hide modal and FAB while running
  showPanel();
  hideModal();
  hideFab();

  // One task and one progress entry per valid file. The folder is fixed
  // now: navigating away while uploading does not change the destination.
  const base = getCurrentPath();
  const jobs = toUpload.map(({ file, relativePath, sanitizedPath }) => {
    const task = taskFor(file, base, sanitizedPath);
    const ui = createItem(relativePath, sanitizedPath, {
      onPause: () => task.pause(),
      onResume: () => task.resume(),
      onCancel: () => task.cancel(),
    });
    return { task, ui, relativePath, sanitizedPath, fraction: 0 };
  });

  // Create UI entries for invalid files and show errors
  for (const { relativePath, error } of invalidFiles) {
    const ui = createItem(relativePath, relativePath);
    ui.markError();
    ui.setErrorMessage(error);
  }

  // Overall progress, weighted by file size.
  const totalBytes = jobs.reduce((sum, job) => sum + job.task.file.size, 0);
  const updateOverall = () => {
    const done = jobs.reduce((sum, job) => sum + job.fraction * job.task.file.size, 0);
    setOverallProgress(totalBytes ? (done / totalBytes) * 100 : 100);
  };
  updateOverall();

  // Simple worker-pool to limit concurrency
  let index = 0;
  const results = [];

  async function worker() {
    while (index < jobs.length) {
      const job = jobs[index++];
      job.task.onProgress = fraction => {
        job.fraction = fraction;
        job.ui.setProgress(fraction * 100);
        updateOverall();
      };

      try {
        await job.task.run();
        job.ui.markComplete();
        // Mark top-level name as existing for duplicate checking
        markExistingName(job.sanitizedPath.split('/')[0]);
        results.push({ ok: true });
      } catch (err) {
        if (err instanceof UploadCancelled) {
          job.ui.markCancelled();
          results.push({ ok: true });
          continue;
        }
        job.ui.markError();
        job.ui.setErrorMessage(err.message || String(err));
        showError(`Upload failed for "${job.relativePath}": ${err.message || err}`);
        results.push({ ok: false });
      }
    }
  }

  running += 1;
  const workers = [];
  const limit = Math.max(1, Math.min(concurrency, jobs.length));
  for (let i = 0; i < limit; i++) workers.push(worker());
  await Promise.all(workers);
  running -= 1;
  setOverallProgress(null);

  // Refresh list and storage once at the end using optimized request tracking
  requestRefresh(true); // Force refresh after successful uploads

  // Only auto-hide the progress panel when every upload succeeded.
  // If any file failed, leave the panel visible so the user can read the error
  // state — hiding it immediately would cause them to miss the failure messages.
  const allSucceeded = results.every(r => r.ok) && invalidFiles.length === 0;
  if (allSucceeded) {
    setTimeout(() => {
      clearAll();
      hidePanel();
      showFab();
    }, UPLOAD_PROGRESS_AUTO_HIDE_MS);
  } else {
    // Bring back the FAB but keep the panel open with error state visible.
    showFab();
  }
}
