/**
 * theme.js
 * ─────────────────────────────────────────────────────────────
 * Light / dark theme.
 *
 * The preference ('light' | 'dark' | 'system') is kept by prefs.js, which
 * mirrors it in localStorage and, for signed-in users, on the server.
 * This module turns it into the effective theme ('light' | 'dark') on
 * <html data-theme>, keeps the header toggle button in step, and follows
 * the operating system while the preference is 'system'.
 *
 * The inline anti-flash script in each page's <head> applies the theme
 * from the mirror before the first paint; initTheme() takes over from
 * there.
 *
 * To add a theme: add a [data-theme="..."] block in variables.css, allow
 * the value in prefs.js and in src/db/prefs.rs, and extend the toggle.
 * ─────────────────────────────────────────────────────────────
 */

import { getPref, setPref, onPrefsChange } from '../prefs.js';

const THEME_ATTR = 'data-theme';

// ── Button icon / label maps ──────────────────────────────────
const TOGGLE_ICON  = { light: '🌙', dark: '☀️' };
const TOGGLE_TITLE = {
  light: 'Switch to Dark Mode',
  dark:  'Switch to Light Mode',
};

// ─────────────────────────────────────────────────────────────
// Public API
// ─────────────────────────────────────────────────────────────

/** The theme in effect ('light' | 'dark'). */
export function getTheme() {
  return document.documentElement.getAttribute(THEME_ATTR) || effectiveTheme();
}

/** The chosen preference ('light' | 'dark' | 'system'). */
export function getThemePreference() {
  return getPref('theme');
}

/** Chooses 'light', 'dark' or 'system' (follow the OS). */
export function setThemePreference(preference) {
  setPref('theme', preference);
  applyTheme(effectiveTheme());
}

/**
 * The header button: switches to the other theme. That is an explicit
 * choice, so it stops following the OS.
 */
export function toggleTheme() {
  setThemePreference(getTheme() === 'dark' ? 'light' : 'dark');
}

/**
 * Initialise the theme system. Call once per page, before other UI renders.
 *
 * - Applies the theme (fixes the button label set by the anti-flash script)
 * - Wires the toggle button (#themeToggleBtn) and the
 *   Light / Dark / System buttons ([data-theme-choice])
 * - Follows the OS while the preference is 'system'
 * - Re-applies when the preference arrives from the server
 */
export function initTheme() {
  applyTheme(effectiveTheme());

  document.getElementById('themeToggleBtn')?.addEventListener('click', toggleTheme);
  for (const btn of document.querySelectorAll('[data-theme-choice]')) {
    btn.addEventListener('click', () => setThemePreference(btn.dataset.themeChoice));
  }

  osDarkQuery().addEventListener('change', () => {
    if (getPref('theme') === 'system') applyTheme(effectiveTheme());
  });

  onPrefsChange(names => {
    if (names.includes('theme')) applyTheme(effectiveTheme());
  });
}

// ─────────────────────────────────────────────────────────────
// Private helpers
// ─────────────────────────────────────────────────────────────

/** The preference, with 'system' resolved through the OS setting. */
function effectiveTheme() {
  const preference = getPref('theme');
  if (preference === 'light' || preference === 'dark') return preference;
  return osDarkQuery().matches ? 'dark' : 'light';
}

/**
 * Sets the attribute on <html> and updates the controls: the toggle
 * button and the Light / Dark / System choice (View Options), if present.
 */
function applyTheme(theme) {
  document.documentElement.setAttribute(THEME_ATTR, theme);
  const preference = getPref('theme');
  for (const choice of document.querySelectorAll('[data-theme-choice]')) {
    choice.setAttribute('aria-pressed', String(choice.dataset.themeChoice === preference));
  }
  const btn = document.getElementById('themeToggleBtn');
  if (!btn) return;
  btn.textContent = TOGGLE_ICON[theme] ?? '🌙';
  btn.title = TOGGLE_TITLE[theme] ?? 'Toggle theme';
  btn.setAttribute('aria-label', btn.title);
  btn.setAttribute('aria-pressed', theme === 'dark' ? 'true' : 'false');
}

function osDarkQuery() {
  return window.matchMedia('(prefers-color-scheme: dark)');
}
