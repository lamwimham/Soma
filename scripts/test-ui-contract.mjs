// Contract checks for the #175/#178 Chat/Workbench interaction design.
import assert from 'node:assert/strict';
import { existsSync, readdirSync, readFileSync } from 'node:fs';

const root = new URL('../', import.meta.url);
const read = (path) => readFileSync(new URL(path, root), 'utf8');

const html = read('ui/index.html');
const app = read('ui/app.js');
const shell = read('ui/shell.js');
const dock = read('ui/dock-model.js');
const css = read('ui/style.css');
const catalog = read('crates/app/src/catalog.rs');
const commands = [
  read('src-tauri/src/commands.rs'),
  ...readdirSync(new URL('src-tauri/src/commands/', root)).filter((name) => name.endsWith('.rs')).sort().map((name) => read(`src-tauri/src/commands/${name}`)),
].join('\n');
const uiRooms = read('docs/desktop-ui-rooms.md');
const compactionDocs = read('docs/context-compaction.md');
const security = read('docs/desktop-security.md');
const terminalDocs = read('docs/terminal.md');
const hostTerminal = read('crates/host/src/terminal.rs');
const hostLib = read('crates/host/src/lib.rs');
const hostSources = [hostLib, ...readdirSync(new URL('crates/host/src/', root)).filter((name) => name.endsWith('.rs')).sort().map((name) => read(`crates/host/src/${name}`))].join('\n');
const corePolicy = read('crates/core/src/security/policy.rs');
const tauriLib = read('src-tauri/src/lib.rs');
const xtermSource = read('ui/vendor/xterm.js');
const fitSource = read('ui/vendor/addon-fit.js');
const notices = read('THIRD_PARTY_NOTICES.md');

// 1. Composer hints and dead wrappers are removed.
for (const forbidden of [
  'permissionHint',
  'composer-modes',
  'composer-trailing',
  'composer-hint',
  'composer-send-hint',
  'ui.chat.hint.',
  'ui.chat.send_hint',
  'Enter to send',
]) {
  assert.ok(!html.includes(forbidden), `index.html must not contain ${forbidden}`);
  assert.ok(!css.includes(forbidden), `style.css must not contain ${forbidden}`);
}
assert.ok(!app.includes('PERMISSION_HINT_KEYS'), 'app.js must drop PERMISSION_HINT_KEYS');
assert.ok(!app.includes('permissionHint'), 'app.js must drop permissionHint updates');
assert.ok(!catalog.includes('ui.chat.hint.read_only'), 'catalog must drop permission hint keys');
assert.ok(!catalog.includes('ui.chat.hint.workspace_write'), 'catalog must drop permission hint keys');
assert.ok(!catalog.includes('ui.chat.hint.full_access'), 'catalog must drop permission hint keys');
assert.ok(!catalog.includes('ui.chat.send_hint'), 'catalog must drop the send hint key');
for (const removed of [
  'ui.chat.hint.read_only',
  'ui.chat.hint.workspace_write',
  'ui.chat.hint.full_access',
  'ui.chat.send_hint',
]) {
  assert.ok(!commands.includes(`"${removed}"`), `UI_KEYS must drop ${removed}`);
}
assert.ok(html.includes('id="composerInput"') && html.includes('id="sendBtn"'), 'composer input and send remain');

// 2. Conversation maximize / restore contract.
for (const key of [
  'ui.workbench.maximize_conversation',
  'ui.workbench.restore_workbench',
  'a11y.workbench_maximize_conversation',
  'a11y.workbench_restore',
]) {
  assert.ok(catalog.includes(`"${key}"`), `catalog must define ${key}`);
  assert.ok(commands.includes(`"${key}"`), `UI_KEYS must expose ${key}`);
}
assert.ok(shell.includes('conversationMaximized'), 'shell must track conversation maximize state');
assert.ok(shell.includes('revealConversation') && app.includes('shell.revealConversation()'), 'Activity locate must ask the shell to reveal the conversation');
assert.ok(shell.includes('maximizeConversationAction'), 'shell must implement maximize');
assert.ok(shell.includes('restoreConversationAction'), 'shell must implement restore');
assert.ok(shell.includes("event.code === 'KeyM'"), 'shell must bind Cmd/Ctrl+Alt+M');
assert.ok(shell.includes('conversationMaximized: state.conversationMaximized'), 'geometry must receive maximize state');
assert.ok(shell.includes("icon: 'maximizeConversation'") || shell.includes("'maximizeConversation'"), 'header must use maximize icon');
assert.ok(shell.includes("'restoreConversation'"), 'header must use restore icon');

// 3. Type-aware native open + Open With.
for (const key of [
  'ui.workbench.open_native',
  'ui.workbench.open_with',
  'ui.open_with.eyebrow',
  'ui.open_with.title',
  'ui.open_with.empty',
  'ui.open_with.loading',
  'ui.open_with.close',
  'error.workspace_open_unavailable',
]) {
  assert.ok(catalog.includes(`"${key}"`), `catalog must define ${key}`);
  assert.ok(commands.includes(`"${key}"`), `UI_KEYS must expose ${key}`);
}
for (const command of ['open_workspace_file', 'open_workspace_file_with', 'list_open_with_applications']) {
  assert.ok(commands.includes(`pub async fn ${command}`) || commands.includes(`pub fn ${command}`), `commands must define ${command}`);
  assert.ok(app.includes(command), `app.js must invoke ${command}`);
}
assert.ok(!html.includes('previewModal'), 'dead result preview modal must be removed');
assert.ok(!html.includes('hidden> role='), 'index.html must not contain duplicated attribute text');
for (const marker of ['id="openWithModal"', 'id="openWithClose"', 'id="openWithList"', 'id="openWithError"', 'id="openWithPath"']) {
  assert.ok(html.includes(marker), `index.html must include ${marker}`);
}
assert.ok(app.includes('fileOpenMode'), 'app.js must classify files by open mode');
assert.ok(app.includes("openWithModal"), 'app.js must manage the Open With modal');

// 4. Docs record the interaction design and security boundary.
assert.ok(uiRooms.includes('Maximize conversation'), 'docs must document conversation maximize');
assert.ok(uiRooms.includes('Open With'), 'docs must document Open With');
assert.ok(uiRooms.includes('#178') && uiRooms.includes('#179'), 'docs must map follow-up issues');
assert.ok(security.includes('open_workspace_file'), 'security docs must cover native file opening');
assert.ok(security.includes('/usr/bin/open'), 'security docs must document the OS opener boundary');

// 5. Workbench split semantics (#178).
assert.ok(dock.includes('export function canSplitPane'), 'dock model must expose canSplitPane');
assert.ok(dock.includes('source.pane.tabs.length < 2'), 'edge drops must require two source tabs');
assert.ok(!dock.includes('seedGuide(draft, source.pane)'), 'edge drops must not seed a duplicate Guide');
assert.ok(shell.includes('Dock.canSplitPane'), 'shell split blocking must require two tabs');
assert.ok(shell.includes('split_requires_tabs'), 'shell must explain the two-tab split requirement');
assert.ok(catalog.includes('"ui.workbench.split_requires_tabs"') && commands.includes('"ui.workbench.split_requires_tabs"'), 'split requirement copy must be in catalog and UI_KEYS');
assert.ok(uiRooms.includes('Split right moves the active tab') && !uiRooms.includes('persists until #178 lands'), 'docs must record shipped #178 split rules');

// 6. Results vs Activity information architecture (#179/#193).
const workbenchSource = read('ui/workbench.js');
const conversationSource = read('ui/conversation.js');
const conversationModelSource = read('ui/conversation-model.js');
for (const key of [
  'ui.results.eyebrow',
  'ui.results.title',
  'ui.results.subtitle',
  'ui.results.section',
  'ui.results.empty',
  'ui.results.kind_file',
  'ui.results.kind_script',
  'ui.results.open_file',
  'ui.activity.eyebrow',
  'ui.activity.title',
  'ui.activity.subtitle',
  'ui.activity.turn',
  'ui.activity.call_count_one',
  'ui.activity.call_count_other',
  'ui.activity.call',
  'ui.activity.detail',
  'ui.activity.no_detail',
  'ui.activity.locate',
  'ui.activity.empty',
  'ui.activity.duration_ms',
  'ui.activity.duration_seconds',
  'a11y.activity_timeline',
]) {
  assert.ok(catalog.includes(`"${key}"`), `catalog must define ${key}`);
  assert.ok(commands.includes(`"${key}"`), `UI_KEYS must expose ${key}`);
}
assert.ok(!catalog.includes('"ui.activity.reveal"'), 'Activity must not keep the old open-result affordance copy');
assert.ok(!catalog.includes('"ui.results.kind_output"') && !catalog.includes('"ui.results.view"'), 'Artifact shelf must not keep Output or result-preview labels');
assert.ok(workbenchSource.includes('export function collectActivityTurns'), 'workbench helpers must group Activity by turn');
assert.ok(workbenchSource.includes('export function toolDurationMs'), 'workbench helpers must read optional durations');
assert.ok(workbenchSource.includes('export function collectArtifacts'), 'workbench helpers must collect deduped Artifacts');
assert.ok(workbenchSource.includes('export function isArtifactToolCall'), 'workbench helpers must expose the shared artifact eligibility check');
assert.ok(workbenchSource.includes("write_file: 'file'") && workbenchSource.includes("run_script: 'script'"), 'artifact eligibility must be an explicit produced-file allowlist');
for (const forbidden of ['PROCESS_ONLY_TOOLS', 'RESULTS_EXCLUDED_TOOLS', 'File written:', 'JSON.parse(body)', 'workspace_list', 'workspace_read', 'workspace_glob', 'workspace_grep', 'memory_search', 'load_skill']) {
  assert.ok(!workbenchSource.includes(forbidden), `workbench.js must not infer artifacts through ${forbidden}`);

}
assert.ok(conversationSource.includes("from './workbench.js'") && conversationSource.includes('isArtifactToolCall'), 'conversation cards must share the artifact eligibility check');
assert.ok(!conversationSource.includes('RESULTS_EXCLUDED_TOOLS'), 'conversation cards must not keep a duplicated exclusion list');
assert.ok(!conversationModelSource.includes('File written:') && !conversationModelSource.includes('"path"'), 'conversation model must not parse paths from bodies or localized summaries');
assert.ok(app.includes('collectActivityTurns'), 'app.js must render Activity from grouped turns');
assert.ok(app.includes('collectArtifacts'), 'app.js must render Artifacts from collected artifacts');
assert.ok(app.includes('activity-timeline') && app.includes('activity-turn'), 'Activity must render a timeline grouped by turn');
assert.ok(app.includes('outcome-badge'), 'Activity must render explicit outcome badges');
assert.ok(app.includes("'ui.results.eyebrow'") && app.includes("'ui.results.title'") && app.includes("'ui.results.subtitle'"), 'Artifacts must render its own page intro');
assert.ok(catalog.includes('("ui.results.title", "Artifacts")'), 'Results shelf must be surfaced as Artifacts');
assert.ok(catalog.includes('("a11y.results", "Artifacts")'), 'Results accessibility label must match the Artifacts shelf');
assert.ok(app.includes("'ui.activity.eyebrow'") && app.includes("'ui.activity.title'") && app.includes("'ui.activity.subtitle'"), 'Activity must render its own page intro');
assert.ok(app.includes('ui.activity.duration_'), 'Activity must format optional durations');

const resultsSource = app.slice(app.indexOf('/* ---------- results ---------- */'), app.indexOf('function renderActivityInto'));
assert.ok(resultsSource.includes('function renderResultsInto(container, artifacts)'), 'Artifacts must render collected artifacts rather than every tool call');
assert.ok(app.includes('collectArtifacts(collectTools())'), 'Artifacts tabs must feed collected artifacts into renderResultsInto');
assert.ok(resultsSource.includes('function openArtifact'), 'Artifacts must open produced files');
assert.ok(resultsSource.includes('openWorkspacePath') && app.includes('function openWorkspacePath') && app.includes('openWorkspaceFileNatively') && app.includes('shell.openFile'), 'File artifacts must open in Preview or the native app');
assert.ok(resultsSource.includes('kind_file') && resultsSource.includes('kind_script') && !resultsSource.includes('kind_output'), 'Artifacts must label produced files and script runs');
assert.ok(resultsSource.includes('function revealArtifact') && app.includes('revealArtifact(callId, path)'), 'Artifact deep links must locate the matching shelf entry');
assert.ok(app.includes("openResults: (callId, path)") && app.includes('dataset.artifactPath'), 'View in Artifacts must forward and match the structured target');
assert.ok(app.includes("formatText('a11y.results_count'") && app.includes("text('a11y.results')"), 'Artifacts shelf must wire accessible labels and counts');
const resultsCardSource = resultsSource.slice(resultsSource.indexOf('function artifactButton'));
assert.ok(!resultsCardSource.includes('createOutcomeBadge'), 'Artifacts cards must stay success/artifact-only rather than mirroring Activity outcomes');
assert.ok(!resultsCardSource.includes('openPreview'), 'Artifacts cards must not fall back to the result preview modal');

const activitySource = app.slice(app.indexOf('function renderActivityInto'), app.indexOf('function updateWorkbenchViews'));
assert.ok(activitySource.includes('activity-detail'), 'Activity steps must expand inline trace details');
assert.ok(activitySource.includes('aria-expanded') && activitySource.includes('aria-controls'), 'Activity trace disclosure must be accessible');
assert.ok(activitySource.includes('ui.activity.no_detail'), 'Activity detail must show an explicit empty-output state');
assert.ok(activitySource.includes('revealConversationCall') && activitySource.includes('ui.activity.locate'), 'Activity must locate the matching conversation line');
assert.ok(!activitySource.includes('openPreview'), 'Activity must not reuse the Results preview modal');
assert.ok(app.includes("querySelectorAll('.tool-line')") && app.includes('is-located'), 'Locate must find conversation tool lines and highlight them');
assert.ok(!uiRooms.includes('Activity lists the same\n  calls with outcome and time'), 'docs must no longer describe Activity as the same list');
assert.ok(uiRooms.includes('turn-grouped') || uiRooms.includes('grouped by turn'), 'docs must describe Activity grouping');
assert.ok(uiRooms.includes('duration_ms'), 'docs must list follow-up Activity data fields');
assert.ok(uiRooms.includes('#193') && uiRooms.includes('Artifacts and Activity (#179, #193'), 'docs must map the #193 split');
assert.ok(uiRooms.includes('process-only') && uiRooms.includes('deduped'), 'docs must describe Artifacts shelf filtering and dedupe');
assert.ok(uiRooms.includes('inline trace') && uiRooms.includes('Show in conversation'), 'docs must describe Activity inline trace and conversation locate');
assert.ok(!uiRooms.includes('Selecting a step opens the matching result preview'), 'docs must not describe Activity opening the result preview');

// 7. Context checkpoint surface (#155).
for (const key of [
  'error.context_not_found',
  'ui.context.eyebrow',
  'ui.context.title',
  'ui.context.subtitle',
  'ui.context.summary',
  'ui.context.model',
  'ui.context.prompt_version',
  'ui.context.shadowed_range',
  'ui.context.input_tokens',
  'ui.context.output_tokens',
  'ui.context.created_at',
  'ui.context.checkpoint_id',
  'ui.context.summary_truncated',
  'ui.context.empty',
  'ui.context.guide_title',
  'ui.context.guide_body',
  'ui.context.boundary',
  'ui.context.boundary_show',
  'ui.context.boundary_hide',
  'ui.context.boundary_open',
]) {
  assert.ok(catalog.includes(`"${key}"`), `catalog must define ${key}`);
  assert.ok(commands.includes(`"${key}"`), `UI_KEYS must expose ${key}`);
}
assert.ok(commands.includes('pub async fn context_checkpoint'), 'commands must define context_checkpoint');
assert.ok(commands.includes('"context_not_found"'), 'context_checkpoint must return stable context_not_found');
assert.ok(commands.includes('pub message_id: i64'), 'history MessageView must carry message_id');
assert.ok(commands.includes('MAX_CONTEXT_SUMMARY_BYTES'), 'context checkpoint summary must be bounded');
assert.ok(shell.includes('context_checkpoint') || app.includes('context_checkpoint'), 'app must load context_checkpoint');
assert.ok(app.includes('createContextTab'), 'app must render the Context Workbench tab');
assert.ok(app.includes('syncCompactionBoundary'), 'conversation must sync the compacted-history divider');
assert.ok(app.includes('soma-resource://context'), 'divider must open Context through the resource API');
assert.ok(app.includes('compactions > 0') || app.includes('compactions) > 0'), 'turns with compactions must refresh checkpoint state');
assert.ok(dock.includes('CONTEXT_KIND'), 'dock model must include the context page kind');
assert.ok(workbenchSource.includes("'compaction-summary'"), 'resource resolver must accept compaction-summary alias');
assert.ok(compactionDocs.includes('context_checkpoint') && compactionDocs.includes('latest_checkpoint'), 'compaction docs must cover checkpoint inspection');
assert.ok(uiRooms.includes('MessageView') || uiRooms.includes('message_id'), 'desktop UI docs must record message ids for the boundary');

// 8. Interactive terminal Workbench tab (#162).
for (const key of [
  'error.permission_denied',
  'error.terminal_not_found',
  'error.terminal_limit_reached',
  'error.terminal_closed',
  'error.terminal_unavailable',
  'ui.terminal.title',
  'ui.terminal.tab_title',
  'ui.terminal.guide_title',
  'ui.terminal.guide_body',
  'ui.terminal.guide_read_only',
  'ui.terminal.placeholder',
  'ui.terminal.input_label',
  'ui.terminal.interrupt',
  'ui.terminal.status_running',
  'ui.terminal.status_exited',
  'ui.terminal.status_closed',
  'ui.terminal.exit_code',
  'ui.terminal.signal',
  'ui.terminal.truncated',
  'ui.terminal.closed_note',
  'a11y.terminal_output',
]) {
  assert.ok(catalog.includes(`"${key}"`), `catalog must define ${key}`);
  assert.ok(commands.includes(`"${key}"`), `UI_KEYS must expose ${key}`);
}
for (const command of ['terminal_open', 'terminal_read', 'terminal_input', 'terminal_resize', 'terminal_close']) {
  assert.ok(commands.includes(`pub async fn ${command}`) || commands.includes(`pub fn ${command}`), `commands must define ${command}`);
  assert.ok(tauriLib.includes(`commands::${command}`), `Tauri handler must register ${command}`);
}
for (const action of ['terminal.open', 'terminal.input', 'terminal.close']) {
  assert.ok(corePolicy.includes(`"${action}"`), `policy catalog must classify ${action}`);
}
assert.ok(hostTerminal.includes('forkpty') && hostTerminal.includes('TIOCSWINSZ'), 'host terminal must use a real PTY');
assert.ok(hostTerminal.includes('MAX_OUTPUT_BYTES') && hostTerminal.includes('MAX_READ_BYTES'), 'terminal output must be bounded');
assert.ok(hostTerminal.includes('kill(-self.pid') && hostTerminal.includes('SIGKILL'), 'terminal close must kill the process group');
assert.ok(hostTerminal.includes('sandbox_profile') && hostTerminal.includes('PermissionMode::WorkspaceWrite'), 'Workspace Write terminal must use Seatbelt');
assert.ok(hostSources.includes('terminal.open') || hostSources.includes('terminal::OPEN_ACTION'), 'host must authorize terminal open');
assert.ok(hostSources.includes('permission_denied'), 'host must audit Read Only terminal denials');
assert.ok(hostSources.includes('TerminalError') && commands.includes('terminal_not_found'), 'terminal errors must map to stable IPC codes');
assert.ok(dock.includes('TERMINAL_KIND') && dock.includes('openTerminal'), 'dock model must support terminal tabs');
assert.ok(shell.includes('openTerminalAction') && shell.includes('Dock.TERMINAL_KIND'), 'shell must open and label terminal tabs');
assert.ok(workbenchSource.includes("kind: 'terminal'"), 'Workbench registry must include terminal tabs');
assert.ok(app.includes('createTerminalTab') && app.includes("invoke('terminal_open'"), 'app must implement terminal UI');
assert.ok(existsSync(new URL('ui/logo.png', root)) && html.includes('src="logo.png"') && app.includes("hero.src = 'logo.png'"), 'in-app brand marks must use the project logo.png asset');
for (const command of ['terminal_read', 'terminal_input', 'terminal_resize', 'terminal_close']) {
  assert.ok(app.includes(`'${command}'`), `terminal UI must use ${command}`);
}
assert.ok(app.includes('ui.terminal.guide_read_only') && app.includes('button.disabled = !!def.disabled'), 'Guide terminal card must be disabled with explanation in Read Only');
assert.ok(hostSources.includes('pub fn set_permission_mode') && hostTerminal.includes('close_exceeding'), 'host must close terminals whose launch mode exceeds a downgraded permission mode');
assert.ok(terminalDocs.includes('set_permission_mode') && terminalDocs.includes('terminal_not_found'), 'terminal docs must record permission-mode downgrade closure');
assert.ok(security.includes('Terminal permission downgrade') || security.includes('terminal_not_found'), 'security docs must record terminal permission downgrade closure');
assert.ok(hostTerminal.includes('push_bytes') && hostTerminal.includes('ensure_utf8_locale'), 'host terminal must decode UTF-8 safely and force a UTF-8 locale');
assert.ok(html.includes('vendor/xterm.js') && html.includes('vendor/xterm.css') && html.includes('vendor/addon-fit.js'), 'index.html must load vendored xterm.js assets');
assert.ok(xtermSource.length > 100000 && fitSource.includes('FitAddon'), 'vendored xterm.js and fit addon must be present');
assert.ok(notices.includes('xterm.js v5.5.0') && notices.includes('Fit Addon v0.10.0'), 'third-party notices must cover xterm.js');
assert.ok(app.includes('TerminalCtor') && app.includes('terminal.onData') && app.includes('fitAddon.fit'), 'terminal view must use xterm.js inline input and fit addon');
assert.ok(!app.includes('terminal-input-row') && !app.includes("create('form', 'terminal-input-row')"), 'terminal must not render a separate bottom input form');
assert.ok(app.includes("dataset.status = 'exited'") && app.includes("dataset.status = 'closed'"), 'terminal UI must show exit and stale closed states');
assert.ok(terminalDocs.includes('terminal_open') && terminalDocs.includes('terminal.close') && terminalDocs.includes('Seatbelt'), 'terminal docs must record contract and security');
assert.ok(uiRooms.includes('Terminal (#162)') && uiRooms.includes('Terminal sessions (#162)'), 'desktop UI docs must cover terminal tabs');
assert.ok(security.includes('terminal.open') && security.includes('terminal.md'), 'security docs must cover terminal actions');

// 9. Conversation Markdown foundation (#197).
const markdownSource = read('ui/markdown.js');
const markedSource = read('ui/vendor/marked.esm.js');
for (const key of [
  'ui.markdown.code',
  'ui.markdown.copy',
  'ui.markdown.copied',
  'ui.markdown.copy_failed',
  'ui.markdown.image',
  'ui.markdown.image_alt',
  'a11y.markdown_copy',
  'a11y.markdown_copy_link',
  'a11y.markdown_table',
  'a11y.markdown_task_done',
  'a11y.markdown_task_todo',
]) {
  assert.ok(catalog.includes(`"${key}"`), `catalog must define ${key}`);
  assert.ok(commands.includes(`"${key}"`), `UI_KEYS must expose ${key}`);
}
assert.ok(markdownSource.includes("'./vendor/marked.esm.js'"), 'markdown.js must import the vendored marked ESM lexer');
assert.ok(markdownSource.includes('marked.lexer') && !markdownSource.includes('marked.parse'), 'markdown.js must use marked only for tokenization');
for (const forbidden of ['innerHTML', 'outerHTML', 'insertAdjacentHTML', 'document.write']) {
  assert.ok(!markdownSource.includes(forbidden), `markdown.js must not use ${forbidden}`);
}
assert.ok(markdownSource.includes('sanitizeMarkdownUrl') && markdownSource.includes("data-streaming"), 'markdown.js must keep URL sanitization and streaming state');
assert.ok(markedSource.includes('marked v18.4.4') && markedSource.length > 30000, 'vendored marked v18.4.4 ESM must be present');
assert.ok(notices.includes('marked v18.4.4'), 'third-party notices must cover marked');
assert.ok(app.includes("from './markdown.js'") && app.includes('updateMarkdown'), 'app.js must render assistant Markdown through ui/markdown.js');
assert.ok(app.includes('updateMarkdown(body, state.streamText') && app.includes('streaming: true'), 'streaming drafts must update Markdown incrementally');
assert.ok(read('ui/conversation.js').includes("from './markdown.js'") && read('ui/conversation.js').includes('updateMarkdown'), 'conversation renderer must use the Markdown renderer for answers and process text');
assert.ok(uiRooms.includes('Conversation Markdown') && uiRooms.includes('#197'), 'desktop UI docs must record the Markdown foundation');
assert.ok(read('docs/conversation-rendering.md').includes('Slice 1 implemented'), 'conversation rendering doc must record Slice 1 implementation status');

// 10. Structured conversation turns (#198).
for (const key of [
  'ui.conversation.worked',
  'ui.conversation.worked_for',
  'ui.conversation.working',
  'ui.conversation.show_process',
  'ui.conversation.hide_process',
  'ui.conversation.thinking',
  'ui.conversation.thought',
  'ui.conversation.tool_preparing',
  'ui.conversation.tool_running',
  'ui.conversation.tool_ok',
  'ui.conversation.tool_stopped',
  'ui.conversation.tool_details',
  'ui.conversation.tool.write_file',
  'ui.conversation.tool.run_script',
  'ui.conversation.tool.memory_search',
  'ui.conversation.tool.memory_propose',
  'ui.conversation.tool.memory_write',
  'ui.conversation.tool.trip_list',
  'ui.conversation.tool.trip_get',
  'ui.conversation.tool.trip_update',
  'ui.conversation.tool.load_skill',
  'ui.conversation.tool.workspace_read',
  'ui.conversation.tool.workspace_list',
  'ui.conversation.tool.workspace_glob',
  'ui.conversation.tool.workspace_grep',
  'ui.conversation.card_tool',
  'ui.conversation.card_summary',
  'ui.conversation.card_path',
  'ui.conversation.card_bytes',
  'ui.conversation.card_bytes_value',
  'ui.conversation.card_script',
  'ui.conversation.card_interpreter',
  'ui.conversation.card_exit_code',
  'ui.conversation.card_exit_unknown',
  'ui.conversation.card_stdout',
  'ui.conversation.card_stderr',
  'ui.conversation.card_matches',
  'ui.conversation.card_match_count',
  'ui.conversation.card_no_matches',
  'ui.conversation.card_skill',
  'ui.conversation.card_scope',
  'ui.conversation.card_version',
  'ui.conversation.card_description',
  'ui.conversation.card_digest',
  'ui.conversation.card_instructions',
  'ui.conversation.card_duration',
  'ui.conversation.card_truncated',
  'ui.conversation.open_results',
  'ui.conversation.copy_reply',
  'a11y.reasoning_details',
]) {
  assert.ok(catalog.includes(`"${key}"`), `catalog must define ${key}`);
  assert.ok(commands.includes(`"${key}"`), `UI_KEYS must expose ${key}`);
}
assert.ok(conversationModelSource.includes('export function projectConversation'), 'conversation-model.js must export the pure projection');
assert.ok(!conversationModelSource.includes('createElement') && !conversationModelSource.includes('document.'), 'conversation-model.js must stay DOM-free');
assert.ok(conversationSource.includes('export function renderConversation') && conversationSource.includes('export function resetConversation') && conversationSource.includes('export function revealConversationTool'), 'conversation.js must expose render/reset/reveal helpers');
for (const marker of ['reasoning-row', 'tool-row', 'turn-process-toggle', 'aria-expanded', 'aria-controls', 'tool-line', 'dataset.callId', 'tool-card', 'tool-card-file', 'tool-card-script', 'tool-card-search', 'tool-card-skill', 'tool-card-generic', 'tool-card-open-results', 'turn-answer-copy', 'bindCopyButton']) {
  assert.ok(conversationSource.includes(marker), `conversation.js must implement ${marker}`);
}
for (const forbidden of ['innerHTML', 'outerHTML', 'insertAdjacentHTML', 'document.write']) {
  assert.ok(!conversationSource.includes(forbidden), `conversation.js must not use ${forbidden}`);
}
assert.ok(app.includes("from './conversation-model.js'") && app.includes("from './conversation.js'"), 'app.js must use the conversation projection and renderer');
assert.ok(app.includes('projectConversation(state.serverMessages') && app.includes('renderConversation($(') && app.includes('resetConversation($(') && app.includes('revealConversationTool($('), 'app.js must render turns, reset sessions, and expand located tools');
assert.ok(app.includes('turnMeta') && app.includes('.turn-feedback'), 'app.js must track turn status metadata and transient feedback');
assert.ok(uiRooms.includes('Structured conversation turns') && uiRooms.includes('#198'), 'desktop UI docs must record structured conversation turns');
assert.ok(read('docs/conversation-rendering.md').includes('Slice 2 implemented'), 'conversation rendering doc must record Slice 2 implementation status');

// 11. Persisted ordered blocks and live process events (#199).
const coreConversation = read('crates/core/src/conversation.rs');
const coreModel = read('crates/core/src/model.rs');
const infraModel = read('crates/infra/src/model.rs');
const localStore = read('crates/infra/src/local/conversation.rs');
const localSchema = read('crates/infra/src/local/schema.sql');
const localV4 = read('crates/infra/src/local/schema.v4.sql');
const localV5 = read('crates/infra/src/local/schema.v5.sql');
const localV6 = read('crates/infra/src/local/schema.v6.sql');
const localV9 = read('crates/infra/src/local/schema.v9.sql');
const localV10 = read('crates/infra/src/local/schema.v10.sql');
const localV11 = read('crates/infra/src/local/schema.v11.sql');
const localV12 = read('crates/infra/src/local/schema.v12.sql');
const localV13 = read('crates/infra/src/local/schema.v13.sql');
const localV14 = read('crates/infra/src/local/schema.v14.sql');
const localV15 = read('crates/infra/src/local/schema.v15.sql');
const localMod = read('crates/infra/src/local/mod.rs');
const capabilitiesDocs = read('docs/agent-capabilities.md');
assert.ok(coreConversation.includes('enum AssistantBlock') && coreConversation.includes('blocks: Vec<AssistantBlock>') && coreConversation.includes('pub duration_ms: Option<u64>'), 'core conversation must model ordered blocks and tool duration');
assert.ok(coreModel.includes('pub reasoning: String') && coreModel.includes('on_reasoning_delta') && coreModel.includes('on_tool_started') && coreModel.includes('on_tool_finished'), 'core model contract must expose reasoning and live tool hooks');
assert.ok(infraModel.includes('reasoning_content') && infraModel.includes('on_reasoning_delta'), 'provider adapter must parse reasoning_content separately');
assert.ok(localSchema.includes('blocks TEXT') && localSchema.includes('duration_ms INTEGER') && localV4.includes('ALTER TABLE conversation_messages ADD COLUMN blocks') && localV4.includes('ALTER TABLE tool_calls ADD COLUMN duration_ms'), 'schema v4 must add blocks and duration columns');
assert.ok(localSchema.includes('CREATE TABLE projects') && localSchema.includes('aliases TEXT') && localSchema.includes('project_id TEXT') && localSchema.includes("role TEXT NOT NULL DEFAULT 'lead'"), 'schema must persist projects and session assignment');
assert.ok(localV5.includes('CREATE TABLE projects') && localV5.includes('ALTER TABLE conversations ADD COLUMN project_id') && localV5.includes("'Default Project'"), 'schema v5 must add projects and migrate legacy conversations to a default project');
assert.ok(localMod.includes('const SCHEMA_VERSION: u32 = 15;') && localMod.includes('schema.v5.sql') && localMod.includes('schema.v6.sql') && localMod.includes('schema.v7.sql') && localMod.includes('schema.v8.sql') && localMod.includes('schema.v9.sql') && localMod.includes('schema.v10.sql') && localMod.includes('schema.v11.sql') && localMod.includes('schema.v12.sql') && localMod.includes('schema.v13.sql') && localMod.includes('schema.v14.sql') && localMod.includes('schema.v15.sql') && localV4.includes('ALTER TABLE conversation_messages ADD COLUMN blocks'), 'local store must migrate through v15 to schema v15');
assert.ok(localSchema.includes('CREATE VIRTUAL TABLE memory_fts USING fts5') && localV9.includes('CREATE VIRTUAL TABLE IF NOT EXISTS memory_fts') && localV9.includes('INSERT INTO memory_fts'), 'schema v9 must add and backfill memory FTS5');
assert.ok(localSchema.includes('CREATE TABLE trips') && localSchema.includes('CREATE TABLE trip_events') && localV10.includes('CREATE TABLE trips') && localV10.includes('ON DELETE CASCADE'), 'schema v10 must add Trip Dossier tables and cascades');
assert.ok(localSchema.includes('CREATE VIRTUAL TABLE session_fts USING fts5') && localV11.includes('CREATE VIRTUAL TABLE IF NOT EXISTS session_fts') && localV11.includes('INSERT INTO session_fts'), 'schema v11 must add and backfill episodic session FTS5');
assert.ok(localSchema.includes('CREATE TABLE memory_embeddings') && localV12.includes('memory_embeddings') && localV12.includes('FOREIGN KEY'), 'schema v12 must add local memory embedding storage');
assert.ok(localSchema.includes('CREATE TABLE memory_sync_changes') && localSchema.includes('CREATE TABLE memory_sync_outbox') && localSchema.includes('CREATE TABLE memory_sync_tombstones') && localV13.includes('memory_sync_state') && localV13.includes('memory_sync_changes_delete') && localV13.includes('NOT EXISTS'), 'schema v13 must add memory sync change log, tombstones, outbox, and migration backfill');
assert.ok(localSchema.includes('CREATE TABLE memory_sync_enabled') && localSchema.includes('sync_eligible INTEGER GENERATED ALWAYS AS') && localSchema.includes('EXISTS (SELECT 1 FROM memory_sync_enabled') && localV14.includes('DROP TRIGGER IF EXISTS memory_sync_changes_insert') && localV14.includes('DELETE FROM memory_sync_changes') && localMod.includes('schema.v14.column.sql'), 'schema v14 must gate sync triggers behind explicit activation and add generated eligibility column');
assert.ok(localSchema.includes('CREATE TABLE IF NOT EXISTS memory_maintenance_jobs') && localV15.includes('memory_maintenance_jobs') && localV15.includes('UNIQUE (agent_did, checkpoint_id)'), 'schema v15 must add the durable memory maintenance queue');
assert.ok(localSchema.includes('CREATE TABLE user_questions') && localV6.includes('CREATE TABLE user_questions') && localV6.includes('FOREIGN KEY (agent_did, conversation_id)'), 'schema v6 must persist session-scoped user questions');
assert.ok(localStore.includes('assistant_blocks') && localStore.includes('complete_assistant_blocks') && localStore.includes('duration_ms'), 'local store must persist and read blocks/durations with legacy fallback');
for (const marker of ['reasoning_delta', 'tool_started', 'tool_finished', 'ModelStreamEvent', 'duration_ms', 'blocks']) {
  assert.ok(commands.includes(marker), `Tauri event/history mapping must include ${marker}`);
}
assert.ok(conversationSource.includes('export function createLiveProcess'), 'conversation.js must expose the live process renderer');
assert.ok(!conversationSource.includes('thoughtFor'), 'reasoning duration contract must stay removed');
assert.ok(!conversationModelSource.includes('tool.state'), 'committed tool state must derive from outcome only');
for (const marker of ['reasoning_delta', 'tool_started', 'tool_finished', 'createLiveProcess', 'liveProcess']) {
  assert.ok(app.includes(marker), `app.js must route live event marker ${marker}`);
}
for (const marker of ['activeStreamId', 'flushStreamingDraftToProcess', 'endReasoning', 'addProcessText', 'request_id', 'openResults', 'copyReply']) {
  assert.ok(app.includes(marker), `app.js must handle ordered live process and stream scope marker ${marker}`);
}
assert.ok(commands.includes('request_id: String') && commands.includes('request_id: request_id.to_string()'), 'Tauri stream events must carry the turn request id');
assert.ok(commands.includes('WebviewWindow') && commands.includes('window.emit("model-stream"'), 'Tauri stream events must target the originating window');
assert.ok(read('docs/conversation-rendering.md').includes('Slice 3 implemented'), 'conversation rendering doc must record Slice 3 implementation status');
assert.ok(uiRooms.includes('Slice 3 (#199)') && uiRooms.includes('#199, shipped'), 'desktop UI docs must record live process/persistence');
assert.ok(security.includes('model-stream') && security.includes('never enter model context'), 'security docs must record reasoning/event boundaries');
assert.ok(capabilitiesDocs.includes('reasoning_content') && capabilitiesDocs.includes('duration_ms'), 'agent capabilities docs must record reasoning persistence/events');

// 12. Per-Session UI state and IPC correlation (#219 frontend slice).
const sessionStateSource = read('ui/session-state.js');
for (const marker of ['createSessionStore', 'eventMatchesTarget', 'responseMatchesTarget', 'targetArgs', 'turnArgs']) {
  assert.ok(sessionStateSource.includes(`export function ${marker}`), `session-state.js must export ${marker}`);
}
for (const marker of ['createSessionStore', 'eventMatchesTarget', 'responseMatchesTarget', 'targetArgs', 'turnArgs', 'sessionStore', 'sessionArgs']) {
  assert.ok(app.includes(marker), `app.js must wire per-session state/correlation marker ${marker}`);
}
assert.ok(
  app.includes("invoke('cancel_turn', targetArgs(target))")
    && app.includes("invoke('send_message', { input: outgoing, ...turnArgs(target) })")
    && app.includes("invoke('retry_turn', turnArgs(target))")
    && app.includes("invoke(options.command, { ...options.payload, ...turnArgs(target) })")
    && app.includes("invoke('history', targetArgs(target))"),
  'conversation IPC must carry explicit session target and inbox marker',
);
assert.ok(commands.includes('inbox: Option<bool>') && commands.includes('resolve_turn_target'), 'turn commands must accept an explicit inbox marker');
assert.ok(commands.replace(/\s+/g, '').includes('state.sessions.run_turn(') && read('crates/host/src/lib.rs').includes('Some(ConfirmedProject(confirmed_project))'), 'SessionService must pass the confirmed project through the host TurnExecutor');
assert.ok(commands.includes('WorkspaceError::Changed') && catalog.includes('error.workspace_changed') && commands.includes('"error.workspace_changed"'), 'workspace drift must map to a stable error key');
assert.ok(app.includes("failure?.code === 'workspace_changed'") && app.includes('error.workspace_changed'), 'UI must handle pre-admission workspace drift separately');
assert.ok(app.includes('sessionStore.setDraft') && app.includes('sessionStore.setScrollTop') && app.includes('sessionStore.setBusy'), 'UI must keep drafts, scroll, and busy state per session');
assert.ok(read('.github/workflows/rust-workspace.yml').includes('node scripts/test-session-state.mjs'), 'CI must run session-state checks');

// 13. AskQuestion persistence, inline UI, and accessibility (#220).
assert.ok(read('crates/core/src/question.rs').includes('pub trait QuestionStore') && read('crates/core/src/question.rs').includes('consume_answered_questions'), 'core question contract must expose lifecycle and once-only answer consumption');
for (const marker of ['pub async fn questions', 'pub async fn answer_question', 'pub async fn decline_question', 'pub async fn question_batches', 'pub async fn save_question_batch', 'pub async fn submit_question_batch']) {
  assert.ok(commands.includes(marker), `Tauri must expose ${marker}`);
}
assert.ok(read('crates/app/src/catalog.rs').includes('ui.question.title') && read('crates/app/src/catalog.rs').includes('ui.question.batch.title') && read('crates/app/src/catalog.rs').includes('error.question_expired'), 'question copy must live in the message catalog');
assert.ok(!read('ui/index.html').includes('id="questionPanel"') && read('ui/conversation.js').includes('appendQuestions(stepEl, step.questions, ctx)'), 'cards must render in the originating turn outside folded process details');
for (const marker of ['renderQuestionCard', 'renderQuestions', 'loadQuestions', "'answer_question'", "'decline_question'", 'aria-pressed', 'ui.question.required', 'ui.question.later']) {
  assert.ok(app.includes(marker), `app.js must implement the inline question contract marker ${marker}`);
}
assert.ok(read('ui/style.css').includes('.question-card') && read('ui/style.css').includes('.question-option'), 'question card styles must exist');

// 14. Project chip, switcher, and Control Center Projects (#221).
const projectModelSource = read('ui/project-model.js');
for (const marker of ['parseAliases', 'orderProjects', 'resolveInitialProjectId', 'mergeTargets']) {
  assert.ok(projectModelSource.includes(`export function ${marker}`), `project-model.js must export ${marker}`);
}
const indexHtml = read('ui/index.html');
assert.ok(indexHtml.includes('id="projectChip"') && indexHtml.includes('aria-haspopup="dialog"') && indexHtml.includes('id="projectSwitcher"') && indexHtml.includes('id="projectSearchInput"'), 'header must expose an accessible Project switcher');
assert.ok(/id="projectChip"[^>]*data-tauri-drag-region="false"/.test(indexHtml), 'the project chip must opt out of the header drag region so its first click reaches the button');
assert.ok(/id="projectSwitcher"[^>]*data-tauri-drag-region="false"/.test(indexHtml), 'the switcher must opt out of the header drag region so clicks on non-button areas are not swallowed by window dragging');
const tauriConfig = JSON.parse(read('src-tauri/tauri.conf.json'));
assert.equal(
  tauriConfig.app?.windows?.[0]?.acceptFirstMouse,
  true,
  'macOS must deliver the first click to an inactive WebView',
);
assert.ok(read('src-tauri/src/lib.rs').includes('first_click::install()'), 'macOS must install the first-click AppKit monitor');
const firstClickSource = read('src-tauri/src/first_click.rs');
assert.ok(firstClickSource.includes('addLocalMonitorForEventsMatchingMask_handler'), 'first-click monitor must intercept local mouse-down events');
assert.ok(firstClickSource.includes('makeKeyAndOrderFront'), 'first-click monitor must make the pointer window key before dispatch');
assert.ok(firstClickSource.includes('isActive()'), 'first-click monitor must check application activation state');
assert.ok(firstClickSource.includes('isKeyWindow()') && firstClickSource.includes('needs_key('), 'first-click monitor must also require the pointer window to be key');
assert.ok(indexHtml.includes('data-control-section="projects"') && indexHtml.includes('data-control-pane="projects"') && indexHtml.includes('id="projectsControlList"'), 'Control Center must include the Projects management page');
assert.ok(read('ui/shell.js').includes("'projects'"), 'Control Center sections must include projects');
for (const marker of ['projects_overview', 'project_session', 'create_project', 'update_project', 'delete_project', 'duplicate_project', 'merge_projects']) {
  assert.ok(commands.includes(`pub async fn ${marker}`), `Tauri must expose ${marker}`);
  assert.ok(app.includes(marker), `app.js must call ${marker}`);
}
for (const marker of ['renderProjectSwitcher', 'openProjectSwitcher', 'closeProjectSwitcher', 'activateProject', 'renderProjectsControl', 'fallbackProjectAfterRemoval', 'ui.project.pinned', 'ui.project.recent', 'ui.project.merge', 'aria-expanded', 'aria-current']) {
  assert.ok(app.includes(marker), `app.js must wire project UI marker ${marker}`);
}
assert.ok(read('crates/app/src/catalog.rs').includes('ui.project.inbox') && read('crates/app/src/catalog.rs').includes('error.project_archived') && read('crates/app/src/catalog.rs').includes('a11y.project_chip'), 'project copy and accessibility labels must live in the catalog');
assert.ok(read('.github/workflows/rust-workspace.yml').includes('node scripts/test-project-model.mjs'), 'CI must run project-model checks');

// 15. Composer shadow must not cover conversation content above the input.
const styleCss = read('ui/style.css');
assert.ok(!styleCss.includes('body.has-messages .composer-dock::before'), 'composer dock must not draw a fade overlay above the input');
assert.ok(styleCss.includes('box-shadow: 0 0 0 0.5px var(--shadow-stroke-color), 0 8px 20px -12px'), 'composer card shadow must stay downward-only');
assert.ok(styleCss.includes('padding: 16px 32px 16px;'), 'thread bottom padding must clear the composer dock');

// 16. Send button doubles as Stop while a turn is running; live process shows phases.
assert.ok(indexHtml.includes('id="sendBtn"') && indexHtml.includes('type="button"') && indexHtml.includes('stop-icon'), 'send button must toggle to a stop icon while busy');
assert.ok(!app.includes('stop-btn') && !styleCss.includes('.stop-btn'), 'there must be no separate stop button in the transcript');
for (const marker of ["$('sendBtn').addEventListener('click'", "classList.toggle('is-stop'", 'setWorkingPhase', 'ui.conversation.status.thinking', 'ui.conversation.status.tool', 'ui.conversation.status.answering', "setWorkingPhase('tool')", "setWorkingPhase('answering')"]) {
  assert.ok(app.includes(marker), `send/stop and live phase marker missing: ${marker}`);
}
assert.ok(read('crates/app/src/catalog.rs').includes('ui.conversation.status.thinking') && read('crates/app/src/catalog.rs').includes('ui.conversation.status.tool') && read('crates/app/src/catalog.rs').includes('ui.conversation.status.answering'), 'live phase labels must live in the catalog');

// 17. Permission mode quick switch at the bottom-left of the composer.
assert.ok(indexHtml.includes('id="composerPermissionMode"') && indexHtml.includes('class="composer-permission"'), 'composer must include the permission mode switch at its bottom-left');
for (const marker of ['value="read_only"', 'value="workspace_write"', 'value="full_access"']) {
  assert.ok(indexHtml.includes(marker), `composer permission switch must expose ${marker}`);
}
for (const marker of ["$('permissionMode').addEventListener('change', changePermissionMode)", "$('composerPermissionMode').addEventListener('change', changePermissionMode)", "for (const id of ['permissionMode', 'composerPermissionMode'])"]) {
  assert.ok(app.includes(marker), `permission switches must stay synchronized: ${marker}`);
}
assert.ok(styleCss.includes('.composer-permission {') && styleCss.includes('margin-right: auto;'), 'composer permission switch must sit bottom-left with page-consistent styling');

console.log('UI contract checks passed');

// Memory lifecycle (Phase 1): candidate confirmation UI and IPC contract.
for (const key of [
  'memory.confirmed',
  'memory.dismissed',
  'error.memory_not_found',
  'error.memory_invalid_transition',
  'ui.memory.candidates_title',
  'ui.memory.candidates_note',
  'ui.memory.confirm',
  'ui.memory.dismiss',
  'ui.memory.edit',
  'ui.memory.save_edit',
  'ui.memory.cancel_edit',
  'ui.memory.status',
  'ui.memory.confidence',
  'ui.memory.valid_until',
  'ui.conversation.tool.memory_propose',
  'ui.conversation.tool.memory_write',
]) {
  assert.ok(catalog.includes(`"${key}"`), `catalog must define ${key}`);
  assert.ok(commands.includes(`"${key}"`), `UI_KEYS must expose ${key}`);
}
for (const command of ['memory_candidates', 'memory_confirm', 'memory_dismiss', 'memory_update']) {
  assert.ok(commands.includes(`pub async fn ${command}`), `commands must define ${command}`);
  assert.ok(tauriLib.includes(`commands::${command}`), `Tauri handler must register ${command}`);
  assert.ok(app.includes(`'${command}'`), `app.js must invoke ${command}`);
}
assert.ok(html.includes('id="memoryCandidates"') && html.includes('id="memoryCandidateList"'), 'Memory pane must render pending candidates');
assert.ok(app.includes('renderMemoryCandidates') && app.includes('loadMemoryCandidates'), 'Memory pane must load and render candidates');
assert.ok(app.includes('appendMemoryEditForm') && app.includes("'memory_update'"), 'Memory pane must support on-demand editing');
assert.ok(css.includes('.memory-candidates'), 'Memory candidates need styling');
for (const action of ['memory.read', 'memory.write', 'trip.read', 'trip.write', 'session.read']) {
  assert.ok(corePolicy.includes(`"${action}"`), `policy catalog must classify ${action}`);
}

// Per-turn hook summary: catalog keys, TurnView transport, and UI grouping.
for (const key of [
  'ui.hooks.summary',
  'ui.hooks.attention',
  'ui.hooks.source.builtin',
  'ui.hooks.source.user',
  'ui.hooks.source.plugin',
  'ui.hooks.outcome.ok',
  'ui.hooks.outcome.denied',
  'ui.hooks.outcome.failed',
  'ui.hooks.outcome.skipped',
  'a11y.hook_runs',
]) {
  assert.ok(catalog.includes(`"${key}"`), `catalog must define ${key}`);
  assert.ok(commands.includes(`"${key}"`), `UI_KEYS must expose ${key}`);
}
// Trip Dossier UI (#277).
for (const key of [
  'ui.control.nav.trips',
  'ui.trips.eyebrow',
  'ui.trips.title',
  'ui.trips.subtitle',
  'ui.trips.new',
  'ui.trips.select',
  'ui.trips.none',
  'ui.trips.create_title',
  'ui.trips.save',
  'ui.trips.saved',
  'ui.trips.title_label',
  'ui.trips.destination',
  'ui.trips.timezone',
  'ui.trips.starts_at',
  'ui.trips.ends_at',
  'ui.trips.status',
  'ui.trips.status.planning',
  'ui.trips.status.active',
  'ui.trips.status.completed',
  'ui.trips.status.archived',
  'ui.trips.details',
  'ui.trips.travelers',
  'ui.trips.travelers_empty',
  'ui.trips.traveler_name',
  'ui.trips.traveler_relationship',
  'ui.trips.add_traveler',
  'ui.trips.itinerary',
  'ui.trips.itinerary_empty',
  'ui.trips.item_title',
  'ui.trips.location',
  'ui.trips.notes',
  'ui.trips.position',
  'ui.trips.add_item',
  'ui.trips.edit',
  'ui.trips.item_status.planned',
  'ui.trips.item_status.confirmed',
  'ui.trips.item_status.cancelled',
  'ui.trips.bookings',
  'ui.trips.bookings_empty',
  'ui.trips.booking_kind',
  'ui.trips.booking_title',
  'ui.trips.provider',
  'ui.trips.confirmation_ref',
  'ui.trips.currency',
  'ui.trips.add_booking',
  'ui.trips.booking_kind.flight',
  'ui.trips.booking_kind.lodging',
  'ui.trips.booking_kind.train',
  'ui.trips.booking_kind.car',
  'ui.trips.booking_kind.activity',
  'ui.trips.booking_kind.other',
  'ui.trips.booking_status.planned',
  'ui.trips.booking_status.confirmed',
  'ui.trips.booking_status.cancelled',
  'ui.trips.tasks',
  'ui.trips.tasks_empty',
  'ui.trips.task_title',
  'ui.trips.due_at',
  'ui.trips.add_task',
  'ui.trips.complete',
  'ui.trips.reopen',
  'ui.trips.task_status.open',
  'ui.trips.task_status.done',
  'ui.trips.task_status.cancelled',
  'ui.trips.events',
  'ui.trips.events_empty',
  'ui.trips.unscheduled',
  'a11y.trip_select',
  'a11y.trip_dossier',
  'error.trip_not_found',
  'error.trip_record_not_found',
  'error.trip_archived',
]) {
  assert.ok(catalog.includes(`"${key}"`), `catalog must define ${key}`);
  assert.ok(commands.includes(`"${key}"`), `UI_KEYS must expose ${key}`);
}
assert.ok(commands.includes('pub hook_runs: Vec<HookRunRecord>'), 'TurnView must carry hook_runs');
assert.ok(commands.includes('hook_runs: outcome.hook_runs'), 'completed turns must expose TurnOutcome.hook_runs');
assert.ok(/SessionError::Executor\(HostError::Loop\(AgentLoopError::HookDenied \{[\s\S]*?hook_runs,[\s\S]*?\}\)\) => hook_runs\.clone\(\)/.test(commands), 'denied turns must keep collected hook runs');
assert.ok(app.includes('turn.hook_runs') && app.includes('hookRuns'), 'app.js must store turn hook runs in turn metadata');
assert.ok(app.includes("text('a11y.hook_runs')") && app.includes("formatText('ui.hooks.summary'"), 'app.js must wire hook summary labels through the catalog');
assert.ok(read('ui/conversation.js').includes('buildHookSummary') && read('ui/conversation.js').includes('turn-hooks-toggle'), 'conversation.js must render a collapsible hook summary');
assert.ok(css.includes('.turn-hooks-toggle') && css.includes('.hook-outcome-denied') && css.includes('.hook-outcome-failed'), 'hook summary needs collapsed and failure styles');
for (const command of ['trip_contract', 'trips_list', 'trip_dossier', 'trip_update']) {
  assert.ok(commands.includes(`pub async fn ${command}`), `commands must define ${command}`);
  assert.ok(tauriLib.includes(`commands::${command}`), `Tauri handler must register ${command}`);
  assert.ok(app.includes(`'${command}'`), `app.js must invoke ${command}`);
}
assert.ok(
  app.includes('ensureTripContract') &&
    app.includes('tripContractList') &&
    app.includes('tripOperation(') &&
    !app.includes("['planning', 'active', 'completed', 'archived']") &&
    !app.includes("['flight', 'lodging', 'train', 'car', 'activity', 'other']"),
  'Trips UI must consume trip_contract metadata instead of hardcoded status/kind lists',
);
assert.ok(shell.includes("'trips'"), 'Control Center sections must include trips');
assert.ok(indexHtml.includes('data-control-section="trips"') && indexHtml.includes('data-control-pane="trips"') && indexHtml.includes('id="tripDossier"') && indexHtml.includes('id="tripSelect"') && indexHtml.includes('id="tripCreateForm"'), 'Control Center must include the Trips Dossier page');
for (const marker of ['renderTripSelect', 'loadTrips', 'loadTripDossier', 'submitTripUpdate', 'submitTripCreate', 'renderTripDossier', 'renderTripSuggestions', 'renderTripDetails', 'renderTripItinerary', 'renderTripBookings', 'renderTripTasks', 'renderTripEvents', 'memory_confirm', 'memory_dismiss']) {
  assert.ok(app.includes(marker), `app.js must implement or call trip UI marker ${marker}`);
}
assert.ok(css.includes('.trip-section') && css.includes('.trip-grid'), 'Trip Dossier UI needs styles');
assert.ok(read('docs/trip-dossier.md').includes('Desktop UI') && read('docs/trip-dossier.md').includes('Manual acceptance'), 'trip dossier docs must document UI and manual acceptance flow');


// Memory sensitivity, redaction, and data controls (#279).
for (const key of [
  'ui.memory.scope_filter',
  'ui.memory.scope.all',
  'ui.memory.scope.global',
  'ui.memory.scope.project',
  'ui.memory.scope.trip',
  'ui.memory.kind',
  'ui.memory.kind.fact',
  'ui.memory.kind.preference',
  'ui.memory.kind.knowledge',
  'ui.memory.kind.profile',
  'ui.memory.kind.constraint',
  'ui.memory.kind.relationship',
  'ui.memory.kind.past_trip_insight',
  'ui.memory.kind.note',
  'ui.memory.source_ref',
  'ui.memory.source_ref_placeholder',
  'ui.memory.forget_scope',
  'ui.memory.last_used',
  'ui.memory.use_count',
  'ui.memory.sensitivity',
  'ui.memory.sensitivity.normal',
  'ui.memory.sensitivity.sensitive',
  'ui.memory.sensitivity.secret_ref',
  'ui.memory.redacted',
  'ui.memory.export',
  'ui.memory.exported',
  'ui.memory.forget_all',
  'ui.memory.confirm_forget',
  'ui.memory.forgotten',
]) {
  assert.ok(catalog.includes(`"${key}"`), `catalog must define ${key}`);
  assert.ok(commands.includes(`"${key}"`), `UI_KEYS must expose ${key}`);
}
for (const command of ['memory_export', 'memory_forget', 'memory_scope_options']) {
  assert.ok(commands.includes(`pub async fn ${command}`), `commands must define ${command}`);
  assert.ok(tauriLib.includes(`commands::${command}`), `Tauri handler must register ${command}`);
  assert.ok(app.includes(`'${command}'`), `app.js must invoke ${command}`);
}
assert.ok(
  html.includes('id="memoryCaptureKind"') &&
    html.includes('id="memoryCaptureSourceRef"') &&
    html.includes('value="secret_ref"'),
  'Memory capture must expose kind, source-reference, and secret_ref sensitivity controls',
);
assert.ok(
  app.includes('memory_scope_options') &&
    !app.includes('parseMemoryScopeValue') &&
    app.includes('memoryScopeFromIndex') &&
    app.includes('memoryScopes'),
  'Memory scope options must be structured host data instead of client kind:id parsing',
);

assert.ok(
  html.includes('id="memoryExportBtn"') &&
    html.includes('id="memoryForgetBtn"') &&
    html.includes('id="memoryCaptureSensitivity"'),
  'Memory pane must expose export, forget-all, and capture sensitivity controls',
);
for (const marker of ['exportMemory', 'memoryCaptureSensitivity', 'ui.memory.confirm_forget', 'ui.memory.redacted', 'memory.sensitivity', 'memoryScopeFilter', 'loadMemoryScopeOptions', 'memoryScopeArgs', 'ui.memory.forget_scope']) {
  assert.ok(app.includes(marker), `app.js must wire memory privacy marker ${marker}`);
}
assert.ok(read('docs/memory-contract.md').includes('Sensitivity') && read('docs/memory-contract.md').includes('Export and forget'), 'memory contract docs must cover sensitivity, redaction, and data controls');


// Retrieval tooling (#281).
assert.ok(catalog.includes('"ui.conversation.tool.memory_get"') && commands.includes('"ui.conversation.tool.memory_get"'), 'memory_get tool title must be catalogued');
assert.ok(app.includes('memory_get:') && app.includes('ui.conversation.tool.memory_get'), 'app.js must title memory_get tool rows');
assert.ok(read('docs/memory-contract.md').includes('memory_get') && read('docs/memory-contract.md').includes('memory_embeddings'), 'memory docs must cover memory_get and embedding storage');
