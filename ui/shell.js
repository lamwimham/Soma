/* Workspace shell: floating rail, Workbench panes, Control Center screen, and persisted layout state. */
import { setIcon } from './dom.js';

const LAYOUT_KEY = 'soma.layout.v1';
const DOCK_PREFIX = 'soma.dock.v1.';
const CONTROL_KEY = 'soma.control.v1';
const CORE_TABS = ['guide', 'files', 'results', 'activity'];
const TAB_TITLES = {
  guide: 'ui.workbench.guide',
  files: 'ui.workbench.files',
  results: 'ui.results.title',
  activity: 'ui.workbench.activity',
  preview: 'ui.workbench.preview',
};
const TABS = new Set(Object.keys(TAB_TITLES));
const SECTIONS = new Set(['memory', 'skills', 'connections', 'model', 'permissions', 'diagnostics']);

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

function defaultPanes(activeTab = 'guide') {
  return [
    {
      id: 'pane-1',
      tabs: [...CORE_TABS],
      activeTab: CORE_TABS.includes(activeTab) ? activeTab : 'guide',
    },
  ];
}

export function createShell({ text, onWorkbenchTab, onControlSection }) {
  const app = document.getElementById('app');
  const workbenchColumn = document.getElementById('workbenchColumn');
  const workbenchBtn = document.getElementById('workbenchBtn');
  const workbenchClose = document.getElementById('workbenchClose');
  const workbenchPanes = document.getElementById('workbenchPanes');
  const controlCenter = document.getElementById('controlCenter');
  const controlCenterBtn = document.getElementById('controlCenterBtn');
  const controlBack = document.getElementById('controlBack');
  const railCollapseBtn = document.getElementById('railCollapseBtn');
  const railOpenBtn = document.getElementById('railOpenBtn');
  const guideOpenResults = document.getElementById('guideOpenResults');
  const previewTabClose = document.getElementById('previewTabClose');
  const panels = {
    guide: document.getElementById('workbenchGuide'),
    files: document.getElementById('workbenchFiles'),
    results: document.getElementById('workbenchResults'),
    activity: document.getElementById('workbenchActivity'),
    preview: document.getElementById('workbenchPreview'),
  };
  const sectionButtons = Array.from(document.querySelectorAll('[data-control-section]'));
  const sectionPanes = Array.from(document.querySelectorAll('[data-control-pane]'));

  const state = {
    railCollapsed: false,
    workbenchOpen: false,
    workbenchTab: 'guide',
    previewPath: null,
    panes: defaultPanes(),
    ratio: 50,
    activePane: 'pane-1',
    nextPaneId: 2,
    resultsCount: 0,
    controlOpen: false,
    controlSection: 'memory',
    sessionId: null,
  };

  let menuEl = null;
  let menuDismiss = null;

  function applyRail() {
    app.classList.toggle('rail-collapsed', state.railCollapsed);
    if (railCollapseBtn) railCollapseBtn.setAttribute('aria-expanded', state.railCollapsed ? 'false' : 'true');
    if (railOpenBtn) railOpenBtn.setAttribute('aria-expanded', state.railCollapsed ? 'false' : 'true');
  }

  function getActivePane() {
    return (
      state.panes.find((pane) => pane.id === state.activePane) || state.panes[0]
    );
  }

  function findPaneByTab(tab) {
    return state.panes.find((pane) => pane.tabs.includes(tab));
  }

  function ensureCoreTabs() {
    if (!state.panes.length) state.panes = defaultPanes();
    for (const core of CORE_TABS) {
      if (!state.panes.some((pane) => pane.tabs.includes(core))) {
        state.panes[0].tabs.unshift(core);
      }
    }
    if (state.previewPath) {
      if (!state.panes.some((pane) => pane.tabs.includes('preview'))) {
        const target = getActivePane() || state.panes[0];
        target.tabs.push('preview');
      }
    } else {
      for (const pane of state.panes) {
        pane.tabs = pane.tabs.filter((tab) => tab !== 'preview');
      }
    }
    state.panes = state.panes.filter((pane) => pane.tabs.length > 0);
    if (!state.panes.length) state.panes = defaultPanes();
    for (const pane of state.panes) {
      if (!pane.tabs.includes(pane.activeTab)) pane.activeTab = pane.tabs[0];
    }
    if (!state.panes.some((pane) => pane.id === state.activePane)) {
      state.activePane = state.panes[0].id;
    }
    state.workbenchTab = getActivePane().activeTab;
  }

  function normalizeDock(dock) {
    const previewPath =
      dock && typeof dock.previewPath === 'string' && dock.previewPath.length > 0
        ? dock.previewPath
        : null;
    const open = dock ? dock.open === true : false;
    const ratio =
      dock && Number.isFinite(dock.ratio)
        ? Math.min(80, Math.max(20, Math.round(dock.ratio)))
        : 50;
    let panes = [];
    let activePane = dock && typeof dock.activePane === 'string' ? dock.activePane : null;
    if (dock && Array.isArray(dock.panes)) {
      const seen = new Set();
      for (const rawPane of dock.panes.slice(0, 2)) {
        if (!rawPane || !Array.isArray(rawPane.tabs)) continue;
        const tabs = [];
        for (const tab of rawPane.tabs) {
          if (!TABS.has(tab) || seen.has(tab)) continue;
          if (tab === 'preview' && !previewPath) continue;
          tabs.push(tab);
          seen.add(tab);
        }
        if (!tabs.length) continue;
        const id =
          typeof rawPane.id === 'string' && rawPane.id
            ? rawPane.id
            : `pane-${panes.length + 1}`;
        const activeTab =
          typeof rawPane.activeTab === 'string' && tabs.includes(rawPane.activeTab)
            ? rawPane.activeTab
            : tabs[0];
        panes.push({ id, tabs, activeTab });
      }
    } else if (dock) {
      // Migrate the single-pane P0/P1 shape { open, tab, previewPath }.
      const requested =
        typeof dock.tab === 'string' && TABS.has(dock.tab) ? dock.tab : 'guide';
      const tabs = [...CORE_TABS];
      if (previewPath) tabs.push('preview');
      const activeTab = tabs.includes(requested) ? requested : 'guide';
      panes = [{ id: 'pane-1', tabs, activeTab }];
    }
    if (!panes.length) panes = defaultPanes();
    const nextId = panesMaxSuffix(panes) + 1;
    return {
      open,
      previewPath,
      panes,
      ratio,
      activePane,
      nextPaneId: Math.max(2, nextId),
    };
  }

  function panesMaxSuffix(panes) {
    let max = 1;
    for (const pane of panes) {
      const match = /^pane-(\d+)$/.exec(pane.id);
      if (match) max = Math.max(max, Number(match[1]));
    }
    return max;
  }

  function persistLayout() {
    writeJson(LAYOUT_KEY, {
      railCollapsed: state.railCollapsed,
      workbenchOpen: state.workbenchOpen,
    });
    if (state.sessionId) {
      writeJson(`${DOCK_PREFIX}${state.sessionId}`, {
        open: state.workbenchOpen,
        panes: state.panes,
        activePane: state.activePane,
        ratio: state.ratio,
        previewPath: state.previewPath,
      });
    }
  }

  function persistControl() {
    writeJson(CONTROL_KEY, { section: state.controlSection });
  }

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

  function renderWorkbench() {
    app.classList.toggle('workbench-open', state.workbenchOpen);
    if (workbenchColumn) {
      workbenchColumn.setAttribute('aria-hidden', state.workbenchOpen ? 'false' : 'true');
    }
    if (workbenchBtn) {
      workbenchBtn.classList.toggle('active', state.workbenchOpen);
      workbenchBtn.setAttribute('aria-expanded', state.workbenchOpen ? 'true' : 'false');
    }
    ensureCoreTabs();
    if (!workbenchPanes) return;
    const twoPanes = state.panes.length === 2;
    app.classList.toggle('wb-two-panes', twoPanes);
    workbenchPanes.replaceChildren();
    state.panes.forEach((pane, index) => {
      const paneEl = document.createElement('section');
      paneEl.className = 'wb-pane';
      paneEl.dataset.paneId = pane.id;
      paneEl.style.flex = !twoPanes
        ? '1 1 0'
        : index === 0
          ? `0 0 calc(${state.ratio}% - 4px)`
          : '1 1 0';
      const head = document.createElement('header');
      head.className = 'wb-pane-head';
      const tabsEl = document.createElement('div');
      tabsEl.className = 'wb-tabs';
      tabsEl.setAttribute('role', 'tablist');
      tabsEl.setAttribute('aria-label', text('a11y.workbench_tabs'));
      pane.tabs.forEach((tab) => {
        const button = document.createElement('button');
        button.type = 'button';
        button.className = 'wb-tab';
        button.dataset.workbenchTab = tab;
        button.dataset.paneId = pane.id;
        button.setAttribute('role', 'tab');
        const selected = pane.activeTab === tab;
        button.setAttribute('aria-selected', selected ? 'true' : 'false');
        button.tabIndex = selected ? 0 : -1;
        button.append(document.createTextNode(text(TAB_TITLES[tab])));
        if (tab === 'preview' && state.previewPath) button.title = state.previewPath;
        if (tab === 'results') {
          const count = document.createElement('span');
          count.className = 'count';
          count.dataset.resultsCount = 'true';
          count.textContent = String(state.resultsCount || 0);
          button.append(count);
        }
        button.addEventListener('click', () => activateTab(pane.id, tab));
        button.addEventListener('contextmenu', (event) => {
          event.preventDefault();
          openTabMenu(event.clientX, event.clientY, pane.id, tab);
        });
        tabsEl.append(button);
      });
      const actions = document.createElement('div');
      actions.className = 'wb-pane-actions';
      const split = document.createElement('button');
      split.type = 'button';
      split.className = 'wb-icon-btn';
      setIcon(split, 'split');
      if (twoPanes) {
        split.disabled = true;
        split.title = text('ui.workbench.split_unavailable');
      } else {
        split.disabled = pane.tabs.length < 2;
        split.title = split.disabled
          ? text('ui.workbench.split_unavailable')
          : text('ui.workbench.split');
      }
      split.setAttribute('aria-label', text('a11y.workbench_split'));
      split.addEventListener('click', () => splitTab(pane.id, pane.activeTab));
      actions.append(split);
      head.append(tabsEl, actions);
      const body = document.createElement('div');
      body.className = 'wb-pane-body';
      pane.tabs.forEach((tab) => {
        const panel = panels[tab];
        if (!panel) return;
        panel.hidden = pane.activeTab !== tab;
        body.append(panel);
      });
      paneEl.addEventListener('pointerdown', () => {
        if (state.activePane !== pane.id) {
          state.activePane = pane.id;
          state.workbenchTab = pane.activeTab;
          persistLayout();
        }
      });
      paneEl.append(head, body);
      workbenchPanes.append(paneEl);
      if (twoPanes && index === 0) {
        const divider = document.createElement('div');
        divider.className = 'wb-divider';
        divider.setAttribute('role', 'separator');
        divider.setAttribute('aria-orientation', 'vertical');
        divider.addEventListener('pointerdown', startResize);
        workbenchPanes.append(divider);
      }
    });
  }

  function notifyWorkbench() {
    if (typeof onWorkbenchTab !== 'function') return;
    const activeTabs = new Set(state.panes.map((pane) => pane.activeTab));
    for (const tab of activeTabs) {
      onWorkbenchTab(tab, state.workbenchOpen, state.previewPath);
    }
  }

  function activateTab(paneId, tab) {
    const pane = state.panes.find((entry) => entry.id === paneId);
    if (!pane || !pane.tabs.includes(tab)) return;
    if (tab === 'preview' && !state.previewPath) return;
    pane.activeTab = tab;
    state.activePane = pane.id;
    state.workbenchTab = tab;
    state.workbenchOpen = true;
    persistLayout();
    renderWorkbench();
    notifyWorkbench();
  }

  function openTab(tab) {
    if (!TABS.has(tab)) return;
    if (tab === 'preview' && !state.previewPath) return;
    const existing = findPaneByTab(tab);
    if (existing) {
      existing.activeTab = tab;
      state.activePane = existing.id;
    } else {
      const target = getActivePane();
      target.tabs.push(tab);
      target.activeTab = tab;
      state.activePane = target.id;
    }
    state.workbenchTab = tab;
    state.workbenchOpen = true;
    persistLayout();
    renderWorkbench();
    notifyWorkbench();
  }

  function setWorkbenchTab(tab) {
    openTab(tab);
  }

  function openWorkbench(tab) {
    state.workbenchOpen = true;
    if (tab && TABS.has(tab) && (tab !== 'preview' || state.previewPath)) {
      openTab(tab);
      return;
    }
    persistLayout();
    renderWorkbench();
    notifyWorkbench();
  }

  function closeWorkbench() {
    state.workbenchOpen = false;
    closeTabMenu();
    persistLayout();
    renderWorkbench();
    notifyWorkbench();
  }

  function toggleWorkbench() {
    if (state.workbenchOpen) closeWorkbench();
    else openWorkbench();
  }

  function openPreview(path) {
    if (typeof path !== 'string' || !path) return;
    state.previewPath = path;
    const existing = findPaneByTab('preview');
    if (existing) {
      existing.activeTab = 'preview';
      state.activePane = existing.id;
    } else {
      const target = getActivePane();
      target.tabs.push('preview');
      target.activeTab = 'preview';
      state.activePane = target.id;
    }
    state.workbenchTab = 'preview';
    state.workbenchOpen = true;
    persistLayout();
    renderWorkbench();
    notifyWorkbench();
  }

  function closePreview() {
    if (!state.previewPath && !findPaneByTab('preview')) return;
    state.previewPath = null;
    for (const pane of [...state.panes]) {
      const index = pane.tabs.indexOf('preview');
      if (index < 0) continue;
      pane.tabs.splice(index, 1);
      if (pane.activeTab === 'preview') pane.activeTab = pane.tabs[0] || null;
      if (!pane.tabs.length) {
        state.panes = state.panes.filter((entry) => entry.id !== pane.id);
      }
    }
    if (!state.panes.length) state.panes = defaultPanes();
    persistLayout();
    renderWorkbench();
    notifyWorkbench();
  }

  function splitTab(paneId, tab) {
    if (state.panes.length >= 2) return;
    const pane = state.panes.find((entry) => entry.id === paneId);
    if (!pane || pane.tabs.length < 2) return;
    const index = pane.tabs.indexOf(tab);
    if (index < 0) return;
    if (tab === 'preview' && !state.previewPath) return;
    pane.tabs.splice(index, 1);
    if (pane.activeTab === tab) {
      pane.activeTab = pane.tabs[Math.min(index, pane.tabs.length - 1)];
    }
    const newPane = {
      id: `pane-${state.nextPaneId++}`,
      tabs: [tab],
      activeTab: tab,
    };
    state.panes.push(newPane);
    state.activePane = newPane.id;
    state.ratio = 50;
    state.workbenchOpen = true;
    state.workbenchTab = tab;
    persistLayout();
    renderWorkbench();
    notifyWorkbench();
  }

  function moveTabToOtherPane(paneId, tab) {
    if (state.panes.length !== 2) return;
    const source = state.panes.find((entry) => entry.id === paneId);
    const target = state.panes.find((entry) => entry.id !== paneId);
    if (!source || !target) return;
    const index = source.tabs.indexOf(tab);
    if (index < 0 || target.tabs.includes(tab)) return;
    source.tabs.splice(index, 1);
    if (source.activeTab === tab) source.activeTab = source.tabs[0] || null;
    target.tabs.push(tab);
    target.activeTab = tab;
    state.activePane = target.id;
    state.workbenchTab = tab;
    if (!source.tabs.length) {
      state.panes = state.panes.filter((entry) => entry.id !== source.id);
    }
    persistLayout();
    renderWorkbench();
    notifyWorkbench();
  }

  function openTabMenu(x, y, paneId, tab) {
    closeTabMenu();
    const menu = document.createElement('div');
    menu.className = 'wb-menu';
    menu.setAttribute('role', 'menu');
    const addItem = (label, handler, disabled = false) => {
      const button = document.createElement('button');
      button.type = 'button';
      button.setAttribute('role', 'menuitem');
      button.textContent = label;
      button.disabled = disabled;
      button.addEventListener('click', (event) => {
        event.stopPropagation();
        closeTabMenu();
        handler();
      });
      menu.append(button);
    };
    const pane = state.panes.find((entry) => entry.id === paneId);
    if (state.panes.length === 1) {
      addItem(
        text('ui.workbench.split'),
        () => splitTab(paneId, tab),
        !pane || pane.tabs.length < 2,
      );
    } else {
      addItem(text('ui.workbench.move_pane'), () => moveTabToOtherPane(paneId, tab));
    }
    if (tab === 'preview') {
      addItem(text('ui.workbench.close_tab'), closePreview);
    }
    if (!menu.children.length) return;
    menu.style.left = `${Math.min(x, Math.max(8, window.innerWidth - 190))}px`;
    menu.style.top = `${Math.min(y, Math.max(8, window.innerHeight - 140))}px`;
    document.body.append(menu);
    menuEl = menu;
    menuDismiss = (event) => {
      if (!menu.contains(event.target)) closeTabMenu();
    };
    setTimeout(() => {
      if (menuEl) document.addEventListener('pointerdown', menuDismiss, true);
    }, 0);
  }

  function startResize(event) {
    if (state.panes.length !== 2 || !workbenchPanes) return;
    event.preventDefault();
    const rect = workbenchPanes.getBoundingClientRect();
    const usable = Math.max(1, rect.width - 5);
    const onMove = (moveEvent) => {
      const pct = ((moveEvent.clientX - rect.left) / usable) * 100;
      state.ratio = Math.min(80, Math.max(20, Math.round(pct)));
      const firstPane = workbenchPanes.querySelector('.wb-pane');
      if (firstPane) firstPane.style.flex = `0 0 calc(${state.ratio}% - 4px)`;
    };
    const onUp = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
      persistLayout();
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
  }

  function setResultsCount(count) {
    const value = Math.max(0, Number(count) || 0);
    state.resultsCount = value;
    if (!workbenchPanes) return;
    workbenchPanes.querySelectorAll('[data-results-count]').forEach((node) => {
      node.textContent = String(value);
    });
  }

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

  function loadLayout() {
    const layout = readJson(LAYOUT_KEY, {});
    state.railCollapsed = layout.railCollapsed === true;
    const control = readJson(CONTROL_KEY, {});
    state.controlSection = SECTIONS.has(control.section) ? control.section : 'memory';
    applyRail();
    applyControlCenter();
    renderWorkbench();
  }

  function useSession(sessionId) {
    state.sessionId = sessionId || null;
    const dock = state.sessionId
      ? readJson(`${DOCK_PREFIX}${state.sessionId}`, null)
      : null;
    const normalized = normalizeDock(dock);
    state.workbenchOpen = normalized.open;
    state.previewPath = normalized.previewPath;
    state.panes = normalized.panes;
    state.ratio = normalized.ratio;
    state.activePane = normalized.activePane;
    state.nextPaneId = normalized.nextPaneId;
    ensureCoreTabs();
    renderWorkbench();
    notifyWorkbench();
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

  function closeControl() {
    if (!state.controlOpen) return;
    state.controlOpen = false;
    applyControlCenter();
    if (controlCenterBtn) controlCenterBtn.focus({ preventScroll: true });
  }

  function toggleRail() {
    state.railCollapsed = !state.railCollapsed;
    applyRail();
    persistLayout();
    if (!state.railCollapsed && railCollapseBtn) railCollapseBtn.focus({ preventScroll: true });
    if (state.railCollapsed && railOpenBtn) railOpenBtn.focus({ preventScroll: true });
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
    if (state.workbenchOpen && window.matchMedia && window.matchMedia('(max-width: 980px)').matches) {
      closeWorkbench();
      return true;
    }
    return false;
  }

  function bind() {
    loadLayout();
    if (workbenchBtn) workbenchBtn.addEventListener('click', toggleWorkbench);
    if (workbenchClose) workbenchClose.addEventListener('click', closeWorkbench);
    if (previewTabClose) previewTabClose.addEventListener('click', closePreview);
    if (guideOpenResults) guideOpenResults.addEventListener('click', () => setWorkbenchTab('results'));
    if (controlCenterBtn) controlCenterBtn.addEventListener('click', () => openControl());
    if (controlBack) controlBack.addEventListener('click', closeControl);
    sectionButtons.forEach((button) => {
      button.addEventListener('click', () => setControlSection(button.dataset.controlSection));
    });
    if (railCollapseBtn) railCollapseBtn.addEventListener('click', toggleRail);
    if (railOpenBtn) railOpenBtn.addEventListener('click', toggleRail);
    document.addEventListener('keydown', (event) => {
      if ((event.metaKey || event.ctrlKey) && event.key === ',') {
        event.preventDefault();
        if (state.controlOpen) closeControl();
        else openControl();
      }
    });
  }

  function updateStaticLabels() {
    if (railCollapseBtn) railCollapseBtn.title = text('ui.rail.collapse');
    if (railOpenBtn) railOpenBtn.title = text('ui.rail.expand');
    if (workbenchBtn) workbenchBtn.title = text('ui.rail.workbench');
    if (controlCenterBtn) controlCenterBtn.title = text('ui.rail.control_center');
  }

  return {
    bind,
    useSession,
    openWorkbench,
    closeWorkbench,
    toggleWorkbench,
    setWorkbenchTab,
    openPreview,
    closePreview,
    setResultsCount,
    openControl,
    closeControl,
    setControlSection,
    toggleRail,
    handleEscape,
    updateStaticLabels,
    state,
  };
}
