/**
 * nav.js
 * The header navigation shared by every page: groups of items that open as
 * dropdowns on wide screens and as an accordion inside the ☰ panel on
 * narrow ones. The markup is the same at every width; CSS decides the look
 * (see "SITE HEADER" in components.css).
 *
 * It follows the ARIA disclosure pattern: a button with aria-expanded
 * controls a panel. Groups open on click only, one at a time.
 *
 * Closing: Escape (a group first, then the ☰ panel, focus back on the
 * button that opened it), a click outside the header, choosing an item,
 * and resizing across the breakpoint.
 */

const NARROW_QUERY = '(max-width: 840px)';

export function initNav() {
  const nav = document.getElementById('siteNav');
  const toggle = document.getElementById('navToggle');
  if (!nav || !toggle) return;

  const header = nav.closest('header') || nav;
  const groups = [...nav.querySelectorAll('.nav-group')];
  const buttonOf = group => group.querySelector(':scope > .nav-group-btn');

  const openGroup = () => groups.find(group => group.classList.contains('open'));

  const setGroup = (group, open) => {
    group.classList.toggle('open', open);
    buttonOf(group)?.setAttribute('aria-expanded', String(open));
    if (open) alignPanel(group);
  };

  const setMenu = open => {
    nav.classList.toggle('open', open);
    toggle.setAttribute('aria-expanded', String(open));
    if (open) {
      // The panel may be as tall as the space under the header.
      document.documentElement.style.setProperty('--site-header-h', `${header.offsetHeight}px`);
    }
  };

  const closeAll = () => {
    for (const group of groups) setGroup(group, false);
    setMenu(false);
  };

  toggle.addEventListener('click', () => {
    const open = !nav.classList.contains('open');
    if (!open) for (const group of groups) setGroup(group, false);
    setMenu(open);
  });

  for (const group of groups) {
    buttonOf(group)?.addEventListener('click', () => {
      const open = !group.classList.contains('open');
      for (const other of groups) setGroup(other, other === group && open);
    });
  }

  // Choosing a link, an action or a choice closes the menu.
  nav.addEventListener('click', event => {
    if (event.target.closest('.nav-item, .nav-link')) closeAll();
  });

  document.addEventListener('pointerdown', event => {
    if (!header.contains(event.target)) closeAll();
  });

  document.addEventListener('keydown', event => {
    if (event.key !== 'Escape') return;
    const group = openGroup();
    if (group) {
      setGroup(group, false);
      buttonOf(group)?.focus();
    } else if (nav.classList.contains('open')) {
      setMenu(false);
      toggle.focus();
    }
  });

  window.matchMedia(NARROW_QUERY).addEventListener('change', closeAll);
}

/**
 * Wide screens: a dropdown opens left-aligned under its button, and flips
 * to right-aligned when it would run off the viewport. (The Account group
 * is always right-aligned, in CSS.)
 */
function alignPanel(group) {
  const panel = group.querySelector(':scope > .nav-panel');
  if (!panel) return;
  group.classList.remove('align-end');
  if (panel.getBoundingClientRect().right > document.documentElement.clientWidth) {
    group.classList.add('align-end');
  }
}

/**
 * Fills the Account group from who is signed in. Shared by the file page
 * and the console pages, so they cannot drift apart. Every element is
 * optional; a page only has the items it shows.
 *
 * @param {{ user: {username: string}|null, admin: boolean }} who
 */
export function renderAccountNav({ user, admin }) {
  const role = admin ? 'Administrator' : 'User';
  const byId = id => document.getElementById(id);

  const nameEl = byId('userName');
  if (nameEl) {
    nameEl.textContent = user ? user.username : 'Guest';
    nameEl.title = user ? role : 'Not logged in';
  }

  for (const id of ['navUserHeading', 'navPanelHeading']) {
    const heading = byId(id);
    if (!heading) continue;
    heading.replaceChildren();
    if (user) {
      const name = document.createElement('strong');
      name.textContent = user.username;
      heading.append(name, role);
    } else if (id === 'navUserHeading') {
      heading.textContent = 'Guest';
    }
    heading.hidden = !user && id === 'navPanelHeading';
  }

  const show = (id, visible) => {
    const el = byId(id);
    if (el) el.hidden = !visible;
  };
  show('accountLink', !!user);
  show('adminLink', admin);
  show('logoutBtn', !!user);
  show('loginLink', !user);
  show('navAccountSeparator', true);
  show('accountGroup', true);
}
