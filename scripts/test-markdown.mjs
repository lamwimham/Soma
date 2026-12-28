// Deterministic safety and streaming checks for the conversation Markdown renderer.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const root = new URL('../', import.meta.url);
const read = (path) => readFileSync(new URL(path, root), 'utf8');

const markedSource = read('ui/vendor/marked.esm.js');
const markedUrl = `data:text/javascript;base64,${Buffer.from(markedSource).toString('base64')}`;
const markdownRaw = read('ui/markdown.js');
const markdownSource = markdownRaw.replace(
  "'./vendor/marked.esm.js'",
  JSON.stringify(markedUrl),
);
const markdown = await import(
  `data:text/javascript;base64,${Buffer.from(markdownSource).toString('base64')}`
);

const labels = {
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

function createFakeDocument() {
  class FakeNode {
    constructor(tag, text) {
      this.tagName = tag ? tag.toLowerCase() : null;
      this.text = text;
      this._children = [];
      this.attributes = {};
      this.listeners = {};
      this.parent = null;
    }

    appendChild(child) {
      child.parent = this;
      this._children.push(child);
      return child;
    }

    removeChild(child) {
      const index = this._children.indexOf(child);
      if (index < 0) throw new Error('node is not a child');
      this._children.splice(index, 1);
      child.parent = null;
      return child;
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

    set className(value) {
      this.attributes.class = String(value);
    }

    get className() {
      return this.attributes.class || '';
    }

    set textContent(value) {
      this._children = [];
      if (value !== undefined && value !== null && String(value) !== '') {
        this.appendChild(document.createTextNode(String(value)));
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

    addEventListener(type, handler) {
      if (!this.listeners[type]) this.listeners[type] = [];
      this.listeners[type].push(handler);
    }
  }

  const document = {
    body: null,
    createElement(tag) {
      return new FakeNode(tag);
    },
    createTextNode(text) {
      const node = new FakeNode(null, String(text));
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

function escapeHtml(value) {
  return String(value)
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;');
}

function serialize(node) {
  if (!node.tagName) return escapeHtml(node.text || '');
  const attrs = Object.entries(node.attributes)
    .map(([name, value]) => ` ${name}="${escapeHtml(value)}"`)
    .join('');
  const flags = `${node.disabled ? ' disabled' : ''}${node.checked ? ' checked' : ''}`;
  return `<${node.tagName}${attrs}${flags}>${node.childNodes.map(serialize).join('')}</${node.tagName}>`;
}

function walk(node, visit) {
  visit(node);
  for (const child of node.childNodes || []) walk(child, visit);
}

function findAll(node, predicate) {
  const found = [];
  walk(node, (entry) => {
    if (entry.tagName && predicate(entry)) found.push(entry);
  });
  return found;
}

function render(source, options = {}) {
  const document = createFakeDocument();
  const root = markdown.renderMarkdown(source, { document, labels, ...options });
  return { document, root, html: serialize(root) };
}

let passed = 0;
function check(name, fn) {
  fn();
  passed += 1;
  console.log(`ok ${passed} - ${name}`);
}

check('renders the supported GFM block and inline subset as allowlisted DOM', () => {
  const { root, html } = render(
    [
      '# Title',
      '',
      '## Subtitle',
      '',
      'Paragraph with **bold**, *em*, ~~del~~, `code`, and [docs](https://example.com/docs).',
      '',
      'Line one',
      'Line two',
      '',
      '- item one',
      '- item two',
      '',
      '- [x] done',
      '- [ ] todo',
      '',
      '3. third',
      '4. fourth',
      '',
      '> quote',
      '>',
      '> second',
      '',
      '```js',
      'const x = "<tag>";',
      '```',
      '',
      '    indented',
      '',
      '---',
      '',
      '| Name | Value |',
      '| :--- | ---: |',
      '| **A** | `1` |',
    ].join('\n'),
  );
  assert.equal(root.className, 'markdown-body');
  assert.equal(findAll(root, (n) => n.tagName === 'h1')[0].textContent, 'Title');
  assert.equal(findAll(root, (n) => n.tagName === 'h2')[0].textContent, 'Subtitle');
  const paragraphs = findAll(root, (n) => n.tagName === 'p');
  assert.ok(paragraphs.some((p) => p.textContent.includes('Paragraph with')));
  const strongs = findAll(root, (n) => n.tagName === 'strong');
  assert.ok(strongs.some((s) => s.textContent === 'bold'));
  assert.ok(findAll(root, (n) => n.tagName === 'em').some((e) => e.textContent === 'em'));
  assert.ok(findAll(root, (n) => n.tagName === 'del').some((d) => d.textContent === 'del'));
  assert.ok(findAll(root, (n) => n.tagName === 'code').some((c) => c.className.includes('md-inline-code') && c.textContent === 'code'));
  assert.ok(findAll(root, (n) => n.tagName === 'br').length >= 1, 'single line breaks render as br');
  assert.ok(findAll(root, (n) => n.tagName === 'strong').some((s) => s.textContent === 'A'));

  const checkboxes = findAll(root, (n) => n.tagName === 'input' && n.getAttribute('type') === 'checkbox');
  assert.equal(checkboxes.length, 2);
  assert.equal(checkboxes[0].checked, true);
  assert.equal(checkboxes[0].disabled, true);
  assert.equal(checkboxes[0].getAttribute('aria-label'), 'Completed task');
  assert.equal(checkboxes[1].checked, false);
  assert.equal(checkboxes[1].getAttribute('aria-label'), 'Incomplete task');

  const orderedList = findAll(root, (n) => n.tagName === 'ol')[0];
  assert.equal(orderedList.getAttribute('start'), '3');
  assert.deepEqual(orderedList.childNodes.map((n) => n.textContent), ['third', 'fourth']);

  const quote = findAll(root, (n) => n.tagName === 'blockquote')[0];
  assert.equal(quote.childNodes.filter((n) => n.tagName === 'p').length, 2);

  const preBlocks = findAll(root, (n) => n.tagName === 'pre');
  assert.equal(preBlocks.length, 2);
  assert.equal(findAll(preBlocks[0], (n) => n.className.includes('md-code-lang'))[0].textContent, 'js');
  const fencedCode = findAll(preBlocks[0], (n) => n.tagName === 'code')[0];
  assert.equal(fencedCode.textContent, 'const x = "<tag>";');
  assert.ok(fencedCode.className.includes('language-js'));
  const copyButton = findAll(preBlocks[0], (n) => n.tagName === 'button')[0];
  assert.equal(copyButton.textContent, 'Copy');
  assert.equal(copyButton.getAttribute('aria-label'), 'Copy code block');
  assert.equal(findAll(preBlocks[1], (n) => n.className.includes('md-code-lang'))[0].textContent, 'Code');
  assert.ok(!html.includes('<tag>'), 'code content is literal text, not markup');

  assert.equal(findAll(root, (n) => n.tagName === 'hr').length, 1);
  const tableWrap = findAll(root, (n) => n.className.includes('md-table-wrap'))[0];
  assert.equal(tableWrap.getAttribute('role'), 'region');
  assert.equal(tableWrap.getAttribute('aria-label'), 'Table');
  assert.equal(tableWrap.getAttribute('tabindex'), '0');
  const headers = findAll(tableWrap, (n) => n.tagName === 'th');
  assert.deepEqual(headers.map((h) => h.textContent), ['Name', 'Value']);
  assert.ok(headers[0].className.includes('md-align-left'));
  assert.ok(headers[1].className.includes('md-align-right'));
  const cells = findAll(tableWrap, (n) => n.tagName === 'td');
  assert.equal(cells.length, 2);
  assert.ok(findAll(cells[0], (n) => n.tagName === 'strong').length === 1);
  assert.ok(findAll(cells[1], (n) => n.tagName === 'code').length === 1);
});

check('keeps raw HTML literal and strips unsafe links, images, and event attributes', () => {
  const { root, html } = render(
    [
      '<script>alert(1)</script>',
      '',
      '<div onclick="alert(1)">raw block</div>',
      '',
      'Inline <img src=x onerror=alert(1)> and <b>bold</b>.',
      '',
      '[bad](javascript:alert(1)) [data](data:text/html,hi) [file](file:///etc/passwd)',
      '',
      '![diagram](https://img.example/diagram.png) ![bad-img](javascript:alert(1))',
    ].join('\n'),
  );

  const tags = new Set();
  walk(root, (node) => {
    if (node.tagName) tags.add(node.tagName);
    for (const name of Object.keys(node.attributes || {})) {
      assert.ok(!name.startsWith('on'), `event handler attribute leaked: ${name}`);
      assert.notEqual(name, 'style', 'style attributes are not allowed');
      assert.notEqual(name, 'href', 'navigation anchors must not be created');
    }
  });
  for (const blocked of ['script', 'img', 'iframe', 'object', 'embed', 'a', 'b']) {
    assert.ok(!tags.has(blocked), `raw HTML must not create <${blocked}>`);
  }
  assert.ok(root.textContent.includes('<script>alert(1)</script>'), 'script source renders as literal text');
  assert.ok(root.textContent.includes('<div onclick="alert(1)">raw block</div>'), 'raw block HTML renders literally');
  assert.ok(root.textContent.includes('<img src=x onerror=alert(1)>'), 'inline raw HTML renders literally');
  assert.ok(root.textContent.includes('bad') && root.textContent.includes('data') && root.textContent.includes('file'));
  assert.equal(findAll(root, (n) => n.tagName === 'button').length, 0, 'unsafe links and images have no copy action');
  const placeholders = findAll(root, (n) => n.className.includes('md-image-placeholder'));
  assert.equal(placeholders.length, 2);
  assert.equal(placeholders[0].getAttribute('role'), 'img');
  assert.equal(placeholders[0].getAttribute('aria-label'), 'Image: diagram');
  assert.equal(placeholders[0].textContent, 'Image: diagram');
  assert.equal(placeholders[1].getAttribute('aria-label'), 'Image: bad-img');
  assert.ok(!html.includes('<img'));
});

check('sanitizes link protocols and exposes copy-only link affordances', () => {
  assert.equal(markdown.sanitizeMarkdownUrl('https://example.com/a?b=1&c=2'), 'https://example.com/a?b=1&c=2');
  assert.equal(markdown.sanitizeMarkdownUrl('http://example.com/'), 'http://example.com/');
  assert.equal(markdown.sanitizeMarkdownUrl('  https://example.com/path  '), 'https://example.com/path');
  for (const unsafe of [
    'javascript:alert(1)',
    'JavaScript:alert(1)',
    'java\nscript:alert(1)',
    'data:text/html,hi',
    'vbscript:msgbox(1)',
    'file:///etc/passwd',
    'mailto:user@example.com',
    '//example.com/path',
    '/relative',
    '#fragment',
    '',
    null,
  ]) {
    assert.equal(markdown.sanitizeMarkdownUrl(unsafe), '', `must reject ${String(unsafe)}`);
  }
  const { root } = render(
    '[docs](https://example.com/docs) [plain](mailto:user@example.com) <https://auto.example>',
  );
  const links = findAll(root, (n) => n.className.split(/\s+/).includes('md-link'));
  assert.equal(links.length, 2, 'two http(s) links (explicit and autolink)');
  const linkButtons = findAll(root, (n) => n.tagName === 'button');
  assert.equal(linkButtons.length, 2, 'only http(s) links get copy buttons');
  assert.equal(linkButtons[0].textContent, 'Copy');
  assert.equal(linkButtons[0].getAttribute('aria-label'), 'Copy link');
  assert.ok(links[0].textContent.includes('docs'));
  assert.ok(root.textContent.includes('plain'), 'unsafe link keeps its label as text');
  assert.ok(root.textContent.includes('https://auto.example'));
  assert.ok(!findAll(root, (n) => n.tagName === 'a').length);
  assert.ok(findAll(root, (n) => n.tagName === 'button').every((b) => b.getAttribute('type') === 'button'));
});

check('handles CJK emphasis, entities, malformed input, and nesting limits safely', () => {
  const { root } = render(
    [
      '**你好，世界**和*强调*以及~~删除~~',
      '',
      'Tom &amp; Jerry &lt;3 &#x4f60; a & b',
      '',
      '`&amp; <x>`',
      '',
      '**unclosed marker and [broken link](',
      '',
      '```js',
      'const unfinished = 1',
    ].join('\n'),
  );
  assert.ok(findAll(root, (n) => n.tagName === 'strong').some((s) => s.textContent === '你好，世界'));
  assert.ok(findAll(root, (n) => n.tagName === 'em').some((e) => e.textContent === '强调'));
  assert.ok(findAll(root, (n) => n.tagName === 'del').some((d) => d.textContent === '删除'));
  assert.ok(root.textContent.includes('Tom & Jerry <3 你 a & b'));
  assert.ok(findAll(root, (n) => n.tagName === 'code').some((c) => c.textContent === '&amp; <x>'));
  assert.ok(root.textContent.includes('**unclosed marker'));
  const code = findAll(root, (n) => n.tagName === 'pre')[0];
  assert.equal(findAll(code, (n) => n.tagName === 'code')[0].textContent, 'const unfinished = 1');
  const deep = render(`${'> '.repeat(20)}deep quote`);
  assert.ok(deep.root.textContent.includes('deep quote'), 'deeply nested content stays visible');
  assert.ok(deep.html.length < 20000, 'nesting guard bounds deep output');
});

check('reuses settled streaming blocks and clears on empty updates', () => {
  const document = createFakeDocument();
  const container = document.createElement('div');
  container.className = 'markdown-body';
  markdown.updateMarkdown(container, 'Intro paragraph.\n\nTail', {
    document,
    labels,
    streaming: true,
  });
  assert.equal(container.children.length, 2);
  const first = container.children[0];
  const firstTail = container.children[1];
  assert.equal(first.textContent, 'Intro paragraph.');
  assert.equal(firstTail.textContent, 'Tail');

  markdown.updateMarkdown(container, 'Intro paragraph.\n\nTail grows', {
    document,
    labels,
    streaming: true,
  });
  assert.equal(container.children.length, 2);
  assert.equal(container.children[0], first, 'settled block node is reused');
  assert.notEqual(container.children[1], firstTail, 'growing tail is re-rendered');
  assert.equal(container.children[1].textContent, 'Tail grows');

  const grownTail = container.children[1];
  markdown.updateMarkdown(container, 'Intro paragraph.\n\nTail grows', {
    document,
    labels,
    streaming: false,
  });
  assert.equal(container.children[0], first, 'final pass keeps settled block');
  assert.equal(container.children[1], grownTail, 'final pass keeps identical tail');

  markdown.updateMarkdown(container, 'Intro changed.\n\nTail grows', {
    document,
    labels,
    streaming: false,
  });
  assert.notEqual(container.children[0], first, 'changed block is replaced');
  assert.equal(container.children[0].textContent, 'Intro changed.');

  markdown.updateMarkdown(container, '', { document, labels, streaming: false });
  assert.equal(container.children.length, 0);
});

check('renderer source avoids HTML string injection paths', () => {
  for (const forbidden of ['innerHTML', 'outerHTML', 'insertAdjacentHTML', 'document.write']) {
    assert.ok(!markdownRaw.includes(forbidden), `markdown.js must not use ${forbidden}`);
  }
  assert.ok(markdownRaw.includes("'./vendor/marked.esm.js'"), 'renderer imports the vendored marked ESM');
  assert.ok(markdownRaw.includes('marked.lexer'), 'renderer uses marked only for lexing');
  assert.ok(!markdownRaw.includes('marked.parse'), 'renderer never calls marked HTML parsing');
});

console.log(`\n${passed} markdown checks passed`);
