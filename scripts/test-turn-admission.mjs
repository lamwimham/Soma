import assert from 'node:assert/strict';
import { test } from 'node:test';
import { readFileSync } from 'node:fs';
import { runInNewContext } from 'node:vm';

const readUi = (name) => readFileSync(new URL(`../ui/${name}.js`, import.meta.url), 'utf8');
const importUi = (name) => import(`data:text/javascript,${encodeURIComponent(readUi(name))}`);
const [projectModel, sessionState] = await Promise.all([
  importUi('project-model'),
  importUi('session-state'),
]);

// Keep production startTurn with minimal DOM and controlled IPC failures.
const appSource = readUi('app')
  .replace(/^import\s+[\s\S]*?\s+from\s+'[^']+';\s*/gm, '')
  .replace(/\bboot\(\);\s*$/, '');

function node(tag, className = '', textContent = '') {
  const listeners = new Map();
  const element = {
    tag,
    className,
    textContent,
    value: '',
    disabled: false,
    hidden: false,
    title: '',
    scrollTop: 0,
    scrollHeight: 0,
    isConnected: false,
    parent: null,
    children: [],
    dataset: {},
    style: {},
    classList: {
      add() {},
      remove() {},
      toggle() {},
      contains(token) { return String(element.className).split(/\s+/).includes(token); },
    },
    append(...children) {
      for (const child of children) {
        if (child && typeof child === 'object') {
          child.parent = element;
          child.isConnected = true;
        }
        element.children.push(child);
      }
    },
    replaceChildren(...children) {
      element.children = children;
    },
    remove() {
      if (element.parent) {
        element.parent.children = element.parent.children.filter((child) => child !== element);
      }
      element.parent = null;
      element.isConnected = false;
    },
    setAttribute() {},
    addEventListener(type, listener) {
      listeners.set(type, listener);
    },
    click() {
      return listeners.get('click')?.({});
    },
    focus() {},
    querySelector() {
      return null;
    },
    querySelectorAll() {
      return [];
    },
  };
  return element;
}

function collect(root, tokens, matches) {
  for (const child of root.children || []) {
    if (!child || typeof child !== 'object') continue;
    const classes = String(child.className || '').split(/\s+/);
    if (tokens.some((token) => classes.includes(token))) matches.push(child);
    collect(child, tokens, matches);
  }
  return matches;
}

function fixture(invoke) {
  const elements = new Map();
  for (const id of [
    'thread',
    'threadWrap',
    'composerInput',
    'composerForm',
    'sendBtn',
    'providerStatus',
    'providerLabel',
  ]) {
    elements.set(id, node('div'));
  }
  elements.get('threadWrap').scrollHeight = 100;
  const calls = [];
  const document = {
    getElementById: (id) => elements.get(id),
    querySelectorAll: (selector) => {
      const tokens = selector
        .split(',')
        .map((part) => part.trim())
        .filter((part) => part.startsWith('.') && !part.includes(' '))
        .map((part) => part.slice(1));
      if (!tokens.length) return [];
      return collect(elements.get('thread'), tokens, []);
    },
    querySelector: () => null,
    createElement: (tag) => node(tag),
    createTextNode: (text) => ({ textContent: text }),
    body: node('body'),
    documentElement: { lang: '' },
    addEventListener() {},
  };
  const context = {
    ...projectModel,
    ...sessionState,
    window: {
      __TAURI__: {
        core: {
          invoke: (command, args) => {
            calls.push({ command, args });
            return invoke(command, args);
          },
        },
        event: { listen: async () => () => {} },
      },
    },
    document,
    create: node,
    createShell: () => ({ state: {}, useSession() {} }),
    setIcon() {},
    requestAnimationFrame: (callback) => callback(),
    setTimeout,
    clearTimeout,
  };
  const app = runInNewContext(
    `${appSource}\n({ state, sessionStore, startTurn })`,
    context,
  );
  app.state.providerReady = true;
  app.state.messages = {
    'app.title': 'Soma',
    'error.workspace_changed': 'The project or workspace changed before the request started.',
    'ui.conversation.status.thinking': 'Thinking',
    'ui.error.retry_hint': 'Retry hint',
  };
  return { ...app, elements, calls };
}

const workspaceChanged = {
  code: 'workspace_changed',
  message: 'The project or workspace changed before the request started.',
};

function hasClass(root, token) {
  return collect(root, [token], []).length > 0;
}

test('pre-admission workspace drift restores the draft and leaves the previous turn unchanged', async () => {
  const app = fixture(() => Promise.reject(workspaceChanged));
  app.sessionStore.activate({ sessionId: 'session-inbox', projectId: null });
  app.state.turnMeta = { 'turn-1': { status: 'completed' } };
  const turnMeta = JSON.stringify(app.state.turnMeta);

  await app.startTurn({ mode: 'send', text: 'hello' });

  assert.deepEqual(JSON.parse(JSON.stringify(app.calls[0])), {
    command: 'send_message',
    args: { input: 'hello', sessionId: 'session-inbox', inbox: true },
  });
  const thread = app.elements.get('thread');
  assert.equal(app.elements.get('composerInput').value, 'hello');
  assert.equal(app.sessionStore.draft(), 'hello');
  assert.equal(app.state.busy, false);
  assert.equal(app.sessionStore.current().busy, false);
  assert.equal(app.state.workingEl, null);
  assert.equal(JSON.stringify(app.state.turnMeta), turnMeta);
  assert.equal(hasClass(thread, 'turn-optimistic'), false);
  assert.equal(hasClass(thread, 'error-card'), true);
  assert.equal(hasClass(thread, 'retry-btn'), false);
});

test('pre-admission workspace drift carries the explicit project and inbox flag', async () => {
  const app = fixture(() => Promise.reject(workspaceChanged));
  app.sessionStore.activate({ sessionId: 'session-project', projectId: 'project-a' });

  await app.startTurn({ mode: 'send', text: 'hi' });

  assert.deepEqual(JSON.parse(JSON.stringify(app.calls[0])), {
    command: 'send_message',
    args: { input: 'hi', sessionId: 'session-project', projectId: 'project-a', inbox: false },
  });
  assert.equal(app.elements.get('composerInput').value, 'hi');
  assert.equal(app.state.busy, false);
  assert.equal(hasClass(app.elements.get('thread'), 'error-card'), true);
  assert.equal(hasClass(app.elements.get('thread'), 'retry-btn'), false);
});

test('pre-admission workspace drift on retry does not mark the last turn failed or offer retry', async () => {
  const app = fixture(() => Promise.reject(workspaceChanged));
  app.sessionStore.activate({ sessionId: 'session-inbox', projectId: null });
  app.state.turnMeta = { 'turn-1': { status: 'interrupted', durationMs: 500 } };
  const turnMeta = JSON.stringify(app.state.turnMeta);

  await app.startTurn({ mode: 'retry' });

  assert.deepEqual(JSON.parse(JSON.stringify(app.calls[0])), {
    command: 'retry_turn',
    args: { sessionId: 'session-inbox', inbox: true },
  });
  assert.equal(JSON.stringify(app.state.turnMeta), turnMeta);
  assert.equal(app.state.busy, false);
  const thread = app.elements.get('thread');
  assert.equal(hasClass(thread, 'error-card'), true);
  assert.equal(hasClass(thread, 'retry-btn'), false);
});
