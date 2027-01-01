import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join } from 'node:path';

const root = new URL('..', import.meta.url).pathname;
const metadata = JSON.parse(
  execFileSync('cargo', ['metadata', '--no-deps', '--format-version', '1', '--locked'], {
    cwd: root,
    encoding: 'utf8',
  }),
);
const packages = new Map(metadata.packages.map((pkg) => [pkg.name, pkg]));
const internal = new Set([
  'agent-core',
  'agent-app',
  'agent-infra',
  'agent-host',
  'agent-plugin-sdk',
  'memory-sqlite',
  'llm-deepseek',
]);

function internalDependencies(name) {
  const pkg = packages.get(name);
  assert.ok(pkg, `missing workspace package ${name}`);
  return pkg.dependencies
    .filter((dep) => dep.kind === null)
    .map((dep) => dep.name)
    .filter((dep) => internal.has(dep))
    .sort();
}

assert.deepEqual(internalDependencies('agent-core'), ['agent-plugin-sdk']);
assert.deepEqual(internalDependencies('agent-app'), ['agent-core']);
assert.deepEqual(internalDependencies('agent-infra'), ['agent-core']);
assert.deepEqual(internalDependencies('agent-host'), [
  'agent-app',
  'agent-core',
  'agent-infra',
  'agent-plugin-sdk',
]);
assert.deepEqual(internalDependencies('agent-plugin-sdk'), []);
assert.deepEqual(internalDependencies('llm-deepseek'), []);

function sourceFiles(directory) {
  const files = [];
  for (const entry of readdirSync(directory)) {
    const path = join(directory, entry);
    if (statSync(path).isDirectory()) files.push(...sourceFiles(path));
    else if (path.endsWith('.rs')) files.push(path);
  }
  return files;
}

function assertNoForbiddenReferences(directory, forbidden) {
  for (const file of sourceFiles(join(root, directory))) {
    const source = readFileSync(file, 'utf8');
    for (const token of forbidden) {
      assert.equal(
        source.includes(token),
        false,
        `${file} must not reference ${token}`,
      );
    }
  }
}

assertNoForbiddenReferences('crates/core/src', [
  'agent_app::',
  'agent_infra::',
  'agent_host::',
]);
assertNoForbiddenReferences('crates/app/src', ['agent_infra::', 'agent_host::']);

const commands = readFileSync(join(root, 'src-tauri/src/commands.rs'), 'utf8');
for (const forbidden of ['ActiveTurnGuard', 'struct ActiveTurn', 'state.active']) {
  assert.equal(
    commands.includes(forbidden),
    false,
    `src-tauri/src/commands.rs must not own turn lifecycle (${forbidden})`,
  );
}
const compactCommands = commands.replace(/\s+/g, '');
assert.ok(
  compactCommands.includes('state.sessions.resolve_target('),
  'Tauri target resolution must delegate to SessionService',
);
assert.ok(
  compactCommands.includes('state.sessions.run_turn('),
  'Tauri turn admission must delegate to SessionService',
);

console.log('architecture boundary checks passed');
