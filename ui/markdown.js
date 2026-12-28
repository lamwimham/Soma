/* Safe conversation Markdown renderer. The vendored marked lexer supplies tokens only;
   DOM is built from an allowlisted element set using textContent and DOM APIs. */
import { marked } from './vendor/marked.esm.js';

const MAX_BLOCK_DEPTH = 16;
const MAX_INLINE_DEPTH = 24;
const ALLOWED_ALIGN = new Set(['left', 'center', 'right']);
const BLOCK_TYPES = new Set([
  'paragraph',
  'heading',
  'code',
  'blockquote',
  'list',
  'table',
  'hr',
  'html',
  'space',
  'def',
]);
const NAMED_ENTITIES = Object.freeze({
  amp: '&',
  lt: '<',
  gt: '>',
  quot: '"',
  apos: "'",
  nbsp: '\u00a0',
  ndash: '\u2013',
  mdash: '\u2014',
  hellip: '\u2026',
  copy: '\u00a9',
  reg: '\u00ae',
  trade: '\u2122',
  laquo: '\u00ab',
  raquo: '\u00bb',
  ldquo: '\u201c',
  rdquo: '\u201d',
  lsquo: '\u2018',
  rsquo: '\u2019',
  middot: '\u00b7',
  bull: '\u2022',
  times: '\u00d7',
  divide: '\u00f7',
  deg: '\u00b0',
  plusmn: '\u00b1',
  euro: '\u20ac',
  pound: '\u00a3',
  yen: '\u00a5',
  cent: '\u00a2',
  sect: '\u00a7',
  para: '\u00b6',
});

const viewState = new WeakMap();
const copyTimers = new WeakMap();

/** 只允许 http(s) 绝对地址；其他协议、相对路径和控制字符混淆一律拒绝。 */
export function sanitizeMarkdownUrl(value) {
  if (typeof value !== 'string') return '';
  const trimmed = value.trim();
  if (!trimmed) return '';
  const cleaned = trimmed.replace(/[\u0000-\u001f\u007f]+/g, '');
  if (/\s/.test(cleaned)) return '';
  if (!/^https?:\/\//i.test(cleaned)) return '';
  try {
    const url = new URL(cleaned);
    if (url.protocol !== 'http:' && url.protocol !== 'https:') return '';
    return url.href;
  } catch (_) {
    return '';
  }
}

function decodeEntities(value) {
  return String(value).replace(
    /&(#x[0-9a-fA-F]{1,6}|#[0-9]{1,7}|[a-zA-Z][a-zA-Z0-9]{1,31});/g,
    (match, body) => {
      if (body[0] === '#') {
        const codePoint =
          body[1] === 'x' || body[1] === 'X'
            ? Number.parseInt(body.slice(2), 16)
            : Number.parseInt(body.slice(1), 10);
        if (
          !Number.isFinite(codePoint) ||
          codePoint === 0 ||
          codePoint > 0x10ffff ||
          (codePoint >= 0xd800 && codePoint <= 0xdfff)
        ) {
          return '\ufffd';
        }
        return String.fromCodePoint(codePoint);
      }
      return Object.prototype.hasOwnProperty.call(NAMED_ENTITIES, body)
        ? NAMED_ENTITIES[body]
        : match;
    },
  );
}

function makeElement(doc, tag, className, text) {
  const node = doc.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined && text !== null) node.textContent = String(text);
  return node;
}

function inlineTokensFor(token) {
  if (!token || typeof token !== 'object') return [];
  if (Array.isArray(token.tokens) && token.tokens.length) return token.tokens;
  if (typeof token.text === 'string' && token.text !== '') {
    return [{ type: 'text', text: token.text }];
  }
  if (typeof token.raw === 'string' && token.raw !== '') {
    return [{ type: 'text', text: token.raw }];
  }
  return [];
}

async function writeClipboard(doc, text) {
  const value = String(text ?? '');
  if (!value) return false;
  const navigatorObject = typeof globalThis !== 'undefined' ? globalThis.navigator : undefined;
  if (navigatorObject && navigatorObject.clipboard && typeof navigatorObject.clipboard.writeText === 'function') {
    try {
      await navigatorObject.clipboard.writeText(value);
      return true;
    } catch (_) {
      // 继续尝试 WebView 内的兼容复制路径。
    }
  }
  if (!doc || !doc.body || typeof doc.execCommand !== 'function') return false;
  let area = null;
  try {
    area = makeElement(doc, 'textarea', 'markdown-clipboard-proxy');
    area.value = value;
    area.setAttribute('readonly', '');
    doc.body.appendChild(area);
    if (typeof area.select === 'function') area.select();
    return doc.execCommand('copy') !== false;
  } catch (_) {
    return false;
  } finally {
    if (area && area.parentNode === doc.body) doc.body.removeChild(area);
  }
}

function flashCopyButton(button, labels, succeeded) {
  const original = labels.copy || '';
  button.textContent = succeeded
    ? labels.copied || original
    : labels.copyFailed || original;
  button.setAttribute('data-copy-state', succeeded ? 'copied' : 'failed');
  const previous = copyTimers.get(button);
  if (previous) clearTimeout(previous);
  const timer = setTimeout(() => {
    button.textContent = original;
    button.removeAttribute('data-copy-state');
    copyTimers.delete(button);
  }, 1600);
  copyTimers.set(button, timer);
}

export function bindCopyButton(button, text, labels, doc) {
  button.addEventListener('click', () => {
    writeClipboard(doc, text).then((succeeded) => flashCopyButton(button, labels, succeeded));
  });
}

function makeCopyButton(doc, labels, ariaLabel, text) {
  const button = makeElement(doc, 'button', 'md-copy-btn', labels.copy || '');
  button.setAttribute('type', 'button');
  const label = ariaLabel || labels.copy || '';
  button.setAttribute('aria-label', label);
  button.title = label;
  bindCopyButton(button, text, labels, doc);
  return button;
}

function renderCodeBlock(token, ctx) {
  const info = typeof token.lang === 'string' ? token.lang.trim() : '';
  const language = info.split(/\s+/)[0] || '';
  const safeLanguage = /^[A-Za-z0-9_+-]{1,32}$/.test(language) ? language : '';
  const pre = makeElement(ctx.doc, 'pre', 'md-code-block');
  const head = makeElement(ctx.doc, 'div', 'md-code-head');
  head.appendChild(
    makeElement(ctx.doc, 'span', 'md-code-lang', safeLanguage || ctx.labels.code || ''),
  );
  head.appendChild(
    makeCopyButton(ctx.doc, ctx.labels, ctx.labels.copyCodeAria, token.text || ''),
  );
  const code = makeElement(
    ctx.doc,
    'code',
    safeLanguage ? `md-code language-${safeLanguage}` : 'md-code',
    token.text || '',
  );
  pre.appendChild(head);
  pre.appendChild(code);
  return pre;
}

function renderLiteralBlock(token, ctx) {
  const text =
    typeof token.text === 'string'
      ? token.text
      : typeof token.raw === 'string'
        ? token.raw
        : '';
  return makeElement(ctx.doc, 'div', 'md-literal', text);
}

function tableCellClass(cell, index, alignList) {
  const direct = cell && ALLOWED_ALIGN.has(cell.align) ? cell.align : '';
  const fallback =
    !direct && Array.isArray(alignList) && ALLOWED_ALIGN.has(alignList[index])
      ? alignList[index]
      : '';
  const align = direct || fallback;
  return align ? `md-cell md-align-${align}` : 'md-cell';
}

function renderTable(token, ctx) {
  const wrap = makeElement(ctx.doc, 'div', 'md-table-wrap');
  wrap.setAttribute('role', 'region');
  wrap.setAttribute('aria-label', ctx.labels.tableAria || '');
  wrap.setAttribute('tabindex', '0');
  const table = makeElement(ctx.doc, 'table', 'md-table');
  if (Array.isArray(token.header) && token.header.length) {
    const thead = makeElement(ctx.doc, 'thead');
    const tr = makeElement(ctx.doc, 'tr');
    token.header.forEach((cell, index) => {
      const th = makeElement(ctx.doc, 'th', tableCellClass(cell, index, token.align));
      appendInlineTokens(ctx.doc, th, inlineTokensFor(cell), ctx, 0);
      tr.appendChild(th);
    });
    thead.appendChild(tr);
    table.appendChild(thead);
  }
  if (Array.isArray(token.rows) && token.rows.length) {
    const tbody = makeElement(ctx.doc, 'tbody');
    token.rows.forEach((row) => {
      if (!Array.isArray(row)) return;
      const tr = makeElement(ctx.doc, 'tr');
      row.forEach((cell, index) => {
        const td = makeElement(ctx.doc, 'td', tableCellClass(cell, index, token.align));
        appendInlineTokens(ctx.doc, td, inlineTokensFor(cell), ctx, 0);
        tr.appendChild(td);
      });
      tbody.appendChild(tr);
    });
    table.appendChild(tbody);
  }
  wrap.appendChild(table);
  return wrap;
}

function renderList(token, ctx, depth) {
  const ordered = !!token.ordered;
  const list = makeElement(ctx.doc, ordered ? 'ol' : 'ul', 'md-list');
  if (ordered) {
    const start = Number(token.start);
    if (Number.isInteger(start) && start > 1 && start <= 1000000) {
      list.setAttribute('start', String(start));
    }
  }
  const items = Array.isArray(token.items) ? token.items : [];
  items.forEach((item) => {
    if (!item || typeof item !== 'object') return;
    const li = makeElement(ctx.doc, 'li', item.task ? 'md-task-item' : '');
    const childTokens = Array.isArray(item.tokens) ? item.tokens : inlineTokensFor(item);
    childTokens.forEach((child) => {
      if (child && typeof child.type === 'string' && BLOCK_TYPES.has(child.type)) {
        const node = renderBlockToken(child, ctx, depth);
        if (node) li.appendChild(node);
      } else {
        appendInlineToken(ctx.doc, li, child, ctx, 0);
      }
    });
    list.appendChild(li);
  });
  return list;
}

function renderBlockToken(token, ctx, depth) {
  if (!token || typeof token !== 'object') return null;
  if (depth > MAX_BLOCK_DEPTH) {
    const fallback = typeof token.raw === 'string' ? token.raw : token.text;
    return typeof fallback === 'string' && fallback !== ''
      ? makeElement(ctx.doc, 'div', 'md-literal', fallback)
      : null;
  }
  switch (token.type) {
    case 'space':
    case 'def':
      return null;
    case 'paragraph': {
      const paragraph = makeElement(ctx.doc, 'p', 'md-paragraph');
      appendInlineTokens(ctx.doc, paragraph, inlineTokensFor(token), ctx, 0);
      return paragraph;
    }
    case 'heading': {
      const rawDepth = Number(token.depth);
      const headingDepth = Number.isInteger(rawDepth)
        ? Math.min(6, Math.max(1, rawDepth))
        : 1;
      const heading = makeElement(ctx.doc, `h${headingDepth}`, 'md-heading');
      appendInlineTokens(ctx.doc, heading, inlineTokensFor(token), ctx, 0);
      return heading;
    }
    case 'code':
      return renderCodeBlock(token, ctx);
    case 'blockquote': {
      const quote = makeElement(ctx.doc, 'blockquote', 'md-quote');
      renderBlocks(ctx.doc, quote, token.tokens, ctx, depth + 1);
      return quote;
    }
    case 'list':
      return renderList(token, ctx, depth + 1);
    case 'table':
      return renderTable(token, ctx);
    case 'hr':
      return makeElement(ctx.doc, 'hr', 'md-hr');
    case 'html':
      return renderLiteralBlock(token, ctx);
    default: {
      if (Array.isArray(token.tokens)) {
        const block = makeElement(ctx.doc, 'div', 'md-block');
        renderBlocks(ctx.doc, block, token.tokens, ctx, depth + 1);
        return block;
      }
      return renderLiteralBlock(token, ctx);
    }
  }
}

function renderBlocks(doc, parent, tokens, ctx, depth) {
  if (!Array.isArray(tokens)) return;
  if (depth > MAX_BLOCK_DEPTH) {
    const raw = tokens
      .map((token) => (token && typeof token.raw === 'string' ? token.raw : ''))
      .join('');
    if (raw) parent.appendChild(makeElement(doc, 'div', 'md-literal', raw));
    return;
  }
  tokens.forEach((token) => {
    const node = renderBlockToken(token, ctx, depth);
    if (node) parent.appendChild(node);
  });
}

function appendInlineTokens(doc, parent, tokens, ctx, depth) {
  if (!Array.isArray(tokens)) return;
  if (depth > MAX_INLINE_DEPTH) {
    const fallback = tokens
      .map((token) => {
        if (!token) return '';
        if (typeof token.text === 'string') return token.text;
        if (typeof token.raw === 'string') return token.raw;
        return '';
      })
      .join('');
    if (fallback) parent.appendChild(doc.createTextNode(fallback));
    return;
  }
  tokens.forEach((token) => appendInlineToken(doc, parent, token, ctx, depth));
}

function appendInlineToken(doc, parent, token, ctx, depth) {
  if (token === null || token === undefined) return;
  if (typeof token === 'string') {
    parent.appendChild(doc.createTextNode(token));
    return;
  }
  if (typeof token !== 'object') return;
  if (depth > MAX_INLINE_DEPTH) {
    const fallback = typeof token.text === 'string' ? token.text : token.raw;
    if (typeof fallback === 'string') parent.appendChild(doc.createTextNode(fallback));
    return;
  }
  switch (token.type) {
    case 'text':
      if (Array.isArray(token.tokens) && token.tokens.length) {
        appendInlineTokens(doc, parent, token.tokens, ctx, depth + 1);
      } else if (typeof token.text === 'string') {
        parent.appendChild(doc.createTextNode(decodeEntities(token.text)));
      }
      return;
    case 'strong':
    case 'em':
    case 'del': {
      const node = makeElement(doc, token.type);
      appendInlineTokens(doc, node, inlineTokensFor(token), ctx, depth + 1);
      parent.appendChild(node);
      return;
    }
    case 'codespan': {
      parent.appendChild(
        makeElement(doc, 'code', 'md-inline-code', typeof token.text === 'string' ? token.text : ''),
      );
      return;
    }
    case 'br':
      parent.appendChild(makeElement(doc, 'br'));
      return;
    case 'escape': {
      const text = typeof token.text === 'string' ? token.text : '';
      parent.appendChild(doc.createTextNode(decodeEntities(text)));
      return;
    }
    case 'html': {
      const literal =
        typeof token.text === 'string'
          ? token.text
          : typeof token.raw === 'string'
            ? token.raw
            : '';
      parent.appendChild(doc.createTextNode(literal));
      return;
    }
    case 'checkbox': {
      const input = makeElement(doc, 'input', 'md-task-checkbox');
      input.setAttribute('type', 'checkbox');
      input.setAttribute(
        'aria-label',
        token.checked ? ctx.labels.taskDone || '' : ctx.labels.taskTodo || '',
      );
      input.disabled = true;
      input.checked = !!token.checked;
      parent.appendChild(input);
      return;
    }
    case 'link': {
      const safeHref = sanitizeMarkdownUrl(token.href);
      if (!safeHref) {
        appendInlineTokens(doc, parent, inlineTokensFor(token), ctx, depth + 1);
        return;
      }
      const group = makeElement(doc, 'span', 'md-link');
      group.title = safeHref;
      const label = makeElement(doc, 'span', 'md-link-label');
      appendInlineTokens(doc, label, inlineTokensFor(token), ctx, depth + 1);
      group.appendChild(label);
      group.appendChild(
        makeCopyButton(doc, ctx.labels, ctx.labels.copyLinkAria, safeHref),
      );
      parent.appendChild(group);
      return;
    }
    case 'image': {
      const alt = typeof token.text === 'string' ? decodeEntities(token.text) : '';
      const labelText =
        alt && typeof ctx.labels.imageAlt === 'function'
          ? ctx.labels.imageAlt(alt)
          : alt
            ? `${ctx.labels.image || ''}: ${alt}`.trim()
            : ctx.labels.image || '';
      const placeholder = makeElement(doc, 'span', 'md-image-placeholder', labelText);
      placeholder.setAttribute('role', 'img');
      placeholder.setAttribute('aria-label', labelText);
      parent.appendChild(placeholder);
      return;
    }
    default: {
      if (Array.isArray(token.tokens)) {
        appendInlineTokens(doc, parent, token.tokens, ctx, depth + 1);
      } else if (typeof token.text === 'string') {
        parent.appendChild(doc.createTextNode(decodeEntities(token.text)));
      } else if (typeof token.raw === 'string') {
        parent.appendChild(doc.createTextNode(token.raw));
      }
    }
  }
}

function tokenSignature(token) {
  try {
    return JSON.stringify(token, (key, value) => (key === 'raw' ? undefined : value));
  } catch (_) {
    return String(token && token.type ? token.type : '');
  }
}

/**
 * Update a `.markdown-body` container in place. Streaming updates reuse matching
 * settled top-level blocks and re-render only the growing tail, then settle with a
 * full comparison pass.
 */
export function updateMarkdown(container, source, options = {}) {
  if (!container) return container;
  const doc = options.document || (typeof globalThis !== 'undefined' ? globalThis.document : null);
  if (!doc) throw new Error('document is required to render Markdown');
  const labels = options.labels && typeof options.labels === 'object' ? options.labels : {};
  const streaming = !!options.streaming;
  const text =
    typeof source === 'string'
      ? source
      : source === null || source === undefined
        ? ''
        : String(source);
  let tokens = [];
  if (text.trim()) {
    try {
      tokens = marked.lexer(text, { gfm: true, breaks: true });
    } catch (_) {
      tokens = [{ type: 'html', text }];
    }
  }
  const signatures = tokens.map(tokenSignature);
  const ctx = { doc, labels };

  let state = viewState.get(container);
  if (state) {
    const previousVisible = state.nodes.reduce((count, node) => count + (node ? 1 : 0), 0);
    if (!container.children || container.children.length !== previousVisible) {
      state = null;
    }
  }
  let matched = 0;
  if (state) {
    const limit = streaming ? Math.max(0, tokens.length - 1) : tokens.length;
    const max = Math.min(state.signatures.length, limit);
    while (
      matched < max &&
      state.signatures[matched] === signatures[matched]
    ) {
      matched += 1;
    }
    const keptVisible = state.nodes.slice(0, matched).filter(Boolean).length;
    while (container.childNodes.length > keptVisible) {
      container.removeChild(container.lastChild);
    }
  } else {
    while (container.lastChild) {
      container.removeChild(container.lastChild);
    }
  }

  const nodes = state ? state.nodes.slice(0, matched) : [];
  for (let index = matched; index < tokens.length; index += 1) {
    const node = renderBlockToken(tokens[index], ctx, 0);
    nodes.push(node);
    if (node) container.appendChild(node);
  }
  viewState.set(container, { signatures, nodes });
  if (streaming) container.setAttribute('data-streaming', 'true');
  else container.removeAttribute('data-streaming');
  return container;
}

/** Create a detached `.markdown-body` element for a Markdown source string. */
export function renderMarkdown(source, options = {}) {
  const doc = options.document || (typeof globalThis !== 'undefined' ? globalThis.document : null);
  if (!doc) throw new Error('document is required to render Markdown');
  const root = makeElement(doc, 'div', 'markdown-body');
  return updateMarkdown(root, source, options);
}
