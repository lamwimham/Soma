/* Structured conversation turns: reasoning rows, tool process rows, and foldable process disclosures. */
import { setIcon } from './dom.js';
import { bindCopyButton, updateMarkdown } from './markdown.js';
import { isArtifactToolCall } from './workbench.js';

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
      expandedHooks: new Set(),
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

const MAX_CARD_TEXT = 1600;
const MAX_MATCH_TEXT = 240;
const MAX_CARD_MATCHES = 8;

function boundCardText(value, maxChars = MAX_CARD_TEXT) {
  const raw = typeof value === 'string' ? value : String(value ?? '');
  if (raw.length <= maxChars) return { text: raw, truncated: false };
  return { text: `${raw.slice(0, maxChars)}…`, truncated: true };
}

function parseToolResult(tool) {
  if (!tool || typeof tool.body !== 'string' || !tool.body.trim()) return null;
  try {
    const value = JSON.parse(tool.body);
    return value && typeof value === 'object' && !Array.isArray(value) ? value : null;
  } catch (_) {
    return null;
  }
}

function appendCardField(doc, card, label, value, valueClass) {
  const field = make(doc, 'div', 'tool-card-field');
  field.appendChild(make(doc, 'span', 'tool-card-label', label));
  field.appendChild(
    make(doc, 'span', valueClass ? `tool-card-value ${valueClass}` : 'tool-card-value', value),
  );
  card.appendChild(field);
  return field;
}

function appendCardOutput(doc, card, labels, label, className, value) {
  const section = make(doc, 'div', 'tool-card-section');
  section.appendChild(make(doc, 'span', 'tool-card-label', label));
  const bounded = boundCardText(typeof value === 'string' ? value : '');
  section.appendChild(make(doc, 'pre', `tool-card-pre ${className}`, bounded.text));
  if (bounded.truncated) {
    section.appendChild(
      make(doc, 'span', 'tool-card-truncated', labels.cardTruncated || ''),
    );
  }
  card.appendChild(section);
}

function appendCardActions(doc, card, tool, ctx, openFilePath) {
  const actions = make(doc, 'div', 'tool-card-actions');
  if (
    openFilePath &&
    tool.state === 'ok' &&
    ctx.actions &&
    typeof ctx.actions.openFile === 'function'
  ) {
    const open = make(doc, 'button', 'tool-card-action tool-card-open-file', ctx.labels.openFile || '');
    open.type = 'button';
    open.title = ctx.labels.openFile || '';
    open.addEventListener('click', (event) => {
      if (event && typeof event.stopPropagation === 'function') event.stopPropagation();
      ctx.actions.openFile(openFilePath);
    });
    actions.appendChild(open);
  }
  const artifactCall = {
    name: tool.name,
    outcome: tool.outcome,
    path: tool.path,
    exit_code: tool.exitCode,
  };
  if (ctx.actions && typeof ctx.actions.openResults === 'function' && isArtifactToolCall(artifactCall)) {
    const results = make(
      doc,
      'button',
      'tool-card-action tool-card-open-results',
      ctx.labels.openResults || '',
    );
    results.type = 'button';
    results.title = ctx.labels.openResults || '';
    results.addEventListener('click', (event) => {
      if (event && typeof event.stopPropagation === 'function') event.stopPropagation();
      ctx.actions.openResults(tool.callId, tool.path);
    });
    actions.appendChild(results);
  }
  if (actions.children.length) card.appendChild(actions);
}

function buildWriteFileCard(tool, ctx, data) {
  const path = tool.path;
  const bytes =
    typeof data.bytes === 'number' && Number.isFinite(data.bytes) && data.bytes >= 0
      ? data.bytes
      : null;
  if (!path && bytes === null) return null;
  const card = make(ctx.doc, 'div', 'tool-card tool-card-file');
  card.dataset.variant = 'file';
  if (path) appendCardField(ctx.doc, card, ctx.labels.cardPath || '', path);
  if (bytes !== null) {
    const formatted =
      typeof ctx.labels.cardBytesValue === 'function'
        ? ctx.labels.cardBytesValue(bytes)
        : String(bytes);
    appendCardField(ctx.doc, card, ctx.labels.cardBytes || '', formatted);
  }
  appendCardActions(ctx.doc, card, tool, ctx, path);
  return card;
}

function buildRunScriptCard(tool, ctx, data) {
  const hasShape =
    typeof data.path === 'string' ||
    typeof data.interpreter === 'string' ||
    'exit_code' in data ||
    typeof data.stdout === 'string' ||
    typeof data.stderr === 'string';
  if (!hasShape) return null;
  const card = make(ctx.doc, 'div', 'tool-card tool-card-script');
  card.dataset.variant = 'script';
  const path = tool.path;
  if (path) appendCardField(ctx.doc, card, ctx.labels.cardScript || '', path);
  if (typeof data.interpreter === 'string' && data.interpreter) {
    appendCardField(ctx.doc, card, ctx.labels.cardInterpreter || '', data.interpreter);
  }
  const exitCode =
    typeof tool.exitCode === 'number' && Number.isInteger(tool.exitCode)
      ? tool.exitCode
      : null;
  const exitField = appendCardField(
    ctx.doc,
    card,
    ctx.labels.cardExitCode || '',
    exitCode === null ? ctx.labels.cardExitUnknown || '' : String(exitCode),
    'tool-card-exit',
  );
  const exitValue = exitField.querySelector('.tool-card-exit');
  if (exitValue && exitCode !== null && exitCode !== 0) exitValue.classList.add('is-error');
  if (typeof ctx.labels.formatDuration === 'function' && tool.durationMs !== null) {
    const duration = ctx.labels.formatDuration(tool.durationMs);
    if (duration) {
      appendCardField(
        ctx.doc,
        card,
        ctx.labels.cardDuration || '',
        duration,
        'tool-card-duration',
      );
    }
  }
  appendCardOutput(
    ctx.doc,
    card,
    ctx.labels,
    ctx.labels.cardStdout || '',
    'tool-card-stdout',
    typeof data.stdout === 'string' ? data.stdout : '',
  );
  appendCardOutput(
    ctx.doc,
    card,
    ctx.labels,
    ctx.labels.cardStderr || '',
    'tool-card-stderr',
    typeof data.stderr === 'string' ? data.stderr : '',
  );
  appendCardActions(ctx.doc, card, tool, ctx, null);
  return card;
}

function buildMemorySearchCard(tool, ctx, data) {
  if (!Array.isArray(data.matches)) return null;
  const valid = data.matches.filter((entry) => entry && typeof entry === 'object');
  if (data.matches.length && !valid.length) return null;
  const card = make(ctx.doc, 'div', 'tool-card tool-card-search');
  card.dataset.variant = 'search';
  const countText =
    typeof ctx.labels.cardMatchCount === 'function'
      ? ctx.labels.cardMatchCount(valid.length)
      : String(valid.length);
  appendCardField(ctx.doc, card, ctx.labels.cardMatches || '', countText);
  if (!valid.length) {
    card.appendChild(make(ctx.doc, 'p', 'tool-card-empty', ctx.labels.cardNoMatches || ''));
    appendCardActions(ctx.doc, card, tool, ctx, null);
    return card;
  }
  const list = make(ctx.doc, 'ul', 'tool-card-matches');
  valid.slice(0, MAX_CARD_MATCHES).forEach((entry) => {
    const item = make(ctx.doc, 'li', 'tool-card-match');
    const bounded = boundCardText(
      typeof entry.content === 'string' ? entry.content : '',
      MAX_MATCH_TEXT,
    );
    item.appendChild(
      make(ctx.doc, 'span', 'tool-card-match-content', bounded.text),
    );
    const meta = [];
    if (typeof entry.kind === 'string' && entry.kind) meta.push(entry.kind);
    if (typeof entry.source_ref === 'string' && entry.source_ref) meta.push(entry.source_ref);
    if (meta.length) {
      item.appendChild(make(ctx.doc, 'span', 'tool-card-match-meta', meta.join(' · ')));
    }
    list.appendChild(item);
  });
  card.appendChild(list);
  appendCardActions(ctx.doc, card, tool, ctx, null);
  return card;
}

function buildLoadSkillCard(tool, ctx, data) {
  const id = typeof data.id === 'string' ? data.id : '';
  const name = typeof data.name === 'string' ? data.name : '';
  if (!id && !name) return null;
  const card = make(ctx.doc, 'div', 'tool-card tool-card-skill');
  card.dataset.variant = 'skill';
  appendCardField(ctx.doc, card, ctx.labels.cardSkill || '', id || name);
  if (id && name) appendCardField(ctx.doc, card, ctx.labels.cardSummary || '', name);
  const fields = [
    ['cardScope', data.scope],
    ['cardVersion', data.version],
    ['cardDescription', data.description],
    ['cardDigest', data.content_digest],
  ];
  fields.forEach(([labelKey, value]) => {
    if (typeof value === 'string' && value) {
      appendCardField(ctx.doc, card, ctx.labels[labelKey] || '', boundCardText(value, 400).text);
    }
  });
  if (typeof data.content === 'string' && data.content.trim()) {
    const section = make(ctx.doc, 'div', 'tool-card-section');
    section.appendChild(
      make(ctx.doc, 'span', 'tool-card-label', ctx.labels.cardInstructions || ''),
    );
    const bounded = boundCardText(data.content);
    section.appendChild(
      make(ctx.doc, 'pre', 'tool-card-pre tool-card-instructions', bounded.text),
    );
    if (bounded.truncated) {
      section.appendChild(
        make(ctx.doc, 'span', 'tool-card-truncated', ctx.labels.cardTruncated || ''),
      );
    }
    card.appendChild(section);
  }
  appendCardActions(ctx.doc, card, tool, ctx, null);
  return card;
}

function buildGenericCard(tool, ctx) {
  const raw = formatToolBody(tool);
  if (!raw) return null;
  const card = make(ctx.doc, 'div', 'tool-card tool-card-generic');
  card.dataset.variant = 'generic';
  if (tool.name) appendCardField(ctx.doc, card, ctx.labels.cardTool || '', tool.name);
  if (tool.summary) appendCardField(ctx.doc, card, ctx.labels.cardSummary || '', tool.summary);
  const bounded = boundCardText(raw);
  card.appendChild(make(ctx.doc, 'pre', 'tool-card-pre', bounded.text));
  if (bounded.truncated) {
    card.appendChild(make(ctx.doc, 'span', 'tool-card-truncated', ctx.labels.cardTruncated || ''));
  }
  appendCardActions(ctx.doc, card, tool, ctx, null);
  return card;
}

function buildToolCard(tool, ctx) {
  const data = parseToolResult(tool);
  if (data) {
    let specialized = null;
    if (tool.name === 'write_file') specialized = buildWriteFileCard(tool, ctx, data);
    else if (tool.name === 'run_script') specialized = buildRunScriptCard(tool, ctx, data);
    else if (tool.name === 'memory_search') specialized = buildMemorySearchCard(tool, ctx, data);
    else if (tool.name === 'load_skill') specialized = buildLoadSkillCard(tool, ctx, data);
    if (specialized) return specialized;
  }
  return buildGenericCard(tool, ctx);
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
  const title = state === 'running' ? ctx.labels.thinking || '' : ctx.labels.thought || '';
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
    const card = buildToolCard(tool, ctx);
    if (card) {
      detail.appendChild(card);
      return;
    }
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

function hookOutcomeLabel(outcome, labels) {
  switch (outcome) {
    case 'ok':
      return labels.hookOutcomeOk || 'ok';
    case 'denied':
      return labels.hookOutcomeDenied || 'denied';
    case 'skipped':
      return labels.hookOutcomeSkipped || 'skipped';
    case 'failed':
    default:
      return labels.hookOutcomeFailed || 'failed';
  }
}

function hookSourceLabel(source, labels) {
  switch (source) {
    case 'builtin':
      return labels.hookSourceBuiltin || 'built-in';
    case 'user':
      return labels.hookSourceUser || 'user';
    case 'plugin':
      return labels.hookSourcePlugin || 'plugin';
    default:
      return '';
  }
}

function buildHookSummary(turn, ctx, view) {
  const section = make(ctx.doc, 'div', 'turn-hooks');
  const detailId = `turn-hooks-${(detailSequence += 1)}`;
  const toggle = make(ctx.doc, 'button', 'turn-hooks-toggle');
  toggle.type = 'button';
  toggle.setAttribute('aria-controls', detailId);
  toggle.title = ctx.labels.hookDetails || '';
  toggle.appendChild(createChevron(ctx, 'turn-hooks-chevron'));
  const summary =
    typeof ctx.labels.hookSummary === 'function'
      ? ctx.labels.hookSummary(turn.hookRuns.length)
      : `Hooks · ${turn.hookRuns.length}`;
  toggle.appendChild(make(ctx.doc, 'span', 'turn-hooks-label', summary));
  const attentionCount = turn.hookRuns.filter(
    (run) => run.outcome === 'denied' || run.outcome === 'failed',
  ).length;
  if (attentionCount > 0) {
    const attention =
      typeof ctx.labels.hookAttention === 'function'
        ? ctx.labels.hookAttention(attentionCount)
        : `${attentionCount} failed or denied`;
    const alert = make(ctx.doc, 'span', 'turn-hooks-alert', attention);
    alert.dataset.hookAlert = 'true';
    toggle.appendChild(alert);
  }
  const body = make(ctx.doc, 'div', 'turn-hooks-body');
  body.id = detailId;
  body.setAttribute('role', 'region');
  body.setAttribute('aria-label', ctx.labels.hookDetails || '');
  turn.hookRuns.forEach((run) => {
    const row = make(ctx.doc, 'div', 'hook-run');
    row.dataset.outcome = run.outcome;
    if (run.source) row.dataset.source = run.source;
    if (run.point) row.dataset.point = run.point;
    row.appendChild(
      make(
        ctx.doc,
        'span',
        `hook-outcome hook-outcome-${run.outcome}`,
        hookOutcomeLabel(run.outcome, ctx.labels),
      ),
    );
    row.appendChild(make(ctx.doc, 'span', 'hook-name', run.name));
    const source = hookSourceLabel(run.source, ctx.labels);
    if (source) row.appendChild(make(ctx.doc, 'span', 'hook-source', source));
    if (run.point) row.appendChild(make(ctx.doc, 'span', 'hook-point', run.point));
    if (typeof ctx.labels.formatDuration === 'function') {
      const duration = ctx.labels.formatDuration(run.durationMs);
      if (duration) row.appendChild(make(ctx.doc, 'span', 'hook-duration', duration));
    }
    if (run.decisionCode) row.appendChild(make(ctx.doc, 'span', 'hook-code', run.decisionCode));
    body.appendChild(row);
  });
  section.appendChild(toggle);
  section.appendChild(body);
  const setExpanded = (expanded) => {
    toggle.setAttribute('aria-expanded', expanded ? 'true' : 'false');
    body.hidden = !expanded;
  };
  setExpanded(view.expandedHooks.has(turn.id));
  toggle.addEventListener('click', () => {
    const expanded = toggle.getAttribute('aria-expanded') !== 'true';
    if (expanded) view.expandedHooks.add(turn.id);
    else view.expandedHooks.delete(turn.id);
    setExpanded(expanded);
  });
  return section;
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
    appendQuestions(stepEl, step.questions, ctx);
    if (!answerBlock && !step.questions?.length) stepEl.classList.add('is-process-only');
    if (answerBlock) {
      const answerEl = make(ctx.doc, 'div', 'turn-answer answer-text markdown-body');
      updateMarkdown(answerEl, answerBlock.text, {
        document: ctx.doc,
        labels: ctx.markdownLabels,
        streaming: false,
      });
      stepEl.appendChild(answerEl);
      if (answerBlock.text) {
        const actions = make(ctx.doc, 'div', 'turn-answer-actions');
        const copy = make(
          ctx.doc,
          'button',
          'turn-answer-copy',
          ctx.labels.copyReply || '',
        );
        copy.type = 'button';
        copy.title = ctx.labels.copyReply || '';
        copy.setAttribute('aria-label', ctx.labels.copyReply || '');
        bindCopyButton(
          copy,
          answerBlock.text,
          {
            copy: ctx.labels.copyReply || '',
            copied: ctx.labels.copied || ctx.labels.copyReply || '',
            copyFailed: ctx.labels.copyFailed || ctx.labels.copyReply || '',
          },
          ctx.doc,
        );
        actions.appendChild(copy);
        stepEl.appendChild(actions);
      }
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
  appendQuestions(turnEl, turn.questions, ctx);
  if (Array.isArray(turn.hookRuns) && turn.hookRuns.length) {
    turnEl.appendChild(buildHookSummary(turn, ctx, view));
  }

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

function appendQuestions(container, questions, ctx) {
  if (!ctx.renderQuestion || !questions?.length) return;
  const group = make(ctx.doc, 'div', 'turn-questions');
  for (const question of questions) group.appendChild(ctx.renderQuestion(question));
  container.appendChild(group);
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
    renderQuestion: options.renderQuestion,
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
