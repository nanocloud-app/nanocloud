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

/**
 * Uploads one file to `relativePath` below folder `path`.
 * Uploads are rebuilt in M6 (resumable, chunked); until then they are
 * refused here rather than sent to an endpoint that does not exist.
 */
export async function uploadFile(_file, _path, _relativePath, _onProgress) {
  throw new ApiError(501, 'not_implemented', 'Uploading is not available in this build yet.');
}
