/* Workbench tab registry and resource addresses for the Soma desktop Workspace. */

export const WORKBENCH_TABS = [
  { id: 'guide', kind: 'guide', titleKey: 'ui.workbench.guide' },
  { id: 'files', kind: 'files', titleKey: 'ui.workbench.files' },
  { id: 'results', kind: 'results', titleKey: 'ui.results.title' },
  { id: 'activity', kind: 'activity', titleKey: 'ui.workbench.activity' },
  { id: 'preview', kind: 'text', titleKey: 'ui.workbench.preview' },
];

const FILE_ADDRESS = 'soma-resource://file/';
const SIMPLE_TABS = new Set(['guide', 'files', 'results', 'activity']);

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
 * Resolve a Workbench resource address into a tab target.
 * File addresses map to the preview tab; simple pages map directly to core tabs.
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
      return { tab: 'preview', path: segments.join('/') };
    } catch (_) {
      return null;
    }
  }
  if (address.startsWith('soma-resource://')) {
    const kind = address.slice('soma-resource://'.length);
    if (SIMPLE_TABS.has(kind)) return { tab: kind };
  }
  return null;
}

export function resourceForTab(tab) {
  return tab === 'preview' ? null : tabResourceAddress(tab);
}
