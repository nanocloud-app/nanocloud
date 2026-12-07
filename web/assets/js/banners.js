// banners.js
// Page-wide notice banners.
//
// Stale-build banner: a tab can stay open for days. If NanoCloud is updated
// in the meantime, the JavaScript running in that tab no longer matches the
// server. The page knows the build it was rendered with
// (<meta name="nanocloud-build">); this module compares it with the build the
// server reports at api/v1/info and, on a mismatch, offers a reload.

import { API_BASE } from './constants.js';

/** Check at most this often when the tab regains focus (ms). */
const VISIBLE_CHECK_THROTTLE_MS = 60 * 1000;

/** Also check this often while the tab stays visible (ms). */
const PERIODIC_CHECK_MS = 30 * 60 * 1000;

let lastCheck = 0;
let bannerShown = false;

/** The build ID this page was rendered with, or null if unknown. */
function pageBuild() {
  return document.querySelector('meta[name="nanocloud-build"]')?.content || null;
}

/** Asks the server which build it is serving now. Returns null on any error. */
async function serverBuild() {
  try {
    const resp = await fetch(`${API_BASE}/info`, { cache: 'no-store' });
    if (!resp.ok) return null;
    const info = await resp.json();
    return typeof info.build === 'string' ? info.build : null;
  } catch {
    // Offline or server restarting: try again on the next check.
    return null;
  }
}

/** Shows the "updated — reload" banner (once). */
function showStaleBanner() {
  if (bannerShown) return;
  bannerShown = true;

  const banner = document.createElement('div');
  banner.className = 'stale-build-banner';
  banner.setAttribute('role', 'status');

  const text = document.createElement('span');
  text.textContent = 'NanoCloud was updated. Reload the page to use the new version.';

  const reload = document.createElement('button');
  reload.type = 'button';
  reload.className = 'btn btn-sm stale-build-reload';
  reload.textContent = 'Reload';
  reload.addEventListener('click', () => window.location.reload());

  banner.append(text, reload);
  document.body.prepend(banner);
}

/** Compares the page build with the server build, throttled. */
async function checkBuild({ force = false } = {}) {
  if (bannerShown) return;
  const now = Date.now();
  if (!force && now - lastCheck < VISIBLE_CHECK_THROTTLE_MS) return;
  lastCheck = now;

  const mine = pageBuild();
  const current = await serverBuild();
  if (mine && current && mine !== current) {
    showStaleBanner();
  }
}

/**
 * Starts watching for server updates. The first check happens when the tab
 * is next shown (the page was just rendered, so it is current right now).
 */
export function initStaleBuildBanner() {
  if (!pageBuild()) return;
  lastCheck = Date.now();

  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible') checkBuild();
  });
  setInterval(() => {
    if (document.visibilityState === 'visible') checkBuild({ force: true });
  }, PERIODIC_CHECK_MS);
}
