// api.js
// The one module that talks to the NanoCloud server (api/v1).
//
// Every call resolves with the parsed response body, or rejects with an
// ApiError carrying the server's error code and a message that can be shown
// to the user as is. A 401 means the session ended (logged out elsewhere,
// expired, or the account was disabled): the browser is sent to the login
// page, and the returned promise never settles.

import { API_BASE } from './constants.js';

/** A failed API call: `code` is the server's machine-readable error code. */
export class ApiError extends Error {
  constructor(status, code, message) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
    this.code = code;
  }
}

/** Builds `api/v1/<path>?<query>`, leaving out empty query values. */
function apiUrl(path, query = {}) {
  const params = new URLSearchParams();
  for (const [key, value] of Object.entries(query)) {
    if (value !== undefined && value !== null && value !== '' && value !== false) {
      params.set(key, value === true ? '1' : String(value));
    }
  }
  const qs = params.toString();
  return `${API_BASE}/${path}${qs ? `?${qs}` : ''}`;
}

/** Sends the browser to the login page (relative, so sub-path proxies work). */
function goToLogin() {
  window.location.replace('login');
}

/**
 * Turns a non-2xx response into an ApiError, using the server's
 * `{"error": {"code", "message"}}` body when there is one.
 */
async function errorFrom(response) {
  const body = await response.json().catch(() => null);
  const code = body?.error?.code || 'http_' + response.status;
  const message = body?.error?.message || `The server answered ${response.status}.`;
  return new ApiError(response.status, code, message);
}

/**
 * Performs a request and returns the fetch Response (still unread) once it
 * is known to be successful.
 */
async function send(method, path, { query, body, signal } = {}) {
  const init = { method, credentials: 'same-origin', cache: 'no-store', signal };
  if (body !== undefined) {
    init.headers = { 'Content-Type': 'application/json' };
    init.body = JSON.stringify(body);
  }

  let response;
  try {
    response = await fetch(apiUrl(path, query), init);
  } catch (err) {
    if (err.name === 'AbortError') throw err;
    throw new ApiError(0, 'network', 'Cannot reach the server. Check your connection and try again.');
  }

  if (response.status === 401) {
    goToLogin();
    return new Promise(() => {});
  }
  if (!response.ok) throw await errorFrom(response);
  return response;
}

/** A request whose answer is JSON (or empty, for 204). */
async function request(method, path, options) {
  const response = await send(method, path, options);
  if (response.status === 204) return null;
  return response.json();
}

// ------------------------------------------------------------ session

/** Server version and build: `{name, version, build}`. */
export function getInfo() {
  return request('GET', 'info');
}

/**
 * Who is looking at the page:
 * `{principal: "admin"|"user"|"public", user, permissions, readOnly}`.
 * `permissions` already takes read-only mode into account.
 */
export function getMe() {
  return request('GET', 'me');
}

/** Ends the session (the server also clears the cookie). */
export function logout() {
  return request('POST', 'auth/logout');
}

// ------------------------------------------------------------ browsing

/**
 * One folder: `{path, items: [{name, type, size?, mtime, count?}], storage}`.
 * `hidden` shows dot-files (honoured for admins only).
 */
export function listFolder(path, { hidden = false, signal } = {}) {
  return request('GET', 'fs/list', { query: { path, hidden }, signal });
}

/**
 * Searches names below `path`. The server streams one JSON object per
 * line; `onHit({path, name, type, size?, mtime})` is called for each match
 * as soon as it arrives.
 *
 * Resolves with `{truncated: null|"results"|"visited"|"time", visited}`
 * when the search is complete. Abort it with `signal`.
 */
export async function search(query, path, onHit, { hidden = false, signal } = {}) {
  const response = await send('GET', 'fs/search', {
    query: { q: query, path, hidden },
    signal,
  });

  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let buffered = '';
  let done = null;

  // Hands every complete line in the buffer to the caller.
  const drain = () => {
    let newline;
    while ((newline = buffered.indexOf('\n')) >= 0) {
      const line = buffered.slice(0, newline).trim();
      buffered = buffered.slice(newline + 1);
      if (!line) continue;
      const message = JSON.parse(line);
      if (message.hit) onHit(message.hit);
      else if (message.done) done = message.done;
    }
  };

  for (;;) {
    const { value, done: ended } = await reader.read();
    if (ended) break;
    buffered += decoder.decode(value, { stream: true });
    drain();
  }
  buffered += decoder.decode();
  drain();

  // The server always ends a complete search with a "done" line.
  if (!done) {
    throw new ApiError(0, 'incomplete', 'The search stopped unexpectedly. Please try again.');
  }
  return done;
}

// ------------------------------------------------------------ changing

/** Creates folder `name` inside `path`; resolves with its listing entry. */
export function createFolder(path, name) {
  return request('POST', 'fs/mkdir', { body: { path, name } });
}

/** Renames the item at `path`; resolves with `{path: newPath}`. */
export function renameItem(path, newName) {
  return request('POST', 'fs/rename', { body: { path, newName } });
}

/**
 * Moves items into folder `to`. Each item succeeds or fails on its own:
 * resolves with `{done: [paths], failed: [{path, code, message}]}`.
 */
export function moveItems(paths, to) {
  return request('POST', 'fs/move', { body: { paths, to } });
}

/** Deletes items (folders with everything inside); result as moveItems. */
export function deleteItems(paths) {
  return request('POST', 'fs/delete', { body: { paths } });
}

// ------------------------------------------------------------ files

/**
 * The URL of a file's content. Images, playable media, PDFs and text open
 * in the browser (videos can be seeked); anything else, or everything with
 * `download`, is saved.
 */
export function contentUrl(path, { download = false } = {}) {
  return apiUrl('files/content', { path, download });
}

// ------------------------------------------------------------ uploads
//
// The raw upload endpoints. The upload logic (chunking, retries, resume)
// lives in upload/chunked.js.

/**
 * Opens an upload session, or gets back an existing one for the same file
 * (`resumed: true`). Answers `{id, path, size, chunkSize, totalChunks,
 * received: [[first, last], ...], bytesReceived, complete, resumed}`.
 */
export function openUpload({ path, name, size, fingerprint, chunkSize, mtime, createFolders }) {
  return request('POST', 'uploads', {
    body: { path, name, size, fingerprint, chunkSize, mtime, createFolders },
  });
}

/** The progress of an upload session (same shape as openUpload). */
export function uploadStatus(id, { signal } = {}) {
  return request('GET', `uploads/${encodeURIComponent(id)}`, { signal });
}

/** Moves a finished upload into place: `{path, entry}`. */
export function completeUpload(id) {
  return request('POST', `uploads/${encodeURIComponent(id)}/complete`);
}

/** Ends an upload session and frees its disk space. */
export function cancelUpload(id) {
  return request('DELETE', `uploads/${encodeURIComponent(id)}`);
}

/**
 * Sends raw bytes with XMLHttpRequest, which (unlike fetch) reports upload
 * progress. Resolves with the parsed JSON answer (null for 204).
 * @param {string} method
 * @param {string} url
 * @param {Blob} blob
 * @param {{onProgress?: (sentBytes:number) => void, signal?: AbortSignal}} options
 */
function sendBlob(method, url, blob, { onProgress, signal } = {}) {
  return new Promise((resolve, reject) => {
    if (signal?.aborted) {
      reject(new DOMException('Aborted', 'AbortError'));
      return;
    }
    const xhr = new XMLHttpRequest();
    xhr.open(method, url);
    xhr.withCredentials = true;
    xhr.setRequestHeader('Content-Type', 'application/octet-stream');
    if (onProgress) xhr.upload.onprogress = event => onProgress(event.loaded);

    const onAbort = () => xhr.abort();
    signal?.addEventListener('abort', onAbort, { once: true });
    const settle = () => signal?.removeEventListener('abort', onAbort);

    xhr.onload = () => {
      settle();
      if (xhr.status === 401) {
        goToLogin();
        return;
      }
      let body = null;
      try {
        body = xhr.responseText ? JSON.parse(xhr.responseText) : null;
      } catch {
        // Not JSON (e.g. a proxy's error page): handled below.
      }
      if (xhr.status >= 200 && xhr.status < 300) {
        resolve(body);
        return;
      }
      const code = body?.error?.code || 'http_' + xhr.status;
      const message = body?.error?.message || `The server answered ${xhr.status}.`;
      const error = new ApiError(xhr.status, code, message);
      error.retryAfter = Number(xhr.getResponseHeader('Retry-After')) || 0;
      reject(error);
    };
    xhr.onerror = () => {
      settle();
      reject(new ApiError(0, 'network', 'Cannot reach the server. Check your connection and try again.'));
    };
    xhr.onabort = () => {
      settle();
      reject(new DOMException('Aborted', 'AbortError'));
    };
    xhr.send(blob);
  });
}

/** Stores chunk `index` of an upload session. */
export function putChunk(id, index, blob, options) {
  return sendBlob('PUT', apiUrl(`uploads/${encodeURIComponent(id)}/chunks/${index}`), blob, options);
}

/**
 * Uploads a small file in one request (see WHOLE_UPLOAD_MAX):
 * `{path, entry}`.
 */
export function uploadWhole({ path, name, mtime, createFolders }, file, options) {
  const url = apiUrl('uploads/file', { path, name, mtime, createFolders });
  return sendBlob('POST', url, file, options);
}
