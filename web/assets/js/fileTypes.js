// fileTypes.js
// What a file is, from its name: the icon category (fileKind) and how the
// viewer shows it, if at all (viewerKind). This is the frontend's only
// extension table.
//
// The viewer kinds follow what browsers can show. AVI, WMV and the like
// keep their icon but are left to download: no browser plays them.

/**
 * [icon category, viewer kind, extensions the viewer shows, other extensions]
 */
const TYPES = [
  ['image', 'image', 'jpg jpeg png gif webp avif bmp ico svg heic heif tif tiff', ''],
  ['video', 'video', 'mp4 m4v mov webm ogv mkv 3gp', 'avi wmv flv mpeg mpg'],
  ['audio', 'audio', 'mp3 m4a aac wav flac ogg oga opus weba', 'wma'],
  ['document', 'text', 'txt md log', 'pdf doc docx rtf odt pages'],
  ['spreadsheet', 'text', 'csv tsv', 'xls xlsx ods numbers'],
  ['presentation', null, '', 'ppt pptx odp key'],
  ['archive', null, '', 'zip rar 7z tar gz bz2 xz dmg iso'],
  ['code', 'text',
    'js mjs ts jsx tsx html css scss sass less php py java c h cpp hpp cs rb go rs swift kt scala sh bash zsh bat ps1 sql', ''],
  ['config', 'text', 'json xml yaml yml toml ini cfg conf', ''],
  ['font', null, '', 'ttf otf woff woff2 eot'],
];

/**
 * The type each video and audio file is served with (as src/stream/mime.rs
 * does), to ask the browser whether it can play it.
 */
const MEDIA_TYPES = new Map(Object.entries({
  mp4: 'video/mp4', m4v: 'video/mp4', mov: 'video/quicktime', webm: 'video/webm',
  ogv: 'video/ogg', mkv: 'video/x-matroska', '3gp': 'video/3gpp',
  mp3: 'audio/mpeg', m4a: 'audio/mp4', aac: 'audio/aac', wav: 'audio/wav',
  flac: 'audio/flac', ogg: 'audio/ogg', oga: 'audio/ogg', opus: 'audio/opus',
  weba: 'audio/webm',
}));

/** Text files that usually have no extension (compared in lower case). */
const TEXT_NAMES = ['readme', 'license', 'licence', 'changelog', 'makefile', 'dockerfile'];

const BY_EXTENSION = new Map();
for (const [category, viewer, viewable, other] of TYPES) {
  for (const ext of viewable.split(' ').filter(Boolean)) BY_EXTENSION.set(ext, { category, viewer });
  for (const ext of other.split(' ').filter(Boolean)) BY_EXTENSION.set(ext, { category, viewer: null });
}
const TEXT_FILE = { category: 'document', viewer: 'text' };

/** The extension in lower case, or null (none, or a name like `.bashrc`). */
export function extensionOf(name) {
  const dot = name ? name.lastIndexOf('.') : -1;
  return dot > 0 ? name.slice(dot + 1).toLowerCase() : null;
}

function typeOf(name) {
  if (!name) return null;
  const ext = extensionOf(name);
  if (ext !== null) return BY_EXTENSION.get(ext) || null;
  return TEXT_NAMES.includes(name.toLowerCase()) ? TEXT_FILE : null;
}

/**
 * The icon category of a file: `image`, `video`, `audio`, `document`,
 * `spreadsheet`, `presentation`, `archive`, `code`, `config`, `font`, or
 * `default`.
 * @param {string} name
 */
export function fileKind(name) {
  return typeOf(name)?.category || 'default';
}

/**
 * How the viewer shows a file: `image`, `video`, `audio`, `text`, or
 * `null` when it is opened in a new tab (or downloaded) instead.
 * @param {string} name
 */
export function viewerKind(name) {
  return typeOf(name)?.viewer || null;
}

/**
 * The media type of a video or audio file the viewer plays, such as
 * `video/mp4`, or null for other files.
 * @param {string} name
 */
export function mediaType(name) {
  return MEDIA_TYPES.get(extensionOf(name)) ?? null;
}
