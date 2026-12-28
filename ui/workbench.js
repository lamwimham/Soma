/* Workbench tab vocabulary and resource addresses for the Soma desktop Workspace. */

const NATIVE_OPEN_EXTENSIONS = new Set([
  'pdf', 'png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp', 'ico', 'tif', 'tiff', 'heic', 'heif',
  'avif', 'raw', 'psd',
  'doc', 'docx', 'xls', 'xlsx', 'ppt', 'pptx', 'odt', 'ods', 'odp', 'rtf', 'pages', 'numbers', 'key',
  'mp3', 'wav', 'm4a', 'aac', 'flac', 'ogg', 'opus', 'wma',
  'mp4', 'mov', 'm4v', 'avi', 'mkv', 'webm', 'wmv', 'mpg', 'mpeg',
  'zip', 'rar', '7z', 'tar', 'gz', 'bz2', 'xz', 'tgz', 'zipx', 'dmg', 'iso',
  'exe', 'dll', 'so', 'dylib', 'bin', 'o', 'a', 'class', 'jar', 'wasm',
]);

/** 文本/代码默认应用内 Preview；图片、文档、音视频和压缩包交给系统默认应用。 */
export function fileOpenMode(path) {
  const name = String(path || '').split('/').pop() || '';
  const dot = name.lastIndexOf('.');
  if (dot <= 0) return 'preview';
  const extension = name.slice(dot + 1).toLowerCase();
  return NATIVE_OPEN_EXTENSIONS.has(extension) ? 'native' : 'preview';
}

export const WORKBENCH_TABS = [
  { id: 'guide', kind: 'guide', titleKey: 'ui.workbench.guide', icon: 'guideSmall' },
  { id: 'files', kind: 'files', titleKey: 'ui.workbench.files', icon: 'folderClosed' },
  { id: 'results', kind: 'results', titleKey: 'ui.results.title', icon: 'check' },
  { id: 'activity', kind: 'activity', titleKey: 'ui.workbench.activity', icon: 'clock' },
  { id: 'preview', kind: 'preview', titleKey: 'ui.workbench.preview', icon: 'fileFilled' },
];

export const TAB_TITLES = Object.fromEntries(
  WORKBENCH_TABS.map((entry) => [entry.kind, entry.titleKey]),
);

export const TAB_ICONS = Object.fromEntries(
  WORKBENCH_TABS.map((entry) => [entry.kind, entry.icon]),
);

const FILE_ADDRESS = 'soma-resource://file/';
const PAGE_KINDS = new Set(['guide', 'files', 'results', 'activity']);

export function fileResourceAddress(path) {
  return `${FILE_ADDRESS}${String(path)
    .split('/')
    .map((segment) => encodeURIComponent(segment))
    .join('/')}`;
}

export function tabResourceAddress(tab) {
  return `soma-resource://${tab}`;
}

/**
 * Resolve a Workbench resource address: file addresses map to a file preview
 * target, and simple page addresses map to a Workbench page kind.
 */
export function resolveResource(address) {
  if (typeof address !== 'string') return null;
  if (address.startsWith(FILE_ADDRESS)) {
    const encoded = address.slice(FILE_ADDRESS.length);
    if (!encoded || encoded.endsWith('/')) return null;
    try {
      const segments = encoded.split('/').map((segment) => decodeURIComponent(segment));
      if (segments.some((segment) => segment === '' || segment === '.' || segment === '..')) {
        return null;
      }
      return { type: 'file', path: segments.join('/') };
    } catch (_) {
      return null;
    }
  }
  if (address.startsWith('soma-resource://')) {
    const kind = address.slice('soma-resource://'.length);
    if (PAGE_KINDS.has(kind)) return { type: 'page', page: kind };
  }
  return null;
}
