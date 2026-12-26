// ui/viewport.js
// The part of the window the visitor can see. An on-screen keyboard covers
// the lower part: Chrome on Android shrinks the page with it (see
// `interactive-widget` in index.html), but Safari on iOS only shrinks the
// visual viewport, so fixed overlays stay under the keyboard.
//
// This publishes the visual viewport as CSS variables on <html>, so
// overlays can fit into it (see .modal in components.css):
//   --visible-top     its offset from the top of the window
//   --visible-height  its height
// Without the Visual Viewport API they stay unset and CSS falls back to the
// whole window.

let tracking = false;
let frame = 0;

/** Starts publishing the visible area; later calls do nothing. */
export function trackVisibleViewport() {
  if (tracking) return;
  tracking = true;
  const viewport = window.visualViewport;
  if (!viewport) return;
  const schedule = () => {
    frame ||= requestAnimationFrame(publish);
  };
  viewport.addEventListener('resize', schedule);
  viewport.addEventListener('scroll', schedule);
  publish();
}

function publish() {
  frame = 0;
  const { offsetTop, height } = window.visualViewport;
  const root = document.documentElement.style;
  root.setProperty('--visible-top', `${offsetTop}px`);
  root.setProperty('--visible-height', `${height}px`);
}
