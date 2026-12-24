// ui/viewer/renderers/media.js
// Video and audio through the browser's own player (<video>, <audio>).
// Nothing is fetched until the file is shown, and then only its metadata
// until play is pressed. Leaving the file stops the download, so a long
// film doesn't keep a connection open or count against the rate limit.
// Audio gets a card with the file's icon and name above the player.

import { viewerKind } from '../../../fileTypes.js';
import { createFileIconElement } from '../../fileIcons.js';

const NETWORK_ERROR = 'The file stopped loading. Check the connection and try again.';
const UNPLAYABLE = 'This browser can\u2019t play this file.';
const NO_PICTURE = 'No picture to show: the file has only sound, or this browser can\u2019t decode its video.';

/**
 * @param {HTMLElement} stage
 * @param {{ item: Object, src: string, signal: AbortSignal, fail: Function }} context
 * @returns {{ unmount: Function }}
 */
export function mount(stage, { item, src, signal, fail }) {
  const kind = viewerKind(item.name);
  const frame = document.createElement('div');
  frame.className = `viewer-media viewer-${kind}`;

  const player = document.createElement(kind);
  player.controls = true;
  player.preload = 'metadata';
  if (kind === 'video') {
    // Keeps iPhones from forcing fullscreen; the controls still offer it.
    player.playsInline = true;
  } else {
    const name = document.createElement('p');
    name.className = 'viewer-media-name';
    name.textContent = item.name;
    frame.append(createFileIconElement(item.name, 'file'), name);
  }

  const listen = (type, handler) => player.addEventListener(type, handler, { signal });
  listen('error', () => {
    // An error after leaving the file is the download being stopped.
    if (!player.isConnected) return;
    fail(player.error?.code === MediaError.MEDIA_ERR_NETWORK ? NETWORK_ERROR : UNPLAYABLE);
  });
  listen('loadedmetadata', () => {
    if (kind !== 'video' || player.videoWidth > 0) return;
    const notice = document.createElement('p');
    notice.className = 'viewer-media-notice';
    notice.textContent = NO_PICTURE;
    frame.prepend(notice);
  });

  player.src = src;
  frame.append(player);
  stage.append(frame);

  return {
    unmount() {
      frame.remove();
      // Dropping the source and reloading is what actually ends the
      // download; pausing alone keeps the connection.
      player.pause();
      player.removeAttribute('src');
      player.load();
    },
  };
}
