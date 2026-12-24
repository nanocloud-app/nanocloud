// ui/viewer/toolbar.js
// The viewer's top bar: close, the file's name, its position in the
// gallery ("3 of 12"), the line-wrap toggle for text, and the
// previous/next buttons beside the stage. Screen readers hear the same
// position through the live region.

/**
 * Wires the bar's static markup (see index.html).
 *
 * @param {HTMLElement} root - The viewer element.
 * @param {{ onClose: Function, onPrevious: Function, onNext: Function, onWrap: Function }} handlers
 * @returns {{ update: Function, setWrap: Function, destroy: Function }}
 */
export function createToolbar(root, { onClose, onPrevious, onNext, onWrap }) {
  const part = id => root.querySelector(`#${id}`);
  const title = part('viewerTitle');
  const position = part('viewerPosition');
  const status = part('viewerStatus');
  const previous = part('viewerPrev');
  const next = part('viewerNext');
  const close = part('viewerClose');
  const wrap = part('viewerWrap');

  const controller = new AbortController();
  const on = (el, handler) => el.addEventListener('click', handler, { signal: controller.signal });
  on(close, () => onClose());
  on(previous, () => onPrevious());
  on(next, () => onNext());
  on(wrap, () => onWrap());

  return {
    /**
     * Shows which file is open.
     * @param {{ item: Object, index: number, count: number }} at
     */
    update({ item, index, count }) {
      const where = `${index + 1} of ${count}`;
      title.textContent = item.name;
      title.title = item.name;
      position.textContent = count > 1 ? where : '';
      status.textContent = `${where}, ${item.name}`;
      previous.hidden = index <= 0;
      next.hidden = index >= count - 1;
    },

    /**
     * Shows the wrap toggle in the given state, or hides it (null) for a
     * file that has no lines to wrap.
     * @param {boolean|null} wrapped
     */
    setWrap(wrapped) {
      wrap.hidden = wrapped === null;
      wrap.setAttribute('aria-pressed', String(wrapped === true));
    },

    destroy() {
      controller.abort();
      title.textContent = '';
      position.textContent = '';
      status.textContent = '';
      wrap.hidden = true;
    },
  };
}
