/**
 * admin.js
 * The admin console: four tabs, each implemented in pages/admin/.
 *
 * The URL hash picks the tab (#users, #settings, #overview, #audit), so a
 * reload or a bookmark returns to it. A tab loads its data when first
 * shown, and reloads when shown again (it may have changed meanwhile).
 */

import { initConsolePage } from './console.js';
import * as users from './admin/users.js';
import * as settings from './admin/settings.js';
import * as overview from './admin/overview.js';
import * as audit from './admin/audit.js';

/** Each tab: its module, with `init(me)` (once) and `show()` (each time). */
const TABS = { users, settings, overview, audit };
const DEFAULT_TAB = 'users';

/** Tabs whose `init` has run. */
const initialised = new Set();
let me = null;

async function init() {
  me = await initConsolePage();
  for (const button of document.querySelectorAll('[data-tab]')) {
    button.addEventListener('click', () => {
      // Changing the hash triggers `hashchange`, which shows the tab.
      window.location.hash = button.dataset.tab;
    });
  }
  window.addEventListener('hashchange', showTabFromHash);
  showTabFromHash();
}

function showTabFromHash() {
  const requested = window.location.hash.slice(1);
  const name = requested in TABS ? requested : DEFAULT_TAB;

  for (const button of document.querySelectorAll('[data-tab]')) {
    const selected = button.dataset.tab === name;
    button.classList.toggle('active', selected);
    button.setAttribute('aria-selected', selected ? 'true' : 'false');
    button.tabIndex = selected ? 0 : -1;
  }
  for (const tab of Object.keys(TABS)) {
    document.getElementById(`panel-${tab}`).hidden = tab !== name;
  }

  const module = TABS[name];
  if (!initialised.has(name)) {
    initialised.add(name);
    module.init(me);
  }
  module.show().catch(err => console.error(`The ${name} tab failed to load:`, err));
}

init().catch(err => console.error('The admin console failed to start:', err));
