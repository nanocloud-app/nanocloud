// ui/viewer/renderers/image.js
// Photos and pictures through <img>, which never runs scripts (an SVG is
// safe here) and applies the EXIF orientation. The image is decoded
// before it is shown, so moving through a folder never flashes a
// half-drawn picture. A double tap or double click toggles between
// fitting the stage and a zoom (actual size, or twice the fitted size for
// small images) that pans by scrolling or, with a mouse, by dragging.

/** The least a zoom enlarges the fitted image. */
const MIN_ZOOM = 2;

/**
 * Starts fetching and decoding an image the viewer will probably show
 * next. The browser's memory cache then makes mount() immediate.
 * @param {string} src
 * @returns {{ release: Function }}
 */
export function preload(src) {
  const img = new Image();
  img.decoding = 'async';
  img.src = src;
  img.decode().catch(() => {});
  return { release: () => img.removeAttribute('src') };
}

/**
 * @param {HTMLElement} stage
 * @param {{ item: Object, src: string, signal: AbortSignal, fail: Function }} context
 * @returns {{ unmount: Function, ready: Promise<void>, toggleZoom: Function, readonly zoomed: boolean }}
 */
export function mount(stage, { item, src, signal, fail }) {
  const frame = document.createElement('div');
  frame.className = 'viewer-image';
  const spinner = document.createElement('div');
  spinner.className = 'viewer-loading loading-spinner';
  spinner.setAttribute('aria-hidden', 'true');
  frame.append(spinner);

  const img = new Image();
  img.alt = item.name;
  img.draggable = false;
  img.decoding = 'async';
  img.src = src;
  stage.append(frame);

  const show = () => {
    if (signal.aborted) return;
    spinner.remove();
    frame.append(img);
  };
  const ready = img.decode().then(show, () => {
    // decode() also rejects for images the browser can draw but not
    // decode ahead (some SVGs); only a missing picture is a failure.
    if (img.complete && img.naturalWidth > 0) show();
    else if (!signal.aborted) fail();
  });

  let zoomed = false;

  const toggleZoom = point => {
    if (!img.isConnected) return;
    if (zoomed) {
      zoomed = false;
      frame.classList.remove('zoomed');
      img.style.width = img.style.height = '';
      return;
    }
    const fit = img.getBoundingClientRect();
    if (!fit.width || !fit.height) return;
    const scale = Math.max(img.naturalWidth / fit.width || 0, MIN_ZOOM);
    const width = fit.width * scale;
    const height = fit.height * scale;
    // Keep the point under the finger (or pointer) where it was.
    const fx = clamp((point.x - fit.left) / fit.width);
    const fy = clamp((point.y - fit.top) / fit.height);

    zoomed = true;
    frame.classList.add('zoomed');
    img.style.width = `${width}px`;
    img.style.height = `${height}px`;
    const box = frame.getBoundingClientRect();
    frame.scrollLeft = fx * width - (point.x - box.left);
    frame.scrollTop = fy * height - (point.y - box.top);
  };

  // Mouse drag pans a zoomed image; touch pans natively.
  let drag = null;
  const listen = (type, handler) => frame.addEventListener(type, handler, { signal });
  listen('pointerdown', event => {
    if (!zoomed || event.pointerType !== 'mouse' || event.button !== 0) return;
    drag = { x: event.clientX, y: event.clientY, left: frame.scrollLeft, top: frame.scrollTop };
    frame.setPointerCapture(event.pointerId);
    frame.classList.add('dragging');
  });
  listen('pointermove', event => {
    if (!drag) return;
    frame.scrollLeft = drag.left - (event.clientX - drag.x);
    frame.scrollTop = drag.top - (event.clientY - drag.y);
  });
  const endDrag = () => {
    drag = null;
    frame.classList.remove('dragging');
  };
  listen('pointerup', endDrag);
  listen('pointercancel', endDrag);

  return {
    ready,
    toggleZoom,
    get zoomed() {
      return zoomed;
    },
    unmount() {
      img.removeAttribute('src');
      frame.remove();
    },
  };
}

function clamp(fraction) {
  return Math.min(1, Math.max(0, fraction));
}
