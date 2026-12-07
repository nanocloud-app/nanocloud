// upload/chunked.js
// Uploading one file: in a single request when it is small, otherwise in
// chunks through an upload session that survives reloads, lost
// connections and server restarts.
//
// How a chunked upload goes:
//   1. Find the session: one this browser remembers (localStorage), or
//      ask the server, which for a logged-in user also finds a session
//      started on another device for the same file and destination.
//   2. Send the chunks the server does not have yet, PARALLEL_CHUNKS at a
//      time. A chunk that fails because of the network or a busy server is
//      sent again after a growing pause (1 s, 2 s, 4 s ... 30 s).
//   3. Complete the session: the server moves the file into place.
//
// Pausing aborts the requests in flight; resuming sends those chunks again.
// Cancelling also ends the session on the server, freeing its disk space.

import {
  completeUpload, cancelUpload, openUpload, putChunk, uploadStatus, uploadWhole,
} from '../api.js';
import {
  CHUNK_SIZE, MAX_UPLOAD_ATTEMPTS, PARALLEL_CHUNKS, RETRY_BASE_DELAY_MS, RETRY_MAX_DELAY_MS,
  UPLOAD_SESSION_KEY_PREFIX, WHOLE_UPLOAD_MAX,
} from '../constants.js';

/** Thrown by UploadTask.run() when the user cancelled the upload. */
export class UploadCancelled extends Error {
  constructor() {
    super('The upload was cancelled.');
    this.name = 'UploadCancelled';
  }
}

/** Bytes hashed at each end of a file for its fingerprint. */
const FINGERPRINT_SAMPLE = 64 * 1024;

/**
 * One file being uploaded.
 *
 *   const task = new UploadTask(file, { dir: 'Photos', name: 'a.jpg' });
 *   task.onProgress = fraction => ...;   // 0 to 1
 *   const { path, entry } = await task.run();
 *   task.pause(); task.resume(); task.cancel();
 */
export class UploadTask {
  /**
   * @param {File} file
   * @param {{dir: string, name: string, createFolders?: boolean}} destination
   *   `dir` is the folder (relative to the storage root), `name` the file
   *   name there. With `createFolders`, missing folders are created.
   */
  constructor(file, { dir, name, createFolders = false }) {
    this.file = file;
    this.destination = { path: dir, name, createFolders, mtime: Math.floor(file.lastModified / 1000) };
    /** @type {(fraction: number) => void} */
    this.onProgress = () => {};

    this.paused = false;
    this.cancelled = false;
    /** The error that stopped a chunked upload; ends every worker. */
    this.failure = null;
    /** Aborts the requests in flight (on pause and cancel). */
    this.controller = new AbortController();
    /** Settles when a paused upload is resumed (or cancelled). */
    this.resumed = null;
    this.release = null;

    /** The server session (chunked uploads only). */
    this.session = null;
    /** Bytes the server has confirmed. */
    this.confirmedBytes = 0;
    /** Bytes sent so far by each request in flight, by chunk index. */
    this.inFlight = new Map();
  }

  /** Uploads the file. Resolves with the server's `{path, entry}`. */
  async run() {
    const result = this.file.size <= WHOLE_UPLOAD_MAX
      ? await this.runWhole()
      : await this.runChunked();
    this.onProgress(1);
    return result;
  }

  pause() {
    if (this.paused || this.cancelled) return;
    this.paused = true;
    this.resumed = new Promise(resolve => { this.release = resolve; });
    this.abortRequests();
  }

  resume() {
    if (!this.paused || this.cancelled) return;
    this.paused = false;
    this.release();
  }

  /** Stops the upload and, for a chunked one, ends its server session. */
  cancel() {
    if (this.cancelled) return;
    this.cancelled = true;
    this.abortRequests();
    this.release?.();
    if (this.session) {
      forgetSession(this.sessionKey);
      cancelUpload(this.session.id).catch(() => {
        // Not fatal: the server removes abandoned sessions by itself.
      });
    }
  }

  // ---------------------------------------------------------- whole file

  runWhole() {
    return this.withRetries(signal => uploadWhole(this.destination, this.file, {
      signal,
      onProgress: sent => this.onProgress(this.file.size ? sent / this.file.size : 0),
    }));
  }

  // ------------------------------------------------------------- chunked

  async runChunked() {
    this.sessionKey = UPLOAD_SESSION_KEY_PREFIX + JSON.stringify([
      this.destination.path, this.destination.name, this.file.size, this.file.lastModified,
    ]);
    const fingerprint = await fingerprintOf(this.file);
    this.session = await this.findSession(fingerprint);
    if (this.cancelled) {
      // Cancelled while the session was being opened.
      cancelUpload(this.session.id).catch(() => {});
      throw new UploadCancelled();
    }
    rememberSession(this.sessionKey, this.session.id);

    const { chunkSize, totalChunks } = this.session;
    const missing = missingChunks(totalChunks, this.session.received);
    this.confirmedBytes = this.session.bytesReceived;
    this.reportProgress();

    // A few workers share the list of missing chunks.
    const queue = missing.slice();
    const worker = async () => {
      while (queue.length > 0) {
        const index = queue.shift();
        await this.sendChunk(index, chunkSize);
      }
    };
    const workers = Array.from({ length: Math.min(PARALLEL_CHUNKS, queue.length) }, worker);
    try {
      await Promise.all(workers);
    } catch (err) {
      // Stop the other workers too; the session stays for a later retry.
      this.failure = this.cancelled ? new UploadCancelled() : err;
      queue.length = 0;
      this.abortRequests();
      throw this.failure;
    }

    const result = await this.withRetries(() => completeUpload(this.session.id));
    forgetSession(this.sessionKey);
    return result;
  }

  /** The session to continue, or a new one. */
  async findSession(fingerprint) {
    const known = recalledSession(this.sessionKey);
    if (known) {
      try {
        const status = await this.withRetries(signal => uploadStatus(known, { signal }));
        if (status.size === this.file.size) return status;
      } catch (err) {
        if (err instanceof UploadCancelled) throw err;
        // Expired, completed or cancelled meanwhile: start a new one.
      }
      forgetSession(this.sessionKey);
    }
    return this.withRetries(() => openUpload({
      ...this.destination,
      size: this.file.size,
      fingerprint,
      chunkSize: CHUNK_SIZE,
    }));
  }

  async sendChunk(index, chunkSize) {
    const start = index * chunkSize;
    const blob = this.file.slice(start, Math.min(start + chunkSize, this.file.size));
    await this.withRetries(signal => putChunk(this.session.id, index, blob, {
      signal,
      onProgress: sent => {
        this.inFlight.set(index, sent);
        this.reportProgress();
      },
    }), () => {
      // Every failed attempt starts the chunk over.
      this.inFlight.delete(index);
      this.reportProgress();
    });
    this.inFlight.delete(index);
    this.confirmedBytes += blob.size;
    this.reportProgress();
  }

  // ------------------------------------------------------------- helpers

  /**
   * Runs `attempt(signal)` until it succeeds. Waits while paused (a pause
   * aborts the attempt in flight, which is then made again on resume),
   * and repeats attempts that failed for a passing reason, with growing
   * pauses. Other errors are thrown at once.
   */
  async withRetries(attempt, onFailedAttempt = () => {}) {
    let failures = 0;
    for (;;) {
      await this.whileRunning();
      try {
        return await attempt(this.controller.signal);
      } catch (err) {
        onFailedAttempt();
        if (this.cancelled) throw new UploadCancelled();
        if (this.failure) throw this.failure;
        if (err.name === 'AbortError') continue; // paused: wait, then try again
        failures += 1;
        if (!isPassing(err) || failures >= MAX_UPLOAD_ATTEMPTS) throw err;
        await this.sleep(retryDelay(failures, err));
      }
    }
  }

  /** Returns once the upload is running (not paused). */
  async whileRunning() {
    while (this.paused && !this.cancelled) await this.resumed;
    if (this.cancelled) throw new UploadCancelled();
    if (this.failure) throw this.failure;
  }

  /** A pause between attempts; cut short by pausing or cancelling. */
  sleep(ms) {
    const signal = this.controller.signal;
    return new Promise(resolve => {
      const timer = setTimeout(resolve, ms);
      signal.addEventListener('abort', () => {
        clearTimeout(timer);
        resolve();
      }, { once: true });
    });
  }

  abortRequests() {
    this.controller.abort();
    this.controller = new AbortController();
  }

  reportProgress() {
    let sent = this.confirmedBytes;
    for (const bytes of this.inFlight.values()) sent += bytes;
    this.onProgress(this.file.size ? Math.min(1, sent / this.file.size) : 0);
  }
}

// ------------------------------------------------------------------ helpers

/** Errors worth trying again: no connection, a busy or restarting server. */
function isPassing(err) {
  return [0, 408, 429, 500, 502, 503, 504].includes(err.status);
}

/** 1 s, 2 s, 4 s ... up to 30 s, with some jitter; or what the server asks. */
function retryDelay(failures, err) {
  if (err.retryAfter > 0) return err.retryAfter * 1000;
  const delay = Math.min(RETRY_MAX_DELAY_MS, RETRY_BASE_DELAY_MS * 2 ** (failures - 1));
  return delay * (0.75 + Math.random() * 0.5);
}

/** Chunk indexes not covered by the server's `[[first, last], ...]` ranges. */
function missingChunks(total, receivedRanges) {
  const have = new Uint8Array(total);
  for (const [first, last] of receivedRanges) have.fill(1, first, last + 1);
  const missing = [];
  for (let i = 0; i < total; i++) if (!have[i]) missing.push(i);
  return missing;
}

/**
 * Identifies the file's content well enough to resume safely: size and
 * modification time, plus a hash of its first and last 64 KiB, so a
 * different file that happens to share name, size and date is not mixed
 * in. (crypto.subtle would be nicer, but it is only available over HTTPS.)
 */
async function fingerprintOf(file) {
  const head = file.slice(0, FINGERPRINT_SAMPLE);
  const tail = file.slice(Math.max(0, file.size - FINGERPRINT_SAMPLE));
  const bytes = new Uint8Array(await new Blob([head, tail]).arrayBuffer());
  return `v1:${file.size}:${file.lastModified}:${fnv1a(bytes)}`;
}

/** 32-bit FNV-1a, as 8 hex digits. */
function fnv1a(bytes) {
  let hash = 0x811c9dc5;
  for (const byte of bytes) {
    hash ^= byte;
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, '0');
}

// Session IDs are remembered per destination and file, so an upload can be
// continued after a reload. For visitors who are not logged in, this is
// the only way back to a session.

function rememberSession(key, id) {
  try { localStorage.setItem(key, id); } catch { /* storage full or disabled */ }
}

function recalledSession(key) {
  try { return localStorage.getItem(key); } catch { return null; }
}

function forgetSession(key) {
  try { localStorage.removeItem(key); } catch { /* storage disabled */ }
}
