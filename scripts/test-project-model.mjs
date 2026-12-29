import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const source = readFileSync(new URL('../ui/project-model.js', import.meta.url), 'utf8');
const {
  activeProjects,
  filterProjects,
  mergeTargets,
  orderProjects,
  parseAliases,
  resolveInitialProjectId,
} = await import(`data:text/javascript;base64,${Buffer.from(source).toString('base64')}`);

assert.deepEqual(parseAliases(' Tokyo, trip\nTOKYO , family '), ['Tokyo', 'trip', 'family']);
assert.deepEqual(parseAliases(['a', ' A ', 'b']), ['a', 'b']);

const projects = [
  { project_id: 'p1', name: 'Trip', summary: 'Japan', aliases: ['tokyo'], status: 'active', is_default: true, updated_at: '2026-12-29T01:00:00Z' },
  { project_id: 'p2', name: 'Deck', summary: 'Q4', aliases: ['slides'], status: 'active', is_default: false, updated_at: '2026-12-29T03:00:00Z' },
  { project_id: 'p3', name: 'Old', summary: '', aliases: [], status: 'archived', is_default: false, updated_at: '2026-12-29T04:00:00Z' },
];
assert.deepEqual(activeProjects(projects).map((p) => p.project_id), ['p1', 'p2']);
assert.deepEqual(filterProjects(projects, 'tokyo').map((p) => p.project_id), ['p1']);
assert.deepEqual(filterProjects(projects, 'q4').map((p) => p.project_id), ['p2']);
assert.equal(filterProjects(projects, 'missing').length, 0);

const ordered = orderProjects(activeProjects(projects), ['p1'], '');
assert.deepEqual(ordered.pinned.map((p) => p.project_id), ['p1']);
assert.deepEqual(ordered.recent.map((p) => p.project_id), ['p2']);
assert.deepEqual(orderProjects(activeProjects(projects), [], 'deck').recent.map((p) => p.project_id), ['p2']);

assert.equal(
  resolveInitialProjectId({ present: true, projectId: null }, projects),
  null,
);
assert.equal(
  resolveInitialProjectId({ present: true, projectId: 'p2' }, projects),
  'p2',
);
assert.equal(
  resolveInitialProjectId({ present: true, projectId: 'p3' }, projects),
  'p1',
);
assert.equal(
  resolveInitialProjectId({ present: false, projectId: null }, projects),
  'p1',
);
assert.equal(resolveInitialProjectId({ present: false, projectId: null }, []), null);
assert.deepEqual(
  mergeTargets(projects, 'p2').map((p) => p.project_id),
  ['p1'],
);

console.log('8 project-model checks passed');
