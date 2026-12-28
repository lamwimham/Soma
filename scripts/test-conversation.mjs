// Deterministic checks for structured turn, reasoning, and tool process rendering.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const root = new URL('../', import.meta.url);
const read = (path) => readFileSync(new URL(path, root), 'utf8');
const moduleUrl = (source) =>
  `data:text/javascript;base64,${Buffer.from(source).toString('base64')}`;

const iconsUrl = moduleUrl(read('ui/icons.js'));
const domUrl = moduleUrl(read('ui/dom.js').replace("'./icons.js'", JSON.stringify(iconsUrl)));
const markedUrl = moduleUrl(read('ui/vendor/marked.esm.js'));
const markdownUrl = moduleUrl(
  read('ui/markdown.js').replace("'./vendor/marked.esm.js'", JSON.stringify(markedUrl)),
);
const conversationSource = read('ui/conversation.js')
  .replace("'./dom.js'", JSON.stringify(domUrl))
  .replace("'./markdown.js'", JSON.stringify(markdownUrl));
const conversation = await import(moduleUrl(conversationSource));
const model = await import(moduleUrl(read('ui/conversation-model.js')));

const markdownLabels = {
  code: 'Code',
  copy: 'Copy',
  copied: 'Copied',
  copyFailed: 'Copy failed',
  copyCodeAria: 'Copy code block',
  copyLinkAria: 'Copy link',
  tableAria: 'Table',
  image: 'Image',
  imageAlt: (alt) => `Image: ${alt}`,
  taskDone: 'Completed task',
  taskTodo: 'Incomplete task',
};
const labels = {
  worked: 'Worked',
  working: 'Working…',
  workedFor: (duration) => `Worked for ${duration}`,
  callCount: (count) => `${count} tool call${count === 1 ? '' : 's'}`,
  showProcess: 'Show work details',
  hideProcess: 'Hide work details',
  thinking: 'Thinking',
  thought: 'Thought',
  thoughtFor: (duration) => `Thought for ${duration}`,
  reasoningDetails: 'Reasoning details',
  toolDetails: 'Tool details',
  toolPreparing: 'Preparing',
  toolRunning: 'Running',
  toolOk: 'Done',
  toolStopped: 'Stopped',
  outcomeResult: 'Result',
  outcomeError: 'Error',
  noOutput: 'No output recorded.',
  openFile: 'Open file',
  formatDuration: (ms) => (ms < 1000 ? `${Math.round(ms)} ms` : `${(ms / 1000).toFixed(1)}s`),
  turnLabel: (index) => `Turn ${index}`,
  toolTitle: (name) =>
    ({
      write_file: 'Write file',
      run_script: 'Run script',
      memory_search: 'Search memory',
      load_skill: 'Load skill',
    })[name] || name,
};

function createFakeDocument() {
  const toDataAttribute = (prop) =>
    `data-${String(prop).replace(/[A-Z]/g, (match) => `-${match.toLowerCase()}`)}`;
  const matches = (node, selector) => {
    if (!node || !node.tagName || typeof selector !== 'string') return false;
    if (selector.startsWith('.')) {
      return selector
        .slice(1)
        .split('.')
        .every((name) => node.classList.contains(name));
    }
    return node.tagName === selector.toLowerCase();
  };
  class FakeNode {
    constructor(tag, text) {
      this.tagName = tag ? tag.toLowerCase() : null;
      this.text = text;
      this._children = [];
      this.attributes = {};
      this.listeners = {};
      this.parentNode = null;
      this.innerHTML = '';
      this.classList = {
        _list: () =>
          new Set(
            String(this.attributes.class || '')
              .split(/\s+/)
              .filter(Boolean),
          ),
        _write: (set) => {
          this.attributes.class = Array.from(set).join(' ');
        },
        add: (...names) => {
          const set = this.classList._list();
          names.forEach((name) => set.add(name));
          this.classList._write(set);
        },
        remove: (...names) => {
          const set = this.classList._list();
          names.forEach((name) => set.delete(name));
          this.classList._write(set);
        },
        contains: (name) => this.classList._list().has(name),
        toggle: (name, force) => {
          const set = this.classList._list();
          const next = force === undefined ? !set.has(name) : !!force;
          if (next) set.add(name);
          else set.delete(name);
          this.classList._write(set);
          return next;
        },
      };
      const self = this;
      this.dataset = new Proxy(
        {},
        {
          get(_, prop) {
            return self.attributes[toDataAttribute(prop)];
          },
          set(_, prop, value) {
            self.attributes[toDataAttribute(prop)] = String(value);
            return true;
          },
        },
      );
    }

    appendChild(child) {
      if (child.parentNode) child.parentNode.removeChild(child);
      child.parentNode = this;
      this._children.push(child);
      return child;
    }

    insertBefore(child, reference) {
      if (child === reference) return child;
      if (child.parentNode) child.parentNode.removeChild(child);
      if (!reference) return this.appendChild(child);
      const index = this._children.indexOf(reference);
      if (index < 0) throw new Error('reference node is not a child');
      child.parentNode = this;
      this._children.splice(index, 0, child);
      return child;
    }

    removeChild(child) {
      const index = this._children.indexOf(child);
      if (index < 0) throw new Error('node is not a child');
      this._children.splice(index, 1);
      child.parentNode = null;
      return child;
    }

    remove() {
      if (this.parentNode) this.parentNode.removeChild(this);
    }

    get childNodes() {
      return this._children;
    }

    get children() {
      return this._children;
    }

    get firstChild() {
      return this._children[0] || null;
    }

    get lastChild() {
      return this._children[this._children.length - 1] || null;
    }

    get nextSibling() {
      if (!this.parentNode) return null;
      const index = this.parentNode._children.indexOf(this);
      return this.parentNode._children[index + 1] || null;
    }

    set className(value) {
      this.attributes.class = String(value);
    }

    get className() {
      return this.attributes.class || '';
    }

    set textContent(value) {
      this._children = [];
      if (value !== undefined && value !== null && String(value) !== '') {
        this.appendChild(this.ownerDocument.createTextNode(String(value)));
      }
    }

    get textContent() {
      return this._children.map((child) => child.textContent).join('');
    }

    setAttribute(name, value) {
      this.attributes[name] = String(value);
    }

    getAttribute(name) {
      return Object.prototype.hasOwnProperty.call(this.attributes, name)
        ? this.attributes[name]
        : null;
    }

    removeAttribute(name) {
      delete this.attributes[name];
    }

    hasAttribute(name) {
      return Object.prototype.hasOwnProperty.call(this.attributes, name);
    }

    get hidden() {
      return this.hasAttribute('hidden');
    }

    set hidden(value) {
      if (value) this.setAttribute('hidden', '');
      else this.removeAttribute('hidden');
    }

    get disabled() {
      return this.hasAttribute('disabled');
    }

    set disabled(value) {
      if (value) this.setAttribute('disabled', '');
      else this.removeAttribute('disabled');
    }

    get checked() {
      return this.hasAttribute('checked');
    }

    set checked(value) {
      if (value) this.setAttribute('checked', '');
      else this.removeAttribute('checked');
    }

    get type() {
      return this.attributes.type || '';
    }

    set type(value) {
      this.attributes.type = String(value);
    }

    get title() {
      return this.attributes.title || '';
    }

    set title(value) {
      this.attributes.title = String(value);
    }

    get id() {
      return this.attributes.id || '';
    }

    set id(value) {
      this.attributes.id = String(value);
    }

    addEventListener(type, handler) {
      if (!this.listeners[type]) this.listeners[type] = [];
      this.listeners[type].push(handler);
    }

    click() {
      const event = {
        target: this,
        stopped: false,
        stopPropagation() {
          this.stopped = true;
        },
        preventDefault() {},
      };
      for (const handler of this.listeners.click || []) handler(event);
    }

    closest(selector) {
      let node = this;
      while (node) {
        if (matches(node, selector)) return node;
        node = node.parentNode;
      }
      return null;
    }

    querySelectorAll(selector) {
      const found = [];
      const visit = (node) => {
        for (const child of node._children || []) {
          if (matches(child, selector)) found.push(child);
          visit(child);
        }
      };
      visit(this);
      return found;
    }

    querySelector(selector) {
      return this.querySelectorAll(selector)[0] || null;
    }
  }

  const document = {
    body: null,
    createElement(tag) {
      const node = new FakeNode(tag);
      node.ownerDocument = document;
      return node;
    },
    createTextNode(text) {
      const node = new FakeNode(null, String(text));
      node.ownerDocument = document;
      Object.defineProperty(node, 'textContent', {
        get() {
          return this.text;
        },
        set(value) {
          this.text = String(value);
        },
      });
      return node;
    },
  };
  document.body = document.createElement('body');
  return document;
}

function renderTurns(messages, options = {}) {
  const document = createFakeDocument();
  const container = document.createElement('div');
  const turns = model.projectConversation(messages, {
    turnMeta: options.turnMeta || {},
  });
  const opened = [];
  conversation.renderConversation(container, turns, {
    document,
    labels,
    markdownLabels,
    actions: {
      openFile: (path) => opened.push(path),
    },
  });
  return { document, container, turns, opened };
}

function baseMessages(extraAssistant = {}) {
  return [
    {
      message_id: 1,
      role: 'user',
      text: 'update the todo and run the script',
      created_at: '2026-12-28T09:00:00.000Z',
    },
    {
      message_id: 2,
      role: 'assistant',
      text: 'Final **answer**',
      blocks: [
        { kind: 'reasoning', text: 'Check the todo first.\nSecond line' },
        { kind: 'text', text: 'Intermediate **note**' },
        { kind: 'tool_call', call_id: 'c1' },
        { kind: 'tool_call', call_id: 'c2' },
        { kind: 'tool_call', call_id: 'c3' },
        { kind: 'text', text: 'Final **answer**' },
      ],
      tool_calls: [
        {
          call_id: 'c1',
          name: 'write_file',
          outcome: 'result',
          summary: 'File written: notes/todo.txt',
          body: '{"path":"notes/todo.txt","bytes":3}',
          duration_ms: 45,
        },
        {
          call_id: 'c2',
          name: 'run_script',
          outcome: 'error',
          summary: 'Tool failed: timeout',
          body: 'timeout',
          duration_ms: 850,
        },
        {
          call_id: 'c3',
          name: 'memory_search',
          outcome: 'result',
          summary: '1 memory matches',
          body: null,
        },
      ],
      ...extraAssistant,
      created_at: '2026-12-28T09:00:02.000Z',
    },
  ];
}

let passed = 0;
function check(name, fn) {
  fn();
  passed += 1;
  console.log(`ok ${passed} - ${name}`);
}

check('renders a completed turn folded with visible answer and expandable process rows', () => {
  const { container, opened } = renderTurns(baseMessages());
  const turn = container.querySelector('.conversation-turn');
  assert.ok(turn);
  assert.equal(turn.dataset.turnId, 'turn-1');
  assert.equal(turn.getAttribute('aria-label'), 'Turn 1');
  const userRow = turn.querySelector('.msg.user');
  assert.equal(userRow.dataset.messageId, '1');
  assert.equal(userRow.textContent, 'update the todo and run the script');

  const toggle = turn.querySelector('.turn-process-toggle');
  assert.ok(toggle);
  assert.equal(toggle.getAttribute('aria-expanded'), 'false');
  assert.equal(toggle.title, 'Show work details');
  assert.ok(toggle.querySelector('.turn-process-label').textContent.includes('Worked for 2.0s'));
  assert.ok(toggle.querySelector('.turn-process-label').textContent.includes('3 tool calls'));
  const process = turn.querySelector('.turn-step-process');
  assert.equal(toggle.getAttribute('aria-controls'), process.id);
  assert.equal(process.hidden, true);
  assert.equal(turn.classList.contains('is-folded'), true);
  assert.equal(turn.querySelector('.turn-step').dataset.messageId, '2');

  const answer = turn.querySelector('.turn-answer');
  assert.ok(answer);
  assert.equal(answer.querySelector('strong').textContent, 'answer');
  assert.equal(process.querySelector('strong').textContent, 'note');

  const reasoning = process.querySelector('.reasoning-row');
  assert.equal(reasoning.dataset.state, 'done');
  const reasoningToggle = reasoning.querySelector('.reasoning-toggle');
  assert.equal(reasoningToggle.getAttribute('aria-expanded'), 'false');
  assert.equal(reasoning.querySelector('.reasoning-title').textContent, 'Thought');
  assert.equal(reasoning.querySelector('.reasoning-preview').textContent, 'Check the todo first.');
  const reasoningBody = reasoning.querySelector('.reasoning-body');
  assert.equal(reasoningToggle.getAttribute('aria-controls'), reasoningBody.id);
  assert.equal(reasoningBody.hidden, true);
  assert.equal(reasoningBody.children.length, 0, 'reasoning Markdown is mounted lazily');

  const toolRows = process.querySelectorAll('.tool-row');
  assert.equal(toolRows.length, 3);
  const okRow = toolRows[0];
  assert.equal(okRow.dataset.state, 'ok');
  const okToggle = okRow.querySelector('.tool-line');
  assert.equal(okToggle.dataset.callId, 'c1');
  assert.equal(okToggle.getAttribute('aria-expanded'), 'false');
  assert.equal(okToggle.querySelector('.tool-row-title').textContent, 'Write file');
  assert.equal(okToggle.querySelector('.tool-row-summary').textContent, 'File written: notes/todo.txt');
  assert.equal(okToggle.querySelector('.tool-duration').textContent, '45 ms');
  assert.ok(okToggle.querySelector('.visually-hidden').textContent.includes('Done'));
  const openButton = okRow.querySelector('.tool-row-open');
  assert.ok(openButton);
  assert.equal(openButton.getAttribute('aria-label'), 'Open file');
  openButton.click();
  assert.deepEqual(opened, ['notes/todo.txt']);

  const errorRow = toolRows[1];
  assert.equal(errorRow.dataset.state, 'error');
  assert.equal(errorRow.querySelector('.tool-state-badge').textContent, 'Error');
  assert.equal(errorRow.querySelector('.tool-duration').textContent, '850 ms');
  assert.equal(errorRow.querySelector('.tool-row-open'), null);

  const emptyRow = toolRows[2];
  const emptyToggle = emptyRow.querySelector('.tool-line');
  const emptyDetail = emptyRow.querySelector('.tool-row-detail');
  assert.equal(emptyDetail.hidden, true);
  emptyToggle.click();
  assert.equal(emptyToggle.getAttribute('aria-expanded'), 'true');
  assert.equal(emptyDetail.hidden, false);
  assert.equal(emptyDetail.querySelector('.tool-row-detail-empty').textContent, 'No output recorded.');

  toggle.click();
  assert.equal(toggle.getAttribute('aria-expanded'), 'true');
  assert.equal(toggle.title, 'Hide work details');
  assert.equal(process.hidden, false);
  assert.equal(turn.classList.contains('is-folded'), false);

  reasoningToggle.click();
  assert.equal(reasoningToggle.getAttribute('aria-expanded'), 'true');
  assert.equal(reasoningBody.hidden, false);
  assert.ok(reasoningBody.querySelector('p').textContent.includes('Check the todo first.'));
  assert.ok(reasoningBody.querySelector('br'));

  const firstToolToggle = toolRows[0].querySelector('.tool-line');
  const firstToolDetail = toolRows[0].querySelector('.tool-row-detail');
  assert.equal(firstToolToggle.getAttribute('aria-controls'), firstToolDetail.id);
  firstToolToggle.click();
  assert.equal(firstToolToggle.getAttribute('aria-expanded'), 'true');
  assert.equal(firstToolDetail.hidden, false);
  assert.ok(firstToolDetail.querySelector('pre').textContent.includes('"path": "notes/todo.txt"'));

  reasoningToggle.click();
  assert.equal(reasoningToggle.getAttribute('aria-expanded'), 'false');
  assert.equal(reasoningBody.hidden, true);
  toggle.click();
  assert.equal(toggle.getAttribute('aria-expanded'), 'false');
  assert.equal(process.hidden, true);

});

check('auto-expands failed turns and renders running reasoning previews', () => {
  const messages = [
    {
      message_id: 10,
      role: 'user',
      text: 'try again',
      created_at: '2026-12-28T10:00:00.000Z',
    },
    {
      message_id: 11,
      role: 'assistant',
      blocks: [
        { kind: 'reasoning', text: 'Still thinking through the problem.', state: 'running' },
        { kind: 'tool_call', call_id: 'c1' },
        { kind: 'text', text: 'Partial answer' },
      ],
      tool_calls: [
        {
          call_id: 'c1',
          name: 'run_script',
          outcome: 'result',
          summary: 'still running',
          state: 'running',
        },
      ],
      created_at: '2026-12-28T10:00:01.000Z',
    },
  ];
  const { container } = renderTurns(messages, {
    turnMeta: { 'turn-10': { status: 'failed', durationMs: 1000 } },
  });
  const turn = container.querySelector('.conversation-turn');
  assert.equal(turn.dataset.status, 'failed');
  const toggle = turn.querySelector('.turn-process-toggle');
  assert.equal(toggle.getAttribute('aria-expanded'), 'true');
  assert.equal(turn.querySelector('.turn-step-process').hidden, false);
  assert.equal(turn.classList.contains('is-folded'), false);

  const reasoning = turn.querySelector('.reasoning-row');
  assert.equal(reasoning.dataset.state, 'running');
  assert.equal(reasoning.querySelector('.reasoning-title').textContent, 'Thinking');
  assert.equal(reasoning.querySelector('.reasoning-preview').dataset.streaming, 'true');
  const toolRow = turn.querySelector('.tool-row');
  assert.equal(toolRow.dataset.state, 'running');
  assert.equal(toolRow.querySelector('.tool-state-badge').textContent, 'Running');
  assert.equal(toolRow.querySelector('.tool-row-open'), null);

  const processOnly = renderTurns([
    {
      message_id: 12,
      role: 'user',
      text: 'only tools',
      created_at: '2026-12-28T10:00:00.000Z',
    },
    {
      message_id: 13,
      role: 'assistant',
      blocks: [{ kind: 'tool_call', call_id: 'c1' }],
      tool_calls: [
        { call_id: 'c1', name: 'run_script', outcome: 'result', summary: 'ran' },
      ],
    },
  ]);
  const onlyTurn = processOnly.container.querySelector('.conversation-turn');
  assert.equal(onlyTurn.querySelector('.turn-process-toggle'), null);
  assert.equal(onlyTurn.querySelector('.turn-step-process').hidden, false);
  assert.equal(onlyTurn.querySelector('.tool-line').dataset.callId, 'c1');
});

check('reuses unchanged turn DOM and preserves disclosure state across updates', () => {
  const document = createFakeDocument();
  const container = document.createElement('div');
  const options = { document, labels, markdownLabels, actions: { openFile: () => {} } };
  const firstTurns = model.projectConversation(baseMessages());
  conversation.renderConversation(container, firstTurns, options);
  const turnEl = container.querySelector('.conversation-turn');
  const reasoningToggle = turnEl.querySelector('.reasoning-toggle');
  const toolToggle = turnEl.querySelector('.tool-line');
  const turnToggle = turnEl.querySelector('.turn-process-toggle');
  turnToggle.click();
  reasoningToggle.click();
  toolToggle.click();

  conversation.renderConversation(container, firstTurns, options);
  assert.equal(container.querySelector('.conversation-turn'), turnEl, 'unchanged turn DOM is reused');
  assert.equal(turnEl.querySelector('.turn-process-toggle').getAttribute('aria-expanded'), 'true');
  assert.equal(turnEl.querySelector('.reasoning-body').hidden, false);
  assert.equal(turnEl.querySelector('.tool-row-detail').hidden, false);

  const updatedTurns = model.projectConversation([
    baseMessages()[0],
    {
      ...baseMessages()[1],
      blocks: [
        { kind: 'reasoning', text: 'Check the todo first.\nSecond line' },
        { kind: 'text', text: 'Intermediate **note**' },
        { kind: 'tool_call', call_id: 'c1' },
        { kind: 'tool_call', call_id: 'c2' },
        { kind: 'tool_call', call_id: 'c3' },
        { kind: 'text', text: 'Updated final answer' },
      ],
    },
  ]);
  conversation.renderConversation(container, updatedTurns, options);
  const updatedEl = container.querySelector('.conversation-turn');
  assert.notEqual(updatedEl, turnEl, 'changed turn is rebuilt');
  assert.equal(updatedEl.querySelector('.turn-process-toggle').getAttribute('aria-expanded'), 'true');
  assert.equal(updatedEl.querySelector('.reasoning-body').hidden, false);
  assert.ok(updatedEl.querySelector('.reasoning-body').querySelector('p'));
  assert.equal(updatedEl.querySelector('.tool-row-detail').hidden, false);
  assert.ok(updatedEl.querySelector('.turn-answer').textContent.includes('Updated final answer'));

  conversation.resetConversation(container);
  assert.equal(container.querySelectorAll('.conversation-turn').length, 0);
  conversation.renderConversation(container, updatedTurns, options);
  assert.equal(container.querySelectorAll('.conversation-turn').length, 1);
  const resetEl = container.querySelector('.conversation-turn');
  assert.equal(resetEl.querySelector('.turn-process-toggle').getAttribute('aria-expanded'), 'false');
  assert.equal(resetEl.querySelector('.reasoning-body').hidden, true);
  assert.equal(resetEl.querySelector('.tool-row-detail').hidden, true);
});

check('reveals a tool row inside a folded turn for Activity locate', () => {
  const { container } = renderTurns(baseMessages());
  const line = conversation.revealConversationTool(container, 'c1');
  assert.ok(line);
  assert.equal(line.dataset.callId, 'c1');
  const turn = container.querySelector('.conversation-turn');
  assert.equal(turn.querySelector('.turn-process-toggle').getAttribute('aria-expanded'), 'true');
  assert.equal(turn.querySelector('.turn-step-process').hidden, false);
  assert.equal(conversation.revealConversationTool(container, 'missing'), null);
  assert.equal(container.querySelectorAll('.conversation-turn').length, 1);
});

check('streams live reasoning and tool lifecycle rows in place', () => {
  const document = createFakeDocument();
  const live = conversation.createLiveProcess({
    document,
    labels,
    markdownLabels,
    actions: { openFile: () => {} },
  });
  const root = live.element;
  live.reasoningDelta('Planning ');
  live.reasoningDelta('the step.');
  let reasoningRows = root.querySelectorAll('.reasoning-row');
  assert.equal(reasoningRows.length, 1);
  assert.equal(reasoningRows[0].dataset.state, 'running');
  assert.equal(reasoningRows[0].querySelector('.reasoning-title').textContent, 'Thinking');
  assert.equal(reasoningRows[0].querySelector('.reasoning-preview').textContent, 'Planning the step.');
  assert.equal(reasoningRows[0].querySelector('.reasoning-preview').dataset.streaming, 'true');
  assert.equal(root.querySelectorAll('.tool-row').length, 0);

  live.toolStarted('call_1', 'run_script');
  reasoningRows = root.querySelectorAll('.reasoning-row');
  assert.equal(reasoningRows.length, 1);
  assert.equal(reasoningRows[0].dataset.state, 'done');
  assert.equal(reasoningRows[0].querySelector('.reasoning-title').textContent, 'Thought');
  assert.equal(reasoningRows[0].querySelector('.reasoning-preview').dataset.streaming, undefined);
  let toolRows = root.querySelectorAll('.tool-row');
  assert.equal(toolRows.length, 1);
  assert.equal(toolRows[0].dataset.state, 'running');
  assert.equal(toolRows[0].dataset.callId, 'call_1');
  assert.equal(toolRows[0].querySelector('.tool-row-title').textContent, 'Run script');
  assert.equal(toolRows[0].querySelector('.tool-state-badge').textContent, 'Running');
  assert.equal(toolRows[0].querySelector('.tool-row-summary'), null);
  const runningRow = toolRows[0];

  live.toolFinished({
    call_id: 'call_1',
    name: 'run_script',
    state: 'ok',
    outcome: 'result',
    summary: 'Tool completed.',
    duration_ms: 320,
  });
  toolRows = root.querySelectorAll('.tool-row');
  assert.equal(toolRows.length, 1);
  assert.notEqual(toolRows[0], runningRow, 'finished event updates the same row slot');
  assert.equal(toolRows[0].dataset.state, 'ok');
  assert.equal(toolRows[0].querySelector('.tool-row-summary').textContent, 'Tool completed.');
  assert.equal(toolRows[0].querySelector('.tool-duration').textContent, '320 ms');
  assert.equal(toolRows[0].querySelector('.tool-line').dataset.callId, 'call_1');
  assert.equal(toolRows[0].querySelector('.tool-row-open'), null, 'live rows do not synthesize file paths');

  live.beginRound();
  reasoningRows = root.querySelectorAll('.reasoning-row');
  assert.equal(reasoningRows.length, 1);
  assert.equal(reasoningRows[0].dataset.state, 'done');
  assert.equal(reasoningRows[0].querySelector('.reasoning-title').textContent, 'Thought');
  assert.equal(reasoningRows[0].querySelector('.reasoning-preview').dataset.streaming, undefined);
  assert.equal(root.children[0], reasoningRows[0], 'settled reasoning remains before tool rows');

  live.reasoningDelta('Second thought.');
  live.toolStarted('call_2', 'write_file');
  live.toolFinished({
    call_id: 'call_2',
    name: 'write_file',
    state: 'error',
    outcome: 'error',
    summary: 'Tool failed: denied',
    duration_ms: 15,
  });
  reasoningRows = root.querySelectorAll('.reasoning-row');
  toolRows = root.querySelectorAll('.tool-row');
  assert.equal(reasoningRows.length, 2);
  assert.equal(toolRows.length, 2);
  assert.deepEqual(
    root.children.map((node) => node.className.split(' ')[0]),
    ['reasoning-row', 'tool-row', 'reasoning-row', 'tool-row'],
  );
  assert.equal(reasoningRows[1].dataset.state, 'done');
  assert.equal(toolRows[1].dataset.state, 'error');
  assert.equal(toolRows[1].querySelector('.tool-state-badge').textContent, 'Error');

  live.clear();
  assert.equal(root.children.length, 0);
});

check('keeps process text in event order and supports ending reasoning before tools', () => {
  const document = createFakeDocument();
  const live = conversation.createLiveProcess({
    document,
    labels,
    markdownLabels,
    actions: { openFile: () => {} },
  });
  const root = live.element;
  live.reasoningDelta('Plan the edit.');
  live.endReasoning();
  live.addProcessText('');
  live.addProcessText('   ');
  live.addProcessText('Checking **files**.');
  live.toolStarted('call_1', 'write_file');
  live.toolFinished({
    call_id: 'call_1',
    name: 'write_file',
    state: 'ok',
    outcome: 'result',
    summary: 'File written: notes/todo.txt',
    duration_ms: 12,
  });

  assert.deepEqual(
    root.children.map((node) => node.className.split(' ')[0]),
    ['reasoning-row', 'turn-process-text', 'tool-row'],
  );
  const reasoning = root.querySelector('.reasoning-row');
  assert.equal(reasoning.dataset.state, 'done');
  const processText = root.querySelector('.turn-process-text');
  assert.ok(processText.classList.contains('answer-text'));
  assert.ok(processText.classList.contains('markdown-body'));
  assert.ok(processText.textContent.includes('Checking files.'));
  assert.ok(processText.querySelector('strong'));

  live.reasoningDelta('Follow-up thought.');
  assert.deepEqual(
    root.children.map((node) => node.className.split(' ')[0]),
    ['reasoning-row', 'turn-process-text', 'tool-row', 'reasoning-row'],
    'a later reasoning segment appends after earlier process rows',
  );
  assert.equal(root.querySelectorAll('.reasoning-row')[1].dataset.state, 'running');
});

console.log(`\n${passed} conversation rendering checks passed`);
