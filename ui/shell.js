/* Workspace shell: floating rail, Workbench column, Control Center screen, and persisted layout state. */

const LAYOUT_KEY = 'soma.layout.v1';
const DOCK_PREFIX = 'soma.dock.v1.';
const CONTROL_KEY = 'soma.control.v1';
const TABS = new Set(['guide', 'files', 'results', 'activity', 'preview']);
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

export function createShell({ text, onWorkbenchTab, onControlSection }) {
  const app = document.getElementById('app');
  const workbenchColumn = document.getElementById('workbenchColumn');
  const workbenchBtn = document.getElementById('workbenchBtn');
  const workbenchClose = document.getElementById('workbenchClose');
  const controlCenter = document.getElementById('controlCenter');
  const controlCenterBtn = document.getElementById('controlCenterBtn');
  const controlBack = document.getElementById('controlBack');
  const railCollapseBtn = document.getElementById('railCollapseBtn');
  const railOpenBtn = document.getElementById('railOpenBtn');
  const guideOpenResults = document.getElementById('guideOpenResults');
  const previewTab = document.getElementById('workbenchTabPreview');
  const previewTabClose = document.getElementById('previewTabClose');
  const tabButtons = Array.from(document.querySelectorAll('[data-workbench-tab]'));
  const tabPanels = {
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
    controlOpen: false,
    controlSection: 'memory',
    sessionId: null,
  };

  function applyRail() {
    app.classList.toggle('rail-collapsed', state.railCollapsed);
    if (railCollapseBtn) railCollapseBtn.setAttribute('aria-expanded', state.railCollapsed ? 'false' : 'true');
    if (railOpenBtn) railOpenBtn.setAttribute('aria-expanded', state.railCollapsed ? 'false' : 'true');
  }

  function applyWorkbench() {
    app.classList.toggle('workbench-open', state.workbenchOpen);
    if (workbenchColumn) {
      workbenchColumn.setAttribute('aria-hidden', state.workbenchOpen ? 'false' : 'true');
    }
    if (workbenchBtn) {
      workbenchBtn.classList.toggle('active', state.workbenchOpen);
      workbenchBtn.setAttribute('aria-expanded', state.workbenchOpen ? 'true' : 'false');
    }
    const hasPreview = typeof state.previewPath === 'string' && state.previewPath.length > 0;
    if (previewTab) previewTab.hidden = !hasPreview;
    if (state.workbenchTab === 'preview' && !hasPreview) {
      state.workbenchTab = 'guide';
    }
    tabButtons.forEach((button) => {
      const selected = button.dataset.workbenchTab === state.workbenchTab;
      button.setAttribute('aria-selected', selected ? 'true' : 'false');
      button.tabIndex = selected ? 0 : -1;
    });
    Object.entries(tabPanels).forEach(([tab, panel]) => {
      if (panel) panel.hidden = tab !== state.workbenchTab;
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

  function persistLayout() {
    writeJson(LAYOUT_KEY, {
      railCollapsed: state.railCollapsed,
      workbenchOpen: state.workbenchOpen,
      workbenchTab: state.workbenchTab,
    });
    if (state.sessionId) {
      writeJson(`${DOCK_PREFIX}${state.sessionId}`, {
        open: state.workbenchOpen,
        tab: state.workbenchTab,
        previewPath: state.previewPath,
      });
    }
  }

  function persistControl() {
    writeJson(CONTROL_KEY, { section: state.controlSection });
  }

  function loadLayout() {
    const layout = readJson(LAYOUT_KEY, {});
    state.railCollapsed = layout.railCollapsed === true;
    state.workbenchOpen = layout.workbenchOpen === true;
    state.workbenchTab = TABS.has(layout.workbenchTab) ? layout.workbenchTab : 'guide';
    if (state.workbenchTab === 'preview') state.workbenchTab = 'guide';
    const control = readJson(CONTROL_KEY, {});
    state.controlSection = SECTIONS.has(control.section) ? control.section : 'memory';
    applyRail();
    applyWorkbench();
    applyControlCenter();
  }

  function useSession(sessionId) {
    state.sessionId = sessionId || null;
    state.workbenchOpen = false;
    state.workbenchTab = 'guide';
    state.previewPath = null;
    if (state.sessionId) {
      const dock = readJson(`${DOCK_PREFIX}${state.sessionId}`, null);
      if (dock) {
        state.workbenchOpen = dock.open === true;
        state.workbenchTab = TABS.has(dock.tab) ? dock.tab : 'guide';
        state.previewPath =
          typeof dock.previewPath === 'string' && dock.previewPath.length > 0
            ? dock.previewPath
            : null;
      }
    }
    applyWorkbench();
    if (typeof onWorkbenchTab === 'function') {
      onWorkbenchTab(state.workbenchTab, state.workbenchOpen, state.previewPath);
    }
  }

  function notifyWorkbench() {
    if (typeof onWorkbenchTab === 'function') {
      onWorkbenchTab(state.workbenchTab, state.workbenchOpen, state.previewPath);
    }
  }

  function setWorkbenchTab(tab) {
    if (!TABS.has(tab)) return;
    if (tab === 'preview' && !state.previewPath) return;
    state.workbenchTab = tab;
    applyWorkbench();
    persistLayout();
    notifyWorkbench();
  }

  function openWorkbench(tab) {
    if (tab && TABS.has(tab) && (tab !== 'preview' || state.previewPath)) {
      state.workbenchTab = tab;
    }
    state.workbenchOpen = true;
    applyWorkbench();
    persistLayout();
    notifyWorkbench();
  }

  function closeWorkbench() {
    state.workbenchOpen = false;
    applyWorkbench();
    persistLayout();
    notifyWorkbench();
  }

  function openPreview(path) {
    if (typeof path !== 'string' || !path) return;
    state.previewPath = path;
    state.workbenchTab = 'preview';
    state.workbenchOpen = true;
    applyWorkbench();
    persistLayout();
    notifyWorkbench();
  }

  function closePreview() {
    if (!state.previewPath) return;
    state.previewPath = null;
    if (state.workbenchTab === 'preview') state.workbenchTab = 'guide';
    applyWorkbench();
    persistLayout();
    notifyWorkbench();
  }

  function toggleWorkbench() {
    if (state.workbenchOpen) closeWorkbench();
    else openWorkbench();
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
    tabButtons.forEach((button) => {
      button.addEventListener('click', () => setWorkbenchTab(button.dataset.workbenchTab));
    });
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
    openControl,
    closeControl,
    setControlSection,
    toggleRail,
    handleEscape,
    updateStaticLabels,
    state,
  };
}
