import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { setImmediate } from 'node:timers/promises';
import { test } from 'node:test';
import { runInNewContext } from 'node:vm';

const readUi = (name) => readFileSync(new URL(`../ui/${name}.js`, import.meta.url), 'utf8');
const importUi = (name) => import(`data:text/javascript,${encodeURIComponent(readUi(name))}`);
const [projectModel, sessionState] = await Promise.all([
  importUi('project-model'),
  importUi('session-state'),
]);

// Keep the production handlers and Session store, with a small DOM and controlled IPC replies.
const appSource = readUi('app')
  .replace(/^import\s+[\s\S]*?\s+from\s+'[^']+';\s*/gm, '')
  .replace(/\bboot\(\);\s*$/, '');

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((success, failure) => {
    resolve = success;
    reject = failure;
  });
  return { promise, resolve, reject };
}

function node(tag, className = '', textContent = '') {
  const listeners = new Map();
  return {
    tag,
    className,
    textContent,
    value: '',
    children: [],
    classList: { add() {}, remove() {}, toggle() {} },
    append(...children) { this.children.push(...children); },
    replaceChildren(...children) { this.children = children; },
    setAttribute() {},
    addEventListener(type, listener) { listeners.set(type, listener); },
    click() { return listeners.get('click')?.({ stopPropagation() {} }); },
    focus() {},
    querySelector() { return null; },
    querySelectorAll() { return []; },
  };
}

function fixture(invoke) {
  const elements = new Map();
  const layouts = [];
  for (const id of ['projectChip', 'projectChipLabel', 'projectSwitcher', 'projectSwitcherList',
    'projectSearchInput', 'composerInput', 'composerForm', 'thread', 'workspaceToast']) {
    elements.set(id, node('div'));
  }
  const context = {
    ...projectModel,
    ...sessionState,
    window: { __TAURI__: { core: { invoke } } },
    document: { getElementById: (id) => elements.get(id), body: node('body') },
    create: node,
    createShell: () => ({
      state: {},
      useSession(sessionId) { layouts.push(sessionId); },
    }),
    projectConversation: () => [],
    resetConversation() {},
    renderConversation() {},
    collectArtifacts: () => [],
    clearTimeout() {},
    setTimeout() {},
  };
  const app = runInNewContext(`${appSource}\n({ state, openProjectSwitcher, closeProjectSwitcher,
    renderProjectSwitcher, loadProjectOverview, switchProject, createProjectAndSwitch, sessionTarget })`, context);
  return { ...app, elements, layouts };
}

const project = (name) => ({ project_id: name, name, status: 'active' });
const session = (id) => ({ project_id: id, session_id: id ? `session-${id}` : 'inbox' });

test('opening the switcher does not pull focus into the search input', () => {
  const app = fixture(() => []);
  const search = app.elements.get('projectSearchInput');
  let focused = 0;
  search.focus = () => { focused++; };
  search.value = 'stale query';
  app.openProjectSwitcher();
  assert.equal(app.elements.get('projectSwitcher').hidden, false);
  assert.equal(search.value, '');
  assert.equal(focused, 0);
});

test('a delayed session cannot move the reopened menu before the next button click', async () => {
  const pending = deferred();
  const app = fixture((command, args) => {
    if (command !== 'project_session') return [];
    return args.projectId === 'A' ? pending.promise : session(args.projectId);
  });
  app.state.projects = [project('A'), project('B')];
  await app.switchProject('B');
  const earlier = app.switchProject('A');
  app.openProjectSwitcher();
  const button = app.elements.get('projectSwitcherList').children.at(-1).children[0];
  pending.resolve(session('A'));
  await setImmediate();
  assert.deepEqual(app.layouts, ['session-B']);
  assert.equal(app.sessionTarget().projectId, 'B');
  await button.click();
  await earlier;
  assert.deepEqual(app.layouts, ['session-B', 'session-B']);
  assert.equal(app.sessionTarget().projectId, 'B');
  assert.equal(app.elements.get('projectSwitcher').hidden, true);
});

test('dismissing the reopened menu lets a previously selected project finish switching', async () => {
  const pending = deferred();
  const app = fixture((command) => command === 'project_session' ? pending.promise : []);
  app.state.projects = [project('A')];
  const switching = app.switchProject('A');
  app.openProjectSwitcher();
  pending.resolve(session('A'));
  await setImmediate();
  assert.deepEqual(app.layouts, []);
  assert.equal(app.sessionTarget().projectId, null);
  app.closeProjectSwitcher();
  app.openProjectSwitcher();
  await setImmediate();
  assert.deepEqual(app.layouts, []);
  app.closeProjectSwitcher();
  await switching;
  assert.deepEqual(app.layouts, ['session-A']);
  assert.equal(app.sessionTarget().projectId, 'A');
});

test('a single click on a different project with the same name updates the visible selection', async () => {
  const app = fixture((command, args) => command === 'project_session' ? session(args.projectId) : []);
  app.state.projects = ['A', 'B'].map((id) => ({ ...project(id), name: 'New Project' }));
  await app.switchProject('A');
  const label = app.elements.get('projectChipLabel');
  const first = label.textContent;
  app.openProjectSwitcher();
  const rows = app.elements.get('projectSwitcherList').children.filter((row) => row.children.length === 2);
  const [a, b] = rows.map((row) => row.children[0]);
  assert.equal(a.children[0].textContent, first);
  await b.click();
  assert.equal(app.sessionTarget().projectId, 'B');
  assert.equal(label.textContent, b.children[0].textContent);
  assert.notEqual(label.textContent, first);
  assert.equal(app.state.projects[1].name, 'New Project');
});

test('creating a project does not wait for a slow catalog refresh to switch sessions', async () => {
  const refresh = deferred();
  const created = project('B');
  const app = fixture((command, args) => {
    if (command === 'create_project') return created;
    if (command === 'projects_overview') return refresh.promise;
    if (command === 'project_session') return session(args.projectId);
    return [];
  });
  app.state.projects = [project('A')];
  app.openProjectSwitcher();
  const creating = app.createProjectAndSwitch();
  await setImmediate();
  assert.equal(app.sessionTarget().projectId, 'B');
  assert.equal(app.elements.get('projectChipLabel').textContent, 'B');
  refresh.resolve({ projects: [project('A'), created] });
  await creating;
  await setImmediate();
  assert.equal(app.state.projects.length, 2);
});

test('one new project click selects the returned project even if the catalog refresh fails', async () => {
  const created = { ...project('B'), name: 'New Project' };
  let creates = 0;
  const app = fixture((command, args) => {
    if (command === 'create_project') {
      creates++;
      return created;
    }
    if (command === 'projects_overview') throw new Error('offline');
    if (command === 'project_session') return session(args.projectId);
    return [];
  });
  app.state.projects = [{ ...project('A'), name: 'New Project' }];
  await app.switchProject('A');
  app.openProjectSwitcher();
  await app.createProjectAndSwitch();
  assert.equal(creates, 1);
  assert.equal(app.sessionTarget().projectId, 'B');
  assert.equal(app.state.activeProjectId, 'B');
  app.openProjectSwitcher();
  const rows = app.elements.get('projectSwitcherList').children.filter((row) => row.children.length === 2);
  assert.equal(rows.length, 2);
});

test('a catalog refresh leaves the open list and its clickable nodes intact', async () => {
  const refresh = deferred();
  const requested = [];
  const app = fixture((command, args) => {
    if (command === 'projects_overview') return refresh.promise;
    if (command === 'project_session') {
      requested.push(args.projectId);
      return session(args.projectId);
    }
    return [];
  });
  app.state.projects = [project('A'), project('B')];
  app.openProjectSwitcher();
  const list = app.elements.get('projectSwitcherList');
  const firstRows = list.children.slice();
  const button = list.children.at(-1).children[0];
  const loading = app.loadProjectOverview();
  refresh.resolve({ projects: [project('A'), project('B'), project('C')] });
  await loading;
  assert.equal(list.children.length, firstRows.length);
  firstRows.forEach((row, index) => assert.equal(list.children[index], row));
  await button.click();
  assert.deepEqual(requested, ['B']);
  app.openProjectSwitcher();
  assert.equal(list.children.at(-1).children[0].children[0].textContent, 'C');
});

test('an older switch cannot overwrite the latest selection even when it returns last', async () => {
  const pending = deferred();
  const app = fixture((command, args) => {
    if (command === 'project_session') {
      return args.projectId === 'A' ? pending.promise : session(args.projectId);
    }
    return [];
  });
  app.state.projects = [project('A'), project('B')];
  const earlier = app.switchProject('A');
  await app.switchProject('B');
  pending.resolve(session('A'));
  await earlier;
  assert.equal(app.sessionTarget().projectId, 'B');
  assert.equal(app.elements.get('projectChipLabel').textContent, 'B');
});

test('an older failure is silent and a current failure keeps the active project', async () => {
  const pending = deferred();
  const app = fixture((command, args) => {
    if (command !== 'project_session') return [];
    if (args.projectId === 'A') return pending.promise;
    if (args.projectId === 'C') throw new Error('current failure');
    return session(args.projectId);
  });
  const earlier = app.switchProject('A');
  await app.switchProject('B');
  pending.reject(new Error('stale failure'));
  await earlier;
  const toast = app.elements.get('workspaceToast');
  assert.equal(toast.textContent, '');
  await app.switchProject('C');
  assert.equal(app.sessionTarget().projectId, 'B');
  assert.equal(toast.textContent, 'current failure');
});

test('an earlier visit to the same project cannot replace the current history', async () => {
  const pending = deferred();
  const readingHistory = deferred();
  let reads = 0;
  const app = fixture((command, args) => {
    if (command === 'project_session') return session(args.projectId);
    if (command !== 'history' || args.projectId !== 'A') return [];
    if (++reads === 1) {
      readingHistory.resolve();
      return pending.promise;
    }
    return ['current history'];
  });
  const firstVisit = app.switchProject('A');
  await readingHistory.promise;
  await app.switchProject(null);
  assert.equal(app.sessionTarget().sessionId, 'inbox');
  await app.switchProject('A');
  pending.resolve(['stale history']);
  await firstVisit;
  assert.equal(app.state.serverMessages[0], 'current history');
});
