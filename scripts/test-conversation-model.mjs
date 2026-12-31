// Deterministic checks for the conversation turn/step/block projection.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const source = readFileSync(new URL('../ui/conversation-model.js', import.meta.url), 'utf8');
const model = await import(`data:text/javascript;base64,${Buffer.from(source).toString('base64')}`);
const { projectConversation } = model;

let passed = 0;
function check(name, fn) {
  fn();
  passed += 1;
  console.log(`ok ${passed} - ${name}`);
}

check('anchors question cards to their tool step and keeps the resumed turn without a duplicate bubble', () => {
  const card = { batch_id: 'batch', status: 'submitted', origin_message_id: 1 };
  const messages = [
    { message_id: 1, role: 'user', text: 'Plan a trip' },
    { message_id: 2, role: 'assistant', tool_calls: [
      { call_id: 'ask', name: 'ask_question', outcome: 'result', interaction_id: 'batch' },
    ] },
    { message_id: 3, role: 'assistant', text: 'Please fill in the details.' },
    { message_id: 4, role: 'user', text: 'Kyoto', interaction_id: 'batch' },
    { message_id: 5, role: 'assistant', text: 'Here is your itinerary.' },
  ];
  const turns = projectConversation(messages, { questions: [card] });
  assert.deepEqual(turns[0].steps[0].questions, [card]);
  assert.equal(turns[1].id, 'turn-4');
  assert.equal(turns[1].user, null);
  assert.equal(turns[1].finalAnswer.text, 'Here is your itinerary.');
  assert.equal(projectConversation(messages)[1].user.text, 'Kyoto');

  const legacy = { question_id: 'legacy', status: 'answered', origin_message_id: 1 };
  assert.deepEqual(projectConversation(messages, { questions: [legacy] })[0].questions, [legacy]);
});

check('projects legacy history into turns, steps, process items, and a visible final answer', () => {
  const messages = [
    { message_id: 1, role: 'user', text: 'first', created_at: '2026-12-28T09:00:00.000Z' },
    {
      message_id: 2,
      role: 'assistant',
      text: 'Checking files.',
      tool_calls: [
        {
          call_id: 'c1',
          name: 'workspace_list',
          outcome: 'result',
          summary: 'Listed root',
          body: '{"entries":2}',
          duration_ms: 120,
        },
        {
          call_id: 'c2',
          name: 'run_script',
          outcome: 'error',
          summary: 'Tool failed: timeout',
          body: 'timeout',
          duration_ms: 850,
        },
      ],
      created_at: '2026-12-28T09:00:03.000Z',
    },
    {
      message_id: 3,
      role: 'assistant',
      text: 'Final answer',
      tool_calls: [],
      created_at: '2026-12-28T09:00:05.500Z',
    },
    null,
    { message_id: 4, role: 'assistant', text: '   ', tool_calls: [] },
    { message_id: 5, role: 'user', text: 'second', created_at: '2026-12-28T09:01:00.000Z' },
    {
      message_id: 6,
      role: 'assistant',
      text: 'Working on it.',
      tool_calls: [
        {
          call_id: 'c3',
          name: 'write_file',
          outcome: 'result',
          summary: 'File written: notes/todo.txt',
          path: 'notes/todo.txt',
          body: '{"path":"notes/todo.txt","bytes":3}',
        },
      ],
      created_at: '2026-12-28T09:01:02.000Z',
    },
    {
      message_id: 7,
      role: 'assistant',
      text: 'Done.',
      tool_calls: [],
      created_at: '2026-12-28T09:01:03.000Z',
    },
  ];

  const turns = projectConversation(messages);
  assert.equal(turns.length, 2);
  const first = turns[0];
  assert.equal(first.id, 'turn-1');
  assert.equal(first.user.messageId, 1);
  assert.equal(first.user.text, 'first');
  assert.equal(first.status, 'completed');
  assert.equal(first.steps.length, 2);
  assert.equal(first.steps[0].id, 'step-2');
  assert.deepEqual(first.steps[0].blocks.map((block) => block.kind), [
    'text',
    'tool_call',
    'tool_call',
  ]);
  assert.equal(first.steps[0].blocks[0].role, 'process');
  assert.equal(first.steps[0].blocks[1].tool.callId, 'c1');
  assert.equal(first.steps[0].blocks[1].tool.state, 'ok');
  assert.equal(first.steps[0].blocks[1].tool.durationMs, 120);
  assert.equal(first.steps[0].blocks[2].tool.state, 'error');
  assert.equal(first.steps[0].blocks[2].tool.durationMs, 850);
  assert.equal(first.steps[1].blocks[0].role, 'answer');
  assert.equal(first.finalAnswer.text, 'Final answer');
  assert.deepEqual(first.processItems.map((block) => block.kind), [
    'text',
    'tool_call',
    'tool_call',
  ]);
  assert.equal(first.toolCount, 2);
  assert.equal(first.durationMs, 5500);
  assert.equal(first.startedAt, '2026-12-28T09:00:00.000Z');
  assert.equal(first.endedAt, '2026-12-28T09:00:05.500Z');

  const second = turns[1];
  assert.equal(second.id, 'turn-5');
  assert.equal(second.steps.length, 2);
  assert.equal(second.steps[0].blocks[0].role, 'process');
  assert.equal(second.steps[0].blocks[1].tool.path, 'notes/todo.txt');
  assert.equal(second.steps[1].blocks[0].role, 'answer');
  assert.equal(second.finalAnswer.text, 'Done.');
  assert.equal(second.processItems.length, 2);
  assert.equal(second.toolCount, 1);
  assert.equal(second.durationMs, 3000);
});

check('projects optional ordered blocks with reasoning, tools, and final answer roles', () => {
  const messages = [
    { message_id: 10, role: 'user', text: 'explain', created_at: '2026-12-28T10:00:00Z' },
    {
      message_id: 11,
      role: 'assistant',
      text: 'Final **answer**',
      blocks: [
        {
          kind: 'reasoning',
          text: 'First thought',
          state: 'running',
          duration_ms: 1200,
        },
        { kind: 'reasoning', text: '   ' },
        { kind: 'text', text: 'Intermediate note' },
        { kind: 'tool_call', call_id: 'c1' },
        { kind: 'tool_call', call_id: 'c2' },
        { kind: 'tool_call', call_id: 'missing' },
        { kind: 'unknown', text: 'ignored' },
        { kind: 'text', text: 'Final **answer**' },
      ],
      tool_calls: [
        {
          call_id: 'c1',
          name: 'run_script',
          outcome: 'result',
          summary: 'Tool completed.',
          path: 'scripts/demo.py',
          exit_code: 0,
          body: '{"path":"scripts/demo.py","exit_code":0}',
          duration_ms: 320,
          state: 'running',
        },
        {
          call_id: 'c2',
          name: 'memory_search',
          outcome: 'result',
          summary: '1 memory matches',
          body: '{"matches":[]}',
          elapsed_ms: 40,
        },
      ],
      created_at: '2026-12-28T10:00:02Z',
    },
  ];
  const turns = projectConversation(messages);
  assert.equal(turns.length, 1);
  const turn = turns[0];
  assert.equal(turn.status, 'completed');
  assert.equal(turn.steps.length, 1);
  const blocks = turn.steps[0].blocks;
  assert.deepEqual(blocks.map((block) => block.kind), [
    'reasoning',
    'text',
    'tool_call',
    'tool_call',
    'text',
  ]);
  assert.equal(blocks[0].state, 'running');
  assert.equal(blocks[0].durationMs, undefined, 'legacy reasoning duration is ignored');
  assert.equal(blocks[0].role, 'process');
  assert.equal(blocks[1].role, 'process');
  assert.equal(blocks[2].tool.state, 'ok', 'committed state ignores wire state');
  assert.equal(blocks[2].tool.durationMs, 320);
  assert.equal(blocks[2].tool.path, 'scripts/demo.py');
  assert.equal(blocks[3].tool.state, 'ok');
  assert.equal(blocks[3].tool.durationMs, 40);
  assert.equal(blocks[4].role, 'answer');
  assert.equal(turn.finalAnswer.text, 'Final **answer**');
  assert.equal(turn.finalAnswer.stepId, 'step-11');
  assert.deepEqual(turn.processItems.map((block) => block.kind), [
    'reasoning',
    'text',
    'tool_call',
    'tool_call',
  ]);
  assert.equal(turn.toolCount, 2);
});

check('appends unreferenced tool calls and handles malformed records safely', () => {
  assert.deepEqual(projectConversation(null), []);
  assert.deepEqual(projectConversation([null, {}, { role: 'system', text: 'ignore' }]), []);

  const turns = projectConversation([
    {
      message_id: 20,
      role: 'assistant',
      text: '',
      blocks: [
        { kind: 'tool_call', call_id: 'c1' },
        { kind: 'bogus', text: 'ignored' },
        null,
      ],
      tool_calls: [
        null,
        { call_id: '', name: 'drop' },
        { call_id: 'c1', name: 'run_script', outcome: 'result', summary: 'ran' },
        { call_id: 'c2', name: 'write_file', outcome: 'result', summary: 'wrote' },
      ],
    },
  ]);
  assert.equal(turns.length, 1);
  assert.equal(turns[0].id, 'turn-synthetic-20');
  assert.equal(turns[0].user, null);
  assert.deepEqual(turns[0].processItems.map((block) => block.tool.callId), ['c1', 'c2']);
  assert.equal(turns[0].finalAnswer, null);

  const onlyInvalid = projectConversation([
    { message_id: 21, role: 'assistant', text: '', tool_calls: [{ name: 'no-id' }] },
  ]);
  assert.deepEqual(onlyInvalid, []);
});

check('normalizes tool states, durations, and structured paths without parsing bodies', () => {
  const tools = [
    {
      call_id: 'a',
      name: 'write_file',
      outcome: 'result',
      summary: 'File written: docs/a.md',
      body: '…',
      path: 'docs/a.md',
      duration_ms: 40,
    },
    {
      call_id: 'b',
      name: 'write_file',
      outcome: 'result',
      summary: 'File written: docs/a.md',
      body: '{"path":"notes/b.txt","bytes":2}',
    },
    {
      call_id: 'c',
      name: 'run_script',
      outcome: 'error',
      summary: 'cancelled',
      body: 'cancelled',
      state: 'stopped',
    },
    {
      call_id: 'd',
      name: 'run_script',
      outcome: 'error',
      summary: 'cancelled',
      body: 'cancelled',
    },
    {
      call_id: 'e',
      name: 'run_script',
      outcome: 'error',
      summary: 'failed',
      body: 'timeout',
    },
    {
      call_id: 'f',
      name: 'memory_search',
      outcome: 'result',
      elapsed_ms: 1250,
    },
    { call_id: 'g', name: 'custom', state: 'preparing' },
    { call_id: 'h', name: 'custom', state: 'running', duration_ms: -1 },
    {
      call_id: 'i',
      name: 'run_script',
      outcome: 'result',
      summary: 'Tool completed.',
      path: 'scripts/check.py',
      exit_code: 2,
      body: '{"path":"scripts/check.py","exit_code":2}',
    },
  ];
  const turns = projectConversation([
    { message_id: 30, role: 'user', text: 'tools' },
    { message_id: 31, role: 'assistant', tool_calls: tools },
  ]);
  const projected = turns[0].processItems.map((block) => block.tool);
  assert.equal(projected.length, tools.length);
  assert.equal(projected[0].state, 'ok');
  assert.equal(projected[0].path, 'docs/a.md');
  assert.equal(projected[0].durationMs, 40);
  assert.equal(projected[1].path, '', 'missing structured path is not recovered from body or summary');
  assert.equal(projected[2].state, 'stopped');
  assert.equal(projected[3].state, 'stopped');
  assert.equal(projected[4].state, 'error');
  assert.equal(projected[5].durationMs, 1250);
  assert.equal(projected[6].state, 'preparing');
  assert.equal(projected[7].state, 'preparing');
  assert.equal(projected[7].durationMs, null);
  assert.equal(projected[8].path, 'scripts/check.py');
  assert.equal(projected[8].exitCode, 2);
  assert.equal(turns[0].durationMs, null, 'missing timestamps produce no computed duration');
});

check('applies optional turn metadata overrides without changing IDs', () => {
  const messages = [
    { message_id: 40, role: 'user', text: 'retry me', created_at: '2026-12-28T11:00:00Z' },
    {
      message_id: 41,
      role: 'assistant',
      text: 'partial',
      created_at: '2026-12-28T11:00:04Z',
    },
  ];
  const turns = projectConversation(messages, {
    turnMeta: {
      'turn-40': { status: 'failed', durationMs: 1234 },
      'turn-999': { status: 'running', durationMs: 1 },
    },
  });
  assert.equal(turns.length, 1);
  assert.equal(turns[0].id, 'turn-40');
  assert.equal(turns[0].status, 'failed');
  assert.equal(turns[0].durationMs, 1234);
  assert.equal(turns[0].steps[0].id, 'step-41');
  const invalidMeta = projectConversation(messages, {
    turnMeta: { 'turn-40': { status: 'mystery', durationMs: -5 } },
  });
  assert.equal(invalidMeta[0].status, 'completed');
  assert.equal(invalidMeta[0].durationMs, 4000);
  const zeroDuration = projectConversation(messages, {
    turnMeta: { 'turn-40': { status: 'running', durationMs: 0 } },
  });
  assert.equal(zeroDuration[0].durationMs, 0);
});

check('marks non-zero or signal-ended script results as failed while exit code zero stays successful', () => {
  const tools = [
    {
      call_id: 's0',
      name: 'run_script',
      outcome: 'result',
      summary: 'Script completed.',
      body: '{"path":"scripts/demo.py","interpreter":"python3","exit_code":0,"stdout":"","stderr":""}',
    },
    {
      call_id: 's1',
      name: 'run_script',
      outcome: 'result',
      summary: 'Script exited with code 1',
      body: '{"path":"scripts/demo.py","interpreter":"python3","exit_code":1,"stdout":"","stderr":"boom"}',
    },
    {
      call_id: 's2',
      name: 'run_script',
      outcome: 'result',
      summary: 'Script exited with code 2',
      body: `{"path":"scripts/truncated.py","interpreter":"python3","exit_code":2,"stdout":"${'x'.repeat(4000)}`,
    },
    {
      call_id: 's3',
      name: 'run_script',
      outcome: 'result',
      summary: 'Script ended without an exit code.',
      body: '{"path":"scripts/killed.py","interpreter":"python3","exit_code":null,"stdout":"","stderr":""}',
    },
    {
      call_id: 's4',
      name: 'write_file',
      outcome: 'result',
      summary: 'File written: notes/a.txt',
      body: '{"path":"notes/a.txt","bytes":2}',
    },
    {
      call_id: 's5',
      name: 'run_script',
      outcome: 'result',
      summary: 'Script completed.',
    },
    {
      call_id: 's6',
      name: 'run_script',
      outcome: 'result',
      summary: 'Script completed.',
      body: '{"path":"scripts/legacy.py","interpreter":"python3","stdout":"ok"}',
    },
  ];
  const turns = projectConversation([
    { message_id: 50, role: 'user', text: 'run scripts' },
    { message_id: 51, role: 'assistant', tool_calls: tools },
  ]);
  const states = turns[0].processItems.map((block) => block.tool.state);
  assert.deepEqual(states, ['ok', 'error', 'error', 'error', 'ok', 'ok', 'ok']);
});

check('projects normalized hook runs from turn meta and omits the field when empty', () => {
  const messages = [
    { message_id: 60, role: 'user', text: 'run a hook' },
    { message_id: 61, role: 'assistant', text: 'Done.' },
  ];
  const plain = projectConversation(messages);
  assert.equal('hookRuns' in plain[0], false);

  const turns = projectConversation(messages, {
    turnMeta: {
      'turn-60': {
        status: 'completed',
        hookRuns: [
          {
            point: 'pre_tool_use',
            name: 'guard',
            source: 'user',
            duration_ms: 12,
            outcome: 'denied',
            decision_code: 'hook_denied',
          },
          { point: 'post_tool_use', name: 'memory-context', source: 'builtin', outcome: 'ok' },
          { name: '  ', outcome: 'failed' },
          { name: 'mystery', duration_ms: -4, outcome: 'unknown' },
          null,
        ],
      },
    },
  });
  assert.deepEqual(turns[0].hookRuns, [
    {
      point: 'pre_tool_use',
      name: 'guard',
      source: 'user',
      durationMs: 12,
      outcome: 'denied',
      decisionCode: 'hook_denied',
    },
    {
      point: 'post_tool_use',
      name: 'memory-context',
      source: 'builtin',
      durationMs: 0,
      outcome: 'ok',
      decisionCode: '',
    },
    {
      point: '',
      name: 'mystery',
      source: '',
      durationMs: 0,
      outcome: 'failed',
      decisionCode: '',
    },
  ]);

  const failed = projectConversation([{ message_id: 70, role: 'user', text: 'blocked' }], {
    turnMeta: {
      'turn-70': {
        status: 'failed',
        hookRuns: [{ point: 'user_prompt_submit', name: 'block', source: 'user', outcome: 'denied' }],
      },
    },
  });
  assert.equal(failed[0].status, 'failed');
  assert.equal(failed[0].hookRuns.length, 1);
  assert.equal(failed[0].hookRuns[0].outcome, 'denied');
});

console.log(`\n${passed} conversation model checks passed`);
