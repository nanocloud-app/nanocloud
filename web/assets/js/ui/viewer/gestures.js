// ui/viewer/gestures.js
// Pointer gestures on the viewer's stage:
// - a horizontal swipe goes to the previous or next file (not a drag
//   that selects text);
// - a tap (touch or pen) shows or hides the bar;
// - a double tap or double click toggles the zoom.
// Vertical scrolling and pinch-zoom stay the browser's: the stage's
// `touch-action: pan-y pinch-zoom` hands them over, and the browser then
// cancels the pointer, which ends the gesture here.

/** Shortest horizontal travel that counts as a swipe, in CSS px. */
const SWIPE_MIN_PX = 50;
/** A swipe must be this much more horizontal than vertical. */
const SWIPE_RATIO = 1.5;
/** A swipe slower than this is a drag. */
const SWIPE_MAX_MS = 600;
/** Movement still counted as a tap, in CSS px. */
const TAP_SLOP_PX = 10;
/** Longest press counted as a tap, and longest gap between double-tap taps. */
const TAP_MS = 300;
/** Farthest the second tap of a double tap may land from the first. */
const DOUBLE_TAP_SLOP_PX = 40;

/**
 * @param {HTMLElement} stage
 * @param {Object} handlers
 * @param {(direction: -1|1) => void} handlers.onSwipe - -1: previous, 1: next.
 * @param {() => void} handlers.onTap
 * @param {(point: {x: number, y: number}) => void} handlers.onDoubleTap
 * @param {() => boolean} handlers.canSwipe - False while a zoomed image pans.
 * @param {AbortSignal} signal - Removes the listeners.
 */
export function attachGestures(stage, { onSwipe, onTap, onDoubleTap, canSwipe }, signal) {
  let start = null;
  let lastTap = null;
  let tapTimer = 0;
  const pointers = new Set();

  const listen = (type, handler) => stage.addEventListener(type, handler, { signal });

  listen('pointerdown', event => {
    pointers.add(event.pointerId);
    // A second finger is a pinch, never a swipe or a tap.
    start = pointers.size === 1 && event.isPrimary
      ? { x: event.clientX, y: event.clientY, time: event.timeStamp, id: event.pointerId }
      : null;
  });

  const forget = event => {
    pointers.delete(event.pointerId);
    if (start && start.id === event.pointerId) start = null;
  };
  listen('pointercancel', forget);
  listen('pointerleave', event => {
    if (event.pointerType === 'mouse') forget(event);
  });

  listen('pointerup', event => {
    const begun = start;
    forget(event);
    if (!begun || begun.id !== event.pointerId) return;
    // A control inside the stage (a button, the video's controls) keeps
    // its own clicks.
    if (event.target.closest('button, a, input, video, audio')) return;

    const dx = event.clientX - begun.x;
    const dy = event.clientY - begun.y;
    const elapsed = event.timeStamp - begun.time;

    if (Math.abs(dx) >= SWIPE_MIN_PX && Math.abs(dx) >= SWIPE_RATIO * Math.abs(dy)
        && elapsed <= SWIPE_MAX_MS && canSwipe() && !selectsIn(stage)) {
      onSwipe(dx < 0 ? 1 : -1);
      return;
    }

    if (Math.hypot(dx, dy) > TAP_SLOP_PX || elapsed > TAP_MS) return;
    const point = { x: event.clientX, y: event.clientY };
    const near = lastTap && Math.hypot(point.x - lastTap.x, point.y - lastTap.y) <= DOUBLE_TAP_SLOP_PX;
    if (near && event.timeStamp - lastTap.time <= TAP_MS) {
      clearTimeout(tapTimer);
      lastTap = null;
      onDoubleTap(point);
      return;
    }
    lastTap = { ...point, time: event.timeStamp };
    // Wait to see whether a second tap follows. A mouse click alone does
    // nothing: the bar stays.
    if (event.pointerType !== 'mouse') {
      clearTimeout(tapTimer);
      tapTimer = setTimeout(onTap, TAP_MS);
    }
  });

  signal.addEventListener('abort', () => clearTimeout(tapTimer));
}

/** Whether text inside `stage` is selected (the drag was a selection). */
function selectsIn(stage) {
  const selection = document.getSelection();
  return !!selection && !selection.isCollapsed && stage.contains(selection.anchorNode);
}
