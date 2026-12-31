/* Pure projection from committed conversation messages to structured turns, steps, and blocks. */

const TURN_STATUSES = new Set([
  'completed',
  'running',
  'failed',
  'stopped',
  'cancelled',
  'timed_out',
  'interrupted',
]);
const BLOCK_KINDS = new Set(['reasoning', 'text', 'tool_call']);
const HOOK_OUTCOMES = new Set(['ok', 'denied', 'failed', 'skipped']);

function normalizeHookRuns(value) {
  if (!Array.isArray(value)) return [];
  const runs = [];
  for (const raw of value) {
    if (!raw || typeof raw !== 'object') continue;
    const name = typeof raw.name === 'string' ? raw.name.trim() : '';
    if (!name) continue;
    const durationMs =
      typeof raw.duration_ms === 'number' && Number.isFinite(raw.duration_ms) && raw.duration_ms >= 0
        ? raw.duration_ms
        : 0;
    runs.push({
      point: typeof raw.point === 'string' ? raw.point : '',
      name,
      source: typeof raw.source === 'string' ? raw.source : '',
      durationMs,
      // 未知结果按失败展示，避免把无法识别的 hook 结果显示成成功。
      outcome: HOOK_OUTCOMES.has(raw.outcome) ? raw.outcome : 'failed',
      decisionCode: typeof raw.decision_code === 'string' ? raw.decision_code : '',
    });
  }
  return runs;
}

function normalizeMessageId(value) {
  if (typeof value === 'number' && Number.isFinite(value)) return value;
  if (typeof value === 'string' && value !== '') return value;
  return null;
}

function readDurationMs(value) {
  if (!value || typeof value !== 'object') return null;
  for (const raw of [value.duration_ms, value.elapsed_ms]) {
    if (typeof raw === 'number' && Number.isFinite(raw) && raw >= 0) return raw;
  }
  return null;
}

function readTimestamp(value) {
  if (typeof value !== 'string' || value === '') return '';
  return value;
}

function durationBetween(start, end) {
  if (!start || !end) return null;
  const startMs = Date.parse(start);
  const endMs = Date.parse(end);
  if (!Number.isFinite(startMs) || !Number.isFinite(endMs) || endMs < startMs) return null;
  return endMs - startMs;
}

function normalizeTurnStatus(value) {
  return typeof value === 'string' && TURN_STATUSES.has(value) ? value : '';
}

// 没有结果体或结果体不含 exit_code 时无法判断退出状态，不能据此把工具判成失败。
const UNKNOWN_SCRIPT_EXIT_CODE = Symbol('unknown script exit code');

function toolExitCode(tool) {
  const body = typeof tool.body === 'string' ? tool.body : '';
  if (!body) return UNKNOWN_SCRIPT_EXIT_CODE;
  try {
    const data = JSON.parse(body);
    if (!data || typeof data !== 'object' || !Object.prototype.hasOwnProperty.call(data, 'exit_code')) {
      return UNKNOWN_SCRIPT_EXIT_CODE;
    }
    if (typeof data.exit_code === 'number') return data.exit_code;
    return data.exit_code === null ? null : UNKNOWN_SCRIPT_EXIT_CODE;
  } catch (_) {
    // 历史结果体会在 4000 字符处截断，字段顺序保证 exit_code 位于正文之前。
    const match = /"exit_code"\s*:\s*(-?\d+)/.exec(body);
    if (match) return Number.parseInt(match[1], 10);
    if (/"exit_code"\s*:\s*null/.test(body)) return null;
    return UNKNOWN_SCRIPT_EXIT_CODE;
  }
}


function resolveToolState(tool) {
  if (tool.outcome === 'error') {
    const code = typeof tool.body === 'string' ? tool.body.trim() : '';
    return code === 'cancelled' || code === 'not_executed' ? 'stopped' : 'error';
  }
  if (tool.outcome === 'result') {
    // 脚本退出码非零或被信号终止（null）按失败展示；结果数据本身保持不变。
    if (tool.name === 'run_script') {
      const exitCode = toolExitCode(tool);
      if (exitCode !== UNKNOWN_SCRIPT_EXIT_CODE && exitCode !== 0) return 'error';
    }
    return 'ok';
  }
  return 'preparing';
}

function projectTool(tool) {
  if (!tool || typeof tool !== 'object') return null;
  const callId = typeof tool.call_id === 'string' ? tool.call_id.trim() : '';
  const name = typeof tool.name === 'string' ? tool.name.trim() : '';
  if (!callId || !name) return null;
  return {
    callId,
    name,
    outcome: tool.outcome === 'error' || tool.outcome === 'result' ? tool.outcome : '',
    state: resolveToolState(tool),
    summary: typeof tool.summary === 'string' ? tool.summary : '',
    body: typeof tool.body === 'string' ? tool.body : null,
    interactionId: tool.interaction_id || null,
    durationMs: readDurationMs(tool),
    path: typeof tool.path === 'string' ? tool.path : '',
    exitCode:
      typeof tool.exit_code === 'number' && Number.isInteger(tool.exit_code)
        ? tool.exit_code
        : null,
  };
}

function projectBlocks(message, stepId, toolByCallId) {
  const rawBlocks = Array.isArray(message.blocks)
    ? message.blocks.filter(
        (block) =>
          block &&
          typeof block === 'object' &&
          typeof block.kind === 'string' &&
          BLOCK_KINDS.has(block.kind),
      )
    : [];
  const blocks = [];
  const usedTools = new Set();

  if (rawBlocks.length) {
    rawBlocks.forEach((raw, index) => {
      if (raw.kind === 'reasoning') {
        const text = typeof raw.text === 'string' ? raw.text : '';
        if (!text.trim()) return;
        blocks.push({
          id: `reasoning-${stepId}-${index}`,
          stepId,
          kind: 'reasoning',
          role: 'process',
          text,
          state: raw.state === 'running' ? 'running' : 'done',
        });
        return;
      }
      if (raw.kind === 'text') {
        const text = typeof raw.text === 'string' ? raw.text : '';
        if (!text.trim()) return;
        blocks.push({
          id: `text-${stepId}-${index}`,
          stepId,
          kind: 'text',
          role: 'process',
          text,
        });
        return;
      }
      const callId = typeof raw.call_id === 'string' ? raw.call_id.trim() : '';
      const tool = callId ? toolByCallId.get(callId) : null;
      if (!tool || usedTools.has(callId)) return;
      usedTools.add(callId);
      blocks.push({
        id: `tool-${stepId}-${callId}`,
        stepId,
        kind: 'tool_call',
        role: 'process',
        tool,
      });
    });
  } else {
    const text = typeof message.text === 'string' ? message.text : '';
    if (text.trim()) {
      blocks.push({
        id: `text-${stepId}-0`,
        stepId,
        kind: 'text',
        role: 'process',
        text,
      });
    }
  }

  // 兼容未在 blocks 中引用但仍存在于 tool_calls 的记录，避免历史内容丢失。
  for (const [callId, tool] of toolByCallId) {
    if (usedTools.has(callId)) continue;
    usedTools.add(callId);
    blocks.push({
      id: `tool-${stepId}-${callId}`,
      stepId,
      kind: 'tool_call',
      role: 'process',
      tool,
    });
  }
  return blocks;
}

function projectStep(message, index) {
  const messageId = normalizeMessageId(message.message_id);
  const stepId = `step-${messageId === null ? index : messageId}`;
  const toolByCallId = new Map();
  if (Array.isArray(message.tool_calls)) {
    message.tool_calls.forEach((rawTool) => {
      const tool = projectTool(rawTool);
      if (tool && !toolByCallId.has(tool.callId)) toolByCallId.set(tool.callId, tool);
    });
  }
  const blocks = projectBlocks(message, stepId, toolByCallId);
  if (!blocks.length) return null;
  return {
    id: stepId,
    messageId,
    createdAt: readTimestamp(message.created_at),
    blocks,
  };
}

function createUserView(message) {
  if (!message || typeof message !== 'object') return null;
  return {
    messageId: normalizeMessageId(message.message_id),
    text: typeof message.text === 'string' ? message.text : '',
    createdAt: readTimestamp(message.created_at),
  };
}

function createTurnShell(userMessage, fallbackIndex, userMessageIndex) {
  const user = createUserView(userMessage);
  const id = user && user.messageId !== null
    ? `turn-${user.messageId}`
    : user
      ? `turn-index-${userMessageIndex}`
      : `turn-synthetic-${normalizeMessageId(userMessage?.message_id) ?? fallbackIndex}`;
  return { id, user, steps: [] };
}

function finalizeTurn(shell, meta) {
  const override =
    meta && typeof meta === 'object' && meta[shell.id] && typeof meta[shell.id] === 'object'
      ? meta[shell.id]
      : null;
  const status = normalizeTurnStatus(override && override.status) || 'completed';
  const lastStep = shell.steps[shell.steps.length - 1] || null;
  let finalBlock = null;
  if (lastStep) {
    for (let index = lastStep.blocks.length - 1; index >= 0; index -= 1) {
      const block = lastStep.blocks[index];
      if (block.kind === 'text' && typeof block.text === 'string' && block.text.trim()) {
        finalBlock = block;
        break;
      }
    }
    if (finalBlock) finalBlock.role = 'answer';
  }
  const processItems = [];
  shell.steps.forEach((step) => {
    step.blocks.forEach((block) => {
      if (block.role === 'process') processItems.push(block);
    });
  });
  const startedAt =
    (shell.user && shell.user.createdAt) ||
    (shell.steps[0] && shell.steps[0].createdAt) ||
    '';
  const endedAt =
    (lastStep && lastStep.createdAt) ||
    startedAt;
  let durationMs = durationBetween(startedAt, endedAt);
  if (
    override &&
    typeof override.durationMs === 'number' &&
    Number.isFinite(override.durationMs) &&
    override.durationMs >= 0
  ) {
    durationMs = override.durationMs;
  }
  const toolCount = processItems.reduce(
    (count, block) => count + (block.kind === 'tool_call' ? 1 : 0),
    0,
  );
  const hookRuns = normalizeHookRuns(override && override.hookRuns);
  return {
    id: shell.id,
    user: shell.user,
    steps: shell.steps,
    status,
    startedAt,
    endedAt,
    durationMs,
    processItems,
    finalAnswer: finalBlock
      ? {
          blockId: finalBlock.id,
          stepId: finalBlock.stepId,
          text: finalBlock.text,
        }
      : null,
    toolCount,
    ...(hookRuns.length ? { hookRuns } : {}),
  };
}

/** Project committed history into turns with stable IDs, optional blocks, and legacy fallback. */
export function projectConversation(messages, options = {}) {
  const list = Array.isArray(messages) ? messages : [];
  const meta = options && options.turnMeta && typeof options.turnMeta === 'object'
    ? options.turnMeta
    : {};
  const shells = [];
  let current = null;
  list.forEach((message, index) => {
    if (!message || typeof message !== 'object') return;
    if (message.role === 'user') {
      current = createTurnShell(message, index, index);
      shells.push(current);
      return;
    }
    if (message.role !== 'assistant') return;
    const step = projectStep(message, index);
    if (!step) return;
    if (!current) {
      const seed = normalizeMessageId(message.message_id);
      current = createTurnShell(null, seed === null ? index : seed, index);
      shells.push(current);
    }
    current.steps.push(step);
  });
  const turns = shells.map((shell) => finalizeTurn(shell, meta));
  const questions = options.questions || [];
  const byId = new Map(questions.map((question) => [question.batch_id || question.question_id, question]));
  const placed = new Set();
  const byInput = new Map();
  for (const turn of turns) {
    if (turn.user) byInput.set(turn.user.messageId, turn);
    for (const step of turn.steps) {
      for (const block of step.blocks) {
        const id = block.tool?.interactionId;
        if (!byId.has(id) || placed.has(id)) continue;
        (step.questions ??= []).push(byId.get(id));
        placed.add(id);
      }
    }
  }
  for (const [id, question] of byId) {
    if (placed.has(id)) continue;
    const origin = byInput.get(question.origin_message_id);
    if (origin) {
      (origin.questions ??= []).push(question);
    } else if (!question.origin_message_id || ['open', 'pending'].includes(question.status)) {
      // 旧记录或超出当前历史页的待答问题仍可在对话中访问。
      const fallback = {
        id: `question-${id}`, user: null, steps: [], processItems: [],
        status: 'completed', questions: [question], startedAt: question.created_at || '',
      };
      const created = Date.parse(fallback.startedAt);
      const next = turns.findIndex((turn) => Date.parse(turn.startedAt) > created);
      turns.splice(next < 0 ? turns.length : next, 0, fallback);
    } else {
      continue;
    }
    placed.add(id);
  }
  const replies = new Map(list.filter((message) => message?.role === 'user' && message.interaction_id)
    .map((message) => [message.message_id, message.interaction_id]));
  for (const turn of turns) {
    if (turn.user && placed.has(replies.get(turn.user.messageId))) turn.user = null;
  }
  return turns;
}
