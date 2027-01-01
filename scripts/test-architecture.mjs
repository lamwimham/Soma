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

const commandsDir = join(root, 'src-tauri/src/commands');
const commands = [
  readFileSync(join(root, 'src-tauri/src/commands.rs'), 'utf8'),
  ...readdirSync(commandsDir).filter((name) => name.endsWith('.rs')).sort().map((name) => readFileSync(join(commandsDir, name), 'utf8')),
].join('\n');
const commandSources = [
  readFileSync(join(root, 'src-tauri/src/commands.rs'), 'utf8'),
  ...readdirSync(commandsDir).filter((name) => name.endsWith('.rs') && !name.includes('test')).sort().map((name) => readFileSync(join(commandsDir, name), 'utf8')),
].join('\n');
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

assert.ok(
  !commandSources.includes('ProjectStatus') && !commandSources.includes('project_status_input'),
  'Tauri commands must not own ProjectStatus transitions',
);
assert.ok(
  commandSources.includes('ProjectService::overview(')
    && commandSources.includes('ProjectService::duplicate(')
    && commandSources.includes('ProjectService::merge('),
  'Tauri project commands must delegate to agent-app ProjectService',
);
assert.ok(
  readFileSync(join(commandsDir, 'views.rs'), 'utf8').includes('project_view('),
  'Tauri DTO/view conversion must live in commands/views.rs',
);

const hostSrcDir = join(root, 'crates/host/src');
const hostSourceFile = (name) => readFileSync(join(hostSrcDir, name), 'utf8');
const hostLibSource = hostSourceFile('lib.rs');
for (const [file, marker] of [
  ['projects.rs', 'pub async fn create_project'],
  ['question_service.rs', 'pub async fn answer_question'],
  ['memory.rs', 'pub async fn capture_memory'],
  ['trip_service.rs', 'pub async fn trip_dossier'],
  ['skill_service.rs', 'pub fn refresh_skills'],
  ['workspace_service.rs', 'pub async fn workspace_read_for'],
  ['terminal_service.rs', 'pub async fn open_terminal'],
  ['mcp_service.rs', 'pub async fn mcp_connect'],
]) {
  assert.ok(hostSourceFile(file).includes(marker), `host domain module ${file} must own ${marker}`);
  assert.ok(!hostLibSource.includes(marker), `host lib.rs must delegate ${marker} to ${file}`);
}

console.log('architecture boundary checks passed');
