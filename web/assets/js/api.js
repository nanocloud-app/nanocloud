// api.js
// The one module that talks to the NanoCloud server (api/v1).
//
// Every call resolves with the parsed response body, or rejects with an
// ApiError carrying the server's error code and a message that can be shown
// to the user as is. A 401 means the session ended (logged out elsewhere,
// expired, or the account was disabled): the browser is sent to the login
// page, and the returned promise never settles.

import { API_BASE, THUMBNAIL_REVISION } from './constants.js';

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
async function send(method, path, { query, body, headers, signal, keepalive } = {}) {
  // `keepalive` lets a request finish after the page is closed.
  const init = { method, credentials: 'same-origin', cache: 'no-store', signal, keepalive, headers: { ...headers } };
  if (body !== undefined) {
    init.headers['Content-Type'] = 'application/json';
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

/**
 * What is running: `{version, build, installType, platform, capabilities}`.
 */
export function getInfo() {
  return request('GET', 'info');
}

/**
 * Admins: whether a newer release exists. `{currentVersion, installType,
 * status: "disabled"|"upToDate"|"available"|"failed", latest, checkedAt,
 * error}`; the server asks GitHub at most once an hour.
 */
export function getUpdateInfo() {
  return request('GET', 'info/update');
}

/**
 * Who is looking at the page:
 * `{principal: "admin"|"user"|"public", user, permissions, readOnly,
 * preferences}`. `permissions` already takes read-only mode into account;
 * `preferences` is null for the public visitor.
 */
export function getMe() {
  return request('GET', 'me');
}

/** Ends the session (the server also clears the cookie). */
export function logout() {
  return request('POST', 'auth/logout');
}

// ------------------------------------------------------------ own account

/**
 * Stores display preferences (only those given change):
 * `{theme?, viewMode?, sort?, showHidden?}`. Resolves with all of them.
 */
export function savePreferences(changes, { keepalive = false } = {}) {
  return request('PUT', 'me/preferences', { body: changes, keepalive });
}

/** Changes the user's own password; other devices are signed out. */
export function changePassword(current, newPassword) {
  return request('POST', 'me/password', { body: { current, new: newPassword } });
}

/**
 * The user's active sessions: `[{id, createdAt, lastSeenAt, expiresAt,
 * ip, userAgent, current}]`, most recently used first.
 */
export function mySessions() {
  return request('GET', 'me/sessions');
}

/** Signs one of the user's devices out. */
export function revokeMySession(id) {
  return request('DELETE', `me/sessions/${encodeURIComponent(id)}`);
}

/** Signs out every device but this one. Resolves with `{revoked}`. */
export function revokeMyOtherSessions() {
  return request('DELETE', 'me/sessions');
}

// ------------------------------------------------------------ admin console

/** Every account: `[{id, username, role, disabled, permissions, createdAt, lastLoginAt}]`. */
export function adminListUsers() {
  return request('GET', 'admin/users');
}

/**
 * Creates an account. Without `password` one is generated: the answer
 * `{user, generatedPassword?}` carries it, this once.
 */
export function adminCreateUser({ username, password, role, permissions }) {
  return request('POST', 'admin/users', { body: { username, password, role, permissions } });
}

/** Changes `{username?, role?, disabled?, permissions?}` of an account. */
export function adminUpdateUser(id, changes) {
  return request('PATCH', `admin/users/${id}`, { body: changes });
}

export function adminDeleteUser(id) {
  return request('DELETE', `admin/users/${id}`);
}

/**
 * Sets a new password (generated when `password` is empty) and signs the
 * user out everywhere. Resolves with `{user, generatedPassword?}`.
 */
export function adminResetPassword(id, password) {
  return request('POST', `admin/users/${id}/password`, { body: password ? { password } : {} });
}

/** Signs a user out everywhere. Resolves with `{revoked}`. */
export function adminRevokeUserSessions(id) {
  return request('DELETE', `admin/users/${id}/sessions`);
}

/** Every active session (with `userId`, `username`, `current`). */
export function adminListSessions() {
  return request('GET', 'admin/sessions');
}

export function adminRevokeSession(id) {
  return request('DELETE', `admin/sessions/${encodeURIComponent(id)}`);
}

/** The runtime settings (see src/api/admin/settings.rs for the fields). */
export function adminGetSettings() {
  return request('GET', 'admin/settings');
}

/** Changes the settings given; resolves with all of them. */
export function adminUpdateSettings(changes) {
  return request('PATCH', 'admin/settings', { body: changes });
}

/** Version, uptime, disk, unfinished uploads, sessions and user counts. */
export function adminOverview() {
  return request('GET', 'admin/overview');
}

/**
 * One page of the audit log, newest first: `{entries, nextBefore}`. Pass
 * `nextBefore` back as `before` for the next page.
 */
export function adminAuditLog({ before, action, limit } = {}) {
  return request('GET', 'admin/audit', { query: { before, action, limit } });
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

/**
 * The thumbnail of an image file. With its size and time the URL names one
 * version of the file, and the browser keeps the answer; without them it
 * asks every time.
 */
export function thumbnailUrl(path, size, mtime) {
  const known = size != null && mtime != null;
  const v = known ? `${size}-${mtime}-${THUMBNAIL_REVISION}` : null;
  return apiUrl('files/thumbnail', { path, v });
}

/** A NUL byte this close to the start means the file is not text. */
const BINARY_SNIFF_BYTES = 8 * 1024;

/**
 * Reads up to `maxBytes` of a text file, starting at `offset`, with a Range
 * request. Resolves with `{text, binary, nextOffset}`:
 * - `text` is decoded as UTF-8; invalid bytes become U+FFFD;
 * - `binary` is set (and `text` empty) when the start of the file holds a
 *   NUL byte;
 * - `nextOffset` is where the next read goes on, or null at the end of the
 *   file. A character cut in two by `maxBytes` is left for that next read.
 */
export async function readText(path, { offset = 0, maxBytes, signal } = {}) {
  let response;
  try {
    response = await send('GET', 'files/content', {
      query: { path },
      headers: { Range: `bytes=${offset}-${offset + maxBytes - 1}` },
      signal,
    });
  } catch (err) {
    // 416: nothing at `offset`, i.e. an empty file.
    if (err.status === 416) return { text: '', binary: false, nextOffset: null };
    throw err;
  }

  let bytes = new Uint8Array(await response.arrayBuffer());
  let total;
  if (response.status === 206) {
    total = Number(/\/(\d+)$/.exec(response.headers.get('Content-Range') || '')?.[1]);
  } else {
    // The whole file came back (a proxy dropped the Range header).
    total = bytes.length;
    bytes = bytes.subarray(offset, offset + maxBytes);
  }

  if (offset === 0 && bytes.subarray(0, BINARY_SNIFF_BYTES).includes(0)) {
    return { text: '', binary: true, nextOffset: null };
  }
  const more = Number.isFinite(total) ? offset + bytes.length < total : bytes.length >= maxBytes;
  const keep = more ? wholeCharactersLength(bytes) : bytes.length;
  return {
    text: new TextDecoder().decode(bytes.subarray(0, keep)),
    binary: false,
    nextOffset: more ? offset + keep : null,
  };
}

/** The length of `bytes` without a UTF-8 character cut off at its end. */
function wholeCharactersLength(bytes) {
  let start = bytes.length - 1;
  while (start >= 0 && bytes.length - start < 4 && (bytes[start] & 0xc0) === 0x80) start--;
  if (start < 0) return bytes.length;
  const lead = bytes[start];
  const needed = lead >= 0xf0 ? 4 : lead >= 0xe0 ? 3 : lead >= 0xc0 ? 2 : 1;
  return bytes.length - start >= needed ? bytes.length : start;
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
