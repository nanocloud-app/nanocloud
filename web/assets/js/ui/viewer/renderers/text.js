// ui/viewer/renderers/text.js
// Text files (notes, logs, code, configuration) as plain text in a
// monospace font. The text only ever goes in through textContent, so HTML
// or script in a file shows as written and never runs.
//
// A file is read in pieces: a small first one, so even a big log shows
// at once on a slow link, then 1 MiB more on each "Show more", up to
// 8 MiB; beyond that, Download is the way to see all of it. A NUL byte
// near the start means the file isn't text after all, and the viewer
// shows its "can't be shown" panel.
//
// Lines wrap on phones and stay whole elsewhere; the bar's wrap toggle
// switches it, and the choice holds for the next text files.
//
// Keys: the text has the focus, so the up and down arrows, Page Up/Down,
// Space and Ctrl+Home/End scroll it, while left/right and Home/End still
// move between files.

import { readText } from '../../../api.js';
import { formatBytes } from '../../../utils.js';
import { itemPath, downloadItem } from '../../itemActions.js';

const FIRST_BYTES = 256 * 1024;
const MORE_BYTES = 1024 * 1024;
const MAX_BYTES = 8 * 1024 * 1024;
/** A read can stop this short of what was asked: a character cut in two. */
const CHAR_SLACK = 3;

/** Where lines wrap unless the visitor chose otherwise. */
const WRAP_BY_DEFAULT = '(max-width: 480px)';

/** The visitor's choice from the wrap toggle, for the rest of the visit. */
let wrapChoice = null;

/**
 * @param {HTMLElement} stage
 * @param {{ item: Object, signal: AbortSignal, fail: Function }} context
 * @returns {{ unmount: Function, ready: Promise<void>, readonly wrapped: boolean, setWrapped: Function }}
 */
export function mount(stage, { item, signal, fail }) {
  const path = itemPath(item);
  const frame = document.createElement('div');
  frame.className = 'viewer-text';
  frame.tabIndex = 0;
  frame.setAttribute('role', 'document');
  frame.setAttribute('aria-label', item.name);

  const spinner = document.createElement('div');
  spinner.className = 'viewer-loading loading-spinner';
  spinner.setAttribute('aria-hidden', 'true');

  const body = document.createElement('pre');
  body.className = 'viewer-text-body';
  const footer = document.createElement('div');
  footer.className = 'viewer-text-more';

  let wrapped = wrapChoice ?? window.matchMedia(WRAP_BY_DEFAULT).matches;
  frame.classList.toggle('wrapped', wrapped);
  frame.append(spinner);
  stage.append(frame);

  let nextOffset = null;
  let loading = false;

  const read = (offset, maxBytes) => readText(path, { offset, maxBytes, signal });

  /** The note under the text: how much is shown, and how to see more. */
  const showFooter = () => {
    footer.replaceChildren();
    const note = document.createElement('p');
    if (nextOffset === null) {
      if (body.textContent) {
        footer.hidden = true;
        return;
      }
      note.textContent = 'This file is empty.';
      footer.append(note);
      footer.hidden = false;
      return;
    }

    const shown = formatBytes(nextOffset);
    const total = item.size != null ? ` of ${formatBytes(item.size)}` : '';
    const button = document.createElement('button');
    button.type = 'button';
    button.className = 'btn btn-secondary';
    if (nextOffset < MAX_BYTES - CHAR_SLACK) {
      note.textContent = `Showing the first ${shown}${total}.`;
      button.textContent = 'Show more';
      button.addEventListener('click', showMore);
    } else {
      note.textContent = `Showing the first ${shown}${total}. Download the file to see all of it.`;
      button.textContent = 'Download';
      button.addEventListener('click', () => downloadItem(item));
    }
    footer.append(note, button);
    footer.hidden = false;
  };

  async function showMore(event) {
    if (loading || nextOffset === null) return;
    loading = true;
    event.currentTarget.disabled = true;
    try {
      const piece = await read(nextOffset, Math.min(MORE_BYTES, MAX_BYTES - nextOffset));
      if (signal.aborted) return;
      body.append(piece.text);
      nextOffset = piece.nextOffset;
    } catch (err) {
      if (signal.aborted) return;
      const note = footer.querySelector('p');
      if (note) note.textContent = `Could not load more: ${err.message || err}`;
    } finally {
      loading = false;
    }
    if (!signal.aborted) showFooter();
  }

  // An empty file has nothing to read (a range of it doesn't exist).
  const first = item.size === 0
    ? Promise.resolve({ text: '', binary: false, nextOffset: null })
    : read(0, FIRST_BYTES);
  const ready = first.then(piece => {
    if (signal.aborted) return;
    if (piece.binary) {
      fail('This file doesn\u2019t contain text.');
      return;
    }
    body.textContent = piece.text;
    nextOffset = piece.nextOffset;
    spinner.remove();
    frame.append(body, footer);
    showFooter();
    // Take the keys from the viewer's stage (not from anything else).
    const focused = document.activeElement;
    if (!focused || focused === document.body || stage.contains(focused)) {
      frame.focus({ preventScroll: true });
    }
  }, err => {
    if (!signal.aborted) fail(`The file could not be loaded: ${err.message || err}`);
  });

  return {
    ready,
    get wrapped() {
      return wrapped;
    },
    setWrapped(on) {
      wrapped = wrapChoice = on;
      frame.classList.toggle('wrapped', on);
    },
    unmount() {
      frame.remove();
    },
  };
}
