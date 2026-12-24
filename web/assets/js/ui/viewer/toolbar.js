// ui/viewer/toolbar.js
// The viewer's top bar: close, the file's name, its position in the
// gallery ("3 of 12"), the line-wrap toggle for text, the file actions,
// and the previous/next buttons beside the stage. Screen readers hear the
// same position through the live region.
//
// The actions are static buttons (index.html). Narrow screens hide some or
// all of them (responsive.css) and show ⋯ instead, whose menu lists exactly
// the hidden ones. An action the visitor may not take stays visible,
// disabled, with the reason as its tooltip.

import { checkItemAction } from '../itemActions.js';
import { showContextMenu, hideContextMenu } from '../contextMenu.js';

/** Actions that need a permission; the others are open to every visitor. */
const GUARDED = new Set(['rename', 'move', 'delete']);
/** Where the menu starts a new group, as the list's menu does. */
const GROUP_STARTS = new Set(['rename', 'delete']);

/**
 * Wires the bar's static markup (see index.html).
 *
 * @param {HTMLElement} root - The viewer element.
 * @param {{ onClose: Function, onPrevious: Function, onNext: Function,
 *   onWrap: Function, onAction: (name: string) => void }} handlers -
 *   `onAction` gets a button's `data-action`.
 * @returns {{ update: Function, setWrap: Function, destroy: Function }}
 */
export function createToolbar(root, { onClose, onPrevious, onNext, onWrap, onAction }) {
  const part = id => root.querySelector(`#${id}`);
  const title = part('viewerTitle');
  const position = part('viewerPosition');
  const status = part('viewerStatus');
  const previous = part('viewerPrev');
  const next = part('viewerNext');
  const close = part('viewerClose');
  const wrap = part('viewerWrap');
  const more = part('viewerMore');
  const actions = [...root.querySelectorAll('.viewer-action')];
  const titles = new Map(actions.map(button => [button, button.title]));
  let menuOpen = false;

  const controller = new AbortController();
  const on = (el, handler) => el.addEventListener('click', handler, { signal: controller.signal });
  on(close, () => onClose());
  on(previous, () => onPrevious());
  on(next, () => onNext());
  on(wrap, () => onWrap());
  for (const button of actions) on(button, () => onAction(button.dataset.action));
  on(more, () => showMenu());

  /** Enables each guarded action, or disables it with the reason. */
  const refreshActions = () => {
    for (const button of actions) {
      if (!GUARDED.has(button.dataset.action)) continue;
      const check = checkItemAction(button.dataset.action);
      button.disabled = !check.allowed;
      button.title = check.allowed ? titles.get(button) : check.reason;
    }
  };

  /** The ⋯ menu: the actions this screen width leaves out of the bar. */
  const showMenu = () => {
    const items = [];
    for (const button of actions) {
      if (getComputedStyle(button).display !== 'none') continue;
      const name = button.dataset.action;
      if (items.length && GROUP_STARTS.has(name)) items.push({ separator: true });
      items.push({
        label: button.getAttribute('aria-label'),
        icon: button.innerHTML,
        title: button.disabled ? button.title : '',
        disabled: button.disabled,
        danger: name === 'delete',
        action: () => onAction(name),
      });
    }
    const box = more.getBoundingClientRect();
    menuOpen = true;
    more.setAttribute('aria-expanded', 'true');
    showContextMenu(box.right, box.bottom, items, () => {
      menuOpen = false;
      more.setAttribute('aria-expanded', 'false');
    });
  };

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
      refreshActions();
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
      if (menuOpen) hideContextMenu();
      title.textContent = '';
      position.textContent = '';
      status.textContent = '';
      wrap.hidden = true;
    },
  };
}
