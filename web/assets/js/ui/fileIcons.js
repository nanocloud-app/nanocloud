// ui/fileIcons.js
// Icons and icon styling for the file types of fileTypes.js.

import { fileKind } from '../fileTypes.js';

/**
 * Get icon character for file type
 * @param {string} type - File type category (see fileKind), or 'folder'
 * @returns {string} Icon character
 */
export function getFileIcon(type) {
  switch (type) {
    case 'folder': return '📁';
    case 'image': return '🖼️';
    case 'video': return '🎬';
    case 'audio': return '🎵';
    case 'document': return '📄';
    case 'spreadsheet': return '📊';
    case 'presentation': return '📽️';
    case 'archive': return '📦';
    case 'code': return '💻';
    case 'config': return '⚙️';
    case 'font': return '🔤';
    default: return '📄';
  }
}

/**
 * Get CSS class for file type styling
 * @param {string} type - File type category
 * @returns {string} CSS class name
 */
export function getFileIconClass(type) {
  switch (type) {
    case 'folder': return 'folder';
    case 'image': return 'image';
    case 'video': return 'video';
    case 'audio': return 'audio';
    case 'document': return 'document';
    case 'spreadsheet': return 'document';
    case 'presentation': return 'document';
    case 'archive': return 'archive';
    case 'code': return 'document';
    case 'config': return 'document';
    case 'font': return 'document';
    default: return 'default';
  }
}

function iconElement(className, filename, type) {
  const iconEl = document.createElement('div');
  iconEl.className = className;
  const category = type === 'dir' ? 'folder' : fileKind(filename);
  iconEl.classList.add(getFileIconClass(category));
  const glyph = document.createElement('span');
  glyph.className = 'file-icon-glyph'; // hidden behind a thumbnail
  glyph.textContent = getFileIcon(category);
  iconEl.append(glyph);
  return iconEl;
}

/**
 * Create file icon element for grid view
 * @param {string} filename
 * @param {string} type - 'file' or 'dir'
 * @returns {HTMLElement}
 */
export function createFileIconElement(filename, type) {
  return iconElement('file-icon', filename, type);
}

/**
 * Create file icon element for list view (smaller)
 * @param {string} filename
 * @param {string} type - 'file' or 'dir'
 * @returns {HTMLElement}
 */
export function createListIconElement(filename, type) {
  return iconElement('file-list-icon', filename, type);
}
