/* DSH 风格桌面框架：对话主列 + 右侧停靠 Workbench。
   Soma 是单对话窗口，因此省略 DSH 的第一列（侧边栏）；宽度、推挤/全屏、
   双 pane 与浮动标签等交互遵循 DSH 右侧栏约束。 */
import { create, setIcon } from './dom.js';
import * as Dock from './dock-model.js';
import { TAB_ICONS, TAB_TITLES } from './workbench.js';

const LAYOUT_KEY = 'soma.layout.v2';
const DOCK_PREFIX = 'soma.dock.v2.';
const LEGACY_DOCK_PREFIX = 'soma.dock.v1.';
const CONTROL_KEY = 'soma.control.v1';
const SECTIONS = new Set(['projects', 'trips', 'memory', 'skills', 'connections', 'model', 'permissions', 'diagnostics']);
const MIN_SPLIT_PANEL_WIDTH = 360;
const FLOAT_DEFAULT_WIDTH = 520;
const FLOAT_DEFAULT_HEIGHT = 380;
const FLOAT_MIN_WIDTH = 320;
const FLOAT_MIN_HEIGHT = 220;

function readJson(key, fallback) {
  try {
    const raw = window.localStorage ? window.localStorage.getItem(key) : null;
    if (!raw) return fallback;
    const parsed = JSON.parse(raw);
    return parsed && typeof parsed === 'object' ? parsed : fallback;
  } catch (_) {
    return fallback;
  }
}

function writeJson(key, value) {
  try {
    if (window.localStorage) window.localStorage.setItem(key, JSON.stringify(value));
  } catch (_) {
    /* Storage can be unavailable; the in-memory layout remains usable. */
  }
}

function clamp(value, min, max) {
  return Math.min(max, Math.max(min, value));
}

export function createShell({ text, createTabContent, onControlSection }) {
  const app = document.getElementById('app');
  const frame = document.getElementById('frame');
  const conversationColumn = document.getElementById('conversationColumn');
  const workbenchPanel = document.getElementById('workbenchColumn');
  const workbenchDock = document.getElementById('workbenchDock');
  const rightbarHandle = document.getElementById('rightbarHandle');
  const floatLayer = document.getElementById('floatLayer');
  const dropLayer = document.getElementById('dropLayer');
  const workbenchExpandBtn = document.getElementById('workbenchExpandBtn');
  const controlCenter = document.getElementById('controlCenter');
  const controlCenterBtn = document.getElementById('controlCenterBtn');
  const providerStatus = document.getElementById('providerStatus');
  const controlBack = document.getElementById('controlBack');
  const sectionButtons = Array.from(document.querySelectorAll('[data-control-section]'));
  const sectionPanes = Array.from(document.querySelectorAll('[data-control-pane]'));

  const state = {
    dock: Dock.createDockState(),
    rightbarPreference: null,
    conversationMaximized: false,
    viewportWidth: typeof window !== 'undefined' && Number.isFinite(window.innerWidth) ? window.innerWidth : 1100,
    controlOpen: false,
    controlSection: 'memory',
    sessionId: null,
  };

  const tabBodies = new Map();
  let menuEl = null;
  let menuDismiss = null;
  let animationTimer = null;
  let geometry = null;
  let suppressClickUntil = 0;
  let dropFeedbackKey = null;
  let resizeFrame = null;
  let lastMeasuredWidth = 0;

  function formatLabel(key, args) {
    const template = text(key);
    return template.replace(/\{(\w+)\}/g, (match, name) =>
      args && Object.prototype.hasOwnProperty.call(args, name) ? String(args[name]) : match,
    );
  }

  function tabLabel(tab) {
    if (!tab) return '';
    if (tab.kind === Dock.PREVIEW_KIND) return tab.title || text('ui.workbench.preview');
    if (tab.kind === Dock.TERMINAL_KIND) return tab.title || text('ui.terminal.title');
    return text(TAB_TITLES[tab.kind] || 'ui.workbench.guide', tab.kind);
  }

  function currentGeometry() {
    return Dock.computeWorkbenchGeometry(state.viewportWidth, state.rightbarPreference, state.dock, {
      conversationMaximized: state.conversationMaximized,
    });
  }

  function persistLayoutPreferences() {
    writeJson(LAYOUT_KEY, {
      rightbar: state.rightbarPreference,
      conversationMaximized: state.conversationMaximized,
    });
  }

  function persistDock() {
    if (!state.sessionId) return;
    writeJson(`${DOCK_PREFIX}${state.sessionId}`, state.dock);
  }

  function persistControl() {
    writeJson(CONTROL_KEY, { section: state.controlSection });
  }

  // 新键优先；旧版 v1 状态只迁移一次并写回 v2，避免旧双 pane 把 Files 藏在第二栏。
  function loadDockFor(sessionId) {
    if (!sessionId) return Dock.createDockState();
    const saved = readJson(`${DOCK_PREFIX}${sessionId}`, null);
    if (saved) return Dock.hydrateDockState(saved);
    const legacy = readJson(`${LEGACY_DOCK_PREFIX}${sessionId}`, null);
    if (legacy) {
      const migrated = Dock.hydrateDockState(legacy);
      writeJson(`${DOCK_PREFIX}${sessionId}`, migrated);
      return migrated;
    }
    return Dock.createDockState();
  }

  function loadLayoutPreferences() {
    const saved = readJson(LAYOUT_KEY, {});
    if (typeof saved.rightbar === 'number' && Number.isFinite(saved.rightbar) && saved.rightbar > 0) {
      state.rightbarPreference = Math.max(Dock.RIGHTBAR_MIN, Math.round(saved.rightbar));
    } else {
      state.rightbarPreference = null;
    }
    state.conversationMaximized = saved.conversationMaximized === true;
    const control = readJson(CONTROL_KEY, {});
    state.controlSection = SECTIONS.has(control.section) ? control.section : 'memory';
  }

  /* ---------- geometry ---------- */

  function splitBlockReason(geo, paneId) {
    if (state.dock.panes.length >= Dock.MAX_PANES) return 'budget';
    if (!Dock.canSplitPane(state.dock, paneId || state.dock.activePaneId)) return 'tabs';
    const active = geo || geometry || currentGeometry();
    const panelWidth = active.fullscreen ? active.viewportWidth : active.trackWidth || active.panelWidth;
    if (panelWidth > 0 && panelWidth < MIN_SPLIT_PANEL_WIDTH) return 'width';
    return null;
  }

  function splitBlockLabel(block) {
    if (block === 'budget') return text('ui.workbench.split_unavailable');
    if (block === 'tabs') return text('ui.workbench.split_requires_tabs');
    if (block === 'width') return text('ui.workbench.split_narrow');
    return text('ui.workbench.split');
  }

  function updateSplitControls(geo) {
    document.querySelectorAll('[data-workbench-split]').forEach((button) => {
      const paneEl = button.closest('.dock-pane');
      const paneId = paneEl ? paneEl.dataset.paneId : null;
      const block = splitBlockReason(geo, paneId);
      const label = splitBlockLabel(block);
      button.disabled = block !== null;
      button.title = label;
      button.setAttribute('aria-label', label);
      const wrapper = button.closest('[data-split-control]');
      if (wrapper) {
        wrapper.title = label;
        wrapper.setAttribute('aria-label', label);
        wrapper.tabIndex = block !== null ? 0 : -1;
      }
    });
  }

  function applyGeometry(geo) {
    geometry = geo;
    const dockOpen = state.dock.expanded && !state.conversationMaximized;
    const centerMin = geo.trackWidth > 0 ? `${Dock.CENTER_MIN}px` : '0px';
    const trackMax = geo.trackWidth > 0 ? `${geo.trackWidth}px` : '0px';
    frame.style.gridTemplateColumns = `minmax(${centerMin}, 1fr) minmax(0px, ${trackMax})`;
    frame.style.setProperty(
      '--wb-panel-width',
      geo.fullscreen ? 'calc(100vw + 1px)' : `${geo.panelWidth}px`,
    );
    frame.dataset.rightbarOpen = dockOpen ? 'true' : 'false';
    frame.dataset.rightbarCollapsed = dockOpen ? 'false' : 'true';
    frame.dataset.rightbarFullscreen = geo.fullscreen && dockOpen ? 'true' : 'false';
    workbenchPanel.dataset.open = dockOpen ? 'true' : 'false';
    workbenchPanel.dataset.fullscreen = geo.fullscreen && dockOpen ? 'true' : 'false';
    workbenchPanel.setAttribute('aria-hidden', dockOpen ? 'false' : 'true');

    if (rightbarHandle) {
      const visible = dockOpen && !geo.fullscreen && geo.trackWidth > 0;
      rightbarHandle.hidden = !visible;
      if (visible) {
        rightbarHandle.style.left = `${geo.viewportWidth - geo.trackWidth}px`;
        rightbarHandle.setAttribute('aria-valuemin', String(Dock.RIGHTBAR_MIN));
        rightbarHandle.setAttribute('aria-valuemax', String(Math.round(geo.viewportWidth * Dock.RIGHTBAR_MAX_RATIO)));
        rightbarHandle.setAttribute('aria-valuenow', String(Math.round(geo.trackWidth)));
      }
    }
    if (workbenchExpandBtn) {
      let visible = true;
      let disabled = false;
      let icon = 'panelOpen';
      let labelKey = 'ui.workbench.expand';
      let ariaKey = 'a11y.workbench_expand';
      let expanded = 'false';
      if (!state.dock.expanded) {
        disabled = !geo.canShow && !geo.autoFullscreen;
      } else if (state.conversationMaximized) {
        icon = 'restoreConversation';
        labelKey = 'ui.workbench.restore_workbench';
        ariaKey = 'a11y.workbench_restore';
        expanded = 'true';
      } else if (state.dock.mode === 'fullscreen' || geo.autoFullscreen) {
        visible = false;
      } else {
        icon = 'maximizeConversation';
        labelKey = 'ui.workbench.maximize_conversation';
        ariaKey = 'a11y.workbench_maximize_conversation';
        expanded = 'true';
      }
      workbenchExpandBtn.hidden = !visible;
      workbenchExpandBtn.disabled = disabled;
      setIcon(workbenchExpandBtn, icon);
      workbenchExpandBtn.title = text(labelKey);
      workbenchExpandBtn.setAttribute('aria-label', text(ariaKey));
      workbenchExpandBtn.setAttribute('aria-expanded', expanded);
    }
    updateSplitControls(geo);
  }

  /* ---------- tab body lifecycle ---------- */

  function normalizeBody(tab, created) {
    if (created && created.element instanceof HTMLElement) {
      return { element: created.element, onShow: created.onShow, onClose: created.onClose };
    }
    if (created instanceof HTMLElement) {
      return { element: created };
    }
    return { element: create('div', 'wb-empty', text('error.generic')) };
  }

  function ensureTabBody(tab) {
    let entry = tabBodies.get(tab.id);
    if (!entry) {
      let created;
      try {
        created = typeof createTabContent === 'function' ? createTabContent(tab) : null;
      } catch (_) {
        created = create('div', 'wb-empty', text('error.generic'));
      }
      entry = normalizeBody(tab, created);
      entry.element.classList.add('dock-tab-body');
      entry.element.dataset.tabKind = tab.kind;
      entry.element.dataset.tabId = tab.id;
      tabBodies.set(tab.id, entry);
    }
    return entry;
  }

  function pruneTabBodies() {
    const alive = new Set(Object.keys(state.dock.tabs));
    for (const [tabId, entry] of tabBodies) {
      if (alive.has(tabId)) continue;
      try {
        if (typeof entry.onClose === 'function') entry.onClose();
      } catch (_) {
        /* Content cleanup must not block the layout update. */
      }
      entry.element.remove();
      tabBodies.delete(tabId);
    }
  }

  function disposeAllTabBodies() {
    for (const entry of tabBodies.values()) {
      try {
        if (typeof entry.onClose === 'function') entry.onClose();
      } catch (_) {
        /* ignore */
      }
      entry.element.remove();
    }
    tabBodies.clear();
  }

  function attachTabBody(container, tab) {
    const entry = ensureTabBody(tab);
    container.append(entry.element);
    try {
      if (typeof entry.onShow === 'function') entry.onShow(entry.element, tab);
    } catch (_) {
      /* Content load errors render inside their own body. */
    }
  }

  /* ---------- dock rendering ---------- */

  function makeTabChip(pane, tab, selected) {
    const closable = Dock.canCloseTab(state.dock, tab.id);
    const quiet = !closable && pane.tabs.length === 1;
    const chip = create('div', 'dock-tab');
    chip.setAttribute('role', 'tab');
    chip.setAttribute('aria-selected', selected ? 'true' : 'false');
    chip.tabIndex = selected ? 0 : -1;
    chip.dataset.workbenchTab = tab.id;
    chip.dataset.paneId = pane.id;
    chip.title = tabLabel(tab);
    if (selected) chip.classList.add('is-active');
    if (quiet) chip.classList.add('is-quiet');

    const title = create('span', 'dock-tab-title');
    const icon = create('span', `dock-tab-icon kind-${tab.kind}`);
    setIcon(icon, TAB_ICONS[tab.kind] || 'file');
    title.append(icon, create('span', 'dock-tab-label', tabLabel(tab)));
    chip.append(title);

    if (closable) {
      const close = create('button', 'dock-tab-close');
      close.type = 'button';
      const closeLabel = formatLabel('a11y.workbench_close_tab', { name: tabLabel(tab) });
      close.setAttribute('aria-label', closeLabel);
      close.title = text('ui.workbench.close_tab');
      setIcon(close, 'close');
      close.addEventListener('pointerdown', (event) => event.stopPropagation());
      close.addEventListener('click', (event) => {
        event.stopPropagation();
        closeTabAction(tab.id);
      });
      chip.append(close);
    }

    chip.addEventListener('pointerdown', (event) => startTabDrag(event, tab.id, pane.id, chip));
    chip.addEventListener('click', (event) => {
      event.stopPropagation();
      if (performance.now() < suppressClickUntil) return;
      activateTab(pane.id, tab.id);
    });
    chip.addEventListener('auxclick', (event) => {
      if (event.button !== 1) return;
      event.preventDefault();
      event.stopPropagation();
      if (closable && event.buttons === 0) closeTabAction(tab.id);
    });
    chip.addEventListener('contextmenu', (event) => {
      event.preventDefault();
      event.stopPropagation();
      openTabMenu(event.clientX, event.clientY, pane.id, tab.id);
    });
    chip.addEventListener('keydown', (event) => handleTabKeydown(event, pane.id, tab.id));
    return chip;
  }

  function renderPane(pane, index, panesCount) {
    const paneEl = create('section', 'dock-pane');
    paneEl.dataset.paneId = pane.id;
    if (pane.id === state.dock.activePaneId) paneEl.classList.add('is-active-pane');
    paneEl.style.flex = panesCount === 2
      ? index === 0
        ? `0 0 calc(${state.dock.splitRatio * 100}% - 0px)`
        : '1 1 0'
      : '1 1 0';

    const strip = create('div', 'tab-strip');
    strip.setAttribute('role', 'tablist');
    strip.setAttribute('aria-label', text('a11y.workbench_tabs'));
    strip.dataset.dockkitStrip = pane.id;
    strip.dataset.tauriDragRegion = 'deep';
    const stripTabs = create('div', 'strip-tabs');
    stripTabs.setAttribute('role', 'presentation');
    const activeIndex = pane.tabs.indexOf(pane.activeTabId);
    pane.tabs.forEach((tabId, tabIndex) => {
      const tab = state.dock.tabs[tabId];
      if (!tab) return;
      if (tabIndex > 0) {
        const slot = create('div', 'tab-slot');
        if (tabIndex === activeIndex) slot.classList.add('slot-before-active');
        if (tabIndex - 1 === activeIndex) slot.classList.add('slot-after-active');
        stripTabs.append(slot);
      }
      stripTabs.append(makeTabChip(pane, tab, tabId === pane.activeTabId));
    });
    strip.append(stripTabs);

    if (!pane.tabs.some((id) => state.dock.tabs[id] && state.dock.tabs[id].kind === Dock.GUIDE_KIND)) {
      const add = create('button', 'strip-icon-btn strip-add');
      add.type = 'button';
      add.dataset.workbenchAdd = pane.id;
      add.title = text('ui.workbench.add_tab');
      add.setAttribute('aria-label', text('a11y.workbench_add_tab'));
      setIcon(add, 'plus');
      add.addEventListener('click', (event) => {
        event.stopPropagation();
        openGuideAction(pane.id);
      });
      strip.append(add);
    }

    strip.append(create('div', 'strip-fill'));

    const block = splitBlockReason(geometry, pane.id);
    const splitWrap = create('span', 'strip-control');
    splitWrap.dataset.splitControl = 'true';
    splitWrap.title = splitBlockLabel(block);
    splitWrap.setAttribute('aria-label', splitWrap.title);
    if (block !== null) splitWrap.tabIndex = 0;
    const splitBtn = create('button', 'strip-icon-btn');
    splitBtn.type = 'button';
    splitBtn.dataset.workbenchSplit = 'true';
    splitBtn.disabled = block !== null;
    splitBtn.title = splitWrap.title;
    splitBtn.setAttribute('aria-label', splitWrap.title);
    setIcon(splitBtn, 'split');
    splitBtn.addEventListener('click', (event) => {
      event.stopPropagation();
      splitPaneAction(pane.id);
    });
    splitWrap.append(splitBtn);
    strip.append(splitWrap);

    if (index === panesCount - 1) {
      const chrome = create('div', 'strip-chrome');
      const fullscreenBtn = create('button', 'strip-icon-btn');
      fullscreenBtn.type = 'button';
      fullscreenBtn.dataset.workbenchFullscreen = 'true';
      const fullLabel = geometry && geometry.fullscreen
        ? text('ui.workbench.exit_fullscreen')
        : text('ui.workbench.fullscreen');
      fullscreenBtn.title = fullLabel;
      fullscreenBtn.setAttribute('aria-label', text('a11y.workbench_fullscreen'));
      setIcon(fullscreenBtn, geometry && geometry.fullscreen ? 'exitFullscreen' : 'fullscreen');
      fullscreenBtn.addEventListener('click', (event) => {
        event.stopPropagation();
        toggleFullscreenAction();
      });
      const collapseBtn = create('button', 'strip-icon-btn');
      collapseBtn.type = 'button';
      collapseBtn.dataset.workbenchCollapse = 'true';
      collapseBtn.title = text('ui.workbench.collapse');
      collapseBtn.setAttribute('aria-label', text('a11y.workbench_collapse'));
      setIcon(collapseBtn, 'panelClose');
      collapseBtn.addEventListener('click', (event) => {
        event.stopPropagation();
        collapseAction();
      });
      chrome.append(fullscreenBtn, collapseBtn);
      strip.append(chrome);
    }
    paneEl.append(strip);

    const bodyEl = create('div', 'dock-pane-body');
    bodyEl.dataset.paneId = pane.id;
    const activeTab = pane.activeTabId ? state.dock.tabs[pane.activeTabId] : null;
    if (activeTab) attachTabBody(bodyEl, activeTab);
    paneEl.append(bodyEl);

    paneEl.addEventListener('pointerdown', () => {
      if (state.dock.activePaneId === pane.id) return;
      state.dock = Dock.focusPane(state.dock, pane.id);
      persistDock();
      workbenchDock.querySelectorAll('.dock-pane').forEach((node) => {
        node.classList.toggle('is-active-pane', node.dataset.paneId === pane.id);
      });
    });
    return paneEl;
  }

  function renderDock() {
    if (!workbenchDock) return;
    const surface = create('div', 'dock-surface');
    const panesEl = create('div', 'dock-panes');
    const panes = state.dock.panes;
    panes.forEach((pane, index) => {
      panesEl.append(renderPane(pane, index, panes.length));
      if (panes.length === 2 && index === 0) {
        const divider = create('div', 'dock-divider');
        divider.setAttribute('role', 'separator');
        divider.setAttribute('aria-orientation', 'vertical');
        divider.addEventListener('pointerdown', startSplitResize);
        panesEl.append(divider);
      }
    });
    surface.append(panesEl);
    workbenchDock.replaceChildren(surface);
  }

  function visibleFloatRect(rect) {
    const vw = Math.max(0, state.viewportWidth || window.innerWidth);
    const vh = Math.max(0, window.innerHeight || 720);
    const width = Math.min(Math.max(FLOAT_MIN_WIDTH, Math.round(rect.width)), vw || rect.width);
    const height = Math.min(Math.max(FLOAT_MIN_HEIGHT, Math.round(rect.height)), vh || rect.height);
    const x = clamp(Math.round(rect.x), 0, Math.max(0, vw - width));
    const y = clamp(Math.round(rect.y), 0, Math.max(0, vh - height));
    return { x, y, width, height };
  }

  function renderFloats() {
    if (!floatLayer) return;
    floatLayer.replaceChildren();
    state.dock.floats.forEach((float, index) => {
      const tab = state.dock.tabs[float.tabId];
      if (!tab) return;
      const rect = visibleFloatRect(float.rect);
      const panel = create('section', 'dock-float');
      panel.dataset.floatPane = float.paneId;
      panel.dataset.floatTab = float.tabId;
      panel.style.left = `${rect.x}px`;
      panel.style.top = `${rect.y}px`;
      panel.style.width = `${rect.width}px`;
      panel.style.height = `${rect.height}px`;
      panel.style.zIndex = String(60 + index);

      const header = create('header', 'dock-float-head');
      const title = create('span', 'dock-float-title');
      const icon = create('span', `dock-tab-icon kind-${tab.kind}`);
      setIcon(icon, TAB_ICONS[tab.kind] || 'file');
      title.append(icon, create('span', 'dock-tab-label', tabLabel(tab)));
      const actions = create('div', 'dock-float-actions');
      const dockBtn = create('button', 'strip-icon-btn');
      dockBtn.type = 'button';
      dockBtn.dataset.floatDock = 'true';
      dockBtn.title = text('ui.workbench.dock_float');
      dockBtn.setAttribute('aria-label', text('ui.workbench.dock_float'));
      setIcon(dockBtn, 'dock');
      dockBtn.addEventListener('click', (event) => {
        event.stopPropagation();
        state.dock = Dock.unfloatPane(state.dock, float.paneId, state.dock.activePaneId);
        persistDock();
        render();
      });
      const closeBtn = create('button', 'strip-icon-btn');
      closeBtn.type = 'button';
      closeBtn.dataset.floatClose = 'true';
      const closeLabel = formatLabel('a11y.workbench_close_tab', { name: tabLabel(tab) });
      closeBtn.title = closeLabel;
      closeBtn.setAttribute('aria-label', closeLabel);
      setIcon(closeBtn, 'close');
      closeBtn.addEventListener('click', (event) => {
        event.stopPropagation();
        closeTabAction(tab.id);
      });
      actions.append(dockBtn, closeBtn);
      header.append(title, actions);
      header.addEventListener('pointerdown', (event) => startFloatMove(event, float, panel));

      const body = create('div', 'dock-float-body');
      attachTabBody(body, tab);
      const resize = create('div', 'dock-float-resize');
      resize.dataset.floatResize = float.paneId;
      resize.addEventListener('pointerdown', (event) => startFloatResize(event, float, panel));

      panel.append(header, body, resize);
      floatLayer.append(panel);
    });
  }

  /* ---------- rendering and animation ---------- */

  function pruneLayoutAfterEmpty() {
    if (state.dock.expanded) {
      const geo = currentGeometry();
      if (!geo.fullscreen && !geo.canShow) {
        state.dock = Dock.collapseWorkbench(state.dock);
        persistDock();
      }
    }
  }

  function render(options = {}) {
    if (options.animate === true && frame) {
      frame.dataset.animating = 'true';
      clearTimeout(animationTimer);
      animationTimer = setTimeout(() => {
        if (frame) delete frame.dataset.animating;
      }, 340);
    }
    pruneLayoutAfterEmpty();
    const geo = currentGeometry();
    applyGeometry(geo);
    renderDock();
    renderFloats();
    pruneTabBodies();
    ensureActiveChipsVisible();
    if (options.focusTabId) {
      const chip = workbenchDock
        ? workbenchDock.querySelector(`[data-workbench-tab="${options.focusTabId}"]`)
        : null;
      if (chip) chip.focus({ preventScroll: true });
    }
  }

  function ensureActiveChipsVisible() {
    if (!workbenchDock) return;
    workbenchDock.querySelectorAll('.dock-pane').forEach((paneEl) => {
      const stripTabs = paneEl.querySelector('.strip-tabs');
      const activeChip = paneEl.querySelector('.dock-tab.is-active');
      if (!stripTabs || !activeChip) return;
      const box = stripTabs.getBoundingClientRect();
      const chip = activeChip.getBoundingClientRect();
      if (box.width <= 0 || chip.width <= 0) return;
      const pad = 16;
      let next = stripTabs.scrollLeft;
      if (chip.right > box.right - pad) {
        next += chip.right - box.right + pad;
      } else if (chip.left < box.left + 4) {
        next -= box.left + 4 - chip.left;
      }
      if (next === stripTabs.scrollLeft) return;
      const behavior = stripTabs.style.scrollBehavior;
      stripTabs.style.scrollBehavior = 'auto';
      stripTabs.scrollLeft = next;
      stripTabs.style.scrollBehavior = behavior;
    });
  }

  /* ---------- actions ---------- */

  function revealWorkbenchForOpen() {
    const wasVisible = state.dock.expanded && !state.conversationMaximized;
    if (state.conversationMaximized) {
      state.conversationMaximized = false;
      persistLayoutPreferences();
    }
    return wasVisible;
  }

  function expandAction() {
    if (state.dock.expanded) return;
    state.conversationMaximized = false;
    state.dock = Dock.expandWorkbench(state.dock);
    persistDock();
    persistLayoutPreferences();
    render({ animate: true });
  }

  function collapseAction() {
    if (!state.dock.expanded) return;
    state.conversationMaximized = false;
    state.dock = Dock.collapseWorkbench(state.dock);
    persistDock();
    persistLayoutPreferences();
    render({ animate: true });
    if (workbenchExpandBtn && !workbenchExpandBtn.hidden) {
      workbenchExpandBtn.focus({ preventScroll: true });
    }
  }

  function maximizeConversationAction() {
    if (!state.dock.expanded || state.conversationMaximized) return;
    const geo = currentGeometry();
    if (geo.fullscreen || geo.autoFullscreen) return;
    state.conversationMaximized = true;
    persistLayoutPreferences();
    render({ animate: true });
  }

  function restoreConversationAction() {
    if (!state.conversationMaximized) return;
    state.conversationMaximized = false;
    persistLayoutPreferences();
    render({ animate: true });
  }

  function revealConversationAction() {
    if (state.controlOpen) closeControl();
    if (state.conversationMaximized) restoreConversationAction();
    if (!state.dock.expanded) return;
    const geo = geometry || currentGeometry();
    if (state.dock.mode === 'fullscreen' && !geo.autoFullscreen) {
      toggleFullscreenAction();
      return;
    }
    if (geo.fullscreen) collapseAction();
  }

  function toggleMaximizeConversationAction() {
    if (!state.dock.expanded) return;
    if (state.conversationMaximized) restoreConversationAction();
    else maximizeConversationAction();
  }

  function headerCornerAction() {
    if (!state.dock.expanded) {
      expandAction();
      return;
    }
    if (state.conversationMaximized) {
      restoreConversationAction();
      return;
    }
    const geo = currentGeometry();
    if (geo.fullscreen || geo.autoFullscreen) return;
    maximizeConversationAction();
  }

  function toggleWorkbenchAction() {
    if (!state.dock.expanded) expandAction();
    else if (state.conversationMaximized) restoreConversationAction();
    else collapseAction();
  }

  function toggleFullscreenAction() {
    if (!state.dock.expanded || state.conversationMaximized) return;
    state.dock = Dock.toggleFullscreen(state.dock);
    persistDock();
    render();
  }

  function openPageAction(kind) {
    const wasVisible = revealWorkbenchForOpen();
    state.dock = Dock.openPage(state.dock, kind);
    persistDock();
    render({ animate: !wasVisible });
  }

  function openGuideAction(paneId) {
    const wasVisible = revealWorkbenchForOpen();
    state.dock = Dock.openGuideTab(state.dock, paneId);
    persistDock();
    render({ animate: !wasVisible });
  }

  function replaceTabWithPageAction(tabId, kind) {
    state.dock = Dock.openPage(state.dock, kind, { replaceTabId: tabId });
    persistDock();
    render();
  }

  function closeAllPreviewTabsAction() {
    const ids = Object.values(state.dock.tabs)
      .filter((tab) => tab.kind === Dock.PREVIEW_KIND)
      .map((tab) => tab.id);
    if (!ids.length) return;
    for (const id of ids) state.dock = Dock.closeTab(state.dock, id);
    persistDock();
    render();
  }

  function openFileAction(path, fromTabId) {
    const wasVisible = revealWorkbenchForOpen();
    let paneId;
    if (fromTabId) {
      const pane = state.dock.panes.find((entry) => entry.tabs.includes(fromTabId));
      if (pane) paneId = pane.id;
    }
    state.dock = Dock.openPreview(state.dock, path, paneId ? { paneId } : {});
    persistDock();
    render({ animate: !wasVisible });
  }

  function openTerminalAction(terminalId, title, replaceTabId) {
    const wasVisible = revealWorkbenchForOpen();
    state.dock = Dock.openTerminal(state.dock, terminalId, {
      title,
      replaceTabId,
    });
    persistDock();
    render({ animate: !wasVisible });
  }

  function activateTab(paneId, tabId) {
    const pane = state.dock.panes.find((entry) => entry.id === paneId);
    if (!pane) return;
    if (pane.activeTabId === tabId && state.dock.activePaneId === paneId) return;
    state.dock = Dock.focusTab(state.dock, tabId);
    persistDock();
    render();
  }

  function closeTabAction(tabId) {
    if (!Dock.canCloseTab(state.dock, tabId)) return;
    state.dock = Dock.closeTab(state.dock, tabId);
    persistDock();
    render();
  }

  function splitPaneAction(paneId) {
    const target = paneId || state.dock.activePaneId;
    if (splitBlockReason(geometry, target) !== null) return;
    const before = state.dock.panes.length;
    state.dock = Dock.splitPane(state.dock, target);
    if (state.dock.panes.length === before) return;
    persistDock();
    render();
  }

  function moveTabToOtherPane(tabId, fromPaneId) {
    const other = state.dock.panes.find((pane) => pane.id !== fromPaneId);
    if (!other) return;
    state.dock = Dock.moveTab(state.dock, tabId, other.id);
    persistDock();
    render({ focusTabId: tabId });
  }

  function handleTabKeydown(event, paneId, tabId) {
    if (event.isComposing) return;
    if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    const chip = event.currentTarget;
    const strip = chip.closest('.strip-tabs');
    if (!strip) return;
    const chips = Array.from(strip.querySelectorAll('.dock-tab'));
    const index = chips.indexOf(chip);
    if (index < 0) return;
    if (event.key === 'ArrowLeft' || event.key === 'ArrowRight' || event.key === 'Home' || event.key === 'End') {
      let next = index;
      if (event.key === 'ArrowLeft') next = (index - 1 + chips.length) % chips.length;
      else if (event.key === 'ArrowRight') next = (index + 1) % chips.length;
      else if (event.key === 'Home') next = 0;
      else next = chips.length - 1;
      event.preventDefault();
      chips[next].focus({ preventScroll: true });
      if (typeof chips[next].scrollIntoView === 'function') {
        chips[next].scrollIntoView({ block: 'nearest', inline: 'nearest' });
      }
      return;
    }
    if (event.key === 'Enter' || event.key === ' ') {
      event.preventDefault();
      activateTab(paneId, tabId);
      render({ focusTabId: tabId });
    }
  }

  /* ---------- drag and drop ---------- */

  function clearDropFeedback() {
    dropFeedbackKey = null;
    if (dropLayer) {
      dropLayer.replaceChildren();
      dropLayer.hidden = true;
    }
    if (workbenchDock) {
      workbenchDock.querySelectorAll('.dock-tab.drop-before, .dock-tab.drop-after').forEach((node) => {
        node.classList.remove('drop-before', 'drop-after');
      });
    }
  }

  function showDropHints(paneEl, mode, activeZone) {
    if (!dropLayer) return;
    const bodyEl = paneEl.querySelector('.dock-pane-body') || paneEl;
    const rect = bodyEl.getBoundingClientRect();
    dropLayer.replaceChildren();
    dropLayer.hidden = false;
    const scrim = create('div', 'dock-scrim');
    scrim.style.left = `${rect.left}px`;
    scrim.style.top = `${rect.top}px`;
    scrim.style.width = `${rect.width}px`;
    scrim.style.height = `${rect.height}px`;
    dropLayer.append(scrim);
    const addHint = (zone, left, top, width, active) => {
      const hint = create('div', 'dock-hint');
      hint.dataset.dockZone = zone;
      if (active) hint.dataset.active = 'true';
      hint.style.left = `${left}px`;
      hint.style.top = `${top}px`;
      hint.style.width = `${width}px`;
      hint.style.height = `${rect.height}px`;
      const card = create('div', 'dock-hint-card');
      const glyph = create('span', 'dock-hint-glyph');
      setIcon(glyph, 'workbench');
      const label = create(
        'span',
        'dock-hint-label',
        zone === 'left'
          ? text('ui.workbench.drop_left')
          : zone === 'right'
            ? text('ui.workbench.drop_right')
            : text('ui.workbench.drop_center'),
      );
      card.append(glyph, label);
      hint.append(card);
      dropLayer.append(hint);
    };
    if (mode === 'center') {
      addHint('center', rect.left, rect.top, rect.width, true);
    } else {
      addHint('left', rect.left, rect.top, rect.width / 2, activeZone === 'left');
      addHint('right', rect.left + rect.width / 2, rect.top, rect.width / 2, activeZone === 'right');
    }
  }

  // 标签拖拽统一在 pointerup 结算为一次状态变更；拖拽中只更新 ghost 与放置提示。
  function startTabDrag(event, tabId, paneId, chip) {
    if (event.button !== 0) return;
    if (event.target && event.target.closest && event.target.closest('.dock-tab-close')) return;
    const pointerId = event.pointerId;
    const startX = event.clientX;
    const startY = event.clientY;
    let moved = false;
    let ghost = null;
    let drop = null;

    try {
      chip.setPointerCapture(pointerId);
    } catch (_) {
      /* Pointer capture can be unavailable in synthetic tests. */
    }

    const updateGhost = (clientX, clientY) => {
      if (!ghost) {
        ghost = create('div', 'dock-drag-ghost');
        const tab = state.dock.tabs[tabId];
        if (tab) {
          const icon = create('span', `dock-tab-icon kind-${tab.kind}`);
          setIcon(icon, TAB_ICONS[tab.kind] || 'file');
          ghost.append(icon, create('span', 'dock-tab-label', tabLabel(tab)));
        }
        document.body.append(ghost);
      }
      ghost.style.transform = `translate(${clientX + 10}px, ${clientY + 10}px)`;
    };

    const computeDrop = (clientX, clientY) => {
      const under = document.elementFromPoint(clientX, clientY);
      const sourcePane = state.dock.panes.find((pane) => pane.tabs.includes(tabId));
      const canSplit = state.dock.panes.length < Dock.MAX_PANES &&
        !!sourcePane &&
        sourcePane.tabs.length >= 2;
      const panelRect = workbenchPanel.getBoundingClientRect();
      const insidePanel =
        clientX >= panelRect.left &&
        clientX <= panelRect.right &&
        clientY >= panelRect.top &&
        clientY <= panelRect.bottom;
      if (insidePanel && under) {
        const targetChip = under.closest('.dock-tab');
        if (targetChip && workbenchPanel.contains(targetChip)) {
          const targetPaneId = targetChip.dataset.paneId;
          const strip = targetChip.closest('.strip-tabs');
          const chips = strip ? Array.from(strip.querySelectorAll('.dock-tab')) : [targetChip];
          let index = chips.length;
          for (let i = 0; i < chips.length; i += 1) {
            const rect = chips[i].getBoundingClientRect();
            if (clientX < rect.left + rect.width / 2) {
              index = i;
              break;
            }
          }
          return { kind: 'strip', paneId: targetPaneId, index, chips };
        }
        const paneEl = under.closest('.dock-pane');
        if (paneEl && workbenchPanel.contains(paneEl)) {
          const targetPaneId = paneEl.dataset.paneId;
          if (state.dock.panes.length >= Dock.MAX_PANES) {
            return { kind: 'zone', paneId: targetPaneId, zone: 'center' };
          }
          if (!canSplit) return null;
          const rect = paneEl.getBoundingClientRect();
          const zone = clientX < rect.left + rect.width / 2 ? 'left' : 'right';
          return { kind: 'zone', paneId: targetPaneId, zone };
        }
        return null;
      }
      if (under && under.closest && under.closest('.dock-float')) return null;
      if (insidePanel) return null;
      return { kind: 'float' };
    };

    const applyDropFeedback = (nextDrop) => {
      const key = nextDrop
        ? nextDrop.kind === 'strip'
          ? `strip:${nextDrop.paneId}:${nextDrop.index}`
          : nextDrop.kind === 'zone'
            ? `zone:${nextDrop.paneId}:${nextDrop.zone}`
            : 'float'
        : 'none';
      if (key === dropFeedbackKey) return;
      dropFeedbackKey = key;
      if (!nextDrop) {
        clearDropFeedback();
        return;
      }
      if (nextDrop.kind === 'strip') {
        if (dropLayer) {
          dropLayer.replaceChildren();
          dropLayer.hidden = true;
        }
        if (workbenchDock) {
          workbenchDock.querySelectorAll('.dock-tab.drop-before, .dock-tab.drop-after').forEach((node) => {
            node.classList.remove('drop-before', 'drop-after');
          });
        }
        if (nextDrop.chips && nextDrop.chips.length) {
          if (nextDrop.index < nextDrop.chips.length) {
            nextDrop.chips[nextDrop.index].classList.add('drop-before');
          } else {
            nextDrop.chips[nextDrop.chips.length - 1].classList.add('drop-after');
          }
        }
        return;
      }
      if (nextDrop.kind === 'zone') {
        const paneEl = workbenchDock
          ? workbenchDock.querySelector(`.dock-pane[data-pane-id="${nextDrop.paneId}"]`)
          : null;
        if (paneEl) {
          const sourcePane = state.dock.panes.find((pane) => pane.tabs.includes(tabId));
          const canSplit = state.dock.panes.length < Dock.MAX_PANES &&
            !!sourcePane &&
            sourcePane.tabs.length >= 2;
          showDropHints(paneEl, canSplit ? 'split' : 'center', nextDrop.zone);
        }
        return;
      }
      clearDropFeedback();
      dropFeedbackKey = key;
    };

    const onMove = (moveEvent) => {
      if (moveEvent.pointerId !== pointerId) return;
      const dx = moveEvent.clientX - startX;
      const dy = moveEvent.clientY - startY;
      if (!moved && Math.hypot(dx, dy) < 4) return;
      if (!moved) {
        moved = true;
        chip.classList.add('is-dragging');
        frame.dataset.tabDragging = 'true';
      }
      updateGhost(moveEvent.clientX, moveEvent.clientY);
      drop = computeDrop(moveEvent.clientX, moveEvent.clientY);
      applyDropFeedback(drop);
    };

    const finish = (endEvent, cancelled) => {
      chip.removeEventListener('pointermove', onMove);
      chip.removeEventListener('pointerup', onUp);
      chip.removeEventListener('pointercancel', onCancel);
      try {
        if (chip.hasPointerCapture(pointerId)) chip.releasePointerCapture(pointerId);
      } catch (_) {
        /* ignore */
      }
      chip.classList.remove('is-dragging');
      if (frame) delete frame.dataset.tabDragging;
      if (ghost) {
        ghost.remove();
        ghost = null;
      }
      clearDropFeedback();
      dropFeedbackKey = null;
      if (!moved || cancelled) {
        if (moved) suppressClickUntil = performance.now() + 300;
        return;
      }
      suppressClickUntil = performance.now() + 300;
      const clientX = endEvent ? endEvent.clientX : startX;
      const clientY = endEvent ? endEvent.clientY : startY;
      const finalDrop = drop;
      if (!finalDrop) return;
      if (finalDrop.kind === 'strip') {
        const sourcePane = state.dock.panes.find((pane) => pane.tabs.includes(tabId));
        const sourceIndex = sourcePane ? sourcePane.tabs.indexOf(tabId) : -1;
        let index = finalDrop.index;
        if (sourcePane && sourcePane.id === finalDrop.paneId && index > sourceIndex) index -= 1;
        if (sourcePane && sourcePane.id === finalDrop.paneId && index === sourceIndex) {
          render({ focusTabId: tabId });
          return;
        }
        state.dock = Dock.moveTab(state.dock, tabId, finalDrop.paneId, index);
        persistDock();
        render({ focusTabId: tabId });
        return;
      }
      if (finalDrop.kind === 'zone') {
        state.dock = Dock.dropTab(state.dock, tabId, finalDrop.paneId, finalDrop.zone);
        persistDock();
        render({ focusTabId: tabId });
        return;
      }
      if (finalDrop.kind === 'float') {
        const vw = Math.max(0, state.viewportWidth || window.innerWidth);
        const vh = window.innerHeight || 720;
        const width = Math.min(FLOAT_DEFAULT_WIDTH, Math.max(FLOAT_MIN_WIDTH, vw));
        const height = Math.min(FLOAT_DEFAULT_HEIGHT, Math.max(FLOAT_MIN_HEIGHT, vh));
        const rect = {
          x: clamp(clientX - width / 2, 0, Math.max(0, vw - width)),
          y: clamp(clientY - 24, 0, Math.max(0, vh - height)),
          width,
          height,
        };
        state.dock = Dock.floatTab(state.dock, tabId, rect);
        persistDock();
        render();
      }
    };
    const onUp = (upEvent) => {
      if (upEvent.pointerId !== pointerId) return;
      finish(upEvent, false);
    };
    const onCancel = (cancelEvent) => {
      if (cancelEvent.pointerId !== pointerId) return;
      finish(cancelEvent, true);
    };
    chip.addEventListener('pointermove', onMove);
    chip.addEventListener('pointerup', onUp);
    chip.addEventListener('pointercancel', onCancel);
  }

  function startSplitResize(event) {
    if (event.button !== 0 || state.dock.panes.length !== 2) return;
    event.preventDefault();
    const divider = event.currentTarget;
    const panesEl = divider.parentElement;
    if (!panesEl) return;
    const rect = panesEl.getBoundingClientRect();
    if (rect.width <= 0) return;
    if (frame) frame.dataset.dragging = 'true';
    let moved = false;
    let ratio = state.dock.splitRatio;
    try {
      divider.setPointerCapture(event.pointerId);
    } catch (_) {
      /* ignore */
    }
    const firstPane = panesEl.querySelector('.dock-pane');
    const onMove = (moveEvent) => {
      const next = (moveEvent.clientX - rect.left) / rect.width;
      ratio = clamp(next, Dock.SPLIT_MIN_RATIO, Dock.SPLIT_MAX_RATIO);
      moved = true;
      if (firstPane) firstPane.style.flex = `0 0 calc(${ratio * 100}% - 0px)`;
    };
    const finish = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', finish);
      window.removeEventListener('pointercancel', finish);
      if (frame) delete frame.dataset.dragging;
      if (moved) {
        state.dock = Dock.setSplitRatio(state.dock, ratio);
        persistDock();
        render();
      }
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', finish);
    window.addEventListener('pointercancel', finish);
  }

  // 拖拽期间直接改几何变量并禁用过渡，松开后才持久化宽度。
  function startRightbarResize(event) {
    if (event.button !== 0) return;
    const geo = geometry || currentGeometry();
    if (!state.dock.expanded || geo.fullscreen || geo.trackWidth <= 0) return;
    event.preventDefault();
    const startX = event.clientX;
    const startWidth = geo.trackWidth;
    const maxWidth = Math.max(
      Dock.RIGHTBAR_MIN,
      Math.min(state.viewportWidth * Dock.RIGHTBAR_MAX_RATIO, state.viewportWidth - Dock.CENTER_MIN),
    );
    let moved = false;
    if (frame) frame.dataset.dragging = 'true';
    if (rightbarHandle) rightbarHandle.dataset.dragging = 'true';
    const onMove = (moveEvent) => {
      const dx = moveEvent.clientX - startX;
      if (dx === 0 && !moved) return;
      moved = true;
      const width = Math.round(clamp(startWidth - dx, Dock.RIGHTBAR_MIN, maxWidth));
      state.rightbarPreference = width;
      applyGeometry(currentGeometry());
    };
    const finish = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', finish);
      window.removeEventListener('pointercancel', finish);
      if (frame) delete frame.dataset.dragging;
      if (rightbarHandle) delete rightbarHandle.dataset.dragging;
      if (moved) {
        persistLayoutPreferences();
        render();
      }
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', finish);
    window.addEventListener('pointercancel', finish);
  }

  function startFloatMove(event, float, panel) {
    if (event.button !== 0) return;
    if (event.target && event.target.closest && event.target.closest('button')) return;
    event.preventDefault();
    const startX = event.clientX;
    const startY = event.clientY;
    const rect = visibleFloatRect(float.rect);
    const vw = Math.max(0, state.viewportWidth || window.innerWidth);
    const vh = window.innerHeight || 720;
    let moved = false;
    let nextX = rect.x;
    let nextY = rect.y;
    const header = event.currentTarget;
    try {
      header.setPointerCapture(event.pointerId);
    } catch (_) {
      /* ignore */
    }
    const onMove = (moveEvent) => {
      const dx = moveEvent.clientX - startX;
      const dy = moveEvent.clientY - startY;
      if (!moved && Math.hypot(dx, dy) < 2) return;
      moved = true;
      nextX = clamp(rect.x + dx, 0, Math.max(0, vw - rect.width));
      nextY = clamp(rect.y + dy, 0, Math.max(0, vh - rect.height));
      panel.style.left = `${nextX}px`;
      panel.style.top = `${nextY}px`;
    };
    const finish = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', finish);
      window.removeEventListener('pointercancel', finish);
      if (moved) {
        state.dock = Dock.moveFloat(state.dock, float.paneId, nextX, nextY);
        persistDock();
        render();
      }
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', finish);
    window.addEventListener('pointercancel', finish);
  }

  function startFloatResize(event, float, panel) {
    if (event.button !== 0) return;
    event.preventDefault();
    event.stopPropagation();
    const startX = event.clientX;
    const startY = event.clientY;
    const rect = visibleFloatRect(float.rect);
    const vw = Math.max(0, state.viewportWidth || window.innerWidth);
    const vh = window.innerHeight || 720;
    let moved = false;
    let next = { ...rect };
    const handle = event.currentTarget;
    try {
      handle.setPointerCapture(event.pointerId);
    } catch (_) {
      /* ignore */
    }
    const onMove = (moveEvent) => {
      const dx = moveEvent.clientX - startX;
      const dy = moveEvent.clientY - startY;
      moved = true;
      next = {
        x: rect.x,
        y: rect.y,
        width: clamp(rect.width + dx, FLOAT_MIN_WIDTH, Math.max(FLOAT_MIN_WIDTH, vw - rect.x)),
        height: clamp(rect.height + dy, FLOAT_MIN_HEIGHT, Math.max(FLOAT_MIN_HEIGHT, vh - rect.y)),
      };
      panel.style.width = `${next.width}px`;
      panel.style.height = `${next.height}px`;
    };
    const finish = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', finish);
      window.removeEventListener('pointercancel', finish);
      if (moved) {
        state.dock = Dock.resizeFloat(state.dock, float.paneId, next);
        persistDock();
        render();
      }
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', finish);
    window.addEventListener('pointercancel', finish);
  }

  /* ---------- tab context menu ---------- */

  function closeTabMenu() {
    if (menuDismiss) {
      document.removeEventListener('pointerdown', menuDismiss, true);
      menuDismiss = null;
    }
    if (menuEl) {
      menuEl.remove();
      menuEl = null;
    }
  }

  function openTabMenu(x, y, paneId, tabId) {
    closeTabMenu();
    const menu = create('div', 'dock-menu');
    menu.setAttribute('role', 'menu');
    const addItem = (label, handler, disabled = false, hint = '') => {
      const button = create('button', '');
      button.type = 'button';
      button.setAttribute('role', 'menuitem');
      button.textContent = label;
      button.disabled = disabled;
      if (hint) button.title = hint;
      button.addEventListener('click', (event) => {
        event.stopPropagation();
        closeTabMenu();
        handler();
      });
      menu.append(button);
    };
    if (Dock.canCloseTab(state.dock, tabId)) {
      addItem(text('ui.workbench.close_tab'), () => closeTabAction(tabId));
    }
    if (state.dock.panes.length === 1) {
      const block = splitBlockReason(geometry, paneId);
      addItem(
        text('ui.workbench.split'),
        () => splitPaneAction(paneId),
        block !== null,
        splitBlockLabel(block),
      );
    } else {
      addItem(text('ui.workbench.move_pane'), () => moveTabToOtherPane(tabId, paneId));
    }
    if (!menu.children.length) return;
    menu.style.left = `${Math.min(x, Math.max(8, window.innerWidth - 200))}px`;
    menu.style.top = `${Math.min(y, Math.max(8, window.innerHeight - 160))}px`;
    document.body.append(menu);
    menuEl = menu;
    menuDismiss = (event) => {
      if (!menu.contains(event.target)) closeTabMenu();
    };
    setTimeout(() => {
      if (menuEl) document.addEventListener('pointerdown', menuDismiss, true);
    }, 0);
  }

  /* ---------- Control Center ---------- */

  function applyControlCenter() {
    if (controlCenter) controlCenter.hidden = !state.controlOpen;
    app.dataset.screen = state.controlOpen ? 'control' : 'workspace';
    if (controlCenterBtn) {
      controlCenterBtn.classList.toggle('active', state.controlOpen);
      controlCenterBtn.setAttribute('aria-expanded', state.controlOpen ? 'true' : 'false');
    }
    sectionButtons.forEach((button) => {
      const selected = button.dataset.controlSection === state.controlSection;
      button.classList.toggle('active', selected);
      button.setAttribute('aria-current', selected ? 'page' : 'false');
    });
    sectionPanes.forEach((pane) => {
      pane.hidden = pane.dataset.controlPane !== state.controlSection;
    });
  }

  function setControlSection(section) {
    if (!SECTIONS.has(section)) return;
    state.controlSection = section;
    applyControlCenter();
    persistControl();
    if (typeof onControlSection === 'function') onControlSection(section);
  }

  function openControl(section) {
    if (section && SECTIONS.has(section)) state.controlSection = section;
    state.controlOpen = true;
    applyControlCenter();
    persistControl();
    if (typeof onControlSection === 'function') onControlSection(state.controlSection);
    if (controlBack) controlBack.focus({ preventScroll: true });
  }

  function refreshLayout() {
    if (frame) {
      const width = frame.getBoundingClientRect().width;
      if (width > 0) {
        state.viewportWidth = width;
        lastMeasuredWidth = width;
      }
    }
    applyGeometry(currentGeometry());
    ensureActiveChipsVisible();
  }

  function closeControl() {
    if (!state.controlOpen) return;
    state.controlOpen = false;
    applyControlCenter();
    refreshLayout();
    if (controlCenterBtn) controlCenterBtn.focus({ preventScroll: true });
  }

  function toggleControl() {
    if (state.controlOpen) closeControl();
    else openControl();
  }

  /* ---------- session and lifecycle ---------- */

  function useSession(sessionId) {
    disposeAllTabBodies();
    state.sessionId = sessionId || null;
    state.dock = loadDockFor(state.sessionId);
    render();
  }

  function handleEscape() {
    if (menuEl) {
      closeTabMenu();
      return true;
    }
    if (state.controlOpen) {
      closeControl();
      return true;
    }
    if (state.dock.expanded && !state.conversationMaximized) {
      const geo = geometry || currentGeometry();
      if (geo.autoFullscreen) {
        collapseAction();
        return true;
      }
      if (state.dock.mode === 'fullscreen') {
        toggleFullscreenAction();
        return true;
      }
    }
    return false;
  }

  function updateStaticLabels() {
    applyGeometry(currentGeometry());
  }

  function handleKeydown(event) {
    const mod = event.metaKey || event.ctrlKey;
    if (!mod) return;
    if (event.altKey && event.code === 'KeyB') {
      event.preventDefault();
      toggleWorkbenchAction();
      return;
    }
    if (event.altKey && event.code === 'KeyM') {
      event.preventDefault();
      toggleMaximizeConversationAction();
      return;
    }
    if (!event.altKey && event.code === 'KeyP') {
      event.preventDefault();
      openPageAction(Dock.FILES_KIND);
      return;
    }
    if (!event.altKey && (event.code === 'Backslash' || event.key === '\\')) {
      event.preventDefault();
      splitPaneAction(state.dock.activePaneId);
      return;
    }
    if (event.altKey && event.code === 'Enter') {
      event.preventDefault();
      toggleFullscreenAction();
      return;
    }
    if (!event.altKey && event.key === ',') {
      event.preventDefault();
      toggleControl();
    }
  }

  function bind() {
    loadLayoutPreferences();
    if (frame) {
      state.viewportWidth = frame.getBoundingClientRect().width || window.innerWidth || 1100;
    }
    applyControlCenter();
    render();
    if (workbenchExpandBtn) {
      workbenchExpandBtn.addEventListener('click', headerCornerAction);
    }
    if (controlCenterBtn) {
      controlCenterBtn.addEventListener('click', toggleControl);
    }
    if (providerStatus) {
      providerStatus.addEventListener('click', () => openControl('model'));
    }
    if (controlBack) {
      controlBack.addEventListener('click', closeControl);
    }
    sectionButtons.forEach((button) => {
      button.addEventListener('click', () => setControlSection(button.dataset.controlSection));
    });
    if (rightbarHandle) {
      rightbarHandle.addEventListener('pointerdown', startRightbarResize);
    }
    document.addEventListener('keydown', handleKeydown);
    if (frame && typeof ResizeObserver === 'function') {
      const observer = new ResizeObserver((entries) => {
        for (const entry of entries) {
          const width = Math.round(entry.contentRect.width * 100) / 100;
          if (width <= 0 || Math.abs(width - lastMeasuredWidth) <= 0.5) continue;
          lastMeasuredWidth = width;
          state.viewportWidth = width;
          if (frame.dataset.dragging === 'true' || frame.dataset.tabDragging === 'true') continue;
          if (resizeFrame) cancelAnimationFrame(resizeFrame);
          resizeFrame = requestAnimationFrame(() => {
            resizeFrame = null;
            pruneLayoutAfterEmpty();
            applyGeometry(currentGeometry());
            ensureActiveChipsVisible();
          });
        }
      });
      observer.observe(frame);
    }
  }

  return {
    bind,
    useSession,
    updateStaticLabels,
    openWorkbench: expandAction,
    closeWorkbench: collapseAction,
    toggleWorkbench: toggleWorkbenchAction,
    maximizeConversation: maximizeConversationAction,
    restoreConversation: restoreConversationAction,
    revealConversation: revealConversationAction,
    toggleFullscreen: toggleFullscreenAction,
    openPage: openPageAction,
    openGuide: openGuideAction,
    replaceTabWithPage: replaceTabWithPageAction,
    openFile: openFileAction,
    openTerminal: openTerminalAction,
    closeAllPreviewTabs: closeAllPreviewTabsAction,
    openControl,
    closeControl,
    setControlSection,
    handleEscape,
    refreshLayout,
    state,
  };
}
