import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const source = readFileSync(new URL('../ui/session-state.js', import.meta.url), 'utf8');
const {
  createSessionStore,
  eventMatchesTarget,
  normalizeTarget,
  responseMatchesTarget,
  targetArgs,
  turnArgs,
} = await import(`data:text/javascript;base64,${Buffer.from(source).toString('base64')}`);

const projectA = 'project-a';
const projectB = 'project-b';
const sessionA = 'session-a';
const sessionB = 'session-b';

assert.deepEqual(normalizeTarget({ sessionId: sessionA, projectId: '' }), {
  sessionId: sessionA,
  projectId: null,
});
assert.deepEqual(targetArgs({ sessionId: sessionA, projectId: projectA }), {
  sessionId: sessionA,
  projectId: projectA,
});
assert.deepEqual(targetArgs({ sessionId: sessionA, projectId: null }), {
  sessionId: sessionA,
});
assert.deepEqual(turnArgs({ sessionId: sessionA, projectId: projectA }), {
  sessionId: sessionA,
  projectId: projectA,
  inbox: false,
});
assert.deepEqual(turnArgs({ sessionId: sessionA, projectId: null }), {
  sessionId: sessionA,
  inbox: true,
});

const store = createSessionStore({ sessionId: sessionA, projectId: projectA });
store.setDraft('draft A');
store.setBusy(true);
store.setActiveStreamId('req-a');
store.setScrollTop(120);
store.setMessages([{ message_id: 1 }], { turn1: { status: 'completed' } });

store.activate({ sessionId: sessionB, projectId: projectB });
assert.equal(store.draft(), '');
assert.equal(store.current().busy, false);
assert.equal(store.scrollTop(), 0);
assert.deepEqual(store.current().messages, []);
store.setDraft('draft B');
store.setBusy(true);
store.setScrollTop(40);

store.activate({ sessionId: sessionA, projectId: projectA });
assert.equal(store.draft(), 'draft A');
assert.equal(store.current().busy, true);
assert.equal(store.activeStreamId(), 'req-a');
assert.equal(store.scrollTop(), 120);
assert.equal(store.current().messages.length, 1);

assert.equal(
  eventMatchesTarget(
    { session_id: sessionA, project_id: projectA, request_id: 'req-a' },
    store.currentTarget(),
  ),
  true,
);
assert.equal(
  eventMatchesTarget(
    { session_id: sessionB, project_id: projectB, request_id: 'req-b' },
    store.currentTarget(),
  ),
  false,
);
assert.equal(
  eventMatchesTarget(
    { session_id: sessionA, project_id: projectB, request_id: 'req-a' },
    store.currentTarget(),
  ),
  false,
);
assert.equal(
  eventMatchesTarget(
    { session_id: sessionA, project_id: null, request_id: 'req-a' },
    { sessionId: sessionA, projectId: null },
  ),
  true,
);
assert.equal(
  responseMatchesTarget(
    { session_id: sessionA, project_id: projectA, request_id: 'req-a' },
    store.currentTarget(),
  ),
  true,
);
assert.equal(
  responseMatchesTarget(
    { session_id: sessionB, project_id: projectB, request_id: 'req-b' },
    store.currentTarget(),
  ),
  false,
);
assert.equal(
  responseMatchesTarget(
    { session_id: sessionA, project_id: projectB, request_id: 'req-a' },
    store.currentTarget(),
  ),
  false,
);

store.completeTurn({ sessionId: sessionA, projectId: projectA }, {
  session_id: sessionA,
  project_id: projectA,
  messages: [{ message_id: 1 }, { message_id: 2 }],
});
assert.equal(store.get({ sessionId: sessionA, projectId: projectA }).busy, false);
assert.equal(store.get({ sessionId: sessionA, projectId: projectA }).activeStreamId, null);
assert.equal(store.get({ sessionId: sessionA, projectId: projectA }).messages.length, 2);
assert.equal(store.get({ sessionId: sessionB, projectId: projectB }).busy, true);
assert.equal(store.draft({ sessionId: sessionB, projectId: projectB }), 'draft B');

const targetA = { sessionId: sessionA, projectId: projectA };
assert.equal(responseMatchesTarget({ session_id: sessionA, project_id: null }, targetA), false);
assert.equal(
  responseMatchesTarget({ session_id: sessionA, project_id: projectA }, targetA),
  true,
);

console.log('8 session-state checks passed');
