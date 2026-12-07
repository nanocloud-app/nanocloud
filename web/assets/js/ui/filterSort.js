// ui/filterSort.js
// Client-side filtering and sorting for file lists
// Supports both quick search (current folder) and deep search (the server
// searches all subfolders and streams the matches back as it finds them)

import { search as apiSearch } from '../api.js';
import { getCurrentPath, showHiddenItems } from '../state.js';
import { getPref, setPref, onPrefsChange } from '../prefs.js';

// Constants
const DEFAULT_SORT_MODE = 'name-asc';

/** Why the server stopped a deep search early (see api.js search()). */
const TRUNCATION_REASONS = {
  results: 'only the first matches are shown',
  visited: 'too many items to look through',
  time: 'it took too long',
};

// State
let currentSortMode = DEFAULT_SORT_MODE;
let currentSearchQuery = '';
let searchMode = 'quick'; // 'quick' or 'deep'
let deepSearchResults = [];
let searchInProgress = false;
let abortController = null;

// DOM References
let searchInput = null;
let clearSearchBtn = null;
let deepSearchCheckbox = null;
let performSearchBtn = null;
let gridViewBtn = null;
let listViewBtn = null;

// ── Injected callbacks (replaces window.* globals) ──────────────────────────
// Set via the exported setters below.  Using explicit setters keeps cross-module
// coupling visible and testable without polluting the global window object.
let _onFilterChange = null;
let _hideSearchModal = null;
let _showError = null;
let _showInfo = null;

/** Register the callback that re-renders the file list when filter/sort changes. */
export function setFilterSortCallback(fn) { _onFilterChange = fn; }

/** Register the callback that closes the search modal. */
export function setHideSearchModalCallback(fn) { _hideSearchModal = fn; }

/** Register toast notification functions. */
export function setToastCallbacks({ showError, showInfo } = {}) {
  if (showError) _showError = showError;
  if (showInfo)  _showInfo  = showInfo;
}
// ────────────────────────────────────────────────────────────────────────────

/**
 * Initialize filter and sort module
 * @param {Object} refs - DOM element references
 */
export function initFilterSort(refs) {
  searchInput = refs.searchInput || null;
  clearSearchBtn = refs.clearSearchBtn || null;
  deepSearchCheckbox = refs.deepSearchCheckbox || null;
  gridViewBtn = refs.gridViewBtn || null;
  listViewBtn = refs.listViewBtn || null;
  performSearchBtn = document.getElementById('performSearchBtn');
  
  // Apply the saved sort order, and again whenever it changes (it can
  // arrive from the server after the first render).
  loadSortPreference();
  onPrefsChange(names => {
    if (names.includes('sort')) {
      loadSortPreference();
      _onFilterChange?.();
    }
  });

  // Setup event handlers
  setupEventHandlers();

  // Setup sort button handlers
  setupSortButtonHandlers();

  // Setup cancel search handler
  setupCancelSearchHandler();
}

/** Applies the saved sort order (see prefs.js). */
function loadSortPreference() {
  currentSortMode = getPref('sort');
  updateSortButtonStates();
}

/**
 * Remembers the sort order (see prefs.js).
 * @param {string} mode
 */
function saveSortPreference(mode) {
  setPref('sort', mode);
}

/**
 * Setup event handlers for search controls
 */
function setupEventHandlers() {
  // Search button click
  if (performSearchBtn) {
    performSearchBtn.addEventListener('click', () => {
      const query = searchInput ? searchInput.value.trim() : '';
      if (query) {
        handleSearch(query);
      }
    });
  }
  
  // Enter key to trigger search
  if (searchInput) {
    searchInput.addEventListener('keydown', (e) => {
      if (e.key === 'Enter') {
        const query = searchInput.value.trim();
        if (query) {
          handleSearch(query);
        }
      }
    });
  }
  
  // Clear search button
  if (clearSearchBtn) {
    clearSearchBtn.addEventListener('click', () => {
      if (searchInput) {
        searchInput.value = '';
      }
      currentSearchQuery = '';
      searchMode = 'quick';
      deepSearchResults = [];
      clearSearchBtn.classList.add('hidden');
      
      // Trigger re-render
      if (_onFilterChange) {
        _onFilterChange();
      }
    });
  }
}

/**
 * Setup cancel search handler
 */
function setupCancelSearchHandler() {
  const cancelBtn = document.getElementById('cancelSearchBtn');
  if (cancelBtn) {
    cancelBtn.addEventListener('click', () => {
      cancelSearch();
    });
  }
}

/**
 * Handle search query
 * @param {string} query
 */
async function handleSearch(query) {
  currentSearchQuery = query;
  
  // Show/hide clear button
  if (clearSearchBtn) {
    clearSearchBtn.classList.toggle('hidden', !query);
  }
  
  if (!query) {
    searchMode = 'quick';
    deepSearchResults = [];
    if (_onFilterChange) {
      _onFilterChange();
    }
    return;
  }
  
  // Check if deep search is enabled
  const isDeepSearch = deepSearchCheckbox && deepSearchCheckbox.checked;
  
  if (isDeepSearch) {
    await performDeepSearch(query);
  } else {
    // Quick search - just filter current folder
    searchMode = 'quick';
    deepSearchResults = [];
    
    // Close modal
    if (_hideSearchModal) {
      _hideSearchModal();
    }
    
    // Trigger re-render
    if (_onFilterChange) {
      _onFilterChange();
    }
  }
}

/**
 * Perform deep search with streaming results
 * @param {string} query
 */
async function performDeepSearch(query) {
  if (!query) {
    if (_showError) {
      _showError('Please enter a search term');
    }
    return;
  }
  
  if (searchInProgress) return;
  
  searchInProgress = true;
  searchMode = 'deep';
  deepSearchResults = [];
  
  // Close search modal
  if (_hideSearchModal) {
    _hideSearchModal();
  }
  
  // Show progress banner
  showSearchProgress(0);

  // Create abort controller for cancellation
  const controller = new AbortController();
  abortController = controller;

  // Re-render at most once per frame: hits can arrive faster than the
  // list can be redrawn.
  let renderPending = false;
  const scheduleRender = () => {
    if (renderPending) return;
    renderPending = true;
    requestAnimationFrame(() => {
      renderPending = false;
      if (abortController === controller && _onFilterChange) _onFilterChange();
    });
  };

  try {
    const done = await apiSearch(
      query,
      getCurrentPath(),
      (hit) => {
        deepSearchResults.push(toSearchResult(hit));
        updateSearchProgress(deepSearchResults.length);
        scheduleRender();
      },
      { hidden: showHiddenItems(), signal: controller.signal }
    );

    const found = `Found ${deepSearchResults.length} items matching "${query}"`;
    if (done.truncated && _showInfo) {
      _showInfo(`Search stopped early (${TRUNCATION_REASONS[done.truncated] || done.truncated}). ${found}. Try a more specific search.`);
    } else if (_showInfo) {
      _showInfo(`Search complete: ${found}`);
    }
  } catch (error) {
    if (error.name === 'AbortError') {
      if (_showInfo && abortController === controller) {
        _showInfo(`Search canceled: Found ${deepSearchResults.length} items before cancellation`);
      }
    } else {
      console.error('Deep search failed:', error);
      if (_showError) {
        _showError('Search failed: ' + error.message);
      }
    }
  } finally {
    // A newer search may have started meanwhile; leave its state alone.
    if (abortController === controller) {
      searchInProgress = false;
      hideSearchProgress();
      abortController = null;
      if (_onFilterChange) _onFilterChange();
    }
  }
}

/**
 * Converts a server search hit into the shape the result list renders:
 * the listing entry plus where it is.
 * @param {{path: string, name: string, type: string, size?: number, mtime?: number}} hit
 */
function toSearchResult(hit) {
  const { path, ...entry } = hit;
  const parent = path.includes('/') ? path.slice(0, path.lastIndexOf('/')) : '';
  return {
    ...entry,
    fullPath: path,
    displayPath: parent,
    breadcrumbs: parent ? parent.split('/') : [],
  };
}

/**
 * Show search progress banner
 * @param {number} count - Number of items found
 */
function showSearchProgress(count) {
  const banner = document.getElementById('searchProgressBanner');
  if (banner) {
    banner.classList.remove('hidden');
    updateSearchProgress(count);
  }
}

/**
 * Update search progress count
 * @param {number} count - Number of items found
 */
function updateSearchProgress(count) {
  const text = document.getElementById('searchProgressText');
  if (text) {
    text.textContent = `Searching... (${count} items found)`;
  }
}

/**
 * Hide search progress banner
 */
function hideSearchProgress() {
  const banner = document.getElementById('searchProgressBanner');
  if (banner) {
    banner.classList.add('hidden');
  }
}

/**
 * Cancel ongoing search
 */
function cancelSearch() {
  if (abortController) {
    abortController.abort();
  }
}

/**
 * Quick search in current folder only
 * @param {Array} items - Items to search
 * @param {string} query - Search query
 * @returns {Array} - Filtered items
 */
function quickSearch(items, query) {
  if (!query) return items;
  
  const queryLower = query.toLowerCase();
  return items.filter(item => 
    item.name.toLowerCase().includes(queryLower)
  );
}

/**
 * Sort items by current sort mode
 * @param {Array} items - Items to sort
 * @returns {Array} - Sorted items
 */
function sortItems(items) {
  if (!items || items.length === 0) return items;
  
  const [field, direction] = currentSortMode.split('-');
  
  // Separate folders and files
  const folders = items.filter(item => item.type === 'dir');
  const files = items.filter(item => item.type !== 'dir');
  
  // Sort function
  const sortFn = (a, b) => {
    let comparison = 0;
    
    switch(field) {
      case 'name':
        comparison = a.name.localeCompare(b.name, undefined, {sensitivity: 'base'});
        break;
      case 'date':
        comparison = (a.mtime || 0) - (b.mtime || 0);
        break;
      case 'size':
        comparison = (a.size || 0) - (b.size || 0);
        break;
      default:
        comparison = 0;
    }
    
    return direction === 'desc' ? -comparison : comparison;
  };
  
  folders.sort(sortFn);
  files.sort(sortFn);
  
  return [...folders, ...files];
}

/**
 * Apply sorting and filtering to items
 * @param {Array} items - Original items from API
 * @returns {Object} - {items: Array, mode: string}
 */
export function applySortAndFilter(items) {
  let processedItems = [];
  let mode = searchMode;
  
  if (searchMode === 'deep' && currentSearchQuery) {
    // Use deep search results
    processedItems = deepSearchResults;
  } else if (currentSearchQuery) {
    // Quick search in current folder
    processedItems = quickSearch(items, currentSearchQuery);
    mode = 'quick';
  } else {
    // No search, show all items
    processedItems = items;
    mode = 'normal';
  }
  
  // Apply sorting
  processedItems = sortItems(processedItems);
  
  return {
    items: processedItems,
    mode: mode,
    query: currentSearchQuery
  };
}

/**
 * Setup sort button handlers
 */
function setupSortButtonHandlers() {
  const sortButtons = document.querySelectorAll('.sort-option-btn[data-sort]');
  sortButtons.forEach(btn => {
    btn.addEventListener('click', () => {
      const sortMode = btn.dataset.sort;
      if (sortMode) {
        currentSortMode = sortMode;
        saveSortPreference(sortMode);
        updateSortButtonStates();
        
        // Trigger re-render
        if (_onFilterChange) {
          _onFilterChange();
        }
      }
    });
  });
}

/**
 * Update sort button active states
 */
function updateSortButtonStates() {
  const sortButtons = document.querySelectorAll('.sort-option-btn[data-sort]');
  sortButtons.forEach(btn => {
    if (btn.dataset.sort === currentSortMode) {
      btn.classList.add('active');
    } else {
      btn.classList.remove('active');
    }
  });
}


/**
 * Get current sort mode
 * @returns {string}
 */
export function getCurrentSortMode() {
  return currentSortMode;
}

/**
 * Get current search query
 * @returns {string}
 */
export function getCurrentSearchQuery() {
  return currentSearchQuery;
}

/**
 * Get current search mode
 * @returns {string}
 */
export function getSearchMode() {
  return searchMode;
}

/**
 * Check if search is active (quick or deep)
 * @returns {boolean}
 */
export function isSearchActive() {
  return currentSearchQuery.trim().length > 0;
}

/**
 * Remove an item from search results (used after delete)
 * @param {string} id - Item ID (fullPath or name)
 */
export function removeSearchResult(id) {
  if (searchMode !== 'deep') return;
  
  // Filter out the deleted item
  deepSearchResults = deepSearchResults.filter(item => (item.fullPath || item.name) !== id);
  
  // Trigger re-render
  if (_onFilterChange) {
    _onFilterChange();
  }
}

/**
 * Rename an item in search results (used after rename)
 * @param {string} id - Item ID (fullPath or name)
 * @param {string} newName - New filename
 */
export function renameSearchResult(id, newName) {
  if (searchMode !== 'deep') return;
  
  const item = deepSearchResults.find(item => (item.fullPath || item.name) === id);
  if (item) {
    item.name = newName;
    // Update fullPath if it exists (Deep Search items have it)
    if (item.fullPath) {
      // Reconstruct fullPath with new name
      // displayPath is the parent folder path
      if (item.displayPath) {
        item.fullPath = `${item.displayPath}/${newName}`;
      } else {
        item.fullPath = newName; // Root
      }
    }
    
    // Trigger re-render
    if (_onFilterChange) {
      _onFilterChange();
    }
  }
}

/**
 * Point a search result at its new place (used after move)
 * @param {string} id - Item ID (its full path)
 * @param {string} folder - The folder it was moved into ('' for the root)
 */
export function moveSearchResult(id, folder) {
  if (searchMode !== 'deep') return;

  const item = deepSearchResults.find(item => (item.fullPath || item.name) === id);
  if (!item) return;
  item.fullPath = folder ? `${folder}/${item.name}` : item.name;
  item.displayPath = folder;
  item.breadcrumbs = folder ? folder.split('/') : [];

  if (_onFilterChange) {
    _onFilterChange();
  }
}

/**
 * Reset search state
 */
export function resetSearch() {
  // Cancel any ongoing search
  if (abortController) {
    abortController.abort();
    abortController = null;
  }
  
  currentSearchQuery = '';
  searchMode = 'quick';
  deepSearchResults = [];
  searchInProgress = false;
  
  if (searchInput) {
    searchInput.value = '';
  }
  
  if (clearSearchBtn) {
    clearSearchBtn.classList.add('hidden');
  }
  
  if (deepSearchCheckbox) {
    deepSearchCheckbox.checked = false;
  }
  
  hideSearchProgress();
}
