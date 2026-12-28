/* 无 DOM 的 Workbench 停靠模型与右侧栏几何计算。
   对外保持不可变：每个操作先克隆再返回新快照；语义对齐 DSH 右侧栏：
   单个停靠标签条、最多两个水平 pane、每个 pane 每种页面仅一个、以及可浮动标签。 */

export const GUIDE_KIND = 'guide';
export const FILES_KIND = 'files';
export const RESULTS_KIND = 'results';
export const ACTIVITY_KIND = 'activity';
export const CONTEXT_KIND = 'context';
export const TERMINAL_KIND = 'terminal';
export const PREVIEW_KIND = 'preview';
export const PAGE_KINDS = Object.freeze([
  GUIDE_KIND,
  FILES_KIND,
  RESULTS_KIND,
  ACTIVITY_KIND,
  CONTEXT_KIND,
]);
export const MAX_PANES = 2;
export const CENTER_MIN = 400;
export const RIGHTBAR_MIN = 300;
export const RIGHTBAR_MAX_RATIO = 0.7;
export const RIGHTBAR_DEFAULT_RATIO = 0.45;
export const AUTO_FULLSCREEN_BREAKPOINT = 768;
export const SPLIT_MIN_RATIO = 0.2;
export const SPLIT_MAX_RATIO = 0.8;

const PAGE_CONTENT_PREFIX = 'page:';
const FILE_CONTENT_PREFIX = 'file:';
const TERMINAL_CONTENT_PREFIX = 'terminal:';
const FLOAT_MIN_WIDTH = 320;
const FLOAT_MIN_HEIGHT = 220;

function isRecord(value) {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function isPageKind(kind) {
  return PAGE_KINDS.includes(kind);
}

function isTerminalId(value) {
  return typeof value === 'string' && /^[A-Za-z0-9_-]{1,128}$/.test(value);
}

function normalizeTerminalTitle(value) {
  return typeof value === 'string' ? value.trim().slice(0, 80) : '';
}

function cloneTab(tab) {
  const copy = { ...tab };
  if (copy.path === undefined) delete copy.path;
  return copy;
}

function cloneDock(state) {
  const tabs = {};
  for (const [id, tab] of Object.entries(state.tabs)) tabs[id] = cloneTab(tab);
  return {
    version: 2,
    expanded: state.expanded === true,
    mode: state.mode === 'fullscreen' ? 'fullscreen' : 'push',
    panes: state.panes.map((pane) => ({
      id: pane.id,
      tabs: [...pane.tabs],
      activeTabId: pane.activeTabId ?? null,
    })),
    tabs,
    activePaneId: state.activePaneId,
    floats: state.floats.map((float) => ({
      paneId: float.paneId,
      tabId: float.tabId,
      rect: { ...float.rect },
    })),
    splitRatio: state.splitRatio,
    nextId: state.nextId,
  };
}

export function createDockState() {
  return {
    version: 2,
    expanded: false,
    mode: 'push',
    panes: [{ id: 'pane-1', tabs: [], activeTabId: null }],
    tabs: {},
    activePaneId: 'pane-1',
    floats: [],
    splitRatio: 0.5,
    nextId: 1,
  };
}

function clampRatio(ratio) {
  const numeric = Number(ratio);
  if (!Number.isFinite(numeric)) return 0.5;
  return Math.min(SPLIT_MAX_RATIO, Math.max(SPLIT_MIN_RATIO, Math.round(numeric * 100) / 100));
}

function clampWidth(px, min, max) {
  return Math.min(max, Math.max(min, Math.round(px)));
}

/** Resolve the right Workbench panel width and track for one frame width. */
export function computeWorkbenchGeometry(viewportWidth, preference, dock, options = {}) {
  const viewport = Math.max(0, Number(viewportWidth) || 0);
  const conversationMaximized = !!(options && options.conversationMaximized);
  const expanded = !!(dock && dock.expanded) && !conversationMaximized;
  const mode = dock && dock.mode === 'fullscreen' ? 'fullscreen' : 'push';
  const autoFullscreen = viewport > 0 && viewport < AUTO_FULLSCREEN_BREAKPOINT;
  const rawPreference =
    typeof preference === 'number' && Number.isFinite(preference)
      ? preference
      : viewport * RIGHTBAR_DEFAULT_RATIO;
  const maxWidth = Math.max(RIGHTBAR_MIN, viewport * RIGHTBAR_MAX_RATIO);
  const preferred = Math.max(RIGHTBAR_MIN, Math.round(rawPreference));
  const available = viewport - CENTER_MIN;
  const normalRightbar =
    viewport <= 0 || available < RIGHTBAR_MIN
      ? 0
      : Math.min(available, clampWidth(preferred, RIGHTBAR_MIN, maxWidth));
  const fullscreen = autoFullscreen || mode === 'fullscreen';
  const canShow = normalRightbar > 0;
  const shown = expanded && (canShow || autoFullscreen);
  const trackWidth =
    shown && !autoFullscreen && canShow ? normalRightbar : 0;
  return {
    viewportWidth: viewport,
    panelWidth: fullscreen ? viewport + 1 : normalRightbar,
    trackWidth,
    centerWidth: Math.max(0, viewport - trackWidth),
    fullscreen,
    autoFullscreen,
    canShow,
    shown,
  };
}

function mint(draft, prefix) {
  const next = Number.isFinite(draft.nextId) && draft.nextId > 0 ? Math.floor(draft.nextId) : 1;
  draft.nextId = next + 1;
  return `${prefix}-${next}`;
}

function basename(path) {
  const parts = String(path).split('/').filter(Boolean);
  return parts.length ? parts[parts.length - 1] : String(path);
}

function createTabRecord(draft, kind, extra = {}) {
  const id = mint(draft, 'tab');
  if (isPageKind(kind)) {
    return {
      id,
      kind,
      contentId: `${PAGE_CONTENT_PREFIX}${kind}`,
      title: '',
    };
  }
  if (kind === TERMINAL_KIND) {
    const terminalId = extra.terminalId;
    return {
      id,
      kind: TERMINAL_KIND,
      contentId: `${TERMINAL_CONTENT_PREFIX}${terminalId}`,
      title: normalizeTerminalTitle(extra.title),
      terminalId,
    };
  }
  const path = extra.path;
  return {
    id,
    kind: PREVIEW_KIND,
    contentId: `${FILE_CONTENT_PREFIX}${path}`,
    title: basename(path),
    path,
  };
}

function findPane(state, paneId) {
  return state.panes.find((pane) => pane.id === paneId) || null;
}

function findDockedTab(state, tabId) {
  for (const pane of state.panes) {
    const index = pane.tabs.indexOf(tabId);
    if (index >= 0) return { pane, index };
  }
  return null;
}

function findFloatByTab(state, tabId) {
  const index = state.floats.findIndex((float) => float.tabId === tabId);
  return index >= 0 ? { float: state.floats[index], index } : null;
}

function pageTabInPane(state, pane, kind) {
  return pane.tabs.find((id) => state.tabs[id] && state.tabs[id].kind === kind) || null;
}

function seedGuide(draft, pane) {
  const guide = createTabRecord(draft, GUIDE_KIND);
  draft.tabs[guide.id] = guide;
  pane.tabs.push(guide.id);
  pane.activeTabId = guide.id;
  return guide;
}

function settleDock(draft) {
  if (!Array.isArray(draft.panes) || !draft.panes.length) {
    draft.panes = [{ id: 'pane-1', tabs: [], activeTabId: null }];
  }
  draft.panes = draft.panes.filter(
    (pane, index) => index === 0 || pane.tabs.length > 0,
  );
  if (!draft.panes.length) {
    draft.panes = [{ id: 'pane-1', tabs: [], activeTabId: null }];
  }
  const root = draft.panes[0];
  if (draft.expanded && root.tabs.length === 0) {
    seedGuide(draft, root);
  }
  for (const pane of draft.panes) {
    if (!pane.tabs.includes(pane.activeTabId)) {
      pane.activeTabId = pane.tabs[0] ?? null;
    }
  }
  if (!draft.panes.some((pane) => pane.id === draft.activePaneId)) {
    const withTabs = draft.panes.find((pane) => pane.activeTabId) || draft.panes[0];
    draft.activePaneId = withTabs.id;
  }
  draft.splitRatio = clampRatio(draft.splitRatio);
  return draft;
}

function focusDockedTab(draft, pane, tabId) {
  pane.activeTabId = tabId;
  draft.activePaneId = pane.id;
  draft.expanded = true;
}

export function expandWorkbench(state) {
  const draft = cloneDock(state);
  draft.expanded = true;
  return settleDock(draft);
}

export function collapseWorkbench(state) {
  const draft = cloneDock(state);
  draft.expanded = false;
  return settleDock(draft);
}

export function toggleWorkbench(state) {
  return state.expanded ? collapseWorkbench(state) : expandWorkbench(state);
}

export function toggleFullscreen(state) {
  const draft = cloneDock(state);
  draft.mode = draft.mode === 'fullscreen' ? 'push' : 'fullscreen';
  return draft;
}

export function focusPane(state, paneId) {
  const draft = cloneDock(state);
  if (draft.panes.some((pane) => pane.id === paneId)) draft.activePaneId = paneId;
  return draft;
}

export function focusTab(state, tabId) {
  const draft = cloneDock(state);
  const docked = findDockedTab(draft, tabId);
  if (docked) {
    focusDockedTab(draft, docked.pane, tabId);
    return draft;
  }
  const floating = findFloatByTab(draft, tabId);
  if (floating) {
    draft.floats.splice(floating.index, 1);
    draft.floats.push(floating.float);
    draft.expanded = true;
  }
  return draft;
}

export function openPage(state, kind, options = {}) {
  if (!isPageKind(kind)) return cloneDock(state);
  const draft = cloneDock(state);
  let replaceId = typeof options.replaceTabId === 'string' ? options.replaceTabId : null;
  let target = null;
  let replaceIndex = -1;

  if (replaceId) {
    const located = findDockedTab(draft, replaceId);
    if (located) {
      target = located.pane;
      replaceIndex = located.index;
    } else {
      replaceId = null;
    }
  }
  if (!target) {
    target =
      (options.paneId && findPane(draft, options.paneId)) ||
      findPane(draft, draft.activePaneId) ||
      draft.panes[0];
  }

  const existing = pageTabInPane(draft, target, kind);
  if (existing) {
    if (replaceId && replaceId !== existing) {
      const index = target.tabs.indexOf(replaceId);
      if (index >= 0) target.tabs.splice(index, 1);
      delete draft.tabs[replaceId];
    }
    focusDockedTab(draft, target, existing);
    return settleDock(draft);
  }

  const tab = createTabRecord(draft, kind);
  draft.tabs[tab.id] = tab;
  if (replaceIndex >= 0) {
    const oldId = target.tabs[replaceIndex];
    target.tabs[replaceIndex] = tab.id;
    delete draft.tabs[oldId];
  } else {
    target.tabs.push(tab.id);
  }
  focusDockedTab(draft, target, tab.id);
  return settleDock(draft);
}

export function openGuideTab(state, paneId) {
  const draft = cloneDock(state);
  const target =
    (paneId && findPane(draft, paneId)) ||
    findPane(draft, draft.activePaneId) ||
    draft.panes[0];
  const existing = pageTabInPane(draft, target, GUIDE_KIND);
  if (existing) {
    focusDockedTab(draft, target, existing);
    return settleDock(draft);
  }
  const guide = seedGuide(draft, target);
  focusDockedTab(draft, target, guide.id);
  return settleDock(draft);
}

export function openPreview(state, path, options = {}) {
  const draft = cloneDock(state);
  if (
    typeof path !== 'string' ||
    !path ||
    path.endsWith('/') ||
    path.split('/').some((segment) => segment === '' || segment === '.' || segment === '..')
  ) {
    return draft;
  }
  const contentId = `${FILE_CONTENT_PREFIX}${path}`;
  for (const pane of draft.panes) {
    const existing = pane.tabs.find(
      (id) => draft.tabs[id] && draft.tabs[id].kind === PREVIEW_KIND && draft.tabs[id].contentId === contentId,
    );
    if (existing) {
      focusDockedTab(draft, pane, existing);
      return settleDock(draft);
    }
  }
  const floatingIndex = draft.floats.findIndex((float) => {
    const tab = draft.tabs[float.tabId];
    return tab && tab.kind === PREVIEW_KIND && tab.contentId === contentId;
  });
  if (floatingIndex >= 0) {
    const [float] = draft.floats.splice(floatingIndex, 1);
    draft.floats.push(float);
    draft.expanded = true;
    return settleDock(draft);
  }
  const target =
    (options.paneId && findPane(draft, options.paneId)) ||
    findPane(draft, draft.activePaneId) ||
    draft.panes[0];
  const tab = createTabRecord(draft, PREVIEW_KIND, { path });
  draft.tabs[tab.id] = tab;
  target.tabs.push(tab.id);
  focusDockedTab(draft, target, tab.id);
  return settleDock(draft);
}

export function openTerminal(state, terminalId, options = {}) {
  const draft = cloneDock(state);
  if (!isTerminalId(terminalId)) return draft;
  const contentId = `${TERMINAL_CONTENT_PREFIX}${terminalId}`;
  for (const pane of draft.panes) {
    const existing = pane.tabs.find(
      (id) =>
        draft.tabs[id] &&
        draft.tabs[id].kind === TERMINAL_KIND &&
        draft.tabs[id].contentId === contentId,
    );
    if (existing) {
      focusDockedTab(draft, pane, existing);
      return settleDock(draft);
    }
  }
  const floatingIndex = draft.floats.findIndex((float) => {
    const tab = draft.tabs[float.tabId];
    return tab && tab.kind === TERMINAL_KIND && tab.contentId === contentId;
  });
  if (floatingIndex >= 0) {
    const [float] = draft.floats.splice(floatingIndex, 1);
    draft.floats.push(float);
    draft.expanded = true;
    return settleDock(draft);
  }
  let target = null;
  let replaceIndex = -1;
  if (typeof options.replaceTabId === 'string') {
    const located = findDockedTab(draft, options.replaceTabId);
    if (located) {
      target = located.pane;
      replaceIndex = located.index;
    }
  }
  if (!target) {
    target =
      (options.paneId && findPane(draft, options.paneId)) ||
      findPane(draft, draft.activePaneId) ||
      draft.panes[0];
  }
  const tab = createTabRecord(draft, TERMINAL_KIND, {
    terminalId,
    title: options.title,
  });
  draft.tabs[tab.id] = tab;
  if (replaceIndex >= 0) {
    const oldId = target.tabs[replaceIndex];
    target.tabs[replaceIndex] = tab.id;
    delete draft.tabs[oldId];
  } else {
    target.tabs.push(tab.id);
  }
  focusDockedTab(draft, target, tab.id);
  return settleDock(draft);
}

export function canCloseTab(state, tabId) {
  const tab = state.tabs[tabId];
  if (!tab) return false;
  if (findFloatByTab(state, tabId)) return true;
  const docked = findDockedTab(state, tabId);
  if (!docked) return false;
  if (
    tab.kind === GUIDE_KIND &&
    state.panes.length === 1 &&
    docked.pane.tabs.length === 1
  ) {
    return false;
  }
  return true;
}

export function closeTab(state, tabId) {
  const draft = cloneDock(state);
  if (!draft.tabs[tabId]) return draft;
  const floating = findFloatByTab(draft, tabId);
  if (floating) {
    draft.floats.splice(floating.index, 1);
    delete draft.tabs[tabId];
    return settleDock(draft);
  }
  if (!canCloseTab(draft, tabId)) return draft;
  const located = findDockedTab(draft, tabId);
  if (!located) return draft;
  located.pane.tabs.splice(located.index, 1);
  delete draft.tabs[tabId];
  if (located.pane.activeTabId === tabId) {
    const nextIndex = Math.min(located.index, located.pane.tabs.length - 1);
    located.pane.activeTabId = nextIndex >= 0 ? located.pane.tabs[nextIndex] : null;
  }
  return settleDock(draft);
}

export function canSplitPane(state, paneId) {
  if (!state || state.panes.length >= MAX_PANES) return false;
  const target =
    (paneId && findPane(state, paneId)) ||
    findPane(state, state.activePaneId) ||
    state.panes[0];
  return !!target && target.tabs.length >= 2;
}

export function splitPane(state, paneId) {
  const draft = cloneDock(state);
  if (!canSplitPane(draft, paneId)) return draft;
  const target =
    (paneId && findPane(draft, paneId)) ||
    findPane(draft, draft.activePaneId) ||
    draft.panes[0];
  const activeId =
    target.activeTabId && target.tabs.includes(target.activeTabId)
      ? target.activeTabId
      : target.tabs[target.tabs.length - 1];
  const sourceIndex = target.tabs.indexOf(activeId);
  const index = draft.panes.indexOf(target);
  target.tabs.splice(sourceIndex, 1);
  if (target.activeTabId === activeId) {
    const nextIndex = Math.min(sourceIndex, target.tabs.length - 1);
    target.activeTabId = nextIndex >= 0 ? target.tabs[nextIndex] : null;
  }
  const paneIdValue = mint(draft, 'pane');
  const newPane = { id: paneIdValue, tabs: [activeId], activeTabId: activeId };
  draft.panes.splice(index + 1, 0, newPane);
  draft.activePaneId = newPane.id;
  draft.expanded = true;
  return settleDock(draft);
}

export function moveTab(state, tabId, toPaneId, index) {
  const draft = cloneDock(state);
  const source = findDockedTab(draft, tabId);
  const target = findPane(draft, toPaneId);
  if (!source || !target) return draft;
  const tab = draft.tabs[tabId];
  const clampIndex = (value, length) =>
    Number.isFinite(value)
      ? Math.min(Math.max(0, Math.floor(value)), length)
      : length;

  if (source.pane.id === target.id) {
    const [moved] = source.pane.tabs.splice(source.index, 1);
    const at = clampIndex(index, source.pane.tabs.length);
    source.pane.tabs.splice(at, 0, moved);
    source.pane.activeTabId = moved;
    draft.activePaneId = source.pane.id;
    return settleDock(draft);
  }

  if (isPageKind(tab.kind)) {
    const existing = pageTabInPane(draft, target, tab.kind);
    if (existing) {
      source.pane.tabs.splice(source.index, 1);
      delete draft.tabs[tabId];
      if (source.pane.activeTabId === tabId) {
        const nextIndex = Math.min(source.index, source.pane.tabs.length - 1);
        source.pane.activeTabId = nextIndex >= 0 ? source.pane.tabs[nextIndex] : null;
      }
      focusDockedTab(draft, target, existing);
      return settleDock(draft);
    }
  }

  source.pane.tabs.splice(source.index, 1);
  if (source.pane.activeTabId === tabId) {
    const nextIndex = Math.min(source.index, source.pane.tabs.length - 1);
    source.pane.activeTabId = nextIndex >= 0 ? source.pane.tabs[nextIndex] : null;
  }
  const at = clampIndex(index, target.tabs.length);
  target.tabs.splice(at, 0, tabId);
  focusDockedTab(draft, target, tabId);
  return settleDock(draft);
}

export function dropTab(state, tabId, paneId, zone) {
  const draft = cloneDock(state);
  const source = findDockedTab(draft, tabId);
  const target = findPane(draft, paneId);
  if (!source || !target) return draft;
  const normalizedZone =
    zone === 'left' || zone === 'right' ? zone : 'center';

  if (normalizedZone === 'center') {
    if (source.pane.id === target.id) return draft;
    return moveTab(draft, tabId, target.id);
  }
  if (draft.panes.length >= MAX_PANES) {
    if (source.pane.id === target.id) return draft;
    return moveTab(draft, tabId, target.id);
  }
  // 边缘拆分必须给源 pane 留下标签，避免为空 pane 重新播种 Guide 而产生重复页。
  if (source.pane.tabs.length < 2) return draft;

  source.pane.tabs.splice(source.index, 1);
  if (source.pane.activeTabId === tabId) {
    const nextIndex = Math.min(source.index, source.pane.tabs.length - 1);
    source.pane.activeTabId = nextIndex >= 0 ? source.pane.tabs[nextIndex] : null;
  }
  const newPaneId = mint(draft, 'pane');
  const newPane = { id: newPaneId, tabs: [tabId], activeTabId: tabId };
  const targetIndex = draft.panes.indexOf(target);
  const insertAt = normalizedZone === 'left' ? targetIndex : targetIndex + 1;
  draft.panes.splice(insertAt, 0, newPane);
  focusDockedTab(draft, newPane, tabId);
  return settleDock(draft);
}

export function floatTab(state, tabId, rect) {
  const draft = cloneDock(state);
  const located = findDockedTab(draft, tabId);
  if (!located || !draft.tabs[tabId]) return draft;
  const fallback = { x: 80, y: 80, width: 520, height: 380 };
  const source = rect && isRecord(rect) ? rect : fallback;
  const width = Math.max(FLOAT_MIN_WIDTH, Math.round(Number(source.width) || fallback.width));
  const height = Math.max(FLOAT_MIN_HEIGHT, Math.round(Number(source.height) || fallback.height));
  const x = Number.isFinite(Number(source.x)) ? Math.round(Number(source.x)) : fallback.x;
  const y = Number.isFinite(Number(source.y)) ? Math.round(Number(source.y)) : fallback.y;
  located.pane.tabs.splice(located.index, 1);
  if (located.pane.activeTabId === tabId) {
    const nextIndex = Math.min(located.index, located.pane.tabs.length - 1);
    located.pane.activeTabId = nextIndex >= 0 ? located.pane.tabs[nextIndex] : null;
  }
  const paneId = mint(draft, 'float');
  draft.floats.push({ paneId, tabId, rect: { x, y, width, height } });
  return settleDock(draft);
}

export function moveFloat(state, paneId, x, y) {
  const draft = cloneDock(state);
  const float = draft.floats.find((entry) => entry.paneId === paneId);
  if (!float) return draft;
  if (Number.isFinite(Number(x))) float.rect.x = Math.round(Number(x));
  if (Number.isFinite(Number(y))) float.rect.y = Math.round(Number(y));
  return draft;
}

export function resizeFloat(state, paneId, rect) {
  const draft = cloneDock(state);
  const float = draft.floats.find((entry) => entry.paneId === paneId);
  if (!float || !isRecord(rect)) return draft;
  if (Number.isFinite(Number(rect.x))) float.rect.x = Math.round(Number(rect.x));
  if (Number.isFinite(Number(rect.y))) float.rect.y = Math.round(Number(rect.y));
  if (Number.isFinite(Number(rect.width))) {
    float.rect.width = Math.max(FLOAT_MIN_WIDTH, Math.round(Number(rect.width)));
  }
  if (Number.isFinite(Number(rect.height))) {
    float.rect.height = Math.max(FLOAT_MIN_HEIGHT, Math.round(Number(rect.height)));
  }
  return draft;
}

export function unfloatPane(state, paneId, toPaneId) {
  const draft = cloneDock(state);
  const index = draft.floats.findIndex((entry) => entry.paneId === paneId);
  if (index < 0) return draft;
  const [{ tabId }] = draft.floats.splice(index, 1);
  const tab = draft.tabs[tabId];
  if (!tab) return settleDock(draft);
  const target =
    (toPaneId && findPane(draft, toPaneId)) ||
    findPane(draft, draft.activePaneId) ||
    draft.panes[0];
  if (isPageKind(tab.kind)) {
    const existing = pageTabInPane(draft, target, tab.kind);
    if (existing) {
      delete draft.tabs[tabId];
      focusDockedTab(draft, target, existing);
      return settleDock(draft);
    }
  }
  target.tabs.push(tabId);
  focusDockedTab(draft, target, tabId);
  return settleDock(draft);
}

export function setSplitRatio(state, ratio) {
  const draft = cloneDock(state);
  draft.splitRatio = clampRatio(ratio);
  return draft;
}

function sanitizeFloatRect(raw) {
  if (!isRecord(raw)) return null;
  const x = Number(raw.x);
  const y = Number(raw.y);
  const width = Number(raw.width);
  const height = Number(raw.height);
  if (![x, y, width, height].every(Number.isFinite)) return null;
  return {
    x: Math.round(x),
    y: Math.round(y),
    width: Math.max(FLOAT_MIN_WIDTH, Math.round(width)),
    height: Math.max(FLOAT_MIN_HEIGHT, Math.round(height)),
  };
}

function migrateLegacyDock(raw) {
  const draft = createDockState();
  draft.expanded = raw && raw.open === true;
  const wanted = [];
  let legacyActiveKind = null;
  if (raw && Array.isArray(raw.panes)) {
    const activePane =
      raw.panes.find((pane) => pane && pane.id === raw.activePane) ||
      raw.panes[0];
    if (activePane && typeof activePane.activeTab === 'string') {
      legacyActiveKind = activePane.activeTab;
    }
    for (const pane of raw.panes) {
      if (!pane || !Array.isArray(pane.tabs)) continue;
      for (const tab of pane.tabs) {
        if (isPageKind(tab) && !wanted.includes(tab)) wanted.push(tab);
      }
    }
  } else if (raw && typeof raw.tab === 'string' && isPageKind(raw.tab)) {
    wanted.push(raw.tab);
    legacyActiveKind = raw.tab;
  }
  const previewPath =
    raw && typeof raw.previewPath === 'string' && raw.previewPath
      ? raw.previewPath
      : null;

  const root = draft.panes[0];
  let activeId = null;
  const byKind = {};
  for (const kind of wanted) {
    const tab = createTabRecord(draft, kind);
    draft.tabs[tab.id] = tab;
    root.tabs.push(tab.id);
    byKind[kind] = tab.id;
    if (activeId === null && kind === legacyActiveKind) activeId = tab.id;
  }
  if (previewPath) {
    const preview = createTabRecord(draft, PREVIEW_KIND, { path: previewPath });
    draft.tabs[preview.id] = preview;
    root.tabs.push(preview.id);
    activeId = preview.id;
  }
  if (activeId === null && legacyActiveKind && byKind[legacyActiveKind]) {
    activeId = byKind[legacyActiveKind];
  }
  if (activeId === null) activeId = root.tabs[0] ?? null;
  root.activeTabId = activeId;
  draft.activePaneId = root.id;
  return settleDock(draft);
}

function normalizeVersionTwo(raw) {
  const draft = createDockState();
  draft.expanded = raw.expanded === true;
  draft.mode = raw.mode === 'fullscreen' ? 'fullscreen' : 'push';
  draft.splitRatio = clampRatio(raw.splitRatio);

  const validTabs = {};
  if (isRecord(raw.tabs)) {
    for (const [key, value] of Object.entries(raw.tabs)) {
      if (!isRecord(value)) continue;
      const id = typeof key === 'string' && key ? key : null;
      if (!id) continue;
      const kind = value.kind;
      if (isPageKind(kind)) {
        validTabs[id] = {
          id,
          kind,
          contentId: `${PAGE_CONTENT_PREFIX}${kind}`,
          title: '',
        };
      } else if (kind === PREVIEW_KIND) {
        const path = typeof value.path === 'string' ? value.path : '';
        if (
          !path ||
          path.endsWith('/') ||
          path.split('/').some((segment) => segment === '' || segment === '.' || segment === '..')
        ) {
          continue;
        }
        validTabs[id] = {
          id,
          kind: PREVIEW_KIND,
          contentId: `${FILE_CONTENT_PREFIX}${path}`,
          title: basename(path),
          path,
        };
      } else if (kind === TERMINAL_KIND) {
        const terminalId =
          typeof value.terminalId === 'string'
            ? value.terminalId
            : typeof value.contentId === 'string' && value.contentId.startsWith(TERMINAL_CONTENT_PREFIX)
              ? value.contentId.slice(TERMINAL_CONTENT_PREFIX.length)
              : '';
        if (!isTerminalId(terminalId)) continue;
        validTabs[id] = {
          id,
          kind: TERMINAL_KIND,
          contentId: `${TERMINAL_CONTENT_PREFIX}${terminalId}`,
          title: normalizeTerminalTitle(value.title),
          terminalId,
        };
      }
    }
  }

  const usedTabIds = new Set();
  const panes = [];
  const rawPanes = Array.isArray(raw.panes) ? raw.panes.slice(0, MAX_PANES) : [];
  for (let index = 0; index < rawPanes.length; index += 1) {
    const rawPane = rawPanes[index];
    if (!isRecord(rawPane)) continue;
    const paneId =
      typeof rawPane.id === 'string' && rawPane.id ? rawPane.id : `pane-${index + 1}`;
    if (panes.some((pane) => pane.id === paneId)) continue;
    const tabs = [];
    const pagesInPane = new Set();
    const duplicateAlias = new Map();
    for (const rawTabId of Array.isArray(rawPane.tabs) ? rawPane.tabs : []) {
      if (typeof rawTabId !== 'string') continue;
      const tab = validTabs[rawTabId];
      if (!tab || usedTabIds.has(rawTabId)) continue;
      if (isPageKind(tab.kind)) {
        if (pagesInPane.has(tab.kind)) {
          const existing = tabs.find((id) => validTabs[id].kind === tab.kind);
          if (existing) duplicateAlias.set(rawTabId, existing);
          continue;
        }
        pagesInPane.add(tab.kind);
      } else {
        const duplicate = tabs.find(
          (id) => validTabs[id].contentId === tab.contentId && validTabs[id].kind === tab.kind,
        );
        if (duplicate) {
          duplicateAlias.set(rawTabId, duplicate);
          continue;
        }
      }
      usedTabIds.add(rawTabId);
      tabs.push(rawTabId);
    }
    let activeTabId =
      typeof rawPane.activeTabId === 'string' ? rawPane.activeTabId : null;
    if (duplicateAlias.has(activeTabId)) activeTabId = duplicateAlias.get(activeTabId);
    if (!tabs.includes(activeTabId)) activeTabId = tabs[0] ?? null;
    panes.push({ id: paneId, tabs, activeTabId });
  }
  if (!panes.length) panes.push({ id: 'pane-1', tabs: [], activeTabId: null });
  draft.panes = panes;

  const floats = [];
  const floatPaneIds = new Set();
  for (const rawFloat of Array.isArray(raw.floats) ? raw.floats : []) {
    if (!isRecord(rawFloat)) continue;
    const tabId = typeof rawFloat.tabId === 'string' ? rawFloat.tabId : null;
    if (!tabId || !validTabs[tabId] || usedTabIds.has(tabId)) continue;
    const rect = sanitizeFloatRect(rawFloat.rect);
    if (!rect) continue;
    const paneId =
      typeof rawFloat.paneId === 'string' && rawFloat.paneId && !floatPaneIds.has(rawFloat.paneId)
        ? rawFloat.paneId
        : `float-${floats.length + 1}`;
    usedTabIds.add(tabId);
    floatPaneIds.add(paneId);
    floats.push({ paneId, tabId, rect });
  }
  draft.floats = floats;

  const tabs = {};
  for (const [id, tab] of Object.entries(validTabs)) {
    if (usedTabIds.has(id)) tabs[id] = tab;
  }
  draft.tabs = tabs;

  let activePaneId =
    typeof raw.activePaneId === 'string' && draft.panes.some((pane) => pane.id === raw.activePaneId)
      ? raw.activePaneId
      : draft.panes[0].id;
  draft.activePaneId = activePaneId;

  let maxSuffix = 0;
  for (const id of [...usedTabIds, ...draft.panes.map((pane) => pane.id), ...floatPaneIds]) {
    const match = /-(\d+)$/.exec(id);
    if (match) maxSuffix = Math.max(maxSuffix, Number(match[1]));
  }
  const savedNext = Number.isFinite(Number(raw.nextId)) && Number(raw.nextId) > 0
    ? Math.floor(Number(raw.nextId))
    : 1;
  draft.nextId = Math.max(savedNext, maxSuffix + 1);
  return settleDock(draft);
}

/** 规范化持久化的 v2 状态，或迁移旧版 P1/P2 停靠结构（把旧双 pane 合并为单标签条）。 */
export function hydrateDockState(raw) {
  if (!isRecord(raw)) return createDockState();
  if (raw.version === 2) return normalizeVersionTwo(raw);
  return migrateLegacyDock(raw);
}
