/* Structured conversation turns: reasoning rows, tool process rows, and foldable process disclosures. */
import { setIcon } from './dom.js';
import { updateMarkdown } from './markdown.js';

const views = new WeakMap();
let detailSequence = 0;

function make(doc, tag, className, text) {
  const node = doc.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined && text !== null) node.textContent = String(text);
  return node;
}

function getView(container) {
  let view = views.get(container);
  if (!view) {
    view = {
      elements: new Map(),
      expandedReasoning: new Set(),
      expandedTools: new Set(),
      turnExpansion: new Map(),
    };
    views.set(container, view);
  }
  return view;
}

function formatToolBody(tool) {
  if (!tool || !tool.body) return '';
  let raw = String(tool.body);
  try {
    raw = JSON.stringify(JSON.parse(raw), null, 2);
  } catch (_) {
    // 原始错误码或被截断的结果按字面展示。
  }
  return raw;
}

function reasoningPreview(text) {
  const line =
    String(text || '')
      .split(/\r?\n/)
      .map((entry) => entry.trim())
      .find(Boolean) || '';
  const cleaned = line
    .replace(/^#{1,6}\s+/, '')
    .replace(/^[-*+]\s+/, '')
    .replace(/^>\s*/, '')
    .replace(/\*\*|__|`|~~/g, '')
    .trim();
  if (!cleaned) return '';
  return cleaned.length > 160 ? `${cleaned.slice(0, 160)}…` : cleaned;
}

function turnSummary(turn, labels) {
  const parts = [];
  if (turn.status === 'running') {
    parts.push(labels.working || labels.worked || '');
  } else {
    const duration =
      typeof labels.formatDuration === 'function' && turn.durationMs !== null
        ? labels.formatDuration(turn.durationMs)
        : '';
    if (duration && typeof labels.workedFor === 'function') {
      parts.push(labels.workedFor(duration));
    } else if (labels.worked) {
      parts.push(labels.worked);
    }
  }
  if (turn.toolCount > 0 && typeof labels.callCount === 'function') {
    parts.push(labels.callCount(turn.toolCount));
  }
  return parts.filter(Boolean).join(' · ');
}

function createChevron(ctx, className) {
  const chevron = make(ctx.doc, 'span', className);
  chevron.setAttribute('aria-hidden', 'true');
  setIcon(chevron, 'chevronDown');
  return chevron;
}

function buildReasoningRow(block, ctx, view) {
  const state = block.state === 'running' ? 'running' : 'done';
  const row = make(
    ctx.doc,
    'div',
    `reasoning-row turn-process-part${state === 'running' ? ' is-running' : ''}`,
  );
  row.dataset.blockId = block.id;
  row.dataset.state = state;

  const detailId = `reasoning-detail-${(detailSequence += 1)}`;
  const toggle = make(ctx.doc, 'button', 'reasoning-toggle');
  toggle.type = 'button';
  toggle.setAttribute('aria-controls', detailId);
  toggle.title = ctx.labels.reasoningDetails || '';

  const head = make(ctx.doc, 'span', 'reasoning-head');
  const duration =
    typeof ctx.labels.formatDuration === 'function' && block.durationMs !== null
      ? ctx.labels.formatDuration(block.durationMs)
      : '';
  const title =
    state === 'running'
      ? ctx.labels.thinking || ''
      : duration && typeof ctx.labels.thoughtFor === 'function'
        ? ctx.labels.thoughtFor(duration)
        : ctx.labels.thought || '';
  head.appendChild(make(ctx.doc, 'span', 'reasoning-title', title));
  const preview = reasoningPreview(block.text);
  if (preview) {
    const previewNode = make(ctx.doc, 'span', 'reasoning-preview', preview);
    if (state === 'running') previewNode.dataset.streaming = 'true';
    head.appendChild(previewNode);
  }
  toggle.appendChild(head);
  toggle.appendChild(createChevron(ctx, 'reasoning-chevron'));

  const body = make(ctx.doc, 'div', 'reasoning-body markdown-body');
  body.id = detailId;
  body.setAttribute('role', 'region');
  body.setAttribute('aria-label', ctx.labels.reasoningDetails || '');
  let rendered = false;

  const setExpanded = (expanded) => {
    toggle.setAttribute('aria-expanded', expanded ? 'true' : 'false');
    body.hidden = !expanded;
    if (expanded && !rendered) {
      updateMarkdown(body, block.text, {
        document: ctx.doc,
        labels: ctx.markdownLabels,
        streaming: false,
      });
      rendered = true;
    }
  };
  setExpanded(view.expandedReasoning.has(block.id));

  toggle.addEventListener('click', () => {
    const expanded = toggle.getAttribute('aria-expanded') !== 'true';
    if (expanded) view.expandedReasoning.add(block.id);
    else view.expandedReasoning.delete(block.id);
    setExpanded(expanded);
  });

  row.appendChild(toggle);
  row.appendChild(body);
  return row;
}

function toolStateLabel(state, labels) {
  switch (state) {
    case 'preparing':
      return labels.toolPreparing || '';
    case 'running':
      return labels.toolRunning || '';
    case 'error':
      return labels.outcomeError || '';
    case 'stopped':
      return labels.toolStopped || '';
    default:
      return labels.toolOk || '';
  }
}

function buildToolRow(block, ctx, view) {
  const tool = block.tool;
  const state = ['preparing', 'running', 'ok', 'error', 'stopped'].includes(tool.state)
    ? tool.state
    : 'ok';
  const row = make(ctx.doc, 'div', `tool-row turn-process-part is-${state}`);
  row.dataset.state = state;
  row.dataset.callId = tool.callId;

  const line = make(ctx.doc, 'div', 'tool-row-line');
  const detailId = `tool-detail-${(detailSequence += 1)}`;
  const toggle = make(
    ctx.doc,
    'button',
    `tool-line tool-row-toggle${state === 'error' ? ' error' : ''}`,
  );
  toggle.type = 'button';
  toggle.dataset.callId = tool.callId;
  toggle.title = ctx.labels.toolDetails || '';
  toggle.setAttribute('aria-controls', detailId);

  const mark = make(ctx.doc, 'span', 'tool-check');
  if (state === 'error') {
    mark.classList.add('error');
    setIcon(mark, 'alert');
  } else if (state === 'stopped') {
    setIcon(mark, 'clock');
  } else if (state === 'running' || state === 'preparing') {
    mark.appendChild(make(ctx.doc, 'span', 'tool-spinner'));
  } else {
    setIcon(mark, 'check');
  }

  const body = make(ctx.doc, 'span', 'tool-row-body');
  const top = make(ctx.doc, 'span', 'tool-row-top');
  const titleText =
    typeof ctx.labels.toolTitle === 'function'
      ? ctx.labels.toolTitle(tool.name)
      : tool.name || '';
  top.appendChild(make(ctx.doc, 'span', 'tool-row-title', titleText));
  const stateText = toolStateLabel(state, ctx.labels);
  if (state === 'ok') {
    if (stateText) top.appendChild(make(ctx.doc, 'span', 'visually-hidden', stateText));
  } else if (stateText) {
    top.appendChild(make(ctx.doc, 'span', `tool-state-badge is-${state}`, stateText));
  }
  const duration =
    typeof ctx.labels.formatDuration === 'function' && tool.durationMs !== null
      ? ctx.labels.formatDuration(tool.durationMs)
      : '';
  if (duration) top.appendChild(make(ctx.doc, 'span', 'tool-duration', duration));
  body.appendChild(top);
  if (tool.summary) {
    body.appendChild(make(ctx.doc, 'strong', 'tool-row-summary', tool.summary));
  }
  toggle.appendChild(mark);
  toggle.appendChild(body);
  toggle.appendChild(createChevron(ctx, 'tool-row-chevron'));
  line.appendChild(toggle);

  if (
    state === 'ok' &&
    tool.path &&
    ctx.actions &&
    typeof ctx.actions.openFile === 'function'
  ) {
    const open = make(ctx.doc, 'button', 'tool-row-open');
    open.type = 'button';
    open.title = ctx.labels.openFile || '';
    open.setAttribute('aria-label', ctx.labels.openFile || '');
    setIcon(open, 'arrow');
    open.addEventListener('click', (event) => {
      if (event && typeof event.stopPropagation === 'function') event.stopPropagation();
      ctx.actions.openFile(tool.path);
    });
    line.appendChild(open);
  }
  row.appendChild(line);

  const detail = make(ctx.doc, 'div', 'tool-row-detail');
  detail.id = detailId;
  detail.setAttribute('role', 'region');
  detail.setAttribute('aria-label', ctx.labels.toolDetails || '');
  let rendered = false;
  const ensureDetail = () => {
    if (rendered) return;
    rendered = true;
    const raw = formatToolBody(tool);
    if (raw) detail.appendChild(make(ctx.doc, 'pre', 'tool-row-detail-body', raw));
    else detail.appendChild(make(ctx.doc, 'p', 'tool-row-detail-empty', ctx.labels.noOutput || ''));
  };
  const setExpanded = (expanded) => {
    toggle.setAttribute('aria-expanded', expanded ? 'true' : 'false');
    detail.hidden = !expanded;
    if (expanded) ensureDetail();
  };
  setExpanded(view.expandedTools.has(tool.callId));

  toggle.addEventListener('click', () => {
    const expanded = toggle.getAttribute('aria-expanded') !== 'true';
    if (expanded) view.expandedTools.add(tool.callId);
    else view.expandedTools.delete(tool.callId);
    setExpanded(expanded);
  });
  row.appendChild(detail);
  return row;
}

function buildTurn(turn, index, ctx, view) {
  const turnEl = make(ctx.doc, 'section', 'conversation-turn');
  turnEl.dataset.turnId = turn.id;
  turnEl.dataset.status = turn.status;
  if (typeof ctx.labels.turnLabel === 'function') {
    turnEl.setAttribute('aria-label', ctx.labels.turnLabel(index + 1));
  }

  if (turn.user) {
    const userRow = make(ctx.doc, 'div', 'msg user turn-user');
    if (turn.user.messageId !== null && turn.user.messageId !== undefined) {
      userRow.dataset.messageId = String(turn.user.messageId);
    }
    userRow.appendChild(make(ctx.doc, 'div', 'user-bubble', turn.user.text || ''));
    turnEl.appendChild(userRow);
  }

  const stepsEl = make(ctx.doc, 'div', 'turn-steps');
  const processContainers = [];
  const processIds = [];
  turn.steps.forEach((step) => {
    const processBlocks = step.blocks.filter((block) => block.role === 'process');
    const answerBlock = step.blocks.find((block) => block.role === 'answer') || null;
    if (!processBlocks.length && !answerBlock) return;
    const stepEl = make(ctx.doc, 'div', 'msg assistant turn-step');
    if (step.messageId !== null && step.messageId !== undefined) {
      stepEl.dataset.messageId = String(step.messageId);
    }
    if (processBlocks.length) {
      const processEl = make(ctx.doc, 'div', 'turn-step-process');
      const processId = `turn-process-${(detailSequence += 1)}`;
      processEl.id = processId;
      processIds.push(processId);
      processBlocks.forEach((block) => {
        if (block.kind === 'reasoning') {
          processEl.appendChild(buildReasoningRow(block, ctx, view));
        } else if (block.kind === 'tool_call') {
          processEl.appendChild(buildToolRow(block, ctx, view));
        } else if (block.kind === 'text') {
          const textEl = make(
            ctx.doc,
            'div',
            'turn-process-part turn-process-text answer-text markdown-body',
          );
          updateMarkdown(textEl, block.text, {
            document: ctx.doc,
            labels: ctx.markdownLabels,
            streaming: false,
          });
          processEl.appendChild(textEl);
        }
      });
      stepEl.appendChild(processEl);
      processContainers.push(processEl);
    }
    if (!answerBlock) stepEl.classList.add('is-process-only');
    if (answerBlock) {
      const answerEl = make(ctx.doc, 'div', 'turn-answer answer-text markdown-body');
      updateMarkdown(answerEl, answerBlock.text, {
        document: ctx.doc,
        labels: ctx.markdownLabels,
        streaming: false,
      });
      stepEl.appendChild(answerEl);
    }
    stepsEl.appendChild(stepEl);
  });

  const foldable = processContainers.length > 0 && !!turn.finalAnswer;
  let toggle = null;
  let expanded = true;
  if (foldable) {
    expanded = view.turnExpansion.has(turn.id)
      ? view.turnExpansion.get(turn.id)
      : turn.status !== 'completed';
    toggle = make(ctx.doc, 'button', 'turn-process-toggle');
    toggle.type = 'button';
    toggle.setAttribute('aria-controls', processIds.join(' '));
    toggle.appendChild(createChevron(ctx, 'turn-process-chevron'));
    toggle.appendChild(
      make(ctx.doc, 'span', 'turn-process-label', turnSummary(turn, ctx.labels)),
    );
    turnEl.appendChild(toggle);
  }
  if (stepsEl.children.length) turnEl.appendChild(stepsEl);

  const applyExpanded = (next) => {
    expanded = next;
    const folded = foldable && !expanded;
    turnEl.classList.toggle('is-folded', folded);
    processContainers.forEach((container) => {
      container.hidden = folded;
    });
    if (toggle) {
      toggle.setAttribute('aria-expanded', expanded ? 'true' : 'false');
      toggle.title = expanded
        ? ctx.labels.hideProcess || ''
        : ctx.labels.showProcess || '';
    }
  };
  applyExpanded(expanded);
  if (toggle) {
    toggle.addEventListener('click', () => {
      const next = !expanded;
      view.turnExpansion.set(turn.id, next);
      applyExpanded(next);
    });
  }
  return turnEl;
}

/** Render or incrementally update structured turns in a thread container. */
export function renderConversation(container, turns, options = {}) {
  if (!container) return;
  const doc = options.document || (typeof globalThis !== 'undefined' ? globalThis.document : null);
  if (!doc) throw new Error('document is required to render conversation');
  const list = Array.isArray(turns) ? turns : [];
  const view = getView(container);
  const ctx = {
    doc,
    labels: options.labels && typeof options.labels === 'object' ? options.labels : {},
    markdownLabels: options.markdownLabels && typeof options.markdownLabels === 'object'
      ? options.markdownLabels
      : {},
    actions: options.actions && typeof options.actions === 'object' ? options.actions : {},
  };

  const descriptors = list.map((turn, index) => ({
    turn,
    index,
    signature: `${index}:${JSON.stringify(turn)}`,
  }));
  descriptors.forEach((descriptor) => {
    const existing = view.elements.get(descriptor.turn.id);
    if (existing && existing.signature !== descriptor.signature) {
      existing.element.remove();
      view.elements.delete(descriptor.turn.id);
    }
  });
  const nextIds = new Set(descriptors.map((descriptor) => descriptor.turn.id));
  for (const [id, entry] of Array.from(view.elements.entries())) {
    if (!nextIds.has(id)) {
      entry.element.remove();
      view.elements.delete(id);
    }
  }

  let cursor = container.firstChild;
  descriptors.forEach((descriptor) => {
    let entry = view.elements.get(descriptor.turn.id);
    if (!entry) {
      const element = buildTurn(descriptor.turn, descriptor.index, ctx, view);
      entry = { element, signature: descriptor.signature };
      view.elements.set(descriptor.turn.id, entry);
    }
    if (entry.element === cursor) {
      cursor = cursor.nextSibling;
    } else {
      container.insertBefore(entry.element, cursor);
    }
  });
}

/** Clear disclosure/expansion memory for a thread container (for a new session). */
export function resetConversation(container) {
  if (!container) return;
  const view = views.get(container);
  if (view) {
    for (const entry of view.elements.values()) entry.element.remove();
  }
  views.delete(container);
}

/** Expand a folded turn if needed and return the matching `.tool-line` element. */
export function revealConversationTool(container, callId) {
  if (!container || !callId) return null;
  const line =
    Array.from(container.querySelectorAll('.tool-line')).find(
      (node) => node.dataset.callId === callId,
    ) || null;
  if (!line) return null;
  const turnEl = line.closest('.conversation-turn');
  if (turnEl && turnEl.classList.contains('is-folded')) {
    const toggle = turnEl.querySelector('.turn-process-toggle');
    if (toggle) toggle.click();
  }
  return line;
}

/** Lightweight live process view for the active turn's reasoning and tool lifecycle events. */
export function createLiveProcess(options = {}) {
  const doc = options.document || (typeof globalThis !== 'undefined' ? globalThis.document : null);
  if (!doc) throw new Error('document is required to render live conversation events');
  const ctx = {
    doc,
    labels: options.labels && typeof options.labels === 'object' ? options.labels : {},
    markdownLabels:
      options.markdownLabels && typeof options.markdownLabels === 'object'
        ? options.markdownLabels
        : {},
    actions: options.actions && typeof options.actions === 'object' ? options.actions : {},
  };
  const view = {
    expandedReasoning: new Set(),
    expandedTools: new Set(),
    turnExpansion: new Map(),
  };
  const root = make(doc, 'div', 'live-process');
  let reasoningSequence = 0;
  let currentReasoning = null;
  const toolEntries = new Map();

  const replaceRow = (oldRow, newRow) => {
    if (oldRow && oldRow.parentNode === root) {
      root.insertBefore(newRow, oldRow);
      root.removeChild(oldRow);
    } else {
      root.appendChild(newRow);
    }
  };

  const reasoningBlock = (id, text, state) => ({
    id,
    kind: 'reasoning',
    role: 'process',
    text,
    state,
    durationMs: null,
  });

  const toolBlock = (tool) => ({
    id: `live-tool-${tool.callId}`,
    kind: 'tool_call',
    role: 'process',
    tool,
  });

  const finalizeReasoning = () => {
    if (!currentReasoning) return;
    const current = currentReasoning;
    currentReasoning = null;
    if (!current.text.trim()) {
      if (current.row && current.row.parentNode === root) root.removeChild(current.row);
      return;
    }
    const row = buildReasoningRow(
      reasoningBlock(current.id, current.text, 'done'),
      ctx,
      view,
    );
    replaceRow(current.row, row);
  };

  const addProcessText = (text) => {
    const value = typeof text === 'string' ? text : '';
    if (!value.trim()) return;
    const row = make(
      doc,
      'div',
      'turn-process-text turn-process-part answer-text markdown-body',
    );
    updateMarkdown(row, value, {
      document: doc,
      labels: ctx.markdownLabels,
      streaming: false,
    });
    root.appendChild(row);
  };

  const finishTool = (payload) => {
    const event = payload && typeof payload === 'object' ? payload : {};
    const callId = typeof event.call_id === 'string' ? event.call_id : '';
    if (!callId) return;
    const existing = toolEntries.get(callId) || null;
    const allowedStates = ['preparing', 'running', 'ok', 'error', 'stopped'];
    const state = allowedStates.includes(event.state)
      ? event.state
      : event.outcome === 'error'
        ? 'error'
        : 'ok';
    const durationMs =
      typeof event.duration_ms === 'number' &&
      Number.isFinite(event.duration_ms) &&
      event.duration_ms >= 0
        ? event.duration_ms
        : null;
    const tool = {
      callId,
      name:
        typeof event.name === 'string'
          ? event.name
          : existing && existing.tool.name
            ? existing.tool.name
            : '',
      outcome: typeof event.outcome === 'string' ? event.outcome : '',
      state,
      summary: typeof event.summary === 'string' ? event.summary : '',
      body: null,
      durationMs,
      path: '',
    };
    const row = buildToolRow(toolBlock(tool), ctx, view);
    if (existing) {
      replaceRow(existing.row, row);
      existing.tool = tool;
      existing.row = row;
    } else {
      toolEntries.set(callId, { tool, row });
      root.appendChild(row);
    }
  };

  return {
    element: root,
    beginRound() {
      finalizeReasoning();
    },
    endReasoning() {
      finalizeReasoning();
    },
    addProcessText,
    reasoningDelta(delta) {
      const text = typeof delta === 'string' ? delta : '';
      if (!text) return;
      if (!currentReasoning) {
        reasoningSequence += 1;
        currentReasoning = { id: `live-reasoning-${reasoningSequence}`, text: '', row: null };
      }
      currentReasoning.text += text;
      const row = buildReasoningRow(
        reasoningBlock(currentReasoning.id, currentReasoning.text, 'running'),
        ctx,
        view,
      );
      replaceRow(currentReasoning.row, row);
      currentReasoning.row = row;
    },
    toolStarted(callId, name) {
      const id = typeof callId === 'string' ? callId : '';
      if (!id) return;
      finalizeReasoning();
      const existing = toolEntries.get(id) || null;
      const tool = {
        callId: id,
        name: typeof name === 'string' ? name : existing ? existing.tool.name : '',
        outcome: '',
        state: 'running',
        summary: '',
        body: null,
        durationMs: null,
        path: '',
      };
      const row = buildToolRow(toolBlock(tool), ctx, view);
      if (existing) {
        replaceRow(existing.row, row);
        existing.tool = tool;
        existing.row = row;
      } else {
        toolEntries.set(id, { tool, row });
        root.appendChild(row);
      }
    },
    toolFinished(payload) {
      finishTool(payload);
    },
    clear() {
      currentReasoning = null;
      toolEntries.clear();
      while (root.lastChild) root.removeChild(root.lastChild);
    },
  };
}
