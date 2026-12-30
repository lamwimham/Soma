// Deterministic checks for the DOM-free Workbench dock model and layout geometry.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const source = readFileSync(new URL('../ui/dock-model.js', import.meta.url), 'utf8');
const model = await import(`data:text/javascript;base64,${Buffer.from(source).toString('base64')}`);
const workbenchSource = readFileSync(new URL('../ui/workbench.js', import.meta.url), 'utf8');
const workbench = await import(`data:text/javascript;base64,${Buffer.from(workbenchSource).toString('base64')}`);

const {
  AUTO_FULLSCREEN_BREAKPOINT,
  ACTIVITY_KIND,
  CONTEXT_KIND,
  FILES_KIND,
  GUIDE_KIND,
  MAX_PANES,
  PREVIEW_KIND,
  RESULTS_KIND,
  TERMINAL_KIND,
  canCloseTab,
  canSplitPane,
  closeTab,
  collapseWorkbench,
  computeWorkbenchGeometry,
  createDockState,
  dropTab,
  expandWorkbench,
  floatTab,
  focusPane,
  hydrateDockState,
  moveFloat,
  moveTab,
  openGuideTab,
  openPage,
  openPreview,
  openTerminal,
  resizeFloat,
  setSplitRatio,
  splitPane,
  toggleFullscreen,
  toggleWorkbench,
  unfloatPane,
} = model;

let passed = 0;
function check(name, fn) {
  fn();
  passed += 1;
  console.log(`ok ${passed} - ${name}`);
}

check('geometry defaults to 45% and protects the center column', () => {
  const closed = computeWorkbenchGeometry(1100, null, { expanded: false, mode: 'push' });
  assert.equal(closed.panelWidth, 495);
  assert.equal(closed.trackWidth, 0);
  assert.equal(closed.centerWidth, 1100);
  assert.equal(closed.fullscreen, false);
  assert.equal(closed.autoFullscreen, false);
  assert.equal(closed.canShow, true);

  const open = computeWorkbenchGeometry(1100, null, { expanded: true, mode: 'push' });
  assert.equal(open.panelWidth, 495);
  assert.equal(open.trackWidth, 495);
  assert.equal(open.centerWidth, 605);
  assert.equal(open.fullscreen, false);
});

check('geometry clamps width and lets the right dock concede before the center', () => {
  assert.equal(computeWorkbenchGeometry(1100, 9999, { expanded: true, mode: 'push' }).panelWidth, 700);
  assert.equal(computeWorkbenchGeometry(1100, 1, { expanded: true, mode: 'push' }).panelWidth, 300);

  const squeezed = computeWorkbenchGeometry(800, 600, { expanded: true, mode: 'push' });
  assert.equal(squeezed.panelWidth, 400);
  assert.equal(squeezed.trackWidth, 400);
  assert.equal(squeezed.centerWidth, 400);

  const tooSmall = computeWorkbenchGeometry(600, 500, { expanded: false, mode: 'push' });
  assert.equal(tooSmall.autoFullscreen, true);
  assert.equal(tooSmall.canShow, false);
  assert.equal(tooSmall.trackWidth, 0);
  assert.equal(tooSmall.centerWidth, 600);
});

check('geometry presents the panel fullscreen below 768px and in manual fullscreen', () => {
  assert.equal(AUTO_FULLSCREEN_BREAKPOINT, 768);
  const narrow = computeWorkbenchGeometry(700, 400, { expanded: true, mode: 'push' });
  assert.equal(narrow.autoFullscreen, true);
  assert.equal(narrow.fullscreen, true);
  assert.equal(narrow.trackWidth, 0);
  assert.equal(narrow.panelWidth, 701);

  const full = computeWorkbenchGeometry(1100, 400, { expanded: true, mode: 'fullscreen' });
  assert.equal(full.fullscreen, true);
  assert.equal(full.panelWidth, 1101);
  assert.equal(full.trackWidth, 400);
  assert.equal(full.centerWidth, 700);
});

check('a fresh dock starts collapsed and expands to a seeded Guide page', () => {
  let state = createDockState();
  assert.equal(state.expanded, false);
  assert.equal(state.panes.length, 1);
  assert.equal(state.panes[0].tabs.length, 0);
  state = expandWorkbench(state);
  assert.equal(state.expanded, true);
  assert.equal(state.panes[0].tabs.length, 1);
  const guide = state.tabs[state.panes[0].tabs[0]];
  assert.equal(guide.kind, GUIDE_KIND);
  assert.equal(canCloseTab(state, guide.id), false);
  state = collapseWorkbench(state);
  assert.equal(state.expanded, false);
  assert.equal(state.panes[0].tabs.length, 1);
  state = toggleWorkbench(state);
  assert.equal(state.expanded, true);
  state = toggleFullscreen(state);
  assert.equal(state.mode, 'fullscreen');
  state = toggleFullscreen(state);
  assert.equal(state.mode, 'push');
});

check('guide entries replace the guide in place and opening an already open page focuses it', () => {
  let state = expandWorkbench(createDockState());
  const guideId = state.panes[0].tabs[0];
  const guide = state.tabs[guideId];
  state = openPage(state, FILES_KIND, { replaceTabId: guideId, paneId: state.panes[0].id });
  assert.equal(state.panes[0].tabs.length, 1);
  assert.equal(state.tabs[state.panes[0].tabs[0]].kind, FILES_KIND);
  assert.equal(canCloseTab(state, state.panes[0].tabs[0]), true);

  state = openPage(state, RESULTS_KIND, { paneId: state.panes[0].id });
  assert.deepEqual(
    state.panes[0].tabs.map((id) => state.tabs[id].kind),
    [FILES_KIND, RESULTS_KIND],
  );
  assert.equal(state.tabs[state.panes[0].activeTabId].kind, RESULTS_KIND);

  state = openPage(state, FILES_KIND, { paneId: state.panes[0].id });
  assert.equal(state.panes[0].tabs.length, 2);
  assert.equal(state.tabs[state.panes[0].activeTabId].kind, FILES_KIND);

  state = openPage(state, ACTIVITY_KIND, { paneId: state.panes[0].id });
  assert.deepEqual(
    state.panes[0].tabs.map((id) => state.tabs[id].kind),
    [FILES_KIND, RESULTS_KIND, ACTIVITY_KIND],
  );
  state = openPage(state, GUIDE_KIND, { paneId: state.panes[0].id });
  assert.equal(state.tabs[state.panes[0].activeTabId].kind, GUIDE_KIND);
  assert.equal(state.panes[0].tabs.length, 4);
});

check('closing tabs preserves a seeded guide and merges empty panes', () => {
  let state = expandWorkbench(createDockState());
  state = openPage(state, FILES_KIND, { paneId: state.panes[0].id });
  const filesId = state.panes[0].tabs.find((id) => state.tabs[id].kind === FILES_KIND);
  state = closeTab(state, filesId);
  assert.equal(state.panes.length, 1);
  assert.equal(state.tabs[state.panes[0].tabs[0]].kind, GUIDE_KIND);

  const guideOnly = JSON.stringify(state);
  state = splitPane(state);
  assert.equal(state.panes.length, 1);
  assert.equal(JSON.stringify(state), guideOnly);

  state = openPage(state, FILES_KIND, { paneId: state.panes[0].id });
  state = openPage(state, RESULTS_KIND, { paneId: state.panes[0].id });
  state = splitPane(state);
  assert.equal(state.panes.length, 2);
  assert.deepEqual(
    state.panes[1].tabs.map((id) => state.tabs[id].kind),
    [RESULTS_KIND],
  );
  const resultsId = state.panes[1].tabs[0];
  state = closeTab(state, resultsId);
  assert.equal(state.panes.length, 1);
  assert.deepEqual(
    state.panes[0].tabs.map((id) => state.tabs[id].kind),
    [GUIDE_KIND, FILES_KIND],
  );
});

check('split moves the active tab to a new right pane and requires two tabs', () => {
  let state = expandWorkbench(createDockState());
  const pane1 = state.panes[0].id;
  assert.equal(canSplitPane(state), false);
  const loneSnapshot = JSON.stringify(state);
  state = splitPane(state);
  assert.equal(state.panes.length, 1);
  assert.equal(JSON.stringify(state), loneSnapshot);

  state = openPage(state, FILES_KIND, { paneId: pane1 });
  assert.equal(canSplitPane(state, pane1), true);
  const tabsBefore = [...state.panes[0].tabs];
  const activeId = state.panes[0].activeTabId;
  assert.equal(state.tabs[activeId].kind, FILES_KIND);
  state = splitPane(state, pane1);
  assert.equal(state.panes.length, 2);
  assert.deepEqual(
    state.panes[0].tabs,
    tabsBefore.filter((id) => id !== activeId),
  );
  assert.deepEqual(state.panes[1].tabs, [activeId]);
  assert.equal(state.panes[1].activeTabId, activeId);
  assert.equal(state.activePaneId, state.panes[1].id);
  assert.equal(state.expanded, true);
  let guideCount = state.panes.reduce(
    (count, pane) => count + pane.tabs.filter((id) => state.tabs[id].kind === GUIDE_KIND).length,
    0,
  );
  assert.equal(guideCount, 1);

  let movedGuide = expandWorkbench(createDockState());
  movedGuide = openPage(movedGuide, FILES_KIND, { paneId: movedGuide.panes[0].id });
  movedGuide = openPage(movedGuide, GUIDE_KIND, { paneId: movedGuide.panes[0].id });
  assert.equal(movedGuide.tabs[movedGuide.panes[0].activeTabId].kind, GUIDE_KIND);
  movedGuide = splitPane(movedGuide);
  assert.equal(movedGuide.panes.length, 2);
  assert.deepEqual(
    movedGuide.panes.map((pane) => pane.tabs.map((id) => movedGuide.tabs[id].kind)),
    [[FILES_KIND], [GUIDE_KIND]],
  );

  const panesBefore = state.panes.map((pane) => pane.id);
  state = splitPane(state);
  assert.equal(MAX_PANES, 2);
  assert.deepEqual(state.panes.map((pane) => pane.id), panesBefore);

  const guidePane = movedGuide.panes[1];
  const guideTab = guidePane.tabs[0];
  assert.deepEqual(openGuideTab(movedGuide, guidePane.id).panes[1].tabs, [guideTab]);
  const filesPane = movedGuide.panes[0];
  const withGuide = openGuideTab(movedGuide, filesPane.id);
  assert.equal(withGuide.panes[0].tabs.length, 2);
  assert.equal(
    withGuide.panes[0].tabs.filter((id) => withGuide.tabs[id].kind === GUIDE_KIND).length,
    1,
  );
  assert.equal(
    openGuideTab(withGuide, filesPane.id).panes[0].tabs.filter(
      (id) => withGuide.tabs[id].kind === GUIDE_KIND,
    ).length,
    1,
  );
});

check('moving tabs reorders, moves across panes, merges duplicate pages, and unfloats', () => {
  let state = expandWorkbench(createDockState());
  state = openPage(state, FILES_KIND, { paneId: state.panes[0].id });
  state = openPage(state, RESULTS_KIND, { paneId: state.panes[0].id });
  state = openPage(state, ACTIVITY_KIND, { paneId: state.panes[0].id });
  const pane1 = state.panes[0].id;
  const filesId = state.panes[0].tabs.find((id) => state.tabs[id].kind === FILES_KIND);
  const resultsId = state.panes[0].tabs.find((id) => state.tabs[id].kind === RESULTS_KIND);

  state = moveTab(state, resultsId, pane1, 0);
  assert.equal(state.tabs[state.panes[0].tabs[0]].kind, RESULTS_KIND);

  state = splitPane(state);
  const pane2 = state.panes[1].id;
  state = focusPane(state, pane1);
  state = moveTab(state, filesId, pane2);
  assert.equal(state.panes[1].tabs.length, 2);
  assert.equal(state.tabs[state.panes[1].activeTabId].kind, FILES_KIND);
  assert.equal(state.activePaneId, pane2);

  state = openPage(state, FILES_KIND, { paneId: pane1 });
  const filesInPane1 = state.panes[0].activeTabId;
  assert.equal(state.tabs[filesInPane1].kind, FILES_KIND);
  state = moveTab(state, filesInPane1, pane2);
  assert.equal(state.panes[1].tabs.filter((id) => state.tabs[id].kind === FILES_KIND).length, 1);

  state = splitPane(state);
  assert.equal(state.panes.length, 2);
  state = floatTab(state, state.panes[0].tabs[0], { x: 40, y: 60, width: 480, height: 360 });
  assert.equal(state.floats.length, 1);
  const floatPane = state.floats[0].paneId;
  const floatedTabId = state.floats[0].tabId;
  assert.equal(state.panes.some((pane) => pane.tabs.includes(floatedTabId)), false);
  state = moveFloat(state, floatPane, 90, 120);
  assert.deepEqual(
    { x: state.floats[0].rect.x, y: state.floats[0].rect.y },
    { x: 90, y: 120 },
  );
  state = resizeFloat(state, floatPane, { x: 90, y: 120, width: 620, height: 420 });
  assert.equal(state.floats[0].rect.width, 620);
  state = unfloatPane(state, floatPane);
  assert.equal(state.floats.length, 0);
  assert.equal(state.panes.some((pane) => pane.tabs.includes(floatedTabId)), true);
});

check('edge drops split only panes with two tabs and never seed a duplicate guide', () => {
  const countGuides = (state) =>
    state.panes.reduce(
      (count, pane) => count + pane.tabs.filter((id) => state.tabs[id]?.kind === GUIDE_KIND).length,
      0,
    );

  let state = expandWorkbench(createDockState());
  const pane1 = state.panes[0].id;
  const guideId = state.panes[0].activeTabId;
  const loneSnapshot = JSON.stringify(state);
  state = dropTab(state, guideId, pane1, 'right');
  assert.equal(JSON.stringify(state), loneSnapshot);
  assert.equal(state.panes.length, 1);

  state = openPage(state, FILES_KIND, { paneId: pane1 });
  const filesId = state.panes[0].tabs.find((id) => state.tabs[id].kind === FILES_KIND);
  state = dropTab(state, filesId, pane1, 'right');
  assert.equal(state.panes.length, 2);
  assert.deepEqual(state.panes[0].tabs, [guideId]);
  assert.deepEqual(state.panes[1].tabs, [filesId]);
  assert.equal(state.tabs[state.panes[1].tabs[0]].kind, FILES_KIND);
  assert.equal(state.activePaneId, state.panes[1].id);
  assert.equal(countGuides(state), 1);

  const guidePane = state.panes[0].id;
  const newPane = state.panes[1].id;
  state = openPage(state, RESULTS_KIND, { paneId: guidePane });
  const resultsId = state.panes[0].tabs.find((id) => state.tabs[id].kind === RESULTS_KIND);
  state = dropTab(state, resultsId, newPane, 'center');
  assert.equal(state.panes.length, 2);
  assert.equal(state.panes[0].tabs.some((id) => state.tabs[id].kind === RESULTS_KIND), false);
  assert.equal(state.panes[1].tabs.some((id) => state.tabs[id].kind === RESULTS_KIND), true);

  state = dropTab(state, filesId, guidePane, 'center');
  assert.equal(state.panes.length, 2);
  assert.equal(state.panes[0].tabs.some((id) => state.tabs[id].kind === FILES_KIND), true);
  assert.equal(state.panes[1].tabs.some((id) => state.tabs[id].kind === RESULTS_KIND), true);
  assert.equal(countGuides(state), 1);

  let leftState = expandWorkbench(createDockState());
  leftState = openPage(leftState, FILES_KIND, { paneId: leftState.panes[0].id });
  leftState = openPage(leftState, RESULTS_KIND, { paneId: leftState.panes[0].id });
  const leftPaneId = leftState.panes[0].id;
  const leftResultsId = leftState.panes[0].tabs.find((id) => leftState.tabs[id].kind === RESULTS_KIND);
  leftState = dropTab(leftState, leftResultsId, leftPaneId, 'left');
  assert.equal(leftState.panes.length, 2);
  assert.deepEqual(leftState.panes[0].tabs, [leftResultsId]);
  assert.deepEqual(
    leftState.panes[1].tabs.map((id) => leftState.tabs[id].kind),
    [GUIDE_KIND, FILES_KIND],
  );
  assert.equal(leftState.activePaneId, leftState.panes[0].id);
  assert.equal(countGuides(leftState), 1);

  state = setSplitRatio(state, 0.95);
  assert.equal(state.splitRatio, 0.8);
  state = setSplitRatio(state, 0.1);
  assert.equal(state.splitRatio, 0.2);
});

check('preview tabs dedupe by file path, keep their path, and close normally', () => {
  let state = expandWorkbench(createDockState());
  state = openPreview(state, 'notes/todo.txt');
  const previewId = state.panes[0].activeTabId;
  const tab = state.tabs[previewId];
  assert.equal(tab.kind, PREVIEW_KIND);
  assert.equal(tab.path, 'notes/todo.txt');
  assert.equal(tab.contentId, 'file:notes/todo.txt');
  assert.equal(tab.title, 'todo.txt');
  assert.equal(state.expanded, true);

  const previewCount = () =>
    state.panes[0].tabs.filter((id) => state.tabs[id].kind === PREVIEW_KIND).length;
  state = openPreview(state, 'notes/todo.txt');
  assert.equal(previewCount(), 1);
  state = openPreview(state, 'notes/other.txt');
  assert.equal(previewCount(), 2);
  const otherId = state.panes[0].activeTabId;
  state = closeTab(state, otherId);
  assert.equal(previewCount(), 1);
  assert.equal(state.panes[0].tabs.includes(previewId), true);
  assert.equal(state.panes[0].activeTabId, previewId);
});

check('legacy single-pane and two-pane dock states migrate into one strip with previews preserved', () => {
  const fromLegacyP1 = hydrateDockState({ open: true, tab: 'files', previewPath: null });
  assert.equal(fromLegacyP1.expanded, true);
  assert.equal(fromLegacyP1.panes.length, 1);
  assert.equal(fromLegacyP1.tabs[fromLegacyP1.panes[0].tabs[0]].kind, FILES_KIND);

  const fromLegacyP2 = hydrateDockState({
    open: false,
    panes: [
      { id: 'pane-1', tabs: ['guide', 'results', 'activity'], activeTab: 'guide' },
      { id: 'pane-2', tabs: ['files'], activeTab: 'files' },
    ],
    activePane: 'pane-2',
    ratio: 50,
    previewPath: 'text.txt',
  });
  assert.equal(fromLegacyP2.expanded, false);
  assert.equal(fromLegacyP2.panes.length, 1);
  const kinds = fromLegacyP2.panes[0].tabs.map((id) => fromLegacyP2.tabs[id].kind);
  assert.deepEqual(kinds, [GUIDE_KIND, RESULTS_KIND, ACTIVITY_KIND, FILES_KIND, PREVIEW_KIND]);
  const preview = Object.values(fromLegacyP2.tabs).find((tab) => tab.kind === PREVIEW_KIND);
  assert.equal(preview.path, 'text.txt');
  assert.equal(fromLegacyP2.panes[0].activeTabId, preview.id);

  const legacyOpenFiles = hydrateDockState({
    open: true,
    panes: [
      { id: 'pane-1', tabs: ['guide', 'results', 'activity'], activeTab: 'guide' },
      { id: 'pane-2', tabs: ['files'], activeTab: 'files' },
    ],
    activePane: 'pane-2',
    ratio: 50,
    previewPath: null,
  });
  assert.equal(legacyOpenFiles.expanded, true);
  assert.equal(legacyOpenFiles.panes.length, 1);
  assert.deepEqual(
    legacyOpenFiles.panes[0].tabs.map((id) => legacyOpenFiles.tabs[id].kind),
    [GUIDE_KIND, RESULTS_KIND, ACTIVITY_KIND, FILES_KIND],
  );
  assert.equal(legacyOpenFiles.tabs[legacyOpenFiles.panes[0].activeTabId].kind, FILES_KIND);
});

check('hydrated state rejects garbage, repairs duplicates, and round-trips ids', () => {
  assert.deepEqual(hydrateDockState(null), createDockState());
  assert.deepEqual(hydrateDockState('nope'), createDockState());

  const state = hydrateDockState({
    version: 2,
    expanded: true,
    mode: 'bogus',
    splitRatio: 4,
    tabs: {
      'tab-1': { id: 'tab-1', kind: GUIDE_KIND, contentId: 'page:guide', title: '' },
      'tab-2': { id: 'tab-2', kind: FILES_KIND, contentId: 'page:files', title: '' },
      'tab-3': { id: 'tab-3', kind: FILES_KIND, contentId: 'page:files', title: '' },
      'tab-4': { id: 'tab-4', kind: 'weird', contentId: 'x', title: 'x' },
      'tab-5': { id: 'tab-5', kind: PREVIEW_KIND, contentId: 'file:a.txt', title: 'a.txt', path: 'a.txt' },
      'tab-6': { id: 'tab-6', kind: FILES_KIND, contentId: 'page:files', title: '' },
    },
    panes: [
      { id: 'pane-1', tabs: ['tab-1', 'tab-2', 'tab-3', 'tab-2', 'tab-4', 'tab-5'], activeTabId: 'tab-3' },
      { id: 'pane-2', tabs: ['tab-1', 'tab-5', 'tab-6'], activeTabId: 'tab-5' },
    ],
    activePaneId: 'missing',
    floats: [],
    nextId: 1,
  });
  assert.equal(state.mode, 'push');
  assert.equal(state.splitRatio, 0.8);
  assert.equal(state.panes.length, 2);
  assert.deepEqual(state.panes[0].tabs.map((id) => state.tabs[id].kind), [GUIDE_KIND, FILES_KIND, PREVIEW_KIND]);
  assert.deepEqual(state.panes[1].tabs.map((id) => state.tabs[id].kind), [FILES_KIND]);
  assert.equal(state.activePaneId, 'pane-1');
  assert.equal(state.tabs[state.panes[0].activeTabId].kind, FILES_KIND);
  assert.ok(state.nextId >= 6);

  const saved = JSON.parse(JSON.stringify(state));
  const restored = hydrateDockState(saved);
  assert.deepEqual(restored, state);
});

check('conversation maximize hides the rightdock without mutating Workbench state', () => {
  let state = expandWorkbench(createDockState());
  state = openPage(state, FILES_KIND, { paneId: state.panes[0].id });
  state = openPage(state, RESULTS_KIND, { paneId: state.panes[0].id });
  state = openPreview(state, 'notes/todo.txt');
  state = setSplitRatio(state, 0.4);
  const snapshot = JSON.stringify(state);
  const docked = computeWorkbenchGeometry(1100, null, state);
  const maximized = computeWorkbenchGeometry(1100, null, state, { conversationMaximized: true });
  assert.equal(maximized.trackWidth, 0);
  assert.equal(maximized.centerWidth, 1100);
  assert.equal(maximized.shown, false);
  assert.equal(JSON.stringify(state), snapshot);
  const restored = computeWorkbenchGeometry(1100, null, state, { conversationMaximized: false });
  assert.deepEqual(restored, docked);
  assert.equal(restored.trackWidth, 495);
});

check('activity groups tool calls by turn in chronological order and reads optional durations', () => {
  assert.equal(typeof workbench.collectActivityTurns, 'function');
  assert.equal(typeof workbench.toolDurationMs, 'function');
  const messages = [
    { role: 'user', text: 'first', created_at: '2026-12-28T09:00:00Z' },
    {
      role: 'assistant',
      text: 'working',
      created_at: '2026-12-28T09:00:05Z',
      tool_calls: [
        { call_id: 'c1', name: 'workspace_list', outcome: 'result', summary: 'Listed root' },
        { call_id: 'c2', name: 'workspace_read', outcome: 'result', summary: 'Read text.txt' },
      ],
    },
    { role: 'assistant', text: 'no tools', created_at: '2026-12-28T09:00:30Z', tool_calls: [] },
    {
      role: 'assistant',
      text: 'failed',
      created_at: '2026-12-28T09:01:00Z',
      tool_calls: [
        { call_id: 'c3', name: 'workspace_read', outcome: 'error', summary: 'Read failed' },
      ],
    },
  ];
  const turns = workbench.collectActivityTurns(messages);
  assert.equal(turns.length, 2);
  assert.equal(turns[0].index, 1);
  assert.equal(turns[0].createdAt, '2026-12-28T09:00:05Z');
  assert.deepEqual(turns[0].tools.map((tool) => tool.call_id), ['c1', 'c2']);
  assert.equal(turns[1].index, 2);
  assert.equal(turns[1].tools[0].outcome, 'error');
  assert.deepEqual(workbench.collectActivityTurns(null), []);
  assert.deepEqual(workbench.collectActivityTurns([{ role: 'assistant' }, null]), []);
  assert.equal(workbench.toolDurationMs({ duration_ms: 0 }), 0);
  assert.equal(workbench.toolDurationMs({ duration_ms: 850 }), 850);
  assert.equal(workbench.toolDurationMs({ elapsed_ms: 1250 }), 1250);
  assert.equal(workbench.toolDurationMs({ duration_ms: -1 }), null);
  assert.equal(workbench.toolDurationMs({ duration_ms: 'fast' }), null);
  assert.equal(workbench.toolDurationMs({}), null);
  assert.equal(workbench.toolDurationMs(null), null);
});

check('artifacts keep only successful produced files and merge runs by path', () => {
  assert.equal(typeof workbench.collectArtifacts, 'function');
  assert.equal(typeof workbench.isArtifactToolCall, 'function');
  const tools = [
    { call_id: 'm1', name: 'memory_search', outcome: 'result', summary: '1 memory matches', body: '{"matches":[]}' },
    { call_id: 's1', name: 'load_skill', outcome: 'result', summary: 'Skill loaded: x', body: '{"id":"x"}' },
    { call_id: 'l1', name: 'workspace_list', outcome: 'result', summary: 'Listed', body: '{"entries":1}' },
    { call_id: 'rd1', name: 'workspace_read', outcome: 'result', summary: 'Read a.txt', path: 'a.txt', body: '{"path":"a.txt"}' },
    { call_id: 'q1', name: 'ask_question', outcome: 'result', summary: 'Asked a question.', body: '{"batch_id":"q"}' },
    { call_id: 'mcp1', name: 'mcp/tavily/tavily_search', outcome: 'result', summary: 'Tool completed.', body: '{"results":[]}' },
    { call_id: 'e1', name: 'run_script', outcome: 'error', summary: 'Tool failed: permission_denied', body: 'permission_denied' },
    { call_id: 'e2', name: 'write_file', outcome: 'error', summary: 'Tool failed: permission_denied', path: 'notes/blocked.txt', body: 'permission_denied' },
    { call_id: 'rx', name: 'run_script', outcome: 'result', summary: 'Tool completed.', path: 'scripts/fail.py', exit_code: 1, body: '{"path":"scripts/fail.py","exit_code":1}' },
    { call_id: 'w1', name: 'write_file', outcome: 'result', summary: 'File written: notes/todo.txt', path: 'notes/todo.txt', body: '{"path":"notes/todo.txt","bytes":1}' },
    { call_id: 'r1', name: 'run_script', outcome: 'result', summary: 'Tool completed.', path: 'scripts/demo.py', exit_code: 0, body: '{"path":"scripts/demo.py","exit_code":0}' },
    { call_id: 'w2', name: 'write_file', outcome: 'result', summary: 'File written: notes/todo.txt', path: 'notes/todo.txt', body: '{"path":"notes/todo.txt","bytes":2}' },
    { call_id: 'r2', name: 'run_script', outcome: 'result', summary: 'Tool completed.', path: 'scripts/demo.py', exit_code: 0, body: '{"path":"scripts/demo.py","exit_code":0}' },
    { call_id: 'w3', name: 'write_file', outcome: 'result', summary: 'File written: src/app.js', path: 'src/app.js', body: '{"path":"src/app.js","bytes":3}' },
    { call_id: 'w4', name: 'write_file', outcome: 'result', summary: 'File written: notes/todo.txt', path: 'notes/todo.txt', body: '{"path":"notes/todo.txt","bytes":4}' },
    { call_id: 'ws', name: 'write_file', outcome: 'result', summary: 'File written: scripts/same.py', path: 'scripts/same.py', body: '{"path":"scripts/same.py","bytes":5}' },
    { call_id: 'rs', name: 'run_script', outcome: 'result', summary: 'Tool completed.', path: 'scripts/same.py', exit_code: 0, body: '{"path":"scripts/same.py","exit_code":0}' },
    { call_id: 'call_1', name: 'write_file', outcome: 'result', summary: 'File written: turn/one.txt', path: 'turn/one.txt', body: '{"path":"turn/one.txt","bytes":1}' },
    { call_id: 'call_1', name: 'write_file', outcome: 'result', summary: 'File written: turn/two.txt', path: 'turn/two.txt', body: '{"path":"turn/two.txt","bytes":1}' },
    { call_id: 'legacy', name: 'write_file', outcome: 'result', summary: 'File written: docs/plan.md', body: '{"path":"docs/plan.md","bytes":1}' },
    null,
  ];
  const artifacts = workbench.collectArtifacts(tools);
  assert.deepEqual(
    artifacts.map((artifact) => [artifact.kind, artifact.path, artifact.tool.call_id]),
    [
      ['file', 'turn/two.txt', 'call_1'],
      ['file', 'turn/one.txt', 'call_1'],
      ['file', 'scripts/same.py', 'rs'],
      ['file', 'notes/todo.txt', 'w4'],
      ['file', 'src/app.js', 'w3'],
      ['script', 'scripts/demo.py', 'r2'],
    ],
  );
  const todo = artifacts.find((artifact) => artifact.path === 'notes/todo.txt');
  assert.deepEqual(todo.callIds, ['w1', 'w2', 'w4'], 'merged entries keep every contributing call id');
  const same = artifacts.find((artifact) => artifact.path === 'scripts/same.py');
  assert.deepEqual(same.callIds, ['ws', 'rs'], 'write and run on the same path merge into one file entry');
  assert.equal(same.kind, 'file');
  assert.deepEqual(workbench.collectArtifacts(null), []);
});

check('artifact eligibility is explicit and ignores localized summaries and truncated bodies', () => {
  const call = (overrides) => ({ call_id: 'c', name: 'write_file', outcome: 'result', ...overrides });
  assert.equal(workbench.isArtifactToolCall(call({ path: 'notes/todo.txt' })), true);
  assert.equal(workbench.isArtifactToolCall(call({ path: 'notes/todo.txt', outcome: 'error' })), false);
  assert.equal(workbench.isArtifactToolCall(call({ name: 'run_script', path: 'a.py', exit_code: 0 })), true);
  assert.equal(workbench.isArtifactToolCall(call({ name: 'run_script', path: 'a.py', exit_code: 1 })), false);
  assert.equal(workbench.isArtifactToolCall(call({ name: 'run_script', path: 'a.py' })), false);
  assert.equal(workbench.isArtifactToolCall(call({ name: 'ask_question', path: 'a.txt' })), false);
  assert.equal(workbench.isArtifactToolCall(call({ name: 'mcp/tavily/tavily_search', path: 'a.txt' })), false);
  assert.equal(workbench.isArtifactToolCall(call({ name: 'write_file' })), false);
  assert.equal(workbench.isArtifactToolCall(null), false);

  const artifacts = workbench.collectArtifacts([
    { call_id: 'loc', name: 'write_file', outcome: 'result', path: 'notes/b.txt', summary: '已写入文件：notes/b.txt', body: '{"path":"other.txt","bytes":1}' },
    { call_id: 'raw', name: 'write_file', outcome: 'result', summary: 'File written: docs/plan.md', body: '{"path":"docs/plan.md","bytes":1}' },
    { call_id: 'trunc', name: 'mcp/fetch', outcome: 'result', summary: 'Tool completed.', body: '{"note":"see \\"path\\":\\"/etc/passwd\\"","a":"xxxxxxxx"' },
  ]);
  assert.deepEqual(
    artifacts.map((artifact) => [artifact.kind, artifact.path, artifact.tool.call_id]),
    [['file', 'notes/b.txt', 'loc']],
  );
});

check('context page is unique per pane, persists, and resolves resource aliases', () => {
  assert.equal(CONTEXT_KIND, 'context');
  let state = expandWorkbench(createDockState());
  state = openPage(state, CONTEXT_KIND, { paneId: state.panes[0].id });
  const contextId = state.panes[0].activeTabId;
  assert.equal(state.tabs[contextId].kind, CONTEXT_KIND);
  state = openPage(state, FILES_KIND, { paneId: state.panes[0].id });
  state = openPage(state, CONTEXT_KIND, { paneId: state.panes[0].id });
  assert.equal(
    state.panes[0].tabs.filter((id) => state.tabs[id].kind === CONTEXT_KIND).length,
    1,
  );
  assert.equal(state.panes[0].activeTabId, contextId);
  const restored = hydrateDockState(JSON.parse(JSON.stringify(state)));
  assert.equal(restored.tabs[restored.panes[0].activeTabId].kind, CONTEXT_KIND);
  assert.deepEqual(workbench.resolveResource('soma-resource://context'), {
    type: 'page',
    page: 'context',
  });
  assert.deepEqual(workbench.resolveResource('soma-resource://compaction-summary'), {
    type: 'page',
    page: 'context',
  });
  assert.ok(workbench.WORKBENCH_TABS.some((entry) => entry.kind === 'context'));
});

check('terminal tabs open multiple instances, replace guide, and persist stale ids', () => {
  assert.equal(TERMINAL_KIND, 'terminal');
  const firstId = '019fb000-0000-7000-8000-000000000001';
  const secondId = '019fb000-0000-7000-8000-000000000002';
  let state = expandWorkbench(createDockState());
  const guideId = state.panes[0].tabs[0];
  state = openTerminal(state, firstId, { title: 'Terminal 1', replaceTabId: guideId });
  assert.equal(state.panes[0].tabs.length, 1);
  const firstTab = state.tabs[state.panes[0].activeTabId];
  assert.equal(firstTab.kind, TERMINAL_KIND);
  assert.equal(firstTab.terminalId, firstId);
  assert.equal(firstTab.contentId, `terminal:${firstId}`);
  assert.equal(firstTab.title, 'Terminal 1');
  assert.equal(Object.values(state.tabs).some((tab) => tab.kind === GUIDE_KIND), false);

  state = openTerminal(state, secondId, { title: 'Terminal 2' });
  assert.deepEqual(
    state.panes[0].tabs.map((id) => state.tabs[id].terminalId),
    [firstId, secondId],
  );
  const tabCount = state.panes[0].tabs.length;
  state = openTerminal(state, firstId, { title: 'ignored' });
  assert.equal(state.panes[0].tabs.length, tabCount);
  assert.equal(state.tabs[state.panes[0].activeTabId].terminalId, firstId);
  assert.equal(state.tabs[state.panes[0].activeTabId].title, 'Terminal 1');

  const restored = hydrateDockState(JSON.parse(JSON.stringify(state)));
  assert.deepEqual(
    restored.panes[0].tabs.map((id) => restored.tabs[id].terminalId),
    [firstId, secondId],
  );
  assert.equal(restored.tabs[restored.panes[0].tabs[0]].title, 'Terminal 1');

  const before = JSON.stringify(state);
  assert.equal(JSON.stringify(openTerminal(state, 'bad id')), before);
  const repaired = hydrateDockState({
    version: 2,
    expanded: true,
    tabs: {
      'tab-9': { id: 'tab-9', kind: TERMINAL_KIND, terminalId: 'bad id', title: 'x' },
      'tab-10': { id: 'tab-10', kind: TERMINAL_KIND, terminalId: secondId, title: 'Restored' },
    },
    panes: [{ id: 'pane-1', tabs: ['tab-9', 'tab-10'], activeTabId: 'tab-10' }],
  });
  assert.deepEqual(
    repaired.panes[0].tabs.map((id) => repaired.tabs[id].terminalId),
    [secondId],
  );
  assert.equal(repaired.tabs[repaired.panes[0].tabs[0]].title, 'Restored');
});

check('file open mode keeps text/code in Preview and sends rich media to the native app', () => {
  assert.equal(workbench.fileOpenMode('README.md'), 'preview');
  assert.equal(workbench.fileOpenMode('src/main.rs'), 'preview');
  assert.equal(workbench.fileOpenMode('Makefile'), 'preview');
  assert.equal(workbench.fileOpenMode('notes/todo.txt'), 'preview');
  assert.equal(workbench.fileOpenMode('image.PNG'), 'native');
  assert.equal(workbench.fileOpenMode('photo.jpeg'), 'native');
  assert.equal(workbench.fileOpenMode('report.pdf'), 'native');
  assert.equal(workbench.fileOpenMode('deck.pptx'), 'native');
  assert.equal(workbench.fileOpenMode('sheet.xlsx'), 'native');
  assert.equal(workbench.fileOpenMode('clip.mp4'), 'native');
  assert.equal(workbench.fileOpenMode('archive.zip'), 'native');
});

console.log(`\n${passed} workbench model checks passed`);
