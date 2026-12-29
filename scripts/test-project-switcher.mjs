import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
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
    createShell: () => ({ state: {}, useSession() {} }),
    projectConversation: () => [],
    resetConversation() {},
    renderConversation() {},
    collectArtifacts: () => [],
    clearTimeout() {},
    setTimeout() {},
  };
  const app = runInNewContext(`${appSource}\n({ state, openProjectSwitcher, closeProjectSwitcher,
    renderProjectSwitcher, loadProjectOverview, switchProject, sessionTarget })`, context);
  return { ...app, elements };
}

const project = (name) => ({ project_id: name, name, status: 'active' });
const session = (id) => ({ project_id: id, session_id: id ? `session-${id}` : 'inbox' });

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
